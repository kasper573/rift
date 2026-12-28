//! The ground an area is played on, worked out of what its files hold and what its scene lays on it:
//! first what floors level, then what stands on that levels and grades, and the terrains they all lay.
//! Each module brings what it lays as parts, so an edit costs what it lays otherwise and the ground
//! that is on.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use super::LaidModule;
use super::grounds::{AskedSpots, Lying};
use super::group::Flattened;
use super::laid;
use super::laid_scene::ModuleKey;
use super::shaped::{Ground, read_side_by_side};
use super::standing::from_foot;
use super::stood_things::spot;
use super::terrain::TerrainId;
use crate::core::content::{Content, FileHashes};
use crate::core::ground::{
    AirWarmth, FreezingLiquids, GroundHeight, Groundwork, GroundworkChange, Groundworks,
    Heightfield, LaidPaint, LaysGroundwork, LiquidLevel, PaintPiece, PaintPieces, PaintedOver,
    RainShare, frozen_over,
};
use crate::core::math::{Pos, Rect};
use crate::core::parts::{
    Asking, HeldParts, KindOf, KindWork, Laying, NodeEdits, PartAt, PartKey, PartScene, PartSet,
    PartTally, PlacesAsked, ReadByPlace, SceneField, ScenePart,
};
use crate::core::units::Meters;
use crate::core::work::OffFrame;
use crate::{part_kinds, read_by_place};

/// The modules of an area, as what they lay on its ground is made of them.
pub(super) struct GroundScene;

impl PartScene for GroundScene {
    type Key = ModuleKey;
    type Node = Flattened;
    type Given = BareGround;
}

/// A ground before anything is laid on it.
pub(super) struct BareGround {
    ground: Ground,
    /// Which of its liquids the air over it freezes.
    freezing: Option<FreezingLiquids>,
    /// The files its grids read.
    hashes: Arc<FileHashes>,
}

impl BareGround {
    pub(super) fn of(
        content: &Content,
        ground: Ground,
        freezing: Option<FreezingLiquids>,
    ) -> BareGround {
        BareGround {
            ground,
            freezing,
            hashes: content.shared_built(),
        }
    }
}

/// What of a scene shapes its ground, as it stands.
#[derive(Clone)]
pub(super) struct GroundStands(PartSet<GroundScene>);

impl GroundStands {
    /// What `edits` leave of what stood `before` on `bare`.
    pub(super) fn after(
        before: Option<&GroundStands>,
        (content, bare): (&Content, BareGround),
        edits: NodeEdits<GroundScene>,
        off: &OffFrame,
    ) -> GroundStands {
        // A module reads the ground it lies on, and ground is worked out by whoever first reads it:
        // what is said under those that came is worked out side by side first, so no tile waits for
        // another.
        let came = edits.stand.iter().map(|(_, _, laid)| &laid.module);
        let lies = laid::places(came);
        read_side_by_side(&[
            &|| bare.ground.heights.read_said_at(lies.iter().copied()),
            &|| bare.ground.liquid.read_said_at(lies.iter().copied()),
        ]);
        let before = before.map(|before| &before.0);
        let handed = (content, Arc::new(bare));
        GroundStands(PartSet::standing(&KINDS, before, edits, handed, off))
    }

    /// The ground as it is played, with all that is laid on it worked in.
    pub(super) fn played(&self) -> Ground {
        let bare = &self.0.given().ground;
        let painted = &self.0.field::<PaintedGround>().painted;
        Ground {
            terrains: painted.terrains.clone(),
            heights: self.0.field::<WorkedGround>().shaped.heights.grid(),
            paint: painted.paint.grid(),
            liquid: self.0.field::<BareLiquid>().lies.grid(),
            liquid_map: self.0.field::<LiquidLies>().lies.grid(),
            rain: self.0.field::<BareRain>().lies.grid(),
            warmth: self.0.field::<BareWarmth>().lies.grid(),
            ..bare.clone()
        }
    }

    /// The heights as the files hold them.
    pub(super) fn files(&self) -> &Lying<GroundHeight> {
        &self.0.field::<BareHeights>().lies
    }

    /// The heights with the floors laid on the ground worked in, which a building stands on.
    pub(super) fn floored(&self) -> &Lying<GroundHeight> {
        &self.0.field::<FlooredGround>().shaped.heights
    }

    /// Takes in what `worked`, the same area's ground at another's hand, has worked out since this one
    /// stood `before`: nothing of a ground that stands as it did, which has all its own.
    pub(super) fn take_in(&self, before: Option<&GroundStands>, worked: &GroundStands) {
        let since = |of: &GroundStands| of.0.field::<WorkedGround>().shaped.heights.grid();
        let has_all = |now: &Heightfield| before.is_some_and(|was| now.shares_sources(&since(was)));
        if !has_all(&since(self)) {
            self.floored().take_in(worked.floored());
            let heights = |of: &GroundStands| of.0.field::<WorkedGround>().shaped.heights.clone();
            heights(self).take_in(&heights(worked));
        }
        let paint = |of: &GroundStands| of.0.field::<PaintedGround>().painted.paint.clone();
        let now = paint(self);
        if before.is_none_or(|was| !now.grid().shares_sources(&paint(was).grid())) {
            now.take_in(&paint(worked));
        }
    }

    pub(super) fn work(&self) -> impl Iterator<Item = (&'static str, KindWork)> {
        self.0.work().iter().map(|(kind, work)| (*kind, *work))
    }

    pub(super) fn stale(&self, off: &OffFrame) -> Vec<&'static str> {
        self.0.stale(off)
    }
}

part_kinds! {
    static KINDS: GroundScene {
        field BareHeights,
        field BareLiquid,
        field BareWarmth,
        field BareRain,
        field LiquidLies,
        part FloorLevel,
        field FlooredGround,
        part WorkedIn,
        field WorkedGround,
        part TerrainLaid,
        field PaintedGround,
    }
}

macro_rules! bare_field {
    ($name:ident: $value:ty = $grid:ident) => {
        read_by_place! {
            struct $name {
                lies: Lying<$value>,
            }
        }

        impl SceneField<GroundScene> for $name {
            fn after(before: Option<&$name>, laying: &Laying<GroundScene, Self>) -> $name {
                let grid = &laying.given().ground.$grid;
                let lies = Lying::reading(grid, &laying.given().hashes);
                $name {
                    lies: lies.going_on(before.map(|before| &before.lies)),
                }
            }
        }
    };
}

bare_field!(BareHeights: GroundHeight = heights);
bare_field!(BareLiquid: LiquidLevel = liquid);
bare_field!(BareWarmth: AirWarmth = warmth);
bare_field!(BareRain: RainShare = rain);

read_by_place! {
    /// Which liquid lies where, each as what it freezes into where the air over it is cold enough.
    struct LiquidLies {
        files: Lying<u8>,
        lies: Lying<u8>,
    }
}

impl SceneField<GroundScene> for LiquidLies {
    fn after(before: Option<&LiquidLies>, laying: &Laying<GroundScene, Self>) -> LiquidLies {
        let BareGround {
            ground,
            freezing,
            hashes,
        } = laying.given();
        let surface = &laying.field::<BareLiquid>().lies;
        let warmth = &laying.field::<BareWarmth>().lies;
        let files = Lying::reading(&ground.liquid_map, hashes);
        let files = files.going_on(before.map(|before| &before.files));
        let lies = match freezing {
            Some(freezing) => {
                let frozen = frozen_over(&files, surface, warmth, freezing.clone());
                let frozen = Lying::reading(&frozen, hashes);
                frozen.going_on(before.map(|before| &before.lies))
            }
            None => files.clone(),
        };
        LiquidLies { files, lies }
    }
}

/// `node` at the heights its file gives, counted from the ground under its copy's foot.
fn at_height<K: KindOf<GroundScene>>(
    node: &Arc<Flattened>,
    asking: &Asking<GroundScene, K>,
) -> Arc<Flattened> {
    let Some(foot) = node.foot else {
        return node.clone();
    };
    let mut stands = Flattened::clone(node);
    let files = &asking.field::<BareHeights>(spot(foot)).lies;
    from_foot(files.whole(asking.off()), &mut stands);
    Arc::new(stands)
}

/// How deep liquid stands over the ground as the files hold it, asked for where it is read.
struct AskedDepth<'q, 'a, K> {
    spots: AskedSpots<'q, 'a, GroundScene, K>,
    heights: OnceLock<&'q BareHeights>,
    liquid: OnceLock<&'q BareLiquid>,
    off: &'q OffFrame,
}

impl<'q, 'a, K: KindOf<GroundScene>> AskedDepth<'q, 'a, K> {
    fn of(asking: &'q Asking<'a, GroundScene, K>) -> AskedDepth<'q, 'a, K> {
        AskedDepth {
            spots: AskedSpots::of(asking),
            heights: OnceLock::new(),
            liquid: OnceLock::new(),
            off: asking.off(),
        }
    }

    fn at(&self, at: Pos<Meters>) -> f64 {
        let heights = &self.spots.at(&self.heights, at).lies;
        let liquid = &self.spots.at(&self.liquid, at).lies;
        liquid
            .whole(self.off)
            .depth_at(heights.whole(self.off), at)
            .0
    }
}

/// A stretch of ground a floor levels.
#[derive(PartialEq)]
struct FloorLevel(Groundwork);

impl ScenePart<GroundScene> for FloorLevel {
    fn of(node: &Arc<Flattened>, asking: &Asking<GroundScene, Self>) -> Vec<FloorLevel> {
        if !matches!(node.module, LaidModule::Floor(_)) {
            return Vec::new();
        }
        let laid = at_height(node, asking);
        let LaidModule::Floor(floor) = &laid.module else {
            return Vec::new();
        };
        let levels = floor.levels(asking.content()).into_iter();
        levels.map(FloorLevel).collect()
    }
}

/// A stretch of ground a module levels or grades, a building over what the floors under it level.
#[derive(PartialEq)]
struct WorkedIn(Groundwork);

impl ScenePart<GroundScene> for WorkedIn {
    fn of(node: &Arc<Flattened>, asking: &Asking<GroundScene, Self>) -> Vec<WorkedIn> {
        let laid = at_height(node, asking);
        let depth = AskedDepth::of(asking);
        let works = match &laid.module {
            LaidModule::Building(building) => {
                let floored = &asking
                    .field::<FlooredGround>(building.bounds())
                    .shaped
                    .heights;
                building.groundwork(asking.content(), floored.whole(asking.off()))
            }
            LaidModule::Floor(_) => {
                let levels = asking.own::<FloorLevel>().iter();
                levels.map(|level| level.0.clone()).collect()
            }
            LaidModule::Way(way) => way.groundwork(asking.content(), &way.dry(|at| depth.at(at))),
            _ => Vec::new(),
        };
        works.into_iter().map(WorkedIn).collect()
    }
}

trait WorksGround: ScenePart<GroundScene> {
    fn work(&self) -> &Groundwork;
}

impl WorksGround for FloorLevel {
    fn work(&self) -> &Groundwork {
        &self.0
    }
}

impl WorksGround for WorkedIn {
    fn work(&self) -> &Groundwork {
        &self.0
    }
}

/// The heights of the ground with the works of a kind worked in.
struct Shaped<P: WorksGround> {
    works: HeldParts<GroundScene, P>,
    worked: Arc<Groundworks<PartAt<ModuleKey>>>,
    heights: Lying<GroundHeight>,
}

impl<P: WorksGround> Shaped<P> {
    fn after<K: KindOf<GroundScene>>(
        before: Option<&Shaped<P>>,
        laying: &Laying<GroundScene, K>,
    ) -> Shaped<P> {
        let files = &laying.field::<BareHeights>().lies;
        let works = laying.held::<P>();
        let since = works.since(before.map(|before| &before.works));
        fn works_of<P: WorksGround>(
            of: Vec<(PartAt<ModuleKey>, &P)>,
        ) -> Vec<(PartAt<ModuleKey>, &Groundwork)> {
            let of = of.into_iter();
            of.map(|(at, piece)| (at, piece.work())).collect()
        }
        let change = GroundworkChange {
            went: works_of(since.went),
            came: works_of(since.came),
        };
        let worked = Arc::new(match before {
            Some(before) => before.worked.after(files, change),
            None => Groundworks::laid(files, change),
        });
        let heights = match before {
            Some(before) => worked.heights_after((&before.worked, &before.heights)),
            None => worked.heights(),
        };
        let lies = Lying::reading(&heights, &laying.given().hashes);
        let heights = lies.going_on(before.map(|before| &before.heights));
        Shaped {
            works,
            worked,
            heights,
        }
    }
}

/// What is worked in is read by the heights alone.
impl<P: WorksGround> ReadByPlace for Shaped<P> {
    fn apart(&self, was: &Shaped<P>) -> Vec<Rect<Meters>> {
        self.heights.apart(&was.heights)
    }

    fn held_to(&self, asked: &PlacesAsked) -> Shaped<P> {
        Shaped {
            works: self.works.clone(),
            worked: self.worked.clone(),
            heights: self.heights.held_to(asked),
        }
    }
}

read_by_place! {
    struct FlooredGround {
        shaped: Shaped<FloorLevel>,
    }
}

impl SceneField<GroundScene> for FlooredGround {
    fn after(before: Option<&FlooredGround>, laying: &Laying<GroundScene, Self>) -> FlooredGround {
        FlooredGround {
            shaped: Shaped::after(before.map(|before| &before.shaped), laying),
        }
    }
}

read_by_place! {
    struct WorkedGround {
        shaped: Shaped<WorkedIn>,
    }
}

impl SceneField<GroundScene> for WorkedGround {
    fn after(before: Option<&WorkedGround>, laying: &Laying<GroundScene, Self>) -> WorkedGround {
        WorkedGround {
            shaped: Shaped::after(before.map(|before| &before.shaped), laying),
        }
    }
}

/// A terrain a module lays, and where.
#[derive(PartialEq)]
struct TerrainLaid {
    terrain: TerrainId,
    over: PaintedOver,
}

impl ScenePart<GroundScene> for TerrainLaid {
    fn of(node: &Arc<Flattened>, asking: &Asking<GroundScene, Self>) -> Vec<TerrainLaid> {
        let depth = AskedDepth::of(asking);
        let laid = laid::terrains(asking.content(), &node.module, &|at| depth.at(at));
        let laid = laid.into_iter();
        laid.map(|(terrain, over)| TerrainLaid { terrain, over })
            .collect()
    }

    fn tally(&self, _: PartKey<ModuleKey>, tally: &mut PartTally) {
        tally.add(self.terrain);
    }
}

/// What the ground is painted with, and the terrains that paint names by their numbers: those the area
/// lists, and after them every other its scene lays.
struct Painted {
    terrains: Vec<TerrainId>,
    laid: HeldParts<GroundScene, TerrainLaid>,
    pieces: PaintPieces<PartAt<ModuleKey>>,
    files: Lying<u8>,
    paint: Lying<u8>,
}

impl Painted {
    /// The number paint names `terrain` by: one past what a paint can name is refused where the
    /// terrains are counted.
    fn number(terrains: &[TerrainId], terrain: TerrainId) -> u8 {
        let at = terrains.iter().position(|listed| *listed == terrain);
        at.and_then(|at| u8::try_from(at).ok()).unwrap_or(u8::MAX)
    }
}

read_by_place! {
    struct PaintedGround {
        painted: Painted,
    }
}

impl SceneField<GroundScene> for PaintedGround {
    fn after(before: Option<&PaintedGround>, laying: &Laying<GroundScene, Self>) -> PaintedGround {
        PaintedGround {
            painted: Painted::after(before.map(|before| &before.painted), laying),
        }
    }
}

impl Painted {
    fn after(before: Option<&Painted>, laying: &Laying<GroundScene, PaintedGround>) -> Painted {
        let bare = &laying.given().ground;
        let mut terrains = bare.terrains.clone();
        let laid_only = laying.summed::<TerrainId>();
        let laid_only = laid_only.filter(|terrain| !bare.terrains.contains(terrain));
        terrains.extend(laid_only.copied());

        let laid = laying.held::<TerrainLaid>();
        let since = laid.since(before.map(|before| &before.laid));
        let mut pieces = before.map_or_else(PaintPieces::default, |before| before.pieces.clone());
        for (at, _) in &since.went {
            pieces.take_up(*at);
        }
        let mut lay = |at: PartAt<ModuleKey>, piece: &TerrainLaid| {
            pieces.lay(
                at,
                Arc::new(PaintPiece::of(LaidPaint {
                    terrain: Painted::number(&terrains, piece.terrain),
                    over: piece.over.clone(),
                })),
            );
        };
        for (at, piece) in since.came {
            lay(at, piece);
        }
        let renumbered: BTreeSet<TerrainId> = before.map_or_else(BTreeSet::new, |before| {
            let was = before.terrains.iter().copied();
            was.filter(|&terrain| {
                Painted::number(&before.terrains, terrain) != Painted::number(&terrains, terrain)
            })
            .collect()
        });
        if !renumbered.is_empty() {
            let every = laid.since(None).came.into_iter();
            every
                .filter(|(_, piece)| renumbered.contains(&piece.terrain))
                .for_each(|(at, piece)| lay(at, piece));
        }

        let files = Lying::reading(&bare.paint, &laying.given().hashes);
        let files = files.going_on(before.map(|before| &before.files));
        let painted = match before {
            Some(before) => {
                pieces.over_after(&files, (&before.pieces, &before.files, &before.paint))
            }
            None => pieces.over(&files),
        };
        let paint = Lying::reading(&painted, &laying.given().hashes);
        Painted {
            paint: paint.going_on(before.map(|before| &before.paint)),
            terrains,
            laid,
            pieces,
            files,
        }
    }
}

impl ReadByPlace for Painted {
    fn apart(&self, was: &Painted) -> Vec<Rect<Meters>> {
        // A number may name another terrain wherever it lies.
        if self.terrains != was.terrains {
            return vec![self.paint.size().bounds()];
        }
        self.paint.apart(&was.paint)
    }

    fn held_to(&self, asked: &PlacesAsked) -> Painted {
        Painted {
            terrains: self.terrains.clone(),
            laid: self.laid.clone(),
            pieces: self.pieces.clone(),
            files: self.files.clone(),
            paint: self.paint.held_to(asked),
        }
    }
}
