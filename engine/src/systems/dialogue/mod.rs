pub mod camera;
pub mod line;
pub mod sheet;
pub mod span;
pub mod text;

pub mod stage;
pub mod steps;
pub(crate) mod windows;

use crate::core::script::Expr;
use std::collections::BTreeSet;
use std::sync::Arc;

use bevy_app::App;
use bevy_ecs::prelude::*;
use serde::{Deserialize, Serialize};

use crate::core::content::Content;
use crate::core::content::ImageRef;
use crate::core::content::SchemaMark;
use crate::core::script::{
    self, Answer, Arrow, BoxEnding, ChoiceOffer, ChoiceState, Compiler, DialogueView, EffectCall,
    EffectDef, EffectStep, NEXT, ScriptFault,
};
use crate::core::script::{
    ChoiceReveal, DialogueCamera, DialogueHost, FlowKey, Instances, Value, ValueType, Vocabulary,
    WordsDef, condition,
};
use crate::core::text::LineText;
use crate::core::units::MeterPos;
use crate::systems::actor::Name;
use crate::systems::actor::skeleton::GestureName;
use crate::systems::attention::{AttentionId, AttentionMark};
use crate::systems::combat::Attitude;
use crate::systems::history::{self, HistoryEntry, HistoryMark, HistoryTopic};
use crate::systems::interact::Interactive;
use crate::systems::interface::InterfaceSound;
use crate::systems::item::effects::Items;
use crate::systems::item::{Inventory, ItemId, ItemStack};
use crate::systems::messages::{self, messages};
use crate::systems::movement::Position;
use crate::systems::notification::{self, Notification, NotificationKind};
use crate::systems::npc::Npc;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{CommandLock, player_requests};
use crate::systems::quest::QuestId;
use crate::systems::quest::effects::Decide;
use crate::systems::reach::{self, Lapse, Tether};
use crate::systems::requirement;
use crate::systems::stat;
use crate::systems::visibility;
use crate::systems::window::{WindowStep, WindowSteps};
pub use line::{ScriptLine, Speaker};
use schemars::JsonSchema;
use text::ScriptText;

messages! {
    /// What the game says of a conversation's choices.
    pub struct DialogueMessages {
        /// What a player is told picking a choice not open to them yet.
        locked,
        /// What a player is told picking a choice no longer open to them.
        no_longer,
        /// What the player is told picking a choice that needs `{condition}`.
        needs[condition: Line],
        /// What the player is told when a conversation ends, with why, `{reason}`.
        ended(reason: Text),
        /// Why a conversation ended when the player died.
        ended_you_died,
        /// Why a conversation ended when the one spoken with is gone.
        ended_gone,
        /// Why a conversation ended when the one spoken with turned hostile.
        ended_hostile,
        /// Why a conversation ended when the player walked away.
        ended_out_of_reach,
        /// A line of a conversation said by `{speaker}`, who is named before what they say, `{line}`.
        spoken[speaker: Line, line: Line],
        /// A choice as a conversation lists it, `{choice}`, after its place in the list, `{number}`.
        choice[number: Number, choice: Line],
        /// What the player is told when a despawn is aimed at nobody.
        nobody_to_send_away,
        /// What the player is told when a despawn is aimed at what was never spawned.
        only_spawned,
    }
}

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;

    use bevy_replication::AppReplicationExt;
    app.replicate_private::<Conversation>()
        .add_client_message::<ConversationRequest>();
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChoiceTag {
    Quest,
    Shop,
    Dialogue,
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Conversation {
    pub step: WindowStep,
    pub node: String,
    #[entities]
    pub with: Option<Entity>,
    /// How the conversation is seen, unless the line on show says otherwise.
    pub camera: DialogueCamera,
    pub lines: Vec<SpokenLine>,
    pub choices: Vec<ChoiceView>,
    pub panel: Option<ConversationPanel>,
    pub refused: Option<RefusedPick>,
    pub remark: Option<Remark>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversationPanel {
    QuestOffer(QuestId),
    QuestTurnIn(QuestId),
    QuestDecision(QuestId),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RefusedPick {
    pub nth: u32,
    pub choice: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Remark {
    pub nth: u32,
    pub line: SpokenLine,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpokenLine {
    pub by: Speaker,
    pub gesture: Option<GestureName>,
    pub camera: Option<DialogueCamera>,
    pub text: LineText,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChoiceView {
    pub label: LineText,
    pub tag: ChoiceTag,
    pub icon: Option<ImageRef>,
    pub chips: Vec<ChoiceChip>,
    pub locked: bool,
    pub warn: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ChoiceChip {
    Needs { what: LineText, met: bool },
    Pays { item: ItemId, count: u32, have: u32 },
    Gets { item: ItemId, count: u32 },
}

impl ChoiceChip {
    pub fn needs(world: &World, player: Entity, requires: &Expr) -> Vec<ChoiceChip> {
        let content = world.resource::<Content>();
        let messages = messages::of(content);
        condition::parts(requires)
            .into_iter()
            .map(|part| ChoiceChip::Needs {
                what: requirement::describe(content, messages, part),
                met: condition::holds(world, player, part),
            })
            .collect()
    }
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum ConversationRequest {
    Pick { step: WindowStep, choice: u32 },
    Leave { step: WindowStep },
}

pub type CardPick = Arc<dyn Fn(&mut World, Entity) -> Result<Answer, LineText> + Send + Sync>;

pub struct CardOffer {
    pub label: LineText,
    pub tag: ChoiceTag,
    pub icon: Option<ImageRef>,
    pub chips: Vec<ChoiceChip>,
    pub locked: bool,
    pub warn: Option<String>,
    pub pick: CardPick,
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Heard(BTreeSet<(String, String)>);

impl Heard {
    pub fn has(&self, script: &str, node: &str) -> bool {
        self.0.contains(&(script.to_owned(), node.to_owned()))
    }

    pub fn hear(&mut self, script: &str, node: &str) {
        self.0.insert((script.to_owned(), node.to_owned()));
    }

    /// Every line heard: the script it is of, and its node there.
    pub fn lines(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(script, node)| (script.as_str(), node.as_str()))
    }
}

pub fn spoken(world: &World, subject: Entity, text: &ScriptText) -> LineText {
    let values: Vec<Value> = text
        .values()
        .into_iter()
        .map(|value| condition::eval(world, subject, value, ValueType::Text))
        .collect();
    text.said(&values)
}

pub fn heard(world: &World, player: Entity, script: &str, node: &str) -> bool {
    world
        .get::<Heard>(player)
        .is_some_and(|heard| heard.has(script, node))
}

pub struct Revealable {
    pub needs: bool,
    pub costs: bool,
    pub gains: bool,
}

pub fn check_reveal(reveal: &[ChoiceReveal], revealable: Revealable) -> Result<(), ScriptFault> {
    for kind in reveal {
        let (present, what) = match kind {
            ChoiceReveal::Locked | ChoiceReveal::Needs => (revealable.needs, "needs"),
            ChoiceReveal::Costs => (revealable.costs, "costs"),
            ChoiceReveal::Gains => (revealable.gains, "gains"),
        };
        if !present {
            return Err(ScriptFault::new(
                "nothing to reveal",
                format!("reveals {}, {what} nothing", kind.name()),
            ));
        }
    }
    script::check_reveals_unique(reveal)
}

pub fn show(world: &mut World, flow: FlowKey, subject: Entity, view: DialogueView<'_>) {
    if !begin(world, flow, subject) {
        return;
    }
    let script = view.script.to_owned();
    world
        .entity_mut(subject)
        .entry::<Heard>()
        .or_default()
        .into_mut()
        .hear(&script, view.node);
    let lines: Vec<SpokenLine> = view
        .lines
        .iter()
        .filter_map(|(line, values)| Some((line.downcast_ref::<ScriptLine>()?, values)))
        .map(|(line, values)| SpokenLine {
            by: line.by,
            gesture: line.gesture.clone(),
            camera: line.camera,
            text: line.text.said(values),
        })
        .collect();
    let bystanders = bystanders(world, subject, &lines);
    for line in &lines {
        record_line(world, subject, line);
    }
    let offers: Vec<Offer> = view
        .choices
        .iter()
        .map(|choice| Offer {
            view: choice_view(world, subject, choice),
            pick: Pick::Choice {
                index: choice.index,
                requires: choice.requires.cloned(),
                costs: revealed_costs(choice),
            },
        })
        .collect();
    let panel = view
        .choices
        .iter()
        .flat_map(|choice| choice.leads.iter())
        .find_map(|effect| effect.downcast_ref::<Decide>())
        .map(|decide| ConversationPanel::QuestDecision(decide.quest));
    let step = world.resource_mut::<WindowSteps>().deal();
    if let Some(mut session) = world.get_mut::<ConversationSession>(subject) {
        session.step = step;
        session.node = view.node.to_owned();
        session.camera = view.camera;
        session.bystanders = bystanders;
        session.lines = lines;
        session.offers = offers;
        session.panel = panel;
        session.on_leave = Answer::Left;
        session.answered = false;
        session.refused = None;
        session.remark = None;
    }
    refresh_view(world, subject);
}

pub fn card(
    world: &mut World,
    flow: FlowKey,
    subject: Entity,
    offers: Vec<CardOffer>,
    on_leave: Answer,
    panel: Option<ConversationPanel>,
    camera: DialogueCamera,
) -> bool {
    if !begin(world, flow, subject) {
        return false;
    }
    let step = world.resource_mut::<WindowSteps>().deal();
    if let Some(mut session) = world.get_mut::<ConversationSession>(subject) {
        session.step = step;
        session.camera = camera;
        session.panel = panel;
        session.offers = offers
            .into_iter()
            .map(|offer| Offer {
                view: ChoiceView {
                    label: offer.label,
                    tag: offer.tag,
                    icon: offer.icon,
                    chips: offer.chips,
                    locked: offer.locked,
                    warn: offer.warn,
                },
                pick: Pick::Card(offer.pick),
            })
            .collect();
        session.on_leave = on_leave;
        session.answered = false;
        session.refused = None;
    }
    refresh_view(world, subject);
    true
}

pub fn close(world: &mut World, flow: FlowKey, subject: Entity, ending: BoxEnding) {
    let Some(session) = world.get::<ConversationSession>(subject) else {
        return;
    };
    if session.flow != flow {
        return;
    }
    close_for(world, subject);
    if ending == BoxEnding::Gone {
        tell_ended_by(world, subject, Ending::Gone);
    }
}

/// A line said to whoever has something open with the one who says it, beside what is open.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("dialogue"))]
pub struct Aside {
    pub line: ScriptLine,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Aside {
    fn needs_subject(&self) -> bool {
        true
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        self.line.check(cx.content)?;
        let values = (self.line.text.values().into_iter())
            .map(|value| cx.expr(value, ValueType::Text))
            .collect::<Result<Vec<_>, _>>()?;
        let line = self.line.clone();
        Ok(Box::new(move |world, _, cx| {
            let spoken: Vec<_> = values.iter().map(|value| value(world, cx)).collect();
            let listener = cx.subject;
            if let Some(listener) = listener
                && let Some(with) = counterpart_of(world, listener)
            {
                let text = line.text.said(&spoken);
                remark(world, listener, with, &line, text);
            }
            EffectStep::Done
        }))
    }
}

pub fn remark(world: &mut World, player: Entity, to: Entity, line: &ScriptLine, text: LineText) {
    let Some(session) = world.get::<ConversationSession>(player) else {
        return;
    };
    if session.with != Some(to) {
        return;
    }
    let nth = session.remark.as_ref().map_or(0, |remark| remark.nth) + 1;
    let line = SpokenLine {
        by: line.by,
        gesture: line.gesture.clone(),
        camera: line.camera,
        text,
    };
    record_line(world, player, &line);
    if let Some(mut session) = world.get_mut::<ConversationSession>(player) {
        session.remark = Some(Remark { nth, line });
    }
    refresh_view(world, player);
}

pub fn in_conversation(world: &World, player: Entity) -> bool {
    world.get::<ConversationSession>(player).is_some()
}

pub type Sessions = QueryState<(Entity, &'static ConversationSession)>;

/// Everyone a player talks with: whoever the conversation is with, and whoever else says its
/// lines.
pub fn counterparts<'a>(
    sessions: impl Iterator<Item = (Entity, &'a ConversationSession)>,
) -> Vec<Entity> {
    sessions
        .flat_map(|(_, session)| session.with.into_iter().chain(session.bystanders.clone()))
        .collect()
}

/// The players whose conversation is with `whom`.
pub fn talking_with<'a>(
    sessions: impl Iterator<Item = (Entity, &'a ConversationSession)>,
    whom: Entity,
) -> Vec<Entity> {
    sessions
        .filter(|(_, session)| session.with == Some(whom))
        .map(|(player, _)| player)
        .collect()
}

/// Everyone in a conversation: each player talking and everyone they talk with.
pub fn parties<'a>(
    sessions: impl Iterator<Item = (Entity, &'a ConversationSession)>,
) -> Vec<Entity> {
    sessions
        .flat_map(|(player, session)| {
            [player]
                .into_iter()
                .chain(session.with)
                .chain(session.bystanders.clone())
        })
        .collect()
}

/// Who each one in a conversation turns to, as (who, to whom): a player and whoever they talk
/// with to each other, and whoever else says its lines to the player.
pub fn turned<'a>(
    sessions: impl Iterator<Item = (Entity, &'a ConversationSession)>,
) -> Vec<(Entity, Entity)> {
    sessions
        .flat_map(|(player, session)| {
            session
                .with
                .map(|with| (player, with))
                .into_iter()
                .chain(session.with.map(|with| (with, player)))
                .chain(session.bystanders.iter().map(move |&other| (other, player)))
        })
        .collect()
}

pub fn flow_of(world: &World, player: Entity) -> Option<FlowKey> {
    world
        .get::<ConversationSession>(player)
        .map(|session| session.flow)
}

pub fn counterpart_of(world: &World, player: Entity) -> Option<Entity> {
    world
        .get::<ConversationSession>(player)
        .and_then(|session| session.with)
}

pub fn requests(world: &mut World) {
    player_requests::<ConversationRequest>(
        world,
        RequestNeeds::Nothing,
        |world, player, request| {
            match request {
                ConversationRequest::Pick { step, choice } => pick(world, player, step, choice),
                ConversationRequest::Leave { step } => {
                    if world
                        .get::<ConversationSession>(player)
                        .is_some_and(|session| session.step == step)
                    {
                        leave(world, player);
                    }
                }
            }
            Ok(())
        },
    );
}

pub fn hold(world: &mut World, sessions: &mut QueryState<Entity, With<ConversationSession>>) {
    let players: Vec<Entity> = sessions.iter(world).collect();
    for player in players {
        if let Some(reason) = broken(world, player) {
            leave(world, player);
            tell_ended_by(world, player, reason);
        }
    }
}

pub fn refresh(world: &mut World, sessions: &mut QueryState<Entity, With<ConversationSession>>) {
    let players: Vec<Entity> = sessions.iter(world).collect();
    for player in players {
        let Some(session) = world.get::<ConversationSession>(player) else {
            continue;
        };
        let flow = session.flow;
        let choices: Vec<(usize, usize)> = session
            .offers
            .iter()
            .enumerate()
            .filter_map(|(index, offer)| match offer.pick {
                Pick::Choice { index: choice, .. } => Some((index, choice)),
                Pick::Card(_) => None,
            })
            .collect();
        for (index, choice) in choices {
            let locked = script::run::choice_state(world, flow, choice) == ChoiceState::Locked;
            if let Some(mut session) = world.get_mut::<ConversationSession>(player) {
                session.offers[index].view.locked = locked;
            }
        }
        refresh_view(world, player);
    }
}

pub fn speaker_name(world: &World, player: Entity, who: Speaker) -> Option<String> {
    let content = world.resource::<Content>();
    match who {
        Speaker::Npc(npc) => Some(npc.get(content).name.to_owned()),
        Speaker::Object => counterpart_of(world, player)
            .and_then(|with| world.get::<Name>(with))
            .map(|name| name.name.clone()),
        Speaker::Narrator | Speaker::Character => None,
    }
}

#[derive(Component)]
pub struct ConversationSession {
    step: WindowStep,
    flow: FlowKey,
    node: String,
    with: Option<Entity>,
    /// Whoever says the lines on show beside the one the conversation is with.
    bystanders: Vec<Entity>,
    camera: DialogueCamera,
    tether: Option<Tether>,
    lines: Vec<SpokenLine>,
    offers: Vec<Offer>,
    panel: Option<ConversationPanel>,
    on_leave: Answer,
    answered: bool,
    refused: Option<RefusedPick>,
    refusals: u32,
    remark: Option<Remark>,
}

struct Offer {
    view: ChoiceView,
    pick: Pick,
}

#[derive(Clone)]
enum Pick {
    Choice {
        index: usize,
        requires: Option<Expr>,
        costs: Vec<ItemStack>,
    },
    Card(CardPick),
}

/// The npcs in sight of `player` that say `lines` beside the one the conversation is with: of each
/// kind that speaks, the nearest.
fn bystanders(world: &mut World, player: Entity, lines: &[SpokenLine]) -> Vec<Entity> {
    let Some(at) = world.get::<Position>(player).map(|position| position.pos) else {
        return Vec::new();
    };
    let with = counterpart_of(world, player);
    let sight = visibility::sight(world);
    let mut speakers: Vec<_> = lines
        .iter()
        .filter_map(|line| match line.by {
            Speaker::Npc(npc) => Some(npc),
            _ => None,
        })
        .filter(|&npc| {
            with.and_then(|with| world.get::<Npc>(with))
                .is_none_or(|with| with.def != npc)
        })
        .collect();
    speakers.sort_unstable();
    speakers.dedup();
    let bodies: Vec<(Entity, &Npc, &Position)> = world
        .query::<(Entity, &Npc, &Position)>()
        .iter(world)
        .collect();
    speakers
        .into_iter()
        .filter_map(|npc| {
            bodies
                .iter()
                .filter(|(body, seen, position)| {
                    seen.def == npc
                        && position.pos.distance(at) <= sight
                        && !stat::is_dead(world, *body)
                })
                .min_by(|(.., a), (.., b)| a.pos.distance(at).0.total_cmp(&b.pos.distance(at).0))
                .map(|(body, ..)| *body)
        })
        .collect()
}

fn begin(world: &mut World, flow: FlowKey, subject: Entity) -> bool {
    if let Some(session) = world.get::<ConversationSession>(subject) {
        if session.flow == flow {
            return true;
        }
        let old = session.flow;
        close_for(world, subject);
        world.resource_mut::<Instances>().answer(old, Answer::Left);
    }
    if stat::is_dead(world, subject) {
        return false;
    }
    let with = flow.owner.entity();
    let reach = with
        .and_then(|with| world.get::<Interactive>(with))
        .map_or_else(|| visibility::sight(world), |interactive| interactive.reach);
    let tether = with.and_then(|to| Tether::around(world, subject, to, reach));
    reach::forget(world, subject);
    let step = world.resource_mut::<WindowSteps>().deal();
    world.entity_mut(subject).insert((
        ConversationSession {
            step,
            flow,
            node: String::new(),
            with,
            bystanders: Vec::new(),
            camera: DialogueCamera::default(),
            tether,
            lines: Vec::new(),
            offers: Vec::new(),
            panel: None,
            on_leave: Answer::Left,
            answered: false,
            refused: None,
            refusals: 0,
            remark: None,
        },
        CommandLock,
    ));
    let name = with
        .and_then(|with| world.get::<Name>(with))
        .map(|name| name.name.clone());
    history::record(
        world,
        subject,
        HistoryEntry::of(HistoryTopic::Talk, LineText::default())
            .by(name)
            .mark(Some(HistoryMark::Began)),
    );
    true
}

/// Ends the conversation `player` is in, if any, telling them `reason`: a blow landing on them,
/// which no talk survives.
pub fn interrupt(world: &mut World, player: Entity, reason: &str) {
    if world.get::<ConversationSession>(player).is_none() {
        return;
    }
    leave(world, player);
    tell_ended(world, player, reason);
}

/// Closes `player`'s conversation without telling its flow: for the flow's own steps, which go on
/// from it themselves. Anything else that takes a player out of a conversation [`leave`]s it.
pub fn close_for(world: &mut World, player: Entity) {
    if let Some(session) = world.entity_mut(player).take::<ConversationSession>() {
        world.resource_mut::<Instances>().box_closed(session.flow);
    }
    world
        .entity_mut(player)
        .remove::<(Conversation, CommandLock)>();
}

/// Takes `player` out of their conversation as leaving it does, telling its flow they left, so
/// the one they talked to is free to talk with them again.
pub fn leave(world: &mut World, player: Entity) {
    let Some(session) = world.get::<ConversationSession>(player) else {
        return;
    };
    let (flow, answer) = (session.flow, session.on_leave.clone());
    close_for(world, player);
    world.resource_mut::<Instances>().answer(flow, answer);
}

#[derive(Clone, Copy)]
enum Ending {
    YouDied,
    Gone,
    Hostile,
    OutOfReach,
}

impl Ending {
    fn said(self, words: &DialogueMessages) -> &str {
        match self {
            Ending::YouDied => words.ended_you_died(),
            Ending::Gone => words.ended_gone(),
            Ending::Hostile => words.ended_hostile(),
            Ending::OutOfReach => words.ended_out_of_reach(),
        }
    }
}

fn tell_ended_by(world: &mut World, player: Entity, ending: Ending) {
    let words = &messages::of(world.resource::<Content>()).dialogue;
    let reason = ending.said(words).to_owned();
    tell_ended(world, player, &reason);
}

fn tell_ended(world: &mut World, player: Entity, reason: &str) {
    let told = messages::of(world.resource::<Content>())
        .dialogue
        .ended(reason);
    notification::notify(
        world,
        player,
        None,
        Notification::new(
            NotificationKind::Error {
                sfx: Some(InterfaceSound::UiClose.id(world.resource::<Content>())),
            },
            LineText::plain(told),
        ),
    );
}

fn record_line(world: &mut World, player: Entity, line: &SpokenLine) {
    let by = speaker_name(world, player, line.by);
    history::record(
        world,
        player,
        HistoryEntry::of(HistoryTopic::Talk, line.text.clone()).by(by),
    );
}

fn choice_view(world: &World, player: Entity, choice: &ChoiceOffer) -> ChoiceView {
    let inventory = world.get::<Inventory>(player);
    let have = |item| inventory.map_or(0, |inventory| inventory.count(item));
    let mut chips = Vec::new();
    if choice.reveal.contains(&ChoiceReveal::Needs)
        && let Some(requires) = choice.requires
    {
        chips.extend(ChoiceChip::needs(world, player, requires));
    }
    let items = choice
        .leads
        .iter()
        .find_map(|effect| effect.downcast_ref::<Items>());
    if let Some(items) = items {
        if choice.reveal.contains(&ChoiceReveal::Costs) {
            for stack in items.named_take() {
                chips.push(ChoiceChip::Pays {
                    item: stack.item,
                    count: stack.count,
                    have: have(stack.item),
                });
            }
        }
        if choice.reveal.contains(&ChoiceReveal::Gains) {
            for stack in items.named_give() {
                chips.push(ChoiceChip::Gets {
                    item: stack.item,
                    count: stack.count,
                });
            }
        }
    }
    ChoiceView {
        label: choice
            .label
            .downcast_ref::<ScriptText>()
            .expect("a choice is labelled with a text")
            .said(&choice.label_values),
        tag: ChoiceTag::Dialogue,
        icon: None,
        chips,
        locked: choice.locked,
        warn: choice.warn.map(str::to_owned),
    }
}

fn refresh_view(world: &mut World, player: Entity) {
    let Some(session) = world.get::<ConversationSession>(player) else {
        return;
    };
    let view = Conversation {
        step: session.step,
        node: session.node.clone(),
        with: session.with,
        camera: session.camera,
        lines: session.lines.clone(),
        choices: session
            .offers
            .iter()
            .map(|offer| offer.view.clone())
            .collect(),
        panel: session.panel,
        refused: session.refused.clone(),
        remark: session.remark.clone(),
    };
    if world.get::<Conversation>(player) != Some(&view) {
        world.entity_mut(player).insert(view);
    }
}

fn pick(world: &mut World, player: Entity, step: WindowStep, choice: u32) {
    let Some(session) = world.get::<ConversationSession>(player) else {
        return;
    };
    if session.step != step || session.answered {
        return;
    }
    let Some(offer) = session.offers.get(choice as usize) else {
        return;
    };
    let flow = session.flow;
    let label = offer.view.label.clone();
    let picked = offer.pick.clone();
    if let Some(reason) = broken(world, player) {
        leave(world, player);
        tell_ended_by(world, player, reason);
        return;
    }
    let said = HistoryEntry::of(HistoryTopic::Talk, label)
        .by(world.get::<Name>(player).map(|name| name.name.clone()))
        .mark(Some(HistoryMark::You));
    history::record(world, player, said);
    let answer = match picked {
        Pick::Choice {
            index,
            requires,
            costs,
        } => match script::run::choice_state(world, flow, index) {
            ChoiceState::Open => affordable(world, player, &costs).map(|()| Answer::Pick(index)),
            ChoiceState::Locked => Err(unmet(world, player, requires.as_ref())),
            ChoiceState::Gone => Err(LineText::plain(
                messages::of(world.resource::<Content>())
                    .dialogue
                    .no_longer(),
            )),
        },
        Pick::Card(card) => card(world, player),
    };
    match answer {
        Ok(answer) => {
            if let Some(mut session) = world.get_mut::<ConversationSession>(player) {
                session.answered = true;
            }
            world.resource_mut::<Instances>().answer(flow, answer);
        }
        Err(reason) => refuse(world, player, choice, reason),
    }
}

fn revealed_costs(choice: &ChoiceOffer) -> Vec<ItemStack> {
    if !choice.reveal.contains(&ChoiceReveal::Costs) {
        return Vec::new();
    }
    choice
        .leads
        .iter()
        .find_map(|effect| effect.downcast_ref::<Items>())
        .map(Items::named_take)
        .unwrap_or_default()
}

fn affordable(world: &World, player: Entity, costs: &[ItemStack]) -> Result<(), LineText> {
    if costs.is_empty() {
        return Ok(());
    }
    let content = world.resource::<Content>();
    Inventory::of(world, player)
        .exchange(content, costs, &[])
        .map_err(|refusal| refusal.line(content))
}

fn unmet(world: &World, player: Entity, requires: Option<&Expr>) -> LineText {
    let words = &messages::of(world.resource::<Content>()).dialogue;
    requirement::first_unmet(world, player, requires).map_or_else(
        || LineText::plain(words.locked()),
        |unmet| words.needs(unmet),
    )
}

fn refuse(world: &mut World, player: Entity, choice: u32, reason: LineText) {
    notification::error(world, player, reason);
    if let Some(mut session) = world.get_mut::<ConversationSession>(player) {
        session.refusals += 1;
        session.refused = Some(RefusedPick {
            nth: session.refusals,
            choice,
        });
    }
    refresh_view(world, player);
}

pub(crate) fn talking(world: &World, player: Entity) -> Option<AttentionId> {
    in_conversation(world, player).then_some(AttentionMark::Talking.id())
}

fn broken(world: &World, player: Entity) -> Option<Ending> {
    let session = world.get::<ConversationSession>(player)?;
    let lapse = reach::lapse(world, player, session.tether.as_ref());
    if lapse == Some(Lapse::Fell) {
        return Some(Ending::YouDied);
    }
    if let Some(with) = session.with {
        if world.get_entity(with).is_err() || stat::is_dead(world, with) {
            return Some(Ending::Gone);
        }
        if world.get::<Attitude>(with) == Some(&Attitude::Hostile) {
            return Some(Ending::Hostile);
        }
    }
    lapse.map(|_| Ending::OutOfReach)
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    vocabulary
        .line::<ScriptLine>()
        .label::<ScriptText>()
        .effect::<Aside>("aside")
        .dialogue(DialogueHost { show, close });
}
