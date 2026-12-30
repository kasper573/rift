//! Commands a player sends through the terminal. A command is a content file, named for what is
//! typed after the prefix, that says who may use it, what is typed after it and what it does.

pub mod complete;
pub mod cooldown;
pub mod input;
pub mod search;
pub mod steps;

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use bevy_terminal::{COMMAND_PREFIX, TerminalCommanded};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, Loading, RowCheck, SchemaMark, fields_file,
};
use crate::core::script::behaviour::behaving;
use crate::core::script::{
    Arrow, Behaving, BehavingRow, Behaviour, Bind, Compiler, Conditions, EffectCall, EffectDef,
    EventDef, EventKind, Expr, Facts, Formula, Handed, Instances, LoweredOwners, NEXT, Owner,
    OwnerRow, Procedure, RunnerKind, RunnerSpec, ScriptFault, ScriptSite, Stands, Takes, VarValue,
    Variable, VariableType, Vocabulary, YesNoFormula, compile_lowered, error_at_step, owner_site,
};
use crate::core::text::LineText;
use crate::core::time::WallClock;
use crate::core::units::Seconds;
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::account::{AccountIdentity, RoleWord};
use crate::systems::actor::query;
use crate::systems::aim::{self as effects, Reaching};
use crate::systems::messages::{self, messages};
use crate::systems::player::{self, Connected, PlayedBy};
use crate::systems::requirement;
pub use cooldown::CommandCooldowns;
use input::{CommandInput, InputRefusal};

messages! {
    /// What the game says of commands.
    pub struct CommandMessages {
        /// What a player is told sending `{command}`, which is no command of theirs.
        unknown(command: Text),
        /// What a player is told sending a command without its input `{input}`: `{usage}` spells
        /// the command out.
        needs(input: Text, usage: Text),
        /// What a player is told typing `{value}` for the input `{input}` of a command, which it
        /// can't be.
        refuses(input: Text, value: Text),
        /// What a player is told typing more than a command takes: `{usage}` spells it out.
        takes(usage: Text),
        /// What a player is told of `{command}`, cooling down after it ran, for `{left}` more.
        cooling(command: Text, left: Text),
        /// What a command that is cooling down is listed with: `{usage}` spells the command out, `{time}` is how long until it may be sent again.
        ready_in(time: Text, usage: Text),
        /// What a command with a cooldown is listed with: `{usage}` spells the command out, `{time}` is how long it cools down for.
        every(usage: Text, time: Text),
        /// What a command with a cooldown is listed with while it cools: `{usage}` spells the
        /// command out, `{every}` is how long it cools down for and `{left}` how long until it
        /// may be sent again.
        every_ready_in(usage: Text, every: Text, left: Text),
        /// How far away a player is, `{meters}`, beside their name where a command takes one.
        distance(meters: Number),
        /// What a player is told sending `{command}` without what it needs, `{condition}`.
        needs_condition[command: Line, condition: Line],
        /// What the line typed is told as it reaches an input: `{input}` is the input, `{usage}` spells the command out.
        input_usage(input: Text, usage: Text),
    }
}

behaving! {
/// A command of the terminal: the file's name is what a player types to send it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalCommandDef {
    /// Any one of these roles is enough.
    #[schemars(title = "Who may send it")]
    #[schemars(with = "Vec<RoleWord>", transform = SchemaMark::Kept.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("everyone"))]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub roles: Option<Vec<RoleWord>>,
    /// What must hold of whoever sends it. A command refused for it starts no wait.
    #[schemars(title = "Refused unless")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("anyone may"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub requires: Option<YesNoFormula>,
    /// Before the same character may send it again.
    #[schemars(title = "Wait between")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Seconds::is_zero")]
    pub cooldown: Seconds,
    /// What is typed after its name, in order, parted by commas.
    #[schemars(title = "Parameters")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<CommandInputDef>,
}
}

/// One input of a command: what its script reads it as, what a player types for it, and whether a
/// command line may leave it out. One left out takes its default, and without one has no value,
/// which the script tells by `present`.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInputDef {
    /// What players read the word they type here as, and the name its script is told it by.
    pub name: String,
    /// What is typed for it.
    #[schemars(title = "Type")]
    pub takes: Takes,
    /// Whether it may be left out.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// What it is when it is left out.
    #[schemars(title = "Default")]
    #[schemars(transform = SchemaMark::Blank.with("No default"))]
    pub default: Option<Handed>,
}

impl CommandInputDef {
    /// The default of an input that is whoever sends the command where it is left out.
    pub fn sender() -> Handed {
        Handed::Formula(Formula::word(steps::SenderWord {}))
    }

    /// The variable its script reads it as: what it takes, and what it is when left untyped. Tells
    /// what its default should have been where that can't be what it takes.
    pub fn variable(&self) -> Result<Variable, &'static str> {
        let default = self.default.as_ref().map(typed_default).transpose()?;
        Ok(Variable {
            default,
            ..self.takes.variable()
        })
    }
}

pub type TerminalCommandId = ContentId<TerminalCommandDef>;

impl ContentFile for TerminalCommandDef {
    const TABLE: &'static str = "command";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        if self.roles.as_ref().is_some_and(Vec::is_empty) {
            check.error(
                "/roles",
                "no role",
                "an empty list",
                "a role, or no list of roles at all to let everyone send it",
            );
        }
        let last = self.inputs.len().saturating_sub(1);
        for (at, input) in self.inputs.iter().enumerate() {
            let pointer = format!("/inputs/{at}");
            if self.inputs[..at]
                .iter()
                .any(|before| before.name == input.name)
            {
                check.error(
                    &pointer,
                    "input listed twice",
                    &input.name,
                    "each input once",
                );
            }
            if input::InputKind::of(input.takes).is_none() {
                check.error(
                    format!("{pointer}/takes"),
                    "untypeable input",
                    format!("{} takes a {}", input.name, input.takes.word()),
                    "something a command line can type",
                );
            }
            if input.takes.ty() == VariableType::Text && at != last {
                check.error(
                    format!("{pointer}/takes"),
                    "text before the end",
                    &input.name,
                    "text as the last input: it is the rest of the line",
                );
            }
        }
    }
}

impl BehavingRow for TerminalCommandDef {
    const OWNER: RunnerKind = COMMAND_RUNNER;

    fn behaviour(&self) -> Behaviour {
        TerminalCommandDef::behaviour(self)
    }
}

impl TerminalCommandId {
    /// The command as a player types it, its inputs in their order: `<needed>`, `[optional]`.
    pub fn usage(self, content: &Content) -> String {
        let inputs: Vec<String> = input::inputs(self.get(content))
            .iter()
            .map(CommandInput::usage)
            .collect();
        format!(
            "{COMMAND_PREFIX}{} {}",
            self.name(content),
            inputs.join(", ")
        )
        .trim_end()
        .to_owned()
    }

    /// The command as `/commands` lists it to `character`: its usage, and its cooldown with the
    /// time left while it cools.
    pub fn listed(self, world: &World, character: Entity) -> String {
        let content = world.resource::<Content>();
        let messages = messages::of(content);
        let cooldown = self.get(content).cooldown;
        if cooldown.is_zero() {
            return self.usage(content);
        }
        let usage = self.usage(content);
        let every = messages.time.exact(cooldown);
        match cooling(world, character, self) {
            Some(left) => messages
                .command
                .every_ready_in(usage, every, messages.time.rough(left)),
            None => messages.command.every(usage, every),
        }
    }
}

/// How long until `character` may send `command` again: nothing once they may.
pub fn cooling(world: &World, character: Entity, command: TerminalCommandId) -> Option<Seconds> {
    let now = world.resource::<WallClock>().now;
    world
        .get::<CommandCooldowns>(character)
        .and_then(|cooldowns| cooldowns.left(command, now))
}

/// Every command the connection `conn` may send, by name.
pub fn allowed(world: &World, conn: Entity) -> Vec<TerminalCommandId> {
    let content = world.resource::<Content>();
    let account = world.get::<AccountIdentity>(conn);
    let mut commands: Vec<TerminalCommandId> = content
        .ids::<TerminalCommandDef>()
        .filter(|command| {
            let roles = command.get(content).roles.as_ref();
            roles.is_none_or(|roles| account.is_some_and(|account| account.holds_any(roles)))
        })
        .collect();
    commands.sort_by(|a, b| a.name(content).cmp(b.name(content)));
    commands
}

/// The commands under way, each owning the flows of the script it started until they end.
#[derive(Resource, Default)]
pub struct Invocations {
    sent: u32,
    running: Vec<Owner>,
}

/// Runs every command sent since the last tick, telling whoever sent one that could not run why.
pub fn run(world: &mut World) {
    let sent: Vec<TerminalCommanded> = world
        .resource_mut::<Messages<TerminalCommanded>>()
        .drain()
        .collect();
    for TerminalCommanded { conn, line } in sent {
        if let Err(refusal) = invoke(world, conn, &line) {
            let said = refusal.plain_words(world.resource::<Content>());
            bevy_terminal::reply_failure(world, conn, said);
        }
    }
}

/// Lets go of the commands whose scripts have run their course.
pub fn retire(world: &mut World) {
    let Some(mut invocations) = world.get_resource_mut::<Invocations>() else {
        return;
    };
    let running = std::mem::take(&mut invocations.running);
    let mut instances = world.resource_mut::<Instances>();
    let still: Vec<Owner> = running
        .into_iter()
        .filter(|&owner| {
            let ended = instances.may_do(owner).is_some() && instances.live_flows(owner) == 0;
            if ended {
                instances.remove_owner(owner);
            }
            !ended
        })
        .collect();
    world.resource_mut::<Invocations>().running = still;
}

fn invoke(world: &mut World, conn: Entity, line: &str) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).command;
    let time = &messages::of(&content).time;
    let typed = input::TypedCommand::of(line);
    let unknown = || LineText::from(words.unknown(typed.name));
    let caller = player::conn_player(world, conn).ok_or_else(unknown)?;
    let command = allowed(world, conn)
        .into_iter()
        .find(|command| command.name(&content) == typed.name)
        .ok_or_else(unknown)?;
    let def = command.get(&content);
    let named = format!("{COMMAND_PREFIX}{}", command.name(&content));
    let values =
        input::bind(world, caller, &input::inputs(def), &typed.parts).map_err(|refusal| {
            let usage = command.usage(&content);
            LineText::from(match refusal {
                InputRefusal::Needs(input) => words.needs(input, usage),
                InputRefusal::Refuses { input, value } => words.refuses(input, value),
                InputRefusal::TooMany => words.takes(usage),
            })
        })?;
    let requires = content
        .built::<Conditions>()
        .of(OwnerRow::of_row(command), REQUIRES);
    if let Some(unmet) = requirement::first_unmet(world, caller, requires) {
        return Err(words.needs_condition(named.as_str(), unmet));
    }
    let cooling_said = |left: Seconds| words.cooling(&named, time.rough(left));
    if let Some(left) = cooling(world, caller, command) {
        return Err(cooling_said(left).into());
    }
    start(world, &content, command, caller, values)?;
    if !def.cooldown.is_zero() {
        let now = world.resource::<WallClock>().now;
        if let Some(mut cooldowns) = world.get_mut::<CommandCooldowns>(caller) {
            cooldowns.start(command, now, def.cooldown);
        }
        bevy_terminal::reply(world, conn, cooling_said(def.cooldown));
    }
    Ok(())
}

fn start(
    world: &mut World,
    content: &Content,
    command: TerminalCommandId,
    caller: Entity,
    values: BTreeMap<String, VarValue>,
) -> Result<(), String> {
    let procedures = compiled(content, command, &values).map_err(|errors| {
        errors
            .into_iter()
            .next()
            .map(|(_, problem)| problem.expected)
            .unwrap_or_default()
    })?;
    let mut invocations = world.get_resource_or_init::<Invocations>();
    invocations.sent = invocations.sent.wrapping_add(1);
    let owner = Owner::Row(COMMAND_RUNNER, invocations.sent);
    invocations.running.push(owner);
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures);
    instances.raise(
        owner,
        EventKind::of::<Invoked>(),
        Some(caller),
        Vec::new(),
        |_| true,
    );
    Ok(())
}

/// What `command` does, compiled with `told` typed after it: each fault with where it is written.
fn compiled(
    content: &Content,
    command: TerminalCommandId,
    told: &BTreeMap<String, VarValue>,
) -> Result<Vec<Arc<Procedure>>, Vec<(ScriptSite, ContentProblem)>> {
    let row = OwnerRow::of_row(command);
    let site = owner_site(content, row);
    let mut procedures = Vec::new();
    let mut refused = Vec::new();
    for of_trigger in content.built::<LoweredOwners>().of(row) {
        match compile_lowered(content, row, command.path(content), of_trigger, told) {
            Ok(procedure) => procedures.push(procedure),
            Err(error) => refused.push(error_at_step(&site, of_trigger, error)),
        }
    }
    if refused.is_empty() {
        Ok(procedures)
    } else {
        Err(refused)
    }
}

/// The connection of the client playing `character`.
pub fn connection(world: &World, character: Entity) -> Option<Entity> {
    let client = world.get::<PlayedBy>(character)?.client;
    world.resource::<Connected>().connection(client)
}

/// Tells an actor, in their terminal, the commands they may send.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListCommands {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for ListCommands {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_character_anywhere(world, cx, &who);
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching::quietly(NEXT),
                |world, character| {
                    if let Some(conn) = connection(world, character) {
                        let lines: Vec<String> = allowed(world, conn)
                            .into_iter()
                            .map(|command| command.listed(world, character))
                            .collect();
                        bevy_terminal::reply(world, conn, lines.join("\n"));
                    }
                    Ok(())
                },
            )
        }))
    }
}

/// Lowers what every command does and what it requires of whoever sends it: a command is
/// compiled as it is sent, with what was typed after it.
fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind, _: &OffFrame) {
    for (command, def) in loading.rows_to_build::<TerminalCommandDef>(content) {
        let path = command.path(content);
        let mut inputs = BTreeMap::new();
        let mut filled = true;
        for (at, input) in def.inputs.iter().enumerate() {
            let variable = input.variable().unwrap_or_else(|expected| {
                let problem = ContentProblem::new("wrong type", &input.name, expected);
                loading.row_error(command, &format!("/inputs/{at}/default"), problem);
                filled = false;
                input.takes.variable()
            });
            inputs.insert(input.name.clone(), variable);
        }
        let behaving = Behaving {
            content,
            row: OwnerRow::of_row(command),
            site: ScriptSite::of_file(fields_file(path)),
            label: path.to_owned(),
            identity: command.identity(content).to_owned(),
            inputs,
            facts: Facts::default(),
        };
        let judged = def
            .requires
            .as_ref()
            .is_none_or(|requires| bind.judge(&behaving, REQUIRES, requires));
        match bind.lower(&behaving, &def.behaviour()) {
            Some(lowered) if filled && judged => bind.keep_lowered(behaving.row, lowered),
            _ => loading.fail(command),
        }
    }
}

/// The value an input left out takes, as its default states it.
fn typed_default(default: &Handed) -> Result<VarValue, &'static str> {
    match default {
        Handed::Place(place) => Ok(VarValue::Place(place.clone())),
        Handed::Formula(Formula::Whole(number)) => Ok(VarValue::Integer(*number)),
        Handed::Formula(Formula::Number(number)) => Ok(VarValue::Float(*number)),
        Handed::Formula(Formula::YesNo(yes)) => Ok(VarValue::Boolean(*yes)),
        Handed::Formula(Formula::Text(text)) => Ok(VarValue::Str(text.clone())),
        Handed::Formula(Formula::Word(word))
            if word.downcast_ref::<steps::SenderWord>().is_some() =>
        {
            Ok(VarValue::Player(Expr::query(query::Subject {})))
        }
        Handed::Formula(Formula::Word(_)) => {
            Err("a value that stands there, a place, or `sender` for whoever sends it")
        }
    }
}

/// What the loader refuses of the game's commands: two typed alike, one for a role the settings
/// don't have, which would open it to nobody, and a script that doesn't compile once its inputs are
/// filled, or that answer no sending.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let roles = &content.built::<GameSettings>().roles;
    let mut named: BTreeMap<&str, TerminalCommandId> = BTreeMap::new();
    for (command, def) in loading.rows::<TerminalCommandDef>(&content) {
        if let Some(first) = named.insert(command.name(&content), command) {
            loading.row_error(
                command,
                "",
                ContentProblem::new(
                    "command named twice",
                    format!(
                        "{} is typed as {} is",
                        command.path(&content),
                        first.path(&content)
                    ),
                    "one command for each name",
                ),
            );
        }
        for (at, role) in def.roles.iter().flatten().enumerate() {
            if !roles.iter().any(|known| known.word == *role) {
                loading.row_error(
                    command,
                    &format!("/roles/{at}"),
                    ContentProblem::new("unknown role", &role.0, "a role the game's settings have"),
                );
            }
        }
        let inputs = input::inputs(def);
        let compiles = |optional_given: bool, loading: &mut Loading| {
            input::stand_ins(&content, &inputs, optional_given)
                .is_none_or(|values| check_compiles(loading, &content, command, values))
        };
        if compiles(true, loading) && inputs.iter().any(|input| input.optional) {
            compiles(false, loading);
        }
    }
}

/// Refuses what `command` does where it doesn't compile with `values` filling its inputs, or
/// answers no sending: whether it was refused.
fn check_compiles(
    loading: &mut Loading,
    content: &Content,
    command: TerminalCommandId,
    values: BTreeMap<String, VarValue>,
) -> bool {
    let procedures = match compiled(content, command, &values) {
        Ok(procedures) => procedures,
        Err(refused) => {
            for (site, problem) in refused {
                let pointer = site.pointer(content);
                loading.json_error(site.file, &pointer, problem);
            }
            return false;
        }
    };
    let answers = procedures
        .iter()
        .any(|procedure| !procedure.entry(EventKind::of::<Invoked>()).is_empty());
    if !answers {
        loading.row_error(
            command,
            "/script",
            ContentProblem::new(
                "command does nothing",
                command.path(content),
                "a script for when it is sent",
            ),
        );
    }
    answers
}

/// The field a command states what it requires of whoever sends it in.
const REQUIRES: &str = "requires";

pub const COMMAND_RUNNER: RunnerKind = RunnerKind::new("command");

/// A player sent the command, with what they typed after it.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Invoked {}

impl EventDef for Invoked {
    fn owners(&self) -> &'static [RunnerKind] {
        &[COMMAND_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    vocabulary
        .runner(
            COMMAND_RUNNER,
            RunnerSpec::unnamed_row::<TerminalCommandDef>()
                .standing(Stands::AsSubject)
                .forgetting(),
        )
        .binder(bind)
        .event::<Invoked>("invoked")
        .effect::<ListCommands>("list_commands");
}
