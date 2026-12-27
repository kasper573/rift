pub mod wheel;

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentFile, ContentId, FileShape, GameText, ImageRef, Loading, NameForms,
    NamedContent, RowCheck, SchemaMark,
};
use crate::core::text::LineText;
use crate::systems::actor::body;
use crate::systems::actor::model::Declared;
use crate::systems::actor::skeleton::{GestureName, PlayName};
use crate::systems::actor::{
    Action, Actor, ActorModel, Appearance, Motion, Playing, Pose, held, playing,
};
use crate::systems::messages::{self, messages};
use crate::systems::player::RequestNeeds;
use crate::systems::player::{PlayedBy, player_requests};
use crate::systems::{movement, reach};

pub type EmoteId = ContentId<EmoteRow>;

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;
    app.add_client_message::<EmoteRequest>();
}

/// Something a player has their character do on a whim, picked off the wheel of emotes: a gesture
/// made once, or a resting pose held until the character moves or does anything else. A character
/// is offered the emotes its body plays something for.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmoteRow {
    /// What a player reads.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The picture that stands for it on the wheel.
    #[schemars(title = "Picture")]
    pub icon: ImageRef,
    /// What the character does. Sitting, resting and sleeping are held, anything else is made
    /// once.
    pub plays: PlayName,
}

/// What an emote has a character do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmoteMotion {
    /// A gesture made once.
    Gesture(GestureName),
    /// A pose taken and held; picked again while held, it is left.
    Pose(Pose),
}

impl EmoteRow {
    pub fn does(&self) -> EmoteMotion {
        match self.plays.as_str() {
            body::SIT => EmoteMotion::Pose(Pose::Sit),
            body::REST => EmoteMotion::Pose(Pose::Rest),
            body::SLEEP => EmoteMotion::Pose(Pose::Sleep),
            gesture => EmoteMotion::Gesture(GestureName::new(gesture)),
        }
    }
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct EmoteRequest {
    pub emote: EmoteId,
}

pub fn requests(world: &mut World) {
    player_requests::<EmoteRequest>(world, RequestNeeds::Command, |world, player, request| {
        perform(world, player, request.emote)
    });
}

/// Has an actor do an emote where it stands, stopping its walk and whatever it was reaching
/// for: a gesture from standing, a pose taken, or left when it is the one held.
pub fn perform(world: &mut World, actor: Entity, emote: EmoteId) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    let def = emote.get(&content);
    if !offered(world, actor, def) {
        return Err(messages::of(&content).emote.cannot(&def.name).into());
    }
    reach::drop_intent(world, actor);
    movement::halt(world, actor);
    match &def.does() {
        EmoteMotion::Gesture(gesture) => {
            if let Some(mut standing) = world.get_mut::<Actor>(actor) {
                standing.pose = Pose::Idle;
            }
            playing::play(world, actor, Motion::Gesture(gesture.clone()), None);
        }
        EmoteMotion::Pose(pose) => {
            let held = world.get::<Actor>(actor).map(|actor| actor.pose);
            let to = if held == Some(*pose) {
                Pose::Idle
            } else {
                *pose
            };
            playing::pose_to(world, actor, to);
        }
    }
    Ok(())
}

/// Whether an actor's body can do the emote: it plays something for the gesture, or for
/// holding the pose.
pub fn offered(world: &World, actor: Entity, emote: &EmoteRow) -> bool {
    match &emote.does() {
        EmoteMotion::Gesture(gesture) => {
            playing::plays(world, actor, &Motion::Gesture(gesture.clone()))
        }
        EmoteMotion::Pose(pose) => {
            let content = world.resource::<Content>();
            world.get::<Appearance>(actor).is_some_and(|appearance| {
                ActorModel::get(content, appearance.body)
                    .holds(held::stance_of(world, actor), *pose)
            })
        }
    }
}

/// Stands every player's character back up out of a pose once it does anything but hold it:
/// walks, reaches for something, talks, fights, or plays anything but the pose's own clips.
pub fn rise(world: &mut World, posed: &mut QueryState<(Entity, &Actor), With<PlayedBy>>) {
    let risen: Vec<Entity> = posed
        .iter(world)
        .filter(|(_, actor)| actor.pose != Pose::Idle)
        .filter(|(entity, actor)| {
            let busy = world.get::<Playing>(*entity).is_some_and(|playing| {
                !matches!(playing.motion, Motion::Begin(_) | Motion::End(_))
            });
            busy || actor.action != Action::Idle
                || movement::moving(world, *entity)
                || reach::current(world, *entity).is_some()
        })
        .map(|(entity, _)| entity)
        .collect();
    for entity in risen {
        if let Some(mut actor) = world.get_mut::<Actor>(entity) {
            actor.pose = Pose::Idle;
        }
    }
}

/// Every emote plays something some body does.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, emote) in loading.rows::<EmoteRow>(&content) {
        if let Some(problem) = Declared::problem(&content, &emote.plays) {
            loading.row_error(id, "/plays", problem);
        }
    }
}

impl ContentFile for EmoteRow {
    const TABLE: &'static str = "emotes";
    const ONE: &'static str = "emote";
    const SHAPE: FileShape = FileShape::Row;
    const ORDERED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 24);
    }
}

impl NamedContent for EmoteRow {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

messages! {
    /// What the game says of emotes.
    pub struct EmoteMessages {
        /// What the player is told doing an emote `{emote}` they can't do now.
        cannot(emote: Text),
    }
}
