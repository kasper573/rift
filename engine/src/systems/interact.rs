use std::sync::Arc;

use bevy_app::App;
use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::IntoStaticStr;

use crate::core::content::id::nearest;
use crate::core::content::{
    Content, ContentProblem, GameText, Loading, RowCheck, SchemaMark, serial,
};
use crate::core::render::Pointed;
use crate::core::script::steps::triggers;
use crate::core::script::{
    EventDef, EventKind, HandedOn, Instances, Procedure, RunnerKind, Says, ScriptEvent, Vocabulary,
};
use crate::core::script::{Scripts, owner_site};
use crate::core::units::Meters;
use crate::systems::area::OBJECT_RUNNER;
use crate::systems::area::script::owner_of;
use crate::systems::attention::{AttentionId, AttentionMark, Marks};
use crate::systems::combat::Attitude;
use crate::systems::interface::CursorShape;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{player_requests, session};
use crate::systems::reach::{self, Pursuit, ReachAct, ReachTarget};
use crate::systems::status::Attempt;
use crate::systems::{GameSettings, ReachSettings, actor, dialogue, stat, visibility};

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;

    use bevy_replication::AppReplicationExt;
    app.replicate::<Interactive>()
        .add_mapped_client_message::<InteractRequest>();
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Talk,
    Use,
    Open,
    Read,
}

/// How a thing is used, as the hint over it words it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UseVerb {
    #[default]
    Use,
    Open,
    Read,
}

impl From<UseVerb> for Verb {
    fn from(verb: UseVerb) -> Verb {
        match verb {
            UseVerb::Use => Verb::Use,
            UseVerb::Open => Verb::Open,
            UseVerb::Read => Verb::Read,
        }
    }
}

/// How a thing is used and what is read over it. What then happens is for what it does to say.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ThingUse {
    /// What players read over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no title over it"))]
    pub title: Option<GameText>,
    /// The word of the hint that says how to use it.
    #[schemars(extend("default" = UseVerb::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub verb: UseVerb,
    /// From how far it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as the game says"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub reach: Option<Meters>,
    /// The marks that hang over it for whoever may use it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("no mark over it"))]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub marks: Vec<AttentionId>,
    /// Whether its title always hangs over it, on a plate.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub plate: bool,
}

impl ThingUse {
    /// One that is only read, `title` over it.
    pub fn titled(title: GameText) -> ThingUse {
        ThingUse {
            title: Some(title),
            ..ThingUse::default()
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if let Some(title) = &self.title {
            cx.text(format!("{pointer}/title"), title, 1, 60);
        }
        if let Some(reach) = self.reach {
            cx.at_least(format!("{pointer}/reach"), reach.0, 0.0, "meters");
        }
        if self.plate && self.title.is_none() {
            cx.error(
                format!("{pointer}/plate"),
                "nameplate without a title",
                "a plate with nothing on it",
                "a title to hang on it",
            );
        }
    }

    /// How it is used in the game of `content`, where one of `procedures`, its scripts, answers.
    pub fn answered(
        &self,
        content: &Content,
        procedures: &[Arc<Procedure>],
    ) -> Option<Interactive> {
        answers(procedures).next()?;
        Some(Interactive {
            verb: self.verb.into(),
            reach: self.reach.unwrap_or(reaches(content).to_use),
        })
    }
}

/// The marks that hang over a thing standing in the world, as its use has them.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct UseMarks(pub Vec<AttentionId>);

impl Verb {
    pub fn label(self) -> &'static str {
        self.into()
    }

    pub fn cursor(self) -> CursorShape {
        match self {
            Verb::Talk => CursorShape::Talk,
            Verb::Use => CursorShape::Use,
            Verb::Open => CursorShape::Open,
            Verb::Read => CursorShape::Read,
        }
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Interactive {
    pub verb: Verb,
    pub reach: Meters,
}

impl Interactive {
    /// How whoever talks through `procedures` is reached, where one of them answers: as the first
    /// that does says, else as the game of `content` says of talking.
    pub fn of(content: &Content, procedures: &[Arc<Procedure>]) -> Option<Interactive> {
        answers(procedures).next().map(|event| Interactive {
            verb: event.verb.unwrap_or(Verb::Talk),
            reach: event.reach.unwrap_or(reaches(content).talk),
        })
    }
}

/// Every answer to being interacted with among `procedures`.
fn answers(procedures: &[Arc<Procedure>]) -> impl Iterator<Item = &Interacted> {
    procedures
        .iter()
        .flat_map(|procedure| procedure.entry(EventKind::of::<Interacted>()))
        .filter_map(|(_, event)| event.downcast_ref::<Interacted>())
}

/// How close one must be to talk and to use a thing, as the settings of `content` say: right beside
/// it in content with none.
fn reaches(content: &Content) -> ReachSettings {
    let beside = ReachSettings {
        talk: Meters(0.0),
        to_use: Meters(0.0),
    };
    content
        .try_built::<GameSettings>()
        .map_or(beside, |settings| settings.reach)
}

#[derive(
    JsonSchema, Message, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq,
)]
pub struct InteractRequest {
    #[entities]
    #[schemars(with = "u64")]
    pub target: Entity,
}

pub fn interaction_of(world: &World, target: Entity) -> Option<Interactive> {
    let interactive = *world.get::<Interactive>(target)?;
    (world.get::<Attitude>(target) != Some(&Attitude::Hostile)).then_some(interactive)
}

pub fn interactable_at(world: &mut World, pointed: &Pointed) -> Option<Entity> {
    let me = session::my_character(world).map(|entity| entity.id());
    actor::target_at(world, pointed, me, |world, entity| {
        interaction_of(world, entity).is_some()
    })
}

pub fn interact_request(world: &mut World) {
    player_requests::<InteractRequest>(
        world,
        RequestNeeds::Free(Attempt::Interact),
        |world, player, request| {
            let target = request.target;
            if stat::stands(world, target)
                && interaction_of(world, target).is_some()
                && visibility::in_sight(world, player, target)
            {
                reach::intend(
                    world,
                    player,
                    ReachTarget::Actor(target),
                    ReachAct::Interact,
                );
            }
            Ok(())
        },
    );
}

pub fn interactions(world: &mut World, intents: &mut reach::Intents) {
    for (player, target) in reach::intending(world, intents, ReachAct::Interact) {
        let Some(interaction) = interaction_of(world, target) else {
            reach::forget(world, player);
            continue;
        };
        match reach::pursue(world, player, interaction.reach) {
            Pursuit::Approaching => {}
            Pursuit::Lost => reach::forget(world, player),
            Pursuit::Arrived => {
                reach::forget(world, player);
                respond(world, player, target);
            }
        }
    }
}

fn respond(world: &mut World, player: Entity, target: Entity) {
    let Some(owner) = owner_of(world, target) else {
        return;
    };
    if dialogue::counterpart_of(world, player).is_some_and(|with| with != target) {
        dialogue::leave(world, player);
    }
    world.resource_mut::<Instances>().raise(
        owner,
        EventKind::of::<Interacted>(),
        Some(player),
        Vec::new(),
        |_: &ScriptEvent| true,
    );
}

pub(crate) fn marks(
    world: &World,
    target: Entity,
    viewers: &[Entity],
    out: &mut dyn FnMut(Entity, AttentionId),
) {
    let Some(owner) = owner_of(world, target) else {
        return;
    };
    let instances = world.resource::<Instances>();
    if !instances.answers(owner, EventKind::of::<Interacted>())
        || interaction_of(world, target).is_none()
    {
        return;
    }
    let own = world.get::<UseMarks>(target);
    let mut shown = own.is_some_and(|marks| !marks.0.is_empty());
    let mut news = false;
    for event in instances
        .entries(owner, EventKind::of::<Interacted>())
        .filter_map(|event| event.downcast_ref::<Interacted>())
    {
        shown |= !event.marks.is_empty();
        news |= event.news;
    }
    if !shown && !news {
        return;
    }
    let marks = world.resource::<Content>().built::<Marks>();
    let news_mark = AttentionMark::News.id();
    for &player in viewers {
        for mark in own.into_iter().flat_map(|marks| &marks.0) {
            out(player, *mark);
        }
        for event in instances
            .entries(owner, EventKind::of::<Interacted>())
            .filter_map(|event| event.downcast_ref::<Interacted>())
        {
            for mark in event.marks.iter().filter_map(|word| marks.named(&word.0)) {
                out(player, mark);
            }
        }
        let unheard = news
            && instances
                .next_dialogue(world, owner, EventKind::of::<Interacted>(), player)
                .iter()
                .any(|(script, node)| !dialogue::heard(world, player, script, node));
        if unheard {
            out(player, news_mark);
        }
    }
}

/// The word of one of the marks the game's settings hold.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(transparent)]
#[schemars(transform = SchemaMark::Attention.with(true))]
pub struct MarkWord(pub String);

/// A player used the owner: talked to it, opened it, read it.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug, Default)]
pub struct Interacted {
    /// How an npc is spoken to. A thing's own use says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("talked to"))]
    pub verb: Option<Verb>,
    /// From how far an npc is spoken to. A thing's own use says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as the game says"))]
    pub reach: Option<Meters>,
    /// The marks that hang over an npc, each a word of the engine's marks or of the game's own. A
    /// thing's own use says them.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<MarkWord>,
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub news: bool,
}

impl EventDef for Interacted {
    fn owners(&self) -> &'static [RunnerKind] {
        &[OBJECT_RUNNER, NPC_RUNNER]
    }
}

triggers! {
    WhenTalkedTo {
        verb: Option<Verb>,
        reach: Option<Meters>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        marks: Vec<MarkWord>,
        news: Option<bool>,
    }
        of &[NPC_RUNNER],
        answers |held, _owner| Ok(ScriptEvent::new(Interacted {
            verb: held.verb,
            reach: held.reach,
            marks: held.marks.clone(),
            news: held.news.unwrap_or(false),
        })),
        hands on |_owner| vec![HandedOn::subject("player").always()];
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .event::<Interacted>("interacted")
        .trigger::<WhenTalkedTo>(
            "when_talked_to",
            Says::new(
                "When talked to",
                "A player talks to the creature.",
                "When talked to< · within {reach:m}>",
            ),
        );
}

/// A thing is used as its own use says, so a script of one that answers says none of it, and one no
/// use is said of is never used.
pub fn check_used(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    for heard in scripts.hearing::<Interacted>() {
        if heard.row.kind == NPC_RUNNER {
            continue;
        }
        let event = heard.event;
        let says = event.verb.is_some() || event.reach.is_some() || !event.marks.is_empty();
        if says {
            let site = owner_site(&content, heard.row);
            loading.json_error(
                &site.file,
                &site.pointer(&content),
                ContentProblem::new(
                    "a use said twice",
                    heard.label.to_owned(),
                    "a trigger that leaves the verb, the reach and the marks to the thing's own use",
                ),
            );
        }
    }
}

/// Refuses a mark shown over whoever may be interacted with that the settings don't hold.
pub fn check_marked(loading: &mut Loading) {
    let content = loading.content();
    let Some(marks) = content.try_built::<Marks>() else {
        return;
    };
    for heard in content.built::<Scripts>().hearing::<Interacted>() {
        for word in &heard.event.marks {
            if marks.named(&word.0).is_some() {
                continue;
            }
            let site = owner_site(&content, heard.row);
            loading.json_error(
                &site.file,
                &site.pointer(&content),
                ContentProblem::new(
                    "unknown mark",
                    format!("{} in {}", word.0, heard.label),
                    "a mark of the settings, the engine's or the game's own",
                )
                .near(nearest(marks.words(), &word.0)),
            );
        }
    }
}
