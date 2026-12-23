//! Mounts: what a player rides. A mount is no creature of its own: it is its rider's ride, drawn
//! under them for as long as they sit on it and gone when they leave.

pub mod effect;
pub mod plate;
pub mod query;
pub mod render;
pub mod seat;

use crate::core::script::ReachDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Vocabulary;
use crate::systems::player::session;
use std::collections::BTreeSet;

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{EnumDiscriminants, IntoStaticStr, VariantArray};

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, Loading, ModuleRule, ModuleSet, NamedContent,
    RowCheck, SchemaMark,
};
use crate::core::math::Pos;
use crate::core::script::{
    OwnerRow, RunnerKind, ScriptModule, ScriptedRow, Scripts, module_scripts,
};
use crate::core::text::LineText;
use crate::core::tick::{Cached, Planner};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, Seconds, Storey};
use crate::systems::actor::model::{ActorModel, ModelId};
use crate::systems::actor::skeleton::{Declared, JointName, MoveName};
use crate::systems::actor::{Appearance, Hitbox, playing};
use crate::systems::area::Place;
use crate::systems::area::{self, AreaId, AreaTag, AreaWalk};
use crate::systems::history::HistoryTopic;
use crate::systems::messages::{self, messages};
use crate::systems::movement;
use crate::systems::notification::{self, Notification};
use crate::systems::skill::casting::CastAim;
use crate::systems::skill::{self, SkillDef, SkillId, Targeting};
use crate::systems::stat;
use crate::systems::status::aspect;

messages! {
    /// What the game says of mounts.
    pub struct MountMessages {
        /// What a player is told calling a mount where the area, or the building they stand in,
        /// bars its kind, or arriving on foot in one.
        barred_here,
        /// What a player is told calling a mount that floats at a spot where nothing floats it.
        no_liquid_in_reach,
        /// What a rider is told calling a mount.
        step_off_first,
        /// What a rider is told stepping off where no ground lies within their mount's reach.
        no_ground_in_reach,
        /// What a rider is told doing what their seat on `{mount}` does not let them.
        not_from_mount(mount: Text),
        /// What a rider of `{mount}` is told arriving through a warp at a spot it can't be at, on foot.
        not_here(mount: Text),
        /// What calling a mount says when there is nobody to ride it.
        nobody_to_ride,
        /// The button on the mount plate that steps the rider off.
        step_off,
    }
}

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};
    app.replicate::<Riding>()
        .add_client_message::<seat::MountRequest>();
}

pub type MountId = ContentId<MountDef>;

/// Something a player rides. Whatever it changes about its rider comes from its script, which
/// runs on the rider for as long as they ride it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountDef {
    /// The mount's name, as players see it.
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
    /// The model the mount is seen as.
    pub look: ModelId,
    pub travels: Travels,
    /// How far from the mount its rider may step off it.
    pub reach: Meters,
    /// Where its rider sits, and what they may do from there.
    pub rider: MountSeat,
    /// What comes of a rider doing what their seat does not let them.
    pub barred: BarredAct,
    /// Where the mount carries what its rider holds while they ride: the hands of its model's
    /// skeleton, by name, the first taking what the rider's first hand holds and so on, each
    /// holding it as a hand holds it. The rider's hands are then free, and what they hold stays
    /// theirs, held. A hand of the rider's past the last keeps what it holds, as every hand does on
    /// a mount that names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gear: Vec<String>,
    /// Scripts that run on the rider while they ride.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<MountModule>,
}

/// How a mount travels, and so where it may go.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, EnumDiscriminants)]
#[serde(tag = "type", rename_all = "snake_case")]
#[strum_discriminants(
    name(MountKind),
    derive(JsonSchema, Serialize, Deserialize, Hash, IntoStaticStr, VariantArray),
    serde(rename_all = "snake_case"),
    strum(serialize_all = "snake_case")
)]
pub enum Travels {
    /// Over the ground a walker walks.
    Riding,
    /// Over everything within the area's bounds. Its riders are drawn `height` over the land or
    /// the liquid below, their drawn height following what lies below over `eases`.
    Flying {
        /// How high above the land or water its riders are drawn.
        height: Meters,
        /// How long it takes to rise or sink as the ground below changes.
        eases: Seconds,
    },
    /// Wherever liquid stands at least `draught` deep.
    Floating {
        /// The shallowest liquid it can float in.
        draught: Meters,
    },
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountSeat {
    /// The joint of the mount's model its rider sits on: their feet at the joint, facing the way
    /// it faces.
    pub joint: JointName,
    /// The move its rider makes over and over for as long as they sit there, in place of
    /// standing and walking.
    pub rides: MoveName,
    /// What its rider may do from it. Anything else is barred.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    pub may: Vec<RiderAct>,
}

/// What a seat may let its rider do. A rider may always steer, chat, emote, open their menus and
/// step off.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RiderAct {
    /// Casting skills and attacking.
    Skills,
    /// Using items.
    Items,
    /// Working a resource.
    Gather,
    /// Talking, trading, using a bench or a door.
    Interact,
    /// Picking up what lies on the ground.
    PickUp,
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BarredAct {
    /// Nothing happens but the rider being told.
    Refuse,
    /// The rider steps off where they stand and then does it. Where they cannot stand, it is
    /// refused.
    StepOff,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MountModule {
    Script(ScriptModule),
}

impl ContentFile for MountDef {
    const TABLE: &'static str = "mount";

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        check.at_least("/reach", self.reach.0, 0.0, "meters");
        match self.travels {
            Travels::Riding => {}
            Travels::Flying { height, eases } => {
                check.at_least("/travels/height", height.0, 0.0, "meters");
                check.at_least("/travels/eases", eases.0, 0.0, "seconds");
            }
            Travels::Floating { draught } => {
                check.at_least("/travels/draught", draught.0, 0.0, "meters");
            }
        }
    }
}

impl NamedContent for MountDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ModuleSet for MountDef {
    type Module = MountModule;

    fn modules(&self) -> &[MountModule] {
        &self.modules
    }

    fn modules_mut(&mut self) -> &mut Vec<MountModule> {
        &mut self.modules
    }

    fn rule(_: &MountModule) -> ModuleRule {
        ModuleRule::AnyNumber
    }
}

impl ScriptedRow for MountDef {
    const OWNER: RunnerKind = MOUNT_RUNNER;

    fn scripts(&self) -> Vec<(String, &ScriptModule)> {
        module_scripts(&self.modules, |module| match module {
            MountModule::Script(script) => Some(script),
        })
    }
}

/// On every rider: the mount they ride. Both the server and every client pick a rider's mesh and
/// pace from it.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Riding {
    pub mount: MountId,
}

/// The moves `mounts` are ridden with: made over and over for as long as a rider sits, where any
/// other move is made once and lands.
pub fn sat_moves<'a>(mounts: impl IntoIterator<Item = &'a MountDef>) -> BTreeSet<MoveName> {
    mounts
        .into_iter()
        .map(|mount| mount.rider.rides.clone())
        .collect()
}

/// Whether `entity` sits on a mount.
pub fn rides(world: &World, entity: Entity) -> bool {
    world.get::<Riding>(entity).is_some()
}

/// How the mount `entity` rides travels: nothing for whoever is on foot.
pub fn travels(content: &Content, world: &World, entity: Entity) -> Option<Travels> {
    world
        .get::<Riding>(entity)
        .map(|riding| riding.mount.get(content).travels)
}

/// Whether what `entity` rides carries them over liquid and steep ground alike: a mount that
/// flies or floats wades through nothing.
pub fn lifted(content: &Content, world: &World, entity: Entity) -> bool {
    matches!(
        travels(content, world, entity),
        Some(Travels::Flying { .. } | Travels::Floating { .. })
    )
}

/// How far from their mount `rider` may step off it.
pub fn reach_of(world: &World, rider: Entity) -> Option<Meters> {
    let riding = world.get::<Riding>(rider)?;
    Some(riding.mount.get(world.resource::<Content>()).reach)
}

/// Whether what `rider` rides is on its way somewhere.
pub fn under_way(world: &World, rider: Entity) -> bool {
    rides(world, rider) && movement::moving(world, rider)
}

/// Every depth of liquid some mount of the game floats at, the shallowest first.
pub fn draughts(content: &Content) -> Vec<Meters> {
    let mut draughts: Vec<Meters> = content
        .table::<MountDef>()
        .rows()
        .filter_map(|mount| match mount.travels {
            Travels::Floating { draught } => Some(draught),
            Travels::Riding | Travels::Flying { .. } => None,
        })
        .collect();
    draughts.sort_by(|a, b| a.0.total_cmp(&b.0));
    draughts.dedup();
    draughts
}

/// Where a mount that travels as `travels` goes in `area`: none in an area that bars its kind.
pub fn walk_in(content: &Content, area: AreaId, travels: Travels) -> Option<AreaWalk<'_>> {
    walk_on(content, area, travels, Storey::GROUND)
}

/// Where a mount that travels as `travels` goes on `storey` of `area`: one that goes over the
/// ground over that storey's floors, and one the air or the liquid carries on the ground's
/// storey alone.
fn walk_on(
    content: &Content,
    area: AreaId,
    travels: Travels,
    storey: Storey,
) -> Option<AreaWalk<'_>> {
    if !welcome_in(content, area, travels) {
        return None;
    }
    let area = area::load(content, area);
    match travels {
        Travels::Riding => Some(area.walk_on(storey, false)),
        Travels::Flying { .. } if storey.is_ground() => Some(area.walk_for(false, true)),
        Travels::Floating { draught } if storey.is_ground() => area.afloat(draught),
        Travels::Flying { .. } | Travels::Floating { .. } => None,
    }
}

/// The skills that call `mount`: those whose script's `mount` effect names it.
pub fn callers(content: &Content, mount: MountId) -> Vec<SkillId> {
    let scripts = content.built::<Scripts>();
    content
        .ids::<SkillDef>()
        .filter(|skill| {
            scripts
                .may_do(OwnerRow::of_row(*skill))
                .reaching::<Mounts>()
                .any(|mounts| mounts.0 == mount)
        })
        .collect()
}

/// The mount a skill calls: the one its script's `mount` effect names.
pub fn called_by(world: &World, skill: SkillId) -> Option<MountId> {
    let scripts = world.resource::<Scripts>();
    scripts
        .may_do(OwnerRow::of_row(skill))
        .reaching::<Mounts>()
        .next()
        .map(|mounts| mounts.0)
}

/// Whether using `skill` is how `rider` leaves the mount they ride: the skill that called it.
pub fn left_by(world: &World, rider: Entity, skill: SkillId) -> bool {
    called_by(world, skill).is_some_and(|mount| rides_on(world, rider, mount))
}

/// Whether `rider` rides a `mount`.
pub fn rides_on(world: &World, rider: Entity, mount: MountId) -> bool {
    world
        .get::<Riding>(rider)
        .is_some_and(|riding| riding.mount == mount)
}

/// Why `actor` could not use `skill` as they are, whatever they aim it at, in the game's words:
/// a ban they hold stops it, or the mount it calls may not be called here. Nothing for
/// the skill that called the mount they ride, which is how they leave it.
pub fn shut(world: &World, actor: Entity, skill: SkillId) -> Option<LineText> {
    if left_by(world, actor, skill) {
        return None;
    }
    let attempt = skill::attempt(world, actor, skill, world.resource::<Content>());
    seat::barred(world, actor, attempt)
        .or_else(|| called_by(world, skill).and_then(|mount| unwelcome(world, actor, mount)))
}

/// Why `caster` may not call `mount` at `aim`, in the game's words.
pub fn uncallable(world: &World, caster: Entity, mount: MountId, aim: CastAim) -> Option<LineText> {
    if let Some(refusal) = unwelcome(world, caster, mount) {
        return Some(refusal);
    }
    let content = world.resource::<Content>();
    let words = &messages::of(world.resource::<Content>()).mount;
    let def = mount.get(content);
    let tag = world.get::<AreaTag>(caster)?;
    match def.travels {
        Travels::Riding | Travels::Flying { .. } => None,
        Travels::Floating { draught } => {
            let floats = match aim {
                CastAim::Point(spot) => area::load(content, tag.area)
                    .afloat(draught)
                    .is_some_and(|liquid| liquid.walkable(spot.pos)),
                CastAim::Actor(_) | CastAim::None => false,
            };
            (!floats).then(|| words.no_liquid_in_reach().into())
        }
    }
}

/// Why `caster` may call no `mount` where they are, wherever they would call it to, in the
/// game's words: they already ride, or their area or the building they stand in bars mounts of
/// its kind.
fn unwelcome(world: &World, caster: Entity, mount: MountId) -> Option<LineText> {
    let content = world.resource::<Content>();
    let words = &messages::of(world.resource::<Content>()).mount;
    if world.get::<Riding>(caster).is_some() {
        return Some(words.step_off_first().into());
    }
    let travels = mount.get(content).travels;
    let welcome = standing(world, caster).is_some_and(|place| welcome_at(content, place, travels));
    (!welcome).then(|| words.barred_here().into())
}

/// Seats `caster` on a `mount` of their own: where they stand, or for a mount that floats on the
/// liquid at the spot `aim` picks.
pub fn call(
    world: &mut World,
    caster: Entity,
    mount: MountId,
    aim: CastAim,
) -> Result<(), LineText> {
    if let Some(refusal) = uncallable(world, caster, mount, aim) {
        return Err(refusal);
    }
    let riding = Riding { mount };
    let travels = mount.get(world.resource::<Content>()).travels;
    match (travels, aim) {
        (Travels::Floating { .. }, CastAim::Point(spot)) => {
            movement::hop(world, caster, StoreyPos::ground(spot.pos))
        }
        _ => movement::halt(world, caster),
    }
    seat(world, caster, riding);
    Ok(())
}

/// The rider leaves their seat: for the spot `at` when they picked one, else for the free ground
/// nearest them. Refused when that lies farther from the mount than its reach, which is the only
/// way off a mount: nothing moves a rider to ground anywhere else.
pub fn step_off(world: &mut World, rider: Entity, at: Option<Pos<Meters>>) -> Result<(), LineText> {
    if !rides(world, rider) {
        return Ok(());
    }
    let spot = StoreyPos::new(landing(world, rider, at)?, movement::storey(world, rider));
    unseat(world, rider);
    movement::hop_beside(world, rider, spot);
    Ok(())
}

/// Where `rider` would stand if they stepped off for the spot `at`, or with none for the free
/// ground nearest them: refused, in the game's words, where that is no ground a walker stands on
/// within the mount's reach of them.
pub fn landing(
    world: &World,
    rider: Entity,
    at: Option<Pos<Meters>>,
) -> Result<Pos<Meters>, LineText> {
    let content = world.resource::<Content>();
    let refusal = || LineText::from(messages::of(content).mount.no_ground_in_reach());
    let (Some(riding), Some(from), Some(tag)) = (
        world.get::<Riding>(rider),
        movement::position(world, rider),
        world.get::<AreaTag>(rider),
    ) else {
        return Err(refusal());
    };
    let storey = movement::storey(world, rider);
    let area = area::load(content, tag.area);
    let ground = area.walk_on(storey, false);
    let toward = at.unwrap_or(from);
    if at.is_some_and(|at| !ground.walkable(at)) || ground.nearest(toward).is_none() {
        return Err(refusal());
    }
    let toward = StoreyPos::new(toward, storey);
    let spot = movement::place_beside(world, tag.area, &ground, toward);
    // What flies or floats comes down through no roof and no floor.
    let covered = lifted(content, world, rider) && area.covered(spot);
    if covered || from.distance(spot) > riding.mount.get(content).reach {
        return Err(refusal());
    }
    Ok(spot)
}

/// Whether a rider of a mount that travels as `travels` stays on it arriving at `place`: the
/// area and the building the spot lies in must allow its kind, and the spot must be one it
/// travels over. Every warp asks this.
pub fn carried_to(content: &Content, place: Place, travels: Travels) -> bool {
    welcome_at(content, place, travels) && rides_at(content, place, travels)
}

/// What a rider takes through a warp into another world, to ride on once they arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossingRide {
    pub mount: MountId,
}

/// The ride `rider` would take into another world with them.
pub fn crossing(world: &World, rider: Entity) -> Option<CrossingRide> {
    let riding = world.get::<Riding>(rider)?;
    Some(CrossingRide {
        mount: riding.mount,
    })
}

/// Seats `rider` on what they rode before they crossed into this world, where it may be at the
/// spot they were put down at, its ground held. Otherwise they arrive on foot, told why.
pub fn arrive(world: &mut World, rider: Entity, ride: CrossingRide) {
    let content = world.resource::<Content>().clone();
    let Some(place) = standing(world, rider) else {
        return;
    };
    let travels = ride.mount.get(&content).travels;
    if carried_to(&content, place, travels) {
        seat(world, rider, Riding { mount: ride.mount });
    } else {
        movement::hop_beside(world, rider, StoreyPos::new(place.at, place.storey));
        tell_on_foot(world, rider, ride.mount, place);
    }
}

/// Takes `actor` off their mount before a warp into another area, where mounts like it may not
/// go, telling them why. Whether the spot a warp leads to carries the mount is settled where its
/// ground is held: within this world as the rider lands, in another world as they arrive there.
pub fn warping(world: &mut World, actor: Entity, to: Place) {
    let Some(riding) = world.get::<Riding>(actor).copied() else {
        return;
    };
    if world.get::<AreaTag>(actor).map(|tag| tag.area) == Some(to.area) {
        return;
    }
    let content = world.resource::<Content>().clone();
    if !welcome_in(&content, to.area, riding.mount.get(&content).travels) {
        unseat(world, actor);
        tell_on_foot(world, actor, riding.mount, to);
    }
}

/// Takes `rider` off their mount as they are put down at `at` within this world, its ground
/// held, should it not be at that spot, telling them why.
pub fn put_down(world: &mut World, rider: Entity, at: StoreyPos) {
    let Some(riding) = world.get::<Riding>(rider).copied() else {
        return;
    };
    let Some(tag) = world.get::<AreaTag>(rider) else {
        return;
    };
    let place = Place::on(tag.area, at);
    let content = world.resource::<Content>().clone();
    if !carried_to(&content, place, riding.mount.get(&content).travels) {
        unseat(world, rider);
        tell_on_foot(world, rider, riding.mount, place);
    }
}

/// Whether `rider` stands, on what they ride, where they could stand on foot.
pub fn over_ground(world: &World, rider: Entity) -> bool {
    let content = world.resource::<Content>();
    match (
        movement::position(world, rider),
        world.get::<AreaTag>(rider),
    ) {
        (Some(at), Some(tag)) => area::load(content, tag.area).walk().walkable(at),
        _ => false,
    }
}

/// Takes every rider off their mount who may ride it no longer where they are: one who fell,
/// where they fell, and one who rode into a building that bars their mount, who goes on from
/// its door on foot and is told why. Nobody is moved for it.
#[derive(Default)]
pub struct UnseatRiders {
    riders: Cached<(Entity, &'static Riding), ()>,
    fallen: Vec<Entity>,
    barred: Vec<(Entity, MountId, Place)>,
}

impl Planner for UnseatRiders {
    fn prepare(&mut self, world: &mut World) {
        self.riders.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let content = world.resource::<Content>();
        self.fallen.clear();
        self.barred.clear();
        for (rider, riding) in self.riders.query(world).iter() {
            if stat::is_dead(world, rider) {
                self.fallen.push(rider);
                continue;
            }
            // Only a mount that goes over the ground comes into a room: one that flies passes
            // over its roof.
            let travels = riding.mount.get(content).travels;
            if !matches!(travels, Travels::Riding) {
                continue;
            }
            if let Some(place) = standing(world, rider)
                && barred_indoors(content, place, travels)
            {
                self.barred.push((rider, riding.mount, place));
            }
        }
    }

    fn apply(&mut self, world: &mut World) {
        for rider in self.fallen.drain(..) {
            unseat(world, rider);
        }
        for (rider, mount, place) in self.barred.drain(..) {
            unseat(world, rider);
            tell_on_foot(world, rider, mount, place);
        }
    }
}

/// What every mount must hold against the rest of the game: its rider seated on a joint of its own
/// model, their gear carried on hands of it, riding with a move some skeleton declares, and a
/// skill that calls it aimed as it travels.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let declared = content.built::<Declared>();
    for (id, mount) in loading.rows::<MountDef>(&content) {
        let model = ActorModel::loaded(&content, mount.look);
        let seat = &mount.rider;
        if !model.is_none_or(|model| model.has_joint(&seat.joint)) {
            loading.row_error(
                id,
                "/rider/joint",
                ContentProblem::new(
                    "unknown joint",
                    seat.joint.as_str(),
                    "a joint of the mount's model",
                ),
            );
        }
        for (index, hand) in mount.gear.iter().enumerate() {
            if !model.is_none_or(|model| model.hands().iter().any(|held| held.name == *hand)) {
                loading.row_error(
                    id,
                    &format!("/gear/{index}"),
                    ContentProblem::new("unknown hand", hand, "a hand of the mount's model"),
                );
            }
        }
        if !declared.moves.contains(&seat.rides) {
            loading.row_error(
                id,
                "/rider/rides",
                ContentProblem::new(
                    "undeclared move",
                    seat.rides.as_str(),
                    "a move some skeleton's set declares",
                ),
            );
        }
    }
    let scripts = content.built::<Scripts>();
    for (id, _) in loading.rows::<SkillDef>(&content) {
        let target = id.targeting(&content);
        let may_do = scripts.may_do(OwnerRow::of_row(id));
        let mounts: Vec<MountId> = may_do.reaching::<Mounts>().map(|mounts| mounts.0).collect();
        for mount in mounts {
            let floats = matches!(mount.get(&content).travels, Travels::Floating { .. });
            let (aimed, wanted) = if floats {
                (target == Targeting::Spot, "spot")
            } else {
                (target == Targeting::Caster, "caster")
            };
            if !aimed {
                loading.row_error(
                    id,
                    "/target",
                    ContentProblem::new(
                        "aimed unlike its mount",
                        format!("{} calls {}", target.label(), mount.path(&content)),
                        format!("target {wanted}"),
                    ),
                );
            }
        }
    }
}

/// Whether a mount that travels as `travels` may be ridden at `at` in `area`.
fn rides_at(content: &Content, place: Place, travels: Travels) -> bool {
    walk_on(content, place.area, travels, place.storey).is_some_and(|walk| walk.walkable(place.at))
}

/// Whether `area` lets in mounts that travel as `travels`.
fn welcome_in(content: &Content, area: AreaId, travels: Travels) -> bool {
    area.get(content).mounts.allow(MountKind::from(travels))
}

/// Whether mounts that travel as `travels` are let in at `place`: by its area, and by the
/// building whose room it lies in.
fn welcome_at(content: &Content, place: Place, travels: Travels) -> bool {
    welcome_in(content, place.area, travels) && !barred_indoors(content, place, travels)
}

/// Whether `place` lies in a room of a building whose kind bars mounts that travel as
/// `travels`.
fn barred_indoors(content: &Content, place: Place, travels: Travels) -> bool {
    area::load(content, place.area)
        .building_at(place.at, place.storey)
        .is_some_and(|(_, building)| {
            let mounts = &building.building.get(content).mounts;
            !mounts.allow(MountKind::from(travels))
        })
}

/// Which mounts are ridden somewhere: all or none of them, or those that travel in the ways
/// listed. One called where it isn't is refused, and a rider who warps in arrives on foot.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MountsAllowed {
    #[schemars(title = "All or none")]
    All(bool),
    #[schemars(title = "Only some")]
    Listed(Vec<MountKind>),
}

impl Default for MountsAllowed {
    fn default() -> MountsAllowed {
        MountsAllowed::All(true)
    }
}

impl MountsAllowed {
    /// None at all.
    pub const NONE: MountsAllowed = MountsAllowed::All(false);

    pub fn is_none(&self) -> bool {
        *self == MountsAllowed::NONE
    }

    pub fn allow(&self, kind: MountKind) -> bool {
        match self {
            MountsAllowed::All(allowed) => *allowed,
            MountsAllowed::Listed(kinds) => kinds.contains(&kind),
        }
    }
}

/// Seats `rider` on the mount `riding` names, where they are: what a pointer lands on is the
/// mount, and its script holds on them. They take the seat at once, so whatever they were doing
/// on foot, as the cast that called the mount, ends there.
fn seat(world: &mut World, rider: Entity, riding: Riding) {
    playing::cut_short(world, rider);
    let content = world.resource::<Content>().clone();
    let look = riding.mount.get(&content).look;
    let hitbox = Hitbox(ActorModel::get(&content, look).hitbox());
    world.entity_mut(rider).insert((riding, hitbox));
    aspect::resettle(world, rider);
}

/// Takes `rider` out of their seat where they are: they are themselves to hit again, and their
/// mount's script no longer holds on them.
pub(crate) fn unseat(world: &mut World, rider: Entity) {
    let content = world.resource::<Content>().clone();
    let own = world
        .get::<Appearance>(rider)
        .map(|appearance| appearance.hitbox(&content));
    let mut seated = world.entity_mut(rider);
    if seated.take::<Riding>().is_none() {
        return;
    }
    if let Some(own) = own {
        seated.insert(own);
    }
    aspect::resettle(world, rider);
}

/// Tells `rider` they are on foot at `place`, their `mount` left behind: its area or the
/// building it lies in bars its kind, or the spot is none it travels over.
fn tell_on_foot(world: &mut World, rider: Entity, mount: MountId, place: Place) {
    let content = world.resource::<Content>().clone();
    let def = mount.get(&content);
    let words = &messages::of(world.resource::<Content>()).mount;
    let said = if welcome_at(&content, place, def.travels) {
        words.not_here(&def.name)
    } else {
        words.barred_here().to_owned()
    };
    let told = Notification::feed(HistoryTopic::Notification, said);
    notification::notify(world, rider, None, told);
}

fn standing(world: &World, actor: Entity) -> Option<Place> {
    Some(Place::on(
        world.get::<AreaTag>(actor)?.area,
        movement::standing(world, actor)?,
    ))
}

pub const MOUNT_RUNNER: RunnerKind = RunnerKind::new("mount");

/// A script that may seat someone on a mount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mounts(pub MountId);

impl ReachDef for Mounts {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    query::scripting(vocabulary);
    vocabulary
        .runner(
            MOUNT_RUNNER,
            RunnerSpec::named_row::<MountDef>()
                .stateless()
                .starting_with_world(),
        )
        .binder(|loading, content, bind| bind.bind_table::<MountDef>(loading, content));
    effect::scripting(vocabulary);
}

/// The mount the player's character rides, as the plate shows it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownMount {
    pub mount: MountId,
    pub kind: MountKind,
    /// Why they cannot step off where they are, in the game's words.
    pub step_off_shut: Option<String>,
}

pub fn shown(world: &mut World) -> Option<ShownMount> {
    let me = session::me(world)?;
    let riding = riding(world)?;
    let def = riding.mount.get(world.resource::<Content>());
    Some(ShownMount {
        mount: riding.mount,
        kind: MountKind::from(def.travels),
        step_off_shut: step_off_shut(world, me)
            .map(|why| why.plain_words(world.resource::<Content>())),
    })
}

pub(crate) fn riding(world: &World) -> Option<Riding> {
    session::my_character(world)?.get::<Riding>().copied()
}

/// Whether `rider` floats where no walker could stand, and so picks the ground they leave for.
pub(crate) fn afloat(world: &World, rider: Entity) -> bool {
    let content = world.resource::<Content>();
    matches!(
        travels(content, world, rider),
        Some(Travels::Floating { .. })
    ) && !over_ground(world, rider)
}

/// Why `rider` cannot step off where they are, in the game's words: nothing afloat, where the
/// ground is theirs to pick.
pub(crate) fn step_off_shut(world: &World, rider: Entity) -> Option<LineText> {
    if afloat(world, rider) {
        return None;
    }
    landing(world, rider, None).err()
}
