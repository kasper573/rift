//! What an area holds over its ground: the floors of the storeys above it, the climbs that lead
//! between them and across what parts the ground, and its buildings as a line of reach and a
//! view from inside meet them. The ground and what lies on it are storey 0; a storey above it is
//! only where a floor was laid.

use bevy::math::DVec2;

use super::Area;
use super::sky::{SkyCondition, SkyOver};
use crate::core::audio::playback::{Hush, HushedRooms, SfxId};
use crate::core::content::Content;
use crate::core::geometry::{TurnedBox, inside_outline};
use crate::core::ground::{ClimbLine, StoodOn, TileKey, UpperFloor};
use crate::core::math::{Pos, Rect};
use crate::core::render::SeenInside;
use crate::core::spatial::SpatialIndex;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::build::laid::LaidLine;
use crate::systems::build::{
    Building, BuildingStyleId, ClimbId, LaidClimb, LaidOn, StoreySight, TimedDoor, WallCrest,
    WallGap, WallRun, WallStops,
};

/// One end of a line of reach: where what reaches or is reached for stands, and how high over
/// what it stands on the line ends there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachEnd {
    pub at: StoreyPos,
    pub over: Meters,
}

/// A climb of an area: the line a body goes up it by, and what its kind makes of going up it.
/// The way through a door that stands open only under a condition of the sky is one too, which
/// lies level through the wall the door is set in.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaClimb {
    pub line: ClimbLine,
    pub kind: AreaClimbKind,
    /// The share of its pace a body keeps on its rise where it is climbed, none where it is
    /// walked as a floor is.
    pub climbed: Option<f32>,
    /// The ground its line lies over.
    pub bounds: Rect<Meters>,
}

/// What a climb of an area is.
#[derive(Clone, Debug, PartialEq)]
pub enum AreaClimbKind {
    /// A climb of a kind the game makes: steps, a ladder, a vine.
    Made(ClimbId),
    /// The way through a door, taken only while the sky holds its condition.
    Door(SkyCondition),
}

impl AreaClimb {
    fn of(content: &Content, laid: &LaidClimb) -> AreaClimb {
        let def = laid.climb.get(content);
        AreaClimb {
            line: laid.line,
            kind: AreaClimbKind::Made(laid.climb),
            climbed: def.climbed_pace(),
            bounds: bounds_of(&laid.line),
        }
    }

    fn through(door: TimedDoor) -> AreaClimb {
        AreaClimb {
            bounds: bounds_of(&door.line),
            line: door.line,
            kind: AreaClimbKind::Door(door.when),
            climbed: None,
        }
    }

    /// The kind of climb it is made as: none for the way through a door.
    pub fn made(&self) -> Option<ClimbId> {
        match &self.kind {
            AreaClimbKind::Made(climb) => Some(*climb),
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
        self.climbed.is_none()
    }

    /// The share of its pace over the ground a body going along the climb makes at `at`: all
    /// of it where it is walked and on the level ends, and on the rise of one climbed what the
    /// climb keeps of it, less the steeper it rises.
    pub fn pace_at(&self, at: Pos<Meters>) -> f64 {
        match self.climbed {
            Some(pace) if self.line.rising_at(at) => f64::from(pace) * self.line.ground_share(at),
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
        let Some(pace) = self.climbed else {
            return high - low;
        };
        let risen = (high.min(line.run().0 - line.lead.0) - low.max(line.lead.0)).max(0.0);
        let steepness = line.climbed().0 / line.rising().max(f64::EPSILON);
        (high - low - risen) + risen * steepness / f64::from(pace).max(f64::EPSILON)
    }
}

fn bounds_of(line: &ClimbLine) -> Rect<Meters> {
    Rect::from_points([line.foot.at, line.top.at]).inflate(line.half_width.0, line.half_width.0)
}

/// The least a body goes along a climb at one pace: what it oversteps where the rise begins by,
/// rather than creep up on it.
const SHORTEST_STRETCH: f64 = 1e-4;

/// A building of an area as what is asked of it while the game plays meets it.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaBuilding {
    /// Its place among the area's placed modules.
    pub module: u32,
    pub style: BuildingStyleId,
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
    /// The `building` placed at `module` among its area's modules, its ground floor lying
    /// `foot` high.
    pub(super) fn of(
        content: &Content,
        (module, building): (u32, &Building),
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
            module,
            style: building.style,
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

    /// The storey whose rooms `at` lies in, `high` over the sea: none for a point outside
    /// them, or above or under all of them.
    fn storey_holding(&self, at: Pos<Meters>, high: Meters) -> Option<usize> {
        self.storeys.iter().position(|storey| {
            (storey.low.0..storey.high.0).contains(&high.0)
                && storey.rooms.iter().any(|room| inside_outline(room, at))
        })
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

/// What an area holds over its ground.
#[derive(Default)]
pub struct Storeys {
    pub buildings: Vec<AreaBuilding>,
    building_index: Option<SpatialIndex>,
    /// Its climbs, those of a kind first, then the ways through its doors that stand open only
    /// under a condition of the sky.
    pub climbs: Vec<AreaClimb>,
    /// What a step on each floor over the ground sounds like, by the floor's place among them.
    footsteps: Vec<Option<SfxId>>,
    /// The stretches of each floor's edge no other floor of its storey lies beside, which
    /// nobody walks off, by the floor's place among them.
    rails: Vec<Vec<[Pos<Meters>; 2]>>,
    /// The outlines no body of a storey over the ground stands within: its walls, the wells
    /// in its floors and the steps that rise from it.
    blocks: Vec<(Storey, Vec<Pos<Meters>>)>,
    block_index: Option<SpatialIndex>,
    walls: Vec<SightWall>,
    wall_index: Option<SpatialIndex>,
    /// The ground roofs laid by themselves cover, each outline with how high its roof rests.
    covers: Vec<(Vec<Pos<Meters>>, Meters)>,
}

/// What an area's scene lays over its ground, gathered as the area is built.
#[derive(Default)]
pub(super) struct StoreysLaid {
    pub buildings: Vec<AreaBuilding>,
    pub doors: Vec<TimedDoor>,
    pub footsteps: Vec<Option<SfxId>>,
    pub blocks: Vec<(Storey, Vec<Pos<Meters>>)>,
    pub walls: Vec<SightWall>,
    pub covers: Vec<(Vec<Pos<Meters>>, Meters)>,
}

impl Storeys {
    /// The storeys `laid` makes over what `stood` tells is stood on, whose climbs are `climbs`
    /// in the order of its lines.
    pub(super) fn of(
        content: &Content,
        stood: &StoodOn,
        climbs: &[LaidClimb],
        laid: StoreysLaid,
    ) -> Storeys {
        let index = |rects: Vec<Rect<Meters>>| {
            (!rects.is_empty()).then(|| {
                let mut index = SpatialIndex::new(INDEX_CELL);
                index.refile(rects);
                index
            })
        };
        let floors: Vec<&UpperFloor> = stood.floors().collect();
        Storeys {
            building_index: index(laid.buildings.iter().map(|held| held.bounds).collect()),
            buildings: laid.buildings,
            climbs: climbs
                .iter()
                .map(|climb| AreaClimb::of(content, climb))
                .chain(laid.doors.into_iter().map(AreaClimb::through))
                .collect(),
            footsteps: laid.footsteps,
            rails: (0..floors.len())
                .map(|floor| open_edges(&floors, floor))
                .collect(),
            block_index: index(
                laid.blocks
                    .iter()
                    .map(|(_, outline)| Rect::from_points(outline.iter().copied()))
                    .collect(),
            ),
            blocks: laid.blocks,
            wall_index: index(
                laid.walls
                    .iter()
                    .map(|wall| Rect::from_points(wall.ends))
                    .collect(),
            ),
            walls: laid.walls,
            covers: laid.covers,
        }
    }

    /// Whether the area holds nothing over its ground: no building, no floor, no climb and no
    /// wall that shuts a line of reach. Every reach in it is then over the ground alone.
    pub fn is_empty(&self) -> bool {
        self.shuts_no_line() && self.climbs.is_empty()
    }

    /// Whether nothing the area holds stands in any line of reach: no building, no floor over
    /// the ground and no wall that stops everything.
    fn shuts_no_line(&self) -> bool {
        self.buildings.is_empty() && self.walls.is_empty() && self.footsteps.is_empty()
    }

    /// The outlines within `rect` no body of `storey` stands within.
    pub(super) fn blocks_within(
        &self,
        storey: Storey,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = &Vec<Pos<Meters>>> {
        self.block_index
            .iter()
            .flat_map(move |index| index.within(rect))
            .map(|index| &self.blocks[index])
            .filter(move |(on, _)| *on == storey)
            .map(|(_, outline)| outline)
    }

    /// The stretches of the edge of the floor at `floor` among those over the ground that
    /// nobody walks off.
    pub(super) fn rails_of(&self, floor: usize) -> &[[Pos<Meters>; 2]] {
        &self.rails[floor]
    }

    fn buildings_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = (u32, &AreaBuilding)> {
        self.building_index
            .iter()
            .flat_map(move |index| index.within(rect))
            .map(|index| (index as u32, &self.buildings[index]))
    }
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

/// How wide the cells are that what stands over an area's ground is filed under.
const INDEX_CELL: Meters = Meters(16.0);

impl Area {
    /// How high what a body on `storey` stands on at `at` lies: the ground, a deck or a liquid
    /// walked on for the ground's storey, a floor for one above, and a climb for a body on one.
    pub fn height_at(&self, at: Pos<Meters>, storey: Storey) -> Meters {
        self.stood_on
            .height_on(&self.heights, &self.liquid, at, storey)
    }

    /// Whether anything of `storey` lies at `at` to stand on: the ground's storey lies
    /// everywhere, one above it only where one of its floors does.
    pub fn floored(&self, at: Pos<Meters>, storey: Storey) -> bool {
        storey.is_ground() || self.stood_on.floor_round(at, storey).is_some()
    }

    /// The highest a body steps up or down between two places it stands: as high as the
    /// steepest ground that walks rises between two of the ground's samples.
    pub fn step(&self) -> Meters {
        Meters(TileKey::spacing(0).0 * f64::from(self.max_slope.0).to_radians().tan())
    }

    /// The building whose rooms of `storey` hold `at`, with its place among the area's.
    pub fn building_at(&self, at: Pos<Meters>, storey: Storey) -> Option<(u32, &AreaBuilding)> {
        self.storeys
            .buildings_within(Rect::from_points([at]))
            .find(|(_, building)| {
                building
                    .storeys
                    .get(storey.index())
                    .is_some_and(|held| held.rooms.iter().any(|room| inside_outline(room, at)))
            })
    }

    /// The building a point `high` over the sea lies inside, under its roof or a storey of its,
    /// with its place among the area's and the storey the point lies in.
    pub fn building_round(&self, at: Pos<Meters>, high: Meters) -> Option<(u32, usize)> {
        self.storeys
            .buildings_within(Rect::from_points([at]))
            .find_map(|(index, building)| Some((index, building.storey_holding(at, high)?)))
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
    /// its rooms, as far as its style says. Nothing under the open sky.
    pub fn hush(&self, content: &Content, inside: Option<SeenInside>) -> Hush {
        Hush(inside.and_then(|inside| {
            let style = self.building(inside.building)?.style;
            Some(HushedRooms {
                rooms: inside.rooms,
                heard: style.get(content).indoors.heard,
            })
        }))
    }

    /// The `index`th of the area's buildings.
    pub fn building(&self, index: u32) -> Option<&AreaBuilding> {
        self.storeys.buildings.get(index as usize)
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
        let covered = (self.storeys.covers.iter())
            .filter(|(outline, _)| inside_outline(outline, at))
            .map(|(_, rests)| *rests);
        if self.storeys.is_empty() {
            return covered.max_by(|a, b| a.0.total_cmp(&b.0));
        }
        let roofed = self
            .building_at(at, Storey::GROUND)
            .and_then(|(_, building)| building.storeys.last().map(|top| top.high));
        let floored = self
            .stood_on
            .floors_within(Rect::from_points([at]))
            .filter(|floor| floor.holds(at))
            .map(|floor| floor.height);
        roofed
            .into_iter()
            .chain(floored)
            .chain(covered)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Whether what stands at `from` reaches what stands at `to` from no farther than `range`:
    /// near enough, a storey's height counted, with a clear line between the two under the sky
    /// of `sky`.
    pub fn reaches(&self, from: ReachEnd, to: ReachEnd, range: Meters, sky: SkyOver) -> bool {
        self.apart(from.at, to.at) <= range && self.sees(from, to, sky)
    }

    /// Whether the line between what stands at `from` and what stands at `to` is clear of
    /// everything built, under the sky of `sky`.
    pub fn sees(&self, from: ReachEnd, to: ReachEnd, sky: SkyOver) -> bool {
        if self.storeys.shuts_no_line() {
            return true;
        }
        let end = |end: ReachEnd| {
            let stood = self.height_at(end.at.pos, end.at.storey);
            (end.at.pos, Meters(stood.0 + end.over.0))
        };
        self.clear_line(end(from), end(to), sky)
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
        if self.storeys.shuts_no_line() {
            return true;
        }
        let (from, to) = ((from.0, from.1.0), (to.0, to.1.0));
        let over = Rect::from_points([from.0, to.0]);
        let at = |share: f64| from.0.lerp(to.0, share);
        let built = self
            .storeys
            .buildings_within(over)
            .any(|(_, building)| building.blocks(from, to, sky));
        let floored = || {
            self.stood_on
                .floors_within(over)
                .filter(|floor| floor.under.is_none())
                .any(|floor| {
                    crossing(from.1, to.1, floor.height.0)
                        .is_some_and(|share| floor.holds(at(share)))
                })
        };
        let walled = || {
            self.storeys
                .wall_index
                .iter()
                .flat_map(|index| index.within(over))
                .map(|index| self.storeys.walls[index])
                .any(|wall| {
                    met((from.0, to.0), (wall.ends[0], wall.ends[1])).is_some_and(
                        |(along, across)| {
                            let line = from.1 + (to.1 - from.1) * along;
                            let top = wall.tops[0] + (wall.tops[1] - wall.tops[0]) * across;
                            line < top
                        },
                    )
                })
        };
        !(built || floored() || walled())
    }

    /// What a step on the floor of `storey` at `at` sounds like, where one lies there and says.
    pub(super) fn floor_footstep(&self, at: Pos<Meters>, storey: Storey) -> Option<&SfxId> {
        let (floor, _) = self.stood_on.floor_at(at, storey)?;
        self.storeys.footsteps.get(floor)?.as_ref()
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

/// The stretches of the edge of the floor at `floor` among `floors` that no other floor of
/// its storey lies beside.
fn open_edges(floors: &[&UpperFloor], floor: usize) -> Vec<[Pos<Meters>; 2]> {
    let held = floors[floor];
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
        let mut beside: Vec<(f64, f64)> = floors
            .iter()
            .enumerate()
            .filter(|(other, lying)| *other != floor && lying.storey == held.storey)
            .flat_map(|(_, lying)| {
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
