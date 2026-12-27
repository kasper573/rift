use bevy_app::{App, Plugin, PreUpdate, Update};
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::common_conditions::resource_removed;
use bevy_replication::{ClientReplicationPlugin, ClientSystems, ServerLink};
use bevy_time::{Real, Time};

use super::{ClientId, PlayedBy, Welcome};
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::world::clouds::CloudDrift;
use crate::core::time::{self, DayClock, ServerClock, WallClock, WeatherClock};
use crate::core::timeline;
use crate::systems::chat::log::ChatLogPlugin;
use crate::systems::friend::search::FoundCharactersPlugin;
use crate::systems::history::HistoryBookPlugin;
use crate::systems::identity::{self, Lingering};
use crate::systems::mail::LetterTextsPlugin;
use crate::systems::stat;

/// The core of every client, with a window or none: its session with the server, the world the
/// server replicates to it and everything else the server tells it. A window only presents what
/// this holds.
pub struct ClientSessionPlugin;

impl Plugin for ClientSessionPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(ClientReplicationPlugin);
        crate::systems::protocol(app);
        app.add_plugins((
            identity::ClientIdentityPlugin,
            ChatLogPlugin,
            HistoryBookPlugin,
            LetterTextsPlugin,
            FoundCharactersPlugin,
        ));
        app.init_resource::<MyClient>()
            .init_resource::<ServerClock>()
            .init_resource::<DayClock>()
            .init_resource::<WeatherClock>()
            .init_resource::<MyCharacter>();
        app.add_systems(Update, (record_welcome, set_clock));
        app.add_systems(
            PreUpdate,
            (
                keep_time.before(WorldViewSystems),
                track_character
                    .in_set(WorldViewSystems)
                    .after(ClientSystems::Receive),
                forget_me.run_if(resource_removed::<ServerLink>),
            ),
        );
    }
}

#[derive(Resource, Default)]
pub struct MyClient(pub Option<ClientId>);

/// The character this client plays and sees the world through, once it stands in the world.
#[derive(Resource, Default)]
pub struct MyCharacter(pub Option<Entity>);

pub fn my_id(world: &World) -> Option<ClientId> {
    world.resource::<MyClient>().0
}

pub fn me(world: &World) -> Option<Entity> {
    world.resource::<MyCharacter>().0
}

pub fn my_character(world: &World) -> Option<EntityRef<'_>> {
    me(world).and_then(|character| world.get_entity(character).ok())
}

pub fn is_dead(world: &World) -> bool {
    my_character(world).is_some_and(|entity| stat::is_dead(world, entity.id()))
}

pub fn is_locked(world: &World) -> bool {
    my_character(world).is_some_and(|entity| super::commands_locked(world, entity.id()))
}

pub fn is_alive(world: &World) -> bool {
    my_character(world).is_some_and(|entity| !stat::is_dead(world, entity.id()))
}

fn set_clock(mut commands: Commands, mut welcomes: MessageReader<Welcome>) {
    if let Some(welcome) = welcomes.read().last() {
        commands.insert_resource(WallClock {
            now: welcome.day.now,
            reset: welcome.resets,
        });
    }
}

/// Keeps the clock the rules of the game read as the server has it.
fn keep_time(server: Res<ServerClock>, time: Res<Time<Real>>, clock: Option<ResMut<WallClock>>) {
    if let (Some(mut clock), Some(now)) = (clock, server.now(time::real_uptime(&time))) {
        clock.now = now;
    }
}

fn record_welcome(
    mut welcomes: MessageReader<Welcome>,
    time: Res<Time<Real>>,
    mut me: ResMut<MyClient>,
    mut clock: ResMut<ServerClock>,
    mut day: ResMut<DayClock>,
    mut weather: ResMut<WeatherClock>,
    mut clouds: Option<ResMut<CloudDrift>>,
) {
    for welcome in welcomes.read() {
        me.0 = Some(welcome.id);
        welcome
            .day
            .hear(time::real_uptime(&time), &mut clock, &mut day);
        weather.0 = welcome.weather;
        if let Some(clouds) = clouds.as_mut() {
            **clouds = CloudDrift::told(welcome.clouds.to_array().map(|axis| axis as f32).into());
        }
    }
}

fn track_character(
    me: Res<MyClient>,
    characters: Query<(Entity, &PlayedBy, Has<Lingering>)>,
    mut mine: ResMut<MyCharacter>,
) {
    // The stand-in of the character a world despawned is the client's only until the next
    // world's has come, and may linger on beside it as it fades.
    let my_character = me.0.and_then(|client| {
        characters
            .iter()
            .filter(|(_, owner, _)| owner.client == client)
            .min_by_key(|(_, _, lingering)| *lingering)
            .map(|(character, ..)| character)
    });
    if mine.0 != my_character {
        if my_character.is_some() {
            timeline::mark("character arrived");
        }
        mine.0 = my_character;
    }
}

fn forget_me(mut me: ResMut<MyClient>) {
    me.0 = None;
}
