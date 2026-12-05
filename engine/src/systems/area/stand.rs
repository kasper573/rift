//! The props that the stands of an area's terrains grow over its ground, where the terrain paints
//! it. A stand sows its sites on a lattice of its own, and everything about a site (where it
//! lies, whether it takes root, its kind, its size, whether it keeps its place among its
//! neighbours) follows from the stand's seed and the site's cell alone: any machine grows any
//! chunk alike on its own, a far node the same props as the leaves under it, and a stand over
//! ground of any size costs only the ground looked at.

use std::collections::HashMap;
use std::sync::Arc;

use crate::core::content::Content;
use crate::core::content::media::GltfInfos;
use crate::core::ground::{GroveField, Groves, LaidGround, RankedNoise, SAMPLES_PER_METER};
use crate::core::math::{Pos, Rect, Rng};
use crate::core::units::{Degrees, Meters};
use crate::systems::area::PropPlacement;
use crate::systems::area::prop::{Footprint, PropId, ScatterClearing, Wades};
use crate::systems::area::scenery::expand::{SceneryChunk, mixed_seed};
use crate::systems::area::terrain::{Stand, StandGrows, StandKeepsTo, TerrainId};

/// The stands of an area's terrains, every terrain's one after another in the order the area
/// lists its terrains.
#[derive(Clone, Debug, Default)]
pub struct Stands {
    grown: Arc<[GrownStand]>,
    footprints: HashMap<PropId, Footprint>,
}

/// A stand as an area grows it: on the terrain at `slot` among the area's.
#[derive(Clone, Debug)]
pub struct GrownStand {
    pub stand: Stand,
    pub slot: usize,
    /// How wide each of its kinds lies over the ground at its model's own size.
    widths: Vec<f64>,
    /// How far each kind's footprint reaches from where it stands, at its model's own size.
    reaches: Vec<f64>,
    /// The side of a cell of its lattice.
    cell: f64,
    groves: Option<GroveField>,
    /// How thick its terrain's growth lies, which its kinds keep to the heart or the edges of.
    thick: Option<GroveField>,
    /// How well each of its kinds thrives where, if its kinds keep to patches.
    patches: Vec<RankedNoise>,
}

/// What [`Stands::props_shown_in`] asks of whoever takes its props, most of them turned away
/// before anything is read: whether a stand is taken at all, whether anything it could grow at a
/// site would be, and whether a prop is.
#[derive(Clone, Copy, Debug)]
pub enum StandAsked<'a> {
    Stand,
    Site(Pos<Meters>),
    Prop(&'a PropPlacement),
}

impl Stands {
    pub fn of(content: &Content, terrains: &[TerrainId]) -> Stands {
        let models = content.built::<GltfInfos>();
        let grown: Vec<GrownStand> = terrains
            .iter()
            .enumerate()
            .flat_map(|(slot, terrain)| {
                let terrain = terrain.get(content);
                terrain
                    .stands
                    .iter()
                    .map(move |stand| (slot, stand, terrain.groves))
            })
            .map(|(slot, stand, groves)| {
                let widths = stand
                    .props
                    .iter()
                    .map(|kind| {
                        let model = kind.prop.get(content).model.path();
                        models.0.get(&model).map_or(0.0, |model| {
                            let spread = model.bounds.max - model.bounds.min;
                            f64::from(spread.x.max(spread.z))
                        })
                    })
                    .collect();
                let reaches = stand
                    .props
                    .iter()
                    .map(|kind| {
                        let footprint = &kind.prop.get(content).footprint;
                        footprint.reach().map_or(0.0, |reach| reach.0)
                    })
                    .collect();
                GrownStand::new(stand.clone(), slot, (widths, reaches), groves)
            })
            .collect();
        let footprints = grown
            .iter()
            .flat_map(|grown| &grown.stand.props)
            .map(|kind| (kind.prop, kind.prop.get(content).footprint.clone()))
            .collect();
        Stands {
            grown: grown.into(),
            footprints,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.grown.is_empty()
    }

    /// Every stand the area grows; [`StandAsked`] names one by its place here.
    pub fn grown(&self) -> &[GrownStand] {
        &self.grown
    }

    /// Every prop a stand grows, once each.
    pub fn kinds(&self) -> impl Iterator<Item = PropId> + '_ {
        self.footprints.keys().copied()
    }

    /// The props the stands grow in `chunk` of `ground`, as `laid` lays it, clear of the ground
    /// `clearing` keeps: the same, bit for bit and in the same order, on every machine.
    pub fn props_in(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        let paint = PaintBlock::under(laid, ground, chunk);
        self.grown_in(
            &paint,
            ground,
            chunk,
            |_, _| true,
            |placed, wades| clearing.lets_grow(placed, wades),
        )
    }

    /// The props of [`Stands::props_in`] that `shows` takes, of the stands it takes, each stand
    /// by its place among [`Stands::grown`]: where `paint`, the paint of a stretch of the ground
    /// holding the chunk at whatever level, has the stand's terrain, and by the water and the
    /// ground read no finer than `spacing`, or at their finest with none. A site is worked out
    /// only once `shows` takes it and a prop is asked about its ground only once `shows` takes
    /// the prop, so a view from far off, which takes few, works out and reads little.
    pub fn props_shown_in(
        &self,
        paint: &PaintBlock,
        clearing: &ScatterClearing,
        (ground, chunk): (Rect<Meters>, SceneryChunk),
        spacing: Option<Meters>,
        shows: impl Fn(usize, StandAsked<'_>) -> bool,
    ) -> Vec<PropPlacement> {
        self.grown_in(paint, ground, chunk, shows, |placed, wades| match spacing {
            Some(spacing) => clearing.lets_grow_from_afar(placed, wades, spacing),
            None => clearing.lets_grow(placed, wades),
        })
    }

    /// The props the stands grow in every chunk of `ground` that `rect` reaches into.
    pub fn props_within(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        SceneryChunk::within(ground, rect)
            .iter()
            .flat_map(|chunk| self.props_in(laid, clearing, ground, chunk))
            .collect()
    }

    /// The outlines of the ground the props the stands grow in every chunk of `ground` that
    /// `rect` reaches into take up.
    pub fn outlines_within(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<Vec<Pos<Meters>>> {
        self.props_within(laid, clearing, ground, rect)
            .iter()
            .flat_map(|placed| {
                self.footprints
                    .get(&placed.prop)
                    .map(|footprint| footprint.outlines(placed.at, placed.yaw, placed.scale))
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The props the stands `shows` takes grow in `chunk`, those it takes of them, where `paint`
    /// has the stand's terrain and `lets` lets them grow.
    fn grown_in(
        &self,
        paint: &PaintBlock,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
        shows: impl Fn(usize, StandAsked<'_>) -> bool,
        lets: impl Fn(&PropPlacement, &Wades) -> bool,
    ) -> Vec<PropPlacement> {
        let bounds = chunk.bounds(ground);
        let mut props = Vec::new();
        let mut sites: Vec<Sites<'_>> = self.grown.iter().map(Sites::of).collect();
        for (index, grown) in self.grown.iter().enumerate() {
            if !shows(index, StandAsked::Stand) {
                continue;
            }
            let wades = Wades::new(grown.stand.wading, grown.stand.seed);
            let cells = |low: f64, high: f64| {
                (low / grown.cell).floor() as i64..=(high / grown.cell).floor() as i64
            };
            for row in cells(bounds.min_y(), bounds.max_y()) {
                for column in cells(bounds.min_x(), bounds.max_x()) {
                    let cell = (column, row);
                    let at = grown.site(cell);
                    let within = at.x >= bounds.min_x()
                        && at.x < bounds.max_x()
                        && at.y >= bounds.min_y()
                        && at.y < bounds.max_y();
                    if !within
                        || !ground.contains(at)
                        || !shows(index, StandAsked::Site(at))
                        || paint.at(at) != Some(grown.slot)
                    {
                        continue;
                    }
                    let Some(sown) = sites[index].sown(cell) else {
                        continue;
                    };
                    let placed = PropPlacement {
                        prop: grown.stand.props[sown.kind].prop,
                        at: sown.at,
                        yaw: sown.yaw,
                        scale: sown.scale,
                        sunk: Meters::default(),
                    };
                    let grows = shows(index, StandAsked::Prop(&placed))
                        && stands(&mut sites, index, cell)
                        && lets(&placed, &wades);
                    if grows {
                        props.push(placed);
                    }
                }
            }
        }
        props
    }
}

/// Whether what the site of `cell` of the stand at `index` grows stands: it keeps its place in
/// its own stand, and reaches into the footprint of no prop standing in an earlier stand of its
/// terrain, so nothing grows inside something else. `sites` are those of every stand, in order.
fn stands(sites: &mut [Sites<'_>], index: usize, cell: (i64, i64)) -> bool {
    if let Some(&stood) = sites[index].stood.get(&cell) {
        return stood;
    }
    let stood = match sites[index].sown(cell) {
        Some(sown) if sites[index].keeps_its_place(cell, ROOM_ASKED) => {
            let slot = sites[index].grown.slot;
            let earlier: Vec<usize> = (0..index)
                .filter(|&earlier| sites[earlier].grown.slot == slot)
                .collect();
            earlier
                .into_iter()
                .all(|earlier| !taken_by(sites, earlier, sown))
        }
        _ => false,
    };
    sites[index].stood.insert(cell, stood);
    stood
}

/// Whether a prop standing in the stand at `earlier` takes the ground `sown` would stand on.
fn taken_by(sites: &mut [Sites<'_>], earlier: usize, sown: Sown) -> bool {
    let grown = sites[earlier].grown;
    let farthest =
        grown.reaches.iter().copied().fold(0.0, f64::max) * f64::from(grown.stand.scale.max);
    if farthest <= 0.0 {
        return false;
    }
    let cells = ((farthest + sown.width / 2.0) / grown.cell).ceil() as i64;
    let middle = (
        (sown.at.x / grown.cell).floor() as i64,
        (sown.at.y / grown.cell).floor() as i64,
    );
    for row in middle.1 - cells..=middle.1 + cells {
        for column in middle.0 - cells..=middle.0 + cells {
            let Some(standing) = sites[earlier].sown((column, row)) else {
                continue;
            };
            let taken = grown.reaches[standing.kind] * f64::from(standing.scale) + sown.width / 2.0;
            if standing.at.distance_to(sown.at) < taken && stands(sites, earlier, (column, row)) {
                return true;
            }
        }
    }
    false
}

impl GrownStand {
    fn new(
        stand: Stand,
        slot: usize,
        (widths, reaches): (Vec<f64>, Vec<f64>),
        groves: Option<Groves>,
    ) -> GrownStand {
        let thick = groves.map(GroveField::thick);
        let groves = groves.and_then(|groves| match stand.grows {
            StandGrows::Anywhere => None,
            StandGrows::Thick => Some(GroveField::thick(groves)),
            StandGrows::Open => Some(GroveField::open(groves)),
        });
        let patches = stand
            .patches
            .iter()
            .flat_map(|patches| {
                (0..stand.props.len() as u64).map(|kind| {
                    let seed = mixed_seed(stand.seed, [PATCH_SALT, kind, 0, 0]);
                    RankedNoise::new(seed, patches.across)
                })
            })
            .collect();
        GrownStand {
            cell: 1.0 / f64::from(stand.per_square_meter).sqrt(),
            stand,
            slot,
            widths,
            reaches,
            groves,
            thick,
            patches,
        }
    }

    /// How thickly the stand takes root at `at`, 0 none of its sites to 1 all of them: by its
    /// terrain's groves, and all of them on a terrain without.
    pub fn thick_at(&self, at: Pos<Meters>) -> f64 {
        self.groves.as_ref().map_or(1.0, |groves| groves.at(at))
    }

    /// The field its sites take root by, if its terrain lies in groves and it follows them.
    pub fn groves(&self) -> Option<&GroveField> {
        self.groves.as_ref()
    }

    /// How many props a square metre it grows where it takes root at every site: as many as it
    /// sows, less those its room turns away, reckoned from how many sites crowd one of mean
    /// width.
    pub fn grown_per_square_meter(&self) -> f64 {
        let sown = f64::from(self.stand.per_square_meter);
        let shares: f64 = self
            .stand
            .props
            .iter()
            .map(|kind| f64::from(kind.share))
            .sum();
        let scale = f64::from(self.stand.scale.min + self.stand.scale.max) / 2.0;
        let width = self
            .stand
            .props
            .iter()
            .zip(&self.widths)
            .map(|(kind, width)| f64::from(kind.share) * width)
            .sum::<f64>()
            / shares
            * scale;
        let crowding = sown * std::f64::consts::PI * (f64::from(self.stand.apart) * width).powi(2);
        if crowding <= f64::EPSILON {
            return sown;
        }
        sown * (1.0 - (-crowding).exp()) / crowding
    }

    /// How much of the stand's props each of its kinds is, in the order it lists them.
    pub fn shares(&self) -> Vec<f64> {
        let shares: f64 = self
            .stand
            .props
            .iter()
            .map(|kind| f64::from(kind.share))
            .sum();
        self.stand
            .props
            .iter()
            .map(|kind| f64::from(kind.share) / shares)
            .collect()
    }

    /// How wide the widest prop it grows lies over the ground.
    fn widest(&self) -> f64 {
        self.widths.iter().copied().fold(0.0, f64::max) * f64::from(self.stand.scale.max)
    }

    /// Where the site of `cell` lies.
    fn site(&self, cell: (i64, i64)) -> Pos<Meters> {
        let mut rng = self.draws(cell);
        Pos::new(
            (cell.0 as f64 + f64::from(rng.rand_float())) * self.cell,
            (cell.1 as f64 + f64::from(rng.rand_float())) * self.cell,
        )
    }

    /// What the site of `cell` grows, if it takes root: nothing about it depends on who asks.
    fn sown(&self, cell: (i64, i64)) -> Option<Sown> {
        let mut rng = self.draws(cell);
        let at = Pos::new(
            (cell.0 as f64 + f64::from(rng.rand_float())) * self.cell,
            (cell.1 as f64 + f64::from(rng.rand_float())) * self.cell,
        );
        let thick = self.thick_at(at);
        if f64::from(rng.rand_float()) >= thick {
            return None;
        }
        let kind = self.kind_at(at, rng.rand_float());
        let range = &self.stand.scale;
        let scale = range.min + rng.rand_float() * thick as f32 * (range.max - range.min);
        Some(Sown {
            at,
            kind,
            scale,
            yaw: Degrees(rng.rand_float() * 360.0),
            width: self.widths[kind] * f64::from(scale),
        })
    }

    /// The kind growing at `at`, `drawn` between 0 and 1: each as often as its share says, and
    /// where the stand's kinds keep to patches, as much oftener as it thrives there.
    fn kind_at(&self, at: Pos<Meters>, drawn: f32) -> usize {
        let thick = self.thick.as_ref().map(|thick| thick.at(at));
        let weights: Vec<f64> = self
            .stand
            .props
            .iter()
            .enumerate()
            .map(|(kind, prop)| {
                let thrives = match (&self.stand.patches, self.patches.get(kind)) {
                    (Some(patches), Some(thriving)) => {
                        f64::from(patches.dominance).powf(thriving.at(at))
                    }
                    _ => 1.0,
                };
                let keeps = match (prop.keeps_to, thick) {
                    (StandKeepsTo::Heart, Some(thick)) => thick,
                    (StandKeepsTo::Edge, Some(thick)) => 1.0 - thick,
                    _ => 1.0,
                };
                f64::from(prop.share) * thrives * keeps
            })
            .collect();
        let all: f64 = weights.iter().sum();
        if all <= 0.0 {
            return self.kind_by_share(drawn);
        }
        let mut left = f64::from(drawn) * all;
        for (kind, weight) in weights.iter().enumerate() {
            left -= weight;
            if left < 0.0 {
                return kind;
            }
        }
        weights.len() - 1
    }

    /// The kind `drawn` between 0 and 1 picks by the kinds' shares alone: where none of them
    /// keeps to the ground a site lies on, as a heart-keeping stand's at the very edge.
    fn kind_by_share(&self, drawn: f32) -> usize {
        let mut left = f64::from(drawn);
        for (kind, share) in self.shares().into_iter().enumerate() {
            left -= share;
            if left < 0.0 {
                return kind;
            }
        }
        self.stand.props.len() - 1
    }

    fn draws(&self, cell: (i64, i64)) -> Rng {
        Rng::new(mixed_seed(
            self.stand.seed,
            [STAND_SALT, 0, cell.1 as u64, cell.0 as u64],
        ))
    }
}

/// What a site that took root grows, and how wide it lies over the ground.
#[derive(Clone, Copy)]
struct Sown {
    at: Pos<Meters>,
    kind: usize,
    scale: f32,
    yaw: Degrees,
    width: f64,
}

/// The sites of a stand worked out while a chunk is grown, each once.
struct Sites<'a> {
    grown: &'a GrownStand,
    sown: HashMap<(i64, i64), Option<Sown>>,
    kept: HashMap<((i64, i64), u8), bool>,
    stood: HashMap<(i64, i64), bool>,
    widest: f64,
}

impl<'a> Sites<'a> {
    fn of(grown: &'a GrownStand) -> Sites<'a> {
        Sites {
            grown,
            sown: HashMap::new(),
            kept: HashMap::new(),
            stood: HashMap::new(),
            widest: grown.widest(),
        }
    }

    fn sown(&mut self, cell: (i64, i64)) -> Option<Sown> {
        *self
            .sown
            .entry(cell)
            .or_insert_with(|| self.grown.sown(cell))
    }

    /// Whether what the site of `cell` grows keeps its place among its neighbours: no wider
    /// prop of the stand that itself keeps its place, asked `asked` deep, stands closer than
    /// the stand's room between the two. Asked no deeper, a neighbour keeps its place.
    fn keeps_its_place(&mut self, cell: (i64, i64), asked: u8) -> bool {
        let apart = f64::from(self.grown.stand.apart);
        let Some(sown) = self.sown(cell) else {
            return false;
        };
        if asked == 0 || apart <= 0.0 {
            return true;
        }
        if let Some(&kept) = self.kept.get(&(cell, asked)) {
            return kept;
        }
        let reach = (apart * (sown.width + self.widest) / 2.0 / self.grown.cell).ceil() as i64;
        let mut kept = true;
        'crowded: for row in cell.1 - reach..=cell.1 + reach {
            for column in cell.0 - reach..=cell.0 + reach {
                let other = (column, row);
                let Some(crowding) = self.sown(other).filter(|_| other != cell) else {
                    continue;
                };
                let wider = (crowding.width, other) > (sown.width, cell);
                let room = apart * (sown.width + crowding.width) / 2.0;
                if wider
                    && crowding.at.distance_to(sown.at) < room
                    && self.keeps_its_place(other, asked - 1)
                {
                    kept = false;
                    break 'crowded;
                }
            }
        }
        self.kept.insert((cell, asked), kept);
        kept
    }
}

/// The paint under a stretch of the ground at one of its levels, as the stands read which
/// terrain lies where: a chunk's own at the finest, or a wider stretch's at a coarser level, so
/// what stands far off reads no fine ground.
pub struct PaintBlock {
    pixels: Vec<u8>,
    origin: Pos<Meters>,
    per_meter: f64,
    columns: u32,
    rows: u32,
}

impl PaintBlock {
    /// The finest paint under `chunk` of `ground`, as `laid` lays it.
    pub fn under(laid: LaidGround<'_>, ground: Rect<Meters>, chunk: SceneryChunk) -> PaintBlock {
        PaintBlock::over(laid, ground, (chunk, 1), 0)
    }

    /// The paint of `level` under the `chunks` chunks each way of `ground` from `first`, as
    /// `laid` lays it: `chunks` a power of two, and `level` no coarser than leaves the stretch a
    /// pixel.
    pub fn over(
        laid: LaidGround<'_>,
        ground: Rect<Meters>,
        (first, chunks): (SceneryChunk, u32),
        level: u8,
    ) -> PaintBlock {
        let pixel = |chunk: u32| (i64::from(chunk) * i64::from(CHUNK_PIXELS)) >> level;
        let side = ((chunks * CHUNK_PIXELS) >> level).max(1);
        PaintBlock {
            pixels: laid.block_at(level, (pixel(first.column), pixel(first.row)), side, side),
            origin: first.bounds(ground).origin,
            per_meter: f64::from(SAMPLES_PER_METER) / f64::from(1u32 << level),
            columns: side,
            rows: side,
        }
    }

    /// The terrain's place painting `at`, the nearest pixel's past the stretch's edges.
    fn at(&self, at: Pos<Meters>) -> Option<usize> {
        let column = ((at.x - self.origin.x) * self.per_meter).floor();
        let row = ((at.y - self.origin.y) * self.per_meter).floor();
        let index = row.clamp(0.0, f64::from(self.rows - 1)) as usize * self.columns as usize
            + column.clamp(0.0, f64::from(self.columns - 1)) as usize;
        self.pixels.get(index).map(|&pixel| usize::from(pixel))
    }
}

/// The pixels of paint along a chunk's side.
const CHUNK_PIXELS: u32 = SceneryChunk::SIDE.0 as u32 * SAMPLES_PER_METER;

/// Sets the seeds of stands apart from those of covers drawn from the same seed.
const STAND_SALT: u64 = 0x0053_5441_4e44;

/// Sets the fields of a stand's kinds apart from one another and from its sites.
const PATCH_SALT: u64 = 0x0050_4154_4348;

/// How deep a site asks whether the wider neighbour crowding it keeps its own place: one deep
/// a prop gives way to neighbours that themselves gave way, and leaves holes round nothing;
/// three deep such holes are rare, and what a site asks stays within a few cells of it.
const ROOM_ASKED: u8 = 3;
