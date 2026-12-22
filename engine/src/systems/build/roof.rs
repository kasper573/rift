//! The roof of a building as it is built, worked out from the outline of its top storey: ridged
//! roofs over the rectangles the outline is cut into, one slope or a flat slab over all of it;
//! slopes covered in sheets or in rows of tiles, the timber they lie on and the boards closing
//! their edges, and the walls standing up to them.

use bevy::math::{DVec2, Vec2, Vec3};

use super::building::BuildingPlan;
use super::frame;
use super::mesh::{BuiltModel, Face, Lay, Mesher, vertex};
use super::outline::{self, Patch, Shell};
use super::{FacedWall, RoofCover, RoofDef, RoofShape, RoofTrim, STEEPEST_ROOF, WallDef};
use crate::systems::area::prop_material::PropMaterialId;

/// What a roof is and how it is set over what it covers, whatever stands under it: its kind,
/// how high it rises over its widest part (none lying flat), how many quarters its ridge is
/// turned, the wall under the ends of its ridge where nothing stands under them, and how a
/// wall standing up to it is faced inside.
#[derive(Clone, Copy)]
pub(super) struct Roofing<'a> {
    pub roof: &'a RoofDef,
    pub height: Option<f64>,
    pub turns: u8,
    pub gable: Option<&'a WallDef>,
    pub inside: Option<(PropMaterialId, f32)>,
}

impl<'a> Roofing<'a> {
    /// The roofing of the kind `roof` laid by itself, standing on nothing it is built with: its
    /// gables, where its kind has them, faced inside as outside.
    pub fn alone(roof: &'a RoofDef, gable: Option<&'a WallDef>, turns: u8) -> Roofing<'a> {
        Roofing {
            roof,
            height: roof.shape.height().map(|height| height.0),
            turns,
            gable,
            inside: gable
                .and_then(|gable| gable.look.faced())
                .map(|faced| (faced.material, faced.tile.0 as f32)),
        }
    }

    /// The wall under the ends of a ridge resting on walls of `under`.
    fn gable(&self, under: Option<&'a WallDef>) -> Option<&'a WallDef> {
        self.gable.or(under)
    }
}

/// The roof of the building as it is drawn: what covers its top storey.
pub(super) fn built(plan: &BuildingPlan) -> BuiltModel {
    let mut mesher = Mesher::default();
    let top = plan.storeys();
    if top > 0 {
        over(
            &mut mesher,
            (&plan.roofing(), plan.roof_pitch()),
            &plan.shells(top - 1),
            &[],
            plan.level(top) as f32,
            Some(plan.wall(top - 1)),
        );
    }
    mesher.finish()
}

/// A roof laid by itself over a box `size` across from where it stands, resting on what is
/// under its eaves.
pub(super) fn alone(roofing: &Roofing, size: DVec2) -> BuiltModel {
    let mut mesher = Mesher::default();
    let shell = boxed(size);
    let pitch = pitch(roofing, Some(&shell));
    over(&mut mesher, (roofing, pitch), &[shell], &[], 0.0, None);
    mesher.finish()
}

/// How far a roof laid by itself over a box `size` across reaches under where it rests, over
/// it, and out past it, at the most.
pub(super) fn alone_reach(roofing: &Roofing, size: DVec2) -> (f64, f64, f64) {
    reach(roofing, pitch(roofing, Some(&boxed(size))), size)
}

fn boxed(size: DVec2) -> Shell {
    Shell {
        outer: vec![
            DVec2::ZERO,
            DVec2::new(size.x, 0.0),
            size,
            DVec2::new(0.0, size.y),
        ],
        yards: Vec::new(),
    }
}

/// Roofs over the part of the storey under `storey` that it leaves uncovered, resting where its
/// floor lies: a lower wing's roof stands with the storey beside it.
pub(super) fn beside(mesher: &mut Mesher, plan: &BuildingPlan, storey: usize) {
    if storey == 0 {
        return;
    }
    let higher = plan.shells(storey);
    let uncovered = outline::outside(&plan.shells(storey - 1), &higher);
    over(
        mesher,
        (&plan.roofing(), plan.roof_pitch()),
        &uncovered,
        &higher,
        plan.level(storey) as f32,
        Some(plan.wall(storey - 1)),
    );
}

/// How far a roof rising at `pitch` over ground `size` across reaches under where it rests,
/// over it, and out past it, at the most.
pub(super) fn reach(roofing: &Roofing, pitch: f32, size: DVec2) -> (f64, f64, f64) {
    let roof = roofing.roof;
    let steep = f64::from(pitch.tan());
    let hang = roof.eaves.0.max(roof.verge.0);
    let (proud, wide) = match roof.cover {
        RoofCover::Sheet { thick, .. } => (thick.0, 0.0),
        RoofCover::Rolls {
            proud, tile, rolls, ..
        } => (proud.0 * 2.0, tile.0 / f64::from(rolls.max(1))),
    };
    let board = roof.trim.map_or(0.0, |trim| trim.board.0);
    let across = size.x.max(size.y);
    let rise = match roof.shape {
        RoofShape::Flat => 0.0,
        RoofShape::MonoPitch { .. } => across * steep,
        RoofShape::Hip { .. } => across / 2.0 * steep,
        RoofShape::Gable { .. } => {
            across / f64::from(rows_under(roof, across as f32)) / 2.0 * steep
        }
    };
    // A roof's timber lifts its cover by its depth, measured square to the slope.
    let lifted = board * (1.0 + steep * steep).sqrt();
    (
        hang * steep + board + proud,
        rise + lifted + proud + wide,
        hang + lifted + proud + wide,
    )
}

/// How steep a roof is that rises as high as its roofing says over `widest`, the widest part it
/// covers: never steeper than a roof is built, and level for a roof that lies flat.
pub(super) fn pitch(roofing: &Roofing, widest: Option<&Shell>) -> f32 {
    let roof = roofing.roof;
    let (Some(height), Some(shell)) = (roofing.height, widest) else {
        return 0.0;
    };
    let Some(patches) = outline::patches(shell, &[]) else {
        return 0.0;
    };
    let height = height as f32;
    let steepest = STEEPEST_ROOF.radians().0;
    let turned = roofing.turns % 2 == 1;
    let size = patches.first().map_or(DVec2::ZERO, Patch::size);
    let (short, long) = (size.min_element() as f32, size.max_element() as f32);
    match roof.shape {
        RoofShape::Flat => 0.0,
        RoofShape::MonoPitch { .. } => {
            let fall = fall_of(roofing.turns, shell, &patches);
            let (low, high) = shell.bounds();
            let run = (high - low)
                .dot(DVec2::new(fall.x.into(), fall.z.into()))
                .abs() as f32;
            (height / run.max(f32::EPSILON)).atan().min(steepest)
        }
        RoofShape::Hip { .. } => steep_enough(roof, short / 2.0, height),
        RoofShape::Gable { .. } => {
            let span = if turned { long } else { short };
            steep_enough(roof, span / f32::from(rows_under(roof, span)) / 2.0, height)
        }
    }
}

/// How steep a slope of `roof` running `half` in from the wall it rests on rises `height` over
/// that wall, its foot kicking out as the roof's does: no steeper than a roof is built.
fn steep_enough(roof: &RoofDef, half: f32, height: f32) -> f32 {
    let eaves = roof.eaves.0 as f32;
    let rises = |pitch: f32| {
        profile(roof, pitch, half + eaves, eaves)
            .last()
            .map_or(0.0, |top| top.y)
    };
    let (mut low, mut high) = (0.0, STEEPEST_ROOF.radians().0);
    if rises(high) <= height {
        return high;
    }
    for _ in 0..PITCH_STEPS {
        let middle = (low + high) / 2.0;
        if rises(middle) < height {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// How many times the range a roof's pitch lies in is halved to find it: to well under a
/// hundredth of a degree.
const PITCH_STEPS: usize = 16;

/// How many rows side by side a gable of `roof` is laid in over ground `span` across.
fn rows_under(roof: &RoofDef, span: f32) -> u16 {
    let RoofShape::Gable {
        span: Some(widest), ..
    } = roof.shape
    else {
        return 1;
    };
    (span / widest.0 as f32).ceil().clamp(1.0, 64.0) as u16
}

/// Roofs of `roofing` rising at its pitch over `shells`, resting `level` high on walls of
/// `wall` where any stand under them, beside the `higher` storey they end at.
fn over(
    mesher: &mut Mesher,
    (roofing, pitch): (&Roofing, f32),
    shells: &[Shell],
    higher: &[Shell],
    level: f32,
    wall: Option<&WallDef>,
) {
    let roof = roofing.roof;
    let gables = GableWalls {
        wall: roofing.gable(wall),
        inside: roofing.inside,
    };
    for shell in shells {
        match (roof.shape, outline::patches(shell, higher)) {
            (RoofShape::Flat, _) | (_, None) => flat(mesher, roof, shell, level),
            (RoofShape::MonoPitch { .. }, Some(patches)) => {
                let sloped = MonoPitch {
                    roof,
                    gables,
                    higher,
                    level,
                    pitch,
                    fall: fall_of(roofing.turns, shell, &patches),
                };
                sloped.build(mesher, shell);
            }
            (RoofShape::Gable { .. } | RoofShape::Hip { .. }, Some(patches)) => {
                for (index, patch) in patches.iter().enumerate() {
                    // The roofing turns the roof over the largest of its parts alone.
                    let turns = if index == 0 { roofing.turns } else { 0 };
                    let pitched = Pitched {
                        roof,
                        gables,
                        level,
                        pitch,
                        patch: *patch,
                        turns,
                    };
                    pitched.build(mesher);
                }
            }
        }
    }
}

/// The way a roof of one slope over `shell` falls: away from the storey that stands higher
/// along one side of it, and without one across the shell's shorter side, turned `turns`
/// quarters.
fn fall_of(turns: u8, shell: &Shell, patches: &[Patch]) -> Vec3 {
    let against = [
        (patches.iter().any(|patch| patch.walled.west), Vec3::X),
        (patches.iter().any(|patch| patch.walled.east), -Vec3::X),
        (patches.iter().any(|patch| patch.walled.north), Vec3::Z),
        (patches.iter().any(|patch| patch.walled.south), -Vec3::Z),
    ];
    let mut falls = against.iter().filter(|(walled, _)| *walled);
    if let (Some((_, fall)), None) = (falls.next(), falls.next()) {
        return *fall;
    }
    let (low, high) = shell.bounds();
    let size = high - low;
    let mut along = if size.x >= size.y { Vec3::X } else { Vec3::Z };
    for _ in 0..turns % 4 {
        along = along.cross(Vec3::Y);
    }
    along.cross(Vec3::Y)
}

/// A flat roof over `shell`: a slab of its cover.
fn flat(mesher: &mut Mesher, roof: &RoofDef, shell: &Shell, level: f32) {
    let (material, tile, thick) = match roof.cover {
        RoofCover::Sheet {
            material,
            tile,
            thick,
        } => (material, tile.0 as f32, thick.0 as f32),
        RoofCover::Rolls {
            material,
            tile,
            proud,
            ..
        } => (material, tile.0 as f32, proud.0 as f32),
    };
    let lay = Lay::tiled(tile);
    let top = Face {
        origin: Vec3::new(0.0, level + thick, 0.0),
        right: Vec3::X,
        up: -Vec3::Z,
    };
    let under = Face {
        origin: Vec3::new(0.0, level, 0.0),
        right: Vec3::X,
        up: Vec3::Z,
    };
    let flat = |ring: &[DVec2], flip: f32| -> Vec<Vec2> {
        ring.iter()
            .map(|corner| Vec2::new(corner.x as f32, flip * corner.y as f32))
            .collect()
    };
    let outer = outline::moved_in(&shell.outer, -roof.eaves.0);
    let yards: Vec<Vec<DVec2>> = shell
        .yards
        .iter()
        .map(|yard| outline::moved_in(yard, -roof.eaves.0))
        .collect();
    let holes =
        |flip: f32| -> Vec<Vec<Vec2>> { yards.iter().map(|yard| flat(yard, flip)).collect() };
    mesher.polygon(material, &top, &flat(&outer, -1.0), &holes(-1.0), &lay);
    mesher.polygon(material, &under, &flat(&outer, 1.0), &holes(1.0), &lay);
    for ring in std::iter::once(&outer).chain(&yards) {
        for (from, to) in outline::edges(ring) {
            let Some(way) = (to - from).try_normalize() else {
                continue;
            };
            let face = Face {
                origin: Vec3::new(to.x as f32, level, to.y as f32),
                right: Vec3::new(-way.x as f32, 0.0, -way.y as f32),
                up: Vec3::Y,
            };
            mesher.rect(
                material,
                &face,
                Vec2::ZERO,
                Vec2::new((to - from).length() as f32, thick),
                &lay,
            );
        }
    }
}

/// What the top of a wall standing up to a roof runs under.
#[derive(Clone, Copy)]
enum WallTop {
    /// The two slopes of a ridge, meeting over its middle.
    Ridge,
    /// One slope, `near` high where the wall starts as it is seen from outside and `far` high
    /// where it ends.
    Slope { near: f32, far: f32 },
}

/// The walls a roof stands under its ends and along its high sides: of `wall`'s kind, faced
/// inside as `inside` says. None stand where there is no wall to stand.
#[derive(Clone, Copy)]
struct GableWalls<'a> {
    wall: Option<&'a WallDef>,
    inside: Option<(PropMaterialId, f32)>,
}

/// A roof under a ridge over one rectangle, resting `level` high, its slopes rising at `pitch`.
struct Pitched<'a> {
    roof: &'a RoofDef,
    gables: GableWalls<'a>,
    level: f32,
    pitch: f32,
    patch: Patch,
    turns: u8,
}

impl Pitched<'_> {
    fn build(&self, mesher: &mut Mesher) {
        let size = self.patch.size();
        let middle = self.patch.middle();
        let centre = Vec3::new(middle.x as f32, self.level, middle.y as f32);
        // The ridge runs into what the roof lies along, and along the rectangle's long side
        // where it lies along nothing or along things either way; then turned a quarter at a
        // time.
        let (beyond, walled) = (self.patch.beyond, self.patch.walled);
        let east_west = beyond.west > 0.0 || beyond.east > 0.0 || walled.west || walled.east;
        let north_south = beyond.north > 0.0 || beyond.south > 0.0 || walled.north || walled.south;
        let eastward = match (east_west, north_south) {
            (true, false) => true,
            (false, true) => false,
            _ => size.x >= size.y,
        };
        let mut along = if eastward { Vec3::X } else { Vec3::Z };
        let (mut length, mut span) = if eastward {
            (size.x as f32, size.y as f32)
        } else {
            (size.y as f32, size.x as f32)
        };
        for _ in 0..self.turns % 4 {
            along = along.cross(Vec3::Y);
            std::mem::swap(&mut length, &mut span);
        }
        let across = along.cross(Vec3::Y);
        let eaves = self.roof.eaves.0 as f32;
        let lift = self.roof.trim.map_or(0.0, |trim| trim.board.0 as f32);
        match self.roof.shape {
            RoofShape::Flat | RoofShape::MonoPitch { .. } => {}
            RoofShape::Gable { .. } => {
                let rows = rows_under(self.roof, span);
                let wide = span / f32::from(rows);
                let half = wide / 2.0;
                // The slope over a wall kicks out at its foot as the roof does; one that
                // falls to a valley runs straight down to it from as high a ridge.
                let walled = profile(self.roof, self.pitch, half + eaves, eaves);
                let top = walled.last().map_or(0.0, |top| top.y);
                let valleyed = vec![Vec2::ZERO, Vec2::new(half, top)];
                let rise = raised(&walled, lift).last().map_or(0.0, |top| top.y);
                let ends = [self.end(-along, wide), self.end(along, wide)];
                let reach = ends.map(|end| length / 2.0 + end.runs());
                let shift = along * ((reach[1] - reach[0]) / 2.0);
                for row in 0..rows {
                    let centre = centre + across * ((f32::from(row) + 0.5) * wide - span / 2.0);
                    // Whether the slope on a side of the row falls to a valley between it and
                    // the next.
                    let valley = |side: f32| {
                        if side > 0.0 { row + 1 < rows } else { row > 0 }
                    };
                    for side in [1.0, -1.0] {
                        // Seen from outside, a slope has the ridge's far end to its right on
                        // one side of it and to its left on the other.
                        let verges = if side > 0.0 {
                            [ends[0].verge(), ends[1].verge()]
                        } else {
                            [ends[1].verge(), ends[0].verge()]
                        };
                        let (hang, profile) = if valley(side) {
                            (0.0, valleyed.clone())
                        } else {
                            (eaves, walled.clone())
                        };
                        let slope = Slope {
                            roof: self.roof,
                            tip: centre + shift + across * side * (half + hang),
                            outward: across * side,
                            length: reach[0] + reach[1],
                            profile,
                            hipped: false,
                            verges,
                            eaves: !valley(side),
                        };
                        slope.build(mesher);
                    }
                    ridge_row(
                        mesher,
                        self.roof,
                        centre + Vec3::Y * rise - along * reach[0],
                        centre + Vec3::Y * rise + along * reach[1],
                    );
                    for (end, toward) in ends.into_iter().zip([-along, along]) {
                        let RidgeEnd::Gabled { past, .. } = end else {
                            continue;
                        };
                        // Seen from outside, the wall has to its right the slope on the side
                        // of the row that lies to the left of the way it faces.
                        let right = if toward.dot(along) > 0.0 { -1.0 } else { 1.0 };
                        let under = |side: f32| {
                            if valley(side) {
                                (valleyed.as_slice(), 0.0)
                            } else {
                                (walled.as_slice(), eaves)
                            }
                        };
                        self.gables.stand(
                            mesher,
                            centre + toward * (length / 2.0 + past),
                            toward,
                            &Self::under_ridge(under(-right), under(right), wide),
                            WallTop::Ridge,
                        );
                    }
                }
            }
            RoofShape::Hip { .. } => {
                // A hip slopes alike on every side, its ridge along the longer.
                let (along, length, span) = if length >= span {
                    (along, length, span)
                } else {
                    (across, span, length)
                };
                let across = along.cross(Vec3::Y);
                let half = span / 2.0;
                let profile = profile(self.roof, self.pitch, half + eaves, eaves);
                let cover = raised(&profile, lift);
                let rise = cover.last().map_or(0.0, |top| top.y);
                let sides = [
                    (across, half, length),
                    (-across, half, length),
                    (along, length / 2.0, span),
                    (-along, length / 2.0, span),
                ];
                for (outward, out, wide) in sides {
                    let slope = Slope {
                        roof: self.roof,
                        tip: centre + outward * (out + eaves),
                        outward,
                        length: wide + eaves * 2.0,
                        profile: profile.clone(),
                        hipped: true,
                        verges: [None, None],
                        eaves: true,
                    };
                    slope.build(mesher);
                }
                let ridge = (length - span) / 2.0;
                ridge_row(
                    mesher,
                    self.roof,
                    centre + Vec3::Y * rise - along * ridge,
                    centre + Vec3::Y * rise + along * ridge,
                );
                for (end, side) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                    let corner = centre
                        + along * end * (length / 2.0 + eaves)
                        + across * side * (half + eaves);
                    let mut from =
                        corner - (along * end + across * side) * cover[0].x + Vec3::Y * cover[0].y;
                    for knee in cover.iter().skip(1) {
                        let to = corner - (along * end + across * side) * knee.x + Vec3::Y * knee.y;
                        ridge_row(mesher, self.roof, from, to);
                        from = to;
                    }
                }
            }
        }
    }

    /// How the end of a ridge `toward` one side of the roof's rectangle is finished, over slopes
    /// `span` across together.
    fn end(&self, toward: Vec3, span: f32) -> RidgeEnd {
        let (beyond, walled) = if toward.x < -0.5 {
            (self.patch.beyond.west, self.patch.walled.west)
        } else if toward.x > 0.5 {
            (self.patch.beyond.east, self.patch.walled.east)
        } else if toward.z < 0.0 {
            (self.patch.beyond.north, self.patch.walled.north)
        } else {
            (self.patch.beyond.south, self.patch.walled.south)
        };
        let beyond = beyond as f32;
        let verge = self.roof.verge.0 as f32;
        if walled {
            RidgeEnd::Joined { runs: 0.0 }
        } else if beyond <= 0.0 {
            RidgeEnd::Gabled { past: 0.0, verge }
        } else if span <= beyond {
            // Roofs of one pitch meet where the narrower's ridge reaches the slope it runs in
            // under: half its own span in, and never past the middle of what it runs under,
            // where that roof's own ridge may lie.
            RidgeEnd::Joined {
                runs: (span / 2.0 + JOINED_RUN).min(beyond / 2.0),
            }
        } else {
            RidgeEnd::Gabled {
                past: beyond,
                verge,
            }
        }
    }

    /// The outline of a wall under a ridge's end, `span` wide: along its foot, then up under the
    /// slope to its `right` and down under the one to its `left`, each as its profile runs
    /// over the wall's end so far in from its tip.
    fn under_ridge(left: (&[Vec2], f32), right: (&[Vec2], f32), span: f32) -> Vec<Vec2> {
        let rake = |(profile, eaves): (&[Vec2], f32)| -> Vec<Vec2> {
            profile
                .iter()
                .filter(|point| point.x > eaves && point.x - eaves < span / 2.0)
                .map(|point| Vec2::new(point.x - eaves, point.y))
                .collect()
        };
        let rise = left.0.last().map_or(0.0, |top| top.y);
        let mut corners = vec![Vec2::new(0.0, 0.0), Vec2::new(span, 0.0)];
        corners.extend(
            rake(right)
                .iter()
                .map(|point| Vec2::new(span - point.x, point.y)),
        );
        corners.push(Vec2::new(span / 2.0, rise));
        corners.extend(rake(left).iter().rev().copied());
        corners
    }
}

impl GableWalls<'_> {
    /// A wall under a roof's end or its high side, standing on the wall under it at `foot`, the
    /// middle of its foot, and facing `outward`: `corners` round it, along its foot and up.
    /// Framed as its wall is, for what it stands `under`.
    fn stand(
        &self,
        mesher: &mut Mesher,
        foot: Vec3,
        outward: Vec3,
        corners: &[Vec2],
        under: WallTop,
    ) {
        let (Some(wall), Some((inside, inside_tile))) = (self.wall, self.inside) else {
            return;
        };
        let Some(FacedWall {
            material,
            tile,
            frame,
            ..
        }) = wall.look.faced()
        else {
            return;
        };
        let wide = corners.iter().map(|corner| corner.x).fold(0.0, f32::max);
        let rise = corners.iter().map(|corner| corner.y).fold(0.0, f32::max);
        if rise <= f32::EPSILON {
            return;
        }
        let right = Vec3::Y.cross(outward);
        let face = Face {
            origin: foot - right * (wide / 2.0),
            right,
            up: Vec3::Y,
        };
        let lay = Lay {
            tile: tile.0 as f32,
            shift: Vec2::ZERO,
            foot: 0.0,
            span: rise,
        };
        mesher.polygon(*material, &face, corners, &[], &lay);
        let thick = wall.thick.0 as f32;
        let back = face.out(-thick).behind(wide);
        let mirrored: Vec<Vec2> = corners
            .iter()
            .map(|corner| Vec2::new(wide - corner.x, corner.y))
            .collect();
        mesher.polygon(
            inside,
            &back,
            &mirrored,
            &[],
            &Lay {
                tile: inside_tile,
                ..lay
            },
        );
        match (frame, under) {
            (Some(frame), WallTop::Ridge) => frame::gable(mesher, frame, &face, wide, rise),
            (Some(frame), WallTop::Slope { near, far }) => {
                frame::under_slope(mesher, frame, &face, wide, (near, far));
            }
            (None, _) => {}
        }
    }
}

/// How the underside of a slope of `roof` rising at `pitch` runs from the tip of its eaves up to
/// its top, `run` in from the tip, measured level, resting on the wall `eaves` in: each point so
/// far in and so high over the wall's top. A foot that kicks out steepens little by little to
/// the slope's pitch.
fn profile(roof: &RoofDef, pitch: f32, run: f32, eaves: f32) -> Vec<Vec2> {
    let mut line = vec![Vec2::ZERO];
    if let Some(flare) = roof.flare.filter(|flare| (flare.over.0 as f32) < run) {
        let step = flare.over.0 as f32 / FLARE_STEPS as f32;
        let kicked = (pitch - flare.flatter.radians().0).max(0.0);
        for at in 0..FLARE_STEPS {
            let share = (at as f32 + 0.5) / FLARE_STEPS as f32;
            let steep = (kicked + (pitch - kicked) * share).tan();
            let last = line[line.len() - 1];
            line.push(last + Vec2::new(step, step * steep));
        }
    }
    let last = line[line.len() - 1];
    line.push(Vec2::new(run, last.y + (run - last.x) * pitch.tan()));
    // The wall carries whichever stretch of the slope passes over it.
    let rest = line
        .windows(2)
        .find(|step| eaves <= step[1].x)
        .map_or(0.0, |step| {
            let wide = (step[1].x - step[0].x).max(f32::EPSILON);
            step[0].y + (step[1].y - step[0].y) * ((eaves - step[0].x) / wide).max(0.0)
        });
    line.into_iter()
        .map(|point| Vec2::new(point.x, point.y - rest))
        .collect()
}

/// The tiles along a ridge or a hip from `from` to `to`: a row of the cover's rolls laid over
/// it. A roof of sheets meets there bare.
fn ridge_row(mesher: &mut Mesher, roof: &RoofDef, from: Vec3, to: Vec3) {
    let RoofCover::Rolls {
        material,
        tile,
        rolls,
        courses,
        proud,
    } = roof.cover
    else {
        return;
    };
    let length = (to - from).length();
    if length <= f32::EPSILON {
        return;
    }
    let way = (to - from) / length;
    let side = way.cross(Vec3::Y).normalize_or_zero();
    let up = side.cross(way);
    let wide = tile.0 as f32 / rolls.max(1) as f32;
    let round = wide * RIDGE_ROUND;
    let course = tile.0 as f32 / courses.max(1) as f32;
    // The row sits astride the ridge, its crown standing twice as proud of it as a tile.
    let sunk = (round - proud.0 as f32 * 2.0).max(0.0);
    let around = |step: usize| {
        let turn = std::f32::consts::PI * step as f32 / RIDGE_STEPS as f32;
        let out = side * turn.cos() + up * turn.sin();
        (
            out * round - up * sunk,
            out,
            step as f32 / RIDGE_STEPS as f32,
        )
    };
    for step in 0..RIDGE_STEPS {
        let (near, near_out, near_share) = around(step);
        let (far, far_out, far_share) = around(step + 1);
        let uv = |share: f32, on: f32| {
            [
                share / rolls.max(1) as f32,
                on / course / courses.max(1) as f32,
            ]
        };
        mesher.quad(
            material,
            [
                vertex(from + near, near_out, uv(near_share, 0.0), [0.0, 1.0]),
                vertex(to + near, near_out, uv(near_share, length), [0.0, 1.0]),
                vertex(to + far, far_out, uv(far_share, length), [0.0, 1.0]),
                vertex(from + far, far_out, uv(far_share, 0.0), [0.0, 1.0]),
            ],
        );
    }
    for (end, facing) in [(from, -way), (to, way)] {
        for step in 0..RIDGE_STEPS {
            let (near, _, near_share) = around(step);
            let (far, _, far_share) = around(step + 1);
            let uv = |share: f32| [share / rolls.max(1) as f32, 0.0];
            facing_triangle(
                mesher,
                material,
                facing,
                [
                    (end - up * sunk, uv(0.5)),
                    (end + near, uv(near_share)),
                    (end + far, uv(far_share)),
                ],
            );
        }
    }
}

/// A roof of one slope over all of a shell: resting `level` high on the wall along the side it
/// falls to, and rising at `pitch` from there over the rest, a wall standing up to it along
/// every other side but where the `higher` storey beside it stands.
struct MonoPitch<'a> {
    roof: &'a RoofDef,
    gables: GableWalls<'a>,
    higher: &'a [Shell],
    level: f32,
    pitch: f32,
    /// The way it falls, level.
    fall: Vec3,
}

impl MonoPitch<'_> {
    fn build(&self, mesher: &mut Mesher, shell: &Shell) {
        let eaves = self.roof.eaves.0;
        // The roof hangs as far over the walls on every side as over the one it falls to.
        let plate = Shell {
            outer: outline::moved_in(&shell.outer, -eaves),
            yards: shell
                .yards
                .iter()
                .map(|yard| outline::moved_in(yard, -eaves))
                .collect(),
        };
        let plates = outline::outside(&[plate], self.higher);
        let fall = DVec2::new(self.fall.x.into(), self.fall.z.into());
        let foot = shell
            .outer
            .iter()
            .map(|corner| corner.dot(fall))
            .fold(f64::MIN, f64::max);
        let steep = self.pitch.tan();
        let rise = |at: DVec2| (foot - at.dot(fall)) as f32 * steep;
        let under = |at: DVec2| Vec3::new(at.x as f32, self.level + rise(at), at.y as f32);
        let sheets = plates
            .iter()
            .filter_map(|plate| outline::patches(plate, &[]))
            .flatten();
        for sheet in sheets {
            let size = sheet.size();
            let (deep, wide) = if fall.x.abs() > 0.5 {
                (size.x as f32, size.y as f32)
            } else {
                (size.y as f32, size.x as f32)
            };
            let slope = Slope {
                roof: self.roof,
                tip: under(sheet.middle() + fall * f64::from(deep / 2.0)),
                outward: self.fall,
                length: wide,
                profile: vec![Vec2::ZERO, Vec2::new(deep, deep * steep)],
                hipped: false,
                verges: [None, None],
                eaves: false,
            };
            slope.build(mesher);
        }
        let facing = Vec3::Y * self.pitch.cos() + self.fall * self.pitch.sin();
        let lift = self.roof.trim.map_or(0.0, |trim| trim.board.0 as f32);
        for ring in plates.iter().flat_map(Shell::rings) {
            for (from, to) in outline::edges(ring) {
                let Some(way) = (to - from).try_normalize() else {
                    continue;
                };
                let out = outline::outward(way);
                if self.stands_past((from + to) / 2.0, out) {
                    continue;
                }
                let outward = Vec3::new(out.x as f32, 0.0, out.y as f32);
                let (low, high) = (under(from), under(to));
                let (over_low, over_high) = (low + facing * lift, high + facing * lift);
                let long = (to - from).length() as f32;
                if let Some(trim) = &self.roof.trim {
                    let tile = trim.tile.0 as f32;
                    facing_quad(
                        mesher,
                        trim.material,
                        outward,
                        [
                            (low, [0.0, lift / tile]),
                            (high, [long / tile, lift / tile]),
                            (over_high, [long / tile, 0.0]),
                            (over_low, [0.0, 0.0]),
                        ],
                    );
                }
                if outward.dot(self.fall) > -0.5 {
                    continue;
                }
                // Along its high side the cover ends in the open: a row of tiles caps it, and
                // sheets show how deep they are.
                match self.roof.cover {
                    RoofCover::Rolls { .. } => ridge_row(mesher, self.roof, over_low, over_high),
                    RoofCover::Sheet {
                        material,
                        tile,
                        thick,
                    } => {
                        let (tile, thick) = (tile.0 as f32, thick.0 as f32);
                        facing_quad(
                            mesher,
                            material,
                            outward,
                            [
                                (over_low, [0.0, thick / tile]),
                                (over_high, [long / tile, thick / tile]),
                                (over_high + facing * thick, [long / tile, 0.0]),
                                (over_low + facing * thick, [0.0, 0.0]),
                            ],
                        );
                    }
                }
            }
        }
        for ring in shell.rings() {
            for (from, to) in outline::edges(ring) {
                let Some(way) = (to - from).try_normalize() else {
                    continue;
                };
                let out = outline::outward(way);
                if self.stands_past((from + to) / 2.0, out) {
                    continue;
                }
                let long = (to - from).length() as f32;
                // Seen from outside, a wall runs from the far end of its edge to the near one.
                let corners: Vec<Vec2> = [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(long, 0.0),
                    Vec2::new(long, rise(from)),
                    Vec2::new(0.0, rise(to)),
                ]
                .into_iter()
                .enumerate()
                .filter(|(at, corner)| *at < 2 || corner.y > f32::EPSILON)
                .map(|(_, corner)| corner)
                .collect();
                let middle = (from + to) / 2.0;
                self.gables.stand(
                    mesher,
                    Vec3::new(middle.x as f32, self.level, middle.y as f32),
                    Vec3::new(out.x as f32, 0.0, out.y as f32),
                    &corners,
                    WallTop::Slope {
                        near: rise(to),
                        far: rise(from),
                    },
                );
            }
        }
    }

    /// Whether the higher storey stands just `out` past `at`, where the roof ends at its wall.
    fn stands_past(&self, at: DVec2, out: DVec2) -> bool {
        self.higher
            .iter()
            .any(|shell| shell.holds(at + out * PAST_AN_EDGE))
    }
}

/// How far past an edge the ground is asked about to tell what stands beyond it.
const PAST_AN_EDGE: f64 = 0.01;

/// How the end of a ridge is finished.
#[derive(Clone, Copy)]
enum RidgeEnd {
    /// A wall stands under it, `past` the end of the roof's rectangle, and the roof hangs
    /// `verge` out over the wall.
    Gabled { past: f32, verge: f32 },
    /// The roof runs `runs` on past the end of its rectangle, in under a roof it meets or up to
    /// a wall it ends at, with nothing closing it.
    Joined { runs: f32 },
}

impl RidgeEnd {
    /// How far past the end of the roof's rectangle the roof runs.
    fn runs(self) -> f32 {
        match self {
            RidgeEnd::Gabled { past, verge } => past + verge,
            RidgeEnd::Joined { runs } => runs,
        }
    }

    /// How far the roof hangs over the wall under the end, none where no wall stands there.
    fn verge(self) -> Option<f32> {
        match self {
            RidgeEnd::Gabled { verge, .. } => Some(verge),
            RidgeEnd::Joined { .. } => None,
        }
    }
}

/// How far past where its ridge meets the slope of a roof it runs in under a roof runs on, so
/// the end of its ridge's tiles lies hidden.
const JOINED_RUN: f32 = 0.3;

/// How many faces round a row of ridge tiles is.
const RIDGE_STEPS: usize = 6;
/// How round a row of ridge tiles is, as a share of how wide a row down a slope is: a ridge
/// tile is the narrower.
const RIDGE_ROUND: f32 = 0.3;
/// How many faces across a row of tiles down a slope is.
const ROLL_STEPS: usize = 4;
/// How far a course's foot stands over the head of the course below it, as a share of how
/// proud a row stands.
const LAP: f32 = 0.3;
/// How many stretches a foot that kicks out steepens over.
const FLARE_STEPS: usize = 5;
/// How far into the wall it stands out of a beam under a roof runs, so no seam shows between
/// them.
const BEAM_SHY: f32 = 0.02;

/// `profile` lifted `by` square to itself, its top carried on to where the profile ends, so the
/// covers of two slopes meet over their ridge as their undersides do under it.
fn raised(profile: &[Vec2], by: f32) -> Vec<Vec2> {
    if by <= 0.0 || profile.len() < 2 {
        return profile.to_vec();
    }
    let facing = |low: Vec2, high: Vec2| {
        let way = (high - low).normalize_or_zero();
        Vec2::new(-way.y, way.x)
    };
    let last = profile.len() - 1;
    let mut raised: Vec<Vec2> = (0..=last)
        .map(|at| {
            let before = (at > 0).then(|| facing(profile[at - 1], profile[at]));
            let after = (at < last).then(|| facing(profile[at], profile[at + 1]));
            let out = match (before, after) {
                (Some(before), Some(after)) => {
                    let between = (before + after).normalize_or_zero();
                    between / between.dot(before).max(0.5)
                }
                (Some(only), None) | (None, Some(only)) => only,
                (None, None) => Vec2::Y,
            };
            profile[at] + out * by
        })
        .collect();
    let (low, high) = (raised[last - 1], raised[last]);
    if high.x - low.x > f32::EPSILON {
        let steep = (high.y - low.y) / (high.x - low.x);
        let top = profile[last].x;
        raised[last] = Vec2::new(top, high.y + (top - high.x) * steep);
    }
    raised
}

/// How far a line running in and up runs in all, measured along it.
fn run_of(line: &[Vec2]) -> f32 {
    line.windows(2)
        .map(|step| (step[1] - step[0]).length())
        .sum()
}

/// The point of `line` `up` it from its foot, measured along it, and the way it runs there.
fn up_along(line: &[Vec2], up: f32) -> (Vec2, Vec2) {
    let mut left = up;
    let mut way = Vec2::X;
    for step in line.windows(2) {
        let long = (step[1] - step[0]).length();
        if long <= f32::EPSILON {
            continue;
        }
        way = (step[1] - step[0]) / long;
        if left <= long {
            return (step[0] + way * left.max(0.0), way);
        }
        left -= long;
    }
    (line.last().copied().unwrap_or_default(), way)
}

/// How far up `line`, measured along it, it has run `inward` from its foot, measured level.
fn up_where(line: &[Vec2], inward: f32) -> f32 {
    let mut up = 0.0;
    for step in line.windows(2) {
        let wide = step[1].x - step[0].x;
        let long = (step[1] - step[0]).length();
        if inward <= step[1].x || wide <= f32::EPSILON {
            return up + long * ((inward - step[0].x) / wide.max(f32::EPSILON)).clamp(0.0, 1.0);
        }
        up += long;
    }
    up
}

/// One slope of a roof: from the tip of its eaves, `tip` in the middle of them at the height
/// the roof rests at, its underside running up and in as `profile` does. Seen from `outward`
/// its eaves are `length` long. A `hipped` slope narrows as it rises, by as much at either end
/// as it has run in. `verges` tells how far it hangs past the wall under its left end and its
/// right: none for an end no wall stands under, which no board closes. One with `eaves` hangs
/// its foot over a wall, closed by a board; one without ends at its foot where a valley or a
/// roof's own edge takes over.
struct Slope<'a> {
    roof: &'a RoofDef,
    tip: Vec3,
    outward: Vec3,
    length: f32,
    profile: Vec<Vec2>,
    hipped: bool,
    verges: [Option<f32>; 2],
    eaves: bool,
}

impl Slope<'_> {
    fn build(&self, mesher: &mut Mesher) {
        // The cover lies on the roof's timber, as deep as its boards.
        let lift = self.roof.trim.map_or(0.0, |trim| trim.board.0 as f32);
        let cover = raised(&self.profile, lift);
        match self.roof.cover {
            RoofCover::Sheet {
                material,
                tile,
                thick,
            } => self.sheets(mesher, &cover, material, tile.0 as f32, thick.0 as f32),
            RoofCover::Rolls {
                material,
                tile,
                rolls,
                courses,
                proud,
            } => self.rolls(
                mesher,
                &cover,
                material,
                tile.0 as f32,
                (rolls.max(1), courses.max(1)),
                proud.0 as f32,
            ),
        }
        self.deck(mesher);
        if let Some(trim) = &self.roof.trim {
            self.boards(mesher, trim, &cover);
            if let Some(every) = trim.purlins {
                self.purlins(mesher, trim, every.0 as f32);
            }
        }
    }

    fn right(&self) -> Vec3 {
        Vec3::Y.cross(self.outward)
    }

    /// The point of the roof `along` the eaves from their left end and `inward` from their tip,
    /// `high` over where the roof rests.
    fn at(&self, along: f32, inward: Vec2) -> Vec3 {
        self.tip + self.right() * (along - self.length / 2.0) - self.outward * inward.x
            + Vec3::Y * inward.y
    }

    /// The way the slope faces between two points of a line up it.
    fn facing(&self, low: Vec2, high: Vec2) -> Vec3 {
        let rise = high - low;
        (self.outward * rise.y + Vec3::Y * rise.x).normalize_or_zero()
    }

    /// The slope covered in rows of tiles.
    fn rolls(
        &self,
        mesher: &mut Mesher,
        line: &[Vec2],
        material: PropMaterialId,
        tile: f32,
        (across, down): (u32, u32),
        proud: f32,
    ) {
        let run = run_of(line);
        let rows = (self.length / (tile / across as f32)).round().max(1.0) as usize;
        let courses = (run / (tile / down as f32)).round().max(1.0) as usize;
        let (wide, long) = (self.length / rows as f32, run / courses as f32);
        let right = self.right();
        let lap = proud * LAP;
        for row in 0..rows {
            let (left, far) = (row as f32 * wide, (row + 1) as f32 * wide);
            let top = if self.hipped {
                let inward = left.min(self.length - far).max(0.0);
                up_where(line, inward).min(run)
            } else {
                run
            };
            let mut below: Option<[Vec3; ROLL_STEPS + 1]> = None;
            for course in 0..courses {
                let foot = course as f32 * long;
                if foot >= top - f32::EPSILON {
                    break;
                }
                let head = ((course + 1) as f32 * long).min(top);
                let ((low, _), (high, _)) = (up_along(line, foot), up_along(line, head));
                let facing = self.facing(low, high);
                let down_slope = right.cross(facing);
                // The row's rounded back at each step across it: how far along, how high over
                // the deck, and the way it faces.
                let round = |step: usize| {
                    let turn = std::f32::consts::PI * step as f32 / ROLL_STEPS as f32;
                    let lean = proud * std::f32::consts::PI / wide * turn.cos();
                    (
                        left + wide * step as f32 / ROLL_STEPS as f32,
                        proud * turn.sin(),
                        (facing - right * lean).normalize_or_zero(),
                    )
                };
                let u =
                    |step: usize| (row as f32 + step as f32 / ROLL_STEPS as f32) / across as f32;
                let v = |up: f32| (run - up) / long / down as f32;
                let worn = |along: f32, up: f32| [along / run, up / run];
                let mut feet = [Vec3::ZERO; ROLL_STEPS + 1];
                let mut heads = [Vec3::ZERO; ROLL_STEPS + 1];
                for step in 0..=ROLL_STEPS {
                    let (along, over, _) = round(step);
                    feet[step] = self.at(along, low) + facing * (over + lap);
                    heads[step] = self.at(along, high) + facing * over;
                }
                for step in 0..ROLL_STEPS {
                    let (near, _, near_way) = round(step);
                    let (next, _, next_way) = round(step + 1);
                    mesher.quad(
                        material,
                        [
                            vertex(feet[step], near_way, [u(step), v(foot)], worn(near, foot)),
                            vertex(
                                feet[step + 1],
                                next_way,
                                [u(step + 1), v(foot)],
                                worn(next, foot),
                            ),
                            vertex(
                                heads[step + 1],
                                next_way,
                                [u(step + 1), v(head)],
                                worn(next, head),
                            ),
                            vertex(heads[step], near_way, [u(step), v(head)], worn(near, head)),
                        ],
                    );
                    // The course's foot stands over what lies below it: the head of the course
                    // under it, or at the eaves the deck.
                    let under = |step: usize| match &below {
                        Some(below) => below[step],
                        None => self.at(round(step).0, low),
                    };
                    let lip = v(foot) + lap / long / down as f32;
                    mesher.quad(
                        material,
                        [
                            vertex(under(step), down_slope, [u(step), lip], worn(near, foot)),
                            vertex(
                                under(step + 1),
                                down_slope,
                                [u(step + 1), lip],
                                worn(next, foot),
                            ),
                            vertex(
                                feet[step + 1],
                                down_slope,
                                [u(step + 1), v(foot)],
                                worn(next, foot),
                            ),
                            vertex(feet[step], down_slope, [u(step), v(foot)], worn(near, foot)),
                        ],
                    );
                }
                // Where a row ends at the roof's edge, the wedge its lap lifts it by is closed.
                for (step, facing_out) in [(0, -right), (ROLL_STEPS, right)] {
                    let edge = round(step).0;
                    if edge > f32::EPSILON && edge < self.length - f32::EPSILON {
                        continue;
                    }
                    facing_triangle(
                        mesher,
                        material,
                        facing_out,
                        [
                            (self.at(edge, low), [u(step), v(foot)]),
                            (feet[step], [u(step), v(foot)]),
                            (heads[step], [u(step), v(head)]),
                        ],
                    );
                }
                below = Some(heads);
            }
        }
    }

    /// The slope covered in sheets `thick` deep.
    fn sheets(
        &self,
        mesher: &mut Mesher,
        line: &[Vec2],
        material: PropMaterialId,
        tile: f32,
        thick: f32,
    ) {
        let run = run_of(line);
        let right = self.right();
        let mut up = 0.0;
        for step in line.windows(2) {
            let (low, high) = (step[0], step[1]);
            let long = (high - low).length();
            let facing = self.facing(low, high);
            let (narrow_low, narrow_high) = self.narrowed(low.x, high.x);
            let corner = |along: f32, at: Vec2, up: f32| {
                vertex(
                    self.at(along, at) + facing * thick,
                    facing,
                    [along / tile, (run - up) / tile],
                    [along / run, up / run],
                )
            };
            mesher.quad(
                material,
                [
                    corner(narrow_low, low, up),
                    corner(self.length - narrow_low, low, up),
                    corner(self.length - narrow_high, high, up + long),
                    corner(narrow_high, high, up + long),
                ],
            );
            if !self.hipped {
                for (along, out) in [(0.0, -right), (self.length, right)] {
                    facing_quad(
                        mesher,
                        material,
                        out,
                        [
                            (self.at(along, low), [0.0, up / tile]),
                            (self.at(along, high), [0.0, (up + long) / tile]),
                            (
                                self.at(along, high) + facing * thick,
                                [thick / tile, (up + long) / tile],
                            ),
                            (
                                self.at(along, low) + facing * thick,
                                [thick / tile, up / tile],
                            ),
                        ],
                    );
                }
            }
            up += long;
        }
        let (tip, next) = (line[0], line[1]);
        let facing = self.facing(tip, next);
        facing_quad(
            mesher,
            material,
            self.outward,
            [
                (self.at(0.0, tip), [0.0, 0.0]),
                (self.at(self.length, tip), [self.length / tile, 0.0]),
                (
                    self.at(self.length, tip) + facing * thick,
                    [self.length / tile, thick / tile],
                ),
                (self.at(0.0, tip) + facing * thick, [0.0, thick / tile]),
            ],
        );
    }

    /// How far in from either end a hipped slope has narrowed where it has run `low` and `high`
    /// in from its tip; a slope under a ridge keeps its width.
    fn narrowed(&self, low: f32, high: f32) -> (f32, f32) {
        if self.hipped {
            (low.min(self.length / 2.0), high.min(self.length / 2.0))
        } else {
            (0.0, 0.0)
        }
    }

    /// The underside of the slope: its trim's lining where it has one, and its cover's own
    /// material without.
    fn deck(&self, mesher: &mut Mesher) {
        let (material, tile) = match (&self.roof.trim, self.roof.cover) {
            (Some(trim), _) => (trim.material, trim.tile.0 as f32),
            (None, RoofCover::Sheet { material, tile, .. })
            | (None, RoofCover::Rolls { material, tile, .. }) => (material, tile.0 as f32),
        };
        let mut up = 0.0;
        for step in self.profile.windows(2) {
            let (low, high) = (step[0], step[1]);
            let long = (high - low).length();
            let facing = -self.facing(low, high);
            let (narrow_low, narrow_high) = self.narrowed(low.x, high.x);
            let corner =
                |along: f32, at: Vec2, up: f32| (self.at(along, at), [along / tile, up / tile]);
            facing_quad(
                mesher,
                material,
                facing,
                [
                    corner(narrow_low, low, up),
                    corner(self.length - narrow_low, low, up),
                    corner(self.length - narrow_high, high, up + long),
                    corner(narrow_high, high, up + long),
                ],
            );
            up += long;
        }
    }

    /// The boards closing the slope's edges between its underside and its `cover`: one along its
    /// eaves, where it has them, and one down each end a wall stands under.
    fn boards(&self, mesher: &mut Mesher, trim: &RoofTrim, cover: &[Vec2]) {
        let tile = trim.tile.0 as f32;
        let (under, over) = (self.profile[0], cover[0]);
        let deep = (over - under).length() / tile;
        let (narrow, _) = self.narrowed(under.x, under.x);
        let long = (self.length - narrow * 2.0) / tile;
        if self.eaves {
            facing_quad(
                mesher,
                trim.material,
                self.outward,
                [
                    (self.at(narrow, under), [0.0, deep]),
                    (self.at(self.length - narrow, under), [long, deep]),
                    (self.at(self.length - narrow, over), [long, 0.0]),
                    (self.at(narrow, over), [0.0, 0.0]),
                ],
            );
        }
        let right = self.right();
        for ((along, out), verge) in [(0.0, -right), (self.length, right)]
            .into_iter()
            .zip(self.verges)
        {
            if verge.is_none() {
                continue;
            }
            let mut up = 0.0;
            for (under, over) in self.profile.windows(2).zip(cover.windows(2)) {
                let long = (under[1] - under[0]).length();
                facing_quad(
                    mesher,
                    trim.material,
                    out,
                    [
                        (self.at(along, under[0]), [up / tile, deep]),
                        (self.at(along, under[1]), [(up + long) / tile, deep]),
                        (self.at(along, over[1]), [(up + long) / tile, 0.0]),
                        (self.at(along, over[0]), [up / tile, 0.0]),
                    ],
                );
                up += long;
            }
        }
    }

    /// The ends of the beams the slope lies on, showing under each of its verges: one where it
    /// rests on its wall and one every `every` up it from there, each as deep as the roof's
    /// boards, from the gable's wall out to as far short of the roof's edge as it is deep.
    fn purlins(&self, mesher: &mut Mesher, trim: &RoofTrim, every: f32) {
        let size = trim.board.0 as f32;
        if every <= f32::EPSILON {
            return;
        }
        let ends = [
            self.verges[0].map(|verge| (size, verge + BEAM_SHY)),
            self.verges[1].map(|verge| (self.length - size, self.length - verge - BEAM_SHY)),
        ];
        let run = run_of(&self.profile);
        let rests = if self.eaves {
            up_where(&self.profile, self.roof.eaves.0 as f32)
        } else {
            0.0
        };
        let right = self.right();
        let mut up = rests;
        while up + size / 2.0 < run {
            let (on, way) = up_along(&self.profile, up);
            let along_slope = -self.outward * way.x + Vec3::Y * way.y;
            let down = -(self.outward * way.y + Vec3::Y * way.x);
            for (from, to) in ends.into_iter().flatten() {
                if (to - from).abs() <= size {
                    continue;
                }
                block(
                    mesher,
                    trim,
                    self.at(from, on) - along_slope * (size / 2.0),
                    [right * (to - from), along_slope * size, down * size],
                );
            }
            up += every;
        }
    }
}

/// A beam of a roof's timber from `corner` along the three `sides` that meet there, its picture
/// running along the first: every face but the one at its far end, which lies in a wall.
fn block(mesher: &mut Mesher, trim: &RoofTrim, corner: Vec3, sides: [Vec3; 3]) {
    let tile = trim.tile.0 as f32;
    let [long, wide, deep] = sides;
    let (length, across, depth) = (
        long.length() / tile,
        wide.length() / tile,
        deep.length() / tile,
    );
    let middle = corner + (long + wide + deep) / 2.0;
    let mut face = |origin: Vec3, right: Vec3, up: Vec3, size: [f32; 2]| {
        let facing = origin + (right + up) / 2.0 - middle;
        facing_quad(
            mesher,
            trim.material,
            facing,
            [
                (origin, [0.0, 0.0]),
                (origin + right, [size[0], 0.0]),
                (origin + right + up, [size[0], size[1]]),
                (origin + up, [0.0, size[1]]),
            ],
        );
    };
    face(corner, long, wide, [length, across]);
    face(corner + deep, long, wide, [length, across]);
    face(corner, long, deep, [length, depth]);
    face(corner + wide, long, deep, [length, depth]);
    face(corner, wide, deep, [across, depth]);
}

/// Four corners in a plane seen from the side `facing` points to, going round either way.
fn facing_quad(
    mesher: &mut Mesher,
    material: PropMaterialId,
    facing: Vec3,
    corners: [(Vec3, [f32; 2]); 4],
) {
    let [a, b, c, d] = corners;
    facing_triangle(mesher, material, facing, [a, b, c]);
    facing_triangle(mesher, material, facing, [a, c, d]);
}

/// Three corners seen from the side `facing` points to, going round either way.
fn facing_triangle(
    mesher: &mut Mesher,
    material: PropMaterialId,
    facing: Vec3,
    corners: [(Vec3, [f32; 2]); 3],
) {
    let [a, b, c] = corners;
    let square = (b.0 - a.0).cross(c.0 - a.0).normalize_or_zero();
    let turned = square.dot(facing) < 0.0;
    let [a, b, c] = if turned { [a, c, b] } else { [a, b, c] };
    let normal = if turned { -square } else { square };
    let corner = |(at, uv): (Vec3, [f32; 2])| vertex(at, normal, uv, [0.0, 1.0]);
    mesher.triangle(material, [corner(a), corner(b), corner(c)]);
}
