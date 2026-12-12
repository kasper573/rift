//! A building standing in an area: storeys of rooms on a half-metre lattice of its own, turned
//! any way. Its walls follow from its rooms' outlines and its roof from its top storey's, each
//! of the kinds its style names, so a house is a few numbers and the engine builds the rest.

use std::sync::Arc;

use bevy::math::{DVec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::laid::LaidShape;
use super::outline::{self, Shell};
use super::{
    FloorDef, FloorId, FloorLook, HIGHEST_ROOF, LOWEST_ROOF, RoofDef, RoofId, WallDef, WallId,
    roof, storey,
};
use crate::core::carve::CarveAxis;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentScope, Loading, NamedContent, Nearby, RowCheck, serial,
    with_content,
};
use crate::core::ground::Deck;
use crate::core::ground::{Groundwork, Heightfield, LaysGroundwork};
use crate::core::math::{Offset, Pos};
use crate::core::units::{Degrees, Meters};
use crate::systems::area::prop::{PropId, PropPlacement};
use crate::systems::area::prop_material::PropMaterialId;
use crate::systems::area::sixteenth;
use crate::systems::area::terrain::{SurfaceId, TerrainId};
use crate::systems::build::mesh::BuiltModel;

pub type BuildingStyleId = ContentId<BuildingStyleDef>;

/// How many storeys a building stands at the most.
pub const MAX_STOREYS: usize = 16;
/// How many rooms a storey holds at the most.
pub const MAX_ROOMS: usize = 32;
/// How many corners a room's outline has at the most.
pub const MAX_ROOM_CORNERS: usize = 64;
/// How many openings a storey holds at the most.
pub const MAX_OPENINGS: usize = 64;
/// How far from where a building stands a corner of it may lie, in steps of its lattice.
pub const LATTICE_REACH: i32 = 512;

/// What a building is made of: the wall of each storey, the walls between its rooms, its floors
/// and its roof, and the windows set along its outer walls.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStyleDef {
    pub name: String,
    /// The outer wall of each storey from the ground up; the last holds for every storey above.
    pub walls: Vec<WallId>,
    /// The wall between two rooms, and what the inside of the outer walls is faced as.
    pub inner: WallId,
    pub floor: FloorId,
    pub roof: RoofId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<SpacedOpenings>,
}

/// Openings set along a building's outer walls: one of `prop` in every `every` of a wall, its
/// foot `up` from the floor, on every storey from the `from`th up.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpacedOpenings {
    pub prop: PropId,
    pub every: Meters,
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub from: u16,
}

impl ContentFile for BuildingStyleDef {
    const TABLE: &'static str = "building_style";

    fn fresh(near: &Nearby) -> Result<BuildingStyleDef, String> {
        let wall = near.file()?;
        Ok(BuildingStyleDef {
            name: near.name(),
            walls: vec![wall],
            inner: wall,
            floor: near.file()?,
            roof: near.file()?,
            windows: None,
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.count("/walls", self.walls.len(), 1, MAX_STOREYS, "walls");
        if let Some(windows) = &self.windows {
            cx.range("/windows/every", windows.every.0, 0.5, 64.0, "m of wall");
            cx.range("/windows/up", windows.up.0, 0.0, 16.0, "m from the floor");
        }
    }
}

impl NamedContent for BuildingStyleDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// Every style sets as its windows a prop a wall can be cut for.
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
        if let Some(windows) = &style.windows
            && windows.prop.get(&content).carves.is_none()
        {
            check.error(
                "/windows/prop",
                "a window no wall is cut for",
                windows.prop.path(&content),
                "a prop that carves the walls it stands in",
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
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub roof_turns: u8,
}

/// A storey of a building: its rooms, and the doors and windows set in their walls.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingStorey {
    pub rooms: Vec<BuildingRoom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<BuildingOpening>,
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
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingOpening {
    pub prop: PropId,
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub room: u16,
    pub side: u16,
    pub along: LatticeSteps,
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub passes: OpeningPasses,
}

/// Whether a body passes through an opening: one that is shut looks like a door and is a wall,
/// and one that stands open is a gap anyone walks through.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpeningPasses {
    #[default]
    Shut,
    Open,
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
                    openings: Vec::new(),
                };
                storeys
            ],
            roof: None,
            roof_height: None,
            roof_turns: 0,
        }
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
            for (room, held) in storey.rooms.iter().enumerate() {
                held.check(&format!("{at}/rooms/{room}"), cx);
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

    /// What is wrong with the building by the files it names: an opening no wall is cut for,
    /// one that doesn't fit the wall it is set in, or a height for a roof that has none.
    pub fn check_made(&self, content: &Content, pointer: &str, cx: &mut RowCheck) {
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
            for (index, set) in held.openings.iter().enumerate() {
                let at = format!("{pointer}/storeys/{storey}/openings/{index}");
                let Some(carving) = &set.prop.get(content).carves else {
                    cx.error(
                        format!("{at}/prop"),
                        "an opening no wall is cut for",
                        set.prop.path(content),
                        "a prop that carves the walls it stands in",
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

    /// Where a point of the building's own metres lies in its area.
    pub fn place(&self, local: DVec2) -> Pos<Meters> {
        self.at + self.yaw.rotate(Offset::new(local.x, local.y))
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

    /// How high its ground floor lies on ground of `sculpted` heights: where it says, or else as
    /// high as that ground under its middle.
    pub fn foot(&self, sculpted: &Heightfield) -> Meters {
        self.base
            .unwrap_or_else(|| sculpted.height_at(self.middle()))
    }

    /// The terrain each room of its ground storey whose floor is the ground lays inside its
    /// outline.
    pub fn terrains(&self, content: &Content) -> Vec<(TerrainId, Vec<Pos<Meters>>)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| match plan.floor(room).look {
                FloorLook::Ground { terrain } => Some((terrain, self.placed(room))),
                FloorLook::Slab { .. } => None,
            })
            .collect()
    }

    /// What a body stands on in each room of its ground storey floored with a slab, the
    /// building's ground floor lying `foot` high, and what a step on it sounds like.
    pub fn decks(&self, content: &Content, foot: Meters) -> Vec<(Deck, SurfaceId)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| match plan.floor(room).look {
                FloorLook::Slab { surface, .. } => {
                    Some((Deck::level(self.placed(room), foot), surface))
                }
                FloorLook::Ground { .. } => None,
            })
            .collect()
    }

    /// The outline of the ground each stretch of the walls of its ground storey stands on that
    /// stops whoever goes on foot: none where a side stands open or an opening passes.
    pub fn blocks(&self, content: &Content) -> Vec<Vec<Pos<Meters>>> {
        let plan = BuildingPlan::of(content, self);
        if self.storeys.is_empty() {
            return Vec::new();
        }
        let (outer, inner) = (plan.wall(0).stops, plan.inner().stops);
        storey::standing(&plan, 0)
            .into_iter()
            .filter(|(is_outer, _)| if *is_outer { outer } else { inner }.stops_feet())
            .map(|(_, corners)| corners.iter().map(|corner| self.place(*corner)).collect())
            .collect()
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
    /// standing over the ground `ground` tells.
    pub fn stand(
        &self,
        content: &Content,
        foot: Meters,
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
                })
            })
            .collect();
        let openings = (0..self.storeys.len())
            .flat_map(|storey| {
                let level = plan.level(storey);
                plan.openings(storey)
                    .into_iter()
                    .map(move |opening| (level, opening))
            })
            .map(|(level, opening)| {
                let at = self.place(opening.stands);
                let turn = match opening.through {
                    CarveAxis::Z => (-opening.outward.x).atan2(opening.outward.y),
                    CarveAxis::X => opening.outward.y.atan2(opening.outward.x),
                };
                PropPlacement {
                    prop: opening.prop,
                    at,
                    yaw: Degrees((turn.to_degrees() as f32 + self.yaw.0).rem_euclid(360.0)),
                    scale: 1.0,
                    rise: Meters(foot.0 + level + opening.up - ground(at).0),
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

/// A building as it stands: what the engine builds of it, and the props set in its walls.
pub struct StoodBuilding {
    pub pieces: Vec<BuiltPiece>,
    pub openings: Vec<PropPlacement>,
}

/// A piece of a building where it stands: the shape built, its corner over `at` at `foot` high,
/// turned by `yaw`.
#[derive(Clone, Debug)]
pub struct BuiltPiece {
    pub shape: Arc<BuiltShape>,
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    pub foot: Meters,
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
    of: BuiltOf,
    /// The box it fills, east, up and south of where it stands.
    pub low: Vec3,
    pub high: Vec3,
}

#[derive(Clone, Debug)]
enum BuiltOf {
    /// One of a building's storeys, or after them its roof.
    Building {
        building: Arc<Building>,
        piece: usize,
    },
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
            BuiltOf::Laid(shape) => shape.model(),
        }
    }

    /// Whether the piece is a building's roof, which a view from inside lifts.
    pub fn is_roof(&self) -> bool {
        match &self.of {
            BuiltOf::Building { building, piece } => *piece == building.storeys.len(),
            BuiltOf::Laid(_) => false,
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
    pub up: f64,
    /// Whether a body passes through it.
    pub passes: bool,
    pub through: CarveAxis,
    /// Its outline as one sees it from outside: to the right of its middle, and up from its foot.
    pub outline: Vec<DVec2>,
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

    /// The wall under the ends of a ridge resting on walls of `under`.
    pub fn gable(&self, under: &'a WallDef) -> &'a WallDef {
        self.roof()
            .gable
            .map_or(under, |gable| gable.get(self.content))
    }

    /// How high the floor of a storey lies over the ground floor: the top of the last storey
    /// when asked of one past it.
    pub fn level(&self, storey: usize) -> f64 {
        (0..storey).map(|under| self.wall(under).height.0).sum()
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
                let sunk = if outside(on + outward * PROBE) {
                    outer_thick / 2.0
                } else {
                    0.0
                };
                let mut opening = self.opening(set.prop, (on, outward), sunk, set.up.0)?;
                opening.passes = set.passes == OpeningPasses::Open;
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
                                outer_thick / 2.0,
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
        sunk: f64,
        up: f64,
    ) -> Option<WallOpening> {
        let carving = prop.get(self.content).carves.as_ref()?;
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
            up,
            passes: false,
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
            return Some(filled((low, high), roof::reach(self, high - low)));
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
            .map(|(low, high)| filled((low, high), roof::reach(self, high - low)));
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
    fn groundwork(&self, content: &Content, sculpted: &Heightfield) -> Vec<Groundwork> {
        let plan = BuildingPlan::of(content, self);
        let height = self.foot(sculpted);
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
