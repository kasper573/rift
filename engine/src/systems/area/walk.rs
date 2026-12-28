//! Where an area's bodies go: a field for each way of going (the ground and the air, each for
//! everyone and for the wild, and the liquid deep enough for each draught), a part of its own for each
//! chunk, made of the area's ground and what stands on it when a question first reaches it. An area
//! as wide as a continent costs what was asked of it lately, and what someone holds of it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering as AtomicOrdering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::grounds::{
    GoingBodies, GroundEnds, LiquidsAfoot, PlayedHeights, PlayedLiquid, PlayedLiquidMap,
    PlayedPaint, SteepestWalk, WalkedTerrains,
};
use super::grown::GrownChunk;
use super::laid_scene::AreaModules;
use super::laid_things::{BlockedGround, StoodDeck, StoodFloor, StoodUpon};
use super::scenery::expand::SceneryChunk;
use super::stand::GrownProp;
use super::standing::LiquidAfoot;
use super::stood_things::TakenGround;
use super::{Area, SafeGround};
use crate::core::aged::{AgedHold, Ages};
use crate::core::ground::{
    Deck, GroundReads, HeightReads, LaidReads, LiquidReads, StoodOn, TILE_SIDE, TileKey,
};
use crate::core::math::{Offset, Pos, Rect, Rng, Size};
use crate::core::parts::{Asking, KindOf, Laying, LazyPart, PartsAtHand, SceneSetting};
use crate::core::units::{
    CellPos, Degrees, GridDims, GridSize, GroundCell, MeterPos, MeterSize, Meters, Storey,
};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::AreaReads;
use crate::systems::liquid::Footing;
use crate::systems::movement::Bodies;
use crate::systems::movement::field::{
    BlockedOutline, CELL, WALK_FIELD_AGES, WalkBlocking, WalkChunk, WalkChunkAt, WalkChunkSource,
    WalkDeck, WalkField, WalkFieldReach, WalkPasses,
};

/// One way of going about an area, each with a field of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WalkLayer {
    /// The ground: it blocks where it is painted mostly with a terrain that blocks, where it is
    /// steeper than the area's `max_slope`, where its liquid is too deep to wade and under every
    /// prop's footprint, an object's look standing as a prop does. A safe zone keeps the wild
    /// out of it.
    Ground { wild: bool },
    /// The air, which knows only the area's edge and, for the wild, the safe zones.
    Air { wild: bool },
    /// The liquid at least as deep as the draught, whatever lies under it, less every prop's
    /// footprint.
    Liquid { draught: Draught },
    /// The floors of a storey over the ground, less its walls, the wells in its floors, the
    /// steps that rise from it and the footprint of every prop that stands on it. Nobody walks
    /// off the edge of a floor, and a safe zone keeps the wild out of it.
    Upper { storey: Storey, wild: bool },
}

/// How much liquid something draws, told apart by its very value.
#[derive(Clone, Copy, Debug)]
pub struct Draught(pub Meters);

impl PartialEq for Draught {
    fn eq(&self, other: &Draught) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Draught {}

impl PartialOrd for Draught {
    fn partial_cmp(&self, other: &Draught) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Draught {
    fn cmp(&self, other: &Draught) -> Ordering {
        self.0.0.total_cmp(&other.0.0)
    }
}

impl Hash for Draught {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.0.to_bits().hash(state);
    }
}

/// A chunk of one of an area's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WalkPlace {
    pub layer: WalkLayer,
    pub chunk: WalkChunkAt,
}

/// One of an area's fields, to ask where its bodies go.
#[derive(Clone)]
pub struct AreaWalk<'a> {
    on: WalkedOn<'a>,
    layer: WalkLayer,
}

/// What a walk asks for the chunks it crosses.
#[derive(Clone)]
enum WalkedOn<'a> {
    Area(AreaReads<'a>),
    Asked(Arc<AskedChunks<'a>>),
}

/// The chunks a part asked for over a walk, each asked for once.
struct AskedChunks<'a> {
    asking: &'a dyn AsksForChunks,
    got: Mutex<BTreeMap<WalkPlace, Arc<WalkChunk>>>,
}

impl WalkChunkSource for AreaWalk<'_> {
    fn chunk(&self, at: WalkChunkAt) -> Arc<WalkChunk> {
        match &self.on {
            WalkedOn::Area(on) => on.walked(WalkPlace {
                layer: settled(on.area(), self.layer, at),
                chunk: at,
            }),
            WalkedOn::Asked(chunks) => chunks.walked(self.layer, at),
        }
    }

    fn passes(&self, at: WalkChunkAt) -> Arc<WalkPasses> {
        match &self.on {
            WalkedOn::Area(_) => self.chunk(at).passes().clone(),
            WalkedOn::Asked(chunks) => chunks.passed(self.layer, at),
        }
    }
}

/// What a part of any kind asks to walk over the area.
trait AsksForChunks: Sync {
    /// The bodies that walk, and how long a walk the game lets one be.
    fn walkers(&self) -> (Bodies, Meters);

    /// Whether a safe zone reaches `near`.
    fn is_zoned(&self, near: Rect<Meters>) -> bool;

    fn made(&self, place: WalkPlace) -> Arc<WalkChunk>;

    fn passed(&self, place: WalkPlace) -> Arc<WalkPasses>;
}

impl<K: KindOf<AreaModules>> AsksForChunks for Asking<'_, AreaModules, K> {
    fn walkers(&self) -> (Bodies, Meters) {
        let (GoingBodies(bodies), LongestWalk(longest)) = (self.setting(), self.setting());
        (*bodies, *longest)
    }

    fn is_zoned(&self, near: Rect<Meters>) -> bool {
        !self.near::<SafeGround>(near).is_empty()
    }

    fn made(&self, place: WalkPlace) -> Arc<WalkChunk> {
        self.at(place)
    }

    fn passed(&self, place: WalkPlace) -> Arc<WalkPasses> {
        self.at(place)
    }
}

impl AskedChunks<'_> {
    fn walked(&self, layer: WalkLayer, chunk: WalkChunkAt) -> Arc<WalkChunk> {
        let asked = WalkPlace { layer, chunk };
        if let Some(known) = self.got().get(&asked) {
            return known.clone();
        }
        // Nothing is held while a chunk is made: a thread that waits on what it shares out meanwhile
        // may come by here again.
        let made = self.asking.made(self.settled(asked));
        self.got().insert(asked, made.clone());
        made
    }

    /// How walks pass through a chunk, which the part that asks then rests on alone: not on what stands in
    /// the chunk.
    fn passed(&self, layer: WalkLayer, chunk: WalkChunkAt) -> Arc<WalkPasses> {
        self.asking.passed(self.settled(WalkPlace { layer, chunk }))
    }

    fn settled(&self, WalkPlace { layer, chunk }: WalkPlace) -> WalkPlace {
        let (bodies, _) = self.asking.walkers();
        let layer = layer.settled(|| self.asking.is_zoned(near(bodies, chunk)));
        WalkPlace { layer, chunk }
    }

    fn got(&self) -> MutexGuard<'_, BTreeMap<WalkPlace, Arc<WalkChunk>>> {
        self.got.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<'a> AreaReads<'a> {
    /// Where everyone walks on the area's ground.
    pub fn walk(self) -> AreaWalk<'a> {
        self.walk_for(false, false)
    }

    /// Where an actor goes: on the ground or, flying, through the air, each kept out of the safe
    /// zones for the wild.
    pub fn walk_for(self, wild: bool, flies: bool) -> AreaWalk<'a> {
        self.over(if flies {
            WalkLayer::Air { wild }
        } else {
            WalkLayer::Ground { wild }
        })
    }

    /// Where bodies of `storey` go on foot: over the ground on its own storey, over the floors
    /// of a storey above it. The safe zones keep the wild out.
    pub fn walk_on(self, storey: Storey, wild: bool) -> AreaWalk<'a> {
        if storey.is_ground() {
            self.walk_for(wild, false)
        } else {
            self.over(WalkLayer::Upper { storey, wild })
        }
    }

    /// Where whatever draws `draught` of liquid floats.
    pub fn afloat(self, draught: Meters) -> AreaWalk<'a> {
        self.over(WalkLayer::Liquid {
            draught: Draught(draught),
        })
    }

    /// Wherever liquid stands.
    pub fn standing_liquid(self) -> AreaWalk<'a> {
        self.afloat(ANY_LIQUID)
    }

    fn over(self, layer: WalkLayer) -> AreaWalk<'a> {
        AreaWalk {
            on: WalkedOn::Area(self),
            layer,
        }
    }

    /// The chunk at `place`. At hand, one nobody has worked out yet is noted as missed, as ground
    /// is, and nobody goes there before it is.
    fn walked(self, place: WalkPlace) -> Arc<WalkChunk> {
        let area = self.area();
        if let Some(off) = self.off {
            return area.parts.at(place, off);
        }
        area.parts.at_hand(place).unwrap_or_else(|| {
            let missed = area.walks_missed.lock();
            missed.unwrap_or_else(PoisonError::into_inner).insert(place);
            if let Some(unknown) = self.walked_unknown {
                unknown.store(true, AtomicOrdering::Relaxed);
            }
            Arc::new(WalkChunk::unknown(place.chunk))
        })
    }
}

impl Area {
    /// Holds the ground of `rect` at hand for as long as what this hands back lives: where
    /// bodies walk over it, everyone and the wild, and how high it and its liquid lie, worked out
    /// where they aren't. Whoever can't wait for any of it (a tick, a frame) asks for it ahead,
    /// off the tick or the frame, and keeps the hold while it has bodies there.
    pub fn hold_ground(&self, rect: Rect<Meters>, off: &OffFrame) -> AgedHold {
        let walked = WalkChunkAt::within(rect).flat_map(|chunk| {
            [false, true].map(|wild| WalkPlace {
                layer: settled(self, WalkLayer::Ground { wild }, chunk),
                chunk,
            })
        });
        let walked: BTreeSet<WalkPlace> = walked.collect();
        let walked: Vec<WalkPlace> = walked.into_iter().collect();
        (self.parts.hold::<WalkChunk>(&walked, off))
            .and(self.heights.hold(rect))
            .and(self.liquid.hold(rect))
    }

    /// What the area keeps in memory of where its bodies walk.
    pub fn walks_held(&self) -> PartsAtHand {
        self.parts.all_at_hand::<WalkChunk>()
    }
}

impl<'a> AreaWalk<'a> {
    /// Where bodies go by `layer`, for a part: it rests on the chunks its questions cross, and on no
    /// others.
    pub(super) fn asked(
        asking: &'a Asking<'a, AreaModules, impl KindOf<AreaModules>>,
        layer: WalkLayer,
    ) -> AreaWalk<'a> {
        let chunks = AskedChunks {
            asking,
            got: Mutex::default(),
        };
        AreaWalk {
            on: WalkedOn::Asked(Arc::new(chunks)),
            layer,
        }
    }

    /// Whether a body stands at `at`, with a way on from there.
    pub fn walkable(&self, at: Pos<Meters>) -> bool {
        self.field().walkable(at)
    }

    /// Whether a walk no longer than the game lets one be leads from `from` to `to`, give or take
    /// how it winds.
    pub fn connects(&self, from: Pos<Meters>, to: Pos<Meters>) -> bool {
        self.field().connects(from, to, self.window(from, to))
    }

    /// The corners of a short walk from `from` to `to`, `to` last, or none when no walk the game
    /// lets one be leads there. Each corner is a point to walk straight to from the one before.
    pub fn route(&self, from: Pos<Meters>, to: Pos<Meters>) -> Option<Vec<Pos<Meters>>> {
        self.field().route(from, to, self.window(from, to))
    }

    /// As [`AreaWalk::connects`], of a walk that keeps within `within`, however long it is.
    pub fn connects_within(
        &self,
        from: Pos<Meters>,
        to: Pos<Meters>,
        within: Rect<Meters>,
    ) -> bool {
        self.field().connects(from, to, within)
    }

    /// As [`AreaWalk::route`], of a walk that keeps within `within`, however long it is.
    pub fn route_within(
        &self,
        from: Pos<Meters>,
        to: Pos<Meters>,
        within: Rect<Meters>,
    ) -> Option<Vec<Pos<Meters>>> {
        self.field().route(from, to, within)
    }

    /// The point a body stands at nearest `at`, within a tile of it: `at` itself where one stands
    /// there.
    pub fn nearest(&self, at: Pos<Meters>) -> Option<Pos<Meters>> {
        self.field().nearest(at, TILE_SIDE)
    }

    /// The nearest point a body stands at that `fits`, searched along rings `step` apart around
    /// `at` within a tile of it, so a body of radius `step / 2` finds a place that fits between
    /// those already taken.
    pub fn nearest_where(
        &self,
        at: Pos<Meters>,
        step: Meters,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.field().nearest_where(at, step, TILE_SIDE, fits)
    }

    /// A point within `bounds` a body stands at that `fits`, each spot as likely as any other of
    /// the same size; none where the draws keep missing.
    pub fn random_point_within(
        &self,
        rng: &mut Rng,
        bounds: Rect<Meters>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.field().random_point_within(rng, bounds, fits)
    }

    /// Whether a body stands anywhere within `bounds`.
    pub fn covers(&self, bounds: Rect<Meters>) -> bool {
        self.field().covers(bounds)
    }

    /// A point within `bounds` that a body stands on, where there is one.
    pub fn ground_within(&self, bounds: Rect<Meters>) -> Option<Pos<Meters>> {
        self.field().ground_within(bounds)
    }

    /// The ground a walk from `from` leads over without leaving `window`, or as much of it as
    /// was gone over before the walk was found to lead out.
    pub fn reach(&self, from: Pos<Meters>, window: Rect<Meters>) -> WalkReach {
        WalkReach(self.field().reach(from, window))
    }

    /// All the ground a walk from `from` leads over without straying far from it and `around`:
    /// what to ask whether a walk leads to each of many places near one another.
    pub fn reach_around(&self, from: Pos<Meters>, around: Rect<Meters>) -> WalkReach {
        let window = Rect::from_points([from, around.min(), around.max()])
            .inflate(WalkChunkAt::SIDE.0, WalkChunkAt::SIDE.0);
        WalkReach(self.field().reach_within(from, window))
    }

    /// Which lattice points of the chunk at `at` bodies stand on, as [`WalkField::clear_points`]
    /// tells them.
    pub fn clear_points(&self, at: WalkChunkAt) -> Vec<bool> {
        self.field().clear_points(at)
    }

    /// How long a walk the game lets one be, at the most.
    pub(super) fn longest(&self) -> Meters {
        match &self.on {
            WalkedOn::Area(on) => on.area().parts.setting::<LongestWalk>().0,
            WalkedOn::Asked(chunks) => chunks.asking.walkers().1,
        }
    }

    fn field(&self) -> WalkField<'_, AreaWalk<'a>> {
        WalkField::of(self)
    }

    /// The ground a walk between `from` and `to` no longer than the game lets one be keeps
    /// within: no such walk strays farther from the two than half of what it has to spare.
    fn window(&self, from: Pos<Meters>, to: Pos<Meters>) -> Rect<Meters> {
        let spare = (self.longest().0 - from.distance(to).0).max(0.0) / 2.0 + CELL.0;
        Rect::from_points([from, to]).inflate(spare, spare)
    }
}

fn settled(area: &Area, layer: WalkLayer, at: WalkChunkAt) -> WalkLayer {
    let near = near(area.bodies, at);
    layer.settled(|| !area.parts.near::<SafeGround>(near).is_empty())
}

impl WalkLayer {
    /// The layer whose chunk this layer's is, where `zoned` tells whether a safe zone reaches the
    /// chunk: the wild's is everyone's wherever none does.
    fn settled(self, zoned: impl Fn() -> bool) -> WalkLayer {
        match self {
            WalkLayer::Ground { wild: true } if !zoned() => WalkLayer::Ground { wild: false },
            WalkLayer::Air { wild: true } if !zoned() => WalkLayer::Air { wild: false },
            WalkLayer::Upper { storey, wild: true } if !zoned() => WalkLayer::Upper {
                storey,
                wild: false,
            },
            layer => layer,
        }
    }
}

/// How long a walk the game lets one be, at the most.
#[derive(PartialEq)]
pub(super) struct LongestWalk(pub Meters);

impl SceneSetting<AreaModules> for LongestWalk {
    fn of(laying: &Laying<AreaModules, Self>) -> LongestWalk {
        // A game whose settings didn't load is only told what is wrong with it.
        let settings = laying.content().try_built::<GameSettings>();
        LongestWalk(settings.map_or(TILE_SIDE, |settings| settings.walk_distance_cap))
    }
}

/// The ground a walk leads over from where it set out, as [`AreaWalk::reach`] finds it, to ask of
/// the field it was found on.
pub struct WalkReach(WalkFieldReach);

impl WalkReach {
    /// Whether the walk leads out of the window it was held to.
    pub fn leaves(&self) -> bool {
        self.0.leaves()
    }

    /// Whether the walk was found to lead to `at`.
    pub fn holds(&self, walk: &AreaWalk, at: Pos<Meters>) -> bool {
        self.0.holds(&walk.field(), at)
    }

    /// Whether the walk was found to lead to anything within `bounds`.
    pub fn touches(&self, walk: &AreaWalk, bounds: Rect<Meters>) -> bool {
        self.0.touches(&walk.field(), bounds)
    }

    /// Which lattice points of the chunk at `at` the walk was found to lead to, as
    /// [`AreaWalk::clear_points`] lays them out.
    pub fn points(&self, walk: &AreaWalk, at: WalkChunkAt) -> Vec<bool> {
        self.0.points(&walk.field(), at)
    }
}

/// The least liquid there is: any at all.
pub(super) const ANY_LIQUID: Meters = Meters(0.0);

/// The ground whatever blocks a point of the chunk at `at` lies within: the chunk, and as far
/// round it as a body reaches and a point of the chunk is from the lattice point that joins it.
fn near(bodies: Bodies, at: WalkChunkAt) -> Rect<Meters> {
    let reach = bodies.radius.0 + CELL.0;
    at.rect().inflate(reach, reach)
}

/// The ground bodies go over, and all that tells where on it they walk but for what stands there.
#[derive(Clone, Copy)]
struct WalkedGround<'a> {
    laid: LaidReads<'a>,
    liquid_map: GroundReads<'a, u8>,
    heights: HeightReads<'a>,
    liquid: LiquidReads<'a>,
    stood: &'a StoodOn,
    bounds: Rect<Meters>,
    steepest: Degrees,
    named: Named<'a>,
}

/// Who tells what the terrains and the liquids are that the ground names by their numbers.
#[derive(Clone, Copy)]
enum Named<'a> {
    Area(&'a Area),
    /// A chunk, which rests on those it asks for alone.
    Chunk(&'a Asking<'a, AreaModules, WalkChunk>),
}

impl Named<'_> {
    fn walks(self, terrain: u8) -> bool {
        let nth = usize::from(terrain);
        let known = match self {
            Named::Area(area) => area.parts.setting::<WalkedTerrains>().0.get(nth),
            Named::Chunk(asking) => asking.listed::<WalkedTerrains>(nth),
        };
        known.copied().unwrap_or_else(|| {
            // Past the area's terrains lies its last.
            let WalkedTerrains(all) = match self {
                Named::Area(area) => area.parts.setting(),
                Named::Chunk(asking) => asking.setting(),
            };
            all.last().copied().unwrap_or(true)
        })
    }

    fn afoot(self, liquid: u8) -> Option<LiquidAfoot> {
        let nth = usize::from(liquid);
        let known = match self {
            Named::Area(area) => area.parts.setting::<LiquidsAfoot>().0.get(nth),
            Named::Chunk(asking) => asking.listed::<LiquidsAfoot>(nth),
        };
        known.copied()
    }
}

/// What `tells` of each number, asked for once.
fn once_each<T: Copy>(tells: impl Fn(u8) -> T) -> impl FnMut(u8) -> T {
    let mut told = [None; 256];
    move |number| *told[usize::from(number)].get_or_insert_with(|| tells(number))
}

impl<'a> WalkedGround<'a> {
    fn of(on: AreaReads<'a>) -> WalkedGround<'a> {
        let area = on.area();
        WalkedGround {
            laid: on.laid(),
            liquid_map: on.heights.beside(&area.liquid_map),
            heights: on.heights,
            liquid: on.liquid,
            stood: area.stood_on(),
            bounds: area.size.bounds(),
            steepest: area.parts.setting::<SteepestWalk>().0,
            named: Named::Area(area),
        }
    }

    /// The ground a part is made on, to be read within `within` alone.
    fn asked(
        asking: &'a Asking<'a, AreaModules, WalkChunk>,
        within: Rect<Meters>,
    ) -> WalkedGround<'a> {
        let heights = asking.field::<PlayedHeights>(within);
        let liquid = asking.field::<PlayedLiquid>(within);
        let liquid_map = asking.field::<PlayedLiquidMap>(within);
        WalkedGround {
            laid: asking
                .field::<PlayedPaint>(within)
                .laid()
                .whole(asking.off()),
            liquid_map: liquid_map.whole(asking.off()),
            heights: heights.whole(asking.off()),
            liquid: liquid.whole(asking.off()),
            stood: asking.field::<StoodUpon>(within).on(),
            bounds: asking.field::<GroundEnds>(within).bounds(),
            steepest: asking.setting::<SteepestWalk>().0,
            named: Named::Chunk(asking),
        }
    }

    /// The highest a body steps up or down between two places it stands.
    fn step(self) -> f64 {
        TileKey::spacing(0).0 * f64::from(self.steepest.0).to_radians().tan()
    }
}

impl LazyPart<AreaModules> for WalkChunk {
    type At = WalkPlace;

    const AGES: &'static Ages = &WALK_FIELD_AGES;

    fn middle(at: WalkPlace) -> Pos<Meters> {
        at.chunk.rect().center()
    }

    fn of(place: WalkPlace, asking: &Asking<AreaModules, Self>) -> WalkChunk {
        let GoingBodies(bodies) = *asking.setting();
        WalkChunk::build(place.chunk, blocking(asking, bodies, place), bodies.radius)
    }
}

impl LazyPart<AreaModules> for WalkPasses {
    type At = WalkPlace;

    fn middle(at: WalkPlace) -> Pos<Meters> {
        at.chunk.rect().center()
    }

    fn of(place: WalkPlace, asking: &Asking<AreaModules, Self>) -> WalkPasses {
        let chunk = asking.at::<WalkChunk>(place);
        WalkPasses::clone(chunk.passes())
    }
}

/// What keeps `bodies` off the chunk at `place`.
fn blocking(
    asking: &Asking<AreaModules, WalkChunk>,
    bodies: Bodies,
    place: WalkPlace,
) -> WalkBlocking {
    let WalkPlace { layer, chunk } = place;
    let near = near(bodies, chunk);
    let bounds = asking.field::<GroundEnds>(near).bounds();
    let ground = || {
        let read = near.inflate(READ_BESIDE, READ_BESIDE);
        WalkedGround::asked(asking, read)
    };
    let mut blocking = WalkBlocking {
        bounds: (!bounds.contains_rect(&near)).then(|| {
            (bounds.intersection(&near)).unwrap_or_else(|| Rect::new(near.min(), Size::zero()))
        }),
        ..WalkBlocking::default()
    };
    match layer {
        WalkLayer::Air { .. } => {}
        WalkLayer::Ground { .. } => {
            let ground = ground();
            blocking.patches = unwalked(ground, near);
            blocking.outlines = taken_within(asking, near, Storey::GROUND);
            let decks = asking.near::<StoodDeck>(near).into_iter();
            blocking.decks = decks
                .map(|(_, StoodDeck { deck, .. })| {
                    WalkDeck::new(deck.outline.clone(), rails(ground, deck, near))
                })
                .collect();
        }
        WalkLayer::Liquid { draught } => {
            blocking.patches = shallow(ground(), near, draught.0);
            blocking.outlines = taken_within(asking, near, Storey::GROUND);
        }
        WalkLayer::Upper { storey, .. } => {
            blocking.outlines = taken_within(asking, near, storey);
            let laid = asking.near::<StoodFloor>(near).into_iter();
            let laid: Vec<&StoodFloor> = (laid.map(|(_, stood)| stood))
                .filter(|stood| stood.floor.storey == storey)
                .collect();
            let outlines = laid.iter().map(|stood| stood.floor.outline.clone());
            blocking.floors = Some(outlines.map(BlockedOutline::new).collect());
            blocking.rails = laid.iter().flat_map(|stood| stood.rails.clone()).collect();
        }
    }
    if let WalkLayer::Ground { wild: true }
    | WalkLayer::Air { wild: true }
    | WalkLayer::Upper { wild: true, .. } = layer
    {
        let safe = asking.near::<SafeGround>(near).into_iter();
        let safe = safe.map(|(_, ground)| ground.outline.clone());
        blocking.outlines.extend(safe.map(BlockedOutline::new));
    }
    blocking
}

/// How far past what blocks it a chunk reads the ground: the samples its cells slope across, and what
/// lies beside the edge of a deck.
const READ_BESIDE: f64 = 3.0;

/// The stretches of the edge of `deck` within `near` that no body crosses: wherever what lies beside the deck lies
/// more than a step higher or lower than it, or is ground nobody walks.
fn rails(ground: WalkedGround, deck: &Deck, near: Rect<Meters>) -> Vec<[Pos<Meters>; 2]> {
    let spacing = TileKey::spacing(0).0;
    let step = ground.step();
    let count = deck.outline.len();
    let turns: f64 = (0..count)
        .map(|at| {
            deck.outline[at]
                .to_vector()
                .cross(deck.outline[(at + 1) % count].to_vector())
        })
        .sum();
    let crossed = |on: Pos<Meters>, beside: Pos<Meters>| {
        let height = deck.height_at(on).0;
        match ground.stood.deck_at(beside) {
            Some(other) if other == deck => true,
            Some(other) => (other.height_at(beside).0 - height).abs() <= step,
            None => {
                let stood = ground
                    .stood
                    .under_decks(ground.heights, ground.liquid, beside)
                    .0;
                ground.bounds.contains(beside)
                    && (stood - height).abs() <= step
                    && !unwalked_at(ground, beside)
            }
        }
    };
    let mut rails: Vec<[Pos<Meters>; 2]> = Vec::new();
    for at in 0..count {
        let (from, to) = (deck.outline[at], deck.outline[(at + 1) % count]);
        let run = from.distance_to(to);
        if run <= 0.0 {
            continue;
        }
        let way = (to - from) / run;
        // Round to the left the outside of an edge lies to its right.
        let out = Offset::new(way.y, -way.x) * turns.signum();
        let steps = (run / CELL.0).ceil().max(1.0) as usize;
        let mut open: Option<Pos<Meters>> = None;
        for step in 0..steps {
            let (start, end) = (
                from + way * (run * step as f64 / steps as f64),
                from + way * (run * (step + 1) as f64 / steps as f64),
            );
            let middle = start.lerp(end, 0.5);
            let is_near = near.intersects(&Rect::from_points([start, end]));
            if !is_near || crossed(middle, middle + out * spacing) {
                rails.extend(open.take().map(|began| [began, start]));
            } else {
                open.get_or_insert(start);
            }
        }
        rails.extend(open.map(|began| [began, to]));
    }
    rails
}

/// The outlines within `reach` no body of `storey` stands within: what the props standing on it
/// take up, those placed and scattered, its walls, the wells in its floors and the steps that rise
/// from it, and on the ground's storey also what the terrains' stands grow there.
fn taken_within(
    asking: &Asking<AreaModules, WalkChunk>,
    reach: Rect<Meters>,
    storey: Storey,
) -> Vec<BlockedOutline> {
    let taken = asking.near::<TakenGround>(reach).into_iter();
    let placed = taken
        .map(|(_, taken)| &taken.0)
        .filter(|taken| taken.storey == storey)
        .map(|taken| taken.outline.clone());
    let blocked = asking.near::<BlockedGround>(reach).into_iter();
    let blocked = blocked
        .filter(|(_, blocked)| blocked.storey == storey)
        .map(|(_, blocked)| blocked.outline.clone());
    let standing = placed.chain(blocked);
    if !storey.is_ground() {
        return standing.map(BlockedOutline::new).collect();
    }
    let bounds = asking.field::<GroundEnds>(reach).bounds();
    let grown = SceneryChunk::within(bounds, reach)
        .iter()
        .flat_map(|chunk| {
            let grown = asking.at::<GrownChunk>(chunk);
            let outlines = grown.props.iter();
            outlines
                .flat_map(|GrownProp { placed, .. }| {
                    let footprint = &placed.prop.get(asking.content()).footprint;
                    footprint.outlines(placed.at, placed.yaw, placed.scale)
                })
                .collect::<Vec<_>>()
        });
    standing.chain(grown).map(BlockedOutline::new).collect()
}

/// The metre cells of the area over `bounds` reaching into `rect`: the first, and how many across
/// and down.
fn cells_within(bounds: Rect<Meters>, rect: Rect<Meters>) -> Option<(CellPos, GridSize)> {
    let grid = bounds.size.grid();
    let span = |low: f64, high: f64, cells: u32| {
        let first = (low + 0.5).floor().max(0.0) as i64;
        let last = ((high + 0.5).floor() as i64).min(i64::from(cells) - 1);
        (first <= last).then_some((first as i32, (last - first + 1) as u32))
    };
    let (x, width) = span(rect.min_x(), rect.max_x(), grid.width)?;
    let (y, height) = span(rect.min_y(), rect.max_y(), grid.height)?;
    Some((CellPos::new(x, y), GridSize::new(width, height)))
}

/// The patches of ground within `rect` nobody walks: terrain that doesn't walk, ground steeper
/// than the area allows, and ground under liquid too deep to wade or that nobody enters on foot.
/// A liquid walked on as ground is carries anyone, whatever lies under it, and so does a deck.
fn unwalked(on: WalkedGround, rect: Rect<Meters>) -> Vec<Rect<Meters>> {
    let Some((origin, dims)) = cells_within(on.bounds, rect) else {
        return Vec::new();
    };
    // Ground nothing read yet is read from a file each of its liquid, paint and heights: on a
    // core each, a chunk asked about for the first time waits for the slowest of them alone.
    let (liquids, (terrains, slopes)) = rayon::join(
        || liquids_in(on, origin, dims),
        || {
            rayon::join(
                || on.laid.dominant_in(origin, dims),
                || on.heights.steepest_in(origin, dims),
            )
        },
    );
    let cells = barred(on, liquids, terrains, slopes);
    patches(origin, dims, &under_no_deck(on, origin, dims, cells))
}

/// Whether nobody walks the ground at `at`, as [`unwalked`] tells it.
fn unwalked_at(on: WalkedGround, at: Pos<Meters>) -> bool {
    let Some((origin, dims)) = cells_within(on.bounds, Rect::new(at, Size::zero())) else {
        return false;
    };
    let cells = barred(
        on,
        liquids_in(on, origin, dims),
        on.laid.dominant_in(origin, dims),
        on.heights.steepest_in(origin, dims),
    );
    under_no_deck(on, origin, dims, cells).contains(&true)
}

/// How steep the ground of each metre cell reaching into `rect` is where it is too steep for
/// anyone to climb, as [`unwalked`] tells it: ground a deck or a liquid walked on carries bodies
/// over is not told.
pub(super) fn too_steep(on: AreaReads<'_>, rect: Rect<Meters>) -> Vec<(CellPos, Degrees)> {
    let on = WalkedGround::of(on);
    let steepest = on.steepest;
    let Some((origin, dims)) = cells_within(on.bounds, rect) else {
        return Vec::new();
    };
    let slopes = on.heights.steepest_in(origin, dims);
    if slopes.iter().all(|slope| *slope <= steepest) {
        return Vec::new();
    }
    let liquids = liquids_in(on, origin, dims);
    let steep = slopes.iter().enumerate().map(|(index, slope)| {
        *slope > steepest && !matches!(footing_at(&liquids, index), Some((Footing::Solid, _)))
    });
    let steep = under_no_deck(on, origin, dims, steep.collect());
    (dims.cells().zip(slopes).zip(steep))
        .filter(|(_, steep)| *steep)
        .map(|((cell, slope), _)| (origin + cell.to_vector(), slope))
        .collect()
}

/// How bodies go in the liquid over each cell of some, and how deep it stands there: none where the
/// cell lies dry, and nothing at all where all of them do.
type LiquidsIn = Vec<Option<(Footing, Meters)>>;

fn liquids_in(on: WalkedGround, origin: CellPos, dims: GridSize) -> LiquidsIn {
    if on.liquid.grid().is_dry() {
        return Vec::new();
    }
    let depths = on.liquid.depths_in(on.heights, origin, dims).into_iter();
    let lying = on.liquid_map.dominant_in(origin, dims);
    let mut afoot = once_each(|lying| on.named.afoot(lying));
    let mut footing = |lying| afoot(lying).map_or(Footing::Barred, |liquid| liquid.footing);
    (depths.zip(lying))
        .map(|(depth, lying)| (depth.0 > 0.0).then(|| (footing(lying), depth)))
        .collect()
}

fn footing_at(liquids: &LiquidsIn, index: usize) -> Option<(Footing, Meters)> {
    liquids.get(index).copied().flatten()
}

fn barred(
    on: WalkedGround,
    liquids: LiquidsIn,
    terrains: Vec<u8>,
    slopes: Vec<Degrees>,
) -> Vec<bool> {
    let mut walks = once_each(|terrain| on.named.walks(terrain));
    terrains
        .into_iter()
        .zip(slopes)
        .enumerate()
        .map(
            |(index, (terrain, slope))| match footing_at(&liquids, index) {
                Some((Footing::Solid, _)) => false,
                Some((footing, depth)) if footing.bars(depth) => true,
                _ => !walks(terrain) || slope > on.steepest,
            },
        )
        .collect()
}

/// `blocked`, the cells of the `size` from `origin` nobody walks, less those a deck lies over
/// the middle of: what lies under a deck keeps nobody off it.
fn under_no_deck(
    on: WalkedGround,
    origin: CellPos,
    size: GridSize,
    mut blocked: Vec<bool>,
) -> Vec<bool> {
    let over = Rect::from_points([
        origin.bounds().min(),
        (origin + CellPos::new(size.width as i32 - 1, size.height as i32 - 1).to_vector())
            .bounds()
            .max(),
    ]);
    if on.stood.decks_within(over).next().is_none() {
        return blocked;
    }
    let width = size.width as usize;
    for (index, blocked) in blocked
        .iter_mut()
        .enumerate()
        .filter(|(_, blocked)| **blocked)
    {
        let cell =
            origin + CellPos::new((index % width) as i32, (index / width) as i32).to_vector();
        let middle = cell.bounds().center();
        *blocked = on.stood.deck_at(middle).is_none() && !meets_a_deck(on, middle);
    }
    blocked
}

/// Whether `at` lies on the edge of a deck where the deck meets the ground, within a step of
/// it: the ground a body crosses onto the deck by, whatever lies under the deck beside it.
fn meets_a_deck(on: WalkedGround, at: Pos<Meters>) -> bool {
    let step = on.step();
    let ground = on.heights.height_at(at).0;
    on.stood
        .decks_within(Rect::new(at, Size::zero()).inflate(ON_AN_EDGE, ON_AN_EDGE))
        .any(|deck| {
            let count = deck.outline.len();
            let on_edge = (0..count).any(|side| {
                let (from, to) = (deck.outline[side], deck.outline[(side + 1) % count]);
                let run = to - from;
                let along =
                    ((at - from).dot(run) / run.square_length().max(f64::EPSILON)).clamp(0.0, 1.0);
                (from + run * along).distance_to(at) <= ON_AN_EDGE
            });
            on_edge && (deck.height_at(at).0 - ground).abs() <= step
        })
}

/// How near a deck's outline, in metres, a point lies on its edge.
const ON_AN_EDGE: f64 = 1e-6;

/// The patches of ground within `rect` whose liquid stands shallower than `draught`, or not at
/// all, or floats nothing.
fn shallow(on: WalkedGround, rect: Rect<Meters>, draught: Meters) -> Vec<Rect<Meters>> {
    let Some((origin, dims)) = cells_within(on.bounds, rect) else {
        return Vec::new();
    };
    let lying = on.liquid_map.dominant_in(origin, dims);
    let mut floats = once_each(|lying| on.named.afoot(lying).is_some_and(|liquid| liquid.floats));
    let depths = on.liquid.depths_in(on.heights, origin, dims);
    let cells: Vec<bool> = (depths.into_iter().zip(lying))
        .map(|(depth, lying)| depth <= Meters(0.0) || depth < draught || !floats(lying))
        .collect();
    patches(origin, dims, &cells)
}

/// The blocked cells of the `size` cells from `origin` as rectangles: each row's runs, and runs
/// alike on consecutive rows joined.
fn patches(origin: CellPos, size: GridSize, blocked: &[bool]) -> Vec<Rect<Meters>> {
    let (width, height) = (size.width as usize, size.height as usize);
    let mut patches: Vec<Rect<Meters>> = Vec::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            if !blocked[y * width + x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && blocked[y * width + x] {
                x += 1;
            }
            let run = (origin + CellPos::new(start as i32, y as i32).to_vector())
                .bounds()
                .union(&(origin + CellPos::new(x as i32 - 1, y as i32).to_vector()).bounds());
            match patches.iter_mut().find(|patch| {
                patch.min_x() == run.min_x()
                    && patch.max_x() == run.max_x()
                    && patch.max_y() == run.min_y()
            }) {
                Some(above) => *above = above.union(&run),
                None => patches.push(run),
            }
        }
    }
    patches
}
