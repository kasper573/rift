//! How far a coarser stand-in for a mesh may stray from its shape, and the stand-ins themselves:
//! the triangles of a mesh, coarser and coarser, each with how far its shape strays, so a mesh far
//! off the eye draws with no more triangles than its pixels show.

use meshopt::SimplifyOptions;
use serde::{Deserialize, Serialize};

use crate::core::content::version;
use crate::core::derived::{self, DerivedKey};
use crate::core::render::camera::FEWEST_PIXELS;
use crate::core::units::Meters;

/// How wide a node of the tree an area's props stand in stands at the most, as a share of how
/// near any eye may come to it: a node wider is split into its four, so however far a view
/// reaches it stands a few nodes for each doubling of the distance.
pub const SPLIT_SHARE: f64 = 0.5;

/// The crowd a prop's seed tells, in its second byte: how many props a square metre of its
/// source strews that show at least as large as it, the count a node keeps it by. A view draws
/// a prop only while a node as wide as [`SPLIT_SHARE`] of its distance would keep it, which every
/// node that may stand there does, so what it draws follows the distance alone, whichever node
/// stands. The byte tells the crowd's octaves from `CROWD_LEAST` up, `CROWD_STEPS` to an octave,
/// rounded up, so a prop is never told sparser than it stands; 0 tells none, which no count thins.
pub const CROWD_LEAST: f32 = -26.0;
pub const CROWD_STEPS: f32 = 7.0;

/// The byte a seed tells `crowd`, props a square metre, by: see [`CROWD_LEAST`].
pub fn crowd_code(crowd: f64) -> u32 {
    if crowd <= 0.0 {
        return 0;
    }
    ((crowd.log2() - f64::from(CROWD_LEAST)) * f64::from(CROWD_STEPS))
        .ceil()
        .clamp(1.0, 255.0) as u32
}

/// How many pixels across a thing among many alike must span for the view to tell it apart from
/// its neighbours: smaller, some of them may be dropped and the rest grown to this size, and the
/// crowd looks the same.
pub const GRAIN_PIXELS: f32 = 2.0;

/// The share of the things alike spanning `grains` of the grain that a view draws, each grown to
/// the grain: every one spanning it, of the smaller as few as cover as much ground once grown,
/// and under that ever fewer down to none of those spanning [`FEWEST_PIXELS`], so a crowd thins
/// out to nothing where it is too small to show rather than ends at a line.
pub fn share_drawn(grains: f64) -> f64 {
    let spanned = grains.min(1.0).powi(2);
    spanned.min(2.0 * (spanned - fewest_spanned())).max(0.0)
}

/// The coarsest grain a view still draws a thing `across` at, in the unit `across` is in, where
/// the thing's seed draws `share`: what [`share_drawn`] says, the other way round.
pub fn coarsest_grain_drawn_at(across: f64, share: f64) -> f64 {
    across / share.max(share / 2.0 + fewest_spanned()).sqrt()
}

/// How much of a grain's square the smallest thing a view draws spans.
fn fewest_spanned() -> f64 {
    f64::from(FEWEST_PIXELS / GRAIN_PIXELS).powi(2)
}

/// The share of the horizon over which the far field thins out to nothing at it, by the props'
/// seeds in the kernel and by the canopy over the ground.
const HORIZON_BAND: f32 = 0.2;

/// The share of how far off the eye covers stand over which they thin out to nothing, by their
/// seeds: wide enough that a view drawing back sees them go a few at a time.
const COVER_BAND: f32 = 0.25;

/// Where covers begin to thin out toward `covered` off the eye, and `covered`, in metres: 0 and 0
/// for as far as they stand.
pub fn cover_band(covered: Option<Meters>) -> (f32, f32) {
    covered.map_or((0.0, 0.0), |covered| {
        let end = covered.0 as f32;
        (end * (1.0 - COVER_BAND), end)
    })
}

/// Where the far field begins to thin toward a horizon `horizon` off the eye, and the horizon,
/// in metres: 0 and 0 for none.
pub fn horizon_band(horizon: Option<Meters>) -> (f32, f32) {
    horizon.map_or((0.0, 0.0), |horizon| {
        (
            (horizon.0 * f64::from(1.0 - HORIZON_BAND)) as f32,
            horizon.0 as f32,
        )
    })
}

/// How far a stand-in's shape may stray from its mesh's, in pixels of the view it is seen in,
/// where the stand-in is seen on its own: a model's impostor, baked from the levels within it.
pub(super) const STRAY_PIXELS: f32 = 0.5;

/// How far a level of a prop's model may stray from its mesh in the view that draws it: twice
/// what a stand-in is held to on its own. A prop stands among its kind, in grass, scrub or wood,
/// where the eye reads the crowd and not a blade's edge, and a level that strays less than this
/// costs triangles that show no difference there, most of them in the nearest tufts; at two
/// pixels the tufts' coarser levels drop blades the crowd does miss.
pub(super) const DRAWN_STRAY_PIXELS: f32 = 1.0;

/// The triangles of the mesh `indices` draw over `positions`, as it is and then coarser and
/// coarser: halved each time while the simplifier still can, collapsing across the seams of its
/// texture coordinates and normals where how far they slide (`surface`) adds little to how far its
/// shape moves, each with how far its shape strays from the mesh's, in the mesh's own units. Every
/// level lists its triangles in the order that has a GPU work out the fewest of its vertices
/// again. Worked out once for a mesh and kept in the derived store, as the model is loaded again
/// and again.
pub(super) fn levels(
    indices: &[u32],
    positions: &[[f32; 3]],
    surface: Surface,
) -> Vec<(Vec<u32>, f32)> {
    let attributes = attributes_of(positions.len(), surface);
    let kept = DerivedKey::of(
        KIND,
        [
            version::build().as_bytes(),
            bytemuck::cast_slice(indices),
            bytemuck::cast_slice(positions),
            bytemuck::cast_slice(&attributes),
        ],
    );
    let store = derived::store();
    if let Some(levels) = store
        .and_then(|store| store.read(&kept))
        .and_then(|bytes| postcard::from_bytes::<Levels>(&bytes).ok())
    {
        return levels.0;
    }
    let levels = Levels(
        std::iter::once((indices.to_vec(), 0.0))
            .chain(coarser(indices, positions, &attributes))
            .map(|(level, strays)| {
                (
                    meshopt::optimize_vertex_cache(&level, positions.len()),
                    strays,
                )
            })
            .collect(),
    );
    if let Some(store) = store
        && let Ok(bytes) = postcard::to_allocvec(&levels)
    {
        store.write(&kept, &bytes);
    }
    levels.0
}

/// What a mesh's surface carries besides its shape, for [`levels`] to keep: its texture
/// coordinates and normals, where it has them.
#[derive(Clone, Copy, Default)]
pub(super) struct Surface<'a> {
    pub uvs: Option<&'a [[f32; 2]]>,
    pub normals: Option<&'a [[f32; 3]]>,
}

/// What the derived store keeps a mesh's levels as.
const KIND: &str = "mesh levels";

/// A mesh's levels, as [`levels`] gives them.
#[derive(Serialize, Deserialize)]
struct Levels(Vec<(Vec<u32>, f32)>);

/// The attributes of each of `vertices` vertices the simplifier weighs: texture coordinates, then
/// normal.
fn attributes_of(vertices: usize, surface: Surface) -> Vec<f32> {
    (0..vertices)
        .flat_map(|vertex| {
            let [u, v] = surface.uvs.map_or([0.0; 2], |uvs| uvs[vertex]);
            let [x, y, z] = surface.normals.map_or([0.0; 3], |normals| normals[vertex]);
            [u, v, x, y, z]
        })
        .collect()
}

fn coarser(indices: &[u32], positions: &[[f32; 3]], attributes: &[f32]) -> Vec<(Vec<u32>, f32)> {
    let weights = [
        UV_WEIGHT,
        UV_WEIGHT,
        NORMAL_WEIGHT,
        NORMAL_WEIGHT,
        NORMAL_WEIGHT,
    ];
    let unlocked = vec![false; positions.len()];
    let mut levels: Vec<(Vec<u32>, f32)> = Vec::new();
    let mut triangles = indices.len() / 3;
    loop {
        let target = triangles / 2;
        if target == 0 {
            return levels;
        }
        // Each level halves the one before it rather than the whole mesh again, so the chain
        // costs about two passes over the mesh however many levels it has; how far it strays is
        // then at most what each step strayed, added up.
        let (finer, strayed) = levels.last().map_or((indices, 0.0), |(finer, strays)| {
            (finer.as_slice(), *strays)
        });
        let mut strays = 0.0;
        let kept = meshopt::simplify_with_attributes_and_locks_decoder(
            finer,
            positions,
            attributes,
            &weights,
            weights.len() * std::mem::size_of::<f32>(),
            &unlocked,
            target * 3,
            f32::MAX,
            SimplifyOptions::Permissive | SimplifyOptions::ErrorAbsolute,
            Some(&mut strays),
        );
        let kept_triangles = kept.len() / 3;
        if kept_triangles == 0 || kept_triangles * 4 > triangles * 3 {
            return levels;
        }
        levels.push((kept, strayed + strays));
        triangles = kept_triangles;
    }
}

/// How much a slide of the texture coordinates and a turn of the normals weigh against the
/// shape's own moves, within the range meshoptimizer recommends for attributes spanning 0 to 1.
const UV_WEIGHT: f32 = 0.1;

const NORMAL_WEIGHT: f32 = 0.05;
