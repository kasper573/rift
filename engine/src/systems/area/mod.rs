pub mod blueprint;
pub mod character_select;
pub mod fog;
pub mod heavens;
pub mod landform;
pub mod lighting;
pub mod made_terrain;
pub mod object;
pub mod prop;
pub mod prop_material;
pub mod query;
pub mod rain;
pub mod render;
pub mod scene;
pub mod scenery;
pub mod script;
pub mod shown_weather;
pub mod sky;
pub mod snap;
pub mod spawnable;
pub mod stages;
pub mod stand;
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

pub use lighting::{Lighting, PointLightDef};
pub use made_terrain::MadeTerrain;
pub use object::{AreaObject, ObjectDef, ObjectShape};
pub use prop::{Footprint, PropDef, PropId, PropPlacement, Scatter, ScatterClearing};
pub use scene::SceneNode;
pub use script::{
    AREA_RUNNER, BLUEPRINT_RUNNER, OBJECT_RUNNER, PLACED_RUNNERS, Place, Started, Warps,
};
pub use snap::SnapSurfaces;
pub use terrain::{SurfaceDef, SurfaceId, TerrainDef, TerrainId, Walk};
pub use walk::{GroundHold, HeldMesh, Survey, SurveyQuestion};
pub use weather::{
    Climate, DayCycle, FallSound, Lightning, MAX_RAIN_SHELLS, NextSpell, Rainfall, Region,
    RegionClimate, Snowfall, Spell, SpellBounds, SpellCourse, SpellLength, TimeOfDay,
    TimeOfDayName, Weather, WeatherRegion, Wind,
};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::sync::Arc;

use rayon::prelude::*;

use bevy_app::App;
use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::world::World;
use bevy_math::{Vec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::playback::SfxId;
use crate::core::audio::soundscape::{
    SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::ErrorPlace;
use crate::core::content::media::GltfInfos;
use crate::core::content::{AssetKind, AudioRef};
use crate::core::content::{
    Bundle, Content, ContentFile, ContentId, ContentProblem, ContentRegistry, FileHash, FileHashes,
    FileShape, FileWriter, LoadStep, Loading, NamedContent, Nearby, PartSpec, Parts, RowCheck,
    fields_file, serial,
};
use crate::core::ground::{
    GroundGrid, GroundSize, GroundValue, Heightfield, KeptGround, LaidGround, MAX_TERRAINS,
    MIN_SIDE, MadeTerrains, PaintMap, RainMap, Relief, SAMPLES_PER_METER, TILE_SIDE, TileAt,
    TileKey, TileVersion, WarmthMap, WaterMap, WaterSurface,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::script::{Expr, ScriptModule, Scripts};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{Celsius, Degrees, GridDims, MeterSize, Meters, Seconds};
use crate::systems::GameSettings;
use crate::systems::actor::Pose;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyTable;
use crate::systems::area::stand::Stands;
use crate::systems::area_instance::AreaInstanceRules;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::habitat::Habitat;
use crate::systems::mount::MountKind;
use crate::systems::movement::{Bodies, NavMesh, SEAM_SNAP, WalkLimits};
use crate::systems::npc::NpcId;
use crate::systems::spawner::{SpawnSurface, Spawner};
use crate::systems::water::{MAX_WATERS, WaterDef, WaterId};
use blueprint::{FlattenAt, FlattenError};
use lighting::MAX_LIGHTS;
use prop::MAX_PROPS;
use scene::{SCENE, scene_file};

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
        .file::<landform::LandDef>()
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
        .hook(LoadStep::Across, lighting::check_area_shaders)
        .hook(LoadStep::Expand, flatten_all)
        .hook(LoadStep::Assemble, build_all)
        .hook(LoadStep::Across, world_map::check_all)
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

/// How many of a region's widths apart the ground is read at for the climate its weather runs in.
const REGION_READS: f64 = 4.0;
/// Ground can lean no further than upright.
const UPRIGHT: Degrees = Degrees(90.0);
/// Metres a pictured water's shore rises for each metre back from the waterline.
const SHORE_RISE: f64 = 0.15;

/// The ground's heights, its paint, the surface of its water and the map of which of its waters
/// lies where, a tile of each level of each to a file named by the tile's level and place.
pub const HEIGHT: PartSpec = PartSpec::Keyed {
    folder: "height",
    exts: AssetKind::Image.extensions(),
};
pub const PAINT: PartSpec = PartSpec::Keyed {
    folder: "paint",
    exts: AssetKind::Image.extensions(),
};
pub const WATER: PartSpec = PartSpec::Keyed {
    folder: "water",
    exts: AssetKind::Image.extensions(),
};
pub const WATER_MAP: PartSpec = PartSpec::Keyed {
    folder: "water_map",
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

/// A place in the world: a stretch of ground painted with terrains, with water lying on it, the
/// light it stands in, its climate and how its rain falls over it, and a scene of modules on it.
/// Its scene, the tiles of its heights, paint and water, and its rain map are parts of its bundle.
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
    /// The waters the water map names by their index here. The editor adds a water as it is
    /// first laid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waters: Vec<WaterId>,
    /// The terrains its made ground takes by its slope and the air over it, finer than any file
    /// of its paint says: the first that holds for a made pixel wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made_terrains: Vec<MadeTerrain>,
    pub lighting: Lighting,
    #[serde(default, skip_serializing_if = "Climate::is_still")]
    pub climate: Climate,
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
    #[serde(skip)]
    pub scene: Arc<Vec<SceneNode>>,
    #[serde(skip)]
    pub heights: Heightfield,
    #[serde(skip)]
    pub paint: PaintMap,
    #[serde(skip)]
    pub water: WaterSurface,
    #[serde(skip)]
    pub water_map: WaterMap,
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
        };
        Ok(AreaDef {
            name: near.name(),
            size,
            relief,
            max_slope: Degrees(38.0),
            terrains: vec![near.file()?],
            waters: Vec::new(),
            made_terrains: Vec::new(),
            lighting: Lighting::day(),
            climate: Climate::always(Weather::breezy()),
            bars_mounts: Vec::new(),
            instance: None,
            map_detail: None,
            scene: Arc::new(vec![SceneNode::Module(scene::ModuleNode::new(
                AreaModule::Fog(FogBank::light_over(size.bounds())),
            ))]),
            heights: Heightfield::flat(size, relief),
            paint: PaintMap::plain(size),
            water: WaterSurface::dry(size, relief),
            water_map: WaterMap::plain(size),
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
        cx.range("/waters", self.waters.len(), 0, MAX_WATERS, "waters");
        made_terrain::check(&self.made_terrains, &self.terrains, self.climate.air, cx);
        self.lighting.check("/lighting", cx);
        self.climate.check("/climate", cx);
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
    const PARTS: &'static [PartSpec] = &[SCENE, HEIGHT, PAINT, WATER, WATER_MAP, RAIN, WARMTH];
    const WRITTEN: &'static [PartSpec] = Self::PARTS;
    const STREAMED: &'static [PartSpec] = &[HEIGHT, PAINT, WATER, WATER_MAP, RAIN, WARMTH];

    fn read_parts(&mut self, parts: &mut Parts) {
        scene::read(Arc::make_mut(&mut self.scene), &BTreeMap::new(), parts);
        self.heights = Heightfield::flat(self.size, self.relief);
        self.paint = PaintMap::plain(self.size);
        self.water = WaterSurface::dry(self.size, self.relief);
        self.water_map = WaterMap::plain(self.size);
        read_ground(parts, HEIGHT, &mut self.heights);
        read_ground(parts, PAINT, &mut self.paint);
        read_ground(parts, WATER, &mut self.water);
        self.rain = RainMap::everywhere(self.size);
        read_ground(parts, WATER_MAP, &mut self.water_map);
        read_ground(parts, RAIN, &mut self.rain);
        self.warmth = WarmthMap::climates(self.size);
        read_ground(parts, WARMTH, &mut self.warmth);
    }

    fn write_parts(&self, bundle: &str, writer: &mut FileWriter) -> io::Result<()> {
        scene::write(&self.scene, bundle, writer)?;
        let part = |spec: PartSpec, key: &str| format!("{bundle}/{}", spec.named(key, "png"));
        for key in self.heights.sources() {
            put(writer, part(HEIGHT, &key.name()), || {
                self.heights.encode_tile(key)
            })?;
        }
        for key in self.paint.sources() {
            put(writer, part(PAINT, &key.name()), || {
                self.paint.encode_tile(key)
            })?;
        }
        for key in self.water.sources() {
            put(writer, part(WATER, &key.name()), || {
                self.water.encode_tile(key)
            })?;
        }
        for key in self.water_map.sources() {
            put(writer, part(WATER_MAP, &key.name()), || {
                self.water_map.encode_tile(key)
            })?;
        }
        for key in self.rain.sources() {
            put(writer, part(RAIN, &key.name()), || {
                self.rain.encode_tile(key)
            })?;
        }
        for key in self.warmth.sources() {
            put(writer, part(WARMTH, &key.name()), || {
                self.warmth.encode_tile(key)
            })?;
        }
        Ok(())
    }
}

impl AreaDef {
    /// The files of the area at `bundle` its ground keeps that differ from `before`'s: each tile
    /// of its heights, paint, water or water map whose values changed.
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
            WATER,
            both(self.water.sources(), before.water.sources()),
            &|key| self.water.changed(&before.water, key),
        );
        changed(
            WATER_MAP,
            both(self.water_map.sources(), before.water_map.sources()),
            &|key| self.water_map.changed(&before.water_map, key),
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

    /// The area over ground of `size`, its heights, paint and water kept from the top-left corner.
    pub fn resized(&self, size: GroundSize) -> AreaDef {
        let mut area = self.clone();
        area.size = size;
        area.heights = self.heights.resized(size);
        area.paint = self.paint.resized(size);
        area.water = self.water.resized(size);
        area.water_map = self.water_map.resized(size);
        area.rain = self.rain.resized(size);
        area.warmth = self.warmth.resized(size);
        area
    }

    pub fn size(&self) -> Size<Meters> {
        self.size.meters()
    }

    fn ground(&self) -> Ground {
        Ground {
            size: self.size,
            max_slope: self.max_slope,
            terrains: self.terrains.clone(),
            waters: self.waters.clone(),
            made_terrains: made_terrain::rules(
                &self.made_terrains,
                &self.terrains,
                self.climate.air,
            ),
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            water: self.water.clone(),
            water_map: self.water_map.clone(),
            rain: self.rain.clone(),
            warmth: self.warmth.clone(),
            lighting: self.lighting.clone(),
            climate: self.climate.clone(),
        }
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
    SafeZone(SafeZone),
    Soundscape(SoundscapeDef),
    Prop(PropPlacement),
    Scatter(Scatter),
    Light(PointLightDef),
    Fog(FogBank),
    Blueprint(Placement),
    Spawner(Spawner),
    Habitat(Habitat),
    Resident(Resident),
    Script(ScriptModule),
    CharacterPlace(CharacterPlace),
    Overlook(Overlook),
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
    SafeZone,
    Soundscape,
    Prop,
    Scatter,
    Light,
    Fog,
    Blueprint,
    Spawner,
    Habitat,
    Resident,
    Script,
    CharacterPlace,
    Overlook,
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
            AreaModule::SafeZone(_) => AreaModuleKind::SafeZone,
            AreaModule::Soundscape(_) => AreaModuleKind::Soundscape,
            AreaModule::Prop(_) => AreaModuleKind::Prop,
            AreaModule::Scatter(_) => AreaModuleKind::Scatter,
            AreaModule::Light(_) => AreaModuleKind::Light,
            AreaModule::Fog(_) => AreaModuleKind::Fog,
            AreaModule::Blueprint(_) => AreaModuleKind::Blueprint,
            AreaModule::Spawner(_) => AreaModuleKind::Spawner,
            AreaModule::Habitat(_) => AreaModuleKind::Habitat,
            AreaModule::Resident(_) => AreaModuleKind::Resident,
            AreaModule::Script(_) => AreaModuleKind::Script,
            AreaModule::CharacterPlace(_) => AreaModuleKind::CharacterPlace,
            AreaModule::Overlook(_) => AreaModuleKind::Overlook,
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
            AreaModule::Soundscape(soundscape) => {
                soundscape.shape = match soundscape.shape {
                    SoundscapeShape::Rect(rect) => SoundscapeShape::Rect(moved_rect(rect)),
                    SoundscapeShape::Ellipse(rect) => SoundscapeShape::Ellipse(moved_rect(rect)),
                };
            }
            AreaModule::SafeZone(zone) => zone.rect = moved_rect(zone.rect),
            AreaModule::Fog(bank) => bank.rect = moved_rect(bank.rect),
            AreaModule::Prop(prop) => prop.at = moved(prop.at),
            AreaModule::Scatter(scatter) => scatter.region = moved_rect(scatter.region),
            AreaModule::Light(light) => light.at = moved(light.at),
            AreaModule::Blueprint(placement) => placement.at = moved(placement.at),
            AreaModule::Resident(resident) => resident.at = moved(resident.at),
            AreaModule::Spawner(spawner) => spawner.within = spawner.within.map(moved_rect),
            AreaModule::Habitat(habitat) => habitat.within = habitat.within.map(moved_rect),
            AreaModule::Script(_) => {}
            AreaModule::CharacterPlace(place) => place.at = moved(place.at),
            AreaModule::Overlook(overlook) => {
                overlook.eye = moved(overlook.eye);
                overlook.target = moved(overlook.target);
            }
        }
    }

    /// Where on the ground the module stands: the middle of what it covers; none for one bound to
    /// no stretch of it.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            AreaModule::Object(object) => Some(object.shape.center()),
            AreaModule::Soundscape(soundscape) => Some(match soundscape.shape {
                SoundscapeShape::Rect(rect) | SoundscapeShape::Ellipse(rect) => rect.center(),
            }),
            AreaModule::SafeZone(zone) => Some(zone.rect.center()),
            AreaModule::Fog(bank) => Some(bank.rect.center()),
            AreaModule::Prop(prop) => Some(prop.at),
            AreaModule::Scatter(scatter) => Some(scatter.region.center()),
            AreaModule::Light(light) => Some(light.at),
            AreaModule::Blueprint(placement) => Some(placement.at),
            AreaModule::Resident(resident) => Some(resident.at),
            AreaModule::Spawner(spawner) => spawner.within.map(|within| within.center()),
            AreaModule::Habitat(habitat) => habitat.within.map(|within| within.center()),
            AreaModule::Script(_) => None,
            AreaModule::CharacterPlace(place) => Some(place.at),
            AreaModule::Overlook(overlook) => Some(overlook.eye),
        }
    }

    /// Every condition of the sky the module follows, with where in the module it is written.
    pub fn whens(&self) -> Vec<(String, &SkyCondition)> {
        match self {
            AreaModule::Soundscape(soundscape) => soundscape
                .channels
                .iter()
                .enumerate()
                .filter_map(|(index, channel)| {
                    Some((format!("/channels/{index}/when"), channel.when.as_ref()?))
                })
                .collect(),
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
            AreaModule::Spawner(spawner) => spawner
                .populations
                .iter()
                .enumerate()
                .flat_map(|(population, held)| {
                    held.spawns
                        .iter()
                        .enumerate()
                        .map(move |(index, share)| (population, index, share))
                })
                .filter_map(|(population, index, share)| {
                    Some((
                        format!("/populations/{population}/spawns/{index}/when"),
                        share.when.as_ref()?,
                    ))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Holds the module, at `pointer` of its scene file, to the rules it keeps alone.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            AreaModule::Spawner(spawner) => spawner.check(pointer, cx),
            AreaModule::Habitat(habitat) => habitat.check(pointer, cx),
            AreaModule::Soundscape(soundscape) => soundscape.check(pointer, cx),
            AreaModule::Prop(prop) => prop.check(pointer, cx),
            AreaModule::Scatter(scatter) => scatter.check(pointer, cx),
            AreaModule::Light(light) => light.check(pointer, cx),
            AreaModule::Fog(bank) => bank.check(pointer, cx),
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

#[derive(JsonSchema, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafeZone {
    #[schemars(with = "serial::RectRow")]
    #[serde(
        serialize_with = "serial::rect",
        deserialize_with = "serial::rect_from"
    )]
    pub rect: Rect<Meters>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundscapeDef {
    pub shape: SoundscapeShape,
    /// How far from its shape it is heard, fading out as it goes.
    pub reach: Meters,
    pub channels: Vec<SoundChannel>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundChannel {
    pub channel: u32,
    pub file: AudioRef,
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub pan: f32,
    #[serde(default, skip_serializing_if = "is_ambience")]
    pub category: AudioCategory,
    /// How much of the sound is there under the sky, taking that share of its channel's power;
    /// all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<SkyCondition>,
}

fn is_ambience(category: &AudioCategory) -> bool {
    *category == AudioCategory::Ambience
}

impl SoundscapeDef {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(format!("{pointer}/reach"), self.reach.0, 0.5, 64.0, "m");
        cx.count(
            format!("{pointer}/channels"),
            self.channels.len(),
            1,
            16,
            "channels",
        );
        for (index, channel) in self.channels.iter().enumerate() {
            let at = format!("{pointer}/channels/{index}");
            cx.range(
                format!("{at}/channel"),
                channel.channel,
                1,
                16,
                "a channel number",
            );
            cx.range(format!("{at}/volume"), channel.volume, 0.0, 4.0, "volume");
            cx.range(format!("{at}/pan"), channel.pan, -1.0, 1.0, "pan");
            if self.channels[..index]
                .iter()
                .any(|other| other.channel == channel.channel && other.file == channel.file)
            {
                cx.error(
                    format!("{at}/file"),
                    "duplicate name",
                    format!(
                        "{} twice on channel {}",
                        channel.file.as_str(),
                        channel.channel
                    ),
                    "each sound once per channel of a soundscape",
                );
            }
        }
    }

    /// The zone it sounds in, each of its sounds as much there as `share` says of its `when`.
    pub fn zone(&self, share: impl Fn(Option<&SkyCondition>) -> f32) -> SoundscapeZone {
        SoundscapeZone {
            shape: self.shape,
            reach: self.reach,
            layers: self
                .channels
                .iter()
                .map(|channel| SoundscapeLayer {
                    channel: SoundscapeChannel(channel.channel),
                    share: share(channel.when.as_ref()),
                    src: channel.file.clone(),
                    volume: channel.volume,
                    pan: channel.pan,
                    category: channel.category,
                })
                .collect(),
        }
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
            AreaModule::Resident(resident) if resident.npc == npc => Some(Place {
                area,
                at: resident.at,
            }),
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

pub fn npcs(modules: &[Flattened]) -> impl Iterator<Item = NpcId> + '_ {
    modules
        .iter()
        .flat_map(|placed| -> Box<dyn Iterator<Item = NpcId> + '_> {
            match &placed.module {
                AreaModule::Resident(resident) => Box::new(std::iter::once(resident.npc)),
                AreaModule::Spawner(spawner) => Box::new(spawner.npcs()),
                AreaModule::Habitat(habitat) => Box::new(habitat.npcs()),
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

/// An area as the game plays it: its ground, where it walks and flies, what stands and shines on
/// it, and what it sounds like.
pub struct Area {
    pub size: Size<Meters>,
    pub max_slope: Degrees,
    /// The bodies its walk meshes keep clear of what blocks.
    pub bodies: Bodies,
    pub terrains: Vec<TerrainId>,
    pub waters: Vec<WaterId>,
    pub heights: Heightfield,
    pub paint: PaintMap,
    /// What its made paint takes by its slope and the air over it.
    pub made_terrains: MadeTerrains,
    pub water: WaterSurface,
    pub water_map: WaterMap,
    /// How deep water carries nobody on foot, in a game whose water stops anyone.
    pub too_deep: Option<Meters>,
    /// The share of the downpour each stretch of the area gets.
    pub rain: RainMap,
    /// How warm the air lies at height zero over each stretch of the area.
    pub warmth: WarmthMap,
    pub lighting: Lighting,
    pub climate: Climate,
    pub safe_zones: Vec<Rect<Meters>>,
    pub fogs: Vec<LaidFog>,
    pub soundscapes: Vec<SoundscapeDef>,
    /// The props the area's objects stand as: each one's look where it stands, keeping the ground
    /// under it as a placed prop does.
    pub stood: Vec<PropPlacement>,
    /// What its terrains grow wherever they paint the ground, a chunk at a time as it is looked at.
    pub stands: Stands,
    /// The ground the area's scatters strew nothing on, which every expansion of them keeps
    /// clear of.
    pub scatter_clearing: Arc<ScatterClearing>,
    /// What its props that snap to the ground rest on.
    pub snap_surfaces: SnapSurfaces,
    /// Every prop the area's placed props, scatters and stands may stand, once each and in order.
    pub prop_kinds: Arc<[PropId]>,
    /// The modules that stand the area's props, placed and scattered, in the order of the scene:
    /// what any chunk's props are worked out from alone.
    pub prop_sources: Arc<[AreaModule]>,
    /// Which of `prop_sources` reach each chunk of the area's ground.
    pub sources_by_chunk: Arc<scenery::expand::SourcesByChunk>,
    /// Where each of `prop_sources` was written: the path of the node in the area's scene that is
    /// the module or brings it.
    pub prop_origins: Vec<String>,
    pub lights: Vec<PointLightDef>,
    /// The props, placed and scattered, that act of their own accord, playing vfx or sending
    /// ripples over the water.
    pub acting: Vec<PropPlacement>,
    underfoot: Vec<walk::Underfoot>,
    /// What a step in each of `waters` sounds like.
    wading: Vec<SfxId>,
    /// The footprints of the props placed one by one and of those its objects stand as.
    footprints: Vec<Obstacle>,
    /// The footprints by the ground they cover, so a tile's mesh takes in only those reaching it.
    footprint_index: SpatialIndex,
    /// The farthest a scattered prop's footprint reaches from where it stands.
    strewn_reach: Meters,
    meshes: Arc<walk::Meshes>,
    modules_by_tile: HashMap<TileAt, Vec<u32>>,
    /// The spawners of its scene that spawn wherever its ground is held, as indices among its
    /// placed modules: what comes to life with the first ground held.
    modules_everywhere: Vec<u32>,
    placements_by_tile: HashMap<TileAt, Vec<u32>>,
    /// The habitats of its scene, as indices among its placed modules.
    habitats: Vec<u32>,
    /// Its doorways, as its scripts say once the game has loaded.
    pub doorways: Vec<warp::WarpObject>,
}

impl Area {
    /// Its paint as it lies on its heights under its air: what reads which terrain lies where.
    pub fn laid(&self) -> LaidGround<'_> {
        self.laid_on(&self.heights, &self.paint)
    }

    /// `paint` as it lies on `heights` under the area's air: the area's ground as a stroke being
    /// laid on it changes it.
    pub fn laid_on<'a>(&'a self, heights: &'a Heightfield, paint: &'a PaintMap) -> LaidGround<'a> {
        LaidGround {
            paint,
            heights,
            warmth: &self.warmth,
            made: &self.made_terrains,
        }
    }

    pub fn safe(&self, at: Pos<Meters>) -> bool {
        self.safe_zones.iter().any(|zone| zone.contains(at))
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
    pub fn weather_region(&self, at: WeatherRegion) -> Region {
        let bounds = self.size.bounds();
        let middle = self.climate.region_middle(at, bounds);
        let wide = self
            .climate
            .regions
            .map_or(bounds.width().max(bounds.height()), |wide| wide.0);
        let spacing = Meters(wide / REGION_READS);
        Region {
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

    /// The ground everyone walks, as far as the tiles held.
    pub fn mesh(&self) -> HeldMesh {
        self.mesh_for(false, false)
    }

    /// The mesh an actor moves on, as far as the tiles held: the ground or, flying, the air, each
    /// cut around the safe zones for the wild; with no safe zone the wild moves on everyone's.
    pub fn mesh_for(&self, wild: bool, flies: bool) -> HeldMesh {
        walk::mesh(self, wild && !self.safe_zones.is_empty(), flies)
    }

    /// The mesh whatever draws `draught` of water floats on, as far as the tiles held: none for
    /// a draught no mount of the game floats at.
    pub fn water_mesh(&self, draught: Meters) -> Option<HeldMesh> {
        walk::water(self, draught)
    }

    /// The mesh of wherever water stands, as far as the tiles held: none in an area that spawns
    /// nothing on water.
    pub fn standing_water(&self) -> Option<HeldMesh> {
        walk::water(self, walk::ANY_WATER)
    }

    /// The ground everyone walks within a tile of `at`, laid for a look at one place of the area
    /// whether or not its ground is held there, and leaving what is held as it is.
    pub fn mesh_near(&self, at: Pos<Meters>) -> NavMesh {
        self.survey().around(at)
    }

    /// Whether everyone walks at `at`, once the ground there is held.
    pub fn walkable_if_held(&self, at: Pos<Meters>) -> Option<bool> {
        walk::holds(self, [self.ground_size().tile_at(at)]).then(|| self.mesh().walkable(at))
    }

    /// The tiles of ground held: those loaded, whose ground the meshes cover.
    pub fn held(&self) -> BTreeSet<TileAt> {
        walk::held(self)
    }

    /// Holds `tiles` for as long as the hold lives: loads their ground and lays the meshes over
    /// them.
    pub fn hold(&self, tiles: impl IntoIterator<Item = TileAt>) -> GroundHold {
        walk::hold(self, None, tiles)
    }

    /// Holds `tiles` in place of what `previous` held, letting go of the ground no hold wants any
    /// longer: what a holder that moves over the area, such as a character or a view, holds by.
    pub fn hold_instead(
        &self,
        previous: Option<GroundHold>,
        tiles: impl IntoIterator<Item = TileAt>,
    ) -> GroundHold {
        walk::hold(self, previous, tiles)
    }

    /// Whether every tile holding ground of `rect` is held, so the meshes cover it.
    pub fn holds(&self, rect: Rect<Meters>) -> bool {
        walk::holds(self, self.ground_size().tiles_within(rect))
    }

    /// The area's ground looked over a tile at a time, for a check of all of it.
    pub fn survey(&self) -> Survey<'_> {
        Survey::of(self)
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

    /// The props the area's scatters strew within `rect`, in the order of the scatters.
    pub fn scattered_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], AreaModule::Scatter(_))
            })
            .map(|(_, placed)| placed)
            .collect()
    }

    /// The footprints of the props, placed and scattered, and of those the area's objects stand
    /// as, that reach into `rect`; some may lie a little outside it.
    pub fn footprints_within(&self, rect: Rect<Meters>) -> Vec<Obstacle> {
        let reach = self.strewn_reach.0;
        let scattered = self
            .scattered_within(rect.inflate(reach, reach))
            .into_iter()
            .flat_map(|placed| {
                self.scatter_clearing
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

    /// How high the tallest prop taking up the ground at `at` stands there, as its model tells
    /// it; none where no footprint covers the point.
    pub fn top_over(&self, content: &Content, at: Pos<Meters>) -> Option<Meters> {
        let models = content.built::<GltfInfos>();
        self.footprints_within(Rect::new(at, Size::zero()))
            .into_iter()
            .filter(|obstacle| prop::inside_polygon(&obstacle.outline, at))
            .filter_map(|obstacle| {
                let model = models
                    .0
                    .get(&obstacle.placed.prop.get(content).model.path())?;
                let stands = self.snap_surfaces.stand(&self.heights, &obstacle.placed);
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
            && self.water.top_read()
            && self.water_map.top_read()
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
            &|| self.water.read_top(),
            &|| self.water_map.read_top(),
            &|| self.rain.read_top(),
            &|| self.warmth.read_top(),
        ];
        let read: Vec<Result<(), ContentProblem>> = reads.par_iter().map(|read| read()).collect();
        for problem in read.into_iter().filter_map(Result::err) {
            bevy::log::warn!("the ground of an area doesn't load: {problem}");
        }
    }

    /// Takes into memory what `earlier`, this area as `was` loaded it, worked out and still holds
    /// alike in `now`, the content this area loaded from: its grounds where they read the same,
    /// what blocks walking on each tile whose ground and walking rules are the same, and what its
    /// surveys found. So an area loaded again starts with what was worked out of it before.
    pub fn take_in(&self, earlier: &Area, (was, now): (&Content, &Content)) {
        let hashes = (&was.built::<FileHashes>().0, &now.built::<FileHashes>().0);
        let heights = take_in(&self.heights, &earlier.heights, hashes);
        let paint = take_in(&self.paint, &earlier.paint, hashes);
        let water = take_in(&self.water, &earlier.water, hashes);
        take_in(&self.water_map, &earlier.water_map, hashes);
        take_in(&self.rain, &earlier.rain, hashes);
        let warmth = take_in(&self.warmth, &earlier.warmth, hashes);
        walk::take_in_findings(&self.meshes, &earlier.meshes);
        let walked_alike = self.size == earlier.size
            && self.max_slope == earlier.max_slope
            && self.made_terrains == earlier.made_terrains
            && self.too_deep == earlier.too_deep
            && self.underfoot.len() == earlier.underfoot.len()
            && self
                .underfoot
                .iter()
                .zip(&earlier.underfoot)
                .all(|(now, was)| now.walkable == was.walkable);
        if let (true, Some(heights), Some(paint), Some(water)) =
            (walked_alike, heights, paint, water)
        {
            let size = self.ground_size();
            let reads_warmth = self.made_terrains.reads_warmth();
            walk::take_in_blocked(&self.meshes, &earlier.meshes, |at| {
                paint.keeps(at.key())
                    && (!reads_warmth
                        || warmth.as_ref().is_some_and(|warmth| warmth.keeps(at.key())))
                    && walk::blocked_reads(size, at)
                        .all(|near| heights.keeps(near.key()) && water.keeps(near.key()))
            });
        }
    }

    /// The tiles holding any ground within `reach` of `at`.
    pub fn tiles_around(&self, at: Pos<Meters>, reach: Meters) -> impl Iterator<Item = TileAt> {
        let around = Rect::new(
            Pos::new(at.x - reach.0, at.y - reach.0),
            Size::new(reach.0 * 2.0, reach.0 * 2.0),
        );
        self.ground_size().tiles_within(around)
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

    /// The modules of the area's scene anchored in the tile at `at`, as indices among its placed
    /// modules: what comes to life when the tile is first reached.
    pub fn modules_in(&self, at: TileAt) -> &[u32] {
        self.modules_by_tile.get(&at).map_or(&[], Vec::as_slice)
    }

    /// The spawners of the area's scene bound to no stretch of it, as indices among its placed
    /// modules: what comes to life with the first ground held, and spawns wherever ground is.
    pub fn modules_everywhere(&self) -> &[u32] {
        &self.modules_everywhere
    }

    /// The habitats of the area's scene, as indices among its placed modules.
    pub fn habitats(&self) -> impl Iterator<Item = u32> + '_ {
        self.habitats.iter().copied()
    }

    /// The blueprint placements anchored in the tile at `at`, as indices among the area's.
    pub fn placements_in(&self, at: TileAt) -> &[u32] {
        self.placements_by_tile.get(&at).map_or(&[], Vec::as_slice)
    }

    /// What a foot put down at `at` sounds like: the water's surface where water stands over
    /// the ground there, and else the terrain painting most of the cell.
    pub fn footstep_at(&self, at: Pos<Meters>) -> Option<&SfxId> {
        let cell = self.size.grid().cell_under(at)?;
        let wading = self
            .wading
            .get(usize::from(self.water_map.at(at)))
            .filter(|_| self.water.depth_at(&self.heights, at).0 > 0.0);
        Some(wading.unwrap_or_else(|| &self.underfoot_of(self.laid().dominant(cell)).footstep))
    }

    /// Where a character lands in the area with nowhere else to go: the walkable ground nearest its
    /// middle, within a tile of it whether or not anyone holds the ground there.
    pub fn fallback_spawn(&self) -> Pos<Meters> {
        let middle = self.center();
        self.mesh_near(middle).nearest(middle).unwrap_or(middle)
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
/// middle of a stage, the bare stage for a rig the editor stands on it, a water over each bed it
/// lies on, or a patch of a terrain, dry or under a metre of a water.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pictured {
    Area(AreaId),
    Blueprint(blueprint::BlueprintId),
    Prop(prop::PropId),
    Stage,
    Water(WaterId),
    Terrain(TerrainId, Option<WaterId>),
}

/// How wide the dry shore of a pictured water is, how far out from it the water's bed runs, and
/// how wide the band of each bed it is pictured over is.
pub const PICTURED_SHORE: Meters = Meters(4.0);
pub const PICTURED_REACH: Meters = Meters(28.0);
pub const PICTURED_BED: Meters = Meters(4.0);
/// How deep a terrain pictured under a water lies.
pub const PICTURED_UNDER: Meters = Meters(1.0);

/// How many times its clarity deep a pictured water stands where its bed ends: deep enough to
/// show the colour of its depths.
pub const PICTURED_CLARITIES: f64 = 2.0;

/// How deep a pictured water of `clarity` stands `out` from its shore: nothing at the shore,
/// deepening faster the farther out, so the shallows, where a water's colour turns, take most of
/// the picture.
fn pictured_depth(clarity: Meters, out: Meters) -> Meters {
    let share = (out.0 / PICTURED_REACH.0).clamp(0.0, 1.0);
    Meters(PICTURED_CLARITIES * clarity.0 * share * share)
}

/// How far out from its shore a pictured water of `clarity` stands `depth` deep.
pub fn pictured_out(clarity: Meters, depth: Meters) -> Meters {
    let share = depth.0 / (PICTURED_CLARITIES * clarity.0);
    Meters(PICTURED_REACH.0 * share.clamp(0.0, 1.0).sqrt())
}

/// The areas that lay `water`.
pub fn laying(content: &Content, water: WaterId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.waters.contains(&water))
    })
}

/// The beds `water` is pictured over: every terrain of the areas that lay it, the home terrain
/// when none does.
pub fn pictured_beds(content: &Content, water: WaterId) -> Vec<TerrainId> {
    let mut beds = Vec::new();
    for area in laying(content, water) {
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
/// that loaded; its meshes cover the tiles held, as any area's do.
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
    let (ground, flattening) = match pictured {
        Pictured::Area(id) => {
            let def = content.table::<AreaDef>().get(id)?;
            let ground = def.ground();
            (
                ground,
                blueprint::flatten_kept(content, &def.scene, keep, &mut errors),
            )
        }
        Pictured::Blueprint(id) => {
            let def = content.table::<BlueprintDef>().get(id)?;
            let ground = Ground {
                size: def.size,
                max_slope: UPRIGHT,
                terrains: vec![home_terrain(content)?],
                waters: Vec::new(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::flat(def.size, Relief::default()),
                paint: PaintMap::plain(def.size),
                water: WaterSurface::dry(def.size, Relief::default()),
                water_map: WaterMap::plain(def.size),
                rain: RainMap::everywhere(def.size),
                warmth: WarmthMap::climates(def.size),
                lighting: Lighting::day(),
                climate: Climate::always(Weather::breezy()),
            };
            (
                ground,
                blueprint::flatten_blueprint(content, id, keep, &mut errors),
            )
        }
        Pictured::Water(water) => {
            let def = content.table::<WaterDef>().get(water)?;
            let beds = pictured_beds(content, water);
            let lit_as =
                laying(content, water).find_map(|area| content.table::<AreaDef>().get(area));
            let size = GroundSize {
                width: (PICTURED_SHORE.0 + PICTURED_REACH.0) as u32,
                height: (beds.len() as u32 * PICTURED_BED.0 as u32).max(MIN_SIDE),
            };
            let relief = Relief {
                lowest: Meters(-pictured_depth(def.clarity, PICTURED_REACH).0 - 1.0),
                highest: Meters(8.0),
                detail: 0,
            };
            let clarity = def.clarity;
            let band = PICTURED_BED.0 as u32 * SAMPLES_PER_METER;
            let last = beds.len().saturating_sub(1) as u32;
            let ground = Ground {
                size,
                max_slope: UPRIGHT,
                terrains: beds,
                waters: vec![water],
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
                water: WaterSurface::from_fn(size, relief, |_, _| Meters(0.0)),
                water_map: WaterMap::plain(size),
                rain: RainMap::everywhere(size),
                warmth: WarmthMap::climates(size),
                lighting: lit_as.map_or_else(Lighting::day, |area| area.lighting.clone()),
                climate: lit_as.map_or_else(
                    || Climate::always(Weather::breezy()),
                    |area| area.climate.clone(),
                ),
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
                waters: under.into_iter().collect(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::from_fn(PROP_STAGE, relief, |_, _| bed),
                paint: PaintMap::plain(PROP_STAGE),
                water: match under {
                    Some(_) => WaterSurface::from_fn(PROP_STAGE, relief, |_, _| Meters(0.0)),
                    None => WaterSurface::dry(PROP_STAGE, relief),
                },
                water_map: WaterMap::plain(PROP_STAGE),
                rain: RainMap::everywhere(PROP_STAGE),
                warmth: WarmthMap::climates(PROP_STAGE),
                lighting: Lighting::day(),
                climate: Climate::always(Weather::breezy()),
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
                waters: Vec::new(),
                made_terrains: MadeTerrains::default(),
                heights: Heightfield::flat(PROP_STAGE, Relief::default()),
                paint: PaintMap::plain(PROP_STAGE),
                water: WaterSurface::dry(PROP_STAGE, Relief::default()),
                water_map: WaterMap::plain(PROP_STAGE),
                rain: RainMap::everywhere(PROP_STAGE),
                warmth: WarmthMap::climates(PROP_STAGE),
                lighting: Lighting::day(),
                climate: Climate::always(Weather::breezy()),
            };
            let standing: Vec<scene::SceneNode> = match pictured {
                Pictured::Prop(id) => vec![scene::SceneNode::Module(scene::ModuleNode::new(
                    AreaModule::Prop(prop::PropPlacement {
                        prop: id,
                        at: PROP_STAGE.bounds().center(),
                        yaw: Degrees(0.0),
                        scale: 1.0,
                        sunk: Meters::default(),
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
    let area = build_area(
        content,
        &ground,
        Bodies::of(content)?,
        &flattening.modules,
        &flattening.placements,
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
        let flattening = blueprint::flatten(&content, &def.scene, &mut errors);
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
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    let bodies = Bodies::of(&content);
    let mut sky = SkyTable::default();
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let modules = placed(&content, id);
        for module in modules {
            let (file, pointer) = module.site(&content, id);
            let mut check = RowCheck::default();
            module.module.check(&pointer, &mut check);
            if let AreaModule::Habitat(habitat) = &module.module {
                habitat.check_terrains(&pointer, &def.terrains, &mut check);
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
        let Some(bodies) = bodies else {
            continue;
        };
        let ground = def.ground();
        let mut check = RowCheck::default();
        check_bounds(&content, ground.size, modules, &mut check);
        let mut area = build_area(&content, &ground, bodies, modules, placements(&content, id));
        if let Some(earlier) = &earlier
            && let Some(was) = earlier
                .by_path::<AreaDef>(id.path(&content))
                .and_then(|was| loaded(earlier, was))
        {
            area.take_in(was, (earlier, &content));
        }
        if let Some(scripts) = content.try_built::<Scripts>() {
            area.doorways = warp::doorways(scripts, id, modules);
        }
        check_placed(&content, id, modules, &mut check);
        if loading.rechecks(AreaDef::TABLE, id.path(&content)) {
            check_budgets(&area, modules, &mut check);
            check_terrains(&content, id, def, loading);
            check_waters(&content, id, def, loading);
            check_footing(&content, id, &area, modules, &mut check);
        }
        let scene = scene_file(id.path(&content));
        for error in check.into_errors() {
            loading.json_error(&scene, &error.pointer, error.problem);
        }
        areas[id.index()] = Some(Arc::new(area));
    }
    for (id, prop) in loading.rows::<PropDef>(&content) {
        let mut check = RowCheck::default();
        for (index, effect) in prop.effects.iter().enumerate() {
            let Some(when) = &effect.when else {
                continue;
            };
            if let Err(fault) = sky.follow(&content, when) {
                check.error(
                    format!("/effects/{index}/when"),
                    fault.rule,
                    format!("{when:?}"),
                    fault.expected,
                );
            }
        }
        loading.row_errors(id, check);
    }
    loading.built(Areas(areas));
    loading.built(sky);
}

/// Every terrain the paint names must be listed: a check over every tile of the paint.
fn check_terrains(content: &Content, id: AreaId, def: &AreaDef, loading: &mut Loading) {
    let highest = usize::from(def.paint.highest());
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

/// Every water the water map names must be listed, in an area that keeps any water: a check over
/// every tile of the map. An area without water names none, and its map says nothing.
fn check_waters(content: &Content, id: AreaId, def: &AreaDef, loading: &mut Loading) {
    let highest = usize::from(def.water_map.highest());
    let wet = !def.water.is_dry();
    if (wet || highest > 0) && highest >= def.waters.len() {
        loading.json_error(
            fields_file(id.path(content)),
            "/waters",
            ContentProblem::new(
                "the water map names a missing water",
                format!("the water map names water {highest}"),
                match def.waters.len() {
                    0 => "a water listed for the area's water to be".to_string(),
                    listed => format!("waters 0 to {} listed", listed - 1),
                },
            ),
        );
    }
}

/// The ground an area is built on: what its config and parts say before any module stands on it.
pub(super) struct Ground {
    size: GroundSize,
    max_slope: Degrees,
    terrains: Vec<TerrainId>,
    waters: Vec<WaterId>,
    made_terrains: MadeTerrains,
    heights: Heightfield,
    paint: PaintMap,
    water: WaterSurface,
    water_map: WaterMap,
    rain: RainMap,
    warmth: WarmthMap,
    lighting: Lighting,
    climate: Climate,
}

/// The area a ground and its flattened modules make: where it walks, flies, is safe and sounds,
/// what stands and shines on it. With it, the problems of too much standing or shining there.
fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    modules: &[Flattened],
    placements: &[PlacedBlueprint],
) -> Area {
    let mut modules_by_tile: HashMap<TileAt, Vec<u32>> = HashMap::new();
    let mut modules_everywhere: Vec<u32> = Vec::new();
    for (index, placed) in modules.iter().enumerate() {
        let anchor = match &placed.module {
            AreaModule::Object(object) => object.shape.center(),
            AreaModule::Resident(resident) => resident.at,
            AreaModule::Spawner(spawner) => match spawner.within {
                Some(within) => within.center(),
                None => {
                    modules_everywhere.push(index as u32);
                    continue;
                }
            },
            _ => continue,
        };
        modules_by_tile
            .entry(ground.size.tile_at(anchor))
            .or_default()
            .push(index as u32);
    }
    let mut placements_by_tile: HashMap<TileAt, Vec<u32>> = HashMap::new();
    for (index, placement) in placements.iter().enumerate() {
        placements_by_tile
            .entry(ground.size.tile_at(placement.at))
            .or_default()
            .push(index as u32);
    }
    let safe_zones: Vec<Rect<Meters>> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            AreaModule::SafeZone(zone) => Some(zone.rect),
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
    let scatter_clearing = ScatterClearing::of(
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
                AreaModule::Scatter(scatter) => Some(scatter.props.iter().copied()),
                _ => None,
            })
            .flatten()
            .chain(stands.kinds()),
        (&ground.heights, &ground.water),
    );
    let mut prop_sources: Vec<AreaModule> = Vec::new();
    let mut prop_origins: Vec<String> = Vec::new();
    let mut lights: Vec<PointLightDef> = Vec::new();
    for placed in modules {
        match &placed.module {
            AreaModule::Prop(_) | AreaModule::Scatter(_) => {
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
            }
            AreaModule::Light(light) => lights.push(light.clone()),
            _ => {}
        }
    }
    let placed_props: Vec<&PropPlacement> = prop_sources
        .iter()
        .filter_map(|module| match module {
            AreaModule::Prop(prop) => Some(prop),
            _ => None,
        })
        .collect();
    let snap_surfaces = SnapSurfaces::of(content, placed_props.iter().copied().chain(&stood));
    let footprints = walk::footprints(content, placed_props.iter().copied().chain(&stood));
    let mut footprint_index = SpatialIndex::new(TILE_SIDE);
    footprint_index.refile(
        footprints
            .iter()
            .map(|obstacle| Rect::from_points(obstacle.outline.iter().copied())),
    );
    let acts = |prop: PropId| {
        let def = prop.get(content);
        !def.effects.is_empty() || def.ripples.is_some()
    };
    let acting: Vec<PropPlacement> = prop_sources
        .iter()
        .flat_map(|module| -> Vec<PropPlacement> {
            match module {
                AreaModule::Prop(prop) if acts(prop.prop) => vec![prop.clone()],
                AreaModule::Scatter(scatter) if scatter.props.iter().any(|&prop| acts(prop)) => {
                    scatter
                        .expand(&scatter_clearing)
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
            AreaModule::Scatter(scatter) => Some(scatter),
            _ => None,
        })
        .flat_map(|scatter| {
            scatter.props.iter().filter_map(|prop| {
                let reach = prop.get(content).footprint.reach()?;
                Some(reach.0 * f64::from(scatter.scale.max))
            })
        })
        .fold(0.0, f64::max);
    let mut prop_kinds: Vec<PropId> = prop_sources
        .iter()
        .flat_map(|module| match module {
            AreaModule::Prop(prop) => vec![prop.prop],
            AreaModule::Scatter(scatter) => scatter.props.clone(),
            _ => Vec::new(),
        })
        .chain(stands.kinds())
        .collect();
    prop_kinds.sort_unstable();
    prop_kinds.dedup();
    let prop_sources: Arc<[AreaModule]> = prop_sources.into();
    let scatter_clearing = Arc::new(scatter_clearing);
    let sources_by_chunk = Arc::new(scenery::expand::SourcesByChunk::of(
        prop_sources.clone(),
        scatter_clearing.clone(),
        ground.size.meters().bounds(),
    ));
    Area {
        doorways: Vec::new(),
        size: ground.size.meters(),
        max_slope: ground.max_slope,
        bodies,
        terrains: ground.terrains.clone(),
        waters: ground.waters.clone(),
        heights: ground.heights.clone(),
        paint: ground.paint.clone(),
        made_terrains: ground.made_terrains.clone(),
        water: ground.water.clone(),
        water_map: ground.water_map.clone(),
        too_deep: content
            .try_built::<GameSettings>()
            .and_then(|settings| settings.wading)
            .map(|wading| wading.too_deep),
        rain: ground.rain.clone(),
        warmth: ground.warmth.clone(),
        lighting: ground.lighting.clone(),
        climate: ground.climate.clone(),
        safe_zones,
        fogs,
        soundscapes: modules
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Soundscape(soundscape) => Some(soundscape.clone()),
                _ => None,
            })
            .collect(),
        underfoot: walk::underfoot(content, &ground.terrains),
        wading: ground
            .waters
            .iter()
            .map(|water| water.get(content).surface.get(content).footstep)
            .collect(),
        footprints,
        footprint_index,
        strewn_reach: Meters(strewn_reach),
        stood,
        stands,
        scatter_clearing,
        snap_surfaces,
        prop_kinds: prop_kinds.into(),
        prop_sources,
        sources_by_chunk,
        prop_origins,
        lights,
        acting,
        meshes: walk::Meshes::empty(ground.size.bounds(), walk::draughts(content, modules)),
        modules_by_tile,
        modules_everywhere,
        placements_by_tile,
        habitats: modules
            .iter()
            .enumerate()
            .filter(|(_, placed)| matches!(placed.module, AreaModule::Habitat(_)))
            .map(|(index, _)| index as u32)
            .collect(),
    }
}

/// Whether the props and lights `modules` stand in `area` keep within their budgets, every block
/// of its ground held to its share: each scatter is strewn over all of its ground for it.
fn check_budgets(area: &Area, modules: &[Flattened], check: &mut RowCheck) {
    let size = area.ground_size();
    let mut lit = BlockBudget::new(size, MAX_LIGHTS);
    let mut propped = BlockBudget::new(size, MAX_PROPS);
    let strewn: Vec<Vec<Pos<Meters>>> = modules
        .par_iter()
        .map(|placed| match &placed.module {
            AreaModule::Scatter(scatter) => scatter
                .expand(&area.scatter_clearing)
                .map(|strewn| strewn.at)
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    for (placed, strewn) in modules.iter().zip(&strewn) {
        let (over, rule, what, per_tile) = match &placed.module {
            AreaModule::Prop(prop) => (propped.add(prop.at), "too many props", "props", MAX_PROPS),
            AreaModule::Scatter(_) => {
                let over = strewn.iter().filter_map(|&at| propped.add(at)).last();
                (over, "too many props", "props", MAX_PROPS)
            }
            AreaModule::Light(light) => {
                (lit.add(light.at), "too many lights", "lights", MAX_LIGHTS)
            }
            _ => continue,
        };
        if let Some(over) = over {
            let side = TILE_SIDE.0 * f64::from(BUDGET_BLOCK);
            check.error(
                module_pointer(placed, ""),
                rule,
                format!("{over} {what} on a {side} m square of ground"),
                format!(
                    "at most {per_tile} {what} a {} m tile of ground on average over each {side} \
                     m square, {} in all",
                    TILE_SIDE.0,
                    BlockBudget::most(per_tile),
                ),
            );
        }
    }
}

/// How many tiles a side the blocks of an area's ground are that its budgets of props and lights
/// hold over on average: as much ground as a view takes in at once, so a dense thicket or a lit
/// square stands beside a bare field.
pub const BUDGET_BLOCK: u32 = 8;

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
        let tile = self.size.tile_at(at);
        let count = self
            .counts
            .entry((tile.column / BUDGET_BLOCK, tile.row / BUDGET_BLOCK))
            .or_insert(0);
        *count += 1;
        (*count == BlockBudget::most(self.per_tile) + 1).then_some(*count)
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
            AreaModule::Scatter(scatter) => corner_outside(scatter.region),
            AreaModule::Fog(bank) => corner_outside(bank.rect),
            AreaModule::Light(light) => outside(light.at),
            AreaModule::Resident(resident) => outside(resident.at),
            AreaModule::CharacterPlace(place) => outside(place.at),
            AreaModule::Overlook(overlook) => outside(overlook.target),
            AreaModule::Spawner(Spawner {
                within: Some(within),
                ..
            })
            | AreaModule::Habitat(Habitat {
                within: Some(within),
                ..
            }) => outside(within.min()),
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

/// Whether everything placed in the area that stands on its ground has ground to stand on.
fn check_footing(
    content: &Content,
    id: AreaId,
    area: &Area,
    modules: &[Flattened],
    check: &mut RowCheck,
) {
    let warps = named_warps(content, id);
    let in_warp = |at: Pos<Meters>| {
        warps
            .iter()
            .find(|(_, object, _)| object.shape.covers(at))
            .map(|(_, _, name)| name.clone())
    };
    let survey = area.survey();
    let nearest_ground = |at: Pos<Meters>| survey.nearest(at).map(describe_point);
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
                Some(bounds) => SurveyQuestion::Covers {
                    bounds,
                    wild: false,
                },
                None => SurveyQuestion::Walkable(at),
            }),
            ObjectShape::Rect(_) => None,
        },
        AreaModule::Resident(resident) => Some(SurveyQuestion::Walkable(resident.at)),
        AreaModule::Spawner(spawner) => {
            let bounds = spawner.within?;
            Some(match spawner.on {
                SpawnSurface::Ground => SurveyQuestion::Covers {
                    bounds,
                    wild: spawner.keeps_wild(),
                },
                SpawnSurface::Water => SurveyQuestion::Wet(bounds),
            })
        }
        _ => None,
    };
    let ground_of = |object: &ObjectDef| match object.shape {
        ObjectShape::Point(at) => SurveyQuestion::Walkable(at),
        ObjectShape::Rect(rect) => SurveyQuestion::Covers {
            bounds: rect,
            wild: false,
        },
    };
    let questions: Vec<SurveyQuestion> = modules
        .iter()
        .filter_map(footing)
        .chain(warps.iter().map(|(_, object, _)| ground_of(object)))
        .collect();
    let answers = survey.answer(&questions);
    let mut answered = answers.into_iter();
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
                        .near(nearest_ground(at)),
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
                        .near(nearest_ground(resident.at)),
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
            AreaModule::Spawner(spawner) if !stands => {
                let (rule, wanted) = match spawner.on {
                    SpawnSurface::Water => ("no water to spawn on", "water to spawn on"),
                    SpawnSurface::Ground if spawner.keeps_wild() => (
                        "no ground to spawn on",
                        "walkable ground outside every safe zone to spawn on",
                    ),
                    SpawnSurface::Ground => {
                        ("no ground to spawn on", "walkable ground to spawn on")
                    }
                };
                check.error(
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
            check.error(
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
pub fn check_islands(
    content: &Content,
    spawn: Place,
    rechecks: impl Fn(AreaId) -> bool,
) -> Vec<(IslandSite, ContentProblem)> {
    let reach = WalkLimits::of(content).distance_cap.0.max(TILE_SIDE.0);
    let mut problems = Vec::new();
    for id in content.ids::<AreaDef>().filter(|id| rechecks(*id)) {
        let Some(area) = loaded(content, id) else {
            continue;
        };
        let survey = area.survey();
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
        let radius = area.bodies.radius.0;
        let ground = area.size.bounds().inflate(-radius, -radius);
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
                AreaModule::Spawner(spawner) => match spawner.within {
                    Some(within) => (
                        site(""),
                        spawner.named(content),
                        AskedPlace::Within(within),
                        None,
                    ),
                    None => continue,
                },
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
        let window = |at: Pos<Meters>| Rect::new(at, Size::zero()).inflate(reach, reach);
        let reaching = |place: &AskedPlace| match *place {
            AskedPlace::At(at) => window(at),
            AskedPlace::Within(within) => within.inflate(reach, reach),
        };
        let walked = ground.inflate(-SEAM_SNAP, -SEAM_SNAP);
        let size = area.ground_size();
        for (tiles, members) in clusters(size, asked.iter().map(|asked| reaching(&asked.place))) {
            let mut points: Vec<Pos<Meters>> = Vec::new();
            let mut ranges: Vec<Rect<Meters>> = Vec::new();
            for (_, bounds) in &entrances {
                points.push(bounds.center());
                ranges.push(*bounds);
            }
            let asking: Vec<usize> = members
                .iter()
                .map(|&member| match asked[member].place {
                    AskedPlace::At(at) => {
                        points.push(at);
                        points.len() - 1
                    }
                    AskedPlace::Within(within) => {
                        ranges.push(within);
                        ranges.len() - 1
                    }
                })
                .collect();
            let islands = survey.islands(tiles, walked, &points, &ranges);
            let entered: Vec<BTreeSet<u32>> = entrances
                .iter()
                .enumerate()
                .map(|(entrance, (_, bounds))| {
                    if bounds.is_empty() {
                        islands.at_point(entrance).into_iter().collect()
                    } else {
                        islands.within_range(entrance).iter().copied().collect()
                    }
                })
                .collect();
            for (&member, &asking) in members.iter().zip(&asking) {
                let Asked {
                    site,
                    what,
                    place,
                    except,
                } = &asked[member];
                let found = match place {
                    AskedPlace::At(at) => islands.at_point(asking).map(|island| (*at, island)),
                    AskedPlace::Within(_) => islands.first_within(asking),
                };
                let Some((at, island)) = found else {
                    continue;
                };
                let around = window(at);
                let out = |island: u32| {
                    islands.reaches_past(island, around)
                        || entrances
                            .iter()
                            .zip(&entered)
                            .filter(|((index, _), _)| Some(*index) != *except)
                            .any(|(_, entered)| entered.contains(&island))
                };
                if out(island) {
                    continue;
                }
                let nearest = survey.nearest_where(at, area.bodies.spacing(), |spot| {
                    islands.island_at(&survey, spot).is_some_and(out)
                });
                problems.push((
                    site.clone(),
                    ContentProblem::new(
                        "unreachable",
                        format!("{what} at {}", describe_point(at)),
                        "ground a walk leads out of, or a warp into the area or the spawn reaches",
                    )
                    .near(nearest.map(describe_point))
                    .at_spot(nearest),
                ));
            }
        }
    }
    problems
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

/// The tiles of `size` that `windows` reach, gathered where windows reach the same tiles: each
/// gathering's tiles, and the windows in it by their place among `windows`.
fn clusters(
    size: GroundSize,
    windows: impl Iterator<Item = Rect<Meters>>,
) -> Vec<(Vec<TileAt>, Vec<usize>)> {
    let mut owner: HashMap<TileAt, usize> = HashMap::new();
    let mut parent: Vec<usize> = Vec::new();
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    let mut reaches: Vec<Vec<TileAt>> = Vec::new();
    for (index, window) in windows.enumerate() {
        parent.push(index);
        let tiles: Vec<TileAt> = size.tiles_within(window).collect();
        for &tile in &tiles {
            match owner.get(&tile) {
                Some(&other) => {
                    let (a, b) = (root(&mut parent, other), root(&mut parent, index));
                    parent[a] = b;
                }
                None => {
                    owner.insert(tile, index);
                }
            }
        }
        reaches.push(tiles);
    }
    let mut gathered: BTreeMap<usize, (BTreeSet<TileAt>, Vec<usize>)> = BTreeMap::new();
    for (index, tiles) in reaches.into_iter().enumerate() {
        let gathering = gathered.entry(root(&mut parent, index)).or_default();
        gathering.0.extend(tiles);
        gathering.1.push(index);
    }
    gathered
        .into_values()
        .map(|(tiles, members)| (tiles.into_iter().collect(), members))
        .collect()
}

/// `place` when a character can be put there, else the nearest place of its area where one can:
/// on walkable ground, outside every warp object. None where the area has no such place.
pub fn standable(content: &Content, place: Place) -> Option<Place> {
    if check_place(content, place).is_ok() {
        return Some(place);
    }
    let area = loaded(content, place.area)?;
    let at = area
        .survey()
        .nearest_where(place.at, area.bodies.spacing(), |at| {
            !area.doorways.iter().any(|warp| warp.shape.covers(at))
        })?;
    Some(Place {
        area: place.area,
        at,
    })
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
    let survey = area.survey();
    let key = place.area.path(content);
    let problem = |rule: &'static str, found: String| {
        let nearest = survey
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
    if !survey.walkable(place.at) {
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

/// Writes `file` as `encode` makes it, if `writer` wants it and there is anything to write.
fn put<Bytes: AsRef<[u8]>>(
    writer: &mut FileWriter,
    file: String,
    encode: impl FnOnce() -> Option<Bytes>,
) -> io::Result<()> {
    match writer.wants(&file).then(encode).flatten() {
        Some(bytes) => writer.file(&file, bytes.as_ref()),
        None => Ok(()),
    }
}

/// Whether the tile at `at` holds the same values in `standing` as in `new`: the very same tile,
/// both blank, or both as read from the same file holding the same, by `hashes`, the files of the
/// contents each was read from.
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
