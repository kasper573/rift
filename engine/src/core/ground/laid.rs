//! What lies on the ground where no file says: the paint made from the level above, laid on the
//! land it lies on, so the cliffs the made heights raise lie bare and snow lies above the line
//! the air freezes at, on every level alike.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Heightfield, PaintMap, PaintNames, SAMPLES_PER_METER, TILE_SHIFT, TileKey, WarmthMap};
use crate::core::math::{Pos, Within};
use crate::core::units::{CellPos, Celsius, Degrees, GridDims, GridSize, Meters};

/// How warm an area's air lies: as warm at height zero as its warmth map says, or `warmth` where it
/// says nothing, and `lapse` colder for every kilometre up. Air lies no lower than height zero, so
/// the air over ground sunk under it, a sea's bed, is as warm as at height zero.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Air {
    pub warmth: Celsius,
    pub lapse: Celsius,
}

impl Air {
    /// How warm the air lies over ground `height` up where it lies `at_zero` warm at height zero,
    /// or the air's own warmth there where nothing says.
    pub fn warmth(&self, at_zero: Option<Celsius>, height: Meters) -> Celsius {
        let at_zero = at_zero.unwrap_or(self.warmth);
        Celsius(at_zero.0 - self.lapse.0 * (height.0.max(0.0) / 1000.0) as f32)
    }
}

/// The terrains made ground takes by the land under it and the air over it: the first rule that
/// holds for a made pixel wins, and where none does, the paint made from the level above stands.
/// What a file or an edit paints stands as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MadeTerrains {
    rules: Arc<[MadeTerrainRule]>,
    air: Option<Air>,
}

/// Where a made pixel takes `terrain`, the index of a terrain of its paint: over the terrains of
/// `over`, or any where it names none, where its slope and the warmth of the air over it lie
/// within the bounds it gives.
#[derive(Clone, Debug, PartialEq)]
pub struct MadeTerrainRule {
    pub terrain: u8,
    pub over: PaintNames,
    pub slope: Option<Within<Degrees>>,
    pub warmth: Option<Within<Celsius>>,
}

/// An area's paint as it lies on its heights under its air: what everything that reads which
/// terrain lies where reads.
#[derive(Clone, Copy)]
pub struct LaidGround<'a> {
    pub paint: &'a PaintMap,
    pub heights: &'a Heightfield,
    pub warmth: &'a WarmthMap,
    pub made: &'a MadeTerrains,
}

impl MadeTerrains {
    pub fn new(rules: Vec<MadeTerrainRule>, air: Option<Air>) -> MadeTerrains {
        MadeTerrains {
            rules: rules.into(),
            air,
        }
    }

    /// Tells `hasher` everything the rules lay the ground by, so what is worked out from the ground
    /// as they lay it is told apart from what other rules lay.
    pub fn hash_into(&self, hasher: &mut blake3::Hasher) {
        let bound = |hasher: &mut blake3::Hasher, value: Option<f32>| {
            hasher.update(&value.map_or([0; 5], |value| {
                let [a, b, c, d] = value.to_le_bytes();
                [1, a, b, c, d]
            }));
        };
        for rule in self.rules.iter() {
            hasher.update(&[rule.terrain]);
            for word in rule.over.words() {
                hasher.update(&word.to_le_bytes());
            }
            for within in [
                rule.slope
                    .map(|slope| (slope.from.map(|at| at.0), slope.to.map(|at| at.0))),
                rule.warmth
                    .map(|warmth| (warmth.from.map(|at| at.0), warmth.to.map(|at| at.0))),
            ] {
                hasher.update(&[u8::from(within.is_some())]);
                let (from, to) = within.unwrap_or_default();
                bound(hasher, from);
                bound(hasher, to);
            }
        }
        bound(hasher, self.air.map(|air| air.warmth.0));
        bound(hasher, self.air.map(|air| air.lapse.0));
    }

    /// Whether a rule bounds the warmth of the air, so laying the ground reads its warmth.
    pub fn reads_warmth(&self) -> bool {
        self.air.is_some() && self.rules.iter().any(|rule| rule.warmth.is_some())
    }

    /// Every terrain that may lie where paint names `names`: those and every terrain a rule lays
    /// over any of them.
    pub fn names(&self, names: PaintNames) -> PaintNames {
        self.rules
            .iter()
            .filter(|rule| rule.over == PaintNames::default() || rule.over.meets(names))
            .fold(names, |names, rule| {
                names.with(PaintNames::of(&[rule.terrain]))
            })
    }

    /// The terrain a made pixel painted `painted` takes, where its ground slopes by `slope` (rise
    /// over run) and lies `height` up under air `at_zero` warm at height zero.
    fn terrain(&self, painted: u8, slope: f64, height: Meters, at_zero: Option<Celsius>) -> u8 {
        let degrees = || slope.atan().to_degrees();
        let warmth = || self.air.map(|air| f64::from(air.warmth(at_zero, height).0));
        self.rules
            .iter()
            .find(|rule| {
                (rule.over == PaintNames::default() || rule.over.contains(painted))
                    && rule
                        .slope
                        .is_none_or(|bounds| bounds.holds(degrees(), |bound| f64::from(bound.0)))
                    && rule.warmth.is_none_or(|bounds| {
                        warmth()
                            .is_some_and(|warmth| bounds.holds(warmth, |bound| f64::from(bound.0)))
                    })
            })
            .map_or(painted, |rule| rule.terrain)
    }
}

impl LaidGround<'_> {
    /// The `columns` × `rows` terrains of `level` from `first`, laid out as
    /// [`super::GroundGrid::block_at`] lays its values: the paint there, each made pixel taking
    /// the terrain the heights at its corners and the air over them give it.
    pub fn block_at(&self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> Vec<u8> {
        let mut paint = self.paint.block_at(level, first, columns, rows);
        if self.made.rules.is_empty() {
            return paint;
        }
        let made = self.paint.made_at(level, first, columns, rows);
        if !made.contains(&true) {
            return paint;
        }
        let corners = self.heights.block_at(level, first, columns + 1, rows + 1);
        let warmth = self
            .made
            .reads_warmth()
            .then(|| self.warmth.block_at(level, first, columns, rows));
        let spacing = 1.0 / f64::from(SAMPLES_PER_METER) * f64::from(1u32 << level.min(31));
        let across = (columns + 1) as usize;
        for row in 0..rows as usize {
            for column in 0..columns as usize {
                let at = row * columns as usize + column;
                if !made[at] {
                    continue;
                }
                let corner =
                    |x: usize, y: usize| corners[(row + y) * across + column + x].meters().0;
                let (north_west, north_east) = (corner(0, 0), corner(1, 0));
                let (south_west, south_east) = (corner(0, 1), corner(1, 1));
                let east = (north_east - north_west + south_east - south_west) / 2.0 / spacing;
                let south = (south_west - north_west + south_east - north_east) / 2.0 / spacing;
                let height = Meters((north_west + north_east + south_west + south_east) / 4.0);
                let at_zero = warmth.as_ref().and_then(|warmth| warmth[at].celsius());
                paint[at] = self
                    .made
                    .terrain(paint[at], east.hypot(south), height, at_zero);
            }
        }
        paint
    }

    /// The terrain on the finest pixel under `at`.
    pub fn at(&self, at: Pos<Meters>) -> u8 {
        let (column, row) = self.paint.pixel_at(at);
        self.block_at(0, (i64::from(column), i64::from(row)), 1, 1)[0]
    }

    /// The terrain on the finest pixel under `at` as the ground in memory lays it: from the finest
    /// level whose tiles there are all in memory, none where no level's are.
    pub fn in_memory_at(&self, at: Pos<Meters>) -> Option<u8> {
        let (column, row) = self.paint.pixel_at(at);
        (0..=self.paint.top()).find_map(|level| {
            let (column, row) = (column >> level, row >> level);
            let key = TileKey {
                level,
                column: column >> TILE_SHIFT,
                row: row >> TILE_SHIFT,
            };
            let resident = self.paint.is_resident(key)
                && (self.made.rules.is_empty()
                    || self.heights.is_resident(key)
                        && (!self.made.reads_warmth() || self.warmth.is_resident(key)));
            resident.then(|| self.block_at(level, (i64::from(column), i64::from(row)), 1, 1)[0])
        })
    }

    /// The terrain lying on most of each metre cell of the `size` cells from `origin`, row by
    /// row; of equals, the first.
    pub fn dominant_in(&self, origin: CellPos, size: GridSize) -> Vec<u8> {
        let columns = size.width * SAMPLES_PER_METER;
        let pixels = self.block_at(
            0,
            (
                i64::from(origin.x.max(0)) * i64::from(SAMPLES_PER_METER),
                i64::from(origin.y.max(0)) * i64::from(SAMPLES_PER_METER),
            ),
            columns,
            size.height * SAMPLES_PER_METER,
        );
        size.cells()
            .map(|cell| {
                super::dominant_of(cell, |column, row| {
                    pixels[(row * columns + column) as usize]
                })
            })
            .collect()
    }

    /// The terrain lying on most of the metre cell `cell`; of equals, the first.
    pub fn dominant(&self, cell: CellPos) -> u8 {
        self.dominant_in(cell, GridSize::new(1, 1))[0]
    }

    /// Every terrain that may lie on the tile at `key`.
    pub fn names_on_key(&self, key: TileKey) -> PaintNames {
        self.made.names(self.paint.names_on_key(key))
    }
}
