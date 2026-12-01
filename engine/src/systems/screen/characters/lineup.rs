//! The lineup: the account's characters standing at the places of the character select area for
//! the player to pick from. Each waits in its place's pose and stands up into idle while the
//! camera is close on it; a glyph lies at every place, free or held; and one camera frames them
//! all from the area's overlook, or one of them close up, gliding from one to the other.

use std::collections::BTreeMap;
use std::time::SystemTime;

use bevy::prelude::*;

use super::glyph::{self, GlyphShow, LaidGlyph};
use crate::core::audio::playback::Listener;
use crate::core::audio::soundscape::Soundscape;
use crate::core::content::Content;
use crate::core::math::Pos;
use crate::core::render::camera::{self, CameraFraming};
use crate::core::render::world::body::Body;
use crate::core::render::{CameraRig, Look, Shot, facing_rotation, ground_height, world_point};
use crate::core::time::{self, UnixMillis};
use crate::core::units::{Degrees, Meters, MetersPerSec, PlaybackRate, Radians, Seconds};
use crate::systems::GameSettings;
use crate::systems::actor::held::{Held, stance_of};
use crate::systems::actor::look::LookFraming;
use crate::systems::actor::render::RenderActor;
use crate::systems::actor::{Action, Actor, ActorModel, Appearance, Motion, Playing, Pose};
use crate::systems::area::character_select::{self, CharacterPlace, CharacterPlaceIndex};
use crate::systems::area::{self, render};
use crate::systems::equipment::{self, Equipment};
use crate::systems::item::ItemId;
use crate::systems::movement::RenderPosition;
use crate::systems::screen::ClientScreen;

/// One of the account's characters as the lineup stands it: its look and what it wears.
#[derive(Clone, Debug, PartialEq)]
pub struct LineupStanding {
    pub place: CharacterPlaceIndex,
    pub appearance: Appearance,
    /// What it wears and holds, in the order it puts it on.
    pub worn: Vec<ItemId>,
}

/// Where the camera looks: over the whole lineup, or close on one place, framing the body or the
/// face of whoever stands there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineupAim {
    Overlook,
    Close(CharacterPlaceIndex, LookFraming),
}

/// How the lineup shows this frame: who stands where, which of them has risen to stand idle and how
/// far it is turned from its place's facing, how each place's glyph shows, and where the camera
/// looks.
pub struct StagedLineup<'a> {
    pub standing: &'a [LineupStanding],
    pub risen: Option<CharacterPlaceIndex>,
    pub turned: Radians,
    pub glyphs: &'a dyn Fn(CharacterPlaceIndex) -> GlyphShow,
    pub aim: LineupAim,
}

/// Where a place shows on the screen: the point over the top of whoever stands there, or of a
/// body standing there for a free place; under their feet; and the box their body fills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaceOnScreen {
    pub top: Vec2,
    pub feet: Vec2,
    pub body: Rect,
}

/// Opens the lineup: the camera framed as the area's overlook frames it and put there at once.
pub fn open(world: &mut World) {
    world.insert_resource(Lineup::default());
    let content = world.resource::<Content>().clone();
    let look = *world.resource::<Look>();
    let Some(overlook) = character_select::overlook(&content) else {
        return;
    };
    let framing = CameraFraming {
        fov: overlook.fov,
        ..look.camera
    };
    let shot = overlook_shot(world, &content);
    let mut rig = world.resource_mut::<CameraRig>();
    rig.reframe(framing);
    rig.cut_to(shot);
}

/// Closes the lineup: everything of it gone, and the camera framed as the game frames the world.
pub fn close(world: &mut World) {
    if let Some(lineup) = world.remove_resource::<Lineup>() {
        for glyph in lineup.glyphs {
            glyph.despawn(world);
        }
        for (_, cast) in lineup.cast {
            if let Ok(standing) = world.get_entity_mut(cast) {
                standing.despawn();
            }
        }
    }
    let look = *world.resource::<Look>();
    let mut rig = world.resource_mut::<CameraRig>();
    rig.reframe(look.camera);
    rig.unstage();
    world.resource_mut::<Soundscape>().0.clear();
}

/// Whether the lineup stands whole, ready to be seen.
pub fn ready(world: &mut World) -> bool {
    let select = character_select::area(world.resource::<Content>());
    select.is_some()
        && render::shown(world) == select
        && !area::scenery::standing(world)
        && !crate::core::render::world::readying(world)
        && world
            .get_resource::<Lineup>()
            .is_some_and(|lineup| !lineup.glyphs.is_empty())
}

/// Where the camera looks once it comes to rest.
pub fn camera_target(world: &World) -> Pos<Meters> {
    camera::ground_pos(world.resource::<CameraRig>().resting().target)
}

/// Stands the lineup as `staged` has it.
pub fn stage(world: &mut World, staged: StagedLineup) {
    let content = world.resource::<Content>().clone();
    let places: Vec<CharacterPlace> = character_select::places(&content)
        .into_iter()
        .cloned()
        .collect();
    lay_glyphs(world, &places);
    cast(world, &content, &places, &staged);
    shift_poses(world, &content, &places, &staged);
    settle_shifts(world);
    aim(world, &content, &places, staged.aim);
    show_glyphs(world, staged.glyphs);
    hear(world, &content);
}

/// Where `place` shows on the screen.
pub fn on_screen(world: &mut World, place: CharacterPlaceIndex) -> Option<PlaceOnScreen> {
    let content = world.resource::<Content>().clone();
    let spot = character_select::places(&content)
        .get(place.0 as usize)
        .map(|place| place.at)?;
    let view = camera::view_of(world)?;
    let ground = ground_height(world, spot);
    let feet = view.project(world_point(spot, ground))?;
    let drawn = world
        .get_resource::<Lineup>()
        .and_then(|lineup| lineup.cast.get(&place).copied())
        .and_then(|standing| world.get::<Body>(standing))
        .filter(|body| body.drawn())
        .map(|body| body.drawn_boxes(world))
        .filter(|boxes| !boxes.is_empty());
    let body = match drawn {
        Some(boxes) => {
            let corners: Vec<Vec2> = boxes
                .iter()
                .flatten()
                .filter_map(|corner| view.project(*corner))
                .collect();
            let low = corners.iter().fold(Vec2::MAX, |low, at| low.min(*at));
            let high = corners.iter().fold(Vec2::MIN, |high, at| high.max(*at));
            Rect::from_corners(low, high)
        }
        None => {
            let tall = standing_height(&content);
            let top = view.project(world_point(spot, ground + tall))?;
            let wide = (feet.y - top.y).abs() * BODY_WIDTH;
            Rect::from_corners(
                Vec2::new(feet.x - wide / 2.0, top.y),
                Vec2::new(feet.x + wide / 2.0, feet.y),
            )
        }
    };
    Some(PlaceOnScreen {
        top: Vec2::new(body.center().x, body.min.y),
        feet,
        body,
    })
}

/// How each place's glyph shows, in the places' order.
pub fn glyphs_shown(world: &World) -> Vec<GlyphShow> {
    world
        .get_resource::<Lineup>()
        .map(|lineup| lineup.glyphs.iter().map(LaidGlyph::shown).collect())
        .unwrap_or_default()
}

/// How many places the lineup has.
pub fn places(content: &Content) -> u32 {
    character_select::places(content).len() as u32
}

/// The glyph at each place, and the character standing at each place the account holds.
#[derive(Resource, Default)]
pub struct Lineup {
    glyphs: Vec<LaidGlyph>,
    cast: BTreeMap<CharacterPlaceIndex, Entity>,
}

/// A character standing in the lineup, in what it stood in last.
#[derive(Component)]
struct StandIn(LineupStanding);

/// A pose shift a character of the lineup plays, until when.
#[derive(Component)]
struct Shifting(UnixMillis);

/// How wide a body's box on the screen is taken to be, of its height, until it is drawn.
const BODY_WIDTH: f32 = 0.5;
/// How much of the frame's height a body fills on the close shot.
const CLOSE_FILL: f32 = 0.63;
/// How far aside the close shot looks from the character, of its distance from them, so they
/// stand left of the middle and leave the right of the screen to the window.
const CLOSE_ASIDE: f32 = 0.27;
/// How high the close shot's eye stands, and how high it looks, of the body's height.
const CLOSE_EYE: f32 = 0.7;
const CLOSE_AIM: f32 = 0.5;
/// How much of the body's height the face shot spans, and how high its eye stands and it looks.
const FACE_SPAN: f32 = 0.3;
const FACE_EYE: f32 = 0.9;
const FACE_AIM: f32 = 0.88;

fn lay_glyphs(world: &mut World, places: &[CharacterPlace]) {
    let content = world.resource::<Content>();
    let laid = world
        .get_resource::<Lineup>()
        .is_none_or(|lineup| !lineup.glyphs.is_empty());
    if laid || render::shown(world) != character_select::area(content) {
        return;
    }
    let glyphs: Vec<LaidGlyph> = places
        .iter()
        .map(|place| glyph::lay(world, place.at))
        .collect();
    world.resource_mut::<Lineup>().glyphs = glyphs;
}

fn show_glyphs(world: &mut World, show: &dyn Fn(CharacterPlaceIndex) -> GlyphShow) {
    let Some(mut lineup) = world.remove_resource::<Lineup>() else {
        return;
    };
    let time = Seconds(world.resource::<Time>().elapsed_secs());
    let dt = Seconds(world.resource::<Time>().delta_secs());
    let eye = world.resource::<CameraRig>().eye();
    for (index, glyph) in lineup.glyphs.iter_mut().enumerate() {
        glyph.show(
            world,
            show(CharacterPlaceIndex(index as u32)),
            time,
            dt,
            eye,
        );
    }
    world.insert_resource(lineup);
}

/// Stands each character at its place as staged, in what it wears; takes away whoever no longer
/// stands there.
fn cast(world: &mut World, content: &Content, places: &[CharacterPlace], staged: &StagedLineup) {
    let Some(mut lineup) = world.remove_resource::<Lineup>() else {
        return;
    };
    lineup.cast.retain(|place, entity| {
        let kept = staged
            .standing
            .iter()
            .any(|standing| standing.place == *place);
        if !kept && let Ok(standing) = world.get_entity_mut(*entity) {
            standing.despawn();
        }
        kept
    });
    for standing in staged.standing {
        let Some(place) = places.get(standing.place.0 as usize) else {
            continue;
        };
        let model = ActorModel::get(content, standing.appearance.model);
        let equipment = Equipment {
            slots: equipment::put_on(content, model, &standing.worn).slots,
        };
        let held = Held {
            hands: equipment::hands(&equipment),
        };
        match lineup.cast.get(&standing.place) {
            Some(&entity) => {
                let worn = world
                    .get::<StandIn>(entity)
                    .is_some_and(|stood| stood.0 == *standing);
                if !worn {
                    world.entity_mut(entity).insert((
                        StandIn(standing.clone()),
                        standing.appearance.clone(),
                        equipment,
                        held,
                    ));
                }
            }
            None => {
                let facing = place.facing.radians();
                let entity = world
                    .spawn((
                        StandIn(standing.clone()),
                        Actor {
                            facing,
                            action: Action::Idle,
                            pose: place.pose,
                            attack_rate: PlaybackRate(1.0),
                            speed: MetersPerSec(Meters(0.0)),
                        },
                        RenderActor {
                            facing,
                            action: Action::Idle,
                        },
                        RenderPosition(place.at),
                        standing.appearance.clone(),
                        equipment,
                        held,
                        DespawnOnExit(ClientScreen::Characters),
                    ))
                    .id();
                lineup.cast.insert(standing.place, entity);
            }
        }
    }
    world.insert_resource(lineup);
}

/// Has the character the camera is close on stand up into idle, turned as dragged, and every
/// other take its place's pose and facing, each playing what takes it from one to the other.
fn shift_poses(
    world: &mut World,
    content: &Content,
    places: &[CharacterPlace],
    staged: &StagedLineup,
) {
    let cast: Vec<(CharacterPlaceIndex, Entity)> = world
        .resource::<Lineup>()
        .cast
        .iter()
        .map(|(place, entity)| (*place, *entity))
        .collect();
    for (index, entity) in cast {
        let Some(place) = places.get(index.0 as usize) else {
            continue;
        };
        let risen = staged.risen == Some(index);
        let pose = if risen { Pose::Idle } else { place.pose };
        let facing = Radians(place.facing.radians().0 + if risen { staged.turned.0 } else { 0.0 });
        shift(world, content, entity, pose);
        if let Some(mut actor) = world.get_mut::<Actor>(entity)
            && actor.facing != facing
        {
            actor.facing = facing;
        }
        if let Some(mut shown) = world.get_mut::<RenderActor>(entity)
            && shown.facing != facing
        {
            shown.facing = facing;
        }
    }
}

/// Puts `actor` in `pose`, playing the clip that takes it there, or else the one that leaves the
/// pose it was in, when its sets name one.
fn shift(world: &mut World, content: &Content, actor: Entity, pose: Pose) {
    let Some(model) = world
        .get::<Appearance>(actor)
        .map(|appearance| ActorModel::get(content, appearance.model))
    else {
        return;
    };
    let stance = stance_of(world, actor);
    let Some(mut shown) = world.get_mut::<Actor>(actor) else {
        return;
    };
    let from = std::mem::replace(&mut shown.pose, pose);
    if from == pose {
        return;
    }
    world.entity_mut(actor).remove::<(Playing, Shifting)>();
    let Some(motion) = [Motion::Begin(pose), Motion::End(from)]
        .into_iter()
        .find(|motion| model.plays(stance, motion))
    else {
        return;
    };
    let timing = model.timing(stance, &motion, 0, PlaybackRate(1.0));
    let started = moment(world);
    let ends = started.after(timing.duration);
    world.entity_mut(actor).insert((
        Playing {
            motion,
            pick: 0,
            started,
            apex: started.after(timing.apex),
            ends,
            sound: None,
            repeats: false,
        },
        Shifting(ends),
    ));
}

/// Ends each pose shift whose clip has played.
fn settle_shifts(world: &mut World) {
    let now = moment(world);
    let done: Vec<Entity> = world
        .query::<(Entity, &Shifting)>()
        .iter(world)
        .filter(|(_, shifting)| now >= shifting.0)
        .map(|(entity, _)| entity)
        .collect();
    for entity in done {
        world.entity_mut(entity).remove::<(Playing, Shifting)>();
    }
}

/// The moment a body shows what it plays at: the server's as the client shows it while one is
/// known, the machine's otherwise. No server runs the lineup, so what plays there is only timed
/// against the moment it is shown at.
fn moment(world: &World) -> UnixMillis {
    time::shown_now(world).unwrap_or_else(|| UnixMillis::from(SystemTime::now()))
}

fn aim(world: &mut World, content: &Content, places: &[CharacterPlace], aim: LineupAim) {
    let shot = match aim {
        LineupAim::Overlook => overlook_shot(world, content),
        LineupAim::Close(index, framing) => {
            let Some(place) = places.get(index.0 as usize) else {
                return;
            };
            let tall = world
                .get_resource::<Lineup>()
                .and_then(|lineup| lineup.cast.get(&index))
                .and_then(|standing| world.get::<Appearance>(*standing))
                .map_or_else(
                    || standing_height(content),
                    |appearance| appearance.hitbox(content).0.height,
                );
            close_shot(world, place, tall, framing)
        }
    };
    let mut rig = world.resource_mut::<CameraRig>();
    if rig.resting() != shot {
        rig.stage(Some(shot));
    }
}

fn overlook_shot(world: &World, content: &Content) -> Shot {
    let Some(overlook) = character_select::overlook(content) else {
        return world.resource::<CameraRig>().resting();
    };
    let eye = ground_height(world, overlook.eye) + overlook.eye_height;
    let target = ground_height(world, overlook.target) + overlook.target_height;
    Shot {
        eye: world_point(overlook.eye, eye),
        target: world_point(overlook.target, target),
    }
}

/// The shot close on `place`, for a body `tall` standing there, framed as `framing` asks: from the
/// side the place's view comes round to, near enough that what it frames fills most of the frame,
/// and aside so the body stands left of the middle.
fn close_shot(world: &World, place: &CharacterPlace, tall: Meters, framing: LookFraming) -> Shot {
    let fov = world.resource::<CameraRig>().framing().fov;
    let feet = world_point(place.at, ground_height(world, place.at));
    let round = Degrees(place.facing.0 + place.view.0).radians();
    let toward = facing_rotation(round) * Vec3::Z;
    let right = Vec3::Y.cross(toward).normalize_or_zero();
    let (span, eye, aim) = match framing {
        LookFraming::Body => (1.0, CLOSE_EYE, CLOSE_AIM),
        LookFraming::Face => (FACE_SPAN, FACE_EYE, FACE_AIM),
    };
    let away = tall.0 * span / (CLOSE_FILL * 2.0 * (fov.radians().0 / 2.0).tan());
    let aside = right * away * CLOSE_ASIDE;
    Shot {
        eye: feet + toward * away + Vec3::Y * tall.0 * eye + aside,
        target: feet + Vec3::Y * tall.0 * aim + aside,
    }
}

/// How tall a new character of the game stands: in the look of the class it is first offered.
fn standing_height(content: &Content) -> Meters {
    let character = content.built::<GameSettings>().character.get(content);
    let preset = character.first_class().get(content).preset.get(content);
    preset.0.hitbox(content).0.height
}

/// Lets the character select area's soundscape be heard, as from where the camera looks.
fn hear(world: &mut World, content: &Content) {
    let Some(area) = character_select::area(content) else {
        return;
    };
    world.resource_mut::<Listener>().0 = Some(camera_target(world));
    let zones: Vec<_> = area::load(content, area)
        .soundscapes
        .iter()
        .map(|soundscape| soundscape.zone(|_| 1.0))
        .collect();
    let mut soundscape = world.resource_mut::<Soundscape>();
    if soundscape.0 != zones {
        soundscape.0 = zones;
    }
}
