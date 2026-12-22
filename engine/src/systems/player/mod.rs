pub mod bar;
pub mod characters;
pub mod errand;
pub mod headless;
pub mod names;
pub mod roster;
pub mod session;
pub mod sheet;
pub mod snapshot;
pub mod test_character;

use std::any::TypeId;
use std::collections::{BTreeMap, HashMap};

use bevy_app::App;
use bevy_ecs::bundle::Bundle;
use bevy_ecs::change_detection::Tick;
use bevy_ecs::lifecycle::HookContext;
use bevy_ecs::prelude::*;
use bevy_ecs::world::DeferredWorld;
use bevy_replication::Replicated;
use characters::SavedAs;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snapshot::{CharacterSnapshot, JoinAs, JoinOrigin, KeptAside, SavedCharacter};

use crate::core::content::{
    Content, ContentFile, ContentId, FolderReader, ModuleRule, ModuleSet, Nearby, RowCheck,
    Unreadable,
};
use crate::core::math::{Offset, Pos, Rng};
use crate::core::script::{EventKind, GlobalPlayerId, PlayerHost, Vocabulary};
use crate::core::text::LineText;
use crate::core::time::{DayClock, DayTold, TimeCourse, UnixMillis, WallClock, WeatherClock};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, MetersPerSec, PlaybackRate, Radians, Seconds, Storey};
use crate::systems::account::{AccountId, AccountIdentity};
use crate::systems::actor::preset::ModelPresetDef;
use crate::systems::actor::{Action, Actor, Appearance, ModelDef, Name, Pose};
use crate::systems::area::Place;
use crate::systems::area::object::Entered;
use crate::systems::area::transition::{self, Discovered};
use crate::systems::area::warp::Landing;
use crate::systems::area::weather::ServerSky;
use crate::systems::area::{self, AreaId, AreaTag};
use crate::systems::area_instance::AreaInstanceWorld;
use crate::systems::area_instance::InstanceCooldowns;
use crate::systems::class::{Class, ClassDef, ClassId};
use crate::systems::combat::{self, VitalRegen};
use crate::systems::command::CommandCooldowns;
use crate::systems::crafting::RecipeMasteries;
use crate::systems::dialogue::{self, Heard};
use crate::systems::equipment::Equipment;
use crate::systems::history::History;
use crate::systems::item::Inventory;
use crate::systems::memory::Memory;
use crate::systems::messages::{self, messages};
use crate::systems::mount;
use crate::systems::movement::{self, HeardMove, Position, Spot};
use crate::systems::quest::QuestLog;
use crate::systems::shop::{self, ShopLedger};
use crate::systems::skill::{BasicAttack, Cooldowns, Hotbar, Learned};
use crate::systems::stat::{self, Immortal, Stats};
use crate::systems::status::Attempt;
use crate::systems::status::{self, CarriedStatuses, Statuses};
use crate::systems::visibility;
use crate::systems::{
    GameSettings, WorldArea, area_instance, belongings, drain_requests, notification, reach,
    resource,
};

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;

    use bevy_replication::AppReplicationExt;

    app.replicate_once::<PlayedBy>()
        .replicate::<Away>()
        .replicate::<Xp>()
        .replicate_private::<CommandLock>()
        .replicate_private::<ArrivalHold>()
        .add_client_message::<JoinRequest>()
        .add_client_message::<RespawnRequest>()
        .add_client_message::<AreaDrawn>()
        .add_server_message::<Welcome>();
}

#[derive(
    Component,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Default,
)]
#[component(immutable, on_add = ClientId::connect, on_remove = ClientId::disconnect)]
pub struct ClientId(pub u32);

impl ClientId {
    fn connect(mut world: DeferredWorld, context: HookContext) {
        let Some(&client) = world.get::<ClientId>(context.entity) else {
            return;
        };
        if let Some(mut connected) = world.get_resource_mut::<Connected>() {
            connected.0.insert(client, context.entity);
        }
    }

    fn disconnect(mut world: DeferredWorld, context: HookContext) {
        let Some(&client) = world.get::<ClientId>(context.entity) else {
            return;
        };
        if let Some(mut connected) = world.get_resource_mut::<Connected>() {
            connected.0.remove(&client);
        }
    }
}

/// The clients connected to a server's world, playing a character or about to, each by its
/// connection: kept as connections come and go, so who is there is known without a look at the
/// world.
#[derive(Resource, Default)]
pub struct Connected(HashMap<ClientId, Entity>);

impl Connected {
    pub fn connection(&self, client: ClientId) -> Option<Entity> {
        self.0.get(&client).copied()
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PlayedBy {
    pub client: ClientId,
}

/// The account a character is played for. It stays with the character while no client plays it.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct CharacterAccount(pub AccountId);

/// A character whose player is gone. It stands in its world until `until`, as open to whatever
/// was after it as before, and does nothing of its own. A client of its account that connects
/// meanwhile plays it on.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Away {
    pub until: UnixMillis,
}

/// A character that left its world, for whoever runs the server's worlds to take: the client
/// that played it and, unless it stood in for the account's own, the account and the character
/// as it left.
pub struct Departure {
    pub client: ClientId,
    pub left: Option<SavedCharacter>,
}

/// The characters that left this world since the server's worlds last conferred.
#[derive(Resource, Default)]
pub struct Departures(pub Vec<Departure>);

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Xp {
    pub amount: u32,
}

impl Xp {
    pub fn gain(&mut self, amount: u32) {
        self.amount = self.amount.saturating_add(amount);
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandLock;

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ArrivalHold {
    /// Whether the client reported the place drawn.
    pub drawn: bool,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AreaDrawn;

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct JoinRequest;

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RespawnRequest;

#[derive(Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Welcome {
    pub id: ClientId,
    pub day: DayTold,
    pub weather: Option<TimeCourse<usize>>,
    pub clouds: Offset<Meters>,
}

pub type CharacterDefId = ContentId<CharacterDef>;

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct CharacterDef {
    /// The classes a new character may take, in the order a player is offered them.
    pub classes: Vec<ClassId>,
    pub stats: Stats,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<CharacterModule>,
}

impl ContentFile for CharacterDef {
    const TABLE: &'static str = "character";

    fn fresh(near: &Nearby) -> Result<CharacterDef, String> {
        Ok(CharacterDef {
            classes: vec![near.file()?],
            stats: Stats::default(),
            modules: Vec::new(),
        })
    }

    fn check(&self, check: &mut RowCheck) {
        check.count("/classes", self.classes.len(), 1, 16, "classes");
        self.stats.check_base("/stats", check);
    }
}

impl ModuleSet for CharacterDef {
    type Module = CharacterModule;

    fn modules(&self) -> &[CharacterModule] {
        &self.modules
    }

    fn modules_mut(&mut self) -> &mut Vec<CharacterModule> {
        &mut self.modules
    }

    fn rule(_: &CharacterModule) -> ModuleRule {
        ModuleRule::AtMostOne
    }
}

#[derive(JsonSchema, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CharacterModule {
    Regen(VitalRegen),
}

impl CharacterDef {
    /// The class a player is offered first.
    pub fn first_class(&self) -> ClassId {
        *self
            .classes
            .first()
            .expect("a character offers at least one class")
    }

    pub fn regen(&self) -> Option<VitalRegen> {
        self.modules
            .iter()
            .map(|module| match module {
                CharacterModule::Regen(regen) => *regen,
            })
            .next()
    }
}

pub fn def(content: &Content) -> &CharacterDef {
    content.built::<GameSettings>().character.get(content)
}

/// How tall the game's character stands: the height of the body they are hit in.
pub fn stature(content: &Content) -> Meters {
    def(content)
        .first_class()
        .get(content)
        .preset
        .get(content)
        .0
        .hitbox(content)
        .0
        .height
}

/// `stature` read from the game folder's files alone, for a tool that must work while the game
/// doesn't load whole, as when a footprint is fitted to a model that changed.
pub fn stature_in_folder(reader: &FolderReader) -> Result<Meters, Unreadable> {
    let settings: GameSettings = reader.settings()?;
    let character: CharacterDef = read_referenced(reader, settings.character)?;
    let class: ClassDef = read_referenced(reader, character.first_class())?;
    let preset: ModelPresetDef = read_referenced(reader, class.preset)?;
    let model: ModelDef = read_referenced(reader, preset.0.model)?;
    Ok(Meters(model.hitbox.height.0 * f64::from(preset.0.size.0)))
}

/// The characters playing in this world. Kept in the clients' order, as what walks them can decide
/// who draws chance first.
#[derive(Resource, Default)]
pub struct Players(pub BTreeMap<ClientId, Entity>);

/// Whether any client is connected to this world, playing a character or about to.
pub fn any_connected(world: &World) -> bool {
    world
        .get_resource::<Connected>()
        .is_some_and(|connected| !connected.0.is_empty())
}

/// Whether anything of a player is in this world: a client, or a character, its player there or
/// gone.
pub fn any_present(world: &World) -> bool {
    any_connected(world)
        || world
            .get_resource::<Players>()
            .is_some_and(|players| !players.0.is_empty())
}

/// Whether a player is at their character: it is theirs to command, and is there for whatever
/// asks for a player's presence.
pub fn attended(world: &World, character: Entity) -> bool {
    world.get::<Away>(character).is_none()
}

pub fn commands_locked(world: &World, player: Entity) -> bool {
    world.get::<CommandLock>(player).is_some() || arriving(world, player)
}

pub fn may_command(world: &World, player: Entity) -> bool {
    !stat::is_dead(world, player) && !commands_locked(world, player)
}

pub fn arriving(world: &World, entity: Entity) -> bool {
    world.get::<ArrivalHold>(entity).is_some()
}

/// What a kind of request needs of the player who makes it.
#[derive(Clone, Copy)]
pub enum RequestNeeds {
    /// Answered however the player's character fares.
    Nothing,
    /// Dropped while the player may not command their character.
    Command,
    /// A command that is an act a ban may stop: refused while one the player's character holds
    /// does, or made on foot when it is only the seat of a mount that has them step off for it.
    Free(Attempt<'static>),
}

/// Answers every request of a kind for the player who sent it, telling them what refused one,
/// once the player meets what the kind `needs` of them.
pub(crate) fn player_requests<M: Message>(
    world: &mut World,
    needs: RequestNeeds,
    mut answer: impl FnMut(&mut World, Entity, M) -> Result<(), LineText>,
) {
    for request in drain_requests::<M>(world) {
        let Some(player) = conn_player(world, request.client) else {
            continue;
        };
        if !matches!(needs, RequestNeeds::Nothing) && !may_command(world, player) {
            continue;
        }
        let free = match needs {
            RequestNeeds::Free(attempt) => mount::seat::act(world, player, attempt),
            RequestNeeds::Nothing | RequestNeeds::Command => Ok(()),
        };
        let answered = match free {
            Ok(()) => answer(world, player, request.message),
            Err(reason) => Err(reason),
        };
        if let Err(reason) = answered {
            notification::error(world, player, reason);
        }
    }
}

/// Holds a player's character as arriving where it now stands, until its client reports the view
/// there drawn. Anyone else is left alone: only a player waits on a screen.
pub fn hold_arrival(world: &mut World, actor: Entity) {
    if world.get::<PlayedBy>(actor).is_none() {
        return;
    }
    world.entity_mut(actor).insert(ArrivalHold { drawn: false });
}

/// Lets go of each arrival its client has drawn, once the character has been put down where it
/// arrived. Only the client knows when the place is drawn, so the hold waits on its word however
/// long that takes: a client that never says so holds only its own character.
pub fn arrival_holds(world: &mut World) {
    let drawn: Vec<Entity> = drain_requests::<AreaDrawn>(world)
        .into_iter()
        .filter_map(|request| conn_player(world, request.client))
        .collect();
    for player in drawn {
        if let Some(mut hold) = world.get_mut::<ArrivalHold>(player)
            && !hold.drawn
        {
            hold.drawn = true;
        }
    }
    let arrived: Vec<Entity> = world
        .query::<(Entity, &ArrivalHold, Has<Landing>)>()
        .iter(world)
        .filter(|(_, hold, landing)| !landing && hold.drawn)
        .map(|(entity, ..)| entity)
        .collect();
    for player in arrived {
        world.entity_mut(player).remove::<ArrivalHold>();
        notification::tell_withheld(world, player);
    }
}

/// The character called `name` among those playing in this world, whatever its case.
pub fn named(world: &World, name: &str) -> Option<Entity> {
    world
        .resource::<Players>()
        .0
        .values()
        .copied()
        .find(|&character| {
            world
                .get::<Name>(character)
                .is_some_and(|called| called.name.eq_ignore_ascii_case(name))
        })
}

pub(crate) fn conn_player(world: &World, conn: Entity) -> Option<Entity> {
    let client = world.get::<ClientId>(conn)?;
    world.resource::<Players>().0.get(client).copied()
}

/// The connections owed a welcome. They are welcomed in the tick that follows rather than as they
/// come, so the greeting carries that tick's clock: a world nobody was connected to stood still,
/// and its own clock is as old as its last tick.
#[derive(Resource, Default)]
pub struct Unwelcomed(Vec<Entity>);

pub fn greet(add: On<Add<ClientId>>, mut owed: ResMut<Unwelcomed>) {
    owed.0.push(add.entity);
}

/// Has every client in the world told how its clocks run again, as its greeting did, once they
/// change.
pub fn tell_clocks(world: &mut World) {
    let conns: Vec<Entity> = world
        .query_filtered::<Entity, With<ClientId>>()
        .iter(world)
        .collect();
    world.resource_mut::<Unwelcomed>().0.extend(conns);
}

/// Welcomes every connection owed it: who it is to the server, the server's clock as this tick
/// has it, how the game's day and weather run, and how far the clouds have drifted over the area.
pub fn welcome(world: &mut World) {
    let owed = std::mem::take(&mut world.resource_mut::<Unwelcomed>().0);
    if owed.is_empty() {
        return;
    }
    let now = world.resource::<WallClock>().now;
    let day = world.get_resource::<DayClock>().and_then(|clock| clock.0);
    let weather = world
        .get_resource::<WeatherClock>()
        .and_then(|clock| clock.0);
    let drift = world.resource::<ServerSky>().drift();
    let clouds = Offset::new(f64::from(drift.x), f64::from(drift.y));
    for conn in owed {
        let Some(&id) = world.get::<ClientId>(conn) else {
            continue;
        };
        visibility::send_to(
            world,
            conn,
            Welcome {
                id,
                day: DayTold { now, day },
                weather,
                clouds,
            },
        );
    }
}

/// As a client's last connection closes, its character stays behind for as long as the game has
/// characters linger.
pub fn client_left(
    remove: On<Remove<ClientId>>,
    clients: Query<(Entity, &ClientId)>,
    players: Res<Players>,
    mut commands: Commands,
) {
    if let Some(id) = last_connection(remove.entity, &clients)
        && let Some(&character) = players.0.get(&id)
    {
        commands.queue(move |world: &mut World| leave_behind(world, character));
    }
}

/// Keeps who is away as it is: a character no client plays is away, whichever way it lost its
/// player, one whose player is back is not, and one away for as long as the game has characters
/// linger leaves the world.
pub fn linger(world: &mut World, characters: &mut QueryState<(Entity, &PlayedBy, Option<&Away>)>) {
    let now = world.resource::<WallClock>().now;
    let connected = world.resource::<Connected>();
    let mut back = Vec::new();
    let mut left = Vec::new();
    let mut gone = Vec::new();
    for (character, played, away) in characters.iter(world) {
        match (connected.connection(played.client).is_some(), away) {
            (true, Some(_)) => back.push(character),
            (false, None) => left.push(character),
            (false, Some(away)) if away.until <= now => gone.push(character),
            _ => {}
        }
    }
    for character in back {
        world.entity_mut(character).remove::<Away>();
    }
    for character in left {
        leave_behind(world, character);
    }
    for character in gone {
        depart(world, character);
    }
}

/// Takes `character` out of the world, leaving it for whoever runs the server's worlds as it
/// stood.
pub fn depart(world: &mut World, character: Entity) {
    let Some(client) = world.get::<PlayedBy>(character).map(|played| played.client) else {
        return;
    };
    area_instance::entrance::close(world, character);
    let left = SavedCharacter::of_live(world, character);
    world.resource_mut::<Players>().0.remove(&client);
    world.despawn(character);
    if let Some(mut departures) = world.get_resource_mut::<Departures>() {
        departures.0.push(Departure { client, left });
    }
}

/// Whether anything `character` is, or where it stands, changed since the world's change tick
/// was `since`.
pub fn changed_since(world: &World, character: Entity, since: Tick) -> bool {
    let Ok(character) = world.get_entity(character) else {
        return false;
    };
    let now = world.read_change_tick();
    let position = world.components().get_valid_id(TypeId::of::<Position>());
    CharacterState::get_component_ids(world.components())
        .chain([position])
        .flatten()
        .filter_map(|part| character.get_change_ticks_by_id(part))
        .any(|ticks| ticks.changed.is_newer_than(since, now))
}

/// Leaves `character` in the world without its player: whatever it was doing ends, and it is
/// away for as long as the game has characters linger, or gone at once where they don't.
fn leave_behind(world: &mut World, character: Entity) {
    if world.get_entity(character).is_err() {
        return;
    }
    let lingers_for = world.resource::<GameSettings>().lingers_for;
    if lingers_for <= Seconds(0.0) {
        depart(world, character);
        return;
    }
    movement::halt(world, character);
    dialogue::leave(world, character);
    area_instance::entrance::close(world, character);
    reach::forget(world, character);
    resource::stop(world, character);
    let until = world.resource::<WallClock>().now.after(lingers_for);
    world.entity_mut(character).insert(Away { until });
}

/// The client a closing connection belongs to, unless the client is still connected another way.
pub(crate) fn last_connection(
    closing: Entity,
    clients: &Query<(Entity, &ClientId)>,
) -> Option<ClientId> {
    let (_, &id) = clients.get(closing).ok()?;
    let elsewhere = clients
        .iter()
        .any(|(conn, other)| conn != closing && *other == id);
    (!elsewhere).then_some(id)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpawnPolicy {
    Map,
    Dist,
}

#[derive(Resource, Clone, Copy)]
pub struct SpawnRules {
    pub policy: SpawnPolicy,
    pub immortal: bool,
}

pub fn join(world: &mut World) {
    let zone = world.resource::<WorldArea>().0;
    let content = world.resource::<Content>().clone();
    let policy = world.resource::<SpawnRules>().policy;
    let requests = drain_requests::<JoinRequest>(world);
    if requests.is_empty() {
        return;
    }
    let area = area::load(&content, zone);
    for request in requests {
        let client_entity = request.client;
        let Some(&client) = world.get::<ClientId>(client_entity) else {
            continue;
        };
        if let Some(&character) = world.resource::<Players>().0.get(&client) {
            world.entity_mut(character).remove::<Away>();
            continue;
        }
        let clock = *world.resource::<WallClock>();
        let identity = world.get::<AccountIdentity>(client_entity).cloned();
        let joining = world.get::<JoinAs>(client_entity).cloned();
        let saved = joining.as_ref().and_then(|joining| match &joining.origin {
            JoinOrigin::Saved { saved, .. } => Some(saved.clone()),
            JoinOrigin::Staged => None,
        });
        let (landing, state) = match joining {
            Some(joining) if joining.start.area == zone => {
                let start = joining.start;
                let (taken, told) = joining.origin.taken(clock);
                let mut state =
                    snapshot::materialize(&content, &joining.snapshot, start, clock, taken);
                state.kept_aside.told = told;
                if let Some(run) = world.get_resource::<AreaInstanceWorld>() {
                    state.spawn = SpawnPoint(run.entrance.at);
                }
                // Mounts are not saved, so a character saved where only their mount could be
                // signs in where dying would send them, never on whatever ground is nearest.
                let landing = Landing {
                    at: start.at,
                    storey: start.storey,
                    instead: Some(state.spawn.0),
                    ride: None,
                };
                (landing, state)
            }
            joining => {
                let spawn = spawn_position(world, policy, zone, area);
                let start = Place::ground(zone, spawn);
                let (snapshot, taken, told) = match joining {
                    Some(joining) => {
                        let (taken, told) = joining.origin.taken(clock);
                        (joining.snapshot, taken, told)
                    }
                    None => {
                        let name = identity.as_ref().map_or_else(
                            || {
                                messages::of(world.resource::<Content>())
                                    .player
                                    .unnamed(client.0)
                            },
                            |id| id.name.clone(),
                        );
                        let fresh = CharacterSnapshot::of_def(&content, &name, def(&content));
                        (fresh, clock.now, Vec::new())
                    }
                };
                let mut state = snapshot::materialize(&content, &snapshot, start, clock, taken);
                state.kept_aside.told = told;
                let landing = Landing {
                    at: spawn,
                    storey: Storey::GROUND,
                    instead: None,
                    ride: None,
                };
                (landing, state)
            }
        };
        let played = Played {
            client,
            account: identity.map(|identity| identity.id),
            saved,
        };
        let at = StoreyPos::new(landing.at, landing.storey);
        let entity = place(world, played, zone, at, state);
        area::warp::arrived(world, entity, landing);
        spawned(world, entity);
    }
}

/// Whose a character is: the client that plays it, the account it is played for, and which of the
/// account's saved characters it is, for one that is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub client: ClientId,
    pub account: Option<AccountId>,
    pub saved: Option<SavedAs>,
}

impl Played {
    pub fn of(world: &World, character: Entity) -> Option<Played> {
        Some(Played {
            client: world.get::<PlayedBy>(character)?.client,
            account: world
                .get::<CharacterAccount>(character)
                .map(|account| account.0.clone()),
            saved: world.get::<SavedAs>(character).cloned(),
        })
    }
}

pub fn spawned(world: &mut World, player: Entity) {
    transition::raise_area(world, EventKind::of::<Entered>(), player);
}

fn spawn_position(
    world: &mut World,
    policy: SpawnPolicy,
    zone: AreaId,
    area: &area::Area,
) -> Pos<Meters> {
    let spawn = world.resource::<GameSettings>().initial_spawn;
    let fallback = || area.fallback_spawn();
    match policy {
        SpawnPolicy::Map if spawn.area == zone => spawn.at,
        SpawnPolicy::Map => fallback(),
        SpawnPolicy::Dist => area
            .walk()
            .random_point(&mut world.resource_mut::<Rng>(), |_| true)
            .unwrap_or_else(fallback),
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct SpawnPoint(pub Pos<Meters>);

/// Everything a character is: what it crosses between worlds with, and what a snapshot of it
/// holds. A system that gives a character something more to keep lists it here, and it is
/// carried across a warp and saved by that line.
#[derive(Bundle, Debug, PartialEq)]
pub struct CharacterState {
    pub name: Name,
    pub appearance: Appearance,
    pub spawn: SpawnPoint,
    pub discovered: Discovered,
    pub stats: Stats,
    pub inventory: Inventory,
    pub xp: Xp,
    pub equipment: Equipment,
    pub class: Class,
    pub learned: Learned,
    pub masteries: RecipeMasteries,
    pub hotbar: Hotbar,
    pub basic_attack: BasicAttack,
    pub memory: Memory,
    pub heard: Heard,
    pub ledger: ShopLedger,
    pub quests: QuestLog,
    pub history: History,
    pub cooldowns: Cooldowns,
    pub command_cooldowns: CommandCooldowns,
    pub instance_cooldowns: InstanceCooldowns,
    pub statuses: Statuses,
    pub carried: CarriedStatuses,
    pub kept_aside: KeptAside,
}

impl CharacterState {
    pub fn of(world: &World, entity: Entity, spawn: Pos<Meters>) -> Option<CharacterState> {
        Some(CharacterState {
            name: world.get::<Name>(entity)?.clone(),
            appearance: world.get::<Appearance>(entity)?.clone(),
            spawn: SpawnPoint(spawn),
            discovered: world.get::<Discovered>(entity)?.clone(),
            stats: stat::snapshot(world, entity),
            inventory: world.get::<Inventory>(entity)?.clone(),
            xp: world.get::<Xp>(entity)?.clone(),
            equipment: world.get::<Equipment>(entity)?.clone(),
            class: *world.get::<Class>(entity)?,
            learned: world.get::<Learned>(entity).cloned().unwrap_or_default(),
            masteries: world
                .get::<RecipeMasteries>(entity)
                .cloned()
                .unwrap_or_default(),
            hotbar: world.get::<Hotbar>(entity).cloned().unwrap_or_default(),
            basic_attack: world
                .get::<BasicAttack>(entity)
                .copied()
                .unwrap_or_default(),
            memory: world.get::<Memory>(entity).cloned().unwrap_or_default(),
            heard: world.get::<Heard>(entity).cloned().unwrap_or_default(),
            ledger: shop::ledger(world, entity),
            quests: world.get::<QuestLog>(entity).cloned().unwrap_or_default(),
            history: world.get::<History>(entity).cloned().unwrap_or_default(),
            cooldowns: world.get::<Cooldowns>(entity).cloned().unwrap_or_default(),
            command_cooldowns: world
                .get::<CommandCooldowns>(entity)
                .cloned()
                .unwrap_or_default(),
            instance_cooldowns: world
                .get::<InstanceCooldowns>(entity)
                .cloned()
                .unwrap_or_default(),
            statuses: world
                .get::<Statuses>(entity)
                .map(Statuses::carried_away)
                .unwrap_or_default(),
            carried: status::aspect::carried(world, entity),
            kept_aside: world.get::<KeptAside>(entity).cloned().unwrap_or_default(),
        })
    }
}

pub(crate) fn place(
    world: &mut World,
    played: Played,
    zone: AreaId,
    at: StoreyPos,
    state: CharacterState,
) -> Entity {
    let client = played.client;
    let content = world.resource::<Content>().clone();
    let hitbox = state.appearance.hitbox(&content);
    let entity = world
        .spawn((
            Replicated,
            Position::on(at),
            Spot {
                area: zone,
                at: at.pos,
                storey: at.storey,
            },
            AreaTag { area: zone },
            Actor {
                facing: Radians::SOUTH,
                action: Action::Idle,
                pose: Pose::Idle,
                attack_rate: PlaybackRate::default(),
                speed: MetersPerSec::default(),
            },
            hitbox,
            PlayedBy { client },
            HeardMove::default(),
            state,
        ))
        .id();
    if let Some(account) = played.account {
        world.entity_mut(entity).insert(CharacterAccount(account));
    }
    if let Some(saved) = played.saved {
        world.entity_mut(entity).insert(saved);
    }
    hold_arrival(world, entity);
    let belongings = belongings::of(world, entity);
    world.entity_mut(entity).insert(belongings);
    if world.resource::<SpawnRules>().immortal {
        world.entity_mut(entity).insert(Immortal);
    }
    world.resource_mut::<Players>().0.insert(client, entity);
    entity
}

pub fn respawn(world: &mut World) {
    let content = world.resource::<Content>().clone();
    player_requests::<RespawnRequest>(world, RequestNeeds::Nothing, |world, player, _| {
        let spawn = world.get::<SpawnPoint>(player).map(|spawn| spawn.0);
        if let Some(spawn) = spawn
            && stat::is_dead(world, player)
        {
            if let Some(mut memory) = world.get_mut::<Memory>(player) {
                memory.leave_area(&content);
            }
            combat::revive(world, player, spawn);
        }
        Ok(())
    });
}

messages! {
    /// What the game says of the player's own sheet and bars.
    pub struct PlayerMessages {
        /// The name a player gets when their sign-in carries none, `{id}` being their connection's number.
        unnamed(id: Number),
        /// What the bar of the player's health is called.
        health,
        /// What the bar of the player's mana is called.
        mana,
        /// How a screen reader says a bar `{name}` holds `{now}` of `{most}`.
        vital_amount(name: Text, now: Number, most: Number),
        /// The figures on a bar, `{now}` held of `{most}`.
        vital_figures(now: Number, most: Number),
        /// The shield the player holds, `{shield}`, on the health bar after its figures.
        vital_shield(shield: Number),
        /// What a screen reader says of the health bar while the player holds a shield:
        /// `{name}`, the health they hold, `{now}`, of `{most}`, and the shield, `{shield}`.
        vital_amount_shielded(name: Text, now: Number, most: Number, shield: Number),
        /// The player's level `{level}`, on the experience bar.
        level_of(level: Number),
        /// How far the player is toward the next level: `{had}` of `{needed}` experience to level `{next}`.
        toward(had: Number, needed: Number, next: Number),
        /// What the experience bar says at the last level.
        last_level,
        /// What the experience bar is called.
        experience,
        /// The experience `{amount}` the player just gained, as it floats up from the bar.
        experience_gained(amount: Number),
        /// The skill points `{count}` the player has to spend, on the button that opens the skill tree.
        points_to_spend(count: Number),
        /// The player sheet's hint for the input that uses, wears or takes off an item.
        use_wear_or_take_off,
        /// The player sheet's hint for the input that carries an item or puts it on the bar.
        carry_or_pin,
        /// The player sheet's hint for the input that drops an item.
        drop,
        /// The player sheet's hint for the input that opens an item's card.
        open_card,
        /// The heading over the player's stats on the player sheet.
        stats,
        /// The heading over what the player wears on the player sheet.
        equipment,
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.players(PlayerHost {
        local: named,
        global: global_named,
        global_of: global_of_actor,
    });
}

fn global_named(world: &World, name: &str) -> Option<GlobalPlayerId> {
    let client = match named(world, name) {
        Some(character) => world.get::<PlayedBy>(character)?.client,
        None => {
            world
                .get_resource::<roster::ServerRoster>()?
                .named(name)?
                .client
        }
    };
    Some(GlobalPlayerId(client.0))
}

fn global_of_actor(world: &World, actor: Entity) -> Option<GlobalPlayerId> {
    let client = world.get::<PlayedBy>(actor)?.client;
    Some(GlobalPlayerId(client.0))
}

fn read_referenced<Row: ContentFile>(
    reader: &FolderReader,
    id: ContentId<Row>,
) -> Result<Row, Unreadable> {
    let path = reader
        .path_of(id)
        .expect("a reference the reader resolved names a file it listed");
    reader.read(path)
}
