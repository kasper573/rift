//! Actors of one world drawn by another: what the client is told of an actor, taken from the
//! world it lives in and laid on a body of the world that draws it.

use bevy::ecs::world::EntityWorldMut;
use bevy::prelude::*;
use bevy_replication::ToClient;

use super::held::{HandsAtWork, Held, ScriptedStance, Wielded};
use super::render::{self, RenderActor};
use super::{Actor, Appearance, Hitbox, Hurt, Playing};
use crate::core::audio::playback::{PlaySfx, SfxId};
use crate::core::content::Content;
use crate::core::interpolate::Interpolate;
use crate::core::render::Animator;
use crate::core::render::world::BodiesOnJoints;
use crate::core::time::WallClock;
use crate::systems::area::AreaTag;
use crate::systems::equipment::Equipment;
use crate::systems::mount::{self, Riding};
use crate::systems::movement::displace::{self, Displacement};
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::notification::{NotificationSent, SoundPlayed};

/// What a world needs to pose the actors laid in it, which [`draw`] does.
pub struct MirrorPlugin;

impl Plugin for MirrorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Animator>()
            .add_observer(render::adopt_character)
            .add_systems(
                PostUpdate,
                mount::render::seat
                    .in_set(BodiesOnJoints)
                    .run_if(resource_exists::<Content>),
            );
    }
}

/// An actor as it stands at one moment of its world.
#[derive(Clone)]
pub struct ActorShown {
    pub actor: Actor,
    pub appearance: Appearance,
    pub position: Position,
    pub hitbox: Hitbox,
    pub area: AreaTag,
    hurt: Option<Hurt>,
    playing: Option<Playing>,
    equipment: Option<Equipment>,
    held: Option<Held>,
    at_work: Option<HandsAtWork>,
    wielded: Option<Wielded>,
    stance: Option<ScriptedStance>,
    riding: Option<Riding>,
    displacement: Option<Displacement>,
}

impl ActorShown {
    pub fn of(world: &World, actor: Entity) -> Option<ActorShown> {
        let actor = world.get_entity(actor).ok()?;
        Some(ActorShown {
            actor: actor.get::<Actor>()?.clone(),
            appearance: actor.get::<Appearance>()?.clone(),
            position: actor.get::<Position>()?.clone(),
            hitbox: *actor.get::<Hitbox>()?,
            area: actor.get::<AreaTag>()?.clone(),
            hurt: actor.get().copied(),
            playing: actor.get().cloned(),
            equipment: actor.get().cloned(),
            held: actor.get().cloned(),
            at_work: actor.get().copied(),
            wielded: actor.get().copied(),
            stance: actor.get().copied(),
            riding: actor.get().copied(),
            displacement: actor.get().copied(),
        })
    }

    /// Has the entity `onto` of `world` be this actor, `into` of the way there from how `was`
    /// had it.
    pub fn lay(&self, was: &ActorShown, into: f32, world: &mut World, onto: Entity) {
        let jumped = RenderPosition::jumps(&was.position) != RenderPosition::jumps(&self.position);
        let (from, to) = (
            RenderPosition::sample(&was.position),
            RenderPosition::sample(&self.position),
        );
        let at = if jumped {
            to
        } else {
            from.interpolate(&to, into)
        };
        let mut onto = world.entity_mut(onto);
        onto.insert((
            self.actor.clone(),
            self.appearance.clone(),
            self.hitbox,
            self.area.clone(),
            RenderActor::sample(&self.actor),
            at,
        ));
        set(&mut onto, self.hurt);
        set(&mut onto, self.playing.clone());
        set(&mut onto, self.equipment.clone());
        set(&mut onto, self.held.clone());
        set(&mut onto, self.at_work);
        set(&mut onto, self.wielded);
        set(&mut onto, self.stance);
        set(&mut onto, self.riding);
        set(&mut onto, self.displacement);
    }
}

fn set<C: Component>(entity: &mut EntityWorldMut, component: Option<C>) {
    match component {
        Some(component) => entity.insert(component),
        None => entity.remove::<C>(),
    };
}

/// Stands and poses the bodies of every actor laid in `world`, as the client does each frame, and
/// gives what they sound doing so.
pub fn draw(world: &mut World) -> Vec<PlaySfx> {
    displace::draw(world);
    mount::render::carry(world);
    mount::render::ride(world);
    mount::render::stand_beside_riders(world);
    render::hover(world);
    render::dress(world);
    let sounds = render::posed(world);
    render::hang(world);
    sounds
}

/// What the server tells one of its clients, kept from the tick that sent it until it is taken.
#[derive(Resource)]
struct Overheard {
    client: Entity,
    told: Vec<NotificationSent>,
    sounds: Vec<SoundPlayed>,
}

/// Has the server's world `world` keep what it tells the client `client` for [`overheard`].
pub fn overhear(world: &mut World, client: Entity) {
    world.insert_resource(Overheard {
        client,
        told: Vec::new(),
        sounds: Vec::new(),
    });
    // What a tick sends is taken off its messages as the tick ends.
    world
        .resource_mut::<Schedules>()
        .add_systems(SpawnScene, hear);
}

fn hear(
    mut overheard: ResMut<Overheard>,
    mut sent: MessageReader<ToClient<NotificationSent>>,
    mut played: MessageReader<ToClient<SoundPlayed>>,
) {
    let client = overheard.client;
    let told = sent.read().filter(|sent| sent.client == client);
    overheard.told.extend(told.map(|sent| sent.message.clone()));
    let sounds = played.read().filter(|sent| sent.client == client);
    overheard.sounds.extend(sounds.map(|sent| sent.message));
}

/// What was told since this was last asked.
pub fn overheard(world: &mut World) -> Vec<NotificationSent> {
    world
        .get_resource_mut::<Overheard>()
        .map(|mut overheard| std::mem::take(&mut overheard.told))
        .unwrap_or_default()
}

pub fn overheard_sounds(world: &mut World) -> Vec<SfxId> {
    let now = world.resource::<WallClock>().now;
    let Some(mut overheard) = world.get_resource_mut::<Overheard>() else {
        return Vec::new();
    };
    let due = overheard.sounds.extract_if(.., |sound| sound.sounds <= now);
    due.map(|sound| sound.sfx).collect()
}
