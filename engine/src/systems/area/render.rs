//! The area on view, drawn: its scenery stood when the player's character arrives, lit again as
//! the day moves on, and torn down when the view leaves it.

use std::sync::Arc;

use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::shape::{Aabb3d, RayCast3d};
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use super::scenery::{self, Eyes, Scenery, SceneryPlugin, ShowsProp, Sight, SkyEffects};
use super::shown_weather::ShownWeather;
use super::{AreaId, AreaObject, AreaTag, PropDef, PropId, character_select};
use crate::core::content::Content;
use crate::core::content::media::GltfInfos;
use crate::core::geometry::Capsule;
use crate::core::math::Pos;
use crate::core::render::transition::WorldPlaceSystems;
use crate::core::render::video::VideoPreferences;
use crate::core::render::world::gpu::clearing::Clearing;
use crate::core::render::world::sky::{Daylight, SkyAir, SkyLights};
use crate::core::render::{CameraFraming, CameraRig, Look, camera};
use crate::core::render::{GroundHeights, RenderOrigin, WorldCamera, ground_height};
use crate::core::stage::{SkyLampLight, StageSkyLight};
use crate::core::timeline;
use crate::core::units::{MeterSize, Meters};
use crate::core::vfx::render::SiteExtent;
use crate::core::vfx::standing::StandingVfx;
use crate::systems::actor::Hitbox;
use crate::systems::actor::plate::{self, PlateLabel};
use crate::systems::area::rain::FallHeard;
use crate::systems::area::sky::{self, Sky};
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::player::session::MyCharacter;
use crate::systems::screen::{self, ClientScreen};
use crate::systems::visibility::Cleared;
use crate::systems::water::ripples::RippleSpot;

pub struct AreaRenderPlugin;

impl Plugin for AreaRenderPlugin {
    fn build(&self, app: &mut App) {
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
                    follow_daylight,
                    place_objects,
                    play_prop_effects,
                    clear_shown_props,
                )
                    .chain()
                    .in_set(WorldPlaceSystems)
                    .run_if(screen::shows_scene),
            )
            .add_systems(OnExit(ClientScreen::Area), leave_area)
            .add_systems(OnExit(ClientScreen::Characters), leave_area);
    }
}

/// The area the view is set up for, its scenery and the hour its sun was last turned to.
#[derive(Resource, Default)]
struct ShownArea(Option<Standing>);

struct Standing {
    area: AreaId,
    scenery: Scenery,
    shone: Option<Daylight>,
}

/// The area whose scenery stands in the view.
pub fn shown(world: &World) -> Option<AreaId> {
    world
        .resource::<ShownArea>()
        .0
        .as_ref()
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
/// has one, and the area's prevailing wind, which carries its clouds: the server's, but over the
/// character select scene, which no server keeps, its climate's first.
fn weather(world: &mut World, area: AreaId, shown: &super::Area) -> (super::Weather, super::Wind) {
    if character_select::is_select(world.resource::<Content>(), area) {
        let first = shown.climate.first();
        return (first, first.wind);
    }
    let at = world.get_resource::<CameraRig>().map_or_else(
        || shown.size.bounds().center(),
        |rig| world.resource::<RenderOrigin>().ground_pos(rig.target()),
    );
    super::weather::weather_now(world, area, at)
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
        water: area.water.clone(),
        bounds: area.size.bounds(),
    });
    world.insert_resource(scenery::grade(&area.lighting));
    let (weather, _) = weather(world, area_id, &area);
    world.insert_resource(scenery::shown_weather(&area.climate, &weather, 0.0));
    let stood = timeline::time("area: scenery spawned", || {
        scenery::spawn(world, &content, &area, RenderLayers::default())
    });
    world.resource_mut::<ShownArea>().0 = Some(Standing {
        area: area_id,
        scenery: stood,
        shone: None,
    });
    light_area(world, area_id, &area, &weather, weather.wind);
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
    let task = AsyncComputeTaskPool::get()
        .spawn(async move { timeline::time("area: ground tops read", || shown.read_tops()) });
    world.resource_mut::<ReadingTops>().0 = Some((area, task));
    false
}

/// The area whose grounds' top tiles are being read before it is shown.
#[derive(Resource, Default)]
struct ReadingTops(Option<(AreaId, Task<()>)>);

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
        horizon: video.view_distance.horizon(),
        lens,
        eyes: Eyes::orbiting(rig.framing(), lift),
    };
    scenery::view_from(world, stood, sight);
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

/// Turns the shown area's sun with the hour as it moves, its clouds with the wind, and lets its
/// rain fall.
fn follow_daylight(world: &mut World) {
    let Some(area_id) = shown(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let area = super::shared(&content, area_id).clone();
    let (weather, prevailing) = weather(world, area_id, &area);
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
    let flash = light_area(world, area_id, &area, &weather, prevailing);
    let shown = scenery::shown_weather(&area.climate, &weather, flash);
    match world.get_resource_mut::<ShownWeather>() {
        Some(mut was) => {
            was.set_if_neq(shown);
        }
        None => world.insert_resource(shown),
    }
}

/// Lights the shown scenery of `area` under `weather` and lets its rain fall, returning how
/// brightly lightning lights it this moment.
fn light_area(
    world: &mut World,
    area_id: AreaId,
    area: &Arc<super::Area>,
    weather: &super::Weather,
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
    scenery::light(world, area, weather, prevailing, daylight, stood, camera);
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
    let shells = super::rain::FallShells {
        rain: stood.rain,
        snow: stood.snow,
    };
    super::rain::fall(world, area_id, area, weather, shells, camera)
}

/// Tells the cards the light of `area`'s sky at `daylight` as a clear sky sheds it on the ground,
/// its sun or by night its moon, and tells them again only once it has changed to the eye: the
/// day moves it every frame, and a card lit by it is drawn anew whenever it is told.
fn light_cards(world: &mut World, area: &super::Area, daylight: Daylight) {
    let look = *world.resource::<Look>();
    let light = area.lighting.sun.map(|noon| {
        let air = SkyAir::new(area.lighting.sky, area.lighting.scattering(0.0), &look.sky);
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
        let look = object.look.and_then(|look| {
            let content = world.get_resource::<Content>()?;
            content.by_path::<PropDef>(&look)
        });
        let mut placed = world.entity_mut(entity);
        placed.insert((
            Transform::from_translation(origin.world_point(center, ground))
                .with_rotation(Quat::from_rotation_y(-object.yaw.radians().0)),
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
    }
}

/// Moves every model shown alone whose prop fades a step toward cleared while it stands in the
/// way of the camera's view of whom it follows, and back toward whole once it doesn't, as the
/// props the area stands do; while the camera frames a body whole, every model in the way of any
/// of it, unless it holds the eye or the body.
fn clear_shown_props(world: &mut World) {
    let (Some(Clearing(Some(aim))), Some(rig), Some(content)) = (
        world.get_resource::<Clearing>().copied(),
        world.get_resource::<CameraRig>(),
        world.get_resource::<Content>().cloned(),
    ) else {
        return;
    };
    let eye = rig.eye();
    let infos = content.built::<GltfInfos>();
    let shown: Vec<(Entity, PropId, GlobalTransform, Option<Cleared>)> = world
        .query::<(Entity, &ShowsProp, &GlobalTransform, Option<&Cleared>)>()
        .iter(world)
        .map(|(entity, shown, at, cleared)| (entity, shown.0, *at, cleared.copied()))
        .collect();
    for (entity, prop, at, cleared) in shown {
        let def = prop.get(&content);
        if !def.fade && !aim.everything {
            continue;
        }
        let Some(info) = infos.0.get(def.model.as_str()) else {
            continue;
        };
        let bounds = Aabb3d::new(
            (info.bounds.min + info.bounds.max) / 2.0,
            (info.bounds.max - info.bounds.min) / 2.0,
        );
        let local = at.affine().inverse();
        let eye = local.transform_point3(eye);
        let subject = [aim.target - aim.span, aim.target, aim.target + aim.span]
            .map(|point| local.transform_point3(point));
        let in_the_way = subject.iter().any(|&to| hides(bounds, eye, to));
        let holds = || {
            [eye]
                .iter()
                .chain(&subject)
                .any(|&point| Vec3::from(bounds.closest_point(point)) == point)
        };
        let wanted = if in_the_way && (def.fade || !holds()) {
            0.0
        } else {
            1.0
        };
        let was = cleared.map_or(1.0, |cleared| cleared.0);
        let now = was + (wanted - was).clamp(-aim.step, aim.step);
        if now != was {
            world.entity_mut(entity).insert(Cleared(now));
        }
    }
}

/// Whether `bounds` holds `eye` or stands in the way from it to `subject`.
fn hides(bounds: Aabb3d, eye: Vec3, subject: Vec3) -> bool {
    let inside = Vec3::from(bounds.closest_point(eye)) == eye;
    let way = subject - eye;
    inside
        || Dir3::new(way).is_ok_and(|toward| {
            RayCast3d::new(eye, toward, way.length())
                .aabb_intersection_at(&bounds)
                .is_some()
        })
}

/// A model whose prop's own vfx have been looked for.
#[derive(Component)]
struct EffectsSought;

/// Has every model newly shown play the vfx of the prop it is the model of, and send its
/// ripples over the water, wherever it is shown: as an object's look, lying on the ground or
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
        let model = prop.model.as_str();
        if let Some(ripples) = prop.ripples {
            shown.insert(RippleSpot(ripples));
        }
        if prop.effects.is_empty() {
            continue;
        }
        if !shown.contains::<SiteExtent>()
            && let Some(info) = content.built::<GltfInfos>().0.get(model)
        {
            shown.insert(scenery::extent_of(info, 1.0));
        }
        shown.insert((StandingVfx::default(), SkyEffects(prop.effects.clone())));
    }
}

fn leave_area(world: &mut World) {
    tear_down(world);
    world.resource_mut::<StageSkyLight>().0 = None;
}

fn tear_down(world: &mut World) {
    if let Some(standing) = world.resource_mut::<ShownArea>().0.take() {
        scenery::despawn(world, standing.scenery);
    }
}
