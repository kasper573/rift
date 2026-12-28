//! What the ground of an area is painted with: each terrain and liquid lying on it, with its share
//! of the area, counted off the frame once for each picture of the area.

use std::sync::{Arc, OnceLock};

use engine::core::content::Content;
use engine::core::ground::{Level, SAMPLES_PER_METER};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::core::work::{OffFrame, Work, WorkStep};
use engine::systems::area::Area;
use ui::egui;

use super::{AreaSnapshot, Pictured};
use crate::pools::PooledWork;

/// A terrain or a liquid of an area's ground.
#[derive(Clone, Debug)]
pub struct GroundShare {
    /// The file of the terrain or the liquid.
    pub path: String,
    /// How much of the area it lies on top of, from none to all of it.
    pub share: f32,
    /// Round the largest stretch it lies on.
    pub most: Rect<Meters>,
}

/// An area asked about, and its shares once counted.
type Asked = (Arc<Area>, Arc<OnceLock<Arc<[GroundShare]>>>);

/// The shares of the area a view shows, kept while its picture stays.
#[derive(Default)]
pub(crate) struct KeptShares {
    asked: Option<Asked>,
    last: Arc<[GroundShare]>,
}

impl KeptShares {
    /// The shares counted last.
    pub(crate) fn last(&self) -> Arc<[GroundShare]> {
        self.last.clone()
    }

    /// The shares of the area of `snapshot`: those of the picture before until this one's are
    /// counted, none before the first, and none for a bundle that is no area.
    pub(crate) fn of(
        &mut self,
        work: &Work,
        ctx: &egui::Context,
        snapshot: &AreaSnapshot,
    ) -> Arc<[GroundShare]> {
        if !matches!(snapshot.pictured, Pictured::Area(_)) {
            return Arc::default();
        }
        let area = &snapshot.picture.area;
        let asked = self
            .asked
            .as_ref()
            .filter(|(counted, _)| Arc::ptr_eq(counted, area));
        match asked {
            Some((_, shares)) => {
                if let Some(shares) = shares.get() {
                    self.last = shares.clone();
                }
            }
            None => {
                let shares = Arc::new(OnceLock::new());
                self.asked = Some((area.clone(), shares.clone()));
                let (area, content, ctx) = (area.clone(), snapshot.content.clone(), ctx.clone());
                // Among the passes a picture waits on, reading a whole area would hold it up.
                COUNTING.spawn(work, move |off| {
                    shares.get_or_init(|| count((&area, off), &content).into());
                    ctx.request_repaint();
                });
            }
        }
        self.last.clone()
    }
}

static COUNTING: PooledWork = PooledWork::behind("Measuring the ground", WorkStep::Refining);

/// About how many samples of the ground are read for the shares, however large the area.
const SAMPLES: u64 = 1 << 18;

/// Each terrain and liquid lying on top of `area`'s ground, the terrains first, each the most
/// first.
fn count((area, off): (&Area, &OffFrame), content: &Content) -> Vec<GroundShare> {
    let (width, height) = area.paint.size().paint_pixels();
    let mut level = 0u8;
    while u64::from(width.div_ceil(1 << level)) * u64::from(height.div_ceil(1 << level)) > SAMPLES {
        level += 1;
    }
    let (columns, rows) = (width.div_ceil(1 << level), height.div_ceil(1 << level));
    let lying = lying((area, off), level, columns, rows);
    let paths: Vec<&str> = (area.terrains.iter().map(|terrain| terrain.path(content)))
        .chain(area.liquids.iter().map(|liquid| liquid.path(content)))
        .collect();
    let spacing = f64::from(1u32 << level) / f64::from(SAMPLES_PER_METER);
    let mut samples = vec![0u64; paths.len()];
    for &what in &lying {
        samples[usize::from(what)] += 1;
    }
    let largest = largest_stretches(&lying, columns as usize, paths.len());
    let mut shares: Vec<(bool, GroundShare)> = paths
        .iter()
        .enumerate()
        .filter_map(|(what, path)| {
            let ([left, top], [right, bottom]) = largest[what]?;
            let corner = Pos::new(
                GROUND_ORIGIN.x + left as f64 * spacing,
                GROUND_ORIGIN.y + top as f64 * spacing,
            );
            let size = Size::new(
                (right - left + 1) as f64 * spacing,
                (bottom - top + 1) as f64 * spacing,
            );
            let share = GroundShare {
                path: (*path).to_owned(),
                share: samples[what] as f32 / lying.len() as f32,
                most: Rect::new(corner, size),
            };
            Some((what >= area.terrains.len(), share))
        })
        .collect();
    shares.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.share.total_cmp(&a.1.share)));
    shares.into_iter().map(|(_, share)| share).collect()
}

/// What lies on top of each sample of `level`, row by row: the index of a terrain, or past the
/// terrains that of the liquid standing over it.
fn lying((area, off): (&Area, &OffFrame), level: u8, columns: u32, rows: u32) -> Vec<u16> {
    let terrains = area.terrains.len();
    let painted = area
        .laid()
        .whole(off)
        .block_at(level, (0, 0), columns, rows);
    let liquids = area
        .liquid_map
        .whole(off)
        .block_at(level, (0, 0), columns, rows);
    let ground = area
        .heights
        .whole(off)
        .block_at(level, (0, 0), columns + 1, rows + 1);
    let surface = area
        .liquid
        .whole(off)
        .block_at(level, (0, 0), columns + 1, rows + 1);
    let across = columns as usize + 1;
    let depth = |corner: usize| {
        let ground = ground[corner].meters().0;
        surface[corner]
            .height()
            .map_or(-1.0, |surface| surface.0 - ground)
    };
    (0..(columns * rows) as usize)
        .map(|at| {
            let (column, row) = (at % columns as usize, at / columns as usize);
            let corner = row * across + column;
            let wet = depth(corner)
                + depth(corner + 1)
                + depth(corner + across)
                + depth(corner + across + 1)
                > 0.0;
            let what = if wet && !area.liquids.is_empty() {
                terrains + usize::from(liquids[at]).min(area.liquids.len() - 1)
            } else {
                usize::from(painted[at]).min(terrains.saturating_sub(1))
            };
            what as u16
        })
        .collect()
}

/// A stretch's first and last sample, across and down.
type Bounds = ([usize; 2], [usize; 2]);

/// The bounds of the largest stretch of samples side by side holding each of `kinds` values.
fn largest_stretches(lying: &[u16], across: usize, kinds: usize) -> Vec<Option<Bounds>> {
    let mut largest: Vec<Option<(usize, Bounds)>> = vec![None; kinds];
    let mut seen = vec![false; lying.len()];
    let mut stack = Vec::new();
    for start in 0..lying.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let what = lying[start];
        let mut size = 0;
        let mut bounds: Bounds = ([usize::MAX; 2], [0; 2]);
        while let Some(at) = stack.pop() {
            size += 1;
            let (column, row) = (at % across, at / across);
            bounds.0 = [bounds.0[0].min(column), bounds.0[1].min(row)];
            bounds.1 = [bounds.1[0].max(column), bounds.1[1].max(row)];
            let beside = [
                (column > 0).then(|| at - 1),
                (column + 1 < across).then(|| at + 1),
                at.checked_sub(across),
                Some(at + across).filter(|&below| below < lying.len()),
            ];
            for next in beside.into_iter().flatten() {
                if !seen[next] && lying[next] == what {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        let held = &mut largest[usize::from(what)];
        if held.is_none_or(|(most, _)| size > most) {
            *held = Some((size, bounds));
        }
    }
    largest
        .into_iter()
        .map(|held| held.map(|(_, bounds)| bounds))
        .collect()
}
