//! Mounts: what a player rides. A mount is no creature of its own: it is its rider's ride, drawn
//! under them for as long as they sit on it and gone when they leave.

pub mod effect;
pub mod plate;
pub mod query;
pub mod render;
pub mod seat;
pub mod steps;

use crate::core::script::ReachDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Stands;
use crate::core::script::Vocabulary;
use crate::core::script::behaviour::behaving;
use crate::core::script::{Behaving, Bind, Facts, ScriptSite};
use crate::core::work::OffFrame;
use crate::systems::player::session;
use crate::systems::status::aspect::Activated;

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{EnumDiscriminants, IntoStaticStr, VariantArray};

use crate::core::content::{
    Content, ContentProblem, GameText, Loading, NameForms, RowCheck, SchemaMark, fields_file,
    laid_as_group, laid_as_value,
};
use crate::core::math::Pos;
use crate::core::script::{OwnerRow, RunnerKind, Scripts};
use crate::core::text::LineText;
use crate::core::tick::{Cached, Planner};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, Storey};
use crate::systems::actor::body::{BodyDef, BodyId, Hover, Point};
use crate::systems::actor::model::{ActorModel, Declared};
use crate::systems::actor::rigging;
use crate::systems::actor::skeleton::{Hand, PlayName};
use crate::systems::actor::{Appearance, Hitbox, playing};
use crate::systems::area::Place;
use crate::systems::area::{self, AreaId, AreaReads, AreaTag, AreaWalk};
use crate::systems::history::HistoryTopic;
use crate::systems::messages::{self, messages};
use crate::systems::movement;
use crate::systems::notification::{self, Notification};
use crate::systems::skill::using::SkillAim;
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

behaving! {
lasts "While ridden";
/// What makes a body something players ride. Whatever it changes about its rider comes from what
/// it does, which holds on the rider for as long as they ride it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct Ridden {
    /// What the rider reads.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// Where the rider's feet are, and which way they face.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub seat: Point,
    /// What the rider plays over and over while they sit.
    #[schemars(title = "Rider plays")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a clip for its rider"))]
    pub rides: PlayName,
    /// Over ground, through the air, or on liquid.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a way to travel"))]
    pub travels: Travels,
    /// How far from it a rider may step off.
    #[schemars(title = "Steps off within")]
    pub reach: Meters,
    /// The hands that carry what the rider holds, by name: the first takes what the rider's first
    /// hand holds, and so on. None of them leaves it with the rider.
    #[schemars(title = "Carries the rider's things in")]
    #[schemars(transform = SchemaMark::Blank.with("all its hands, in order"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gear: Option<Vec<String>>,
    /// What the rider may do from the seat.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("only ride"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub may: Vec<RiderAct>,
    /// What comes of doing something else.
    #[schemars(title = "Otherwise")]
    pub barred: BarredAct,
}
}

/// How something ridden travels, and so where it may go.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, EnumDiscriminants)]
#[schemars(transform = laid_as_value)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[strum_discriminants(
    name(MountKind),
    derive(JsonSchema, Serialize, Deserialize, Hash, IntoStaticStr, VariantArray),
    serde(rename_all = "snake_case"),
    strum(serialize_all = "snake_case")
)]
pub enum Travels {
    /// Over the ground a walker walks.
    Riding,
    /// Through the air, over everything.
    Flying(Hover),
    /// On liquid.
    Floating {
        /// The least depth it floats in.
        draught: Meters,
    },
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
    /// Using skills and attacking.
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

impl Ridden {
    /// The rules it follows, stated at `at`, that its schema can't state.
    pub(crate) fn check(&self, at: &str, cx: &mut RowCheck) {
        cx.text(format!("{at}/name"), &self.name, 1, 40);
        cx.at_least(format!("{at}/reach"), self.reach.0, 0.0, "m");
        match self.travels {
            Travels::Riding => {}
            Travels::Flying(hover) => hover.check(&format!("{at}/travels/flying"), cx),
            Travels::Floating { draught } => {
                cx.at_least(
                    format!("{at}/travels/floating/draught"),
                    draught.0,
                    0.0,
                    "m",
                );
            }
        }
    }

    /// The hands of a body with `hands` that carry what its rider holds, by their place: every one
    /// where it names none.
    pub fn carries_in(&self, hands: &[Hand]) -> Vec<usize> {
        match &self.gear {
            None => (0..hands.len()).collect(),
            Some(named) => named
                .iter()
                .filter_map(|name| hands.iter().position(|hand| hand.name == *name))
                .collect(),
        }
    }
}

/// What riding `mount` is like.
pub fn ridden(content: &Content, mount: BodyId) -> &Ridden {
    let ridden = mount.get(content).ridden.as_ref();
    ridden.unwrap_or_else(|| panic!("{} can't be ridden", mount.path(content)))
}

/// Every body that can be ridden.
pub fn mounts(content: &Content) -> impl Iterator<Item = (BodyId, &Ridden)> {
    let bodies = content.table::<BodyDef>().iter();
    bodies.filter_map(|(id, body)| Some((id, body.ridden.as_ref()?)))
}

/// On every rider: the body of the mount they ride. Both the server and every client pick a rider's mesh and
/// pace from it.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Riding {
    pub mount: BodyId,
}

/// Whether `entity` sits on a mount.
pub fn rides(world: &World, entity: Entity) -> bool {
    world.get::<Riding>(entity).is_some()
}

/// How the mount `entity` rides travels: nothing for whoever is on foot.
pub fn travels(content: &Content, world: &World, entity: Entity) -> Option<Travels> {
    world
        .get::<Riding>(entity)
        .map(|riding| ridden(content, riding.mount).travels)
}

/// Whether what `entity` rides carries them over liquid and steep ground alike: a mount that
/// flies or floats wades through nothing.
pub fn lifted(content: &Content, world: &World, entity: Entity) -> bool {
    matches!(
        travels(content, world, entity),
        Some(Travels::Flying(_) | Travels::Floating { .. })
    )
}

/// How far from their mount `rider` may step off it.
pub fn reach_of(world: &World, rider: Entity) -> Option<Meters> {
    let riding = world.get::<Riding>(rider)?;
    Some(ridden(world.resource::<Content>(), riding.mount).reach)
}

/// Whether what `rider` rides is on its way somewhere.
pub fn under_way(world: &World, rider: Entity) -> bool {
    rides(world, rider) && movement::moving(world, rider)
}

/// Every depth of liquid some mount of the game floats at, the shallowest first.
pub fn draughts(content: &Content) -> Vec<Meters> {
    let mut draughts: Vec<Meters> = mounts(content)
        .filter_map(|(_, mount)| match mount.travels {
            Travels::Floating { draught } => Some(draught),
            Travels::Riding | Travels::Flying(_) => None,
        })
        .collect();
    draughts.sort_by(|a, b| a.0.total_cmp(&b.0));
    draughts.dedup();
    draughts
}

/// Where a mount that travels as `travels` goes in `area`, read as `on`: none in an area that bars
/// its kind.
pub fn walk_in<'a>(
    content: &Content,
    (area, on): (AreaId, AreaReads<'a>),
    travels: Travels,
) -> Option<AreaWalk<'a>> {
    walk_on(content, (area, on), travels, Storey::GROUND)
}

/// Where a mount that travels as `travels` goes on `storey` of `area`: one that goes over the
/// ground over that storey's floors, and one the air or the liquid carries on the ground's
/// storey alone.
fn walk_on<'a>(
    content: &Content,
    (area, on): (AreaId, AreaReads<'a>),
    travels: Travels,
    storey: Storey,
) -> Option<AreaWalk<'a>> {
    if !welcome_in(content, area, travels) {
        return None;
    }
    match travels {
        Travels::Riding => Some(on.walk_on(storey, false)),
        Travels::Flying(_) if storey.is_ground() => Some(on.walk_for(false, true)),
        Travels::Floating { draught } if storey.is_ground() => Some(on.afloat(draught)),
        Travels::Flying(_) | Travels::Floating { .. } => None,
    }
}

/// The skills that call `mount`: those whose script's `mount` effect names it.
pub fn callers(content: &Content, mount: BodyId) -> Vec<SkillId> {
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
pub fn called_by(world: &World, skill: SkillId) -> Option<BodyId> {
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
pub fn rides_on(world: &World, rider: Entity, mount: BodyId) -> bool {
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

/// Why `user` may not call `mount` at `aim`, in the game's words.
pub fn uncallable(world: &World, user: Entity, mount: BodyId, aim: SkillAim) -> Option<LineText> {
    if let Some(refusal) = unwelcome(world, user, mount) {
        return Some(refusal);
    }
    let content = world.resource::<Content>();
    let words = &messages::of(world.resource::<Content>()).mount;
    let def = ridden(content, mount);
    let tag = world.get::<AreaTag>(user)?;
    match def.travels {
        Travels::Riding | Travels::Flying(_) => None,
        Travels::Floating { draught } => {
            let floats = match aim {
                SkillAim::Point(spot) => AreaReads::in_world(world, area::load(content, tag.area))
                    .afloat(draught)
                    .walkable(spot.pos),
                SkillAim::Actor(_) | SkillAim::None => false,
            };
            (!floats).then(|| words.no_liquid_in_reach().into())
        }
    }
}

/// Why `user` may call no `mount` where they are, wherever they would call it to, in the
/// game's words: they already ride, or their area or the building they stand in bars mounts of
/// its kind.
fn unwelcome(world: &World, user: Entity, mount: BodyId) -> Option<LineText> {
    let content = world.resource::<Content>();
    let words = &messages::of(world.resource::<Content>()).mount;
    if world.get::<Riding>(user).is_some() {
        return Some(words.step_off_first().into());
    }
    let travels = ridden(content, mount).travels;
    let welcome = standing(world, user).is_some_and(|place| welcome_at(content, place, travels));
    (!welcome).then(|| words.barred_here().into())
}

/// Seats `user` on a `mount` of their own: where they stand, or for a mount that floats on the
/// liquid at the spot `aim` picks.
pub fn call(world: &mut World, user: Entity, mount: BodyId, aim: SkillAim) -> Result<(), LineText> {
    if let Some(refusal) = uncallable(world, user, mount, aim) {
        return Err(refusal);
    }
    let riding = Riding { mount };
    let travels = ridden(world.resource::<Content>(), mount).travels;
    match (travels, aim) {
        (Travels::Floating { .. }, SkillAim::Point(spot)) => {
            movement::hop(world, user, StoreyPos::ground(spot.pos))
        }
        _ => movement::halt(world, user),
    }
    seat(world, user, riding);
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
    let ground = AreaReads::in_world(world, area).walk_on(storey, false);
    let toward = at.unwrap_or(from);
    if at.is_some_and(|at| !ground.walkable(at)) || ground.nearest(toward).is_none() {
        return Err(refusal());
    }
    let toward = StoreyPos::new(toward, storey);
    let spot = movement::place_beside(world, tag.area, &ground, toward);
    // What flies or floats comes down through no roof and no floor.
    let covered = lifted(content, world, rider) && area.covered(spot);
    if covered || from.distance(spot) > ridden(content, riding.mount).reach {
        return Err(refusal());
    }
    Ok(spot)
}

/// Whether a rider of a mount that travels as `travels` stays on it arriving at `place`: the
/// area and the building the spot lies in must allow its kind, and the spot must be one it
/// travels over. Every warp asks this.
pub fn carried_to(world: &World, place: Place, travels: Travels) -> bool {
    let content = world.resource::<Content>();
    welcome_at(content, place, travels) && rides_at(world, place, travels)
}

/// What a rider takes through a warp into another world, to ride on once they arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossingRide {
    pub mount: BodyId,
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
    let travels = ridden(&content, ride.mount).travels;
    if carried_to(world, place, travels) {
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
    if !welcome_in(&content, to.area, ridden(&content, riding.mount).travels) {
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
    if !carried_to(world, place, ridden(&content, riding.mount).travels) {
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
        (Some(at), Some(tag)) => {
            let area = area::load(content, tag.area);
            AreaReads::in_world(world, area).walk().walkable(at)
        }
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
    barred: Vec<(Entity, BodyId, Place)>,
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
            let travels = ridden(content, riding.mount).travels;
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

/// What every mount must hold against the rest of the game: the rider's things carried on hands of
/// its own, each once, ridden with something some body plays, and called by a skill aimed as it
/// travels.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, body) in loading.rows::<BodyDef>(&content) {
        let Some(ridden) = &body.ridden else {
            continue;
        };
        let mut check = RowCheck::default();
        let mut carrying = std::collections::BTreeSet::new();
        for (index, hand) in ridden.gear.iter().flatten().enumerate() {
            let at = format!("/ridden/gear/{index}");
            if !carrying.insert(hand) {
                check.error(at, "hand twice", format!("{hand} twice"), "each hand once");
            } else if !body.hands.iter().any(|held| held.name == *hand) {
                let hands = body.hands.iter().map(|hand| &hand.name);
                let mut problem = rigging::unknown("hand", hand, hands);
                problem.found = format!("{} has no hand called {hand}", id.name(&content));
                check.problem(at, problem);
            }
        }
        if let Some(problem) = Declared::problem(&content, &ridden.rides) {
            check.problem("/ridden/rides", problem);
        }
        loading.row_errors(id, check);
    }
    let scripts = content.built::<Scripts>();
    for (id, _) in loading.rows::<SkillDef>(&content) {
        let target = id.targeting(&content);
        let may_do = scripts.may_do(OwnerRow::of_row(id));
        let mounts: Vec<BodyId> = may_do.reaching::<Mounts>().map(|mounts| mounts.0).collect();
        for mount in mounts {
            let floats = matches!(ridden(&content, mount).travels, Travels::Floating { .. });
            let (aimed, wanted) = if floats {
                (target == Targeting::Spot, "spot")
            } else {
                (target == Targeting::User, "user")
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
fn rides_at(world: &World, place: Place, travels: Travels) -> bool {
    let content = world.resource::<Content>();
    let on = AreaReads::in_world(world, area::load(content, place.area));
    walk_on(content, (place.area, on), travels, place.storey)
        .is_some_and(|walk| walk.walkable(place.at))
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
        .is_some_and(|building| {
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
/// on foot, as the skill that called the mount, ends there.
fn seat(world: &mut World, rider: Entity, riding: Riding) {
    playing::cut_short(world, rider);
    let content = world.resource::<Content>().clone();
    let hitbox = Hitbox(ActorModel::get(&content, riding.mount).hitbox());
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
fn tell_on_foot(world: &mut World, rider: Entity, mount: BodyId, place: Place) {
    let content = world.resource::<Content>().clone();
    let def = ridden(&content, mount);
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
pub struct Mounts(pub BodyId);

impl ReachDef for Mounts {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .runner(
            MOUNT_RUNNER,
            RunnerSpec::at(ridden_site, |content, body| {
                let ridden = body.id::<BodyDef>().get(content).ridden.as_ref()?;
                Some(ridden.name.to_string())
            })
            .starting_with_world()
            .standing(Stands::AsSubject)
            .lasting_from::<Activated>(),
        )
        .binder(bind);
    effect::scripting(vocabulary);
}

fn ridden_site(content: &Content, row: OwnerRow) -> ScriptSite {
    ScriptSite::at(fields_file(row.id::<BodyDef>().path(content)), RIDDEN)
}

/// Where a body's file says what makes it ridden.
const RIDDEN: &str = "/ridden";

fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind, _: &OffFrame) {
    for (id, def) in loading.rows_to_build::<BodyDef>(content) {
        let Some(ridden) = &def.ridden else {
            continue;
        };
        let behaving = Behaving {
            site: ridden_site(content, OwnerRow::of_row(id)),
            ..Behaving::of_row(content, id, Facts::default())
        };
        if !bind.behave(&behaving, &ridden.behaviour()) {
            loading.fail(id);
        }
    }
}

/// The mount the player's character rides, as the plate shows it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownMount {
    pub mount: BodyId,
    pub kind: MountKind,
    /// Why they cannot step off where they are, in the game's words.
    pub step_off_shut: Option<String>,
}

pub fn shown(world: &mut World) -> Option<ShownMount> {
    let me = session::me(world)?;
    let riding = riding(world)?;
    let def = ridden(world.resource::<Content>(), riding.mount);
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
