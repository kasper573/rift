use imbl::OrdMap;
use rayon::prelude::*;

use super::area_def::AreaDef;
use super::standing::{Area, UPRIGHT};
use super::{AreaLight, TerrainId, Weather, WeatherDef, practice};
use crate::core::content::{Content, ContentProblem, FileHash, FileHashes};
use crate::core::ground::{
    Air, GroundGrid, GroundSize, GroundValue, Heightfield, KeptGround, LiquidMap, LiquidSurface,
    MadeTerrains, PaintMap, RainMap, Relief, TileKey, TileVersion, WarmthMap,
};
use crate::core::math::Pos;
use crate::core::units::{Degrees, Meters};
use crate::systems::liquid::LiquidId;

/// An area's ground as it is played: its heights, which of `terrains` is painted where, the
/// surface of its liquid, and which of `liquids` lies where, with what its scene lays worked in.
#[derive(Clone)]
pub struct PlayedGround {
    pub terrains: Vec<TerrainId>,
    pub heights: Heightfield,
    pub paint: PaintMap,
    pub liquid: LiquidSurface,
    pub liquid_map: LiquidMap,
    pub liquids: Vec<LiquidId>,
}

impl From<Ground> for PlayedGround {
    fn from(ground: Ground) -> PlayedGround {
        PlayedGround {
            terrains: ground.terrains,
            heights: ground.heights,
            paint: ground.paint,
            liquid: ground.liquid,
            liquid_map: ground.liquid_map,
            liquids: ground.liquids,
        }
    }
}

impl PlayedGround {
    /// This ground, with all that `before`, another ground of the area in `content`, has worked
    /// out and read already where the two say the same: each of its grids that says just what
    /// `before`'s does is `before`'s.
    pub fn keeping(self, content: &Content, before: &PlayedGround) -> PlayedGround {
        let hashes = &content.built::<FileHashes>().0;
        PlayedGround {
            terrains: self.terrains,
            heights: kept(self.heights, &before.heights, hashes),
            paint: kept(self.paint, &before.paint, hashes),
            liquid: kept(self.liquid, &before.liquid, hashes),
            liquid_map: kept(self.liquid_map, &before.liquid_map, hashes),
            liquids: self.liquids,
        }
    }

    /// The ground `area` is played on.
    pub fn of(area: &Area) -> PlayedGround {
        PlayedGround {
            terrains: area.terrains.clone(),
            heights: area.heights.clone(),
            paint: area.paint.clone(),
            liquid: area.liquid.clone(),
            liquid_map: area.liquid_map.clone(),
            liquids: area.liquids.clone(),
        }
    }
}

/// `now` with what `before` has worked out where the two say the same, both reading the files of
/// `hashes`: `before` itself where it says just what `now` does.
pub(super) fn kept<T: GroundValue>(
    now: GroundGrid<T>,
    before: &GroundGrid<T>,
    hashes: &OrdMap<String, FileHash>,
) -> GroundGrid<T> {
    if now.says_as(before) {
        return before.clone();
    }
    take_in(&now, before, (hashes, hashes));
    now
}

/// The ground of an area: what its config and parts say of it, or as it is played with what its scene
/// lays worked in.
#[derive(Clone)]
pub(super) struct Ground {
    pub(super) size: GroundSize,
    pub(super) steepest_walk: Degrees,
    pub(super) terrains: Vec<TerrainId>,
    pub(super) liquids: Vec<LiquidId>,
    pub(super) made_terrains: MadeTerrains,
    pub(super) heights: Heightfield,
    pub(super) paint: PaintMap,
    pub(super) liquid: LiquidSurface,
    pub(super) liquid_map: LiquidMap,
    pub(super) rain: RainMap,
    pub(super) warmth: WarmthMap,
    pub(super) light: AreaLight,
    pub(super) weather: WeatherDef,
    pub(super) air: Option<Air>,
    /// The places it leaves out a prop it grows.
    pub(super) left_out: Vec<Pos<Meters>>,
}

impl Ground {
    /// Level ground of `size` painted all over with the first of `terrains`, in broad daylight.
    pub(super) fn flat(content: &Content, size: GroundSize, terrains: Vec<TerrainId>) -> Ground {
        let begins = practice::where_players_begin(content);
        Ground {
            size,
            steepest_walk: UPRIGHT,
            terrains,
            liquids: Vec::new(),
            made_terrains: MadeTerrains::default(),
            heights: Heightfield::flat(size, Relief::default()),
            paint: PaintMap::plain(size),
            liquid: LiquidSurface::dry(size, Relief::default()),
            liquid_map: LiquidMap::plain(size),
            rain: RainMap::everywhere(size),
            warmth: WarmthMap::climates(size),
            light: begins.map_or_else(AreaLight::day, |begins| begins.light.clone()),
            weather: begins.map_or_else(
                || WeatherDef::always(Weather::breezy()),
                |begins| begins.weather.get(content).clone(),
            ),
            air: begins.and_then(|begins| begins.air),
            left_out: Vec::new(),
        }
    }

    /// Lies in the light of `area` and under its whole weather.
    pub(super) fn lit_as(&mut self, content: &Content, area: &AreaDef) {
        self.light = area.light.clone();
        self.weather = area.weather.get(content).clone();
    }
}

/// Runs `reads` of an area's ground side by side, telling of what doesn't load.
pub(super) fn read_side_by_side(reads: &[&(dyn Fn() -> Result<(), ContentProblem> + Sync)]) {
    let read: Vec<Result<(), ContentProblem>> = reads.par_iter().map(|read| read()).collect();
    for problem in read.into_iter().filter_map(Result::err) {
        bevy::log::warn!("the ground of an area doesn't load: {problem}");
    }
}

/// Whether the tile at `at` holds the same values in `standing` as in `new`: the very same tile,
/// both blank, both from the same source, or both as read from the same file holding the same,
/// by `hashes`, the files of the contents each was read from.
pub(crate) fn tile_alike<T: GroundValue>(
    standing: &GroundGrid<T>,
    new: &GroundGrid<T>,
    key: TileKey,
    (was, now): (&OrdMap<String, FileHash>, &OrdMap<String, FileHash>),
) -> bool {
    let version = standing.version_of(key);
    if version != TileVersion::default() && version == new.version_of(key) {
        return true;
    }
    if standing.same_source(new, key) {
        return true;
    }
    if !standing.says(key) && !new.says(key) {
        return true;
    }
    match (standing.stored_at(key), new.stored_at(key)) {
        (Some(a), Some(b)) => a == b && was.get(a).is_some_and(|hash| now.get(b) == Some(hash)),
        _ => false,
    }
}

pub(super) fn take_in<T: GroundValue>(
    ground: &GroundGrid<T>,
    earlier: &GroundGrid<T>,
    hashes: (&OrdMap<String, FileHash>, &OrdMap<String, FileHash>),
) -> Option<KeptGround<T>> {
    let kept = ground.kept_from(earlier, |key| tile_alike(earlier, ground, key, hashes))?;
    ground.take_in(&kept);
    Some(kept)
}
