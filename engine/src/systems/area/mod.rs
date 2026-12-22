pub mod automatic;
pub mod blueprint;
pub mod carve;
pub mod character_select;
pub mod climbs;
pub mod fog;
pub mod ground_sound;
pub mod heavens;
pub mod laid;
pub mod landform;
pub mod lighting;
pub mod made_terrain;
pub mod object;
pub mod prop;
pub mod prop_material;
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
pub mod spawnable;
pub mod stages;
pub mod stand;
pub mod storey;
pub mod terrain;
pub mod transition;
pub mod vfx;
pub mod walk;
pub mod warp;
pub mod weather;
pub mod world_map;

pub use blueprint::{BlueprintDef, Flattened, PlacedBlueprint, Placement};
pub use character_select::{AreaFixture, CharacterPlace, CharacterPlaceIndex, Overlook};
pub use fog::{FogBank, FogShafts, LaidFog};

pub use climbs::{ClimbStep, FoundWay, Goer};
pub use lighting::{LightingDef, LightingId, PointLightDef};
pub use made_terrain::MadeTerrain;
pub use object::{AreaObject, ObjectDef, ObjectShape};
pub use prop::{
    Footprint, PropDef, PropId, PropPlacement, PropStance, StrewClearing, StrewDef, StrewId,
    StrewMix, StrewOf, Strewn,
};
pub use scene::SceneNode;
pub use script::{
    AREA_RUNNER, BLUEPRINT_RUNNER, OBJECT_RUNNER, PLACED_RUNNERS, Place, Started, Warps,
};
pub use snap::SnapSurfaces;
pub use soundscape::{LaidSoundscape, SoundChannel, SoundscapeDef, SoundscapeId};
pub use storey::{AreaBuilding, AreaClimb, ReachEnd, Storeys};

use self::carve::Carvings;
pub use terrain::{SurfaceDef, SurfaceId, TerrainDef, TerrainId, Walk};
pub use walk::{AreaWalk, WalkLayer, WalkQuestion, WalkReach, WalksHeld};
pub use weather::{
    ClimateDef, ClimateId, ClimateRegion, DayCycle, FallSound, Lightning, MAX_RAIN_SHELLS,
    NextSpell, Rainfall, RegionClimate, Snowfall, Spell, SpellBounds, SpellCourse, SpellLength,
    TimeOfDay, TimeOfDayName, Weather, WeatherRegion, Wind,
};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::convert::Infallible;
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
use strum::{EnumString, IntoStaticStr, VariantArray};

use self::recheck::{AreasRechecked, Rechecked};
use crate::core::aged::AgedHold;
use crate::core::audio::playback::SfxId;
use crate::core::carve::Opening;
use crate::core::chunk::{CHUNK_SIDE, Chunk};
use crate::core::content::AssetKind;
use crate::core::content::ErrorPlace;
use crate::core::content::media::GltfInfos;
use crate::core::content::{
    Bundle, Content, ContentFile, ContentId, ContentProblem, ContentRegistry, FileHash, FileHashes,
    FileShape, FileWriter, LoadStep, Loading, NamedContent, Nearby, PartSpec, Parts, RowCheck,
    fields_file, serial,
};
use crate::core::derived::{self, DerivedKey};
use crate::core::geometry::inside_outline;
use crate::core::ground::{
    BodyHeld, Channel, DrawnBody, DrawnLiquid, DrawnLiquids, FreezingLiquids, GroundGrid,
    GroundSize, GroundValue, Groundwork, Groundworks, Heightfield, KeptGround, LaidGround,
    LiquidMap, LiquidSurface, MAX_TERRAINS, MIN_SIDE, MadeTerrains, PaintMap, RainMap, Relief,
    SAMPLES_PER_METER, StoodOn, TILE_SIDE, TileAt, TileKey, TileVersion, UpperFloor, WalkedLiquids,
    WarmthMap, frozen_over, painted_over,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::script::{Expr, ScriptModule, Scripts};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{
    Celsius, Degrees, GROUND_ORIGIN, GridDims, MeterSize, Meters, Seconds, Storey, StoreyPos,
};
use crate::systems::GameSettings;
use crate::systems::actor::Pose;
use crate::systems::area::scenery::expand::SceneryChunk;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyTable;
use crate::systems::area::stand::{GrownProp, Stands};
use crate::systems::area_instance::AreaInstanceRules;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::build::building::DoorLeaf;
use crate::systems::build::{
    Building, BuiltPiece, BuiltPieces, Climb, Floor, LaidFault, LaidOn, LaidProp, LaidWork, Roof,
    WallRun,
};
use crate::systems::liquid::{Footing, LiquidDef, LiquidId, LiquidLaid, MAX_LIQUIDS};
use crate::systems::mount::MountKind;
use crate::systems::movement::field::CELL;
use crate::systems::movement::{Bodies, WalkLimits};
use crate::systems::npc::NpcId;
use crate::systems::population::{Lives, PopulationDef, ThickPopulation};
use crate::systems::region::{self, AreaParent, RegionDef, RegionFault, RegionKey, Regions};
use crate::systems::spawner::{Spawner, Stocked};
use crate::systems::way::Way;
use automatic::{AutomaticPiece, LaidAutomatic, Skip};
use blueprint::{FlattenAt, FlattenError};
use lighting::MAX_LIGHTS;
use prop::MAX_PROPS;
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
        .file::<prop_material::PropMaterialDef>()
        .file::<TerrainDef>()
        .named::<TerrainDef>()
        .file::<SurfaceDef>()
        .named::<SurfaceDef>()
        .bundle::<BlueprintDef>()
        .bundle::<AreaDef>()
        .named::<AreaDef>()
        .file::<LightingDef>()
        .file::<ClimateDef>()
        .file::<SoundscapeDef>()
        .file::<StrewDef>()
        .file::<landform::LandDef>()
        .file::<crate::systems::region::naming::LandNamesDef>()
        .file::<world_map::WorldMapDef>()
        .file::<spawnable::SpawnableDef>()
        .named::<spawnable::SpawnableDef>()
        .modules::<spawnable::SpawnableDef>()
        .json_part(scene::json_part(AreaDef::TABLE))
        .json_part(scene::json_part(BlueprintDef::TABLE))
        .hook(LoadStep::Files, prop::check_fitted)
        .hook(LoadStep::Across, terrain::check_all)
        .hook(LoadStep::Across, vfx::check_sites)
        .hook(LoadStep::Across, terrain::check_pictures)
        .hook(LoadStep::Across, prop_material::check_all)
        .hook(LoadStep::Across, prop::check_pictured)
        .hook(LoadStep::Across, lighting::check_shaders)
        .hook(LoadStep::Across, check_made_warmth)
        .hook(LoadStep::Expand, flatten_all)
        .hook(LoadStep::Assemble, build_all)
        .hook(LoadStep::Across, world_map::check_all)
        .hook(LoadStep::Across, check_parents)
        .hook(LoadStep::Settings, fog::check_all);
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

/// How many chunks an area keeps what its stands grow in, at the most: several times those one
/// hold of the ground round a body asks about, so that what its walks, its shelter and the
/// holds beside it share is grown once.
const GROWN_CHUNKS_KEPT: usize = 512;
/// How many of a region's widths apart the ground is read at for the climate its weather runs in.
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
/// level their maker likes: where the bundle has none, the climate's own warmth holds everywhere.
pub const WARMTH: PartSpec = PartSpec::Keyed {
    folder: "warmth",
    exts: AssetKind::Image.extensions(),
};

/// A place in the world: a stretch of ground painted with terrains, with liquid lying on it, the
/// light it stands in, its climate and how its rain falls over it, and a scene of modules on it.
/// Its scene, the tiles of its heights, paint and liquid, and its rain map are parts of its bundle.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaDef {
    pub name: String,
    pub size: GroundSize,
    /// How low and high the ground lies, and how rugged it is made where no tile of its
    /// heights says what lies there.
    pub relief: Relief,
    /// How steep a slope still walks.
    pub max_slope: Degrees,
    /// The terrains the paint names by their index here: the first is the ground where nothing is
    /// painted. The editor adds a terrain as it is first painted.
    pub terrains: Vec<TerrainId>,
    /// The liquids the liquid map names by their index here. The editor adds a liquid as it is
    /// first laid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub liquids: Vec<LiquidId>,
    /// The terrains its made ground takes by its slope and the air over it, finer than any file
    /// of its paint says: the first that holds for a made pixel wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made_terrains: Vec<MadeTerrain>,
    pub lighting: LightingId,
    pub climate: ClimateId,
    /// The recipe its land is raised from, with the seed that makes this land of it. Its ground
    /// is only what its tiles hold without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land: Option<landform::AreaLand>,
    /// The file of names its regions are drawn from its land by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<crate::systems::region::naming::LandNamesId>,
    /// The regions named from its land that are left out here, by their keys.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unnamed: Vec<RegionKey>,
    /// The places its ground leaves out a prop it grows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skips: Vec<Skip>,
    /// The kinds of mount nobody rides here: one called here is refused, and a rider who warps in
    /// arrives on foot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bars_mounts: Vec<MountKind>,
    /// With it, the area is never shared: it is only ever entered as an instance, an instance of it
    /// that is one party's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<AreaInstanceRules>,
    /// How many pixels a metre of the area's ground spans in its maps' sharpest pictures, in place
    /// of the game's `map_detail`: a small area can afford the sharp maps that would take a vast
    /// one too long to draw and too much room to keep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_detail: Option<MapDetail>,
    /// The area it lies in, for the trail of names its places are read by: in another area's
    /// region, or in no other area at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<AreaParent>,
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

    fn fresh(near: &Nearby) -> Result<AreaDef, String> {
        let size = GroundSize {
            width: 16,
            height: 12,
        };
        let relief = Relief {
            lowest: Meters(-8.0),
            highest: Meters(16.0),
            detail: 0,
            roughness: 0,
        };
        Ok(AreaDef {
            name: near.name(),
            size,
            relief,
            max_slope: Degrees(38.0),
            terrains: vec![near.file()?],
            liquids: Vec::new(),
            made_terrains: Vec::new(),
            lighting: near.file()?,
            climate: near.file()?,
            land: None,
            names: None,
            unnamed: Vec::new(),
            skips: Vec::new(),
            bars_mounts: Vec::new(),
            instance: None,
            map_detail: None,
            parent: None,
            scene: Arc::new(vec![SceneNode::module(scene::ModuleNode::new(
                AreaModule::Fog(FogBank::light_over(size.bounds())),
            ))]),
            heights: Heightfield::flat(size, relief),
            paint: PaintMap::plain(size),
            liquid: LiquidSurface::dry(size, relief),
            liquid_map: LiquidMap::plain(size),
            rain: RainMap::everywhere(size),
            warmth: WarmthMap::climates(size),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        self.size.check("/size", MIN_SIDE, cx);
        self.relief.check("/relief", cx);
        cx.range(
            "/max_slope",
            self.max_slope.0,
            0.0,
            UPRIGHT.0,
            "degrees of slope",
        );
        cx.range(
            "/terrains",
            self.terrains.len(),
            1,
            MAX_TERRAINS,
            "terrains",
        );
        cx.range("/liquids", self.liquids.len(), 0, MAX_LIQUIDS, "liquids");
        made_terrain::check(&self.made_terrains, &self.terrains, cx);
        if let Some(rules) = &self.instance {
            rules.check("/instance", cx);
        }
        if let Some(detail) = self.map_detail {
            cx.at_least("/map_detail", detail.0, f32::EPSILON, "pixels a meter");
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
        let modules = settings
            .clone()
            .into_generator()
            .into_root_schema_for::<AreaModule>()
            .to_value();
        BTreeMap::from([(SCENE_FILE, modules)])
    }

    fn read_parts(&mut self, parts: &mut Parts) {
        scene::read(Arc::make_mut(&mut self.scene), &BTreeMap::new(), parts);
        self.heights = Heightfield::flat(self.size, self.relief);
        self.paint = PaintMap::plain(self.size);
        self.liquid = LiquidSurface::dry(self.size, self.relief);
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
    /// scenery stands on it: what the editor shows of a ground it shapes before it is written.
    pub fn played_ground<'a>(
        &self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a AreaModule>,
    ) -> PlayedGround {
        let ground = self.ground(content, modules);
        PlayedGround {
            terrains: ground.terrains,
            heights: ground.heights,
            paint: ground.paint,
            liquid: ground.liquid,
            liquid_map: ground.liquid_map,
            liquids: ground.liquids,
        }
    }

    /// The area's ground as it is played: what its files hold with what its scene's `modules`
    /// lay on it worked in, the ground they shape first and then the liquid they lay.
    fn ground<'a>(
        &self,
        content: &Content,
        modules: impl IntoIterator<Item = &'a AreaModule>,
    ) -> Ground {
        let modules: Vec<&AreaModule> = modules.into_iter().collect();
        let laid: Vec<&LiquidLaid> = modules
            .iter()
            .filter_map(|module| match module {
                AreaModule::Liquid(laid) => Some(laid),
                _ => None,
            })
            .collect();
        // The bed each laid liquid cuts, by the liquid's place among those laid.
        let beds: Vec<Option<Groundwork>> = laid
            .iter()
            .map(|path| path.bed(self.joined_by(path, &laid)))
            .collect();
        let channels_of = |worked: &Option<Arc<Groundworks>>, at: &[Option<usize>]| {
            let channels: Vec<Option<Arc<Channel>>> = at
                .iter()
                .map(|bed| worked.as_ref()?.channel((*bed)?))
                .collect();
            channels
        };
        // A way grades and paints only what lies dry of it, so the liquid is first laid over
        // the ground with nothing but its beds cut, to tell where that is.
        let has_ways = modules
            .iter()
            .any(|module| matches!(module, AreaModule::Way(_)));
        let before_ways = has_ways.then(|| {
            let cut: Vec<Groundwork> = beds.iter().flatten().cloned().collect();
            let mut next = 0;
            let at: Vec<Option<usize>> = beds
                .iter()
                .map(|bed| {
                    bed.as_ref().map(|_| {
                        next += 1;
                        next - 1
                    })
                })
                .collect();
            let worked = Groundworks::over(&self.heights, &cut);
            let heights = worked
                .as_ref()
                .map_or_else(|| self.heights.clone(), |worked| worked.heights());
            let lying = self.lying_liquids(content, &heights, &laid, &channels_of(&worked, &at));
            (heights, lying.surface)
        });
        let depth = |at: Pos<Meters>| match &before_ways {
            Some((heights, liquid)) => liquid.depth_at(heights, at).0,
            None => 0.0,
        };
        let floor_levels: Vec<Groundwork> = modules
            .iter()
            .filter(|module| matches!(module, AreaModule::Floor(_)))
            .flat_map(|module| laid::groundwork(content, &self.heights, module, &depth))
            .collect();
        let floored = Groundworks::over(&self.heights, &floor_levels)
            .map_or_else(|| self.heights.clone(), |worked| worked.heights());
        // A module reads the ground it lies on, and ground is worked out by whoever first reads
        // it: what is said under the modules is worked out side by side first, and the modules
        // then read side by side, so no tile waits for another to be worked out.
        let lies = laid::places(modules.iter().copied());
        let read_floored = || floored.read_said_at(lies.iter().copied());
        match &before_ways {
            Some((heights, liquid)) => read_side_by_side(&[
                &read_floored,
                &|| heights.read_said_at(lies.iter().copied()),
                &|| liquid.read_said_at(lies.iter().copied()),
            ]),
            None => read_side_by_side(&[&read_floored]),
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
        let mut bed_at = vec![None; laid.len()];
        let mut painted = Vec::new();
        let mut liquid = 0;
        for (module, (shapes, paints)) in modules.iter().zip(shaped) {
            if let AreaModule::Liquid(_) = module {
                if let Some(bed) = &beds[liquid] {
                    bed_at[liquid] = Some(groundwork.len());
                    groundwork.push(bed.clone());
                }
                liquid += 1;
            }
            groundwork.extend(shapes);
            painted.extend(paints);
        }
        let mut terrains = self.terrains.clone();
        let painted = laid::paint(&mut terrains, painted);
        let worked = Groundworks::over(&self.heights, &groundwork);
        let heights = worked
            .as_ref()
            .map_or_else(|| self.heights.clone(), |worked| worked.heights());
        let channels = channels_of(&worked, &bed_at);
        let lying = self.lying_liquids(content, &heights, &laid, &channels);
        Ground {
            size: self.size,
            max_slope: self.max_slope,
            terrains,
            liquids: lying.liquids,
            made_terrains: made_terrain::rules(
                &self.made_terrains,
                &self.terrains,
                self.climate.get(content).air,
            ),
            floored: worked.is_some().then_some(floored),
            heights,
            paint: painted_over(&self.paint, painted),
            liquid: lying.surface,
            liquid_map: lying.map,
            drawn: lying.drawn,
            channels,
            rain: self.rain.clone(),
            warmth: self.warmth.clone(),
            lighting: self.lighting.get(content).clone(),
            climate: self.climate.get(content).clone(),
            skips: self.skips.clone(),
        }
    }

    /// The level of the liquid a path runs into where it ends: that of a body among `laid`
    /// whose hollow its last point lies in, or of the liquid the area's tiles hold there. None
    /// for what is no path, or ends on dry ground.
    fn joined_by(&self, path: &LiquidLaid, laid: &[&LiquidLaid]) -> Option<Meters> {
        let LiquidLaid::Path { points, .. } = path else {
            return None;
        };
        let end = *points.last()?;
        let ground = self.heights.height_at(end);
        let body = laid.iter().find_map(|laid| match laid {
            LiquidLaid::Body {
                at, level, within, ..
            } if level.0 > ground.0 && at.distance_to(end) <= within.0 => Some(*level),
            _ => None,
        });
        body.or_else(|| self.liquid.surface_over(&self.heights, end))
    }

    /// The liquids that lie on the area and where, as it is played: those its tiles hold with
    /// those `laid` by its scene worked in over the ground of `heights`, a path in the bed of
    /// `channels` cut for it, each then lying as the liquid it freezes into where the air over
    /// it is cold enough. A liquid only the scene lays, or only freezing makes, is listed after
    /// the area's own.
    fn lying_liquids(
        &self,
        content: &Content,
        heights: &Heightfield,
        laid: &[&LiquidLaid],
        channels: &[Option<Arc<Channel>>],
    ) -> LyingLiquids {
        let mut liquids = self.liquids.clone();
        let listed = |liquids: &mut Vec<LiquidId>, liquid: LiquidId| {
            let at = liquids.iter().position(|listed| *listed == liquid);
            let at = at.unwrap_or_else(|| {
                liquids.push(liquid);
                liquids.len() - 1
            });
            // An index past what a map can name is refused where the liquids are counted.
            u8::try_from(at).unwrap_or(u8::MAX)
        };
        let drawn = laid
            .iter()
            .zip(channels)
            .filter_map(|(laid, channel)| match laid {
                LiquidLaid::Body {
                    liquid,
                    at,
                    level,
                    within,
                } => Some(DrawnLiquid::Body(DrawnBody {
                    liquid: listed(&mut liquids, *liquid),
                    at: *at,
                    level: *level,
                    within: *within,
                })),
                LiquidLaid::Dry { outline } => Some(DrawnLiquid::Dry(outline.clone())),
                LiquidLaid::Path { liquid, .. } => Some(DrawnLiquid::Path {
                    liquid: listed(&mut liquids, *liquid),
                    channel: channel.clone()?,
                }),
            })
            .collect();
        let drawn = DrawnLiquids::over(heights, &self.liquid, drawn);
        let (surface, map) = match &drawn {
            Some(drawn) => (drawn.surface(), drawn.map(&self.liquid_map)),
            None => (self.liquid.clone(), self.liquid_map.clone()),
        };
        let map = match self.climate.get(content).air {
            Some(air) => {
                let freezes = liquids
                    .clone()
                    .iter()
                    .map(|liquid| {
                        let freezes = content.table::<LiquidDef>().get(*liquid)?.freezes?;
                        Some((freezes.below, listed(&mut liquids, freezes.into)))
                    })
                    .collect();
                let freezing = FreezingLiquids { freezes, air };
                frozen_over(&map, &surface, &self.warmth, freezing)
            }
            None => map,
        };
        LyingLiquids {
            liquids,
            surface,
            map,
            drawn,
        }
    }
}

/// The liquids lying on an area as it is played, the surface they lie at and the map naming
/// which lies where, with what the scene drew of them.
struct LyingLiquids {
    liquids: Vec<LiquidId>,
    surface: LiquidSurface,
    map: LiquidMap,
    drawn: Option<Arc<DrawnLiquids>>,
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

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AreaModule {
    Object(ObjectDef),
    Prop(PropPlacement),
    Strewn(Strewn),
    Light(PointLightDef),
    Fog(FogBank),
    Blueprint(Placement),
    Spawner(Spawner),
    Population(Lives),
    Resident(Resident),
    Script(ScriptModule),
    CharacterPlace(CharacterPlace),
    Overlook(Overlook),
    Region(RegionDef),
    Building(Building),
    Liquid(LiquidLaid),
    Floor(Floor),
    Roof(Roof),
    Wall(WallRun),
    Way(Way),
    Climb(Climb),
}

/// A module's own fields, written without its kind.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ModuleFields<'a> {
    Object(&'a ObjectDef),
    Prop(&'a PropPlacement),
    Strewn(&'a Strewn),
    Light(&'a PointLightDef),
    Fog(&'a FogBank),
    Blueprint(&'a Placement),
    Spawner(&'a Spawner),
    Population(&'a Lives),
    Resident(&'a Resident),
    Script(&'a ScriptModule),
    CharacterPlace(&'a CharacterPlace),
    Overlook(&'a Overlook),
    Region(&'a RegionDef),
    Building(&'a Building),
    Liquid(&'a LiquidLaid),
    Floor(&'a Floor),
    Roof(&'a Roof),
    Wall(&'a WallRun),
    Way(&'a Way),
    Climb(&'a Climb),
}

impl AreaModule {
    pub(crate) fn fields(&self) -> ModuleFields<'_> {
        match self {
            AreaModule::Object(fields) => ModuleFields::Object(fields),
            AreaModule::Prop(fields) => ModuleFields::Prop(fields),
            AreaModule::Strewn(fields) => ModuleFields::Strewn(fields),
            AreaModule::Light(fields) => ModuleFields::Light(fields),
            AreaModule::Fog(fields) => ModuleFields::Fog(fields),
            AreaModule::Blueprint(fields) => ModuleFields::Blueprint(fields),
            AreaModule::Spawner(fields) => ModuleFields::Spawner(fields),
            AreaModule::Population(fields) => ModuleFields::Population(fields),
            AreaModule::Resident(fields) => ModuleFields::Resident(fields),
            AreaModule::Script(fields) => ModuleFields::Script(fields),
            AreaModule::CharacterPlace(fields) => ModuleFields::CharacterPlace(fields),
            AreaModule::Overlook(fields) => ModuleFields::Overlook(fields),
            AreaModule::Region(fields) => ModuleFields::Region(fields),
            AreaModule::Building(fields) => ModuleFields::Building(fields),
            AreaModule::Liquid(fields) => ModuleFields::Liquid(fields),
            AreaModule::Floor(fields) => ModuleFields::Floor(fields),
            AreaModule::Roof(fields) => ModuleFields::Roof(fields),
            AreaModule::Wall(fields) => ModuleFields::Wall(fields),
            AreaModule::Way(fields) => ModuleFields::Way(fields),
            AreaModule::Climb(fields) => ModuleFields::Climb(fields),
        }
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AreaModuleKind {
    Object,
    Prop,
    Strewn,
    Light,
    Fog,
    Blueprint,
    Spawner,
    Population,
    Resident,
    Script,
    CharacterPlace,
    Overlook,
    Region,
    Building,
    Liquid,
    Floor,
    Roof,
    Wall,
    Way,
    Climb,
}

impl AreaModuleKind {
    pub fn tag(self) -> &'static str {
        self.into()
    }
}

impl AreaModule {
    pub fn kind(&self) -> AreaModuleKind {
        match self {
            AreaModule::Object(_) => AreaModuleKind::Object,
            AreaModule::Prop(_) => AreaModuleKind::Prop,
            AreaModule::Strewn(_) => AreaModuleKind::Strewn,
            AreaModule::Light(_) => AreaModuleKind::Light,
            AreaModule::Fog(_) => AreaModuleKind::Fog,
            AreaModule::Blueprint(_) => AreaModuleKind::Blueprint,
            AreaModule::Spawner(_) => AreaModuleKind::Spawner,
            AreaModule::Population(_) => AreaModuleKind::Population,
            AreaModule::Resident(_) => AreaModuleKind::Resident,
            AreaModule::Script(_) => AreaModuleKind::Script,
            AreaModule::CharacterPlace(_) => AreaModuleKind::CharacterPlace,
            AreaModule::Overlook(_) => AreaModuleKind::Overlook,
            AreaModule::Region(_) => AreaModuleKind::Region,
            AreaModule::Building(_) => AreaModuleKind::Building,
            AreaModule::Liquid(_) => AreaModuleKind::Liquid,
            AreaModule::Floor(_) => AreaModuleKind::Floor,
            AreaModule::Roof(_) => AreaModuleKind::Roof,
            AreaModule::Wall(_) => AreaModuleKind::Wall,
            AreaModule::Way(_) => AreaModuleKind::Way,
            AreaModule::Climb(_) => AreaModuleKind::Climb,
        }
    }

    /// Moves what places the module on the ground by `dx`, `dy`, snapped to sixteenths of a metre.
    pub fn shift(&mut self, dx: f64, dy: f64) {
        let moved = |at: Pos<Meters>| Pos::new(sixteenth(at.x + dx), sixteenth(at.y + dy));
        let moved_rect = |rect: Rect<Meters>| Rect::new(moved(rect.origin), rect.size);
        match self {
            AreaModule::Object(object) => {
                object.shape = match object.shape {
                    ObjectShape::Point(at) => ObjectShape::Point(moved(at)),
                    ObjectShape::Rect(rect) => ObjectShape::Rect(moved_rect(rect)),
                };
            }
            AreaModule::Fog(bank) => bank.rect = moved_rect(bank.rect),
            AreaModule::Prop(prop) => prop.at = moved(prop.at),
            AreaModule::Light(light) => light.at = moved(light.at),
            AreaModule::Blueprint(placement) => placement.at = moved(placement.at),
            AreaModule::Resident(resident) => resident.at = moved(resident.at),
            AreaModule::Spawner(spawner) => spawner.within = spawner.within.map(moved_rect),
            AreaModule::Population(lives) => {
                for point in lives.points_mut() {
                    *point = moved(*point);
                }
            }
            AreaModule::Script(_) => {}
            AreaModule::CharacterPlace(place) => place.at = moved(place.at),
            AreaModule::Overlook(overlook) => {
                overlook.eye = moved(overlook.eye);
                overlook.target = moved(overlook.target);
            }
            AreaModule::Region(RegionDef { border: points, .. })
            | AreaModule::Strewn(Strewn {
                outline: points, ..
            }) => {
                for point in points {
                    *point = moved(*point);
                }
            }
            AreaModule::Building(building) => building.at = moved(building.at),
            AreaModule::Roof(roof) => roof.at = moved(roof.at),
            AreaModule::Liquid(laid) => {
                for point in laid.points_mut() {
                    *point = moved(*point);
                }
            }
            AreaModule::Floor(Floor {
                outline: points, ..
            })
            | AreaModule::Wall(WallRun { points, .. })
            | AreaModule::Way(Way { points, .. }) => {
                for point in points {
                    *point = moved(*point);
                }
            }
            AreaModule::Climb(climb) => {
                climb.foot = moved(climb.foot);
                climb.top = moved(climb.top);
            }
        }
    }

    /// Where on the ground the module stands: the middle of what it covers; none for one bound to
    /// no stretch of it.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            AreaModule::Object(object) => Some(object.shape.center()),
            AreaModule::Fog(bank) => Some(bank.rect.center()),
            AreaModule::Prop(prop) => Some(prop.at),
            AreaModule::Strewn(strewn) => Some(strewn.bounds().center()),
            AreaModule::Light(light) => Some(light.at),
            AreaModule::Blueprint(placement) => Some(placement.at),
            AreaModule::Resident(resident) => Some(resident.at),
            AreaModule::Spawner(spawner) => spawner.within.map(|within| within.center()),
            AreaModule::Population(lives) => lives.anchor(),
            AreaModule::Script(_) => None,
            AreaModule::CharacterPlace(place) => Some(place.at),
            AreaModule::Overlook(overlook) => Some(overlook.eye),
            AreaModule::Region(_) => None,
            AreaModule::Building(building) => Some(building.at),
            AreaModule::Liquid(laid) => Some(laid.anchor()),
            AreaModule::Floor(floor) => Some(floor.middle()),
            AreaModule::Roof(roof) => Some(roof.middle()),
            AreaModule::Wall(run) => Some(run.middle()),
            AreaModule::Way(way) => Some(way.middle()),
            AreaModule::Climb(climb) => Some(climb.middle()),
        }
    }

    /// The places the module leaves out a piece it works out.
    pub fn skips(&self) -> &[Skip] {
        match self {
            AreaModule::Floor(floor) => &floor.skips,
            AreaModule::Way(way) => &way.skips,
            AreaModule::Wall(run) => &run.skips,
            AreaModule::Building(building) => &building.skips,
            AreaModule::Strewn(strewn) => &strewn.skips,
            _ => &[],
        }
    }

    /// The places the module leaves out a piece it works out, to change: none for one that
    /// works out nothing.
    pub fn skips_mut(&mut self) -> Option<&mut Vec<Skip>> {
        match self {
            AreaModule::Floor(floor) => Some(&mut floor.skips),
            AreaModule::Way(way) => Some(&mut way.skips),
            AreaModule::Wall(run) => Some(&mut run.skips),
            AreaModule::Building(building) => Some(&mut building.skips),
            AreaModule::Strewn(strewn) => Some(&mut strewn.skips),
            _ => None,
        }
    }

    /// Every condition of the sky the module follows, with where in the module it is written.
    pub fn whens(&self) -> Vec<(String, &SkyCondition)> {
        match self {
            AreaModule::Light(light) => light
                .when
                .iter()
                .map(|when| ("/when".to_owned(), when))
                .collect(),
            AreaModule::Fog(bank) => bank
                .when
                .iter()
                .map(|when| ("/when".to_owned(), when))
                .collect(),
            AreaModule::Building(building) => building.whens(),
            _ => Vec::new(),
        }
    }

    /// Holds the module, at `pointer` of its scene file, to the rules it keeps alone.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            AreaModule::Spawner(spawner) => spawner.check(pointer, cx),
            AreaModule::Population(lives) => lives.check(pointer, cx),
            AreaModule::Prop(prop) => prop.check(pointer, cx),
            AreaModule::Strewn(strewn) => strewn.check(pointer, cx),
            AreaModule::Light(light) => light.check(pointer, cx),
            AreaModule::Fog(bank) => bank.check(pointer, cx),
            AreaModule::Building(building) => building.check(pointer, cx),
            AreaModule::Liquid(laid) => laid.check(pointer, cx),
            AreaModule::Floor(floor) => floor.check(pointer, cx),
            AreaModule::Roof(roof) => roof.check(pointer, cx),
            AreaModule::Wall(run) => run.check(pointer, cx),
            AreaModule::Way(way) => way.check(pointer, cx),
            AreaModule::Climb(climb) => climb.check(pointer, cx),
            AreaModule::Resident(resident) => {
                cx.range(
                    format!("{pointer}/facing"),
                    resident.facing.0,
                    0.0,
                    360.0,
                    "degrees",
                );
                if let Some(respawn) = resident.respawn {
                    cx.at_least(format!("{pointer}/respawn"), respawn.0, 0.0, "seconds");
                }
            }
            _ => {}
        }
    }
}

/// The ground of a safe region.
#[derive(Clone, Debug, PartialEq)]
pub struct SafeGround {
    pub outline: Vec<Pos<Meters>>,
    pub bounds: Rect<Meters>,
}

impl SafeGround {
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        self.bounds.contains(at) && inside_outline(&self.outline, at)
    }
}

/// An npc living at a spot of the area, facing a way and holding a pose there.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resident {
    pub npc: NpcId,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    /// The storey it lives on: the ground's, or a floor laid over it.
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    pub storey: Storey,
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub facing: Degrees,
    #[serde(default, skip_serializing_if = "is_idle")]
    pub pose: Pose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<Expr>,
    /// How long after its body goes it stands at its spot again. Without one it stays gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn: Option<Seconds>,
}

fn is_idle(pose: &Pose) -> bool {
    *pose == Pose::Idle
}

impl Resident {
    /// Where it lives, and on which storey.
    pub fn stands(&self) -> StoreyPos {
        StoreyPos::new(self.at, self.storey)
    }
}

pub struct PlacedModules(pub Vec<Vec<Flattened>>);

pub struct PlacedBlueprints(pub Vec<Vec<PlacedBlueprint>>);

pub fn placed(content: &Content, area: AreaId) -> &[Flattened] {
    content
        .built::<PlacedModules>()
        .0
        .get(area.index())
        .map_or(&[], Vec::as_slice)
}

pub fn placements(content: &Content, area: AreaId) -> &[PlacedBlueprint] {
    content
        .built::<PlacedBlueprints>()
        .0
        .get(area.index())
        .map_or(&[], Vec::as_slice)
}

pub fn modules(content: &Content, area: AreaId) -> impl Iterator<Item = &AreaModule> {
    placed(content, area).iter().map(|placed| &placed.module)
}

/// Where an npc lives: the first area that places it as a resident, at its spot there.
pub fn residence(content: &Content, npc: NpcId) -> Option<Place> {
    content.ids::<AreaDef>().find_map(|area| {
        modules(content, area).find_map(|module| match module {
            AreaModule::Resident(resident) if resident.npc == npc => {
                Some(Place::on(area, resident.stands()))
            }
            _ => None,
        })
    })
}

pub fn objects(modules: &[Flattened]) -> impl Iterator<Item = (u32, &ObjectDef)> {
    modules
        .iter()
        .enumerate()
        .filter_map(|(index, placed)| match &placed.module {
            AreaModule::Object(object) => Some((index as u32, object)),
            _ => None,
        })
}

pub fn npcs<'a>(
    content: &'a Content,
    modules: &'a [Flattened],
) -> impl Iterator<Item = NpcId> + 'a {
    modules
        .iter()
        .flat_map(move |placed| -> Box<dyn Iterator<Item = NpcId> + 'a> {
            match &placed.module {
                AreaModule::Resident(resident) => Box::new(std::iter::once(resident.npc)),
                AreaModule::Spawner(spawner) => Box::new(spawner.npcs(content)),
                AreaModule::Population(lives) => Box::new(lives.population().get(content).npcs()),
                _ => Box::new(std::iter::empty()),
            }
        })
}

pub fn residents(modules: &[Flattened]) -> impl Iterator<Item = NpcId> + '_ {
    modules.iter().filter_map(|placed| match &placed.module {
        AreaModule::Resident(resident) => Some(resident.npc),
        _ => None,
    })
}

/// The objects of `area` its scripts make doorways, each with its index among the area's placed
/// modules, worked out from the modules: for the checks that run before the area is built, where
/// [`warp::warp_objects`] has none yet.
pub fn doorway_objects(content: &Content, area: AreaId) -> Vec<(u32, &ObjectDef)> {
    let Some(scripts) = content.try_built::<Scripts>() else {
        return Vec::new();
    };
    warp::doorways_among(scripts, area, placed(content, area))
        .map(|(index, object, _)| (index, object))
        .collect()
}

/// The warp whose doorway `at` lies in, among the objects of the shown world.
pub fn warp_at(world: &mut World, at: Pos<Meters>) -> Option<Entity> {
    world
        .query::<(Entity, &AreaObject)>()
        .iter(world)
        .find(|(_, object)| object.warp.is_some() && object.shape.covers(at))
        .map(|(entity, _)| entity)
}

/// A part of a prop's footprint where it stands, with the placement it came from: its model's
/// top then says how high it stands over any spot of it.
#[derive(Clone)]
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
        liquid.footing.pace_kept(liquid.viscosity, self.depth)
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
            footing: liquid.footing,
            floats: liquid.floats && liquid.footing != Footing::Solid,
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
    pub paint: PaintMap,
    /// What its made paint takes by its slope and the air over it.
    pub made_terrains: MadeTerrains,
    pub liquid: LiquidSurface,
    pub liquid_map: LiquidMap,
    /// The share of the downpour each stretch of the area gets.
    pub rain: RainMap,
    /// How warm the air lies at height zero over each stretch of the area.
    pub warmth: WarmthMap,
    pub lighting: LightingDef,
    pub climate: ClimateDef,
    /// The ground of its regions that are safe, which the wild keep out of.
    pub safe: Vec<SafeGround>,
    /// The parts of it its makers named, as a tree.
    pub regions: Arc<Regions>,
    pub fogs: Vec<LaidFog>,
    /// The soundscapes its regions carry, each over its region's ground.
    pub soundscapes: Vec<LaidSoundscape>,
    /// The props the area's objects stand as: each one's look where it stands, keeping the ground
    /// under it as a placed prop does.
    pub stood: Vec<PropPlacement>,
    /// What its terrains grow wherever they paint the ground, a chunk at a time as it is looked at.
    pub stands: Stands,
    /// What its stands grow in the chunks asked about lately: whoever asks about a stretch of
    /// ground (where bodies walk on it, what shelters it) asks about every chunk around it, and
    /// many ask about the same.
    grown_lately: quick_cache::sync::Cache<SceneryChunk, Arc<[GrownProp]>>,
    /// The ground the area's strewn patches strew nothing on, which every expansion of them
    /// keeps clear of.
    pub strew_clearing: Arc<StrewClearing>,
    /// What its props that snap to the ground rest on.
    pub snap_surfaces: SnapSurfaces,
    /// Every prop the area's placed props, scatters and stands may stand, once each and in order.
    pub prop_kinds: Arc<[PropId]>,
    /// The modules that stand the area's props, placed and scattered, in the order of the scene:
    /// what any chunk's props are worked out from alone.
    pub prop_sources: Arc<[AreaModule]>,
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
    placements_by_chunk: HashMap<Chunk, Vec<u32>>,
    /// The populations its scene lays by their thickness, in their order among its modules.
    populations: Vec<ThickPopulation>,
    /// Its doorways, as its scripts say once the game has loaded.
    pub doorways: Vec<warp::WarpObject>,
}

impl Area {
    /// Its paint as it lies on its heights under its air: what reads which terrain lies where.
    pub fn laid(&self) -> LaidGround<'_> {
        self.laid_on(&self.heights, &self.paint, &self.liquid)
    }

    /// The props the area's stands grow in `chunk`, each with the share its site draws.
    pub fn grown_in(&self, chunk: SceneryChunk) -> Arc<[GrownProp]> {
        if self.stands.is_empty() {
            return Arc::default();
        }
        let Ok(grown) = self.grown_lately.get_or_insert_with(&chunk, || {
            let grown = self.stands.shared_props_in(
                self.laid(),
                &self.strew_clearing,
                self.size.bounds(),
                chunk,
            );
            Ok::<_, Infallible>(grown.into())
        });
        grown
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
            .filter(|lying| lying.liquid.get(content).footing != Footing::Solid)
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
        let deep = match liquid.footing {
            Footing::Waded { deepest, .. } => (lying.depth.0 / deepest.0).clamp(0.0, 1.0),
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

    pub fn safe(&self, at: Pos<Meters>) -> bool {
        self.safe.iter().any(|ground| ground.holds(at))
    }

    /// The share of the downpour that falls at `at`, 0 none to 1 all of it.
    pub fn rain_share(&self, at: Pos<Meters>) -> f32 {
        self.rain.share_at(at, rain::RAIN_CELL) as f32
    }

    /// How warm the air lies over the ground at `at`, read at the coarsest levels whose samples lie
    /// no farther apart than `spacing`: none in a climate that tells no air.
    pub fn warmth_at(&self, at: Pos<Meters>, spacing: Meters) -> Option<Celsius> {
        let air = self.climate.air?;
        Some(air.warmth(
            self.warmth.warmth_at(at, spacing),
            self.heights.height_at_spacing(at, spacing),
        ))
    }

    /// The weather region `at` of the area's climate, and the climate its course runs in: the
    /// air's warmth over its ground and its share of the downpour, as its middle has them over a
    /// stretch as wide as a few of the region's own.
    pub fn weather_region(&self, at: WeatherRegion) -> ClimateRegion {
        let bounds = self.size.bounds();
        let middle = self.climate.region_middle(at, bounds);
        let wide = self
            .climate
            .regions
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
            AreaModule::Prop(prop) => Some(prop),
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
                matches!(self.prop_sources[*source as usize], AreaModule::Strewn(_))
            })
            .map(|(source, placed)| (self.prop_brought_by[source as usize], placed))
            .collect()
    }

    /// The props the area's strewn patches strew within `rect`, in the order of the patches.
    pub fn strewn_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], AreaModule::Strewn(_))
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
        let models = content.built::<GltfInfos>();
        let StoreyPos { pos: at, storey } = at;
        self.footprints_within(Rect::new(at, Size::zero()))
            .into_iter()
            .filter(|obstacle| {
                inside_outline(&obstacle.outline, at) && self.storey_of(&obstacle.placed) == storey
            })
            .filter_map(|obstacle| {
                let model = models
                    .0
                    .get(&obstacle.placed.prop.get(content).model.path())?;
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

    /// Takes into memory what `earlier`, this area as `was` loaded it, read and worked out of its
    /// grounds that reads the same in `now`, the content this area loaded from. So an area loaded
    /// again starts with what was worked out of its ground before.
    pub fn take_in(&self, earlier: &Area, (was, now): (&Content, &Content)) {
        let hashes = (&was.built::<FileHashes>().0, &now.built::<FileHashes>().0);
        take_in(&self.heights, &earlier.heights, hashes);
        take_in(&self.paint, &earlier.paint, hashes);
        take_in(&self.liquid, &earlier.liquid, hashes);
        take_in(&self.liquid_map, &earlier.liquid_map, hashes);
        take_in(&self.rain, &earlier.rain, hashes);
        take_in(&self.warmth, &earlier.warmth, hashes);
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
    /// keeps anything so: a spawner, or a population laid as a lair or a counted patch.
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

    /// The blueprint placements anchored in `chunk`, as indices among the area's.
    pub fn placements_in(&self, chunk: Chunk) -> &[u32] {
        self.placements_by_chunk
            .get(&chunk)
            .map_or(&[], Vec::as_slice)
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
        let level = finest.max(1.0).log2().floor() as u8;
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

pub struct Areas(Vec<Option<Arc<Area>>>);

pub fn load(content: &Content, area: AreaId) -> &Area {
    shared(content, area)
}

/// The area at `area` when it loaded, to keep beside the content it came from.
pub fn loaded(content: &Content, area: AreaId) -> Option<&Arc<Area>> {
    content
        .built::<Areas>()
        .0
        .get(area.index())
        .and_then(Option::as_ref)
}

/// The area as `load` gives it, to keep beside the content it came from.
pub fn shared(content: &Content, area: AreaId) -> &Arc<Area> {
    loaded(content, area).unwrap_or_else(|| panic!("area {} failed to load", area.path(content)))
}

/// What the editor pictures: an area, a blueprint on its own canvas, a prop standing in the
/// middle of a stage, the bare stage for a rig the editor stands on it, a liquid over each bed it
/// lies on, or a patch of a terrain, dry or under a metre of a liquid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pictured {
    Area(AreaId),
    Blueprint(blueprint::BlueprintId),
    Prop(prop::PropId),
    Stage,
    Liquid(LiquidId),
    Terrain(TerrainId, Option<LiquidId>),
}

/// How wide the dry shore of a pictured liquid is, how far out from it the liquid's bed runs, and
/// how wide the band of each bed it is pictured over is.
pub const PICTURED_SHORE: Meters = Meters(4.0);
pub const PICTURED_REACH: Meters = Meters(28.0);
pub const PICTURED_BED: Meters = Meters(4.0);
/// How deep a terrain pictured under a liquid lies.
pub const PICTURED_UNDER: Meters = Meters(1.0);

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

/// The areas that lay `liquid`.
pub fn laying(content: &Content, liquid: LiquidId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.liquids.contains(&liquid))
    })
}

/// The beds `liquid` is pictured over: every terrain of the areas that lay it, the home terrain
/// when none does.
pub fn pictured_beds(content: &Content, liquid: LiquidId) -> Vec<TerrainId> {
    let mut beds = Vec::new();
    for area in laying(content, liquid) {
        let Some(def) = content.table::<AreaDef>().get(area) else {
            continue;
        };
        for terrain in &def.terrains {
            if !beds.contains(terrain) {
                beds.push(*terrain);
            }
        }
    }
    if beds.is_empty() {
        beds.extend(home_terrain(content));
    }
    beds.truncate(MAX_TERRAINS);
    beds
}

/// The flat ground a prop or a rig is pictured on, of the game's home terrain.
pub const PROP_STAGE: GroundSize = GroundSize {
    width: 8,
    height: 8,
};

/// What a bundle's scene makes, as the editor shows it.
pub struct Picture {
    /// The area the bundle makes with the nodes kept in it, as the game builds it.
    pub area: Arc<Area>,
    pub placed: Vec<Flattened>,
    pub placements: Vec<PlacedBlueprint>,
}

/// Which module nodes a picture draws, each named by its path as `blueprint::flatten_kept` names
/// it.
#[derive(Clone, Copy)]
pub enum Kept<'a> {
    All,
    Only(&'a dyn Fn(&[&str]) -> bool),
}

/// The picture of `pictured`, drawing the module nodes `kept`. A blueprint is pictured on its own
/// flat canvas with its holes filled by their defaults. An area with every node kept is the one
/// that loaded.
pub fn picture(content: &Content, pictured: Pictured, kept: Kept) -> Option<Picture> {
    if let (Pictured::Area(id), Kept::All) = (pictured, kept)
        && let Some(area) = loaded(content, id)
    {
        return Some(Picture {
            area: area.clone(),
            placed: placed(content, id).to_vec(),
            placements: placements(content, id).to_vec(),
        });
    }
    let mut errors = Vec::new();
    let keep: &dyn Fn(&[&str]) -> bool = match kept {
        Kept::All => &|_| true,
        Kept::Only(keep) => keep,
    };
    let (ground, mut flattening) = match pictured {
        Pictured::Area(id) => {
            let def = content.table::<AreaDef>().get(id)?;
            let flattening = blueprint::flatten_kept(content, &def.scene, keep, &mut errors);
            let ground = def.ground(
                content,
                flattening.modules.iter().map(|placed| &placed.module),
            );
            (ground, flattening)
        }
        Pictured::Blueprint(id) => {
            let def = content.table::<BlueprintDef>().get(id)?;
            let ground = Ground {
                size: def.size,
                max_slope: UPRIGHT,
                terrains: vec![home_terrain(content)?],
                liquids: Vec::new(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::flat(def.size, Relief::default()),
                paint: PaintMap::plain(def.size),
                liquid: LiquidSurface::dry(def.size, Relief::default()),
                liquid_map: LiquidMap::plain(def.size),
                floored: None,
                drawn: None,
                channels: Vec::new(),
                rain: RainMap::everywhere(def.size),
                warmth: WarmthMap::climates(def.size),
                lighting: LightingDef::day(),
                climate: ClimateDef::always(Weather::breezy()),
                skips: Vec::new(),
            };
            (
                ground,
                blueprint::flatten_blueprint(content, id, keep, &mut errors),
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
                lowest: Meters(-pictured_depth(def.look.clarity, PICTURED_REACH).0 - 1.0),
                highest: Meters(8.0),
                detail: 0,
                roughness: 0,
            };
            let clarity = def.look.clarity;
            let band = PICTURED_BED.0 as u32 * SAMPLES_PER_METER;
            let last = beds.len().saturating_sub(1) as u32;
            let ground = Ground {
                size,
                max_slope: UPRIGHT,
                terrains: beds,
                liquids: vec![liquid],
                made_terrains: MadeTerrains::default(),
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
                liquid_map: LiquidMap::plain(size),
                floored: None,
                drawn: None,
                channels: Vec::new(),
                rain: RainMap::everywhere(size),
                warmth: WarmthMap::climates(size),
                lighting: lit_as
                    .map_or_else(LightingDef::day, |area| area.lighting.get(content).clone()),
                climate: lit_as.map_or_else(
                    || ClimateDef::always(Weather::breezy()),
                    |area| area.climate.get(content).clone(),
                ),
                skips: Vec::new(),
            };
            (
                ground,
                blueprint::flatten_kept(content, &[], keep, &mut errors),
            )
        }
        Pictured::Terrain(terrain, under) => {
            let relief = Relief {
                lowest: Meters(-2.0 * PICTURED_UNDER.0),
                highest: Meters(2.0 * PICTURED_UNDER.0),
                detail: 0,
                roughness: 0,
            };
            let bed = Meters(if under.is_some() {
                -PICTURED_UNDER.0
            } else {
                0.0
            });
            let ground = Ground {
                size: PROP_STAGE,
                max_slope: UPRIGHT,
                terrains: vec![terrain],
                liquids: under.into_iter().collect(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::from_fn(PROP_STAGE, relief, |_, _| bed),
                paint: PaintMap::plain(PROP_STAGE),
                liquid: match under {
                    Some(_) => LiquidSurface::from_fn(PROP_STAGE, relief, |_, _| Meters(0.0)),
                    None => LiquidSurface::dry(PROP_STAGE, relief),
                },
                liquid_map: LiquidMap::plain(PROP_STAGE),
                floored: None,
                drawn: None,
                channels: Vec::new(),
                rain: RainMap::everywhere(PROP_STAGE),
                warmth: WarmthMap::climates(PROP_STAGE),
                lighting: LightingDef::day(),
                climate: ClimateDef::always(Weather::breezy()),
                skips: Vec::new(),
            };
            (
                ground,
                blueprint::flatten_kept(content, &[], keep, &mut errors),
            )
        }
        Pictured::Prop(_) | Pictured::Stage => {
            let ground = Ground {
                size: PROP_STAGE,
                max_slope: UPRIGHT,
                terrains: vec![home_terrain(content)?],
                liquids: Vec::new(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::flat(PROP_STAGE, Relief::default()),
                paint: PaintMap::plain(PROP_STAGE),
                liquid: LiquidSurface::dry(PROP_STAGE, Relief::default()),
                liquid_map: LiquidMap::plain(PROP_STAGE),
                floored: None,
                drawn: None,
                channels: Vec::new(),
                rain: RainMap::everywhere(PROP_STAGE),
                warmth: WarmthMap::climates(PROP_STAGE),
                lighting: LightingDef::day(),
                climate: ClimateDef::always(Weather::breezy()),
                skips: Vec::new(),
            };
            let standing: Vec<scene::SceneNode> = match pictured {
                Pictured::Prop(id) => vec![scene::SceneNode::module(scene::ModuleNode::new(
                    AreaModule::Prop(prop::PropPlacement {
                        prop: id,
                        at: PROP_STAGE.bounds().center(),
                        yaw: Degrees(0.0),
                        scale: 1.0,
                        rise: Meters::default(),
                    }),
                ))],
                _ => Vec::new(),
            };
            (
                ground,
                blueprint::flatten_kept(content, &standing, keep, &mut errors),
            )
        }
    };
    flattening.dress(content, ground.lighting.sun.map(|sun| sun.azimuth));
    let (regions, _) = Regions::of(&region_defs(&flattening.modules));
    let area = build_area(
        content,
        &ground,
        Bodies::of(content)?,
        &flattening.modules,
        &flattening.placements,
        Arc::new(regions),
    );
    Some(Picture {
        area: Arc::new(area),
        placed: flattening.modules,
        placements: flattening.placements,
    })
}

/// The terrain the game begins on: what the initial spawn stands on, so a stage or a blueprint's
/// canvas looks like the game's own ground; any terrain when the spawn's area did not load.
pub fn home_terrain(content: &Content) -> Option<TerrainId> {
    let spawn = content.built::<GameSettings>().initial_spawn;
    let home = loaded(content, spawn.area).and_then(|area| {
        area.terrains
            .get(usize::from(area.laid().at(spawn.at)))
            .copied()
    });
    home.or_else(|| content.ids::<TerrainDef>().next())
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
    let mut placed: Vec<Vec<Flattened>> = content.ids::<AreaDef>().map(|_| Vec::new()).collect();
    let mut placements: Vec<Vec<PlacedBlueprint>> =
        content.ids::<AreaDef>().map(|_| Vec::new()).collect();
    let loaded: BTreeSet<blueprint::BlueprintId> = loading
        .rows::<BlueprintDef>(&content)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let mut errors = Vec::new();
        let mut flattening = blueprint::flatten(&content, &def.scene, &mut errors);
        let noon = def.lighting.get(&content).sun.map(|sun| sun.azimuth);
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
            .filter(|&most| most > blueprint::MAX_AREA_PARTS)
        {
            errors.push(FlattenError {
                at: FlattenAt::Area(String::new()),
                problem: ContentProblem::new(
                    "too many parts",
                    format!("{most} modules after flattening on one tile of ground"),
                    format!(
                        "at most {} a {} m tile of ground, and as many bound to no stretch of it",
                        blueprint::MAX_AREA_PARTS,
                        TILE_SIDE.0
                    ),
                ),
            });
        }
        let places_a_failed_blueprint = flattening
            .placements
            .iter()
            .any(|placed| !loaded.contains(&placed.blueprint));
        if !errors.is_empty() || places_a_failed_blueprint {
            loading.fail(id);
        }
        let scene = scene_file(id.path(&content));
        for error in errors {
            match error.at {
                FlattenAt::Area(pointer) => loading.json_error(&scene, &pointer, error.problem),
                FlattenAt::Blueprint(blueprint, part, pointer) => {
                    loading.part_error(blueprint, part, &pointer, error.problem)
                }
            }
        }
        placed[id.index()] = flattening.modules;
        placements[id.index()] = flattening.placements;
    }
    loading.built(PlacedModules(placed));
    loading.built(PlacedBlueprints(placements));
}

fn build_all(loading: &mut Loading) {
    let content = loading.content();
    let earlier = loading.earlier().cloned();
    let mut areas: Vec<Option<Arc<Area>>> = content.ids::<AreaDef>().map(|_| None).collect();
    let mut rechecked: Vec<Rechecked> = areas.iter().map(|_| Rechecked::Whole).collect();
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    let bodies = Bodies::of(&content);
    let mut sky = SkyTable::default();
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let modules = placed(&content, id);
        let climbs: Vec<&Climb> = modules
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Climb(climb) => Some(climb),
                _ => None,
            })
            .collect();
        for module in modules {
            let (file, pointer) = module.site(&content, id);
            let mut check = RowCheck::default();
            module.module.check(&pointer, &mut check);
            match &module.module {
                AreaModule::Building(building) => {
                    building.check_made(&content, &climbs, &pointer, &mut check);
                }
                AreaModule::Floor(floor) => floor.check_made(&content, &pointer, &mut check),
                AreaModule::Strewn(strewn) => strewn.check_count(&pointer, &mut check),
                AreaModule::Spawner(spawner) => spawner.check_waves(&content, &pointer, &mut check),
                AreaModule::Population(lives) => {
                    lives.check_laid(&content, &def.terrains, &pointer, &mut check);
                }
                _ => {}
            }
            for (field, when) in module.module.whens() {
                if let Err(fault) = sky.follow(&content, when) {
                    check.error(
                        format!("{pointer}{field}"),
                        fault.rule,
                        format!("{when:?}"),
                        fault.expected,
                    );
                }
            }
            for error in check.into_errors() {
                if reported.insert((file.clone(), error.pointer.clone())) {
                    loading.json_error(&file, &error.pointer, error.problem);
                }
            }
        }
        let defs = region_defs(modules);
        let regions = match regions_passed_earlier(loading, &content, id, &defs) {
            Some(regions) => regions,
            None => {
                let (regions, faults) = Regions::of(&defs);
                report_region_faults(&content, id, modules, faults, loading);
                Arc::new(regions)
            }
        };
        let Some(bodies) = bodies else {
            continue;
        };
        let ground = def.ground(&content, modules.iter().map(|placed| &placed.module));
        let mut check = RowCheck::default();
        check_bounds(&content, ground.size, modules, &mut check);
        let mut area = build_area(
            &content,
            &ground,
            bodies,
            modules,
            placements(&content, id),
            regions,
        );
        let before = earlier.as_ref().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(id.path(&content))?;
            Some(AreaBefore {
                content: earlier,
                modules: placed(earlier, was),
                area: loaded(earlier, was)?,
            })
        });
        if let Some(before) = &before {
            area.take_in(before.area, (before.content, &content));
        }
        if let Some(scripts) = content.try_built::<Scripts>() {
            area.doorways = warp::doorways(scripts, id, modules);
        }
        check_placed(&content, id, modules, &mut check);
        check_laid(&ground, &area, modules, &mut check);
        let again = Rechecked::of(loading, &content, id, def, modules);
        if !matches!(again, Rechecked::Nothing) {
            let earlier = (&again, before.as_ref());
            let counted = check_budgets(&content, (id, &area), modules, earlier, &mut check);
            counted.keep(&content, id);
            area.counted = Some(Arc::new(counted));
        }
        if again.anything() {
            check_terrains(&content, id, def, &again, loading);
            check_liquids(&content, id, def, &again, loading);
            check_footing(&content, id, &area, modules, &again, &mut check);
            check_laid_liquid(&ground, modules, &mut check);
            check_lived(&content, &area, modules, &again, &mut check);
            check_used(&content, &area, modules, &again, &mut check);
        }
        rechecked[id.index()] = again;
        let scene = scene_file(id.path(&content));
        for error in check.into_errors() {
            loading.json_error(&scene, &error.pointer, error.problem);
        }
        areas[id.index()] = Some(Arc::new(area));
    }
    for (id, prop) in loading.rows::<PropDef>(&content) {
        let mut check = RowCheck::default();
        let effects = prop
            .effects
            .iter()
            .enumerate()
            .filter_map(|(index, effect)| {
                Some((format!("/effects/{index}/when"), effect.when.as_ref()?))
            });
        let door = prop.opening.iter().filter_map(|opening| {
            Some(("/opening/passes/when".to_owned(), opening.passes.when()?))
        });
        let light = (prop.light.iter())
            .filter_map(|light| Some(("/light/when".to_owned(), light.when.as_ref()?)));
        let sound = (prop.sound.iter())
            .filter_map(|sound| Some(("/sound/when".to_owned(), sound.when.as_ref()?)));
        for (pointer, when) in effects.chain(door).chain(light).chain(sound) {
            if let Err(fault) = sky.follow(&content, when) {
                check.error(pointer, fault.rule, format!("{when:?}"), fault.expected);
            }
        }
        loading.row_errors(id, check);
    }
    for (id, soundscape) in loading.rows::<SoundscapeDef>(&content) {
        let mut check = RowCheck::default();
        for (pointer, when) in soundscape.whens() {
            if let Err(fault) = sky.follow(&content, when) {
                check.error(pointer, fault.rule, format!("{when:?}"), fault.expected);
            }
        }
        loading.row_errors(id, check);
    }
    for (id, population) in loading.rows::<PopulationDef>(&content) {
        let mut check = RowCheck::default();
        for (pointer, when) in population.whens() {
            if let Err(fault) = sky.follow(&content, when) {
                check.error(pointer, fault.rule, format!("{when:?}"), fault.expected);
            }
        }
        loading.row_errors(id, check);
    }
    loading.built(Areas(areas));
    loading.built(AreasRechecked(rechecked));
    loading.built(sky);
}

/// Every terrain the paint names must be listed: a check over every tile of the paint held to
/// the rules `again`.
fn check_terrains(
    content: &Content,
    id: AreaId,
    def: &AreaDef,
    again: &Rechecked,
    loading: &mut Loading,
) {
    let under = |key: TileKey| again.reaches(key.rect(def.size), Meters(0.0));
    let highest = usize::from(def.paint.highest(under));
    if highest >= def.terrains.len() {
        loading.json_error(
            fields_file(id.path(content)),
            "/terrains",
            ContentProblem::new(
                "paint names a missing terrain",
                format!("the paint names terrain {highest}"),
                format!("terrains 0 to {} listed", def.terrains.len() - 1),
            ),
        );
    }
}

/// Every liquid the liquid map names must be listed, in an area that keeps any liquid: a check over
/// every tile of the map held to the rules `again`. An area without liquid names none, and its
/// map says nothing.
fn check_liquids(
    content: &Content,
    id: AreaId,
    def: &AreaDef,
    again: &Rechecked,
    loading: &mut Loading,
) {
    let under = |key: TileKey| again.reaches(key.rect(def.size), Meters(0.0));
    let highest = usize::from(def.liquid_map.highest(under));
    let wet = !def.liquid.is_dry();
    if (wet || highest > 0) && highest >= def.liquids.len() {
        loading.json_error(
            fields_file(id.path(content)),
            "/liquids",
            ContentProblem::new(
                "the liquid map names a missing liquid",
                format!("the liquid map names liquid {highest}"),
                match def.liquids.len() {
                    0 => "a liquid listed for the area's liquid to be".to_string(),
                    listed => format!("liquids 0 to {} listed", listed - 1),
                },
            ),
        );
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
    /// This ground, each of its grids that says just what `before`'s does being `before`'s,
    /// with all that one has worked out and read already.
    pub fn keeping(self, before: &PlayedGround) -> PlayedGround {
        PlayedGround {
            terrains: self.terrains,
            heights: kept(self.heights, &before.heights),
            paint: kept(self.paint, &before.paint),
            liquid: kept(self.liquid, &before.liquid),
            liquid_map: kept(self.liquid_map, &before.liquid_map),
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

/// `now`, or `before` where it says just what `now` does.
fn kept<T: GroundValue>(now: GroundGrid<T>, before: &GroundGrid<T>) -> GroundGrid<T> {
    if now.says_as(before) {
        before.clone()
    } else {
        now
    }
}

/// Where each prop `stands` grow on `ground` stands that a skip of the ground's leaves out: the
/// one nearest it, among those `clearing` lets grow.
fn grown_left_out(ground: &Ground, stands: &Stands, clearing: &StrewClearing) -> Vec<Pos<Meters>> {
    let skips: Vec<Skip> = (ground.skips.iter())
        .filter(|skip| skip.piece == AutomaticPiece::Stand)
        .copied()
        .collect();
    if skips.is_empty() || stands.is_empty() {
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
    let chunks: HashSet<scenery::expand::SceneryChunk> = skips
        .iter()
        .flat_map(|skip| {
            let around = Rect::new(skip.at, Size::zero()).inflate(reach, reach);
            scenery::expand::SceneryChunk::within(bounds, around).iter()
        })
        .collect();
    let grown: Vec<Pos<Meters>> = chunks
        .into_iter()
        .flat_map(|chunk| stands.props_in(laid, clearing, bounds, chunk))
        .map(|placed| placed.at)
        .collect();
    automatic::hidden(&skips, AutomaticPiece::Stand, grown.iter().copied())
        .into_iter()
        .map(|index| grown[index])
        .collect()
}

/// The ground an area is built on: what its config and parts say before any module stands on it.
pub(super) struct Ground {
    size: GroundSize,
    max_slope: Degrees,
    terrains: Vec<TerrainId>,
    liquids: Vec<LiquidId>,
    made_terrains: MadeTerrains,
    /// The heights as the files hold them with the floors laid on the ground worked in, which a
    /// building stands on, where anything laid on the ground shapes it: `heights` are those
    /// without.
    floored: Option<Heightfield>,
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
    /// What the scene drew of the liquid, where it drew any.
    drawn: Option<Arc<DrawnLiquids>>,
    /// The bed cut for each liquid the scene lays, by its place among them: none for what is
    /// no path.
    channels: Vec<Option<Arc<Channel>>>,
    rain: RainMap,
    warmth: WarmthMap,
    lighting: LightingDef,
    climate: ClimateDef,
    /// The places it leaves out a prop it grows.
    skips: Vec<Skip>,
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
            AreaModule::Region(region) => Some(region),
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
        .filter(|placed| matches!(placed.module, AreaModule::Region(_)))
        .collect();
    for fault in faults {
        let (file, pointer) = sites[fault.region].site(content, id);
        loading.json_error(&file, &format!("{pointer}{}", fault.field), fault.problem);
    }
}

/// A made terrain that bounds a warmth needs the area's climate to tell its air.
fn check_made_warmth(loading: &mut Loading) {
    let content = loading.content();
    for (id, area) in loading.rows::<AreaDef>(&content) {
        if area.climate.get(&content).air.is_some() {
            continue;
        }
        let mut check = RowCheck::default();
        for (index, rule) in area.made_terrains.iter().enumerate() {
            if rule.warmth.is_some() {
                check.error(
                    format!("/made_terrains/{index}/warmth"),
                    "bounds a warmth the area can't tell",
                    "a climate with no air",
                    "an air in the area's climate",
                );
            }
        }
        loading.row_errors(id, check);
    }
}

fn check_parents(loading: &mut Loading) {
    let content = loading.content();
    for (area, problem) in region::check_parents(&content) {
        loading.json_error(fields_file(area.path(&content)), "/parent", problem);
    }
}

/// The area a ground and its flattened modules make: where it walks, flies, is safe and sounds,
/// what stands and shines on it. With it, the problems of too much standing or shining there.
fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    modules: &[Flattened],
    placements: &[PlacedBlueprint],
    regions: Arc<Regions>,
) -> Area {
    let mut modules_by_chunk: HashMap<Chunk, Vec<u32>> = HashMap::new();
    let mut spawners: Vec<(u32, Stocked)> = Vec::new();
    let mut populations: Vec<ThickPopulation> = Vec::new();
    for (index, placed) in modules.iter().enumerate() {
        let anchor = match &placed.module {
            AreaModule::Object(object) => object.shape.center(),
            AreaModule::Resident(resident) => resident.at,
            AreaModule::Spawner(_) | AreaModule::Population(_) => {
                match (
                    Stocked::of(&placed.module, ground.size.bounds()),
                    &placed.module,
                ) {
                    (Some(stocked), _) => spawners.push((index as u32, stocked)),
                    (None, AreaModule::Population(lives)) => populations.push(ThickPopulation {
                        module: index as u32,
                        population: lives.population(),
                        ground: lives.ground(ground.size.bounds()),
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
    let mut placements_by_chunk: HashMap<Chunk, Vec<u32>> = HashMap::new();
    for (index, placement) in placements.iter().enumerate() {
        placements_by_chunk
            .entry(Chunk::at(placement.at))
            .or_default()
            .push(index as u32);
    }
    let safe: Vec<SafeGround> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Region(region) if region.safe => Some(SafeGround {
                bounds: Rect::from_points(region.border.iter().copied()),
                outline: region.border.clone(),
            }),
            _ => None,
        })
        .collect();
    let fogs: Vec<LaidFog> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Fog(bank) => Some(bank.clone().laid()),
            _ => None,
        })
        .collect();
    let stood: Vec<PropPlacement> = objects(modules)
        .filter_map(|(_, object)| object.standing())
        .collect();
    let stands = Stands::of(content, &ground.terrains);
    let walked = WalkedLiquids::of(
        &ground.liquid_map,
        ground
            .liquids
            .iter()
            .map(|liquid| liquid.get(content).footing == Footing::Solid)
            .collect(),
    );
    // What is said under the modules laid is worked out side by side before they read it.
    let lies = laid::places(modules.iter().map(|placed| &placed.module));
    read_side_by_side(&[
        &|| ground.heights.read_said_at(lies.iter().copied()),
        &|| ground.liquid.read_said_at(lies.iter().copied()),
        &|| ground.liquid_map.read_said_at(lies.iter().copied()),
    ]);
    let mut decks = laid::LaidDecks::of(content, ground, modules, walked);
    let on = LaidOn {
        content,
        heights: &ground.heights,
        liquid: &ground.liquid,
        stood: &decks.stood,
        max_slope: ground.max_slope,
    };
    let ways = laid::LaidWays::of(content, modules);
    let walls: Vec<&WallRun> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Wall(run) => Some(run),
            _ => None,
        })
        .collect();
    let cleared: Vec<Vec<Pos<Meters>>> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Floor(floor) => floor.deck(content).map(|(deck, _)| deck.outline),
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
                AreaModule::Prop(prop) => Some(prop),
                _ => None,
            })
            .chain(&stood),
        modules
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Strewn(strewn) => Some(strewn.mix.props.iter().copied()),
                _ => None,
            })
            .flatten()
            .chain(stands.kinds()),
        (&ground.heights, &ground.liquid),
        cleared,
    );
    strew_clearing.leave_out(grown_left_out(ground, &stands, &strew_clearing));
    let mut prop_sources: Vec<AreaModule> = Vec::new();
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
            *ways += usize::from(matches!(placed.module, AreaModule::Way(_)));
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
                (&ways, &decks, nth_ways[index], &walls),
            )
        })
        .collect();
    for ((index, placed), work) in modules.iter().enumerate().zip(works) {
        if let Some(mut work) = work {
            let (worked_out, mut props): (Vec<LaidProp>, Vec<LaidProp>) =
                work.props.into_iter().partition(|laid| laid.worked_out);
            let worked_out = automatic::left_out(
                placed.module.skips(),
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
                prop_sources.push(AreaModule::Prop(laid.placed));
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
            over_ground.covers.extend(work.covers);
            match &placed.module {
                AreaModule::Floor(floor) if !floor.storey.is_ground() => over_ground
                    .blocks
                    .extend(work.blocks.into_iter().map(|block| (floor.storey, block))),
                _ => laid_blocks.extend(work.blocks),
            }
            laid_faults.extend(work.faults.into_iter().map(|fault| (index, fault)));
            if let AreaModule::Wall(run) = &placed.module {
                over_ground
                    .walls
                    .extend(storey::sight_walls(&on, run, &ways.gaps_in(&run.points)));
            }
        }
        match &placed.module {
            AreaModule::Prop(_) | AreaModule::Strewn(_) => {
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
            AreaModule::Building(building) => {
                let source = prop_sources.len() as u32;
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
                let foot = building.foot(ground.floored.as_ref().unwrap_or(&ground.heights));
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
                    if opening.passes.bodies() || opening.passes.when().is_some() {
                        door_leaves.insert(
                            prop_sources.len() as u32,
                            DoorLeaf {
                                storey: Storey(opening.housed.storey()),
                                when: opening.passes.when().cloned(),
                            },
                        );
                    }
                    set_in_walls.insert(prop_sources.len(), opening.housed);
                    prop_sources.push(AreaModule::Prop(opening.placed));
                    prop_origins.push(placed.origin.clone());
                    brought_by.push(index as u32);
                }
            }
            AreaModule::Light(light) => {
                lights.push(light.clone());
                lit_by.push(index as u32);
            }
            _ => {}
        }
    }
    let mut sounding: Vec<PropPlacement> = Vec::new();
    for (module, &brought_by) in prop_sources.iter().zip(&brought_by) {
        let AreaModule::Prop(placed) = module else {
            continue;
        };
        let kind = placed.prop.get(content);
        if let Some(light) = &kind.light {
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
            lit_by.push(brought_by);
        }
        if kind.sound.is_some() {
            sounding.push(placed.clone());
        }
    }
    let sourced_props: Vec<(u32, &PropPlacement)> = prop_sources
        .iter()
        .enumerate()
        .filter_map(|(source, module)| match module {
            AreaModule::Prop(prop) => Some((source as u32, prop)),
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
                (None, AreaModule::Prop(placed)) => {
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
    let acting: Vec<PropPlacement> = prop_sources
        .iter()
        .flat_map(|module| -> Vec<PropPlacement> {
            match module {
                AreaModule::Prop(prop) if acts(prop.prop) => vec![prop.clone()],
                AreaModule::Strewn(strewn) if strewn.mix.props.iter().any(|&prop| acts(prop)) => {
                    strewn
                        .expand(&strew_clearing)
                        .filter(|placed| acts(placed.prop))
                        .collect()
                }
                _ => Vec::new(),
            }
        })
        .collect();
    let strewn_reach = prop_sources
        .iter()
        .filter_map(|module| match module {
            AreaModule::Strewn(strewn) => Some(&strewn.mix),
            _ => None,
        })
        .flat_map(|mix| {
            mix.props.iter().filter_map(|prop| {
                let reach = prop.get(content).footprint.reach()?;
                Some(reach.0 * f64::from(mix.scale.max))
            })
        })
        .fold(0.0, f64::max);
    let mut prop_kinds: Vec<PropId> = prop_sources
        .iter()
        .flat_map(|module| match module {
            AreaModule::Prop(prop) => vec![prop.prop],
            AreaModule::Strewn(strewn) => strewn.mix.props.clone(),
            _ => Vec::new(),
        })
        .chain(stands.kinds())
        .collect();
    prop_kinds.sort_unstable();
    prop_kinds.dedup();
    let prop_sources: Arc<[AreaModule]> = prop_sources.into();
    let strew_clearing = Arc::new(strew_clearing);
    let sources_by_chunk = Arc::new(scenery::expand::SourcesByChunk::of(
        prop_sources.clone(),
        strew_clearing.clone(),
        ground.size.meters().bounds(),
    ));
    Area {
        doorways: Vec::new(),
        size: ground.size.meters(),
        max_slope: ground.max_slope,
        bodies,
        terrains: ground.terrains.clone(),
        liquids: ground.liquids.clone(),
        heights: ground.heights.clone(),
        paint: ground.paint.clone(),
        made_terrains: ground.made_terrains.clone(),
        liquid: ground.liquid.clone(),
        liquid_map: ground.liquid_map.clone(),
        rain: ground.rain.clone(),
        warmth: ground.warmth.clone(),
        lighting: ground.lighting.clone(),
        climate: ground.climate.clone(),
        safe,
        regions,
        fogs,
        soundscapes: modules
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Region(region) => Some(LaidSoundscape {
                    soundscape: region.soundscape?,
                    border: region.border.as_slice().into(),
                    reach: region.reach,
                }),
                _ => None,
            })
            .collect(),
        underfoot: walk::underfoot(content, &ground.terrains),
        wading: ground
            .liquids
            .iter()
            .map(|liquid| liquid.get(content).surface.get(content).footstep)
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
            storey::Storeys::of(content, &decks.stood, &climbs, over_ground)
        },
        stood_on: decks.stood,
        laid_block_index,
        laid_blocks,
        laid_faults,
        liquids_act: ground.liquids.iter().any(|liquid| {
            let liquid = liquid.get(content);
            !liquid.carries.is_empty() || liquid.flow.is_some_and(|flow| flow.carries > 0.0)
        }),
        carvings: Arc::new(carvings),
        footprints,
        footprint_index,
        strewn_reach: Meters(strewn_reach),
        stood,
        stands,
        grown_lately: quick_cache::sync::Cache::new(GROWN_CHUNKS_KEPT),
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
        automatic: laid_automatic,
        sounding,
        door_leaves: Arc::new(door_leaves),
        acting,
        fields: walk::WalkFields::empty(walk::draughts(content, modules)),
        // A game whose settings didn't load is only told what is wrong with it.
        walk_cap: content
            .try_built::<GameSettings>()
            .map_or(TILE_SIDE, |settings| settings.walk_distance_cap),
        modules_by_chunk,
        spawners,
        spawner_index,
        placements_by_chunk,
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
            AreaModule::Strewn(strewn) if again.reaches(strewn.bounds(), block) => strewn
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
            AreaModule::Prop(prop) => propped.add(prop.at),
            AreaModule::Strewn(_) => strewn.iter().filter_map(|&at| propped.add(at)).last(),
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
    modules: &'a [Flattened],
    area: &'a Area,
}

impl AreaBefore<'_> {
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
                    AreaModule::Prop(prop) => shifts.push((Counted::Prop, prop.at, more)),
                    AreaModule::Strewn(strewn) => shifts.extend(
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
                    let AreaModule::Strewn(strewn) = &placed.module else {
                        return Vec::new();
                    };
                    let mix = &strewn.mix;
                    let reach = mix
                        .props
                        .iter()
                        .filter_map(|&prop| now.strewn_footprint(prop)?.reach())
                        .map(|reach| reach.0 * f64::from(mix.scale.max))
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
            AreaModule::Object(object) => corner_outside(object.shape.bounds()),
            AreaModule::Prop(prop) => outside(prop.at),
            AreaModule::Strewn(strewn) => corner_outside(strewn.bounds()),
            AreaModule::Fog(bank) => corner_outside(bank.rect),
            AreaModule::Light(light) => outside(light.at),
            AreaModule::Resident(resident) => outside(resident.at),
            AreaModule::CharacterPlace(place) => outside(place.at),
            AreaModule::Overlook(overlook) => outside(overlook.target),
            AreaModule::Spawner(Spawner {
                within: Some(within),
                ..
            }) => outside(within.min()),
            AreaModule::Population(lives) => match lives {
                Lives::Lair { at, .. } => outside(*at),
                Lives::Patch { outline, .. } => outline.iter().find_map(|at| outside(*at)),
                Lives::Everywhere { .. } => None,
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
    doorway_objects(content, area)
        .into_iter()
        .map(|(index, object)| (index, object, object.display_name(index)))
        .collect()
}

fn check_placed(content: &Content, id: AreaId, modules: &[Flattened], check: &mut RowCheck) {
    character_select::check_modules(content, id, modules, check);
    let mut names: Vec<(String, String)> = Vec::new();
    let mut seen_residents: Vec<NpcId> = Vec::new();
    for placed in modules {
        let site = |field: &str| module_pointer(placed, field);
        match &placed.module {
            AreaModule::Object(object) => {
                if let Some(name) = &object.name {
                    if let Some((_, first)) =
                        names.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))
                    {
                        check.error(
                            site(""),
                            "duplicate name",
                            format!("{name}, from {} and {}", first, placed.describe(content)),
                            "object names unique in the area ignoring case",
                        );
                    } else {
                        names.push((name.clone(), placed.describe(content)));
                    }
                }
                if object.nameplate && object.title.is_none() {
                    check.error(
                        site("nameplate"),
                        "nameplate without a title",
                        placed.describe(content),
                        "a title for the plate to show",
                    );
                }
            }
            AreaModule::Resident(resident) => {
                if seen_residents.contains(&resident.npc) {
                    check.error(
                        site(""),
                        "resident twice",
                        format!("{} in {}", resident.npc.path(content), id.path(content)),
                        "each npc resident once per area",
                    );
                }
                seen_residents.push(resident.npc);
            }
            _ => {}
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

/// Whether every body of liquid the scene draws lies in a hollow that holds it within the body's
/// reach, every path's bed runs its whole path, and the liquids lying on the area are no more
/// than a map can name.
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
    for (index, fault) in &area.laid_faults {
        check.error(
            module_pointer(&modules[*index], fault.field),
            fault.rule,
            &fault.found,
            fault.expected.clone(),
        );
    }
}

/// Refuses a lair or a patch that holds no ground its population lives on, naming what it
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
        let AreaModule::Population(lives) = &placed.module else {
            continue;
        };
        if matches!(lives, Lives::Everywhere { .. }) {
            continue;
        }
        let ground = lives.ground(area.size.bounds());
        if !again.reaches(ground.bounds, near) {
            continue;
        }
        let population = lives.population().get(content);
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
                module_pointer(placed, ""),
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
    let standing: Vec<&PropPlacement> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::Prop(prop) => Some(prop),
            _ => None,
        })
        .collect();
    let walk = area.walk();
    for placed in modules {
        match &placed.module {
            AreaModule::Floor(floor) if floor.storey.is_ground() => {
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
                        format!("{over:.1} m under {}", liquid.get(content).name),
                        "a floor over the liquid's level, or liquid that lies lower",
                    );
                }
            }
            AreaModule::Way(way) => {
                let bounds = Rect::from_points(way.points.iter().copied());
                if !again.reaches(bounds, near) {
                    continue;
                }
                let half = way.width.unwrap_or(way.way.get(content).width).0 / 2.0;
                let closed = way.points.windows(2).find_map(|ends| {
                    let stretch = ends[0].distance_to(ends[1]);
                    let along = (ends[1] - ends[0]) / stretch.max(f64::EPSILON);
                    let across = Offset::new(-along.y, along.x);
                    let sides = (half / spacing).floor() as i32;
                    (0..(stretch / spacing).ceil() as u32).find_map(|step| {
                        let at = ends[0] + along * (f64::from(step) * spacing);
                        let by = standing.iter().find(|prop| {
                            let footprint = &prop.prop.get(content).footprint;
                            footprint.covers(prop.at, prop.yaw, prop.scale, at)
                        })?;
                        let passed = (-sides..=sides)
                            .any(|side| walk.walkable(at + across * (f64::from(side) * spacing)));
                        (!passed).then_some((at, *by))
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

/// How finely the ground of a lair or a patch is looked at for ground its population lives on.
const LIVED_LOOKS: u32 = 16;

fn check_laid_liquid(ground: &Ground, modules: &[Flattened], check: &mut RowCheck) {
    let laid = modules
        .iter()
        .filter(|placed| matches!(placed.module, AreaModule::Liquid(_)));
    for (placed, channel) in laid.zip(&ground.channels) {
        let ends = channel.as_ref().and_then(|channel| channel.ends_short());
        let (Some(ends), AreaModule::Liquid(LiquidLaid::Path { deepest_cut, .. })) =
            (ends, &placed.module)
        else {
            continue;
        };
        check.error(
            module_pointer(placed, "/deepest_cut"),
            "a path cut too deep",
            format!(
                "past {} its bed would be cut deeper than {} m to keep falling",
                describe_point(ends),
                deepest_cut.0
            ),
            "a path over ground its bed can fall across, or a deeper cut",
        );
    }
    let Some(drawn) = &ground.drawn else {
        return;
    };
    if ground.liquids.len() > MAX_LIQUIDS {
        check.error(
            "",
            "too many liquids",
            format!("{} liquids lie on the area", ground.liquids.len()),
            format!(
                "at most {MAX_LIQUIDS}, those its scene lays and those they freeze into among them"
            ),
        );
    }
    let laid = modules
        .iter()
        .filter(|placed| matches!(placed.module, AreaModule::Liquid(_)));
    for (index, placed) in laid.enumerate() {
        let AreaModule::Liquid(LiquidLaid::Body {
            at, level, within, ..
        }) = &placed.module
        else {
            continue;
        };
        match drawn.held(index) {
            Some(BodyHeld::Nothing) => check.flaw(
                module_pointer(placed, "/level"),
                "a body that holds no liquid",
                format!(
                    "a level of {} m where the ground at {} lies at {} m",
                    level.0,
                    describe_point(*at),
                    ground.heights.height_at(*at).0
                ),
                "a level over the ground at the body's point",
            ),
            Some(BodyHeld::Spills) => check.flaw(
                module_pointer(placed, "/within"),
                "a body that spills",
                format!(
                    "the hollow runs on under {} m past {} m of {}",
                    level.0,
                    within.0,
                    describe_point(*at)
                ),
                "a level the hollow holds within the body's reach, or a wider reach",
            ),
            Some(BodyHeld::Held) | None => {}
        }
    }
}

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
        AreaModule::Object(object) => match object.shape {
            ObjectShape::Point(at) => Some(match beside(object) {
                Some(bounds) => WalkQuestion::Covers {
                    bounds,
                    wild: false,
                },
                None => WalkQuestion::Walkable(at),
            }),
            ObjectShape::Rect(_) => None,
        },
        AreaModule::Resident(resident) => Some(WalkQuestion::Walkable(resident.at)),
        AreaModule::Spawner(_) | AreaModule::Population(_) => {
            let stocked = Stocked::of(&placed.module, area.size.bounds())?;
            let bounds = stocked.spawner.within?;
            Some(if stocked.spawner.afloat(content) {
                WalkQuestion::Wet(bounds)
            } else {
                WalkQuestion::Covers {
                    bounds,
                    wild: stocked.spawner.keeps_wild(content),
                }
            })
        }
        _ => None,
    };
    let ground_of = |object: &ObjectDef| match object.shape {
        ObjectShape::Point(at) => WalkQuestion::Walkable(at),
        ObjectShape::Rect(rect) => WalkQuestion::Covers {
            bounds: rect,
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
            AreaModule::Object(object) => {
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
            AreaModule::Resident(resident) => {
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
                } else if let Some(door) = in_warp(resident.at) {
                    check.error(
                        site("/at"),
                        "in a warp object",
                        format!(
                            "{key} {}, {} inside object {door}",
                            resident.at.x, resident.at.y
                        ),
                        "a spot outside every warp object",
                    );
                }
            }
            AreaModule::Spawner(_) | AreaModule::Population(_) if !stands => {
                let Some(Stocked { spawner, .. }) = Stocked::of(&placed.module, area.size.bounds())
                else {
                    continue;
                };
                let (rule, wanted) = if spawner.afloat(content) {
                    ("no liquid to spawn on", "liquid to spawn on")
                } else if spawner.keeps_wild(content) {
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
        let mut entrances: Vec<(Option<u32>, Rect<Meters>)> = doorway_objects(content, id)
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
                AreaModule::Resident(resident) => (
                    site("/at"),
                    resident.npc.path(content).to_owned(),
                    AskedPlace::At(resident.at),
                    None,
                ),
                AreaModule::Spawner(_) | AreaModule::Population(_) => {
                    let stocked = Stocked::of(&placed.module, area.size.bounds());
                    match stocked.and_then(|stocked| Some((stocked.spawner.within?, stocked))) {
                        Some((within, stocked)) => (
                            site(""),
                            stocked.spawner.named(content),
                            AskedPlace::Within(within),
                            None,
                        ),
                        None => continue,
                    }
                }
                AreaModule::Object(object)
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
                !area.doorways.iter().any(|warp| warp.shape.covers(at))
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
                !area.doorways.iter().any(|warp| warp.shape.covers(at))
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
    for (index, object) in doorway_objects(content, place.area) {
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
