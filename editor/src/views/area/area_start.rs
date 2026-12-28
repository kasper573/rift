//! Shapes the untouched ground of a new area can start as, each drawn anew and written as one
//! step. How high a shape rises follows from how wide the area is and how steep a slope still
//! walks, so all of it can be walked.

use engine::core::ground::{GroundHeight, GroundSize, Heightfield};
use engine::core::math::{Rng, smoothstep};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::AreaDef;
use engine::systems::area::scene::SceneNode;

use super::{area_fields, heights, nodes};
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::names::title_of_file;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAs {
    Flat,
    Hills,
    Valley,
    Island,
}

/// Whether nothing has been done to the area's ground: it is flat, nothing is painted or poured
/// and nothing is placed.
pub fn untouched(area: &AreaDef) -> bool {
    let flat = GroundHeight::of(Meters(0.0));
    !holds_a_module(&area.scene)
        && !area.paint.is_said()
        && !area.liquid.is_said()
        && area.heights.sources().into_iter().all(|key| {
            (area.heights.tile_values(key))
                .is_ok_and(|values| values.iter().all(|value| *value == flat))
        })
}

/// Writes `shape` over the untouched ground of the area at `bundle`.
pub fn start_as(editor: &mut Editor, bundle: &str, shape: StartAs) -> Result<(), String> {
    let area = area_fields::read(editor, bundle)
        .ok_or_else(|| format!("{} is no area that reads", title_of_file(bundle)))?;
    if !untouched(&area) {
        return Err("The ground is no longer untouched.".to_owned());
    }
    let ground = Ground::drawn(
        shape,
        area.size,
        area.steepest_walk,
        &mut Rng::from_entropy(),
    );
    let mut shaped = (*area).clone();
    let (lowest, highest) = ground.reaches();
    shaped.relief.lowest.0 = shaped.relief.lowest.0.min(lowest.0.floor());
    shaped.relief.highest.0 = shaped.relief.highest.0.max(highest.0.ceil());
    // Two levels under the coarsest, at most four tiles span the ground however wide it is, and
    // a shape as broad as the area loses nothing at that pitch.
    let level = area.size.top().saturating_sub(2);
    shaped.heights.put_level(level, |column, row| {
        let at = Heightfield::sample_pos(column << level, row << level);
        Some(GroundHeight::of(ground.height(at.x, at.y)))
    });
    let label = format!("Start the ground of {}", editor.name_of(bundle));
    heights::write_ground(
        editor,
        &label,
        bundle,
        (&*area, shaped),
        SceneChanges::default(),
    )
}

fn holds_a_module(scene: &[SceneNode]) -> bool {
    let is_module = |node: &SceneNode| matches!(node, SceneNode::Module(_));
    nodes::find(scene, &is_module).is_some()
}

/// One drawing of a shape over ground of one size.
struct Ground {
    shape: StartAs,
    width: f64,
    depth: f64,
    /// How high it rises over the level it starts from.
    rise: f64,
    seed: u64,
    /// Where along its own waves the drawing begins, in radians.
    phase: f64,
}

impl Ground {
    fn drawn(shape: StartAs, size: GroundSize, steepest: Degrees, rng: &mut Rng) -> Ground {
        let meters = size.meters();
        let shorter = meters.width.min(meters.height);
        // Half as steep as still walks, so wobbles on top of the shape stay walkable.
        let slope = f64::from(steepest.radians().0 / 2.0).tan();
        let run = match shape {
            StartAs::Flat => 0.0,
            StartAs::Hills => shorter / HILLS_ACROSS / 2.0,
            StartAs::Valley => shorter / 4.0,
            StartAs::Island => shorter / 5.0,
        };
        Ground {
            shape,
            width: meters.width,
            depth: meters.height,
            rise: slope * run,
            seed: Rng::random_seed(),
            phase: f64::from(rng.rand_float()) * std::f64::consts::TAU,
        }
    }

    fn reaches(&self) -> (Meters, Meters) {
        let lowest = match self.shape {
            StartAs::Island => -self.rise / 2.0,
            _ => 0.0,
        };
        (Meters(lowest), Meters(self.rise))
    }

    fn height(&self, x: f64, y: f64) -> Meters {
        let x = x.clamp(0.0, self.width);
        let y = y.clamp(0.0, self.depth);
        Meters(match self.shape {
            StartAs::Flat => 0.0,
            StartAs::Hills => self.rise * self.hills(x, y),
            StartAs::Valley => self.rise * self.valley(x, y),
            StartAs::Island => self.rise * (1.5 * self.island(x, y) - 0.5),
        })
    }

    /// Smooth noise from 0 to 1.
    fn hills(&self, x: f64, y: f64) -> f64 {
        let cell = self.width.min(self.depth) / HILLS_ACROSS;
        let (column, row) = ((x / cell).floor(), (y / cell).floor());
        let ease = |along: f64| f64::from(smoothstep(0.0, 1.0, along as f32));
        let (east, south) = (ease(x / cell - column), ease(y / cell - row));
        let corner = |dx: u64, dy: u64| {
            let lattice = (column as u64 + dx) << 32 | (row as u64 + dy);
            f64::from(Rng::for_world(self.seed, lattice).rand_float())
        };
        let north = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * east;
        let under = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * east;
        north + (under - north) * south
    }

    /// 0 on the floor that winds along the longer side, 1 at the sides.
    fn valley(&self, x: f64, y: f64) -> f64 {
        let (along, across, long, short) = if self.width >= self.depth {
            (x, y, self.width, self.depth)
        } else {
            (y, x, self.depth, self.width)
        };
        let wind = (along / long * std::f64::consts::TAU + self.phase).sin() * short / 8.0;
        let off = (across - short / 2.0 - wind).abs() / (short / 2.0);
        f64::from(smoothstep(0.0, 1.0, off.min(1.0) as f32))
    }

    /// 1 in the middle, 0 from the shore of the area outward, its coast uneven.
    fn island(&self, x: f64, y: f64) -> f64 {
        let (east, south) = (x - self.width / 2.0, y - self.depth / 2.0);
        let coast = 1.0 + 0.15 * (3.0 * south.atan2(east) + self.phase).sin();
        let out = (2.0 * east / self.width).hypot(2.0 * south / self.depth) * coast;
        1.0 - f64::from(smoothstep(0.0, 1.0, out.min(1.0) as f32))
    }
}

/// How many hills stand across the shorter side.
const HILLS_ACROSS: f64 = 4.0;
