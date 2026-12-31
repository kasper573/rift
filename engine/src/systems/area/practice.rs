//! The ground a game's things are shown on outside the game: a flat stretch of light and dark
//! tiles a metre wide, a line between each, under the light and weather players begin in, made up
//! beside a game's own content, so whatever plays there needs nothing of the game's world.

use std::sync::{Arc, LazyLock};

use bevy::prelude::App;

use super::{
    AreaDef, AreaId, AreaLight, AreaStanding, Areas, MadeGround, ReliefLimits, TerrainDef,
    TerrainId, UPRIGHT, Weather, WeatherDef,
};
use crate::core::content::{Content, FileHash, FileHashes, GameText, ImageRef, NameForms};
use crate::core::ground::{
    GroundSize, Heightfield, LiquidMap, LiquidSurface, PaintMap, RainMap, WarmthMap,
};
use crate::core::math::Rgba;
use crate::core::units::{Meters, StoreyPos};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::Place;
use crate::systems::area::numbered::Numbered;
use crate::systems::area::terrain::GroundPicture;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::mount::MountsAllowed;

/// The practice ground of a content that has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PracticeGround {
    pub area: AreaId,
    pub tiles: TerrainId,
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
    paint: PaintMap::from_fn(PRACTICE_SIZE, |_, _| 0),
    liquid: LiquidSurface::dry(PRACTICE_SIZE, RELIEF.relief()),
});

struct LaidTiles {
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
}

/// The lighter of its tiles, whose colour the picture shades the darker one and the lines out of.
const LIGHT: Rgba = Rgba(0x7696_56ff);
/// Two tiles each way, which is as far as they go before they repeat.
const TILES: &str = "embedded://engine/systems/area/practice_tiles.png";
const TILES_SPAN: Meters = Meters(2.0);

/// Has `app` hold the picture of the tiles, for it to draw any practice ground.
pub fn hold_tiles(app: &mut App) {
    bevy::asset::embedded_asset!(app, "practice_tiles.png");
}

/// `content` with a practice ground laid beside what it holds, every id of it standing for what
/// it stood for: as it is where the game has no terrain to say what a step sounds like.
pub fn with_practice_ground(content: &Content, off: &OffFrame) -> Content {
    let Some(underfoot) = content.table::<TerrainDef>().rows().next() else {
        return content.clone();
    };
    let footstep = underfoot.footstep;
    let mut terrains = content.table::<TerrainDef>().rows();
    let wet = terrains.find_map(|terrain| terrain.wet);
    let tiles = TerrainDef {
        color: LIGHT,
        footstep,
        picture: Some(GroundPicture {
            image: ImageRef::new(TILES),
            tile: TILES_SPAN,
            patterned: true,
        }),
        mottle: None,
        blocks: false,
        silt: 0.0,
        wet,
        sounds: Vec::new(),
        clumps: None,
        stands: Vec::new(),
        litter: None,
    };
    // No file of a game folder has a path that begins with a slash.
    let (content, tiles) = content.with_row("/practice/tiles.terrain", tiles);
    let mut hashes = content.built::<FileHashes>().0.clone();
    let picture = FileHash::of(include_bytes!("practice_tiles.png"));
    hashes.insert(TILES.to_owned(), picture);
    let content = content.with_built(FileHashes(hashes));
    let begins = where_players_begin(&content);
    let light = begins.map_or_else(AreaLight::day, |begins| begins.light.clone());
    let (content, weather, air) = match begins {
        Some(begins) => (content.clone(), begins.weather, begins.air),
        None => {
            let calm = WeatherDef::always(Weather::breezy());
            let (content, weather) = content.with_row("/practice/calm.weather", calm);
            (content, weather, None)
        }
    };
    let size = PRACTICE_SIZE;
    let def = AreaDef {
        name: GameText::default(),
        forms: NameForms::default(),
        size,
        weather,
        light,
        air,
        steepest_walk: UPRIGHT,
        mounts: MountsAllowed::default(),
        inside: None,
        map_detail: MapDetail(1.0),
        overlook: None,
        private: None,
        terrains: Numbered::of([tiles]),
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

/// The area whose light, weather and air a stage lies in, so that it shows what the game's own
/// ground would: none for content that isn't a whole game, or whose players begin under no sun,
/// where the hours and weathers a stage is seen in would show nothing.
pub(super) fn where_players_begin(content: &Content) -> Option<&AreaDef> {
    let start = content.try_built::<GameSettings>()?.start;
    let begins = content.table::<AreaDef>().get(start.area)?;
    begins.light.sun.is_some().then_some(begins)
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
