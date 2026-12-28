//! The props that the stands of an area's terrains grow over its ground, where the terrain paints
//! it. A stand sows its sites on a lattice of its own, and everything about a site (where it
//! lies, whether it takes root, its kind, its size, whether it keeps its place among its
//! neighbours) follows from the stand's seed and the site's cell alone: any machine grows any
//! chunk alike on its own, a far node the same props as the leaves under it, and a stand over
//! ground of any size costs only the ground looked at. A stand ranks its sites, so a view from
//! far off, which takes few of them, finds those without going over the rest, and what it
//! works out follows what it takes rather than the ground it looks over.

use std::convert::Infallible;
use std::ops::RangeInclusive;
use std::sync::Arc;

use bevy::platform::collections::{HashMap, HashSet};

use crate::core::aged::{Aged, Kept};
use crate::core::content::Content;
use crate::core::ground::{
    ClumpField, Clumps, LaidGround, LaidReads, PaintNames, RankedNoise, SAMPLES_PER_METER,
};
use crate::core::math::{Pos, Rect, Rng};
use crate::core::units::{Bytes, Degrees, Meters};
use crate::core::work::OffFrame;
use crate::systems::area::PropPlacement;
use crate::systems::area::cleared::{GrownOn, StrewClearing};
use crate::systems::area::grown::GrownChunk;
use crate::systems::area::prop::{Footprint, PropId, Wades};
use crate::systems::area::scenery::expand::{SceneryChunk, SeedMix, mixed_seed};
use crate::systems::area::scenery::tree::SceneryNode;
use crate::systems::area::terrain::{GrowthLayer, KeepsTo, TerrainId};

/// The stands of an area's terrains, every terrain's one after another in the order the area
/// lists its terrains.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stands {
    on: Arc<[StandsOn]>,
    grown: Arc<[Arc<GrownStand>]>,
    /// The place of the first of each of `on` among `grown`.
    firsts: Arc<[usize]>,
}

/// One of the stands of an area's terrains: the terrain's place among the area's, and the stand's among
/// the terrain's own. So what a stand grows is told alike whatever the other terrains grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandAt {
    pub slot: usize,
    pub nth: usize,
}

/// The stands of one of an area's terrains, with all that what they grow follows from.
#[derive(Clone, Debug, PartialEq)]
pub struct StandsOn {
    /// The terrain, by its place among the area's.
    slot: usize,
    grown: Vec<Arc<GrownStand>>,
    footprints: HashMap<PropId, Footprint>,
}

/// A stand as an area grows it: on the terrain at `slot` among the area's.
#[derive(Clone, Debug)]
pub struct GrownStand {
    pub stand: GrowthLayer,
    pub slot: usize,
    /// How wide each of its kinds lies over the ground at its model's own size.
    widths: Vec<f64>,
    /// How far each kind's footprint reaches from where it stands, at its model's own size.
    reaches: Vec<f64>,
    /// The side of a cell of its lattice.
    cell: f64,
    clumps: Option<ClumpField>,
    /// How thick its terrain's growth lies, where its kinds keep to the heart or the edges of it.
    thick: KindsThick,
    /// How well each of its kinds thrives where, if its kinds keep to patches.
    patches: Vec<RankedNoise>,
    /// What its sites' draws begin mixed from.
    sites: SeedMix,
    /// What the draws of the blocks of each rank begin mixed from.
    ranks: [SeedMix; RANKS as usize + 1],
}

// The rest it holds follows from these.
impl PartialEq for GrownStand {
    fn eq(&self, other: &GrownStand) -> bool {
        self.stand == other.stand
            && self.slot == other.slot
            && self.widths == other.widths
            && self.reaches == other.reaches
            && self.clumps == other.clumps
            && self.thick == other.thick
    }
}

/// A prop a stand grows, and the share its site draws among the stand's sites: the lower it is, the
/// farther off a view still draws the prop.
#[derive(Clone, Debug, PartialEq)]
pub struct GrownProp {
    pub placed: PropPlacement,
    pub stand: StandAt,
    pub share: f64,
}

/// What a view shows of the stands' props, each stand by its place among [`Stands::grown`]. A
/// site is turned away as early as what is known of it allows: by its share before anything is
/// drawn for it, by the largest it could grow before the ground's fields are read for it, and
/// by what it grows last.
pub trait StandsShown {
    /// The share a site of the stand must draw under for anything it grows to show: none where
    /// nothing of the stand shows, 1 where every site may.
    fn below(&self, stand: usize) -> Option<f64>;

    /// Whether the stand's largest prop would show, grown to `scale` on a site drawing `share`.
    fn could_show(&self, stand: usize, share: f64, scale: f32) -> bool;

    /// Whether `prop` of the stand shows.
    fn shows(&self, stand: usize, prop: &GrownProp) -> bool;
}

/// Every prop of every stand, as a view beside them shows them.
struct AllShown;

impl StandsShown for AllShown {
    fn below(&self, _: usize) -> Option<f64> {
        Some(1.0)
    }

    fn could_show(&self, _: usize, _: f64, _: f32) -> bool {
        true
    }

    fn shows(&self, _: usize, _: &GrownProp) -> bool {
        true
    }
}

impl Stands {
    pub fn of(content: &Content, terrains: &[TerrainId]) -> Stands {
        let on = terrains.iter().enumerate();
        let on: Arc<[StandsOn]> = on
            .map(|(slot, terrain)| StandsOn::of(content, *terrain, slot))
            .collect();
        let firsts = on.iter().scan(0, |next, on| {
            let first = *next;
            *next += on.grown.len();
            Some(first)
        });
        Stands {
            firsts: firsts.collect(),
            grown: on.iter().flat_map(|on| on.grown.iter().cloned()).collect(),
            on,
        }
    }

    /// Those of each terrain, in the order the area lists them.
    pub fn on_each(&self) -> &[StandsOn] {
        &self.on
    }

    /// The place of a stand among [`Stands::grown`].
    pub fn index_of(&self, stand: StandAt) -> usize {
        self.firsts[stand.slot] + stand.nth
    }

    pub fn is_empty(&self) -> bool {
        self.grown.is_empty()
    }

    /// Every stand the area grows, each at its [`Stands::index_of`].
    pub fn grown(&self) -> &[Arc<GrownStand>] {
        &self.grown
    }

    /// Whether these grow what `before` grew on every terrain that goes by the number it did, which
    /// those of `moved` don't.
    pub fn alike_but_on(&self, moved: PaintNames, before: &Stands) -> bool {
        let stays = |on: &StandsOn| u8::try_from(on.slot).is_ok_and(|slot| !moved.contains(slot));
        let of = |stands: &Stands| -> Vec<StandsOn> {
            let on = stands.on.iter().filter(|on| stays(on));
            on.cloned().collect()
        };
        of(self) == of(before)
    }

    /// Every prop a stand grows, once each.
    pub fn kinds(&self) -> impl Iterator<Item = PropId> + '_ {
        let kinds = self.on.iter().flat_map(|on| on.footprints.keys());
        kinds.copied().collect::<HashSet<PropId>>().into_iter()
    }

    /// How far from where it stands the footprint of any prop they grow reaches.
    pub(super) fn reach(&self) -> Meters {
        Meters(self.on.iter().map(|on| on.reach().0).fold(0.0, f64::max))
    }

    /// The props the stands grow in `chunk` of `ground`, as `laid` lays it, clear of the ground
    /// `clearing` keeps, each with the share its site draws: the same, bit for bit and in the same
    /// order, on every machine.
    pub fn props_in(
        &self,
        (laid, off): (LaidGround<'_>, &OffFrame),
        clearing: &StrewClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Vec<GrownProp> {
        if self.is_empty() {
            return Vec::new();
        }
        let paint = PaintBlock::under(laid.whole(off), ground, chunk);
        let on = (laid.heights.whole(off), laid.liquid.whole(off));
        let each = self.on.iter();
        each.flat_map(|stands| stands.props_in((&paint, on), clearing, ground, chunk))
            .collect()
    }

    /// The props the stands grow `within` a stretch of `ground` that a view from far off
    /// `shows`: where `paint`, the paint of a stretch of the ground holding `within` at whatever
    /// level, has the stand's terrain, and by the liquid and the ground read no finer than
    /// `spacing`, or at their finest with none. Only the sites drawing a share low enough to
    /// show are gone over, and of those only the ones that could grow large enough have
    /// anything worked out, so a view that shows few works out and reads little, however much
    /// ground it looks over.
    pub fn props_shown_in(
        &self,
        (paint, on): (&PaintBlock, GrownOn<'_>),
        clearing: &StrewClearing,
        (ground, within): (Rect<Meters>, Rect<Meters>),
        spacing: Option<Meters>,
        shown: &impl StandsShown,
    ) -> Vec<GrownProp> {
        self.grown_in(
            paint,
            (ground, within),
            shown,
            |grown, wades| match spacing {
                Some(spacing) => clearing.lets_grow_from_afar(on, grown, wades, spacing),
                None => clearing.lets_grow(on, grown, wades),
            },
        )
    }

    /// The props the stands grow in every chunk of `ground` that `rect` reaches into.
    pub fn props_within(
        &self,
        (laid, off): (LaidGround<'_>, &OffFrame),
        clearing: &StrewClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        SceneryChunk::within(ground, rect)
            .iter()
            .flat_map(|chunk| self.props_in((laid, off), clearing, ground, chunk))
            .map(|grown| grown.placed)
            .collect()
    }

    /// The props the stands grow within `rect` of `ground` that `shown` shows, by the ground read
    /// no finer than its `level` needs: only the sites whose props could show are worked out,
    /// however much ground `rect` covers. Each node's paint is read through `paints`, which
    /// keeps what one read lays for the next.
    pub fn props_shown_within(
        &self,
        (laid, paints, off): (LaidGround<'_>, &NodePaints, &OffFrame),
        clearing: &StrewClearing,
        (ground, rect): (Rect<Meters>, Rect<Meters>),
        level: u8,
        shown: &impl StandsShown,
    ) -> Vec<GrownProp> {
        if self.is_empty() {
            return Vec::new();
        }
        let on = (laid.heights.whole(off), laid.liquid.whole(off));
        SceneryNode::within(ground, SceneryNode::reading(level), rect)
            .flat_map(|node| {
                let paint = paints.get(node).unwrap_or_else(|| {
                    let paint = Arc::new(PaintBlock::over(
                        laid.whole(off),
                        ground,
                        (node.first_chunk(), node.chunks_across()),
                        node.ground_level(),
                    ));
                    paints.insert(node, paint.clone());
                    paint
                });
                self.props_shown_in(
                    (&paint, on),
                    clearing,
                    (ground, node.bounds(ground)),
                    node.ground_spacing(),
                    shown,
                )
            })
            .collect()
    }

    /// The props the stands grow `within` a stretch of `ground` that `shown` shows, where
    /// `paint` has the stand's terrain and `lets` lets them grow.
    fn grown_in(
        &self,
        paint: &PaintBlock,
        (ground, within): (Rect<Meters>, Rect<Meters>),
        shown: &impl StandsShown,
        lets: impl Fn((&PropPlacement, &Footprint), &Wades) -> bool,
    ) -> Vec<GrownProp> {
        let each = self.on.iter();
        each.zip(self.firsts.iter())
            .flat_map(|(on, first)| on.grown_in((paint, *first), (ground, within), shown, &lets))
            .collect()
    }
}

impl StandsOn {
    fn of(content: &Content, terrain: TerrainId, slot: usize) -> StandsOn {
        let terrain = terrain.get(content);
        let stands = terrain.stands.iter();
        let grown: Vec<Arc<GrownStand>> = stands
            .filter(|stand| !stand.props.is_empty())
            .map(|stand| {
                let widths = stand.props.iter().map(|kind| {
                    kind.prop.get(content).info(content).map_or(0.0, |model| {
                        let spread = model.bounds.max - model.bounds.min;
                        f64::from(spread.x.max(spread.z))
                    })
                });
                let reaches = stand.props.iter().map(|kind| {
                    let footprint = &kind.prop.get(content).footprint;
                    footprint.reach().map_or(0.0, |reach| reach.0)
                });
                let wide = (widths.collect(), reaches.collect());
                Arc::new(GrownStand::new(stand.clone(), slot, wide, terrain.clumps))
            })
            .collect();
        let kinds = grown.iter().flat_map(|grown| &grown.stand.props);
        let footprints = kinds
            .map(|kind| (kind.prop, kind.prop.get(content).footprint.clone()))
            .collect();
        StandsOn {
            slot,
            grown,
            footprints,
        }
    }

    /// How far from where it stands the footprint of any prop they grow reaches.
    pub(super) fn reach(&self) -> Meters {
        let reaches = self.grown.iter().flat_map(|grown| {
            let largest = f64::from(grown.stand.size.max);
            grown.reaches.iter().map(move |reach| reach * largest)
        });
        Meters(reaches.fold(0.0, f64::max))
    }

    /// What of [`Stands::props_in`] these grow, where `paint` lies under `chunk`.
    pub(super) fn props_in(
        &self,
        (paint, on): (&PaintBlock, GrownOn<'_>),
        clearing: &StrewClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Vec<GrownProp> {
        self.grown_in(
            (paint, 0),
            (ground, chunk.bounds(ground)),
            &AllShown,
            &|grown: (&PropPlacement, &Footprint), wades: &Wades| {
                clearing.lets_grow(on, grown, wades)
            },
        )
    }

    /// What these grow, `shown` told of each by its place among those of which the first of these is
    /// the `first`.
    fn grown_in(
        &self,
        (paint, first): (&PaintBlock, usize),
        (ground, within): (Rect<Meters>, Rect<Meters>),
        shown: &impl StandsShown,
        lets: &impl Fn((&PropPlacement, &Footprint), &Wades) -> bool,
    ) -> Vec<GrownProp> {
        let mut props = Vec::new();
        if !paint.has(self.slot) {
            return props;
        }
        let mut sites: Vec<Sites<'_>> = self.grown.iter().map(|grown| Sites::of(grown)).collect();
        for (nth, grown) in self.grown.iter().enumerate() {
            let index = first + nth;
            let Some(below) = shown.below(index) else {
                continue;
            };
            let wades = Wades::new(grown.stand.wading, grown.stand.seed);
            let cells = |low: f64, high: f64| {
                (low / grown.cell).floor() as i64..=(high / grown.cell).floor() as i64
            };
            let reached = (
                cells(within.min_x(), within.max_x()),
                cells(within.min_y(), within.max_y()),
            );
            for (cell, early) in grown.ranked(reached, below) {
                let drawn = grown.drawn(cell);
                let at = drawn.at;
                let inside = at.x >= within.min_x()
                    && at.x < within.max_x()
                    && at.y >= within.min_y()
                    && at.y < within.max_y();
                if !inside || !ground.contains(at) || paint.at(at) != Some(grown.slot) {
                    continue;
                }
                if early
                    .is_some_and(|share| !shown.could_show(index, share, grown.scale(share, 1.0)))
                {
                    continue;
                }
                let rooted = *sites[nth]
                    .rooted
                    .entry(cell)
                    .or_insert_with(|| grown.takes_root(cell, drawn, early));
                let Some(rooted) = rooted else {
                    continue;
                };
                if !shown.could_show(index, rooted.share, rooted.scale) {
                    continue;
                }
                let Some(sown) = sites[nth].sown(cell) else {
                    continue;
                };
                let prop = GrownProp {
                    placed: PropPlacement {
                        prop: grown.stand.props[sown.kind].prop,
                        at: sown.at,
                        yaw: sown.yaw,
                        scale: sown.scale,
                        rise: Meters::default(),
                    },
                    stand: StandAt {
                        slot: self.slot,
                        nth,
                    },
                    share: sown.share,
                };
                let grows = shown.shows(index, &prop)
                    && stands(&mut sites, nth, cell)
                    && lets((&prop.placed, &self.footprints[&prop.placed.prop]), &wades);
                if grows {
                    props.push(prop);
                }
            }
        }
        props
    }
}

/// Whether what the site of `cell` of the stand at `index` grows stands: it keeps its place in
/// its own stand, and reaches into the footprint of no prop standing in an earlier stand of its
/// terrain, so nothing grows inside something else. `sites` are those of the terrain's stands, in
/// order.
fn stands(sites: &mut [Sites<'_>], index: usize, cell: (i64, i64)) -> bool {
    if let Some(&stood) = sites[index].stood.get(&cell) {
        return stood;
    }
    let stood = match sites[index].sown(cell) {
        Some(sown) if sites[index].keeps_its_place(cell, ROOM_ASKED) => {
            (0..index).all(|earlier| !taken_by(sites, earlier, sown))
        }
        _ => false,
    };
    sites[index].stood.insert(cell, stood);
    stood
}

/// Whether a prop standing in the stand at `earlier` takes the ground `sown` would stand on.
fn taken_by(sites: &mut [Sites<'_>], earlier: usize, sown: Sown) -> bool {
    let grown = sites[earlier].grown;
    let reach = grown.reaches.iter().copied().fold(0.0, f64::max);
    let farthest = reach * f64::from(grown.stand.size.max);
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
            if grown.site((column, row)).distance_to(sown.at) >= farthest + sown.width / 2.0 {
                continue;
            }
            let Some(rooted) = sites[earlier].rooted((column, row), None) else {
                continue;
            };
            let reached = reach * f64::from(rooted.scale) + sown.width / 2.0;
            if rooted.at.distance_to(sown.at) >= reached {
                continue;
            }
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
        stand: GrowthLayer,
        slot: usize,
        (widths, reaches): (Vec<f64>, Vec<f64>),
        clumps: Option<Clumps>,
    ) -> GrownStand {
        let thick = clumps.map(ClumpField::thick);
        let clumps = stand.among.grown_by(clumps, stand.clumps);
        let keeps_to_a_side = (stand.props.iter()).any(|prop| !prop.keeps_to.is_anywhere());
        let thick = match thick {
            Some(_) if !keeps_to_a_side => KindsThick::Unread,
            Some(thick) if clumps.as_ref() == Some(&thick) => KindsThick::AsRooted,
            Some(thick) => KindsThick::Read(thick),
            None => KindsThick::Unread,
        };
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
        let mix = SeedMix::of(stand.seed);
        GrownStand {
            cell: 1.0 / f64::from(stand.per_square_meter).sqrt(),
            sites: mix.with(STAND_SALT).with(0),
            ranks: std::array::from_fn(|rank| mix.with(SHARE_SALT).with(rank as u64)),
            stand,
            slot,
            widths,
            reaches,
            clumps,
            thick,
            patches,
        }
    }

    /// The field its sites take root by, if it follows its terrain's clumps or clumps of its own.
    pub fn clumps(&self) -> Option<&ClumpField> {
        self.clumps.as_ref()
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
        let scale = f64::from(self.stand.size.min + self.stand.size.max) / 2.0;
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

    /// Where the site of `cell` lies.
    fn site(&self, cell: (i64, i64)) -> Pos<Meters> {
        self.drawn(cell).at
    }

    /// The site of `cell`, which drew `drawn`, if it takes root, drawing `share` where that is
    /// known already: nothing about it depends on who asks.
    fn takes_root(&self, cell: (i64, i64), drawn: SiteDrawn, share: Option<f64>) -> Option<Rooted> {
        let thick = match &self.clumps {
            Some(clumps) => clumps.above(drawn.at, f64::from(drawn.root))?,
            None => 1.0,
        };
        let share = share.unwrap_or_else(|| self.share(cell));
        Some(Rooted {
            at: drawn.at,
            picks: drawn.kind,
            yaw: drawn.yaw,
            scale: self.scale(share, thick),
            share,
            thick,
            kind: None,
        })
    }

    /// What the site of `cell` draws by itself, before anything is read of the ground it lies
    /// on.
    fn drawn(&self, cell: (i64, i64)) -> SiteDrawn {
        let mut rng = Rng::new(self.sites.with(cell.1 as u64).with(cell.0 as u64).seed());
        SiteDrawn {
            at: Pos::new(
                (cell.0 as f64 + f64::from(rng.rand_float())) * self.cell,
                (cell.1 as f64 + f64::from(rng.rand_float())) * self.cell,
            ),
            root: rng.rand_float(),
            kind: rng.rand_float(),
            yaw: Degrees(rng.rand_float() * 360.0),
        }
    }

    /// How large a site drawing `share` grows its prop where the stand takes root at every
    /// site: the larger the lower its share, so the largest of a stand are those a view shows
    /// from farthest.
    pub fn grows_to(&self, share: f64) -> f32 {
        self.scale(share, 1.0)
    }

    /// The share a site must draw under to grow a prop at least `width` wide, were it the
    /// stand's widest kind where the stand takes root at every site: 1 where any site may.
    fn as_wide_under(&self, width: f64) -> f64 {
        let range = &self.stand.size;
        let widest = self.widths.iter().copied().fold(0.0, f64::max);
        let needed = width / widest;
        if needed.is_nan() || needed <= f64::from(range.min) {
            return 1.0;
        }
        let under = (f64::from(range.max) - needed) / f64::from(range.max - range.min);
        under * (1.0 + AS_WIDE_MARGIN) + AS_WIDE_MARGIN
    }

    /// How large a site drawing `share` grows its prop where the stand takes root `thick`: the
    /// larger the thicker.
    fn scale(&self, share: f64, thick: f64) -> f32 {
        let range = &self.stand.size;
        range.min + ((1.0 - share) * thick) as f32 * (range.max - range.min)
    }

    /// The share the site of `cell` draws, between 0 and 1: as low as its rank says, the rank
    /// being how many blocks of cells, each twice as wide as the last, it is the chief of. A
    /// block's chief is the chief of the quarter it names its heir, so a site of rank r draws
    /// between 4^-(r+1) and 4^-r: the shares lie evenly over all the sites, and the sites
    /// drawing under any share are chiefs of the blocks of one rank.
    fn share(&self, cell: (i64, i64)) -> f64 {
        self.share_of_chief(cell, 0)
    }

    /// [`GrownStand::share`] of a cell known to be the chief of its block of `rank`.
    fn share_of_chief(&self, cell: (i64, i64), mut rank: u32) -> f64 {
        while rank < RANKS
            && self.heir(rank + 1, quarter_over(cell, rank + 1)) == quarter_in(cell, rank)
        {
            rank += 1;
        }
        let drawn = self.ranks[0].with(cell.1 as u64).with(cell.0 as u64).seed();
        let drawn = (drawn >> 11) as f64 / (1u64 << 53) as f64;
        0.25f64.powi(rank as i32) * (0.25 + 0.75 * drawn)
    }

    /// Which quarter of the block at `block` among those of `rank` is its heir: 0 or 1 across
    /// and down.
    fn heir(&self, rank: u32, block: (i64, i64)) -> (i64, i64) {
        let drawn = self.ranks[rank as usize]
            .with(block.1 as u64)
            .with(block.0 as u64)
            .seed();
        (((drawn >> 40) & 1) as i64, ((drawn >> 41) & 1) as i64)
    }

    /// The cell whose site is chief of the block at `block` among those of `rank`.
    fn chief(&self, rank: u32, block: (i64, i64)) -> (i64, i64) {
        (1..=rank).rev().fold(block, |block, rank| {
            let heir = self.heir(rank, block);
            (block.0 * 2 + heir.0, block.1 * 2 + heir.1)
        })
    }

    /// The cells among `columns` and `rows` whose sites draw a share under `below`, row by row,
    /// each with its share where `below` leaves any out: the chiefs of the blocks of the rank
    /// that share asks, so no other cell is gone over.
    fn ranked(
        &self,
        (columns, rows): (RangeInclusive<i64>, RangeInclusive<i64>),
        below: f64,
    ) -> impl Iterator<Item = ((i64, i64), Option<f64>)> + '_ {
        let mut rank = 0;
        while rank < RANKS && 0.25f64.powi(rank as i32 + 1) >= below {
            rank += 1;
        }
        let blocks = |cells: &RangeInclusive<i64>| (cells.start() >> rank)..=(cells.end() >> rank);
        let across = blocks(&columns);
        blocks(&rows)
            .flat_map(move |row| across.clone().map(move |column| (column, row)))
            .map(move |block| self.chief(rank, block))
            .filter(move |cell| columns.contains(&cell.0) && rows.contains(&cell.1))
            .filter_map(move |cell| {
                if below >= 1.0 {
                    return Some((cell, None));
                }
                let share = self.share_of_chief(cell, rank);
                (share < below).then_some((cell, Some(share)))
            })
    }

    /// The kind growing on the site `rooted`, by what it drew between 0 and 1: each as often as
    /// its share says, and where the stand's kinds keep to patches, as much oftener as it thrives
    /// there.
    fn kind_at(&self, rooted: &Rooted) -> usize {
        if self.stand.props.len() == 1 {
            return 0;
        }
        let (at, drawn) = (rooted.at, rooted.picks);
        let thick = match &self.thick {
            KindsThick::Unread => None,
            KindsThick::AsRooted => Some(rooted.thick),
            KindsThick::Read(thick) => Some(thick.at(at)),
        };
        let weights: Vec<f64> = self
            .stand
            .props
            .iter()
            .enumerate()
            .map(|(kind, prop)| {
                let keeps = match (prop.keeps_to, thick) {
                    (KeepsTo::Heart, Some(thick)) => thick,
                    (KeepsTo::Edge, Some(thick)) => 1.0 - thick,
                    _ => 1.0,
                };
                if keeps == 0.0 {
                    return 0.0;
                }
                let thrives = match (&self.stand.patches, self.patches.get(kind)) {
                    (Some(patches), Some(thriving)) => {
                        f64::from(patches.dominance).powf(thriving.at(at))
                    }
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
}

/// What a site draws by itself: where it lies, and what settles whether it takes root, which
/// kind it grows and turned how.
#[derive(Clone, Copy)]
struct SiteDrawn {
    at: Pos<Meters>,
    root: f32,
    kind: f32,
    yaw: Degrees,
}

/// A site that took root: where and how large it grows, and which kind once that is asked,
/// which is told last since it costs the most to tell, a reading of every kind's patches.
#[derive(Clone, Copy)]
struct Rooted {
    at: Pos<Meters>,
    /// What the site drew to pick its kind by, between 0 and 1.
    picks: f32,
    yaw: Degrees,
    scale: f32,
    share: f64,
    /// How thick the growth it took root by lies there.
    thick: f64,
    kind: Option<usize>,
}

/// How thick a stand's kinds find the growth of its terrain, which they keep to the heart or the
/// edges of.
#[derive(Clone, Debug, PartialEq)]
enum KindsThick {
    /// Not at all: none of them keeps to either, or the terrain has no clumps.
    Unread,
    /// As thick as its sites take root by, the very growth they keep to.
    AsRooted,
    Read(ClumpField),
}

/// What a site that took root grows, and how wide it lies over the ground.
#[derive(Clone, Copy)]
struct Sown {
    at: Pos<Meters>,
    kind: usize,
    scale: f32,
    yaw: Degrees,
    width: f64,
    share: f64,
}

/// The block among those of `rank` that holds `cell`.
fn quarter_over(cell: (i64, i64), rank: u32) -> (i64, i64) {
    (cell.0 >> rank, cell.1 >> rank)
}

/// Which quarter of the block over it the block of `rank` holding `cell` is: 0 or 1 across and
/// down.
fn quarter_in(cell: (i64, i64), rank: u32) -> (i64, i64) {
    ((cell.0 >> rank) & 1, (cell.1 >> rank) & 1)
}

/// The sites of a stand worked out while a chunk is grown, each once.
struct Sites<'a> {
    grown: &'a GrownStand,
    rooted: HashMap<(i64, i64), Option<Rooted>>,
    kept: HashMap<((i64, i64), u8), bool>,
    stood: HashMap<(i64, i64), bool>,
    /// How wide the stand's widest kind lies at its model's size.
    widest_kind: f64,
}

impl<'a> Sites<'a> {
    fn of(grown: &'a GrownStand) -> Sites<'a> {
        Sites {
            grown,
            rooted: HashMap::new(),
            kept: HashMap::new(),
            stood: HashMap::new(),
            widest_kind: grown.widths.iter().copied().fold(0.0, f64::max),
        }
    }

    /// The site of `cell` if it takes root, drawing `share` where that is known already.
    fn rooted(&mut self, cell: (i64, i64), share: Option<f64>) -> Option<Rooted> {
        let grown = self.grown;
        *self
            .rooted
            .entry(cell)
            .or_insert_with(|| grown.takes_root(cell, grown.drawn(cell), share))
    }

    /// What the site of `cell` grows, if it takes root.
    fn sown(&mut self, cell: (i64, i64)) -> Option<Sown> {
        let grown = self.grown;
        let rooted = self
            .rooted
            .entry(cell)
            .or_insert_with(|| grown.takes_root(cell, grown.drawn(cell), None))
            .as_mut()?;
        let kind = rooted.kind.unwrap_or_else(|| grown.kind_at(rooted));
        rooted.kind = Some(kind);
        let at = rooted.at;
        Some(Sown {
            at,
            kind,
            scale: rooted.scale,
            yaw: rooted.yaw,
            width: grown.widths[kind] * f64::from(rooted.scale),
            share: rooted.share,
        })
    }

    /// Whether what the site of `cell` grows keeps its place among its neighbours: no wider
    /// prop of the stand that itself keeps its place, asked `asked` deep, stands closer than
    /// the stand's room between the two. Asked no deeper, a neighbour keeps its place. Only the
    /// sites that draw a share low enough to grow as wide are gone over: a site taken from far
    /// off, which draws a low share and so grows wide itself, has few or none.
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
        let widest = self.widest_kind * f64::from(self.grown.stand.size.max);
        let reach = (apart * (sown.width + widest) / 2.0 / self.grown.cell).ceil() as i64;
        let beside = (
            cell.0 - reach..=cell.0 + reach,
            cell.1 - reach..=cell.1 + reach,
        );
        let grown = self.grown;
        let kept = grown
            .ranked(beside, grown.as_wide_under(sown.width))
            .all(|(other, share)| {
                let Some(rooted) = self.rooted(other, share).filter(|_| other != cell) else {
                    return true;
                };
                let widest = self.widest_kind * f64::from(rooted.scale);
                let room = apart * (sown.width + widest) / 2.0;
                if widest < sown.width || rooted.at.distance_to(sown.at) >= room {
                    return true;
                }
                let Some(crowding) = self.sown(other) else {
                    return true;
                };
                let wider = (crowding.width, other) > (sown.width, cell);
                let room = apart * (sown.width + crowding.width) / 2.0;
                !(wider
                    && crowding.at.distance_to(sown.at) < room
                    && self.keeps_its_place(other, asked - 1))
            });
        self.kept.insert((cell, asked), kept);
        kept
    }
}

/// What stands grow in the chunks of a ground laid over an area's own asked about lately: what stands
/// on it and what lies over it for the covers to grow round ask about the same.
pub struct GrownLately(quick_cache::sync::Cache<SceneryChunk, Arc<GrownChunk>>);

impl Default for GrownLately {
    fn default() -> GrownLately {
        GrownLately(quick_cache::sync::Cache::new(GROWN_CHUNKS_KEPT))
    }
}

impl GrownLately {
    /// What `stands` grow in `chunk` of `ground`, as `laid`, the one ground this is of, lays it,
    /// clear of the ground `clearing` keeps: grown once for all who ask about it lately.
    pub fn grown_in(
        &self,
        stands: &Stands,
        laid: (LaidGround<'_>, &OffFrame),
        clearing: &StrewClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Arc<GrownChunk> {
        let Ok(grown) = self.0.get_or_insert_with(&chunk, || {
            let props = stands.props_in(laid, clearing, ground, chunk);
            Ok::<_, Infallible>(Arc::new(GrownChunk { props }))
        });
        grown
    }

    /// Takes in what `was` holds of the chunks of `ground` that none of `apart` reaches into.
    pub fn take_in(&self, was: &GrownLately, ground: Rect<Meters>, apart: &[Rect<Meters>]) {
        for (chunk, grown) in was.0.iter() {
            let bounds = chunk.bounds(ground);
            if !apart.iter().any(|apart| apart.intersects(&bounds)) {
                self.0.insert(chunk, grown);
            }
        }
    }
}

/// How many chunks what stands grow is kept of, at the most: several times those one hold of the
/// ground round a body asks about, so that what its walks, its shelter and the holds beside it
/// share is grown once.
const GROWN_CHUNKS_KEPT: usize = 512;

/// The paint of the nodes of one ground, as its readers lay it, kept at hand with the ground's
/// blocks: what the same ground lays alike for every reader of it.
pub type NodePaints = Aged<SceneryNode, PaintBlock>;

/// The paint under a stretch of the ground at one of its levels, as the stands read which
/// terrain lies where: a chunk's own at the finest, or a wider stretch's at a coarser level, so
/// what stands far off reads no fine ground.
pub struct PaintBlock {
    pixels: Vec<u8>,
    painted: [bool; 256],
    origin: Pos<Meters>,
    per_meter: f64,
    columns: u32,
    rows: u32,
}

impl Kept for PaintBlock {
    fn bytes(&self) -> Bytes {
        Bytes(self.pixels.len() as u64 + size_of::<PaintBlock>() as u64)
    }
}

impl PaintBlock {
    /// The finest paint under `chunk` of `ground`, as `laid` lays it.
    pub fn under(laid: LaidReads<'_>, ground: Rect<Meters>, chunk: SceneryChunk) -> PaintBlock {
        PaintBlock::over(laid, ground, (chunk, 1), 0)
    }

    /// The paint of `level` under the `chunks` chunks each way of `ground` from `first`, as
    /// `laid` lays it: `chunks` a power of two, and `level` no coarser than leaves the stretch a
    /// pixel.
    pub fn over(
        laid: LaidReads<'_>,
        ground: Rect<Meters>,
        (first, chunks): (SceneryChunk, u32),
        level: u8,
    ) -> PaintBlock {
        let pixel = |chunk: u32| (i64::from(chunk) * i64::from(CHUNK_PIXELS)) >> level;
        let side = ((chunks * CHUNK_PIXELS) >> level).max(1);
        let pixels = laid.block_at(level, (pixel(first.column), pixel(first.row)), side, side);
        let mut painted = [false; 256];
        for &pixel in &pixels {
            painted[usize::from(pixel)] = true;
        }
        PaintBlock {
            pixels,
            painted,
            origin: first.bounds(ground).origin,
            per_meter: f64::from(SAMPLES_PER_METER) / f64::from(1u32 << level),
            columns: side,
            rows: side,
        }
    }

    /// The places of the terrains that paint any of the stretch.
    pub(super) fn slots(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.painted.len()).filter(|&slot| self.has(slot))
    }

    /// Whether the terrain at `slot` paints any of the stretch.
    fn has(&self, slot: usize) -> bool {
        self.painted.get(slot).is_some_and(|&painted| painted)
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

/// Sets the shares a stand's sites draw apart from what they grow.
const SHARE_SALT: u64 = 0x0053_4841_5245;

/// How many ranks a stand's sites have above the lowest. A site of the highest draws a share
/// finer than a seed of a prop holds, so the cull tells those of the top few ranks from none
/// alike; but every site's share hangs on how many there are, so fewer would move every
/// stand's props.
const RANKS: u32 = 12;

/// How much higher a share a site may draw than the one that grows it as wide as another, and
/// still be gone over as one that might: more than the scales' rounding moves it.
const AS_WIDE_MARGIN: f64 = 1e-6;

/// How deep a site asks whether the wider neighbour crowding it keeps its own place: one deep
/// a prop gives way to neighbours that themselves gave way, and leaves holes round nothing;
/// three deep such holes are rare, and what a site asks stays within a few cells of it.
const ROOM_ASKED: u8 = 3;
