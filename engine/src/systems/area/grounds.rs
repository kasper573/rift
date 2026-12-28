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
use super::shaped::Ground;
use super::standing::LiquidAfoot;
use super::{scenery, tile_alike};
use crate::core::content::FileHashes;
use crate::core::ground::{
    AirWarmth, GroundGrid, GroundHeight, GroundValue, HeightReads, LiquidLevel, LiquidReads,
    MadeTerrains, PaintMap, PaintNames, StoodOn, WarmthMap,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, Laying, SceneField, SceneList, SceneSetting};
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::systems::build::LaidUpon;
use crate::systems::movement::Bodies;

/// The ground a scene is stood on, worked out before any of its parts, and what its area is where that
/// is held to its rules.
pub struct AreaGiven {
    pub(super) ground: Ground,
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
        Lying {
            grid: grid.clone(),
            hashes: given.hashes.clone(),
        }
    }

    /// The ground the tiles that say anything lie on.
    fn said_on(&self) -> Vec<Rect<Meters>> {
        let said = self.grid.sources().into_iter();
        said.map(|key| scenery::as_wide_as_read(key.whole_rect()))
            .collect()
    }

    pub fn apart(&self, was: &Lying<T>) -> Vec<Rect<Meters>> {
        let files = (&was.hashes.0, &self.hashes.0);
        let alike = |key| tile_alike(&was.grid, &self.grid, key, files);
        let apart = self.grid.apart_from(&was.grid, alike);
        apart.into_iter().map(scenery::as_wide_as_read).collect()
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

// Tile by tile, as it is told.
impl<T: GroundValue> PartialEq for Lying<T> {
    fn eq(&self, other: &Lying<T>) -> bool {
        self.apart(other).is_empty()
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
        $(#[$doc])*
        #[derive(PartialEq)]
        pub(super) struct $name(Lying<$value>);

        impl SceneField<AreaModules> for $name {
            fn after(_: Option<&$name>, laying: &Laying<AreaModules>) -> $name {
                let given = laying.given();
                let of: fn(&Ground) -> &GroundGrid<$value> = $of;
                $name(Lying::of(of(&given.ground), given))
            }

            fn apart(&self, was: &$name) -> Vec<Rect<Meters>> {
                self.0.apart(&was.0)
            }
        }

        impl Deref for $name {
            type Target = Lying<$value>;

            fn deref(&self) -> &Lying<$value> {
                &self.0
            }
        }
    };
}

ground_field! {
    /// The heights as the files hold them.
    FileHeights: GroundHeight = |ground| {
        ground.under.as_ref().map_or(&ground.heights, |under| &under.files)
    }
}

ground_field! {
    /// The heights with the floors laid on the ground worked in, which a building stands on.
    FlooredHeights: GroundHeight = Ground::built_on
}

ground_field! {
    /// The heights as they are played, with all that is laid on the ground worked in.
    PlayedHeights: GroundHeight = |ground| &ground.heights
}

ground_field! {
    PlayedLiquid: LiquidLevel = |ground| &ground.liquid
}

/// Which of the area's liquids lies where.
#[derive(Clone)]
pub(super) struct PlayedLiquidMap {
    map: Lying<u8>,
    liquid: Lying<LiquidLevel>,
}

impl PlayedLiquidMap {
    /// The ground where the map names any of `numbers`, here or in `was`: number 0 only where liquid
    /// lies, as nothing asks which liquid dry ground is under.
    pub fn naming(&self, was: &PlayedLiquidMap, numbers: PaintNames) -> Vec<Rect<Meters>> {
        let wet = || [self.liquid.said_on(), was.liquid.said_on()].concat();
        self.map.naming(&was.map, numbers, wet)
    }
}

// How high the liquid lies is told by itself.
impl PartialEq for PlayedLiquidMap {
    fn eq(&self, other: &PlayedLiquidMap) -> bool {
        self.apart(other).is_empty()
    }
}

impl SceneField<AreaModules> for PlayedLiquidMap {
    fn after(_: Option<&PlayedLiquidMap>, laying: &Laying<AreaModules>) -> PlayedLiquidMap {
        let given = laying.given();
        PlayedLiquidMap {
            map: Lying::of(&given.ground.liquid_map, given),
            liquid: Lying::of(&given.ground.liquid, given),
        }
    }

    fn apart(&self, was: &PlayedLiquidMap) -> Vec<Rect<Meters>> {
        self.map.apart(&was.map)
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
    fn of(laying: &Laying<AreaModules>) -> LiquidsAfoot {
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

/// What the ground is painted with as it is played, and what the lie of the land lays over that.
pub(super) struct PlayedPaint {
    paint: Lying<u8>,
    warmth: Lying<AirWarmth>,
    pub made: MadeTerrains,
}

impl PlayedPaint {
    pub fn paint(&self) -> &PaintMap {
        &self.paint
    }

    pub fn warmth(&self) -> &WarmthMap {
        &self.warmth
    }
}

// Alike where the same ground is painted alike, however warm it is where nothing goes by that.
impl PartialEq for PlayedPaint {
    fn eq(&self, other: &PlayedPaint) -> bool {
        self.apart(other).is_empty()
    }
}

impl SceneField<AreaModules> for PlayedPaint {
    fn after(_: Option<&PlayedPaint>, laying: &Laying<AreaModules>) -> PlayedPaint {
        let given = laying.given();
        PlayedPaint {
            paint: Lying::of(&given.ground.paint, given),
            warmth: Lying::of(&given.ground.warmth, given),
            made: given.ground.made_terrains.clone(),
        }
    }

    fn apart(&self, was: &PlayedPaint) -> Vec<Rect<Meters>> {
        if self.made != was.made {
            return vec![self.paint.size().bounds(), was.paint.size().bounds()];
        }
        let mut apart = self.paint.apart(&was.paint);
        // Only what the lie of the land lays goes by how warm it is.
        if self.made != MadeTerrains::default() {
            apart.extend(self.warmth.apart(&was.warmth));
        }
        apart
    }
}

/// Whether bodies walk on each of the area's terrains.
#[derive(PartialEq)]
pub(super) struct WalkedTerrains(pub Vec<bool>);

impl SceneSetting<AreaModules> for WalkedTerrains {
    fn of(laying: &Laying<AreaModules>) -> WalkedTerrains {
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
    fn of(laying: &Laying<AreaModules>) -> SteepestWalk {
        SteepestWalk(laying.given().ground.steepest_walk)
    }
}

/// How far the area's ground runs. Who asks of some of the ground alone may use no more of it than
/// where the ground ends there.
#[derive(PartialEq)]
pub(super) struct GroundEnds(pub Rect<Meters>);

impl SceneField<AreaModules> for GroundEnds {
    fn after(_: Option<&GroundEnds>, laying: &Laying<AreaModules>) -> GroundEnds {
        GroundEnds(laying.given().ground.size.meters().bounds())
    }

    fn apart(&self, was: &GroundEnds) -> Vec<Rect<Meters>> {
        let (now, was) = (self.0, was.0);
        let all = now.union(&was);
        let past = |from: Pos<Meters>| Rect::from_points([from, all.max()]);
        let right = now.max_x().min(was.max_x());
        let lower = now.max_y().min(was.max_y());
        let right = (now.max_x() != was.max_x()).then(|| past(Pos::new(right, all.min_y())));
        let lower = (now.max_y() != was.max_y()).then(|| past(Pos::new(all.min_x(), lower)));
        right.into_iter().chain(lower).collect()
    }
}

/// The bodies that go about the area. The content tells them from its settings, which are built
/// anew at every edit.
#[derive(PartialEq)]
pub(super) struct GoingBodies(pub Bodies);

impl SceneSetting<AreaModules> for GoingBodies {
    fn of(laying: &Laying<AreaModules>) -> GoingBodies {
        GoingBodies(laying.given().bodies)
    }
}

/// The ground as it is played and what is stood on over it, asked for just where it is read: whoever
/// lays something on it is made again where what it read there is otherwise, and nowhere else.
pub(super) struct AskedGround<'q, 'a> {
    asking: &'q Asking<'a, AreaModules>,
    asked: Mutex<HashSet<(TypeId, i64, i64)>>,
    heights: OnceLock<&'a PlayedHeights>,
    liquid: OnceLock<&'a PlayedLiquid>,
    stood: OnceLock<&'a StoodUpon>,
}

/// How far each stretch of ground runs that is asked for as one, so a line read at every step of it
/// asks no more often than it need.
const ASKED_SIDE: f64 = 4.0;

impl<'q, 'a> AskedGround<'q, 'a> {
    pub fn of(asking: &'q Asking<'a, AreaModules>) -> AskedGround<'q, 'a> {
        AskedGround {
            asking,
            asked: Mutex::default(),
            heights: OnceLock::new(),
            liquid: OnceLock::new(),
            stood: OnceLock::new(),
        }
    }

    fn at<F: SceneField<AreaModules>>(&self, field: &OnceLock<&'a F>, at: Pos<Meters>) -> &'a F {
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

impl LaidUpon for AskedGround<'_, '_> {
    fn heights(&self, at: Pos<Meters>) -> HeightReads<'_> {
        self.at(&self.heights, at).whole(self.asking.off())
    }

    fn liquid(&self, at: Pos<Meters>) -> LiquidReads<'_> {
        self.at(&self.liquid, at).whole(self.asking.off())
    }

    fn stood(&self, at: Pos<Meters>) -> &StoodOn {
        self.at(&self.stood, at).on()
    }
}
