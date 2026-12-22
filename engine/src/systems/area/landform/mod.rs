//! Land generated over an area where its own ground says nothing finer. A land file says how the
//! area's seas, ranges, rivers, lakes and climate lie and which terrain lies where, and generating
//! it writes the area's ground at one level of its pyramid, every level above and below following
//! from that one. Noise draws the ranges, rain and frost wear them down, rivers cut down the
//! valleys they leave and lakes fill the hollows, and every sample's terrain follows from its
//! height, slope, liquid and climate, as on land shaped by weather. Ground the area holds at finer
//! levels stands, and the generated land blends into it.

mod ground;
mod liquid;
mod raise;
mod wear;
mod wonder;

pub use wonder::{Aura, Sizes, Wonder, WonderShape};

use std::ops::ControlFlow;
use std::sync::Arc;

use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentFile, ContentId, FolderReader, Nearby, RowCheck};
use crate::core::ground::{
    Air, AirWarmth, GroundHeight, GroundSize, Level, LiquidLevel, MAX_SIDE, RainShare, TILE_PIXELS,
    TileKey,
};
use crate::core::math::{Within, smoothstep};
use crate::core::units::{Celsius, Degrees, Meters, SquareKm};
use crate::systems::area::scene::{ModuleNode, SceneFolder, SceneNode};
use crate::systems::area::terrain::TerrainId;
use crate::systems::area::{AreaDef, AreaModule, ClimateDef};
use crate::systems::liquid::LiquidId;
use crate::systems::population::{Lives, PopulationId};

pub type LandId = ContentId<LandDef>;

/// A recipe for the land of the areas that name it, each with a seed of its own: how the land
/// lies where an area's own ground says nothing finer, what generating it writes at `level` of
/// the area's ground, the same every time for the same recipe and seed.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandDef {
    /// The level of an area's ground the land is written at: its samples lie 2^level half metres
    /// apart, and the levels below it are made from it.
    pub level: u8,
    pub relief: LandRelief,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sea: Option<Sea>,
    pub wear: Wear,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rivers: Option<Rivers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lakes: Option<Lakes>,
    pub climate: LandClimate,
    /// Which terrain lies where: on each sample the terrain of the first rule that holds there,
    /// or of the last rule where none does.
    pub grounds: Vec<GroundRule>,
    #[serde(default)]
    pub fray: Fray,
    /// The wonders past what weather makes that the land holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wonders: Vec<Wonder>,
    /// How far out from the ground the area holds at finer levels the generated land blends into
    /// it.
    pub blend: Meters,
    /// What lives on the land: generating it lays each over the whole area, wherever the ground it
    /// lives on lies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub populations: Vec<PopulationId>,
}

/// The folder of an area's scene that holds what generating its land lays there, replaced each
/// time it is generated.
pub const LAND_FOLDER: &str = "Of the land";

/// How the land rises: its lowlands, and the ranges standing over them.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandRelief {
    /// How high the lowlands lie over the sea, or over ground level where there is no sea.
    pub lowlands: Meters,
    /// How far the land rolls above and below the lowlands, and how high the hills rise away from
    /// the ranges.
    pub rolling: Meters,
    /// How far across the lowlands' swells run.
    pub swells: Meters,
    /// The share of the land the ranges stand on, 0 to 1.
    pub ranges: f32,
    /// How far apart the ranges run.
    pub apart: Meters,
    /// How high the ranges' peaks rise over the lowlands.
    pub peaks: Meters,
    /// How far apart the ridges within a range run.
    pub ridges: Meters,
    /// How far the land's shapes wander from straight lines and round blobs, in swirls as wide as
    /// the ranges lie apart.
    pub warp: Meters,
}

/// The sea round the land.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sea {
    pub liquid: LiquidId,
    /// The share of the area the sea covers, 0 to 1.
    pub share: f32,
    /// The height of the sea's surface.
    pub level: Meters,
    /// How deep the sea lies off its coasts.
    pub depth: Meters,
    /// How far across the land masses between the seas run.
    pub lands: Meters,
    /// The small islands scattered over the sea, none where it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub islands: Option<Islands>,
    /// How far in from the area's edges the sea holds every edge, so the land ends on open liquid
    /// all round, its coast as ragged as any other: none leaves the edges to the land's shapes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges: Option<Meters>,
}

/// Small islands scattered over the sea, thickest off the coasts, as archipelagos lie.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Islands {
    /// How far across the islands run.
    pub across: Meters,
    /// How thickly they lie, 0 none to 1 as thick as the land masses lie themselves.
    pub scatter: f32,
}

/// How weather wears the land.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wear {
    /// How many raindrops run down the land for each of its samples.
    pub rain: f32,
    /// The steepest loose ground rests at: frost brings down any slope steeper.
    pub rest: Degrees,
}

/// The rivers the rain gathers into. A river's liquid runs deeper, and its valley cuts deeper, by
/// its depth and its cut where it starts for every power of e by which the land it drains passes
/// the land it starts from.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rivers {
    pub liquid: LiquidId,
    /// How much land a river drains where it starts.
    pub gathers: SquareKm,
    /// How deep its liquid runs where it starts.
    pub depth: Meters,
    /// How deep it cuts into the land where it starts.
    pub cuts: Meters,
    /// The deepest canyon a river cuts.
    pub deepest: Meters,
    /// The shoals in its bed, none where it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoals: Option<Shoals>,
}

/// The lakes the land's hollows hold.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lakes {
    pub liquid: LiquidId,
    /// How deep a hollow must be to hold a lake.
    pub deeper_than: Meters,
    /// The shoals in their beds, none where they have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoals: Option<Shoals>,
}

/// Banks a liquid's bed rises to under its surface, here and there: made finer, each breaks up
/// into islets and the shallows and straits between them.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shoals {
    /// How far across the stretches they gather in run.
    pub across: Meters,
    /// The share of the liquid's samples they lie on.
    pub share: f32,
    /// How far over its bed a shoal rises at the most, and how far under the liquid's surface its
    /// top lies at the most.
    pub rise: Meters,
}

impl Shoals {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/across"), self.across.0, 1.0, "m");
        cx.range(
            format!("{pointer}/share"),
            self.share,
            0.0,
            1.0,
            "of the liquid",
        );
        cx.at_least(format!("{pointer}/rise"), self.rise.0, 0.0, "m");
    }
}

/// How warm and how wet the land lies.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandClimate {
    pub warmth: Warmth,
    /// How far inland the sea's damp reaches.
    pub damp: Meters,
    /// How high over the sea land must rise to keep the sea's damp out as well as twice its own
    /// breadth of lowland would: ranges cast rain shadows, the land behind them dry. None casts
    /// no shadow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Meters>,
    /// How much land must drain through a place for it to lie soaked: less lies wet by the square
    /// root of its share of it.
    pub soaks: SquareKm,
    /// How far the climate swings warmer and colder, wetter and drier, across the land, in
    /// stretches as wide as `across`, so its warmth and its damp never lie in straight bands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swings: Option<Swings>,
    /// Stretches of the land lying warmer or colder, wetter or drier, than the rest of the
    /// climate has them, as magic would hold them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oddities: Vec<Oddity>,
}

/// How far the climate swings either way across the land: up to `warmth` warmer or colder and
/// `wetness` wetter or drier, in stretches `across` wide.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Swings {
    pub warmth: Celsius,
    pub wetness: f32,
    pub across: Meters,
}

/// Stretches of the land, as much of it as `share` of the area, each somewhere between the sizes
/// of `across`, lying warmer by `warmth` and wetter by `wetness` than the climate has them there,
/// fading to the climate's own over their edges.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Oddity {
    pub share: f32,
    pub across: Sizes,
    pub warmth: Celsius,
    pub wetness: f32,
}

/// How warm the area lies at the sea's level, or at ground level where there is no sea, at each of
/// its corners, the north where its ground's y is least and the west where its x is: between
/// them, it lies as warm as the corners round it, the nearer the warmer it is.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Warmth {
    pub north_west: Celsius,
    pub north_east: Celsius,
    pub south_west: Celsius,
    pub south_east: Celsius,
}

impl Warmth {
    /// How warm it lies at the sea's level `east` of the way from the west edge to the east, and
    /// `south` of the way from the north edge to the south, each 0 to 1.
    fn at(self, east: f64, south: f64) -> f64 {
        let along = |west: Celsius, east_edge: Celsius| {
            f64::from(west.0) + (f64::from(east_edge.0) - f64::from(west.0)) * east
        };
        let (north, southern) = (
            along(self.north_west, self.north_east),
            along(self.south_west, self.south_east),
        );
        north + (southern - north) * south
    }
}

/// Where a terrain lies: every sample it lies on holds to every bound it gives.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundRule {
    pub terrain: TerrainId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmth: Option<Within<Celsius>>,
    /// How wet the land lies, 0 dry to 1 soaked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wetness: Option<Within<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<Within<Meters>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope: Option<Within<Degrees>>,
    /// Whether it lies only under liquid, or only out of it; anywhere without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_liquid: Option<bool>,
}

/// How far the borders between terrains wander from where the rules draw them, as weather and soil
/// wander them: each measure a rule bounds is moved by up to its wander, in patches `reach` across.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fray {
    pub reach: Meters,
    #[serde(default)]
    pub warmth: Celsius,
    #[serde(default)]
    pub wetness: f32,
    #[serde(default)]
    pub height: Meters,
    #[serde(default)]
    pub slope: Degrees,
}

impl ContentFile for LandDef {
    const TABLE: &'static str = "land";

    fn fresh(near: &Nearby) -> Result<LandDef, String> {
        Ok(LandDef {
            level: 6,
            relief: LandRelief {
                lowlands: Meters(200.0),
                rolling: Meters(150.0),
                swells: Meters(9000.0),
                ranges: 0.3,
                apart: Meters(25_000.0),
                peaks: Meters(2500.0),
                ridges: Meters(8000.0),
                warp: Meters(3000.0),
            },
            sea: None,
            wear: Wear {
                rain: 0.5,
                rest: Degrees(38.0),
            },
            rivers: None,
            lakes: None,
            climate: LandClimate {
                warmth: Warmth {
                    north_west: Celsius(10.0),
                    north_east: Celsius(10.0),
                    south_west: Celsius(10.0),
                    south_east: Celsius(10.0),
                },
                damp: Meters(50_000.0),
                shadow: None,
                soaks: SquareKm(100.0),
                swings: None,
                oddities: Vec::new(),
            },
            grounds: vec![GroundRule {
                terrain: near.file()?,
                warmth: None,
                wetness: None,
                height: None,
                slope: None,
                under_liquid: None,
            }],
            fray: Fray::default(),
            wonders: Vec::new(),
            blend: Meters(500.0),
            populations: Vec::new(),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        let top = GroundSize {
            width: MAX_SIDE,
            height: MAX_SIDE,
        }
        .top();
        cx.range("/level", self.level, 0, top, "levels of a ground");
        cx.range(
            "/relief/ranges",
            self.relief.ranges,
            0.0,
            1.0,
            "of the land",
        );
        cx.at_least("/relief/ridges", self.relief.ridges.0, 1.0, "m");
        cx.at_least("/relief/apart", self.relief.apart.0, 1.0, "m");
        cx.at_least("/relief/swells", self.relief.swells.0, 1.0, "m");
        cx.at_least("/relief/warp", self.relief.warp.0, 0.0, "m");
        cx.at_least("/relief/rolling", self.relief.rolling.0, 0.0, "m");
        if let Some(sea) = &self.sea {
            cx.range("/sea/share", sea.share, 0.0, 1.0, "of the area");
            cx.at_least("/sea/depth", sea.depth.0, 0.0, "m");
            cx.at_least("/sea/lands", sea.lands.0, 1.0, "m");
            if let Some(edges) = sea.edges {
                cx.at_least("/sea/edges", edges.0, 0.0, "m");
            }
            if let Some(islands) = &sea.islands {
                cx.at_least("/sea/islands/across", islands.across.0, 1.0, "m");
                cx.range(
                    "/sea/islands/scatter",
                    islands.scatter,
                    0.0,
                    1.0,
                    "of the land's",
                );
            }
        }
        for (index, population) in self.populations.iter().enumerate() {
            if self.populations[..index].contains(population) {
                cx.error(
                    format!("/populations/{index}"),
                    "listed twice",
                    "the same population on two lines",
                    "each population once",
                );
            }
        }
        cx.at_least("/wear/rain", self.wear.rain, 0.0, "drops a sample");
        cx.range("/wear/rest", self.wear.rest.0, 1.0, 89.0, "°");
        if let Some(rivers) = &self.rivers {
            cx.at_least(
                "/rivers/gathers",
                rivers.gathers.0,
                f32::MIN_POSITIVE,
                "km²",
            );
            cx.at_least("/rivers/depth", rivers.depth.0, 0.0, "m");
            cx.at_least("/rivers/cuts", rivers.cuts.0, 0.0, "m");
            cx.at_least("/rivers/deepest", rivers.deepest.0, 0.0, "m");
            if let Some(shoals) = &rivers.shoals {
                shoals.check("/rivers/shoals", cx);
            }
        }
        if let Some(lakes) = &self.lakes {
            cx.at_least("/lakes/deeper_than", lakes.deeper_than.0, 0.0, "m");
            if let Some(shoals) = &lakes.shoals {
                shoals.check("/lakes/shoals", cx);
            }
        }
        cx.at_least("/climate/damp", self.climate.damp.0, 1.0, "m");
        if let Some(shadow) = self.climate.shadow {
            cx.at_least("/climate/shadow", shadow.0, 1.0, "m");
        }
        cx.at_least(
            "/climate/soaks",
            self.climate.soaks.0,
            f32::MIN_POSITIVE,
            "km²",
        );
        cx.at_least("/fray/reach", self.fray.reach.0, 0.0, "m");
        cx.at_least("/blend", self.blend.0, 0.0, "m");
        for (index, wonder) in self.wonders.iter().enumerate() {
            let pointer = format!("/wonders/{index}");
            cx.range(
                format!("{pointer}/share"),
                wonder.share,
                0.0,
                1.0,
                "of the land",
            );
            wonder.across.check(&format!("{pointer}/across"), cx);
            if let Some(aura) = &wonder.climate {
                cx.at_least(format!("{pointer}/climate/reach"), aura.reach.0, 1.0, "m");
            }
        }
        if let Some(swings) = &self.climate.swings {
            cx.at_least("/climate/swings/across", swings.across.0, 1.0, "m");
        }
        for (index, oddity) in self.climate.oddities.iter().enumerate() {
            let pointer = format!("/climate/oddities/{index}");
            cx.range(
                format!("{pointer}/share"),
                oddity.share,
                0.0,
                1.0,
                "of the area",
            );
            oddity.across.check(&format!("{pointer}/across"), cx);
        }
        if self.grounds.is_empty() {
            cx.error("/grounds", "empty", "no rules", "at least one rule");
        }
    }
}

/// The recipe an area's land is generated from, and the seed that makes this land of it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaLand {
    pub recipe: LandId,
    pub seed: u32,
}

/// A recipe as generated from one seed.
#[derive(Clone, Copy)]
struct SeededLand<'a> {
    recipe: &'a LandDef,
    seed: u32,
}

impl std::ops::Deref for SeededLand<'_> {
    type Target = LandDef;

    fn deref(&self) -> &LandDef {
        self.recipe
    }
}

/// The land an area names, read and ready to generate: its recipe, the seed that makes this land
/// of it, and the air of the area's climate.
pub struct NamedLand {
    pub recipe: LandDef,
    pub seed: u32,
    pub air: Option<Air>,
}

/// Why the land an area names can't be generated, and the file to open to mend it, where one is
/// at fault.
#[derive(Clone, Debug, PartialEq)]
pub struct LandRefused {
    pub why: String,
    pub file: Option<String>,
}

/// The stages generating a land goes through, in order: one may stop it before the next begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandStage {
    /// Raising the ground's shape from the recipe's noise.
    Ground,
    /// Raising its wonders: its peaks, its cliffs, its oddities.
    Wonders,
    /// Wearing it by rain and frost.
    Wear,
    /// Blending it into the ground the area keeps.
    Blend,
    /// Laying its liquids: its seas, lakes and rivers, and their shoals.
    Liquids,
    /// Laying its terrains, its rain and its warmth.
    Grounds,
    /// Writing all of it into the area, with what lives on it.
    Lay,
}

impl LandStage {
    pub const ALL: [LandStage; 7] = [
        LandStage::Ground,
        LandStage::Wonders,
        LandStage::Wear,
        LandStage::Blend,
        LandStage::Liquids,
        LandStage::Grounds,
        LandStage::Lay,
    ];
}

impl NamedLand {
    /// The land `area` names, as `reader` reads its recipe and its climate: refused, with the file
    /// at fault, for an area that names none or a recipe or climate that doesn't read.
    pub fn of(reader: &FolderReader, area: &AreaDef) -> Result<NamedLand, LandRefused> {
        let land = area.land.ok_or_else(|| LandRefused {
            why: "the area names no land to generate".to_owned(),
            file: None,
        })?;
        let read = |id_path: Option<&str>, what: &str| {
            id_path.map(str::to_owned).ok_or_else(|| LandRefused {
                why: format!("the area's {what} is no file"),
                file: None,
            })
        };
        let recipe_path = read(reader.path_of(land.recipe), "land recipe")?;
        let recipe: LandDef = reader.read(&recipe_path).map_err(|errors| LandRefused {
            why: format!("{recipe_path} does not read as a land: {errors:?}"),
            file: Some(recipe_path.clone()),
        })?;
        let climate_path = read(reader.path_of(area.climate), "climate")?;
        let climate: ClimateDef = reader.read(&climate_path).map_err(|errors| LandRefused {
            why: format!("{climate_path} does not read as a climate: {errors:?}"),
            file: Some(climate_path.clone()),
        })?;
        Ok(NamedLand {
            recipe,
            seed: land.seed,
            air: climate.air,
        })
    }

    /// Generates the land over `area`, telling `stage` each stage as it begins: one it breaks at
    /// stops the land there, `area` as it was.
    pub fn generate(
        &self,
        area: &mut AreaDef,
        stage: &mut dyn FnMut(LandStage) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        generate(&self.recipe, self.seed, self.air, area, stage)
    }
}

/// The tiles of `area`'s heights that generating `recipe` over it keeps as they are: those finer
/// than the level the recipe raises at.
pub fn kept_tiles(area: &AreaDef, recipe: &LandDef) -> Vec<TileKey> {
    let level = recipe.level.min(area.heights.top());
    area.heights
        .sources()
        .into_iter()
        .filter(|key| key.level < level)
        .collect()
}

/// Generates over `area` the land it names, as `reader` reads the recipe and the area's climate:
/// none for an area that names no land.
pub fn generate_named(reader: &FolderReader, area: &mut AreaDef) -> Result<(), LandRefused> {
    let named = NamedLand::of(reader, area)?;
    let _ = named.generate(area, &mut |_| ControlFlow::Continue(()));
    Ok(())
}

/// Generates the land `recipe` makes of `seed` over `area`: writes the land's heights, terrains,
/// liquids and which liquid lies where at the land's level wherever no finer level of the area's
/// ground says what lies there, blends it into what the finer levels say over the land's `blend`,
/// and names every terrain and liquid it lays in the area, how much of a downpour falls where and
/// how warm the air lies there at height zero, colder up high by the lapse of `air`, the area's,
/// if it tells one. Its heights are held within the area's relief.
pub fn generate(
    recipe: &LandDef,
    seed: u32,
    air: Option<Air>,
    area: &mut AreaDef,
    stage: &mut dyn FnMut(LandStage) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let land = &SeededLand { recipe, seed };
    let level = land.level.min(area.heights.top());
    let spacing = TileKey::spacing(level).0;
    let (samples_x, samples_y) = area.heights.samples();
    let at_level = |samples: u32| ((samples - 1 + (1 << level) - 1) >> level) as usize + 1;
    let (columns, rows) = (at_level(samples_x), at_level(samples_y));

    stage(LandStage::Ground)?;
    let kept = Kept::of(area, level, columns, rows, land.blend.0);
    let mut heights = raise::raised(land, columns, rows, spacing);
    stage(LandStage::Wonders)?;
    let wonders = wonder::raise(&mut heights, land, land.sea.map_or(0.0, |sea| sea.level.0));
    stage(LandStage::Wear)?;
    wear::by_rain(&mut heights, land);
    wear::by_frost(&mut heights, land.wear.rest, &wonders.held);
    stage(LandStage::Blend)?;
    kept.blend(&mut heights, land.blend.0);
    let relief = area.relief;
    for height in &mut heights.values {
        *height = relief.clamp(Meters(*height)).0;
    }
    stage(LandStage::Liquids)?;
    let roughened = f64::from(relief.detail) / 1000.0;
    let liquids = liquid::lay(&mut heights, land, &kept, roughened);
    let lapse = air.map_or(0.0, |air| f64::from(air.lapse.0));
    liquid::shoal(&mut heights, &liquids, land, &kept);
    stage(LandStage::Grounds)?;
    let grounds = ground::lay(&heights, &liquids, land, &wonders, lapse, &kept);
    stage(LandStage::Lay)?;

    let terrains: Vec<u8> = land
        .grounds
        .iter()
        .map(|rule| index_in(&mut area.terrains, rule.terrain))
        .collect();
    let named = liquid::Which::ALL
        .map(|which| liquid::id_of(land, which).map(|liquid| index_in(&mut area.liquids, liquid)));
    let wets = named.iter().any(Option::is_some) || !area.liquid.is_dry();
    let laid: Vec<Sample> = (0..columns * rows)
        .into_par_iter()
        .map(|at| match (grounds[at].laid, liquids.at(at)) {
            (ground::Laid::Rule(rule), liquid) => Sample {
                ground: Meters(heights.values[at]),
                terrain: Some(terrains[rule]),
                liquid,
            },
            (ground::Laid::Kept(terrain), liquid) => Sample {
                ground: Meters(heights.values[at]),
                terrain: Some(terrain),
                liquid,
            },
        })
        .collect();
    let index = |x: u32, y: u32| y as usize * columns + x as usize;
    area.heights.put_level(level, |x, y| {
        Some(GroundHeight::of(relief.clamp(laid[index(x, y)].ground)))
    });
    area.paint
        .put_level(level, |x, y| laid[index(x, y)].terrain);
    area.rain.put_level(level, |x, y| {
        Some(RainShare::of(f64::from(grounds[index(x, y)].rain)))
    });
    area.warmth.put_level(level, |x, y| {
        Some(AirWarmth::of(grounds[index(x, y)].warmth))
    });
    lay_life(recipe, area);
    if !wets {
        return ControlFlow::Continue(());
    }
    area.liquid
        .put_level(level, |x, y| match laid[index(x, y)].liquid {
            Some((surface, _)) => Some(LiquidLevel::of(relief.clamp(Meters(surface)))),
            None => Some(LiquidLevel::DRY),
        });
    // A sample's liquid lies over the four pixels it is a corner of, so a pixel takes the liquid
    // of its corners: the one standing highest, which runs onto the others. A pixel no liquid
    // lies on names the liquid nearest it: the grid keeps what a pixel said where nothing is
    // said of it, an earlier generation's liquid too, and a name's edge frays as it is made finer, so
    // it is laid as far from either liquid as it can lie.
    let over_pixels = (0..columns * rows)
        .into_par_iter()
        .map(|at| {
            let (x, y) = (at % columns, at / columns);
            let (right, down) = ((x + 1).min(columns - 1), (y + 1).min(rows - 1));
            [(x, y), (right, y), (x, down), (right, down)]
                .into_iter()
                .filter_map(|(x, y)| laid[y * columns + x].liquid)
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .and_then(|(_, which)| named[which as usize])
        })
        .collect();
    let nearest = nearest(columns, rows, over_pixels);
    area.liquid_map
        .put_level(level, |x, y| nearest[index(x, y)]);
    ControlFlow::Continue(())
}

/// Lays what lives on the land over the whole of `area`, in the folder of its scene generating
/// keeps for it, in place of what the generation before laid there.
fn lay_life(recipe: &LandDef, area: &mut AreaDef) {
    let scene = Arc::make_mut(&mut area.scene);
    scene.retain(|node| !matches!(node, SceneNode::Folder(folder) if folder.label == LAND_FOLDER));
    if recipe.populations.is_empty() {
        return;
    }
    scene.push(SceneNode::Folder(SceneFolder {
        label: LAND_FOLDER.to_owned(),
        hidden: false,
        locked: false,
        children: recipe
            .populations
            .iter()
            .map(|&population| {
                SceneNode::module(ModuleNode::new(AreaModule::Population(Lives::Everywhere {
                    population,
                })))
            })
            .collect(),
    }));
}

/// What the land lays on one sample of its level: the ground's height, its terrain where it lays
/// one, and the liquid over it with which liquid that is.
struct Sample {
    ground: Meters,
    terrain: Option<u8>,
    liquid: Option<(f64, liquid::Which)>,
}

/// A round stretch of the land lying warmer by `warmth` and wetter by `wetness` than its climate
/// has it, `radius` round `middle`, in metres from the land's first sample.
#[derive(Clone, Copy)]
struct Spot {
    middle: [f64; 2],
    radius: f64,
    warmth: f64,
    wetness: f64,
}

/// The values of a level over the land, row by row, `spacing` metres apart.
struct Field {
    columns: usize,
    rows: usize,
    spacing: f64,
    values: Vec<f64>,
}

impl Field {
    /// The field whose value at sample `at` is `value(at, place)`, the place in metres from its
    /// first sample.
    fn new(
        columns: usize,
        rows: usize,
        spacing: f64,
        value: impl Fn(usize, [f64; 2]) -> f64 + Sync,
    ) -> Field {
        let values = (0..columns * rows)
            .into_par_iter()
            .map(|at| {
                let (column, row) = (at % columns, at / columns);
                value(at, [column as f64 * spacing, row as f64 * spacing])
            })
            .collect();
        Field {
            columns,
            rows,
            spacing,
            values,
        }
    }

    fn len(&self) -> usize {
        self.values.len()
    }

    /// The eight samples round `at`, within the land.
    fn neighbours(&self, at: usize) -> impl Iterator<Item = usize> + use<> {
        neighbours(self.columns, self.rows, at)
    }

    /// The two samples that lie beside both `at` and `to`, which touch at a corner; none where
    /// they lie beside one another along a row or a column.
    fn corners(&self, at: usize, to: usize) -> Option<[usize; 2]> {
        let (column, row) = (at % self.columns, at / self.columns);
        let (to_column, to_row) = (to % self.columns, to / self.columns);
        (column != to_column && row != to_row).then_some([
            row * self.columns + to_column,
            to_row * self.columns + column,
        ])
    }

    fn on_edge(&self, at: usize) -> bool {
        let (column, row) = (at % self.columns, at / self.columns);
        column == 0 || row == 0 || column == self.columns - 1 || row == self.rows - 1
    }

    /// The slope at `at`, in degrees.
    fn slope(&self, at: usize) -> f64 {
        let (column, row) = (at % self.columns, at / self.columns);
        let value = |column: usize, row: usize| {
            self.values[row.min(self.rows - 1) * self.columns + column.min(self.columns - 1)]
        };
        let across =
            (value(column + 1, row) - value(column.saturating_sub(1), row)) / (2.0 * self.spacing);
        let down =
            (value(column, row + 1) - value(column, row.saturating_sub(1))) / (2.0 * self.spacing);
        across.hypot(down).atan().to_degrees()
    }
}

/// The ground of the area that levels finer than the land's say: for the samples of the land's
/// level lying on it, the height it says there and the surface of the liquid it keeps over it;
/// and for the samples the land blends into it over, where it ends nearest each. That point is of
/// the kept ground itself, not of the land's level, which may sample the floor of ground whose
/// edges stand high, or none of it; and where liquid stands there the land meets its surface, so
/// it holds that liquid where the kept ground ends.
struct Kept {
    heights: Vec<Option<f64>>,
    liquid: Vec<Option<f64>>,
    nearest: Vec<Option<KeptEdge>>,
}

/// Where the ground an area keeps ends nearest a sample of the land: how far `away`, how high it
/// `stands` there, its liquid's surface where liquid stands on it, and the `terrain` it is painted
/// with there, where it is painted.
#[derive(Clone, Copy)]
struct KeptEdge {
    away: f64,
    stands: f64,
    terrain: Option<u8>,
}

impl Kept {
    /// What `area` keeps of the `columns` by `rows` samples of `level`, and of those within
    /// `reach` metres of what it keeps.
    fn of(area: &AreaDef, level: u8, columns: usize, rows: usize, reach: f64) -> Kept {
        let mut heights = vec![None; columns * rows];
        let mut liquid = vec![None; columns * rows];
        let mut nearest: Vec<Option<KeptEdge>> = vec![None; columns * rows];
        for key in area.heights.sources() {
            if key.level >= level {
                continue;
            }
            let shift = level - key.level;
            let first = |tile: u32| (tile * TILE_PIXELS).div_ceil(1 << shift) as usize;
            let last = |tile: u32| (((tile + 1) * TILE_PIXELS) >> shift) as usize;
            for row in first(key.row)..=last(key.row).min(rows - 1) {
                for column in first(key.column)..=last(key.column).min(columns - 1) {
                    let (x, y) = (column as u32, row as u32);
                    let Some(said) = area.heights.said_finer(level, x, y) else {
                        continue;
                    };
                    let said = said.meters().0;
                    heights[row * columns + column] = Some(said);
                    liquid[row * columns + column] = area
                        .liquid
                        .said_finer(level, x, y)
                        .and_then(LiquidLevel::height)
                        .map(|surface| surface.0)
                        .filter(|surface| *surface > said);
                }
            }

            let spacing = TileKey::spacing(key.level).0;
            let low = (key.column * TILE_PIXELS, key.row * TILE_PIXELS);
            let high = (low.0 + TILE_PIXELS, low.1 + TILE_PIXELS);
            let out = (reach / spacing).ceil() as u32;
            let from = |low: u32| (low.saturating_sub(out) >> shift) as usize;
            let to =
                |high: u32, samples: usize| (((high + out) >> shift) as usize).min(samples - 1);
            for row in from(low.1)..=to(high.1, rows) {
                for column in from(low.0)..=to(high.0, columns) {
                    let (x, y) = ((column as u32) << shift, (row as u32) << shift);
                    let on = (x.clamp(low.0, high.0), y.clamp(low.1, high.1));
                    let away =
                        f64::from(x.abs_diff(on.0)).hypot(f64::from(y.abs_diff(on.1))) * spacing;
                    let at = row * columns + column;
                    if away >= reach || nearest[at].is_some_and(|nearer| nearer.away <= away) {
                        continue;
                    }
                    if let Some(said) = area.heights.said_at(key.level, on.0, on.1) {
                        let surface = area.liquid.said_at(key.level, on.0, on.1);
                        let surface = surface.and_then(LiquidLevel::height);
                        let stands = surface
                            .map_or(said.meters().0, |surface| surface.0.max(said.meters().0));
                        let pixel = (on.0.min(high.0 - 1), on.1.min(high.1 - 1));
                        nearest[at] = Some(KeptEdge {
                            away,
                            stands,
                            terrain: area.paint.said_at(key.level, pixel.0, pixel.1),
                        });
                    }
                }
            }
        }
        Kept {
            heights,
            liquid,
            nearest,
        }
    }

    fn holds(&self, at: usize) -> bool {
        self.heights[at].is_some()
    }

    /// Whether the area's kept ground shapes the sample: it keeps it, or the land blends into
    /// it there.
    fn shapes(&self, at: usize) -> bool {
        self.holds(at) || self.nearest[at].is_some()
    }

    /// Whether the area keeps liquid over the sample, which takes in whatever runs into it.
    fn wet(&self, at: usize) -> bool {
        self.liquid[at].is_some()
    }

    /// The surface of the liquid the area keeps over the sample, none where it keeps none.
    fn liquid(&self, at: usize) -> Option<f64> {
        self.liquid[at]
    }

    /// The terrain the kept ground is painted with where it ends nearest the sample, and how far
    /// away that is; none for a sample that is kept, or lies further than the blend from all
    /// that is.
    fn terrain(&self, at: usize) -> Option<(f64, u8)> {
        let edge = self.nearest[at].filter(|_| !self.holds(at))?;
        Some((edge.away, edge.terrain?))
    }

    /// Blends `land` into the kept ground over `blend` metres out from it: a kept sample takes
    /// the height it keeps, and the land beside it the height kept where the kept ground ends
    /// nearest it, rising to its own height over the blend. It is the land as weather left it
    /// that is blended: worn afterwards, the land would wear away from the ground it was to meet.
    fn blend(&self, land: &mut Field, blend: f64) {
        for (at, value) in land.values.iter_mut().enumerate() {
            if let Some(kept) = self.heights[at] {
                *value = kept;
            } else if let Some(edge) = self.nearest[at] {
                let share = f64::from(smoothstep(0.0, blend as f32, edge.away as f32));
                *value = edge.stands + (*value - edge.stands) * share;
            }
        }
    }
}

/// For each sample of a level `columns` by `rows`, what `held` holds at the sample nearest it that
/// holds anything, by the eight steps round each; nothing where no sample holds anything.
fn nearest<T: Copy>(columns: usize, rows: usize, mut held: Vec<Option<T>>) -> Vec<Option<T>> {
    let mut frontier: Vec<usize> = (0..held.len()).filter(|&at| held[at].is_some()).collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for at in frontier {
            let value = held[at];
            for beside in neighbours(columns, rows, at) {
                if held[beside].is_none() {
                    held[beside] = value;
                    next.push(beside);
                }
            }
        }
        frontier = next;
    }
    held
}

/// The eight samples round `at` of a level `columns` by `rows`, within it.
fn neighbours(columns: usize, rows: usize, at: usize) -> impl Iterator<Item = usize> + use<> {
    let (column, row) = (at % columns, at / columns);
    let (left, right) = (column > 0, column + 1 < columns);
    let (up, down) = (row > 0, row + 1 < rows);
    [
        (up && left, at.wrapping_sub(columns + 1)),
        (up, at.wrapping_sub(columns)),
        (up && right, at.wrapping_sub(columns).wrapping_add(1)),
        (left, at.wrapping_sub(1)),
        (right, at + 1),
        (down && left, (at + columns).wrapping_sub(1)),
        (down, at + columns),
        (down && right, at + columns + 1),
    ]
    .into_iter()
    .filter_map(|(inside, beside)| inside.then_some(beside))
}

/// How far, in samples, each sample of a level `columns` by `rows` lies from the nearest one that
/// `from` holds for, by the eight steps round each, a step onto a sample counting `through` of it
/// times as far: farther than the level reaches where it holds for none.
fn distances_through(
    columns: usize,
    rows: usize,
    from: impl Fn(usize) -> bool,
    through: impl Fn(usize) -> f64,
) -> Vec<f64> {
    let far = (columns + rows) as f64 * 2.0;
    let mut away: Vec<f64> = (0..columns * rows)
        .map(|at| if from(at) { 0.0 } else { far })
        .collect();
    let relax = |away: &mut Vec<f64>, at: usize, steps: &[(i64, i64)]| {
        let (column, row) = ((at % columns) as i64, (at / columns) as i64);
        let weight = through(at);
        for &(dx, dy) in steps {
            let (x, y) = (column + dx, row + dy);
            if x < 0 || y < 0 || x >= columns as i64 || y >= rows as i64 {
                continue;
            }
            let step = if dx != 0 && dy != 0 {
                std::f64::consts::SQRT_2
            } else {
                1.0
            };
            let reached = away[y as usize * columns + x as usize] + step * weight;
            if reached < away[at] {
                away[at] = reached;
            }
        }
    };
    for _ in 0..DISTANCE_SWEEPS {
        for at in 0..columns * rows {
            relax(&mut away, at, &[(-1, 0), (-1, -1), (0, -1), (1, -1)]);
        }
        for at in (0..columns * rows).rev() {
            relax(&mut away, at, &[(1, 0), (1, 1), (0, 1), (-1, 1)]);
        }
    }
    away
}

/// How many times distances sweep the level each way: once finds every straight way, and more
/// find the ways that wind round what is costly to cross.
const DISTANCE_SWEEPS: usize = 2;

/// The place of `id` in `list`, added at its end where it isn't there yet.
fn index_in<T: PartialEq + Copy>(list: &mut Vec<T>, id: T) -> u8 {
    let place = list
        .iter()
        .position(|listed| *listed == id)
        .unwrap_or_else(|| {
            list.push(id);
            list.len() - 1
        });
    u8::try_from(place).expect("an area names at most 255 terrains and 255 liquids")
}
