pub mod automatic;
pub mod carve;
pub mod character_select;
pub mod climbs;
pub mod fog;
pub mod ground_sound;
pub mod group;
pub mod heavens;
pub mod in_hand;
pub mod laid;
pub mod life;
pub mod lighting;
pub mod made_terrain;
pub mod material;
pub mod meant;
pub mod module;
pub mod numbered;
pub mod object;
pub mod place;
pub mod practice;
pub mod prop;
pub mod query;
pub mod rain;
pub mod recheck;
pub mod render;
pub mod scene;
pub mod scenery;
pub mod script;
pub mod shown_weather;
pub mod sky;
pub mod snap;
pub mod soundscape;
pub mod spawned;
pub mod stages;
pub mod stand;
pub mod steps;
pub mod storey;
pub mod terrain;
pub mod thing;
mod told;
pub mod transition;
pub mod vfx;
pub mod walk;
pub mod warp;
pub mod weather;

pub use character_select::{CharacterPlace, CharacterPlaceIndex, Overlook};
pub use fog::{FogBank, FogShafts, LaidFog};
pub use group::{CopyKey, Flattened, GroupCopy, GroupDef, GroupId};

pub use climbs::{ClimbStep, FoundWay, Goer};
pub use in_hand::InHand;
pub use life::{Life, LifeGround, LifeKind, LifeRound, LifeShare, LifeWaves};
pub use lighting::{AreaLight, PointLightDef};
pub use made_terrain::{MadeGround, MadeTerrain};
pub use module::{AreaModule, AreaModuleKind, LaidModule, Resident, SafeGround};
pub use numbered::Numbered;
pub use object::{AreaObject, ObjectDef, ObjectShape};
pub use place::{AreaPlace, PlaceFog, ShowsName};
pub use prop::{
    Footprint, PropDef, PropId, PropPlacement, PropStance, Scatter, SizeRange, StrewClearing,
    Strewn,
};
pub use scene::SceneNode;
pub use script::{AREA_RUNNER, OBJECT_RUNNER, PLACED_RUNNERS, Place, Started, Warps};
pub use snap::SnapSurfaces;
pub use soundscape::{LaidSoundscape, SoundLoop};
pub use storey::{AreaBuilding, AreaClimb, ReachEnd, Storeys};

use self::carve::Carvings;
pub use terrain::{TerrainDef, TerrainId};
pub use thing::{StandsOn, Thing};
pub use walk::{AreaWalk, WalkLayer, WalkQuestion, WalkReach, WalksHeld};
pub use weather::{
    ClimateRegion, DayCycle, FallSound, Lightning, MAX_RAIN_SHELLS, NextSpell, Rainfall,
    RegionClimate, Snowfall, Spell, SpellBounds, SpellCourse, SpellLength, TimeOfDay,
    TimeOfDayName, Weather, WeatherDef, WeatherId, WeatherRegion, Wind,
};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use bevy_app::App;
use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::world::World;
use bevy_math::{Vec3, Vec3Swizzles};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};

use self::recheck::{AreasRechecked, Rechecked};
use crate::core::aged::AgedHold;
use crate::core::audio::playback::SfxId;
use crate::core::carve::Opening;
use crate::core::chunk::{CHUNK_SIDE, Chunk};
use crate::core::content::ErrorPlace;
use crate::core::content::{AssetKind, GameText, NameForms};
use crate::core::content::{
    Bundle, Content, ContentFile, ContentId, ContentProblem, ContentRegistry, FileHash, FileHashes,
    FileShape, FileWriter, LoadStep, Loading, NamedContent, PartSpec, Parts, RowCheck, RowError,
    SchemaMark, fields_file, serial,
};
use crate::core::derived::{self, DerivedKey};
use crate::core::geometry::inside_outline;
use crate::core::ground::{
    Air, FreezingLiquids, GroundGrid, GroundSize, GroundValue, Groundwork, Groundworks,
    Heightfield, KeptGround, LaidGround, LiquidMap, LiquidSurface, MAX_TERRAINS, MIN_SIDE,
    MadeTerrains, PaintMap, RainMap, Relief, SAMPLES_PER_METER, StoodOn, TILE_SIDE, TileAt,
    TileKey, TileVersion, UpperFloor, WarmthMap, frozen_over, painted_over,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::script::Scripts;
use crate::core::spatial::SpatialIndex;
use crate::core::units::{
    CellPos, Celsius, Degrees, GROUND_ORIGIN, GridDims, GroundCell, MeterSize, Meters, Storey,
    StoreyPos,
};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::scenery::expand::SceneryChunk;
use crate::systems::area::sky::SkyTable;
use crate::systems::area::stand::{GrownLately, GrownProp, Stands};
use crate::systems::area_instance::AreaInstanceRules;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::build::Floor;
use crate::systems::build::building::Building;
use crate::systems::build::{
    BuildingId, BuildingOpening, BuildingStorey, BuiltPiece, BuiltPieces, Climb, DoorLeaf, FloorId,
    LaidFault, LaidOn, LaidProp, LaidWork, Lattice, WallId, WallRun,
};
use crate::systems::liquid::{Footing, LiquidDef, LiquidId, MAX_LIQUIDS};
use crate::systems::mount::MountsAllowed;
use crate::systems::movement::field::CELL;
use crate::systems::movement::{Bodies, WalkLimits};
use crate::systems::npc::{NpcDef, NpcId};
use crate::systems::population::{LivesIn, ThickPopulation};
use crate::systems::region::{self, AreaInside, RegionDef, RegionFault, Regions};
use crate::systems::spawner::Stocked;
use crate::systems::way::{Way, WayId};
use automatic::{AutomaticPiece, LaidAutomatic};
use group::{FlattenAt, FlattenError, FlattenedOnto, SceneOf};
use lighting::MAX_LIGHTS;
use practice::{PRACTICE_SIZE, PracticeGround};
use prop::{MAX_PROPS, PropLight};
use scene::{SCENE, SCENE_FILE, scene_file};

pub type AreaId = ContentId<AreaDef>;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate_once::<AreaTag>();
    object::register(app);
    vfx::register(app);
}

pub fn content(registry: &mut ContentRegistry) {
    registry
        .bundle::<PropDef>()
        .called_at::<PropDef>(crate::field!(PropDef, harvest))
        .file::<material::MaterialDef>()
        .file::<TerrainDef>()
        .file::<GroupDef>()
        .bundle::<AreaDef>()
        .named::<AreaDef>()
        .places::<AreaDef>(scene::named_places)
        .file::<WeatherDef>()
        .json_part(scene::json_part(AreaDef::TABLE))
        .judges(LoadStep::Files, prop::check_taken_in)
        .judges(LoadStep::Across, terrain::check_all)
        .judges(LoadStep::Across, vfx::check_plays)
        .judges(LoadStep::Across, terrain::check_pictures)
        .judges(LoadStep::Across, material::check_all)
        .judges(LoadStep::Across, prop::check_pictured)
        .judges(LoadStep::Across, lighting::check_shaders)
        .rests_on::<AreaDef, _>(|content| {
            let settings = content.try_built::<GameSettings>();
            let settings = settings.map(|held| (held.respawn, held.walk_distance_cap));
            (Bodies::of(content), settings)
        })
        .builds_apart(LoadStep::Expand, flatten_all, stand_again)
        .builds_apart(LoadStep::Assemble, build_all, follow_skies)
        .judges(LoadStep::Across, check_inside)
        .judges(LoadStep::Settings, character_select::check_all)
        .judges(LoadStep::Settings, fog::check_all);
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AreaTag {
    pub area: AreaId,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wild;

pub fn wild(world: &World, entity: Entity) -> bool {
    world.get::<Wild>(entity).is_some()
}

pub fn same_area(world: &World, a: Entity, b: Entity) -> bool {
    let area = |entity| world.get::<AreaTag>(entity).map(|tag| tag.area);
    area(a).is_some() && area(a) == area(b)
}

/// How many of a region's widths apart the ground is read at for the weather it runs.
const REGION_READS: f64 = 4.0;
/// Ground can lean no further than upright.
const UPRIGHT: Degrees = Degrees(90.0);
/// Metres a pictured liquid's shore rises for each metre back from the shoreline.
const SHORE_RISE: f64 = 0.15;

/// The ground's heights, its paint, the surface of its liquid and the map of which of its liquids
/// lies where, a tile of each level of each to a file named by the tile's level and place.
pub const HEIGHT: PartSpec = PartSpec::Keyed {
    folder: "height",
    exts: AssetKind::Image.extensions(),
};
pub const PAINT: PartSpec = PartSpec::Keyed {
    folder: "paint",
    exts: AssetKind::Image.extensions(),
};
pub const LIQUID: PartSpec = PartSpec::Keyed {
    folder: "liquid",
    exts: AssetKind::Image.extensions(),
};
pub const LIQUID_MAP: PartSpec = PartSpec::Keyed {
    folder: "liquid_map",
    exts: AssetKind::Image.extensions(),
};
/// The share of the downpour each stretch of the area gets, in tiles at whatever level their maker
/// likes: where the bundle has none, rain falls alike everywhere.
pub const RAIN: PartSpec = PartSpec::Keyed {
    folder: "rain",
    exts: AssetKind::Image.extensions(),
};
/// How warm the air lies at the sea's level over each stretch of the area, in tiles at whatever
/// level their maker likes: where the bundle has none, the area's own warmth holds everywhere.
pub const WARMTH: PartSpec = PartSpec::Keyed {
    folder: "warmth",
    exts: AssetKind::Image.extensions(),
};

/// A place in the world: a stretch of ground painted with terrains, with liquid lying on it, the
/// light it stands in, its weather and how its rain falls over it, and a scene of modules on it.
/// Its scene, the tiles of its heights, paint and liquid, and its rain map are parts of its bundle.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaDef {
    /// What the area is called.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// How wide and how deep the ground is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub size: GroundSize,
    /// The weather the area turns through.
    pub weather: WeatherId,
    /// The light everywhere outdoors.
    pub light: AreaLight,
    /// How warm it is. Nothing freezes and no snow falls where nothing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<Air>,
    /// How steep a slope still walks.
    pub steepest_walk: Degrees,
    /// The kinds of mount that may be ridden here: a rider who comes on another arrives on foot.
    #[schemars(extend("default" = MountsAllowed::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub mounts: MountsAllowed,
    /// What it lies in, for the trail of names its places are read by: another area, or a place
    /// of it, or no other area at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<AreaInside>,
    /// How sharp the area's maps are drawn, in pixels to a metre: sharper maps take longer for a
    /// player's machine to draw, and more room to keep.
    pub map_detail: MapDetail,
    /// Where character select's camera looks from and an account's characters wait, on the area
    /// the game's interface names for it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub overlook: Option<Overlook>,
    /// With it, the area is never shared: it is only ever entered as an instance, a copy of it
    /// that is one party's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<AreaInstanceRules>,
    /// The terrains by the numbers the paint names them by: number 0 is the ground where nothing
    /// is painted. The editor numbers a terrain as it is first painted.
    pub terrains: Numbered<TerrainId>,
    /// The liquids by the numbers the liquid map names them by. The editor numbers a liquid as it
    /// is first laid.
    #[serde(default, skip_serializing_if = "Numbered::is_empty")]
    pub liquids: Numbered<LiquidId>,
    /// How low and how high the ground, or the liquid over it, may lie.
    pub relief: ReliefLimits,
    /// Where its ground leaves out a prop its terrains' stands grow: the one nearest each.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        default,
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub left_out: Vec<Pos<Meters>>,
    /// How ground finer than any tile of it says is made: a smooth copy of the coarser without.
    #[schemars(extend("default" = MadeGround::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub made: MadeGround,
    #[serde(skip)]
    pub scene: Arc<Vec<SceneNode>>,
    #[serde(skip)]
    pub heights: Heightfield,
    #[serde(skip)]
    pub paint: PaintMap,
    #[serde(skip)]
    pub liquid: LiquidSurface,
    #[serde(skip)]
    pub liquid_map: LiquidMap,
    #[serde(skip)]
    pub rain: RainMap,
    #[serde(skip)]
    pub warmth: WarmthMap,
}

impl ContentFile for AreaDef {
    const TABLE: &'static str = "area";
    const SHAPE: FileShape = FileShape::Bundle;
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        self.size.check("/size", MIN_SIDE, cx);
        self.relief.check("/relief", cx);
        self.light.check("/light", cx);
        if let Some(air) = &self.air {
            cx.range(
                "/air/lapse",
                air.lapse.0,
                0.0,
                20.0,
                "°C colder a kilometre up",
            );
        }
        cx.range(
            "/steepest_walk",
            self.steepest_walk.0,
            0.0,
            UPRIGHT.0,
            "degrees of slope",
        );
        if self.terrains.get(0).is_none() {
            cx.error(
                "/terrains",
                "no bare ground",
                "no terrain of number 0",
                "terrain 0, the ground where nothing is painted",
            );
        }
        self.terrains.check("/terrains", cx);
        self.liquids.check("/liquids", cx);
        let warm = self.air.is_some();
        made_terrain::check(&self.made, &self.terrains.in_order(), warm, cx);
        if let Some(rules) = &self.private {
            rules.check("/private", cx);
        }
        cx.at_least(
            "/map_detail",
            self.map_detail.0,
            f32::EPSILON,
            "pixels a meter",
        );
    }
}

/// The lowest and the highest an area's ground, or the liquid over it, lies.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ReliefLimits {
    /// The lowest the ground, or any liquid on it, may lie.
    pub lowest: Meters,
    /// The highest the ground, or any liquid on it, may lie.
    pub highest: Meters,
}

impl ReliefLimits {
    /// Ground between them, made smooth where no tile says.
    fn relief(&self) -> Relief {
        Relief {
            lowest: self.lowest,
            highest: self.highest,
            detail: 0,
            roughness: 0,
        }
    }

    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        let holds_zero = self.lowest.0 <= 0.0 && self.highest.0 >= 0.0;
        if !holds_zero || self.highest.0 <= self.lowest.0 {
            cx.error(
                pointer,
                "ground level outside the relief",
                format!("{} to {} m", self.lowest.0, self.highest.0),
                "Ground level, 0 m, must lie between the lowest and the highest.",
            );
        }
    }
}

impl NamedContent for AreaDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl Bundle for AreaDef {
    const PARTS: &'static [PartSpec] = &[SCENE, HEIGHT, PAINT, LIQUID, LIQUID_MAP, RAIN, WARMTH];
    const WRITTEN: &'static [PartSpec] = Self::PARTS;
    const STREAMED: &'static [PartSpec] = &[HEIGHT, PAINT, LIQUID, LIQUID_MAP, RAIN, WARMTH];

    fn part_shapes(settings: &SchemaSettings) -> BTreeMap<&'static str, serde_json::Value> {
        BTreeMap::from([(SCENE_FILE, scene::shape(settings))])
    }

    fn read_parts(&mut self, parts: &mut Parts) {
        match parts.stood::<AreaDef>(scene::SCENE_FILE) {
            Some(stood) => self.scene = stood.scene.clone(),
            None => scene::read(&mut self.scene, parts),
        }
        self.heights = Heightfield::flat(self.size, self.relief());
        self.paint = PaintMap::plain(self.size);
        self.liquid = LiquidSurface::dry(self.size, self.relief());
        self.liquid_map = LiquidMap::plain(self.size);
        read_ground(parts, HEIGHT, &mut self.heights);
        read_ground(parts, PAINT, &mut self.paint);
        read_ground(parts, LIQUID, &mut self.liquid);
        self.rain = RainMap::everywhere(self.size);
        read_ground(parts, LIQUID_MAP, &mut self.liquid_map);
        read_ground(parts, RAIN, &mut self.rain);
        self.warmth = WarmthMap::climates(self.size);
        read_ground(parts, WARMTH, &mut self.warmth);
    }

    fn write_parts(&self, bundle: &str, writer: &mut FileWriter) -> io::Result<()> {
        scene::write(&self.scene, bundle, writer)?;
        let mut tiles = tile_files(&self.heights, bundle, HEIGHT);
        tiles.extend(tile_files(&self.paint, bundle, PAINT));
        tiles.extend(tile_files(&self.liquid, bundle, LIQUID));
        tiles.extend(tile_files(&self.liquid_map, bundle, LIQUID_MAP));
        tiles.extend(tile_files(&self.rain, bundle, RAIN));
        tiles.extend(tile_files(&self.warmth, bundle, WARMTH));
        tiles.retain(|(file, _)| writer.wants(file));
        let encoded: Vec<Option<Arc<[u8]>>> =
            tiles.par_iter().map(|(_, encode)| encode()).collect();
        for ((file, _), bytes) in tiles.iter().zip(encoded) {
            if let Some(bytes) = bytes {
                writer.file(file, &bytes)?;
            }
        }
        Ok(())
    }
}

impl AreaDef {
    /// The files of the area at `bundle` its ground keeps that differ from `before`'s: each tile
    /// of its heights, paint, liquid or liquid map whose values changed.
    pub fn ground_files_changed(&self, before: &AreaDef, bundle: &str) -> BTreeSet<String> {
        let part = |spec: PartSpec, key: &str| format!("{bundle}/{}", spec.named(key, "png"));
        let resized = self.size != before.size;
        let mut files = BTreeSet::new();
        let mut changed =
            |spec: PartSpec, keys: BTreeSet<TileKey>, differs: &dyn Fn(TileKey) -> bool| {
                for key in keys {
                    if resized || differs(key) {
                        files.insert(part(spec, &key.name()));
                    }
                }
            };
        let both = |now: BTreeSet<TileKey>, was: BTreeSet<TileKey>| -> BTreeSet<TileKey> {
            now.into_iter().chain(was).collect()
        };
        changed(
            HEIGHT,
            both(self.heights.sources(), before.heights.sources()),
            &|key| self.heights.changed(&before.heights, key),
        );
        changed(
            PAINT,
            both(self.paint.sources(), before.paint.sources()),
            &|key| self.paint.changed(&before.paint, key),
        );
        changed(
            LIQUID,
            both(self.liquid.sources(), before.liquid.sources()),
            &|key| self.liquid.changed(&before.liquid, key),
        );
        changed(
            LIQUID_MAP,
            both(self.liquid_map.sources(), before.liquid_map.sources()),
            &|key| self.liquid_map.changed(&before.liquid_map, key),
        );
        changed(
            RAIN,
            both(self.rain.sources(), before.rain.sources()),
            &|key| self.rain.changed(&before.rain, key),
        );
        changed(
            WARMTH,
            both(self.warmth.sources(), before.warmth.sources()),
            &|key| self.warmth.changed(&before.warmth, key),
        );
        files
    }

    /// The area over ground of `size`, its heights, paint and liquid kept from the top-left corner.
    pub fn resized(&self, size: GroundSize) -> AreaDef {
        let mut area = self.clone();
        area.size = size;
        area.heights = self.heights.resized(size);
        area.paint = self.paint.resized(size);
        area.liquid = self.liquid.resized(size);
        area.liquid_map = self.liquid_map.resized(size);
        area.rain = self.rain.resized(size);
        area.warmth = self.warmth.resized(size);
        area
    }

    pub fn size(&self) -> Size<Meters> {
        self.size.meters()
    }

    /// The ground an area built of this one is played on with `modules` laid on it, as its
    /// scenery stands on it: what the editor shows of a ground it shapes before it is written. It
    /// starts with what `picture`, the area pictured of `was` in `content`, worked out already.
    pub fn played_ground<'a>(
        &self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a LaidModule>,
        (was, picture): (&AreaDef, &Picture),
    ) -> PlayedGround {
        let before = AreaBefore {
            content,
            def: was,
            modules: &picture.placed,
            area: &picture.area,
        };
        let ground = self.ground(content, modules, Some(&before));
        PlayedGround {
            terrains: ground.terrains,
            heights: ground.heights,
            paint: ground.paint,
            liquid: ground.liquid,
            liquid_map: ground.liquid_map,
            liquids: ground.liquids,
        }
    }

    /// How its ground's heights stand, made ones among them.
    pub fn relief(&self) -> Relief {
        Relief {
            detail: self.made.detail,
            roughness: self.made.roughness,
            ..self.relief.relief()
        }
    }

    /// The ground its scene is flattened for.
    pub fn flattened_onto<'a>(&self, terrains: &'a [TerrainId]) -> FlattenedOnto<'a> {
        FlattenedOnto {
            bounds: self.size.bounds(),
            terrains: Some(terrains),
        }
    }

    /// The area's ground as it is played: what its files hold with what its scene's `modules`
    /// lay on it worked in, starting with what was read and worked out of it `before` wherever it
    /// still reads the same.
    fn ground<'a>(
        &self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a LaidModule>,
        before: Option<&AreaBefore>,
    ) -> Ground {
        let terrains = self.terrains.in_order();
        let (liquids, liquid_map) = self.lying_liquids(content);
        let bare = Ground {
            size: self.size,
            steepest_walk: self.steepest_walk,
            made_terrains: made_terrain::rules(&self.made.rules, &terrains, self.air),
            terrains,
            liquids,
            under: None,
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            liquid: self.liquid.clone(),
            liquid_map,
            rain: self.rain.clone(),
            warmth: self.warmth.clone(),
            light: self.light.clone(),
            weather: self.weather.get(content).that_comes(),
            air: self.air,
            left_out: self.left_out.clone(),
        };
        if let Some(before) = before {
            let (def, area) = (before.def, before.area);
            before.lends(content, &def.heights, &bare.heights);
            before.lends(content, &def.paint, &bare.paint);
            before.lends(content, &area.liquid, &bare.liquid);
            before.lends(content, &area.liquid_map, &bare.liquid_map);
            before.lends(content, &area.rain, &bare.rain);
            before.lends(content, &area.warmth, &bare.warmth);
        }
        bare.with_laid(content, modules, before)
    }

    /// The liquids that lie on the area and which lies where, as it is played: each lying as the
    /// liquid it freezes into where the air over it is cold enough. A liquid only freezing makes
    /// is listed after the area's own.
    fn lying_liquids(&self, content: &Content) -> (Vec<LiquidId>, LiquidMap) {
        let mut liquids = self.liquids.in_order();
        let Some(air) = self.air else {
            return (liquids, self.liquid_map.clone());
        };
        let mut listed = |liquid: LiquidId| {
            let at = liquids.iter().position(|listed| *listed == liquid);
            let at = at.unwrap_or_else(|| {
                liquids.push(liquid);
                liquids.len() - 1
            });
            // An index past what a map can name is refused where the liquids are counted.
            u8::try_from(at).unwrap_or(u8::MAX)
        };
        let freezes = (self.liquids.in_order().iter())
            .map(|liquid| {
                let freezes = content.table::<LiquidDef>().get(*liquid)?.freezes?;
                Some((freezes.below, listed(freezes.into)))
            })
            .collect();
        let freezing = FreezingLiquids { freezes, air };
        let map = frozen_over(&self.liquid_map, &self.liquid, &self.warmth, freezing);
        (liquids, map)
    }
}

/// Reads one grid of the ground from the bundle into `ground`: every tile of every level,
/// refusing at its file one that isn't a tile of a ground of its size. A load to play leaves the
/// tiles stored, to read as they are first needed. A check also decodes each tile the folder
/// doesn't vouch for, and each tile under one, holding each to the tile above it, keeping none of
/// them in memory.
fn read_ground<T: GroundValue>(parts: &mut Parts, spec: PartSpec, ground: &mut GroundGrid<T>) {
    let size = ground.size();
    let top = size.top();
    let mut files = HashMap::new();
    for (name, file) in parts.keyed(spec) {
        let key = TileKey::from_name(name).filter(|key| {
            let (across, down) = size.tiles_at(key.level);
            key.level <= top && key.column < across && key.row < down
        });
        let Some(key) = key else {
            let (across, down) = size.tiles();
            parts.error(
                file,
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "not a tile of the ground",
                    name,
                    format!(
                        "<level>_<column>_<row>, from 0_0_0 to 0_{}_{} at the finest level and {top}_0_0 at the coarsest over this ground",
                        across - 1,
                        down - 1
                    ),
                ),
            );
            continue;
        };
        ground.store(key, parts.stored(file));
        files.insert(key, file);
    }
    ground.take_in_written();
    if !parts.thorough() {
        return;
    }
    let changed: BTreeSet<TileKey> = files
        .iter()
        .filter(|&(_, file)| !parts.vouched(file))
        .map(|(&key, _)| key)
        .collect();
    let checked: Vec<TileKey> = files
        .keys()
        .copied()
        .filter(|key| changed.contains(key) || (key.level < top && changed.contains(&key.parent())))
        .collect();
    for (key, problem) in ground.check(&checked).refused {
        parts.error(files[&key], ErrorPlace::WholeFile, problem);
    }
}

/// Each area of the game as it last stood, by the area's index.
#[derive(Clone)]
pub struct Areas(Vec<Arc<AreaStanding>>);

impl Areas {
    /// These areas with that of `id` as `standing`, after them all where it is a new one.
    fn with(&self, id: AreaId, standing: AreaStanding) -> Areas {
        let mut areas = self.0.clone();
        if areas.len() <= id.index() {
            areas.resize_with(id.index() + 1, Arc::default);
        }
        areas[id.index()] = Arc::new(standing);
        Areas(areas)
    }
}

/// An area as it last stood, and what it is yet to stand as where the content has come to say
/// otherwise since.
#[derive(Default)]
struct AreaStanding {
    stood: Option<Arc<StandingArea>>,
    behind: Option<AreaBehind>,
}

/// An area the content says otherwise of than it stands.
struct AreaBehind {
    /// The modules of its scene as the content lays them, before they stand on its ground.
    flattened: Vec<Flattened>,
    /// The content it last stood in, none where it never did.
    stood_in: Option<Content>,
}

/// What an area's scene lays, standing on its ground, and the area it makes: none of one that
/// can't be built.
#[derive(Default)]
struct StandingArea {
    placed: Vec<Flattened>,
    area: Option<Arc<Area>>,
}

impl AreaStanding {
    fn of(stands: StandingArea) -> Arc<AreaStanding> {
        Arc::new(AreaStanding {
            stood: Some(Arc::new(stands)),
            behind: None,
        })
    }

    /// The area the content comes to lay as `flattened`, where `last` is how it stood in `was`.
    fn after(
        was: &Content,
        last: Option<&AreaStanding>,
        flattened: Vec<Flattened>,
    ) -> AreaStanding {
        let stood = last.and_then(|last| last.stood.clone());
        let stood_in = last.and_then(|last| last.last_stood(was));
        AreaStanding {
            behind: Some(AreaBehind {
                flattened,
                stood_in: stood_in.map(|(content, _)| content.clone()),
            }),
            stood,
        }
    }

    /// How the area last stood and the content it stood in, where this is how it stands in
    /// `content`.
    fn last_stood<'a>(&'a self, content: &'a Content) -> Option<(&'a Content, &'a StandingArea)> {
        let stood_in = match &self.behind {
            Some(behind) => behind.stood_in.as_ref()?,
            None => content,
        };
        Some((stood_in, self.stood.as_ref()?))
    }

    /// The area at `id` standing as `content` says, worked out from how it last stood.
    fn again(&self, content: &Content, id: AreaId) -> Option<Arc<AreaStanding>> {
        let behind = self.behind.as_ref()?;
        let before = self
            .last_stood(content)
            .and_then(|(earlier, last)| AreaBefore::of(earlier, id.path(content), last));
        let stood = (content.table::<AreaDef>().get(id)).and_then(|def| {
            stand_on_ground(content, def, behind.flattened.clone(), before.as_ref())
        });
        let stands = match stood {
            Some((mut area, placed)) => {
                if let Some(scripts) = content.try_built::<Scripts>() {
                    area.warps = warp::warps_of(scripts, id, &placed);
                }
                StandingArea {
                    placed,
                    area: Some(Arc::new(area)),
                }
            }
            None => StandingArea {
                placed: behind.flattened.clone(),
                area: None,
            },
        };
        Some(AreaStanding::of(stands))
    }
}

fn standing(content: &Content, area: AreaId) -> Option<&Arc<AreaStanding>> {
    content.built::<Areas>().0.get(area.index())
}

/// The areas of `content` that don't stand as it has them yet.
pub fn behind(content: &Content) -> impl Iterator<Item = AreaId> {
    let areas = content.ids::<AreaDef>();
    areas.filter(|area| is_behind(content, *area))
}

/// `content` with those of `areas` that are behind standing as it says.
pub fn standing_again(content: &Content, areas: &[AreaId], _: &OffFrame) -> Content {
    let again = |&id: &AreaId| Some((id, standing(content, id)?.again(content, id)?));
    let stood: Vec<(AreaId, Arc<AreaStanding>)> = areas.par_iter().filter_map(again).collect();
    if stood.is_empty() {
        return content.clone();
    }
    let mut areas = content.built::<Areas>().clone();
    for (id, standing) in stood {
        areas.0[id.index()] = standing;
    }
    content.with_built(areas)
}

/// Whether `area` is yet to stand as `content` has it.
pub fn is_behind(content: &Content, area: AreaId) -> bool {
    standing(content, area).is_some_and(|standing| standing.behind.is_some())
}

/// The modules of the scene of `area` as `content` lays them, whether or not they stand so yet: what
/// goes by the rows and scripts of `content` asks this, and nothing of how high anything stands.
pub fn laid(content: &Content, area: AreaId) -> &[Flattened] {
    let Some(standing) = standing(content, area) else {
        return &[];
    };
    match &standing.behind {
        Some(behind) => &behind.flattened,
        None => placed(content, area),
    }
}

/// What the scene of `area` lays, standing on its ground, as it last stood: each at its place in
/// the area [`loaded`] gives.
pub fn placed(content: &Content, area: AreaId) -> &[Flattened] {
    let stood = standing(content, area).and_then(|standing| standing.stood.as_ref());
    stood.map_or(&[], |stood| &stood.placed)
}

pub fn modules(content: &Content, area: AreaId) -> impl Iterator<Item = &LaidModule> {
    placed(content, area).iter().map(|placed| &placed.module)
}

/// Where every npc that some area places as a resident lives: at its spot in the first of them.
pub fn residences(content: &Content) -> HashMap<NpcId, Place> {
    let mut homes = HashMap::new();
    for area in content.ids::<AreaDef>() {
        for laid in laid(content, area) {
            if let LaidModule::Resident(resident) = &laid.module {
                let home = homes.entry(resident.npc);
                home.or_insert_with(|| Place::on(area, resident.stands()));
            }
        }
    }
    homes
}

pub fn objects(modules: &[Flattened]) -> impl Iterator<Item = (u32, &ObjectDef)> {
    modules
        .iter()
        .enumerate()
        .filter_map(|(index, placed)| match &placed.module {
            LaidModule::Object(object) => Some((index as u32, object)),
            _ => None,
        })
}

pub fn npcs(modules: &[Flattened]) -> impl Iterator<Item = NpcId> + '_ {
    modules
        .iter()
        .flat_map(|placed| -> Box<dyn Iterator<Item = NpcId> + '_> {
            match &placed.module {
                LaidModule::Resident(resident) => Box::new(std::iter::once(resident.npc)),
                LaidModule::Spawner(spawner) => Box::new(spawner.npcs()),
                LaidModule::Population(lives) => Box::new(lives.population.npcs()),
                _ => Box::new(std::iter::empty()),
            }
        })
}

/// The objects of `area` its scripts make warps, each with its index among the area's laid
/// modules.
pub fn warping_objects(content: &Content, area: AreaId) -> Vec<(u32, &ObjectDef)> {
    warping_among(content, area, laid(content, area))
}

/// The objects among `modules`, those of `area`, its scripts make warps, each with its index: for
/// the checks that run before the area stands.
fn warping_among<'m>(
    content: &'m Content,
    area: AreaId,
    modules: &'m [Flattened],
) -> Vec<(u32, &'m ObjectDef)> {
    let Some(scripts) = content.try_built::<Scripts>() else {
        return Vec::new();
    };
    warp::warps_among(scripts, area, modules)
        .map(|(index, object, _)| (index, object))
        .collect()
}

/// The warp `at` lies in, among the objects of the shown world.
pub fn warp_at(world: &mut World, at: Pos<Meters>) -> Option<Entity> {
    world
        .query::<(Entity, &AreaObject)>()
        .iter(world)
        .find(|(_, object)| object.warp.is_some() && object.shape.covers(at))
        .map(|(entity, _)| entity)
}

/// A part of a prop's footprint where it stands, with the placement it came from: its model's
/// top then says how high it stands over any spot of it.
#[derive(Clone, Debug)]
pub struct Obstacle {
    pub outline: Vec<Pos<Meters>>,
    pub placed: PropPlacement,
}

/// A liquid lying at a place, and how deep it stands there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidLying {
    pub liquid: LiquidId,
    pub depth: Meters,
}

impl LiquidLying {
    /// The share of their pace a body on foot keeps in it.
    pub fn pace_kept(&self, content: &Content) -> f32 {
        let liquid = self.liquid.get(content);
        liquid.footing().pace_kept(liquid.viscosity, self.depth)
    }
}

/// What a liquid is to whoever goes on it: on foot, and afloat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LiquidAfoot {
    pub footing: Footing,
    pub floats: bool,
}

impl LiquidAfoot {
    fn of(liquid: &LiquidDef) -> LiquidAfoot {
        LiquidAfoot {
            footing: liquid.footing(),
            floats: liquid.floats_craft() && liquid.footing() != Footing::Solid,
        }
    }
}

/// An area as the game plays it: its ground, where it walks and flies, what stands and shines on
/// it, and what it sounds like.
pub struct Area {
    pub size: Size<Meters>,
    pub max_slope: Degrees,
    /// The bodies its walk fields keep clear of what blocks.
    pub bodies: Bodies,
    pub terrains: Vec<TerrainId>,
    pub liquids: Vec<LiquidId>,
    pub heights: Heightfield,
    /// Its heights under what is laid on it, where anything laid on it shapes it.
    under: Option<UnderLaid>,
    pub paint: PaintMap,
    /// What its made paint takes by its slope and the air over it.
    pub made_terrains: MadeTerrains,
    pub liquid: LiquidSurface,
    pub liquid_map: LiquidMap,
    /// The share of the downpour each stretch of the area gets.
    pub rain: RainMap,
    /// How warm the air lies at height zero over each stretch of the area.
    pub warmth: WarmthMap,
    pub light: AreaLight,
    /// Its weather, with only the rain, snow and lightning its spells can bring.
    pub weather: WeatherDef,
    pub air: Option<Air>,
    /// The ground of its places that are safe, which the wild keep out of.
    pub safe: Vec<SafeGround>,
    /// The parts of it its makers named, as a tree.
    pub regions: Arc<Regions>,
    pub fogs: Vec<LaidFog>,
    /// The sounds its places carry, each over its place's ground.
    pub soundscapes: Vec<LaidSoundscape>,
    /// The props the area's objects stand as: each one's look where it stands, keeping the ground
    /// under it as a placed prop does.
    pub stood: Vec<PropPlacement>,
    /// What its terrains grow wherever they paint the ground, a chunk at a time as it is looked at.
    pub stands: Stands,
    /// What its stands grow on its ground in the chunks asked about lately.
    grown_lately: Arc<GrownLately>,
    /// The ground the area's strewn patches strew nothing on, which every expansion of them
    /// keeps clear of.
    pub strew_clearing: Arc<StrewClearing>,
    /// What its props that snap to the ground rest on.
    pub snap_surfaces: SnapSurfaces,
    /// Every prop the area's placed props, scatters and stands may stand, once each and in order.
    pub prop_kinds: Arc<[PropId]>,
    /// The modules that stand the area's props, placed and scattered, in the order of the scene:
    /// what any chunk's props are worked out from alone.
    pub prop_sources: Arc<[LaidModule]>,
    /// The module that brings each of `prop_sources`, by its place among the placed modules.
    pub prop_brought_by: Vec<u32>,
    /// The part of a building each of `prop_sources` stands in or is set in the wall of.
    pub prop_housing: Arc<[Housed]>,
    /// Which of `prop_sources` reach each chunk of the area's ground.
    pub sources_by_chunk: Arc<scenery::expand::SourcesByChunk>,
    /// What its buildings build, each among `prop_sources` followed by the props set in its
    /// walls.
    pub built: Arc<BuiltPieces>,
    /// How many props and lights each block of its ground holds, once a thorough load counted
    /// them: what the load after it counts its own from.
    counted: Option<Arc<BudgetCounts>>,
    /// Where each of `prop_sources` was written: the path of the node in the area's scene that is
    /// the module or brings it.
    pub prop_origins: Vec<String>,
    /// The lights standing in it: those its scene places, and those the props it stands carry.
    pub lights: Vec<PointLightDef>,
    /// The module that brings each of `lights`, by its place among the placed modules.
    pub lit_by: Vec<u32>,
    /// Where each of `lights` was written, as `prop_origins` tells it of the props.
    pub light_origins: Vec<String>,
    /// Each piece the area's modules worked out by themselves and laid, with the module that
    /// laid it, by its place among the placed modules.
    pub automatic: Vec<(u32, LaidAutomatic)>,
    /// The props standing in it whose kinds are heard round them.
    pub sounding: Vec<PropPlacement>,
    /// The doors bodies go through, by their place among the prop sources.
    pub door_leaves: Arc<HashMap<u32, DoorLeaf>>,
    /// The props, placed and scattered, that act of their own accord, playing vfx or sending
    /// ripples over the liquid.
    pub acting: Vec<PropPlacement>,
    /// Where each of `acting` was written, as `prop_origins` tells it of the props.
    pub acting_origins: Vec<String>,
    underfoot: Vec<walk::Underfoot>,
    /// What a step in each of `liquids` sounds like.
    wading: Vec<SfxId>,
    /// What each of `liquids` is to whoever goes on it.
    afoot: Vec<LiquidAfoot>,
    /// What stands over its ground for bodies to stand on: the decks its scene lays, and the
    /// liquids walked on as ground is.
    pub stood_on: StoodOn,
    /// What a step on each deck of `stood_on` sounds like, where the deck says, by its place
    /// among them.
    deck_steps: Vec<Option<SfxId>>,
    /// What it holds over its ground: its buildings, the climbs between its storeys, and what
    /// blocks on the storeys above.
    pub storeys: storey::Storeys,
    /// The stretches of each deck's edge no body crosses, worked out when first asked for.
    deck_rails: Vec<OnceLock<Vec<[Pos<Meters>; 2]>>>,
    /// The outlines of the ground its scene's walls stand on, which no body on foot stands
    /// within, and where each is found among them.
    laid_blocks: Vec<Vec<Pos<Meters>>>,
    laid_block_index: SpatialIndex,
    /// What its scene could not lay, each with the place among its modules of what lays it.
    laid_faults: Vec<(usize, LaidFault)>,
    liquids_act: bool,
    /// The walls the gates set into them cut, in their models and on the ground.
    pub carvings: Arc<Carvings>,
    /// The footprints of the props placed one by one and of those its objects stand as.
    footprints: Vec<Obstacle>,
    /// The footprints by the ground they cover, so a tile's mesh takes in only those reaching it.
    footprint_index: SpatialIndex,
    /// The farthest a scattered prop's footprint reaches from where it stands.
    strewn_reach: Meters,
    fields: walk::WalkFields,
    /// How long a walk the game lets one be, at the most.
    walk_cap: Meters,
    /// The objects and residents of its scene by the chunk they are anchored in, as indices among
    /// its placed modules.
    modules_by_chunk: HashMap<Chunk, Vec<u32>>,
    /// What its scene keeps stocked by a count, its spawners and the populations it lays so,
    /// each by its place among the placed modules, in their order, and where each is found among
    /// them by the ground it stocks.
    spawners: Vec<(u32, Stocked)>,
    spawner_index: SpatialIndex,
    /// The populations its scene lays by their thickness, in their order among its modules.
    populations: Vec<ThickPopulation>,
    /// Its warps, as its scripts say once the game has loaded.
    pub warps: Vec<warp::WarpObject>,
}

impl Area {
    /// Its paint as it lies on its heights under its air: what reads which terrain lies where.
    pub fn laid(&self) -> LaidGround<'_> {
        self.laid_on(&self.heights, &self.paint, &self.liquid)
    }

    /// The props the area's stands grow in `chunk`, each with the share its site draws.
    pub fn grown_in(&self, chunk: SceneryChunk) -> Arc<[GrownProp]> {
        self.grown_on(&self.grown_lately, self.laid(), chunk)
    }

    /// The props the area's stands grow in `chunk` of the ground `laid` lays, `lately` keeping what
    /// they grow on that ground.
    pub(in crate::systems::area) fn grown_on(
        &self,
        lately: &GrownLately,
        laid: LaidGround<'_>,
        chunk: SceneryChunk,
    ) -> Arc<[GrownProp]> {
        let ground = self.size.bounds();
        lately.grown_in(&self.stands, laid, &self.strew_clearing, ground, chunk)
    }

    /// `paint` as it lies on `heights` under `liquid` and the area's air: the area's ground as a
    /// stroke being laid on it changes it.
    pub fn laid_on<'a>(
        &'a self,
        heights: &'a Heightfield,
        paint: &'a PaintMap,
        liquid: &'a LiquidSurface,
    ) -> LaidGround<'a> {
        LaidGround {
            paint,
            heights,
            warmth: &self.warmth,
            liquid,
            made: &self.made_terrains,
        }
    }

    /// The liquid lying at `at` and how deep it stands there: none on dry ground.
    pub fn lying_at(&self, at: Pos<Meters>) -> Option<LiquidLying> {
        let depth = self.liquid.depth_at(&self.heights, at);
        if depth.0 <= 0.0 {
            return None;
        }
        let liquid = *self.liquids.get(usize::from(self.liquid_map.at(at)))?;
        Some(LiquidLying { liquid, depth })
    }

    /// The liquid a body on foot at `at` on the ground's storey stands in: none on dry ground,
    /// on a deck laid over the liquid, nor on a liquid walked on as ground is.
    pub fn immersed(&self, content: &Content, at: Pos<Meters>) -> Option<LiquidLying> {
        self.lying_at(at)
            .filter(|lying| lying.liquid.get(content).footing() != Footing::Solid)
            .filter(|_| self.stood_on.deck_at(at).is_none())
    }

    /// The liquid a body on foot standing at `at` stands in: none over the ground's storey,
    /// nor on the rise of a climb.
    pub fn immersed_on(&self, content: &Content, at: StoreyPos) -> Option<LiquidLying> {
        if !at.storey.is_ground() || self.rise_under(at).is_some() {
            return None;
        }
        self.immersed(content, at.pos)
    }

    /// The storey a prop placed in the area stands on: that of the highest floor over the
    /// ground lying where it stands that its foot stands no lower than, the ground's without.
    pub fn storey_of(&self, placed: &PropPlacement) -> Storey {
        floor_under(&self.stood_on, &self.heights, (placed.at, placed.rise))
            .map_or(Storey::GROUND, |floor| floor.storey)
    }

    /// How high what a body stands on at `at` lies: the ground, a deck laid over it, or the
    /// surface of a liquid walked on as ground is where one lies over it.
    pub fn stood_at(&self, at: Pos<Meters>) -> Meters {
        self.stood_on.stood_at(&self.heights, &self.liquid, at)
    }

    /// The share of its pace a body on foot standing at `at` keeps: all of it on a floor or a
    /// deck, and on the ground what the liquid it wades leaves it. What a climb leaves of it is
    /// the walk's along the climb to tell.
    pub fn pace_at(&self, content: &Content, at: impl Into<StoreyPos>) -> f32 {
        let at = at.into();
        if !at.storey.is_ground() || self.stood_on.deck_at(at.pos).is_some() {
            return 1.0;
        }
        self.immersed_on(content, at)
            .map_or(1.0, |immersed| immersed.pace_kept(content))
    }

    /// The outlines within `rect` of the ground the walls of its scene stand on.
    pub(super) fn blocks_within(
        &self,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = &Vec<Pos<Meters>>> {
        self.laid_block_index
            .within(rect)
            .map(|index| &self.laid_blocks[index])
    }

    /// The stretches of the edge of the deck at `deck` among those stood on that no body
    /// crosses.
    pub(super) fn rails_of(&self, deck: usize) -> &[[Pos<Meters>; 2]] {
        self.deck_rails[deck].get_or_init(|| walk::rails(self, deck))
    }

    /// Whether any liquid of the area does anything to whoever stands in it: gives a status
    /// effect, or carries them along.
    pub fn liquids_act(&self) -> bool {
        self.liquids_act
    }

    /// Which way and how fast the liquid lying at `at` runs, in metres a second east and south:
    /// down the fall of its surface, as fast as the liquid runs down a fall that steep. None
    /// where none lies, or it lies still.
    pub fn flow_at(&self, content: &Content, at: Pos<Meters>) -> Option<Offset<Meters>> {
        let lying = self.lying_at(at)?;
        let liquid = lying.liquid.get(content);
        let flow = liquid.flow?;
        let level = |at: Pos<Meters>| self.liquid.surface_over(&self.heights, at);
        let here = level(at)?;
        let reach = TileKey::spacing(0).0;
        let falls = |east: f64, south: f64| {
            let ahead = level(at + Offset::new(east, south)).unwrap_or(here);
            let behind = level(at - Offset::new(east, south)).unwrap_or(here);
            (behind.0 - ahead.0) / (2.0 * reach)
        };
        let down = Offset::new(falls(reach, 0.0), falls(0.0, reach));
        let fall = down.length();
        (fall > 0.0).then(|| down * (flow.speed(liquid.viscosity, fall).0.0 / fall))
    }

    /// How fast the liquid lying at `at` carries whoever stands in it there, in metres a second
    /// east and south: as much of its flow as it carries a body along, the less the shallower
    /// it is waded. None where nothing carries.
    pub fn carries_at(&self, content: &Content, at: Pos<Meters>) -> Option<Offset<Meters>> {
        let lying = self.immersed(content, at)?;
        let liquid = lying.liquid.get(content);
        let carries = liquid
            .flow
            .map(|flow| flow.carries)
            .filter(|carries| *carries > 0.0)?;
        let deep = match liquid.footing() {
            Footing::Waded(wading) => (lying.depth.0 / wading.deepest.0).clamp(0.0, 1.0),
            Footing::Solid | Footing::Barred => 1.0,
        };
        Some(self.flow_at(content, at)? * (f64::from(carries) * deep))
    }

    /// What the liquid the area's map names `index` is to whoever goes on it: one nobody goes on
    /// where the map names none of the area's.
    pub(super) fn afoot_in(&self, index: u8) -> LiquidAfoot {
        self.afoot
            .get(usize::from(index))
            .copied()
            .unwrap_or(LiquidAfoot {
                footing: Footing::Barred,
                floats: false,
            })
    }

    /// Whether liquid that isn't walked on as ground is lies at `at`.
    pub fn waded_at(&self, at: Pos<Meters>) -> bool {
        self.lying_at(at).is_some()
            && self.afoot_in(self.liquid_map.at(at)).footing != Footing::Solid
    }

    pub fn safe(&self, at: Pos<Meters>) -> bool {
        self.safe.iter().any(|ground| ground.holds(at))
    }

    /// The share of the downpour that falls at `at`, 0 none to 1 all of it.
    pub fn rain_share(&self, at: Pos<Meters>) -> f32 {
        self.rain.share_at(at, rain::RAIN_CELL) as f32
    }

    /// How warm the air lies over the ground at `at`, read at the coarsest levels whose samples lie
    /// no farther apart than `spacing`: none in an area that says nothing of its air.
    pub fn warmth_at(&self, at: Pos<Meters>, spacing: Meters) -> Option<Celsius> {
        let air = self.air?;
        Some(air.warmth(
            self.warmth.warmth_at(at, spacing),
            self.heights.height_at_spacing(at, spacing),
        ))
    }

    /// The region `at` of the area's weather, and the climate its course runs in: the
    /// air's warmth over its ground and its share of the downpour, as its middle has them over a
    /// stretch as wide as a few of the region's own.
    pub fn weather_region(&self, at: WeatherRegion) -> ClimateRegion {
        let bounds = self.size.bounds();
        let middle = self.weather.region_middle(at, bounds);
        let wide = self
            .weather
            .patches
            .map_or(bounds.width().max(bounds.height()), |wide| wide.0);
        let spacing = Meters(wide / REGION_READS);
        ClimateRegion {
            at,
            climate: RegionClimate {
                warmth: self.warmth_at(middle, spacing),
                wetness: self
                    .rain
                    .is_said()
                    .then(|| self.rain.share_at(middle, spacing) as f32),
            },
        }
    }

    /// Where everyone walks on the area's ground.
    pub fn walk(&self) -> AreaWalk<'_> {
        self.walk_for(false, false)
    }

    /// The metre cells reaching into `rect` whose ground is too steep for anyone to climb, each
    /// with how steep it is.
    pub fn too_steep(&self, rect: Rect<Meters>) -> Vec<(CellPos, Degrees)> {
        walk::too_steep(self, rect)
    }

    /// How steep the ground round `at` is where it is too steep for anyone to climb.
    pub fn too_steep_at(&self, at: Pos<Meters>) -> Option<Degrees> {
        let cell = self.size.grid().cell_under(at)?;
        let found = self.too_steep(Rect::new(cell.center(), Size::zero()));
        found.first().map(|(_, slope)| *slope)
    }

    /// Where an actor goes: on the ground or, flying, through the air, each kept out of the safe
    /// zones for the wild.
    pub fn walk_for(&self, wild: bool, flies: bool) -> AreaWalk<'_> {
        AreaWalk::of(
            self,
            if flies {
                WalkLayer::Air { wild }
            } else {
                WalkLayer::Ground { wild }
            },
        )
    }

    /// Where whatever draws `draught` of liquid floats: none for a draught no mount of the game
    /// floats at.
    pub fn afloat(&self, draught: Meters) -> Option<AreaWalk<'_>> {
        walk::liquid(self, draught)
    }

    /// Wherever liquid stands: none in an area that spawns nothing on liquid.
    pub fn standing_liquid(&self) -> Option<AreaWalk<'_>> {
        walk::liquid(self, walk::ANY_LIQUID)
    }

    /// What the area keeps in memory of where its bodies walk.
    pub fn walks_held(&self) -> WalksHeld {
        self.fields.held()
    }

    /// Holds the ground of `rect` at hand for as long as what this hands back lives: where
    /// bodies walk over it, everyone and the wild, and how high it and its liquid lie, worked out
    /// where they aren't. Whoever can't wait for any of it (a tick, a frame) asks for it ahead,
    /// off the tick or the frame, and keeps the hold while it has bodies there.
    pub fn hold_ground(&self, rect: Rect<Meters>) -> AgedHold {
        self.walk()
            .hold(rect)
            .and(self.walk_for(true, false).hold(rect))
            .and(self.heights.hold(rect))
            .and(self.liquid.hold(rect))
    }

    /// Holds the ground under everything laid on it at hand, as it is played and as it lies
    /// without that, for as long as what this hands back lives: whoever has the area stand again
    /// at an edit of it reads all of that, however little the edit changed.
    pub fn hold_under_laid(&self) -> AgedHold {
        let mut held = AgedHold::default();
        for rect in self.prop_sources.iter().flat_map(laid::stretches) {
            held = held
                .and(self.heights.hold(rect))
                .and(self.liquid.hold(rect));
            if let Some(UnderLaid { files, floored }) = &self.under {
                held = held.and(files.hold(rect)).and(floored.hold(rect));
            }
        }
        held
    }

    /// The part of a building the prop of the `source`th of the area's prop sources stands in,
    /// none for one strewn or grown, which stands on the ground.
    pub fn housing_of(&self, source: Option<u32>) -> Housed {
        source
            .and_then(|source| self.prop_housing.get(source as usize))
            .copied()
            .unwrap_or(Housed::NOWHERE)
    }

    /// The part of a building `placed` stands in, by the floor it stands on.
    pub fn housing(&self, placed: &PropPlacement) -> Housed {
        self.housing_at(placed.at, placed.rise)
    }

    /// The part of a building what lies `over` the ground at `at` is in, by the floor under it.
    pub fn housing_at(&self, at: Pos<Meters>, over: Meters) -> Housed {
        housing(&self.stood_on, &self.heights, (at, over))
    }

    /// The props placed one by one in the area's scene.
    pub fn placed_props(&self) -> impl Iterator<Item = &PropPlacement> {
        self.prop_sources.iter().filter_map(|module| match module {
            LaidModule::Prop(prop) => Some(prop),
            _ => None,
        })
    }

    /// The props standing within `rect`, placed and scattered, in the order of the modules
    /// standing them.
    pub fn props_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .map(|(_, placed)| placed)
            .collect()
    }

    /// The props the area's strewn patches strew within `rect`, each with the module that strews
    /// it by its place among the placed modules, in the order of the patches.
    pub fn strewn_by_module_within(&self, rect: Rect<Meters>) -> Vec<(u32, PropPlacement)> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], LaidModule::Strewn(_))
            })
            .map(|(source, placed)| (self.prop_brought_by[source as usize], placed))
            .collect()
    }

    /// The props the area's strewn patches strew within `rect`, in the order of the patches.
    pub fn strewn_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], LaidModule::Strewn(_))
            })
            .map(|(_, placed)| placed)
            .collect()
    }

    /// The footprints of the props, placed and scattered, and of those the area's objects stand
    /// as, that reach into `rect`; some may lie a little outside it.
    pub fn footprints_within(&self, rect: Rect<Meters>) -> Vec<Obstacle> {
        let reach = self.strewn_reach.0;
        let scattered = self
            .strewn_within(rect.inflate(reach, reach))
            .into_iter()
            .flat_map(|placed| {
                self.strew_clearing
                    .strewn_footprint(placed.prop)
                    .map(|footprint| footprint.outlines(placed.at, placed.yaw, placed.scale))
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |outline| Obstacle {
                        outline,
                        placed: placed.clone(),
                    })
            });
        self.footprint_index
            .within(rect)
            .map(|footprint| self.footprints[footprint].clone())
            .chain(scattered)
            .collect()
    }

    /// How high the tallest prop of its storey taking up what is stood on at `at` stands
    /// there, as its model tells it; none where no footprint of the storey covers the point.
    pub fn top_over(&self, content: &Content, at: StoreyPos) -> Option<Meters> {
        let StoreyPos { pos: at, storey } = at;
        self.footprints_within(Rect::new(at, Size::zero()))
            .into_iter()
            .filter(|obstacle| {
                inside_outline(&obstacle.outline, at) && self.storey_of(&obstacle.placed) == storey
            })
            .filter_map(|obstacle| {
                let model = obstacle.placed.prop.get(content).info(content)?;
                let stands = self
                    .snap_surfaces
                    .stand((&self.heights, &self.liquid), &obstacle.placed);
                let local = stands.into_model(at, stands.foot).xz();
                let height = model.top.over(local)?;
                Some(Meters(
                    stands.out_of_model(Vec3::new(local.x, height, local.y)).y,
                ))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Whether the top tiles of every ground of the area are in memory already.
    pub fn tops_read(&self) -> bool {
        self.heights.top_read()
            && self.paint.top_read()
            && self.liquid.top_read()
            && self.liquid_map.top_read()
            && self.rain.top_read()
            && self.warmth.top_read()
    }

    /// Reads into memory the top tile of each of its grounds, where they stay, so no read of
    /// them on a frame works out what the files under them say: what a view of the area does
    /// before it shows the area.
    pub fn read_tops(&self) {
        let reads: [&(dyn Fn() -> Result<(), ContentProblem> + Sync); 6] = [
            &|| self.heights.read_top(),
            &|| self.paint.read_top(),
            &|| self.liquid.read_top(),
            &|| self.liquid_map.read_top(),
            &|| self.rain.read_top(),
            &|| self.warmth.read_top(),
        ];
        read_side_by_side(&reads);
    }

    pub fn ground_size(&self) -> GroundSize {
        self.heights.size()
    }

    /// The props standing within `rect`, each with the place among `prop_sources` of the module
    /// standing it.
    fn sourced_within(
        &self,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = (u32, PropPlacement)> + use<> {
        let ground = self.size.bounds();
        self.sources_by_chunk
            .sourced_props_within(&scenery::expand::SceneryChunk::within(ground, rect))
            .into_iter()
            .filter(move |(_, _, placed)| rect.contains(placed.at))
            .map(|(source, _, placed)| (source, placed))
    }

    /// The objects and residents of the area's scene anchored in `chunk`, as indices among its
    /// placed modules: what comes to life as the chunk comes to be held.
    pub fn modules_in(&self, chunk: Chunk) -> &[u32] {
        self.modules_by_chunk.get(&chunk).map_or(&[], Vec::as_slice)
    }

    /// The spawners of the area's scene that spawn on ground of `chunk`, as indices among its
    /// placed modules, in their order in the scene.
    pub fn spawners_reaching(&self, chunk: Chunk) -> Vec<u32> {
        let ground = chunk.rect();
        let mut reaching: Vec<u32> = self
            .spawner_index
            .within(ground)
            .map(|found| &self.spawners[found])
            .filter(|(_, stocked)| chunk.share_of(stocked.ground.bounds) > 0.0)
            .map(|(index, _)| *index)
            .collect();
        reaching.sort_unstable();
        reaching
    }

    /// What the `module`th of the area's placed modules keeps stocked by a count, where it
    /// keeps anything so: a spawner, or a population laid as a counted patch.
    pub fn stocked(&self, module: u32) -> Option<&Stocked> {
        let at = self
            .spawners
            .binary_search_by_key(&module, |(index, _)| *index)
            .ok()?;
        Some(&self.spawners[at].1)
    }

    /// Everything the area's scene keeps stocked by a count, each with its place among the
    /// placed modules, in their order.
    pub fn all_stocked(&self) -> impl Iterator<Item = (u32, &Stocked)> {
        self.spawners
            .iter()
            .map(|(module, stocked)| (*module, stocked))
    }

    /// The populations the area's scene lays by their thickness.
    pub fn thick_populations(&self) -> impl Iterator<Item = &ThickPopulation> + '_ {
        self.populations.iter()
    }

    /// The population the `module`th of the area's placed modules lays by its thickness.
    pub fn thick_population(&self, module: u32) -> Option<&ThickPopulation> {
        let at = self
            .populations
            .binary_search_by_key(&module, |laid| laid.module)
            .ok()?;
        Some(&self.populations[at])
    }

    /// What a foot put down by a body standing at `at` sounds like: over the ground's storey
    /// the floor laid there, and on it the deck laid there where it says, else the liquid's
    /// surface where liquid stands over the ground, and else the terrain painting most of the
    /// cell.
    pub fn footstep_at(&self, at: impl Into<StoreyPos>) -> Option<&SfxId> {
        let StoreyPos { pos: at, storey } = at.into();
        if !storey.is_ground() {
            return self.floor_footstep(at, storey);
        }
        let cell = self.size.grid().cell_under(at)?;
        if let Some((deck, _)) = self.stood_on.deck_at(at) {
            return Some(
                self.deck_steps[deck]
                    .as_ref()
                    .unwrap_or_else(|| &self.underfoot_of(self.laid().dominant(cell)).footstep),
            );
        }
        let wading = self
            .wading
            .get(usize::from(self.liquid_map.at(at)))
            .filter(|_| self.liquid.depth_at(&self.heights, at).0 > 0.0);
        Some(wading.unwrap_or_else(|| &self.underfoot_of(self.laid().dominant(cell)).footstep))
    }

    /// How much of the ground within `reach` of `at` each of the area's terrains covers, 0 none
    /// to 1 all of it, by its index among them.
    pub fn ground_shares(&self, at: Pos<Meters>, reach: Meters) -> Vec<f32> {
        let mut shares = vec![0.0; self.terrains.len()];
        if shares.is_empty() || reach.0 <= 0.0 {
            return shares;
        }
        let finest = reach.0 * f64::from(SAMPLES_PER_METER) / f64::from(GROUND_SHARE_GRAIN);
        let level = (finest.max(1.0).log2().floor() as u8).min(self.paint.top());
        let spacing = f64::from(1u32 << level) / f64::from(SAMPLES_PER_METER);
        let (column, row) = self.paint.pixel_at(at - Offset::splat(reach.0));
        let first = (i64::from(column >> level), i64::from(row >> level));
        let across = (2.0 * reach.0 / spacing).ceil() as u32 + 1;
        let laid = self.laid().block_at(level, first, across, across);
        let mut counted = 0u32;
        for (at_index, terrain) in laid.into_iter().enumerate() {
            let (x, y) = (at_index as u32 % across, at_index as u32 / across);
            let middle = Pos::new(
                GROUND_ORIGIN.x + (first.0 as f64 + f64::from(x) + 0.5) * spacing,
                GROUND_ORIGIN.y + (first.1 as f64 + f64::from(y) + 0.5) * spacing,
            );
            if middle.distance_to(at) > reach.0 {
                continue;
            }
            counted += 1;
            if let Some(share) = shares.get_mut(usize::from(terrain)) {
                *share += 1.0;
            }
        }
        for share in &mut shares {
            *share /= counted.max(1) as f32;
        }
        shares
    }

    /// Where a character lands in the area with nowhere else to go: the walkable ground nearest its
    /// middle, within a tile of it.
    pub fn fallback_spawn(&self) -> Pos<Meters> {
        let middle = self.center();
        self.walk().nearest(middle).unwrap_or(middle)
    }

    pub fn center(&self) -> Pos<Meters> {
        Pos::new(
            (self.size.width / 2.0).floor(),
            (self.size.height / 2.0).floor(),
        )
    }

    /// What the terrain painted with `index` is underfoot; past the area's terrains, its last.
    fn underfoot_of(&self, index: u8) -> &walk::Underfoot {
        &self.underfoot[usize::from(index).min(self.underfoot.len() - 1)]
    }
}

/// How far under a floor the foot of a prop may stand and the prop still stand on the floor.
const STANDS_WITHIN: f64 = 0.25;

/// The floor over the ground what lies `over` what is stood on at `at` on the ground's storey
/// stands on: the highest lying there that it lies no lower than, none for what is on the
/// ground's storey.
fn floor_under<'a>(
    stood: &'a StoodOn,
    heights: &Heightfield,
    (at, over): (Pos<Meters>, Meters),
) -> Option<&'a UpperFloor> {
    let mut round = stood
        .floors_within(Rect::from_points([at]))
        .filter(|floor| inside_outline(&floor.outline, at))
        .peekable();
    round.peek()?;
    let under = stood
        .deck_at(at)
        .map_or_else(|| heights.height_at(at), |(_, deck)| deck.height_at(at));
    let foot = under.0 + over.0;
    round
        .filter(|floor| floor.height.0 <= foot + STANDS_WITHIN)
        .max_by_key(|floor| floor.storey)
}

/// The part of a building what lies `over` the ground at `at` is in: the storey of the floor
/// under it, where a building's roof or storeys lie over that floor.
fn housing(stood: &StoodOn, heights: &Heightfield, placed: (Pos<Meters>, Meters)) -> Housed {
    floor_under(stood, heights, placed)
        .and_then(|floor| Some(Housed::on(floor.under?, floor.storey.0)))
        .unwrap_or(Housed::NOWHERE)
}

/// How many readings of the ground a reach holds at the least, so a terrain's share of the ground
/// near a place moves by a step too small to hear as the place moves.
const GROUND_SHARE_GRAIN: u32 = 16;

pub fn load(content: &Content, area: AreaId) -> &Area {
    shared(content, area)
}

/// The area at `area` as it last stood, where it could be built, to keep beside the content it came
/// from.
pub fn loaded(content: &Content, area: AreaId) -> Option<&Arc<Area>> {
    standing(content, area)?.stood.as_ref()?.area.as_ref()
}

/// The area as `load` gives it, to keep beside the content it came from.
pub fn shared(content: &Content, area: AreaId) -> &Arc<Area> {
    loaded(content, area).unwrap_or_else(|| panic!("area {} failed to load", area.path(content)))
}

/// What the editor pictures: an area, a saved group on ground of its own, a prop standing in the
/// middle of a stage, the bare stage for a rig the editor stands on it, a liquid over each bed it
/// lies on, a stretch of a terrain with what grows on it, or a sample of what a kind of wall,
/// floor, way or building builds. A liquid and a terrain lie under the whole weather of the area
/// they are lit as, whatever its spells bring, for a view to show them under a weather it picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pictured {
    Area(AreaId),
    Group(GroupId),
    Prop(prop::PropId),
    Stage,
    Liquid(LiquidId),
    Weather(WeatherId),
    Terrain(TerrainId, PicturedAir),
    Built(BuiltKind),
}

/// The air over a pictured stretch of terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PicturedAir {
    /// Warm enough for nothing to freeze and for all that falls there to fall as rain.
    Mild,
    /// Cold enough for all that falls there to fall as snow, where its weather has snow.
    Freezing,
}

/// A kind of what is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltKind {
    Wall(WallId),
    Floor(FloorId),
    Way(WayId),
    Building(BuildingId),
}

/// How wide the dry shore of a pictured liquid is, how far out from it the liquid's bed runs, and
/// how wide the band of each bed it is pictured over is.
pub const PICTURED_SHORE: Meters = Meters(4.0);
pub const PICTURED_REACH: Meters = Meters(28.0);
pub const PICTURED_BED: Meters = Meters(4.0);
/// How many times its clarity deep a pictured liquid stands where its bed ends: deep enough to
/// show the colour of its depths.
pub const PICTURED_CLARITIES: f64 = 2.0;

/// How deep a pictured liquid of `clarity` stands `out` from its shore: nothing at the shore,
/// deepening faster the farther out, so the shallows, where a liquid's colour turns, take most of
/// the picture.
fn pictured_depth(clarity: Meters, out: Meters) -> Meters {
    let share = (out.0 / PICTURED_REACH.0).clamp(0.0, 1.0);
    Meters(PICTURED_CLARITIES * clarity.0 * share * share)
}

/// How far out from its shore a pictured liquid of `clarity` stands `depth` deep.
pub fn pictured_out(clarity: Meters, depth: Meters) -> Meters {
    let share = depth.0 / (PICTURED_CLARITIES * clarity.0);
    Meters(PICTURED_REACH.0 * share.clamp(0.0, 1.0).sqrt())
}

/// The areas that paint `terrain`.
pub fn painting(content: &Content, terrain: TerrainId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.terrains.number_of(terrain).is_some())
    })
}

/// The areas that lay `liquid`.
pub fn laying(content: &Content, liquid: LiquidId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.liquids.number_of(liquid).is_some())
    })
}

/// The beds `liquid` is pictured over: every terrain of the areas that lay it, the tiles
/// of the practice ground when none does.
pub fn pictured_beds(content: &Content, liquid: LiquidId) -> Vec<TerrainId> {
    let mut beds = Vec::new();
    for area in laying(content, liquid) {
        let Some(def) = content.table::<AreaDef>().get(area) else {
            continue;
        };
        for terrain in def.terrains.in_order() {
            if !beds.contains(&terrain) {
                beds.push(terrain);
            }
        }
    }
    if beds.is_empty() {
        beds.extend(PracticeGround::of(content).map(|ground| ground.tiles[0]));
    }
    beds.truncate(MAX_TERRAINS);
    beds
}

/// The flat ground a terrain is pictured on with what grows on it: wide enough for its clumps and
/// glades to show.
pub const TERRAIN_STAGE: GroundSize = GroundSize {
    width: 40,
    height: 40,
};

/// The ground a sample of what is built stands on, which rises through its middle for a floor to
/// lie level over and a way to climb.
pub const BUILT_STAGE: GroundSize = GroundSize {
    width: 24,
    height: 24,
};

/// How high the ground of a sample rises.
const SAMPLE_RISE: Meters = Meters(1.5);
/// How high the face is that a sample of steps goes up.
pub const SAMPLE_FACE: Meters = Meters(3.0);
/// How far south the face stands, in metres.
const SAMPLE_FACE_AT: f64 = 12.0;

/// How the ground of a sample rises from its south to its north.
#[derive(Clone, Copy)]
enum SampleRise {
    Level,
    Slope,
    /// Steeply, for steps standing by themselves to go up over `run` of ground before it.
    Face {
        run: Meters,
    },
}

impl SampleRise {
    fn under(content: &Content, kind: BuiltKind) -> SampleRise {
        match kind {
            BuiltKind::Wall(_) | BuiltKind::Building(_) => SampleRise::Level,
            BuiltKind::Floor(_) => SampleRise::Slope,
            BuiltKind::Way(way) => {
                let def = way.get(content);
                let steps = def.steps.as_ref().filter(|_| def.is_steps());
                steps.map_or(SampleRise::Slope, |steps| SampleRise::Face {
                    run: if steps.climbed.is_some() {
                        Meters(0.4)
                    } else {
                        Meters(SAMPLE_FACE.0 * 1.5)
                    },
                })
            }
        }
    }

    fn at(self, south: f64) -> Meters {
        match self {
            SampleRise::Level => Meters(0.0),
            SampleRise::Slope => Meters(SAMPLE_RISE.0 * ((16.0 - south) / 8.0).clamp(0.0, 1.0)),
            SampleRise::Face { .. } => {
                let samples = f64::from(SAMPLES_PER_METER);
                Meters(SAMPLE_FACE.0 * ((SAMPLE_FACE_AT - south) * samples).clamp(0.0, 1.0))
            }
        }
    }
}

/// The flat ground a saved group is worked on and pictured on, far wider than a group reaches.
pub const GROUP_STAGE: GroundSize = GroundSize {
    width: 128,
    height: 128,
};

/// Where a saved group's foot stands on its stage.
pub const GROUP_FOOT: Pos<Meters> = Pos::new(64.0, 64.0);

/// What a scene makes, as the editor shows it.
pub struct Picture {
    /// The area the scene makes with the nodes kept in it, as the game builds it.
    pub area: Arc<Area>,
    pub placed: Vec<Flattened>,
}

/// Which module nodes a picture draws, each named by its path as `group::flatten_kept` names
/// it.
#[derive(Clone, Copy)]
pub enum Kept<'a> {
    All,
    Only(&'a dyn Fn(&[&str]) -> bool),
}

/// The picture of the bare stage, which stands in every content that has one.
pub fn bare_stage(content: &Content) -> Option<Picture> {
    let ground = PracticeGround::of(content)?.area;
    Some(Picture {
        area: loaded(content, ground)?.clone(),
        placed: placed(content, ground).to_vec(),
    })
}

/// The picture of `pictured`, drawing the module nodes `kept`. A saved group is pictured with
/// its foot at the middle of flat ground of its own. An area with every node kept is the one
/// that stands.
pub fn picture(
    content: &Content,
    pictured: Pictured,
    kept: Kept,
    off: &OffFrame,
) -> Option<Picture> {
    if let (Pictured::Area(id), Kept::All) = (pictured, kept)
        && !is_behind(content, id)
        && let Some(area) = loaded(content, id)
    {
        return Some(Picture {
            area: area.clone(),
            placed: placed(content, id).to_vec(),
        });
    }
    let mut errors = Vec::new();
    let stage = |size: GroundSize| FlattenedOnto {
        bounds: size.bounds(),
        terrains: None,
    };
    let keep: &dyn Fn(&[&str]) -> bool = match kept {
        Kept::All => &|_| true,
        Kept::Only(keep) => keep,
    };
    let practice = PracticeGround::of(content);
    let (ground, flattening) = match pictured {
        Pictured::Area(id) => {
            return picture_of(content, content.table::<AreaDef>().get(id)?, kept, off);
        }
        Pictured::Stage => {
            return picture(content, Pictured::Area(practice?.area), kept, off);
        }
        Pictured::Group(id) => {
            let ground = Ground {
                paint: practice::tiled(GROUP_STAGE),
                ..Ground::flat(GROUP_STAGE, practice?.tiles.to_vec())
            };
            let flattening = group::flatten_group(content, id, GROUP_FOOT, keep, &mut errors);
            let laid = flattening.modules.iter().map(|placed| &placed.module);
            (ground.with_laid(content, laid, None), flattening)
        }
        Pictured::Weather(id) => {
            let mut ground = Ground {
                paint: practice::tiled(PRACTICE_SIZE),
                ..Ground::flat(PRACTICE_SIZE, practice?.tiles.to_vec())
            };
            if let Some(under) = content
                .table::<AreaDef>()
                .rows()
                .find(|area| area.weather == id)
            {
                ground.light = under.light.clone();
            }
            ground.weather = id.get(content).clone();
            (
                ground,
                group::flatten_kept(content, &[], stage(PRACTICE_SIZE), keep, &mut errors),
            )
        }
        Pictured::Liquid(liquid) => {
            let def = content.table::<LiquidDef>().get(liquid)?;
            let beds = pictured_beds(content, liquid);
            let lit_as =
                laying(content, liquid).find_map(|area| content.table::<AreaDef>().get(area));
            let size = GroundSize {
                width: (PICTURED_SHORE.0 + PICTURED_REACH.0) as u32,
                height: (beds.len() as u32 * PICTURED_BED.0 as u32).max(MIN_SIDE),
            };
            let relief = Relief {
                lowest: Meters(-pictured_depth(def.clarity, PICTURED_REACH).0 - 1.0),
                highest: Meters(8.0),
                detail: 0,
                roughness: 0,
            };
            let clarity = def.clarity;
            let band = PICTURED_BED.0 as u32 * SAMPLES_PER_METER;
            let last = beds.len().saturating_sub(1) as u32;
            let mut ground = Ground {
                liquids: vec![liquid],
                heights: Heightfield::from_fn(size, relief, |column, _| {
                    let out = f64::from(column) / f64::from(SAMPLES_PER_METER) - PICTURED_SHORE.0;
                    if out < 0.0 {
                        Meters(-out * SHORE_RISE)
                    } else {
                        Meters(-pictured_depth(clarity, Meters(out)).0)
                    }
                }),
                paint: PaintMap::from_fn(size, |_, row| (row / band).min(last) as u8),
                liquid: LiquidSurface::from_fn(size, relief, |_, _| Meters(0.0)),
                ..Ground::flat(size, beds)
            };
            if let Some(area) = lit_as {
                ground.lit_as(content, area);
                ground.air = area.air;
            }
            (
                ground,
                group::flatten_kept(content, &[], stage(size), keep, &mut errors),
            )
        }
        Pictured::Terrain(terrain, air) => {
            let mut ground = Ground::flat(TERRAIN_STAGE, vec![terrain]);
            if let Some(area) =
                painting(content, terrain).find_map(|area| content.table::<AreaDef>().get(area))
            {
                ground.lit_as(content, area);
            }
            ground.air = match air {
                PicturedAir::Mild => None,
                PicturedAir::Freezing => ground.weather.snow.as_ref().map(|snow| Air {
                    warmth: Celsius(snow.below.0 - 1.0),
                    lapse: Celsius(0.0),
                }),
            };
            (
                ground,
                group::flatten_kept(content, &[], stage(TERRAIN_STAGE), keep, &mut errors),
            )
        }
        Pictured::Built(kind) => {
            let rises = SampleRise::under(content, kind);
            let relief = Relief {
                lowest: Meters(-4.0),
                highest: Meters(8.0),
                detail: 0,
                roughness: 0,
            };
            let ground = Ground {
                heights: Heightfield::from_fn(BUILT_STAGE, relief, |_, row| {
                    let south = f64::from(row) / f64::from(SAMPLES_PER_METER);
                    rises.at(south)
                }),
                paint: practice::tiled(BUILT_STAGE),
                liquid: LiquidSurface::dry(BUILT_STAGE, relief),
                ..Ground::flat(BUILT_STAGE, practice?.tiles.to_vec())
            };
            let sample = [scene::SceneNode::module(sample_of(content, kind))];
            let onto = stage(BUILT_STAGE);
            let flattening = group::flatten_kept(content, &sample, onto, keep, &mut errors);
            let laid = flattening.modules.iter().map(|placed| &placed.module);
            (ground.with_laid(content, laid, None), flattening)
        }
        Pictured::Prop(id) => {
            let ground = Ground {
                paint: practice::tiled(PRACTICE_SIZE),
                ..Ground::flat(PRACTICE_SIZE, practice?.tiles.to_vec())
            };
            let standing = Thing::of(id, PRACTICE_SIZE.bounds().center());
            let placed = standing.placed();
            let nodes = [scene::SceneNode::module(AreaModule::Thing(standing))];
            let onto = stage(PRACTICE_SIZE);
            let mut flattening = group::flatten_kept(content, &nodes, onto, keep, &mut errors);
            // What a prop is used for shows in play alone: its picture is of how it stands.
            for flattened in &mut flattening.modules {
                if let (LaidModule::Object(_), Some(placed)) = (&flattened.module, &placed) {
                    flattened.module = LaidModule::Prop(placed.clone());
                }
            }
            (ground, flattening)
        }
    };
    stood_on(content, ground, flattening)
}

/// The picture of `def` as an area of `content`, though it need not be one that loaded, drawing
/// the module nodes `kept`.
pub fn picture_of(content: &Content, def: &AreaDef, kept: Kept, _: &OffFrame) -> Option<Picture> {
    let keep: &dyn Fn(&[&str]) -> bool = match kept {
        Kept::All => &|_| true,
        Kept::Only(keep) => keep,
    };
    let modules = flattened_scene(content, def, keep);
    let (area, placed) = stand_on_ground(content, def, modules, None)?;
    Some(Picture {
        area: Arc::new(area),
        placed,
    })
}

/// The modules the scene of `def` lays with the nodes `keep` keeps, each dressed as it stands.
fn flattened_scene(
    content: &Content,
    def: &AreaDef,
    keep: &dyn Fn(&[&str]) -> bool,
) -> Vec<Flattened> {
    let terrains = def.terrains.in_order();
    let onto = def.flattened_onto(&terrains);
    let mut flattening = group::flatten_kept(content, &def.scene, onto, keep, &mut Vec::new());
    flattening.dress(content, def.light.sun.map(|sun| sun.azimuth));
    flattening.modules
}

/// The area `modules`, flattened from the scene of `def`, make on its ground, and the modules as
/// they stand there.
fn stand_on_ground(
    content: &Content,
    def: &AreaDef,
    mut modules: Vec<Flattened>,
    before: Option<&AreaBefore>,
) -> Option<(Area, Vec<Flattened>)> {
    stand_from_ground(&def.heights, &mut modules);
    let laid = modules.iter().map(|placed| &placed.module);
    let ground = def.ground(content, laid, before);
    stand(content, &ground, modules, before)
}

/// The picture of what is flattened, standing on `ground`.
fn stood_on(
    content: &Content,
    ground: Ground,
    mut flattening: group::Flattening,
) -> Option<Picture> {
    flattening.dress(content, ground.light.sun.map(|sun| sun.azimuth));
    stand_from_ground(&ground.heights, &mut flattening.modules);
    let (area, placed) = stand(content, &ground, flattening.modules, None)?;
    Some(Picture {
        area: Arc::new(area),
        placed,
    })
}

/// The area `modules` make on `ground`, and the modules as they stand on it, where the area may
/// have stood `before`.
fn stand(
    content: &Content,
    ground: &Ground,
    mut modules: Vec<Flattened>,
    before: Option<&AreaBefore>,
) -> Option<(Area, Vec<Flattened>)> {
    let decks = laid::LaidDecks::of(content, ground, &modules);
    stand_on_storeys(ground, &decks.stood, &mut modules);
    let defs = region_defs(&modules);
    let regions = (before.and_then(|before| before.regions(&defs)))
        .unwrap_or_else(|| Arc::new(Regions::of(&defs).0));
    let bodies = Bodies::of(content)?;
    let area = build_area(content, ground, bodies, &modules, decks, regions);
    if let Some(before) = before {
        before.lends_grown(content, &area);
    }
    Some((area, modules))
}

/// A piece of what `kind` builds, in the middle of its stage: a wall round a corner, a floor out
/// over a slope, a way that bends up it, or a house of two storeys with its door in front.
fn sample_of(content: &Content, kind: BuiltKind) -> AreaModule {
    let points = |points: &[(f64, f64)]| -> Vec<Pos<Meters>> {
        points.iter().map(|&(x, y)| Pos::new(x, y)).collect()
    };
    match kind {
        BuiltKind::Wall(wall) => AreaModule::Wall(WallRun {
            name: None,
            wall,
            points: points(&[(9.0, 10.0), (15.0, 10.0), (15.0, 12.0)]),
            left_out: Vec::new(),
        }),
        BuiltKind::Floor(floor) => AreaModule::Floor(Floor {
            name: None,
            floor,
            outline: points(&[(9.0, 10.0), (15.0, 10.0), (15.0, 14.0), (9.0, 14.0)]),
            height: SAMPLE_RISE,
            storey: Storey::GROUND,
            left_out: Vec::new(),
        }),
        BuiltKind::Way(way) => AreaModule::Way(Way {
            name: None,
            way,
            points: match SampleRise::under(content, kind) {
                SampleRise::Face { run } => {
                    points(&[(12.0, SAMPLE_FACE_AT + run.0), (12.0, SAMPLE_FACE_AT)])
                }
                _ => points(&[(8.0, 17.0), (13.0, 15.0), (12.0, 6.0)]),
            },
            width: None,
            storeys: [Storey::GROUND; 2],
            left_out: Vec::new(),
        }),
        BuiltKind::Building(building) => {
            let upstairs = BuildingStorey::default();
            let ground = BuildingStorey {
                rooms: vec![vec![
                    Lattice(0, 0),
                    Lattice(12, 0),
                    Lattice(12, 10),
                    Lattice(0, 10),
                ]],
                openings: vec![BuildingOpening {
                    at: Lattice(6, 10),
                    prop: None,
                    up: Meters(0.0),
                    passes: None,
                    when: None,
                }],
                ..BuildingStorey::default()
            };
            AreaModule::Building(Building {
                name: None,
                building,
                at: Pos::new(9.0, 9.0),
                turn: Degrees(0.0),
                base: None,
                roof: None,
                roof_turns: 0,
                left_out: Vec::new(),
                storeys: vec![ground, upstairs],
            })
        }
    }
}

pub fn of(world: &World, entity: Entity) -> Option<&Area> {
    of_in(world.resource::<Content>(), world, entity)
}

pub fn of_in<'c>(content: &'c Content, world: &World, entity: Entity) -> Option<&'c Area> {
    let area = world.get::<AreaTag>(entity)?.area;
    Some(load(content, area))
}

fn flatten_all(loading: &mut Loading) {
    let content = loading.content();
    let mut placed: Vec<Vec<Flattened>> = content.table::<AreaDef>().by_id(|_| Vec::new());
    // What is wrong in a group's file is told there once, however many copies there are of it.
    let mut told: BTreeSet<(String, String)> = BTreeSet::new();
    let mut tell = |loading: &mut Loading, (file, pointer): (String, String), problem| {
        if told.insert((file.clone(), pointer.clone())) {
            loading.json_error(&file, &pointer, problem);
        }
    };
    let mut loaded: BTreeSet<GroupId> = BTreeSet::new();
    for (id, _) in loading.rows::<GroupDef>(&content) {
        if loading.lays_unruly::<GroupDef, NpcDef>(&content, id) {
            continue;
        }
        let mut errors = Vec::new();
        let flattening = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut errors);
        if errors.is_empty() {
            loaded.insert(id);
        }
        for error in errors.into_iter().chain(flattening.refused) {
            tell(
                loading,
                error.at.site(&content, SceneOf::Group(id)),
                error.problem,
            );
        }
    }
    for (id, def) in loading.rows::<AreaDef>(&content) {
        if loading.lays_unruly::<AreaDef, NpcDef>(&content, id) {
            loading.fail(id);
            continue;
        }
        let mut errors = Vec::new();
        let terrains = def.terrains.in_order();
        let onto = def.flattened_onto(&terrains);
        let mut flattening = group::flatten(&content, &def.scene, onto, &mut errors);
        let noon = def.light.sun.map(|sun| sun.azimuth);
        flattening.dress(&content, noon);
        let mut parts: HashMap<Option<TileAt>, usize> = HashMap::new();
        for placed in &flattening.modules {
            let tile = placed.module.anchor().map(|at| def.size.tile_at(at));
            *parts.entry(tile).or_insert(0) += 1;
        }
        if let Some(most) = parts
            .values()
            .copied()
            .max()
            .filter(|&most| most > group::MAX_AREA_PARTS)
        {
            errors.push(FlattenError {
                at: FlattenAt::Scene(String::new()),
                problem: ContentProblem::new(
                    "too many parts",
                    format!("{most} modules after flattening on one tile of ground"),
                    format!(
                        "at most {} a {} m tile of ground, and as many bound to no stretch of it",
                        group::MAX_AREA_PARTS,
                        TILE_SIDE.0
                    ),
                ),
            });
        }
        let lays_a_failed_group = (flattening.groups.iter()).any(|group| !loaded.contains(group));
        if !errors.is_empty() || lays_a_failed_group {
            loading.fail(id);
        }
        for error in errors.into_iter().chain(flattening.refused) {
            tell(
                loading,
                error.at.site(&content, SceneOf::Area(id)),
                error.problem,
            );
        }
        placed[id.index()] = flattening.modules;
    }
    let standing = placed.into_iter().map(|flattened| {
        Arc::new(AreaStanding {
            stood: None,
            behind: Some(AreaBehind {
                flattened,
                stood_in: None,
            }),
        })
    });
    loading.built(Areas(standing.collect()));
}

/// Lays the scene of every area that may differ as it is to stand, the others standing as they do.
fn stand_again(loading: &mut Loading) {
    let content = loading.content();
    let differing: HashSet<AreaId> = loading
        .rows_past::<AreaDef, NpcDef>(&content)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let stood = &content.built::<Areas>().0;
    let was = loading.followed().unwrap_or(&content);
    let areas = content.table::<AreaDef>();
    let rows: Vec<(AreaId, &AreaDef)> = areas.iter().collect();
    let laid_anew = |(id, def): (AreaId, &AreaDef)| {
        let last = stood.get(id.index());
        if last.is_some() && !differing.contains(&id) {
            return None;
        }
        let flattened = flattened_scene(&content, def, &|_| true);
        let last = last.map(Arc::as_ref);
        Some((id, Arc::new(AreaStanding::after(was, last, flattened))))
    };
    let laid: HashMap<AreaId, Arc<AreaStanding>> =
        rows.into_par_iter().filter_map(laid_anew).collect();
    let standing = areas.by_id(|id| laid.get(&id).unwrap_or_else(|| &stood[id.index()]).clone());
    loading.built(Areas(standing));
}

/// Follows the sky conditions of everything read again beside those followed already.
fn follow_skies(loading: &mut Loading) {
    let content = loading.content();
    let mut sky = content.built::<SkyTable>().clone();
    // What is wrong with any of them, a load tells.
    for (id, _) in loading.rows::<AreaDef>(&content) {
        check_modules(&content, SceneOf::Area(id), laid(&content, id), &mut sky);
    }
    for (id, _) in loading.rows::<GroupDef>(&content) {
        let alone = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut Vec::new());
        check_modules(&content, SceneOf::Group(id), &alone.modules, &mut sky);
    }
    follow_things(loading, &content, &mut sky);
    loading.built(sky);
}

/// Lays what copies of saved groups bring at the heights their files give, which count from the
/// ground of `heights` under the foot of the copy.
fn stand_from_ground(heights: &Heightfield, modules: &mut [Flattened]) {
    for placed in modules {
        let Some(foot) = placed.foot else {
            continue;
        };
        let under = || heights.height_at(foot);
        match &mut placed.module {
            LaidModule::Floor(floor) => floor.height = floor.height + under(),
            LaidModule::Building(building) => {
                building.base = building.base.map(|base| base + under());
            }
            _ => {}
        }
    }
}

/// Stands each thing of `modules` that names a floor over the ground on that floor, telling of
/// each that names one no floor lies on where it stands.
fn stand_on_storeys(
    ground: &Ground,
    stood: &StoodOn,
    modules: &mut [Flattened],
) -> Vec<(usize, LaidFault)> {
    let mut faults = Vec::new();
    for (index, placed) in modules.iter_mut().enumerate() {
        let (Some(stands), Some(at)) = (placed.stands, placed.module.anchor()) else {
            continue;
        };
        let deck = stood.deck_at(at).map(|(_, deck)| deck.height_at(at));
        let over = if stands.storey.is_ground() {
            stands.lift
        } else {
            let lying: Vec<&UpperFloor> = stood
                .floors_within(Rect::from_points([at]))
                .filter(|floor| inside_outline(&floor.outline, at))
                .collect();
            let Some(floor) = lying.iter().find(|floor| floor.storey == stands.storey) else {
                let mut storeys: Vec<String> = std::iter::once(Storey::GROUND)
                    .chain(lying.iter().map(|floor| floor.storey))
                    .map(|storey| storey.number().to_string())
                    .collect();
                storeys.dedup();
                let has = match storeys.split_last() {
                    Some((last, rest)) if !rest.is_empty() => {
                        format!("{} and {last}", rest.join(", "))
                    }
                    _ => storeys.concat(),
                };
                faults.push((
                    index,
                    LaidFault {
                        field: "/storey",
                        rule: "no such floor",
                        found: format!("no storey {} there", stands.storey.number()),
                        expected: format!("a storey that lies there: {has}"),
                    },
                ));
                continue;
            };
            let under = deck.unwrap_or_else(|| ground.heights.height_at(at));
            Meters(floor.height.0 + stands.lift.0 - under.0)
        };
        match &mut placed.module {
            LaidModule::Prop(prop) => prop.rise = over,
            LaidModule::Object(object) => object.rise = over,
            LaidModule::Light(light) => {
                let raised = deck.map_or(0.0, |deck| deck.0 - ground.heights.height_at(at).0);
                light.height = Meters(light.height.0 + over.0 - stands.lift.0 + raised);
            }
            _ => {}
        }
    }
    faults
}

fn build_all(loading: &mut Loading) {
    let content = loading.content();
    let earlier = loading.earlier().cloned();
    // An area that can't be built still places what its scene lays, which the rules about what
    // an area holds judge it by.
    let mut areas: Vec<StandingArea> = content.table::<AreaDef>().by_id(|id| StandingArea {
        placed: laid(&content, id).to_vec(),
        area: None,
    });
    let mut rechecked: Vec<Rechecked> = areas.iter().map(|_| Rechecked::Whole).collect();
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    let bodies = Bodies::of(&content);
    let mut sky = SkyTable::default();
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let mut modules = std::mem::take(&mut areas[id.index()].placed);
        stand_from_ground(&def.heights, &mut modules);
        let laid = check_modules(&content, SceneOf::Area(id), &modules, &mut sky);
        for (file, error) in laid {
            if reported.insert((file.clone(), error.pointer.clone())) {
                loading.json_error(&file, &error.pointer, error.problem);
            }
        }
        let defs = region_defs(&modules);
        let regions = match regions_passed_earlier(loading, &content, id, &defs) {
            Some(regions) => regions,
            None => {
                let (regions, faults) = Regions::of(&defs);
                report_region_faults(&content, id, &modules, faults, loading);
                Arc::new(regions)
            }
        };
        let Some(bodies) = bodies else {
            areas[id.index()].placed = self::laid(&content, id).to_vec();
            continue;
        };
        let before = earlier.as_ref().and_then(|earlier| {
            let path = id.path(&content);
            let was = standing(earlier, earlier.by_path::<AreaDef>(path)?)?;
            let (stood_in, stood) = was.last_stood(earlier)?;
            AreaBefore::of(stood_in, path, stood)
        });
        let laid = modules.iter().map(|placed| &placed.module);
        let ground = def.ground(&content, laid, before.as_ref());
        let mut check = RowCheck::default();
        check_bounds(&content, ground.size, &modules, &mut check);
        let decks = laid::LaidDecks::of(&content, &ground, &modules);
        for (index, fault) in stand_on_storeys(&ground, &decks.stood, &mut modules) {
            check.error(
                module_pointer(&modules[index], fault.field),
                fault.rule,
                fault.found,
                fault.expected,
            );
        }
        let mut area = build_area(&content, &ground, bodies, &modules, decks, regions);
        if let Some(before) = &before {
            before.lends_grown(&content, &area);
        }
        if let Some(scripts) = content.try_built::<Scripts>() {
            area.warps = warp::warps_of(scripts, id, &modules);
        }
        check_placed(&content, id, &modules, &mut check);
        check_laid(&ground, &area, &modules, &mut check);
        let again = Rechecked::of(loading, &content, id, def, &modules);
        if !matches!(again, Rechecked::Nothing) {
            let earlier = (&again, before.as_ref());
            let counted = check_budgets(&content, (id, &area), &modules, earlier, &mut check);
            counted.keep(&content, id);
            area.counted = Some(Arc::new(counted));
        }
        let tiles = again.clone().of_tiles(loading, &content, id, def);
        if tiles.anything() {
            check_terrains(&content, id, def, &tiles, loading);
            check_liquids(&content, id, def, &tiles, loading);
            check_seams(&content, id, def, &tiles, loading);
        }
        if again.anything() {
            check_footing(&content, id, &area, &modules, &again, &mut check);
            check_lived(&content, &area, &modules, &again, &mut check);
            check_used(&content, &area, &modules, &again, &mut check);
        }
        rechecked[id.index()] = again;
        let scene = scene_file(id.path(&content));
        for error in check.into_errors() {
            loading.json_error(&scene, &error.pointer, error.problem);
        }
        areas[id.index()] = StandingArea {
            placed: modules,
            area: Some(Arc::new(area)),
        };
    }
    for (id, _) in loading.rows::<GroupDef>(&content) {
        let alone = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut Vec::new());
        let laid = check_modules(&content, SceneOf::Group(id), &alone.modules, &mut sky);
        for (file, error) in laid {
            if reported.insert((file.clone(), error.pointer.clone())) {
                loading.json_error(&file, &error.pointer, error.problem);
            }
        }
    }
    follow_things(loading, &content, &mut sky);
    loading.built(Areas(areas.into_iter().map(AreaStanding::of).collect()));
    loading.found(AreasRechecked(rechecked));
    loading.built(sky);
}

/// Follows the sky conditions props and terrains state, telling of each that can't be answered.
fn follow_things(loading: &mut Loading, content: &Content, sky: &mut SkyTable) {
    for (id, prop) in loading.rows::<PropDef>(content) {
        let mut check = RowCheck::default();
        let effects = prop
            .effects
            .iter()
            .enumerate()
            .filter_map(|(index, effect)| {
                Some((format!("/effects/{index}/when"), effect.when.as_ref()?))
            });
        let door = prop
            .opening
            .iter()
            .filter_map(|opening| Some(("/opening/when".to_owned(), opening.when.as_ref()?)));
        let light = (prop.light.iter())
            .filter_map(|light| Some(("/light/when".to_owned(), light.when.as_ref()?)));
        let sound = (prop.sound.iter())
            .filter_map(|sound| Some(("/sound/when".to_owned(), sound.when.as_ref()?)));
        for (pointer, when) in effects.chain(door).chain(light).chain(sound) {
            if let Err(fault) = sky.follow(content, when) {
                check.error(pointer, fault.rule, format!("{when:?}"), fault.expected);
            }
        }
        loading.row_errors(id, check);
    }
    for (id, terrain) in loading.rows::<TerrainDef>(content) {
        let mut check = RowCheck::default();
        for (index, sound) in terrain.sounds.iter().enumerate() {
            if let Some(when) = &sound.when
                && let Err(fault) = sky.follow(content, when)
            {
                check.error(
                    format!("/sounds/{index}/when"),
                    fault.rule,
                    format!("{when:?}"),
                    fault.expected,
                );
            }
        }
        loading.row_errors(id, check);
    }
}

/// What is wrong with each of `modules`, flattened from the scene of `of`, by the files it names
/// and the sky it follows, each in the file it is written in.
fn check_modules(
    content: &Content,
    of: SceneOf,
    modules: &[Flattened],
    sky: &mut SkyTable,
) -> Vec<(String, RowError)> {
    let climbs: Vec<&Climb> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Climb(climb) => Some(climb),
            _ => None,
        })
        .collect();
    let mut found = Vec::new();
    for placed in modules {
        let (file, pointer) = placed.site(content, of);
        let mut check = RowCheck::default();
        match &placed.module {
            LaidModule::Building(building) => {
                building.check_made(content, &climbs, &pointer, &mut check);
            }
            LaidModule::Floor(floor) => floor.check_made(content, &pointer, &mut check),
            _ => {}
        }
        let light = placed.light.iter().filter_map(|light| light.when.as_ref());
        let whens = (placed.module.whens().into_iter())
            .chain(light.map(|when| ("/light/when".to_owned(), when)));
        for (field, when) in whens {
            if let Err(fault) = sky.follow(content, when) {
                let lives = matches!(
                    placed.module,
                    LaidModule::Spawner(_) | LaidModule::Population(_)
                );
                let expected = if lives && when.asks_about_a_player(content) {
                    life::LIVES_FOR_EVERYONE.to_owned()
                } else {
                    fault.expected
                };
                check.error(
                    format!("{pointer}{field}"),
                    fault.rule,
                    format!("{when:?}"),
                    expected,
                );
            }
        }
        let errors = check.into_errors().into_iter();
        found.extend(errors.map(|error| (file.clone(), error)));
    }
    found
}

/// Every number the paint names must be one of the area's terrains: a check over every tile of
/// the paint held to the rules `again`.
fn check_terrains(
    content: &Content,
    id: AreaId,
    def: &AreaDef,
    again: &Rechecked,
    loading: &mut Loading,
) {
    let under = |key: TileKey| again.reaches(key.rect(def.size), Meters(0.0));
    let painted = def.paint.names_said(under);
    for number in (0..=u8::MAX).filter(|number| painted.contains(*number)) {
        if def.terrains.get(number).is_none() {
            loading.json_error(
                fields_file(id.path(content)),
                "/terrains",
                ContentProblem::new(
                    "paint names a missing terrain",
                    format!("terrain {number}"),
                    format!(
                        "The paint names terrain {number}, and this area has none of that number."
                    ),
                ),
            );
        }
    }
}

/// Every number the liquid map names must be one of the area's liquids, in an area that keeps any
/// liquid: a check over every tile of the map held to the rules `again`. An area without liquid
/// names none, and its map says nothing.
fn check_liquids(
    content: &Content,
    id: AreaId,
    def: &AreaDef,
    again: &Rechecked,
    loading: &mut Loading,
) {
    let under = |key: TileKey| again.reaches(key.rect(def.size), Meters(0.0));
    let mapped = def.liquid_map.names_said(under);
    let wet = !def.liquid.is_dry();
    for number in 0..=u8::MAX {
        let named = mapped.contains(number) || number == 0 && wet;
        // A map of nothing but its first number names it only where liquid lies.
        let meant = wet || number > 0;
        if named && meant && def.liquids.get(number).is_none() {
            loading.json_error(
                fields_file(id.path(content)),
                "/liquids",
                ContentProblem::new(
                    "the liquid map names a missing liquid",
                    format!("liquid {number}"),
                    format!(
                        "The liquid map names liquid {number}, and this area has none of that \
                         number."
                    ),
                ),
            );
        }
    }
}

/// Tiles of heights and of liquid that lie beside each other must say the same along the edge they
/// share: a check of every pair held to the rules `again`.
fn check_seams(
    content: &Content,
    id: AreaId,
    def: &AreaDef,
    again: &Rechecked,
    loading: &mut Loading,
) {
    let under = |key: TileKey| again.reaches(key.rect(def.size), Meters(0.0));
    let grounds = [
        ("heights", HEIGHT, def.heights.seams_apart(under)),
        ("liquid", LIQUID, def.liquid.seams_apart(under)),
    ];
    for (what, spec, apart) in grounds {
        for (tile, other) in apart {
            loading.json_error(
                format!("{}/{}", id.path(content), spec.named(&tile.name(), "png")),
                "",
                ContentProblem::new(
                    "tiles apart",
                    format!("{what} {} and {}", tile.name(), other.name()),
                    format!(
                        "Two tiles of ground don't meet: {what} {} and {}.",
                        tile.name(),
                        other.name()
                    ),
                ),
            );
        }
    }
}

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
fn kept<T: GroundValue>(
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

/// Where each prop `stands` grow on `ground` stands that a skip of the ground's leaves out: the
/// one nearest it, among those `clearing` lets grow.
fn grown_left_out(ground: &Ground, stands: &Stands, clearing: &StrewClearing) -> Vec<Pos<Meters>> {
    let left_out = &ground.left_out;
    if left_out.is_empty() || stands.is_empty() {
        return Vec::new();
    }
    let laid = LaidGround {
        paint: &ground.paint,
        heights: &ground.heights,
        warmth: &ground.warmth,
        liquid: &ground.liquid,
        made: &ground.made_terrains,
    };
    let bounds = ground.size.meters().bounds();
    let reach = automatic::SKIP_REACH.0;
    let chunks: HashSet<scenery::expand::SceneryChunk> = left_out
        .iter()
        .flat_map(|&at| {
            let around = Rect::new(at, Size::zero()).inflate(reach, reach);
            scenery::expand::SceneryChunk::within(bounds, around).iter()
        })
        .collect();
    let grown: Vec<Pos<Meters>> = chunks
        .into_iter()
        .flat_map(|chunk| stands.props_in(laid, clearing, bounds, chunk))
        .map(|placed| placed.at)
        .collect();
    automatic::nearest_pieces(left_out, grown.iter().copied())
        .into_iter()
        .map(|index| grown[index])
        .collect()
}

/// The heights of a ground under what is laid on it.
#[derive(Clone)]
struct UnderLaid {
    /// As the files hold them.
    files: Heightfield,
    /// With the floors laid on the ground worked in, which a building stands on.
    floored: Heightfield,
}

/// The ground an area is built on: what its config and parts say before any module stands on it.
pub(super) struct Ground {
    size: GroundSize,
    steepest_walk: Degrees,
    terrains: Vec<TerrainId>,
    liquids: Vec<LiquidId>,
    made_terrains: MadeTerrains,
    /// The heights under what is laid on the ground, where anything laid on it shapes it: `heights`
    /// are those without.
    under: Option<UnderLaid>,
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
    rain: RainMap,
    warmth: WarmthMap,
    light: AreaLight,
    weather: WeatherDef,
    air: Option<Air>,
    /// The places it leaves out a prop it grows.
    left_out: Vec<Pos<Meters>>,
}

impl Ground {
    /// Level ground of `size` painted all over with the first of `terrains`, in broad daylight.
    fn flat(size: GroundSize, terrains: Vec<TerrainId>) -> Ground {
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
    fn lit_as(&mut self, content: &Content, area: &AreaDef) {
        self.light = area.light.clone();
        self.weather = area.weather.get(content).clone();
    }

    /// The heights a building stands on.
    fn built_on(&self) -> &Heightfield {
        self.under
            .as_ref()
            .map_or(&self.heights, |under| &under.floored)
    }

    /// The ground with what `modules` lay on it worked in: levelled and graded by the floors, the
    /// ways and the buildings, and painted with their terrains.
    fn with_laid<'a>(
        mut self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a LaidModule>,
        before: Option<&AreaBefore>,
    ) -> Ground {
        let modules: Vec<&LaidModule> = modules.into_iter().collect();
        // A way grades and paints only what lies dry of it.
        let depth = |at: Pos<Meters>| self.liquid.depth_at(&self.heights, at).0;
        let floor_levels: Vec<Groundwork> = modules
            .iter()
            .filter(|module| matches!(module, LaidModule::Floor(_)))
            .flat_map(|module| laid::groundwork(content, &self.heights, module, &depth))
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
                    laid::groundwork(content, &floored, module, &depth),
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

/// The regions of the area at `id` as the earlier thorough load that passed worked them out, where
/// its regions are written as `defs` are: no region of it then breaks a rule.
fn regions_passed_earlier(
    loading: &Loading,
    content: &Content,
    id: AreaId,
    defs: &[&RegionDef],
) -> Option<Arc<Regions>> {
    let earlier = loading.passed_earlier()?;
    let was = earlier.by_path::<AreaDef>(id.path(content))?;
    let area = loaded(earlier, was)?;
    (region_defs(placed(earlier, was)) == defs).then(|| area.regions.clone())
}

fn region_defs(modules: &[Flattened]) -> Vec<&RegionDef> {
    modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Region(region) => Some(region),
            _ => None,
        })
        .collect()
}

fn report_region_faults(
    content: &Content,
    id: AreaId,
    modules: &[Flattened],
    faults: Vec<RegionFault>,
    loading: &mut Loading,
) {
    let sites: Vec<&Flattened> = modules
        .iter()
        .filter(|placed| matches!(placed.module, LaidModule::Region(_)))
        .collect();
    for fault in faults {
        let (file, pointer) = sites[fault.region].site(content, SceneOf::Area(id));
        loading.json_error(&file, &format!("{pointer}{}", fault.field), fault.problem);
    }
}

fn check_inside(loading: &mut Loading) {
    let content = loading.content();
    for (area, field, problem) in region::check_inside(&content) {
        loading.json_error(fields_file(area.path(&content)), field, problem);
    }
}

/// The area a ground and its flattened modules make: where it walks, flies, is safe and sounds,
/// what stands and shines on it. With it, the problems of too much standing or shining there.
fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    modules: &[Flattened],
    mut decks: laid::LaidDecks,
    regions: Arc<Regions>,
) -> Area {
    let mut modules_by_chunk: HashMap<Chunk, Vec<u32>> = HashMap::new();
    let mut spawners: Vec<(u32, Stocked)> = Vec::new();
    let mut populations: Vec<ThickPopulation> = Vec::new();
    for (index, placed) in modules.iter().enumerate() {
        let anchor = match &placed.module {
            LaidModule::Object(object) => object.shape.center(),
            LaidModule::Resident(resident) => resident.at,
            LaidModule::Spawner(_) | LaidModule::Population(_) => {
                match (
                    Stocked::of(&placed.module, ground.size.bounds()),
                    &placed.module,
                ) {
                    (Some(stocked), _) => spawners.push((index as u32, stocked)),
                    (None, LaidModule::Population(lives)) => populations.push(ThickPopulation {
                        module: index as u32,
                        population: lives.population.clone(),
                        ground: lives.within.ground(ground.size.bounds()),
                    }),
                    _ => {}
                }
                continue;
            }
            _ => continue,
        };
        modules_by_chunk
            .entry(Chunk::at(anchor))
            .or_default()
            .push(index as u32);
    }
    let mut spawner_index = SpatialIndex::new(TILE_SIDE);
    spawner_index.refile(spawners.iter().map(|(_, stocked)| stocked.ground.bounds));
    let safe: Vec<SafeGround> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Safe(ground) => Some(ground.clone()),
            _ => None,
        })
        .collect();
    let fogs: Vec<LaidFog> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Fog(bank) => Some(bank.clone().laid()),
            _ => None,
        })
        .collect();
    let stood: Vec<PropPlacement> = objects(modules)
        .filter_map(|(_, object)| object.standing())
        .collect();
    let stands = Stands::of(content, &ground.terrains);
    let on = LaidOn {
        content,
        heights: &ground.heights,
        liquid: &ground.liquid,
        stood: &decks.stood,
        max_slope: ground.steepest_walk,
    };
    let ways = laid::LaidWays::of(content, modules);
    let cleared: Vec<Vec<Pos<Meters>>> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Floor(floor) => floor.deck(content).map(|(deck, _)| deck.outline),
            _ => None,
        })
        .chain(ways.cleared(&on, &decks))
        .chain(decks.climbs.iter().map(|(_, laid)| laid.line.taken()))
        .collect();
    let mut strew_clearing = StrewClearing::of(
        content,
        modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Prop(prop) => Some(prop),
                _ => None,
            })
            .chain(&stood),
        modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Strewn(strewn) => Some(strewn.scatter.props.iter().copied()),
                _ => None,
            })
            .flatten()
            .chain(stands.kinds()),
        (&ground.heights, &ground.liquid),
        cleared,
    );
    strew_clearing.leave_out(grown_left_out(ground, &stands, &strew_clearing));
    let mut prop_sources: Vec<LaidModule> = Vec::new();
    let mut prop_origins: Vec<String> = Vec::new();
    // The module that brings each prop source, by its place among the placed modules.
    let mut brought_by: Vec<u32> = Vec::new();
    let mut lights: Vec<PointLightDef> = Vec::new();
    let mut lit_by: Vec<u32> = Vec::new();
    let mut built: Vec<(u32, BuiltPiece)> = Vec::new();
    // The storey of its building each prop set in a wall is of, by its place among the sources.
    let mut set_in_walls: HashMap<usize, Housed> = HashMap::default();
    let mut door_leaves: HashMap<u32, DoorLeaf> = HashMap::default();
    let mut laid_blocks: Vec<Vec<Pos<Meters>>> = Vec::new();
    let mut laid_faults = std::mem::take(&mut decks.faults);
    let mut laid_automatic: Vec<(u32, LaidAutomatic)> = Vec::new();
    // The props cut to fit where they are laid, each by its place among the prop sources.
    let mut cut_to_fit: Vec<(u32, PropId, Opening)> = Vec::new();
    let mut groundless: HashSet<u32> = HashSet::new();
    let mut over_ground = storey::StoreysLaid {
        footsteps: std::mem::take(&mut decks.floor_steps),
        ..Default::default()
    };
    // What a climb rises over is walked by nobody of the storey it rises from: a body is on
    // the rise only by going up or down the climb.
    for (_, climb) in &decks.climbs {
        match climb.line.foot.storey {
            Storey::GROUND => laid_blocks.push(climb.line.rise()),
            storey => over_ground.blocks.push((storey, climb.line.rise())),
        }
    }
    for floor in decks.stood.floors() {
        let wells = floor.wells.iter().cloned();
        over_ground
            .blocks
            .extend(wells.map(|well| (floor.storey, well)));
    }
    let nth_ways: Vec<usize> = modules
        .iter()
        .scan(0, |ways, placed| {
            let nth = *ways;
            *ways += usize::from(matches!(placed.module, LaidModule::Way(_)));
            Some(nth)
        })
        .collect();
    // Laid side by side, as each reads the ground it lies on and works out what of it nothing
    // read before.
    let works: Vec<Option<LaidWork>> = modules
        .par_iter()
        .enumerate()
        .map(|(index, placed)| {
            laid::lay(
                &on,
                (index, &placed.module),
                (&ways, &decks, nth_ways[index]),
            )
        })
        .collect();
    for ((index, placed), work) in modules.iter().enumerate().zip(works) {
        if let Some(mut work) = work {
            let (worked_out, mut props): (Vec<LaidProp>, Vec<LaidProp>) =
                work.props.into_iter().partition(|laid| laid.worked_out);
            let worked_out = automatic::left_out(
                placed.module.left_out(),
                AutomaticPiece::Prop,
                worked_out,
                |laid| laid.placed.at,
            );
            let laid_by = index as u32;
            laid_automatic.extend(
                (worked_out.iter())
                    .map(|laid| (laid_by, LaidAutomatic::prop(laid.placed.clone())))
                    .chain(work.automatic.drain(..).map(|laid| (laid_by, laid))),
            );
            props.extend(worked_out);
            work.props = props;
            let source = prop_sources.len() as u32;
            prop_sources.push(placed.module.clone());
            prop_origins.push(placed.origin.clone());
            brought_by.push(index as u32);
            built.extend(work.pieces.into_iter().map(|piece| (source, piece)));
            for laid in work.props {
                if let Some(cut) = laid.cut {
                    cut_to_fit.push((prop_sources.len() as u32, laid.placed.prop, cut));
                }
                if !laid.takes_ground {
                    groundless.insert(prop_sources.len() as u32);
                }
                prop_sources.push(LaidModule::Prop(laid.placed));
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
            match &placed.module {
                LaidModule::Floor(floor) if !floor.storey.is_ground() => over_ground
                    .blocks
                    .extend(work.blocks.into_iter().map(|block| (floor.storey, block))),
                _ => laid_blocks.extend(work.blocks),
            }
            laid_faults.extend(work.faults.into_iter().map(|fault| (index, fault)));
            if let LaidModule::Wall(run) = &placed.module {
                over_ground
                    .walls
                    .extend(storey::sight_walls(&on, run, &ways.gaps_in(&run.points)));
            }
        }
        match &placed.module {
            LaidModule::Prop(_) | LaidModule::Strewn(_) => {
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
            LaidModule::Building(building) => {
                let source = prop_sources.len() as u32;
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
                let foot = building.foot(ground.built_on());
                let nth = over_ground.buildings.len() as u32;
                let stood = building.stand(content, foot, nth, |at| Meters(on.under(at)));
                laid_blocks.extend(building.blocks(content, 0));
                for above in 1..building.storeys.len() {
                    let blocks = building.blocks(content, above).into_iter();
                    over_ground
                        .blocks
                        .extend(blocks.map(|block| (Storey(above as u8), block)));
                }
                over_ground.buildings.push(storey::AreaBuilding::of(
                    content,
                    (index as u32, building),
                    foot,
                ));
                over_ground
                    .doors
                    .extend(building.timed_doors(content, foot));
                built.extend(stood.pieces.into_iter().map(|piece| (source, piece)));
                for opening in stood.openings {
                    if opening.passes.bodies() || opening.passes.bodies_when().is_some() {
                        door_leaves.insert(
                            prop_sources.len() as u32,
                            DoorLeaf {
                                storey: Storey(opening.housed.storey()),
                                when: opening.passes.bodies_when().cloned(),
                            },
                        );
                    }
                    set_in_walls.insert(prop_sources.len(), opening.housed);
                    prop_sources.push(LaidModule::Prop(opening.placed));
                    prop_origins.push(placed.origin.clone());
                    brought_by.push(index as u32);
                }
                for (housed, length) in stood.lengths {
                    set_in_walls.insert(prop_sources.len(), housed);
                    prop_sources.push(LaidModule::Prop(length));
                    prop_origins.push(placed.origin.clone());
                    brought_by.push(index as u32);
                }
            }
            LaidModule::Light(light) => {
                lights.push(light.clone());
                lit_by.push(index as u32);
            }
            _ => {}
        }
    }
    let mut sounding: Vec<PropPlacement> = Vec::new();
    let mut carry = |placed: &PropPlacement, light: Option<&PropLight>, by: u32| {
        let kind = placed.prop.get(content);
        if let Some(light) = light {
            let over = match kind.stands {
                PropStance::Afloat => ground.liquid.depth_at(&ground.heights, placed.at),
                PropStance::Ground | PropStance::Snap => decks
                    .stood
                    .deck_at(placed.at)
                    .map_or(Meters(0.0), |(_, deck)| {
                        deck.height_at(placed.at) - ground.heights.height_at(placed.at)
                    }),
            };
            lights.push(light.carried(placed, Meters(over.0 + placed.rise.0)));
            lit_by.push(by);
        }
        if kind.sound.is_some() {
            sounding.push(placed.clone());
        }
    };
    for (module, &by) in prop_sources.iter().zip(&brought_by) {
        let LaidModule::Prop(placed) = module else {
            continue;
        };
        let brought = &modules[by as usize];
        let light = match &brought.module {
            LaidModule::Prop(_) => brought.light.as_ref(),
            _ => placed.prop.get(content).light.as_ref(),
        };
        carry(placed, light, by);
    }
    // One there only for some shines and sounds for them alone, where their client shows it.
    for (index, object) in objects(modules) {
        if let Some(placed) = object.standing() {
            carry(&placed, modules[index as usize].light.as_ref(), index);
        }
    }
    let sourced_props: Vec<(u32, &PropPlacement)> = prop_sources
        .iter()
        .enumerate()
        .filter_map(|(source, module)| match module {
            LaidModule::Prop(prop) => Some((source as u32, prop)),
            _ => None,
        })
        .collect();
    let snap_surfaces = SnapSurfaces::of(
        content,
        sourced_props
            .iter()
            .map(|(_, placed)| *placed)
            .chain(&stood),
        decks.stood.clone(),
    );
    let mut carvings = Carvings::of(content, sourced_props.iter().copied(), |placed| {
        snap_surfaces
            .stand((&ground.heights, &ground.liquid), placed)
            .foot
    });
    for (source, prop, cut) in cut_to_fit {
        carvings.cut(source, prop, cut);
    }
    let footprints = walk::footprints(
        content,
        sourced_props
            .iter()
            .filter(|(source, _)| !groundless.contains(source))
            .map(|(source, placed)| (Some(*source), *placed))
            .chain(stood.iter().map(|placed| (None, placed))),
        &carvings,
    );
    let mut footprint_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    footprint_index.refile(
        footprints
            .iter()
            .map(|obstacle| Rect::from_points(obstacle.outline.iter().copied())),
    );
    let mut laid_block_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    laid_block_index.refile(
        laid_blocks
            .iter()
            .map(|outline| Rect::from_points(outline.iter().copied())),
    );
    let prop_housing: Arc<[Housed]> = prop_sources
        .iter()
        .enumerate()
        .map(
            |(source, module)| match (set_in_walls.get(&source), module) {
                (Some(housed), _) => *housed,
                (None, LaidModule::Prop(placed)) => {
                    housing(&decks.stood, &ground.heights, (placed.at, placed.rise))
                }
                (None, _) => Housed::NOWHERE,
            },
        )
        .collect();
    let acts = |prop: PropId| {
        let def = prop.get(content);
        !def.effects.is_empty() || def.ripples.is_some()
    };
    let (acting, acting_origins): (Vec<PropPlacement>, Vec<String>) = prop_sources
        .iter()
        .zip(&prop_origins)
        .flat_map(|(module, origin)| {
            let acting = match module {
                LaidModule::Prop(prop) if acts(prop.prop) => vec![prop.clone()],
                LaidModule::Strewn(strewn)
                    if strewn.scatter.props.iter().any(|&prop| acts(prop)) =>
                {
                    strewn
                        .expand(&strew_clearing)
                        .filter(|placed| acts(placed.prop))
                        .collect()
                }
                _ => Vec::new(),
            };
            acting.into_iter().map(|placed| (placed, origin.clone()))
        })
        .unzip();
    let light_origins = (lit_by.iter())
        .map(|by| modules[*by as usize].origin.clone())
        .collect();
    let strewn_reach = prop_sources
        .iter()
        .filter_map(|module| match module {
            LaidModule::Strewn(strewn) => Some(&strewn.scatter),
            _ => None,
        })
        .flat_map(|mix| {
            mix.props.iter().filter_map(|prop| {
                let reach = prop.get(content).footprint.reach()?;
                Some(reach.0 * f64::from(mix.size.max))
            })
        })
        .fold(0.0, f64::max);
    let mut prop_kinds: Vec<PropId> = prop_sources
        .iter()
        .flat_map(|module| match module {
            LaidModule::Prop(prop) => vec![prop.prop],
            LaidModule::Strewn(strewn) => strewn.scatter.props.clone(),
            _ => Vec::new(),
        })
        .chain(stands.kinds())
        .collect();
    prop_kinds.sort_unstable();
    prop_kinds.dedup();
    let prop_sources: Arc<[LaidModule]> = prop_sources.into();
    let strew_clearing = Arc::new(strew_clearing);
    let sources_by_chunk = Arc::new(scenery::expand::SourcesByChunk::of(
        prop_sources.clone(),
        strew_clearing.clone(),
        ground.size.meters().bounds(),
    ));
    Area {
        warps: Vec::new(),
        size: ground.size.meters(),
        max_slope: ground.steepest_walk,
        bodies,
        terrains: ground.terrains.clone(),
        liquids: ground.liquids.clone(),
        heights: ground.heights.clone(),
        under: ground.under.clone(),
        paint: ground.paint.clone(),
        made_terrains: ground.made_terrains.clone(),
        liquid: ground.liquid.clone(),
        liquid_map: ground.liquid_map.clone(),
        rain: ground.rain.clone(),
        warmth: ground.warmth.clone(),
        light: ground.light.clone(),
        weather: ground.weather.clone(),
        air: ground.air,
        safe,
        regions,
        fogs,
        soundscapes: modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Heard(heard) => Some(heard.clone()),
                _ => None,
            })
            .collect(),
        underfoot: walk::underfoot(content, &ground.terrains),
        wading: ground
            .liquids
            .iter()
            .map(|liquid| liquid.get(content).footstep)
            .collect(),
        afoot: ground
            .liquids
            .iter()
            .map(|liquid| LiquidAfoot::of(liquid.get(content)))
            .collect(),
        deck_rails: decks.deck_steps.iter().map(|_| OnceLock::new()).collect(),
        deck_steps: decks.deck_steps,
        storeys: {
            let climbs: Vec<_> = decks.climbs.into_iter().map(|(_, climb)| climb).collect();
            storey::Storeys::of(&decks.stood, &climbs, over_ground)
        },
        stood_on: decks.stood,
        laid_block_index,
        laid_blocks,
        laid_faults,
        liquids_act: ground.liquids.iter().any(|liquid| {
            let liquid = liquid.get(content);
            !liquid.gives.is_empty() || liquid.flow.is_some_and(|flow| flow.carries > 0.0)
        }),
        carvings: Arc::new(carvings),
        footprints,
        footprint_index,
        strewn_reach: Meters(strewn_reach),
        stood,
        stands,
        grown_lately: Arc::default(),
        strew_clearing,
        snap_surfaces,
        prop_kinds: prop_kinds.into(),
        prop_sources,
        prop_housing,
        sources_by_chunk,
        built: Arc::new(BuiltPieces::of(ground.size.meters().bounds(), built)),
        counted: None,
        prop_origins,
        prop_brought_by: brought_by,
        lights,
        lit_by,
        light_origins,
        automatic: laid_automatic,
        sounding,
        door_leaves: Arc::new(door_leaves),
        acting,
        acting_origins,
        fields: walk::WalkFields::empty(walk::draughts(content, modules)),
        // A game whose settings didn't load is only told what is wrong with it.
        walk_cap: content
            .try_built::<GameSettings>()
            .map_or(TILE_SIDE, |settings| settings.walk_distance_cap),
        modules_by_chunk,
        spawners,
        spawner_index,
        populations,
    }
}

/// Runs `reads` of an area's ground side by side, telling of what doesn't load.
fn read_side_by_side(reads: &[&(dyn Fn() -> Result<(), ContentProblem> + Sync)]) {
    let read: Vec<Result<(), ContentProblem>> = reads.par_iter().map(|read| read()).collect();
    for problem in read.into_iter().filter_map(Result::err) {
        bevy::log::warn!("the ground of an area doesn't load: {problem}");
    }
}

/// Whether the props and lights `modules` stand in `area` keep within their budgets, every block
/// of its ground held to its share, and how many of each every block holds. Where the load
/// before counted them and held the area to its rules, they are counted from its counts: what
/// went and what came since taken from and added to them, so a change costs what it changes;
/// only a block that came to hold more than its share is counted whole, to name what a count of
/// the whole area names.
fn check_budgets(
    content: &Content,
    (id, area): (AreaId, &Area),
    modules: &[Flattened],
    (again, before): (&Rechecked, Option<&AreaBefore>),
    check: &mut RowCheck,
) -> BudgetCounts {
    if let (Rechecked::Near { scene, ground }, Some(before)) = (again, before)
        && let Some(counted) = before.counted(id.path(content))
    {
        let now = (content, area, modules);
        let (counts, over) = counted.changed_by(now, (scene, ground), before);
        if !over.is_empty() {
            let over = Rechecked::Near {
                scene: over,
                ground: Vec::new(),
            };
            count_budgets(area, modules, &over, check);
        }
        return counts;
    }
    count_budgets(area, modules, &Rechecked::Whole, check)
}

/// Counts the props and lights `modules` stand in `area` block by block, each strewn patch that
/// strews a block held to the rules `again` strewn over all of its ground for it, and refuses
/// what brings a block over its share. A block none of them reaches counts fewer than it holds.
fn count_budgets(
    area: &Area,
    modules: &[Flattened],
    again: &Rechecked,
    check: &mut RowCheck,
) -> BudgetCounts {
    let size = area.ground_size();
    let block = Meters(TILE_SIDE.0 * f64::from(BUDGET_BLOCK));
    let mut lit = BlockBudget::new(size, MAX_LIGHTS);
    let mut propped = BlockBudget::new(size, MAX_PROPS);
    let strewn: Vec<Vec<Pos<Meters>>> = modules
        .par_iter()
        .map(|placed| match &placed.module {
            LaidModule::Strewn(strewn) if again.reaches(strewn.bounds(), block) => strewn
                .expand(&area.strew_clearing)
                .map(|strewn| strewn.at)
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let mut refuse = |placed: &Flattened, over: Option<usize>, what: &str, per_tile: usize| {
        let Some(over) = over else {
            return;
        };
        let side = block.0;
        check.error(
            module_pointer(placed, ""),
            match what {
                "lights" => "too many lights",
                _ => "too many props",
            },
            format!("{over} {what} on a {side} m square of ground"),
            format!(
                "at most {per_tile} {what} a {} m tile of ground on average over each {side} m \
                 square, {} in all",
                TILE_SIDE.0,
                BlockBudget::most(per_tile),
            ),
        );
    };
    for (placed, strewn) in modules.iter().zip(&strewn) {
        let over = match &placed.module {
            LaidModule::Prop(prop) => propped.add(prop.at),
            LaidModule::Strewn(_) => strewn.iter().filter_map(|&at| propped.add(at)).last(),
            _ => continue,
        };
        refuse(placed, over, "props", MAX_PROPS);
    }
    for (light, &by) in area.lights.iter().zip(&area.lit_by) {
        refuse(
            &modules[by as usize],
            lit.add(light.at),
            "lights",
            MAX_LIGHTS,
        );
    }
    BudgetCounts {
        props: propped.counts,
        lights: lit.counts,
    }
}

/// An area as the load before made it, with the modules its scene placed then.
struct AreaBefore<'a> {
    content: &'a Content,
    def: &'a AreaDef,
    modules: &'a [Flattened],
    area: &'a Area,
}

impl<'a> AreaBefore<'a> {
    /// The area at `path` as it `stood` in `content`: none where it couldn't be built.
    fn of(content: &'a Content, path: &str, stood: &'a StandingArea) -> Option<AreaBefore<'a>> {
        Some(AreaBefore {
            content,
            def: content.by_path::<AreaDef>(path)?.get(content),
            modules: &stood.placed,
            area: stood.area.as_ref()?,
        })
    }

    /// Has `now`, a ground of the area in `content`, start with all that `was`, the same ground
    /// before, read and worked out where the two still read the same.
    fn lends<T: GroundValue>(&self, content: &Content, was: &GroundGrid<T>, now: &GroundGrid<T>) {
        take_in(now, was, self.hashes(content));
    }

    /// Has `area`, the area in `content`, start with what its terrains grew lately before,
    /// wherever they grow it by the same: on ground that reads the same, as clear of what stands.
    fn lends_grown(&self, content: &Content, area: &Area) {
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
    fn apart<T: GroundValue>(
        &self,
        content: &Content,
        was: &GroundGrid<T>,
        now: &GroundGrid<T>,
    ) -> Vec<Rect<Meters>> {
        let hashes = self.hashes(content);
        now.apart_from(was, |key| tile_alike(was, now, key, hashes))
    }

    /// The hashes of the files of the content the area was before, and of `content`'s.
    fn hashes<'b>(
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
    fn regions(&self, defs: &[&RegionDef]) -> Option<Arc<Regions>> {
        (region_defs(self.modules) == defs).then(|| self.area.regions.clone())
    }

    /// How many props and lights the blocks of the area held as the load before read it: as that
    /// load counted them, or as the derived store keeps them from a load of the same files, so
    /// a load that counted nothing (one to play, or of a folder vouched for) is still counted
    /// from.
    fn counted(&self, path: &str) -> Option<Arc<BudgetCounts>> {
        let counted = self.area.counted.clone();
        counted.or_else(|| BudgetCounts::kept(self.content, path).map(Arc::new))
    }
}

/// How many props and lights each block of an area's ground holds, as a thorough load counted
/// them.
#[derive(Clone, Debug, Default)]
pub struct BudgetCounts {
    props: HashMap<(u32, u32), usize>,
    lights: HashMap<(u32, u32), usize>,
}

/// The counts of an area as the derived store keeps them: every block that holds anything.
#[derive(Serialize, Deserialize)]
struct KeptBudgetCounts {
    props: Vec<((u32, u32), usize)>,
    lights: Vec<((u32, u32), usize)>,
}

impl BudgetCounts {
    /// Keeps the counts of the area `id` in the derived store, under what `content`'s files read
    /// as: whatever load comes after a load of the same files, in this run or a later one,
    /// counts from them.
    fn keep(&self, content: &Content, id: AreaId) {
        let (Some(store), Some(key)) = (derived::store(), counts_key(content, id.path(content)))
        else {
            return;
        };
        let kept = KeptBudgetCounts {
            props: self
                .props
                .iter()
                .map(|(&block, &held)| (block, held))
                .collect(),
            lights: self
                .lights
                .iter()
                .map(|(&block, &held)| (block, held))
                .collect(),
        };
        if let Ok(bytes) = serde_json::to_vec(&kept) {
            store.write(&key, &bytes);
        }
    }

    /// The counts the derived store keeps of the area at `path` as `content`'s files read.
    fn kept(content: &Content, path: &str) -> Option<BudgetCounts> {
        let bytes = derived::store()?.read(&counts_key(content, path)?)?;
        let kept: KeptBudgetCounts = serde_json::from_slice(&bytes).ok()?;
        Some(BudgetCounts {
            props: kept.props.into_iter().collect(),
            lights: kept.lights.into_iter().collect(),
        })
    }

    /// These counts, of the area as it was `before`, as the area and its modules `now` change
    /// them: by the modules gone and come where its `scene` differs, and by what each patch
    /// left as it was strews otherwise where the `ground` differs or the ground its props keep
    /// clear of does. With them, the blocks that now hold more than their share.
    fn changed_by(
        &self,
        (content, area, modules): (&Content, &Area, &[Flattened]),
        (scene, ground): (&[Rect<Meters>], &[Rect<Meters>]),
        before: &AreaBefore,
    ) -> (BudgetCounts, Vec<Rect<Meters>>) {
        let size = area.ground_size();
        let (now, was) = (&area.strew_clearing, &before.area.strew_clearing);
        let (gone, come) = if scene.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            recheck::modules_apart((before.content, before.modules), (content, modules))
        };
        let mut shifts: Vec<(Counted, Pos<Meters>, bool)> = Vec::new();
        let apart = [
            (&gone, before.modules, (before.area, was), false),
            (&come, modules, (area, now), true),
        ];
        for (places, modules, (area, clearing), more) in apart {
            for placed in places.iter().map(|&place| &modules[place]) {
                match &placed.module {
                    LaidModule::Prop(prop) => shifts.push((Counted::Prop, prop.at, more)),
                    LaidModule::Strewn(strewn) => shifts.extend(
                        strewn
                            .expand(clearing)
                            .map(|strewn| (Counted::Prop, strewn.at, more)),
                    ),
                    _ => {}
                }
            }
            let brought = (area.lights.iter().zip(&area.lit_by))
                .filter(|(_, by)| places.contains(&(**by as usize)));
            shifts.extend(brought.map(|(light, _)| (Counted::Light, light.at, more)));
        }
        let mut stretches = ground.to_vec();
        if !scene.is_empty() {
            stretches.extend(now.changes_from(was));
        }
        if !stretches.is_empty() {
            let come: HashSet<usize> = come.into_iter().collect();
            let strewn_otherwise: Vec<(Pos<Meters>, bool)> = modules
                .par_iter()
                .enumerate()
                .filter(|(place, _)| !come.contains(place))
                .flat_map_iter(|(_, placed)| {
                    let LaidModule::Strewn(strewn) = &placed.module else {
                        return Vec::new();
                    };
                    let mix = &strewn.scatter;
                    let reach = mix
                        .props
                        .iter()
                        .filter_map(|&prop| now.strewn_footprint(prop)?.reach())
                        .map(|reach| reach.0 * f64::from(mix.size.max))
                        .fold(0.0, f64::max);
                    let bounds = strewn.bounds();
                    let near: Vec<Rect<Meters>> = stretches
                        .iter()
                        .map(|stretch| stretch.inflate(reach, reach))
                        .filter(|stretch| stretch.intersects(&bounds))
                        .collect();
                    if near.is_empty() {
                        return Vec::new();
                    }
                    let within = |at| near.iter().any(|stretch| stretch.contains(at));
                    strewn.grows_otherwise(within, now, was).collect()
                })
                .collect();
            shifts.extend(
                strewn_otherwise
                    .into_iter()
                    .map(|(at, more)| (Counted::Prop, at, more)),
            );
        }
        let mut counts = self.clone();
        let mut touched: HashSet<(u32, u32)> = HashSet::new();
        for (counted, at, more) in shifts {
            let block = BlockBudget::block_at(size, at);
            let held = match counted {
                Counted::Prop => &mut counts.props,
                Counted::Light => &mut counts.lights,
            }
            .entry(block)
            .or_insert(0);
            *held = if more {
                *held + 1
            } else {
                held.saturating_sub(1)
            };
            touched.insert(block);
        }
        let holds = |held: &HashMap<(u32, u32), usize>, block| held.get(block).copied();
        let over = touched
            .iter()
            .filter(|block| {
                holds(&counts.props, block) > Some(BlockBudget::most(MAX_PROPS))
                    || holds(&counts.lights, block) > Some(BlockBudget::most(MAX_LIGHTS))
            })
            .map(|&block| BlockBudget::ground_of(size, block))
            .collect();
        (counts, over)
    }
}

/// What the counts of the area at `path` are kept under: every file of `content` they may rest
/// on as it reads, which is every file but those of other areas. None where the load hashed no
/// files.
fn counts_key(content: &Content, path: &str) -> Option<DerivedKey> {
    let hashes = &content.try_built::<FileHashes>()?.0;
    let others: Vec<String> = content
        .ids::<AreaDef>()
        .map(|area| area.path(content))
        .filter(|area| *area != path)
        .map(|area| format!("{area}/"))
        .collect();
    let rests_on = hashes
        .iter()
        .filter(|(file, _)| !others.iter().any(|other| file.starts_with(other)))
        .flat_map(|(file, hash)| [file.as_bytes(), hash.hash.as_bytes()]);
    Some(DerivedKey::of(
        "area budget counts",
        [path.as_bytes()].into_iter().chain(rests_on),
    ))
}

/// What a block's budgets count.
#[derive(Clone, Copy)]
enum Counted {
    Prop,
    Light,
}

/// How many tiles a side the blocks of an area's ground are that its budgets of props and lights
/// hold over on average: as much ground as a view takes in at once, so a dense thicket or a lit
/// square stands beside a bare field.
pub const BUDGET_BLOCK: u32 = 8;

/// The lights that stand on a block of an area's ground, against the most the block may hold.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockLights {
    /// The ground the block covers.
    pub ground: Rect<Meters>,
    /// Each light on it, by its place among the area's lights.
    pub lights: Vec<usize>,
    pub most: usize,
}

impl BlockLights {
    pub fn over(&self) -> bool {
        self.lights.len() > self.most
    }
}

impl Area {
    /// The lights on the block of ground `at` lies on, as the load counts them against its
    /// budget.
    pub fn lights_on_block(&self, at: Pos<Meters>) -> BlockLights {
        let size = self.ground_size();
        let block = BlockBudget::block_at(size, at);
        BlockLights {
            ground: BlockBudget::ground_of(size, block),
            lights: (self.lights.iter().enumerate())
                .filter(|(_, light)| BlockBudget::block_at(size, light.at) == block)
                .map(|(index, _)| index)
                .collect(),
            most: BlockBudget::most(MAX_LIGHTS),
        }
    }
}

/// What an area stands, counted by the block of [`BUDGET_BLOCK`] tiles a side it stands on, held
/// to `per_tile` a tile of each block on average.
struct BlockBudget {
    size: GroundSize,
    per_tile: usize,
    counts: HashMap<(u32, u32), usize>,
}

impl BlockBudget {
    fn new(size: GroundSize, per_tile: usize) -> BlockBudget {
        BlockBudget {
            size,
            per_tile,
            counts: HashMap::new(),
        }
    }

    /// The most a block holds at `per_tile` a tile.
    fn most(per_tile: usize) -> usize {
        per_tile * (BUDGET_BLOCK * BUDGET_BLOCK) as usize
    }

    /// Counts one more standing at `at`: how many its block holds, where that is first more than
    /// the block may hold.
    fn add(&mut self, at: Pos<Meters>) -> Option<usize> {
        let count = self
            .counts
            .entry(BlockBudget::block_at(self.size, at))
            .or_insert(0);
        *count += 1;
        (*count == BlockBudget::most(self.per_tile) + 1).then_some(*count)
    }

    /// The block of a ground of `size` that `at` lies on, by its column and row.
    fn block_at(size: GroundSize, at: Pos<Meters>) -> (u32, u32) {
        let tile = size.tile_at(at);
        (tile.column / BUDGET_BLOCK, tile.row / BUDGET_BLOCK)
    }

    /// The ground a block of a ground of `size` covers.
    fn ground_of(size: GroundSize, (column, row): (u32, u32)) -> Rect<Meters> {
        let side = TILE_SIDE.0 * f64::from(BUDGET_BLOCK);
        let whole = Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + f64::from(column) * side,
                GROUND_ORIGIN.y + f64::from(row) * side,
            ),
            Size::new(side, side),
        );
        whole.intersection(&size.bounds()).unwrap_or(whole)
    }
}

/// Where in the area's scene a problem with `placed` is reported: at its own node and field, or at
/// the placement that brings it.
fn module_pointer(placed: &Flattened, field: &str) -> String {
    if placed.chain.is_empty() {
        format!("{}{field}", placed.origin)
    } else {
        placed.origin.clone()
    }
}

fn check_bounds(content: &Content, size: GroundSize, modules: &[Flattened], check: &mut RowCheck) {
    let bounds = size.bounds();
    let outside = |at: Pos<Meters>| (!bounds.contains(at)).then_some(at);
    let corner_outside = |rect: Rect<Meters>| {
        outside(rect.min())
            .or_else(|| outside(rect.max() - Offset::new(0.001, 0.001)).map(|_| rect.max()))
    };
    for placed in modules {
        let lands = match &placed.module {
            LaidModule::Object(object) => corner_outside(object.shape.bounds()),
            LaidModule::Prop(prop) => outside(prop.at),
            LaidModule::Strewn(strewn) => corner_outside(strewn.bounds()),
            LaidModule::Fog(bank) => corner_outside(bank.over.bounds()),
            LaidModule::Light(light) => outside(light.at),
            LaidModule::Resident(resident) => outside(resident.at),
            LaidModule::Spawner(spawner) => spawner
                .within
                .bounds()
                .and_then(|within| outside(within.min())),
            LaidModule::Population(lives) => match &lives.within {
                LivesIn::Outline(_) => lives.within.bounds().and_then(corner_outside),
                within => within.bounds().and_then(|within| outside(within.min())),
            },
            _ => None,
        };
        if let Some(at) = lands {
            check.error(
                module_pointer(placed, ""),
                "outside the terrain",
                format!(
                    "{} lands outside the terrain at {}, {}",
                    placed.describe(content),
                    at.x,
                    at.y
                ),
                format!(
                    "everything inside the {} × {} m ground",
                    size.width, size.height
                ),
            );
        }
    }
}

/// The area's warps, each with its display name.
fn named_warps(content: &Content, area: AreaId) -> Vec<(u32, &ObjectDef, String)> {
    warping_objects(content, area)
        .into_iter()
        .map(|(index, object)| (index, object, object.display_name(index)))
        .collect()
}

fn check_placed(content: &Content, id: AreaId, modules: &[Flattened], check: &mut RowCheck) {
    let mut seen_residents: Vec<NpcId> = Vec::new();
    for placed in modules {
        let site = |field: &str| module_pointer(placed, field);
        if let LaidModule::Resident(resident) = &placed.module {
            if seen_residents.contains(&resident.npc) {
                check.error(
                    site(""),
                    "resident twice",
                    format!("{} in {}", resident.npc.path(content), id.path(content)),
                    format!(
                        "{} already lives in this area.",
                        resident.npc.get(content).name
                    ),
                );
            }
            seen_residents.push(resident.npc);
        }
    }
    let warps = named_warps(content, id);
    for (index, (object_index, object, name)) in warps.iter().enumerate() {
        for (_, other, other_name) in &warps[index + 1..] {
            if object.shape.overlaps(&other.shape) {
                check.error(
                    module_pointer(&modules[*object_index as usize], ""),
                    "warp objects overlap",
                    format!("{name} and {other_name}"),
                    "warp objects that never overlap",
                );
            }
        }
    }
}

/// What the scene could not lay on the area's ground, each told at the module that lays it.
fn check_laid(ground: &Ground, area: &Area, modules: &[Flattened], check: &mut RowCheck) {
    if ground.terrains.len() > MAX_TERRAINS {
        check.error(
            "",
            "too many terrains",
            format!("{} terrains lie on the area", ground.terrains.len()),
            format!("at most {MAX_TERRAINS}, those its floors and ways lay among them"),
        );
    }
    if ground.liquids.len() > MAX_LIQUIDS {
        check.error(
            "",
            "too many liquids",
            format!("{} liquids lie on the area", ground.liquids.len()),
            format!("at most {MAX_LIQUIDS}, those they freeze into among them"),
        );
    }
    for (index, fault) in &area.laid_faults {
        check.error(
            module_pointer(&modules[*index], fault.field),
            fault.rule,
            &fault.found,
            fault.expected.clone(),
        );
    }
}

/// Refuses a patch that holds no ground its population lives on, naming what it
/// needs.
fn check_lived(
    content: &Content,
    area: &Area,
    modules: &[Flattened],
    again: &Rechecked,
    check: &mut RowCheck,
) {
    let near = walk_reach(area);
    for placed in modules {
        let LaidModule::Population(lives) = &placed.module else {
            continue;
        };
        let at = module_pointer(placed, "");
        if lives.within == LivesIn::Everywhere || check.told(&at) {
            continue;
        }
        let ground = lives.within.ground(area.size.bounds());
        if !again.reaches(ground.bounds, near) {
            continue;
        }
        let population = &lives.population;
        let across = LIVED_LOOKS;
        let step = ground.bounds.size / f64::from(across);
        let lived = (0..across * across).any(|look| {
            let at = ground.bounds.origin
                + Offset::new(
                    (f64::from(look % across) + 0.5) * step.width,
                    (f64::from(look / across) + 0.5) * step.height,
                );
            population.suits(area, &ground, at)
        });
        if !lived {
            check.flaw(
                at,
                "no ground it lives on",
                format!("{} lives nowhere inside it", population.named(content)),
                format!("ground of {} inside it", population.ground_named(content)),
            );
        }
    }
}

/// Finds what is laid where nobody can use it: a floor on the ground's storey that liquid
/// stands over, and a way a prop standing on it closes from side to side.
fn check_used(
    content: &Content,
    area: &Area,
    modules: &[Flattened],
    again: &Rechecked,
    check: &mut RowCheck,
) {
    let near = walk_reach(area);
    let spacing = area.bodies.spacing().0.max(CELL.0);
    let (standing, grounds): (Vec<&PropPlacement>, Vec<Rect<Meters>>) = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Prop(prop) => {
                let footprint = &prop.prop.get(content).footprint;
                Some((prop, footprint.bounds(prop.at, prop.yaw, prop.scale)?))
            }
            _ => None,
        })
        .unzip();
    let mut standing_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    standing_index.refile(grounds);
    let walk = area.walk();
    for placed in modules {
        match &placed.module {
            LaidModule::Floor(floor) if floor.storey.is_ground() => {
                let bounds = Rect::from_points(floor.outline.iter().copied());
                if !again.reaches(bounds, near) {
                    continue;
                }
                let across = LIVED_LOOKS;
                let step = bounds.size / f64::from(across);
                let deepest = (0..across * across)
                    .filter_map(|look| {
                        let at = bounds.origin
                            + Offset::new(
                                (f64::from(look % across) + 0.5) * step.width,
                                (f64::from(look / across) + 0.5) * step.height,
                            );
                        if !inside_outline(&floor.outline, at) {
                            return None;
                        }
                        let lying = area.lying_at(at)?;
                        let over = area.heights.height_at(at).0 + lying.depth.0 - floor.height.0;
                        (over > FLOODED.0).then_some((over, lying.liquid))
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((over, liquid)) = deepest {
                    check.flaw(
                        module_pointer(placed, "/height"),
                        "a floor under liquid",
                        format!("{over:.1} m under {}", liquid.name(content)),
                        "a floor over the liquid's level, or liquid that lies lower",
                    );
                }
            }
            LaidModule::Way(way) => {
                let bounds = Rect::from_points(way.points.iter().copied());
                if !again.reaches(bounds, near) {
                    continue;
                }
                let half = way.width(content).0 / 2.0;
                let closed = way.points.windows(2).find_map(|ends| {
                    let stretch = ends[0].distance_to(ends[1]);
                    let along = (ends[1] - ends[0]) / stretch.max(f64::EPSILON);
                    let across = Offset::new(-along.y, along.x);
                    let sides = (half / spacing).floor() as i32;
                    (0..(stretch / spacing).ceil() as u32).find_map(|step| {
                        let at = ends[0] + along * (f64::from(step) * spacing);
                        let near = standing_index.near(at, Meters(spacing));
                        let by = near
                            .filter(|&index| {
                                let prop = standing[index];
                                let footprint = &prop.prop.get(content).footprint;
                                footprint.covers(prop.at, prop.yaw, prop.scale, at)
                            })
                            .min()?;
                        let passed = (-sides..=sides)
                            .any(|side| walk.walkable(at + across * (f64::from(side) * spacing)));
                        (!passed).then_some((at, standing[by]))
                    })
                });
                if let Some((at, by)) = closed {
                    check.problem(
                        module_pointer(placed, "/points"),
                        ContentProblem::new(
                            "a way something closes",
                            format!("closed {} by {}", describe_point(at), by.prop.path(content)),
                            "room to walk past whatever stands on it",
                        )
                        .at_spot(Some(at))
                        .flaw(),
                    );
                }
            }
            _ => {}
        }
    }
}

/// How far liquid stands over a floor before the floor lies under it: what a height loses
/// kept to the centimetre.
const FLOODED: Meters = Meters(0.01);

/// How finely the ground of a patch is looked at for ground its population lives on.
const LIVED_LOOKS: u32 = 16;

/// Whether everything placed in the area that stands on its ground has ground to stand on: asked
/// of what stands near the ground held to the rules `again`.
fn check_footing(
    content: &Content,
    id: AreaId,
    area: &Area,
    modules: &[Flattened],
    again: &Rechecked,
    check: &mut RowCheck,
) {
    let warps = named_warps(content, id);
    let in_warp = |at: Pos<Meters>| {
        warps
            .iter()
            .find(|(_, object, _)| object.shape.covers(at))
            .map(|(_, _, name)| name.clone())
    };
    let nearest_ground = |at: Pos<Meters>| area.walk().nearest(at).map(describe_point);
    let beside = |object: &ObjectDef| {
        let stood = object.standing()?;
        let footprint = &stood.prop.get(content).footprint;
        let room = area.bodies.spacing().0;
        Some(
            footprint
                .bounds(stood.at, stood.yaw, stood.scale)?
                .inflate(room, room),
        )
    };
    let footing = |placed: &Flattened| match &placed.module {
        LaidModule::Object(object) => match &object.shape {
            &ObjectShape::Point(at) => Some(match beside(object) {
                Some(bounds) => WalkQuestion::Covers {
                    bounds,
                    wild: false,
                },
                None => WalkQuestion::Walkable(at),
            }),
            ObjectShape::Rect(_) | ObjectShape::Outlines(_) => None,
        },
        LaidModule::Resident(resident) => Some(WalkQuestion::Walkable(resident.at)),
        LaidModule::Spawner(_) | LaidModule::Population(_) => {
            let stocked = Stocked::of(&placed.module, area.size.bounds())?;
            let bounds = stocked.spawner.within.bounds()?;
            Some(if stocked.spawner.afloat() {
                WalkQuestion::Wet(bounds)
            } else {
                WalkQuestion::Covers {
                    bounds,
                    wild: stocked.spawner.keeps_wild(),
                }
            })
        }
        _ => None,
    };
    let ground_of = |object: &ObjectDef| match &object.shape {
        ObjectShape::Point(at) => WalkQuestion::Walkable(*at),
        shape => WalkQuestion::Covers {
            bounds: shape.bounds(),
            wild: false,
        },
    };
    let questions: Vec<WalkQuestion> = modules
        .iter()
        .filter_map(footing)
        .chain(warps.iter().map(|(_, object, _)| ground_of(object)))
        .collect();
    let near = walk_reach(area);
    let asked: Vec<bool> = questions
        .iter()
        .map(|question| again.reaches(question.bounds(), near))
        .collect();
    let questions: Vec<WalkQuestion> = questions
        .into_iter()
        .zip(&asked)
        .filter_map(|(question, asked)| asked.then_some(question))
        .collect();
    let mut answers = walk::answer(area, &questions).into_iter();
    let mut answered = asked
        .into_iter()
        .map(|asked| !asked || answers.next().unwrap_or(true));
    for placed in modules {
        if footing(placed).is_none() {
            continue;
        }
        let stands = answered.next().unwrap_or(true);
        let site = |field: &str| module_pointer(placed, field);
        match &placed.module {
            LaidModule::Object(object) => {
                if let ObjectShape::Point(at) = object.shape
                    && !stands
                {
                    check.problem(
                        site("/shape"),
                        ContentProblem::new(
                            "not walkable",
                            describe_point(at),
                            match beside(object) {
                                Some(_) => {
                                    "walkable ground beside the prop a point object stands as"
                                }
                                None => "a point object on walkable ground",
                            },
                        )
                        .near(nearest_ground(at))
                        .flaw(),
                    );
                }
            }
            LaidModule::Resident(resident) => {
                let key = resident.npc.path(content);
                if !stands {
                    check.problem(
                        site("/at"),
                        ContentProblem::new(
                            "not walkable",
                            format!("{key} {}", describe_point(resident.at)),
                            "a resident on walkable ground",
                        )
                        .near(nearest_ground(resident.at))
                        .flaw(),
                    );
                } else if let Some(warp) = in_warp(resident.at) {
                    check.error(
                        site("/at"),
                        "in a warp object",
                        format!(
                            "{key} {}, {} inside object {warp}",
                            resident.at.x, resident.at.y
                        ),
                        "a spot outside every warp object",
                    );
                }
            }
            LaidModule::Spawner(_) | LaidModule::Population(_) if !stands => {
                let Some(Stocked { spawner, .. }) = Stocked::of(&placed.module, area.size.bounds())
                else {
                    continue;
                };
                let (rule, wanted) = if spawner.afloat() {
                    ("no liquid to spawn on", "liquid to spawn on")
                } else if spawner.keeps_wild() {
                    (
                        "no ground to spawn on",
                        "walkable ground outside every safe region to spawn on",
                    )
                } else {
                    ("no ground to spawn on", "walkable ground to spawn on")
                };
                check.flaw(
                    site(""),
                    rule,
                    format!("{} in {}", spawner.named(content), id.path(content)),
                    wanted,
                );
            }
            _ => {}
        }
    }
    for ((object_index, _, name), covered) in warps.iter().zip(answered) {
        if !covered {
            check.flaw(
                module_pointer(&modules[*object_index as usize], ""),
                "warp object has no ground",
                name.clone(),
                "a warp object covering some walkable ground",
            );
        }
    }
}

/// Where a problem with an area's connectivity is reported.
#[derive(Clone, Debug, PartialEq)]
pub enum IslandSite {
    /// A node of an area's scene: the file and the JSON pointer.
    Scene(String, String),
    /// The game's initial spawn.
    Spawn,
}

/// Every resident, spawner, warp and the spawn standing on ground shut in, in the areas
/// `rechecks` asks for: ground from which no walk as long as the game lets one be leads out, nor to
/// a warp into its area or the spawn. An area nothing enters is left alone. Each is looked at only
/// as far round it as such a walk goes, so the check costs what the area places, however wide it
/// is.
pub fn check_islands(content: &Content, spawn: Place) -> Vec<(IslandSite, ContentProblem)> {
    let reach = WalkLimits::of(content).distance_cap.0.max(TILE_SIDE.0);
    let rechecked = content.built::<AreasRechecked>();
    let mut problems = Vec::new();
    for id in content.ids::<AreaDef>() {
        let again = rechecked.of(id);
        let Some(area) = loaded(content, id).filter(|_| again.anything()) else {
            continue;
        };
        let walk = area.walk();
        let modules = placed(content, id);
        let mut entrances: Vec<(Option<u32>, Rect<Meters>)> = warping_objects(content, id)
            .into_iter()
            .map(|(index, object)| (Some(index), object.shape.bounds()))
            .collect();
        if spawn.area == id {
            entrances.push((None, Rect::new(spawn.at, Size::zero())));
        }
        if entrances.is_empty() {
            continue;
        }
        let several = entrances.len() > 1;
        let scene = scene_file(id.path(content));
        let mut asked: Vec<Asked> = Vec::new();
        for (index, placed) in modules.iter().enumerate() {
            let site =
                |field: &str| IslandSite::Scene(scene.clone(), module_pointer(placed, field));
            let (site, what, place, except) = match &placed.module {
                LaidModule::Resident(resident) => (
                    site("/at"),
                    resident.npc.path(content).to_owned(),
                    AskedPlace::At(resident.at),
                    None,
                ),
                LaidModule::Spawner(_) | LaidModule::Population(_) => {
                    let stocked = Stocked::of(&placed.module, area.size.bounds());
                    match stocked
                        .and_then(|stocked| Some((stocked.spawner.within.bounds()?, stocked)))
                    {
                        Some((within, stocked)) => (
                            site(""),
                            stocked.spawner.named(content),
                            AskedPlace::Within(within),
                            None,
                        ),
                        None => continue,
                    }
                }
                LaidModule::Object(object)
                    if several
                        && entrances
                            .iter()
                            .any(|(warp, _)| *warp == Some(index as u32)) =>
                {
                    (
                        site(""),
                        object.display_name(index as u32),
                        AskedPlace::Within(object.shape.bounds()),
                        Some(Some(index as u32)),
                    )
                }
                _ => continue,
            };
            asked.push(Asked {
                site,
                what,
                place,
                except,
            });
        }
        if spawn.area == id && several {
            asked.push(Asked {
                site: IslandSite::Spawn,
                what: "the initial spawn".to_owned(),
                place: AskedPlace::At(spawn.at),
                except: Some(None),
            });
        }
        // A walk is held to its window, and the chunks it crosses read the ground beside them.
        let near = Meters(reach + CHUNK_SIDE.0 * 2.0 + area.strewn_reach.0 * 2.0);
        asked.retain(|asked| again.reaches(asked.place.bounds(), near));
        let window = |at: Pos<Meters>| Rect::new(at, Size::zero()).inflate(reach, reach);
        let shut_in: Vec<Option<ShutIn>> = asked
            .par_iter()
            .map(|asked| {
                let at = match asked.place {
                    AskedPlace::At(at) => walk.walkable(at).then_some(at),
                    AskedPlace::Within(within) => walk.ground_within(within),
                }?;
                // Whether a walk from `spot` leads out of the ground round it, or to an entrance
                // other than the one asking: all there is to go over when it doesn't.
                let led = |spot: Pos<Meters>| {
                    let reached = walk.reach(spot, window(spot));
                    let out = reached.leaves()
                        || entrances
                            .iter()
                            .filter(|(index, _)| Some(*index) != asked.except)
                            .any(|(_, bounds)| reached.touches(&walk, *bounds));
                    (out, reached)
                };
                let (out, reached) = led(at);
                if out {
                    return None;
                }
                let nearest = walk.nearest_where(at, area.bodies.spacing(), |spot| {
                    !reached.holds(&walk, spot) && led(spot).0
                });
                Some(ShutIn { at, nearest })
            })
            .collect();
        for (asked, shut_in) in asked.iter().zip(shut_in) {
            let Some(ShutIn { at, nearest }) = shut_in else {
                continue;
            };
            problems.push((
                asked.site.clone(),
                ContentProblem::new(
                    "unreachable",
                    format!("{} at {}", asked.what, describe_point(at)),
                    "ground a walk leads out of, or a warp into the area or the spawn reaches",
                )
                .near(nearest.map(describe_point))
                .at_spot(nearest)
                .flaw(),
            ));
        }
    }
    problems
}

/// Ground no walk leads out of nor to an entrance: where it was asked about, and the nearest
/// ground a walk does lead out of.
struct ShutIn {
    at: Pos<Meters>,
    nearest: Option<Pos<Meters>>,
}

/// A place a check asks whether a walk leads out of: what it is, and where.
struct Asked {
    site: IslandSite,
    what: String,
    place: AskedPlace,
    /// The entrance it is, which leads nowhere else from it.
    except: Option<Option<u32>>,
}

/// Where a place a check asks about lies: at a point, or at the first ground within bounds.
enum AskedPlace {
    At(Pos<Meters>),
    Within(Rect<Meters>),
}

impl AskedPlace {
    fn bounds(&self) -> Rect<Meters> {
        match *self {
            AskedPlace::At(at) => Rect::new(at, Size::zero()),
            AskedPlace::Within(within) => within,
        }
    }
}

/// `place` when a character can be put there, else the nearest place of its area where one can:
/// on walkable ground, outside every warp object. None where the area has no such place.
pub fn standable(content: &Content, place: Place) -> Option<Place> {
    if check_place(content, place).is_ok() {
        return Some(place);
    }
    let area = loaded(content, place.area)?;
    let at =
        area.walk_on(place.storey, false)
            .nearest_where(place.at, area.bodies.spacing(), |at| {
                !area.warps.iter().any(|warp| warp.shape.covers(at))
            })?;
    Some(Place { at, ..place })
}

/// How far from a point lies all that decides whether it walks in `area`.
pub(crate) fn walk_reach(area: &Area) -> Meters {
    // A walk chunk reads the ground of the chunks beside it for the stands that reach into it.
    Meters(CHUNK_SIDE.0 * 2.0 + area.strewn_reach.0 * 2.0 + area.bodies.spacing().0)
}

pub fn check_place(content: &Content, place: Place) -> Result<(), ContentProblem> {
    if character_select::is_select(content, place.area) {
        return Err(ContentProblem::new(
            "not a world",
            format!("{} {}", place.area.path(content), describe_point(place.at)),
            "a place in an area players play in: the character select scene is only seen",
        ));
    }
    let Some(area) = loaded(content, place.area) else {
        return Ok(());
    };
    let walk = area.walk_on(place.storey, false);
    let key = place.area.path(content);
    let problem = |rule: &'static str, found: String| {
        let nearest = walk
            .nearest_where(place.at, area.bodies.spacing(), |at| {
                !area.warps.iter().any(|warp| warp.shape.covers(at))
            })
            .map(describe_point);
        ContentProblem::new(
            rule,
            found,
            format!("a place on walkable ground of {key}, outside every warp object"),
        )
        .near(nearest)
    };
    if !walk.walkable(place.at) {
        return Err(problem(
            "not walkable",
            format!("{key} {}", describe_point(place.at)),
        ));
    }
    for (index, object) in warping_objects(content, place.area) {
        if object.shape.covers(place.at) {
            return Err(problem(
                "in a warp object",
                format!(
                    "{key} {}, {} inside object {}",
                    place.at.x,
                    place.at.y,
                    object.display_name(index)
                ),
            ));
        }
    }
    Ok(())
}

fn describe_point(at: Pos<Meters>) -> String {
    format!("{:.2}, {:.2}", at.x, at.y)
}

pub fn sixteenth(v: f64) -> f64 {
    (v * 16.0).round() / 16.0
}

/// What makes the file of a tile of the ground: none for a tile with nothing to write.
type TileEncode<'a> = Box<dyn Fn() -> Option<Arc<[u8]>> + Send + Sync + 'a>;

/// The tiles `grid` keeps, each as its file of `spec` in `bundle` and what makes it.
fn tile_files<'a, T: GroundValue>(
    grid: &'a GroundGrid<T>,
    bundle: &str,
    spec: PartSpec,
) -> Vec<(String, TileEncode<'a>)> {
    grid.sources()
        .into_iter()
        .map(|key| {
            let file = format!("{bundle}/{}", spec.named(&key.name(), "png"));
            let encode: TileEncode<'a> = Box::new(move || grid.encode_tile(key));
            (file, encode)
        })
        .collect()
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

fn take_in<T: GroundValue>(
    ground: &GroundGrid<T>,
    earlier: &GroundGrid<T>,
    hashes: (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
) -> Option<KeptGround<T>> {
    let kept = ground.kept_from(earlier, |key| tile_alike(earlier, ground, key, hashes))?;
    ground.take_in(&kept);
    Some(kept)
}
