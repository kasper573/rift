mod transport;

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_replication::ClientLink;
use engine::core::budget;
use engine::core::content::id::Leaf;
use engine::core::content::sync::{FILES, MANIFEST, ServedContent, well_formed_hash};
use engine::core::content::{
    Content, ContentScope, FilesystemFolder, LoadPurpose, version, with_content,
};
use engine::core::math::Rng;
use engine::core::net::auth::TokenClaims;
use engine::core::net::transport::{STREAM, token_text};
use engine::core::os::StdinClosed;
use engine::core::store::{RecordStore, RecordStoreProblem};
use engine::core::time::{
    DayClock, DayTold, ServedDay, TimeCourse, UnixMillis, UtcHour, WallClock,
};
use engine::core::timeline;
use engine::core::units::HourOfDay;
use engine::systems::account::{AccountId, AccountIdentity};
use engine::systems::area::{self, AreaDef, AreaId, character_select, transition};
use engine::systems::area_instance::AreaInstanceWorld;
use engine::systems::launch::{
    AuthMode, BUILD_INFO_FLAG, BuildInfo, LaunchSettings, ReadyLine, SERVER_ENV_PREFIX,
    ServerConfig, ServerDaylight, ServerReady, TEST_CHARACTER_ROUTE, TICK_METRIC,
    TestCharacterRequest, build_info_line,
};
use engine::systems::player::characters::{
    AccountCharacters, CHARACTER_NAME_ROUTE, CHARACTERS_ROUTE, CharacterId, CharacterInWorld,
    CharacterNameAsked, CreateCharacter, DeleteCharacter, DeleteRefusal, OnlineCharacters,
    PendingSessions, SavedAs, SessionCharacter, SessionRefusal, SessionRequest, SessionTicket,
};
use engine::systems::player::snapshot::{
    self, CharacterSnapshot, CharacterStart, JoinAs, JoinOrigin,
};
use engine::systems::player::{self, ClientId, Players, SpawnPolicy, SpawnRules};
use engine::systems::save::load::{self, LoadedCharacter};
use engine::systems::save::{self, Checkpoints, GameChange, Returned};
use engine::systems::society::{ServerSociety, Society};
use engine::systems::staging::{self, STAGING_ROUTE, Staging};
use engine::systems::worlds::{self, AboveWorlds, WorldName, Worlds};
use engine::systems::{GameSettings, TICK_HZ, load_content, run_day, server_app, start_server};
use metrics::{counter, gauge, histogram};
use renet2::{DisconnectReason, ServerEvent};
use serde::de::DeserializeOwned;
use transport::{TOKEN_LIFETIME, TokenMinter, UdpTransport};

service::heap_profiling!();

fn main() {
    timeline::start();
    if std::env::args().any(|arg| arg == BUILD_INFO_FLAG) {
        println!("{}", build_info_line());
        return;
    }
    engine::core::par::start();
    engine::systems::budgets::SERVER.adopt();
    let launch = LaunchSettings::of_this_binary();
    let mut config: ServerConfig = launch.get(SERVER_ENV_PREFIX);
    config.content_dir = launch.path(&config.content_dir);
    config.derived_dir = launch.path(&config.derived_dir);
    engine::core::derived::install(config.derived_dir.clone(), config.derived_most);
    let stop = Stop::watch(config.exit_on_stdin_eof);
    let http_bind = SocketAddr::new(config.bind, config.port);
    let udp_bind = SocketAddr::new(config.bind, config.udp_port);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let store = timeline::time("records opened", || {
        runtime.block_on(RecordStore::open(&config.store))
    })
    .unwrap_or_else(|problem| {
        eprintln!(
            "the server did not start: nothing can be saved to {}: {problem}",
            config.store
        );
        std::process::exit(2);
    });

    let content = timeline::time("content loaded", || {
        load_content(
            Arc::new(FilesystemFolder(config.content_dir.clone())),
            "the server did not start",
            LoadPurpose::Play,
        )
    })
    .unwrap_or_else(|report| {
        eprint!("{report}");
        std::process::exit(2);
    });
    let settings = content.built::<GameSettings>();
    let served = timeline::time("content served", || {
        ServedContent::new(
            engine::systems::registry(),
            &content,
            Arc::new(FilesystemFolder(config.content_dir.clone())),
            version::build(),
            &settings.name,
        )
    })
    .unwrap_or_else(|error| {
        eprintln!("{}: {error}", config.content_dir.display());
        std::process::exit(2);
    });

    let society = timeline::time("society read", || {
        runtime.block_on(Society::read(
            &store,
            &content,
            engine::systems::request_sources(),
        ))
    })
    .unwrap_or_else(|problem| {
        eprintln!(
            "the server did not start: what {} holds cannot be read: {problem}",
            config.store
        );
        std::process::exit(2);
    });
    let above = AboveWorlds {
        roster: Default::default(),
        society: ServerSociety::of(society.hosting(config.max_instances)),
        checkpoints: Checkpoints::to(
            store.clone(),
            runtime.handle().clone(),
            &content,
            config.checkpoint_every,
            TOKEN_LIFETIME + READ_PATIENCE,
        ),
    };

    let reset = config.daily_reset_utc_hour;
    let day = config.day();
    assert!(
        day.daylight != ServerDaylight::Fixed || day.hour.is_some(),
        "{SERVER_ENV_PREFIX}HOUR: a fixed daylight names the hour it holds at"
    );
    let started = wall_clock(reset).now;
    let served_day = ServedDay::new(day.course(&content, started));

    let metrics = service::recorder();
    let sessions = PendingSessions::new(TOKEN_LIFETIME);
    let online = OnlineCharacters::default();
    let (stage_sender, stages) = channel();
    let (transport, minter) = UdpTransport::bind(udp_bind, config.public_ip, config.max_clients);
    let http = Http {
        sessions: sessions.clone(),
        minter,
        auth: match config.auth {
            AuthMode::Oidc => Auth::Oidc(verifier(launch.get(oidc::ENV_PREFIX))),
            AuthMode::Fake => Auth::Fake,
        },
        test_characters: config.test_characters.then(|| TestCharacters {
            content: content.clone(),
            pending: Arc::default(),
            online: online.clone(),
            stages: stage_sender,
        }),
        served: Arc::new(served),
        content: content.clone(),
        characters: AccountCharacters::new(
            content.clone(),
            store,
            above.checkpoints.memory(),
            online.clone(),
            TOKEN_LIFETIME,
        ),
        game: service::GameInfo {
            name: settings.name.clone(),
        },
        day: served_day.clone(),
    };
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(http_bind))
        .unwrap_or_else(|error| panic!("cannot bind {http_bind}: {error}"));
    let http_addr = listener.local_addr().expect("bound http address");
    let areas = Worlds::of(&content);
    let lobby = Lobby {
        spawn: WorldName::shared(settings.initial_spawn.area),
        dealt: content
            .ids::<AreaDef>()
            .filter(|area| {
                area.get(&content).instance.is_none()
                    && !character_select::is_select(&content, *area)
            })
            .collect(),
        content: content.clone(),
        policy: config.character_spawn_policy,
        online,
        places: HashMap::new(),
        test_characters: http.test_characters.clone(),
        next_client: 1,
        next_dealt: 0,
    };
    let api = serve_http(listener, http, metrics);

    let rules = SpawnRules {
        policy: config.character_spawn_policy,
        immortal: config.characters_immortal,
    };
    let rng_seed = seeded(config.rng_seed);
    let weather = config.weather.course(started);
    let mut worlds = AreaWorlds {
        apps: BTreeMap::new(),
        day: served_day.clone(),
        make: Box::new(move |name, day| {
            let mut app = server_app(
                name.area,
                areas.ordinal(name),
                rng_seed,
                wall_clock(reset),
                day,
                weather,
                &content,
            );
            app.insert_resource(rules);
            start_server(&mut app);
            app
        }),
    };
    timeline::time("first world made", || {
        worlds.app(lobby.spawn);
    });
    // Opened only once players can connect, so a passing health check means the game is playable.
    runtime.spawn(api);

    let ready = ReadyLine {
        ready: ServerReady {
            http: http_addr.port(),
            udp: transport.first_port(),
        },
        build: BuildInfo::current(),
        started: timeline::told(),
    };
    println!("{}", serde_json::to_string(&ready).expect("a ready line"));
    simulate(
        worlds, above, transport, sessions, lobby, stages, reset, stop,
    );
    runtime.shutdown_background();
}

/// The worlds the server runs, each made when a player first comes to it: a game of many areas
/// costs only the worlds its players have been to, and an instance its world only while society
/// holds it.
struct AreaWorlds {
    apps: BTreeMap<WorldName, App>,
    /// The course of the game's day, one for the whole server: every world runs it, whenever it
    /// was made.
    day: ServedDay,
    make: Box<dyn Fn(WorldName, Option<TimeCourse<HourOfDay>>) -> App>,
}

impl AreaWorlds {
    /// The world `name`, made now if it wasn't.
    fn app(&mut self, name: WorldName) -> &mut App {
        let (make, day) = (&self.make, self.day.get());
        self.apps.entry(name).or_insert_with(|| make(name, day))
    }

    /// Runs the day on `day` in every world, made or yet to be made.
    fn run_day(&mut self, day: Option<TimeCourse<HourOfDay>>) {
        if day == self.day.get() {
            return;
        }
        self.day.set(day);
        for app in self.apps.values_mut() {
            if app.world().resource::<DayClock>().0 != day {
                run_day(app.world_mut(), day);
            }
        }
    }

    fn made(&mut self) -> impl Iterator<Item = &mut App> {
        self.apps.values_mut()
    }

    /// Every world made, as a tick takes them.
    fn views(&mut self) -> Vec<Option<&mut World>> {
        self.made().map(|app| Some(app.world_mut())).collect()
    }

    /// Lets go of the world of every instance `society` holds no longer.
    fn close_instances(&mut self, society: &ServerSociety) {
        let society = society.read();
        self.apps.retain(|name, _| {
            name.instance
                .is_none_or(|instance| society.instances().get(instance).is_some())
        });
    }
}

struct Lobby {
    /// The world of the game's initial spawn.
    spawn: WorldName,
    /// The areas new characters are dealt across, on a server that deals them: every area that
    /// is not only ever entered as an instance.
    dealt: Vec<AreaId>,
    content: Content,
    policy: SpawnPolicy,
    online: OnlineCharacters,
    /// The world each character stands in, its player there or gone.
    places: HashMap<ClientId, WorldName>,
    test_characters: Option<TestCharacters>,
    next_client: u32,
    next_dealt: usize,
}

/// A connection let in: the client it plays as, the world it joins, the instance that world is
/// when it joins one, the character it joins as unless it makes or shares one, and what the game
/// changing did to that character.
struct Admitted {
    client: ClientId,
    world: WorldName,
    instance: Option<AreaInstanceWorld>,
    join_as: Option<JoinAs>,
    changes: Vec<GameChange>,
}

impl Lobby {
    /// Lets in a connection of `identity` to play what its sign-in `found`. A saved character it
    /// comes back to is the one memory holds, newer than anything the store has of it, and only
    /// then the one its sign-in read from the store. Refused when its sign-in read nothing because
    /// the account had a character in play that is in play no longer, or read another character
    /// than the one the account has in a world.
    fn admit(
        &mut self,
        identity: &AccountIdentity,
        found: SessionCharacter,
        above: &mut AboveWorlds,
        now: UnixMillis,
    ) -> Option<Admitted> {
        let mut accounts = self.online.held();
        let chosen = match &found {
            SessionCharacter::Read(loaded) => Some(loaded.saved.id.clone()),
            SessionCharacter::InPlay => None,
        };
        // The account's character is in a world already, its player there or gone: this
        // connection shares its player id and joins it where it stands, so every connection of
        // the account drives the one character (last input wins).
        if let Some(online) = accounts.get_mut(&identity.id) {
            if chosen.is_some() && chosen != online.character {
                return None;
            }
            online.leaves = None;
            let client = online.client;
            return Some(Admitted {
                client,
                world: self.places.get(&client).copied().unwrap_or(self.spawn),
                instance: None,
                join_as: None,
                changes: Vec::new(),
            });
        }
        let staged = self
            .test_characters
            .as_ref()
            .and_then(|characters| characters.take(&identity.id));
        let (mut join_as, changes) = match (staged, found) {
            (Some(join_as), _) => (join_as, Vec::new()),
            (None, SessionCharacter::Read(loaded)) => {
                match above.checkpoints.departed(&loaded.saved.id) {
                    Some(newer) => saved_character(load::unchanged(&self.content, &newer)),
                    None => saved_character(*loaded),
                }
            }
            (None, SessionCharacter::InPlay) => return None,
        };
        let character = match &join_as.origin {
            JoinOrigin::Saved { saved, .. } => Some(saved.id.clone()),
            JoinOrigin::Staged => None,
        };
        let client = ClientId(self.next_client);
        self.next_client += 1;
        accounts.insert(
            identity.id.clone(),
            CharacterInWorld {
                client,
                character: character.clone(),
                leaves: None,
            },
        );
        above
            .society
            .signed_in(identity, now, &mut above.checkpoints.unwritten);
        // A saved character whose player was away from a copy of its area that still lives comes
        // back into it, where they last stood. A staged character starts where it was staged.
        let rejoined = character
            .and_then(|_| above.society.read().instances().rejoin(&identity.id))
            .filter(|(_, place)| place.area == join_as.start.area)
            .map(|(run, place)| {
                join_as.start = place;
                run
            });
        let never_placed = matches!(join_as.snapshot.start, CharacterStart::InitialSpawn(_));
        let world = match self.policy {
            SpawnPolicy::Dist if never_placed && rejoined.is_none() => {
                let area = self.dealt[self.next_dealt % self.dealt.len()];
                self.next_dealt += 1;
                WorldName::shared(area)
            }
            _ => WorldName {
                area: join_as.start.area,
                instance: rejoined.as_ref().map(|run| run.id),
            },
        };
        self.places.insert(client, world);
        Some(Admitted {
            client,
            world,
            instance: rejoined,
            join_as: Some(join_as),
            changes,
        })
    }

    /// The player of the character `client` plays is gone: it stays in its world as long as
    /// characters linger.
    fn left_behind(&mut self, client: ClientId, now: UnixMillis) {
        let lingers_for = self.content.built::<GameSettings>().lingers_for;
        if let Some(online) = self
            .online
            .held()
            .values_mut()
            .find(|online| online.client == client)
        {
            online.leaves = Some(now.after(lingers_for));
        }
    }

    /// The character `client` played left its world.
    fn leave(&mut self, client: ClientId) {
        self.places.remove(&client);
        self.online
            .held()
            .retain(|_, online| online.client != client);
    }
}

#[expect(clippy::too_many_arguments)]
fn simulate(
    mut worlds: AreaWorlds,
    mut above: AboveWorlds,
    mut transport: UdpTransport,
    sessions: PendingSessions,
    mut lobby: Lobby,
    stages: Receiver<StageAsked>,
    reset: UtcHour,
    stop: Stop,
) {
    let mut conns: HashMap<u64, Conn> = HashMap::new();
    let frame = TICK_HZ.period();
    let mut last = Instant::now();
    let mut counted: Option<Instant> = None;
    loop {
        // A server told to stop saves the game as it stands and then says goodbye, so its
        // players' clients know at once rather than once it falls silent, and reconnect to
        // whatever comes after it, where they left.
        if stop.asked() {
            save_before_stopping(&mut worlds, &mut above, reset, &stop);
            transport.disconnect_all();
            return;
        }
        let started = Instant::now();
        let dt = started - last;
        last = started;

        for event in transport.update(dt) {
            match event {
                ServerEvent::ClientConnected { client_id } => {
                    counter!("rift_client_connections_opened_total").increment(1);
                    let Some(session) = sessions.take(SessionTicket(client_id)) else {
                        transport.disconnect(client_id);
                        continue;
                    };
                    let Some(admitted) = lobby.admit(
                        &session.identity,
                        session.found,
                        &mut above,
                        wall_clock(reset).now,
                    ) else {
                        transport.disconnect(client_id);
                        continue;
                    };
                    let world = admitted.world;
                    if let Some(run) = admitted.instance {
                        worlds.app(world).insert_resource(run);
                    }
                    let entity = spawn_conn(
                        worlds.app(world),
                        admitted.client,
                        ClientLink::default(),
                        session.identity,
                    );
                    let mut conn = worlds.app(world).world_mut().entity_mut(entity);
                    if let Some(join_as) = admitted.join_as {
                        conn.insert(join_as);
                    }
                    if !admitted.changes.is_empty() {
                        conn.insert(Returned {
                            changes: admitted.changes,
                        });
                    }
                    conns.insert(
                        client_id,
                        Conn {
                            world,
                            entity,
                            client: admitted.client,
                        },
                    );
                }
                ServerEvent::ClientDisconnected { client_id, reason } => {
                    counter!("rift_client_connections_closed_total", "code" => disconnect_code(&reason))
                        .increment(1);
                    // The character it played stays in its world a while yet, and its world
                    // says when it leaves. A connection that closes before it has a character
                    // leaves nothing behind.
                    if let Some(conn) = conns.remove(&client_id) {
                        let world = worlds.app(conn.world).world_mut();
                        world.despawn(conn.entity);
                        let plays = world.resource::<Players>().0.contains_key(&conn.client);
                        if !conns.values().any(|other| other.client == conn.client) {
                            if plays {
                                lobby.left_behind(conn.client, wall_clock(reset).now);
                            } else {
                                lobby.leave(conn.client);
                            }
                        }
                    }
                }
            }
        }

        for (&network_id, conn) in &conns {
            let world = worlds.app(conn.world).world_mut();
            let mut link = world
                .get_mut::<ClientLink>(conn.entity)
                .expect("a connection's link");
            while let Some(bytes) = transport.receive(network_id, STREAM) {
                link.receive(bytes);
            }
        }

        for asked in stages.try_iter() {
            let staged = stage(&mut worlds, &conns, &lobby.online, &asked);
            let _ = asked.answer.send(staged);
        }

        let mut views = worlds.views();
        for departure in worlds::tick(&mut views, wall_clock(reset), &mut above) {
            lobby.leave(departure.client);
        }
        travel(&mut worlds, &mut conns, &mut lobby);
        worlds.close_instances(&above.society);

        for (&network_id, conn) in &conns {
            let world = worlds.app(conn.world).world_mut();
            let mut link = world
                .get_mut::<ClientLink>(conn.entity)
                .expect("a connection's link");
            if link.misbehaved() {
                transport.disconnect(network_id);
            }
            for bytes in link.take_outgoing() {
                transport.send(network_id, STREAM, bytes);
            }
        }
        transport.send_packets();

        counter!("rift_ticks_total").increment(1);
        histogram!(TICK_METRIC).record(started.elapsed().as_secs_f64());
        histogram!("rift_tick_interval_seconds").record(dt.as_secs_f64());
        gauge!("rift_clients_connected").set(conns.len() as f64);
        if counted.is_none_or(|counted| counted.elapsed() >= WORLDS_COUNTED_EVERY) {
            record_ecs_metrics(&mut worlds);
            record_memory_metrics();
            counted = Some(Instant::now());
        }
        record_network_metrics(&mut transport, &conns);
        record_saving_metrics(&mut above.checkpoints);

        if let Some(remaining) = frame.checked_sub(started.elapsed()) {
            std::thread::sleep(remaining);
        }
    }
}

/// Saves the game as it stands and waits until it is written, trying again for as long as the
/// store refuses it: whoever runs the server decides how long that may take, and a second
/// signal to stop gives up at once.
fn save_before_stopping(
    worlds: &mut AreaWorlds,
    above: &mut AboveWorlds,
    reset: UtcHour,
    stop: &Stop,
) {
    loop {
        let mut views = worlds.views();
        let saved = save::save_all(&mut views, &mut above.checkpoints, wall_clock(reset).now);
        record_saving_metrics(&mut above.checkpoints);
        match saved {
            Ok(()) => return,
            Err(problem) if stop.insisted() => {
                eprintln!("the server stops with the game not saved: {problem}");
                return;
            }
            Err(problem) => {
                eprintln!("the game is not saved yet, trying again: {problem}");
                std::thread::sleep(SAVE_AGAIN_AFTER);
            }
        }
    }
}

/// How long a server that is stopping waits before it tries again to save a game its store
/// refused.
const SAVE_AGAIN_AFTER: Duration = Duration::from_secs(2);

/// How long a sign-in waits for the store to hand over what it holds of the account, before it
/// is refused.
const READ_PATIENCE: Duration = Duration::from_secs(10);

fn record_saving_metrics(checkpoints: &mut Checkpoints) {
    for report in checkpoints.reports() {
        match &report.outcome {
            Ok(written) => {
                counter!("rift_checkpoints_total", "outcome" => "written").increment(1);
                counter!("rift_checkpoint_records_written_total").increment(*written as u64);
            }
            Err(problem) => {
                counter!("rift_checkpoints_total", "outcome" => "failed").increment(1);
                eprintln!("a checkpoint was not written: {problem}");
            }
        }
        histogram!("rift_checkpoint_duration_seconds").record(report.took.as_secs_f64());
    }
    gauge!("rift_records_unwritten").set(checkpoints.waiting() as f64);
    if let Some(saved) = checkpoints.last_saved() {
        gauge!("rift_last_checkpoint_timestamp_seconds").set(saved.0 as f64 / 1000.0);
    }
}

/// A scene asked for the character of `account`, and where to tell how it went.
struct StageAsked {
    account: AccountId,
    staging: Staging,
    answer: tokio::sync::oneshot::Sender<Result<(), String>>,
}

fn stage(
    worlds: &mut AreaWorlds,
    conns: &HashMap<u64, Conn>,
    online: &OnlineCharacters,
    asked: &StageAsked,
) -> Result<(), String> {
    let client = online
        .of(&asked.account)
        .map(|online| online.client)
        .ok_or("the account is in no world")?;
    let conn = conns
        .values()
        .find(|conn| conn.client == client)
        .ok_or("the account's character is between areas")?;
    let world = worlds.app(conn.world).world_mut();
    staging::stage(world, conn.entity, asked.staging.clone())?;
    // The day is the server's, so however a scene left it in the character's world, it runs so
    // in every world.
    let day = world.resource::<DayClock>().0;
    worlds.run_day(day);
    Ok(())
}

fn wall_clock(reset: UtcHour) -> WallClock {
    WallClock {
        now: SystemTime::now().into(),
        reset,
    }
}

/// How often what the worlds hold is counted: a walk over every one of them, where a gauge is
/// read every few seconds at the most.
const WORLDS_COUNTED_EVERY: Duration = Duration::from_secs(1);

fn record_ecs_metrics(worlds: &mut AreaWorlds) {
    let worlds: Vec<&mut App> = worlds.made().collect();
    gauge!("rift_worlds").set(worlds.len() as f64);
    let mut entities = 0usize;
    let mut components = 0usize;
    let mut archetypes = 0usize;
    let mut tables = 0usize;
    for app in worlds {
        let world = app.world();
        for archetype in world.archetypes().iter() {
            entities += archetype.len() as usize;
            components += archetype.len() as usize * archetype.component_count();
        }
        archetypes += world.archetypes().len();
        tables += world.storages().tables.len();
    }
    gauge!("rift_entities").set(entities as f64);
    gauge!("rift_components").set(components as f64);
    gauge!("rift_archetypes").set(archetypes as f64);
    gauge!("rift_tables").set(tables as f64);
}

/// What the server's heap holds in all, and of that what every pool holds and the most it may:
/// a pool too small for the ground its players hold reads over its most for as long as they
/// hold it, and what the pools don't account for is the game's content and its worlds.
fn record_memory_metrics() {
    if let Some(heap) = service::allocated_bytes() {
        gauge!("rift_heap_bytes").set(heap as f64);
    }
    for pool in budget::pools() {
        gauge!("rift_pool_bytes", "pool" => pool.name.clone()).set(pool.held.0 as f64);
        if let Some(most) = pool.most {
            gauge!("rift_pool_bytes_most", "pool" => pool.name).set(most.0 as f64);
        }
    }
}

fn record_network_metrics(transport: &mut UdpTransport, conns: &HashMap<u64, Conn>) {
    let mut sent_per_sec = 0.0;
    let mut received_per_sec = 0.0;
    let mut max_packet_loss = 0.0;
    for &network_id in conns.keys() {
        if let Some(info) = transport.network_info(network_id) {
            sent_per_sec += info.bytes_sent_per_second;
            received_per_sec += info.bytes_received_per_second;
            max_packet_loss = f64::max(max_packet_loss, info.packet_loss);
            histogram!("rift_client_rtt_seconds").record(info.rtt);
        }
    }
    gauge!("rift_net_bytes_sent_per_sec").set(sent_per_sec);
    gauge!("rift_net_bytes_received_per_sec").set(received_per_sec);
    gauge!("rift_packet_loss_ratio").set(max_packet_loss);
}

fn disconnect_code(reason: &DisconnectReason) -> &'static str {
    match reason {
        DisconnectReason::Transport => "transport",
        DisconnectReason::DisconnectedByClient => "by_client",
        DisconnectReason::DisconnectedByServer => "by_server",
        DisconnectReason::PacketSerialization(_) => "packet_serialization",
        DisconnectReason::PacketDeserialization(_) => "packet_deserialization",
        DisconnectReason::ReceivedInvalidChannelId(_) => "invalid_channel_id",
        DisconnectReason::SendChannelError { .. } => "send_channel_error",
        DisconnectReason::ReceiveChannelError { .. } => "receive_channel_error",
    }
}

/// What tells the server to stop: a termination signal, or its stdin closing when it watches it.
struct Stop {
    signals: Arc<AtomicU32>,
    stdin: Option<StdinClosed>,
}

impl Stop {
    fn watch(stdin: bool) -> Stop {
        let signals = Arc::new(AtomicU32::new(0));
        let raise = signals.clone();
        ctrlc::set_handler(move || {
            raise.fetch_add(1, Ordering::Relaxed);
        })
        .expect("install stop handler");
        Stop {
            signals,
            stdin: stdin.then(StdinClosed::watch),
        }
    }

    fn asked(&self) -> bool {
        self.signals.load(Ordering::Relaxed) > 0
            || self.stdin.as_ref().is_some_and(StdinClosed::is_closed)
    }

    /// Whether it was signalled to stop again since it first was.
    fn insisted(&self) -> bool {
        self.signals.load(Ordering::Relaxed) > 1
    }
}

struct Conn {
    world: WorldName,
    entity: Entity,
    client: ClientId,
}

// Logged, so whatever happened can be played out again.
fn seeded(configured: Option<u64>) -> u64 {
    let seed = configured.unwrap_or_else(Rng::random_seed);
    println!("rng seed {seed}");
    seed
}

/// The whole connection bundle is spawned in one call so `Add` observers on any of its
/// components observe the complete connection, `Identity` included.
fn spawn_conn(
    app: &mut App,
    client: ClientId,
    link: ClientLink,
    identity: AccountIdentity,
) -> Entity {
    app.world_mut().spawn((link, client, identity)).id()
}

/// Every travelling player's character placed in the world of the place it is bound for, its
/// connections with it: the instance it was let into, or the world everyone in the area shares.
fn travel(worlds: &mut AreaWorlds, conns: &mut HashMap<u64, Conn>, lobby: &mut Lobby) {
    let travelers: Vec<_> = worlds
        .made()
        .filter(|app| player::any_present(app.world()))
        .flat_map(|app| transition::departing(app.world_mut()))
        .collect();
    for traveler in travelers {
        let dest = WorldName {
            area: traveler.dest_area,
            instance: traveler.instance.map(|run| run.id),
        };
        if let Some(run) = traveler.instance {
            worlds.app(dest).insert_resource(run);
        }
        let client = traveler.played.client;
        move_client(worlds, conns, client, dest);
        lobby.places.insert(client, dest);
        transition::arrive(worlds.app(dest).world_mut(), traveler);
    }
}

/// Every connection of `client` handed over to the world `dest`, which shows them that world
/// afresh.
fn move_client(
    worlds: &mut AreaWorlds,
    conns: &mut HashMap<u64, Conn>,
    client: ClientId,
    dest: WorldName,
) {
    for conn in conns.values_mut().filter(|conn| conn.client == client) {
        let mut leaving = worlds.app(conn.world).world_mut().entity_mut(conn.entity);
        let identity = leaving
            .take::<AccountIdentity>()
            .expect("a connection's identity");
        let link = leaving.take::<ClientLink>().expect("a connection's link");
        leaving.despawn();
        conn.world = dest;
        conn.entity = spawn_conn(worlds.app(dest), client, link.hand_over(), identity);
    }
}

/// The saved character a connection joins as, and what the game changing did to it.
fn saved_character(loaded: LoadedCharacter) -> (JoinAs, Vec<GameChange>) {
    let saved = loaded.saved;
    let join_as = JoinAs {
        snapshot: saved.character,
        start: loaded.start,
        origin: JoinOrigin::Saved {
            saved: SavedAs {
                id: saved.id,
                place: saved.place,
            },
            at: saved.saved_at,
            told: saved.told,
        },
    };
    (join_as, loaded.changes)
}

#[derive(Clone)]
struct TestCharacters {
    content: Content,
    pending: Arc<Mutex<HashMap<AccountId, JoinAs>>>,
    online: OnlineCharacters,
    stages: Sender<StageAsked>,
}

impl TestCharacters {
    fn take(&self, account: &AccountId) -> Option<JoinAs> {
        self.pending.lock().expect("pending lock").remove(account)
    }

    /// The name of the test character staged for `account`, waiting for it to join.
    fn staged(&self, account: &AccountId) -> Option<String> {
        self.pending
            .lock()
            .expect("pending lock")
            .get(account)
            .map(|join_as| join_as.snapshot.name.clone())
    }
}

#[derive(Clone)]
enum Auth {
    Oidc(Arc<Mutex<oidc::TokenVerifier>>),
    Fake,
}

#[derive(Clone)]
struct Http {
    sessions: PendingSessions,
    minter: TokenMinter,
    auth: Auth,
    test_characters: Option<TestCharacters>,
    served: Arc<ServedContent>,
    content: Content,
    characters: AccountCharacters,
    game: service::GameInfo,
    day: ServedDay,
}

async fn serve_http(
    listener: tokio::net::TcpListener,
    http: Http,
    metrics: service::PrometheusHandle,
) {
    let mut router = axum::Router::new()
        .route("/session", post(session))
        .route(CHARACTERS_ROUTE, get(characters).post(create_character))
        .route(CHARACTER_NAME_ROUTE, post(character_name))
        .route(
            &format!("{CHARACTERS_ROUTE}/{{id}}"),
            delete(delete_character),
        )
        .route("/health", get(health))
        .route(service::GAME_INFO_ROUTE, get(game))
        .route(MANIFEST, get(manifest))
        .route(&format!("{FILES}{{hash}}"), get(content_file));
    if http.test_characters.is_some() {
        router = router
            .route(TEST_CHARACTER_ROUTE, post(test_character))
            .route(STAGING_ROUTE, post(stage_scene));
    }
    let router = service::track(router.with_state(http), metrics);
    axum::serve(listener, router).await.expect("axum serves");
}

async fn game(State(http): State<Http>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        serde_json::to_string(&http.game).expect("the game's info serializes"),
    )
        .into_response()
}

async fn manifest(State(http): State<Http>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        serde_json::to_string(&http.served.manifest).expect("manifest serializes"),
    )
        .into_response()
}

async fn content_file(
    State(http): State<Http>,
    axum::extract::Path(hash): axum::extract::Path<String>,
) -> Response {
    if !well_formed_hash(&hash) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match http.served.file(&hash) {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            bytes.to_vec(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn session(State(http): State<Http>, headers: HeaderMap, body: String) -> Response {
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let request: SessionRequest = match serde_json::from_str(&body) {
        Ok(request) => request,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    if request.build != version::build() {
        return (StatusCode::CONFLICT, "the server runs another build").into_response();
    }
    if request.content != http.served.manifest.index.hash {
        return (StatusCode::CONFLICT, "the server serves other content").into_response();
    }

    let staged = http.staged(&identity.id).is_some();
    let found = patient(
        http.characters
            .session(&identity.id, request.character.as_ref(), staged),
    )
    .await;
    let found = match found {
        Ok(Ok(found)) => {
            let source = match &found {
                SessionCharacter::InPlay => "in_play",
                SessionCharacter::Read(_) => "saved",
            };
            counter!(SIGN_INS, "character" => source).increment(1);
            found
        }
        Ok(Err(refusal)) => {
            counter!(SIGN_INS, "character" => "refused").increment(1);
            let status = match refusal {
                SessionRefusal::NoneChosen => StatusCode::BAD_REQUEST,
                SessionRefusal::Unknown => StatusCode::NOT_FOUND,
                SessionRefusal::AnotherInWorld { .. } => StatusCode::CONFLICT,
            };
            return json_answer(&http, status, &refusal);
        }
        Err(problem) => {
            counter!(SIGN_INS, "character" => "unreachable").increment(1);
            eprintln!("the sign-in of {} is refused: {problem}", identity.id.0);
            return (StatusCode::SERVICE_UNAVAILABLE, RECORDS_UNREACHABLE).into_response();
        }
    };

    let client_id = getrandom::u64().expect("os entropy for a client id");
    http.sessions.put(SessionTicket(client_id), identity, found);
    (
        [
            (header::CONTENT_TYPE, "text/plain"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        token_text(&http.minter.mint(client_id)),
    )
        .into_response()
}

/// The account's characters, the last played first.
async fn characters(State(http): State<Http>, headers: HeaderMap) -> Response {
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let staged = http.staged(&identity.id);
    let day = DayTold {
        now: UnixMillis::from(SystemTime::now()),
        day: http.day.get(),
    };
    match patient(http.characters.roster(&identity.id, staged, day)).await {
        Ok(roster) => json_answer(&http, StatusCode::OK, &roster),
        Err(problem) => unreachable_records(&problem),
    }
}

async fn create_character(State(http): State<Http>, headers: HeaderMap, body: String) -> Response {
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let asked = match parse_in::<CreateCharacter>(&http.content, &body) {
        Ok(asked) => asked,
        Err(rejection) => return rejection.into_response(),
    };
    let now = UnixMillis::from(SystemTime::now());
    match patient(http.characters.create(&identity.id, asked, now)).await {
        Ok(Ok(card)) => json_answer(&http, StatusCode::CREATED, &card),
        Ok(Err(refusal)) => json_answer(&http, StatusCode::CONFLICT, &refusal),
        Err(problem) => unreachable_records(&problem),
    }
}

async fn character_name(State(http): State<Http>, headers: HeaderMap, body: String) -> Response {
    if let Err(status) = resolve(&http, &headers) {
        return status.into_response();
    }
    let asked: CharacterNameAsked = match serde_json::from_str(&body) {
        Ok(asked) => asked,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    match patient(http.characters.name_verdict(&asked.name)).await {
        Ok(verdict) => json_answer(&http, StatusCode::OK, &verdict),
        Err(problem) => unreachable_records(&problem),
    }
}

async fn delete_character(
    State(http): State<Http>,
    axum::extract::Path(id): axum::extract::Path<CharacterId>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let asked: DeleteCharacter = match serde_json::from_str(&body) {
        Ok(asked) => asked,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    match patient(http.characters.delete(&identity.id, &id, &asked)).await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(DeleteRefusal::Unknown)) => {
            json_answer(&http, StatusCode::NOT_FOUND, &DeleteRefusal::Unknown)
        }
        Ok(Err(refusal)) => json_answer(&http, StatusCode::CONFLICT, &refusal),
        Err(problem) => unreachable_records(&problem),
    }
}

/// What `asking` comes to, once the store answers in time.
async fn patient<T>(
    asking: impl Future<Output = Result<T, RecordStoreProblem>>,
) -> Result<T, RecordStoreProblem> {
    tokio::time::timeout(READ_PATIENCE, asking)
        .await
        .map_err(|_| RecordStoreProblem("the store took too long to answer".to_owned()))?
}

/// `answer`, the files it names by their paths, with `status`.
fn json_answer<T: serde::Serialize>(http: &Http, status: StatusCode, answer: &T) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        http.characters.written(answer),
    )
        .into_response()
}

fn unreachable_records(problem: &RecordStoreProblem) -> Response {
    eprintln!("an account's characters are not reached: {problem}");
    (StatusCode::SERVICE_UNAVAILABLE, RECORDS_UNREACHABLE).into_response()
}

impl Http {
    /// The name of the test character staged for `account`, which it joins as without choosing.
    fn staged(&self, account: &AccountId) -> Option<String> {
        self.test_characters
            .as_ref()
            .and_then(|characters| characters.staged(account))
    }
}

/// Counts sign-ins by where their `character` was found: `in_play`, `saved`, `refused` as the
/// account may not play it, or `unreachable` when the store could not be read.
const SIGN_INS: &str = "rift_sign_ins_total";

/// What a sign-in is told when what is saved of its account cannot be read.
const RECORDS_UNREACHABLE: &str = "the game cannot reach its records";

async fn test_character(State(http): State<Http>, headers: HeaderMap, body: String) -> Response {
    let Some(characters) = http.test_characters.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let content = &characters.content;
    let request = match parse_in::<TestCharacterRequest>(content, &body) {
        Ok(request) => request,
        Err(rejection) => return rejection.into_response(),
    };
    let Some(character) = content.by_path::<CharacterSnapshot>(&request.test_character) else {
        return (
            StatusCode::BAD_REQUEST,
            format!("no test character `{}`", request.test_character),
        )
            .into_response();
    };
    let start = request
        .start
        .unwrap_or_else(|| snapshot::start_of(content, character.get(content)));
    if let Err(problem) = area::check_place(content, start) {
        return (StatusCode::BAD_REQUEST, format!("bad start: {problem}")).into_response();
    }
    if start.area.get(content).instance.is_some() {
        let refusal = "bad start: an instanced area is entered through what lets players in";
        return (StatusCode::BAD_REQUEST, refusal).into_response();
    }
    if characters.online.of(&identity.id).is_some() {
        return (StatusCode::CONFLICT, "already in a world").into_response();
    }
    characters.pending.lock().expect("pending lock").insert(
        identity.id,
        JoinAs {
            snapshot: character.get(content).clone(),
            start,
            origin: JoinOrigin::Staged,
        },
    );
    StatusCode::NO_CONTENT.into_response()
}

async fn stage_scene(State(http): State<Http>, headers: HeaderMap, body: String) -> Response {
    let Some(characters) = http.test_characters.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let identity = match resolve(&http, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let staging = match parse_in::<Staging>(&characters.content, &body) {
        Ok(staging) => staging,
        Err(rejection) => return rejection.into_response(),
    };
    let (answer, staged) = tokio::sync::oneshot::channel();
    let asked = StageAsked {
        account: identity.id,
        staging,
        answer,
    };
    if characters.stages.send(asked).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match staged.await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(problem)) => (StatusCode::CONFLICT, problem).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn parse_in<T: DeserializeOwned>(content: &Content, body: &str) -> Result<T, (StatusCode, String)> {
    let (parsed, scope) = with_content(ContentScope::of(content), || {
        serde_json::from_str::<T>(body)
    });
    let parsed = parsed.map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    match scope.leaves().iter().find_map(Leaf::reported) {
        Some(problem) => Err((StatusCode::BAD_REQUEST, problem.to_string())),
        None => Ok(parsed),
    }
}

fn resolve(http: &Http, headers: &HeaderMap) -> Result<AccountIdentity, StatusCode> {
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let token = authorization
        .strip_prefix("Bearer ")
        .unwrap_or(authorization);
    let claims = match &http.auth {
        Auth::Oidc(verifier) => verifier
            .lock()
            .expect("verifier lock")
            .verify::<TokenClaims>(token)
            .ok(),
        Auth::Fake => TokenClaims::read_unverified(token),
    }
    .filter(|claims| !claims.sub.is_empty())
    .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(AccountIdentity::of(&http.content, claims))
}

async fn health(State(http): State<Http>) -> Response {
    let ready = match &http.auth {
        Auth::Oidc(verifier) => verifier.lock().expect("verifier lock").ready(),
        Auth::Fake => true,
    };
    if ready {
        "ok".into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "auth keys unavailable").into_response()
    }
}

fn verifier(settings: oidc::TokenCheckSettings) -> Arc<Mutex<oidc::TokenVerifier>> {
    let mut verifier = oidc::TokenVerifier::new(settings);
    match verifier.warm() {
        Ok(()) => println!("auth enabled, issuer {}", verifier.issuer()),
        Err(error) => println!(
            "auth enabled, issuer {} (jwks warm-up failed: {error})",
            verifier.issuer()
        ),
    }
    Arc::new(Mutex::new(verifier))
}
