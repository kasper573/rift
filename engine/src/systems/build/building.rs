//! What a house is made of, and the houses placed in an area: storeys of rooms on a half-metre
//! lattice of their own, turned any way. A house's walls follow from its rooms and its roof from
//! its top storey's, so a house is a few numbers and the engine builds the rest.

use bevy::math::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::rooms::{on_corner, room_at, side_through};
use super::stood::{LaidBuilding, LaidFlight, LaidOpening, LaidRoom, LaidStorey};
use super::{FloorId, Posts, Roof, StepsOf, WallId, outline};
use crate::core::content::{
    Content, ContentFile, ContentId, ContentScope, Loading, Over, OverError, RowCheck, SchemaMark,
    serial,
};
use crate::core::math::{Offset, Pos, Rect, Rgb, Size};
use crate::core::units::{Degrees, Meters};
use crate::systems::actor::model::Declared;
use crate::systems::area::automatic::LeftOut;
use crate::systems::area::lighting::Grade;
use crate::systems::area::prop::{LetsThrough, OpeningPasses, PropId, Scatter};
use crate::systems::area::sky::SkyCondition;
use crate::systems::mount::MountsAllowed;

pub type BuildingId = ContentId<BuildingDef>;

/// How many storeys a building stands at the most.
pub const MAX_STOREYS: usize = 8;
/// How many stairs lead up from a storey at the most.
pub const MAX_STAIRS: usize = 8;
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
/// How many scatters a building is dressed with at the most.
pub const MAX_DRESSING: usize = 8;
/// How far out from a building's walls its dressing is strewn at the most.
pub const DRESSING_REACH: Meters = Meters(16.0);
/// How far up from the floor of its storey an opening's foot is set at the most.
const HIGHEST_OPENING: Meters = Meters(16.0);

/// What a house is made of: its walls, floors and roof, its door and windows, its stairs, and
/// what its inside is.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingDef {
    /// The outer wall of each storey from the ground up. The last holds for every storey above.
    pub walls: Vec<WallId>,
    /// The wall between two rooms, and what the inside of the outer walls is faced as.
    pub inner: WallId,
    /// The floor of every room and storey.
    pub floor: FloorId,
    /// The door set where an opening names no prop of its own.
    pub door: PropId,
    /// The row of windows along its outer walls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no windows"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub windows: Option<SpacedWindows>,
    /// The steps from each storey to the one above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no stairs can be laid in it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub stairs: Option<StepsOf>,
    /// The posts along each side of a room that stands open, up to the roof or the floor above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("open sides stand on none"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub posts: Option<Posts>,
    /// The roof over its top storey.
    pub roof: Roof,
    /// What its inside is to whoever stands in it, in place of the area's own light and sounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as outside"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub indoors: Option<Indoors>,
    /// Which mounts are ridden inside its rooms.
    #[schemars(extend("default" = MountsAllowed::NONE))]
    #[serde(default = "no_mounts", skip_serializing_if = "MountsAllowed::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub mounts: MountsAllowed,
    /// What is laid round it: ivy up its shaded walls, a barrel by its door.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub dressing: Vec<BuildingDressing>,
}

fn no_mounts() -> MountsAllowed {
    MountsAllowed::NONE
}

/// What the inside of a building is to whoever stands in it. The sun and the sky stay the area's,
/// which its roof and walls keep out.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Indoors {
    /// The colour of the light in the shade, seen from inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the area's own"))]
    pub ambient: Option<Rgb>,
    /// How the picture is finished, seen from inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the area's own"))]
    pub grade: Option<Grade>,
    /// How loudly sounds from outside are heard inside, 0 not at all.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub heard: f32,
}

/// Windows set along a building's outer walls, evenly spaced.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SpacedWindows {
    /// The window set into the walls.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub prop: PropId,
    /// How far it is from one window to the next.
    pub apart: Meters,
    /// How high above the floor each window's foot sits.
    pub up: Meters,
    /// The lowest storey that has them, 0 the ground's.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub from: u16,
}

/// What is laid round a building, over the ground before its outer walls.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingDressing {
    /// The props strewn round the building. Where the building stands says how they lie, so the
    /// scatter's own seed changes nothing.
    pub scatter: Scatter,
    /// Which stretches of ground round the building are strewn.
    pub by: DressedBy,
    /// How far out from the walls the props reach.
    #[schemars(transform = SchemaMark::Start.with(1.0))]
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

impl ContentFile for BuildingDef {
    const TABLE: &'static str = "building";
    const BASED: bool = true;
    const DEFAULTED: bool = true;
    const ROW_ALONE: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.some("/walls", self.walls.len(), "walls");
        cx.count("/walls", self.walls.len(), 0, MAX_STOREYS, "walls");
        if let Some(indoors) = &self.indoors {
            cx.range("/indoors/heard", indoors.heard, 0.0, 1.0, "of the outdoors");
            if let Some(grade) = &indoors.grade {
                grade.check("/indoors/grade", cx);
            }
        }
        if let Some(windows) = &self.windows {
            cx.range("/windows/apart", windows.apart.0, 0.5, 64.0, "m of wall");
            cx.range(
                "/windows/up",
                windows.up.0,
                0.0,
                HIGHEST_OPENING.0,
                "m from the floor",
            );
        }
        if let Some(stairs) = &self.stairs {
            check_stairs("/stairs", stairs, cx);
        }
        if let Some(posts) = &self.posts {
            posts.check("/posts", cx);
        }
        self.roof.check("/roof", cx);
        cx.count(
            "/dressing",
            self.dressing.len(),
            0,
            MAX_DRESSING,
            "scatters",
        );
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

/// Holds the stairs of a building, written at `pointer`, to their rules: nothing beside a stair
/// says how wide it is, as the way does that steps lie along.
fn check_stairs(pointer: &str, stairs: &StepsOf, cx: &mut RowCheck) {
    stairs.check(pointer, cx);
    if stairs.width.is_none() {
        cx.gap(
            format!("{pointer}/width"),
            "stairs with no width",
            "how wide they are",
        );
    }
}

/// Every building is built of walls the engine builds, and sets as its door and its windows props
/// a wall can be cut for.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, building) in loading.rows::<BuildingDef>(&content) {
        let mut check = RowCheck::default();
        let floor = building.floor.get(&content);
        let built_as = building
            .walls
            .iter()
            .enumerate()
            .map(|(index, wall)| (format!("/walls/{index}"), *wall))
            .chain([("/inner".to_owned(), building.inner)])
            .chain(floor.edge.map(|edge| ("/floor".to_owned(), edge)))
            .chain(
                building
                    .roof
                    .gable
                    .map(|gable| ("/roof/gable".to_owned(), gable)),
            );
        for (pointer, wall) in built_as {
            check_faced(&content, wall, pointer, &mut check);
        }
        let windows = building.windows.map(|windows| windows.prop);
        let openings = [("/door", Some(building.door)), ("/windows/prop", windows)];
        for (pointer, prop) in openings {
            if let Some(prop) = prop.filter(|prop| !prop.get(&content).goes_into_a_wall()) {
                check.error(
                    pointer,
                    "an opening no wall is cut for",
                    prop.path(&content),
                    "a prop that goes into a wall",
                );
            }
        }
        loading.row_errors(id, check);
    }
}

/// A building's walls are ones the engine builds, of a material.
pub(super) fn check_faced(
    content: &Content,
    wall: WallId,
    pointer: impl Into<String>,
    cx: &mut RowCheck,
) {
    if !wall.get(content).is_built() {
        cx.error(
            pointer,
            "a building's wall made of a prop",
            wall.path(content),
            "a wall made of a material, which the engine builds",
        );
    }
}

/// A building standing in an area.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Building {
    /// What it is called in its area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its kind"))]
    pub name: Option<String>,
    /// The kind of building it is.
    pub building: BuildingId,
    /// Where its middle stands, which its rooms are drawn round.
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    /// How far it is turned.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub turn: Degrees,
    /// How high its ground floor lies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as high as the ground under its middle"))]
    pub base: Option<Meters>,
    /// What its roof has of its own, over its kind's.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::core::content::over::said"
    )]
    #[schemars(transform = SchemaMark::Blank.with("its kind's"))]
    pub roof: Option<Over<Roof>>,
    /// How many quarter turns its ridge is turned from running along its long side.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub roof_turns: u8,
    /// The pieces of its dressing that are left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("none left out"))]
    pub left_out: Vec<LeftOut>,
    /// Its storeys from the ground up.
    pub storeys: Vec<BuildingStorey>,
}

/// A storey of a building: its rooms, and what is set in them.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStorey {
    /// The outline of each room, corner by corner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("those of the storey below"))]
    pub rooms: Vec<Vec<Lattice>>,
    /// A point on each side of a room that stands open: a porch, a stall, a boathouse mouth.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("every side has its wall"))]
    pub open: Vec<Lattice>,
    /// The rooms with a floor of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("the building's floor in every room"))]
    pub floors: Vec<RoomFloor>,
    /// The walls inside rooms that part nothing: a half wall, a counter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partitions: Vec<BuildingPartition>,
    /// The doors and windows set in the walls, beside the building's own row of windows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("only the building's own windows"))]
    pub openings: Vec<BuildingOpening>,
    /// The stairs that lead up from it to the storey above, which stands open over them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stairs: Vec<BuildingStairs>,
}

/// A room with a floor of its own.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomFloor {
    /// A point in the room.
    pub at: Lattice,
    /// The floor it has in place of the building's.
    pub floor: FloorId,
}

/// A wall inside a room that parts nothing, as high as its kind and no higher than its storey.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingPartition {
    /// Where it starts.
    pub from: Lattice,
    /// Where it ends.
    pub to: Lattice,
    /// The wall it is built as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the building's inner wall"))]
    pub wall: Option<WallId>,
}

/// A door or a window set in a wall of a storey.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingOpening {
    /// The point on a wall its middle is set at.
    pub at: Lattice,
    /// The door or window set there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the building's door"))]
    pub prop: Option<PropId>,
    /// How high its foot is set above the floor.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    /// Who and what it lets through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("whom its prop does"))]
    pub passes: Option<LetsThrough>,
    /// The sky it stands open under. It is shut while that doesn't hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("when its prop does"))]
    pub when: Option<SkyCondition>,
}

/// Stairs up from a storey to the one above, for as far as the storey's height takes steps of
/// theirs.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStairs {
    /// The middle of their foot.
    pub at: Lattice,
    /// The way they rise, before the building is turned.
    pub rises: RisesTo,
    /// What these steps have of their own, over the building's.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::core::content::over::said"
    )]
    #[schemars(transform = SchemaMark::Blank.with("the building's"))]
    pub steps: Option<Over<StepsOf>>,
}

/// The way stairs rise along their building's lattice, before the building is turned.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RisesTo {
    East,
    South,
    West,
    North,
}

impl RisesTo {
    pub(super) fn way(self) -> DVec2 {
        match self {
            RisesTo::East => DVec2::X,
            RisesTo::South => DVec2::Y,
            RisesTo::West => -DVec2::X,
            RisesTo::North => -DVec2::Y,
        }
    }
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

impl std::fmt::Display for Lattice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}, {}]", self.0, self.1)
    }
}

/// A length along a building's lattice, in its half-metre steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct LatticeSteps(pub i32);

impl LatticeSteps {
    pub fn meters(self) -> f64 {
        f64::from(self.0) * Lattice::STEP.0
    }
}

impl Building {
    /// A building of the kind `building` round `at`: one room `size` steps of the lattice across,
    /// on each of `storeys` storeys.
    pub fn boxed(building: BuildingId, at: Pos<Meters>, size: Lattice, storeys: usize) -> Building {
        let low = Lattice(-(size.0 / 2), -(size.1 / 2));
        let high = Lattice(low.0 + size.0, low.1 + size.1);
        let room = vec![low, Lattice(high.0, low.1), high, Lattice(low.0, high.1)];
        let ground = BuildingStorey {
            rooms: vec![room],
            ..BuildingStorey::default()
        };
        Building {
            name: None,
            building,
            at,
            turn: Degrees(0.0),
            base: None,
            roof: None,
            roof_turns: 0,
            left_out: Vec::new(),
            storeys: std::iter::once(ground)
                .chain(std::iter::repeat_with(BuildingStorey::default))
                .take(storeys)
                .collect(),
        }
    }

    /// The outlines of the rooms of its `storey`th storey: its own, or those of the nearest
    /// storey under it that has some.
    pub fn rooms(&self, storey: usize) -> &[Vec<Lattice>] {
        let under = self.storeys.iter().take(storey + 1);
        under
            .map(|storey| storey.rooms.as_slice())
            .rfind(|rooms| !rooms.is_empty())
            .unwrap_or_default()
    }

    /// Where a point of its own metres lies in its area.
    pub fn place(&self, local: DVec2) -> Pos<Meters> {
        placed(self.at, self.turn, local)
    }

    /// Where a point of the area lies in its own metres.
    pub fn local(&self, at: Pos<Meters>) -> DVec2 {
        local(self.at, self.turn, at)
    }

    /// The box round the rooms of all its storeys, where it stands in its area.
    pub fn bounds(&self) -> Rect<Meters> {
        let rooms = self.storeys.iter().flat_map(|storey| &storey.rooms);
        let corners = rooms.flatten().map(|corner| corner.meters());
        box_round(self.at, self.turn, corners)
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
        for (index, storey) in self.storeys.iter().enumerate() {
            let at = format!("{pointer}/storeys/{index}");
            if index == 0 && storey.rooms.is_empty() {
                cx.gap(
                    format!("{at}/rooms"),
                    "a ground floor with no room",
                    "the outline of a room",
                );
            }
            if index + 1 == self.storeys.len() && !storey.stairs.is_empty() {
                cx.error(
                    format!("{at}/stairs"),
                    "stairs up from the top storey",
                    storey.stairs.len(),
                    "stairs on the storeys that have one above them",
                );
            }
            storey.check(&at, cx);
        }
    }

    /// The building with every value of its kind at hand and every point of it found on the rooms
    /// it is set in: none, told of in `cx`, where one lies on none.
    pub fn laid(
        &self,
        content: &Content,
        pointer: &str,
        cx: &mut RowCheck,
    ) -> Option<LaidBuilding> {
        let def = self.building.get(content);
        let mut found = RowCheck::default();
        let roof = Over::laid(
            &ContentScope::of(content),
            self.roof.as_ref(),
            Some(&def.roof),
            "the roof",
        );
        let roof = resolved(roof, &format!("{pointer}/roof"), &mut found, |found, at| {
            found.error(
                at,
                "no roof",
                "a roof taken off",
                "a roof, a flat one at the least",
            );
        });
        if let (Some(_), Some(roof)) = (&self.roof, &roof) {
            roof.check(&format!("{pointer}/roof"), &mut found);
            if let Some(gable) = roof.gable {
                check_faced(content, gable, format!("{pointer}/roof/gable"), &mut found);
            }
        }
        let storeys = (0..self.storeys.len())
            .map(|storey| {
                let at = format!("{pointer}/storeys/{storey}");
                self.storey_laid(content, storey, &at, &mut found)
            })
            .collect();
        let whole = found.is_empty();
        cx.extend(found);
        Some(LaidBuilding {
            building: self.building,
            at: self.at,
            yaw: self.turn,
            base: self.base,
            storeys,
            roof: roof.filter(|_| whole)?,
            roof_turns: self.roof_turns,
            left_out: self.left_out.clone(),
        })
    }

    fn storey_laid(
        &self,
        content: &Content,
        storey: usize,
        pointer: &str,
        cx: &mut RowCheck,
    ) -> LaidStorey {
        let def = self.building.get(content);
        let held = &self.storeys[storey];
        let mut rooms: Vec<LaidRoom> = self
            .rooms(storey)
            .iter()
            .map(|outline| LaidRoom::of(outline.clone()))
            .collect();
        for (index, floor) in held.floors.iter().enumerate() {
            let at = format!("{pointer}/floors/{index}/at");
            match room_at(&rooms, floor.at) {
                None => cx.error(
                    at,
                    "no room there",
                    floor.at,
                    "a point inside a room of its storey",
                ),
                Some(room) if rooms[room].floor.is_some() => cx.error(
                    at,
                    "two floors in one room",
                    floor.at,
                    "one floor of its own for each room at the most",
                ),
                Some(room) => rooms[room].floor = Some(floor.floor),
            }
        }
        for (index, &open) in held.open.iter().enumerate() {
            let at = format!("{pointer}/open/{index}");
            if let Some((room, side, _)) = set_on_wall(&rooms, open, at, cx) {
                rooms[usize::from(room)].open.push(side);
            }
        }
        let openings = held.openings.iter().enumerate().filter_map(|(index, set)| {
            let at = format!("{pointer}/openings/{index}/at");
            let (room, side, along) = set_on_wall(&rooms, set.at, at, cx)?;
            let prop = set.prop.unwrap_or(def.door);
            let own = prop.get(content).opening.as_ref();
            Some(LaidOpening {
                prop,
                room,
                side,
                along,
                up: set.up,
                passes: OpeningPasses {
                    lets: set.passes.or(own.map(|own| own.passes)).unwrap_or_default(),
                    when: set
                        .when
                        .clone()
                        .or_else(|| own.and_then(|own| own.when.clone())),
                },
            })
        });
        let openings = openings.collect();
        let bodies_built = content.try_built::<Declared>().is_some();
        let flights = held
            .stairs
            .iter()
            .enumerate()
            .filter_map(|(index, stairs)| {
                let at = format!("{pointer}/stairs/{index}/steps");
                let steps = Over::laid(
                    &ContentScope::of(content),
                    stairs.steps.as_ref(),
                    def.stairs.as_ref(),
                    "the stairs",
                );
                let steps = resolved(steps, &at, cx, |cx, at| {
                    cx.gap(
                        at,
                        format!("{} has no stairs", self.building.path(content)),
                        "steps for these stairs, or stairs for the building",
                    );
                })?;
                if stairs.steps.is_some() {
                    check_stairs(&at, &steps, cx);
                    if bodies_built {
                        steps.check_made(content, &at, cx);
                    }
                }
                Some(LaidFlight {
                    steps,
                    foot: stairs.at,
                    rises: stairs.rises,
                })
            });
        let flights = flights.collect();
        LaidStorey {
            rooms,
            partitions: held.partitions.clone(),
            openings,
            flights,
        }
    }
}

/// Where the point `local` of a building's own metres lies, the building standing at `at` turned
/// `turn`.
pub(super) fn placed(at: Pos<Meters>, turn: Degrees, local: DVec2) -> Pos<Meters> {
    at + turn.rotate(Offset::new(local.x, local.y))
}

/// Where `point` lies in the own metres of a building standing at `at` turned `turn`.
pub(super) fn local(at: Pos<Meters>, turn: Degrees, point: Pos<Meters>) -> DVec2 {
    let from = Degrees(-turn.0).rotate(point - at);
    DVec2::new(from.x, from.y)
}

/// The box round `corners`, in the own metres of a building standing at `at` turned `turn`.
pub(super) fn box_round(
    at: Pos<Meters>,
    turn: Degrees,
    corners: impl Iterator<Item = DVec2>,
) -> Rect<Meters> {
    let mut corners = corners.map(|corner| placed(at, turn, corner)).peekable();
    if corners.peek().is_none() {
        return Rect::new(at, Size::zero());
    }
    Rect::from_points(corners)
}

/// What `laid` came to, where nothing in it is wrong: `none` tells of one that came to nothing at
/// `pointer`.
fn resolved<T>(
    laid: Result<Option<T>, OverError>,
    pointer: &str,
    cx: &mut RowCheck,
    none: impl FnOnce(&mut RowCheck, String),
) -> Option<T> {
    match laid {
        Ok(Some(laid)) => Some(laid),
        Ok(None) => {
            none(cx, pointer.to_owned());
            None
        }
        Err(OverError {
            pointer: within,
            problem,
        }) => {
            cx.problem(format!("{pointer}{within}"), *problem);
            None
        }
    }
}

/// The room and the side of it the point `on` lies on and how far along, told of at `pointer`
/// where it is on no wall or on the corner of two.
fn set_on_wall(
    rooms: &[LaidRoom],
    on: Lattice,
    pointer: String,
    cx: &mut RowCheck,
) -> Option<(u16, u16, LatticeSteps)> {
    let set = side_through(rooms, on);
    if set.is_none() && on_corner(rooms, on) {
        cx.error(
            pointer,
            "a corner is on two walls",
            on,
            "a point between two corners of a room",
        );
    } else if set.is_none() {
        let nearest = super::rooms::nearest_on_a_wall(rooms, on);
        cx.error(
            pointer,
            "no wall there",
            format!("no wall runs through {on}"),
            match nearest {
                Some(near) => format!("a point on a wall of its storey: the nearest is {near}"),
                None => "a point on a wall of its storey".to_owned(),
            },
        );
    }
    set
}

impl BuildingStorey {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/rooms"),
            self.rooms.len(),
            0,
            MAX_ROOMS,
            "rooms",
        );
        cx.count(
            format!("{pointer}/openings"),
            self.openings.len(),
            0,
            MAX_OPENINGS,
            "openings",
        );
        cx.count(
            format!("{pointer}/stairs"),
            self.stairs.len(),
            0,
            MAX_STAIRS,
            "stairs",
        );
        cx.count(
            format!("{pointer}/partitions"),
            self.partitions.len(),
            0,
            MAX_PARTITIONS,
            "partitions",
        );
        for (index, room) in self.rooms.iter().enumerate() {
            check_room(&format!("{pointer}/rooms/{index}"), room, cx);
        }
        for (index, stairs) in self.stairs.iter().enumerate() {
            check_near(&format!("{pointer}/stairs/{index}/at"), stairs.at, cx);
        }
        for (index, partition) in self.partitions.iter().enumerate() {
            let at = format!("{pointer}/partitions/{index}");
            check_near(&format!("{at}/from"), partition.from, cx);
            check_near(&format!("{at}/to"), partition.to, cx);
            if partition.from == partition.to {
                cx.error(
                    format!("{at}/to"),
                    "a partition of no length",
                    partition.to,
                    "a point other than where it starts",
                );
            }
        }
        for (index, set) in self.openings.iter().enumerate() {
            cx.range(
                format!("{pointer}/openings/{index}/up"),
                set.up.0,
                0.0,
                HIGHEST_OPENING.0,
                "m from the floor",
            );
        }
    }
}

/// Holds `at`, written at `pointer`, to lying near where its building stands.
fn check_near(pointer: &str, at: Lattice, cx: &mut RowCheck) {
    for (axis, step) in [("0", at.0), ("1", at.1)] {
        cx.range(
            format!("{pointer}/{axis}"),
            step,
            -LATTICE_REACH,
            LATTICE_REACH,
            "steps from where the building stands",
        );
    }
}

fn check_room(pointer: &str, room: &[Lattice], cx: &mut RowCheck) {
    cx.count(pointer, room.len(), 4, MAX_ROOM_CORNERS, "corners");
    for (index, corner) in room.iter().enumerate() {
        check_near(&format!("{pointer}/{index}"), *corner, cx);
    }
    if room.len() < 4 {
        return;
    }
    let corners: Vec<DVec2> = room.iter().map(|corner| corner.meters()).collect();
    let square = outline::edges(&corners).all(|(from, to)| {
        let way = to - from;
        (way.x == 0.0) != (way.y == 0.0)
    });
    if !square {
        cx.error(
            pointer,
            "a wall at a free angle",
            "an edge that runs neither east nor south, or nowhere",
            "edges that each run along the lattice, east or south",
        );
    } else if !outline::simple(&corners) {
        cx.error(
            pointer,
            "an outline that crosses itself",
            "edges that cross or touch",
            "an outline going once round the room",
        );
    }
}
