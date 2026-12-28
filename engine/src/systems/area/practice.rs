//! The ground a game's things are shown on outside the game: a flat stretch of light and dark
//! tiles under a plain sky, made up beside a game's own content, so whatever plays there needs
//! nothing of the game's world.

use std::sync::{Arc, LazyLock};

use super::{
    AreaDef, AreaId, AreaLight, AreaStanding, Areas, MadeGround, ReliefLimits, TerrainDef,
    TerrainId, UPRIGHT, Weather, WeatherDef,
};
use crate::core::content::{Content, GameText, NameForms};
use crate::core::ground::{
    GroundSize, Heightfield, LiquidMap, LiquidSurface, PaintMap, RainMap, SAMPLES_PER_METER,
    WarmthMap,
};
use crate::core::math::Rgba;
use crate::core::units::{Meters, StoreyPos};
use crate::core::work::OffFrame;
use crate::systems::area::Place;
use crate::systems::area::numbered::Numbered;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::mount::MountsAllowed;

/// The practice ground of a content that has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PracticeGround {
    pub area: AreaId,
    /// What its tiles are painted with.
    pub tiles: [TerrainId; 2],
}

pub const PRACTICE_SIZE: GroundSize = GroundSize {
    width: 64,
    height: 64,
};

const RELIEF: ReliefLimits = ReliefLimits {
    lowest: Meters(-8.0),
    highest: Meters(8.0),
};

/// How the practice ground of every content lies, for all of them to share: one is laid beside a
/// game at each edit of it.
static GROUND: LazyLock<LaidTiles> = LazyLock::new(|| LaidTiles {
    heights: Heightfield::flat(PRACTICE_SIZE, RELIEF.relief()),
    paint: tiled(PRACTICE_SIZE),
    liquid: LiquidSurface::dry(PRACTICE_SIZE, RELIEF.relief()),
});

struct LaidTiles {
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
}

const TILE: Meters = Meters(2.0);
const LIGHT: Rgba = Rgba(0x7696_56ff);
const DARK: Rgba = Rgba(0x6080_46ff);

/// `content` with a practice ground laid beside what it holds, every id of it standing for what
/// it stood for: as it is where the game has no terrain to say what a step sounds like.
pub fn with_practice_ground(content: &Content, off: &OffFrame) -> Content {
    let Some(underfoot) = content.table::<TerrainDef>().rows().next() else {
        return content.clone();
    };
    let footstep = underfoot.footstep;
    let tile = |color| TerrainDef {
        color,
        footstep,
        picture: None,
        mottle: None,
        blocks: false,
        silt: 0.0,
        wet: None,
        sounds: Vec::new(),
        clumps: None,
        stands: Vec::new(),
        litter: None,
    };
    // No file of a game folder has a path that begins with a slash.
    let (content, light) = content.with_row("/practice/light.terrain", tile(LIGHT));
    let (content, dark) = content.with_row("/practice/dark.terrain", tile(DARK));
    let calm = WeatherDef::always(Weather::breezy());
    let (content, weather) = content.with_row("/practice/calm.weather", calm);
    let tiles = [light, dark];
    let size = PRACTICE_SIZE;
    let def = AreaDef {
        name: GameText::default(),
        forms: NameForms::default(),
        size,
        weather,
        light: AreaLight::day(),
        air: None,
        steepest_walk: UPRIGHT,
        mounts: MountsAllowed::default(),
        inside: None,
        map_detail: MapDetail(1.0),
        overlook: None,
        private: None,
        terrains: Numbered::of(tiles),
        liquids: Numbered::default(),
        relief: RELIEF,
        left_out: Vec::new(),
        made: MadeGround::default(),
        scene: Arc::default(),
        heights: GROUND.heights.clone(),
        paint: GROUND.paint.clone(),
        liquid: GROUND.liquid.clone(),
        liquid_map: LiquidMap::plain(size),
        rain: RainMap::everywhere(size),
        warmth: WarmthMap::climates(size),
    };
    let (content, id) = content.with_row("/practice/ground.area", def);
    let areas = content.built::<Areas>();
    let laid = AreaStanding::after(
        None,
        (&content.without_built::<Areas>(), id.get(&content)),
        off,
    );
    let areas = areas.with(id, laid);
    let content = content
        .with_built(areas)
        .with_built(PracticeGround { area: id, tiles });
    super::standing_again(&content, &[id], off)
}

impl PracticeGround {
    pub fn of(content: &Content) -> Option<PracticeGround> {
        content.try_built::<PracticeGround>().copied()
    }

    /// Its middle, where what is shown stands.
    pub fn middle(self) -> Place {
        Place::on(
            self.area,
            StoreyPos::ground(PRACTICE_SIZE.bounds().center()),
        )
    }
}

/// Ground of `size` painted in tiles of its two first terrains by turns.
pub(super) fn tiled(size: GroundSize) -> PaintMap {
    let across = TILE.0 as u32 * SAMPLES_PER_METER;
    PaintMap::from_fn(size, |column, row| {
        ((column / across + row / across) % 2) as u8
    })
}
