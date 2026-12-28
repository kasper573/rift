//! What lies on the ground where no file says: the paint made from the level above, laid on the
//! land it lies on, so the cliffs the made heights raise lie bare and snow lies above the line
//! the air freezes at, on every level alike.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::grid::Stretch;
use super::{
    Heightfield, Level, LiquidLevel, LiquidSurface, PaintMap, PaintNames, SAMPLES_PER_METER,
    TileKey, WarmthMap, Ways, shore_distances,
};
use crate::core::content::SchemaMark;
use crate::core::math::{Pos, Rect, Size, Within};
use crate::core::units::{CellPos, Celsius, Degrees, GROUND_ORIGIN, GridDims, GridSize, Meters};
use crate::core::work::OffFrame;

/// How warm an area's air lies: as warm at height zero as its warmth map says, or `warmth` where it
/// says nothing, and `lapse` colder for every kilometre up. Air lies no lower than height zero, so
/// the air over ground sunk under it, a sea's bed, is as warm as at height zero.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Air {
    #[schemars(transform = SchemaMark::Essential.with(true))]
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
    /// What each terrain is read as, by its number in the paint, where not by that number.
    read_as: Option<Arc<[u8]>>,
}

/// Where a made pixel takes `terrain`, the index of a terrain of its paint: over the terrains of
/// `over`, or any where it names none, where its slope and the warmth of the air over it lie
/// within the bounds it gives, on a way of `way`'s network where it names one, on dry ground
/// within `shore` of the liquid's edge where it gives one, and under the liquid or out of it as
/// `under_liquid` says where it says.
#[derive(Clone, Debug, PartialEq)]
pub struct MadeTerrainRule {
    pub terrain: u8,
    pub over: PaintNames,
    pub slope: Option<Within<Degrees>>,
    pub warmth: Option<Within<Celsius>>,
    pub way: Option<Ways>,
    pub shore: Option<Meters>,
    pub under_liquid: Option<bool>,
}

/// An area's paint as it lies on its heights under its air: what everything that reads which
/// terrain lies where reads.
#[derive(Clone, Copy)]
pub struct LaidGround<'a> {
    pub paint: &'a PaintMap,
    pub heights: &'a Heightfield,
    pub warmth: &'a WarmthMap,
    pub liquid: &'a LiquidSurface,
    pub made: &'a MadeTerrains,
}

impl MadeTerrains {
    pub fn new(rules: Vec<MadeTerrainRule>, air: Option<Air>) -> MadeTerrains {
        MadeTerrains {
            rules: rules.into(),
            air,
            read_as: None,
        }
    }

    /// These terrains read as what `numbers` has for the number the paint names each by, for a
    /// reader that knows them by other numbers than the paint does.
    pub fn read_as(&self, numbers: Arc<[u8]>) -> MadeTerrains {
        MadeTerrains {
            read_as: Some(numbers),
            ..self.clone()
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
            bound(hasher, rule.shore.map(|reach| reach.0 as f32));
            hasher.update(&[match rule.under_liquid {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            }]);
            hasher.update(&[u8::from(rule.way.is_some())]);
            if let Some(way) = rule.way {
                for part in [way.across.0, way.width.0, way.wander.0] {
                    hasher.update(&part.to_le_bytes());
                }
                hasher.update(&way.share.to_le_bytes());
                hasher.update(&way.seed.to_le_bytes());
            }
        }
        bound(hasher, self.air.map(|air| air.warmth.0));
        bound(hasher, self.air.map(|air| air.lapse.0));
        hasher.update(self.read_as.as_deref().unwrap_or_default());
    }

    /// Whether a rule bounds the warmth of the air, so laying the ground reads its warmth.
    pub fn reads_warmth(&self) -> bool {
        self.air.is_some() && self.rules.iter().any(|rule| rule.warmth.is_some())
    }

    /// Whether a rule asks whether the ground lies under the liquid, so laying the ground reads it.
    fn reads_liquid(&self) -> bool {
        self.rules.iter().any(|rule| rule.under_liquid.is_some())
    }

    /// How far from where the heights or the liquid lie otherwise another terrain may lie for it: as
    /// far as its widest shore is told from.
    pub fn told_from(&self) -> Meters {
        let shores = self.rules.iter().filter_map(|rule| rule.shore);
        let told_from = |shore: Meters| {
            let finest = 1.0 / f64::from(SAMPLES_PER_METER);
            shore.0 + (shore.0 / SAMPLES_PER_REACH).max(finest) * 2.0
        };
        Meters(shores.map(told_from).fold(0.0, f64::max))
    }

    /// Every number of the paint one of `names` may lie over: those, and each a rule lays one of them
    /// over.
    pub fn laid_over(&self, names: PaintNames) -> PaintNames {
        let over =
            (0..=u8::MAX).filter(|&number| self.names(PaintNames::of(&[number])).meets(names));
        PaintNames::of(&over.collect::<Vec<u8>>())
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

    /// The terrain the made pixel `pixel` takes, `on_way` telling of each rule that names a
    /// network whether a way of it lies there, and `by_liquid` of each that gives a shore whether
    /// the pixel lies on dry ground that near the liquid's edge.
    fn terrain(
        &self,
        pixel: MadePixel,
        on_way: impl Fn(usize) -> bool,
        by_liquid: impl Fn(usize) -> bool,
    ) -> u8 {
        let MadePixel {
            painted,
            slope,
            height,
            at_zero,
            wet,
        } = pixel;
        let degrees = || slope.atan().to_degrees();
        let warmth = || self.air.map(|air| f64::from(air.warmth(at_zero, height).0));
        self.rules
            .iter()
            .enumerate()
            .find(|(index, rule)| {
                (rule.over == PaintNames::default() || rule.over.contains(painted))
                    && (rule.way.is_none() || on_way(*index))
                    && (rule.shore.is_none() || by_liquid(*index))
                    && rule.under_liquid.is_none_or(|under| under == wet)
                    && rule
                        .slope
                        .is_none_or(|bounds| bounds.holds(degrees(), |bound| f64::from(bound.0)))
                    && rule.warmth.is_none_or(|bounds| {
                        warmth()
                            .is_some_and(|warmth| bounds.holds(warmth, |bound| f64::from(bound.0)))
                    })
            })
            .map_or(painted, |(_, rule)| rule.terrain)
    }
}

/// The laid ground read by the door its reader took: at hand ([`LaidGround::at_hand`]) or whole
/// ([`LaidGround::whole`]).
#[derive(Clone, Copy)]
pub struct LaidReads<'a> {
    ground: LaidGround<'a>,
    at_hand: bool,
}

impl<'a> LaidReads<'a> {
    /// The ground read.
    pub fn ground(self) -> LaidGround<'a> {
        self.ground
    }

    /// The `columns` × `rows` terrains of `level` from `first`, laid out as
    /// [`super::GroundReads::block_at`] lays its values: the paint there, each made pixel taking
    /// the terrain the heights at its corners and the air over them give it.
    pub fn block_at(self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> Vec<u8> {
        let LaidReads { ground, at_hand } = self;
        let mut painted = ground
            .painted_at(at_hand, level, first, columns, rows)
            .unwrap_or_else(|| {
                ground.paint.at_hand().values_at_hand(Stretch {
                    level,
                    first,
                    columns,
                    rows,
                })
            });
        if let Some(numbers) = &ground.made.read_as {
            for terrain in &mut painted {
                *terrain = numbers
                    .get(usize::from(*terrain))
                    .copied()
                    .unwrap_or(*terrain);
            }
        }
        painted
    }

    /// The terrain on the finest pixel under `at`.
    pub fn at(self, at: Pos<Meters>) -> u8 {
        let (column, row) = self.ground.paint.pixel_at(at);
        self.block_at(0, (i64::from(column), i64::from(row)), 1, 1)[0]
    }

    /// The terrain lying on most of each metre cell of the `size` cells from `origin`, row by
    /// row; of equals, the first.
    pub fn dominant_in(self, origin: CellPos, size: GridSize) -> Vec<u8> {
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
    pub fn dominant(self, cell: CellPos) -> u8 {
        self.dominant_in(cell, GridSize::new(1, 1))[0]
    }
}

impl<'a> LaidGround<'a> {
    /// The ground read at hand: a read reads no file and works nothing out. Where memory lacks what
    /// it reads, it tells the paint as memory has it, coarser and with no rule laid over it, and what
    /// lacks is noted for whoever works out what the grounds missed. For whoever can't wait (a frame).
    pub fn at_hand(self) -> LaidReads<'a> {
        LaidReads {
            ground: self,
            at_hand: true,
        }
    }

    /// The ground read whole: what isn't in memory is worked out by the read, which is why nobody
    /// gets one on a frame.
    pub fn whole(self, _: &'a OffFrame) -> LaidReads<'a> {
        LaidReads {
            ground: self,
            at_hand: false,
        }
    }

    /// The paint as the rules lay it: none where the read is `at_hand` and memory lacks any of what
    /// it rests on.
    fn painted_at(
        &self,
        at_hand: bool,
        level: u8,
        first: (i64, i64),
        columns: u32,
        rows: u32,
    ) -> Option<Vec<u8>> {
        let stretch = Stretch {
            level,
            first,
            columns,
            rows,
        };
        if at_hand && !self.paint.is_window_at_hand(stretch) {
            return None;
        }
        if self.made.rules.is_empty() {
            return Some(self.paint.block_at(level, first, columns, rows));
        }
        let painted = self.paint.window(level, first, columns, rows);
        if !painted.any_made() {
            return Some(painted.values);
        }
        if at_hand && !self.rests_at_hand(level, first, columns, rows) {
            return None;
        }
        let corners = self.heights.block_kept(level, first, columns + 1, rows + 1);
        let liquids = self
            .made
            .reads_liquid()
            .then(|| self.liquid.block_kept(level, first, columns + 1, rows + 1));
        let warmth = self
            .made
            .reads_warmth()
            .then(|| self.warmth.block_kept(level, first, columns, rows));
        let spacing = 1.0 / f64::from(SAMPLES_PER_METER) * f64::from(1u32 << level.min(31));
        let block_corner = Pos::new(
            GROUND_ORIGIN.x + first.0 as f64 * spacing,
            GROUND_ORIGIN.y + first.1 as f64 * spacing,
        );
        let block = Rect::new(
            block_corner,
            Size::new(f64::from(columns) * spacing, f64::from(rows) * spacing),
        );
        let ways: Vec<_> = self
            .made
            .rules
            .iter()
            .map(|rule| rule.way.and_then(|way| way.near(block, spacing)))
            .collect();
        let shores: Vec<Option<Vec<bool>>> = self
            .made
            .rules
            .iter()
            .map(|rule| {
                rule.shore
                    .map(|reach| self.by_liquid(level, first, columns, rows, reach))
            })
            .collect();
        let across = (columns + 1) as usize;
        let mut paint = painted.values.clone();
        for row in 0..rows as usize {
            for column in 0..columns as usize {
                let at = row * columns as usize + column;
                if !painted.is_made(column as u32, row as u32) {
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
                let middle = Pos::new(
                    block_corner.x + (column as f64 + 0.5) * spacing,
                    block_corner.y + (row as f64 + 0.5) * spacing,
                );
                let on_way =
                    |rule: usize| ways[rule].as_ref().is_some_and(|ways| ways.holds(middle));
                let by_liquid = |rule: usize| shores[rule].as_ref().is_some_and(|near| near[at]);
                let wet = liquids.as_ref().is_some_and(|liquids| {
                    let depth = |x: usize, y: usize| {
                        depth_of(liquids[(row + y) * across + column + x], corner(x, y))
                    };
                    depth(0, 0) + depth(1, 0) + depth(0, 1) + depth(1, 1) > 0.0
                });
                let pixel = MadePixel {
                    painted: paint[at],
                    slope: east.hypot(south),
                    height,
                    at_zero,
                    wet,
                };
                paint[at] = self.made.terrain(pixel, on_way, by_liquid);
            }
        }
        Some(paint)
    }

    /// Whether all the rules read to lay the paint of a stretch is in memory, noting what isn't.
    fn rests_at_hand(&self, level: u8, first: (i64, i64), columns: u32, rows: u32) -> bool {
        let corners = Stretch {
            level,
            first,
            columns: columns + 1,
            rows: rows + 1,
        };
        let shores = self.made.rules.iter().filter_map(|rule| rule.shore);
        let shores = shores.filter_map(|reach| shore_read(level, first, (columns, rows), reach));
        // Each is asked whatever the others lack, so all that lacks is noted at once.
        let mut lie = self.heights.is_at_hand(corners);
        if self.made.reads_liquid() {
            lie &= self.liquid.is_at_hand(corners);
        }
        if self.made.reads_warmth() {
            lie &= self.warmth.is_at_hand(Stretch {
                level,
                first,
                columns,
                rows,
            });
        }
        for read in shores {
            lie &= self.heights.is_at_hand(read) & self.liquid.is_at_hand(read);
        }
        lie
    }

    /// Every terrain that may lie on the tile at `key`.
    pub fn names_on_key(&self, key: TileKey) -> PaintNames {
        self.made.names(self.paint.names_on_key(key))
    }

    /// Of each of the `columns` × `rows` pixels of `level` from `first`, whether its middle lies
    /// on dry ground within `reach` of ground the liquid stands over. Told on the level whose
    /// samples lie at most [`SAMPLES_PER_REACH`] to the reach, or on its own where that is
    /// coarser, so a read costs alike however fine its level and however wide the ground; on no
    /// pixel wider than the reach, as a strand narrower than a pixel lies on none of it.
    fn by_liquid(
        &self,
        level: u8,
        first: (i64, i64),
        columns: u32,
        rows: u32,
        reach: Meters,
    ) -> Vec<bool> {
        let count = (columns * rows) as usize;
        let Some(read) = shore_read(level, first, (columns, rows), reach) else {
            return vec![false; count];
        };
        let Stretch {
            level: judged,
            first: from,
            columns: across,
            rows: down,
        } = read;
        let step = 1i64 << (judged - level);
        let ground = self.heights.block_kept(judged, from, across, down);
        let liquid = self.liquid.block_kept(judged, from, across, down);
        let depths: Vec<f64> = ground
            .iter()
            .zip(&liquid)
            .map(|(ground, liquid)| depth_of(*liquid, ground.meters().0))
            .collect();
        let judged_spacing = TileKey::spacing(judged);
        let distances = shore_distances(
            &depths,
            across as usize,
            judged_spacing,
            judged_spacing,
            reach,
        );
        (0..rows)
            .flat_map(|row| (0..columns).map(move |column| (column, row)))
            .map(|(column, row)| {
                let sample = |first: i64, pixel: u32, from: i64| {
                    ((((first + i64::from(pixel)) as f64 + 0.5) / step as f64).round() as i64
                        - from) as usize
                };
                let (x, y) = (
                    sample(first.0, column, from.0),
                    sample(first.1, row, from.1),
                );
                let distance = distances[y * across as usize + x].0;
                distance <= 0.0 && distance > -reach.0
            })
            .collect()
    }
}

/// What [`LaidGround::by_liquid`] reads of the heights and of the liquid for the `columns` × `rows`
/// pixels of `level` from `first`: nothing of pixels wider than the reach.
fn shore_read(
    level: u8,
    first: (i64, i64),
    (columns, rows): (u32, u32),
    reach: Meters,
) -> Option<Stretch> {
    let spacing = |level: u8| TileKey::spacing(level).0;
    if spacing(level) > reach.0 {
        return None;
    }
    let mut judged = level;
    while spacing(judged + 1) <= reach.0 / SAMPLES_PER_REACH {
        judged += 1;
    }
    let step = 1i64 << (judged - level);
    let margin = (reach.0 / spacing(judged)).ceil() as i64 + 1;
    let from = (
        first.0.div_euclid(step) - margin,
        first.1.div_euclid(step) - margin,
    );
    let to = (
        (first.0 + i64::from(columns)).div_euclid(step) + 1 + margin,
        (first.1 + i64::from(rows)).div_euclid(step) + 1 + margin,
    );
    Some(Stretch {
        level: judged,
        first: from,
        columns: (to.0 - from.0 + 1) as u32,
        rows: (to.1 - from.1 + 1) as u32,
    })
}

/// What a made pixel lies on: the paint made from the level above, how its ground slopes (rise
/// over run), how high it lies under air `at_zero` warm at height zero, and whether the liquid
/// stands over it.
struct MadePixel {
    painted: u8,
    slope: f64,
    height: Meters,
    at_zero: Option<Celsius>,
    wet: bool,
}

/// How deep `liquid` stands over ground `ground` metres up: as far below nothing as it lies under
/// the ground. Ground that holds no liquid lies a metre over any the liquid beside it is spent at,
/// so the shoreline runs near the wet sample, as the liquid spreads no further than it lies.
fn depth_of(liquid: LiquidLevel, ground: f64) -> f64 {
    liquid.height().map_or(-1.0, |level| level.0 - ground)
}

/// How many samples of the level a strand is judged on lie across its reach at the least: the
/// strand's edge lies true to within that share of it.
const SAMPLES_PER_REACH: f64 = 8.0;
