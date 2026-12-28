//! What an area holds over its ground: the floors of the storeys above it, the climbs that lead
//! between them and across what parts the ground, and its buildings as a line of reach and a
//! view from inside meet them. The ground and what lies on it are storey 0; a storey above it is
//! only where a floor was laid.

use bevy::math::DVec2;

use super::Area;
use super::laid_things::StoodFloor;
use super::sky::{SkyCondition, SkyOver};
use super::stood_things::BuildingOrder;
use crate::core::audio::playback::{Hush, HushedRooms, SfxId};
use crate::core::content::Content;
use crate::core::geometry::{TurnedBox, inside_outline};
use crate::core::ground::{ClimbLine, TileKey, UpperFloor};
use crate::core::math::{Pos, Rect};
use crate::core::render::SeenInside;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::build::laid::LaidLine;
use crate::systems::build::{
    BuildingId, Climbed, LaidBuilding, LaidClimb, LaidOn, StoreySight, TimedDoor, WallCrest,
    WallGap, WallRun, WallStops,
};

/// One end of a line of reach: where what reaches or is reached for stands, and how high over
/// what it stands on the line ends there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachEnd {
    pub at: StoreyPos,
    pub over: Meters,
}

/// A climb of an area: the line a body goes up it by, and how it goes up it.
/// The way through a door that stands open only under a condition of the sky is one too, which
/// lies level through the wall the door is set in.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaClimb {
    pub line: ClimbLine,
    pub kind: AreaClimbKind,
    /// The ground its line lies over.
    pub bounds: Rect<Meters>,
}

/// What a climb of an area is.
#[derive(Clone, Debug, PartialEq)]
pub enum AreaClimbKind {
    /// Steps, a ladder, a vine: climbed as it says, or without that walked as a floor is.
    Made(Option<Climbed>),
    /// The way through a door, taken only while the sky holds its condition.
    Door(SkyCondition),
}

impl AreaClimb {
    pub(super) fn going_up(laid: &LaidClimb) -> AreaClimb {
        AreaClimb {
            line: laid.line,
            kind: AreaClimbKind::Made(laid.climbed.clone()),
            bounds: laid.line.covers(),
        }
    }

    pub(super) fn through(door: TimedDoor) -> AreaClimb {
        AreaClimb {
            bounds: door.line.covers(),
            line: door.line,
            kind: AreaClimbKind::Door(door.when),
        }
    }

    /// How it is climbed: none where it is walked as a floor is.
    pub fn climbed(&self) -> Option<&Climbed> {
        match &self.kind {
            AreaClimbKind::Made(climbed) => climbed.as_ref(),
            AreaClimbKind::Door(_) => None,
        }
    }

    /// Whether it is the way through a door the sky of `sky` keeps shut.
    pub fn shut(&self, sky: SkyOver) -> bool {
        match &self.kind {
            AreaClimbKind::Made(_) => false,
            AreaClimbKind::Door(when) => !sky.holds(when),
        }
    }

    /// Whether it is walked as a floor is, rather than climbed.
    pub fn walked(&self) -> bool {
        self.climbed().is_none()
    }

    /// The share of its pace over the ground a body going along the climb makes at `at`: all
    /// of it where it is walked and on the level ends, and on the rise of one climbed what the
    /// climb keeps of it, less the steeper it rises.
    pub fn pace_at(&self, at: Pos<Meters>) -> f64 {
        match self.climbed() {
            Some(climbed) if self.line.rising_at(at) => {
                f64::from(climbed.pace) * self.line.ground_share(at)
            }
            _ => 1.0,
        }
    }

    /// How far a body at `at` heading along the climb for `to` goes on at the pace it makes
    /// where it stands: to where the rise begins or ends, or for as far as it likes past both.
    pub fn level_ahead(&self, at: Pos<Meters>, to: Pos<Meters>) -> Meters {
        let line = &self.line;
        let (from, to) = (line.along(at), line.along(to));
        let turns = [line.lead.0, line.run().0 - line.lead.0];
        let ahead = turns
            .into_iter()
            .map(|turn| if to > from { turn - from } else { from - turn })
            .filter(|ahead| *ahead > 0.0)
            .fold(f64::MAX, f64::min);
        Meters(ahead.max(SHORTEST_STRETCH))
    }

    /// What going all of it costs, in metres walked at one's pace.
    pub fn cost(&self) -> f64 {
        self.cost_between(self.line.foot.at, self.line.top.at)
    }

    /// What going along it from the point of it nearest `from` to the one nearest `to` costs,
    /// in metres walked at one's pace.
    pub fn cost_between(&self, from: Pos<Meters>, to: Pos<Meters>) -> f64 {
        let line = &self.line;
        let (from, to) = (line.along(from), line.along(to));
        let (low, high) = (from.min(to), from.max(to));
        let Some(climbed) = self.climbed() else {
            return high - low;
        };
        let risen = (high.min(line.run().0 - line.lead.0) - low.max(line.lead.0)).max(0.0);
        let steepness = line.climbed().0 / line.rising().max(f64::EPSILON);
        (high - low - risen) + risen * steepness / f64::from(climbed.pace).max(f64::EPSILON)
    }
}

/// The least a body goes along a climb at one pace: what it oversteps where the rise begins by,
/// rather than creep up on it.
const SHORTEST_STRETCH: f64 = 1e-4;

/// A building of an area as what is asked of it while the game plays meets it.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaBuilding {
    /// Its place among the area's buildings.
    pub number: u32,
    pub building: BuildingId,
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    /// The box round its rooms, in its own metres east and south of where it stands.
    pub low: DVec2,
    pub high: DVec2,
    /// The ground its rooms stand over.
    pub bounds: Rect<Meters>,
    pub storeys: Vec<StoreySight>,
}

impl AreaBuilding {
    /// `building`, the `number`th of its area's, its ground floor lying `foot` high.
    pub(super) fn standing(
        content: &Content,
        (number, building): (u32, &LaidBuilding),
        foot: Meters,
    ) -> AreaBuilding {
        let storeys = building.sight(content, foot);
        let corners = building
            .storeys
            .iter()
            .flat_map(|storey| &storey.rooms)
            .flat_map(|room| room.outline.iter().map(|corner| corner.meters()));
        let (low, high) = corners.fold(
            (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
            |(low, high), corner| (low.min(corner), high.max(corner)),
        );
        AreaBuilding {
            number,
            building: building.building,
            at: building.at,
            yaw: building.yaw,
            low,
            high,
            bounds: Rect::from_points(
                storeys
                    .iter()
                    .flat_map(|storey| storey.rooms.iter().flatten().copied()),
            ),
            storeys,
        }
    }

    /// Whether a wall, a floor or the roof of the building stands in the straight line between
    /// two points, each so high, under the sky of `sky`.
    fn blocks(&self, from: (Pos<Meters>, f64), to: (Pos<Meters>, f64), sky: SkyOver) -> bool {
        let at = |share: f64| from.0.lerp(to.0, share);
        self.storeys.iter().any(|storey| {
            let walled = within(from.1, to.1, (storey.low.0, storey.high.0)).is_some_and(
                |(enters, leaves)| {
                    let (enters, leaves) = (at(enters), at(leaves));
                    let crossed =
                        |wall: &[Pos<Meters>; 2]| crosses((enters, leaves), (wall[0], wall[1]));
                    storey.walls.iter().any(crossed)
                        || storey
                            .doors
                            .iter()
                            .any(|(door, when)| crossed(door) && !sky.holds(when))
                },
            );
            let ceiled = crossing(from.1, to.1, storey.high.0).is_some_and(|share| {
                let through = at(share);
                storey
                    .rooms
                    .iter()
                    .any(|room| inside_outline(room, through))
                    && !storey
                        .wells
                        .iter()
                        .any(|well| inside_outline(well, through))
            });
            walled || ceiled
        })
    }
}

/// A stretch of a wall standing by itself that stops everything, as a line of reach meets it:
/// from one end to the other, its top so high at each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SightWall {
    pub ends: [Pos<Meters>; 2],
    pub tops: [f64; 2],
}

/// The stretches of the wall `run` stands on `on`, open along each of `gaps`, as a line of
/// reach meets them: none of a wall that stops less than everything.
pub(super) fn sight_walls(on: &LaidOn, run: &WallRun, gaps: &[WallGap]) -> Vec<SightWall> {
    let def = run.wall.get(on.content);
    if def.stops != WallStops::Everything {
        return Vec::new();
    }
    let line = LaidLine::of(&run.points);
    let level = on.ground(line.at(0.0).0);
    let top = |at: Pos<Meters>| {
        def.height.0
            + match def.top {
                WallCrest::FollowsGround => on.ground(at),
                WallCrest::Level => level,
            }
    };
    let mut open: Vec<(f64, f64)> = gaps.iter().map(|gap| (gap.from, gap.to)).collect();
    open.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut standing = Vec::new();
    let mut reached = 0.0;
    for (from, to) in open {
        if from > reached {
            standing.push((reached, from));
        }
        reached = f64::max(reached, to);
    }
    if line.length() > reached {
        standing.push((reached, line.length()));
    }
    standing
        .into_iter()
        .flat_map(|(from, to)| {
            line.stretch(from, to)
                .windows(2)
                .map(|ends| SightWall {
                    ends: [ends[0], ends[1]],
                    tops: [top(ends[0]), top(ends[1])],
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

impl Area {
    /// Whether the area holds nothing over its ground: no building, no floor, no climb and no
    /// wall that shuts a line of reach. Every reach in it is then over the ground alone.
    pub fn nothing_over_ground(&self) -> bool {
        self.shuts_no_line() && !self.parts.any::<AreaClimb>()
    }

    /// Whether nothing the area holds stands in any line of reach: no building, no floor over
    /// the ground and no wall that stops everything.
    pub(super) fn shuts_no_line(&self) -> bool {
        let parts = &self.parts;
        !(parts.any::<AreaBuilding>() || parts.any::<SightWall>() || parts.any::<StoodFloor>())
    }

    /// Whether anything of `storey` lies at `at` to stand on: the ground's storey lies
    /// everywhere, one above it only where one of its floors does.
    pub fn floored(&self, at: Pos<Meters>, storey: Storey) -> bool {
        storey.is_ground() || self.stood_on().floor_round(at, storey).is_some()
    }

    /// The highest a body steps up or down between two places it stands: as high as the
    /// steepest ground that walks rises between two of the ground's samples.
    pub fn step(&self) -> Meters {
        Meters(TileKey::spacing(0).0 * f64::from(self.max_slope.0).to_radians().tan())
    }

    /// The building whose rooms of `storey` hold `at`, with its place among the area's.
    pub fn building_at(&self, at: Pos<Meters>, storey: Storey) -> Option<(u32, &AreaBuilding)> {
        let over = self.parts.near::<AreaBuilding>(Rect::from_points([at]));
        let holds = |building: &AreaBuilding| {
            let held = building.storeys.get(storey.index());
            held.is_some_and(|held| held.rooms.iter().any(|room| inside_outline(room, at)))
        };
        over.into_iter()
            .map(|(_, building)| (building.number, building))
            .find(|(_, building)| holds(building))
    }

    /// The building whoever stands at `at` stands inside, as far as their picture shows it:
    /// none for one under the open sky.
    pub fn seen_inside(&self, at: StoreyPos) -> Option<SeenInside> {
        let (index, building) = self.building_at(at.pos, at.storey)?;
        Some(SeenInside {
            building: index,
            storey: at.storey,
            rooms: TurnedBox {
                at: building.at,
                yaw: building.yaw.radians(),
                low: building.low,
                high: building.high,
            },
            ceiling: building.storeys.get(at.storey.index())?.high,
        })
    }

    /// What a listener `inside` a building of the area hears hushed: what sounds from outside
    /// its rooms, as far as its kind says. Nothing under the open sky.
    pub fn hush(&self, content: &Content, inside: Option<SeenInside>) -> Hush {
        Hush(inside.and_then(|inside| {
            let building = self.building(inside.building)?.building;
            Some(HushedRooms {
                rooms: inside.rooms,
                heard: (building.get(content).indoors).map_or(1.0, |indoors| indoors.heard),
            })
        }))
    }

    /// The `index`th of the area's buildings.
    pub fn building(&self, index: u32) -> Option<&AreaBuilding> {
        let order = self.parts.setting::<BuildingOrder>();
        let key = order.0.get(index as usize)?;
        self.parts.brought::<AreaBuilding>(*key).first()
    }

    /// Whether something built lies over the ground at `at`: the storeys or the roof of a
    /// building, or a floor laid over the ground by itself.
    pub fn covered(&self, at: Pos<Meters>) -> bool {
        self.built_over(at).is_some()
    }

    /// How high the top of what is built over the ground at `at` lies: the eaves of the
    /// building whose rooms lie there, or the highest floor laid over the ground. None under
    /// the open sky.
    pub fn built_over(&self, at: Pos<Meters>) -> Option<Meters> {
        if self.nothing_over_ground() {
            return None;
        }
        let roofed = self
            .building_at(at, Storey::GROUND)
            .and_then(|(_, building)| building.storeys.last().map(|top| top.high));
        let floored = self
            .stood_on()
            .floors_within(Rect::from_points([at]))
            .filter(|floor| floor.holds(at))
            .map(|floor| floor.height);
        roofed
            .into_iter()
            .chain(floored)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Whether nothing built stands in the straight line between two points, each as high over
    /// the sea as it says: no wall that stops everything, no floor and no roof. A window, an
    /// open door, the open side of a room and a stairwell let the line through, and so does
    /// whatever stops only those on foot. A door that stands open only under a condition of the
    /// sky lets it through while the sky of `sky` holds the condition.
    pub fn clear_line(
        &self,
        from: (Pos<Meters>, Meters),
        to: (Pos<Meters>, Meters),
        sky: SkyOver,
    ) -> bool {
        if self.shuts_no_line() {
            return true;
        }
        let (from, to) = ((from.0, from.1.0), (to.0, to.1.0));
        let over = Rect::from_points([from.0, to.0]);
        let at = |share: f64| from.0.lerp(to.0, share);
        let buildings = self.parts.near::<AreaBuilding>(over);
        let built = (buildings.iter()).any(|(_, building)| building.blocks(from, to, sky));
        let floored = || {
            self.stood_on()
                .floors_within(over)
                .filter(|floor| floor.under.is_none())
                .any(|floor| {
                    crossing(from.1, to.1, floor.height.0)
                        .is_some_and(|share| floor.holds(at(share)))
                })
        };
        let walled = || {
            let walls = self.parts.near::<SightWall>(over);
            walls.into_iter().any(|(_, wall)| {
                met((from.0, to.0), (wall.ends[0], wall.ends[1])).is_some_and(|(along, across)| {
                    let line = from.1 + (to.1 - from.1) * along;
                    let top = wall.tops[0] + (wall.tops[1] - wall.tops[0]) * across;
                    line < top
                })
            })
        };
        !(built || floored() || walled())
    }

    /// What a step on the floor of `storey` at `at` sounds like, where one lies there and says.
    pub(super) fn floor_footstep(&self, at: Pos<Meters>, storey: Storey) -> Option<&SfxId> {
        let laid = self.parts.near::<StoodFloor>(Rect::from_points([at]));
        let mut laid = laid.into_iter().map(|(_, stood)| stood);
        let under = laid.find(|stood| stood.floor.storey == storey && stood.floor.holds(at));
        under?.footstep.as_ref()
    }
}

/// The shares of the way from a height of `from` to one of `to` between which the way lies
/// within `band`: none when it never does.
fn within(from: f64, to: f64, (low, high): (f64, f64)) -> Option<(f64, f64)> {
    if from == to {
        return (low..=high).contains(&from).then_some((0.0, 1.0));
    }
    let (a, b) = ((low - from) / (to - from), (high - from) / (to - from));
    let (enters, leaves) = (a.min(b).max(0.0), a.max(b).min(1.0));
    (enters <= leaves).then_some((enters, leaves))
}

/// The share of the way from a height of `from` to one of `to` at which the way passes
/// `height`: none when it never does.
fn crossing(from: f64, to: f64, height: f64) -> Option<f64> {
    ((from < height) != (to < height)).then(|| (height - from) / (to - from))
}

/// Whether two stretches cross or touch.
fn crosses(a: (Pos<Meters>, Pos<Meters>), b: (Pos<Meters>, Pos<Meters>)) -> bool {
    met(a, b).is_some()
}

/// How far along each of two stretches they meet, as a share of each: none when they don't.
fn met(a: (Pos<Meters>, Pos<Meters>), b: (Pos<Meters>, Pos<Meters>)) -> Option<(f64, f64)> {
    let (along, across) = (a.1 - a.0, b.1 - b.0);
    let turn = along.cross(across);
    if turn.abs() <= f64::EPSILON {
        return None;
    }
    let off = b.0 - a.0;
    let (on_a, on_b) = (off.cross(across) / turn, off.cross(along) / turn);
    ((0.0..=1.0).contains(&on_a) && (0.0..=1.0).contains(&on_b)).then_some((on_a, on_b))
}

/// The stretches of the edge of the floor `held` that none of `others` of its storey lies beside.
pub(super) fn open_edges(others: &[&UpperFloor], held: &UpperFloor) -> Vec<[Pos<Meters>; 2]> {
    let count = held.outline.len();
    let mut open = Vec::new();
    for at in 0..count {
        let (from, to) = (held.outline[at], held.outline[(at + 1) % count]);
        let length = from.distance_to(to);
        if length <= ON_AN_EDGE {
            continue;
        }
        let way = (to - from) / length;
        let on_line = |point: Pos<Meters>| (point - from).cross(way).abs() <= ON_AN_EDGE;
        let mut beside: Vec<(f64, f64)> = others
            .iter()
            .filter(|lying| lying.storey == held.storey)
            .flat_map(|lying| {
                let corners = lying.outline.len();
                (0..corners).filter_map(move |edge| {
                    let (a, b) = (lying.outline[edge], lying.outline[(edge + 1) % corners]);
                    (on_line(a) && on_line(b)).then(|| {
                        let (start, end) = ((a - from).dot(way), (b - from).dot(way));
                        (start.min(end).max(0.0), start.max(end).min(length))
                    })
                })
            })
            .filter(|(start, end)| end - start > ON_AN_EDGE)
            .collect();
        beside.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reached = 0.0;
        for (start, end) in beside {
            if start - reached > ON_AN_EDGE {
                open.push([from + way * reached, from + way * start]);
            }
            reached = f64::max(reached, end);
        }
        if length - reached > ON_AN_EDGE {
            open.push([from + way * reached, to]);
        }
    }
    open
}

/// How near an edge a point lies to count as on it.
const ON_AN_EDGE: f64 = 1e-3;
