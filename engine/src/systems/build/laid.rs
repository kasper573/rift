//! What is built where it is laid on an area's ground, of no building: a wall along a line, the
//! slab of a floor on its posts, a flight of steps. Each is worked out over the ground as it is
//! played, so a wall's foot follows the ground it stands on and a floor's edge is built down as
//! deep as the ground beside it lies.

use std::sync::Arc;

use bevy::math::{DVec2, DVec3, Vec2, Vec3};
use serde::Serialize;

use super::look::{CapLook, FacedWall, PostsLook, WallLook, WallPieces};
use super::mesh::{BuiltModel, Face, Lay, Mesher, vertex};
use super::stood::{BuiltKey, BuiltMass, BuiltPiece, BuiltShape};
use super::{Along, StandsAlong, WallCrest};
use crate::core::carve::Opening;
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::ground::{Deck, HeightReads, LiquidReads, StoodOn, TileKey, UpperFloor};
use crate::core::math::{Offset, Pos};
use crate::core::render::origin::COARSEST_STEP;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::area::automatic::LaidAutomatic;
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::PropPlacement;

/// The ground something is laid on, as it is played.
#[derive(Clone, Copy)]
pub struct LaidOn<'a> {
    pub content: &'a Content,
    pub upon: &'a dyn LaidUpon,
    /// How steep a slope of the ground still walks.
    pub max_slope: Degrees,
}

/// A ground things are laid on, told for reading at a place.
pub trait GroundUnder: Sync {
    fn heights(&self, at: Pos<Meters>) -> HeightReads<'_>;

    fn liquid(&self, at: Pos<Meters>) -> LiquidReads<'_>;

    /// How high the ground lies at `at`.
    fn ground(&self, at: Pos<Meters>) -> f64 {
        self.heights(at).height_at(at).0
    }

    /// How deep the liquid stands over the ground at `at`: nothing where the ground lies dry.
    fn depth(&self, at: Pos<Meters>) -> f64 {
        let liquid = self.liquid(at);
        liquid.depth_at(self.heights(at), at).0.max(0.0)
    }
}

/// A ground things are laid on, with what is stood on over it.
pub trait LaidUpon: GroundUnder {
    fn stood(&self, at: Pos<Meters>) -> &StoodOn;
}

impl LaidOn<'_> {
    /// How high the ground lies at `at`.
    pub fn ground(&self, at: Pos<Meters>) -> f64 {
        self.upon.ground(at)
    }

    /// How high what a body stands on at `at` lies.
    pub fn stood(&self, at: Pos<Meters>) -> f64 {
        let (heights, liquid) = (self.upon.heights(at), self.upon.liquid(at));
        self.upon.stood(at).stood_at(heights, liquid, at).0
    }

    /// The highest deck lying at `at`.
    pub fn deck_at(&self, at: Pos<Meters>) -> Option<&Deck> {
        self.upon.stood(at).deck_at(at)
    }

    /// The floor of `storey` lying at `at`.
    pub fn floor_at(&self, at: Pos<Meters>, storey: Storey) -> Option<&UpperFloor> {
        self.upon.stood(at).floor_at(at, storey)
    }

    /// How deep the liquid stands over the ground at `at`: nothing where the ground lies dry.
    pub fn depth(&self, at: Pos<Meters>) -> f64 {
        self.upon.depth(at)
    }

    /// The highest a body steps up or down between two places it stands: as high as the
    /// steepest ground that walks rises between two of the ground's samples.
    pub fn step(&self) -> f64 {
        TileKey::spacing(0).0 * f64::from(self.max_slope.0).to_radians().tan()
    }

    /// How high what a prop standing at `at` stands on lies: a deck laid there, or the ground.
    pub fn under(&self, at: Pos<Meters>) -> f64 {
        match self.deck_at(at) {
            Some(deck) => deck.height_at(at).0,
            None => self.ground(at),
        }
    }

    /// How far a prop standing at `at` is lifted for its foot to lie `height` high.
    pub fn rise_to(&self, at: Pos<Meters>, height: f64) -> Meters {
        Meters(height - self.under(at))
    }
}

/// What laying a scene's modules on an area's ground builds and stands there.
#[derive(Debug, Default, PartialEq)]
pub struct LaidWork {
    /// What the engine builds, where it stands.
    pub pieces: Vec<BuiltPiece>,
    /// The props stood.
    pub props: Vec<LaidProp>,
    /// Outlines no body on foot stands within.
    pub blocks: Vec<Vec<Pos<Meters>>>,
    /// What it worked out by itself and laid but for its props, which are among `props`.
    pub automatic: Vec<LaidAutomatic>,
    pub faults: Vec<LaidFault>,
}

/// A prop stood by something laid: cut by an opening where it is cut to fit, and taking up the
/// ground of its footprint unless it is a piece of a wall, which keeps bodies off as the wall's
/// kind says. One worked out along its module, a piece of a fence or its gate, can be
/// left out where a skip of the module says.
#[derive(Debug, PartialEq)]
pub struct LaidProp {
    pub placed: PropPlacement,
    pub cut: Option<Opening>,
    pub takes_ground: bool,
    pub worked_out: bool,
}

impl LaidProp {
    /// `placed`, whole and taking up its ground, as one of what its module is.
    pub fn standing(placed: PropPlacement) -> LaidProp {
        LaidProp {
            placed,
            cut: None,
            takes_ground: true,
            worked_out: false,
        }
    }

    /// `placed`, whole and taking up its ground, as its module's kind worked it out.
    pub fn worked_out(placed: PropPlacement) -> LaidProp {
        LaidProp {
            worked_out: true,
            ..LaidProp::standing(placed)
        }
    }
}

/// What is wrong with something laid: the field of its module at fault, and what the rule is.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidFault {
    pub field: &'static str,
    pub rule: &'static str,
    pub found: String,
    pub expected: String,
}

/// A point of a wall standing along a line: where it lies, and how high the wall's foot and
/// its top lie there.
#[derive(Clone, Copy, Debug)]
pub struct WallStation {
    pub at: Pos<Meters>,
    pub foot: f64,
    pub top: f64,
}

/// Something built where it is laid, in a space of its own: east, up and south of where it is
/// stood.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidShape {
    parts: Vec<LaidPart>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
enum LaidPart {
    /// A wall along `line`, each point east, south, and its foot and top there; its body from
    /// so far left of the line to so far.
    Wall {
        look: FacedWall,
        across: [f32; 2],
        line: Vec<[f32; 4]>,
    },
    /// A slab within `outline`, its top in `plane`: how high where east and south are nothing,
    /// and what it gains a metre east and south.
    Slab {
        material: MaterialId,
        tile: f32,
        thick: f32,
        outline: Vec<[f32; 2]>,
        plane: [f32; 3],
    },
    Post {
        material: MaterialId,
        tile: f32,
        thick: f32,
        at: [f32; 2],
        low: f32,
        high: f32,
    },
    /// Steps from `foot`, `low` high, up to `top`, `high` high.
    Flight {
        material: MaterialId,
        tile: f32,
        foot: [f32; 2],
        top: [f32; 2],
        width: f32,
        low: f32,
        high: f32,
        treads: u32,
    },
}

/// A shape being put together of what is laid round `origin`, its heights told from `foot`.
pub struct LaidBuilder {
    origin: Pos<Meters>,
    foot: f64,
    parts: Vec<LaidPart>,
    low: Vec3,
    high: Vec3,
}

impl LaidBuilder {
    pub fn at(origin: Pos<Meters>, foot: f64) -> LaidBuilder {
        LaidBuilder {
            origin,
            foot,
            parts: Vec::new(),
            low: Vec3::splat(f32::MAX),
            high: Vec3::splat(f32::MIN),
        }
    }

    /// A wall of `look` through `line`, its body from so far left of the line to so far.
    pub fn wall(&mut self, look: &FacedWall, across: (f64, f64), line: &[WallStation]) {
        let mut placed: Vec<[f32; 4]> = Vec::with_capacity(line.len());
        for station in line {
            let at = self.local(station.at);
            let point = [
                at.x,
                at.y,
                (station.foot - self.foot) as f32,
                (station.top - self.foot) as f32,
            ];
            if placed
                .last()
                .is_none_or(|last| Vec2::new(last[0], last[1]).distance(at) > NO_LENGTH)
            {
                placed.push(point);
            }
        }
        if placed.len() < 2 {
            return;
        }
        let proud = look.cap.map_or(0.0, |cap| cap.proud.0) as f32;
        let reach = (across.0.abs().max(across.1.abs()) as f32) * MITRE_REACH + proud;
        for point in &placed {
            self.grow(Vec3::new(point[0] - reach, point[2], point[1] - reach));
            self.grow(Vec3::new(point[0] + reach, point[3], point[1] + reach));
        }
        self.parts.push(LaidPart::Wall {
            look: *look,
            across: [across.0 as f32, across.1 as f32],
            line: placed,
        });
    }

    /// A slab `thick` deep within `outline`, its top lying as `deck` does.
    pub fn slab(&mut self, material: MaterialId, (tile, thick): (Meters, Meters), deck: &Deck) {
        let outline: Vec<[f32; 2]> = deck
            .outline
            .iter()
            .map(|corner| self.local(*corner).to_array())
            .collect();
        let height = |east: f64, south: f64| {
            deck.height_at(self.origin + Offset::new(east, south)).0 - self.foot
        };
        let base = height(0.0, 0.0);
        let plane = [
            base as f32,
            (height(1.0, 0.0) - base) as f32,
            (height(0.0, 1.0) - base) as f32,
        ];
        for corner in &outline {
            let top = plane[0] + plane[1] * corner[0] + plane[2] * corner[1];
            self.grow(Vec3::new(corner[0], top - thick.0 as f32, corner[1]));
            self.grow(Vec3::new(corner[0], top + OVER_LEVEL, corner[1]));
        }
        self.parts.push(LaidPart::Slab {
            material,
            tile: tile.0 as f32,
            thick: thick.0 as f32,
            outline,
            plane,
        });
    }

    /// One of `posts` standing at `at` from `low` up to `high`.
    pub fn post(&mut self, posts: &PostsLook, at: Pos<Meters>, (low, high): (f64, f64)) {
        let PostsLook {
            material,
            tile,
            thick,
            ..
        } = *posts;
        if high - low <= f64::from(NO_LENGTH) {
            return;
        }
        let at = self.local(at);
        let (low, high) = ((low - self.foot) as f32, (high - self.foot) as f32);
        let half = thick.0 as f32 / 2.0;
        self.grow(Vec3::new(at.x - half, low, at.y - half));
        self.grow(Vec3::new(at.x + half, high, at.y + half));
        self.parts.push(LaidPart::Post {
            material,
            tile: tile.0 as f32,
            thick: thick.0 as f32,
            at: at.to_array(),
            low,
            high,
        });
    }

    /// Steps `width` across from `foot`, `low` high, up to `top`, `high` high, of so many
    /// `treads`.
    pub fn flight(
        &mut self,
        material: MaterialId,
        (tile, width): (Meters, Meters),
        (foot, low): (Pos<Meters>, f64),
        (top, high): (Pos<Meters>, f64),
        treads: u32,
    ) {
        let (foot, top) = (self.local(foot), self.local(top));
        let (low, high) = ((low - self.foot) as f32, (high - self.foot) as f32);
        let reach = width.0 as f32;
        for end in [foot, top] {
            self.grow(Vec3::new(end.x - reach, low - (high - low), end.y - reach));
            self.grow(Vec3::new(end.x + reach, high, end.y + reach));
        }
        self.parts.push(LaidPart::Flight {
            material,
            tile: tile.0 as f32,
            foot: foot.to_array(),
            top: top.to_array(),
            width: width.0 as f32,
            low,
            high,
            treads,
        });
    }

    /// The shape where it stands, none for a shape of nothing.
    pub fn finish(self, content: &Content) -> Option<BuiltPiece> {
        if self.parts.is_empty() {
            return None;
        }
        let shape = LaidShape { parts: self.parts };
        let (written, _) = with_content(ContentScope::of(content), || {
            serde_json::to_string(&shape).unwrap_or_default()
        });
        let key = BuiltKey(*blake3::hash(written.as_bytes()).as_bytes());
        Some(BuiltPiece {
            shape: Arc::new(BuiltShape::laid(key, shape, (self.low, self.high))),
            at: self.origin,
            yaw: Degrees(0.0),
            foot: Meters(self.foot),
            housed: None,
        })
    }

    fn local(&self, at: Pos<Meters>) -> Vec2 {
        Vec2::new((at.x - self.origin.x) as f32, (at.y - self.origin.y) as f32)
    }

    fn grow(&mut self, at: Vec3) {
        self.low = self.low.min(at);
        self.high = self.high.max(at);
    }
}

/// Less than any length of what is built.
const NO_LENGTH: f32 = 1.0e-3;

/// How far over the height it is stood on at the top of a floor is drawn. The ground may lie at
/// that very height, and of the two it is the floor that lies on the other.
pub(super) const OVER_LEVEL: f32 = COARSEST_STEP.0 as f32;

/// How many times its distance from the line a wall's corner lies from the line's own corner at
/// the most, where the line turns sharply.
const MITRE_REACH: f32 = 2.0;

impl LaidShape {
    /// Every material the shape is drawn in.
    pub fn materials(&self) -> Vec<MaterialId> {
        let mut materials = Vec::new();
        for part in &self.parts {
            match part {
                LaidPart::Wall { look, .. } => materials.extend(look.materials()),
                LaidPart::Slab { material, .. }
                | LaidPart::Post { material, .. }
                | LaidPart::Flight { material, .. } => materials.push(*material),
            }
        }
        materials
    }

    /// The shape as it is drawn.
    pub fn model(&self) -> BuiltModel {
        let mut mesher = Mesher::default();
        for part in &self.parts {
            match part {
                LaidPart::Wall { look, across, line } => {
                    wall(&mut mesher, look, (across[0], across[1]), line);
                }
                LaidPart::Slab {
                    material,
                    tile,
                    thick,
                    outline,
                    plane,
                } => slab(&mut mesher, *material, (*tile, *thick), outline, *plane),
                LaidPart::Post {
                    material,
                    tile,
                    thick,
                    at,
                    low,
                    high,
                } => post(
                    &mut mesher,
                    *material,
                    (*tile, *thick),
                    Vec2::from_array(*at),
                    (*low, *high),
                ),
                LaidPart::Flight {
                    material,
                    tile,
                    foot,
                    top,
                    width,
                    low,
                    high,
                    treads,
                } => flight(
                    &mut mesher,
                    *material,
                    (*tile, *width),
                    (Vec2::from_array(*foot), *low),
                    (Vec2::from_array(*top), *high),
                    *treads,
                ),
            }
        }
        mesher.finish()
    }

    /// The walls and posts of the shape, each wall by the stretches of its line. What its slabs
    /// and its steps lie over is told by the decks and climbs they are.
    pub(super) fn masses(&self) -> Vec<BuiltMass> {
        self.parts
            .iter()
            .flat_map(|part| match part {
                LaidPart::Wall { look, across, line } => {
                    let proud = look.cap.map_or(0.0, |cap| cap.proud.0 as f32);
                    let (lo, hi) = (across[0] - proud, across[1] + proud);
                    let course = WallLine::of(line);
                    line.windows(2)
                        .enumerate()
                        .map(|(at, ends)| {
                            let corner = |at: usize, off: f32| {
                                (course.points[at] + course.mitre(at) * off).as_dvec2()
                            };
                            let ring = vec![
                                corner(at, lo),
                                corner(at + 1, lo),
                                corner(at + 1, hi),
                                corner(at, hi),
                            ];
                            BuiltMass {
                                rings: vec![ring],
                                low: ends[0][2].min(ends[1][2]),
                                high: ends[0][3].max(ends[1][3]),
                            }
                        })
                        .collect()
                }
                LaidPart::Post {
                    thick,
                    at,
                    low,
                    high,
                    ..
                } => {
                    let half = f64::from(*thick) / 2.0;
                    let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
                    let at = Vec2::from_array(*at).as_dvec2();
                    vec![BuiltMass {
                        rings: vec![corners.map(|off| at + DVec2::from(off)).to_vec()],
                        low: *low,
                        high: *high,
                    }]
                }
                LaidPart::Slab { .. } | LaidPart::Flight { .. } => Vec::new(),
            })
            .collect()
    }
}

/// The line a wall runs along: the way along each stretch of it, and whether it runs round to where
/// it starts.
struct WallLine {
    points: Vec<Vec2>,
    ways: Vec<Vec2>,
    closed: bool,
}

impl WallLine {
    fn of(line: &[[f32; 4]]) -> WallLine {
        let points: Vec<Vec2> = line
            .iter()
            .map(|point| Vec2::new(point[0], point[1]))
            .collect();
        let closed = match points.as_slice() {
            [first, _, _, .., last] => first.distance(*last) <= NO_LENGTH,
            _ => false,
        };
        let ways = points
            .windows(2)
            .map(|ends| (ends[1] - ends[0]).normalize_or_zero())
            .collect();
        WallLine {
            points,
            ways,
            closed,
        }
    }

    /// Where the wall's corner lies off its line's at the point `at`, a metre left of the line.
    fn mitre(&self, at: usize) -> Vec2 {
        let WallLine { ways, closed, .. } = self;
        let last = self.points.len() - 1;
        let before = match at {
            0 if *closed => Some(ways[last - 1]),
            0 => None,
            at => Some(ways[at - 1]),
        };
        let after = match at {
            at if at < last => Some(ways[at]),
            _ if *closed => Some(ways[0]),
            _ => None,
        };
        match (before, after) {
            (Some(before), Some(after)) => {
                let (before, after) = (left(before), left(after));
                let shared = 1.0 + before.dot(after);
                if shared < 2.0 / (MITRE_REACH * MITRE_REACH) {
                    after
                } else {
                    (before + after) / shared
                }
            }
            (Some(way), None) | (None, Some(way)) => left(way),
            (None, None) => Vec2::ZERO,
        }
    }
}

/// The way to the left of one going along `way` over the ground, east and south.
fn left(way: Vec2) -> Vec2 {
    Vec2::new(-way.y, way.x)
}

fn level(at: Vec2, height: f32) -> Vec3 {
    Vec3::new(at.x, height, at.y)
}

/// A wall along `line`, its body from `lo` to `hi` left of it: a face on either side, its top,
/// an end wherever it stands free, and its coping.
fn wall(mesher: &mut Mesher, look: &FacedWall, (lo, hi): (f32, f32), line: &[[f32; 4]]) {
    let course = WallLine::of(line);
    let WallLine {
        points,
        ways,
        closed,
    } = &course;
    let (count, closed) = (points.len(), *closed);
    if count < 2 {
        return;
    }
    let tile = look.tile.0 as f32;
    let cap = look.cap;
    let mut walked = 0.0;
    for (at, way) in ways.iter().enumerate() {
        let (near, far) = (line[at], line[at + 1]);
        let (near_out, far_out) = (course.mitre(at), course.mitre(at + 1));
        let corner = |point: Vec2, out: Vec2, across: f32| point + out * across;
        let length = points[at].distance(points[at + 1]);
        let (foot, top) = (near[2].min(far[2]), near[3].max(far[3]));
        let lay = |shift: f32| Lay {
            tile,
            shift: Vec2::new(shift, 0.0),
            foot,
            span: (top - foot).max(NO_LENGTH),
        };
        // The face on its left, then the one on its right, each seen from outside.
        let sides = [
            (
                corner(points[at], near_out, hi),
                corner(points[at + 1], far_out, hi),
                (near, far),
                walked,
            ),
            (
                corner(points[at + 1], far_out, lo),
                corner(points[at], near_out, lo),
                (far, near),
                -(walked + length),
            ),
        ];
        for (from, to, (start, end), shift) in sides {
            let along = to - from;
            let run = along.length();
            if run <= NO_LENGTH {
                continue;
            }
            let face = Face {
                origin: level(from, 0.0),
                right: level(along / run, 0.0),
                up: Vec3::Y,
            };
            mesher.polygon(
                look.material,
                &face,
                &[
                    Vec2::new(0.0, start[2]),
                    Vec2::new(run, end[2]),
                    Vec2::new(run, end[3]),
                    Vec2::new(0.0, start[3]),
                ],
                &[],
                &lay(shift),
            );
        }
        let across = left(*way);
        let ends = [
            (at == 0 && !closed).then(|| (corner(points[at], near_out, lo), across, near)),
            (at == count - 2 && !closed)
                .then(|| (corner(points[at + 1], far_out, hi), -across, far)),
        ];
        for (from, right, heights) in ends.into_iter().flatten() {
            let face = Face {
                origin: level(from, 0.0),
                right: level(right, 0.0),
                up: Vec3::Y,
            };
            mesher.rect(
                look.material,
                &face,
                Vec2::new(0.0, heights[2]),
                Vec2::new(hi - lo, heights[3]),
                &lay(0.0),
            );
        }
        let band = |mesher: &mut Mesher, material, tile: f32, (lo, hi): (f32, f32), drop: f32| {
            flat(
                mesher,
                material,
                tile,
                [
                    level(corner(points[at], near_out, lo), near[3] - drop),
                    level(corner(points[at + 1], far_out, lo), far[3] - drop),
                    level(corner(points[at + 1], far_out, hi), far[3] - drop),
                    level(corner(points[at], near_out, hi), near[3] - drop),
                ],
                drop == 0.0,
            );
        };
        match cap {
            None => band(mesher, look.material, tile, (lo, hi), 0.0),
            Some(cap) => coping(
                mesher,
                &cap,
                band,
                (lo, hi),
                [
                    (points[at], near_out, near[3]),
                    (points[at + 1], far_out, far[3]),
                ],
                (at == 0 && !closed, at == count - 2 && !closed),
            ),
        }
        walked += length;
    }
}

/// The coping over one stretch of a wall whose body runs from `lo` to `hi` left of its line,
/// between two `ends` of it: each where the line's corner lies, where the wall's lies off it,
/// and how high the wall's top is there. An end that stands `free` is closed.
fn coping(
    mesher: &mut Mesher,
    cap: &CapLook,
    band: impl Fn(&mut Mesher, MaterialId, f32, (f32, f32), f32),
    (lo, hi): (f32, f32),
    ends: [(Vec2, Vec2, f32); 2],
    free: (bool, bool),
) {
    let (proud, thick, tile) = (cap.proud.0 as f32, cap.thick.0 as f32, cap.tile.0 as f32);
    let (lo, hi) = (lo - proud, hi + proud);
    band(mesher, cap.material, tile, (lo, hi), 0.0);
    band(mesher, cap.material, tile, (lo, hi), thick);
    let [(near, near_out, near_top), (far, far_out, far_top)] = ends;
    let sides = [
        (
            near + near_out * hi,
            far + far_out * hi,
            (near_top, far_top),
        ),
        (
            far + far_out * lo,
            near + near_out * lo,
            (far_top, near_top),
        ),
    ];
    let lay = Lay::tiled(tile);
    for (from, to, (start, end)) in sides {
        let run = from.distance(to);
        if run <= NO_LENGTH {
            continue;
        }
        let face = Face {
            origin: level(from, 0.0),
            right: level((to - from) / run, 0.0),
            up: Vec3::Y,
        };
        mesher.polygon(
            cap.material,
            &face,
            &[
                Vec2::new(0.0, start - thick),
                Vec2::new(run, end - thick),
                Vec2::new(run, end),
                Vec2::new(0.0, start),
            ],
            &[],
            &lay,
        );
    }
    let way = (far - near).normalize_or_zero();
    let closing = [
        free.0.then(|| (near + near_out * lo, left(way), near_top)),
        free.1.then(|| (far + far_out * hi, -left(way), far_top)),
    ];
    for (from, right, top) in closing.into_iter().flatten() {
        let face = Face {
            origin: level(from, 0.0),
            right: level(right, 0.0),
            up: Vec3::Y,
        };
        mesher.rect(
            cap.material,
            &face,
            Vec2::new(0.0, top - thick),
            Vec2::new(hi - lo, top),
            &lay,
        );
    }
}

/// Four corners of a flat stretch going round it, seen from above when it looks `up` and from
/// below otherwise, its picture laid over the ground.
fn flat(mesher: &mut Mesher, material: MaterialId, tile: f32, corners: [Vec3; 4], up: bool) {
    let mut corners = corners;
    let facing = (corners[1] - corners[0]).cross(corners[3] - corners[0]);
    if (facing.y > 0.0) != up {
        corners.reverse();
    }
    let normal = (corners[1] - corners[0])
        .cross(corners[3] - corners[0])
        .normalize_or_zero();
    mesher.quad(
        material,
        corners.map(|corner| {
            let uv = [corner.x / tile, corner.z / tile];
            vertex(corner, normal, uv, uv)
        }),
    );
}

/// A slab `thick` deep within `outline`, its top lying in `plane`.
fn slab(
    mesher: &mut Mesher,
    material: MaterialId,
    (tile, thick): (f32, f32),
    outline: &[[f32; 2]],
    plane: [f32; 3],
) {
    let lay = Lay::tiled(tile);
    let [base, east, south] = plane;
    let top = Face {
        origin: Vec3::new(0.0, base + OVER_LEVEL, 0.0),
        right: Vec3::new(1.0, east, 0.0),
        up: Vec3::new(0.0, -south, -1.0),
    };
    let under = Face {
        origin: Vec3::new(0.0, base - thick, 0.0),
        right: Vec3::new(1.0, east, 0.0),
        up: Vec3::new(0.0, south, 1.0),
    };
    let above: Vec<Vec2> = outline
        .iter()
        .map(|corner| Vec2::new(corner[0], -corner[1]))
        .collect();
    let below: Vec<Vec2> = outline
        .iter()
        .map(|corner| Vec2::from_array(*corner))
        .collect();
    mesher.polygon(material, &top, &above, &[], &lay);
    mesher.polygon(material, &under, &below, &[], &lay);
    let height = |at: Vec2| base + east * at.x + south * at.y;
    // Round to the left as `left` tells it, the outside of an edge lies to its right.
    let turns: f32 = (0..below.len())
        .map(|at| below[at].perp_dot(below[(at + 1) % below.len()]))
        .sum();
    for at in 0..below.len() {
        let (mut from, mut to) = (below[at], below[(at + 1) % below.len()]);
        if turns < 0.0 {
            (from, to) = (to, from);
        }
        let run = from.distance(to);
        if run <= NO_LENGTH {
            continue;
        }
        let face = Face {
            origin: level(to, 0.0),
            right: level((from - to) / run, 0.0),
            up: Vec3::Y,
        };
        mesher.polygon(
            material,
            &face,
            &[
                Vec2::new(0.0, height(to) - thick),
                Vec2::new(run, height(from) - thick),
                Vec2::new(run, height(from) + OVER_LEVEL),
                Vec2::new(0.0, height(to) + OVER_LEVEL),
            ],
            &[],
            &lay,
        );
    }
}

/// A post `thick` across standing at `at` from `low` to `high`.
pub(super) fn post(
    mesher: &mut Mesher,
    material: MaterialId,
    (tile, thick): (f32, f32),
    at: Vec2,
    (low, high): (f32, f32),
) {
    let half = thick / 2.0;
    let lay = Lay::tiled(tile);
    let mut way = Vec2::X;
    for _ in 0..4 {
        let from = at + left(way) * half - way * half;
        let face = Face {
            origin: level(from, 0.0),
            right: level(way, 0.0),
            up: Vec3::Y,
        };
        mesher.rect(
            material,
            &face,
            Vec2::new(0.0, low),
            Vec2::new(thick, high),
            &lay,
        );
        way = -left(way);
    }
}

/// Steps `width` across from `foot`, `low` high, to `top`, `high` high: so many treads, a
/// riser before each and one more up to the top, closed down both sides and under the top.
pub(super) fn flight(
    mesher: &mut Mesher,
    material: MaterialId,
    (tile, width): (f32, f32),
    (foot, low): (Vec2, f32),
    (top, high): (Vec2, f32),
    treads: u32,
) {
    let run = foot.distance(top);
    if run <= NO_LENGTH || treads == 0 {
        return;
    }
    let way = (top - foot) / run;
    let across = left(way);
    let half = width / 2.0;
    let going = run / treads as f32;
    let rise = (high - low) / (treads + 1) as f32;
    let base = low - rise;
    let lay = Lay::tiled(tile);
    let at = |along: f32, out: f32, height: f32| level(foot + way * along + across * out, height);
    for step in 0..=treads {
        let start = step as f32 * going;
        let under = low + step as f32 * rise;
        let over = under + rise;
        let riser = Face {
            origin: at(start, -half, under),
            right: level(across, 0.0),
            up: Vec3::Y,
        };
        mesher.rect(material, &riser, Vec2::ZERO, Vec2::new(width, rise), &lay);
        if step == treads {
            let end = Face {
                origin: at(run, half, base),
                right: level(-across, 0.0),
                up: Vec3::Y,
            };
            mesher.rect(
                material,
                &end,
                Vec2::ZERO,
                Vec2::new(width, high - base),
                &lay,
            );
            break;
        }
        let tread = Face {
            origin: at(start, -half, over),
            right: level(across, 0.0),
            up: level(way, 0.0),
        };
        mesher.rect(material, &tread, Vec2::ZERO, Vec2::new(width, going), &lay);
        let sides = [
            Face {
                origin: at(start, half, base),
                right: level(way, 0.0),
                up: Vec3::Y,
            },
            Face {
                origin: at(start + going, -half, base),
                right: level(-way, 0.0),
                up: Vec3::Y,
            },
        ];
        for side in &sides {
            mesher.rect(
                material,
                side,
                Vec2::ZERO,
                Vec2::new(going, over - base),
                &lay,
            );
        }
    }
}

/// How far under the ground the foot of what is built on it reaches, so no gap shows under it
/// where the ground falls away between two points it was measured at.
pub const SUNK: f64 = 0.15;

/// How far apart the ground is measured along what is built on it.
pub const MEASURED_EVERY: f64 = 1.0;

/// A line drawn over the ground, measured along itself.
pub struct LaidLine {
    points: Vec<Pos<Meters>>,
    along: Vec<f64>,
}

impl LaidLine {
    pub fn of(points: &[Pos<Meters>]) -> LaidLine {
        let mut kept: Vec<Pos<Meters>> = Vec::with_capacity(points.len());
        for point in points {
            if kept
                .last()
                .is_none_or(|last| last.distance_to(*point) > f64::from(NO_LENGTH))
            {
                kept.push(*point);
            }
        }
        let mut along = Vec::with_capacity(kept.len());
        let mut walked = 0.0;
        for (index, point) in kept.iter().enumerate() {
            if index > 0 {
                walked += kept[index - 1].distance_to(*point);
            }
            along.push(walked);
        }
        LaidLine {
            points: kept,
            along,
        }
    }

    pub fn length(&self) -> f64 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// Where the line lies `along` it, and which way it runs there.
    pub fn at(&self, along: f64) -> (Pos<Meters>, Offset<Meters>) {
        let Some(last) = self.points.len().checked_sub(1) else {
            return (Pos::origin(), Offset::zero());
        };
        if last == 0 {
            return (self.points[0], Offset::zero());
        }
        let segment = self
            .along
            .partition_point(|start| *start <= along)
            .clamp(1, last)
            - 1;
        let (from, to) = (self.points[segment], self.points[segment + 1]);
        let run = self.along[segment + 1] - self.along[segment];
        let way = (to - from) / run;
        (
            from + way * (along - self.along[segment]).clamp(0.0, run),
            way,
        )
    }

    /// The line from `from` to `to` along it: its two ends, and every corner between them.
    pub fn stretch(&self, from: f64, to: f64) -> Vec<Pos<Meters>> {
        let (from, to) = (from.max(0.0), to.min(self.length()));
        let corners = self
            .points
            .iter()
            .zip(&self.along)
            .filter(|(_, along)| **along > from && **along < to)
            .map(|(point, _)| *point);
        std::iter::once(self.at(from).0)
            .chain(corners)
            .chain([self.at(to).0])
            .collect()
    }

    /// How far along the line each of the places lies that the stretch from `from` to `to` is
    /// measured at: its ends, every corner between them, and between those no farther apart
    /// than [`MEASURED_EVERY`].
    pub fn measured(&self, from: f64, to: f64) -> Vec<f64> {
        let (from, to) = (from.max(0.0), to.min(self.length()));
        let mut stops: Vec<f64> = std::iter::once(from)
            .chain(
                self.along
                    .iter()
                    .copied()
                    .filter(|along| *along > from && *along < to),
            )
            .chain([to])
            .collect();
        stops.dedup();
        let mut measured = Vec::new();
        for ends in stops.windows(2) {
            let steps = ((ends[1] - ends[0]) / MEASURED_EVERY).ceil().max(1.0) as usize;
            measured.extend(
                (0..steps).map(|step| ends[0] + (ends[1] - ends[0]) * step as f64 / steps as f64),
            );
        }
        measured.push(to);
        measured
    }
}

/// `line` moved `across` to its left, its corners where the moved stretches meet.
pub fn offset_line(line: &[Pos<Meters>], across: f64) -> Vec<Pos<Meters>> {
    let ways: Vec<Offset<Meters>> = line
        .windows(2)
        .map(|ends| (ends[1] - ends[0]).normalize())
        .collect();
    let left = |way: Offset<Meters>| Offset::new(-way.y, way.x);
    let out = |at: usize| -> Offset<Meters> {
        let before = at.checked_sub(1).map(|before| left(ways[before]));
        let after = ways.get(at).map(|way| left(*way));
        match (before, after) {
            (Some(before), Some(after)) => {
                let shared = 1.0 + before.dot(after);
                if f64::from(MITRE_REACH * MITRE_REACH) * shared < 2.0 {
                    after
                } else {
                    (before + after) / shared
                }
            }
            (Some(way), None) | (None, Some(way)) => way,
            (None, None) => Offset::zero(),
        }
    };
    line.iter()
        .enumerate()
        .map(|(at, point)| *point + out(at) * across)
        .collect()
}

/// The outline of the ground a strip along `line` takes, from `lo` to `hi` left of it.
pub fn strip_outline(line: &[Pos<Meters>], (lo, hi): (f64, f64)) -> Vec<Pos<Meters>> {
    if line.len() < 2 {
        return Vec::new();
    }
    let mut outline = offset_line(line, hi);
    outline.extend(offset_line(line, lo).into_iter().rev());
    outline
}

/// Stands each of `along` along `line`: a wall with its body from the line as far as it is
/// thick to the left, or to the right with `toward` under nothing, and props on the line. Each
/// stands with its foot as high as `foot` tells where it lies, and on the ground where that
/// tells nothing. A wall that stops whoever goes on foot blocks.
pub fn stand_along(
    on: &LaidOn,
    (builder, work): (&mut LaidBuilder, &mut LaidWork),
    along: &[Along],
    line: &[Pos<Meters>],
    toward: f64,
    foot: &dyn Fn(Pos<Meters>) -> Option<f64>,
) {
    let content = on.content;
    let measured = LaidLine::of(line);
    if measured.length() <= 0.0 {
        return;
    }
    for along in along {
        match along.stands {
            StandsAlong::Wall(wall) => {
                let wall = wall.get(content);
                let across = if toward < 0.0 {
                    (-wall.thick.0, 0.0)
                } else {
                    (0.0, wall.thick.0)
                };
                match wall.look(content) {
                    WallLook::Faced(faced) => {
                        let level = on.ground(measured.at(0.0).0);
                        let stations: Vec<WallStation> = measured
                            .measured(0.0, measured.length())
                            .into_iter()
                            .map(|along| {
                                let at = measured.at(along).0;
                                match foot(at) {
                                    Some(foot) => WallStation {
                                        at,
                                        foot,
                                        top: foot + wall.height.0,
                                    },
                                    None => {
                                        let ground = on.ground(at);
                                        let under = match wall.top {
                                            WallCrest::FollowsGround => ground,
                                            WallCrest::Level => level,
                                        };
                                        WallStation {
                                            at,
                                            foot: ground - SUNK,
                                            top: under + wall.height.0,
                                        }
                                    }
                                }
                            })
                            .collect();
                        builder.wall(&faced, across, &stations);
                    }
                    WallLook::Pieces(pieces) => {
                        let middle = offset_line(line, (across.0 + across.1) / 2.0);
                        stand_pieces(on, work, &pieces, &middle, foot);
                    }
                }
                if wall.stops.stops_feet() {
                    work.blocks.push(strip_outline(line, across));
                }
            }
            StandsAlong::Prop(prop) => {
                let Some(every) = along.apart else {
                    continue;
                };
                let mut along = every.0 / 2.0;
                while along < measured.length() {
                    let (at, way) = measured.at(along);
                    work.props.push(LaidProp::worked_out(PropPlacement {
                        prop,
                        at,
                        yaw: yaw_along(way),
                        scale: 1.0,
                        rise: foot(at).map_or(Meters(0.0), |foot| on.rise_to(at, foot)),
                    }));
                    along += every.0;
                }
            }
        }
    }
}

/// Stands the pieces of a wall along `line`: one every so far along each straight stretch of
/// it, the last cut to what is left, and its post at every point of the line. Each stands with
/// its foot as high as `foot` tells where it lies, and on the ground where that tells nothing.
pub fn stand_pieces(
    on: &LaidOn,
    work: &mut LaidWork,
    pieces: &WallPieces,
    line: &[Pos<Meters>],
    foot: &dyn Fn(Pos<Meters>) -> Option<f64>,
) {
    let content = on.content;
    let rise = |at: Pos<Meters>| foot(at).map_or(Meters(0.0), |foot| on.rise_to(at, foot));
    // Where the piece's model begins along its own x: half a piece back from its middle for a
    // model nothing is known of.
    let begins = (pieces.piece.get(content).info(content))
        .map_or(-pieces.every.0 / 2.0, |info| f64::from(info.bounds.min.x));
    for ends in line.windows(2) {
        let run = ends[0].distance_to(ends[1]);
        if run <= SHORTEST_PIECE {
            continue;
        }
        let way = (ends[1] - ends[0]) / run;
        let mut start = 0.0;
        while run - start > SHORTEST_PIECE {
            let left = run - start;
            let at = ends[0] + way * (start - begins);
            let cut = (left < pieces.every.0 - SHORTEST_PIECE).then(|| Opening {
                corners: vec![
                    DVec3::new(begins + left, -CUT_REACH, 0.0),
                    DVec3::new(begins + left + CUT_REACH, -CUT_REACH, 0.0),
                    DVec3::new(begins + left + CUT_REACH, CUT_REACH, 0.0),
                    DVec3::new(begins + left, CUT_REACH, 0.0),
                ],
                through: DVec3::Z,
                deep: CUT_REACH,
            });
            work.props.push(LaidProp {
                placed: PropPlacement {
                    prop: pieces.piece,
                    at,
                    yaw: yaw_along(way),
                    scale: 1.0,
                    rise: rise(at),
                },
                cut,
                takes_ground: false,
                worked_out: false,
            });
            start += pieces.every.0;
        }
    }
    let Some(post) = pieces.post else {
        return;
    };
    for (index, at) in line.iter().enumerate() {
        let way = match line.get(index + 1) {
            Some(next) => *next - *at,
            None => *at - line[index.saturating_sub(1)],
        };
        work.props.push(LaidProp {
            placed: PropPlacement {
                prop: post,
                at: *at,
                yaw: yaw_along(way),
                scale: 1.0,
                rise: rise(*at),
            },
            cut: None,
            takes_ground: false,
            worked_out: false,
        });
    }
}

/// Less of a piece than is worth standing at the end of a stretch.
const SHORTEST_PIECE: f64 = 0.05;

/// How far past the end of a piece cut to fit, and up, down and through it, what is cut away
/// reaches: farther than any piece does.
const CUT_REACH: f64 = 1024.0;

/// Which way a prop standing along `way` is turned: its own x along it.
pub fn yaw_along(way: Offset<Meters>) -> Degrees {
    Degrees((way.y.atan2(way.x).to_degrees() as f32).rem_euclid(360.0))
}
