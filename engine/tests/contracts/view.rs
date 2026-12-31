use std::collections::BTreeMap;
use std::iter;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_lock::{Mutex, MutexGuardArc};
use bevy::animation::AnimationPlugin;
use bevy::asset::AssetPlugin;
use bevy::asset::io::file::FileAssetReader;
use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, AssetSourceId, PathStream, Reader,
};
use bevy::ecs::system::RunSystemOnce;
use bevy::gltf::GltfPlugin;
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use bevy::transform::TransformPlugin;
use bevy::window::PrimaryWindow;
use bevy::world_serialization::WorldSerializationPlugin;
use engine::core::audio::playback::{Listener, PlaySfx, SfxDef, SfxId, SfxPlace};
use engine::core::content::gltf::{self, PLACEHOLDER_LIFT};
use engine::core::geometry::Capsule;
use engine::core::ground::{
    GroundHeight, GroundSize, HeightReads, Heightfield, LiquidSurface, Relief, SAMPLES_PER_METER,
};
use engine::core::math::{Pos, Rect, Rgb};
use engine::core::render::camera::{WorldCamera, ground_hit};
use engine::core::render::transition::WorldViewSystems;
use engine::core::render::world::body::{Body, BodyPlugin};
use engine::core::render::world::gpu::clearing::{BodySpan, Clearing, FollowedBody, FramedWhole};
use engine::core::render::world::gpu::cull::PropCullPlugin;
use engine::core::render::world::layers::JointLayersPlugin;
use engine::core::render::world::material::WorldMaterial;
use engine::core::render::world::paint::{BAKING_PAINTS, Paint, PaintLayer, Painter};
use engine::core::render::world::shine::{HeldPiece, Holds};
use engine::core::render::{
    Animator, CameraPreferences, CameraRig, GroundHeights, Orbit, RenderOrigin, Shot, capsule_hit,
    facing_rotation,
};
use engine::core::text::Typewriter;
use engine::core::time::UnixMillis;
use engine::core::units::{
    Degrees, MeterPos, Meters, MetersPerSec, PlaybackRate, Radians, Seconds, Storey,
};
use engine::core::vfx::standing::StandingVfx;
use engine::core::vfx::{VfxDef, VfxId};
use engine::core::work::{self, Work, WorkUnderWay};
use engine::systems::actor::Hitbox;
use engine::systems::actor::held::{HandsAtWork, Held, ToolInHand};
use engine::systems::actor::render::{self, Puppet, RenderActor};
use engine::systems::actor::skeleton::GestureName;
use engine::systems::actor::stance::HandIndex;
use engine::systems::actor::{
    Action, Actor, Aloft, Appearance, BodyDef, Hurt, Motion, Playing, Pose,
};
use engine::systems::area::scenery::ShowsProp;
use engine::systems::area::{self, AreaDef, AreaTag};
use engine::systems::area::{PropDef, PropId};
use engine::systems::identity::{self, GlobalId, Names};
use engine::systems::item::{Grip, ItemDef};
use engine::systems::mount::Riding;
use engine::systems::mount::render::{MountRenderPlugin, gear_places};
use engine::systems::movement::{Position, RenderPosition};
use engine::systems::player::session::MyCharacter;
use engine::systems::screen::ClientScreen;
use engine::systems::view::CameraFollowPlugin;
use engine::systems::visibility::Concealed;
use serde_json::json;
use testkit::{APEX, CLIP, Game, HEIGHTS, Map, RUN_PACE, WALK_PACE, path, png};

const SIZE: GroundSize = GroundSize {
    width: 32,
    height: 32,
};
const WINDOW: Vec2 = Vec2::new(1280.0, 720.0);

/// Where the views of these tests tell positions from: the ground's corner, as every world's
/// origin starts.
const ORIGIN: RenderOrigin = RenderOrigin::CORNER;

/// A hill four metres high in the middle of the ground, sloping down a metre every two.
fn hill() -> Heightfield {
    hill_among(HEIGHTS)
}

/// The hill on ground declared to span `heights`.
fn hill_among(heights: Relief) -> Heightfield {
    Heightfield::from_fn(SIZE, heights, |column, row| {
        let x = f64::from(column) / f64::from(SAMPLES_PER_METER);
        let y = f64::from(row) / f64::from(SAMPLES_PER_METER);
        let out = ((x - 16.0).powi(2) + (y - 16.0).powi(2)).sqrt();
        Meters((4.0 - out / 2.0).max(0.0))
    })
}

/// Ground that rises toward the south, a bump at every other sample.
fn rough_slope() -> Heightfield {
    let size = GroundSize {
        width: 64,
        height: 64,
    };
    Heightfield::from_fn(size, HEIGHTS, |column, row| {
        let south = f64::from(row) / f64::from(SAMPLES_PER_METER);
        let bump = if (column + row) % 2 == 0 { 0.15 } else { 0.0 };
        Meters(south * 0.15 + bump)
    })
}

#[test]
fn the_camera_eases_toward_a_turn_and_comes_to_rest_on_it_at_any_frame_rate() {
    let framing = testkit::look().camera;
    let turned = |frames: &[f32], preferences: &CameraPreferences| {
        let mut rig = CameraRig::new(framing);
        rig.turn(Degrees(90.0));
        rig.tilt(Degrees(-10.0));
        let mut yaws = Vec::new();
        for &frame in frames {
            rig.ease(Seconds(frame), preferences);
            yaws.push(rig.yaw().0);
        }
        (rig, yaws)
    };
    let smooth = CameraPreferences::default();
    let wanted = Degrees(90.0).radians().0;

    let (_, yaws) = turned(&[1.0 / 60.0; 30], &smooth);
    let steps: Vec<f32> = iter::once(yaws[0])
        .chain(yaws.windows(2).map(|pair| pair[1] - pair[0]))
        .collect();
    assert!(
        yaws[0] > 0.0 && yaws[0] < wanted / 2.0,
        "the camera sets off toward the turn rather than jumping onto it: {yaws:?}"
    );
    assert!(
        steps
            .windows(2)
            .all(|pair| pair[1] > 0.0 && pair[1] < pair[0]),
        "it keeps turning, slower as it nears: {steps:?}"
    );

    let (slow, _) = turned(&[1.0 / 30.0; 6], &smooth);
    let (fast, _) = turned(&[1.0 / 120.0; 24], &smooth);
    assert!(
        (slow.yaw().0 - fast.yaw().0).abs() < 1e-3
            && (slow.pitch().0 - fast.pitch().0).abs() < 1e-3,
        "a fifth of a second turns it alike at 30 and 120 frames a second: {:?} {:?}",
        (slow.yaw(), slow.pitch()),
        (fast.yaw(), fast.pitch())
    );

    let (rested, _) = turned(&[1.0 / 60.0; 600], &smooth);
    assert!(
        rested.settled() && rested.yaw().0 == wanted,
        "given time, it comes to rest on the turn: {:?}",
        rested.yaw()
    );

    let unsmoothed = CameraPreferences {
        turn_ease: Some(Seconds(0.0)),
        ..CameraPreferences::default()
    };
    let (at_once, _) = turned(&[1.0 / 60.0], &unsmoothed);
    assert!(
        at_once.yaw().0 == wanted,
        "a player who turns smoothing off has the turn at once: {:?}",
        at_once.yaw()
    );
}

/// A player put close by, as off a boat onto a pier, shows there at once, and the camera glides
/// after them from the first frame: on its way it looks no lower than where they floated and no
/// higher than where they stand, whatever ground lies under the liquid between. What clears out
/// of the camera's way clears round the player where they stand, not where the camera looks yet.
#[test]
fn the_camera_glides_after_a_player_put_ashore_without_looking_down_into_the_liquid() {
    let size = GroundSize {
        width: 32,
        height: 32,
    };
    let shore = 16.0;
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        let east = f64::from(column) / f64::from(SAMPLES_PER_METER);
        Meters(if east < shore { 2.0 } else { -5.0 })
    });
    heights.warm(size.bounds());
    let content = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .load();
    let field = testkit::Declared::declared::<AreaDef>(&content, "field").expect("a field");
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, CameraFollowPlugin))
        .insert_state(ClientScreen::Area)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
            1.0 / 60.0,
        )))
        .insert_resource(GroundHeights {
            heights,
            liquid: LiquidSurface::dry(size, HEIGHTS),
            stood: Default::default(),
            bounds: size.bounds(),
        })
        .insert_resource(CameraRig::new(testkit::look().camera))
        .insert_resource(content.clone())
        .init_resource::<CameraPreferences>()
        .init_resource::<Listener>();
    let afloat = Pos::new(22.0, 16.0);
    let pier = Pos::new(10.0, 16.0);
    let player = app
        .world_mut()
        .spawn((
            Position::at(afloat),
            RenderPosition(afloat, Storey::GROUND),
            AreaTag { area: field },
            Aloft(Meters(0.0)),
            Hitbox(Capsule {
                radius: Meters(0.35),
                height: Meters(1.8),
            }),
        ))
        .id();
    app.insert_resource(MyCharacter(Some(player)));
    for _ in 0..60 {
        app.update();
    }
    let looked_at = |app: &App| app.world().resource::<CameraRig>().target();
    let floated = looked_at(&app);

    let mut put = app.world_mut().entity_mut(player);
    let mut position = put.get_mut::<Position>().expect("a position");
    position.pos = pier;
    position.hops = position.hops.next();
    put.insert(RenderPosition(pier, Storey::GROUND))
        .remove::<Aloft>();
    app.update();
    let first = app
        .world()
        .resource::<FollowedBody>()
        .0
        .expect("the body the camera follows");
    assert!(
        (f64::from(first.foot.x) - pier.x).abs() < 1e-2
            && (f64::from(looked_at(&app).x) - pier.x).abs() > 1.0,
        "while the camera glides after them, what clears is round the player where they stand \
         already, not where the camera looks: {first:?}, looking at {}",
        looked_at(&app)
    );
    let glide: Vec<Vec3> = (0..120)
        .map(|_| {
            app.update();
            looked_at(&app)
        })
        .collect();
    let stands = *glide.last().expect("frames");
    let followed = app
        .world()
        .resource::<FollowedBody>()
        .0
        .expect("the body the camera follows");
    assert!(
        (f64::from(followed.foot.x) - pier.x).abs() < 1e-2
            && (followed.top - followed.foot).y > 1.7,
        "what clears is round the player where they stand on the pier: {followed:?}"
    );

    assert!(
        glide[0].x < floated.x && glide[0].x > stands.x,
        "the camera sets off toward the pier rather than cutting to it: from {floated} to {}",
        glide[0]
    );
    assert!(
        glide.windows(2).all(|pair| pair[1].x <= pair[0].x),
        "it keeps gliding toward the pier: {glide:?}"
    );
    assert!(
        glide
            .iter()
            .all(|at| at.y >= floated.y - 1e-3 && at.y <= stands.y + 1e-3),
        "it looks no lower than where the player floated, {}, nor higher than where they stand, \
         {}, on the way: {glide:?}",
        floated.y,
        stands.y
    );
    assert!(
        (f64::from(stands.x) - pier.x).abs() < 1e-2 && stands.y > floated.y,
        "given time, it looks at the player on the pier: {stands}"
    );

    app.world_mut().resource_mut::<CameraPreferences>().steady = true;
    let mut put = app.world_mut().entity_mut(player);
    let mut position = put.get_mut::<Position>().expect("a position");
    position.pos = afloat;
    position.hops = position.hops.next();
    put.insert((RenderPosition(afloat, Storey::GROUND), Aloft(Meters(0.0))));
    app.update();
    assert!(
        (f64::from(looked_at(&app).x) - afloat.x).abs() < 1e-2,
        "for a player who likes less motion it cuts there: {}",
        looked_at(&app)
    );
}

/// A shot is a place of the camera's own: it glides there and back without a jolt, and where the
/// player keeps it is the same after as before.
#[test]
fn a_camera_put_on_a_shot_glides_there_and_back_to_where_the_player_kept_it() {
    for (east, south) in [(10.0, 10.0), (1360.0, 7040.0), (52000.0, 97000.0)] {
        glides_onto_a_shot_and_back(Pos::new(east, south));
    }
}

fn glides_onto_a_shot_and_back(at: Pos<Meters>) {
    let smooth = CameraPreferences::default();
    let frame = Seconds(1.0 / 60.0);
    let mut rig = CameraRig::new(testkit::look().camera);
    rig.look_at(&ORIGIN, at, Meters(1.0));
    rig.turn(Degrees(40.0));
    for _ in 0..600 {
        rig.ease(frame, &smooth);
    }
    let kept = rig.transform();
    let shot = Shot {
        eye: ORIGIN.world_point(at, Meters(1.7)) + Vec3::new(2.0, 0.0, -2.0),
        target: ORIGIN.world_point(at, Meters(1.4)),
    };

    rig.stage(Some(shot));
    let mut left = vec![rig.eye().distance(shot.eye)];
    for _ in 0..120 {
        rig.ease(frame, &smooth);
        left.push(rig.eye().distance(shot.eye));
    }
    let steps: Vec<f32> = left.windows(2).map(|pair| pair[0] - pair[1]).collect();
    let fastest = steps
        .iter()
        .position(|step| *step == steps.iter().copied().fold(0.0, f32::max))
        .expect("a step");
    assert!(
        steps.iter().all(|step| *step >= 0.0) && fastest > 0 && fastest < steps.len() - 1,
        "at {at:?} it sets off gently, never passes the shot, and slows onto it: {steps:?}"
    );
    assert!(
        rig.settled() && rig.staged() && rig.transform() == shot.transform(),
        "at {at:?} two seconds are more than enough to be on the shot: {:?}",
        rig.transform()
    );
    assert_eq!(
        rig.kept().transform(),
        kept,
        "at {at:?} where the player keeps it stands as it was"
    );

    rig.stage(None);
    for _ in 0..120 {
        rig.ease(frame, &smooth);
    }
    assert!(
        rig.settled() && !rig.staged() && rig.transform() == kept,
        "at {at:?} off the shot it is back where the player kept it: {:?}",
        rig.transform()
    );
}

/// What stands between the camera and the one it follows clears away round them, whether the
/// player keeps the camera or it is staged on a shot that frames them off its middle, such as one
/// that shows them beside someone they talk to. The body followed is cleared of what fades before
/// any of it, foot to top, past as far as it reaches out; a body the camera frames whole, as
/// while its look is chosen, of everything before it.
#[test]
fn the_view_clears_round_the_one_the_camera_follows_on_a_shot_as_in_play() {
    let at = Pos::new(20.0, 30.0);
    let mut rig = CameraRig::new(testkit::look().camera);
    rig.look_at(&ORIGIN, at, Meters(1.0));
    let followed = ORIGIN.world_point(at, Meters(1.0));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, PropCullPlugin))
        .insert_resource(testkit::look())
        .insert_resource(rig);
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    app.world_mut().spawn(WorldCamera);
    let aimed = |app: &mut App| {
        app.update();
        app.world().resource::<Clearing>().0.expect("a clearing")
    };
    let cleared = |app: &mut App| aimed(app).target;

    assert_eq!(cleared(&mut app), followed, "in play");
    app.world_mut().resource_mut::<CameraRig>().cut_to(Shot {
        eye: followed + Vec3::new(4.0, 1.0, 4.0),
        target: followed + Vec3::new(1.5, 0.0, -1.5),
    });
    assert_eq!(
        cleared(&mut app),
        followed,
        "on a shot that frames them off its middle"
    );

    let foot = followed - Vec3::Y;
    let top = foot + Vec3::Y * 1.8;
    app.world_mut().resource_mut::<CameraRig>().cut_to(Shot {
        eye: followed + Vec3::new(2.0, 0.5, 2.0),
        target: followed,
    });
    let in_play = aimed(&mut app);
    let body = BodySpan {
        foot,
        top,
        girth: 0.35,
    };
    app.world_mut().insert_resource(FollowedBody(Some(body)));
    let body_followed = aimed(&mut app);
    assert_eq!(
        (
            body_followed.target - body_followed.span,
            body_followed.target + body_followed.span,
            body_followed.girth,
            body_followed.everything,
        ),
        (foot, top, 0.35, false),
        "the body followed is cleared of what fades before any of it, foot to top, past its girth"
    );
    app.world_mut().insert_resource(FramedWhole(Some(body)));
    let framed = aimed(&mut app);
    assert!(
        framed.everything && !in_play.everything,
        "everything before the subject clears only while a body is framed whole"
    );
    assert_eq!(
        (framed.target - framed.span, framed.target + framed.span),
        (foot, top),
        "the body framed whole is cleared foot to top"
    );
}

/// The camera never stands under the ground. Where the ground rises between it and what it looks
/// at, it tilts further down at once, until its line of sight passes over; over level ground it
/// stands just as it was asked; and once the ground is out of its way it settles back as asked.
/// Over rough ground it glides: it keeps over the ground without following every bump of it.
#[test]
fn the_camera_tilts_over_ground_that_would_stand_in_its_sight() {
    let heights = hill();
    let preferences = &CameraPreferences::default();
    let beside = Pos::new(16.0, 6.0);
    let over = |from: Vec3, to: Vec3| (1..=200).map(move |step| from.lerp(to, step as f32 / 200.0));
    let cleared = |from: Vec3, to: Vec3| {
        over(from, to).all(|point| {
            f64::from(point.y)
                > heights
                    .whole(testkit::off())
                    .height_at(ORIGIN.ground_pos(point))
                    .0
        })
    };
    let level = |from: Vec3, to: Vec3| {
        over(from, to).all(|point| {
            heights
                .whole(testkit::off())
                .height_at(ORIGIN.ground_pos(point))
                .0
                == 0.0
        })
    };
    let asked_of = |at: Pos<Meters>, turned: f32, zoomed_out: bool| {
        let mut rig = CameraRig::new(testkit::look().camera);
        rig.look_at(
            &ORIGIN,
            at,
            heights.whole(testkit::off()).height_at(at) + Meters(1.0),
        );
        rig.turn(Degrees(turned));
        rig.tilt(Degrees(-90.0));
        if zoomed_out {
            rig.zoom_out();
        }
        rig.ease(Seconds(60.0), preferences);
        rig
    };
    let open = Pos::new(4.0, 4.0);
    let away = 225.0;
    let (mut tilted, mut kept) = (0, 0);
    for turned in (0..360).step_by(15).map(|turned| turned as f32) {
        for zoomed_out in [false, true] {
            let mut rig = asked_of(beside, turned, zoomed_out);
            let asked = rig.eye();
            rig.stand_over(
                heights.whole(testkit::off()),
                &ORIGIN,
                Seconds(1.0 / 60.0),
                preferences,
            );
            let eye = rig.eye();
            assert!(
                cleared(rig.target(), eye),
                "turned {turned}°, the line of sight from {eye} passes over the ground"
            );
            if level(rig.target(), asked) {
                assert_eq!(
                    eye, asked,
                    "turned {turned}°, level ground leaves the camera be"
                );
                kept += 1;
            } else if !cleared(rig.target(), asked) {
                assert!(
                    eye.y > asked.y,
                    "turned {turned}°, the camera tilts up over the hill: {eye} from {asked}"
                );
                tilted += 1;
            }

            rig.look_at(
                &ORIGIN,
                open,
                heights.whole(testkit::off()).height_at(open) + Meters(1.0),
            );
            rig.turn(Degrees(away - turned));
            rig.ease(Seconds(60.0), preferences);
            rig.stand_over(
                heights.whole(testkit::off()),
                &ORIGIN,
                Seconds(60.0),
                preferences,
            );
            let asked = asked_of(open, away, zoomed_out).eye();
            assert!(
                rig.eye().abs_diff_eq(asked, 1e-3),
                "away from the hill, the camera settles back as asked: {} for {asked}",
                rig.eye()
            );
        }
    }
    assert!(
        tilted > 0 && kept > 0,
        "the hill stands in the camera's sight from some sides only: {tilted} tilted, {kept} kept"
    );

    let rough = rough_slope();
    let framing = testkit::look().camera;
    let frame = Seconds(1.0 / 60.0);
    let mut rig = CameraRig::new(framing);
    rig.tilt(Degrees(-90.0));
    rig.ease(Seconds(60.0), preferences);
    let (mut glided, mut followed) = (Vec::new(), Vec::new());
    for step in 0..240 {
        let at = Pos::new(
            32.0,
            24.0 - RUN_PACE.0.0 * f64::from(frame.0) * f64::from(step),
        );
        let height = rough.whole(testkit::off()).height_at(at) + Meters(1.0);
        rig.look_at(&ORIGIN, at, height);
        rig.stand_over(rough.whole(testkit::off()), &ORIGIN, frame, preferences);
        let eye = rig.eye();
        assert!(
            over(rig.target(), eye).all(|point| f64::from(point.y)
                > rough
                    .whole(testkit::off())
                    .height_at(ORIGIN.ground_pos(point))
                    .0),
            "walking rough ground, the line of sight from {eye} passes over it"
        );
        glided.push(rig.pitch().0);
        let following = Orbit {
            target: ORIGIN.world_point(at, height),
            yaw: Radians(0.0),
            pitch: framing.lowest_pitch.radians(),
            distance: framing.zooms.middle,
        };
        let held = following.least_pitch_over(rough.whole(testkit::off()), &ORIGIN, Meters(1.0));
        followed.push(following.pitch.0.max(held.0));
    }
    let roughest = |pitches: &[f32]| {
        pitches[60..]
            .windows(3)
            .map(|trio| (trio[2] - 2.0 * trio[1] + trio[0]).abs())
            .fold(0.0, f32::max)
    };
    assert!(
        followed
            .iter()
            .any(|pitch| *pitch > framing.lowest_pitch.radians().0)
            && roughest(&glided) < roughest(&followed) / 4.0,
        "the camera glides over bumps a camera held to the ground would be shaken by: {} for {}",
        roughest(&glided),
        roughest(&followed)
    );
}

#[test]
fn the_pointer_ray_lands_where_the_ground_shows() {
    let heights = hill();
    let bounds = SIZE.bounds();
    let spots = [
        (Pos::new(16.0, 16.0), "the top of the hill"),
        (Pos::new(12.0, 19.0), "the slope"),
        (Pos::new(3.0, 3.0), "the flat"),
    ];
    for (turned, tilted) in [(0.0, -25.0), (45.0, 0.0), (135.0, 15.0), (270.0, -10.0)] {
        let mut rig = CameraRig::new(testkit::look().camera);
        rig.look_at(&ORIGIN, Pos::new(14.0, 14.0), Meters(1.0));
        rig.turn(Degrees(turned));
        rig.tilt(Degrees(tilted));
        rig.ease(Seconds(60.0), &CameraPreferences::default());
        let view = rig.view(WINDOW);
        for (at, name) in spots {
            let shown = view
                .project(ORIGIN.world_point(at, heights.whole(testkit::off()).height_at(at)))
                .unwrap_or_else(|| {
                    panic!("{name} is in view with the camera turned {turned}° tilted {tilted}°")
                });
            let landed = ground_hit(
                heights.whole(testkit::off()),
                bounds,
                ORIGIN.ray(view.ray(shown)),
            )
            .unwrap_or_else(|| {
                panic!("the ray through {name} lands, turned {turned}° tilted {tilted}°")
            });
            assert!(
                landed.distance(at) < Meters(0.05),
                "pointing at {name} turned {turned}° landed {landed:?}, not {at:?}"
            );
        }
    }

    // An area may declare room for peaks far above the ground a view looks at, and a view may
    // stand far off, as one drawn back over a whole area does.
    let lowland = hill_among(Relief {
        lowest: Meters(-20.0),
        highest: Meters(500.0),
        detail: 0,
        roughness: 0,
    });
    for (at, name) in spots {
        let ground = ORIGIN.world_point(at, lowland.whole(testkit::off()).height_at(at));
        let eye = ground + Vec3::new(60.0, 2400.0, 40.0);
        let ray = Ray3d::new(eye, Dir3::new(ground - eye).expect("a heading"));
        let landed = ground_hit(lowland.whole(testkit::off()), bounds, ORIGIN.ray(ray))
            .unwrap_or_else(|| panic!("the ray from far above {name} lands"));
        assert!(
            landed.distance(at) < Meters(0.05),
            "pointing at {name} from far above landed {landed:?}, not {at:?}"
        );
    }
}

#[test]
fn pointing_at_the_ground_meets_it_where_a_fine_march_does() {
    // Three tiles by two of rolling ground, read from its files as play reads it.
    let size = GroundSize {
        width: 600,
        height: 300,
    };
    let rolling = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        let x = f64::from(column) / f64::from(SAMPLES_PER_METER);
        let y = f64::from(row) / f64::from(SAMPLES_PER_METER);
        Meters(4.0 * (x / 23.0).sin() * (y / 17.0).cos() + 2.5 * ((x + y) / 9.0).sin() + 3.0)
    });
    let game = Game::new()
        .area("rolling", &Map::open(600, 300), json!([]))
        .ground("rolling", &rolling);
    let content = game.hero("rolling", 1.0, 1.0).load_to_play();
    let rolling = content
        .by_path::<area::AreaDef>(&path("area", "rolling"))
        .expect("the area loads");
    let mut heights = area::load(&content, rolling).heights.clone();
    let bounds = size.bounds().inflate(2.0, 2.0);
    let mound: Pos<Meters> = Pos::new(300.0, 100.0);
    let pit: Pos<Meters> = Pos::new(380.0, 60.0);

    let mut rays = Vec::new();
    for x in [-10.0, 255.5, 400.0, 511.5] {
        for z in [150.0, 255.5] {
            let eye = Vec3::new(x, 40.0, z);
            for yaw in (0..4).map(|step| step as f32 * 90.0 + 10.0) {
                for pitch in [-15.0f32, -70.0] {
                    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
                    let heading = Vec3::new(
                        yaw.cos() * pitch.cos(),
                        pitch.sin(),
                        yaw.sin() * pitch.cos(),
                    );
                    rays.push(Ray3d::new(eye, Dir3::new(heading).expect("a heading")));
                }
            }
        }
    }
    for (at, height) in [(mound, 13.0), (pit, -5.0)] {
        for side in 0..6 {
            let side = side as f32 * 1.05;
            let target = ORIGIN.world_point(at, Meters(height));
            let eye =
                target + Vec3::new(30.0 * side.cos(), 30.0 - height as f32, 30.0 * side.sin());
            let aim = target - eye;
            rays.push(Ray3d::new(eye, Dir3::new(aim).expect("a heading")));
        }
    }

    let agree_reading = |heights: HeightReads<'_>, held: &str| {
        for ray in &rays {
            let found = ground_hit(heights, bounds, ORIGIN.ray(*ray));
            let marched = marched(heights, bounds, *ray);
            match (found, marched) {
                (Some(found), Some(marched)) => assert!(
                    found.distance(marched) < Meters(0.01),
                    "{held}: the ray from {:?} heading {:?} meets the ground at {found:?}, a \
                     fine march at {marched:?}",
                    ray.origin,
                    ray.direction
                ),
                (found, marched) => assert_eq!(
                    found, marched,
                    "{held}: the ray from {:?} heading {:?}",
                    ray.origin, ray.direction
                ),
            }
        }
    };
    let agree = |heights: &Heightfield, held: &str| {
        agree_reading(heights.whole(testkit::off()), held);
    };
    agree(&heights, "the ground as its files say it");

    let samples = |at: Pos<Meters>| {
        let column = ((at.x + 0.5) * f64::from(SAMPLES_PER_METER)) as u32;
        let row = ((at.y + 0.5) * f64::from(SAMPLES_PER_METER)) as u32;
        (column - 12..column + 12)
            .flat_map(move |column| (row - 12..row + 12).map(move |row| (column, row)))
    };
    for (column, row) in samples(mound) {
        heights.set_sample(column, row, Meters(13.0));
    }
    for (column, row) in samples(pit) {
        heights.set_sample(column, row, Meters(-5.0));
    }
    agree(&heights, "a mound raised and a pit dug");

    let made_size = GroundSize {
        width: 16384,
        height: 16384,
    };
    let mut made = Heightfield::new(
        made_size,
        Relief {
            detail: 300,
            roughness: 200,
            ..HEIGHTS
        },
    );
    made.put_level(5, |_, _| Some(GroundHeight::of(Meters(3.0))));
    agree_reading(
        made.at_hand(),
        "ground of which memory holds the coarse level alone",
    );
    made.whole(testkit::off()).height_at(mound);
    agree_reading(
        made.at_hand(),
        "ground of which memory holds more in one place",
    );
    agree(&made, "rough ground made finer from a flat coarse level");
}

/// Where a ray first comes down to the ground, marched a couple of centimetres at a time and the
/// crossing then halved down to nothing; none once it has passed under the lowest ground there is.
fn marched(heights: HeightReads<'_>, bounds: Rect<Meters>, ray: Ray3d) -> Option<Pos<Meters>> {
    const STEP: f32 = 0.02;
    let under = |t: f32| {
        let point = ray.get_point(t);
        let at = ORIGIN.ground_pos(point);
        bounds.contains(at) && f64::from(point.y) <= heights.height_at(at).0
    };
    let mut t = 0.0;
    while t < 400.0 {
        if f64::from(ray.get_point(t + STEP).y) < heights.grid().relief().lowest.0 {
            return None;
        }
        if under(t + STEP) {
            let (mut above, mut below) = (t, t + STEP);
            for _ in 0..24 {
                let middle = (above + below) / 2.0;
                if under(middle) {
                    below = middle;
                } else {
                    above = middle;
                }
            }
            return Some(ORIGIN.ground_pos(ray.get_point(below)));
        }
        t += STEP;
    }
    None
}

#[test]
fn pointing_at_a_body_where_it_shows_picks_it() {
    const RADIUS: f32 = 0.4;
    const HEIGHT: f32 = 2.3;
    let heights = hill();
    let at = Pos::new(12.0, 19.0);
    let foot = ORIGIN.world_point(at, heights.whole(testkit::off()).height_at(at));
    for zoomed in 0..3 {
        let mut rig = CameraRig::new(testkit::look().camera);
        rig.look_at(&ORIGIN, Pos::new(14.0, 14.0), Meters(1.0));
        for _ in 0..zoomed {
            rig.zoom_in();
        }
        let view = rig.view(WINDOW);
        for (height, part) in [(0.0, "feet"), (HEIGHT / 2.0, "middle"), (HEIGHT, "head")] {
            let shown = view
                .project(foot + Vec3::Y * height)
                .unwrap_or_else(|| panic!("the body's {part} show at zoom {zoomed}"));
            assert!(
                capsule_hit(view.ray(shown), foot, RADIUS, HEIGHT).is_some(),
                "pointing at the body's {part} at zoom {zoomed} picks it"
            );
        }
        let beside = view
            .project(foot + Vec3::X * (RADIUS * 3.0))
            .expect("the ground beside the body shows");
        assert!(
            capsule_hit(view.ray(beside), foot, RADIUS, HEIGHT).is_none(),
            "pointing a metre beside the body at zoom {zoomed} misses it"
        );
    }
}

#[test]
fn a_model_fronts_the_way_its_actor_faces() {
    let front = Vec3::Z;
    for (toward, heading) in [
        ("east", Pos::new(1.0, 0.0)),
        ("south", Pos::new(0.0, 1.0)),
        ("north-west", Pos::new(-1.0, -1.0)),
    ] {
        let facing = Radians::of(heading - Pos::new(0.0, 0.0));
        let turned = facing_rotation(facing) * front;
        let wanted = ORIGIN.world_point(heading, Meters(0.0)).normalize();
        assert!(
            turned.abs_diff_eq(wanted, 1e-5),
            "facing {toward} turns the front to {turned}, not {wanted}"
        );
    }
}

#[test]
fn a_body_wears_the_paint_its_pieces_bake_from_the_games_images() {
    const CLOTH: [u8; 3] = [200, 30, 40];
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .pieces("hero", "torso", &["shirt"])
        .edit("body", "hero", |body| {
            body["wears"] = json!(["shirt"]);
            body["texture"] = json!("pieces/base.png");
            body["paints"] = json!({ "cloth": { "colour": CLOTH, "mask": "pieces/mask.png" } });
        })
        .asset("pieces/base.png", png(4, 4))
        .asset("pieces/mask.png", testkit::plain_png(4, 4, [255; 4]));
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    app.insert_resource(testkit::look());
    spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");

    let worn = |app: &App| {
        app.world()
            .resource::<Assets<Image>>()
            .iter()
            .any(|(_, image)| {
                image.data.as_ref().is_some_and(|pixels| {
                    pixels.len() == 4 * 4 * 4
                        && pixels
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .all(|pixel| pixel[..3] == CLOTH)
                })
            })
    };
    testkit::until(&mut app, |app| worn(app));
    assert!(worn(&app), "the body's texture is painted in its cloth");
}

/// However many paints are asked for at once, no more are baked than threads can bake until those
/// baked are taken in, so what waits to be uploaded stays few; and every one is baked in the end.
#[test]
fn paints_are_baked_no_faster_than_they_are_taken_in() {
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .asset("pieces/base.png", png(4, 4))
        .asset("pieces/mask.png", testkit::plain_png(4, 4, [255; 4]));
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, _) = viewer(game, folder.path());
    app.insert_resource(testkit::look());
    let (at_once, waiting) = (work::threads(), 8);
    let paints: Vec<Paint> = (0..at_once + waiting)
        .map(|shade| Paint {
            base: "pieces/base.png".to_owned(),
            layers: vec![PaintLayer {
                mask: "pieces/mask.png".to_owned(),
                colour: Rgb([shade as u8, 0, 0]),
                metal: false,
            }],
        })
        .collect();
    let painted = |app: &mut App| {
        let asked = paints.clone();
        let count = move |mut painter: Painter| {
            let textures = asked.iter().map(|paint| painter.texture(paint));
            textures.flatten().count()
        };
        app.world_mut().run_system_once(count).expect("painted")
    };
    let unbaked = |app: &mut App| {
        app.world_mut().run_schedule(Last);
        let under_way = &app.world().resource::<WorkUnderWay>().0;
        let mut baking = under_way
            .iter()
            .filter(|working| std::ptr::eq(working.kind, &BAKING_PAINTS));
        baking.next().map_or(0, |working| working.count as usize)
    };

    assert_eq!(painted(&mut app), 0, "none is baked as it is asked for");
    while unbaked(&mut app) > waiting {
        std::thread::yield_now();
    }
    let work = app.world().resource::<Work>().clone();
    for _ in 0..waiting {
        work.spawn(&BAKING_PAINTS, async {}).wait();
    }
    assert_eq!(unbaked(&mut app), waiting, "the rest wait to be taken in");
    testkit::until(&mut app, |app| painted(app) == paints.len());
}

#[test]
fn a_held_prop_hangs_from_its_hand_and_leaves_with_it() {
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .sword()
        .stance("bow", "both_hands_off")
        .equipment("bow", json!({ "stance": path("stances", "bow") }));
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    let sword = testkit::Declared::declared::<ItemDef>(&content, "sword").expect("a sword");
    let bow = testkit::Declared::declared::<ItemDef>(&content, "bow").expect("a bow");
    let body = spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut().entity_mut(body).insert(Held {
        hands: BTreeMap::from([(HandIndex::MAIN, sword)]),
    });
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");
    testkit::until(&mut app, |app| joint(app, "hand.r").is_some());
    app.world_mut()
        .run_system_cached(render::hang)
        .expect("hung");

    let hand = joint(&mut app, "hand.r").expect("the rig stands");
    assert_eq!(
        props(&mut app),
        vec![(hand, sword)],
        "the sword hangs from the right hand"
    );

    app.world_mut().entity_mut(body).insert(Held {
        hands: BTreeMap::from([(HandIndex::MAIN, bow), (HandIndex::OFF, bow)]),
    });
    app.world_mut()
        .run_system_cached(render::hang)
        .expect("hung");
    let left = joint(&mut app, "hand.l").expect("the rig stands");
    assert_eq!(
        props(&mut app),
        vec![(left, bow)],
        "a two-hander held in the last of its hands hangs from it alone"
    );

    app.world_mut().entity_mut(body).insert(Held {
        hands: BTreeMap::from([(HandIndex::MAIN, sword), (HandIndex::OFF, sword)]),
    });
    app.world_mut()
        .run_system_cached(render::hang)
        .expect("hung");
    let mut both = props(&mut app);
    both.sort();
    let mut wanted = vec![(hand, sword), (left, sword)];
    wanted.sort();
    assert_eq!(both, wanted, "a one-hander in each hand hangs from each");

    app.world_mut().entity_mut(body).insert(Held::default());
    app.world_mut()
        .run_system_cached(render::hang)
        .expect("hung");
    assert_eq!(props(&mut app), Vec::new(), "the empty hand holds nothing");
}

#[test]
fn a_rider_lays_what_they_hold_on_their_mount_and_keeps_the_tool_they_work_with_in_hand() {
    let game = boat_game();
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer_with(game, folder.path(), |app| {
        app.add_plugins((StatesPlugin, MountRenderPlugin))
            .insert_state(ClientScreen::Area);
    });
    let sword = testkit::Declared::declared::<ItemDef>(&content, "sword").expect("a sword");
    let rod = testkit::Declared::declared::<PropDef>(&content, "rod").expect("a rod");
    let boat = testkit::Declared::declared::<BodyDef>(&content, "boat").expect("a boat");
    let rider = spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut().entity_mut(rider).insert((
        Riding { mount: boat },
        Held {
            hands: BTreeMap::from([(HandIndex::MAIN, sword)]),
        },
    ));
    let mut steed = None;
    testkit::until(&mut app, |app| {
        app.world_mut()
            .run_system_cached(render::dress)
            .expect("dressed");
        steed = gear_places(app.world_mut(), rider).map(|places| places.steed);
        steed.is_some() && joint_of(app, rider, "hand.r").is_some()
    });
    let steed = steed.expect("the boat stands under its rider");
    let hand = joint_of(&mut app, rider, "hand.r").expect("the rider's rig stands");
    let gear = joint_of(&mut app, steed, "hand.l").expect("the boat's rig stands");
    let sword_look = sword
        .get(&content)
        .look(&content)
        .expect("the sword's look");
    let hung_as = |app: &mut App| {
        app.world_mut()
            .run_system_cached(render::hang)
            .expect("hung");
        shown_props(app)
    };

    assert_eq!(
        hung_as(&mut app),
        vec![(gear, sword_look)],
        "the rider's sword lies in the boat's gear place"
    );
    assert_eq!(
        held_by(&mut app, rider),
        vec![sword_look],
        "the sword on the boat is still what the rider holds, and none of the boat's own"
    );
    assert!(held_by(&mut app, steed).is_empty());
    let at_work = ToolInHand {
        prop: rod,
        grip: Grip::default(),
    };
    app.world_mut().entity_mut(rider).insert(HandsAtWork {
        tool: Some(at_work),
    });
    assert_eq!(
        hung_as(&mut app),
        vec![(hand, rod)],
        "the rod the rider works with stays in their hand, and the sword is put away"
    );
    app.world_mut().entity_mut(rider).remove::<HandsAtWork>();
    assert_eq!(
        hung_as(&mut app),
        vec![(gear, sword_look)],
        "the work done, the sword lies in the boat again"
    );
    let fishing_rod =
        testkit::Declared::declared::<ItemDef>(&content, "fishing_rod").expect("a fishing rod");
    app.world_mut().entity_mut(rider).insert(Held {
        hands: BTreeMap::from([(HandIndex::MAIN, fishing_rod)]),
    });
    assert_eq!(
        hung_as(&mut app),
        vec![(
            hand,
            fishing_rod
                .get(&content)
                .look(&content)
                .expect("the rod's look")
        )],
        "a rod from the tool slot, shown while the rider fishes with it, stays in their hand"
    );
}

#[test]
fn a_mount_carries_its_riders_things_in_every_hand_it_has_in_those_named_or_in_none() {
    let cases = [
        (
            "a mount naming no hands",
            None,
            vec!["hand.l", "hand.r"],
            vec![],
        ),
        (
            "naming one, which takes what the rider's first hand holds",
            Some(json!(["left"])),
            vec!["hand.l"],
            vec!["hand.l"],
        ),
        (
            "naming none",
            Some(json!([])),
            vec![],
            vec!["hand.l", "hand.r"],
        ),
    ];
    for (case, gear, on_the_mount, in_hand) in cases {
        let game = boat_game().edit("body", "boat", |boat| match gear {
            Some(gear) => boat["ridden"]["gear"] = gear,
            None => {
                let ridden = boat["ridden"].as_object_mut().expect("ridden");
                ridden.remove("gear");
            }
        });
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (mut app, content) = viewer_with(game, folder.path(), |app| {
            app.add_plugins((StatesPlugin, MountRenderPlugin))
                .insert_state(ClientScreen::Area);
        });
        let sword = testkit::Declared::declared::<ItemDef>(&content, "sword").expect("a sword");
        let boat = testkit::Declared::declared::<BodyDef>(&content, "boat").expect("a boat");
        let rider = spawn_hero(&mut app, &content, Action::Idle);
        app.world_mut().entity_mut(rider).insert((
            Riding { mount: boat },
            Held {
                hands: BTreeMap::from([(HandIndex::MAIN, sword), (HandIndex::OFF, sword)]),
            },
        ));
        let mut steed = None;
        testkit::until(&mut app, |app| {
            app.world_mut()
                .run_system_cached(render::dress)
                .expect("dressed");
            let mut bodies = app
                .world_mut()
                .query_filtered::<Entity, (With<Appearance>, With<Puppet>)>();
            steed = bodies.iter(app.world()).find(|body| *body != rider);
            steed.is_some_and(|steed| joint_of(app, steed, "hand.l").is_some())
                && joint_of(app, rider, "hand.r").is_some()
        });
        let steed = steed.expect("the boat stands under its rider");
        app.world_mut()
            .run_system_cached(render::hang)
            .expect("hung");
        let world = app.world_mut();
        let mut hung: Vec<Entity> = world
            .query_filtered::<&ChildOf, With<HeldPiece>>()
            .iter(world)
            .map(ChildOf::parent)
            .collect();
        let mut wanted: Vec<Entity> = [(steed, on_the_mount), (rider, in_hand)]
            .into_iter()
            .flat_map(|(body, hands)| hands.into_iter().map(move |hand| (body, hand)))
            .map(|(body, hand)| joint_of(&mut app, body, hand).expect("a hand"))
            .collect();
        hung.sort();
        wanted.sort();
        assert_eq!(hung, wanted, "{case}");
    }
}

/// The frame a rider mounts, their mount stands under them drawn whole, and they sit on its seat
/// as it is posed that frame; the frame they step off, it is gone.
#[test]
fn a_rider_mounts_onto_a_mount_drawn_whole_in_its_seat_and_leaves_it_at_once() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer_with(boat_game(), folder.path(), |app| {
        app.add_plugins((TransformPlugin, StatesPlugin, MountRenderPlugin))
            .insert_state(ClientScreen::Area)
            .add_systems(
                Update,
                (render::dress, render::pose)
                    .chain()
                    .in_set(WorldViewSystems),
            );
    });
    let boat = testkit::Declared::declared::<BodyDef>(&content, "boat").expect("a boat");
    let rider = spawn_hero(&mut app, &content, Action::Idle);
    for _ in 0..LOADING_FRAMES {
        app.update();
        let world = app.world_mut();
        let ready = world
            .query::<(&Appearance, &Body)>()
            .iter(world)
            .any(|(shown, body)| shown.body == boat && body.drawn());
        if ready && joint_of(&mut app, rider, "hand.r").is_some() {
            break;
        }
    }

    app.world_mut()
        .entity_mut(rider)
        .insert(Riding { mount: boat });
    app.update();
    let steed = gear_places(app.world_mut(), rider)
        .expect("the boat stands under its rider")
        .steed;
    assert!(
        app.world().get::<Body>(steed).is_some_and(Body::drawn),
        "the boat is drawn whole the frame its rider mounts"
    );
    let seat = joint_of(&mut app, steed, "body").expect("the boat's seat");
    let placed = |entity: Entity| {
        app.world()
            .get::<GlobalTransform>(entity)
            .expect("placed")
            .translation()
    };
    let off = placed(rider).distance(placed(seat));
    assert!(
        off < 1e-3,
        "the rider sits on the boat's seat the frame they mount, not {off} m off it"
    );

    app.world_mut().entity_mut(rider).remove::<Riding>();
    app.update();
    assert!(
        app.world().get_entity(steed).is_err(),
        "the boat is gone the frame its rider steps off"
    );
}

#[test]
fn a_body_moves_by_the_clip_it_plays_for_what_it_does() {
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0);
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");

    let held = testkit::rig().nodes[1].rest.translation.y + PLACEHOLDER_LIFT.0 as f32;
    let mut shown = None;
    testkit::until(&mut app, |app| {
        app.world_mut()
            .run_system_cached(render::pose)
            .expect("posed");
        shown = joint(app, "body").and_then(|body| {
            app.world()
                .get::<Transform>(body)
                .map(|at| at.translation.y)
        });
        shown.is_some_and(|y| (y - held).abs() < 1e-3)
    });
    assert_eq!(
        shown.map(|y| (y * 1000.0).round() / 1000.0),
        Some(held),
        "the body stands where its idle clip, cut from its model, holds it"
    );
}

#[test]
fn a_body_holding_an_item_closes_its_hand_as_the_clasp_poses_it_and_carries_it_as_its_stance_does()
{
    let closed = Quat::from_rotation_z(1.0);
    let raised = Quat::from_rotation_x(0.8);
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .sword()
        .stance("wand", "main_hand")
        .equipment("wand", json!({ "stance": path("stances", "wand") }))
        .edit("body", "hero", |hero| {
            hero["hands"][0]["clasp"] = json!({ "as": "clasp", "fingers": ["finger.r"] });
            hero["carries"] = json!([{ "in": "sword", "from": "hand.l", "as": "carry" }]);
            hero["eases"] = json!({ "carry": 0.05 });
        })
        .pose("hero", "clasp", &[("finger.r", closed)])
        .pose("hero", "carry", &[("hand.l", raised)]);
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    let sword = testkit::Declared::declared::<ItemDef>(&content, "sword").expect("a sword");
    let wand = testkit::Declared::declared::<ItemDef>(&content, "wand").expect("a wand");
    let body = spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");
    testkit::until(&mut app, |app| joint(app, "finger.r").is_some());
    let finger = joint(&mut app, "finger.r").expect("the rig stands");
    let arm = joint(&mut app, "hand.l").expect("the rig stands");
    let held_as = |app: &mut App, held: Held, fingers: Quat, carried: Quat| {
        app.world_mut().entity_mut(body).insert(held);
        app.world_mut()
            .run_system_cached(render::hang)
            .expect("hung");
        let mut shown = (Quat::IDENTITY, Quat::IDENTITY);
        testkit::until(app, |app| {
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            let turn = |joint| {
                app.world()
                    .get::<Transform>(joint)
                    .map(|at| at.rotation)
                    .expect("a joint")
            };
            shown = (turn(finger), turn(arm));
            shown.0.angle_between(fingers) < 0.01 && shown.1.angle_between(carried) < 0.01
        });
        shown
    };
    let holding = |item| Held {
        hands: BTreeMap::from([(HandIndex::MAIN, item)]),
    };

    let (fingers, carried) = held_as(&mut app, holding(sword), closed, raised);
    assert!(
        fingers.angle_between(closed) < 0.01,
        "holding a sword, the finger closes as the clasp poses it: {fingers:?}"
    );
    assert!(
        carried.angle_between(raised) < 0.01,
        "in the sword's stance, the arm is held as the stance's carry poses it: {carried:?}"
    );
    let (fingers, carried) = held_as(&mut app, holding(wand), closed, Quat::IDENTITY);
    assert!(
        fingers.angle_between(closed) < 0.01,
        "holding a wand, the finger stays closed: {fingers:?}"
    );
    assert!(
        carried.angle_between(Quat::IDENTITY) < 0.01,
        "in another stance, the arm plays its clip alone: {carried:?}"
    );
    let (fingers, carried) = held_as(&mut app, Held::default(), Quat::IDENTITY, Quat::IDENTITY);
    assert!(
        fingers.angle_between(Quat::IDENTITY) < 0.01,
        "the empty hand opens again: {fingers:?}"
    );
    assert!(
        carried.angle_between(Quat::IDENTITY) < 0.01,
        "with nothing held, the arm plays its clip alone: {carried:?}"
    );
}

/// A snake that comes into view lies as its idle clip coils it, though the clip is ready only after
/// the snake stands: the tail that follows its body begins from the clip, not from its rig at rest.
#[test]
fn a_tail_that_follows_its_body_lies_as_the_clip_it_stands_in_coils_it() {
    const TAIL: [&str; 4] = ["tail.1", "tail.2", "tail.3", "tail.4"];
    let mut tree = testkit::rig();
    for name in TAIL {
        let mut joint = tree.nodes[1].clone();
        joint.name = name.to_owned();
        joint.parent = Some(if name == TAIL[0] {
            1
        } else {
            tree.nodes.len() - 1
        });
        joint.rest.translation = Vec3::new(0.0, 0.0, -0.2);
        tree.nodes.push(joint);
    }
    let coiled = Quat::from_rotation_y(0.8);
    let coils = TAIL.map(|name| (name, coiled));
    let joints: BTreeMap<&str, &str> = (tree.nodes.iter())
        .map(|joint| (joint.name.as_str(), joint.name.as_str()))
        .collect();
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .edit("body", "hero", |hero| {
            hero["springs"] = json!([{ "from": [TAIL[0]], "follow": true }]);
            hero["retarget"] = json!([{ "clips": ["coil.glb"], "joints": joints }]);
        })
        .plays("hero", json!({ "idle": "coil" }))
        .asset("coil.glb", testkit::pose_glb(&tree, "coil", &coils))
        .part(
            "body",
            "hero",
            ".glb",
            gltf::sign(&testkit::skin_glb(&tree, &testkit::body_clips())).expect("a model"),
        );
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content, held_back) = viewer_holding_back("coil.glb", game, folder.path());
    spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");
    let [root, tip] = ["body", TAIL[3]].map(|name| joint(&mut app, name).expect("the rig stands"));
    let step = |app: &mut App| {
        app.world_mut()
            .run_system_cached(render::pose)
            .expect("posed");
        app.update();
        let tip = app.world().get::<Transform>(tip).expect("a joint");
        tip.rotation.angle_between(coiled) < 0.01
    };
    for _ in 0..3 {
        assert!(
            !step(&mut app),
            "it stands uncoiled until its clip is there"
        );
    }
    drop(held_back);
    testkit::until(&mut app, step);
    for _ in 0..10 {
        step(&mut app);
    }
    let lies = placed_under(app.world(), tip, root).expect("a joint under it");
    let lies = lies.w_axis.truncate();
    let bone = Vec3::new(0.0, 0.0, -0.2);
    let coil = bone + coiled * (bone + coiled * (bone + coiled * bone));
    assert!(
        lies.abs_diff_eq(coil, 0.01),
        "the tail's tip lies at {coil} off the body, as the clip coils it, not at {lies}"
    );
}

#[test]
fn a_prop_strapped_to_the_arm_turns_with_the_arm_and_the_hand_holding_it_as_its_strap_poses_it() {
    let bent = Quat::from_rotation_z(0.9);
    let strapped = Quat::from_rotation_x(0.4);
    let raised = Quat::from_rotation_y(0.7);
    let rig = testkit::rig();
    let cases = [
        (
            "a hand without a strap",
            json!({ "name": "right", "at": { "joint": "hand.r" } }),
            None,
            vec![("hand.r", bent)],
        ),
        (
            "a hand right under its arm",
            json!({
                "name": "right",
                "at": { "joint": "hand.r" },
                "strap": { "as": "strap" },
            }),
            None,
            vec![("hand.r", strapped)],
        ),
        (
            "a hand on a finger, whose arm is the hand the finger hangs from",
            json!({
                "name": "right",
                "at": { "joint": "finger.r" },
                "strap": { "as": "strap" },
            }),
            None,
            vec![("hand.r", bent), ("finger.r", strapped)],
        ),
        (
            "a hand its stance carries as well",
            json!({
                "name": "right",
                "at": { "joint": "hand.r" },
                "strap": { "as": "strap" },
            }),
            Some(raised),
            vec![("hand.r", strapped)],
        ),
    ];
    for (case, hand, carried, held) in cases {
        let on_the_arm = |turns: &[(&str, Quat)]| {
            turns.iter().fold(Mat4::IDENTITY, |above, (name, turn)| {
                let node = rig.named(name).expect("a joint of the rig");
                above * Mat4::from_rotation_translation(*turn, rig.nodes[node].rest.translation)
            })
        };
        let gripped: Vec<(&str, Quat)> = held
            .iter()
            .map(|&(name, _)| (name, carried.unwrap_or(bent)))
            .collect();
        let game = Game::new()
            .area("field", &Map::open(5, 5), json!([]))
            .hero("field", 2.0, 2.0)
            .sword()
            .equipment(
                "shield",
                json!({ "stance": path("stances", "sword"), "grip": { "hold": { "strapped": {} } } }),
            )
            .edit("body", "hero", move |hero| {
                hero["hands"][0] = hand;
                if carried.is_some() {
                    hero["carries"] = json!([{ "in": "sword", "from": "hand.r", "as": "carry" }]);
                    hero["eases"] = json!({ "carry": 0.05 });
                }
            })
            .plays("hero", json!({ "idle": "bent" }))
            .pose("hero", "bent", &[("hand.r", bent), ("finger.r", bent)])
            .pose(
                "hero",
                "strap",
                &[("hand.r", strapped), ("finger.r", strapped)],
            )
            .pose("hero", "carry", &[("hand.r", raised)]);
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (mut app, content) = viewer(game, folder.path());
        let sword = testkit::Declared::declared::<ItemDef>(&content, "sword").expect("a sword");
        let shield = testkit::Declared::declared::<ItemDef>(&content, "shield").expect("a shield");
        let body = spawn_hero(&mut app, &content, Action::Idle);
        app.world_mut()
            .run_system_cached(render::dress)
            .expect("dressed");
        testkit::until(&mut app, |app| joint(app, "body").is_some());
        let arm = joint(&mut app, "body").expect("the rig stands");
        let mut held_as = |item, on_the_arm: Mat4| {
            app.world_mut().entity_mut(body).insert(Held {
                hands: BTreeMap::from([(HandIndex::MAIN, item)]),
            });
            app.world_mut()
                .run_system_cached(render::hang)
                .expect("hung");
            let mut shown = None;
            testkit::until(&mut app, |app| {
                app.world_mut()
                    .run_system_cached(render::pose)
                    .expect("posed");
                let (placed, in_hand) = prop_under(app, arm).expect("a prop in the hand");
                let wanted = on_the_arm * in_hand;
                shown = Some((placed, wanted));
                placed.abs_diff_eq(wanted, 1.0e-2)
            });
            shown.expect("a prop in the hand")
        };

        let (placed, wanted) = held_as(sword, on_the_arm(&gripped));
        assert!(
            placed.abs_diff_eq(wanted, 1.0e-2),
            "{case}: a gripped prop turns as its clip or its carry turns the hand: \
             {placed:?}, not {wanted:?}"
        );
        let (placed, wanted) = held_as(shield, on_the_arm(&held));
        assert!(
            placed.abs_diff_eq(wanted, 1.0e-2),
            "{case}: a strapped prop lies on the arm as the strap holds the hand: \
             {placed:?}, not {wanted:?}"
        );
        let (placed, wanted) = held_as(sword, on_the_arm(&gripped));
        assert!(
            placed.abs_diff_eq(wanted, 1.0e-2),
            "{case}: the hand turns as it did once it grips again: {placed:?}, not {wanted:?}"
        );
    }
}

#[test]
fn a_body_always_shows_the_effects_its_file_gives_it() {
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .vfx("embers")
        .edit("body", "hero", |hero| {
            hero["effects"] = json!([{ "effect": path("effect", "embers") }])
        });
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    let body = spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");
    let embers = testkit::Declared::declared::<VfxDef>(&content, "embers").expect("embers");
    let playing = app.world().get::<StandingVfx>(body);
    let playing: Vec<VfxId> = playing
        .into_iter()
        .flat_map(|standing| standing.plays.iter().map(|play| play.effect))
        .collect();
    assert_eq!(playing, [embers]);
}

#[test]
fn a_hand_that_carries_something_steady_is_kept_off_the_chest_whether_the_thing_hangs_or_not() {
    let mut tree = testkit::rig();
    for (name, above, at) in [
        ("arm.r", "body", [-0.3, 0.4, 0.0]),
        ("forearm.r", "arm.r", [0.0, -0.3, 0.0]),
        ("fist.r", "forearm.r", [0.0, -0.3, 0.0]),
    ] {
        let parent = tree.named(above);
        let mut joint = tree.nodes[0].clone();
        joint.name = name.to_owned();
        joint.parent = parent;
        joint.rest.translation = Vec3::from(at);
        tree.nodes.push(joint);
    }
    let spring = json!({ "at": [0.2, 0.1, 0.3], "hz": 4.0, "damping": 1.0 });
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .sword()
        .equipment(
            "torch",
            json!({ "stance": path("stances", "sword"), "grip": { "hold": { "steady": spring } } }),
        )
        .equipment(
            "lantern",
            json!({ "stance": path("stances", "sword"), "grip": { "hold": { "hangs": spring } } }),
        )
        .edit("body", "hero", |hero| {
            hero["chest"] = json!("body");
            hero["hands"] = json!([{ "name": "right", "at": { "joint": "fist.r" } }]);
        })
        .part(
            "body",
            "hero",
            ".glb",
            gltf::sign(&testkit::skin_glb(&tree, &testkit::body_clips())).expect("a model"),
        );
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, content) = viewer(game, folder.path());
    let body = spawn_hero(&mut app, &content, Action::Idle);
    app.world_mut()
        .run_system_cached(render::dress)
        .expect("dressed");
    testkit::until(&mut app, |app| joint(app, "fist.r").is_some());
    let chest = joint(&mut app, "body").expect("the rig stands");
    let fist = joint(&mut app, "fist.r").expect("the rig stands");
    for (item, rests) in [
        ("sword", Vec3::new(-0.3, -0.2, 0.0)),
        ("torch", Vec3::new(-0.2, 0.1, 0.3)),
        ("lantern", Vec3::new(-0.2, 0.1, 0.3)),
        ("sword", Vec3::new(-0.3, -0.2, 0.0)),
    ] {
        let held = testkit::Declared::declared::<ItemDef>(&content, item).expect("an item");
        app.world_mut().entity_mut(body).insert(Held {
            hands: BTreeMap::from([(HandIndex::MAIN, held)]),
        });
        app.world_mut()
            .run_system_cached(render::hang)
            .expect("hung");
        let mut stands = Vec3::NAN;
        testkit::until(&mut app, |app| {
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            let placed = placed_under(app.world(), fist, chest).expect("a joint under it");
            stands = placed.w_axis.truncate();
            stands.abs_diff_eq(rests, 1.0e-2)
        });
        assert!(
            stands.abs_diff_eq(rests, 1.0e-2),
            "the hand holding a {item} rests at {rests} off the chest, not {stands}"
        );
    }
}

/// A client's world drawing `game`, written to `folder`: its bodies stand their rigs and skins,
/// and play their clips and layers.
fn viewer(game: Game, folder: &std::path::Path) -> (App, engine::core::content::Content) {
    viewer_with(game, folder, |_| {})
}

/// As `viewer`, with `more` added to the app before it is finished.
fn viewer_with(
    game: Game,
    folder: &std::path::Path,
    more: impl FnOnce(&mut App),
) -> (App, engine::core::content::Content) {
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder);
    viewer_on(app, game, folder, more)
}

/// As `viewer`, with `file` read only once the lock it gives is let go of.
fn viewer_holding_back(
    file: &'static str,
    game: Game,
    folder: &std::path::Path,
) -> (App, engine::core::content::Content, MutexGuardArc<()>) {
    let let_go = Arc::new(Mutex::new(()));
    let held = let_go.try_lock_arc().expect("nobody holds it yet");
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder);
    let served = folder.to_owned();
    let source = AssetSourceBuilder::new(move || {
        Box::new(HeldBack {
            folder: FileAssetReader::new(&served),
            file,
            let_go: let_go.clone(),
        })
    });
    app.register_asset_source(AssetSourceId::Default, source);
    let (app, content) = viewer_on(app, game, folder, |_| {});
    (app, content, held)
}

/// A game folder one file of which is read only once a lock is let go of, so a test decides what
/// happens before it is there.
struct HeldBack {
    folder: FileAssetReader,
    file: &'static str,
    let_go: Arc<Mutex<()>>,
}

impl AssetReader for HeldBack {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        if path == Path::new(self.file) {
            drop(self.let_go.lock().await);
        }
        self.folder.read(path).await
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        self.folder.read_meta(path).await
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        self.folder.read_directory(path).await
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        self.folder.is_directory(path).await
    }
}

/// `app`, which reads `folder`, as an app that shows `game`, with `more` added before it is
/// finished.
fn viewer_on(
    mut app: App,
    game: Game,
    folder: &std::path::Path,
    more: impl FnOnce(&mut App),
) -> (App, engine::core::content::Content) {
    game.write_to(folder);
    let content = game.load();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        AnimationPlugin,
        GltfPlugin::default(),
        bevy::mesh::MeshPlugin,
        BodyPlugin,
        JointLayersPlugin,
    ))
    .insert_resource(CompressedImageFormatSupport(CompressedImageFormats::NONE))
    .init_asset::<StandardMaterial>()
    .init_asset::<WorldMaterial>()
    .init_asset::<Image>()
    .init_resource::<Animator>()
    .init_resource::<RenderOrigin>()
    .add_observer(render::adopt_character)
    .insert_resource(content.clone());
    more(&mut app);
    app.finish();
    app.cleanup();
    (app, content)
}

/// How many frames a test gives the game to load what it shows.
const LOADING_FRAMES: usize = 600;

/// A field with a hero, a sword and a rod, and a boat ridden from the joint of its body, the
/// rider sitting, that lays its rider's gear in its left hand.
fn boat_game() -> Game {
    let mut clips = testkit::body_clips();
    clips.push(("sit", Seconds(0.4)));
    Game::new()
        .body_of("hero", &clips, json!({}))
        .plays("hero", json!({ "perch": "sit" }))
        .area("field", &Map::open(5, 5), json!([]))
        .hero("field", 2.0, 2.0)
        .sword()
        .prop("rod", json!([]))
        .asset("cast.png", testkit::png(1, 1))
        .sfx("reel")
        .row(
            "work",
            "line",
            json!({
                "move": "perch",
                "cursor": { "picture": "cast.png" },
                "lands_sound": path("sound", "reel"),
                "ran_out_sound": path("sound", "reel"),
            }),
        )
        .tool(
            "fishing_rod",
            json!({ "category": "line", "stance": path("stances", "sword") }),
        )
        .body("boat", 1.0)
        .ridden(
            "boat",
            json!({
                "name": "Boat",
                "seat": { "joint": "body" },
                "rides": "perch",
                "travels": "riding",
                "reach": 3.0,
                "may": ["gather", "items"],
                "gear": ["left"],
            }),
        )
}

/// The declared hero, standing at the middle of the field doing `action`.
fn spawn_hero(app: &mut App, content: &engine::core::content::Content, action: Action) -> Entity {
    let hero = testkit::Declared::declared::<BodyDef>(content, "hero").expect("a hero");
    app.world_mut()
        .spawn((
            Actor {
                facing: Radians(0.0),
                action,
                pose: Pose::Idle,
                attack_rate: PlaybackRate(1.0),
                speed: MetersPerSec::default(),
            },
            Appearance::of(hero),
            RenderActor {
                facing: Radians(0.0),
                action,
            },
            RenderPosition(Pos::new(2.0, 2.0), Storey::GROUND),
        ))
        .id()
}

#[test]
fn a_body_sounds_the_cues_its_clip_crosses_and_steps_on_the_ground_or_in_the_liquid_under_it() {
    let pond = LiquidSurface::from_fn(
        GroundSize {
            width: 8,
            height: 8,
        },
        HEIGHTS,
        |column, _| Meters(if column >= 12 { 0.3 } else { 0.0 }),
    );
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .liquid("field", &pond)
        .sfx("whoosh")
        .sfx("thud")
        .sfx("crash")
        .body_of(
            "hero",
            &testkit::body_clips(),
            json!({ "marks": {
                "walk": { "steps": [100.0], "pace": WALK_PACE.0.0 },
                "attack": { "hit": APEX.0, "sounds": [{ "sound": path("sound", "whoosh") }] },
                "death": { "sounds": [{ "sound": path("sound", "crash") }] },
            } }),
        )
        .hero("field", 2.0, 2.0);
    let content = game.load();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            50,
        )))
        .init_resource::<Animator>()
        .init_resource::<RenderOrigin>()
        .add_message::<PlaySfx>()
        .insert_resource(content.clone());
    let hero = testkit::Declared::declared::<BodyDef>(&content, "hero").expect("a hero");
    let field = testkit::Declared::declared::<AreaDef>(&content, "field").expect("a field");
    let walker = Pos::new(1.5, 1.5);
    let hurrier = Pos::new(1.5, 3.5);
    let wader = Pos::new(7.0, 1.5);
    let striker = Pos::new(3.5, 3.5);
    let worker = Pos::new(3.5, 1.5);
    let fallen = Pos::new(2.5, 2.5);
    let sneaker = Pos::new(2.5, 3.5);
    let thud = content
        .by_path::<SfxDef>(&path("sound", "thud"))
        .expect("the thud sound");
    for (at, action, speed) in [
        (walker, Action::Walk, WALK_PACE),
        (hurrier, Action::Walk, WALK_PACE * 2.0),
        (wader, Action::Walk, WALK_PACE),
        (sneaker, Action::Walk, WALK_PACE),
        (striker, Action::Attack, MetersPerSec::default()),
        (worker, Action::Attack, MetersPerSec::default()),
        (fallen, Action::Dead, MetersPerSec::default()),
    ] {
        let stroke = [striker, worker].contains(&at).then_some(Playing {
            motion: Motion::Action(Action::Attack),
            pick: 0,
            started: UnixMillis(0),
            apex: UnixMillis(0),
            ends: UnixMillis(0),
            sound: (at == worker).then_some(thud),
            repeats: false,
        });
        let mut body = app.world_mut().spawn((
            Actor {
                facing: Radians(0.0),
                action,
                pose: Pose::Idle,
                attack_rate: PlaybackRate(1.0),
                speed,
            },
            Appearance::of(hero),
            RenderActor {
                facing: Radians(0.0),
                action,
            },
            RenderPosition(at, Storey::GROUND),
            AreaTag { area: field },
        ));
        if let Some(stroke) = stroke {
            body.insert(stroke);
        }
        if at == fallen {
            body.insert(Names::for_world(0).give());
        }
        if at == sneaker {
            body.insert(Concealed);
        }
    }

    let mut heard: Vec<(Pos<Meters>, SfxId)> = Vec::new();
    let mut listen = |app: &mut App| {
        for _ in 0..12 {
            app.update();
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            heard.extend(
                app.world_mut()
                    .resource_mut::<Messages<PlaySfx>>()
                    .drain()
                    .map(|sound| match sound.place {
                        SfxPlace::World(at) => (at, sound.id),
                        SfxPlace::Afar { .. } | SfxPlace::Interface => {
                            panic!("a body sounds where it stands")
                        }
                    }),
            );
        }
    };
    listen(&mut app);
    let world = app.world_mut();
    let taken_away: Vec<Entity> = world
        .query_filtered::<Entity, With<GlobalId>>()
        .iter(world)
        .collect();
    for body in taken_away {
        identity::vanish(world.entity_mut(body));
    }
    listen(&mut app);
    let sfx = |name: &str| {
        content
            .by_path::<SfxDef>(&path("sound", name))
            .unwrap_or_else(|| panic!("the {name} sound"))
    };
    let footstep = area::load(&content, field)
        .whole(testkit::off())
        .footstep_at(walker)
        .expect("the field's ground has a footstep");
    let of = |at: Pos<Meters>| -> Vec<SfxId> {
        heard
            .iter()
            .filter(|(from, _)| *from == at)
            .map(|(_, id)| *id)
            .collect()
    };
    assert!(
        of(walker).len() >= 2 && of(walker).iter().all(|id| *id == footstep),
        "a walker's feet come down once a loop, each sounding the ground under it: {heard:?}"
    );
    assert_eq!(
        of(hurrier).len(),
        2 * of(walker).len(),
        "a walker covering twice the ground its walk covers puts its feet down twice as often"
    );
    assert!(
        of(wader).len() >= 2 && of(wader).iter().all(|id| *id == sfx(testkit::POND)),
        "a wader's feet sound the liquid they come down in, whatever lies under it: {heard:?}"
    );
    assert_eq!(
        of(sneaker),
        Vec::new(),
        "the ground does not sound under the feet of the concealed"
    );
    assert_eq!(
        of(striker),
        vec![sfx("whoosh")],
        "a strike sounds its apex once, and puts no foot down"
    );
    assert_eq!(
        of(worker),
        vec![thud],
        "a stroke that lands with a sound of its own sounds that in place of its clip's"
    );
    assert_eq!(
        of(fallen),
        vec![sfx("crash")],
        "a body falls once: what stands in for it once the server took it away lies on as it fell"
    );
}

/// A hero whose idle is `idle`, a cell of the clips hum, tap and slide, each sounding the sound it
/// is named after as it plays through, a body with `fields` over the usual.
fn idler(idle: serde_json::Value, marked: bool, fields: serde_json::Value) -> Game {
    const SOUNDS: [&str; 3] = ["hum", "tap", "slide"];
    let clips: Vec<(&str, Seconds)> = testkit::body_clips()
        .into_iter()
        .chain(SOUNDS.map(|sound| (sound, CLIP.seconds())))
        .collect();
    let mark = |sound: &str| {
        let sounds = json!([{ "at": 100.0, "sound": path("sound", sound) }]);
        (sound.to_owned(), json!({ "sounds": sounds }))
    };
    let marks: serde_json::Map<String, serde_json::Value> =
        (SOUNDS.iter().filter(|_| marked).map(|sound| mark(sound))).collect();
    SOUNDS
        .iter()
        .fold(Game::new(), |game, sound| game.sfx(sound))
        .area("field", &Map::open(5, 5), json!([]))
        .body_of("hero", &clips, fields)
        .plays("hero", json!({ "idle": idle }))
        .marks("hero", marks.into())
        .hero("field", 2.0, 2.0)
}

#[test]
fn a_looping_cells_clips_take_turns_each_for_its_plays_by_way_of_the_transition_between_them() {
    let (hum, tap, slide) = ("hum", "tap", "slide");
    let cases = [
        (
            json!({ "clips": [hum, tap], "in_turn": true }),
            vec!["hum", "tap"],
            "a turn a loop",
        ),
        (
            json!({ "clips": [hum, tap], "in_turn": true, "times": [2, 2] }),
            vec!["hum", "hum", "tap", "tap"],
            "each clip plays through twice on its turn",
        ),
        (
            json!({
                "clips": [hum, tap],
                "in_turn": true,
                "joins": [{ "from": hum, "to": tap, "clip": slide }],
            }),
            vec!["hum", "slide", "tap"],
            "the transition plays once between the two clips it joins, and nothing between two it doesn't",
        ),
    ];
    for (idle, turns, why) in cases {
        let content = idler(idle, true, json!({})).load();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                50,
            )))
            .init_resource::<Animator>()
            .init_resource::<RenderOrigin>()
            .add_message::<PlaySfx>()
            .insert_resource(content.clone());
        let hero = testkit::Declared::declared::<BodyDef>(&content, "hero").expect("a hero");
        let field = testkit::Declared::declared::<AreaDef>(&content, "field").expect("a field");
        app.world_mut().spawn((
            Actor {
                facing: Radians(0.0),
                action: Action::Idle,
                pose: Pose::Idle,
                attack_rate: PlaybackRate(1.0),
                speed: MetersPerSec::default(),
            },
            Appearance::of(hero),
            RenderActor {
                facing: Radians(0.0),
                action: Action::Idle,
            },
            RenderPosition(Pos::new(2.0, 2.0), Storey::GROUND),
            AreaTag { area: field },
        ));

        let mut heard = Vec::new();
        for _ in 0..60 {
            app.update();
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            heard.extend(
                app.world_mut()
                    .resource_mut::<Messages<PlaySfx>>()
                    .drain()
                    .map(|sound| sound.id),
            );
        }
        let sfx = |name: &str| {
            content
                .by_path::<SfxDef>(&path("sound", name))
                .unwrap_or_else(|| panic!("the {name} sound"))
        };
        let expected: Vec<SfxId> = turns
            .iter()
            .map(|name| sfx(name))
            .cycle()
            .take(heard.len())
            .collect();
        assert!(heard.len() >= turns.len() * 2, "{why}: {heard:?}");
        assert_eq!(heard, expected, "{why}, round after round");
    }
}

#[test]
fn bodies_begin_a_loop_in_step_or_each_anywhere_in_it_as_their_file_has_them() {
    let idle = json!({ "clips": ["hum", "tap"], "in_turn": true });
    for in_step in [true, false] {
        let game = idler(idle.clone(), false, json!({ "in_step": in_step }));
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (mut app, content) = viewer(game, folder.path());
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            10,
        )));
        let bodies: Vec<Entity> = (0..6)
            .map(|_| spawn_hero(&mut app, &content, Action::Idle))
            .collect();
        let idling = Motion::Action(Action::Idle);
        let frame = |app: &mut App| -> Option<Vec<usize>> {
            app.update();
            app.world_mut()
                .run_system_cached(render::dress)
                .expect("dressed");
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            bodies
                .iter()
                .map(|body| {
                    let puppet = app.world().get::<Puppet>(*body)?;
                    puppet.shown().map(|_| puppet.pick_of(&idling))
                })
                .collect()
        };
        testkit::until(&mut app, |app| frame(app).is_some());
        let frames = 2 * CLIP.0 as usize / 10;
        let apart = (0..frames).any(|_| {
            let picks = frame(&mut app).expect("every body shows its idle");
            picks.iter().any(|pick| *pick != picks[0])
        });
        assert_eq!(
            apart,
            !in_step,
            "bodies in step or not take their turns {}",
            if in_step { "together" } else { "apart" }
        );
    }
}

#[test]
fn a_standing_body_flinches_once_at_each_new_blow() {
    let clips: Vec<(&str, engine::core::units::Seconds)> = testkit::body_clips()
        .into_iter()
        .chain([("flinch", CLIP.seconds())])
        .collect();
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .sfx("ow")
        .body_of("hero", &clips, json!({}))
        .plays("hero", json!({ "hurt": "flinch" }))
        .marks(
            "hero",
            json!({ "flinch": { "sounds": [{ "at": 50.0, "sound": path("sound", "ow") }] } }),
        )
        .body("stoic", 1.8)
        .edit("body", "stoic", |stoic| {
            let plays = stoic["plays"].as_object_mut().expect("plays");
            plays.remove("hurt");
        })
        .hero("field", 2.0, 2.0);
    let content = game.load();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            50,
        )))
        .init_resource::<Animator>()
        .init_resource::<RenderOrigin>()
        .add_message::<PlaySfx>()
        .insert_resource(content.clone());
    let hero = testkit::Declared::declared::<BodyDef>(&content, "hero").expect("a hero");
    let stoic = testkit::Declared::declared::<BodyDef>(&content, "stoic").expect("a stoic");
    let field = testkit::Declared::declared::<AreaDef>(&content, "field").expect("a field");
    let mut body = |model, at: Pos<Meters>, blows: u32| {
        app.world_mut()
            .spawn((
                Actor {
                    facing: Radians(0.0),
                    action: Action::Idle,
                    pose: Pose::Idle,
                    attack_rate: PlaybackRate(1.0),
                    speed: MetersPerSec::default(),
                },
                Appearance::of(model),
                RenderActor {
                    facing: Radians(0.0),
                    action: Action::Idle,
                },
                RenderPosition(at, Storey::GROUND),
                AreaTag { area: field },
                Hurt(blows),
            ))
            .id()
    };
    let struck = body(hero, Pos::new(1.5, 1.5), 0);
    let arrived = body(hero, Pos::new(3.5, 3.5), 3);
    let unflinching = body(stoic, Pos::new(2.5, 2.5), 0);
    let heard = |app: &mut App, frames: usize| {
        let mut heard = Vec::new();
        for _ in 0..frames {
            app.update();
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            heard.extend(
                app.world_mut()
                    .resource_mut::<Messages<PlaySfx>>()
                    .drain()
                    .map(|sound| sound.place),
            );
        }
        heard
    };

    assert_eq!(
        heard(&mut app, 4),
        Vec::new(),
        "no blow, no flinch: not even at blows landed before it was seen"
    );
    app.world_mut().entity_mut(struck).insert(Hurt(1));
    app.world_mut().entity_mut(unflinching).insert(Hurt(1));
    let after_one = heard(&mut app, 12);
    app.world_mut().entity_mut(struck).insert(Hurt(2));
    app.world_mut().entity_mut(arrived).insert(Hurt(3));
    let after_two = heard(&mut app, 12);
    let at_struck = SfxPlace::World(Pos::new(1.5, 1.5));
    assert_eq!(
        after_one,
        vec![at_struck],
        "a blow, a flinch, played once, by a body that has one"
    );
    assert_eq!(after_two, vec![at_struck], "the next blow, the next flinch");
}

#[test]
fn a_body_talks_only_while_its_line_types_and_makes_the_gesture_it_is_said_with() {
    let clips: Vec<(&str, engine::core::units::Seconds)> = testkit::body_clips()
        .into_iter()
        .chain([("cheer", CLIP.seconds())])
        .collect();
    let sounds = |sound: &str| json!({ "sounds": [{ "at": 50.0, "sound": path("sound", sound) }] });
    let game = Game::new()
        .area("field", &Map::open(5, 5), json!([]))
        .sfx("chatter")
        .sfx("yay")
        .body_of("hero", &clips, json!({}))
        .plays("hero", json!({ "happy": "cheer" }))
        .marks(
            "hero",
            json!({ "talk": sounds("chatter"), "cheer": sounds("yay") }),
        )
        .hero("field", 2.0, 2.0);
    let content = game.load();
    let chatter = testkit::Declared::declared::<SfxDef>(&content, "chatter").expect("chatter");
    let yay = testkit::Declared::declared::<SfxDef>(&content, "yay").expect("yay");
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            50,
        )))
        .init_resource::<Animator>()
        .init_resource::<RenderOrigin>()
        .add_message::<PlaySfx>()
        .insert_resource(content.clone());
    let hero = spawn_hero(&mut app, &content, Action::Talk);
    let heard = |app: &mut App, frames: usize| {
        let mut heard = Vec::new();
        for _ in 0..frames {
            app.update();
            app.world_mut()
                .run_system_cached(render::pose)
                .expect("posed");
            heard.extend(
                app.world_mut()
                    .resource_mut::<Messages<PlaySfx>>()
                    .drain()
                    .map(|sound| sound.id),
            );
        }
        heard
    };
    let say = |app: &mut App, gesture: Option<&str>| {
        let since = engine::core::units::Seconds(app.world().resource::<Time>().elapsed_secs());
        app.world_mut()
            .spawn((
                Typewriter::default(),
                render::Said {
                    by: hero,
                    gesture: gesture.map(GestureName::new),
                    since,
                },
            ))
            .id()
    };

    assert_eq!(
        heard(&mut app, 12),
        Vec::new(),
        "talking with nothing said, it stands idle"
    );
    let line = say(&mut app, None);
    let typing = heard(&mut app, 12);
    assert!(
        !typing.is_empty() && typing.iter().all(|id| *id == chatter),
        "it talks while its line types: {typing:?}"
    );
    finish(&mut app, line);
    assert_eq!(heard(&mut app, 12), Vec::new(), "said, it rests");
    let happy = say(&mut app, Some("happy"));
    let said_happily = heard(&mut app, 4);
    assert_eq!(said_happily, vec![yay], "a happy line cheers, once");
    let talked = heard(&mut app, 12);
    assert!(
        !talked.is_empty() && talked.iter().all(|id| *id == chatter),
        "then it talks while the line types on: {talked:?}"
    );
    finish(&mut app, happy);
    let sad = say(&mut app, Some("sad"));
    let said_sadly = heard(&mut app, 12);
    assert!(
        !said_sadly.is_empty() && said_sadly.iter().all(|id| *id == chatter),
        "a line said with a gesture its body names none for is only talked: {said_sadly:?}"
    );
    finish(&mut app, sad);
}

fn finish(app: &mut App, line: Entity) {
    if let Some(mut typewriter) = app.world_mut().get_mut::<Typewriter>(line) {
        typewriter.finish();
    }
}

/// The joint of the standing body's rig named `name`, once the rig stands.
fn joint(app: &mut App, name: &str) -> Option<Entity> {
    app.world_mut()
        .query::<&Body>()
        .iter(app.world())
        .find_map(|body| body.joint(name))
}

/// Where the prop a hand holds lies in the frame of the joint `above` it, and in the frame of the
/// joint it hangs from.
fn prop_under(app: &mut App, above: Entity) -> Option<(Mat4, Mat4)> {
    let world = app.world_mut();
    let (prop, in_hand) = world
        .query_filtered::<(Entity, &Transform), With<HeldPiece>>()
        .iter(world)
        .next()
        .map(|(prop, placed)| (prop, placed.to_matrix()))?;
    Some((placed_under(world, prop, above)?, in_hand))
}

/// Where `thing` lies in the frame of `above`, which it hangs somewhere under.
fn placed_under(world: &World, thing: Entity, above: Entity) -> Option<Mat4> {
    let (mut placed, mut at) = (Mat4::IDENTITY, thing);
    while at != above {
        placed = world.get::<Transform>(at)?.to_matrix() * placed;
        at = world.get::<ChildOf>(at)?.parent();
    }
    Some(placed)
}

/// The joint named `name` of the rig of `body`.
fn joint_of(app: &mut App, body: Entity, name: &str) -> Option<Entity> {
    app.world().get::<Body>(body)?.joint(name)
}

/// Every prop a body holds, wherever it hangs, by the joint it hangs from and the prop it shows.
fn shown_props(app: &mut App) -> Vec<(Entity, PropId)> {
    let world = app.world_mut();
    world
        .query_filtered::<(&ChildOf, &ShowsProp), With<HeldPiece>>()
        .iter(world)
        .map(|(joint, shown)| (joint.parent(), shown.0))
        .collect()
}

/// The props `holder` holds, wherever each hangs.
fn held_by(app: &mut App, holder: Entity) -> Vec<PropId> {
    let world = app.world();
    world
        .get::<Holds>(holder)
        .map(|holds| {
            holds
                .iter()
                .filter_map(|piece| world.get::<ShowsProp>(piece).map(|shown| shown.0))
                .collect()
        })
        .unwrap_or_default()
}

/// Every prop hanging from a hand, by the joint it hangs from and the item it shows.
fn props(app: &mut App) -> Vec<(Entity, engine::systems::item::ItemId)> {
    let world = app.world_mut();
    let mut held = Vec::new();
    for (prop, parent) in world
        .query_filtered::<(Entity, &ChildOf), With<HeldPiece>>()
        .iter(world)
    {
        held.push((prop, parent.parent()));
    }
    held.into_iter()
        .map(|(prop, joint)| {
            let item = world
                .query::<&render::Puppet>()
                .iter(world)
                .flat_map(|puppet| {
                    puppet
                        .held()
                        .map(|(_, item, at)| (item, at))
                        .collect::<Vec<_>>()
                })
                .find(|(_, at)| *at == prop)
                .and_then(|(hung, _)| hung.item())
                .expect("a prop of a held item");
            (joint, item)
        })
        .collect()
}
