//! A building standing in an area: storeys of rooms on a half-metre lattice of its own, turned
//! any way. Its walls follow from its rooms' outlines and its roof from its top storey's, each
//! of the kinds its style names, so a house is a few numbers and the engine builds the rest.

use std::sync::Arc;

use bevy::math::{DVec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::canopy::Roof;
use super::climb::{self, Climb, LaidClimb};
use super::laid::LaidShape;
use super::outline::{self, Shell};
use super::{
    ClimbDef, ClimbId, ClimbLook, FloorDef, FloorId, FloorLook, HIGHEST_ROOF, LOWEST_ROOF, RoofDef,
    RoofId, WallDef, WallId, WallStops, roof, storey,
};
use crate::core::audio::playback::SfxId;
use crate::core::carve::CarveAxis;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentScope, Loading, NamedContent, RowCheck, SchemaMark,
    serial, with_content,
};
use crate::core::ground::{ClimbEnd, ClimbLine, Deck, UpperFloor};
use crate::core::ground::{Groundwork, Heightfield, LaysGroundwork};
use crate::core::math::{Offset, Pos, Rect, Rgb, Size};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::area::automatic::{AutomaticPiece, Skip};
use crate::systems::area::lighting::Grade;
use crate::systems::area::prop::{OpeningPasses, PropId, PropPlacement, Scatter, Strewn};
use crate::systems::area::prop_material::PropMaterialId;
use crate::systems::area::sixteenth;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::terrain::TerrainId;
use crate::systems::build::mesh::BuiltModel;
use crate::systems::mount::MountKind;

pub type BuildingStyleId = ContentId<BuildingStyleDef>;

/// How many storeys a building stands at the most.
pub const MAX_STOREYS: usize = 8;
/// How many flights lead up from a storey at the most.
pub const MAX_FLIGHTS: usize = 8;
/// How many rooms a storey holds at the most.
pub const MAX_ROOMS: usize = 32;
/// How many corners a room's outline has at the most.
pub const MAX_ROOM_CORNERS: usize = 64;
/// How many openings a storey holds at the most.
pub const MAX_OPENINGS: usize = 64;
/// How many partitions a storey holds at the most.
pub const MAX_PARTITIONS: usize = 64;
/// How far from where a building stands a corner of it may lie, in steps of its lattice.
pub const LATTICE_REACH: i32 = 512;
/// How many strews a style dresses a building with at the most.
pub const MAX_DRESSING: usize = 8;
/// How far out from a building's walls its dressing strews at the most.
pub const DRESSING_REACH: Meters = Meters(16.0);

/// What a building is made of: the wall of each storey, the walls between its rooms, its floors
/// and its roof, its door, the flight between its storeys and the windows set along its outer
/// walls, and what its inside is.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStyleDef {
    /// What the style is called.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: String,
    /// The outer wall of each storey from the ground up; the last holds for every storey above.
    pub walls: Vec<WallId>,
    /// The wall between two rooms, and what the inside of the outer walls is faced as.
    pub inner: WallId,
    /// The floor of each storey.
    pub floor: FloorId,
    /// The roof over the top storey.
    pub roof: RoofId,
    /// The door a building of the style is laid with.
    pub door: PropId,
    /// The flight that leads from each storey to the one above, where a flight names no climb
    /// of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("flights name their own"))]
    pub flight: Option<ClimbId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<SpacedOpenings>,
    #[schemars(extend("default" = Indoors::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub indoors: Indoors,
    /// The kinds of mount its rooms let nobody ride in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("none"))]
    pub bars_mounts: Vec<MountKind>,
    /// What a building of the style is strewn round with: ivy up its shaded walls, a barrel by
    /// its door.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dressing: Vec<BuildingDressing>,
}

/// What the inside of a building is to whoever stands in it: the light in the shade and the grade
/// their view takes on in place of the area's, the sun and the sky staying the area's, which its
/// roof and walls keep out; and how loud they hear what sounds outside its
/// rooms, 0 not at all to 1 as under the open sky.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Indoors {
    /// The light in the shade, and how the view is finished, in place of the area's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<IndoorsLight>,
    /// How loudly sounds from outside are heard inside, 0 not at all.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub heard: f32,
}

impl Default for Indoors {
    fn default() -> Indoors {
        Indoors {
            light: None,
            heard: 1.0,
        }
    }
}

/// The light inside a building.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct IndoorsLight {
    /// The colour of the light in the shade.
    pub ambient: Rgb,
    /// How the picture is finished.
    #[schemars(extend("default" = Grade::PLAIN))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub grade: Grade,
}

/// Openings set along a building's outer walls: one of `prop` in every `every` of a wall, its
/// foot `up` from the floor, on every storey from the `from`th up.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct SpacedOpenings {
    /// The window set into the walls.
    pub prop: PropId,
    /// How much wall there is to each window.
    pub every: Meters,
    /// How high above the floor each window's foot sits.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    /// How many storeys from the ground up go without these windows.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub from: u16,
}

/// What a building of a style is strewn round with: over the ground `by` names, as far out from
/// its walls as `reach`. Where the building stands says how it lies, so the scatter's own seed is
/// unused.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingDressing {
    /// The props strewn round the building.
    pub scatter: Scatter,
    /// Which stretches of ground round the building are strewn.
    pub by: DressedBy,
    /// How far out from the walls the props reach.
    pub reach: Meters,
}

/// Which of a building's ground a dressing strews over, all of it before the outer walls of
/// its ground storey.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DressedBy {
    /// Along every one of its outer walls.
    Walls,
    /// Along its outer walls that face away from where the sun stands at noon, every one under
    /// a sky with no sun.
    ShadedWalls,
    /// A square as wide as the reach before each door in its outer walls.
    Door,
}

impl ContentFile for BuildingStyleDef {
    const TABLE: &'static str = "building_style";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.count("/walls", self.walls.len(), 1, MAX_STOREYS, "walls");
        cx.range(
            "/indoors/heard",
            self.indoors.heard,
            0.0,
            1.0,
            "of the outdoors",
        );
        if let Some(light) = &self.indoors.light {
            light.grade.check("/indoors/light/grade", cx);
        }
        if let Some(windows) = &self.windows {
            cx.range("/windows/every", windows.every.0, 0.5, 64.0, "m of wall");
            cx.range("/windows/up", windows.up.0, 0.0, 16.0, "m from the floor");
        }
        cx.count("/dressing", self.dressing.len(), 0, MAX_DRESSING, "strews");
        for (index, dressing) in self.dressing.iter().enumerate() {
            dressing
                .scatter
                .check(&format!("/dressing/{index}/scatter"), cx);
            cx.range(
                format!("/dressing/{index}/reach"),
                dressing.reach.0,
                0.25,
                DRESSING_REACH.0,
                "m out from the walls",
            );
        }
    }
}

impl NamedContent for BuildingStyleDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// Every style builds its walls of faced walls, sets as its door and its windows props a wall
/// can be cut for, and leads from storey to storey by steps.
pub fn check_styles(loading: &mut Loading) {
    let content = loading.content();
    for (id, style) in loading.rows::<BuildingStyleDef>(&content) {
        let mut check = RowCheck::default();
        let floor = style.floor.get(&content);
        let roof = style.roof.get(&content);
        let built_as = style
            .walls
            .iter()
            .enumerate()
            .map(|(index, wall)| (format!("/walls/{index}"), *wall))
            .chain([("/inner".to_owned(), style.inner)])
            .chain(floor.edge_wall().map(|edge| ("/floor".to_owned(), edge)))
            .chain(roof.gable.map(|gable| ("/roof".to_owned(), gable)));
        for (pointer, wall) in built_as {
            if wall.get(&content).look.faced().is_none() {
                check.error(
                    pointer,
                    "a building's wall made of pieces",
                    wall.path(&content),
                    "a wall whose look is faced, which the engine builds",
                );
            }
        }
        let openings = [("/door", Some(style.door))]
            .into_iter()
            .chain([("/windows/prop", style.windows.map(|windows| windows.prop))]);
        for (pointer, prop) in openings {
            if let Some(prop) = prop.filter(|prop| prop.get(&content).opening.is_none()) {
                check.error(
                    pointer,
                    "an opening no wall is cut for",
                    prop.path(&content),
                    "a prop that is an opening",
                );
            }
        }
        if let Some(flight) = style.flight
            && !matches!(flight.get(&content).look, ClimbLook::Steps { .. })
        {
            check.error(
                "/flight",
                "a flight that is not steps",
                flight.path(&content),
                "a climb whose look is steps",
            );
        }
        loading.row_errors(id, check);
    }
}

/// A building standing in an area.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Building {
    pub style: BuildingStyleId,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    /// How high its ground floor lies; the ground under its middle without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Meters>,
    pub storeys: Vec<BuildingStorey>,
    /// The roof it wears in place of its style's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roof: Option<RoofId>,
    /// How high its roof rises, in place of its roof's own height: lower lays it flatter over
    /// the same walls, and higher steeper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roof_height: Option<Meters>,
    /// How many quarter turns its roof is turned from running its ridge along its long side.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub roof_turns: u8,
    /// The places it leaves out a piece it works out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skips: Vec<Skip>,
}

/// A storey of a building: its rooms, the walls inside them that part nothing, the doors and
/// windows set in the rooms' walls, and the flights that lead up from it to the storey above.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStorey {
    pub rooms: Vec<BuildingRoom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partitions: Vec<BuildingPartition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<BuildingOpening>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flights: Vec<BuildingFlight>,
}

/// A wall inside a room that parts nothing, a half wall or a counter: from one point of the
/// building's lattice to another, as high as its kind and no higher than its storey.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingPartition {
    /// The wall it is built as, in place of its style's inner wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<WallId>,
    pub from: Lattice,
    pub to: Lattice,
}

/// A flight of steps up from a storey to the one above: from the middle of its `foot`, rising
/// the way it `rises` for as far as the storey's height takes steps of its climb. The floor
/// above stands open over it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingFlight {
    /// The climb it is, in place of its style's flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub climb: Option<ClimbId>,
    pub foot: Lattice,
    pub rises: FlightHeading,
}

/// The way a flight rises along its building's lattice, before the building is turned.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightHeading {
    East,
    South,
    West,
    North,
}

impl FlightHeading {
    fn way(self) -> DVec2 {
        match self {
            FlightHeading::East => DVec2::X,
            FlightHeading::South => DVec2::Y,
            FlightHeading::West => -DVec2::X,
            FlightHeading::North => -DVec2::Y,
        }
    }
}

/// A room: its outline, corner by corner, and what differs from the style.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingRoom {
    pub outline: Vec<Lattice>,
    /// The floor it has in place of its style's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<FloorId>,
    /// The sides that stand open, each by the corner it runs from: a porch, a stall, a boathouse
    /// mouth.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<u16>,
}

/// A point of a building's own lattice: so many half metres east and south of where the
/// building stands, before it is turned.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Lattice(pub i32, pub i32);

impl Lattice {
    /// How far a step of the lattice is.
    pub const STEP: Meters = Meters(0.5);

    /// The point in the building's own metres.
    pub fn meters(self) -> DVec2 {
        DVec2::new(f64::from(self.0), f64::from(self.1)) * Lattice::STEP.0
    }
}

/// A length along a building's lattice, in its half-metre steps.
#[derive(
    JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct LatticeSteps(pub i32);

impl LatticeSteps {
    pub fn meters(self) -> f64 {
        f64::from(self.0) * Lattice::STEP.0
    }
}

/// A door or a window set in a wall of a storey: in the side of `room` that runs from its
/// `side`th corner, its middle `along` that side from the corner and its foot `up` from the
/// floor.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingOpening {
    pub prop: PropId,
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub room: u16,
    pub side: u16,
    pub along: LatticeSteps,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    /// What passes through it, in place of what its prop says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passes: Option<OpeningPasses>,
}

impl Building {
    /// A building of `style` at `at`: one room `size` steps of the lattice across, on each of
    /// `storeys` storeys.
    pub fn boxed(
        style: BuildingStyleId,
        at: Pos<Meters>,
        size: Lattice,
        storeys: usize,
    ) -> Building {
        let room = BuildingRoom {
            outline: vec![
                Lattice(0, 0),
                Lattice(size.0, 0),
                Lattice(size.0, size.1),
                Lattice(0, size.1),
            ],
            floor: None,
            open: Vec::new(),
        };
        Building {
            style,
            at,
            yaw: Degrees(0.0),
            base: None,
            storeys: vec![
                BuildingStorey {
                    rooms: vec![room],
                    partitions: Vec::new(),
                    openings: Vec::new(),
                    flights: Vec::new(),
                };
                storeys
            ],
            roof: None,
            roof_height: None,
            roof_turns: 0,
            skips: Vec::new(),
        }
    }

    /// Every condition of the sky a door of it stands open under, with where in the building
    /// it is written.
    pub fn whens(&self) -> Vec<(String, &SkyCondition)> {
        self.storeys
            .iter()
            .enumerate()
            .flat_map(|(storey, held)| {
                held.openings
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, opening)| {
                        Some((
                            format!("/storeys/{storey}/openings/{index}/passes/when"),
                            opening.passes.as_ref()?.when()?,
                        ))
                    })
            })
            .collect()
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/storeys"),
            self.storeys.len(),
            1,
            MAX_STOREYS,
            "storeys",
        );
        cx.range(
            format!("{pointer}/roof_turns"),
            self.roof_turns,
            0,
            3,
            "quarter turns",
        );
        if let Some(height) = self.roof_height {
            cx.range(
                format!("{pointer}/roof_height"),
                height.0,
                LOWEST_ROOF.0,
                HIGHEST_ROOF.0,
                "m over the walls",
            );
        }
        for (index, storey) in self.storeys.iter().enumerate() {
            let at = format!("{pointer}/storeys/{index}");
            cx.count(
                format!("{at}/rooms"),
                storey.rooms.len(),
                1,
                MAX_ROOMS,
                "rooms",
            );
            cx.count(
                format!("{at}/openings"),
                storey.openings.len(),
                0,
                MAX_OPENINGS,
                "openings",
            );
            cx.count(
                format!("{at}/flights"),
                storey.flights.len(),
                0,
                MAX_FLIGHTS,
                "flights",
            );
            if index + 1 == self.storeys.len() && !storey.flights.is_empty() {
                cx.error(
                    format!("{at}/flights"),
                    "a flight up from the top storey",
                    storey.flights.len(),
                    "flights on the storeys that have one above them",
                );
            }
            for (flight, laid) in storey.flights.iter().enumerate() {
                for (axis, step) in [("0", laid.foot.0), ("1", laid.foot.1)] {
                    cx.range(
                        format!("{at}/flights/{flight}/foot/{axis}"),
                        step,
                        -LATTICE_REACH,
                        LATTICE_REACH,
                        "steps from where the building stands",
                    );
                }
            }
            for (room, held) in storey.rooms.iter().enumerate() {
                held.check(&format!("{at}/rooms/{room}"), cx);
            }
            cx.count(
                format!("{at}/partitions"),
                storey.partitions.len(),
                0,
                MAX_PARTITIONS,
                "partitions",
            );
            for (index, partition) in storey.partitions.iter().enumerate() {
                let at = format!("{at}/partitions/{index}");
                for (end, point) in [("from", partition.from), ("to", partition.to)] {
                    for (axis, step) in [("0", point.0), ("1", point.1)] {
                        cx.range(
                            format!("{at}/{end}/{axis}"),
                            step,
                            -LATTICE_REACH,
                            LATTICE_REACH,
                            "steps from where the building stands",
                        );
                    }
                }
                if partition.from == partition.to {
                    cx.error(
                        format!("{at}/to"),
                        "a partition of no length",
                        format!("{:?}", partition.to),
                        "a point other than where it starts",
                    );
                }
            }
            for (opening, set) in storey.openings.iter().enumerate() {
                let at = format!("{at}/openings/{opening}");
                let Some(room) = storey.rooms.get(usize::from(set.room)) else {
                    cx.error(
                        format!("{at}/room"),
                        "no such room",
                        set.room,
                        format!("one of the storey's {} rooms", storey.rooms.len()),
                    );
                    continue;
                };
                let Some((from, to)) = room.side(set.side) else {
                    cx.error(
                        format!("{at}/side"),
                        "no such side",
                        set.side,
                        format!("one of the room's {} sides", room.outline.len()),
                    );
                    continue;
                };
                let length = ((to - from).length() / Lattice::STEP.0).round() as i32;
                cx.range(
                    format!("{at}/along"),
                    set.along.0,
                    0,
                    length,
                    "steps along the side",
                );
                cx.range(format!("{at}/up"), set.up.0, 0.0, 16.0, "m from the floor");
            }
        }
    }

    /// What is wrong with the building by the files it names and the `climbs` standing in its
    /// area: an opening no wall is cut for, one that doesn't fit the wall it is set in, a
    /// height for a roof that has none, or a room no way leads to.
    pub fn check_made(
        &self,
        content: &Content,
        climbs: &[&Climb],
        pointer: &str,
        cx: &mut RowCheck,
    ) {
        let plan = BuildingPlan::of(content, self);
        if let Some(height) = self.roof_height
            && plan.roof().shape.height().is_none()
        {
            cx.error(
                format!("{pointer}/roof_height"),
                "a height for a roof that lies flat",
                height.0,
                "a roof that rises, or no height",
            );
        }
        for (storey, room) in plan.shut_rooms(climbs) {
            cx.flaw(
                format!("{pointer}/storeys/{storey}/rooms/{room}"),
                "a room no door leads to",
                "walls all round it, no door in them, and no flight to it",
                "a door, a side that stands open, or a flight, while any door of its \
                 building stands open",
            );
        }
        for (storey, held) in self.storeys.iter().enumerate().skip(1) {
            for (room, held) in held.rooms.iter().enumerate() {
                if let FloorLook::Ground { .. } = plan.floor(held).look {
                    cx.error(
                        format!("{pointer}/storeys/{storey}/rooms/{room}"),
                        "a floor of ground above the ground",
                        held.floor.unwrap_or(plan.style.floor).path(content),
                        "a floor whose look is a slab",
                    );
                }
            }
        }
        for (storey, held) in self.storeys.iter().enumerate() {
            for (index, partition) in held.partitions.iter().enumerate() {
                let at = format!("{pointer}/storeys/{storey}/partitions/{index}");
                let wall = partition.wall.unwrap_or(plan.style.inner);
                if wall.get(content).look.faced().is_none() {
                    cx.error(
                        format!("{at}/wall"),
                        "a building's wall made of pieces",
                        wall.path(content),
                        "a wall whose look is faced, which the engine builds",
                    );
                }
                let middle = (partition.from.meters() + partition.to.meters()) / 2.0;
                let rooms = held.rooms.iter().map(BuildingRoom::corners);
                if !rooms.into_iter().any(|room| outline::holds(&room, middle)) {
                    cx.error(
                        at,
                        "a partition in no room",
                        format!("{:?} to {:?}", partition.from, partition.to),
                        "a wall inside a room of its storey",
                    );
                }
            }
        }
        let lead = climb::lead(content).0;
        for (storey, held) in self.storeys.iter().enumerate() {
            let planned = plan.flights(storey);
            for (index, flight) in held.flights.iter().enumerate() {
                let at = format!("{pointer}/storeys/{storey}/flights/{index}");
                let Some(climb) = flight.climb.or(plan.style.flight) else {
                    cx.error(
                        at,
                        "a flight of no climb",
                        self.style.path(content),
                        "a climb for the flight, or a flight for its style",
                    );
                    continue;
                };
                if !matches!(climb.get(content).look, ClimbLook::Steps { .. }) {
                    cx.error(
                        format!("{at}/climb"),
                        "a flight that is not steps",
                        climb.path(content),
                        "a climb whose look is steps",
                    );
                    continue;
                }
                let Some(laid) = planned.iter().find(|laid| laid.index == index) else {
                    continue;
                };
                let rooms = |storey: usize| -> &[BuildingRoom] {
                    self.storeys
                        .get(storey)
                        .map_or(&[], |storey| storey.rooms.as_slice())
                };
                let stands = |storey: usize, room: &BuildingRoom, at: DVec2| {
                    room.stood_clear(at, climb::clear_of_wall(content, plan.wall(storey).thick).0)
                };
                let foot = laid.foot - laid.way * lead;
                // A corner of the flight on a wall's line lies in its room all the same.
                let within = |room: &BuildingRoom| {
                    stands(storey, room, foot)
                        && laid.footprint().iter().all(|corner| {
                            let corner = *corner + (laid.middle() - *corner) * PROBE;
                            outline::holds(&room.corners(), corner)
                        })
                };
                let top = laid.foot + laid.way * (laid.run + lead);
                let fits = rooms(storey).iter().any(within)
                    && rooms(storey + 1)
                        .iter()
                        .any(|room| stands(storey + 1, room, top));
                if !fits {
                    cx.error(
                        at,
                        "a flight with no room for it",
                        format!(
                            "{:.2} m long and {:.2} m wide, with {lead:.2} m to stand at each end",
                            laid.run, laid.width
                        ),
                        "a flight inside the rooms of its storey that comes up inside a room \
                         above, with room at its foot and its top to stand clear of the walls",
                    );
                }
            }
            for (index, set) in held.openings.iter().enumerate() {
                let at = format!("{pointer}/storeys/{storey}/openings/{index}");
                let Some(carving) = &set.prop.get(content).opening else {
                    cx.error(
                        format!("{at}/prop"),
                        "an opening no wall is cut for",
                        set.prop.path(content),
                        "a prop that is an opening",
                    );
                    continue;
                };
                let Some((from, to)) = held
                    .rooms
                    .get(usize::from(set.room))
                    .and_then(|room| room.side(set.side))
                else {
                    continue;
                };
                let (low, high) = carving.outline.iter().fold(
                    (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
                    |(low, high), corner| (low.min(*corner), high.max(*corner)),
                );
                let length = (to - from).length();
                let along = set.along.meters();
                let wall = plan.wall(storey);
                let fits = along + low.x >= 0.0
                    && along + high.x <= length
                    && set.up.0 + low.y >= -FITS_WITHIN
                    && set.up.0 + high.y <= wall.height.0;
                if !fits {
                    cx.error(
                        at,
                        "an opening wider or taller than its wall",
                        format!(
                            "{:.2} m wide and {:.2} m tall, {along:.2} m along and {:.2} m up",
                            high.x - low.x,
                            high.y - low.y,
                            set.up.0
                        ),
                        format!(
                            "an opening within a side {length:.2} m long and a wall {:.2} m high",
                            wall.height.0
                        ),
                    );
                }
            }
        }
    }

    /// The patches its style's dressing strews, each with the place of its dressing among the
    /// style's: over the ground each names, `noon` the way the sun stands at noon under a sky
    /// that has one. Each is seeded from where the building stands, so it is strewn alike
    /// wherever it is read, and leaves out a prop where a skip of the building's says, the skip
    /// going to the patch whose prop it lies nearest.
    pub fn dressing(&self, content: &Content, noon: Option<Degrees>) -> Vec<(usize, Strewn)> {
        let plan = BuildingPlan::of(content, self);
        if plan.style.dressing.is_empty() || self.storeys.is_empty() {
            return Vec::new();
        }
        let shells = plan.shells(0);
        let face = plan.wall(0).thick.0 / 2.0;
        let sun = noon.map(|noon| {
            let (sin, cos) = f64::from(noon.radians().0).sin_cos();
            Offset::new(sin, -cos)
        });
        let walls: Vec<(DVec2, DVec2, DVec2)> = shells
            .iter()
            .flat_map(Shell::rings)
            .flat_map(|ring| outline::edges(ring))
            .filter_map(|(from, to)| {
                let way = (to - from).try_normalize()?;
                Some((from, to, outline::outward(way)))
            })
            .collect();
        let outside = |at: DVec2| !shells.iter().any(|shell| shell.holds(at));
        let doors: Vec<(DVec2, DVec2)> = plan
            .openings(0)
            .into_iter()
            .filter(|opening| {
                opening.passes != OpeningPasses::Sight
                    && outside(opening.on + opening.outward * PROBE)
            })
            .map(|opening| (opening.on, opening.outward))
            .collect();
        let mut strewn: Vec<(usize, Strewn)> = Vec::new();
        for (index, dressing) in plan.style.dressing.iter().enumerate() {
            let reach = dressing.reach.0;
            let strips: Vec<[DVec2; 4]> = match dressing.by {
                DressedBy::Walls | DressedBy::ShadedWalls => walls
                    .iter()
                    .filter(|(_, _, outward)| {
                        dressing.by == DressedBy::Walls
                            || sun.is_none_or(|sun| {
                                self.yaw.rotate(Offset::new(outward.x, outward.y)).dot(sun) <= 0.0
                            })
                    })
                    .map(|&(from, to, outward)| {
                        let (near, far) = (outward * face, outward * (face + reach));
                        [from + near, to + near, to + far, from + far]
                    })
                    .collect(),
                DressedBy::Door => doors
                    .iter()
                    .map(|&(on, outward)| {
                        let half = DVec2::new(-outward.y, outward.x) * (reach / 2.0);
                        let (near, far) = (on + outward * face, on + outward * (face + reach));
                        [near - half, near + half, far + half, far - half]
                    })
                    .collect(),
            };
            for (nth, strip) in strips.iter().enumerate() {
                let patch = Strewn {
                    scatter: Scatter {
                        seed: self.dressing_seed(index, nth),
                        ..dressing.scatter.clone()
                    },
                    outline: strip.iter().map(|&corner| self.place(corner)).collect(),
                    left_out: Vec::new(),
                };
                strewn.push((index, patch));
            }
        }
        for skip in self
            .skips
            .iter()
            .filter(|skip| skip.piece == AutomaticPiece::Prop)
        {
            let nearest = strewn
                .iter_mut()
                .filter_map(|(_, patch)| Some((patch.nearest(skip.at)?, patch)))
                .min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0));
            if let Some((_, patch)) = nearest {
                patch.left_out.push(skip.at);
            }
        }
        strewn
    }

    /// What the `nth` patch of its `index`th dressing is seeded with: drawn from where the
    /// building stands, so two buildings of a style are never strewn alike.
    fn dressing_seed(&self, index: usize, nth: usize) -> u64 {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.at.x.to_le_bytes());
        hasher.update(&self.at.y.to_le_bytes());
        hasher.update(&(index as u64).to_le_bytes());
        hasher.update(&(nth as u64).to_le_bytes());
        let bytes: [u8; 8] = hasher.finalize().as_bytes()[..8]
            .try_into()
            .expect("eight bytes of a hash");
        u64::from_le_bytes(bytes)
    }

    /// Where a point of the building's own metres lies in its area.
    pub fn place(&self, local: DVec2) -> Pos<Meters> {
        self.at + self.yaw.rotate(Offset::new(local.x, local.y))
    }

    /// Where a point of the area lies in the building's own metres.
    pub fn local(&self, at: Pos<Meters>) -> DVec2 {
        let from = Degrees(-self.yaw.0).rotate(at - self.at);
        DVec2::new(from.x, from.y)
    }

    /// The box round the rooms of all its storeys, where it stands in its area.
    pub fn bounds(&self) -> Rect<Meters> {
        let corners: Vec<Pos<Meters>> = self
            .storeys
            .iter()
            .flat_map(|storey| &storey.rooms)
            .flat_map(|room| room.corners())
            .map(|corner| self.place(corner))
            .collect();
        if corners.is_empty() {
            return Rect::new(self.at, Size::zero());
        }
        Rect::from_points(corners)
    }

    /// The middle of the box round its ground storey.
    pub fn middle(&self) -> Pos<Meters> {
        let corners = self
            .storeys
            .first()
            .into_iter()
            .flat_map(|storey| &storey.rooms)
            .flat_map(|room| room.corners());
        let (low, high) = corners.fold(
            (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
            |(low, high), corner| (low.min(corner), high.max(corner)),
        );
        if low.x > high.x {
            return self.at;
        }
        self.place((low + high) / 2.0)
    }

    /// How high its ground floor lies on ground of `floored` heights: where it says, or else as
    /// high as that ground under its middle.
    pub fn foot(&self, floored: &Heightfield) -> Meters {
        self.base
            .unwrap_or_else(|| floored.height_at(self.middle()))
    }

    /// The terrain the floor of each room of its ground storey lays inside the room's outline.
    pub fn terrains(&self, content: &Content) -> Vec<(TerrainId, Vec<Pos<Meters>>)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| Some((plan.floor(room).look.ground()?, self.placed(room))))
            .collect()
    }

    /// What a body stands on in each room of its ground storey floored with a slab, the
    /// building's ground floor lying `foot` high, and what a step on it sounds like.
    pub fn decks(&self, content: &Content, foot: Meters) -> Vec<(Deck, SfxId)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| match plan.floor(room).look {
                FloorLook::Slab { footstep, .. } => {
                    Some((Deck::level(self.placed(room), foot), footstep))
                }
                FloorLook::Ground { .. } => None,
            })
            .collect()
    }

    /// The outline of what each stretch of the walls of its `storey`th storey stands on that
    /// stops whoever goes on foot, its partitions among them, none where a side stands open or
    /// an opening passes a body.
    pub fn blocks(&self, content: &Content, storey: usize) -> Vec<Vec<Pos<Meters>>> {
        let plan = BuildingPlan::of(content, self);
        if storey >= self.storeys.len() {
            return Vec::new();
        }
        let (outer, inner) = (plan.wall(storey).stops, plan.inner().stops);
        let partitions = plan
            .partitions(storey)
            .into_iter()
            .filter(|partition| partition.wall.stops.stops_feet())
            .map(|partition| partition.stands());
        storey::standing(&plan, storey, OpeningPasses::bodies)
            .into_iter()
            .filter(|(is_outer, _)| if *is_outer { outer } else { inner }.stops_feet())
            .map(|(_, corners)| corners)
            .chain(partitions)
            .map(|corners| self.placed_corners(&corners))
            .collect()
    }

    /// What a body stands on in each room of its storeys over the ground, the building's
    /// ground floor lying `foot` high, open over the flights that come up through it, and what
    /// a step on it sounds like. The building is the `index`th of its area.
    pub fn upper_floors(
        &self,
        content: &Content,
        foot: Meters,
        index: u32,
    ) -> Vec<(UpperFloor, Option<SfxId>)> {
        let plan = BuildingPlan::of(content, self);
        (1..self.storeys.len())
            .flat_map(|storey| {
                let wells: Vec<Vec<Pos<Meters>>> = plan
                    .flights(storey - 1)
                    .iter()
                    .map(|flight| self.placed_corners(&flight.footprint()))
                    .collect();
                let height = Meters(foot.0 + plan.level(storey));
                let plan = &plan;
                self.storeys[storey].rooms.iter().map(move |room| {
                    let footstep = match plan.floor(room).look {
                        FloorLook::Slab { footstep, .. } => Some(footstep),
                        FloorLook::Ground { .. } => None,
                    };
                    (
                        UpperFloor {
                            storey: Storey(storey as u8),
                            outline: self.placed(room),
                            height,
                            wells: wells.clone(),
                            under: Some(index),
                        },
                        footstep,
                    )
                })
            })
            .collect()
    }

    /// The flights of its storeys as bodies go up them, the building's ground floor lying
    /// `foot` high: each from where one stands at its foot to where one stands at its top.
    pub fn climbs(&self, content: &Content, foot: Meters) -> Vec<LaidClimb> {
        let plan = BuildingPlan::of(content, self);
        let lead = climb::lead(content);
        (0..self.storeys.len())
            .flat_map(|storey| {
                let (low, high) = (plan.level(storey), plan.level(storey + 1));
                plan.flights(storey)
                    .into_iter()
                    .map(move |flight| {
                        let end = |along: f64, storey: usize, height: f64| ClimbEnd {
                            at: self.place(flight.foot + flight.way * along),
                            storey: Storey(storey as u8),
                            height: Meters(foot.0 + height),
                        };
                        LaidClimb {
                            line: ClimbLine {
                                foot: end(-lead.0, storey, low),
                                top: end(flight.run + lead.0, storey + 1, high),
                                lead,
                                half_width: Meters(flight.width / 2.0),
                            },
                            climb: flight.climb,
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Each of its storeys as a line of reach meets it, the building's ground floor lying
    /// `foot` high.
    pub fn sight(&self, content: &Content, foot: Meters) -> Vec<StoreySight> {
        let plan = BuildingPlan::of(content, self);
        (0..self.storeys.len())
            .map(|storey| {
                let (outer, inner) = (plan.wall(storey).stops, plan.inner().stops);
                StoreySight {
                    low: Meters(foot.0 + plan.level(storey)),
                    high: Meters(foot.0 + plan.level(storey + 1)),
                    rooms: self.storeys[storey]
                        .rooms
                        .iter()
                        .map(|room| self.placed(room))
                        .collect(),
                    walls: storey::standing(&plan, storey, |passes| {
                        passes.lines() || passes.when().is_some()
                    })
                    .into_iter()
                    .filter(|(is_outer, _)| {
                        (if *is_outer { outer } else { inner }) == WallStops::Everything
                    })
                    .map(|(_, [near, far, far_side, near_side])| {
                        [(near + near_side) / 2.0, (far + far_side) / 2.0]
                    })
                    .chain(
                        plan.partitions(storey)
                            .into_iter()
                            .filter(|partition| {
                                partition.wall.stops == WallStops::Everything
                                    && partition.wall.height >= plan.wall(storey).height
                            })
                            .map(|partition| [partition.from, partition.to]),
                    )
                    .map(|[from, to]| [self.place(from), self.place(to)])
                    .collect(),
                    wells: plan
                        .flights(storey)
                        .iter()
                        .map(|flight| self.placed_corners(&flight.footprint()))
                        .collect(),
                    doors: plan
                        .openings(storey)
                        .iter()
                        .filter(|opening| opening.stops == WallStops::Everything)
                        .filter_map(|opening| {
                            let [from, to] = opening.across();
                            Some((
                                [self.place(from), self.place(to)],
                                opening.passes.when()?.clone(),
                            ))
                        })
                        .collect(),
                }
            })
            .collect()
    }

    /// Its doors that stand open only under a condition of the sky, the building's ground floor
    /// lying `foot` high: each as the way a body goes through it, from where one stands clear of
    /// its wall outside the room it is set in to where one stands clear of it inside.
    pub fn timed_doors(&self, content: &Content, foot: Meters) -> Vec<TimedDoor> {
        let plan = BuildingPlan::of(content, self);
        let lead = climb::lead(content);
        (0..self.storeys.len())
            .flat_map(|storey| {
                let height = Meters(foot.0 + plan.level(storey));
                plan.openings(storey)
                    .into_iter()
                    .filter(|opening| opening.stops.stops_feet())
                    .filter_map(move |opening| {
                        let when = opening.passes.when()?.clone();
                        let clear = opening.thick / 2.0 + lead.0;
                        let [from, to] = opening.across();
                        let end = |out: f64| ClimbEnd {
                            at: self.place(opening.stands + opening.outward * out),
                            storey: Storey(storey as u8),
                            height,
                        };
                        Some(TimedDoor {
                            line: ClimbLine {
                                foot: end(clear),
                                top: end(-clear),
                                lead: Meters(clear),
                                half_width: Meters(from.distance(to) / 2.0),
                            },
                            when,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn placed_corners(&self, corners: &[DVec2]) -> Vec<Pos<Meters>> {
        corners.iter().map(|corner| self.place(*corner)).collect()
    }

    fn ground_rooms(&self) -> impl Iterator<Item = &BuildingRoom> {
        self.storeys
            .first()
            .into_iter()
            .flat_map(|storey| &storey.rooms)
    }

    /// The outline of `room` where the building stands.
    fn placed(&self, room: &BuildingRoom) -> Vec<Pos<Meters>> {
        room.corners()
            .into_iter()
            .map(|corner| self.place(corner))
            .collect()
    }

    /// Every file the building is built from but the props set in its walls, by its path, and
    /// the materials among them.
    pub fn files<'a>(&self, content: &'a Content) -> (Vec<&'a str>, Vec<PropMaterialId>) {
        let style = self.style.get(content);
        let roof = self.roof.unwrap_or(style.roof);
        let floors: Vec<FloorId> = self
            .storeys
            .iter()
            .flat_map(|storey| &storey.rooms)
            .filter_map(|room| room.floor)
            .chain([style.floor])
            .collect();
        let walls: Vec<WallId> = style
            .walls
            .iter()
            .copied()
            .chain([style.inner])
            .chain(
                self.storeys
                    .iter()
                    .flat_map(|storey| &storey.partitions)
                    .filter_map(|partition| partition.wall),
            )
            .chain(
                floors
                    .iter()
                    .filter_map(|floor| floor.get(content).edge_wall()),
            )
            .chain(roof.get(content).gable)
            .collect();
        let files = [self.style.path(content), roof.path(content)]
            .into_iter()
            .chain(walls.iter().map(|wall| wall.path(content)))
            .chain(floors.iter().map(|floor| floor.path(content)))
            .collect();
        let materials = walls
            .iter()
            .flat_map(|wall| wall.get(content).look.materials())
            .chain(
                floors
                    .iter()
                    .filter_map(|floor| floor.get(content).look.material()),
            )
            .chain(roof.get(content).materials())
            .collect();
        (files, materials)
    }

    /// The building as it stands with its ground floor `foot` high: the pieces the engine builds
    /// of it, a piece for each storey and one for its roof, and the props set in its walls, each
    /// standing over the ground `ground` tells. The building is the `index`th of its area.
    pub fn stand(
        &self,
        content: &Content,
        foot: Meters,
        index: u32,
        ground: impl Fn(Pos<Meters>) -> Meters,
    ) -> StoodBuilding {
        let plan = BuildingPlan::of(content, self);
        let building = Arc::new(self.clone());
        let written = plan.written();
        let pieces = (0..=self.storeys.len())
            .filter_map(|piece| {
                let (low, high) = plan.bounds(piece)?;
                let mut key = blake3::Hasher::new();
                key.update(written.as_bytes());
                key.update(&(piece as u32).to_le_bytes());
                Some(BuiltPiece {
                    shape: Arc::new(BuiltShape {
                        key: BuiltKey(*key.finalize().as_bytes()),
                        of: BuiltOf::Building {
                            building: building.clone(),
                            piece,
                        },
                        low,
                        high,
                    }),
                    at: self.at,
                    yaw: self.yaw,
                    foot,
                    housed: Housed::on(index, piece as u8),
                })
            })
            .collect();
        let openings = (0..self.storeys.len())
            .flat_map(|storey| {
                let level = plan.level(storey);
                plan.openings(storey)
                    .into_iter()
                    .map(move |opening| (storey, level, opening))
            })
            .map(|(storey, level, opening)| {
                let at = self.place(opening.stands);
                let turn = match opening.through {
                    CarveAxis::Z => (-opening.outward.x).atan2(opening.outward.y),
                    CarveAxis::X => opening.outward.y.atan2(opening.outward.x),
                };
                let placed = PropPlacement {
                    prop: opening.prop,
                    at,
                    yaw: Degrees((turn.to_degrees() as f32 + self.yaw.0).rem_euclid(360.0)),
                    scale: 1.0,
                    rise: Meters(foot.0 + level + opening.up - ground(at).0),
                };
                StoodOpening {
                    housed: Housed::on(index, storey as u8),
                    placed,
                    passes: opening.passes,
                }
            })
            .collect();
        StoodBuilding { pieces, openings }
    }
}

/// How far below its wall's foot an opening's outline may reach: a threshold let into the floor.
const FITS_WITHIN: f64 = 0.05;

impl BuildingRoom {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/outline"),
            self.outline.len(),
            4,
            MAX_ROOM_CORNERS,
            "corners",
        );
        for (index, corner) in self.outline.iter().enumerate() {
            for (axis, at) in [("0", corner.0), ("1", corner.1)] {
                cx.range(
                    format!("{pointer}/outline/{index}/{axis}"),
                    at,
                    -LATTICE_REACH,
                    LATTICE_REACH,
                    "steps from where the building stands",
                );
            }
        }
        let corners = self.corners();
        let square = outline::edges(&corners).all(|(from, to)| {
            let way = to - from;
            (way.x == 0.0) != (way.y == 0.0)
        });
        if self.outline.len() >= 4 && !square {
            cx.error(
                format!("{pointer}/outline"),
                "a wall at a free angle",
                "an edge that runs neither east nor south, or nowhere",
                "edges that each run along the lattice, east or south",
            );
        } else if self.outline.len() >= 4 && !simple(&corners) {
            cx.error(
                format!("{pointer}/outline"),
                "an outline that crosses itself",
                "edges that cross or touch",
                "an outline going once round the room",
            );
        }
        for (index, side) in self.open.iter().enumerate() {
            cx.range(
                format!("{pointer}/open/{index}"),
                usize::from(*side),
                0,
                self.outline.len().saturating_sub(1),
                "of its sides",
            );
        }
    }

    /// The room's corners in the building's own metres.
    pub(super) fn corners(&self) -> Vec<DVec2> {
        self.outline.iter().map(|corner| corner.meters()).collect()
    }

    /// Whether a body stands at `at` inside the room, its middle at least `clear` from the
    /// line of every wall round it: its sides that stand open have none.
    pub(super) fn stood_clear(&self, at: DVec2, clear: f64) -> bool {
        let corners = self.corners();
        outline::holds(&corners, at)
            && outline::edges(&corners)
                .enumerate()
                .filter(|(side, _)| !self.open.contains(&(*side as u16)))
                .all(|(_, (from, to))| outline::distance_to_edge(at, from, to) >= clear)
    }

    /// The ends of the side that runs from the `side`th corner.
    fn side(&self, side: u16) -> Option<(DVec2, DVec2)> {
        let from = self.outline.get(usize::from(side))?;
        let to = self.outline[(usize::from(side) + 1) % self.outline.len()];
        Some((from.meters(), to.meters()))
    }
}

/// Whether no two edges of an outline whose edges run east or south cross or touch, but for
/// each meeting the next at their corner.
fn simple(corners: &[DVec2]) -> bool {
    let sides: Vec<(DVec2, DVec2)> = outline::edges(corners).collect();
    let count = sides.len();
    (0..count).all(|a| {
        (a + 1..count).all(|b| {
            let adjacent = b == a + 1 || (a == 0 && b == count - 1);
            let (low_a, high_a) = (sides[a].0.min(sides[a].1), sides[a].0.max(sides[a].1));
            let (low_b, high_b) = (sides[b].0.min(sides[b].1), sides[b].0.max(sides[b].1));
            let apart = high_a.x < low_b.x
                || high_b.x < low_a.x
                || high_a.y < low_b.y
                || high_b.y < low_a.y;
            if !adjacent {
                return apart;
            }
            // Two edges round a corner share it alone: one running back over the other
            // shares more.
            let shared = (high_a.min(high_b) - low_a.max(low_b)).max(DVec2::ZERO);
            shared == DVec2::ZERO
        })
    })
}

/// A storey of a building as a line of reach meets it: between how high its floor and its
/// ceiling lie, the outline of each of its rooms, which its ceiling closes but for the `wells`
/// its flights rise through, and the `walls` no line passes, each along its middle.
#[derive(Clone, Debug, PartialEq)]
pub struct StoreySight {
    pub low: Meters,
    pub high: Meters,
    pub rooms: Vec<Vec<Pos<Meters>>>,
    pub walls: Vec<[Pos<Meters>; 2]>,
    pub wells: Vec<Vec<Pos<Meters>>>,
    /// The stretches of its walls a door takes up that no line passes but under the door's
    /// condition of the sky.
    pub doors: Vec<([Pos<Meters>; 2], SkyCondition)>,
}

/// A door of a building that stands open only under a condition of the sky, as a body goes
/// through it: along a line that lies level from one side of its wall to the other, by which
/// the wall is passed while the condition holds.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedDoor {
    pub line: ClimbLine,
    pub when: SkyCondition,
}

/// A building as it stands: what the engine builds of it, and the props set in its walls, each
/// with the storey whose wall it is set in.
pub struct StoodBuilding {
    pub pieces: Vec<BuiltPiece>,
    pub openings: Vec<StoodOpening>,
}

/// A prop set in a building's wall where it stands, with the storey whose wall it is set in and
/// what passes through it.
pub struct StoodOpening {
    pub housed: Housed,
    pub placed: PropPlacement,
    pub passes: OpeningPasses,
}

/// A door bodies go through, whose leaf a view swings out of their way: the storey it is set on,
/// and the condition of the sky it stands open under when it keeps one.
#[derive(Clone, Debug, PartialEq)]
pub struct DoorLeaf {
    pub storey: Storey,
    pub when: Option<SkyCondition>,
}

/// A piece of a building where it stands: the shape built, its corner over `at` at `foot` high,
/// turned by `yaw`, and the part of its building it is, none for what is laid by itself.
#[derive(Clone, Debug)]
pub struct BuiltPiece {
    pub shape: Arc<BuiltShape>,
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    pub foot: Meters,
    pub housed: Housed,
}

/// What tells a built shape from every other: a hash of all it is built from, the same for the
/// same building of the same kinds wherever it stands and on whatever machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BuiltKey(pub [u8; blake3::OUT_LEN]);

impl BuiltKey {
    /// The key's first half, which tells shapes apart as well as all of it does.
    pub fn short(self) -> u128 {
        let (half, _) = self.0.split_at(size_of::<u128>());
        u128::from_le_bytes(half.try_into().expect("a half of the key's bytes"))
    }
}

/// Something the engine builds, in a space of its own: a storey of a building or its roof, or
/// what is built where it is laid on an area.
#[derive(Clone, Debug)]
pub struct BuiltShape {
    pub key: BuiltKey,
    pub(super) of: BuiltOf,
    /// The box it fills, east, up and south of where it stands.
    pub low: Vec3,
    pub high: Vec3,
}

#[derive(Clone, Debug)]
pub(super) enum BuiltOf {
    /// One of a building's storeys, or after them its roof.
    Building {
        building: Arc<Building>,
        piece: usize,
    },
    /// A roof laid by itself.
    Roof(Arc<Roof>),
    Laid(LaidShape),
}

impl BuiltShape {
    pub(super) fn laid(key: BuiltKey, shape: LaidShape, (low, high): (Vec3, Vec3)) -> BuiltShape {
        BuiltShape {
            key,
            of: BuiltOf::Laid(shape),
            low,
            high,
        }
    }

    /// The shape as it is drawn. Worked out anew each time: call it off the frame.
    pub fn model(&self, content: &Content) -> BuiltModel {
        match &self.of {
            BuiltOf::Building { building, piece } => {
                let plan = BuildingPlan::of(content, building);
                if *piece < building.storeys.len() {
                    storey::built(&plan, *piece)
                } else {
                    roof::built(&plan)
                }
            }
            BuiltOf::Roof(laid) => {
                let def = laid.roof.get(content);
                roof::alone(&laid.roofing(content, def), laid.size())
            }
            BuiltOf::Laid(shape) => shape.model(),
        }
    }

    /// Whether the piece is a building's roof, which a view from inside lifts.
    pub fn is_roof(&self) -> bool {
        match &self.of {
            BuiltOf::Building { building, piece } => *piece == building.storeys.len(),
            BuiltOf::Roof(_) | BuiltOf::Laid(_) => false,
        }
    }
}

/// A door or a window as it is set in a wall of a storey.
#[derive(Clone, Debug)]
pub(super) struct WallOpening {
    pub prop: PropId,
    /// Where its middle lies on the line its wall is drawn along, in the building's metres.
    pub on: DVec2,
    /// Where it stands: in the middle of its wall's thickness.
    pub stands: DVec2,
    /// The way out of the room through it.
    pub outward: DVec2,
    /// How thick the wall it is set in is, and what that wall stops.
    pub thick: f64,
    pub stops: WallStops,
    pub up: f64,
    pub passes: OpeningPasses,
    pub through: CarveAxis,
    /// Its outline as one sees it from outside: to the right of its middle, and up from its foot.
    pub outline: Vec<DVec2>,
}

impl WallOpening {
    /// The stretch of its wall it takes up, along the middle of the wall's thickness.
    pub fn across(&self) -> [DVec2; 2] {
        let way = DVec2::new(-self.outward.y, self.outward.x);
        let (low, high) = span(&self.outline);
        [self.stands + way * low.x, self.stands + way * high.x]
    }
}

/// A flight of a storey as it is built: steps of `treads` treads from the middle of its `foot`
/// along `way` for `run`, `width` across.
#[derive(Clone, Debug)]
pub(super) struct PlannedFlight {
    /// Its place among the flights of its storey.
    pub index: usize,
    pub climb: ClimbId,
    pub material: PropMaterialId,
    pub tile: f64,
    pub foot: DVec2,
    pub way: DVec2,
    pub run: f64,
    pub width: f64,
    pub treads: u32,
}

impl PlannedFlight {
    /// The ground its steps stand over, going round it.
    pub fn footprint(&self) -> [DVec2; 4] {
        let half = outline::outward(self.way) * (self.width / 2.0);
        let top = self.foot + self.way * self.run;
        [self.foot + half, top + half, top - half, self.foot - half]
    }

    pub fn middle(&self) -> DVec2 {
        self.foot + self.way * (self.run / 2.0)
    }
}

/// A wall inside a room as it is built: along the line from `from` to `to`, in the building's
/// metres.
#[derive(Clone, Copy)]
pub(super) struct PlannedPartition<'a> {
    pub wall: &'a WallDef,
    pub from: DVec2,
    pub to: DVec2,
}

impl PlannedPartition<'_> {
    /// The ground it stands on, going round it.
    pub fn stands(&self) -> [DVec2; 4] {
        let way = (self.to - self.from).normalize_or_zero();
        let half = outline::outward(way) * (self.wall.thick.0 / 2.0);
        [
            self.from + half,
            self.to + half,
            self.to - half,
            self.from - half,
        ]
    }
}

/// Where a way through a building leads: out of it, into a room of a storey, or to nothing a
/// body stands on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Led {
    Outside,
    Room(usize, usize),
    Nowhere,
}

/// A building with the kinds it is made of at hand.
pub(super) struct BuildingPlan<'a> {
    pub content: &'a Content,
    pub building: &'a Building,
    pub style: &'a BuildingStyleDef,
}

impl<'a> BuildingPlan<'a> {
    pub fn of(content: &'a Content, building: &'a Building) -> BuildingPlan<'a> {
        BuildingPlan {
            content,
            building,
            style: building.style.get(content),
        }
    }

    pub fn storeys(&self) -> usize {
        self.building.storeys.len()
    }

    /// The outer wall of a storey.
    pub fn wall(&self, storey: usize) -> &'a WallDef {
        let walls = &self.style.walls;
        walls[storey.min(walls.len().saturating_sub(1))].get(self.content)
    }

    pub fn inner(&self) -> &'a WallDef {
        self.style.inner.get(self.content)
    }

    pub fn floor(&self, room: &BuildingRoom) -> &'a FloorDef {
        room.floor.unwrap_or(self.style.floor).get(self.content)
    }

    pub fn roof(&self) -> &'a RoofDef {
        self.building
            .roof
            .unwrap_or(self.style.roof)
            .get(self.content)
    }

    /// How high the building's roof rises, none for one that lies flat.
    pub fn roof_height(&self) -> Option<f64> {
        let height = self.roof().shape.height()?;
        Some(self.building.roof_height.unwrap_or(height).0)
    }

    /// How the building's roof is set over what it covers.
    pub fn roofing(&self) -> roof::Roofing<'a> {
        roof::Roofing {
            roof: self.roof(),
            height: self.roof_height(),
            turns: self.building.roof_turns,
            gable: self.roof().gable.map(|gable| gable.get(self.content)),
            inside: self
                .inner()
                .look
                .faced()
                .map(|faced| (faced.material, faced.tile.0 as f32)),
        }
    }

    /// How steep the building's roofs are: as steep as lifts the roof over the widest part of
    /// its top storey to its height.
    pub fn roof_pitch(&self) -> f32 {
        let widest = self
            .storeys()
            .checked_sub(1)
            .map(|top| self.shells(top))
            .unwrap_or_default()
            .into_iter()
            .max_by(|a, b| outline::area(&a.outer).total_cmp(&outline::area(&b.outer)));
        roof::pitch(&self.roofing(), widest.as_ref())
    }

    /// How high the floor of a storey lies over the ground floor: the top of the last storey
    /// when asked of one past it.
    pub fn level(&self, storey: usize) -> f64 {
        (0..storey).map(|under| self.wall(under).height.0).sum()
    }

    /// The walls inside the rooms of a storey that part nothing.
    pub fn partitions(&self, storey: usize) -> Vec<PlannedPartition<'a>> {
        self.building
            .storeys
            .get(storey)
            .into_iter()
            .flat_map(|held| &held.partitions)
            .map(|partition| PlannedPartition {
                wall: partition.wall.unwrap_or(self.style.inner).get(self.content),
                from: partition.from.meters(),
                to: partition.to.meters(),
            })
            .collect()
    }

    /// The rooms no way leads to, each by its storey and its place among the storey's rooms:
    /// those reached from outside through no door, shut or open, no side that stands open, no
    /// flight and none of the `climbs` standing in the building's area. None while no door of
    /// the building ever passes a body and no side of it stands open, since a house shut all
    /// round is one nobody is meant to enter.
    pub fn shut_rooms(&self, climbs: &[&Climb]) -> Vec<(usize, usize)> {
        let storeys = &self.building.storeys;
        let room_at = |storey: usize, at: DVec2| {
            let rooms = &storeys.get(storey)?.rooms;
            let room = rooms
                .iter()
                .position(|room| outline::holds(&room.corners(), at))?;
            Some(Led::Room(storey, room))
        };
        // Only the ground storey's walls stand on ground a body walks up to.
        let beside = |storey: usize, at: DVec2| {
            room_at(storey, at).unwrap_or(if storey == 0 {
                Led::Outside
            } else {
                Led::Nowhere
            })
        };
        let mut links: Vec<(Led, Led)> = Vec::new();
        let mut entered = false;
        for (storey, held) in storeys.iter().enumerate() {
            let across = |on: DVec2, outward: DVec2| {
                (
                    beside(storey, on - outward * PROBE),
                    beside(storey, on + outward * PROBE),
                )
            };
            for opening in self.openings(storey) {
                // A window is no way in, however it stands.
                if opening.passes != OpeningPasses::Sight {
                    links.push(across(opening.on, opening.outward));
                }
                entered |= opening.passes.bodies() || opening.passes.when().is_some();
            }
            for room in &held.rooms {
                for side in &room.open {
                    let Some((from, to)) = room.side(*side) else {
                        continue;
                    };
                    if let Some(way) = (to - from).try_normalize() {
                        links.push(across((from + to) / 2.0, outline::outward(way)));
                        entered = true;
                    }
                }
            }
            for flight in self.flights(storey) {
                let top = flight.foot + flight.way * (flight.run + PROBE);
                links.push((
                    beside(storey, flight.foot + flight.way * PROBE),
                    beside(storey + 1, top),
                ));
            }
        }
        if !entered {
            return Vec::new();
        }
        for climb in climbs {
            let end = |at: Pos<Meters>, storey: Storey| {
                room_at(usize::from(storey.0), self.building.local(at)).unwrap_or(Led::Outside)
            };
            links.push((end(climb.foot, climb.from), end(climb.top, climb.to)));
        }
        let mut reached = vec![Led::Outside];
        let mut next = 0;
        while let Some(&from) = reached.get(next) {
            next += 1;
            for &(a, b) in &links {
                let to = match from {
                    _ if a == from => b,
                    _ if b == from => a,
                    _ => continue,
                };
                if to != Led::Nowhere && !reached.contains(&to) {
                    reached.push(to);
                }
            }
        }
        storeys
            .iter()
            .enumerate()
            .flat_map(|(storey, held)| (0..held.rooms.len()).map(move |room| (storey, room)))
            .filter(|(storey, room)| !reached.contains(&Led::Room(*storey, *room)))
            .collect()
    }

    /// The flights that rise from a storey, each of steps, with its place among the storey's.
    pub fn flights(&self, storey: usize) -> Vec<PlannedFlight> {
        let Some(held) = self.building.storeys.get(storey) else {
            return Vec::new();
        };
        if storey + 1 >= self.storeys() {
            return Vec::new();
        }
        let height = self.wall(storey).height.0;
        held.flights
            .iter()
            .enumerate()
            .filter_map(|(index, flight)| {
                let climb = flight.climb.or(self.style.flight)?;
                let ClimbLook::Steps {
                    material,
                    tile,
                    rise,
                    going,
                    width,
                } = climb.get(self.content).look
                else {
                    return None;
                };
                let (treads, run) = ClimbDef::flight_of(rise, going, height);
                Some(PlannedFlight {
                    index,
                    climb,
                    material,
                    tile: tile.0,
                    foot: flight.foot.meters(),
                    way: flight.rises.way(),
                    run,
                    width: width.0,
                    treads,
                })
            })
            .collect()
    }

    /// The shells the rooms of a storey make, none past the last.
    pub fn shells(&self, storey: usize) -> Vec<Shell> {
        self.building
            .storeys
            .get(storey)
            .map_or_else(Vec::new, |storey| {
                let rooms: Vec<Vec<DVec2>> =
                    storey.rooms.iter().map(BuildingRoom::corners).collect();
                outline::joined(&rooms)
            })
    }

    /// The doors and windows set in the walls of a storey: those the building sets, then the
    /// style's windows along what is left of its outer walls.
    pub fn openings(&self, storey: usize) -> Vec<WallOpening> {
        let Some(held) = self.building.storeys.get(storey) else {
            return Vec::new();
        };
        let shells = self.shells(storey);
        let outer_thick = self.wall(storey).thick.0;
        let outside = |at: DVec2| !shells.iter().any(|shell| shell.holds(at));
        let mut openings: Vec<WallOpening> = held
            .openings
            .iter()
            .filter_map(|set| {
                let room = held.rooms.get(usize::from(set.room))?;
                let (from, to) = room.side(set.side)?;
                let way = (to - from).try_normalize()?;
                let turns = if outline::area(&room.corners()) > 0.0 {
                    1.0
                } else {
                    -1.0
                };
                let outward = outline::outward(way) * turns;
                let on = from + way * set.along.meters();
                let set_in = if outside(on + outward * PROBE) {
                    (outer_thick / 2.0, self.wall(storey))
                } else {
                    (0.0, self.inner())
                };
                let mut opening = self.opening(set.prop, (on, outward), set_in, set.up.0)?;
                if let Some(passes) = &set.passes {
                    opening.passes = passes.clone();
                }
                Some(opening)
            })
            .collect();
        if let Some(windows) = self
            .style
            .windows
            .filter(|windows| storey >= usize::from(windows.from))
        {
            let wall = self.wall(storey);
            for shell in &shells {
                for ring in shell.rings() {
                    for (from, to) in outline::edges(ring) {
                        let Some(way) = (to - from).try_normalize() else {
                            continue;
                        };
                        let outward = outline::outward(way);
                        let length = (to - from).length();
                        let count = (length / windows.every.0).floor() as usize;
                        for index in 0..count {
                            let along = (index as f64 + 0.5) * length / count as f64;
                            let on = from + way * along;
                            let Some(window) = self.opening(
                                windows.prop,
                                (on, outward),
                                (outer_thick / 2.0, wall),
                                windows.up.0,
                            ) else {
                                continue;
                            };
                            let (low, high) = span(&window.outline);
                            let fits = along + low.x - wall.thick.0 >= 0.0
                                && along + high.x + wall.thick.0 <= length
                                && windows.up.0 + high.y <= wall.height.0;
                            let open = self.open_at(storey, on);
                            let clear = openings.iter().all(|other| {
                                let (other_low, other_high) = span(&other.outline);
                                let apart = (other.on - on).dot(way).abs();
                                other.outward.dot(outward) < 0.5
                                    || (other.on - on).dot(outward).abs() > PROBE
                                    || apart
                                        > (high.x - low.x + other_high.x - other_low.x) / 2.0
                                            + wall.thick.0
                            });
                            if fits && clear && !open {
                                openings.push(window);
                            }
                        }
                    }
                }
            }
        }
        openings
    }

    /// Whether the side of a room that stands open runs through `on`.
    pub fn open_at(&self, storey: usize, on: DVec2) -> bool {
        self.building.storeys[storey].rooms.iter().any(|room| {
            room.open.iter().any(|side| {
                room.side(*side).is_some_and(|(from, to)| {
                    let way = to - from;
                    let along = (on - from).dot(way) / way.length_squared().max(f64::EPSILON);
                    (0.0..=1.0).contains(&along)
                        && (from + way * along - on).length_squared() <= PROBE * PROBE
                })
            })
        })
    }

    fn opening(
        &self,
        prop: PropId,
        (on, outward): (DVec2, DVec2),
        (sunk, wall): (f64, &WallDef),
        up: f64,
    ) -> Option<WallOpening> {
        let carving = prop.get(self.content).opening.as_ref()?;
        // Seen from outside, a prop passed through along its z has its x to the right.
        let mirror = match carving.through {
            CarveAxis::Z => 1.0,
            CarveAxis::X => -1.0,
        };
        Some(WallOpening {
            prop,
            on,
            stands: on - outward * sunk,
            outward,
            thick: wall.thick.0,
            stops: wall.stops,
            up,
            passes: carving.passes.clone(),
            through: carving.through,
            outline: carving
                .outline
                .iter()
                .map(|corner| DVec2::new(corner.x * mirror, corner.y))
                .collect(),
        })
    }

    /// The box a piece fills, none for a piece of nothing.
    fn bounds(&self, piece: usize) -> Option<(Vec3, Vec3)> {
        let around = |shells: &[Shell]| {
            shells
                .iter()
                .map(Shell::bounds)
                .reduce(|(low, high), (shell_low, shell_high)| {
                    (low.min(shell_low), high.max(shell_high))
                })
        };
        let level = self.level(piece);
        let filled = |(low, high): (DVec2, DVec2), (under, over, out): (f64, f64, f64)| {
            (
                Vec3::new(
                    (low.x - out) as f32,
                    (level - under) as f32,
                    (low.y - out) as f32,
                ),
                Vec3::new(
                    (high.x + out) as f32,
                    (level + over) as f32,
                    (high.y + out) as f32,
                ),
            )
        };
        if piece >= self.storeys() {
            let (low, high) = around(&self.shells(piece.checked_sub(1)?))?;
            return Some(filled(
                (low, high),
                roof::reach(&self.roofing(), self.roof_pitch(), high - low),
            ));
        }
        let deepest = |floor: &FloorDef| {
            let footing = floor
                .edge_wall()
                .filter(|_| piece == 0)
                .map_or(0.0, |edge| edge.get(self.content).height.0);
            floor.look.thick().0.max(footing)
        };
        let under = self.building.storeys[piece]
            .rooms
            .iter()
            .map(|room| deepest(self.floor(room)))
            .fold(0.0, f64::max);
        let storey = filled(
            around(&self.shells(piece))?,
            (under, self.wall(piece).height.0, storey::reach(self, piece)),
        );
        // A storey is built with the roofs over what the storey under it leaves uncovered
        // beside it.
        let beside = piece
            .checked_sub(1)
            .and_then(|below| around(&outline::outside(&self.shells(below), &self.shells(piece))))
            .map(|(low, high)| {
                filled(
                    (low, high),
                    roof::reach(&self.roofing(), self.roof_pitch(), high - low),
                )
            });
        Some(beside.map_or(storey, |(low, high)| {
            (storey.0.min(low), storey.1.max(high))
        }))
    }

    /// All the building is built from, as its files write it: the building but for where it
    /// stands, and every kind it names.
    fn written(&self) -> String {
        let (written, _) = with_content(ContentScope::of(self.content), || {
            let mut written: Vec<String> = Vec::new();
            let mut write = |value: Result<String, serde_json::Error>| {
                written.push(value.unwrap_or_default());
            };
            write(serde_json::to_string(&(
                &self.building.storeys,
                self.building.roof,
                self.building.roof_height,
                self.building.roof_turns,
            )));
            write(serde_json::to_string(self.style));
            write(serde_json::to_string(self.inner()));
            write(serde_json::to_string(self.roof()));
            if let Some(gable) = self.roof().gable {
                write(serde_json::to_string(gable.get(self.content)));
            }
            for storey in 0..self.storeys() {
                write(serde_json::to_string(self.wall(storey)));
                for room in &self.building.storeys[storey].rooms {
                    let floor = self.floor(room);
                    write(serde_json::to_string(floor));
                    if let Some(edge) = floor.edge_wall() {
                        write(serde_json::to_string(edge.get(self.content)));
                    }
                }
                for opening in self.openings(storey) {
                    write(Ok(format!("{:?}", opening.outline)));
                }
                for flight in self.flights(storey) {
                    write(serde_json::to_string(flight.climb.get(self.content)));
                }
            }
            written.join("\n")
        });
        written
    }
}

/// How near a line a point lies to count as on it, and how far past a wall's line a point is
/// asked about to tell which side of it is outside.
const PROBE: f64 = 0.01;

/// The least and the most of an outline, across and up.
fn span(outline: &[DVec2]) -> (DVec2, DVec2) {
    outline.iter().fold(
        (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
        |(low, high), corner| (low.min(*corner), high.max(*corner)),
    )
}

/// The ground under a building lies level at its ground floor, inside the outline of each
/// shell its ground storey's rooms make, and comes back to the ground as it lay over the skirt
/// of its style's floor.
impl LaysGroundwork for Building {
    fn groundwork(&self, content: &Content, floored: &Heightfield) -> Vec<Groundwork> {
        let plan = BuildingPlan::of(content, self);
        let height = self.foot(floored);
        let skirt = plan.style.floor.get(content).skirt;
        plan.shells(0)
            .into_iter()
            .map(|shell| Groundwork::Level {
                outline: shell
                    .outer
                    .iter()
                    .map(|corner| {
                        let at = self.place(*corner);
                        Pos::new(sixteenth(at.x), sixteenth(at.y))
                    })
                    .collect(),
                height,
                skirt,
                drops: false,
            })
            .collect()
    }
}
