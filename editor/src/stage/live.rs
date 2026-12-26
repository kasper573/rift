//! A server world run inside the editor, for the previews that need the game's own mechanics: a
//! status a designer applies to an actor, a skill used on a loop with the scene it needs set up
//! around the user. It steps at the server's tick rate in real time; the stage mirrors what it
//! holds.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::script::Expr;
use engine::core::script::condition;
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::{MeterPos, Meters, Seconds, StoreyPos};
use engine::core::vfx::VfxInstance;
use engine::systems::actor::plate;
use engine::systems::actor::{Action, Actor, Appearance, BodyId, LookDef};
use engine::systems::area::Place;
use engine::systems::area::{self, AreaId, LaidModule};
use engine::systems::class::ClassDef;
use engine::systems::equipment::query::Equipped;
use engine::systems::item::query::Holding;
use engine::systems::item::{ItemDef, ItemId, ItemKind, ItemStack};
use engine::systems::launch::{ServerDay, ServerWeather};
use engine::systems::movement::Position;
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::snapshot::{CharacterSnapshot, JoinAs, JoinOrigin, SnapshotSkill};
use engine::systems::player::{ClientId, JoinRequest, Players, SpawnPolicy, SpawnRules};
use engine::systems::reach;
use engine::systems::skill::using::{self, SkillAim};
use engine::systems::skill::{self, Affects, Rank, SkillDef, SkillId, Targeting};
use engine::systems::stat::{self, StatKind, Stats};
use engine::systems::status::{self, StatusEffectId};
use engine::systems::{GameSettings, TICK_HZ, from_client, server_app, start_server};

use super::{PosedActor, Scenario};

const SEED: u64 = 0x57a6e;
const TICKS_PER_FRAME_AT_MOST: u32 = 6;
const REST_BETWEEN_USES: Seconds = Seconds(1.0);
const TARGET_REACH: f64 = 2.0;
const AREA_REACH: f64 = 3.0;
const CROWD: u32 = 3;
const CLEAR_OF_USER: f64 = 1.3;
const STURDY: f32 = 1_000_000.0;
const STATUS_POWER: f32 = 1.0;

pub(crate) struct LiveWorld {
    world: World,
    clock: WallClock,
    carry: Duration,
    pub generation: u64,
    setup: Setup,
    /// What the scenario is up to, in words for the window: how many times its skill was used, or
    /// why it is refused.
    pub report: String,
    /// Raised once the scene no longer holds (a target fell), so it is built again.
    pub stale: bool,
}

enum Setup {
    Status {
        actor: Entity,
        effect: StatusEffectId,
    },
    Skill {
        user: Entity,
        skill: SkillId,
        targets: Vec<Entity>,
        aim: SkillAim,
        phase: Phase,
        uses: u32,
    },
}

enum Phase {
    Resting { until: UnixMillis },
    Playing { since: UnixMillis },
}

impl LiveWorld {
    pub fn build(
        content: &Content,
        scenario: &Scenario,
        generation: u64,
    ) -> Result<LiveWorld, String> {
        let settings = content.built::<GameSettings>();
        let spawn = settings.start;
        let clock = WallClock {
            now: SystemTime::now().into(),
            reset: UtcHour::MIDNIGHT,
        };
        let mut world = sandbox(content, spawn.area, SEED, clock, ServerDay::TURNING);
        let setup = match scenario {
            Scenario::Status { body, effect, .. } => Setup::Status {
                actor: spawn_sturdy(&mut world, content, *body, spawn.at, spawn.area),
                effect: *effect,
            },
            Scenario::Skill { skill } => {
                let scene = skill_scene(&mut world, content, *skill, spawn, SkillUserLevel::Last)?;
                Setup::Skill {
                    user: scene.user.actor,
                    skill: *skill,
                    targets: scene.targets,
                    aim: scene.aim,
                    phase: Phase::Resting {
                        until: clock.now.after(REST_BETWEEN_USES),
                    },
                    uses: 0,
                }
            }
        };
        let mut live = LiveWorld {
            world,
            clock,
            carry: Duration::ZERO,
            generation,
            setup,
            report: String::new(),
            stale: false,
        };
        live.reconcile(scenario);
        Ok(live)
    }

    /// Runs the world for `real` more time, a tick at a time, and the scenario with it.
    pub fn step(&mut self, real: Duration) {
        let period = TICK_HZ.period();
        self.carry = (self.carry + real).min(period * TICKS_PER_FRAME_AT_MOST);
        while self.carry >= period {
            self.carry -= period;
            self.clock.now = self.clock.now.after(Seconds(period.as_secs_f32()));
            self.world.insert_resource(self.clock);
            tick(&mut self.world);
            self.scenario_tick();
        }
    }

    /// Brings the world in line with what the scene asks: the status on or off the actor.
    pub(crate) fn reconcile(&mut self, scenario: &Scenario) {
        if let (Setup::Status { actor, effect }, Scenario::Status { applied, .. }) =
            (&self.setup, scenario)
        {
            let (actor, effect) = (*actor, *effect);
            let has = self
                .world
                .get::<status::Statuses>(actor)
                .is_some_and(|statuses| statuses.has(effect));
            if *applied && !has {
                status::apply(&mut self.world, actor, effect, STATUS_POWER, None);
            } else if !*applied && has {
                status::remove(&mut self.world, actor, effect);
            }
        }
    }

    pub fn actors(&self) -> Vec<PosedActor> {
        let content = self.world.resource::<Content>();
        self.cast()
            .into_iter()
            .filter_map(|entity| {
                Some(PosedActor {
                    look: self.world.get::<Appearance>(entity)?.clone(),
                    at: self.world.get::<Position>(entity)?.pos,
                    plate: plate::label_of(&self.world, content, entity),
                })
            })
            .collect()
    }

    pub fn vfx(&mut self) -> Vec<(Entity, VfxInstance)> {
        self.world
            .query::<(Entity, &VfxInstance)>()
            .iter(&self.world)
            .map(|(entity, instance)| (entity, instance.clone()))
            .collect()
    }

    fn cast(&self) -> Vec<Entity> {
        match &self.setup {
            Setup::Status { actor, .. } => vec![*actor],
            Setup::Skill { user, targets, .. } => std::iter::once(*user)
                .chain(targets.iter().copied())
                .collect(),
        }
    }

    fn scenario_tick(&mut self) {
        let now = self.clock.now;
        let Setup::Skill {
            user,
            skill,
            targets,
            aim,
            phase,
            uses,
        } = &mut self.setup
        else {
            return;
        };
        if targets
            .iter()
            .any(|target| stat::is_dead(&self.world, *target))
        {
            self.stale = true;
            return;
        }
        let content = self.world.resource::<Content>().clone();
        let def = skill.get(&content);
        match phase {
            Phase::Resting { until } if now >= *until => {
                if let Some(mut inventory) = self
                    .world
                    .get_mut::<engine::systems::item::Inventory>(*user)
                {
                    let _ = inventory.exchange(&content, &[], &def.uses_up);
                }
                if let Some(mut cooldowns) = self.world.get_mut::<skill::Cooldowns>(*user) {
                    cooldowns.0.remove(skill);
                }
                match using::use_skill(
                    &mut self.world,
                    *user,
                    *skill,
                    *aim,
                    using::SkillUseWay::Once,
                ) {
                    Ok(()) => {
                        *uses += 1;
                        *phase = Phase::Playing { since: now };
                        self.report = format!("{} · used {uses}×", def.name);
                    }
                    Err(reason) => self.report = reason.plain_words(&content),
                }
            }
            Phase::Resting { .. } => {}
            Phase::Playing { since } => {
                let since = *since;
                let playing =
                    self.world
                        .query::<&VfxInstance>()
                        .iter(&self.world)
                        .any(|instance| {
                            instance.started >= since
                                && instance.until.is_none_or(|until| until > now)
                        });
                let acting = self
                    .world
                    .get::<Actor>(*user)
                    .is_some_and(|actor| actor.action != Action::Idle);
                let going = acting
                    || reach::current(&self.world, *user).is_some()
                    || using::in_use(&self.world, *user);
                if !playing && !going {
                    *phase = Phase::Resting {
                        until: now.after(REST_BETWEEN_USES),
                    };
                }
            }
        }
    }
}

/// A server world over `content` opened on `area` as its day runs by `day`, where nobody dies
/// and nobody has joined yet.
pub(crate) fn sandbox(
    content: &Content,
    area: AreaId,
    seed: u64,
    clock: WallClock,
    day: ServerDay,
) -> World {
    let mut app = server_app(
        area,
        0,
        seed,
        clock,
        day.course(content, clock.now),
        ServerWeather::Turning.course(clock.now),
        content,
    );
    app.insert_resource(SpawnRules {
        policy: SpawnPolicy::Map,
        immortal: true,
    });
    start_server(&mut app);
    std::mem::take(app.world_mut())
}

pub struct Joined {
    pub conn: Entity,
    pub actor: Entity,
}

/// Joins a character as a player would, placed at `start`.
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

/// The scene a skill needs to be used: a character who knows it, as far along as `level` says,
/// wearing and carrying what it asks, with whatever it targets standing before them.
pub(crate) fn skill_scene(
    world: &mut World,
    content: &Content,
    skill: SkillId,
    spawn: Place,
    level: SkillUserLevel,
) -> Result<SkillScene, String> {
    let def = skill.get(content);
    let settings = content.built::<GameSettings>();
    let mut snapshot = CharacterSnapshot::of_def(content, "User", &settings.player);
    // Short of mana, it would show nothing of the skill.
    snapshot.stats = Stats::default();
    match taught_by(content, skill) {
        Some((class, node)) => {
            snapshot.class = class;
            if level == SkillUserLevel::Last {
                snapshot.xp = class.get(content).xp.last().copied().unwrap_or(0);
            }
            snapshot.skills = vec![SnapshotSkill {
                node,
                rank: Rank::FIRST,
            }];
        }
        None => match granted_by(content, skill) {
            Some(item) => carry(&mut snapshot, content, item),
            None => {
                return Err(format!(
                    "nothing teaches {}: no class tree has it and no gear grants it",
                    def.name
                ));
            }
        },
    }
    for item in required_items(content, def) {
        carry(&mut snapshot, content, item);
    }
    for stack in &def.uses_up {
        snapshot.carry(ItemStack::new(stack.item, stack.count));
    }
    let area = area::load(content, spawn.area);
    let free = |at: Pos<Meters>| area.walk().nearest(at).unwrap_or(at);
    let item_skill = join(world, snapshot.clone(), spawn, ClientId(1))?;
    let ally = || {
        let mut friend = CharacterSnapshot::of_def(content, "Friend", &settings.player);
        friend.start = snapshot.start;
        friend
    };
    let beside = Pos::new(spawn.at.x + TARGET_REACH, spawn.at.y);
    let targeting = skill.targeting(content);
    let (targets, aim) = match targeting {
        Targeting::User => (Vec::new(), SkillAim::None),
        Targeting::Spot => (
            Vec::new(),
            SkillAim::Point(StoreyPos::new(beside, spawn.storey)),
        ),
        Targeting::Single {
            affects: Affects::Enemy,
        } => {
            let enemy = spawn_sturdy(
                world,
                content,
                enemy_body(content, spawn.area),
                free(beside),
                spawn.area,
            );
            (vec![enemy], SkillAim::Actor(enemy))
        }
        Targeting::Single {
            affects: Affects::Ally,
        } => {
            let friend = join(
                world,
                ally(),
                Place {
                    at: free(beside),
                    ..spawn
                },
                ClientId(2),
            )?
            .actor;
            (vec![friend], SkillAim::Actor(friend))
        }
        Targeting::RangedArea { affects } | Targeting::MeleeArea { affects } => {
            let shape = skill
                .shape_at(content, Rank::FIRST)
                .ok_or("its area has no shape at its first rank")?;
            let point = Pos::new(spawn.at.x + AREA_REACH, spawn.at.y);
            let footprint = targeting.place(shape, spawn.at, point);
            let mut targets = Vec::new();
            let spots: Vec<Pos<Meters>> = footprint
                .spread(CROWD * 2)
                .into_iter()
                .filter(|spot| spot.distance(spawn.at).0 >= CLEAR_OF_USER)
                .take(CROWD as usize)
                .collect();
            for (index, spot) in spots.into_iter().enumerate() {
                let at = free(spot);
                targets.push(if affects == Affects::Enemy {
                    spawn_sturdy(
                        world,
                        content,
                        enemy_body(content, spawn.area),
                        at,
                        spawn.area,
                    )
                } else {
                    join(
                        world,
                        ally(),
                        Place { at, ..spawn },
                        ClientId(2 + index as u32),
                    )?
                    .actor
                });
            }
            (
                targets,
                SkillAim::Point(StoreyPos::new(point, spawn.storey)),
            )
        }
    };
    Ok(SkillScene {
        user: item_skill,
        targets,
        aim,
    })
}

/// An actor of a body that no use brings down, so the scene stands through every repeat.
fn spawn_sturdy(
    world: &mut World,
    content: &Content,
    body: BodyId,
    at: Pos<Meters>,
    area: AreaId,
) -> Entity {
    let def = NpcDef {
        name: body.name(content).to_owned(),
        look: LookDef::of(body),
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
        does: Vec::new(),
        topics: BTreeMap::new(),
        routines: Vec::new(),
        heard_as: None,
    };
    npc::spawn_actor(world, &def, at, area)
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
fn carry(snapshot: &mut CharacterSnapshot, content: &Content, item: ItemId) {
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
