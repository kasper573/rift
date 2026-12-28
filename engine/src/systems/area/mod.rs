mod area_def;
pub mod automatic;
mod broken;
mod budget;
pub mod carve;
pub mod character_select;
mod checks;
mod cleared;
pub mod climbs;
mod enlivened;
pub mod fog;
pub mod ground_sound;
mod grounds;
pub mod group;
mod grown;
pub mod heavens;
pub mod in_hand;
mod keyed;
mod kinds;
pub mod laid;
mod laid_over;
mod laid_scene;
mod laid_things;
pub mod life;
pub mod lighting;
mod loading;
pub mod made_terrain;
pub mod material;
pub mod meant;
pub mod module;
pub mod numbered;
pub mod object;
mod pictured;
pub mod place;
pub mod practice;
pub mod prop;
pub mod query;
pub mod rain;
mod reached;
mod reads;
pub mod recheck;
mod regions;
pub mod render;
mod said;
mod saved_groups;
pub mod scene;
pub mod scenery;
pub mod script;
mod shaped;
pub mod shown_weather;
mod skies;
pub mod sky;
pub mod snap;
pub mod soundscape;
mod sources;
pub mod spawned;
pub mod stages;
pub mod stand;
mod standing;
pub mod steps;
mod stood_things;
pub mod storey;
pub mod terrain;
pub mod thing;
mod tiles_said;
mod told;
pub mod transition;
pub mod vfx;
pub mod walk;
pub mod warp;
pub mod weather;

pub use area_def::{
    AreaDef, HEIGHT, IsInstanced, LIQUID, LIQUID_MAP, PAINT, RAIN, ReliefLimits, WARMTH,
};
pub use budget::{BUDGET_BLOCK, BlockLights};
pub use character_select::{CharacterPlace, CharacterPlaceIndex, Overlook};
pub use cleared::{GrownOn, StrewClearing};
pub use climbs::{ClimbStep, FoundWay, Goer};
pub use fog::{FogBank, FogShafts, LaidFog};
pub use group::{CopyKey, Flattened, GroupCopy, GroupDef, GroupId, PlacedModule};
pub use grown::{GrownChunk, StrewnProp};
pub use in_hand::InHand;
pub use keyed::SceneNodeKey;
pub use laid_scene::{AreaModules, ModuleKey};
pub use laid_things::{StoodDeck, StoodFloor, StoodWork};
pub use life::{Life, LifeGround, LifeKind, LifeRound, LifeShare, LifeWaves};
pub use lighting::{AreaLight, PointLightDef};
use loading::{build_all, check_inside, flatten_all, stand_again};
pub use made_terrain::{MadeGround, MadeTerrain};
pub use module::{AreaModule, AreaModuleKind, LaidModule, Resident, SafeGround};
pub use numbered::Numbered;
pub use object::{AreaObject, ObjectDef, ObjectShape};
pub use pictured::{
    BUILT_STAGE, BuiltKind, GROUP_FOOT, GROUP_STAGE, Kept, PICTURED_BED, PICTURED_CLARITIES,
    PICTURED_REACH, PICTURED_SHORE, Picture, Pictured, PicturedAir, SAMPLE_FACE, TERRAIN_STAGE,
    bare_stage, laying, painting, picture, picture_of, pictured_beds, pictured_out,
};
pub use place::{AreaPlace, PlaceFog, ShowsName};
pub use prop::{Footprint, PropDef, PropId, PropPlacement, PropStance, Scatter, SizeRange, Strewn};
pub(crate) use reached::walk_reach;
pub use reached::{IslandSite, check_islands, check_place, sixteenth, standable};
pub use reads::AreaReads;
pub use said::{warps, warps_at};
pub use scene::SceneNode;
pub use script::{
    AREA_RUNNER, OBJECT_RUNNER, PLACED_RUNNERS, Place, SentTo, Started, Warps, owned, sent_to,
};
pub use shaped::PlayedGround;
use shaped::UnderLaid;
pub(crate) use shaped::tile_alike;
use skies::follow_skies;
pub use snap::SnapSurfaces;
pub use soundscape::{LaidSoundscape, SoundLoop, SoundingProp};
pub use standing::{
    Area, AreaWork, Areas, LiquidLying, Obstacle, behind, is_behind, laid, load, loaded,
    module_index, modules, nodes_looked_into, npcs, objects, placed, residences, shared, stale,
    standing_again, untold_since, work_since,
};
use standing::{AreaStanding, UPRIGHT, stand, stand_from_ground, standing};
pub use stood_things::{ActingProp, LitFrom, PropSource, StoodLight, StoodObject};
pub use storey::{AreaBuilding, AreaClimb, ReachEnd};
pub use terrain::{TerrainDef, TerrainId};
pub use thing::{StandsOn, Thing};
pub use walk::{AreaWalk, WalkQuestion, WalkReach};
pub use weather::{
    ClimateRegion, DayCycle, FallSound, Lightning, MAX_RAIN_SHELLS, NextSpell, Rainfall,
    RegionClimate, Snowfall, Spell, SpellBounds, SpellCourse, SpellLength, TimeOfDay,
    TimeOfDayName, Weather, WeatherDef, WeatherId, WeatherRegion, Wind,
};

use bevy_app::App;
use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::world::World;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, ContentFile, ContentId, ContentRegistry, LoadStep};
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::GameSettings;
use crate::systems::movement::Bodies;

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
        .builds(LoadStep::Assemble, script::find_places)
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

/// The warp `at` lies in, among the objects of the shown world.
pub fn warp_at(world: &mut World, at: Pos<Meters>) -> Option<Entity> {
    world
        .query::<(Entity, &AreaObject)>()
        .iter(world)
        .find(|(_, object)| object.warp.is_some() && object.shape.covers(at))
        .map(|(entity, _)| entity)
}

pub fn of(world: &World, entity: Entity) -> Option<&Area> {
    of_in(world.resource::<Content>(), world, entity)
}

pub fn of_in<'c>(content: &'c Content, world: &World, entity: Entity) -> Option<&'c Area> {
    let area = world.get::<AreaTag>(entity)?.area;
    Some(load(content, area))
}
