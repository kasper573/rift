use std::collections::BTreeMap;
use std::sync::Arc;

use rayon::prelude::*;

use super::area_def::AreaDef;
use super::budget::BudgetCounts;
use super::sources::region_defs;
use super::standing::{Area, StandingArea, UPRIGHT};
use super::{
    AreaLight, Flattened, LaidModule, PropDef, TerrainId, Weather, WeatherDef, laid, scenery,
};
use crate::core::content::{Content, ContentProblem, FileHash, FileHashes};
use crate::core::ground::{
    Air, GroundGrid, GroundSize, GroundValue, Groundwork, Groundworks, Heightfield, KeptGround,
    LiquidMap, LiquidSurface, MadeTerrains, PaintMap, RainMap, Relief, TileKey, TileVersion,
    WarmthMap, painted_over,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::core::work::OffFrame;
use crate::systems::liquid::LiquidId;
use crate::systems::region::{RegionDef, Regions};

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
    hashes: &BTreeMap<String, FileHash>,
) -> GroundGrid<T> {
    if now.says_as(before) {
        return before.clone();
    }
    take_in(&now, before, (hashes, hashes));
    now
}

/// The heights of a ground under what is laid on it.
#[derive(Clone)]
pub(super) struct UnderLaid {
    /// As the files hold them.
    pub(super) files: Heightfield,
    /// With the floors laid on the ground worked in, which a building stands on.
    pub(super) floored: Heightfield,
}

/// The ground an area is built on: what its config and parts say before any module stands on it.
pub(in crate::systems) struct Ground {
    pub(super) size: GroundSize,
    pub(super) steepest_walk: Degrees,
    pub(super) terrains: Vec<TerrainId>,
    pub(super) liquids: Vec<LiquidId>,
    pub(super) made_terrains: MadeTerrains,
    /// The heights under what is laid on the ground, where anything laid on it shapes it: `heights`
    /// are those without.
    pub(super) under: Option<UnderLaid>,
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
    pub(super) fn flat(size: GroundSize, terrains: Vec<TerrainId>) -> Ground {
        Ground {
            size,
            steepest_walk: UPRIGHT,
            terrains,
            liquids: Vec::new(),
            made_terrains: MadeTerrains::default(),
            under: None,
            heights: Heightfield::flat(size, Relief::default()),
            paint: PaintMap::plain(size),
            liquid: LiquidSurface::dry(size, Relief::default()),
            liquid_map: LiquidMap::plain(size),
            rain: RainMap::everywhere(size),
            warmth: WarmthMap::climates(size),
            light: AreaLight::day(),
            weather: WeatherDef::always(Weather::breezy()),
            air: None,
            left_out: Vec::new(),
        }
    }

    /// Lies in the light of `area` and under its whole weather.
    pub(super) fn lit_as(&mut self, content: &Content, area: &AreaDef) {
        self.light = area.light.clone();
        self.weather = area.weather.get(content).clone();
    }

    /// The heights a building stands on.
    pub(super) fn built_on(&self) -> &Heightfield {
        self.under
            .as_ref()
            .map_or(&self.heights, |under| &under.floored)
    }

    /// The ground with what `modules` lay on it worked in: levelled and graded by the floors, the
    /// ways and the buildings, and painted with their terrains.
    pub(super) fn with_laid<'a>(
        mut self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a LaidModule>,
        before: Option<&AreaBefore>,
        off: &OffFrame,
    ) -> Ground {
        let modules: Vec<&LaidModule> = modules.into_iter().collect();
        // A way grades and paints only what lies dry of it.
        let (heights, liquid) = (self.heights.whole(off), self.liquid.whole(off));
        let depth = |at: Pos<Meters>| liquid.depth_at(heights, at).0;
        let floor_levels: Vec<Groundwork> = modules
            .iter()
            .filter(|module| matches!(module, LaidModule::Floor(_)))
            .flat_map(|module| laid::groundwork(content, heights, module, &depth))
            .collect();
        let floored = Groundworks::over(&self.heights, &floor_levels)
            .map_or_else(|| self.heights.clone(), |worked| worked.heights());
        if let Some(before) = before {
            let was = before.area.under.as_ref();
            let was = was.map_or(&before.def.heights, |under| &under.floored);
            before.lends(content, was, &floored);
        }
        // A module reads the ground it lies on, and ground is worked out by whoever first reads
        // it: what is said under the modules is worked out side by side first, and the modules
        // then read side by side, so no tile waits for another to be worked out.
        let lies = laid::places(modules.iter().copied());
        let has_ways = modules
            .iter()
            .any(|module| matches!(module, LaidModule::Way(_)));
        let read_floored = || floored.read_said_at(lies.iter().copied());
        if has_ways {
            read_side_by_side(&[
                &read_floored,
                &|| self.heights.read_said_at(lies.iter().copied()),
                &|| self.liquid.read_said_at(lies.iter().copied()),
            ]);
        } else {
            read_side_by_side(&[&read_floored]);
        }
        let shaped: Vec<_> = modules
            .par_iter()
            .map(|module| {
                (
                    laid::groundwork(content, floored.whole(off), module, &depth),
                    laid::terrains(content, module, &depth),
                )
            })
            .collect();
        let mut groundwork = Vec::new();
        let mut painted = Vec::new();
        for (shapes, paints) in shaped {
            groundwork.extend(shapes);
            painted.extend(paints);
        }
        let painted = laid::paint(&mut self.terrains, painted);
        let paint = painted_over(&self.paint, painted);
        let worked = Groundworks::over(&self.heights, &groundwork);
        if let Some(heights) = worked.map(|worked| worked.heights()) {
            let files = std::mem::replace(&mut self.heights, heights);
            self.under = Some(UnderLaid { files, floored });
        }
        self.paint = paint;
        if let Some(before) = before {
            before.lends(content, &before.area.heights, &self.heights);
            before.lends(content, &before.area.paint, &self.paint);
        }
        self
    }
}

/// Runs `reads` of an area's ground side by side, telling of what doesn't load.
pub(super) fn read_side_by_side(reads: &[&(dyn Fn() -> Result<(), ContentProblem> + Sync)]) {
    let read: Vec<Result<(), ContentProblem>> = reads.par_iter().map(|read| read()).collect();
    for problem in read.into_iter().filter_map(Result::err) {
        bevy::log::warn!("the ground of an area doesn't load: {problem}");
    }
}

/// An area as the load before made it, with the modules its scene placed then.
pub(super) struct AreaBefore<'a> {
    pub(super) content: &'a Content,
    pub(super) def: &'a AreaDef,
    pub(super) modules: &'a [Flattened],
    pub(super) area: &'a Area,
}

impl<'a> AreaBefore<'a> {
    /// The area at `path` as it `stood` in `content`: none where it couldn't be built.
    pub(super) fn of(
        content: &'a Content,
        path: &str,
        stood: &'a StandingArea,
    ) -> Option<AreaBefore<'a>> {
        Some(AreaBefore {
            content,
            def: content.by_path::<AreaDef>(path)?.get(content),
            modules: &stood.placed,
            area: stood.area.as_ref()?,
        })
    }

    /// Has `now`, a ground of the area in `content`, start with all that `was`, the same ground
    /// before, read and worked out where the two still read the same.
    pub(super) fn lends<T: GroundValue>(
        &self,
        content: &Content,
        was: &GroundGrid<T>,
        now: &GroundGrid<T>,
    ) {
        take_in(now, was, self.hashes(content));
    }

    /// Has `area`, the area in `content`, start with what its terrains grew lately before,
    /// wherever they grow it by the same: on ground that reads the same, as clear of what stands.
    pub(super) fn lends_grown(&self, content: &Content, area: &Area) {
        let was = self.area;
        let alike = area.size == was.size
            && area.made_terrains == was.made_terrains
            && scenery::same_paths::<PropDef>(self.content, content)
            && area.stands == was.stands;
        if !alike {
            return;
        }
        let apart = [
            self.apart(content, &was.heights, &area.heights),
            self.apart(content, &was.paint, &area.paint),
            self.apart(content, &was.liquid, &area.liquid),
            self.apart(content, &was.warmth, &area.warmth),
            area.strew_clearing
                .changes_from(&was.strew_clearing)
                .collect(),
        ];
        let apart = apart.into_iter().flatten().map(scenery::as_wide_as_read);
        let apart: Vec<Rect<Meters>> = apart.collect();
        let ground = area.size.bounds();
        (area.grown_lately).take_in(&was.grown_lately, ground, &apart);
    }

    /// The ground `now`, a ground of the area in `content`, reads otherwise than `was`, the same
    /// ground before.
    pub(super) fn apart<T: GroundValue>(
        &self,
        content: &Content,
        was: &GroundGrid<T>,
        now: &GroundGrid<T>,
    ) -> Vec<Rect<Meters>> {
        let hashes = self.hashes(content);
        now.apart_from(was, |key| tile_alike(was, now, key, hashes))
    }

    /// The hashes of the files of the content the area was before, and of `content`'s.
    pub(super) fn hashes<'b>(
        &'b self,
        content: &'b Content,
    ) -> (
        &'b BTreeMap<String, FileHash>,
        &'b BTreeMap<String, FileHash>,
    ) {
        let of = |content: &'b Content| &content.built::<FileHashes>().0;
        (of(self.content), of(content))
    }

    /// Its regions, where they are written as `defs` are.
    pub(super) fn regions(&self, defs: &[&RegionDef]) -> Option<Arc<Regions>> {
        (region_defs(self.modules) == defs).then(|| self.area.regions.clone())
    }

    /// How many props and lights the blocks of the area held as the load before read it: as that
    /// load counted them, or as the derived store keeps them from a load of the same files, so
    /// a load that counted nothing (one to play, or of a folder vouched for) is still counted
    /// from.
    pub(super) fn counted(&self, path: &str) -> Option<Arc<BudgetCounts>> {
        let counted = self.area.counted.clone();
        counted.or_else(|| BudgetCounts::kept(self.content, path).map(Arc::new))
    }
}

/// Whether the tile at `at` holds the same values in `standing` as in `new`: the very same tile,
/// both blank, both from the same source, or both as read from the same file holding the same,
/// by `hashes`, the files of the contents each was read from.
pub(crate) fn tile_alike<T: GroundValue>(
    standing: &GroundGrid<T>,
    new: &GroundGrid<T>,
    key: TileKey,
    (was, now): (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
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
    hashes: (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
) -> Option<KeptGround<T>> {
    let kept = ground.kept_from(earlier, |key| tile_alike(earlier, ground, key, hashes))?;
    ground.take_in(&kept);
    Some(kept)
}
