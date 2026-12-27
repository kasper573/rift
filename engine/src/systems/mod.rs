pub mod account;
pub mod actor;
pub mod aim;
pub mod area;
pub mod area_instance;
pub mod area_map;
pub mod attention;
pub mod belongings;
pub mod budgets;
pub mod build;
pub mod chat;
pub mod class;
pub mod combat;
pub mod command;
pub mod crafting;
pub mod dialogue;
pub mod duration;
pub mod emote;
pub mod equipment;
pub mod frame_rate;
pub mod friend;
pub mod held_ground;
pub mod history;
pub mod hud;
pub mod identity;
pub mod input;
pub mod interact;
pub mod interface;
pub mod item;
pub mod launch;
pub mod liquid;
pub mod mail;
pub mod market;
pub mod memory;
pub mod mention;
pub mod messages;
pub mod mount;
pub mod movement;
pub mod notification;
pub mod npc;
pub mod party;
pub mod player;
pub mod population;
pub mod probe;
pub mod prompt;
pub mod quest;
pub mod reach;
pub mod region;
pub mod requirement;
pub mod resource;
pub mod reward;
pub mod roster;
pub mod save;
pub mod screen;
pub mod settings;
pub mod shield;
pub mod shop;
pub mod skill;
pub mod sleep;
pub mod social_request;
pub mod society;
pub mod spawner;
pub mod staging;
pub mod stat;
pub mod status;
pub mod terminal;
pub mod trade;
pub mod view;
pub mod visibility;
pub mod way;
pub mod window;
pub mod worlds;

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::{Entity, ResMut, Resource, World};
use bevy_replication::FromClient;
use schemars::JsonSchema;

use crate::core::assets::SyncedAssetReader;
use crate::core::audio::Hearing;
use crate::core::audio::playback::{SfxDef, SfxPlugin};
use crate::core::audio::soundscape::SoundscapePlugin;
use crate::core::babble::{BabblePlugin, Speech};
use crate::core::card::{CardHandling, CardStyleRow};
use crate::core::content::sync::SyncedContent;
use crate::core::content::{
    Content, ContentFolder, ContentProblem, ContentRegistry, ContentVersion, GameText, LoadPurpose,
    LoadReport, Loading, MadeBefore, RowCheck, SETTINGS_FILE, SchemaMark, SettingsFile,
    SpareDefault,
};
use crate::core::gui::GuiPlugin;
use crate::core::interpolate::SnapshotPlugin;
use crate::core::math::Rng;
use crate::core::net::auth::Credentials;
use crate::core::net::transport::ClientTransportPlugin;
use crate::core::os::{Http, Profile, SignIn, StartParams};
use crate::core::render::Look;
use crate::core::render::{HardwareAdapterPlugin, WorldRenderPlugin};
use crate::core::script::{Instances, Scripts, Vocabulary};
use crate::core::stage::StagePlugin;
use crate::core::text::{Lettering, SpanKinds, StyledTextPlugin, Typing};
use crate::core::tick::{self, Tick};
use crate::core::time::{DayClock, TimeCourse, WallClock, WeatherClock};
use crate::core::units::{Hertz, HourOfDay, Meters, Seconds, WindowPx};
use crate::core::vfx::Stages;
use crate::core::vfx::render::VfxRenderPlugin;
use crate::systems::area::AreaId;
use crate::systems::input::map::Controls;
use crate::systems::interface::InterfaceSettings;

pub const TICK_HZ: Hertz = Hertz(30.0);

/// Replication serialization is the dominant server cost and scales with its rate, so state goes out
/// every Nth tick (clients interpolate between the sparser snapshots) rather than every tick.
pub const REPLICATION_INTERVAL: u64 = 3;

pub const REPLICATION_PERIOD: Seconds = Seconds(REPLICATION_INTERVAL as f32 / TICK_HZ.0);

pub fn protocol(app: &mut App) {
    identity::register(app);
    actor::register(app);
    notification::register(app);
    area::register(app);
    attention::register(app);
    combat::register(app);
    dialogue::register(app);
    stat::register(app);
    status::register(app);
    shield::register(app);
    equipment::register(app);
    history::register(app);
    save::notice::register(app);
    social_request::register(app);
    society::view::register(app);
    friend::register(app);
    mail::register(app);
    party::register(app);
    mount::register(app);
    area_instance::register(app);
    trade::register(app);
    market::register(app);
    item::register(app);
    class::register(app);
    skill::register(app);
    memory::told::register(app);
    movement::register(app);
    interact::register(app);
    npc::register(app);
    shop::register(app);
    prompt::register(app);
    crafting::register(app);
    resource::register(app);
    quest::register(app);
    player::register(app);
    reach::register(app);
    chat::register(app);
    emote::register(app);
    visibility::register(app);
    plug_ins(app.world_mut());
}

/// The kinds of request between players the engine's systems bring.
pub fn request_sources() -> Vec<social_request::SocialRequestSource> {
    vec![
        friend::request_source(),
        party::request_source(),
        trade::request_source(),
    ]
}

/// Wires each system's say into the registries other systems read, so neither names the other: what
/// an actor's effective stats are made of, and what draws a player's attention.
pub fn plug_ins(world: &mut World) {
    world.init_resource::<stat::Sources>();
    world.init_resource::<attention::MarkSources>();
    world.init_resource::<attention::BadgeSources>();
    world.init_resource::<chat::Sources>();
    chat::source(world, chat::area_channel());
    chat::source(world, party::chat_channel());
    stat::source(world, status::traits::boosts);
    stat::source(world, shield::source);
    stat::source(world, class::level_stats);
    attention::badge_source(world, dialogue::talking);
    attention::mark_source(world, interact::marks);
    attention::mark_source(world, shop::marks);
    attention::mark_source(world, crafting::marks);
    attention::mark_source(world, quest::marks);
}

/// What an area's server keeps besides its entities: the game's content and the scripts and parties
/// built from it, who plays, where everyone stands and who sees them, who is on their way out, the
/// clocks of regeneration, resets and conversations, and the messages its systems pass one another.
pub fn area_state(world: &mut World, content: &Content) {
    use bevy_ecs::message::MessageRegistry;

    insert_content(world, content);
    world.init_resource::<crate::core::work::NoFrames>();
    world.init_resource::<Instances>();
    world.init_resource::<player::Players>();
    world.init_resource::<player::Connected>();
    world.init_resource::<player::Unwelcomed>();
    world.init_resource::<player::Departures>();
    world.init_resource::<player::roster::ServerRoster>();
    world.init_resource::<player::roster::Enrollment>();
    world.init_resource::<player::roster::EnrollmentQuery>();
    world.init_resource::<player::errand::Errands>();
    world.init_resource::<society::ServerSociety>();
    world.init_resource::<society::SocietyAsks>();
    world.init_resource::<area_instance::AreaInstanceTally>();
    world.init_resource::<trade::Trades>();
    world.init_resource::<combat::RegenAt>();
    world.init_resource::<skill::reset::PendingResets>();
    world.init_resource::<window::WindowSteps>();
    world.init_resource::<crate::core::chunk::ChunkIndex>();
    world.init_resource::<npc::Packs>();
    world.init_resource::<spawner::SpawnerEntries>();
    world.init_resource::<area::object::PlacedObjects>();
    world.init_resource::<population::Inhabitants>();
    world.init_resource::<area::weather::ServerSky>();
    world.init_resource::<area::sky::Sky>();
    world.init_resource::<area::sky::DayWatch>();
    world.init_resource::<area::rain::ServerShelters>();
    world.insert_resource(sleep::Sleep::of(content));
    world.insert_resource(held_ground::HeldGround::of(content));
    MessageRegistry::register_message::<combat::Died>(world);
    MessageRegistry::register_message::<combat::credit::KillCredited>(world);
    world.add_observer(player::greet);
    world.add_observer(player::client_left);
    world.add_observer(equipment::reflect);
    world.add_observer(resource::take_out);
    world.add_observer(resource::put_away);
}

/// The content, its settings and the scripts and parties built from it, as every world playing it
/// reads them.
pub fn insert_content(world: &mut World, content: &Content) {
    let settings = content.built::<GameSettings>();
    world.insert_resource(settings.look);
    world.insert_resource(settings.cards);
    world.insert_resource(settings.typing);
    world.insert_resource(settings.lettering);
    world.insert_resource(settings.speech);
    world.insert_resource(settings.hearing);
    world.insert_resource(settings.clone());
    let bodies = movement::Bodies::of(content).expect("a game that loaded knows its bodies");
    world.insert_resource(bodies);
    world.insert_resource(movement::Spots::new(bodies));
    let parties = quest::parties(content).expect("a game that loaded knows its parties");
    world.insert_resource(parties.clone());
    world.insert_resource(content.built::<Scripts>().clone());
    world.insert_resource(content.clone());
}

#[derive(Resource, Clone, Copy)]
pub struct WorldArea(pub AreaId);

#[derive(JsonSchema, Resource, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameSettings {
    /// What the game is called.
    pub name: GameText,
    /// The version of the engine's files the game is written in.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub content_version: ContentVersion,
    /// Where every new character starts.
    pub start: area::Place,
    /// What a player may call a character.
    pub names: player::names::CharacterNameRules,
    /// What an account may be, by what its sign-in says of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<account::AccountRole>,
    /// What every character has, whatever their class.
    pub player: player::PlayerSettings,
    /// The game's clock. Without one, the light of every area stands as it is written.
    #[schemars(title = "A clock")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daylight: Option<area::DayCycle>,
    /// The sign that stands where someone lives while they are away, unless their notice names one
    /// of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absence_sign: Option<npc::AbsenceSign>,
    /// How far a player sees: what their client is told of, and so all they may aim at, reach
    /// for or speak to.
    pub sight: Meters,
    /// How far away, in a straight line, any walk may be headed.
    ///
    /// Farther travel goes in legs.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "Walks headed within")]
    pub walk_destination_radius: Meters,
    /// The longest any one walk may be, winding included: a goal only a longer way leads to is
    /// out of reach.
    #[schemars(title = "Longest walk")]
    pub walk_distance_cap: Meters,
    /// How far a player's map of the ground around them reaches, at each step they may choose.
    #[schemars(title = "The map reaches")]
    pub map_reaches: area_map::MapReaches,
    /// How long a fallen npc that never comes back lies before it is gone.
    #[schemars(title = "The fallen lie for")]
    pub corpses_linger: Seconds,
    /// How long until a fallen npc is back, where what places it doesn't say.
    #[schemars(title = "Comes back after")]
    pub respawn: Seconds,
    /// How long a character's claim on a foe holds after their last hit.
    ///
    /// Whoever holds it when the foe falls is credited with the fall, and what it drops is theirs.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "A claim lasts")]
    pub claims_last: Seconds,
    /// How much resistances and weaknesses may change a blow.
    pub resistance: combat::ResistanceSettings,
    /// How much of a blow Armor stops.
    pub armor: combat::ArmorSettings,
    /// The numbers bursting out of actors, by how much a blow took.
    pub damage_numbers: Vec<notification::pop::DamageNumber>,
    /// Those of the damage taken, where they have steps and sizes of their own.
    #[schemars(transform = SchemaMark::Blank.with("the damage numbers, in their colour for damage taken"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage_taken: Option<Vec<notification::pop::DamageTakenNumber>>,
    pub vital_bars: stat::bars::VitalBarStyles,
    pub slots: SlotCounts,
    pub drops: DroppedItems,
    pub cards: CardHandling,
    /// The pictures, sounds, effects and colours the interface asks for by name.
    #[serde(default)]
    pub interface: InterfaceSettings,
    /// The keys and the buttons of the mouse that set off each action.
    #[serde(default)]
    pub controls: Controls,
    pub reading: ReadingPace,
    pub notices: NoticeSettings,
    pub typing: Typing,
    pub lettering: Lettering,
    pub speech: Speech,
    pub hearing: Hearing,
    pub look: Look,
    pub dialogue_shots: dialogue::camera::DialogueShots,
    pub relations: SideRelations,
    pub history: history::HistorySettings,
    /// How close one must be to somebody or something, unless it says its own.
    pub reach: ReachSettings,
    /// How many ways to go on the terminal offers at the most for a command being typed, and how
    /// many players a search by name lists.
    pub suggestions: u32,
    /// The fewest letters of a name a search for a player goes by, as friends and party invites
    /// search.
    #[schemars(title = "Letters to search")]
    pub search_letters: u32,
    /// How many saves fail in a row before players are told the game is not being saved.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "Failed saves told")]
    pub unsaved_told_after: u32,
    /// How long a character stays in the world once its player is gone, however they left. At
    /// zero it is gone at once.
    #[schemars(title = "Characters linger for")]
    pub lingers_for: Seconds,
    pub requests: social_request::RequestSettings,
    pub chat: chat::ChatSettings,
    /// How friends work. A game without it has no friends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friends: Option<friend::FriendSettings>,
    /// How mail works. A game without it has no mail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<mail::MailSettings>,
    /// How parties work. A game without it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<party::PartySettings>,
    /// How players trade. A game without it has no trading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade: Option<trade::TradeSettings>,
    /// How the market works. A game without it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<market::MarketSettings>,
}

/// How close one must be to talk to somebody and to use a thing.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ReachSettings {
    /// How close one must be to talk to somebody.
    pub talk: Meters,
    /// How close one must be to use a thing.
    #[serde(rename = "use")]
    pub to_use: Meters,
}

/// How much a character keeps.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SlotCounts {
    /// Stacks of items in a bag.
    pub bag: u32,
    /// Slots of the player bar, however a player lays them out.
    pub hotbar: u32,
    /// Quests under way at once.
    pub quest_log: u32,
}

/// How the sides stand to each other: the players' characters, the npcs friendly to them and the
/// npcs hostile to them.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SideRelations {
    /// Characters to each other.
    #[schemars(title = "Players to each other")]
    pub characters: combat::Regard,
    #[schemars(title = "Players and friendly creatures")]
    pub characters_and_friendly: combat::Regard,
    #[schemars(title = "Players and hostile creatures")]
    pub characters_and_hostile: combat::Regard,
    /// Friendly npcs to each other.
    #[schemars(title = "Friendly creatures")]
    pub friendly: combat::Regard,
    /// Npcs of different packs, unless both are friendly.
    #[schemars(title = "Creatures of different packs")]
    pub npcs_apart: combat::Regard,
}

/// How long notices take to read: each stays a glance and a little longer for every word, and
/// stays at least a glance before a newer one in its place replaces it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ReadingPace {
    /// How long any notice stays, however short.
    pub glance: Seconds,
    /// How much longer it stays for each of its words.
    pub per_word: Seconds,
}

impl ReadingPace {
    /// How long a notice of `words` stays.
    pub fn of(self, words: usize) -> Seconds {
        Seconds(self.glance.0 + self.per_word.0 * words as f32)
    }
}

/// How the notices that aren't read move, and how many reach a player.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct NoticeSettings {
    /// How long a number bursting out of an actor flies before it is gone.
    pub pops_last: Seconds,
    /// How long an area stands settled after it comes into view before its intro lands, so the
    /// title and its sound don't arrive on the frame the transition ends.
    pub intro_after: Seconds,
    /// How many lines the notification feed shows at once. The oldest make way for new ones.
    pub feed_rows: u32,
    /// The rate limit on the notifications a player is told live.
    pub budget: notification::budget::NotificationBudget,
}

/// What becomes of items on the ground.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct DroppedItems {
    /// How long an item lies on the ground, unless what dropped it says otherwise.
    #[schemars(title = "They lie for")]
    pub last: Seconds,
    /// How far from where they fell several items lie, around it.
    pub scatter: Meters,
    /// How close a character comes to an item to pick it up.
    pub pickup_reach: Meters,
    /// How far from an item on the ground a click still picks it.
    pub click_reach: Meters,
    /// How wide the line round an item is while the player asks for the names of items.
    pub outline: WindowPx,
    /// How wide the line round an item is while the pointer rests on it.
    pub outline_hover: WindowPx,
    /// The smallest an item is drawn across as it lies: a smaller model is scaled up to it.
    pub least_size: Meters,
    /// How long before it is gone an item pulses and its mark on the ground fades.
    pub fades_for: Seconds,
    /// How far from a player's character their items are named when they ask for names.
    pub names_reach: Meters,
    /// How many names of items show at once at the most.
    #[schemars(title = "Most names")]
    pub names_shown: u32,
    /// How many items play the vfx of their rarity at once at the most.
    #[schemars(title = "Most effects")]
    pub effects_shown: u32,
}

/// How the server runs its world's day and weather as it starts them: what staging returns the
/// world to once a bench is done holding either.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct ServerClocks {
    pub day: Option<TimeCourse<HourOfDay>>,
    pub weather: TimeCourse<usize>,
}

/// Runs the world's day and weather on `clocks`, as the server does from its start.
pub fn start_clocks(world: &mut World, clocks: ServerClocks) {
    world.insert_resource(DayClock(clocks.day));
    world.insert_resource(WeatherClock(Some(clocks.weather)));
    world.insert_resource(clocks);
}

/// Runs the world's day on `day` from now on, and tells every player in it.
pub fn run_day(world: &mut World, day: Option<TimeCourse<HourOfDay>>) {
    world.insert_resource(DayClock(day));
    player::tell_clocks(world);
}

pub fn server_app(
    area: AreaId,
    ordinal: u64,
    rng_seed: u64,
    clock: WallClock,
    day: Option<TimeCourse<HourOfDay>>,
    weather: TimeCourse<usize>,
    content: &Content,
) -> App {
    use bevy_app::{First, PostUpdate, Startup, Update};
    use bevy_ecs::schedule::{IntoScheduleConfigs, Schedules, SingleThreadedExecutor};
    use bevy_replication::{Sending, ServerReplicationPlugin};

    let mut app = App::new();
    app.insert_resource(WorldArea(area));
    app.insert_resource(clock);
    start_clocks(app.world_mut(), ServerClocks { day, weather });
    app.insert_resource(input::map::InputMap::new(content));
    app.add_plugins(bevy_time::TimePlugin);
    // Every tick steps the same span of game time however long it took, so a seeded world plays out
    // alike tick for tick.
    app.insert_resource(bevy_time::TimeUpdateStrategy::ManualDuration(
        TICK_HZ.period(),
    ));
    app.insert_resource(Rng::for_world(rng_seed, ordinal));
    app.insert_resource(identity::Names::for_world(ordinal));
    app.add_plugins(ServerReplicationPlugin {
        sending: Sending::ByHost,
        bound: Some(budgets::SERVER_SEND),
    });
    app.insert_resource(client_decode_scope(content));
    app.insert_resource(CLIENT_ALLOWANCE);
    protocol(&mut app);
    app.insert_resource(visibility::interest());
    area_state(app.world_mut(), content);
    // Seed the phase by the world's ordinal so worlds replicate on different ticks, spreading the
    // serialization load across ticks instead of spiking every Nth tick in lockstep.
    app.insert_resource(ReplicationClock(ordinal))
        .add_systems(Startup, spawn_scripts)
        .add_systems(
            First,
            (
                (area::weather::turn_sky, player::welcome).chain(),
                advance_replication_clock,
                (sleep::settle, held_ground::settle, area::warp::landings).chain(),
            ),
        )
        .add_systems(
            PostUpdate,
            (movement::file_by_chunk, region::locate_players),
        )
        .add_systems(
            Update,
            (
                (
                    (
                        status::expire,
                        area::vfx::expire,
                        area::vfx::follow,
                        area::spawned::expire,
                        movement::displace::land,
                        actor::held::unwield,
                    )
                        .chain(),
                    player::arrival_holds,
                    combat::regen,
                    movement::move_request,
                    combat::request,
                    skill::requests,
                    item::use_item,
                    (item::drop_item, item::arrange_stacks).chain(),
                    (item::pickup_request, resource::gather_request).chain(),
                    (
                        interact::interact_request,
                        trade::requests,
                        market::requests,
                    ),
                    dialogue::requests,
                    (
                        shop::requests,
                        prompt::requests,
                        crafting::requests,
                        actor::look_change::requests,
                    )
                        .chain(),
                    quest::requests,
                    (emote::requests, emote::rise).chain(),
                    (
                        equipment::equip_requested,
                        equipment::unequip,
                        skill::hotbar::settle_basic_attack,
                    )
                        .chain(),
                    (
                        skill::reset::expire,
                        skill::using::cut_barred,
                        visibility::settle_concealed,
                        visibility::tell_perceivers,
                    )
                        .chain(),
                    (actor::playing::progress, resource::swings, crafting::moves).chain(),
                    reach::mirror_engaged,
                    (
                        (combat::credit::credit, reward::kills).chain(),
                        quest::credit,
                        npc::defeated,
                        area_instance::count_defeats,
                    )
                        .chain(),
                )
                    .chain(),
                (tick::run, combat::tell_blows).chain(),
                (
                    item::pickups,
                    (resource::gathering, resource::work).chain(),
                    (interact::interactions, trade::approach).chain(),
                    (dialogue::hold, dialogue::refresh.run_if(replication_tick)).chain(),
                    (
                        window::hold::<shop::ShopVisit>,
                        shop::refresh.run_if(replication_tick),
                    )
                        .chain(),
                    (
                        window::hold::<prompt::PromptSession>,
                        window::hold::<crafting::CraftingSession>,
                        window::hold::<actor::look_change::LookChangeSession>,
                        crafting::work,
                    )
                        .chain(),
                    (
                        window::hold::<area_instance::entrance::EntranceSession>,
                        trade::hold,
                        window::hold::<market::MarketVisit>,
                    ),
                    item::expire_drops,
                    player::join,
                    (
                        save::notice::tell_returned,
                        save::notice::tell_saving,
                        society::view::greet,
                        social_request::requests,
                        friend::requests,
                        mail::requests,
                        mail::overflow,
                        party::requests,
                        mount::seat::requests,
                        (
                            area_instance::requests,
                            area_instance::entrance::requests,
                            area_instance::roster::requests,
                        ),
                        chat::channel::list,
                    ),
                    player::linger,
                    player::respawn,
                    (
                        npc::clear_fallen,
                        spawner::tend,
                        population::tend,
                        npc::dismiss,
                    )
                        .chain(),
                    combat::defeats,
                    chat::hear,
                    (command::run, command::retire, command::complete::answer).chain(),
                    chat::speak,
                    belongings::notify_changes,
                    memory::told::tell,
                    history::backfill,
                )
                    .chain(),
            )
                .chain(),
        );
    app.insert_resource(tick_planners());

    // The schedules run single-threaded: the parallel work, an area's planners and the areas'
    // ticks side by side, all runs on one pool, and bevy's executor would fan systems out onto a
    // pool of its own beside it and oversubscribe the cores.
    for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
        schedule.set_executor(SingleThreadedExecutor::new());
    }
    app
}

/// The planners of an area's tick, in the order their plans are written: what every script,
/// body, walk, skill use, status and quest comes to, and what each client is told of it, worked out
/// on every core at once from the world as the tick found it.
fn tick_planners() -> Tick {
    let mut tick = Tick::default();
    tick.add((
        status::aspect::SettleAspects::default(),
        status::aspect::TickAspects::default(),
        skill::using::StepSkillUses::default(),
        roster::ListRoster::default(),
        area::object::TrackUnderfoot::default(),
        npc::ApproachWatchers::default(),
        crate::core::script::run::FlowRunner::default(),
        npc::body::DriveBodies::default(),
        movement::AdvanceWalks::default(),
    ));
    tick.add((
        liquid::immerse::Immerse::default(),
        mount::UnseatRiders::default(),
        stat::SettleVitals::default(),
        shield::SettleShields::default(),
        actor::SettleActions::default(),
        attention::MarkAttention::default(),
        quest::AnnounceQuests::default(),
        visibility::SendSights::default(),
    ));
    tick
}

pub fn start_server(app: &mut App) {
    app.finish();
    app.cleanup();
    app.update();
}

pub fn from_client<M: Message>(world: &mut World, conn: Entity, message: M) {
    world.write_message(FromClient {
        client: conn,
        message,
    });
}

/// The game client's app. With `driver`, its probe answers the driver waiting at that address,
/// and its systems are timed for it.
pub fn client_app(
    profile: Profile,
    http: Http,
    params: StartParams,
    driver: Option<std::net::SocketAddr>,
) -> App {
    use bevy::prelude::*;

    let credentials = match &params.sign_in {
        SignIn::Token(token) => Some(Credentials::from_access_token(token)),
        SignIn::AnyAccount | SignIn::Browser(_) => None,
    };

    let mut app = App::new();
    if driver.is_some() {
        probe::time_systems(&mut app);
    }
    let files = SyncedAssetReader::default();
    app.insert_resource(files.clone());
    app.insert_resource(Rng::from_entropy());
    files.register(&mut app);
    app.add_plugins(
        DefaultPlugins
            .set(bevy::log::LogPlugin {
                filter: format!("{},symphonia=warn", bevy::log::DEFAULT_FILTER),
                custom_layer: probe::timing_layer,
                ..default()
            })
            .set(ImagePlugin::default_nearest())
            .set(bevy::app::TaskPoolPlugin {
                task_pool_options: crate::core::jobs::view_threads(usize::MAX),
            }),
    );
    // The client shows a world the server plays out in real time, so a frame however long moves it
    // on by all the time the frame took, as the server's world moved on, rather than by the most the
    // engine otherwise lets one frame take.
    app.world_mut()
        .resource_mut::<Time<Virtual>>()
        .set_max_delta(std::time::Duration::MAX);
    app.insert_resource(params)
        .insert_resource(profile)
        .insert_resource(http)
        .add_plugins((
            GuiPlugin,
            StagePlugin,
            StyledTextPlugin,
            ClientTransportPlugin,
            SnapshotPlugin {
                period: REPLICATION_PERIOD,
            },
            WorldRenderPlugin,
            HardwareAdapterPlugin,
            VfxRenderPlugin,
            SfxPlugin,
            SoundscapePlugin,
            BabblePlugin,
        ))
        .add_plugins((
            screen::ClientScreenPlugin { credentials },
            area::render::AreaRenderPlugin,
            (
                actor::render::ActorRenderPlugin,
                actor::portrait::PortraitPlugin,
                actor::plate::PlatePlugin,
            ),
            movement::MovementRenderPlugin,
            combat::render::CombatRenderPlugin,
            (
                item::render::ItemRenderPlugin,
                item::plates::ItemPlatePlugin,
            ),
            resource::render::ResourceRenderPlugin,
            view::CameraFollowPlugin,
            visibility::SightEdgePlugin,
            dialogue::camera::DialogueCameraPlugin,
            player::session::ClientSessionPlugin,
            input::PlayerInputPlugin,
            held_ground::ClientHeldGroundPlugin,
            emote::wheel::EmoteWheelPlugin,
        ))
        .add_plugins(budgets::VideoBudgetPlugin(budgets::client))
        .add_plugins((
            settings::plugin,
            hud::HudPlugin,
            dialogue::stage::DialogueStagePlugin,
            notification::NotificationPlugin,
            history::widget::HistoryPlugin,
            shop::counter::ShopCounterPlugin,
            prompt::tray::PromptTrayPlugin,
            crafting::panel::CraftingPanelPlugin,
            item::card::ItemCardPlugin,
            skill::client::SkillClientPlugin,
            quest::card::QuestCardPlugin,
            quest::log::QuestLogPlugin,
            quest::tracker::QuestTrackerPlugin,
            terminal::TerminalPlugin,
            frame_rate::FrameRatePlugin,
        ))
        .add_plugins((
            area_map::AreaMapPlugin,
            party::frames::PartyFramesPlugin,
            save::notice::SavingNoticePlugin,
            social_request::card::plugin,
            society::tab::plugin,
            friend::page::plugin,
            mail::page::plugin,
            party::page::plugin,
            mount::render::MountRenderPlugin,
            mount::plate::plugin,
            area_instance::plate::plugin,
            area_instance::entrance::plugin,
            area_instance::gather::plugin,
        ))
        .add_plugins((
            trade::window::plugin,
            market::window::plugin,
            actor::look_change_window::LookChangeWindowPlugin,
            actor::options::plugin,
            item::bag_view::BagViewPlugin,
        ));
    if let Some(driver) = driver {
        probe::install(&mut app, driver);
    }
    app.add_plugins(crate::core::jobs::FramesOnOneThread);
    app
}

/// One tick of one area's world. The world is stepped rather than its `App`, which can't cross
/// threads; for a headless app this is what `App::update` does.
pub fn step_area(world: &mut World, clock: WallClock) {
    world.insert_resource(clock);
    world.run_schedule(bevy_app::Main);
    world.clear_trackers();
}

pub fn load_content(
    folder: std::sync::Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
) -> Result<Content, LoadReport> {
    crate::core::content::load(
        registry(),
        folder,
        crate::core::content::version::build(),
        outcome,
        purpose,
    )
}

/// Loads a game for whoever is making it, for `purpose`, with what they hold of it from `before`
/// its files changed. What a type's default file lacks is read as `spare` states it.
pub fn load_making(
    folder: std::sync::Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    before: MadeBefore,
    spare: SpareDefault,
) -> Result<Content, LoadReport> {
    crate::core::content::load_making(
        registry(),
        folder,
        crate::core::content::version::build(),
        outcome,
        purpose,
        before,
        spare,
    )
}

/// Loads a game for whoever is making it as far as it reads, where [`load_making`] refuses it:
/// without each thing something is wrong with, and without whatever names one.
pub fn load_around(
    folder: std::sync::Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    spare: SpareDefault,
) -> Result<Content, LoadReport> {
    crate::core::content::load_around(
        registry(),
        folder,
        crate::core::content::version::build(),
        outcome,
        purpose,
        spare,
    )
}

/// Puts `content`, loaded from `synced`, into a client's world, and has the assets the sync changed
/// read again.
pub fn install_content(world: &mut World, synced: SyncedContent, content: Content) {
    let changed = world
        .get_resource::<SyncedContent>()
        .map(|before| synced.changed_assets(before))
        .unwrap_or_default();
    let renamed = world
        .resource::<SyncedAssetReader>()
        .replace(synced.assets.clone());
    for path in changed.iter().chain(&renamed) {
        crate::core::assets::reload(world, path);
    }
    insert_content(world, &content);
    world.insert_resource(input::map::InputMap::new(&content));
    world.insert_resource(synced);
}

/// A whole game: the tables it's made of, its settings, every row the engine itself requires, and
/// every quest and shop within a character's reach.
pub fn registry() -> &'static ContentRegistry {
    use crate::core::content::LoadStep;
    // Built once a process, as its content version hashes every shape it reads.
    static REGISTRY: std::sync::LazyLock<ContentRegistry> = std::sync::LazyLock::new(|| {
        let mut registry = settled_tables();
        registry
            .judges(LoadStep::Whole, interface::slots::check_filled)
            .judges(LoadStep::Whole, input::map::check_bound)
            .judges(LoadStep::Whole, quest::check_reached)
            .judges(LoadStep::Whole, shop::check_reached)
            .judges(LoadStep::Whole, crafting::check_reached);
        registry
    });
    &REGISTRY
}

/// Every table a game is made of, and its settings: a folder of only some of
/// a game's rows, set up to be played, loads through this.
pub fn settled_tables() -> ContentRegistry {
    use crate::core::content::LoadStep;
    let mut registry = tables();
    registry
        .settings::<GameSettings>()
        .builds(LoadStep::Settings, attention::list)
        .builds(LoadStep::Settings, interface::cursors::list)
        .judges(LoadStep::Settings, check_settings)
        .judges(LoadStep::Settings, interface::slots::check)
        .judges(LoadStep::Settings, interact::check_marked);
    registry
}

/// Every table a game is made of and what the engine builds from them, without what a whole game
/// must also provide: a folder of only some of a game's rows loads through this.
pub fn tables() -> ContentRegistry {
    use crate::core::content::LoadStep;
    install_vocabulary();
    install_stages();
    install_spans();
    let mut registry = ContentRegistry::default();
    registry
        .bundle::<SfxDef>()
        .row::<CardStyleRow>()
        .named::<CardStyleRow>()
        .file::<item::ItemDef>()
        .named::<item::ItemDef>()
        .row::<item::rarity::ItemRarityDef>()
        .named::<item::rarity::ItemRarityDef>()
        .row::<equipment::category::EquipmentCategoryDef>()
        .named::<equipment::category::EquipmentCategoryDef>()
        .row::<item::sounds::ItemSoundsDef>()
        .row::<resource::work::WorkDef>()
        .row::<combat::damage_type::DamageTypeDef>()
        .named::<combat::damage_type::DamageTypeDef>()
        .row::<skill::skill_type::SkillTypeDef>()
        .named::<skill::skill_type::SkillTypeDef>()
        .row::<status::status_type::StatusTypeDef>()
        .named::<status::status_type::StatusTypeDef>()
        .list::<memory::MemoryListDef>()
        .named::<memory::MemoryListDef>()
        .named::<memory::MemoryDef>()
        .file::<class::ClassDef>()
        .named::<class::ClassDef>()
        .file::<npc::NpcDef>()
        .named::<npc::NpcDef>()
        .rests_on::<npc::NpcDef, _>(|content| content.try_built::<GameSettings>()?.absence_sign)
        .file::<player::test_character::TestCharacterDef>()
        .named::<player::test_character::TestCharacterDef>()
        .file::<crafting::RecipeBookDef>()
        .file::<quest::QuestDef>()
        .named::<quest::QuestDef>()
        .file::<crate::core::script::RoutineDef>()
        .file::<command::TerminalCommandDef>()
        .file::<shop::ShopDef>()
        .named::<shop::ShopDef>()
        .file::<skill::SkillDef>()
        .named::<skill::SkillDef>()
        .row::<emote::EmoteRow>()
        .named::<emote::EmoteRow>()
        .file::<status::StatusEffectDef>()
        .named::<status::StatusEffectDef>()
        .builds_apart(
            LoadStep::Files,
            crate::core::content::media::check_media,
            crate::core::content::media::measure_again,
        )
        .judges(LoadStep::Files, crate::core::audio::playback::check_copies);
    messages::content(&mut registry);
    actor::content(&mut registry);
    area::content(&mut registry);
    build::content(&mut registry);
    liquid::content(&mut registry);
    way::content(&mut registry);
    crate::core::vfx::content(
        &mut registry,
        &[
            actor::model::plays,
            area::vfx::plays,
            crate::core::vfx::plays,
            interface::slots::plays,
            item::rarity::plays,
            liquid::plays,
            skill::plays,
            status::plays,
        ],
    );
    crate::core::script::bind::content(&mut registry);
    registry
        .judges(LoadStep::Across, shop::check_all)
        .judges(LoadStep::Across, resource::check_all)
        .judges(LoadStep::Across, crafting::check_all)
        .judges(LoadStep::Across, quest::check_all)
        .judges(LoadStep::Settings, command::check_all)
        .judges(LoadStep::Across, area::script::check_places)
        .judges(LoadStep::Whole, area::object::check_named)
        .judges(LoadStep::Across, area::meant::check_said)
        .judges(LoadStep::Across, area::sky::check_times)
        .judges(LoadStep::Across, interact::check_used)
        .judges(LoadStep::Across, item::check_all)
        .builds(LoadStep::Across, quest::build_parties)
        .builds(LoadStep::Across, memory::told::find_on_cards)
        .judges(LoadStep::Across, class::check_all)
        .judges(LoadStep::Across, npc::check_all)
        .judges(LoadStep::Across, skill::check_all)
        .judges(LoadStep::Across, mount::check_all)
        .judges(LoadStep::Across, emote::check_all)
        .judges(LoadStep::Across, item::check_pictures)
        .judges(LoadStep::Across, item::check_looks)
        .judges(LoadStep::Across, item::rarity::check_all)
        .judges(LoadStep::Across, equipment::category::check_all)
        .judges(LoadStep::Across, resource::work::check_all)
        .judges(LoadStep::Across, shield::check_all)
        .judges(LoadStep::Across, status::check_vfx)
        .judges(LoadStep::Across, actor::model::check_vfx)
        .judges(LoadStep::Settings, player::test_character::check_all);
    registry
}

impl SettingsFile for GameSettings {
    fn content_version(&self) -> &ContentVersion {
        &self.content_version
    }

    fn check(&self, check: &mut RowCheck) {
        if let Some(cycle) = &self.daylight {
            cycle.check("/daylight", check);
        }
        check.at_least("/sight", self.sight.0, 0.0, "meters");
        check.at_least(
            "/walk_destination_radius",
            self.walk_destination_radius.0,
            f64::EPSILON,
            "meters",
        );
        check.at_least(
            "/walk_distance_cap",
            self.walk_distance_cap.0,
            self.walk_destination_radius.0,
            "meters, as far as a walk may be headed",
        );
        self.map_reaches.check("/map_reaches", check);
        check.at_least("/corpses_linger", self.corpses_linger.0, 0.0, "seconds");
        check.at_least("/respawn", self.respawn.0, 0.0, "seconds");
        check.at_least("/reach/talk", self.reach.talk.0, 0.0, "meters");
        check.at_least("/reach/use", self.reach.to_use.0, 0.0, "meters");
        check.at_least("/claims_last", self.claims_last.0, 0.0, "seconds");
        self.resistance.check(check);
        self.armor.check(check);
        let numbers = self.damage_numbers.iter();
        notification::pop::check_damage_steps(
            "/damage_numbers",
            numbers.map(|row| (row.from, row.size)),
            check,
        );
        if let Some(taken) = &self.damage_taken {
            let taken = taken.iter().map(|row| (row.from, row.size));
            notification::pop::check_damage_steps("/damage_taken", taken, check);
        }
        self.player.check("/player", check);
        account::AccountRole::check_all(&self.roles, "/roles", check);
        self.vital_bars.check("/vital_bars", check);
        for (field, slots) in [
            ("bag", self.slots.bag),
            ("hotbar", self.slots.hotbar),
            ("quest_log", self.slots.quest_log),
        ] {
            check.at_least(format!("/slots/{field}"), slots, 1, "slots");
        }
        let drops = &self.drops;
        check.at_least("/drops/last", drops.last.0, 0.0, "seconds");
        check.at_least("/drops/scatter", drops.scatter.0, 0.0, "meters");
        check.at_least("/drops/pickup_reach", drops.pickup_reach.0, 0.0, "meters");
        check.at_least("/drops/click_reach", drops.click_reach.0, 0.0, "meters");
        check.at_least("/drops/outline", drops.outline.0, 0.0, "pixels");
        check.at_least("/drops/outline_hover", drops.outline_hover.0, 0.0, "pixels");
        check.at_least("/drops/least_size", drops.least_size.0, 0.0, "meters");
        check.at_least("/drops/fades_for", drops.fades_for.0, 0.0, "seconds");
        check.at_least("/drops/names_reach", drops.names_reach.0, 0.0, "meters");
        check.at_least(
            "/requests/card_shows",
            self.requests.card_shows.0,
            0.0,
            "seconds",
        );
        check.at_least("/chat/lines", self.chat.lines, 1, "lines");
        check.at_least("/chat/within", self.chat.within.0, 0.0, "seconds");
        check.at_least("/chat/kept_lines", self.chat.kept_lines, 1, "lines");
        check.at_least("/search_letters", self.search_letters, 1, "letters");
        check.at_least(
            "/chat/name_colors",
            self.chat.name_colors.len(),
            1,
            "colors",
        );
        if let Some(friends) = &self.friends {
            check.at_least("/friends/most", friends.most, 1, "friends");
            check.at_least("/friends/requests", friends.requests, 1, "requests");
            check.at_least(
                "/friends/request_lasts",
                friends.request_lasts.0,
                0.0,
                "seconds",
            );
        }
        if let Some(mail) = &self.mail {
            check.at_least("/mail/inbox", mail.inbox, 1, "letters");
            check.at_least("/mail/title_length", mail.title_length, 1, "characters");
            check.at_least("/mail/text_length", mail.text_length, 1, "characters");
            check.at_least("/mail/a_minute", mail.a_minute, 1, "letters");
        }
        if let Some(party) = &self.party {
            check.at_least("/party/size", party.size, 2, "members");
            check.at_least("/party/invite_lasts", party.invite_lasts.0, 0.0, "seconds");
            check.at_least("/party/call_lasts", party.call_lasts.0, 1.0, "seconds");
            check.at_least("/party/absent_for", party.absent_for.0, 0.0, "seconds");
            check.at_least("/party/range", party.range.0, 0.0, "meters");
            check.at_least(
                "/party/experience/bonus",
                party.experience.bonus,
                0.0,
                "percent",
            );
        }
        if let Some(trade) = &self.trade {
            check.at_least("/trade/reach", trade.reach.0, 0.0, "meters");
            check.at_least("/trade/slots", trade.slots, 1, "items");
            check.at_least("/trade/accept_waits", trade.accept_waits.0, 0.0, "seconds");
        }
        if let Some(market) = &self.market {
            check.at_least("/market/durations", market.durations.len(), 1, "lengths");
            for (index, duration) in market.durations.iter().enumerate() {
                check.at_least(
                    format!("/market/durations/{index}"),
                    duration.0,
                    1.0,
                    "seconds",
                );
            }
            check.at_least(
                "/market/max_goods_items",
                market.max_goods_items,
                1,
                "items",
            );
            check.at_least(
                "/market/max_price_items",
                market.max_price_items,
                1,
                "items",
            );
            check.at_least("/market/max_listings", market.max_listings, 1, "listings");
            check.at_least("/market/page_rows", market.page_rows, 1, "rows");
        }
        self.cards.check("/cards", check);
        check_typing(check, &self.typing);
        check_lettering(check, &self.lettering);
        check_speech(check, &self.speech);
        check_hearing(check, &self.hearing);
        check.at_least("/reading/glance", self.reading.glance.0, 0.0, "seconds");
        check.at_least("/reading/per_word", self.reading.per_word.0, 0.0, "seconds");
        check.at_least(
            "/notices/pops_last",
            self.notices.pops_last.0,
            0.0,
            "seconds",
        );
        check.at_least(
            "/notices/intro_after",
            self.notices.intro_after.0,
            0.0,
            "seconds",
        );
        check.at_least("/notices/feed_rows", self.notices.feed_rows, 1, "rows");
        check.at_least(
            "/notices/budget/burst",
            self.notices.budget.burst,
            1.0,
            "notifications",
        );
        check.at_least(
            "/notices/budget/refill_per_second",
            self.notices.budget.refill_per_second,
            f32::MIN_POSITIVE,
            "notifications a second",
        );
        check.at_least(
            "/history/merges_within",
            self.history.merges_within.0,
            0.0,
            "seconds",
        );
        check.at_least(
            "/unsaved_told_after",
            self.unsaved_told_after,
            1,
            "failed checkpoints",
        );
        check.at_least("/history/kept", self.history.kept, 1, "records");
        check_look(check, &self.look);
        self.names.check("/names", check);
        dialogue::camera::check(check, &self.dialogue_shots);
    }
}

fn check_settings(loading: &mut Loading) {
    let content = loading.content();
    let settings = content.built::<GameSettings>();
    area_instance::check_all(loading, &content, settings);
    item::deliver::check(loading, &content, settings);
    market::check(loading, &content, settings);
    if loading.thorough() {
        check_reach(loading, &content, settings.start);
    }
}

fn check_typing(check: &mut RowCheck, typing: &Typing) {
    check.at_least(
        "/typing/slowest",
        typing.slowest.0,
        1.0,
        "characters a second",
    );
    check.range(
        "/typing/fastest",
        typing.fastest.0,
        typing.slowest.0,
        f32::MAX,
        "characters a second, no slower than the slowest",
    );
    check.range(
        "/typing/pace",
        typing.pace.0,
        typing.slowest.0,
        typing.fastest.0,
        "characters a second, between the slowest and the fastest",
    );
    check.at_least("/typing/slow_by", typing.slow_by, 1.0, "times");
}

fn check_lettering(check: &mut RowCheck, lettering: &Lettering) {
    for (field, size) in [
        ("whisper/size", lettering.whisper.size),
        ("shout_size", lettering.shout_size),
        ("caps/size", lettering.caps.size),
    ] {
        check.range(
            format!("/lettering/{field}"),
            size,
            0.25,
            4.0,
            "times the text's size",
        );
    }
    check.range(
        "/lettering/whisper/opacity",
        lettering.whisper.opacity,
        0.0,
        1.0,
        "a share",
    );
    check.at_least("/lettering/caps/room", lettering.caps.room, 0.0, "ems");
    check.at_least("/lettering/halo", lettering.halo, 0.0, "points");
    for (field, swing) in [
        ("wave", lettering.wave),
        ("shake/across", lettering.shake.across),
        ("shake/down", lettering.shake.down),
        ("pulse", lettering.pulse),
    ] {
        check.at_least(
            format!("/lettering/{field}/reach"),
            swing.reach,
            0.0,
            "points or a share",
        );
    }
}

fn check_speech(check: &mut RowCheck, speech: &Speech) {
    for (field, gap) in [
        ("word", speech.gaps.word),
        ("clause", speech.gaps.clause),
        ("sentence", speech.gaps.sentence),
    ] {
        check.at_least(format!("/speech/gaps/{field}"), gap.0, 0.0, "seconds");
    }
    for (field, shift) in [
        ("exclaimed", speech.exclaimed),
        ("shout", speech.shout),
        ("whisper", speech.whisper),
    ] {
        check.at_least(
            format!("/speech/{field}/loudness"),
            shift.loudness,
            0.0,
            "times",
        );
    }
    check.at_least("/speech/pitches", speech.pitches, 2, "pitches");
}

fn check_hearing(check: &mut RowCheck, hearing: &Hearing) {
    check.at_least("/hearing/wide", hearing.wide.0, 0.5, "meters");
    check.at_least("/hearing/deep", hearing.deep.0, 0.5, "meters");
    check.at_least(
        "/hearing/repeats_after",
        hearing.repeats_after.0,
        0.0,
        "seconds",
    );
    check.at_least("/hearing/glide", hearing.glide.0, 0.01, "seconds");
}

/// The rules of a look a schema can't state: a camera that can see, between its own limits, with
/// its zooms in order.
fn check_look(check: &mut RowCheck, look: &Look) {
    let camera = &look.camera;
    check.range("/look/camera/fov", camera.fov.0, 1.0, 170.0, "degrees");
    check.range(
        "/look/camera/highest_pitch",
        camera.highest_pitch.0,
        camera.lowest_pitch.0,
        90.0,
        "degrees",
    );
    check.range(
        "/look/camera/pitch",
        camera.pitch.0,
        camera.lowest_pitch.0,
        camera.highest_pitch.0,
        "degrees",
    );
    let zooms = &camera.zooms;
    check.range(
        "/look/camera/zooms/middle",
        zooms.middle.0,
        zooms.close.0,
        zooms.wide.0,
        "meters",
    );
    check.at_least("/look/camera/zooms/close", zooms.close.0, 0.1, "meters");
    check.at_least("/look/camera/turn_ease", camera.turn_ease.0, 0.0, "seconds");
    check.at_least("/look/camera/zoom_ease", camera.zoom_ease.0, 0.0, "seconds");
    check.at_least("/look/camera/shot_ease", camera.shot_ease.0, 0.0, "seconds");
    check.at_least(
        "/look/clearing/fades",
        look.clearing.fades.0,
        0.0,
        "seconds",
    );
    check.at_least(
        "/look/clearing/radius",
        look.clearing.radius.0,
        0.0,
        "meters",
    );
}

/// Whether the initial spawn stands on ground, and everything placed in an area stands where the
/// spawn or a warp into it reaches.
fn check_reach(loading: &mut Loading, content: &Content, spawn: area::Place) {
    if let Err(problem) = area::check_place(content, spawn) {
        loading.json_error(
            SETTINGS_FILE,
            "/start",
            ContentProblem::new(problem.rule, problem.found, problem.expected)
                .near(problem.nearest),
        );
    }
    for (site, problem) in area::check_islands(content, spawn) {
        match site {
            area::IslandSite::Scene(file, pointer) => loading.json_error(&file, &pointer, problem),
            area::IslandSite::Spawn => loading.json_error(SETTINGS_FILE, "/start", problem),
        }
    }
}

pub(crate) fn drain_requests<M: Message>(world: &mut World) -> Vec<FromClient<M>> {
    world
        .resource_mut::<Messages<FromClient<M>>>()
        .drain()
        .collect()
}

#[derive(Resource)]
struct ReplicationClock(u64);

fn advance_replication_clock(mut clock: ResMut<ReplicationClock>) {
    clock.0 = clock.0.wrapping_add(1);
}

/// Whether this tick is one the server replicates on; a world without the clock replicates every
/// tick.
pub fn replication_tick(world: &World) -> bool {
    world
        .get_resource::<ReplicationClock>()
        .is_none_or(|clock| clock.0.is_multiple_of(REPLICATION_INTERVAL))
}

fn install_spans() {
    SpanKinds::install(|kinds| {
        input::map::spans(kinds);
        item::inline::spans(kinds);
        mention::spans(kinds);
        dialogue::span::spans(kinds);
    });
}

fn install_stages() {
    Stages::install(|stages| {
        area::stages::register(stages);
        liquid::stage::register(stages);
    });
}

fn install_vocabulary() {
    Vocabulary::install(|vocabulary| {
        area::script::scripting(vocabulary);
        spawner::scripting(vocabulary);
        npc::scripting(vocabulary);
        item::scripting(vocabulary);
        quest::scripting(vocabulary);
        shop::scripting(vocabulary);
        resource::scripting(vocabulary);
        crafting::scripting(vocabulary);
        skill::scripting(vocabulary);
        status::scripting(vocabulary);
        mount::scripting(vocabulary);
        command::scripting(vocabulary);
        chat::scripting(vocabulary);
        class::scripting(vocabulary);
        memory::scripting(vocabulary);
        prompt::scripting(vocabulary);
        notification::scripting(vocabulary);
        market::effect::scripting(vocabulary);
        combat::scripting(vocabulary);
        shield::effects::scripting(vocabulary);
        actor::scripting(vocabulary);
        area_instance::scripting(vocabulary);
        stat::scripting(vocabulary);
        party::scripting(vocabulary);
        equipment::scripting(vocabulary);
        roster::scripting(vocabulary);
        movement::scripting(vocabulary);
        interact::scripting(vocabulary);
        dialogue::scripting(vocabulary);
        player::scripting(vocabulary);
    });
}

/// Starts the scripts of every owner that lives as long as a world of the game does.
pub fn spawn_scripts(world: &mut World) {
    crate::core::script::spawn_world_owners(world);
    area::script::spawn_area(world);
}

/// How much one client may send: far more than a player sends, who asks to walk at most once a
/// frame while holding the pointer down, yet little enough that what a flood asks of the server
/// stays bounded.
const CLIENT_ALLOWANCE: bevy_replication::ClientAllowance = bevy_replication::ClientAllowance {
    messages_per_second: 600.0,
    bytes_per_second: 256.0 * 1024.0,
    burst_seconds: 5.0,
};

/// What a server decodes its clients' messages in: the game's content, so a message naming a file
/// the game lacks is refused as unreadable, never handed to the game.
pub fn client_decode_scope(content: &Content) -> bevy_replication::ClientDecodeScope {
    let scope = crate::core::content::ContentScope::of(content);
    bevy_replication::ClientDecodeScope(Box::new(move |_| {
        Box::new(crate::core::content::enter_content(scope.clone()))
    }))
}
