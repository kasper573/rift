use std::path::Path;
use std::time::{Duration, Instant};

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_replication::ClientLink;
use engine::core::content::Content;
use engine::core::jobs::Handoff;
use engine::core::math::Size;
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::{MeterPos, Meters, Seconds};
use engine::systems::account::{AccountId, AccountIdentity};
use engine::systems::area::{self, AreaId, Place};
use engine::systems::dialogue::Conversation;
use engine::systems::held_ground;
use engine::systems::launch::{ServerDay, ServerWeather};
use engine::systems::movement::MoveTarget;
use engine::systems::npc::Npc;
use engine::systems::player::snapshot::CharacterSnapshot;
use engine::systems::player::{ClientId, JoinRequest, SpawnPolicy, SpawnRules};
use engine::systems::quest::{self, QuestDef, QuestId};
use engine::systems::save::Checkpoints;
use engine::systems::society::ServerSociety;
use engine::systems::worlds::{self, AboveWorlds};
use engine::systems::{GameSettings, TICK_HZ, from_client, server_app, start_server};
use strum::AsRefStr;

use super::market::{self, MarketAsks};
use super::places;
use super::play::{self, Role};
use crate::server::SEED;

pub const PLAYERS_PER_AREA: usize = 25;

const CLOCK: WallClock = WallClock {
    now: UnixMillis(0),
    reset: UtcHour::MIDNIGHT,
};

/// The wall clock ticks with the worlds, so cooldowns and played actions run their course as they
/// do on the live server.
fn clock_after(ticks: usize) -> WallClock {
    WallClock {
        now: CLOCK.now.after(Seconds(ticks as f32 / TICK_HZ.0)),
        ..CLOCK
    }
}

/// Ticks stepped before sampling, so spawn waves and connect churn settle out of the measurement.
pub const WARMUP: usize = 30;

/// How long the ground within reach of the players may take to be held before a bench gives up.
const SETTLE: Duration = Duration::from_secs(120);

/// Steps `bench` with `step` until the ground within reach of every player is held and what
/// stands on it has come to life, as a server's first second goes. Each step waits for the ground
/// asked for in the step before, so the worlds take as many steps on every run, and go on so.
pub fn hold_ground(bench: &mut Bench, mut step: impl FnMut(&mut Bench)) {
    bench.take_back(Handoff::NextFrame);
    let deadline = Instant::now() + SETTLE;
    while !bench.settled() {
        assert!(
            Instant::now() < deadline,
            "the ground within reach of the players is held within {SETTLE:?}"
        );
        step(bench);
    }
}

/// Steps `bench` with `step` until its ground is held, then through the warmup, ground held from
/// then on beside the ticks as a live server holds it.
pub fn warm_up(bench: &mut Bench, mut step: impl FnMut(&mut Bench)) {
    hold_ground(bench, &mut step);
    bench.take_back(Handoff::AsDone);
    for _ in 0..WARMUP {
        step(bench);
    }
}

/// How the area's players are positioned, which sets how much their areas-of-interest overlap. Maps
/// directly onto the server's [`SpawnPolicy`], so the bench spreads players exactly as production does.
#[derive(Clone, Copy, PartialEq, AsRefStr)]
#[strum(serialize_all = "lowercase")]
pub enum Layout {
    /// Every player spawns on the spawn point, so all clients share one identical area-of-interest —
    /// the worst case for replicating nearby entities to many overlapping viewers.
    Congested,
    /// Players spawn across the area's walkable ground, so clients have realistically distinct
    /// areas-of-interest.
    Distributed,
    /// Players start where the area's creatures and people live, each beside whom its role plays
    /// with, and play at large there, so all an area has going on comes up.
    AtHomes,
}

impl Layout {
    fn spawn_policy(self) -> SpawnPolicy {
        match self {
            Layout::Congested => SpawnPolicy::Map,
            Layout::Distributed | Layout::AtHomes => SpawnPolicy::Dist,
        }
    }
}

/// A world a bench steps: the area it holds, and what tells it from every other world of its
/// server, its draws of chance among it.
#[derive(Clone, Copy)]
pub struct WorldAt {
    pub area: AreaId,
    pub ordinal: u64,
}

/// Worlds each with its players, stepped as the server steps its own.
pub struct Bench {
    worlds: Vec<Played>,
    above: AboveWorlds,
    content: Content,
    layout: Layout,
    ticks: usize,
    asks: MarketAsks,
}

struct Played {
    app: App,
    at: WorldAt,
    /// The connections of its players.
    roster: Vec<Entity>,
    /// The ground of its area.
    size: Size<Meters>,
}

impl Bench {
    /// `areas` copies of the content's spawn area.
    pub fn new(areas: usize, layout: Layout, content: &Content) -> Bench {
        let area = content.built::<GameSettings>().initial_spawn.area;
        let worlds: Vec<WorldAt> = (0..areas as u64)
            .map(|ordinal| WorldAt { area, ordinal })
            .collect();
        Bench::of(&worlds, SEED, layout, content)
    }

    /// `worlds` seeded with `seed`, each with its players playing in it, each as one of the test
    /// characters in turn, signed in as an account of their own. Crowded players play only the
    /// characters starting within sight of the spawn; others all of the area's; those of an
    /// area no character starts in any of them. Society starts as a server's does that has run
    /// with them a while: its market holds their listings.
    pub fn of(worlds: &[WorldAt], seed: u64, layout: Layout, content: &Content) -> Bench {
        let accounts: Vec<Vec<AccountIdentity>> = (0..worlds.len())
            .map(|place| {
                (0..PLAYERS_PER_AREA)
                    .map(|index| account(client_of(place, index)))
                    .collect()
            })
            .collect();
        let mut above = AboveWorlds {
            roster: Default::default(),
            society: ServerSociety::of(market::society(content, &accounts.concat(), CLOCK.now)),
            checkpoints: Checkpoints::none(),
        };
        for identity in accounts.iter().flatten() {
            above
                .society
                .signed_in(identity, CLOCK.now, &mut above.checkpoints.unwritten);
        }
        let worlds = worlds
            .iter()
            .zip(accounts)
            .enumerate()
            .map(|(place, (&at, accounts))| {
                build_world(layout, content, (at, seed), place, accounts)
            })
            .collect();
        Bench {
            worlds,
            above,
            content: content.clone(),
            layout,
            ticks: 0,
            asks: MarketAsks::default(),
        }
    }

    /// Every world, with the area it holds.
    pub fn worlds(&mut self) -> impl Iterator<Item = (AreaId, &mut World)> {
        self.worlds
            .iter_mut()
            .map(|played| (played.at.area, played.app.world_mut()))
    }

    /// Has every world take back what it hands off its tick as `handoff` says.
    pub fn take_back(&mut self, handoff: Handoff) {
        for (_, world) in self.worlds() {
            world.insert_resource(handoff);
        }
    }

    /// How many listings the market holds now, what its traders have asked of it, and over how
    /// many ticks.
    pub fn market(&self) -> (usize, MarketAsks, usize) {
        (
            self.above.society.read().market().len(),
            self.asks,
            self.ticks,
        )
    }

    /// How many players are walking somewhere now, and how many are in a conversation: proof
    /// that the roles play as they should, and not only that the ticks are fast.
    pub fn playing(&mut self) -> (usize, usize) {
        let mut walking = 0;
        let mut talking = 0;
        for played in &mut self.worlds {
            let world = played.app.world_mut();
            for &conn in &played.roster {
                let Some(player) = play::player_of(world, conn) else {
                    continue;
                };
                walking += usize::from(world.get::<MoveTarget>(player).is_some());
                talking += usize::from(world.get::<Conversation>(player).is_some());
            }
        }
        (walking, talking)
    }

    /// How many npcs stand in the worlds now, and how many of everything in them are walking
    /// somewhere: how much of the world the run has brought to life.
    pub fn alive(&mut self) -> (usize, usize) {
        let mut npcs = 0;
        let mut walking = 0;
        for (_, world) in self.worlds() {
            npcs += world.query_filtered::<(), With<Npc>>().iter(world).count();
            walking += world
                .query_filtered::<(), With<MoveTarget>>()
                .iter(world)
                .count();
        }
        (npcs, walking)
    }

    /// Whether every world holds the ground within reach of its players, with no hold under way.
    pub fn settled(&self) -> bool {
        self.worlds
            .iter()
            .all(|played| held_ground::settled(played.app.world()))
    }

    /// One tick of every world, as the server steps them: on `pool`'s threads alone, or on those
    /// of the pool the bench runs in.
    pub fn tick(&mut self, pool: Option<&rayon::ThreadPool>, clock: WallClock) {
        let mut views: Vec<Option<&mut World>> = self
            .worlds
            .iter_mut()
            .map(|played| Some(played.app.world_mut()))
            .collect();
        let above = &mut self.above;
        match pool {
            Some(pool) => pool.install(|| worlds::tick(&mut views, clock, above)),
            None => worlds::tick(&mut views, clock, above),
        };
    }

    pub fn connect(&mut self) {
        for played in &mut self.worlds {
            let world = played.app.world_mut();
            for &conn in &played.roster {
                world.entity_mut(conn).insert(ClientLink::default());
            }
        }
    }

    /// Has every player whose turn it is act, for the tick the worlds are about to step, and
    /// gives the wall clock that tick runs at.
    pub fn play(&mut self) -> WallClock {
        self.ticks += 1;
        let at_large = self.layout == Layout::AtHomes;
        for (place, played) in self.worlds.iter_mut().enumerate() {
            let world = played.app.world_mut();
            let roster = &played.roster;
            let first = place * roster.len();
            play::act(
                world,
                &self.content,
                roster,
                first,
                self.ticks,
                played.size,
                at_large,
            );
            for (index, &conn) in roster.iter().enumerate().step_by(market::TRADER_EVERY) {
                if let Some(player) = play::player_of(world, conn) {
                    let trader = market::Trader {
                        conn,
                        player,
                        number: client_of(place, index).0 as usize,
                    };
                    market::trade(world, &self.content, trader, self.ticks, &mut self.asks);
                }
            }
        }
        clock_after(self.ticks)
    }

    /// What the wire does with every client's stream: it goes out, as it must, or it would pile
    /// up in memory as no connected client lets it. The bytes that went out.
    pub fn send_out(&mut self) -> usize {
        let mut sent = 0;
        for (_, world) in self.worlds() {
            for mut link in world.query::<&mut ClientLink>().iter_mut(world) {
                sent += link.take_outgoing().iter().map(Vec::len).sum::<usize>();
            }
        }
        sent
    }
}

/// The game as a game server loads it. The bench's worlds stand in for a game server's, so they
/// hold what one may from the first of the game they read.
pub fn load(content_dir: &Path) -> Content {
    engine::systems::budgets::SERVER.adopt();
    crate::folder::load(
        content_dir,
        "the program stopped",
        engine::core::content::LoadPurpose::Play,
    )
    .unwrap_or_else(|report| {
        eprint!("{report}");
        std::process::exit(2);
    })
}

/// The world `at`, seeded with `seed`, the `place`th of the bench's, a player joined to it for
/// each of `accounts`.
fn build_world(
    layout: Layout,
    content: &Content,
    (at, seed): (WorldAt, u64),
    place: usize,
    accounts: Vec<AccountIdentity>,
) -> Played {
    let mut app = server_app(
        at.area,
        at.ordinal,
        seed,
        CLOCK,
        ServerDay::TURNING.course(content, CLOCK.now),
        ServerWeather::Still.course(CLOCK.now),
        content,
    );
    app.insert_resource(SpawnRules {
        policy: layout.spawn_policy(),
        immortal: false,
    });
    start_server(&mut app);

    let characters = characters(layout, content, at.area);
    let homes = (layout == Layout::AtHomes).then(|| Homes::of(content, at.area));
    let world = app.world_mut();
    let mut roster = Vec::with_capacity(accounts.len());
    for (index, identity) in accounts.into_iter().enumerate() {
        let conn = world.spawn((client_of(place, index), identity)).id();
        if !characters.is_empty() {
            let (snapshot, start) = &characters[index % characters.len()];
            let start = homes
                .as_ref()
                .and_then(|homes| homes.of_player(index))
                .unwrap_or(*start);
            play::join_as(world, conn, &(snapshot.clone(), start));
        }
        from_client(world, conn, JoinRequest);
        roster.push(conn);
    }
    app.update();
    if layout == Layout::AtHomes {
        take_quests(app.world_mut(), content, &roster);
    }
    Played {
        app,
        at,
        roster,
        size: area::load(content, at.area).size,
    }
}

/// Has the fighters of `roster` take on every quest they may, as the fights are what most quests
/// ask for and those who talk take on few.
fn take_quests(world: &mut World, content: &Content, roster: &[Entity]) {
    let mut quests: Vec<QuestId> = content.table::<QuestDef>().ids().collect();
    // Ids follow the names of files, which a game may change without playing any differently.
    quests.sort_by_key(|quest| quest.get(content).title.clone());
    for (index, &conn) in roster.iter().enumerate() {
        if Role::of(index) != Role::Fighter {
            continue;
        }
        let Some(player) = play::player_of(world, conn) else {
            continue;
        };
        for &quest in &quests {
            // A quest refused is one the character can't have yet.
            let _ = quest::accept(world, player, quest);
        }
    }
}

/// The test characters the players of `area` play, with where each starts.
fn characters(layout: Layout, content: &Content, area: AreaId) -> Vec<(CharacterSnapshot, Place)> {
    let settings = content.built::<GameSettings>();
    let spawn = settings.initial_spawn;
    let all = play::characters(content);
    let mut here: Vec<_> = all
        .iter()
        .filter(|(_, start)| start.area == area)
        .cloned()
        .collect();
    if area != spawn.area {
        // One that starts elsewhere is put down where the area takes whoever has no place in it.
        return if here.is_empty() { all } else { here };
    }
    if layout == Layout::Congested {
        here.retain(|(_, start)| start.at.distance(spawn.at) <= settings.sight);
    }
    here
}

/// Where an area's people live, and where everything else in it does.
struct Homes {
    people: Vec<Place>,
    wild: Vec<Place>,
}

impl Homes {
    fn of(content: &Content, area: AreaId) -> Homes {
        let (people, wild) = places::homes(content, area);
        Homes { people, wild }
    }

    /// Where the `index`th player of a world starts: a talker beside someone who lives there, any
    /// other among what lives wild, the players spread over all of the area's.
    fn of_player(&self, index: usize) -> Option<Place> {
        let homes = match Role::of(index) {
            Role::Talker => &self.people,
            Role::Fighter | Role::Walker => &self.wild,
        };
        homes.get(index * homes.len() / PLAYERS_PER_AREA).copied()
    }
}

/// The server-wide id of the `index`th player of the `place`th world.
fn client_of(place: usize, index: usize) -> ClientId {
    ClientId((place * PLAYERS_PER_AREA + index) as u32 + 1)
}

/// The account the player of `client` signs in as.
fn account(client: ClientId) -> AccountIdentity {
    AccountIdentity {
        id: AccountId(format!("bench-{}", client.0)),
        name: format!("Bench {}", client.0),
        roles: Vec::new(),
    }
}
