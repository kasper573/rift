//! The ground an area's things stand on, each grid of it a field of its own, so whoever asks for one
//! is made again only where that one reads otherwise.

use std::any::TypeId;
use std::collections::HashSet;
use std::ops::Deref;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rayon::prelude::*;

use super::broken::JudgedArea;
use super::laid_scene::AreaModules;
use super::laid_things::StoodUpon;
use super::played::GroundStands;
use super::shaped::{Ground, take_in};
use super::standing::LiquidAfoot;
use super::{TerrainId, scenery, tile_alike};
use crate::core::content::FileHashes;
use crate::core::ground::{
    AirWarmth, GroundGrid, GroundHeight, GroundValue, HeightReads, LaidGround, LiquidLevel,
    LiquidReads, MadeTerrains, PaintMap, PaintNames, StoodOn, TileKey,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{
    Asking, KindOf, Laying, PartScene, PlacesAsked, ReadByPlace, SceneField, SceneList,
    SceneSetting,
};
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::read_by_place;
use crate::systems::build::{GroundUnder, LaidUpon};
use crate::systems::liquid::LiquidId;
use crate::systems::movement::Bodies;

/// The ground a scene is stood on, worked out before any of its parts, and what its area is where that
/// is held to its rules.
pub struct AreaGiven {
    /// The ground as it is played, and what of the scene shapes it.
    pub(super) ground: Ground,
    pub(super) shapes: GroundStands,
    pub(super) hashes: Arc<FileHashes>,
    pub(super) bodies: Bodies,
    pub(super) judged: Option<JudgedArea>,
}

impl AreaGiven {
    /// The area whose rules are held, for those that stand only where they are.
    pub(super) fn judged(&self) -> &JudgedArea {
        self.judged.as_ref().expect("an area that is judged")
    }
}

/// A grid of the ground with the files it reads.
#[derive(Clone)]
pub(super) struct Lying<T: GroundValue> {
    grid: GroundGrid<T>,
    hashes: Arc<FileHashes>,
}

impl<T: GroundValue> Lying<T> {
    pub fn of(grid: &GroundGrid<T>, given: &AreaGiven) -> Lying<T> {
        Lying::reading(grid, &given.hashes)
    }

    pub fn reading(grid: &GroundGrid<T>, hashes: &Arc<FileHashes>) -> Lying<T> {
        Lying {
            grid: grid.clone(),
            hashes: hashes.clone(),
        }
    }

    /// Whether the files of this and of `was` say the same at `tile`.
    pub fn says_alike(&self, was: &Lying<T>, tile: TileKey) -> bool {
        tile_alike(&was.grid, &self.grid, tile, (&was.hashes.0, &self.hashes.0))
    }

    pub fn grid(&self) -> GroundGrid<T> {
        self.grid.clone()
    }

    /// This, with all `before` has read and worked out where the two read the same: its very grid
    /// where they do everywhere.
    pub fn going_on(self, before: Option<&Lying<T>>) -> Lying<T> {
        let Some(before) = before else {
            return self;
        };
        let files = (&before.hashes.0, &self.hashes.0);
        let (was, now) = (&before.grid, &self.grid);
        let alike = |key| tile_alike(was, now, key, files);
        let same = was.shares_sources(now)
            || (was.sources() == now.sources() && now.sources().into_iter().all(alike));
        if same && was.size() == now.size() && was.relief() == now.relief() {
            return Lying {
                grid: before.grid.clone(),
                hashes: self.hashes,
            };
        }
        take_in(now, was, files);
        self
    }

    /// Takes in what `worked`, another ground of the same area, has read and worked out where the two
    /// read the same.
    pub fn take_in(&self, worked: &Lying<T>) {
        let files = (&worked.hashes.0, &self.hashes.0);
        take_in(&self.grid, &worked.grid, files);
    }

    /// The ground the tiles that say anything lie on.
    fn said_on(&self) -> Vec<Rect<Meters>> {
        let said = self.grid.sources().into_iter();
        said.map(|key| scenery::as_wide_as_read(key.whole_rect()))
            .collect()
    }

    /// Where it is apart from `was`, and as far round that as a terrain `made` lays is told from.
    fn apart_about(&self, was: &Lying<T>, made: &MadeTerrains) -> Vec<Rect<Meters>> {
        let about = made.told_from().0;
        let apart = self.apart(was).into_iter();
        apart.map(|apart| apart.inflate(about, about)).collect()
    }
}

impl Lying<u8> {
    /// The ground whose tiles, here or in `was`, name any of `numbers`, and that `unsaid` tells where
    /// number 0 is among them, which is what lies wherever nothing is said.
    fn naming(
        &self,
        was: &Lying<u8>,
        numbers: PaintNames,
        unsaid: impl Fn() -> Vec<Rect<Meters>>,
    ) -> Vec<Rect<Meters>> {
        if numbers.is_empty() {
            return Vec::new();
        }
        if numbers.contains(u8::BLANK) {
            return unsaid();
        }
        let of = |grid: &GroundGrid<u8>| -> Vec<Rect<Meters>> {
            let said = grid.sources().into_par_iter();
            said.filter(|key| grid.names_said_by(*key).meets(numbers))
                .map(|key| scenery::as_wide_as_read(key.whole_rect()))
                .collect()
        };
        [of(&self.grid), of(&was.grid)].concat()
    }
}

/// Tile by tile, and as far round one as it is read from.
impl<T: GroundValue> ReadByPlace for Lying<T> {
    fn apart(&self, was: &Lying<T>) -> Vec<Rect<Meters>> {
        // Two grounds are told apart by more of them than a part that holds them may read.
        let [now, before] = [self, was].map(|lying| lying.grid.held_to(&PlacesAsked::default()));
        let apart = now.apart_from(&before, |tile| self.says_alike(was, tile));
        apart.into_iter().map(scenery::as_wide_as_read).collect()
    }

    fn held_to(&self, asked: &PlacesAsked) -> Lying<T> {
        Lying {
            grid: self.grid.held_to(&asked.widened(scenery::EDGE_REACH)),
            hashes: self.hashes.clone(),
        }
    }
}

impl<T: GroundValue> Deref for Lying<T> {
    type Target = GroundGrid<T>;

    fn deref(&self) -> &GroundGrid<T> {
        &self.grid
    }
}

macro_rules! ground_field {
    ($(#[$doc:meta])* $name:ident: $value:ty = $of:expr) => {
        read_by_place! {
            $(#[$doc])*
            pub(super) struct $name {
                lying: Lying<$value>,
            }
        }

        impl SceneField<AreaModules> for $name {
            fn after(_: Option<&$name>, laying: &Laying<AreaModules, Self>) -> $name {
                let given = laying.given();
                let of: fn(&AreaGiven) -> &GroundGrid<$value> = $of;
                $name {
                    lying: Lying::of(of(given), given),
                }
            }
        }

        impl Deref for $name {
            type Target = Lying<$value>;

            fn deref(&self) -> &Lying<$value> {
                &self.lying
            }
        }
    };
}

ground_field! {
    /// The heights as the files hold them.
    FileHeights: GroundHeight = |given| given.shapes.files()
}

ground_field! {
    /// The heights with the floors laid on the ground worked in, which a building stands on.
    FlooredHeights: GroundHeight = |given| given.shapes.floored()
}

ground_field! {
    /// The heights as they are played, with all that is laid on the ground worked in.
    PlayedHeights: GroundHeight = |given| &given.ground.heights
}

ground_field! {
    PlayedLiquid: LiquidLevel = |given| &given.ground.liquid
}

read_by_place! {
    /// Which of the area's liquids lies where.
    #[derive(Clone)]
    pub(super) struct PlayedLiquidMap {
        map: Lying<u8>,
        liquid: Lying<LiquidLevel>,
    }
}

impl PlayedLiquidMap {
    /// Where the map names another liquid than in `was`, however high it lies.
    pub fn named_apart(&self, was: &PlayedLiquidMap) -> Vec<Rect<Meters>> {
        self.map.apart(&was.map)
    }

    /// The ground where the map names any of `numbers`, here or in `was`: number 0 only where liquid
    /// lies, as nothing asks which liquid dry ground is under.
    pub fn naming(&self, was: &PlayedLiquidMap, numbers: PaintNames) -> Vec<Rect<Meters>> {
        let wet = || [self.liquid.said_on(), was.liquid.said_on()].concat();
        self.map.naming(&was.map, numbers, wet)
    }
}

impl SceneField<AreaModules> for PlayedLiquidMap {
    fn after(_: Option<&PlayedLiquidMap>, laying: &Laying<AreaModules, Self>) -> PlayedLiquidMap {
        let given = laying.given();
        PlayedLiquidMap {
            map: Lying::of(&given.ground.liquid_map, given),
            liquid: Lying::of(&given.ground.liquid, given),
        }
    }
}

impl Deref for PlayedLiquidMap {
    type Target = Lying<u8>;

    fn deref(&self) -> &Lying<u8> {
        &self.map
    }
}

/// What each of the area's liquids is to whoever goes on it.
#[derive(PartialEq)]
pub(super) struct LiquidsAfoot(pub Vec<LiquidAfoot>);

impl SceneSetting<AreaModules> for LiquidsAfoot {
    fn of(laying: &Laying<AreaModules, Self>) -> LiquidsAfoot {
        let liquids = laying.given().ground.liquids.iter();
        let afoot = liquids.map(|liquid| LiquidAfoot::of(liquid.get(laying.content())));
        LiquidsAfoot(afoot.collect())
    }
}

impl SceneList<AreaModules> for LiquidsAfoot {
    type Listed = LiquidAfoot;

    fn listed(&self) -> &[LiquidAfoot] {
        &self.0
    }
}

/// The ground the terrains go by that the lie of the land lays over the paint. Where it lays none, it is
/// nothing to anyone how the ground lies.
pub(super) struct LieOfLand {
    heights: Lying<GroundHeight>,
    liquid: Lying<LiquidLevel>,
    warmth: Lying<AirWarmth>,
    made: MadeTerrains,
}

impl LieOfLand {
    pub fn of(given: &AreaGiven) -> LieOfLand {
        let ground = &given.ground;
        LieOfLand {
            heights: Lying::of(&ground.heights, given),
            liquid: Lying::of(&ground.liquid, given),
            warmth: Lying::of(&ground.warmth, given),
            made: ground.made_terrains.clone(),
        }
    }

    pub fn over<'a>(&'a self, paint: &'a PaintMap) -> LaidGround<'a> {
        LaidGround {
            paint,
            heights: &self.heights,
            warmth: &self.warmth,
            liquid: &self.liquid,
            made: &self.made,
        }
    }
}

/// As far round as a terrain it lays is told from.
impl ReadByPlace for LieOfLand {
    fn apart(&self, was: &LieOfLand) -> Vec<Rect<Meters>> {
        if self.made != was.made {
            return vec![self.heights.size().bounds(), was.heights.size().bounds()];
        }
        if self.made == MadeTerrains::default() {
            return Vec::new();
        }
        [
            self.warmth.apart(&was.warmth),
            self.heights.apart_about(&was.heights, &self.made),
            self.liquid.apart_about(&was.liquid, &self.made),
        ]
        .concat()
    }

    fn held_to(&self, asked: &PlacesAsked) -> LieOfLand {
        let about = asked.widened(self.made.told_from());
        LieOfLand {
            heights: self.heights.held_to(&about),
            liquid: self.liquid.held_to(&about),
            warmth: self.warmth.held_to(asked),
            made: self.made.clone(),
        }
    }
}

read_by_place! {
    /// What the ground is painted with as it is played, and what the lie of the land lays over that.
    pub(super) struct PlayedPaint {
        paint: Lying<u8>,
        lie: LieOfLand,
    }
}

impl PlayedPaint {
    pub fn bounds(&self) -> Rect<Meters> {
        self.paint.size().bounds()
    }

    pub fn laid(&self) -> LaidGround<'_> {
        self.lie.over(&self.paint)
    }
}

impl SceneField<AreaModules> for PlayedPaint {
    fn after(_: Option<&PlayedPaint>, laying: &Laying<AreaModules, Self>) -> PlayedPaint {
        let given = laying.given();
        PlayedPaint {
            paint: Lying::of(&given.ground.paint, given),
            lie: LieOfLand::of(given),
        }
    }
}

/// Whether bodies walk on each of the area's terrains.
#[derive(PartialEq)]
pub(super) struct WalkedTerrains(pub Vec<bool>);

impl SceneSetting<AreaModules> for WalkedTerrains {
    fn of(laying: &Laying<AreaModules, Self>) -> WalkedTerrains {
        let terrains = laying.given().ground.terrains.iter();
        let walked = terrains.map(|terrain| !terrain.get(laying.content()).blocks);
        WalkedTerrains(walked.collect())
    }
}

impl SceneList<AreaModules> for WalkedTerrains {
    type Listed = bool;

    fn listed(&self) -> &[bool] {
        &self.0
    }
}

/// The terrains that lie on the area's ground, each at the number its paint names it by.
#[derive(PartialEq)]
pub(super) struct LyingTerrains(Vec<TerrainId>);

impl SceneSetting<AreaModules> for LyingTerrains {
    fn of(laying: &Laying<AreaModules, Self>) -> LyingTerrains {
        LyingTerrains(laying.given().ground.terrains.clone())
    }
}

impl SceneList<AreaModules> for LyingTerrains {
    type Listed = TerrainId;

    fn listed(&self) -> &[TerrainId] {
        &self.0
    }
}

/// The liquids that lie on the area's ground, each at the number its map names it by.
#[derive(PartialEq)]
pub(super) struct LyingLiquids(Vec<LiquidId>);

impl SceneSetting<AreaModules> for LyingLiquids {
    fn of(laying: &Laying<AreaModules, Self>) -> LyingLiquids {
        LyingLiquids(laying.given().ground.liquids.clone())
    }
}

impl SceneList<AreaModules> for LyingLiquids {
    type Listed = LiquidId;

    fn listed(&self) -> &[LiquidId] {
        &self.0
    }
}

/// The numbers that `now` and `was` list something else at, or only one of them anything.
pub(super) fn otherwise_at<T: PartialEq>(now: &[T], was: &[T]) -> PaintNames {
    let numbers = (0..=u8::MAX).take(now.len().max(was.len()));
    let otherwise =
        numbers.filter(|&number| now.get(usize::from(number)) != was.get(usize::from(number)));
    PaintNames::of(&otherwise.collect::<Vec<u8>>())
}

/// How steep a slope of the area's ground still walks.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct SteepestWalk(pub Degrees);

impl SceneSetting<AreaModules> for SteepestWalk {
    fn of(laying: &Laying<AreaModules, Self>) -> SteepestWalk {
        SteepestWalk(laying.given().ground.steepest_walk)
    }
}

read_by_place! {
    /// How far the area's ground runs. Who asks of some of the ground alone may use no more of it than
    /// where the ground ends there.
    pub(super) struct GroundEnds {
        ends: Ends,
    }
}

impl GroundEnds {
    pub fn bounds(&self) -> Rect<Meters> {
        self.ends.0
    }
}

impl SceneField<AreaModules> for GroundEnds {
    fn after(_: Option<&GroundEnds>, laying: &Laying<AreaModules, Self>) -> GroundEnds {
        GroundEnds {
            ends: Ends(laying.given().ground.size.meters().bounds()),
        }
    }
}

/// How far some ground runs, which reads otherwise only past where it ran and runs still.
struct Ends(Rect<Meters>);

impl ReadByPlace for Ends {
    fn apart(&self, was: &Ends) -> Vec<Rect<Meters>> {
        let (now, was) = (self.0, was.0);
        let all = now.union(&was);
        let past = |from: Pos<Meters>| Rect::from_points([from, all.max()]);
        let right = now.max_x().min(was.max_x());
        let lower = now.max_y().min(was.max_y());
        let right = (now.max_x() != was.max_x()).then(|| past(Pos::new(right, all.min_y())));
        let lower = (now.max_y() != was.max_y()).then(|| past(Pos::new(all.min_x(), lower)));
        right.into_iter().chain(lower).collect()
    }

    fn held_to(&self, _: &PlacesAsked) -> Ends {
        Ends(self.0)
    }
}

/// The bodies that go about the area. The content tells them from its settings, which are built
/// anew at every edit.
#[derive(PartialEq)]
pub(super) struct GoingBodies(pub Bodies);

impl SceneSetting<AreaModules> for GoingBodies {
    fn of(laying: &Laying<AreaModules, Self>) -> GoingBodies {
        GoingBodies(laying.given().bodies)
    }
}

/// Fields asked for just where they are read: whoever lays something on them is made again where what
/// it read there is otherwise, and nowhere else.
pub(super) struct AskedSpots<'q, 'a, S: PartScene, K> {
    asking: &'q Asking<'a, S, K>,
    asked: Mutex<HashSet<(TypeId, i64, i64)>>,
}

/// How far each stretch of ground runs that is asked for as one, so a line read at every step of it
/// asks no more often than it need.
const ASKED_SIDE: f64 = 4.0;

impl<'q, 'a, S: PartScene, K: KindOf<S>> AskedSpots<'q, 'a, S, K> {
    pub fn of(asking: &'q Asking<'a, S, K>) -> AskedSpots<'q, 'a, S, K> {
        AskedSpots {
            asking,
            asked: Mutex::default(),
        }
    }

    pub fn at<F: SceneField<S>>(&self, field: &OnceLock<&'q F>, at: Pos<Meters>) -> &'q F {
        let along = |at: f64| (at / ASKED_SIDE).floor();
        let (column, row) = (along(at.x), along(at.y));
        let key = (TypeId::of::<F>(), column as i64, row as i64);
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(field) = field.get().filter(|_| asked.contains(&key)) {
            return field;
        }
        let corner = Pos::new(column * ASKED_SIDE, row * ASKED_SIDE);
        let stretch = Rect::new(corner, Size::new(ASKED_SIDE, ASKED_SIDE));
        let laid = self.asking.field::<F>(stretch);
        asked.insert(key);
        field.get_or_init(|| laid)
    }
}

/// The ground as it is played and what is stood on over it, as a part of the scene asks for it.
pub(super) struct AskedGround<'q, 'a, K> {
    spots: AskedSpots<'q, 'a, AreaModules, K>,
    heights: OnceLock<&'q PlayedHeights>,
    liquid: OnceLock<&'q PlayedLiquid>,
    stood: OnceLock<&'q StoodUpon>,
}

impl<'q, 'a, K: KindOf<AreaModules>> AskedGround<'q, 'a, K> {
    pub fn of(asking: &'q Asking<'a, AreaModules, K>) -> AskedGround<'q, 'a, K> {
        AskedGround {
            spots: AskedSpots::of(asking),
            heights: OnceLock::new(),
            liquid: OnceLock::new(),
            stood: OnceLock::new(),
        }
    }
}

impl<K: KindOf<AreaModules>> GroundUnder for AskedGround<'_, '_, K> {
    fn heights(&self, at: Pos<Meters>) -> HeightReads<'_> {
        self.spots
            .at(&self.heights, at)
            .whole(self.spots.asking.off())
    }

    fn liquid(&self, at: Pos<Meters>) -> LiquidReads<'_> {
        self.spots
            .at(&self.liquid, at)
            .whole(self.spots.asking.off())
    }
}

impl<K: KindOf<AreaModules>> LaidUpon for AskedGround<'_, '_, K> {
    fn stood(&self, at: Pos<Meters>) -> &StoodOn {
        self.spots.at(&self.stood, at).on()
    }
}
