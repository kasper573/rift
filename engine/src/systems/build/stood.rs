//! A building as it stands in an area: with every value of its kind at hand and every point of its
//! file found on the rooms it is set in, what its walls keep out, what a body stands on in it, and
//! the pieces the engine builds of it.

use std::sync::Arc;

use bevy::math::{DVec2, Vec3};
use serde::Serialize;

use super::building::{
    self, BuildingDef, BuildingId, BuildingPartition, DressedBy, Lattice, LatticeSteps, RisesTo,
    check_faced,
};
use super::climb::{self, Climb, LaidClimb};
use super::laid::LaidShape;
use super::look::StepsLook;
use super::outline::{self, Shell};
use super::{
    Climbed, FloorDef, FloorId, MadeOf, Roof, StepsOf, WallDef, WallId, WallStops, roof, storey,
};
use crate::core::audio::playback::SfxId;
use crate::core::carve::CarveAxis;
use crate::core::content::{Content, ContentScope, RowCheck, serial, with_content};
use crate::core::ground::{
    ClimbEnd, ClimbLine, Deck, Groundwork, HeightReads, LaysGroundwork, UpperFloor,
};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::render::world::lids::StoodMass;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::area::automatic::{AutomaticPiece, LeftOut};
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::{
    LetsThrough, OpeningPasses, PropId, PropPlacement, Scatter, Strewn,
};
use crate::systems::area::sixteenth;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::terrain::TerrainId;
use crate::systems::build::mesh::BuiltModel;

/// A building of an area with all it is made of at hand: what its file leaves to its kind or to
/// the storey below said out.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidBuilding {
    pub building: BuildingId,
    #[serde(serialize_with = "serial::pos")]
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    /// How high its ground floor lies: the ground under its middle without.
    pub base: Option<Meters>,
    pub storeys: Vec<LaidStorey>,
    pub roof: Roof,
    pub roof_turns: u8,
    pub left_out: Vec<LeftOut>,
}

/// A storey of a building: its rooms, the walls inside them that part nothing, the doors and
/// windows set in the rooms' walls, and the flights that lead up from it to the storey above.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidStorey {
    pub rooms: Vec<LaidRoom>,
    pub partitions: Vec<BuildingPartition>,
    pub openings: Vec<LaidOpening>,
    pub flights: Vec<LaidFlight>,
}

/// A room: its outline, corner by corner, the floor it has in place of its building's, and the
/// sides of it that stand open, each by the corner it runs from.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidRoom {
    pub outline: Vec<Lattice>,
    pub floor: Option<FloorId>,
    pub open: Vec<u16>,
}

/// A door or a window set in a wall of a storey: in the side of `room` that runs from its
/// `side`th corner, its middle `along` that side from the corner and its foot `up` from the
/// floor.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidOpening {
    pub prop: PropId,
    pub room: u16,
    pub side: u16,
    pub along: LatticeSteps,
    pub up: Meters,
    pub passes: OpeningPasses,
}

/// A flight of steps up from a storey to the one above: from the middle of its `foot`, rising
/// the way it `rises` for as far as the storey's height takes its steps. The floor above stands
/// open over it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidFlight {
    pub steps: StepsOf,
    pub foot: Lattice,
    pub rises: RisesTo,
}

impl LaidBuilding {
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
                            format!("/storeys/{storey}/openings/{index}/when"),
                            opening.passes.when.as_ref()?,
                        ))
                    })
            })
            .collect()
    }

    /// What is wrong with the building by the files it names and the `climbs` standing in its
    /// area: an opening no wall is cut for, one that doesn't fit the wall it is set in, or a room
    /// no way leads to.
    pub fn check_made(
        &self,
        content: &Content,
        climbs: &[&Climb],
        pointer: &str,
        cx: &mut RowCheck,
    ) {
        let plan = BuildingPlan::of(content, self);
        for (storey, room) in plan.shut_rooms(climbs) {
            cx.flaw(
                format!("{pointer}/storeys/{storey}/rooms/{room}"),
                "a room no door leads to",
                "walls all round it, no door in them, and no stairs to it",
                "a door, a side that stands open, or stairs, while any door of its \
                 building stands open",
            );
        }
        for (storey, held) in self.storeys.iter().enumerate().skip(1) {
            for (room, held) in held.rooms.iter().enumerate() {
                if !plan.floor(held).is_slab() {
                    cx.error(
                        format!("{pointer}/storeys/{storey}/rooms/{room}"),
                        "a floor of ground above the ground",
                        held.floor.unwrap_or(plan.def.floor).path(content),
                        "a floor made of a material",
                    );
                }
            }
        }
        for (storey, held) in self.storeys.iter().enumerate() {
            for (index, partition) in held.partitions.iter().enumerate() {
                let at = format!("{pointer}/storeys/{storey}/partitions/{index}");
                let wall = partition.wall.unwrap_or(plan.def.inner);
                check_faced(content, wall, format!("{at}/wall"), cx);
                let middle = (partition.from.meters() + partition.to.meters()) / 2.0;
                let rooms = held.rooms.iter().map(LaidRoom::corners);
                if !rooms.into_iter().any(|room| outline::holds(&room, middle)) {
                    cx.error(
                        at,
                        "a partition in no room",
                        format!("{} to {}", partition.from, partition.to),
                        "a wall inside a room of its storey",
                    );
                }
            }
        }
        let body = climb::radius_of(content);
        for (storey, held) in self.storeys.iter().enumerate() {
            let planned = plan.flights(storey);
            for index in 0..held.flights.len() {
                let at = format!("{pointer}/storeys/{storey}/stairs/{index}");
                let Some(laid) = planned.iter().find(|laid| laid.index == index) else {
                    continue;
                };
                let rooms = |storey: usize| -> &[LaidRoom] {
                    self.storeys
                        .get(storey)
                        .map_or(&[], |storey| storey.rooms.as_slice())
                };
                let fits = |radius: Meters| {
                    let lead = climb::lead_of(radius).0;
                    let stands = |storey: usize, room: &LaidRoom, at: DVec2| {
                        room.stood_clear(at, plan.wall(storey).thick.0 + radius.0)
                    };
                    let foot = laid.foot - laid.way * lead;
                    // A corner of the flight on a wall's line lies in its room all the same.
                    let within = |room: &LaidRoom| {
                        stands(storey, room, foot)
                            && laid.footprint().iter().all(|corner| {
                                let corner = *corner + (laid.middle() - *corner) * PROBE;
                                outline::holds(&room.corners(), corner)
                            })
                    };
                    let top = laid.foot + laid.way * (laid.run + lead);
                    rooms(storey).iter().any(within)
                        && rooms(storey + 1)
                            .iter()
                            .any(|room| stands(storey + 1, room, top))
                };
                let took = format!("{:.2} m long and {:.2} m wide", laid.run, laid.width);
                if !fits(Meters(0.0)) {
                    cx.error(
                        at,
                        "stairs with no room for them",
                        format!(
                            "{took}, with {:.2} m to stand at each end",
                            climb::lead_of(Meters(0.0)).0
                        ),
                        "stairs inside the rooms of their storey that come up inside a room \
                         above, with room at their foot and their top to stand clear of the walls",
                    );
                } else if !fits(body) {
                    cx.flaw(
                        at,
                        "stairs the game's bodies are too wide for",
                        format!("{took}, for a body {:.2} m across", 2.0 * body.0),
                        "room at their foot and their top for the body of a new character to \
                         stand clear of the walls",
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
                        "a prop that goes into a wall",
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
                let (low, high) = carving.cut.outline.iter().fold(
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

    /// The patches its kind's dressing strews, each with the place of its dressing among the
    /// kind's: over the ground each names, `noon` the way the sun stands at noon under a sky
    /// that has one. Each is seeded from where the building stands, so it is strewn alike
    /// wherever it is read, and leaves out the pieces the building says are left out, each going
    /// to the patch whose prop it lies nearest.
    pub fn dressing(
        &self,
        content: &Content,
        noon: impl Fn() -> Option<Degrees>,
    ) -> Vec<(usize, Strewn)> {
        let plan = BuildingPlan::of(content, self);
        if plan.def.dressing.is_empty() || self.storeys.is_empty() {
            return Vec::new();
        }
        let shells = plan.shells(0);
        let face = plan.wall(0).thick.0 / 2.0;
        let sun = noon().map(|noon| {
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
                opening.passes.lets != LetsThrough::Sight
                    && outside(opening.on + opening.outward * PROBE)
            })
            .map(|opening| (opening.on, opening.outward))
            .collect();
        let mut strewn: Vec<(usize, Strewn)> = Vec::new();
        for (index, dressing) in plan.def.dressing.iter().enumerate() {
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
        let of_props = |gone: &&LeftOut| gone.piece == AutomaticPiece::Prop;
        for gone in self.left_out.iter().filter(of_props) {
            let nearest = strewn
                .iter_mut()
                .filter_map(|(_, patch)| Some((patch.nearest(gone.at())?, patch)))
                .min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0));
            if let Some((_, patch)) = nearest {
                patch.left_out.push(gone.at());
            }
        }
        strewn
    }

    /// What the `nth` patch of its `index`th dressing is seeded with: drawn from where the
    /// building stands, so two buildings of a kind are never strewn alike.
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
        building::placed(self.at, self.yaw, local)
    }

    /// Where a point of the area lies in the building's own metres.
    pub fn local(&self, at: Pos<Meters>) -> DVec2 {
        building::local(self.at, self.yaw, at)
    }

    /// The box round the rooms of all its storeys, where it stands in its area.
    pub fn bounds(&self) -> Rect<Meters> {
        let rooms = self.storeys.iter().flat_map(|storey| &storey.rooms);
        building::box_round(self.at, self.yaw, rooms.flat_map(|room| room.corners()))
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
    pub fn foot(&self, floored: HeightReads<'_>) -> Meters {
        self.base
            .unwrap_or_else(|| floored.height_at(self.middle()))
    }

    /// The terrain the floor of each room of its ground storey lays inside the room's outline.
    pub fn terrains(&self, content: &Content) -> Vec<(TerrainId, Vec<Pos<Meters>>)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| Some((plan.floor(room).terrain()?, self.placed(room))))
            .collect()
    }

    /// What a body stands on in each room of its ground storey floored with a slab, the
    /// building's ground floor lying `foot` high, and what a step on it sounds like.
    pub fn decks(&self, content: &Content, foot: Meters) -> Vec<(Deck, Option<SfxId>)> {
        let plan = BuildingPlan::of(content, self);
        self.ground_rooms()
            .filter_map(|room| {
                let slab = plan.floor(room).slab(content)?;
                Some((Deck::level(self.placed(room), foot), slab.footstep))
            })
            .collect()
    }

    /// The outline of what each stretch of the walls of its `storey`th storey stands on that
    /// stops whoever goes on foot, its partitions and its posts among them, none where a side
    /// stands open or an opening passes a body.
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
        let half = plan.def.posts.map_or(0.0, |posts| posts.thick.0 / 2.0);
        let posts = plan.posts(storey).into_iter().map(|at| {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(east, south)| at + DVec2::new(east, south) * half)
        });
        storey::standing(&plan, storey, OpeningPasses::bodies)
            .into_iter()
            .filter(|(is_outer, _)| if *is_outer { outer } else { inner }.stops_feet())
            .map(|(_, corners)| corners)
            .chain(partitions)
            .chain(posts)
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
                    let slab = plan.floor(room).slab(content);
                    (
                        UpperFloor {
                            storey: Storey(storey as u8),
                            outline: self.placed(room),
                            height,
                            wells: wells.clone(),
                            under: Some(index),
                        },
                        slab.and_then(|slab| slab.footstep),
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
                            climbed: flight.climbed,
                            rise: flight.look.rise(),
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
                        passes.lines() || passes.lines_when().is_some()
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
                                opening.passes.lines_when()?.clone(),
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
                        let when = opening.passes.bodies_when()?.clone();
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

    fn ground_rooms(&self) -> impl Iterator<Item = &LaidRoom> {
        self.storeys
            .first()
            .into_iter()
            .flat_map(|storey| &storey.rooms)
    }

    /// The outline of `room` where the building stands.
    fn placed(&self, room: &LaidRoom) -> Vec<Pos<Meters>> {
        room.corners()
            .into_iter()
            .map(|corner| self.place(corner))
            .collect()
    }

    /// Every material the building is drawn in.
    fn materials(&self, content: &Content) -> Vec<MaterialId> {
        let def = self.building.get(content);
        let floors: Vec<FloorId> = self
            .storeys
            .iter()
            .flat_map(|storey| &storey.rooms)
            .filter_map(|room| room.floor)
            .chain([def.floor])
            .collect();
        let walls: Vec<WallId> = def
            .walls
            .iter()
            .copied()
            .chain([def.inner])
            .chain(
                self.storeys
                    .iter()
                    .flat_map(|storey| &storey.partitions)
                    .filter_map(|partition| partition.wall),
            )
            .chain(floors.iter().filter_map(|floor| floor.get(content).edge))
            .chain(self.roof.gable)
            .collect();
        let steps = self
            .storeys
            .iter()
            .flat_map(|storey| &storey.flights)
            .filter_map(|flight| match flight.steps.made_of {
                MadeOf::Material(material) => Some(material),
                MadeOf::Prop(_) => None,
            });
        walls
            .iter()
            .flat_map(|wall| wall.get(content).materials())
            .chain(
                floors
                    .iter()
                    .flat_map(|floor| floor.get(content).materials()),
            )
            .chain(self.roof.materials())
            .chain(steps)
            .chain(def.posts.map(|posts| posts.material))
            .collect()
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
        let lengths = (0..self.storeys.len())
            .flat_map(|storey| {
                let low = plan.level(storey);
                let rise = plan.level(storey + 1) - low;
                plan.flights(storey).into_iter().filter_map(move |flight| {
                    flight.lengths(rise).map(|props| (storey, low, props))
                })
            })
            .flat_map(|(storey, low, lengths)| {
                let ground = &ground;
                lengths.into_iter().map(move |length| {
                    let at = self.place(length.at);
                    let placed = PropPlacement {
                        prop: length.piece,
                        at,
                        yaw: Degrees((length.yaw.0 + self.yaw.0).rem_euclid(360.0)),
                        scale: 1.0,
                        rise: Meters(foot.0 + low + length.up - ground(at).0),
                    };
                    (Housed::on(index, storey as u8), placed)
                })
            })
            .collect();
        StoodBuilding {
            pieces,
            openings,
            lengths,
        }
    }
}

/// How far below its wall's foot an opening's outline may reach: a threshold let into the floor.
const FITS_WITHIN: f64 = 0.05;

impl LaidRoom {
    /// A room within `outline`, walled all round and floored as its building is.
    pub fn of(outline: Vec<Lattice>) -> LaidRoom {
        LaidRoom {
            outline,
            floor: None,
            open: Vec::new(),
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

    /// 1 for a room drawn going round to the left, so that what lies outside a side of it lies to
    /// the side's right, and -1 for one drawn the other way.
    fn turns(&self) -> f64 {
        if outline::area(&self.corners()) > 0.0 {
            1.0
        } else {
            -1.0
        }
    }

    /// The ends of the side that runs from the `side`th corner.
    fn side(&self, side: u16) -> Option<(DVec2, DVec2)> {
        let from = self.outline.get(usize::from(side))?;
        let to = self.outline[(usize::from(side) + 1) % self.outline.len()];
        Some((from.meters(), to.meters()))
    }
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
#[derive(PartialEq)]
pub struct StoodBuilding {
    pub pieces: Vec<BuiltPiece>,
    pub openings: Vec<StoodOpening>,
    /// The lengths of its ladders, each with the storey it leads up from.
    pub lengths: Vec<(Housed, PropPlacement)>,
}

/// A prop set in a building's wall where it stands, with the storey whose wall it is set in and
/// what passes through it.
#[derive(PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltPiece {
    pub shape: Arc<BuiltShape>,
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    pub foot: Meters,
    pub housed: Housed,
}

impl BuiltPiece {
    /// The ground under the box it fills.
    pub fn ground(&self) -> Rect<Meters> {
        let (low, high) = (self.shape.low.as_dvec3(), self.shape.high.as_dvec3());
        let corners = [
            (low.x, low.z),
            (high.x, low.z),
            (high.x, high.z),
            (low.x, high.z),
        ];
        building::box_round(self.at, self.yaw, corners.into_iter().map(DVec2::from))
    }

    /// Whether `other` is built alike, on the same spot.
    pub fn stands_as(&self, other: &BuiltPiece) -> bool {
        (Arc::ptr_eq(&self.shape, &other.shape) || self.shape == other.shape)
            && self.at == other.at
            && self.yaw == other.yaw
            && self.foot == other.foot
    }

    /// What of it stands solid on the ground, where it stands.
    pub fn masses(&self, content: &Content) -> Vec<StoodMass> {
        let stood = |mass: BuiltMass| StoodMass {
            rings: (mass.rings.into_iter())
                .map(|ring| {
                    let corners = ring.into_iter();
                    let placed = corners.map(|at| building::placed(self.at, self.yaw, at));
                    placed.collect()
                })
                .collect(),
            low: Meters(self.foot.0 + f64::from(mass.low)),
            high: Meters(self.foot.0 + f64::from(mass.high)),
        };
        self.shape.masses(content).into_iter().map(stood).collect()
    }
}

/// Something solid of a built shape, in the shape's own space: how low and how high it reaches, on
/// the ground an odd number of `rings` go round.
pub(super) struct BuiltMass {
    pub rings: Vec<Vec<DVec2>>,
    pub low: f32,
    pub high: f32,
}

/// What tells a built shape from every other: a hash of all it is built from, the same for the
/// same building of the same kinds wherever it stands and on whatever machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BuiltKey(pub [u8; blake3::OUT_LEN]);

impl BuiltKey {
    /// What tells a model of the shape whose parts name `materials` by their ids, which the key
    /// itself, going by what the files call them, is the same whichever they are.
    pub fn drawn_in(self, materials: impl Iterator<Item = MaterialId>) -> BuiltKey {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.0);
        for material in materials {
            hasher.update(&material.raw().to_le_bytes());
        }
        BuiltKey(*hasher.finalize().as_bytes())
    }

    /// The key's first half, which tells shapes apart as well as all of it does.
    pub fn short(self) -> u128 {
        let (half, _) = self.0.split_at(size_of::<u128>());
        u128::from_le_bytes(half.try_into().expect("a half of the key's bytes"))
    }
}

/// Something the engine builds, in a space of its own: a storey of a building or its roof, or
/// what is built where it is laid on an area.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltShape {
    pub key: BuiltKey,
    pub(super) of: BuiltOf,
    /// The box it fills, east, up and south of where it stands.
    pub low: Vec3,
    pub high: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum BuiltOf {
    /// One of a building's storeys, or after them its roof.
    Building {
        building: Arc<LaidBuilding>,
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

    /// Every material the shape is drawn in.
    pub fn materials(&self, content: &Content) -> Vec<MaterialId> {
        match &self.of {
            BuiltOf::Building { building, .. } => building.materials(content),
            BuiltOf::Laid(shape) => shape.materials(),
        }
    }

    /// What of the shape stands solid on the ground: a building's ground storey over all the ground
    /// it is built on, and the walls and posts of what is laid.
    fn masses(&self, content: &Content) -> Vec<BuiltMass> {
        match &self.of {
            BuiltOf::Building { building, piece: 0 } => {
                let plan = BuildingPlan::of(content, building);
                let out = storey::reach(&plan, 0);
                (plan.shells(0).into_iter())
                    .map(|shell| {
                        let mut rings = vec![outline::moved_in(&shell.outer, -out)];
                        rings.extend(shell.yards);
                        BuiltMass {
                            rings,
                            low: self.low.y,
                            high: self.high.y,
                        }
                    })
                    .collect()
            }
            BuiltOf::Building { .. } => Vec::new(),
            BuiltOf::Laid(shape) => shape.masses(),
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

/// A flight of a storey as it is built: from the middle of its `foot` along `way` for `run`,
/// `width` across, in `treads` treads where it is of steps the engine builds.
#[derive(Clone, Debug)]
pub(super) struct PlannedFlight {
    /// Its place among the flights of its storey.
    pub index: usize,
    pub look: StepsLook,
    pub climbed: Option<Climbed>,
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

    /// The lengths of a prop it is made of up a rise of `rise`, one over the other: none for steps
    /// the engine builds.
    fn lengths(&self, rise: f64) -> Option<Vec<PlannedLength>> {
        let StepsLook::Lengths { piece, every } = self.look else {
            return None;
        };
        let up = climb::lengths(rise, every);
        Some(
            up.map(|(up, share)| PlannedLength {
                piece,
                at: self.foot + self.way * (self.run * share),
                yaw: climb::yaw_up(Offset::new(self.way.x, self.way.y)),
                up,
            })
            .collect(),
        )
    }
}

/// One length of a ladder, in its building's metres, `up` over the floor it leads up from.
struct PlannedLength {
    piece: PropId,
    at: DVec2,
    yaw: Degrees,
    up: f64,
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
    pub building: &'a LaidBuilding,
    pub def: &'a BuildingDef,
}

impl<'a> BuildingPlan<'a> {
    pub fn of(content: &'a Content, building: &'a LaidBuilding) -> BuildingPlan<'a> {
        BuildingPlan {
            content,
            building,
            def: building.building.get(content),
        }
    }

    pub fn storeys(&self) -> usize {
        self.building.storeys.len()
    }

    /// The outer wall of a storey.
    pub fn wall(&self, storey: usize) -> &'a WallDef {
        let walls = &self.def.walls;
        let wall = walls.get(storey).or(walls.last());
        // A building read with no walls of its own is refused only once all of it is looked over.
        wall.unwrap_or(&self.def.inner).get(self.content)
    }

    pub fn inner(&self) -> &'a WallDef {
        self.def.inner.get(self.content)
    }

    pub fn floor(&self, room: &LaidRoom) -> &'a FloorDef {
        room.floor.unwrap_or(self.def.floor).get(self.content)
    }

    /// How a wall is faced inside: as the walls between its rooms are.
    pub fn inside(&self) -> Option<(MaterialId, f32)> {
        let faced = self.inner().faced(self.content)?;
        Some((faced.material, faced.tile.0 as f32))
    }

    /// How the building's roof is set over what it covers.
    pub fn roofing(&self) -> roof::Roofing {
        let roof = &self.building.roof;
        roof::Roofing {
            roof: roof.look(self.content),
            height: roof.height.map(|height| height.0),
            turns: self.building.roof_turns,
            gable: roof
                .gable
                .and_then(|gable| gable.get(self.content).built(self.content)),
            inside: self.inside(),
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
                wall: partition.wall.unwrap_or(self.def.inner).get(self.content),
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
                if opening.passes.lets != LetsThrough::Sight {
                    links.push(across(opening.on, opening.outward));
                }
                entered |= opening.passes.lets == LetsThrough::Open;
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

    /// The flights that rise from a storey, each with its place among the storey's.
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
                let look = flight.steps.look(self.content)?;
                let (treads, run) = match look {
                    StepsLook::Built { rise, going, .. } => StepsOf::flight_of(rise, going, height),
                    StepsLook::Lengths { .. } => (0, Lattice::STEP.0),
                };
                Some(PlannedFlight {
                    index,
                    look,
                    climbed: flight.steps.climbed.clone(),
                    foot: flight.foot.meters(),
                    way: flight.rises.way(),
                    run,
                    width: flight.steps.width?.0,
                    treads,
                })
            })
            .collect()
    }

    /// Where the posts of a storey stand, in the building's metres: one at each corner of every
    /// side that stands open to the outside and more along it no farther apart than its kind says,
    /// but where a wall holds the corner.
    pub fn posts(&self, storey: usize) -> Vec<DVec2> {
        let (Some(posts), Some(held)) = (self.def.posts, self.building.storeys.get(storey)) else {
            return Vec::new();
        };
        let half = posts.thick.0 / 2.0;
        let within = |at: DVec2| {
            held.rooms
                .iter()
                .any(|room| outline::holds(&room.corners(), at))
        };
        let mut stood = Vec::new();
        for room in &held.rooms {
            let count = room.outline.len();
            let turns = room.turns();
            for &side in &room.open {
                let Some((from, to)) = room.side(side) else {
                    continue;
                };
                let Some(way) = (to - from).try_normalize() else {
                    continue;
                };
                let outward = outline::outward(way) * turns;
                if within((from + to) / 2.0 + outward * PROBE) {
                    continue;
                }
                let before = ((usize::from(side) + count - 1) % count) as u16;
                let length = (to - from).length();
                let steps = (length / posts.apart.0).ceil().max(1.0) as usize;
                // A corner's post is the next side's first, and none stands where a wall holds
                // the side before.
                let first = usize::from(!room.open.contains(&before));
                stood.extend((first..steps).map(|step| {
                    let along = (length * step as f64 / steps as f64).max(half);
                    from + way * along - outward * half
                }));
            }
        }
        stood
    }

    /// The shells the rooms of a storey make, none past the last.
    pub fn shells(&self, storey: usize) -> Vec<Shell> {
        self.building
            .storeys
            .get(storey)
            .map_or_else(Vec::new, |storey| {
                let rooms: Vec<Vec<DVec2>> = storey.rooms.iter().map(LaidRoom::corners).collect();
                outline::joined(&rooms)
            })
    }

    /// The doors and windows set in the walls of a storey: those the building sets, then the
    /// kind's windows along what is left of its outer walls.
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
                let outward = outline::outward(way) * room.turns();
                let on = from + way * set.along.meters();
                let set_in = if outside(on + outward * PROBE) {
                    (outer_thick / 2.0, self.wall(storey))
                } else {
                    (0.0, self.inner())
                };
                let mut opening = self.opening(set.prop, (on, outward), set_in, set.up.0)?;
                opening.passes = set.passes.clone();
                Some(opening)
            })
            .collect();
        if let Some(windows) = self
            .def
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
                        let count = (length / windows.apart.0).floor() as usize;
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
        let mirror = match carving.cut.through {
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
            passes: carving.passes(),
            through: carving.cut.through,
            outline: carving
                .cut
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
                .edge
                .filter(|_| piece == 0)
                .map_or(0.0, |edge| edge.get(self.content).height.0);
            floor.depth().0.max(footing)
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
                &self.building.roof,
                self.building.roof_turns,
            )));
            write(serde_json::to_string(self.def));
            write(serde_json::to_string(self.inner()));
            if let Some(gable) = self.building.roof.gable {
                write(serde_json::to_string(gable.get(self.content)));
            }
            for storey in 0..self.storeys() {
                write(serde_json::to_string(self.wall(storey)));
                let partitions = &self.building.storeys[storey].partitions;
                for wall in partitions.iter().filter_map(|partition| partition.wall) {
                    write(serde_json::to_string(wall.get(self.content)));
                }
                for room in &self.building.storeys[storey].rooms {
                    let floor = self.floor(room);
                    write(serde_json::to_string(floor));
                    if let Some(edge) = floor.edge {
                        write(serde_json::to_string(edge.get(self.content)));
                    }
                }
                for opening in self.openings(storey) {
                    write(Ok(format!("{:?}", opening.outline)));
                }
            }
            for material in self.building.materials(self.content) {
                let material = material.get(self.content);
                write(serde_json::to_string(&(material.tile, material.rolled)));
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
/// of its kind's floor.
impl LaysGroundwork for LaidBuilding {
    fn groundwork(&self, content: &Content, floored: HeightReads<'_>) -> Vec<Groundwork> {
        let plan = BuildingPlan::of(content, self);
        let height = self.foot(floored);
        let skirt = plan.def.floor.get(content).skirt;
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
