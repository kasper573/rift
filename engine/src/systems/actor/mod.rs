use crate::core::script::Vocabulary;
use crate::core::script::{Expr, PeopleHost, QueryDef};
use std::collections::{HashMap, HashSet};

pub mod appearance;
pub mod body;
mod findings;
pub mod held;
pub mod layering;
pub mod look;
pub mod look_change;
pub mod look_change_window;
pub mod look_def;
pub mod look_shot;
pub mod mirror;
pub mod model;
pub mod model_editor;
pub mod options;
pub mod paints;
pub mod pieces;
pub mod plate;
pub mod playing;
pub mod portrait;
pub mod query;
pub mod render;
pub mod rigging;
pub mod skeleton;
pub mod stance;
pub mod steps;

pub use appearance::{Appearance, BodySize};
pub use body::{BodyDef, BodyId};
pub use held::{HandsAtWork, Held};
pub use look_def::{LookDef, LookId, LookRow};
pub use model::{ActorModel, Timing};
pub use pieces::{PieceId, Pieces};
pub use playing::{Animate, LastAction, Motion, Playing, Wait};
pub use stance::{StanceId, StanceRow};

use bevy_app::App;
use bevy_ecs::prelude::*;
use rayon::prelude::*;

use crate::core::par;
use crate::core::tick::{Cached, Planner};
use crate::systems::dialogue::ConversationSession;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumString, VariantArray};

use crate::core::content::{Content, ContentRegistry, LoadStep};
use crate::core::geometry::Capsule;
use crate::core::math::Pos;
use crate::core::render::{
    GroundHeights, Pointed, RenderOrigin, capsule_hit, ground_height, shows_on,
};
use crate::core::units::{MeterPos, Meters, MetersPerSec, PlaybackRate, Radians, Storey};
use crate::core::vfx::render::DrawnOver;
use crate::systems::area::AreaObject;
use crate::systems::dialogue;
use crate::systems::messages::messages;
use crate::systems::movement::{self, Path, Position, RenderPosition};
use crate::systems::npc::Npc;
use crate::systems::skill::Cooldowns;
use crate::systems::stat::{self, Stats};
use crate::systems::status::{ActiveAspects, Statuses, Traits};

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;

    app.replicate::<Actor>()
        .replicate::<Appearance>()
        .replicate::<Playing>()
        .replicate::<Held>()
        .replicate::<HandsAtWork>()
        .replicate::<held::Wielded>()
        .replicate::<held::ScriptedStance>()
        .replicate::<Hitbox>()
        .replicate::<Hurt>()
        .replicate_once::<Name>();
    look_change::register(app);
}

pub fn content(registry: &mut ContentRegistry) {
    registry
        .bundle::<BodyDef>()
        .called_at::<BodyDef>(crate::field!(BodyDef, ridden))
        .row::<StanceRow>()
        .named::<StanceRow>()
        .row::<LookRow>()
        .named::<LookRow>()
        // A body stands in every stance that is made of one of its own.
        .rests_on::<BodyDef, _>(|content| {
            let stances = content.table::<StanceRow>().iter();
            let stances = stances.map(|(id, stance)| (id, stance.clone()));
            stances.collect::<Vec<_>>()
        })
        .words(skeleton::PLAY, model::Declared::told)
        .builds(LoadStep::Files, model::build_all)
        .judges(LoadStep::Across, stance::check_all)
        .builds(LoadStep::Across, paints::find_shown)
        .judges(LoadStep::Across, look_def::check_all)
        .judges(LoadStep::Whole, findings::look_over);
}

#[derive(
    JsonSchema,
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
    VariantArray,
    EnumString,
    AsRefStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Action {
    #[default]
    Idle,
    Walk,
    Run,
    Attack,
    #[serde(rename = "death")]
    #[strum(serialize = "death")]
    Dead,
    Talk,
    /// A flinch at a blow landing, shown by a standing body that plays something for it.
    Hurt,
}

impl Action {
    /// The gaits a body may cover ground in, slowest first.
    pub const GAITS: [Action; 2] = [Action::Walk, Action::Run];

    /// Whether the action carries the body over the ground.
    pub fn moves(self) -> bool {
        Action::GAITS.contains(&self)
    }
}

/// How many blows have landed on an actor: its body flinches at each new one.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hurt(pub u32);

/// How an actor holds itself while idle: standing, or seated, resting on the ground or asleep when
/// its model has a clip for it.
#[derive(
    JsonSchema,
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
    VariantArray,
    EnumString,
    AsRefStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Pose {
    #[default]
    Idle,
    /// Seated on something: a chair, a bench.
    Sit,
    /// Sat down on the ground.
    Rest,
    Sleep,
}

/// One live character or npc: where it faces, what it does, how it stands and how fast it moves. Its
/// statuses, boosts, aspects and cooldowns start empty with it.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[require(Statuses, Traits, ActiveAspects, Cooldowns)]
pub struct Actor {
    pub facing: Radians,
    pub action: Action,
    pub pose: Pose,
    pub attack_rate: PlaybackRate,
    /// How fast the actor last walked, which its gait's clip plays to cover.
    pub speed: MetersPerSec,
}

/// The capsule an actor is hit in, standing at its position.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Hitbox(pub Capsule);

/// How high an actor's feet are drawn where that is not the ground under them: on what carries
/// them over it. A client's own, kept by whatever draws them carried.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Aloft(pub Meters);

/// How high the feet of `actor`, standing at `at`, are drawn: on what its storey has it stand
/// on there, unless something carries it over that.
pub fn foot_height(world: &World, actor: Entity, at: Pos<Meters>) -> Meters {
    world.get::<Aloft>(actor).map_or_else(
        || {
            let storey = storey_shown(world, actor);
            ground_under(world, actor).map_or(Meters(0.0), |ground| ground.height_on(at, storey))
        },
        |aloft| aloft.0,
    )
}

/// The ground `actor` is drawn over: its view's own, or else the world's.
fn ground_under(world: &World, actor: Entity) -> Option<&GroundHeights> {
    let of_its_view = world.get::<DrawnOver>(actor).map(|over| over.0.as_ref());
    of_its_view.or_else(|| world.get_resource::<GroundHeights>())
}

/// The storey `actor` is drawn on.
pub fn storey_shown(world: &World, actor: Entity) -> Storey {
    world
        .get::<RenderPosition>(actor)
        .map(|drawn| drawn.1)
        .or_else(|| world.get::<Position>(actor).map(|at| at.storey))
        .unwrap_or(Storey::GROUND)
}

/// How far over the ground at `at` the feet of `actor` are drawn.
pub fn lift(world: &World, actor: Entity, at: Pos<Meters>) -> Meters {
    foot_height(world, actor, at) - ground_height(world, at)
}

/// Whom the pointer picks: the nearest actor its ray runs through or thing lying under the ground
/// it points at that `accept` takes, the dead and `except` passed over.
pub fn target_at(
    world: &mut World,
    pointed: &Pointed,
    except: Option<Entity>,
    accept: impl Fn(&World, Entity) -> bool,
) -> Option<Entity> {
    let origin = *world.resource::<RenderOrigin>();
    // Nobody on a storey the picture doesn't show is there to point at.
    let bodies: Vec<(Entity, Pos<Meters>, Capsule)> = world
        .query::<(Entity, &Position, Option<&RenderPosition>, &Hitbox)>()
        .iter(world)
        .filter(|(entity, ..)| Some(*entity) != except)
        .map(|(entity, at, drawn, hitbox)| {
            let stands = drawn.map_or(at.stands(), |drawn| drawn.stands());
            (entity, stands, hitbox.0)
        })
        .filter(|(_, stands, capsule)| shows_on(world, stands.pos, stands.storey, capsule.radius))
        .map(|(entity, stands, capsule)| (entity, stands.pos, capsule))
        .collect();
    let mut hits: Vec<(Entity, f32)> = bodies
        .into_iter()
        .filter_map(|(entity, at, capsule)| {
            let foot = origin.world_point(at, foot_height(world, entity, at));
            capsule_hit(
                pointed.ray,
                foot,
                capsule.radius.0 as f32,
                capsule.height.0 as f32,
            )
            .map(|along| (entity, along))
        })
        .collect();
    if let Some(ground) = pointed.ground {
        let along = origin
            .world_point(ground, ground_height(world, ground))
            .distance(pointed.ray.origin);
        hits.extend(
            world
                .query::<(Entity, &AreaObject)>()
                .iter(world)
                .filter(|(entity, object)| Some(*entity) != except && object.shape.covers(ground))
                .map(|(entity, _)| (entity, along)),
        );
    }
    hits.sort_by(|(_, a), (_, b)| a.total_cmp(b));
    hits.into_iter()
        .map(|(entity, _)| entity)
        .find(|&entity| !stat::is_dead(world, entity) && accept(world, entity))
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Name {
    pub name: String,
}

/// What `actor` is called in what the game tells of it: a townsperson or a creature by the name
/// of what it is, a character by its own.
pub fn called(world: &World, actor: Entity) -> Option<String> {
    if let Some(npc) = world.get::<Npc>(actor) {
        return Some(npc.def.get(world.resource::<Content>()).name.to_string());
    }
    world.get::<Name>(actor).map(|name| name.name.clone())
}

pub fn face_toward(world: &mut World, actor: Entity, toward: Pos<Meters>) {
    let Some(at) = world.get::<Position>(actor).map(|position| position.pos) else {
        return;
    };
    let step = toward - at;
    if step.x == 0.0 && step.y == 0.0 {
        return;
    }
    if let Some(mut component) = world.get_mut::<Actor>(actor) {
        let action = component.action;
        set_facing(&mut component, Radians::of(step), action);
    }
}

pub fn set_facing(actor: &mut Mut<Actor>, facing: Radians, action: Action) {
    if actor.facing != facing || actor.action != action {
        actor.facing = facing;
        actor.action = action;
    }
}

/// Picks every actor's action from its state: dead, playing, walking, in conversation, or idle.
/// Everyone in a conversation faces whom they talk to. Every actor's action is worked out on every
/// core from the world as the tick found it, then set in the order the actors were found.
#[derive(Default)]
pub struct SettleActions {
    actors: Cached<ActorState, ()>,
    sessions: Cached<(Entity, &'static ConversationSession), ()>,
    settled: Vec<(Entity, Action, Option<Radians>)>,
}

type ActorState = (
    Entity,
    &'static Actor,
    Option<&'static Stats>,
    Option<&'static Playing>,
    Has<Path>,
);

impl Planner for SettleActions {
    fn prepare(&mut self, world: &mut World) {
        self.actors.ready(world);
        self.sessions.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let talking: HashSet<Entity> = dialogue::parties(self.sessions.query(world).iter())
            .into_iter()
            .collect();
        let facing_partner: HashMap<Entity, Radians> =
            dialogue::turned(self.sessions.query(world).iter())
                .into_iter()
                .filter_map(|(me, partner)| {
                    let (at, there) = (
                        movement::position(world, me)?,
                        movement::position(world, partner)?,
                    );
                    (at.distance(there) > Meters(1e-3)).then(|| (me, Radians::of(there - at)))
                })
                .collect();
        let situations: Vec<_> = self.actors.query(world).into_iter().collect();
        self.settled = situations
            .par_iter()
            .with_min_len(par::grain(world, situations.len()))
            .filter_map(|&(entity, actor, stats, playing, walking)| {
                let action = if stats.is_some_and(stat::dead) {
                    Action::Dead
                } else if let Some(playing) = playing {
                    playing.motion.action()
                } else if walking {
                    if actor.action.moves() {
                        actor.action
                    } else {
                        Action::Walk
                    }
                } else if talking.contains(&entity) {
                    Action::Talk
                } else {
                    Action::Idle
                };
                let facing = facing_partner
                    .get(&entity)
                    .copied()
                    .filter(|_| action == Action::Talk);
                let changed =
                    actor.action != action || facing.is_some_and(|facing| actor.facing != facing);
                changed.then_some((entity, action, facing))
            })
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (entity, action, facing) in self.settled.drain(..) {
            let Some(mut actor) = world.get_mut::<Actor>(entity) else {
                continue;
            };
            match facing {
                Some(facing) => set_facing(&mut actor, facing, action),
                None => set_action(&mut actor, action),
            }
        }
    }
}

pub(crate) fn set_action(actor: &mut Mut<Actor>, action: Action) {
    if actor.action != action {
        actor.action = action;
    }
}

messages! {
    /// What the game says of the actors in the world, players and NPCs alike.
    pub struct ActorMessages {
        /// The option on another player that asks them to trade.
        trade,
        /// The option to trade with a player farther off than trading reaches, `{reach}` meters.
        trade_walks(reach: Number),
        /// The option on another player that adds them as a friend.
        add_friend,
        /// The option on another player that blocks them.
        block,
        /// The heading over the options on a player: their name `{name}` and level `{level}`.
        name_and_level(level: Number, name: Text),
        /// The level `{level}` in the box beside the bars of an actor's plate.
        plate_level(level: Number),
    }
}

/// Whether `expr` is a query of the kind `Q`.
fn asks<Q: QueryDef>(expr: &Expr) -> bool {
    matches!(expr, Expr::Query(query) if query.is::<Q>())
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.people(PeopleHost {
        subject: || Expr::query(query::Subject {}),
        owner: || Expr::query(query::Owner {}),
        is_subject: |who| asks::<query::Subject>(who),
        is_owner: |who| asks::<query::Owner>(who),
    });
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .effect::<playing::Animate>("animate")
        .effect::<playing::SetStance>("set_stance")
        .effect::<playing::SetPose>("set_pose")
        .effect::<appearance::SetAppearance>("set_appearance")
        .effect::<look_change::OpenLookChange>("open_look_change")
        .effect::<held::SetHeld>("set_held")
        .effect::<held::Wield>("wield");
}
