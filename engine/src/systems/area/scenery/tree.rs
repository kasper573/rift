//! The tree an area's props stand in: a quadtree over its ground whose leaves are the chunks. A
//! leaf holds every prop standing in its chunk. A node above holds those of its children's that
//! show from as far off as it stands, as many of each source as its share of the node's count
//! allows, picked by what each prop is by itself: so a parent's props are always among its
//! children's, and a view stands a bounded number of nodes of a bounded number of props however
//! much the land holds and however far it reaches.

use std::cell::{OnceCell, RefCell};
use std::collections::BinaryHeap;
use std::sync::Arc;

use bevy::platform::collections::HashMap;

use super::distance_to;
use super::expand::{self, ChunkSpan, SceneryChunk};
use super::plan::Seen;
use crate::core::ground::{FINEST_STEP, HeightReads, LaidGround, TileKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::PartKey;
use crate::core::render::camera::Lens;
use crate::core::render::world::gpu::arena::ModelSize;
use crate::core::render::world::lod::{self, GRAIN_PIXELS, SPLIT_SHARE};
use crate::core::units::Meters;
use crate::core::work::OffFrame;
use crate::systems::area::prop::{PropId, SizeRange};
use crate::systems::area::stand::{GrownProp, GrownStand, PaintBlock, StandsShown};
use crate::systems::area::{Area, ModuleKey, PropPlacement, PropSource};

/// A node of the tree over an area's ground: at level 0 a chunk, and at each level above the
/// four nodes under it, by its place among the nodes of its level across and down from the
/// ground's corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneryNode {
    pub level: u8,
    pub column: u32,
    pub row: u32,
}

impl SceneryNode {
    /// The coarsest level of the tree, whose nodes span a ground of any size in a few.
    pub const TOP: u8 = 27;

    /// The node that is `chunk` alone.
    pub fn leaf(chunk: SceneryChunk) -> SceneryNode {
        SceneryNode {
            level: 0,
            column: chunk.column,
            row: chunk.row,
        }
    }

    /// The chunk a leaf is, none for a node above the leaves.
    pub fn chunk(self) -> Option<SceneryChunk> {
        (self.level == 0).then_some(SceneryChunk {
            column: self.column,
            row: self.row,
        })
    }

    /// How far a node of `level` reaches along each side.
    pub fn side(level: u8) -> f64 {
        SceneryChunk::SIDE.0 * (1u64 << level) as f64
    }

    /// Every node of `level` of `ground` that `rect` reaches into, row by row.
    pub fn within(
        ground: Rect<Meters>,
        level: u8,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = SceneryNode> {
        let side = SceneryNode::side(level);
        let across = (ground.size.width / side).ceil() as u32;
        let down = (ground.size.height / side).ceil() as u32;
        let first = |at: f64, origin: f64, count: u32| {
            (((at - origin) / side).floor() as i64).clamp(0, i64::from(count)) as u32
        };
        let past = |at: f64, origin: f64, count: u32| {
            ((((at - origin) / side).floor() as i64) + 1).clamp(0, i64::from(count)) as u32
        };
        let columns = first(rect.min_x(), ground.origin.x, across)
            ..past(rect.max_x(), ground.origin.x, across);
        let rows =
            first(rect.min_y(), ground.origin.y, down)..past(rect.max_y(), ground.origin.y, down);
        rows.flat_map(move |row| {
            columns
                .clone()
                .map(move |column| SceneryNode { level, column, row })
        })
    }

    /// The ground the node stands over, past the ground's far edges where it lies on them.
    pub fn bounds(self, ground: Rect<Meters>) -> Rect<Meters> {
        let side = SceneryNode::side(self.level);
        Rect::new(
            Pos::new(
                ground.origin.x + f64::from(self.column) * side,
                ground.origin.y + f64::from(self.row) * side,
            ),
            Size::new(side, side),
        )
    }

    /// The four nodes of the level below that make this one up.
    pub fn children(self) -> [SceneryNode; 4] {
        let level = self.level - 1;
        let (column, row) = (self.column * 2, self.row * 2);
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| SceneryNode {
            level,
            column: column + x,
            row: row + y,
        })
    }

    /// The node of the level above that this one is a quarter of.
    pub fn parent(self) -> SceneryNode {
        SceneryNode {
            level: self.level + 1,
            column: self.column / 2,
            row: self.row / 2,
        }
    }

    /// Whether `other` is this node or stands within it.
    pub fn holds(self, other: SceneryNode) -> bool {
        other.level <= self.level && {
            let down = self.level - other.level;
            other.column >> down == self.column && other.row >> down == self.row
        }
    }

    /// The first chunk of the ground the node covers.
    pub fn first_chunk(self) -> SceneryChunk {
        SceneryChunk {
            column: self.column << self.level,
            row: self.row << self.level,
        }
    }

    /// How many chunks the node spans each way.
    pub fn chunks_across(self) -> u32 {
        1 << self.level
    }

    /// The chunks of `ground` the node covers.
    pub fn chunks(self, ground: Rect<Meters>) -> ChunkSpan {
        let first = self.first_chunk();
        let chunks = self.chunks_across();
        let across = (ground.size.width / SceneryChunk::SIDE.0).ceil().max(1.0) as u32;
        let down = (ground.size.height / SceneryChunk::SIDE.0).ceil().max(1.0) as u32;
        ChunkSpan {
            columns: first.column.min(across)..(first.column + chunks).min(across),
            rows: first.row.min(down)..(first.row + chunks).min(down),
        }
    }

    /// The level of the largest nodes whose props stand on and grow by ground no coarser than
    /// its `level`.
    pub fn reading(level: u8) -> u8 {
        (level.saturating_add(1)).clamp(FINEST_GROUND_UP_TO, Self::TOP)
    }

    /// How far apart the samples of the ground lie that a view reads `distance` off its eyes: as
    /// the widest node it stands there reads them.
    pub fn spacing_seen(distance: Meters) -> Meters {
        let stands = |level: &u8| Self::side(*level) <= SPLIT_SHARE * distance.0;
        let level = (0..=Self::TOP).rev().find(stands).unwrap_or(0);
        let node = SceneryNode {
            level,
            column: 0,
            row: 0,
        };
        node.ground_spacing().unwrap_or(FINEST_STEP)
    }

    /// The level of the ground the node's props stand on and grow by: the finest up to level
    /// 2, and past it the coarsest whose samples lie no farther apart than a 128th of the
    /// node's side, so a node reads as much ground whatever its size.
    pub fn ground_level(self) -> u8 {
        if self.level <= FINEST_GROUND_UP_TO {
            0
        } else {
            self.level - 1
        }
    }

    /// How far apart the samples of the ground the node reads lie: none for the finest, which is
    /// read as everything standing on the ground reads it.
    pub fn ground_spacing(self) -> Option<Meters> {
        let level = self.ground_level();
        (level > 0).then(|| TileKey::spacing(level))
    }
}

/// How much nearer than its eyes may come a plan takes them to come to the nodes it splits, at
/// the least: the finer nodes of ground a view moves toward are asked for that far before the
/// sight counts them missing. As far whatever the node's size, since a wide node takes no longer
/// to stand than a narrow one.
pub(super) const LEAD: Meters = Meters(4.0 * super::plan::AHEAD);

/// The share of how far off the ground its eyes stand a plan takes them nearer, where that is
/// more than [`LEAD`]: a view drawn back moves across the ground as much faster as it is
/// farther off, so it needs as much more lead to stand what it moves toward before it gets there.
pub(super) const LEAD_SHARE: f64 = 1.0 / 16.0;

/// The nodes a view stands, and how many times wider than a view stands it a node had to be
/// to be split: 1 where the view's count of nodes held all it asked for, more where it ran out.
pub(super) struct Cut {
    pub nodes: Vec<SceneryNode>,
    pub split_over: f64,
}

/// Every node a view of `seen` stands over `ground`, nearest first: from the nodes that reach
/// the `horizon`, a node is split while it lies within what the view stands whole, or is wider
/// than [`SPLIT_SHARE`] of how near any eye may come to it, the plan's lead nearer than that;
/// the most urgent first, until `most` nodes stand. Nodes wholly past the horizon stand for
/// nothing.
pub(super) fn wanted_nodes(
    ground: Rect<Meters>,
    seen: &Seen,
    heights: HeightReads<'_>,
    horizon: f64,
    most: usize,
) -> Cut {
    let at = seen.at();
    let lead = seen.lead();
    if !horizon.is_finite() || ground.size.width <= 0.0 || ground.size.height <= 0.0 {
        return Cut {
            nodes: Vec::new(),
            split_over: 1.0,
        };
    }
    let reaches = |node: SceneryNode| distance_to(node.bounds(ground), at) <= horizon;
    let mut top = 0u8;
    while SceneryNode::side(top) < 2.0 * horizon
        && SceneryNode::side(top) < ground.size.width.max(ground.size.height)
        && top < SceneryNode::TOP
    {
        top += 1;
    }
    let around = Rect::new(at, Size::zero()).inflate(horizon, horizon);
    let mut open: BinaryHeap<Urgent> = SceneryNode::within(ground, top, around)
        .filter(|node| reaches(*node))
        .map(|node| Urgent::of(node, ground, seen, heights, lead))
        .collect();
    let mut stood = Vec::new();
    let mut split_over = 1.0;
    while let Some(urgent) = open.pop() {
        let node = urgent.node;
        let splits = node.level > 0 && urgent.urgency > 1.0;
        if !splits {
            stood.push(node);
            continue;
        }
        let children: Vec<SceneryNode> = node
            .children()
            .into_iter()
            .filter(|child| {
                let bounds = child.bounds(ground);
                bounds.min_x() < ground.max_x()
                    && bounds.min_y() < ground.max_y()
                    && reaches(*child)
            })
            .collect();
        if stood.len() + open.len() + children.len() > most {
            split_over = urgent.urgency;
            stood.push(node);
            stood.extend(open.drain().map(|urgent| urgent.node));
            break;
        }
        open.extend(
            children
                .into_iter()
                .map(|child| Urgent::of(child, ground, seen, heights, lead)),
        );
    }
    stood.sort_by(|a, b| {
        let (a, b) = (
            seen.order(a.bounds(ground).center()),
            seen.order(b.bounds(ground).center()),
        );
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    Cut {
        nodes: stood,
        split_over,
    }
}

/// Whether the sight of `seen` itself asks for `node` over `ground`: one within its `horizon`
/// whose parent it would split, as many times wider than it stands a node as `split_over`, or
/// one of the coarsest. What a plan stands ahead of that, past the horizon as well as finer, is
/// not yet missed.
pub(super) fn due(
    node: SceneryNode,
    ground: Rect<Meters>,
    (seen, heights): (&Seen, HeightReads<'_>),
    (horizon, split_over): (f64, f64),
) -> bool {
    if distance_to(node.bounds(ground), seen.at()) > horizon {
        return false;
    }
    let parent = node.parent();
    let whole = SceneryNode::side(node.level) >= ground.size.width.max(ground.size.height);
    whole
        || node.level >= SceneryNode::TOP
        || urgency(parent, ground, seen, heights, Meters(0.0)) > split_over
}

/// What a node above the leaves keeps of what stands in it: how large a prop must show to be
/// told apart where the node is nearest shown, and how many props the node holds at the most.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thinning {
    /// The grain where the node is nearest shown, in metres.
    grain: f64,
    most: u32,
    /// How much ground the node covers, in square metres.
    ground: f64,
}

impl Thinning {
    /// What a node of `level` keeps for a view through `lens` holding `most` props a node.
    pub fn of(level: u8, lens: Lens, most: u32) -> Thinning {
        let side = SceneryNode::side(level);
        let nearest = Meters(side / SPLIT_SHARE);
        Thinning {
            grain: f64::from(GRAIN_PIXELS / lens.pixels_per_meter(nearest)),
            most,
            ground: side * side,
        }
    }

    /// The least a prop must show as ([`shown_as`]) to stand in the node, of a source strewing
    /// `per_square_meter` props, each one of those `extents` across at a scale within `scale`:
    /// the grain, or as much more as leaves the node its count of the source's props where it
    /// strews all of it. None for a source whose largest prop is too small for a view to draw
    /// any of where the node is nearest shown: the node stands nothing of it, and the canopy
    /// over the ground shows it.
    pub fn least(self, per_square_meter: f64, extents: &[f64], scale: SizeRange) -> Option<f64> {
        let largest = extents.iter().copied().fold(0.0, f64::max) * f64::from(scale.max);
        self.least_keeping(per_square_meter, largest, |least| {
            strewn_shown(extents, scale, least)
        })
    }

    /// [`Thinning::least`] of a stand, whose sites grow the larger the lower the share they
    /// draw, a site drawing a share growing to the scale `grows_to` gives for it: the share of
    /// a kind's sites that show is then the share under which a site grows large enough to.
    pub fn least_ranked(
        self,
        per_square_meter: f64,
        extents: &[f64],
        grows_to: impl Fn(f64) -> f64,
    ) -> Option<f64> {
        let largest = extents.iter().copied().fold(0.0, f64::max) * grows_to(0.0);
        self.least_keeping(per_square_meter, largest, |least| {
            grown_shown(extents, least, &grows_to)
        })
    }

    /// The least a prop of a source must show as to stand in the node: the grain, or as much
    /// more as leaves the node its count of the source's props, the source strewing
    /// `per_square_meter` of them of which the share `shown` shows at a least, and none where
    /// its `largest` is too small for a view to draw where the node is nearest shown.
    fn least_keeping(
        self,
        per_square_meter: f64,
        largest: f64,
        shown: impl Fn(f64) -> f64,
    ) -> Option<f64> {
        if lod::share_drawn(largest / self.grain) <= 0.0 {
            return None;
        }
        let strewn = per_square_meter * self.ground;
        let most = f64::from(self.most);
        if strewn * shown(self.grain) <= most {
            return Some(self.grain);
        }
        let (mut low, mut high) = (self.grain, lod::coarsest_grain_drawn_at(largest, 0.0));
        for _ in 0..LEAST_STEPS {
            let middle = (low + high) / 2.0;
            if strewn * shown(middle) > most {
                low = middle;
            } else {
                high = middle;
            }
        }
        Some(high)
    }

    /// The least a prop placed by itself must show as to stand in the node: the grain.
    pub fn least_placed(self) -> f64 {
        self.grain
    }

    /// How many levels wider than the node one can be and still keep a prop showing as `shows`,
    /// where its source strews `crowd` props a square metre that show at least as large: a level
    /// up the grain is twice as coarse, and the ground a count is kept over four times as wide.
    fn levels_above(self, shows: f64, crowd: f64) -> f64 {
        let by_grain = (shows / self.grain).log2();
        let by_count = (f64::from(self.most) / (crowd * self.ground)).log2() / 2.0;
        by_grain.min(by_count)
    }
}

/// The share of a scatter's props that show at least as large as `least`, each one of those
/// `extents` across at a scale within `scale`, drawing shares alike.
fn strewn_shown(extents: &[f64], scale: SizeRange, least: f64) -> f64 {
    extents
        .iter()
        .flat_map(|extent| {
            (0..SCALE_STEPS).map(move |step| {
                let along = (f64::from(step) + 0.5) / f64::from(SCALE_STEPS);
                let scale = f64::from(scale.min) + along * f64::from(scale.max - scale.min);
                lod::share_drawn(extent * scale / least)
            })
        })
        .sum::<f64>()
        / (extents.len() as f64 * f64::from(SCALE_STEPS))
}

/// The share of a stand's props that show at least as large as `least`, each of its kinds one
/// of those `extents` across, a site drawing a share growing to the scale `grows_to` gives.
fn grown_shown(extents: &[f64], least: f64, grows_to: impl Fn(f64) -> f64) -> f64 {
    extents
        .iter()
        .map(|extent| ranked_share_shown(*extent, least, &grows_to))
        .sum::<f64>()
        / extents.len() as f64
}

/// The share under which a site of a stand shows a prop `extent` across at its model's size at
/// least as large as `least`, a site drawing a share growing to the scale `grows_to` gives for
/// it: the lower the share the larger it grows and the coarser the grain it is still drawn at,
/// so one share parts those that show from those that don't.
pub fn ranked_share_shown(extent: f64, least: f64, grows_to: impl Fn(f64) -> f64) -> f64 {
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..SHARE_STEPS {
        let middle = (low + high) / 2.0;
        if lod::share_drawn(extent * grows_to(middle) / least) > middle {
            low = middle;
        } else {
            high = middle;
        }
    }
    high
}

/// A prop standing in a node: its source, none for one a stand grows, the share it draws, which a view thins it by, and how
/// crowded it stands: how many props a square metre its source strews that show at least as
/// large as it, which a node's count keeps it by (none for a prop placed by itself).
#[derive(Clone, Debug, PartialEq)]
pub struct ShownProp {
    pub source: Option<PartKey<ModuleKey>>,
    pub placed: PropPlacement,
    pub share: f64,
    pub crowd: f64,
}

impl ShownProp {
    /// The prop's seed as the GPU holds it: its share in the upper 16 bits, which the kernel
    /// thins it by, how crowded it stands in the next 8 ([`lod::crowd_code`]), and bits drawn
    /// from where it stands in the lowest.
    pub fn seed(&self) -> u32 {
        seed_of(self.share, self.crowd, self.placed.at)
    }
}

/// The seed of a thing standing at `at` by itself, as the GPU holds a prop's.
pub fn seed_standing_at(at: Pos<Meters>) -> u32 {
    seed_of(share_at(at), 0.0, at)
}

fn seed_of(share: f64, crowd: f64, at: Pos<Meters>) -> u32 {
    let share = ((share * SEED_SHARES) as u32).min(SEED_SHARES as u32 - 1);
    share << 16 | lod::crowd_code(crowd) << 8 | seed_at(at) & 0xff
}

/// How an area's props stand as nodes hold them, their models as large as `extents` says.
pub struct Crowds<'a> {
    area: &'a Area,
    extents: &'a HashMap<PropId, ModelSize>,
    /// How wide each of a stand's kinds is, in the order the area's stands are grown.
    stood: Vec<Vec<f64>>,
    /// How wide each prop a source strews is, once a prop of it is asked about.
    strewn: RefCell<HashMap<PartKey<ModuleKey>, Vec<f64>>>,
}

impl<'a> Crowds<'a> {
    pub fn new(area: &'a Area, extents: &'a HashMap<PropId, ModelSize>) -> Crowds<'a> {
        let extent_of = |prop: PropId| extents.get(&prop).map_or(0.0, |size| size.extent.0);
        Crowds {
            area,
            extents,
            stood: (area.stands().grown().iter())
                .map(|stand| {
                    stand
                        .stand
                        .props
                        .iter()
                        .map(|kind| extent_of(kind.prop))
                        .collect()
                })
                .collect(),
            strewn: RefCell::default(),
        }
    }

    /// The prop `placed` that `source` stands or strews, which draws its share from where it stands.
    pub fn sourced(&self, source: PartKey<ModuleKey>, placed: PropPlacement) -> ShownProp {
        let share = share_at(placed.at);
        let stands = self.area.parts.part::<PropSource>(source);
        let crowd = stands.and_then(PropSource::strewn).map(|strewn| {
            let mix = &strewn.scatter;
            let mut strewn = self.strewn.borrow_mut();
            let extents = strewn.entry(source).or_insert_with(|| {
                (mix.props.iter())
                    .map(|&prop| self.extent_of(prop))
                    .collect()
            });
            let shows = shown_as(&placed, share, self.extent_of(placed.prop));
            f64::from(mix.per_square_meter) * strewn_shown(extents, mix.size, shows)
        });
        ShownProp {
            source: Some(source),
            placed,
            share,
            crowd: crowd.unwrap_or(0.0),
        }
    }

    /// How many props a square metre the stand of `grown` grows that show at least as large as it:
    /// what [`ShownProp::crowd`] rounds up.
    fn crowd_in_stand(&self, grown: &GrownProp) -> f64 {
        let stands = self.area.stands();
        let index = stands.index_of(grown.stand);
        let stand = &stands.grown()[index];
        let extent = self.extent_of(grown.placed.prop);
        let shows = shown_as(&grown.placed, grown.share, extent);
        let grows_to = |share: f64| f64::from(stand.grows_to(share));
        let shown = grown_shown(&self.stood[index], shows, grows_to);
        f64::from(stand.stand.per_square_meter) * shown
    }

    /// A prop a stand grows, which draws the share of its site.
    pub fn grown(&self, grown: GrownProp) -> ShownProp {
        let stands = self.area.stands();
        let index = stands.index_of(grown.stand);
        let stand = &stands.grown()[index];
        let shows = shown_as(
            &grown.placed,
            grown.share,
            self.extent_of(grown.placed.prop),
        );
        let grows_to = |share: f64| f64::from(stand.grows_to(share));
        let kinds = &self.stood[index];
        let shown = kinds
            .iter()
            .map(|extent| crowded_share_shown(*extent, shows, grows_to))
            .sum::<f64>()
            / kinds.len() as f64;
        ShownProp {
            source: None,
            crowd: f64::from(stand.stand.per_square_meter) * shown,
            placed: grown.placed,
            share: grown.share,
        }
    }

    fn extent_of(&self, prop: PropId) -> f64 {
        self.extents.get(&prop).map_or(0.0, |size| size.extent.0)
    }
}

/// [`ranked_share_shown`] no finer than a crowd's seed tells it, and never under it: halved in
/// on over the share's octaves, down to the share of a stand's highest rank.
fn crowded_share_shown(extent: f64, least: f64, grows_to: impl Fn(f64) -> f64) -> f64 {
    let shows =
        |octaves: f64| lod::share_drawn(extent * grows_to(octaves.exp2()) / least) > octaves.exp2();
    let (mut low, mut high) = (-CROWDED_OCTAVES, 0.0);
    if !shows(low) {
        return low.exp2();
    }
    for _ in 0..CROWDED_STEPS {
        let middle = (low + high) / 2.0;
        if shows(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    high.exp2()
}

/// How large a prop `extent` across at its model's size, standing as `placed` and drawing
/// `share`, shows: the coarsest grain a view still draws it at, so the props showing at least
/// as large as a grain are those the GPU draws where the grain is that coarse, the ones it
/// thins away left out.
pub fn shown_as(placed: &PropPlacement, share: f64, extent: f64) -> f64 {
    lod::coarsest_grain_drawn_at(extent * f64::from(placed.scale), share)
}

/// The share a prop standing at `at` by itself draws: from where it stands, so it is the same
/// in every node holding the prop.
pub fn share_at(at: Pos<Meters>) -> f64 {
    f64::from(seed_at(at) >> 16) / SEED_SHARES
}

/// Bits drawn from where a prop stands.
fn seed_at(at: Pos<Meters>) -> u32 {
    folded(at.x.to_bits()).rotate_left(16) ^ folded(at.y.to_bits())
}

/// The props standing in `node` of `area`'s `ground` as a view shows them from where the node
/// stands: of every source, those showing at least as large as `thinning` asks of it, growing
/// where `laid` lays the source's ground at the node's level. Never more than twice the node's
/// count: past it, those the widest nodes above it keep, so that whatever a node holds, the one
/// under it there does, however many sources strew the same ground.
pub fn node_props(
    area: &Area,
    (laid, off): (LaidGround<'_>, &OffFrame),
    (ground, node): (Rect<Meters>, SceneryNode),
    extents: &HashMap<PropId, ModelSize>,
    thinning: Thinning,
) -> Vec<ShownProp> {
    let extent_of = |prop: PropId| extents.get(&prop).map_or(0.0, |size| size.extent.0);
    let extents_of =
        |props: &[PropId]| -> Vec<f64> { props.iter().map(|&prop| extent_of(prop)).collect() };
    let shows_as =
        |placed: &PropPlacement, share: f64| shown_as(placed, share, extent_of(placed.prop));
    let crowds = Crowds::new(area, extents);
    let spacing = node.ground_spacing();
    let span = node.chunks(ground);
    let mut least: HashMap<PartKey<ModuleKey>, Option<f64>> = HashMap::default();
    let mut least_of = |source: PartKey<ModuleKey>| {
        *least.entry(source).or_insert_with(|| {
            let stands = area.parts.part::<PropSource>(source)?;
            let Some(strewn) = stands.strewn() else {
                return Some(thinning.least_placed());
            };
            thinning.least(
                f64::from(strewn.scatter.per_square_meter),
                &extents_of(&strewn.scatter.props),
                strewn.scatter.size,
            )
        })
    };
    let sourced: Vec<(PartKey<ModuleKey>, PropPlacement)> =
        (expand::sourced_props_within(area, &span).into_iter())
            .filter(|(source, _, placed)| {
                least_of(*source)
                    .is_some_and(|least| shows_as(placed, share_at(placed.at)) >= least)
            })
            .map(|(source, _, placed)| (source, placed.clone()))
            .collect();
    let stands = NodeStands {
        grown: area.stands().grown(),
        least: area
            .stands()
            .grown()
            .iter()
            .map(|_| OnceCell::new())
            .collect(),
        thinning,
        extents,
    };
    let shows_some = area.stands().grown().iter().any(|grown| {
        let largest = stands.largest_of(grown) * f64::from(grown.grows_to(0.0));
        lod::share_drawn(largest / thinning.grain) > 0.0
    });
    let grown = if shows_some {
        let paint = PaintBlock::over(
            laid.whole(off),
            ground,
            (node.first_chunk(), node.chunks_across()),
            node.ground_level(),
        );
        area.stands().props_shown_in(
            (&paint, (laid.heights.whole(off), laid.liquid.whole(off))),
            area.strew_clearing(),
            (ground, node.bounds(ground)),
            spacing,
            &stands,
        )
    } else {
        Vec::new()
    };
    let most = 2 * thinning.most as usize;
    if sourced.len() + grown.len() <= most {
        let sourced = sourced.into_iter();
        return sourced
            .map(|(source, placed)| crowds.sourced(source, placed))
            .chain(grown.into_iter().map(|grown| crowds.grown(grown)))
            .collect();
    }
    let ranked = |crowd: f64, prop: ShownProp| {
        let shows = shows_as(&prop.placed, prop.share);
        ((thinning.levels_above(shows, crowd), shows), prop)
    };
    let mut props: Vec<((f64, f64), ShownProp)> = sourced
        .into_iter()
        .map(|(source, placed)| {
            let prop = crowds.sourced(source, placed);
            ranked(prop.crowd, prop)
        })
        .chain(grown.into_iter().map(|grown| {
            let crowd = crowds.crowd_in_stand(&grown);
            ranked(crowd, crowds.grown(grown))
        }))
        .collect();
    props.sort_by(|((levels, shows), prop), ((others, other_shows), other)| {
        (others.total_cmp(levels))
            .then(other_shows.total_cmp(shows))
            .then_with(|| seed_at(prop.placed.at).cmp(&seed_at(other.placed.at)))
    });
    props.truncate(most);
    props.into_iter().map(|(_, prop)| prop).collect()
}

/// What a node shows of an area's stands: of each, the props showing at least as large as the
/// least the node's thinning asks of it, reckoned when the stand is first asked about, so only
/// for the stands whose terrain lies under the node.
struct NodeStands<'a> {
    grown: &'a [Arc<GrownStand>],
    least: Vec<OnceCell<Option<StandLeast>>>,
    thinning: Thinning,
    extents: &'a HashMap<PropId, ModelSize>,
}

/// The least a stand's props must show as to stand in a node, the share its sites must draw
/// under for its largest kind to, and that kind's extent at its model's size.
#[derive(Clone, Copy)]
struct StandLeast {
    least: f64,
    below: f64,
    largest: f64,
}

impl NodeStands<'_> {
    fn extent_of(&self, prop: PropId) -> f64 {
        self.extents.get(&prop).map_or(0.0, |size| size.extent.0)
    }

    /// The extent of the largest kind `grown` grows, at its model's size.
    fn largest_of(&self, grown: &GrownStand) -> f64 {
        let extents = grown
            .stand
            .props
            .iter()
            .map(|kind| self.extent_of(kind.prop));
        extents.fold(0.0, f64::max)
    }

    fn least_of(&self, stand: usize) -> Option<StandLeast> {
        *self.least[stand].get_or_init(|| {
            let grown = &self.grown[stand];
            let extents: Vec<f64> = grown
                .stand
                .props
                .iter()
                .map(|kind| self.extent_of(kind.prop))
                .collect();
            let grows_to = |share: f64| f64::from(grown.grows_to(share));
            let least = self.thinning.least_ranked(
                f64::from(grown.stand.per_square_meter),
                &extents,
                grows_to,
            )?;
            let largest = self.largest_of(grown);
            Some(StandLeast {
                least,
                below: ranked_share_shown(largest, least, grows_to),
                largest,
            })
        })
    }
}

impl StandsShown for NodeStands<'_> {
    fn below(&self, stand: usize) -> Option<f64> {
        self.least_of(stand).map(|stand| stand.below)
    }

    fn could_show(&self, stand: usize, share: f64, scale: f32) -> bool {
        self.least_of(stand).is_some_and(|stand| {
            lod::coarsest_grain_drawn_at(stand.largest * f64::from(scale), share) >= stand.least
        })
    }

    fn shows(&self, stand: usize, prop: &GrownProp) -> bool {
        let extent = self.extent_of(prop.placed.prop);
        self.least_of(stand)
            .is_some_and(|stand| shown_as(&prop.placed, prop.share, extent) >= stand.least)
    }
}

/// The levels up to which a node stands its props on the finest ground.
const FINEST_GROUND_UP_TO: u8 = 2;

/// How many scales between a source's smallest and largest its props are weighed at.
const SCALE_STEPS: u32 = 5;

/// How many times the least a source's props must show as is halved in on.
const LEAST_STEPS: u32 = 24;

/// How many times the share under which a stand's sites show is halved in on.
const SHARE_STEPS: u32 = 24;

/// The octaves of the shares a crowd is told over, and how many times they are halved in on: to
/// a twentieth of an octave, finer than a seed tells a crowd by.
const CROWDED_OCTAVES: f64 = 24.0;
const CROWDED_STEPS: u32 = 9;

/// How many shares a seed tells, as the GPU reads them off its upper 16 bits.
const SEED_SHARES: f64 = 65_536.0;

/// A node waiting to be split or stood, by how much wider it is than a view stands it.
struct Urgent {
    node: SceneryNode,
    urgency: f64,
}

impl Urgent {
    fn of(
        node: SceneryNode,
        ground: Rect<Meters>,
        seen: &Seen,
        heights: HeightReads<'_>,
        lead: Meters,
    ) -> Urgent {
        Urgent {
            node,
            urgency: urgency(node, ground, seen, heights, lead),
        }
    }
}

impl PartialEq for Urgent {
    fn eq(&self, other: &Urgent) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Urgent {}

impl PartialOrd for Urgent {
    fn partial_cmp(&self, other: &Urgent) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Urgent {
    fn cmp(&self, other: &Urgent) -> std::cmp::Ordering {
        let place = |urgent: &Urgent| (urgent.node.level, urgent.node.row, urgent.node.column);
        self.urgency
            .total_cmp(&other.urgency)
            .then_with(|| place(self).cmp(&place(other)))
    }
}

/// How many times wider `node` is than a view of `seen` stands it where its eyes come `lead`
/// nearer than they may, over 1 where it is split: without end within what the view stands
/// whole.
fn urgency(
    node: SceneryNode,
    ground: Rect<Meters>,
    seen: &Seen,
    heights: HeightReads<'_>,
    lead: Meters,
) -> f64 {
    let bounds = node.bounds(ground);
    if distance_to(bounds, seen.at()) < seen.reach.0 {
        return f64::INFINITY;
    }
    let (low, high) = super::held_heights(heights, bounds);
    let nearest = (seen.over(bounds, low, high) - lead.0).max(f64::EPSILON);
    SceneryNode::side(node.level) / (SPLIT_SHARE * nearest)
}

/// The bits of `bits` folded into half as many, each of the halves mixed into all of them.
fn folded(bits: u64) -> u32 {
    (bits ^ (bits >> 32)) as u32
}
