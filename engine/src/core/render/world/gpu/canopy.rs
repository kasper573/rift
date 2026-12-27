//! What the props standing over the ground look like from above, for the ground to show where the
//! view thins them away. Each level of the ground's clipmap holds the canopy over its own window,
//! worked out from the spots of the canopy that reach into the pieces read, so however large the
//! ground, only the canopy over what the views hold is ever worked out.

use std::collections::HashMap;

use bevy::color::{LinearRgba, Srgba};
use bevy::math::Vec3;
use rstar::{AABB, RTree, RTreeObject};

use crate::core::ground::ClumpField;
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// The widest a canopy texel's props are told to be: an extent past it reads as this wide.
pub const CANOPY_EXTENT_MAX: Meters = Meters(256.0);

/// The most side cover a canopy texel tells: props showing that much of themselves from the side
/// leave nothing of the ground between them to a view at any slant.
pub const CANOPY_SIDE_MAX: f32 = 16.0;

/// The canopy keeps the props over a texel in bands of their extent, so the view thins each band
/// on its own: a band holds the props up to its extent that the band below doesn't, the last
/// every wider one. A level keeps each band in a layer of its own.
pub const CANOPY_BANDS: [Meters; 4] = [Meters(1.0), Meters(4.0), Meters(16.0), Meters(64.0)];

/// The samples of a level along a canopy texel's side: squares of 8, which the view, drawing
/// each level of the ground as far off as it shows its samples alike, sees no coarser than the
/// props it thins away.
pub const CANOPY_TEXEL_SAMPLES: u32 = 8;

/// Something standing over the ground as it shows from above: over `region`, props `extent`
/// wide, `per_square_meter` of them, hide `cover` of the ground, in `color`, linear, turning
/// back `lit` of a light from above beside flat ground of that colour. Seen from the side they
/// show `side` square metres of themselves a square metre of the ground, which is what hides
/// the ground behind them from a view at a slant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanopySpot {
    pub region: Rect<Meters>,
    pub cover: f32,
    pub side: f32,
    pub color: Vec3,
    pub lit: f32,
    pub extent: Meters,
    pub per_square_meter: f32,
}

/// What a stand of a terrain looks like from above wherever the terrain paints the ground: its
/// props, `per_square_meter` of them where it grows thickest, hide `cover` of it there, in
/// `color`, linear, lit as a spot's are, each `extent` wide, showing `side` of themselves from
/// the side as a spot's do, and as much less of it all as `thick` has it grow thinner.
#[derive(Clone, Debug, PartialEq)]
pub struct StandLook {
    pub cover: f32,
    pub side: f32,
    pub color: Vec3,
    pub lit: f32,
    pub extent: Meters,
    pub per_square_meter: f32,
    pub thick: Option<ClumpField>,
}

/// Every spot of the canopy over an area's ground, filed by where it lies, and the looks of the
/// stands each terrain grows, by the terrain's place among those the paint names.
pub struct Canopy {
    spots: RTree<Filed>,
    stands: Vec<Vec<StandLook>>,
}

/// The canopy over a stretch of a level as the GPU takes it, band after band: the colours of
/// each band with how much of the ground they cover, in sRGB, and of its props how wide they
/// are and how far apart they stand, each as a share of [`CANOPY_EXTENT_MAX`], how much of
/// themselves they show from the side, as a share of [`CANOPY_SIDE_MAX`], and how much of a
/// light from above they turn back, in 16 bits each of a texel of four, row by row.
pub struct CanopyBytes {
    pub colors: Vec<u8>,
    pub props: Vec<u8>,
}

impl Canopy {
    pub fn new(spots: impl IntoIterator<Item = CanopySpot>, stands: Vec<Vec<StandLook>>) -> Canopy {
        Canopy {
            stands,
            spots: RTree::bulk_load(
                spots
                    .into_iter()
                    .filter(|spot| spot.cover > 0.0 && !spot.region.is_empty())
                    .map(Filed)
                    .collect(),
            ),
        }
    }

    /// Whether a terrain grows a stand, so the canopy over a tile follows its paint.
    pub fn grows(&self) -> bool {
        self.stands.iter().any(|stands| !stands.is_empty())
    }

    /// The ground where this canopy and `before` differ: the region of every spot one holds more
    /// of than the other; none when their stands differ, as that changes all the ground.
    pub fn changed_from(&self, before: &Canopy) -> Option<Vec<Rect<Meters>>> {
        if self.stands != before.stands {
            return None;
        }
        // As many of each, since alike spots lie over one another: panes a storey apart do.
        let counts = |canopy: &Canopy| -> HashMap<SpotKey, u32> {
            let mut counts = HashMap::new();
            for Filed(spot) in &canopy.spots {
                *counts.entry(SpotKey::of(spot)).or_default() += 1;
            }
            counts
        };
        let (now, then) = (counts(self), counts(before));
        let regions = |canopy: &Canopy| -> Vec<Rect<Meters>> {
            canopy
                .spots
                .iter()
                .filter(|Filed(spot)| {
                    let key = SpotKey::of(spot);
                    now.get(&key) != then.get(&key)
                })
                .map(|filed| filed.0.region)
                .collect()
        };
        let mut changed = regions(self);
        changed.extend(regions(before));
        Some(changed)
    }

    /// The canopy over `bounds`, in `across` × `down` texels: where more than one spot or stand
    /// covers a texel their colours and extents are weighed by how much each covers, and the
    /// cover tops out at the whole texel. Its stands grow where `painted` lays their terrains:
    /// the terrain at each pixel of the level under `bounds`, [`CANOPY_TEXEL_SAMPLES`] a texel
    /// each way, row by row.
    pub fn over(
        &self,
        bounds: Rect<Meters>,
        (across, down): (usize, usize),
        painted: &[u8],
    ) -> CanopyBytes {
        let texel = bounds.size.width / across as f64;
        let band_texels = across * down;
        let texels = band_texels * CANOPY_BANDS.len();
        let mut covers = vec![0.0f32; texels];
        let mut colors = vec![Vec3::ZERO; texels];
        let mut extents = vec![0.0f32; texels];
        let mut strewn = vec![0.0f32; texels];
        let mut sides = vec![0.0f32; texels];
        let mut lits = vec![0.0f32; texels];
        let envelope = AABB::from_corners(
            [bounds.min_x(), bounds.min_y()],
            [bounds.max_x(), bounds.max_y()],
        );
        for Filed(spot) in self.spots.locate_in_envelope_intersecting(envelope) {
            let Some(within) = spot.region.intersection(&bounds) else {
                continue;
            };
            let band = band_of(spot.extent) * band_texels;
            let cells = |low: f64, high: f64, origin: f64, count: usize| {
                let first = ((low - origin) / texel).floor().max(0.0) as usize;
                let past = (((high - origin) / texel).ceil().max(0.0) as usize).min(count);
                first..past
            };
            for row in cells(within.min_y(), within.max_y(), bounds.min_y(), down) {
                for column in cells(within.min_x(), within.max_x(), bounds.min_x(), across) {
                    let cell = Rect::new(
                        Pos::new(
                            bounds.min_x() + column as f64 * texel,
                            bounds.min_y() + row as f64 * texel,
                        ),
                        Size::new(texel, texel),
                    );
                    let Some(overlap) = cell.intersection(&within) else {
                        continue;
                    };
                    let overlaps = (overlap.area() / (texel * texel)) as f32;
                    let share = spot.cover * overlaps;
                    let at = band + row * across + column;
                    covers[at] += share;
                    colors[at] += spot.color * share;
                    extents[at] += spot.extent.0 as f32 * share;
                    strewn[at] += spot.per_square_meter * overlaps;
                    sides[at] += spot.side * overlaps;
                    lits[at] += spot.lit * share;
                }
            }
        }
        if self.grows() {
            let per_texel = CANOPY_TEXEL_SAMPLES as usize;
            let pixels_across = across * per_texel;
            let pixel_share = 1.0 / (per_texel * per_texel) as f32;
            // How thick each stand met in the texel at hand grows there, by its terrain's slot
            // and its place among that terrain's stands: a texel meets few, each at many pixels.
            let mut thick: Vec<(usize, usize, f32)> = Vec::new();
            for within in 0..band_texels {
                thick.clear();
                let (texel_column, texel_row) = (within % across, within / across);
                let middle = Pos::new(
                    bounds.min_x() + (texel_column as f64 + 0.5) * texel,
                    bounds.min_y() + (texel_row as f64 + 0.5) * texel,
                );
                for pixel in 0..per_texel * per_texel {
                    let column = texel_column * per_texel + pixel % per_texel;
                    let row = texel_row * per_texel + pixel / per_texel;
                    let Some(&painted) = painted.get(row * pixels_across + column) else {
                        continue;
                    };
                    let slot = usize::from(painted);
                    let Some(looks) = self.stands.get(slot) else {
                        continue;
                    };
                    for (index, look) in looks.iter().enumerate() {
                        let grown = look.thick.as_ref().map_or(1.0, |field| {
                            let known = thick
                                .iter()
                                .find(|(of, stand, _)| (*of, *stand) == (slot, index))
                                .map(|known| known.2);
                            known.unwrap_or_else(|| {
                                let grown = field.over(middle, Meters(texel)) as f32;
                                thick.push((slot, index, grown));
                                grown
                            })
                        });
                        let at = band_of(look.extent) * band_texels + within;
                        let share = look.cover * grown * pixel_share;
                        covers[at] += share;
                        colors[at] += look.color * share;
                        extents[at] += look.extent.0 as f32 * share;
                        strewn[at] += look.per_square_meter * grown * pixel_share;
                        sides[at] += look.side * grown * pixel_share;
                        lits[at] += look.lit * share;
                    }
                }
            }
        }
        let mut laid = CanopyBytes {
            colors: vec![0; texels * 4],
            props: vec![0; texels * 8],
        };
        for (at, &covered) in covers
            .iter()
            .enumerate()
            .filter(|(_, covered)| **covered > 0.0)
        {
            let color = colors[at] / covered;
            let srgb = Srgba::from(LinearRgba::new(color.x, color.y, color.z, 1.0));
            let byte = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
            laid.colors[at * 4..at * 4 + 4].copy_from_slice(&[
                byte(srgb.red),
                byte(srgb.green),
                byte(srgb.blue),
                byte(covered),
            ]);
            let told = |share: f32| {
                ((share.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16).to_le_bytes()
            };
            let widest = CANOPY_EXTENT_MAX.0 as f32;
            let apart = strewn[at].max(f32::MIN_POSITIVE).sqrt().recip();
            let props = [
                told(extents[at] / covered / widest),
                told(apart / widest),
                told(sides[at] / CANOPY_SIDE_MAX),
                told(lits[at] / covered),
            ];
            laid.props[at * 8..at * 8 + 8].copy_from_slice(props.as_flattened());
        }
        laid
    }
}

/// The band of [`CANOPY_BANDS`] props `extent` wide belong to.
fn band_of(extent: Meters) -> usize {
    CANOPY_BANDS
        .iter()
        .position(|band| extent < *band)
        .unwrap_or(CANOPY_BANDS.len() - 1)
}

struct Filed(CanopySpot);

impl RTreeObject for Filed {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> AABB<[f64; 2]> {
        let region = self.0.region;
        AABB::from_corners(
            [region.min_x(), region.min_y()],
            [region.max_x(), region.max_y()],
        )
    }
}

/// A spot told apart from every other by the bits of its values.
#[derive(PartialEq, Eq, Hash)]
struct SpotKey([u64; 9]);

impl SpotKey {
    fn of(spot: &CanopySpot) -> SpotKey {
        let region = spot.region;
        SpotKey([
            region.origin.x.to_bits(),
            region.origin.y.to_bits(),
            region.size.width.to_bits(),
            region.size.height.to_bits(),
            u64::from(spot.cover.to_bits()) << 32 | u64::from(spot.per_square_meter.to_bits()),
            u64::from(spot.color.x.to_bits()) << 32 | u64::from(spot.color.y.to_bits()),
            u64::from(spot.color.z.to_bits()),
            spot.extent.0.to_bits(),
            u64::from(spot.side.to_bits()) << 32 | u64::from(spot.lit.to_bits()),
        ])
    }
}
