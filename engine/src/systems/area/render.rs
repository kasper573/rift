//! The area on view, drawn: its scenery stood when the player's character arrives, lit again as
//! the day moves on, and torn down when the view leaves it.

use std::sync::Arc;

use bevy::camera::visibility::RenderLayers;
use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;

use super::scenery::{
    self, CloudShade, Eyes, IndoorLight, Scenery, SceneryPlugin, ShowsProp, Sight,
};
use super::shown_weather::ShownWeather;
use super::{AreaId, AreaObject, AreaTag, PropDef, PropId, PropPlacement, character_select};
use crate::core::content::Content;
use crate::core::geometry::Capsule;
use crate::core::math::Pos;
use crate::core::render::transition::WorldPlaceSystems;
use crate::core::render::video::VideoPreferences;
use crate::core::render::world::clouds::{CloudCover, shadow_span};
use crate::core::render::world::sky::{Daylight, SkyAir, SkyLights};
use crate::core::render::{CameraFraming, CameraRig, Look, camera};
use crate::core::render::{GroundHeights, RenderOrigin, ShownStoreys, WorldCamera, ground_height};
use crate::core::stage::{SkyLampLight, StageSkyLight};
use crate::core::timeline;
use crate::core::units::StoreyPos;
use crate::core::units::{MeterSize, Meters};
use crate::core::vfx::render::SiteExtent;
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};
use crate::systems::actor::plate::{self, PlateLabel};
use crate::systems::actor::{Actor, Hitbox};
use crate::systems::area::rain::FallHeard;
use crate::systems::area::sky::{self, Sky};
use crate::systems::liquid::ripples::RippleSpot;
use crate::systems::liquid::shown::ShownLiquids;
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::player::session::MyCharacter;
use crate::systems::screen::{self, ClientScreen};

/// The top tiles of an area's grounds read before it is shown.
pub static READING_TOPS: WorkKind = WorkKind::new("Reading the area", WorkStep::Loading);

pub struct AreaRenderPlugin;

impl Plugin for AreaRenderPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_plugins(SceneryPlugin)
            .init_resource::<ShownArea>()
            .init_resource::<ReadingTops>()
            .init_resource::<Daylight>()
            .init_resource::<StageSkyLight>()
            .add_systems(
                Update,
                (
                    super::weather::tell_time.run_if(resource_exists::<Content>),
                    show_area,
                    follow_view,
                    swing_doors,
                    follow_daylight,
                    place_objects,
                    play_prop_effects,
                )
                    .chain()
                    .in_set(WorldPlaceSystems)
                    .run_if(screen::shows_scene),
            )
            .add_systems(OnExit(ClientScreen::Area), leave_area)
            .add_systems(OnExit(ClientScreen::Characters), leave_area);
    }
}

/// The area the view is set up for, its scenery, the hour its sun was last turned to and the
/// frame it was set up on.
#[derive(Resource, Default)]
struct ShownArea(Option<Standing>);

struct Standing {
    area: AreaId,
    scenery: Scenery,
    shone: Option<Daylight>,
    since: u32,
}

/// The area whose scenery stands in the view.
pub fn shown(world: &World) -> Option<AreaId> {
    world
        .resource::<ShownArea>()
        .0
        .as_ref()
        .map(|standing| standing.area)
}

/// The area whose scenery stands in the view once a frame that showed it has ended: the work
/// under way is tallied as a frame ends, so only from then does the tally hold what showing the
/// area set going, and a view waiting on that work can tell it is done.
pub fn shown_and_tallied(world: &World) -> Option<AreaId> {
    let frame = world.resource::<FrameCount>().0;
    world
        .resource::<ShownArea>()
        .0
        .as_ref()
        .filter(|standing| frame > standing.since)
        .map(|standing| standing.area)
}

/// The area the view is to show: the character select scene on its screen, and otherwise the
/// one the player's character stands in.
fn viewed(world: &World) -> Option<AreaId> {
    if screen::choosing_character(world) {
        return character_select::area(world.resource::<Content>());
    }
    world
        .resource::<MyCharacter>()
        .0
        .and_then(|seen| world.get::<AreaTag>(seen))
        .map(|tag| tag.area)
}

/// The weather over `area` where the camera's subject stands, or at its middle before the camera
/// has one, the area's prevailing wind, which carries its clouds, and how cloud covers the ground
/// round the camera's eye, as far as the clouds' shadows are laid: the server's, but over the
/// character select scene, which no server keeps, its first spell's.
fn weather(
    world: &mut World,
    area: AreaId,
    shown: &super::Area,
) -> (super::Weather, super::Wind, CloudCover) {
    if character_select::is_select(world.resource::<Content>(), area) {
        let first = shown.weather.first();
        return (first, first.wind, first.cloud_cover());
    }
    let origin = *world.resource::<RenderOrigin>();
    let (at, (eye, high)) = world.get_resource::<CameraRig>().map_or_else(
        || {
            (
                shown.size.bounds().center(),
                (shown.size.bounds().center(), Meters(0.0)),
            )
        },
        |rig| {
            let eye = origin.ground_pos(rig.eye());
            let high = Meters(f64::from(rig.eye().y) - ground_height(world, eye).0);
            (origin.ground_pos(rig.target()), (eye, high))
        },
    );
    let (weather, prevailing) = super::weather::weather_now(world, area, at);
    let reach = Meters(shadow_span(high).0 / 2.0);
    let cover = super::weather::cloud_cover_now(world, area, eye, reach);
    (weather, prevailing, cover)
}

fn show_area(world: &mut World) {
    let Some(area_id) = viewed(world) else {
        return;
    };
    if shown(world) == Some(area_id) || !tops_read(world, area_id) {
        return;
    }
    tear_down(world);
    let content = world.resource::<Content>().clone();
    let area = super::shared(&content, area_id).clone();
    world.insert_resource(GroundHeights {
        heights: area.heights.clone(),
        liquid: area.liquid.clone(),
        stood: area.stood_on().clone(),
        bounds: area.size.bounds(),
    });
    world.insert_resource(ShownLiquids::of(&content, &area));
    world.insert_resource(scenery::grade(&area.light));
    let (weather, _, cover) = weather(world, area_id, &area);
    world.insert_resource(scenery::shown_weather(&area.weather, &weather, 0.0));
    let stood = timeline::time("area: scenery spawned", || {
        scenery::spawn(world, &content, &area, RenderLayers::default())
    });
    let since = world.resource::<FrameCount>().0;
    world.resource_mut::<ShownArea>().0 = Some(Standing {
        area: area_id,
        scenery: stood,
        shone: None,
        since,
    });
    light_area(world, area_id, &area, (&weather, &cover), weather.wind);
}

/// Whether the top tiles of `area`'s grounds are in memory, read on a worker where they aren't
/// yet: until they are, a read of the ground on a frame could fall back to working them out.
fn tops_read(world: &mut World, area: AreaId) -> bool {
    let mut reading = world.resource_mut::<ReadingTops>();
    if let Some((of, task)) = reading.0.as_mut()
        && *of == area
    {
        if check_ready(task).is_none() {
            return false;
        }
        reading.0 = None;
        return true;
    }
    let content = world.resource::<Content>().clone();
    let shown = super::shared(&content, area).clone();
    if shown.tops_read() {
        return true;
    }
    let task = world.resource::<Work>().spawn(&READING_TOPS, async move {
        timeline::time("area: ground tops read", || shown.read_tops())
    });
    world.resource_mut::<ReadingTops>().0 = Some((area, task));
    false
}

/// The area whose grounds' top tiles are being read before it is shown.
#[derive(Resource, Default)]
struct ReadingTops(Option<(AreaId, WorkTask<()>)>);

/// Tells the shown scenery what the camera looks at, from wherever its framing lets it stand,
/// once the player's character is there for it to follow: so what stands around them follows
/// them, as far as the camera sees from its widest, and the fades past that.
fn follow_view(world: &mut World) {
    let origin = *world.resource::<RenderOrigin>();
    let Some(stood) = world
        .resource::<ShownArea>()
        .0
        .as_ref()
        .map(|standing| standing.scenery)
    else {
        return;
    };
    let followed = screen::choosing_character(world)
        || world
            .resource::<MyCharacter>()
            .0
            .is_some_and(|seen| world.get::<RenderPosition>(seen).is_some());
    let Some(view) = camera::view_of(world).filter(|_| followed) else {
        return;
    };
    let lens = view.lens();
    scenery::seen_through(world, stood, view.opened(VIEW_SPARE));
    let Some(rig) = world.get_resource::<CameraRig>() else {
        return;
    };
    let target = rig.target();
    let at = origin.ground_pos(target);
    let lift = Meters(f64::from(target.y) - ground_height(world, at).0);
    let video = world.resource::<VideoPreferences>();
    let sight = Sight {
        at,
        reach: view_reach(rig.framing(), video),
        covered: covers_reach(rig.framing(), video),
        horizon: video.view_distance.horizon(),
        lens,
        eyes: Eyes::orbiting(rig.framing(), lift),
    };
    scenery::view_from(world, stood, sight);
}

/// Tells the shown scenery where every body stands, so its doors swing out of their way.
fn swing_doors(world: &mut World, bodies: &mut QueryState<&RenderPosition, With<Actor>>) {
    let Some(stood) = world
        .resource::<ShownArea>()
        .0
        .as_ref()
        .map(|standing| standing.scenery)
    else {
        return;
    };
    let bodies: Vec<StoreyPos> = bodies.iter(world).map(RenderPosition::stands).collect();
    scenery::bodies_stand(world, stood, &bodies);
}

/// How much wider and higher than the camera's view the scenery takes its view to be: a camera
/// easing into place, or nudged, shows nothing of the far field its view left out.
const VIEW_SPARE: f32 = 1.25;

/// How far around the character the covers, props and lights stand: the ground the camera takes
/// in from its widest, and as far again for what the frame's edge fades, as much of it as the
/// player's view distance takes in.
pub fn view_reach(framing: &CameraFraming, video: &VideoPreferences) -> Meters {
    Meters(framing.zooms.wide.0 * 4.0 * f64::from(video.view_distance.share()))
}

/// How far off the camera the covers have thinned out to nothing: before the edge of the ground
/// they stand on comes in view, even from as near the character as the camera comes.
pub fn covers_reach(framing: &CameraFraming, video: &VideoPreferences) -> Meters {
    Meters(view_reach(framing, video).0 + framing.zooms.close.0)
}

/// Turns the shown area's sun with the hour as it moves, its clouds with the wind, and lets its
/// rain fall.
fn follow_daylight(world: &mut World) {
    let Some(area_id) = shown(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let area = super::shared(&content, area_id).clone();
    let (weather, prevailing, cover) = weather(world, area_id, &area);
    let hour = match *world.resource::<Daylight>() {
        Daylight::Hour(hour) => Some(hour),
        Daylight::Fixed => None,
    };
    let rain = world
        .get_resource::<FallHeard>()
        .map_or(0.0, |heard| heard.rain);
    sky::turn(
        world,
        Sky {
            hour,
            weather,
            rain,
        },
    );
    sky::answer(world);
    come_indoors(world, &area);
    let flash = light_area(world, area_id, &area, (&weather, &cover), prevailing);
    let shown = scenery::shown_weather(&area.weather, &weather, flash);
    match world.get_resource_mut::<ShownWeather>() {
        Some(mut was) => {
            was.set_if_neq(shown);
        }
        None => world.insert_resource(shown),
    }
}

/// Brings the view a step nearer the light inside the building its viewer stands in, where its
/// kind names one, or back to `area`'s own under the open sky, as fast as the building's top
/// lifts off.
fn come_indoors(world: &mut World, area: &super::Area) {
    let content = world.resource::<Content>();
    let inside = world
        .resource::<ShownStoreys>()
        .inside
        .and_then(|inside| area.building(inside.building))
        .and_then(|building| building.building.get(content).indoors);
    let fades = world.resource::<Look>().clearing.fades;
    let step = world.resource::<Time>().delta_secs() / fades.0.max(f32::EPSILON);
    let light = world
        .get_resource::<IndoorLight>()
        .copied()
        .unwrap_or_default()
        .nearer(inside, step);
    let (_, grade) = light.over(&area.light);
    world.insert_resource(light);
    world.insert_resource(scenery::tint(grade));
}

/// Lights the shown scenery of `area` under `weather`, its clouds covering the ground as `cover`
/// says, and lets its rain fall, returning how brightly lightning lights it this moment.
fn light_area(
    world: &mut World,
    area_id: AreaId,
    area: &Arc<super::Area>,
    (weather, cover): (&super::Weather, &CloudCover),
    prevailing: super::Wind,
) -> f32 {
    let daylight = *world.resource::<Daylight>();
    let Some(stood) = world
        .resource::<ShownArea>()
        .0
        .as_ref()
        .map(|standing| standing.scenery)
    else {
        return 0.0;
    };
    let Ok(camera) = world
        .query_filtered::<Entity, With<WorldCamera>>()
        .single(world)
    else {
        return 0.0;
    };
    scenery::light(
        world,
        area,
        (weather, cover, CloudShade::Falls),
        prevailing,
        daylight,
        stood,
        camera,
    );
    scenery::reach_shadows(world, stood, camera);
    light_cards(world, area, daylight);
    if let Some(mut shown) = world.get_resource_mut::<ShownArea>()
        && shown
            .0
            .as_ref()
            .is_some_and(|standing| standing.shone != Some(daylight))
        && let Some(standing) = shown.0.as_mut()
    {
        standing.shone = Some(daylight);
    }
    let Some(subject) = world
        .get_resource::<CameraRig>()
        .map(|rig| world.resource::<RenderOrigin>().ground_pos(rig.target()))
    else {
        return 0.0;
    };
    let round = super::rain::RainedRound {
        subject,
        shown: Some(area_id),
        left_by: None,
        silent: false,
    };
    let shells = super::rain::FallShells {
        rain: stood.rain,
        snow: stood.snow,
    };
    super::rain::fall(world, area, weather, round, shells, camera)
}

/// Tells the cards the light of `area`'s sky at `daylight` as a clear sky sheds it on the ground,
/// its sun or by night its moon, and tells them again only once it has changed to the eye: the
/// day moves it every frame, and a card lit by it is drawn anew whenever it is told.
fn light_cards(world: &mut World, area: &super::Area, daylight: Daylight) {
    let look = *world.resource::<Look>();
    let light = area.light.sun.map(|noon| {
        let air = SkyAir::new(area.light.over(), area.light.scattering(0.0), &look.sky);
        let landed = SkyLights::at(
            daylight,
            noon.elevation,
            noon.azimuth,
            noon.color.color(),
            0.0,
            0.0,
            &look,
        )
        .landed(&air, Meters(0.0), &look.sky);
        SkyLampLight {
            shining: landed.stronger(),
            noon: noon.azimuth,
        }
    });
    let mut told = world.resource_mut::<StageSkyLight>();
    let changed = match (told.0, light) {
        (Some(was), Some(now)) => now.noon != was.noon || now.shining.far_from(&was.shining),
        (None, None) => false,
        _ => true,
    };
    if changed {
        told.0 = light;
    }
}

/// The plate over every object of the shown world that wears its title on one, hung over the top
/// of the prop it looks like.
pub fn object_plates(world: &mut World) -> Vec<(Entity, PlateLabel, Pos<Meters>, Hitbox)> {
    let content = world.resource::<Content>().clone();
    let plated: Vec<(Entity, Pos<Meters>, Option<PropId>)> = world
        .query::<(Entity, &AreaObject, &Position, Option<&ShowsProp>)>()
        .iter(world)
        .filter(|(_, object, ..)| object.nameplate)
        .map(|(entity, _, at, look)| (entity, at.pos, look.map(|look| look.0)))
        .collect();
    plated
        .into_iter()
        .filter_map(|(entity, at, look)| {
            let label = plate::label_of(world, &content, entity)?;
            let flat = Capsule {
                radius: Meters(0.0),
                height: Meters(0.0),
            };
            let body = look.map_or(flat, |look| look.get(&content).body(&content));
            Some((entity, label, at, Hitbox(body)))
        })
        .collect()
}

/// Gives every object of the shown world a place on the ground, the extent of its shape and the
/// prop it looks like, so it stands and what plays on it finds it where the area puts it. An
/// object waits for its area's ground to be on view, which may come after the object does, so
/// it never stands on the ground of the area left.
fn place_objects(world: &mut World) {
    let Some(shown) = shown(world) else {
        return;
    };
    let origin = *world.resource::<RenderOrigin>();
    let objects: Vec<(Entity, AreaObject)> = world
        .query_filtered::<(Entity, &AreaObject, &AreaTag), Without<SiteExtent>>()
        .iter(world)
        .filter(|(_, _, tag)| tag.area == shown)
        .map(|(entity, object, _)| (entity, object.clone()))
        .collect();
    for (entity, object) in objects {
        let (center, bounds) = (object.shape.center(), object.shape.bounds());
        let ground = ground_height(world, center);
        let content = world.resource::<Content>().clone();
        let look = (object.look.as_deref()).and_then(|look| content.by_path::<PropDef>(look));
        let own = object.of_its_own(&content, shown);
        let mut placed = world.entity_mut(entity);
        placed.insert((
            Transform::from_translation(origin.world_point(center, ground + object.rise))
                .with_rotation(Quat::from_rotation_y(-object.yaw.radians().0))
                .with_scale(Vec3::splat(object.scale)),
            Visibility::default(),
            SiteExtent {
                footprint: Vec2::new(
                    bounds.size.width.max(1.0) as f32,
                    bounds.size.height.max(1.0) as f32,
                ),
                height: 1.0,
            },
        ));
        if let Some(look) = look {
            placed.insert(ShowsProp(look));
        }
        if let Some((stands, light)) = own {
            if stands.prop.get(&content).sound.is_some() {
                placed.insert(SoundingObject(stands));
            }
            if let Some(light) = light {
                scenery::light_on(world, &light, entity);
            }
        }
    }
}

/// An object that sounds where it stands though its area doesn't know of it.
#[derive(Component)]
pub struct SoundingObject(pub PropPlacement);

/// A model whose prop's own vfx have been looked for.
#[derive(Component)]
struct EffectsSought;

/// Has every model newly shown play the vfx of the prop it is the model of, and send its
/// ripples over the liquid, wherever it is shown: as an object's look, lying on the ground or
/// held in a hand. A model no one gave an extent takes that of its mesh.
fn play_prop_effects(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let fresh: Vec<(Entity, PropId)> = world
        .query_filtered::<(Entity, &ShowsProp), (With<WorldAssetRoot>, Without<EffectsSought>)>()
        .iter(world)
        .map(|(entity, shown)| (entity, shown.0))
        .collect();
    for (entity, prop) in fresh {
        let mut shown = world.entity_mut(entity);
        shown.insert(EffectsSought);
        let prop = prop.get(&content);
        if let Some(ripples) = prop.ripples {
            shown.insert(RippleSpot(ripples));
        }
        if prop.effects.is_empty() {
            continue;
        }
        if !shown.contains::<SiteExtent>()
            && let Some(info) = prop.info(&content)
        {
            shown.insert(scenery::extent_of(info, 1.0));
        }
        scenery::play_effects(world, &prop.effects, entity);
    }
}

fn leave_area(world: &mut World) {
    tear_down(world);
    world.resource_mut::<StageSkyLight>().0 = None;
}

fn tear_down(world: &mut World) {
    world.remove_resource::<IndoorLight>();
    if let Some(standing) = world.resource_mut::<ShownArea>().0.take() {
        scenery::despawn(world, standing.scenery);
    }
}
