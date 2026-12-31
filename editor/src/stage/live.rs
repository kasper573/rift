//! A server world run inside the editor, for the previews that need the game's own mechanics: a
//! status put on an actor, held a moment and taken off, a skill aimed and used, each with the scene
//! it needs set up around it. It steps at the server's tick rate in real time; the
//! stage draws what it holds as the game's client would.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::prelude::*;
use engine::core::audio::playback::SfxId;
use engine::core::content::{Content, GameText, NameForms, fields_file};
use engine::core::math::{Offset, Pos};
use engine::core::script::{
    Expr, FlowSteering, FlowTrace, LoweredOwners, Node, Owner, OwnerRow, condition,
};
use engine::core::time::{TimeCourse, UnixMillis, UtcHour, WallClock};
use engine::core::units::{MeterPos, Meters, Seconds, StoreyPos};
use engine::core::vfx::VfxInstance;
use engine::core::work::NoFrames;
use engine::systems::actor::mirror::{self, ActorShown};
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::{Action, Actor, ActorModel, Appearance, BodyId, LookDef};
use engine::systems::area::practice::PracticeGround;
use engine::systems::area::weather::ServerSky;
use engine::systems::area::{self, AreaId, LaidModule, Place};
use engine::systems::class::ClassDef;
use engine::systems::combat::{self, Relation};
use engine::systems::equipment::query::Equipped;
use engine::systems::equipment::{self, Equipment, category};
use engine::systems::held_ground;
use engine::systems::item::query::Holding;
use engine::systems::item::{Inventory, ItemDef, ItemId, ItemKind, ItemStack};
use engine::systems::launch::{ServerDay, ServerDaylight};
use engine::systems::movement::Position;
use engine::systems::notification::NotificationSent;
use engine::systems::npc::{self, Npc, NpcDef, NpcSkill, Pack};
use engine::systems::player::snapshot::{CharacterSnapshot, JoinAs, JoinOrigin, SnapshotSkill};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::player::{
    self, AreaDrawn, ClientId, JoinRequest, Players, SpawnPolicy, SpawnRules,
};
use engine::systems::reach;
use engine::systems::skill::aim;
use engine::systems::skill::using::{self, SkillAim};
use engine::systems::skill::{self, Affects, Rank, SkillDef, SkillId, Targeting};
use engine::systems::stat::{self, StatKind, Stats, Vital};
use engine::systems::status::{self, RemoveStatus, StatusEffectDef, StatusEffectId, Statuses};
use engine::systems::{GameSettings, TICK_HZ, from_client, server_app, start_server};

use super::Scenario;
use crate::views::rounds::REST;
use crate::views::steps::run::{Traced, stand_as};

const SEED: u64 = 0x57a6e;
const TICKS_PER_FRAME_AT_MOST: u32 = 6;
const AIMED_FOR: Seconds = Seconds(1.2);
const STATUS_HELD_FOR: Seconds = Seconds(4.0);
pub(crate) const TARGET_REACH: f64 = 2.0;
const AREA_REACH: f64 = 3.0;
const CROWD: u32 = 3;
const CLEAR_OF_USER: f64 = 1.3;
/// How much of a skill's range it is shown used at: short of all of it, so nobody steps closer first.
const OF_RANGE: f64 = 0.9;
const STURDY: f32 = 1_000_000.0;
const STATUS_POWER: f32 = 1.0;
/// How much of their health everyone in a scene is short of: a heal shows only on someone hurt.
const HURT: f32 = 0.5;
/// How much of the ground round those in a scene its picture shows.
const ROOM_ROUND: Meters = Meters(1.2);
/// How far over a head its name and the numbers that rise from it reach.
const ROOM_OVER: Meters = Meters(1.4);

pub struct LiveWorld {
    world: World,
    clock: WallClock,
    /// When it was last asked for, and how long it has stood still for by then.
    seen: UnixMillis,
    behind: Seconds,
    pub generation: u64,
    scenario: Scenario,
    setup: Setup,
    mirror: WorldMirror,
    phase: Phase,
    /// How it came through what the status or the skill does.
    pub(crate) traced: Traced,
    /// Why the game refuses what the scene does, in its words.
    pub refused: Option<String>,
    /// The scene as it was set up.
    pub framed: Framed,
}

/// What a live world shows at one moment, for a view to draw as the game's client would.
#[derive(Clone)]
pub struct LiveShown {
    pub actors: Vec<LiveActor>,
    pub into: f32,
    pub effects: Vec<(Entity, VfxInstance)>,
    pub pops: Vec<LivePop>,
    pub sounds: Vec<SfxId>,
    /// The statuses held by the one the scene is about.
    pub statuses: Vec<StatusEffectId>,
}

#[derive(Clone)]
pub struct LiveActor {
    pub entity: Entity,
    pub was: ActorShown,
    pub now: ActorShown,
    pub plate: Option<PlateLabel>,
}

/// Follows a world from one tick to the next, to tell what it shows in between as the game's client
/// would draw it.
#[derive(Default)]
pub(crate) struct WorldMirror {
    was: HashMap<Entity, ActorShown>,
    /// How much of the way to the last tick the moment shown is.
    pub into: f32,
    /// Who is there only for a client to be told what goes on, and is no part of what is shown.
    onlooker: Option<Entity>,
    /// The spot those shown stand round, and how near, where not all there are shown.
    pub round: Option<(Pos<Meters>, Meters)>,
}

impl WorldMirror {
    /// Mirrors only who and what stands within `reach` of `at`.
    pub(crate) fn round(at: Pos<Meters>, reach: Meters) -> WorldMirror {
        WorldMirror {
            round: Some((at, reach)),
            ..WorldMirror::default()
        }
    }

    /// Takes in how those shown stand, as `world` is about to go a tick on.
    pub fn ticks(&mut self, world: &mut World) {
        self.was = (self.actors(world).into_iter())
            .filter_map(|actor| Some((actor, ActorShown::of(world, actor)?)))
            .collect();
    }

    /// What `world` shows now, with what was told since it was last asked, to `user` and with the
    /// statuses of the one it is `about`.
    pub fn shown(&self, world: &mut World, (user, about): (Entity, Entity)) -> LiveShown {
        let content = world.resource::<Content>().clone();
        let actors: Vec<LiveActor> = (self.actors(world).into_iter())
            .filter_map(|entity| {
                let now = ActorShown::of(world, entity)?;
                Some(LiveActor {
                    entity,
                    was: self.was.get(&entity).unwrap_or(&now).clone(),
                    now,
                    plate: plate::label_of(world, &content, entity),
                })
            })
            .collect();
        let effects = (world.query::<(Entity, &VfxInstance)>())
            .iter(world)
            .map(|(entity, instance)| (entity, instance.clone()))
            .collect();
        let pops = (mirror::overheard(world).into_iter())
            .map(|told| LivePop {
                struck_foe: told.actor.is_some_and(|actor| {
                    world.get_entity(actor).is_ok()
                        && combat::relation(world, user, actor) == Relation::Enemy
                }),
                told,
            })
            .collect();
        let sounds = mirror::overheard_sounds(world);
        let statuses = world.get::<Statuses>(about);
        LiveShown {
            actors,
            into: self.into,
            effects,
            pops,
            sounds,
            statuses: statuses.map_or_else(Vec::new, |held| {
                held.0.iter().map(|status| status.effect).collect()
            }),
        }
    }

    fn actors(&self, world: &mut World) -> Vec<Entity> {
        let near = |at: &Position| {
            (self.round).is_none_or(|(spot, reach)| at.pos.distance_to(spot) <= reach.0)
        };
        let mut actors: Vec<Entity> = (world.query_filtered::<(Entity, &Position), With<Actor>>())
            .iter(world)
            .filter(|(actor, at)| Some(*actor) != self.onlooker && near(at))
            .map(|(actor, _)| actor)
            .collect();
        actors.sort_unstable();
        actors
    }

    fn framing(&self, world: &mut World, spots: &[Pos<Meters>]) -> Option<Framed> {
        let actors = self.actors(world);
        Framed::of(world, &actors, spots)
    }
}

/// What of the scene its picture shows.
#[derive(Clone, Copy)]
pub struct Framed {
    pub middle: Pos<Meters>,
    /// How high over the ground its middle lies.
    pub lift: Meters,
    pub reach: Meters,
}

impl Framed {
    /// All of the `actors` of `world`, and the ground at `spots`: none where there is nobody and
    /// nothing.
    pub fn of(world: &World, actors: &[Entity], spots: &[Pos<Meters>]) -> Option<Framed> {
        let content = world.resource::<Content>().clone();
        let mut tallest = 0.0_f64;
        let mut stands: Vec<(Pos<Meters>, Meters)> = (actors.iter())
            .filter_map(|actor| {
                let shown = ActorShown::of(world, *actor)?;
                let hovers = ActorModel::get(&content, shown.appearance.body).hovers();
                tallest = tallest.max((hovers + shown.hitbox.0.height).0);
                Some((shown.position.pos, shown.hitbox.0.radius))
            })
            .collect();
        stands.extend(spots.iter().map(|spot| (*spot, Meters(0.0))));
        if stands.is_empty() {
            return None;
        }
        let middle = Pos::new(
            halfway(stands.iter().map(|(at, _)| at.x)),
            halfway(stands.iter().map(|(at, _)| at.y)),
        );
        let reach = (stands.iter())
            .map(|(at, girth)| middle.distance_to(*at) + girth.0)
            .fold(0.0, f64::max);
        let half = (tallest + ROOM_OVER.0) / 2.0;
        Some(Framed {
            middle,
            lift: Meters(half),
            reach: Meters(half.max(reach + ROOM_ROUND.0)),
        })
    }
}

/// What was told over an actor's head, and whether that is a foe of the one the scene is about.
#[derive(Clone)]
pub struct LivePop {
    pub told: NotificationSent,
    pub struck_foe: bool,
}

enum Setup {
    Status {
        bearer: Entity,
        effect: StatusEffectId,
    },
    Skill {
        user: Entity,
        skill: SkillId,
        targets: Vec<Entity>,
        aim: SkillAim,
    },
}

enum Phase {
    Beginning,
    Aiming {
        until: UnixMillis,
        marks: Vec<Entity>,
    },
    Playing {
        since: UnixMillis,
    },
    Over {
        since: UnixMillis,
    },
}

impl LiveWorld {
    /// The world `scenario` plays out in. A skill nobody at hand may use yet, as what must hold for
    /// it doesn't, is shown as it goes once that holds.
    pub fn build(
        content: &Content,
        scenario: &Scenario,
        at: (u64, UnixMillis),
    ) -> Result<LiveWorld, String> {
        let built = LiveWorld::set_up(content, scenario, at);
        let &Scenario::Skill { skill, .. } = scenario else {
            return built;
        };
        let def = skill.get(content);
        if built.is_ok() || def.requires.is_none() {
            return built;
        }
        let freely = SkillDef {
            requires: None,
            ..def.clone()
        };
        let (content, _) = content.with_row(skill.path(content), freely);
        LiveWorld::set_up(&content, scenario, at)
    }

    fn set_up(
        content: &Content,
        scenario: &Scenario,
        (generation, now): (u64, UnixMillis),
    ) -> Result<LiveWorld, String> {
        let ground = PracticeGround::of(content).ok_or("The game has no terrain to stand on.")?;
        let spawn = ground.middle();
        let clock = WallClock {
            now,
            reset: UtcHour::MIDNIGHT,
        };
        let day = ServerDay {
            daylight: ServerDaylight::Fixed,
            hour: Some(scenario.setup().hour),
        };
        let spell = scenario.setup().spell.as_deref();
        let mut world = sandbox(content, spawn.area, SEED, clock, day, spell);
        world.insert_resource(FlowTrace::default());
        world.insert_resource(FlowSteering::default());
        let mut onlooker = None;
        let (setup, client) = match scenario {
            Scenario::Status { effect, setup } => {
                let effect = *effect;
                let bearer = setup.played_as.snapshot(content)?;
                let joined = join(&mut world, bearer, spawn, ClientId(1))?;
                let bearer = joined.actor;
                stand_as(&mut world, bearer, content, setup);
                (Setup::Status { bearer, effect }, joined.conn)
            }
            Scenario::Skill { skill, setup } => {
                let skill = *skill;
                let scene = use_scene(&mut world, content, skill, spawn)?;
                stand_as(&mut world, scene.user, content, setup);
                onlooker = scene.onlooker;
                let setup = Setup::Skill {
                    user: scene.user,
                    skill,
                    targets: scene.targets,
                    aim: scene.aim,
                };
                (setup, scene.client)
            }
        };
        mirror::overhear(&mut world, client);
        let mut live = LiveWorld {
            world,
            clock,
            seen: now,
            behind: Seconds(0.0),
            generation,
            scenario: scenario.clone(),
            setup,
            mirror: WorldMirror {
                onlooker,
                ..WorldMirror::default()
            },
            phase: Phase::Beginning,
            traced: Traced::default(),
            refused: None,
            framed: Framed {
                middle: spawn.at,
                lift: Meters(0.0),
                reach: ROOM_ROUND,
            },
        };
        live.framed = live.framing();
        Ok(live)
    }

    pub(crate) fn runs(&self) -> OwnerRow {
        self.scenario.runs()
    }

    /// Whether it plays `scenario` as the game stood at `generation`.
    pub fn plays(&self, scenario: &Scenario, generation: u64) -> bool {
        self.generation == generation && self.scenario == *scenario
    }

    /// Goes on to `now` with its round, or with the next one in a world of its own: what a
    /// use leaves behind, such as where everyone stands by then, would have the next one shown wrong.
    pub fn play(
        &mut self,
        content: &Content,
        (now, clouds): (UnixMillis, Vec2),
    ) -> Result<(), String> {
        self.seen = now;
        if self.begins_again(now.before(self.behind)) {
            *self = LiveWorld::build(content, &self.scenario, (self.generation, now))?;
        }
        under_clouds(&mut self.world, clouds);
        self.step(now.before(self.behind));
        Ok(())
    }

    /// Stands still until `now`.
    pub fn hold(&mut self, now: UnixMillis) {
        self.behind += now.since(self.seen);
        self.seen = now;
    }

    /// A use the game refuses would only be refused again.
    fn begins_again(&self, now: UnixMillis) -> bool {
        match self.phase {
            Phase::Over { since } if self.refused.is_none() => now.since(since) >= REST,
            _ => false,
        }
    }

    /// Runs the world up to `now`, a tick at a time, and the scenario with it.
    fn step(&mut self, now: UnixMillis) {
        let period = Seconds(TICK_HZ.period().as_secs_f32());
        let behind = now.since(self.clock.now);
        let most = period * TICKS_PER_FRAME_AT_MOST as f32;
        if behind > most {
            self.clock.now = now.before(most);
        }
        while now.since(self.clock.now) >= period {
            self.mirror.ticks(&mut self.world);
            self.clock.now = self.clock.now.after(period);
            self.world.insert_resource(self.clock);
            tick(&mut self.world);
            self.play_on();
            let owner = self.scenario.runs();
            let runs_as = Owner::Row(owner.kind, owner.row);
            self.traced.read(&self.world, owner, runs_as);
        }
        self.mirror.into = now.since(self.clock.now).ratio(period).clamp(0.0, 1.0);
    }

    /// What it shows now, with what was told since it was last asked.
    pub fn shown(&mut self) -> LiveShown {
        let of = (self.user(), self.about());
        self.mirror.shown(&mut self.world, of)
    }

    fn user(&self) -> Entity {
        match self.setup {
            Setup::Status { bearer, .. } => bearer,
            Setup::Skill { user, .. } => user,
        }
    }

    /// Who the scene is about: whoever bears the status, or whom the skill is used on.
    fn about(&self) -> Entity {
        match &self.setup {
            Setup::Status { bearer, .. } => *bearer,
            Setup::Skill { user, targets, .. } => targets.first().copied().unwrap_or(*user),
        }
    }

    fn framing(&mut self) -> Framed {
        let aimed: Option<Pos<Meters>> = match &self.setup {
            Setup::Skill {
                aim: SkillAim::Point(point),
                ..
            } => Some(point.pos),
            _ => None,
        };
        let framed = self.mirror.framing(&mut self.world, aimed.as_slice());
        framed.unwrap_or(self.framed)
    }

    fn play_on(&mut self) {
        let now = self.clock.now;
        match &self.setup {
            &Setup::Status { bearer, effect } => match &self.phase {
                Phase::Beginning => {
                    let lasts = Some(STATUS_HELD_FOR);
                    status::apply(&mut self.world, bearer, effect, STATUS_POWER, lasts);
                    self.phase = Phase::Playing { since: now };
                }
                Phase::Playing { since } if !status::has(&self.world, bearer, effect) => {
                    let since = *since;
                    if !still_plays(&mut self.world, bearer, (since, now)) {
                        self.phase = Phase::Over { since: now };
                    }
                }
                _ => {}
            },
            Setup::Skill {
                user,
                skill,
                aim,
                targets,
            } => {
                let (user, skill, aim) = (*user, *skill, *aim);
                let content = self.world.resource::<Content>().clone();
                if skill.is_passive(&content) {
                    return;
                }
                match &mut self.phase {
                    Phase::Beginning => {
                        ready(&mut self.world, &content, user, skill);
                        for who in targets.iter().copied().chain([user]) {
                            stat::refill(&mut self.world, who, Vital::Health);
                            let lost = stat::most(&self.world, who, Vital::Health) * HURT;
                            stat::drain(&mut self.world, who, Vital::Health, lost);
                        }
                        let lasts = Some(Seconds(AIMED_FOR.0 + STATUS_HELD_FOR.0));
                        for effect in removed_by(&content, skill) {
                            for who in bearers_of(targets, user) {
                                status::apply(&mut self.world, who, effect, STATUS_POWER, lasts);
                            }
                        }
                        let marks = mark_aim(&mut self.world, user, skill, aim, now);
                        let aimed = if marks.is_empty() {
                            now
                        } else {
                            now.after(AIMED_FOR)
                        };
                        self.phase = Phase::Aiming {
                            until: aimed,
                            marks,
                        };
                    }
                    Phase::Aiming { until, marks } if now >= *until => {
                        for mark in std::mem::take(marks) {
                            self.world.despawn(mark);
                        }
                        let once = using::SkillUseWay::Once;
                        let used = using::use_skill(&mut self.world, user, skill, aim, once);
                        self.refused = used.err().map(|reason| reason.plain_words(&content));
                        self.phase = Phase::Playing { since: now };
                    }
                    Phase::Playing { since } => {
                        let since = *since;
                        if !still_plays(&mut self.world, user, (since, now)) {
                            self.phase = Phase::Over { since: now };
                        }
                    }
                    Phase::Aiming { .. } | Phase::Over { .. } => {}
                }
            }
        }
    }
}

fn ready(world: &mut World, content: &Content, user: Entity, skill: SkillId) {
    stat::refill(world, user, Vital::Mana);
    if let Some(mut inventory) = world.get_mut::<Inventory>(user) {
        let _ = inventory.exchange(content, &[], &skill.get(content).uses_up);
    }
    if let Some(mut cooldowns) = world.get_mut::<skill::Cooldowns>(user) {
        cooldowns.0.remove(&skill);
    }
}

/// A status of each sort `skill` takes off, which there is nothing to see of on one who bears none.
fn removed_by(content: &Content, skill: SkillId) -> BTreeSet<StatusEffectId> {
    let file = fields_file(skill.path(content));
    let nodes = content.built::<LoweredOwners>().nodes().into_iter();
    let own = nodes.filter(|node| node.site.is_some_and(|site| site.file == file));
    let removed = own.filter_map(|lowered| match lowered.node {
        Node::Effect(effect) => effect.downcast_ref::<RemoveStatus>(),
        _ => None,
    });
    let one_of = |removed: &RemoveStatus| {
        let mut all = content.ids::<StatusEffectDef>();
        all.find(|effect| removed.statuses.passes(content, *effect))
    };
    removed.filter_map(one_of).collect()
}

fn bearers_of(targets: &[Entity], user: Entity) -> Vec<Entity> {
    if targets.is_empty() {
        vec![user]
    } else {
        targets.to_vec()
    }
}

/// Shows the marks a player sees while they aim `skill` where `aim` is.
fn mark_aim(
    world: &mut World,
    user: Entity,
    skill: SkillId,
    aim: SkillAim,
    now: UnixMillis,
) -> Vec<Entity> {
    let point = match aim {
        SkillAim::None => return Vec::new(),
        SkillAim::Actor(_) => None,
        SkillAim::Point(point) => Some(point.pos),
    };
    let rank = skill::rank_of(world, user, skill).max(Rank::FIRST);
    let reach = skill::range_of(world, user, skill, rank);
    aim::marks(world, user, Some((skill, rank)), reach, point)
        .into_iter()
        .map(|mark| world.spawn(mark.playing_from(now)).id())
        .collect()
}

/// Whether anything of the use begun at `since` goes on.
fn still_plays(world: &mut World, user: Entity, (since, now): (UnixMillis, UnixMillis)) -> bool {
    let content = world.resource::<Content>().clone();
    let lasts = |instance: &VfxInstance| {
        let run = instance.vfx.get(&content).ends();
        (instance.until).unwrap_or_else(|| instance.started.after(run))
    };
    let shows = (world.query::<&VfxInstance>())
        .iter(world)
        .any(|instance| instance.started >= since && lasts(instance) > now);
    let acting = world
        .get::<Actor>(user)
        .is_some_and(|actor| actor.action != Action::Idle);
    shows || acting || reach::current(world, user).is_some() || using::in_use(world, user)
}

/// A server world over `content` opened on `area` as its day runs by `day`, its weather held at
/// `spell` or at its first, where nobody dies and nobody has joined yet.
pub(crate) fn sandbox(
    content: &Content,
    area: AreaId,
    seed: u64,
    clock: WallClock,
    day: ServerDay,
    spell: Option<&str>,
) -> World {
    let weather = &area::load(content, area).weather;
    let spell = spell.and_then(|name| weather.spell_named(name));
    let mut app = server_app(
        area,
        0,
        seed,
        clock,
        day.course(content, clock.now),
        TimeCourse::Held(spell.unwrap_or_default()),
        content,
    );
    app.insert_resource(SpawnRules {
        policy: SpawnPolicy::Map,
        immortal: true,
    });
    start_server(&mut app);
    std::mem::take(app.world_mut())
}

/// Has the clouds over `world` stand as those drawn over it do, `drifted` as far, so that it rains
/// for its scripts where it is seen to.
pub(crate) fn under_clouds(world: &mut World, drifted: Vec2) {
    world.resource_mut::<ServerSky>().told(drifted);
}

pub struct Joined {
    pub conn: Entity,
    pub actor: Entity,
}

/// Joins a character as a player would, placed at `start`, with all that belongs there standing.
pub fn join(
    world: &mut World,
    snapshot: CharacterSnapshot,
    start: Place,
    client: ClientId,
) -> Result<Joined, String> {
    let conn = world
        .spawn((
            client,
            JoinAs {
                snapshot,
                start,
                origin: JoinOrigin::Staged,
            },
        ))
        .id();
    from_client(world, conn, JoinRequest);
    tick(world);
    let actor = world
        .resource::<Players>()
        .0
        .get(&client)
        .copied()
        .ok_or("the character did not join")?;
    // Until its client has drawn the place, a character is held as arriving, whom nothing reaches.
    from_client(world, conn, AreaDrawn);
    tick(world);
    if !held_ground::ground_held(world, start.at) {
        held_ground::hold_asked_at_once(world);
    }
    Ok(Joined { conn, actor })
}

pub fn tick(world: &mut World) {
    world.run_schedule(bevy::app::Main);
    world.clear_trackers();
}

/// Who uses a skill in a scene set for it, at what, and who stands there to be acted on.
pub(crate) struct SkillScene {
    pub user: Joined,
    pub targets: Vec<Entity>,
    pub aim: SkillAim,
}

/// How far along the one who uses the skill in a scene is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillUserLevel {
    /// As a character of the class begins, which a skill's numbers are worked out for.
    First,
    /// The last of the class, where a character has grown into whatever a use of any skill of
    /// its tree costs.
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillUsedFrom {
    /// The same few steps whatever the skill, which its numbers are worked out for.
    NearBy,
    ItsRange,
}

/// Who uses a skill over and over, on whom, and the client whose eyes it is seen by.
struct UseScene {
    user: Entity,
    targets: Vec<Entity>,
    aim: SkillAim,
    client: Entity,
    onlooker: Option<Entity>,
}

/// The scene a use of `skill` is shown in: by a character who knows it where one can, by a
/// creature that has it otherwise, and by one made to have it where nobody does.
fn use_scene(
    world: &mut World,
    content: &Content,
    skill: SkillId,
    spawn: Place,
) -> Result<UseScene, String> {
    if taught_by(content, skill).is_some() || granted_by(content, skill).is_some() {
        let shown = (SkillUserLevel::Last, SkillUsedFrom::ItsRange);
        let scene = skill_scene(world, content, skill, spawn, shown)?;
        return Ok(UseScene {
            user: scene.user.actor,
            targets: scene.targets,
            aim: scene.aim,
            client: scene.user.conn,
            onlooker: None,
        });
    }
    let npcs = content.table::<NpcDef>();
    let has = |npc: &NpcDef| npc.skills.iter().any(|known| known.skill == skill);
    let unhurt = [StatKind::MaxHealth, StatKind::Health].map(|kind| (kind, STURDY));
    let mut user = match npcs.rows().find(|npc| has(npc)) {
        Some(npc) => NpcDef {
            look: npc.look.clone(),
            size: npc.size,
            stats: npc.stats.clone(),
            held: npc.held.clone(),
            ..sturdy(npc.name.clone())
        },
        None => {
            let player = &content.built::<GameSettings>().player;
            let class = player.first_class().get(content);
            NpcDef {
                look: class.look.clone(),
                stats: Stats(player.stats.0.clone()),
                ..sturdy(class.name.clone())
            }
        }
    };
    user.stats.0.extend(unhurt);
    user.skills = vec![NpcSkill {
        skill,
        rank: Rank::FIRST,
        when: None,
    }];
    let pack = npc::next_pack(world);
    let user = spawn_made(world, (USER, user), spawn.at, (spawn.area, pack));
    let content = &world.resource::<Content>().clone();
    let used = skill.get(content);
    if !used.uses_up.is_empty() {
        let bag = Inventory::sized(used.uses_up.len() as u32);
        world.entity_mut(user).insert(bag);
    }
    if !used.wielding.is_empty() {
        let body = world.get::<Appearance>(user).map(|look| look.body);
        let model = body.and_then(|body| ActorModel::loaded(content, body));
        let wielded = category::of_any(content, &used.wielding)
            .next()
            .ok_or_else(|| format!("No item in the game can be wielded to use {}.", used.name))?;
        if let Some(model) = model {
            let slots = equipment::put_on(content, model, &[wielded]).slots;
            world.entity_mut(user).insert(Equipment { slots });
        }
    }
    let settings = content.built::<GameSettings>();
    let foe = CharacterSnapshot::of_def(content, "Foe", &settings.player);
    let mut client = None;
    let mut next = 1;
    let away = range(world, user, skill);
    let (targets, aim) = set_targets(world, skill, (spawn, away), |world, affects, at| {
        if affects == Affects::Ally {
            let body = world.get::<Appearance>(user);
            let body = body.map(|look| look.body).ok_or("the user has no body")?;
            return Ok(spawn_sturdy(world, body, at, (spawn.area, pack)));
        }
        let joined = join(world, foe.clone(), Place { at, ..spawn }, ClientId(next))?;
        next += 1;
        client.get_or_insert(joined.conn);
        Ok(joined.actor)
    })?;
    let (client, onlooker) = match client {
        Some(client) => (client, None),
        None => {
            // Midway along the scene, so that all of it is within the sight of whoever looks on.
            let along = away.map_or(0.0, |away| away.0 / 2.0);
            let aside = spawn.at + Offset::new(along, -OUT_OF_SIGHT.0);
            let at = Place { at: aside, ..spawn };
            let joined = join(world, foe, at, ClientId(next))?;
            (joined.conn, Some(joined.actor))
        }
    };
    Ok(UseScene {
        user,
        targets,
        aim,
        client,
        onlooker,
    })
}

/// Halfway between the lowest and the highest of `along`.
fn halfway(along: impl Iterator<Item = f64>) -> f64 {
    let (low, high) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), at| {
        (low.min(at), high.max(at))
    });
    (low + high) / 2.0
}

/// The path no file of a game has that whoever is made to use a skill goes by.
const USER: &str = "/practice/user.npc";

/// How far off a scene someone stands who only looks on.
const OUT_OF_SIGHT: Meters = Meters(14.0);

/// The scene a skill needs to be used: a character who can use it, as far along as `level` says,
/// with whatever it targets standing before them, as far off as `from` says.
pub(crate) fn skill_scene(
    world: &mut World,
    content: &Content,
    skill: SkillId,
    spawn: Place,
    (level, from): (SkillUserLevel, SkillUsedFrom),
) -> Result<SkillScene, String> {
    let user = join_user(world, content, skill, spawn, level)?;
    let settings = content.built::<GameSettings>();
    let friend = CharacterSnapshot::of_def(content, "Friend", &settings.player);
    let mut next = 2;
    let away = match from {
        SkillUsedFrom::NearBy => None,
        SkillUsedFrom::ItsRange => range(world, user.actor, skill),
    };
    let (targets, aim) = set_targets(world, skill, (spawn, away), |world, affects, at| {
        if affects == Affects::Enemy {
            let body = enemy_body(content, spawn.area);
            let pack = npc::next_pack(world);
            return Ok(spawn_sturdy(world, body, at, (spawn.area, pack)));
        }
        let at = Place { at, ..spawn };
        let joined = join(world, friend.clone(), at, ClientId(next))?;
        next += 1;
        Ok(joined.actor)
    })?;
    Ok(SkillScene { user, targets, aim })
}

/// Joins the first of those who could use `skill` that the game lets.
fn join_user(
    world: &mut World,
    content: &Content,
    skill: SkillId,
    spawn: Place,
    level: SkillUserLevel,
) -> Result<Joined, String> {
    let mut why = None;
    for snapshot in could_use(content, skill, level)? {
        let user = join(world, snapshot, spawn, ClientId(1))?;
        let now = world.resource::<WallClock>().now;
        let refused = using::ready(world, user.actor, skill, now).err();
        let Some(refused) = refused.filter(|_| level == SkillUserLevel::Last) else {
            return Ok(user);
        };
        why.get_or_insert(refused.plain_words(content));
        player::depart(world, user.actor);
        world.despawn(user.conn);
        tick(world);
    }
    Err(why.unwrap_or_else(|| {
        let name = &skill.get(content).name;
        if skill.get(content).wielding.is_empty() {
            format!("Nobody in the game can use {name}.")
        } else {
            format!("No item in the game can be wielded to use {name}.")
        }
    }))
}

/// Characters who know `skill`, carrying what a use of it asks: those the game has for trying it
/// out first, where they are to be as far along as can be, and then ones made for it, each wielding
/// another item it can be used with.
fn could_use(
    content: &Content,
    skill: SkillId,
    level: SkillUserLevel,
) -> Result<Vec<CharacterSnapshot>, String> {
    let def = skill.get(content);
    let mut made =
        CharacterSnapshot::of_def(content, "User", &content.built::<GameSettings>().player);
    // Short of mana, it would show nothing of the skill.
    made.stats = Stats::default();
    match taught_by(content, skill) {
        Some((class, node)) => {
            made.class = class;
            if level == SkillUserLevel::Last {
                made.xp = class.get(content).xp.last().copied().unwrap_or(0);
            }
            made.skills = vec![SnapshotSkill {
                node,
                rank: Rank::FIRST,
            }];
        }
        None => match granted_by(content, skill) {
            Some(item) => carry(&mut made, content, item),
            None => {
                return Err(format!(
                    "Nothing teaches {}: no class tree has it and no gear grants it.",
                    def.name
                ));
            }
        },
    }
    for item in required_items(content, def) {
        carry(&mut made, content, item);
    }
    let ready_made = content.table::<TestCharacterDef>().rows();
    let ready_made = ready_made
        .filter(|_| level == SkillUserLevel::Last)
        .map(|character| character.snapshot(content))
        .filter(|character| knows(content, character, skill))
        .map(|character| CharacterSnapshot {
            stats: Stats::default(),
            ..character
        });
    let with_each = |item: ItemId| {
        let mut wields = made.clone();
        carry(&mut wields, content, item);
        wields
    };
    let as_it_is = def.wielding.is_empty() || level == SkillUserLevel::First;
    let wielding = (!as_it_is).then(|| category::of_any(content, &def.wielding));
    let made = (as_it_is.then(|| made.clone()).into_iter())
        .chain(wielding.into_iter().flatten().map(with_each));
    let mut users: Vec<CharacterSnapshot> = ready_made.chain(made).collect();
    for user in &mut users {
        for stack in &def.uses_up {
            user.carry(ItemStack::new(stack.item, stack.count));
        }
    }
    Ok(users)
}

fn knows(content: &Content, character: &CharacterSnapshot, skill: SkillId) -> bool {
    let tree = &character.class.get(content).tree;
    let learned = character.skills.iter().any(|learned| {
        let mut nodes = tree.0.iter();
        nodes.any(|node| node.key == learned.node && node.skill == skill)
    });
    let mut worn = character.equipped.iter();
    learned || worn.any(|item| skill::grants_of(content, *item).contains(&skill))
}

fn range(world: &World, user: Entity, skill: SkillId) -> Option<Meters> {
    let rank = skill::rank_of(world, user, skill).max(Rank::FIRST);
    let reach = skill::range_of(world, user, skill, rank)?;
    Some(Meters((reach.0 * OF_RANGE).max(CLEAR_OF_USER)))
}

/// Stands someone for `skill` to be used on, each by `stand` as whom it affects, and where it is
/// aimed: `away` from the user at `spawn`, or a few steps where that isn't told.
fn set_targets(
    world: &mut World,
    skill: SkillId,
    (spawn, away): (Place, Option<Meters>),
    mut stand: impl FnMut(&mut World, Affects, Pos<Meters>) -> Result<Entity, String>,
) -> Result<(Vec<Entity>, SkillAim), String> {
    let content = &world.resource::<Content>().clone();
    let waits = world.resource::<NoFrames>().clone();
    let walk = area::load(content, spawn.area).whole(waits.off()).walk();
    let free = |at: Pos<Meters>| walk.nearest(at).unwrap_or(at);
    let off = |few_steps: f64| {
        let away = away.map_or(few_steps, |away| away.0);
        Pos::new(spawn.at.x + away, spawn.at.y)
    };
    let beside = off(TARGET_REACH);
    let targeting = skill.targeting(content);
    Ok(match targeting {
        Targeting::User => (Vec::new(), SkillAim::None),
        Targeting::Spot => (
            Vec::new(),
            SkillAim::Point(StoreyPos::new(beside, spawn.storey)),
        ),
        Targeting::Single { affects } => {
            let target = stand(world, affects, free(beside))?;
            (vec![target], SkillAim::Actor(target))
        }
        Targeting::RangedArea { affects } | Targeting::MeleeArea { affects } => {
            let shape = skill
                .shape_at(content, Rank::FIRST)
                .ok_or("its area has no shape at its first rank")?;
            let point = off(AREA_REACH);
            let footprint = targeting.place(shape, spawn.at, point);
            let spots: Vec<Pos<Meters>> = (footprint.spread(CROWD * 2).into_iter())
                .filter(|spot| spot.distance(spawn.at).0 >= CLEAR_OF_USER)
                .take(CROWD as usize)
                .collect();
            let targets: Result<Vec<Entity>, String> = (spots.into_iter())
                .map(|spot| stand(world, affects, free(spot)))
                .collect();
            let aim = SkillAim::Point(StoreyPos::new(point, spawn.storey));
            (targets?, aim)
        }
    })
}

/// A creature of a body that no use brings down, so the scene stands through every repeat.
fn spawn_sturdy(world: &mut World, body: BodyId, at: Pos<Meters>, among: (AreaId, Pack)) -> Entity {
    let content = world.resource::<Content>();
    let path = format!("/practice/{}.npc", body.path(content).replace('.', "_"));
    let def = NpcDef {
        look: LookDef::of(body),
        ..sturdy(body.name(content).into())
    };
    spawn_made(world, (&path, def), at, among)
}

/// A creature made for a scene. What the game asks of a creature, whom an area holds among it, it
/// asks of those that are of a row, and this one is of none of the game's.
fn spawn_made(
    world: &mut World,
    (path, def): (&str, NpcDef),
    at: Pos<Meters>,
    (area, pack): (AreaId, Pack),
) -> Entity {
    let content = world.resource::<Content>().clone();
    let (content, def) = match content.by_path::<NpcDef>(path) {
        Some(made) => (content, made),
        None => content.with_row(path, def),
    };
    world.insert_resource(content.clone());
    let actor = npc::spawn_actor(world, def.get(&content), at, area);
    world.entity_mut(actor).insert((Npc { def }, pack));
    actor
}

/// A creature called `name` that no use brings down and does nothing of its own accord.
fn sturdy(name: GameText) -> NpcDef {
    NpcDef {
        name,
        forms: NameForms::default(),
        look: LookDef::default(),
        size: None,
        stats: Stats(BTreeMap::from([
            (StatKind::MaxHealth, STURDY),
            (StatKind::Health, STURDY),
        ])),
        skills: Vec::new(),
        held: Vec::new(),
        nameplate: None,
        climbs: false,
        voice: None,
        xp: 0,
        drops: Vec::new(),
        away: Vec::new(),
        leash: Meters(0.0),
        while_active: Vec::new(),
        script: None,
        routines: Vec::new(),
        heard_as: None,
    }
}

/// The class whose tree teaches the skill, and the node that does.
fn taught_by(
    content: &Content,
    skill: SkillId,
) -> Option<(
    engine::systems::class::ClassId,
    engine::systems::class::NodeKey,
)> {
    content.table::<ClassDef>().ids().find_map(|class| {
        class
            .get(content)
            .tree
            .0
            .iter()
            .find(|node| node.skill == skill)
            .map(|node| (class, node.key.clone()))
    })
}

fn granted_by(content: &Content, skill: SkillId) -> Option<ItemId> {
    content
        .table::<ItemDef>()
        .ids()
        .find(|item| skill::grants_of(content, *item).contains(&skill))
}

/// The items a skill's requirements ask the user to wear or hold.
fn required_items(content: &Content, def: &SkillDef) -> Vec<ItemId> {
    let mut items = Vec::new();
    let requires = def.requires.as_ref();
    if let Some(requires) = requires.and_then(|requires| condition::lower(content, requires).ok()) {
        requires.visit(&mut |expr| {
            if let Expr::Query(query) = expr {
                if let Some(Equipped { item, .. }) = query.downcast_ref::<Equipped>() {
                    items.push(*item);
                }
                if let Some(Holding { item, .. }) = query.downcast_ref::<Holding>() {
                    items.push(*item);
                }
            }
        });
    }
    items
}

/// Gives the character an item the way it is used: worn when it is gear, in the bag otherwise.
pub(crate) fn carry(snapshot: &mut CharacterSnapshot, content: &Content, item: ItemId) {
    match item.kind(content) {
        ItemKind::Equipment(_) => snapshot.equipped.push(item),
        ItemKind::Usable { .. } | ItemKind::Resource => snapshot.carry(ItemStack::new(item, 1)),
    }
}

/// What an enemy looks like here: whatever the spawn area's spawners keep standing, else the
/// first npc there is.
fn enemy_body(content: &Content, zone: AreaId) -> BodyId {
    area::modules(content, zone)
        .find_map(|module| match module {
            LaidModule::Spawner(spawner) => spawner
                .npcs()
                .next()
                .map(|npc| npc.get(content).appearance(content).body),
            _ => None,
        })
        .or_else(|| {
            content
                .table::<NpcDef>()
                .ids()
                .next()
                .map(|npc| npc.get(content).appearance(content).body)
        })
        .unwrap_or_else(|| {
            let player = &content.built::<GameSettings>().player;
            player.first_class().get(content).look.resolve(content).body
        })
}
