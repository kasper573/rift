//! What the props standing over the ground look like from above, for the ground to show where the
//! view thins them away. Each atlas slot holds the canopy over its own tile, worked out from the
//! spots of the canopy that reach into it, so however large the ground, only the canopy over the
//! tiles the views want is ever worked out.

use std::collections::HashSet;

use bevy::color::{LinearRgba, Srgba};
use bevy::math::Vec3;
use rstar::{AABB, RTree, RTreeObject};

use crate::core::ground::{PaintMap, TILE_PIXELS, TileKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// The widest a canopy texel's props are told to be: an extent past it reads as this wide.
pub const CANOPY_EXTENT_MAX: Meters = Meters(256.0);

/// The canopy keeps the props over a texel in bands of their extent, so the view thins each band
/// on its own: a band holds the props up to its extent that the band below doesn't, the last
/// every wider one. A slot lays its four bands out two by two.
pub const CANOPY_BANDS: [Meters; 4] = [Meters(1.0), Meters(4.0), Meters(16.0), Meters(64.0)];

/// The texels along a band's side of a slot's canopy: a tile's 512 samples in squares of 8, which
/// the view, drawing each level of the ground as far off as it shows its samples alike, sees no
/// coarser than the props it thins away.
pub const CANOPY_SIDE: u32 = 64;

/// The texels along a slot's canopy, its bands two by two.
pub const CANOPY_TEXELS: u32 = CANOPY_SIDE * 2;

/// The bytes a slot's canopy takes: its colours and its extents.
pub const CANOPY_BYTES: usize = (CANOPY_TEXELS * CANOPY_TEXELS) as usize * 6;

/// Something standing over the ground as it shows from above: over `region`, props `extent`
/// wide hide `cover` of the ground, in `color`, linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanopySpot {
    pub region: Rect<Meters>,
    pub cover: f32,
    pub color: Vec3,
    pub extent: Meters,
}

/// What the stand of a terrain looks like from above wherever the terrain paints the ground: its
/// props hide `cover` of it, in `color`, linear, each `extent` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StandLook {
    pub cover: f32,
    pub color: Vec3,
    pub extent: Meters,
}

/// Every spot of the canopy over an area's ground, filed by where it lies, and the look of the
/// stand each terrain grows, by the terrain's place among those the paint names.
pub struct Canopy {
    spots: RTree<Filed>,
    stands: Vec<Option<StandLook>>,
}

/// A slot's canopy as the GPU takes it: the colours of its bands with how much of the ground
/// they cover, in sRGB, and their extents as a share of [`CANOPY_EXTENT_MAX`] in 16 bits, a texel
/// each, row by row.
pub struct CanopyBytes {
    pub colors: Vec<u8>,
    pub extents: Vec<u8>,
}

impl Canopy {
    pub fn new(
        spots: impl IntoIterator<Item = CanopySpot>,
        stands: Vec<Option<StandLook>>,
    ) -> Canopy {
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
        self.stands.iter().any(Option::is_some)
    }

    /// The ground where this canopy and `before` differ: the region of every spot one holds that
    /// the other doesn't; none when their stands differ, as that changes all the ground.
    pub fn changed_from(&self, before: &Canopy) -> Option<Vec<Rect<Meters>>> {
        if self.stands != before.stands {
            return None;
        }
        let keys = |canopy: &Canopy| -> HashSet<SpotKey> {
            canopy
                .spots
                .iter()
                .map(|filed| SpotKey::of(&filed.0))
                .collect()
        };
        let (now, then) = (keys(self), keys(before));
        let regions = |canopy: &Canopy, other: &HashSet<SpotKey>| -> Vec<Rect<Meters>> {
            canopy
                .spots
                .iter()
                .filter(|filed| !other.contains(&SpotKey::of(&filed.0)))
                .map(|filed| filed.0.region)
                .collect()
        };
        let mut changed = regions(self, &then);
        changed.extend(regions(before, &now));
        Some(changed)
    }

    /// The canopy over `tile`, as its slot holds it, its stands where `paint` paints their
    /// terrains at the tile's level: where more than one spot or stand covers a texel their
    /// colours and extents are weighed by how much each covers, and the cover tops out at the
    /// whole texel.
    pub fn over(&self, tile: TileKey, paint: &PaintMap) -> CanopyBytes {
        let bounds = tile.whole_rect();
        let side = CANOPY_SIDE as usize;
        let texel = bounds.size.width / f64::from(CANOPY_SIDE);
        let texels = side * side * CANOPY_BANDS.len();
        let mut covers = vec![0.0f32; texels];
        let mut colors = vec![Vec3::ZERO; texels];
        let mut extents = vec![0.0f32; texels];
        let envelope = AABB::from_corners(
            [bounds.min_x(), bounds.min_y()],
            [bounds.max_x(), bounds.max_y()],
        );
        for Filed(spot) in self.spots.locate_in_envelope_intersecting(envelope) {
            let Some(within) = spot.region.intersection(&bounds) else {
                continue;
            };
            let band = band_of(spot.extent) * side * side;
            let cells = |low: f64, high: f64, origin: f64| {
                let first = ((low - origin) / texel).floor().max(0.0) as usize;
                let past = (((high - origin) / texel).ceil().max(0.0) as usize).min(side);
                first..past
            };
            for row in cells(within.min_y(), within.max_y(), bounds.min_y()) {
                for column in cells(within.min_x(), within.max_x(), bounds.min_x()) {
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
                    let share = spot.cover * (overlap.area() / (texel * texel)) as f32;
                    let at = band + row * side + column;
                    covers[at] += share;
                    colors[at] += spot.color * share;
                    extents[at] += spot.extent.0 as f32 * share;
                }
            }
        }
        if self.grows() {
            let first = (
                i64::from(tile.column) * i64::from(TILE_PIXELS),
                i64::from(tile.row) * i64::from(TILE_PIXELS),
            );
            let pixels = paint.block_at(tile.level, first, TILE_PIXELS, TILE_PIXELS);
            let per_texel = (TILE_PIXELS / CANOPY_SIDE) as usize;
            let pixel_share = 1.0 / (per_texel * per_texel) as f32;
            for (at, &pixel) in pixels.iter().enumerate() {
                let Some(Some(look)) = self.stands.get(usize::from(pixel)) else {
                    continue;
                };
                let (column, row) = (at % TILE_PIXELS as usize, at / TILE_PIXELS as usize);
                let texel = band_of(look.extent) * side * side
                    + row / per_texel * side
                    + column / per_texel;
                let share = look.cover * pixel_share;
                covers[texel] += share;
                colors[texel] += look.color * share;
                extents[texel] += look.extent.0 as f32 * share;
            }
        }
        let mut laid = CanopyBytes::bare();
        for band in 0..CANOPY_BANDS.len() {
            let (across, down) = (band % 2 * side, band / 2 * side);
            for row in 0..side {
                for column in 0..side {
                    let from = band * side * side + row * side + column;
                    let covered = covers[from];
                    if covered <= 0.0 {
                        continue;
                    }
                    let to = (down + row) * CANOPY_TEXELS as usize + across + column;
                    let color = colors[from] / covered;
                    let srgb = Srgba::from(LinearRgba::new(color.x, color.y, color.z, 1.0));
                    let byte = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
                    laid.colors[to * 4..to * 4 + 4].copy_from_slice(&[
                        byte(srgb.red),
                        byte(srgb.green),
                        byte(srgb.blue),
                        byte(covered),
                    ]);
                    let extent = extents[from] / covered / CANOPY_EXTENT_MAX.0 as f32;
                    let extent = (extent.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16;
                    laid.extents[to * 2..to * 2 + 2].copy_from_slice(&extent.to_le_bytes());
                }
            }
        }
        laid
    }
}

impl CanopyBytes {
    /// A canopy over ground nothing stands on.
    pub fn bare() -> CanopyBytes {
        let texels = (CANOPY_TEXELS * CANOPY_TEXELS) as usize;
        CanopyBytes {
            colors: vec![0; texels * 4],
            extents: vec![0; texels * 2],
        }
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
struct SpotKey([u64; 8]);

impl SpotKey {
    fn of(spot: &CanopySpot) -> SpotKey {
        let region = spot.region;
        SpotKey([
            region.origin.x.to_bits(),
            region.origin.y.to_bits(),
            region.size.width.to_bits(),
            region.size.height.to_bits(),
            u64::from(spot.cover.to_bits()),
            u64::from(spot.color.x.to_bits()) << 32 | u64::from(spot.color.y.to_bits()),
            u64::from(spot.color.z.to_bits()),
            spot.extent.0.to_bits(),
        ])
    }
}
