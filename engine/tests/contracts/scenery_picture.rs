use engine::systems::area::stages::{COVER, PROP};
use std::io::Write;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::app::PluginsState;
use bevy::asset::uuid::Uuid;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::core_pipeline::Core3d;
use bevy::image::ImageSampler;
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::batching::gpu_preprocessing::GpuPreprocessingSupport;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::render::{Render, RenderApp};
use bevy::window::{ExitCondition, PrimaryWindow, WindowResolution};
use engine::core::audio::playback::Listener;
use engine::core::content::Content;
use engine::core::ground::{
    GroundHeight, GroundSize, Heightfield, LiquidLevel, LiquidSurface, Relief, SAMPLES_PER_METER,
    TileKey,
};
use engine::core::jobs::Handoff;
use engine::core::math::{Pos, Rng, smoothstep};
use engine::core::os::Profile;
use engine::core::render::RenderOrigin;
use engine::core::render::camera::{self, Lens};
use engine::core::render::origin::{self, ORIGIN_REACH};
use engine::core::render::sample::{DrawnViews, FrameSamplingPlugin, FrameWork};
use engine::core::render::video::{
    GrassQuality, PropDetail, Quality, ShadowQuality, VideoPreferences,
};
use engine::core::render::world::clouds::CloudDrift;
use engine::core::render::world::gpu::clearing::{BodySpan, Clearing, FollowedBody};
use engine::core::render::world::gpu::pick::{self, Outline, Picking};
use engine::core::render::world::lights::Lamp;
use engine::core::render::world::material::WorldMaterial;
use engine::core::render::world::shadow_views::{LAMP_SHADOW_MAPS, SOFTENED_SHARE};
use engine::core::render::world::sky::Daylight;
use engine::core::render::world::terrain::PICTURE_STRETCH;
use engine::core::render::world::{self, WorldScenePlugin};
use engine::core::render::{CameraRig, Shot, WorldCamera};
use engine::core::time::{ServerClock, UnixMillis};
use engine::core::units::StoreyPos;
use engine::core::units::{Degrees, GROUND_ORIGIN, Meters, Seconds, Storey};
use engine::core::vfx::Stage;
use engine::core::vfx::render::VfxRenderPlugin;
use engine::core::work::wait_for;
use engine::systems::area::rain::{RainField, Shelter};
use engine::systems::area::scenery::{self, Eyes, Restood, SceneryPlugin, ShowsProp, Sight};
use engine::systems::area::sky::SkyNow;
use engine::systems::area::{self, Area, AreaDef, PropDef};
use noise::{Fbm, MultiFractal, NoiseFn, Perlin, RidgedMulti};
use serde_json::json;
use tempfile::TempDir;
use testkit::{
    BoxedNode, Game, Map, box_footprint, box_glb, boxes_glb, cut_out_boxes_glb, named_boxes_glb,
    path, pixels_png, plain_png,
};

use crate::gpu::Gpu;

/// Where the views of these tests tell positions from: the ground's corner, as every world's
/// origin starts.
const ORIGIN: RenderOrigin = RenderOrigin::CORNER;

/// The picture is `SIDE` pixels square, looking down at the middle of a field `FIELD` metres
/// across from `EYE_HEIGHT` metres over it and `EYE_BACK` metres toward the viewer, tilted enough
/// to see the blades stand up, through a lens taking in all of it.
const SIDE: u32 = 256;
const FIELD: f32 = 32.0;
const EYE_HEIGHT: f32 = 40.0;
const EYE_BACK: f32 = 12.0;
const FOV: Degrees = Degrees(50.0);

/// Where the props stand on the bare half of the field, and the pebbles and blades are strewn on
/// the other.
const BLOCK: Pos<Meters> = Pos::new(24.0, 10.0);
const LANTERN: Pos<Meters> = Pos::new(24.0, 22.0);
/// Where the vane's model stands on the bare half, and how far along x the shader of the game's
/// that draws it stands every point of it instead.
const VANE: Pos<Meters> = Pos::new(30.0, 16.0);
const VANE_MOVED: f32 = -4.0;
/// Where the poster stands on the bare half: a white model its material draws in a green picture.
const POSTER: Pos<Meters> = Pos::new(19.0, 16.0);
/// How high up each prop the picture is read.
const PROP_HEIGHT: f64 = 2.0;
/// Where the specks are strewn on the bare half, far enough off the eye to fall under the grain,
/// and how wide each is.
const SPECKS: (Pos<Meters>, Pos<Meters>) = (Pos::new(17.0, 1.0), Pos::new(31.0, 7.0));
const SPECK: f32 = 0.35;
/// Where a wall that fades stands, the area's and one shown alone, how far either reaches east
/// and west of its middle, and how far north of it the one the camera follows stands, hidden.
const WALL: Pos<Meters> = Pos::new(10.0, 20.0);
const SHOWN_WALL: Pos<Meters> = Pos::new(24.0, 20.0);
const WALL_HALF: f64 = 5.0;
const BEHIND: f64 = 4.0;
/// How tall the one the camera follows stands, how far they reach out from their middle line, and
/// how far past a wall's end they stand, clear of every line from the eye to them but within the
/// clearing's circle.
const TALL: f32 = 1.8;
const GIRTH: f32 = 0.35;
const PAST_THE_END: f32 = 0.3;
/// How far past a wall's end the one the camera follows stands when it stands aside the way to
/// them, hiding nothing of them, though it shows within the clearing's circle, before them.
const ASIDE: f32 = 0.8;
/// Where a ledge that fades stands, the area's and one shown alone, with the one the camera
/// follows on its middle: a wall `LEDGE_BACK` metres behind them, away from the eye, and a sill on
/// the ground `LEDGE_SILL` metres before them, `LEDGE_WIDE` across. Its box holds the one followed,
/// though nothing of it stands between them and the eye.
const LEDGE: Pos<Meters> = Pos::new(17.0, 10.0);
const SHOWN_LEDGE: Pos<Meters> = Pos::new(30.5, 10.0);
const LEDGE_BACK: f32 = 2.0;
const LEDGE_SILL: f32 = 3.0;
const LEDGE_WIDE: f32 = 2.0;
/// Where a deck that fades lies, `DECK_HIGH` thick, with the one the camera follows standing on
/// its middle, on a part of the field nothing else of the scene's way to the eye crosses.
const DECK: Pos<Meters> = Pos::new(3.0, 27.0);
const DECK_HIGH: f32 = 0.2;
/// Where a deck that fades lies `LOFT_HIGH` over the field, as a balcony over a street, with the
/// one the camera follows standing under its middle.
const LOFT: Pos<Meters> = Pos::new(3.0, 10.0);
const LOFT_HIGH: f32 = 3.0;
/// Where a step that fades lies before the one the camera follows, toward the eye, `STEP_AHEAD`
/// metres off their middle line and `STEP_HIGH` over the field, as the next step of a flight they
/// climb.
const STEP: Pos<Meters> = Pos::new(17.0, 27.0);
const STEP_AHEAD: f32 = 1.0;
const STEP_HIGH: f32 = 0.6;
/// Where the corner of a room that fades stands, with the one the camera follows in it: its back
/// wall `CORNER_BACK` metres behind them, away from the eye, and its side wall `CORNER_SIDE`
/// metres off their middle line, running toward the eye, both `CORNER_HIGH` tall.
const CORNER: Pos<Meters> = Pos::new(27.0, 29.0);
const CORNER_BACK: f32 = 0.5;
const CORNER_SIDE: f32 = 0.75;
const CORNER_HIGH: f32 = 4.0;
/// Where a hedge that fades stands, `HEDGE_SHEETS` walls one behind another `HEDGE_APART` metres
/// apart, and a net that fades, which is cut out all over, each as wide as a wall and with the one
/// the camera follows `BEHIND` metres behind it, south of all else of the field.
const HEDGE: Pos<Meters> = Pos::new(24.0, 56.0);
const NET: Pos<Meters> = Pos::new(9.0, 56.0);
const HEDGE_SHEETS: u8 = 5;
const HEDGE_APART: f32 = 0.3;
/// How much redder than the bare field a net cut out all over may leave a pixel of the picture:
/// what the picture's grain comes to.
const RED_STRAY: f32 = 12.0;
/// How far the camera pans each frame after the one it follows behind a wall, a walker's pace, and
/// for how many frames, past what the picture's smoothing keeps of its earlier frames.
const PAN_STEP: f64 = 0.05;
const PAN_FRAMES: u32 = 60;
/// How far out on the clearing's circle its soft edge is read, as a share of its radius, at how
/// many points round the side of the one followed the wall stands over, and how far those may
/// stray from their mean, as a share of how far the wall whole lies from the wall cleared.
const RIM_SPREAD: f32 = 0.8;
const RIM_SAMPLES: usize = 48;
const UNEVEN_MOST: f32 = 0.07;
/// How much of the wall the soft edge keeps where it is read, at least and at most short of
/// whole: some way through its fade.
const RIM_KEPT_LEAST: f32 = 0.2;
/// How tall the props stand: enough to span more than the impostor band on the picture, so each
/// is drawn by its model in its material rather than by its impostor.
const PROP_TALL: f32 = 12.0;

/// A picture of a scenery shows every prop the view sees, each drawn as its material asks: in
/// the world's own material, in a picture of the game's, through a shader of the game's, and
/// strewn as a cover's copies, among the cover's blades; and the props cast their shadows on the
/// ground. Far enough off the eye that the view thins a crowd of props away, the ground under them
/// shows their colour from above by how much of it they cover, so a wood thinned to nothing leaves
/// no bare ground behind. The picture is taken as soon as nothing has been readying for two frames
/// running, with the smoothing started over, as a client lifts its veil, so what is first seen is
/// seen whole.
///
/// Pointing at a pixel of the picture names the prop the view shows there, by where the area wrote
/// it: a prop a shader of the game's moves is named where the view shows it, not where its model
/// stands unmoved, and the bare ground names nothing. Outlining props singles them out: a line in
/// the outline's colour runs round each one's shape, outside it, where the picture shows the prop.
#[test]
#[ignore = "needs a graphics card"]
fn a_picture_of_a_scenery_shows_its_props_names_the_one_pointed_at_and_edges_the_outlined() {
    let gpu = crate::gpu::exclusive();
    let middle = Vec3::new(FIELD / 2.0, 0.0, FIELD / 2.0);
    let eye = Vec3::new(middle.x, EYE_HEIGHT, middle.z + EYE_BACK);
    let mut staged = stage(&gpu, field(), eye, middle, plain_video());
    let picture = staged.shoot();

    let [r, g, b] = picture.around(ORIGIN.world_point(BLOCK, Meters(PROP_HEIGHT)), 1);
    assert!(
        b > r && b > g && b > 40.0,
        "the block shows blue, in the world's material: {r} {g} {b}"
    );
    let [r, g, b] = picture.around(ORIGIN.world_point(LANTERN, Meters(PROP_HEIGHT)), 1);
    assert!(
        r > g && r > b && r > 40.0,
        "the lantern shows red, as the game's shader paints it: {r} {g} {b}"
    );
    let [r, g, b] = picture.around(ORIGIN.world_point(POSTER, Meters(PROP_HEIGHT)), 1);
    assert!(
        g > r && g > b && g > 40.0,
        "the poster shows green, as its material's picture colours it: {r} {g} {b}"
    );

    let bare = picture.luminances(Pos::new(18.0, 26.0), Pos::new(22.0, 30.0));
    let rock = median(&bare);
    let darkest = (0..24)
        .map(|step| {
            let angle = step as f64 / 24.0 * std::f64::consts::TAU;
            let at = ORIGIN.world_point(
                Pos::new(BLOCK.x + 1.5 * angle.cos(), BLOCK.y + 1.5 * angle.sin()),
                Meters(0.01),
            );
            luminance(picture.around(at, 1))
        })
        .fold(f32::MAX, f32::min);
    assert!(
        darkest < 0.7 * rock,
        "the block's shadow darkens the ground beside it: {darkest} against the bare rock's {rock}"
    );

    let turf = picture.luminances(Pos::new(2.0, 2.0), Pos::new(14.0, 30.0));
    let turf_at = median(&turf);
    let pebbles = turf
        .iter()
        .filter(|&&luminance| luminance > 1.2 * turf_at)
        .count();
    assert!(
        pebbles > 30,
        "the white pebbles strewn on the turf show over it: {pebbles} bright pixels over {turf_at}"
    );
    let blades = picture
        .colors(Pos::new(2.0, 2.0), Pos::new(14.0, 30.0))
        .filter(|[r, g, b]| *r > 1.2 * g && *b > 1.2 * g && *r > 100.0)
        .count();
    assert!(
        blades > 60,
        "the magenta blades grown on the turf show: {blades} magenta pixels"
    );

    let redness = |[r, g, _]: [f32; 3]| r - g;
    let bare: Vec<f32> = picture
        .colors(Pos::new(18.0, 26.0), Pos::new(22.0, 30.0))
        .map(redness)
        .collect();
    let (from, to) = SPECKS;
    let strewn: Vec<f32> = picture
        .colors(
            Pos::new(from.x + 1.0, from.y + 1.0),
            Pos::new(to.x - 1.0, to.y - 1.0),
        )
        .map(redness)
        .collect();
    let (bare, strewn) = (median(&bare), median(&strewn));
    assert!(
        strewn > bare + 15.0,
        "the ground under the red specks reads redder than the bare rock: {strewn} against {bare}"
    );
    drop(picture);

    let up = |at: Pos<Meters>| ORIGIN.world_point(at, Meters(PROP_HEIGHT));
    let moved = up(VANE) + Vec3::X * VANE_MOVED;
    for (what, at, named) in [
        ("the block", up(BLOCK), Some("/0")),
        ("the lantern", up(LANTERN), Some("/1")),
        ("the vane where it shows", moved, Some("/2")),
        ("where the vane's model stands", up(VANE), None),
        ("the bare rock", Vec3::new(20.0, 0.0, 28.0), None),
    ] {
        assert_eq!(staged.pointed(at).as_deref(), named, "pointing at {what}");
    }

    let picture = staged.shoot();
    let cyan = |[r, g, b]: [f32; 3]| g > 150.0 && r < 0.9 * g && b > 0.9 * g;
    let bare = picture.counted_near(ORIGIN.world_point(BLOCK, Meters(PROP_HEIGHT)), 12, cyan);
    assert_eq!(bare, 0, "nothing shows cyan before the block is outlined");
    drop(picture);

    let world = staged.app.world_mut();
    let nodes = (0..16).map(|node| format!("/{node}"));
    let instances: Arc<[(Entity, u32)]> = scenery::instances_of(world, staged.stood, nodes)
        .into_iter()
        .map(|instance| (staged.stood.root, instance))
        .collect();
    assert!(!instances.is_empty(), "the field's props stand");
    world.entity_mut(staged.camera).insert(Picking {
        pointer: None,
        outlines: [
            Outline {
                color: LinearRgba::new(0.0, 1.0, 1.0, 1.0),
                instances,
            },
            Outline::default(),
        ],
    });
    let mut drawn = 0;
    assert!(
        settle(&mut staged.app, Duration::from_secs(120), |app| {
            let ready = !world::readying(app.world_mut());
            drawn += u32::from(ready);
            drawn >= 3
        }),
        "the outline's pipeline compiles"
    );
    let picture = staged.shoot();
    let edged = picture.counted_near(ORIGIN.world_point(BLOCK, Meters(PROP_HEIGHT)), 12, cyan);
    let bluest = picture.bluest_near(ORIGIN.world_point(BLOCK, Meters(PROP_HEIGHT)), 12);
    assert!(
        edged > 20,
        "the block is edged in cyan: {edged} cyan pixels about it, the bluest {bluest:?}"
    );
    let [r, g, b] = picture.around(ORIGIN.world_point(BLOCK, Meters(PROP_HEIGHT)), 1);
    assert!(
        b > r && b > g,
        "the block itself still shows blue: {r} {g} {b}"
    );
    let unmoved = ORIGIN.world_point(VANE, Meters(PROP_HEIGHT));
    let moved = picture.counted_near(unmoved + Vec3::X * VANE_MOVED, 6, cyan);
    let left = picture.counted_near(unmoved, 6, cyan);
    assert!(
        moved > 20 && left == 0,
        "the vane is edged where it shows: {moved} cyan pixels about it, {left} about its model"
    );
}

/// A prop that fades clears out of the camera's way round the one it follows, as a wall the
/// player walks behind does, alike whether the area stands it or it is shown alone: within a
/// circle on the picture round the middle of their body, as wide as the clearing's radius where
/// they stand, it drops its pixels wherever it stands before them, the same way off the middle
/// whichever way the picture is read, and outside the circle it shows whole. It clears whatever
/// stands in their way: the end of a wall beside the way to them clears with the rest, as a deck
/// over whoever stands under it; but not what stands aside, hiding nothing of them, however near
/// them it shows before them on the picture. What stands behind the one followed never clears, however near them
/// it shows on the picture, as the wall of a room behind the player, and neither does what lies
/// under their feet, as the floor they stand on, before them as much as under them, nor what lies
/// level under their head, as the next step of a flight they climb. Nor does a wall with them on
/// the eye's side of it, which hides nothing of them however near the eye it stands: the walls of
/// the room they stand in, the one they walk along as the one behind their head. Toward the
/// circle's edge the wall fades softly, and as evenly all round while the camera pans after the one
/// it follows as while it holds still. A hedge of many layers fades there as softly as a wall of
/// one, and what is cut out of a prop's picture, as the card round a leaf, shows nothing there
/// either.
#[test]
#[ignore = "needs a graphics card"]
fn a_prop_in_the_cameras_way_clears_round_the_one_it_follows_and_shows_whole_elsewhere() {
    let gpu = crate::gpu::exclusive();
    let stood = Pos::new(WALL.x, WALL.y + 1.0);
    let eye = ORIGIN.world_point(stood, Meters(0.0)) + Vec3::new(0.0, 20.0, 16.0);
    let mut staged = stage(
        &gpu,
        walls(),
        eye,
        ORIGIN.world_point(stood, Meters(0.0)),
        plain_video(),
    );
    let world = staged.app.world_mut();
    let wall = world
        .resource::<Content>()
        .by_path::<PropDef>(&path("prop", "wall"))
        .expect("the wall loads");
    let ledge = world
        .resource::<Content>()
        .by_path::<PropDef>(&path("prop", "ledge"))
        .expect("the ledge loads");
    world.spawn((
        ShowsProp(wall),
        Transform::from_translation(ORIGIN.world_point(SHOWN_WALL, Meters(0.0))),
    ));
    world.spawn((
        ShowsProp(ledge),
        Transform::from_translation(ORIGIN.world_point(SHOWN_LEDGE, Meters(0.0))),
    ));
    world.spawn((
        Window {
            resolution: WindowResolution::new(SIDE, SIDE),
            ..default()
        },
        PrimaryWindow,
    ));
    world.entity_mut(staged.camera).insert(WorldCamera);

    let red = |[r, g, b]: [f32; 3]| r > 2.0 * g && r > 2.0 * b && r > 60.0;
    let radius = testkit::look().clearing.radius.0 as f32;
    // Past a wall's end, east or west, the wall standing beside the way to the one followed.
    let past_the_end = |wall: Pos<Meters>, side: f64, by: f32| {
        Pos::new(wall.x + side * (WALL_HALF + f64::from(by)), wall.y - BEHIND)
    };
    // A camera low over the field, which sees past the one followed to what stands behind them,
    // and one as steep as a game's, which sees down past a deck to whoever stands under it.
    let low = Vec3::new(0.0, 6.0, 20.0);
    let steep = Vec3::new(0.0, 14.0, 10.0);
    for (what, followed, floor, eye, seen) in [
        (
            "the area's wall",
            Pos::new(WALL.x, WALL.y - BEHIND),
            0.0,
            low,
            Seen::Round,
        ),
        (
            "the wall shown alone",
            Pos::new(SHOWN_WALL.x, SHOWN_WALL.y - BEHIND),
            0.0,
            low,
            Seen::Round,
        ),
        (
            "the area's wall, past its end",
            past_the_end(WALL, 1.0, PAST_THE_END),
            0.0,
            low,
            Seen::PastTheEnd(-1.0),
        ),
        (
            "the wall shown alone, past its end",
            past_the_end(SHOWN_WALL, -1.0, PAST_THE_END),
            0.0,
            low,
            Seen::PastTheEnd(1.0),
        ),
        (
            "the area's wall, aside",
            past_the_end(WALL, 1.0, ASIDE),
            0.0,
            low,
            Seen::Aside(-1.0),
        ),
        (
            "the wall shown alone, aside",
            past_the_end(SHOWN_WALL, -1.0, ASIDE),
            0.0,
            low,
            Seen::Aside(1.0),
        ),
        (
            "the deck over the one under it",
            LOFT,
            0.0,
            steep,
            Seen::Round,
        ),
        ("the area's ledge", LEDGE, 0.0, low, Seen::Behind),
        ("the ledge shown alone", SHOWN_LEDGE, 0.0, low, Seen::Behind),
        ("the deck stood on", DECK, DECK_HIGH, low, Seen::Underfoot),
        ("the step climbed to", STEP, 0.0, steep, Seen::Climbed),
        ("the room stood in", CORNER, 0.0, steep, Seen::InRoom),
        (
            "the net",
            Pos::new(NET.x, NET.y - BEHIND),
            0.0,
            low,
            Seen::CutOut,
        ),
    ] {
        let foot = ORIGIN.world_point(followed, Meters(f64::from(floor)));
        let body = BodySpan {
            foot,
            top: foot + Vec3::Y * TALL,
            girth: GIRTH,
        };
        let middle = (body.foot + body.top) / 2.0;
        let mut rig = CameraRig::new(testkit::look().camera);
        rig.look_at(&ORIGIN, followed, Meters(f64::from(floor + TALL / 2.0)));
        let target = rig.followed();
        rig.cut_to(Shot {
            eye: target + eye,
            target,
        });
        let world = staged.app.world_mut();
        world
            .entity_mut(staged.camera)
            .insert((rig.transform(), camera::lens(rig.framing().fov, SIDE, SIDE)));
        world.insert_resource(rig);
        world.insert_resource(FollowedBody(Some(body)));
        let begun = Instant::now();
        assert!(
            settle(&mut staged.app, Duration::from_secs(120), |app| {
                !world::readying(app.world_mut()) && begun.elapsed() > Duration::from_secs(1)
            }),
            "{what} has had time to clear"
        );
        let aim = staged
            .app
            .world()
            .resource::<Clearing>()
            .0
            .expect("a clearing round the one the camera follows");
        assert_eq!(aim.target, middle, "the clearing is round the one followed");
        let picture = staged.shoot();
        let center = picture.pixel(middle);
        let across = picture.pixel(middle + Vec3::X * radius).distance(center);
        let shown = |share: f32, way: Vec2| {
            let at = center + way.normalize() * across * share;
            picture.at(at.x as u32, at.y as u32)
        };
        match seen {
            Seen::Round => {
                for way in [
                    Vec2::X,
                    Vec2::NEG_X,
                    Vec2::NEG_Y,
                    Vec2::new(1.0, -1.0),
                    Vec2::new(-1.0, -1.0),
                ] {
                    assert!(
                        !red(shown(0.4, way)),
                        "before the one followed, {what} drops its pixels {way} of them, as far \
                         off them every way: {:?}",
                        shown(0.4, way)
                    );
                    assert!(
                        red(shown(1.3, way)),
                        "out of the circle round the one followed, {what} shows whole {way} of \
                         them: {:?}",
                        shown(1.3, way)
                    );
                }
            }
            Seen::CutOut => {
                let redness = |share: f32, way: Vec2| {
                    let [r, g, b] =
                        picture.around_pixel(center + way.normalize() * across * share, 1);
                    r - (g + b) / 2.0
                };
                for way in [Vec2::X, Vec2::NEG_X, Vec2::NEG_Y] {
                    let bare = redness(1.3, way);
                    let edge = redness(RIM_SPREAD, way);
                    assert!(
                        edge - bare < RED_STRAY,
                        "{what}, cut out all over, shows nothing on the clearing's soft edge {way} \
                         of the one followed: {edge} there, {bare} out of the circle"
                    );
                }
            }
            Seen::PastTheEnd(side) => {
                let way = Vec2::X * side;
                assert!(
                    !red(shown(0.5, way)),
                    "{what} drops its pixels as near the one followed as anything before them: \
                     {:?}",
                    shown(0.5, way)
                );
                assert!(
                    red(shown(1.4, way)),
                    "out of the circle round the one followed, {what} shows whole: {:?}",
                    shown(1.4, way)
                );
            }
            Seen::Aside(side) => {
                let way = Vec2::X * side;
                assert!(
                    red(shown(0.6, way)),
                    "{what}, standing aside the way to the one followed, shows whole near them: \
                     {:?}",
                    shown(0.6, way)
                );
            }
            Seen::Behind => assert!(
                red(picture.around(middle, 1)),
                "{what}, behind the one followed, shows whole round them: {:?}",
                picture.around(middle, 1)
            ),
            Seen::Underfoot => {
                for before in [0.5, 1.5] {
                    let deck = picture.around(foot + Vec3::Z * before, 1);
                    assert!(
                        red(deck),
                        "{what} shows whole {before} m before the feet of the one on it: {deck:?}"
                    );
                }
            }
            Seen::InRoom => {
                let side = picture.around(foot + Vec3::new(-CORNER_SIDE, 1.0, 1.5), 1);
                assert!(
                    red(side),
                    "{what}, its wall the one followed walks along nearer the eye than them, shows \
                     whole: {side:?}"
                );
                assert!(
                    red(shown(0.8, Vec2::NEG_Y)),
                    "{what}, its wall behind the one followed, shows whole over their head: {:?}",
                    shown(0.8, Vec2::NEG_Y)
                );
            }
            Seen::Climbed => {
                let tread = picture.around(foot + Vec3::new(0.0, STEP_HIGH, STEP_AHEAD), 1);
                assert!(
                    red(tread),
                    "{what}, level before the one followed, shows whole: {tread:?}"
                );
            }
        }
    }

    let low = Vec3::new(0.0, 6.0, 20.0);
    for (what, wall) in [
        ("the area's wall", WALL),
        ("the wall shown alone", SHOWN_WALL),
        ("the hedge", HEDGE),
    ] {
        let body_at = |x: f64| {
            let foot = ORIGIN.world_point(Pos::new(x, wall.y - BEHIND), Meters(0.0));
            BodySpan {
                foot,
                top: foot + Vec3::Y * TALL,
                girth: GIRTH,
            }
        };
        let walked = PAN_STEP * f64::from(PAN_FRAMES);
        let from = wall.x - walked / 2.0;
        let mut rig = CameraRig::new(testkit::look().camera);
        rig.look_at(
            &ORIGIN,
            Pos::new(from, wall.y - BEHIND),
            Meters(f64::from(TALL / 2.0)),
        );
        let target = rig.followed();
        rig.cut_to(Shot {
            eye: target + low,
            target,
        });
        let world = staged.app.world_mut();
        world
            .entity_mut(staged.camera)
            .insert((rig.transform(), camera::lens(rig.framing().fov, SIDE, SIDE)));
        world.insert_resource(rig);
        world.insert_resource(FollowedBody(Some(body_at(from))));
        let begun = Instant::now();
        assert!(
            settle(&mut staged.app, Duration::from_secs(120), |app| {
                !world::readying(app.world_mut()) && begun.elapsed() > Duration::from_secs(1)
            }),
            "{what} has had time to clear before the camera pans"
        );
        for frame in 1..=PAN_FRAMES {
            let x = from + PAN_STEP * f64::from(frame);
            let target = target + (body_at(x).foot - body_at(from).foot);
            let world = staged.app.world_mut();
            let mut rig = world.resource_mut::<CameraRig>();
            rig.cut_to(Shot {
                eye: target + low,
                target,
            });
            let placed = rig.transform();
            world.entity_mut(staged.camera).insert(placed);
            world.insert_resource(FollowedBody(Some(body_at(x))));
            staged.app.update();
        }
        let body = body_at(from + walked);
        let picture = staged.read();
        let middle = (body.foot + body.top) / 2.0;
        let center = picture.pixel(middle);
        let across = picture.pixel(middle + Vec3::X * radius).distance(center);
        let redness = |at: Vec2| {
            let [r, g, b] = picture.around_pixel(at, 1);
            r - (g + b) / 2.0
        };
        let whole = redness(center + Vec2::NEG_Y * across * 1.3);
        let cleared = redness(center + Vec2::NEG_Y * across * 0.3);
        let rim: Vec<f32> = (0..RIM_SAMPLES)
            .map(|sample| {
                let turned =
                    std::f32::consts::PI * (0.15 + 0.7 * sample as f32 / (RIM_SAMPLES - 1) as f32);
                let way = Vec2::new(turned.cos(), -turned.sin());
                redness(center + way * across * RIM_SPREAD)
            })
            .collect();
        let mean = rim.iter().sum::<f32>() / rim.len() as f32;
        let spread =
            (rim.iter().map(|red| (red - mean).powi(2)).sum::<f32>() / rim.len() as f32).sqrt();
        let kept = (mean - cleared) / (whole - cleared);
        assert!(
            (RIM_KEPT_LEAST..=1.0 - RIM_KEPT_LEAST).contains(&kept),
            "{what} shows part way through on the clearing's soft edge, neither whole nor \
             gone: {kept} of it kept"
        );
        assert!(
            spread < UNEVEN_MOST * (whole - cleared),
            "while the camera pans after the one followed, {what} fades as evenly all round the \
         clearing's soft edge as when it holds still: {rim:?} round them, the wall whole {whole} \
         and cleared {cleared}"
        );
    }
}

/// A scenery takes in an edit of its area while what it drew stands, drawing on what stood until
/// what replaces it stands: a wall whose gate the edit takes away stands shut, and a wall the
/// edit leaves gated stands on, cut as it was, though the area counts its cut walls anew.
#[test]
#[ignore = "needs a graphics card"]
fn a_scenery_takes_in_an_edit_drawing_each_wall_cut_as_it_was_until_it_stands_anew() {
    let gpu = crate::gpu::exclusive();
    let middle = ORIGIN.world_point(Pos::new(16.0, GATED_ROW), Meters(0.0));
    let eye = middle + Vec3::new(0.0, 24.0, 12.0);
    let mut staged = stage(&gpu, gated(&[0, 1]), eye, middle, plain_video());
    let red = |[r, g, b]: [f32; 3]| r > 2.0 * g && r > 2.0 * b;
    let beside_the_gate =
        ORIGIN.world_point(Pos::new(f64::from(WALLS[1]) - 2.0, GATED_ROW), Meters(2.0));
    let shown = staged.shoot().around(beside_the_gate, 1);
    assert!(red(shown), "the gated wall stands: {shown:?}");

    assert_eq!(staged.edited(gated(&[1])), Restood::Stood);
    let shown = staged.shoot().around(beside_the_gate, 1);
    assert!(
        red(shown),
        "the wall the edit left gated stands on: {shown:?}"
    );
}

/// How a scene of [`walls`] shows round the one the camera follows: a prop before them cleared
/// in a circle round them; the end of a wall beside the way to them cleared on the side, east or
/// west, the wall reaches out toward them on the picture; the end of a wall aside the way to
/// them, whole on that side; a prop behind them, whole; a floor
/// they stand on, whole before their feet; a step before them, whole; the walls of a room they
/// stand in, whole round them; and a prop before them cut out all over, nowhere.
#[derive(Clone, Copy)]
enum Seen {
    Round,
    PastTheEnd(f32),
    Aside(f32),
    Behind,
    Underfoot,
    Climbed,
    InRoom,
    CutOut,
}

/// A door bodies go through swings out of the way of one that comes to it, and shut again
/// once it has gone: its leaf fills its doorway until a body stands before it, turns aside into
/// the house, away from the body, and fills the doorway again behind it, while the frame round
/// it stands where it stood throughout. Which part of its model is the leaf is the door's to say:
/// once an edit names another, that one swings and the rest stands.
#[test]
#[ignore = "needs a graphics card"]
fn a_door_bodies_go_through_swings_out_of_the_way_of_one_that_comes_to_it_and_shut_behind_it() {
    let gpu = crate::gpu::exclusive();
    let middle = ORIGIN.world_point(DOOR, Meters(1.0));
    let eye = ORIGIN.world_point(Pos::new(DOOR.x, DOOR.y + 8.0), Meters(3.0));
    let mut staged = stage(&gpu, doored("leaf"), eye, middle, plain_video());
    let jambs = [-JAMB_OFF, JAMB_OFF]
        .map(|off| ORIGIN.world_point(Pos::new(DOOR.x + f64::from(off), DOOR.y), Meters(1.0)));
    let red = |[r, g, b]: [f32; 3]| r > 2.0 * g && r > 2.0 * b;
    let blue = |[r, g, b]: [f32; 3]| b > 2.0 * r && b > 2.0 * g;
    let door_shown = |staged: &mut Staged, bodies: &[StoreyPos]| {
        scenery::bodies_stand(staged.app.world_mut(), staged.stood, bodies);
        staged.app.update();
        let picture = staged.shoot();
        let frame = jambs.map(|jamb| picture.counted_near(jamb, 2, blue));
        (picture.counted_near(middle, 10, red), frame)
    };
    let (shut, frame) = door_shown(&mut staged, &[]);
    assert!(
        shut > 400,
        "shut, the leaf fills its doorway: {shut} pixels"
    );
    assert!(
        frame.iter().all(|&jamb| jamb > 20),
        "the frame stands either side of it: {frame:?} pixels"
    );
    let before_it = StoreyPos::ground(Pos::new(DOOR.x, DOOR.y + 0.6));
    let (open, framing) = door_shown(&mut staged, &[before_it]);
    assert!(
        open * 10 < shut,
        "with a body before it the leaf stands aside: {open} of {shut} pixels"
    );
    assert_eq!(
        framing, frame,
        "and the frame stands where it stood, round the open doorway"
    );
    let upstairs = StoreyPos::new(before_it.pos, Storey(1));
    let (behind, framing) = door_shown(&mut staged, &[upstairs]);
    assert!(
        behind * 10 > shut * 9,
        "and shut again once no body of its storey is near: {behind} of {shut} pixels"
    );
    assert_eq!(framing, frame, "the frame round it as it was");

    staged.edited(doored("frame"));
    let (still, framing) = door_shown(&mut staged, &[before_it]);
    assert!(
        still * 10 > shut * 9,
        "what was the leaf stands in the doorway: {still} of {shut} pixels"
    );
    assert_ne!(framing, frame, "and the frame, the leaf now, stands aside");
}

/// Doors that share a model each swing the part of it that they name their leaf: one based on
/// another, but for its leaf, stands beside it.
#[test]
#[ignore = "needs a graphics card"]
fn doors_of_one_model_each_swing_the_part_they_name() {
    let gpu = crate::gpu::exclusive();
    let game = housed(&[DOOR], &[house("barn", BARN_DOOR)])
        .row(
            "building",
            "barn",
            json!({ "based_on": path("building", "house"), "door": path("prop", "barn_door") }),
        )
        .row(
            "prop",
            "barn_door",
            json!({ "based_on": path("prop", "door"), "opening": { "leaf": "frame" } }),
        );
    let between = Pos::new((DOOR.x + BARN_DOOR.x) / 2.0, DOOR.y);
    // Straight before the one that opens, so that its leaf is seen from its edge once aside.
    let eye = ORIGIN.world_point(Pos::new(DOOR.x, DOOR.y + 14.0), Meters(3.0));
    let middle = ORIGIN.world_point(between, Meters(1.0));
    let mut staged = stage(&gpu, game, eye, middle, plain_video());
    let red = |[r, g, b]: [f32; 3]| r > 2.0 * g && r > 2.0 * b;
    let mut leaves_shown = |bodies: &[StoreyPos]| {
        scenery::bodies_stand(staged.app.world_mut(), staged.stood, bodies);
        staged.app.update();
        let picture = staged.shoot();
        [DOOR, BARN_DOOR]
            .map(|door| picture.counted_near(ORIGIN.world_point(door, Meters(1.0)), 5, red))
    };
    let shut = leaves_shown(&[]);
    assert!(
        shut.iter().all(|&red| red > 100),
        "shut, the red part of either fills its doorway: {shut:?} pixels"
    );
    let before = [DOOR, BARN_DOOR].map(|door| StoreyPos::ground(Pos::new(door.x, door.y + 0.6)));
    let [aside, stands] = leaves_shown(&before);
    assert!(
        aside * 10 < shut[0],
        "the one that names the red part its leaf swings it aside: {aside} of {shut:?} pixels"
    );
    assert!(
        stands * 10 > shut[1] * 9,
        "the one that names the frame its leaf leaves it standing: {stands} of {shut:?} pixels"
    );
}

/// A lamp's shadows fall as what stands round it casts them, and are drawn into its shadow maps
/// only as that changes: shut, the door of a house with a lamp in it keeps the ground before it
/// dark, and open it lets the light out; and once the door stands still, either way, none of the
/// lamp's shadow maps is drawn again, though the picture shows the shadows still, until the door
/// or the lamp moves. Bodies that stand on either side of the lamp each cast theirs.
// Where the graphics card itself counts what it draws, a map's count can be taken for another's
// and its bodies lost; the engine has a software card count nothing, so there none can be.
#[test]
#[ignore = "needs a graphics card"]
fn a_lamps_shadows_follow_what_casts_them_and_are_drawn_only_as_it_changes() {
    let gpu = crate::gpu::exclusive();
    let before_it = Pos::new(DOOR.x, DOOR.y + 1.8);
    let ground = ORIGIN.world_point(before_it, Meters(0.0));
    let eye = ORIGIN.world_point(Pos::new(DOOR.x, DOOR.y + 8.0), Meters(5.0));
    let mut staged = stage(&gpu, at_night(doored("leaf")), eye, ground, plain_video());
    let within = ORIGIN.world_point(Pos::new(DOOR.x, DOOR.y - 2.0), Meters(1.2));
    let lamp = shining(staged.app.world_mut(), within, Meters(12.0));
    let mut shown = |lamp_at: Vec3, bodies: &[StoreyPos]| {
        let world = staged.app.world_mut();
        world
            .entity_mut(lamp)
            .insert(Transform::from_translation(lamp_at));
        scenery::bodies_stand(world, staged.stood, bodies);
        let mut drawn_anew = false;
        assert!(
            settle(&mut staged.app, Duration::from_secs(120), |app| {
                let anew = lamp_maps(app).drawn;
                drawn_anew |= anew > 0;
                drawn_anew && anew == 0 && !world::readying(app.world_mut())
            }),
            "the lamp's shadow maps are drawn anew, and then no more"
        );
        for _ in 0..8 {
            staged.app.update();
            assert_eq!(
                lamp_maps(&staged.app).drawn,
                0,
                "a lamp whose shadows nothing changes draws none of them again"
            );
        }
        luminance(staged.shoot().around(ground, 4))
    };
    let shut = shown(within, &[]);
    let opener = StoreyPos::ground(Pos::new(DOOR.x, DOOR.y + 0.6));
    let open = shown(within, &[opener]);
    assert!(
        open > shut * 2.0 + 10.0,
        "the open door lets the light out: {open} against {shut}"
    );
    let shut_again = shown(within, &[]);
    assert!(
        (shut_again - shut).abs() < 3.0,
        "and shut keeps it in again: {shut_again} against {shut}"
    );
    let outside = shown(ground + Vec3::Y * 2.0, &[]);
    assert!(
        outside > shut * 2.0 + 10.0,
        "a lamp taken out of the house lights the ground before it: {outside} against {shut}"
    );

    let beside = [-1.0, 1.0].map(|side| ground + Vec3::X * side * 2.2);
    let lit = beside.map(|at| luminance(staged.shoot().around(at, 3)));
    let world = staged.app.world_mut();
    let slab = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(0.1, 6.0, 2.0));
    let paint = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    for side in [-1.0, 1.0] {
        world.spawn((
            Mesh3d(slab.clone()),
            MeshMaterial3d(paint.clone()),
            Transform::from_translation(ground + Vec3::X * side),
        ));
    }
    stand_whole(&mut staged.app);
    let shaded = beside.map(|at| luminance(staged.shoot().around(at, 3)));
    assert!(
        lit.iter()
            .zip(&shaded)
            .all(|(lit, shaded)| lit > &(shaded * 2.0 + 10.0)),
        "what is no prop casts its shadow too, whichever way of the lamp it stands: {shaded:?} against {lit:?}"
    );
    if !staged.counts_on_the_card.load(Ordering::Relaxed) {
        // The test harness keeps to itself what a test that passes prints.
        writeln!(
            std::io::stderr(),
            "not checked here: that no lamp's map takes another's count of meshes, as the graphics \
             card counts none of what it draws"
        )
        .expect("stderr");
    }
}

/// A lamp's shadow maps are drawn again only as what stands within the lamp's reach changes, and
/// then only those that hold it: a door swung, a lasting effect and swaying reeds out of its
/// reach have none drawn, a door swung within it has some drawn but not all, and reeds swaying
/// within it have theirs drawn every frame. A mesh of no prop stands still as a prop does. A prop
/// whose material is made anew has those that hold it drawn, and none out of the lamp's reach. A
/// shader that never comes, of something out of its reach, costs it nothing.
#[test]
#[ignore = "needs a graphics card"]
fn a_lamps_shadow_maps_are_drawn_again_only_where_what_they_hold_changes() {
    let gpu = crate::gpu::exclusive();
    let near = ORIGIN.world_point(Pos::new(DOOR.x, DOOR.y + 6.5), Meters(1.2));
    let eye = ORIGIN.world_point(Pos::new(16.0, 38.0), Meters(26.0));
    let middle = ORIGIN.world_point(Pos::new(16.0, 16.0), Meters(0.0));
    let mut staged = stage(&gpu, yard(), eye, middle, plain_video());
    let app = &mut staged.app;
    let mut clock = ServerClock::default();
    clock.record(UnixMillis(0), Seconds(0.0));
    app.insert_resource(clock).init_resource::<SkyNow>();
    let lamp = shining(app.world_mut(), near, Meters(8.0));
    drawn_until_still(app);

    let reach = |door: Pos<Meters>| StoreyPos::ground(Pos::new(door.x, door.y + 0.6));
    scenery::bodies_stand(app.world_mut(), staged.stood, &[reach(FAR_DOOR)]);
    let effects = frames(app, 8, |app| {
        assert_eq!(
            lamp_maps(app).drawn,
            0,
            "a door swung out of a lamp's reach has none of its shadows drawn again"
        );
        app.world().resource::<FrameWork>().vfx_writes
    });
    assert!(
        effects.iter().all(|&painted| painted > 0),
        "an effect plays on all the while: {effects:?}"
    );

    scenery::bodies_stand(
        app.world_mut(),
        staged.stood,
        &[reach(FAR_DOOR), reach(DOOR)],
    );
    let swung = drawn_until_still(app);
    assert!(
        swung.drawn > 0 && swung.drawn < swung.tested,
        "a door swung within a lamp's reach has the maps that hold it drawn again, and no other: \
         {swung:?}"
    );

    let world = app.world_mut();
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(0.2, 0.2, 0.2));
    let paint = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    let hung = near + Vec3::NEG_Y * 0.8;
    let block = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(paint),
            Transform::from_translation(hung),
        ))
        .id();
    assert!(
        drawn_until_still(app).drawn > 0,
        "a mesh that comes to stand by a lamp casts into its maps, and then stands still in them"
    );
    let aside = Transform::from_translation(hung + Vec3::X * 0.3);
    app.world_mut().entity_mut(block).insert(aside);
    let moved = drawn_until_still(app);
    assert!(
        moved.drawn > 0 && moved.drawn < moved.tested,
        "moved, it has only the maps that hold it drawn again: {moved:?}"
    );

    rewrite(app.world_mut(), |_: &Mesh| true);
    assert!(
        drawn_until_still(app).drawn > 0,
        "a shape written anew is drawn anew, and then stands still again"
    );

    let hearth_made_anew = |app: &mut App| {
        rewrite(app.world_mut(), |material: &WorldMaterial| {
            material.base.base_color.to_linear() == LinearRgba::BLACK
        });
    };
    hearth_made_anew(app);
    let drawn = frames(app, 8, |app| lamp_maps(app).drawn);
    assert!(
        drawn.iter().all(|&drawn| drawn == 0),
        "a prop out of a lamp's reach whose material is made anew has none of its shadows drawn \
         again: {drawn:?}"
    );
    let by_the_hearth = ORIGIN.world_point(Pos::new(SMOKES.x - 3.0, SMOKES.y), Meters(1.2));
    app.world_mut()
        .entity_mut(lamp)
        .insert(Transform::from_translation(by_the_hearth));
    drawn_until_still(app);
    hearth_made_anew(app);
    let remade = drawn_until_still(app);
    assert!(
        remade.drawn > 0 && remade.drawn < remade.tested,
        "within it, it has the maps that hold it drawn again, and no other: {remade:?}"
    );

    let by_the_reeds = ORIGIN.world_point(REEDS, Meters(3.0));
    app.world_mut()
        .entity_mut(lamp)
        .insert(Transform::from_translation(by_the_reeds));
    stand_whole(app);
    let swaying = frames(app, 8, |app| lamp_maps(app).drawn);
    assert!(
        swaying.iter().all(|&drawn| drawn > 0),
        "what sways within a lamp's reach has its shadow drawn every frame: {swaying:?}"
    );

    app.world_mut()
        .entity_mut(lamp)
        .insert(Transform::from_translation(near));
    drawn_until_still(app);
    let world = app.world_mut();
    let mut unmade = (world.resource::<Assets<WorldMaterial>>().iter())
        .map(|(_, material)| material.clone())
        .next()
        .expect("what the houses are drawn in");
    unmade.extension.shader = Some(Handle::Uuid(Uuid::from_u128(1), PhantomData));
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let paint = world.resource_mut::<Assets<WorldMaterial>>().add(unmade);
    let far_off = ORIGIN.world_point(REEDS, Meters(5.0));
    world.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(paint),
        Transform::from_translation(far_off),
    ));
    let drawn = frames(app, 40, |app| lamp_maps(app).drawn);
    assert!(
        world::on_its_way(app.world_mut()).compiling > 0,
        "what would draw the mesh is never made"
    );
    assert!(
        drawn.iter().all(|&drawn| drawn == 0),
        "a mesh out of a lamp's reach whose shader never comes has none of its shadows drawn \
         again: {drawn:?}"
    );
}

/// A lamp's shadows show an edit the scenery takes in where it stands: a screen moved casts from
/// where it stands now and no more from where it stood, one made smaller casts as it is now, and
/// ground raised beside the lamp casts as the ground does.
#[test]
#[ignore = "needs a graphics card"]
fn a_lamps_shadows_show_an_edit_the_scenery_takes_in_where_it_stands() {
    let gpu = crate::gpu::exclusive();
    let beside = |off: f64, high: f64| {
        ORIGIN.world_point(Pos::new(LAMPLIT.x, LAMPLIT.y + off), Meters(high))
    };
    let spots = [-2.0 * SCREEN_OFF, 2.0 * SCREEN_OFF].map(|off| beside(off, 0.0));
    let first = screened(-SCREEN_OFF, 1.0);
    let mut staged = stage(
        &gpu,
        first,
        beside(1.0, 20.0),
        beside(0.0, 0.0),
        plain_video(),
    );
    shining(staged.app.world_mut(), beside(0.0, 1.5), Meters(12.0));
    drawn_until_still(&mut staged.app);
    let mut lit = |edit: Option<Game>| {
        if let Some(game) = edit {
            assert_eq!(staged.edited(game), Restood::Stood);
        }
        let still = |app: &mut App| lamp_maps(app).drawn == 0 && !world::readying(app.world_mut());
        assert!(settle(&mut staged.app, Duration::from_secs(120), still));
        let picture = staged.shoot();
        spots.map(|spot| luminance(picture.around(spot, 3)))
    };
    let shaded = |dark: f32, light: f32| light > dark * 2.0 + 10.0;

    let [north, south] = lit(None);
    assert!(
        shaded(north, south),
        "a screen shades what is behind it: {north} by {south}"
    );
    let [north, south] = lit(Some(screened(SCREEN_OFF, 1.0)));
    assert!(
        shaded(south, north),
        "moved, it shades the other side alone: {south} by {north}"
    );
    let dark = south;
    let [north, south] = lit(Some(screened(SCREEN_OFF, 0.25)));
    assert!(
        shaded(dark, north) && shaded(dark, south),
        "made low, it lets the light over it: {north} and {south} by {dark}"
    );
    let raised = screened(SCREEN_OFF, 0.25).ground("field", &ridge(LAMPLIT.y + SCREEN_OFF));
    let [north, south] = lit(Some(raised));
    assert!(
        shaded(south, north),
        "a ridge raised there shades what is behind it: {south} by {north}"
    );
}

/// Writes the assets of a kind that are `which` anew, as they were.
fn rewrite<A: Asset>(world: &mut World, which: impl Fn(&A) -> bool) {
    let mut assets = world.resource_mut::<Assets<A>>();
    let ids: Vec<_> = (assets.iter())
        .filter(|(_, asset)| which(asset))
        .map(|(id, _)| id)
        .collect();
    assert!(!ids.is_empty(), "there is something to write anew");
    for id in ids {
        let _: Option<&mut A> = assets.get_mut(id).as_deref_mut();
    }
}

/// What the lamps' faces are drawn by holds of the bevy the engine is built on: a light's view
/// is readied for its meshes by the systems run for each face, and a lamp's shadow is softened no
/// farther to a side than the engine reckons. Bevy promises neither, and the shadows of a bevy
/// that does otherwise may go missing only on some graphics cards.
#[test]
#[ignore = "needs a graphics card"]
fn bevy_readies_and_softens_a_lamps_shadows_as_the_engine_reckons() {
    let gpu = crate::gpu::exclusive();
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>()
            // Run beside the app, the render world can't be read from it.
            .disable::<PipelinedRenderingPlugin>()
            .set(gpu.renderer()),
    );
    while app.plugins_state() != PluginsState::Ready {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let world = app.sub_app_mut(RenderApp).world_mut();
    let mut drawing = world
        .resource_mut::<Schedules>()
        .remove(Core3d)
        .expect("a camera's schedule");
    drawing.initialize(world).expect("a schedule that can run");
    let mut readied_by: Vec<String> = drawing
        .systems()
        .expect("a schedule made ready")
        .map(|(_, system)| system.name().to_string())
        .filter(|name| {
            name.starts_with("bevy_pbr::render::gpu_preprocess")
                || name.starts_with("bevy_pbr::render::light")
        })
        .filter_map(|name| {
            let whole = name.split('<').next()?;
            whole.rsplit("::").next().map(str::to_owned)
        })
        .collect();
    readied_by.sort();
    readied_by.dedup();
    assert_eq!(
        readied_by,
        [
            "allocate_uniforms",
            "early_gpu_preprocess",
            "early_prepass_build_indirect_parameters",
            "late_gpu_preprocess",
            "late_prepass_build_indirect_parameters",
            "main_build_indirect_parameters",
            "per_view_shadow_pass",
            "shared_shadow_pass",
            "unpack_bins",
        ],
        "a lamp's faces are to be readied by whatever else bevy readies a light's view by now"
    );

    let mut sampling = String::new();
    assert!(
        settle(&mut app, Duration::from_secs(60), |app| {
            let shaders = app.world().resource::<Assets<Shader>>();
            let softening = (shaders.iter())
                .map(|(_, shader)| shader.source.as_str())
                .find(|source| source.contains("const POINT_SHADOW_SCALE"));
            sampling = softening.unwrap_or_default().to_owned();
            softening.is_some()
        }),
        "bevy brings the shader it softens a lamp's shadows with"
    );
    let after = |text: &str| {
        let at = sampling.find(text).expect("what softens a lamp's shadow") + text.len();
        &sampling[at..]
    };
    let number = |text: &str| -> f32 { text.trim().parse().expect("a number") };
    let scale = after("const POINT_SHADOW_SCALE: f32 =")
        .split(';')
        .next()
        .map(number)
        .expect("how far it is softened");
    let farthest = after("const D3D_SAMPLE_POINT_POSITIONS: array<vec2<f32>, 8> = array(")
        .split(");")
        .next()
        .expect("where it is read")
        .split("vec2(")
        .filter_map(|point| point.split_once(')')?.0.split_once(','))
        .map(|(x, y)| Vec2::new(number(x), number(y)).length())
        .fold(0.0, f32::max);
    assert!(
        farthest > 0.0 && scale * farthest <= SOFTENED_SHARE,
        "a lamp's shadow is read {} of its distance to a side, past the {SOFTENED_SHARE} reckoned",
        scale * farthest
    );
}

/// The shadows a lamp casts are whole in the first picture it comes into, the ground's among them:
/// the camera turned in one step from facing away, where none of the lamp's maps are drawn, to a
/// lamp behind a ridge sees the ridge's shadow at once, as it does a while later. And each lamp's
/// maps hold its own shadows whichever lamps are lit or put out beside it.
#[test]
#[ignore = "needs a graphics card"]
fn a_lamps_shadows_are_whole_as_it_comes_into_view_and_as_other_lamps_come_and_go() {
    let gpu = crate::gpu::exclusive();
    let eye = ORIGIN.world_point(Pos::new(16.0, 34.0), Meters(14.0));
    let toward = ORIGIN.world_point(Pos::new(16.0, 16.0), Meters(0.0));
    let mut staged = stage(&gpu, ridged(), eye, toward, plain_video());
    // The smoothing jitters each frame's view by a step of its own; held still, two pictures of
    // one view are drawn alike.
    staged
        .app
        .world_mut()
        .entity_mut(staged.camera)
        .remove::<TemporalAntiAliasing>();
    let behind = ORIGIN.world_point(Pos::new(12.0, RIDGE - 4.0), Meters(1.0));
    shining(staged.app.world_mut(), behind, Meters(14.0));
    drawn_until_still(&mut staged.app);
    let facing = staged.shoot().pixels;
    let shaded = |staged: &mut Staged| {
        let picture = staged.shoot();
        let at = |y: f64| {
            let ground = ORIGIN.world_point(Pos::new(12.0, y), Meters(0.0));
            luminance(picture.around(ground, 2))
        };
        (at(RIDGE - 7.0), at(RIDGE + 3.0))
    };
    let (lit, shade) = shaded(&mut staged);
    assert!(
        lit > shade * 2.0 + 10.0,
        "the ridge shades the ground behind it from the lamp: {shade} against {lit}"
    );

    let turn = |staged: &mut Staged, toward: Vec3| {
        staged
            .app
            .world_mut()
            .entity_mut(staged.camera)
            .insert(Transform::from_translation(eye).looking_at(toward, Vec3::Y));
    };
    turn(&mut staged, eye + Vec3::Z * 10.0);
    let away = frames(&mut staged.app, 4, lamp_maps);
    assert!(
        away.iter().skip(1).all(|maps| maps.tested == 0),
        "none of a lamp's maps are drawn while no camera sees what they light: {away:?}"
    );
    turn(&mut staged, toward);
    let first = staged.shoot().pixels;
    assert!(
        apart(&first, &facing) < 0.5,
        "the first picture shows the lamp's shadows whole: {} off the settled one",
        apart(&first, &facing)
    );

    let world = staged.app.world_mut();
    let others = [Pos::new(24.0, RIDGE + 6.0), Pos::new(6.0, RIDGE + 6.0)]
        .map(|at| shining(world, ORIGIN.world_point(at, Meters(1.0)), Meters(5.0)));
    drawn_until_still(&mut staged.app);
    staged.app.world_mut().entity_mut(others[0]).despawn();
    drawn_until_still(&mut staged.app);
    staged.app.world_mut().entity_mut(others[1]).despawn();
    frames(&mut staged.app, 2, |_| ());
    let alone = staged.shoot().pixels;
    assert!(
        apart(&alone, &facing) < 0.5,
        "a lamp whose neighbours came and went casts the shadows it cast alone: {} off",
        apart(&alone, &facing)
    );
}

/// How many of the lamps' shadow maps that light anything the latest frame showed there are, and
/// how many of them it drew anew.
#[derive(Clone, Copy, Debug, Default)]
struct LampMaps {
    tested: u32,
    drawn: u32,
}

fn lamp_maps(app: &App) -> LampMaps {
    let views = app.world().resource::<DrawnViews>().latest();
    (views.iter())
        .find(|drawn| drawn.what == LAMP_SHADOW_MAPS)
        .map_or_else(LampMaps::default, |drawn| LampMaps {
            tested: drawn.tested,
            drawn: drawn.drawn,
        })
}

/// Runs `app` `count` frames, and what `tell` told after each.
fn frames<T>(app: &mut App, count: usize, tell: impl Fn(&App) -> T) -> Vec<T> {
    (0..count)
        .map(|_| {
            app.update();
            tell(app)
        })
        .collect()
}

/// Runs `app` until its lamps' shadow maps, drawn anew for what just changed, are drawn no more:
/// the most drawn in one of its frames, of how many.
#[track_caller]
fn drawn_until_still(app: &mut App) -> LampMaps {
    let mut most = LampMaps::default();
    assert!(
        settle(app, Duration::from_secs(120), |app| {
            let maps = lamp_maps(app);
            if maps.drawn > most.drawn {
                most = maps;
            }
            most.drawn > 0 && maps.drawn == 0 && !world::readying(app.world_mut())
        }),
        "the lamps' shadow maps are drawn anew, and then no more: {most:?}, then {:?}",
        lamp_maps(app)
    );
    let after = frames(app, 8, |app| lamp_maps(app).drawn);
    assert!(
        after.iter().all(|&drawn| drawn == 0),
        "lamps whose shadows nothing changes have none of them drawn again: {after:?}"
    );
    most
}

/// A white lamp shining as far as `reach` from `at`, casting shadows.
fn shining(world: &mut World, at: Vec3, reach: Meters) -> Entity {
    let lamp = Lamp {
        color: Color::WHITE,
        intensity: 60.0,
        radius: reach,
        flicker: 0.0,
        shadows_from: Some(Meters(0.1)),
        aura: None,
    }
    .spawn(world, 0.0);
    world
        .entity_mut(lamp)
        .insert(Transform::from_translation(at));
    lamp
}

/// How far apart two pictures are, as the root of the mean square of what their colours differ by.
fn apart(one: &[u8], other: &[u8]) -> f64 {
    let squares: f64 = (one.iter().zip(other))
        .map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2))
        .sum();
    (squares / one.len() as f64).sqrt()
}

/// The field standing whole before a camera whose picture is read back: the app, kept so what
/// it holds can be asked, and the game's folder, kept for as long as the app reads it.
struct Staged {
    app: App,
    counts_on_the_card: Arc<AtomicBool>,
    camera: Entity,
    image: Handle<Image>,
    stood: scenery::Scenery,
    sight: Sight,
    folder: TempDir,
    _profile: TempDir,
}

impl Staged {
    /// Where the area wrote the prop its picture shows at `at`, pointed at until the view has
    /// drawn whole what it points at.
    fn pointed(&mut self, at: Vec3) -> Option<String> {
        let camera = self.camera;
        let world = self.app.world_mut();
        let seen = world.entity(camera);
        let pixel = seen
            .get::<Camera>()
            .expect("the picture's camera")
            .world_to_viewport(
                seen.get::<GlobalTransform>()
                    .expect("the camera's transform"),
                at,
            )
            .expect("a point within the picture")
            .as_uvec2();
        world.entity_mut(camera).insert(Picking {
            pointer: Some(pixel),
            ..default()
        });
        let mut whole = 0;
        assert!(
            settle(&mut self.app, Duration::from_secs(120), |app| {
                whole += u32::from(!world::readying(app.world_mut()));
                whole >= 8 && pick::picked(app.world(), camera).is_some_and(|pick| pick.at == pixel)
            }),
            "the view tells what shows at {pixel}"
        );
        let world = self.app.world();
        let hit = pick::picked(world, camera)?.hit?;
        assert_eq!(
            hit.scenery, self.stood.root,
            "the field's own prop is named"
        );
        scenery::origin_of(world, self.stood, hit.instance)
    }

    /// Turns the camera to look from `eye` at `toward`, both in the world's own metres, the views'
    /// origin moved round where it looks as a client's follows its eye, and waits for the
    /// scenery there to stand whole.
    fn look(&mut self, eye: DVec3, toward: DVec3) {
        let at = Pos::new(toward.x, toward.z);
        self.aim(eye, toward, RenderOrigin::around(at));
        self.sight = sight(eye, at);
        scenery::view_from(self.app.world_mut(), self.stood, self.sight);
        stand_whole(&mut self.app);
    }

    /// Moves the views' origin to `origin`, the camera still looking from `eye` at `toward` and the
    /// scenery standing as it stood, and waits for it to stand whole there.
    fn reorigin(&mut self, eye: DVec3, toward: DVec3, origin: RenderOrigin) {
        self.aim(eye, toward, origin);
        stand_whole(&mut self.app);
    }

    /// Moves the views' origin to `origin`, and the camera to look from `eye` at `toward` as told
    /// from there.
    fn aim(&mut self, eye: DVec3, toward: DVec3, origin: RenderOrigin) {
        let world = self.app.world_mut();
        origin::move_origin(world, origin);
        let told = *world.resource::<RenderOrigin>();
        world.entity_mut(self.camera).insert(
            Transform::from_translation(told.render_point(eye))
                .looking_at(told.render_point(toward), Vec3::Y),
        );
    }

    /// Has the scenery stand as in `game`, an edit of the game it stands in: taken in where it
    /// stands, or stood anew beside it until it shows all it does.
    fn edited(&mut self, game: Game) -> Restood {
        let content = game.load();
        let id = content
            .by_path::<AreaDef>(&path("area", "field"))
            .expect("the field loads");
        let area =
            wait_for(|off| area::picture(&content, area::Pictured::Area(id), area::Kept::All, off))
                .expect("the field is pictured")
                .area;
        let stood = &mut self.stood;
        let mut restood = Restood::Standing;
        assert!(
            settle(&mut self.app, Duration::from_secs(120), |app| {
                restood = scenery::restand(app.world_mut(), stood, &content, &area);
                restood != Restood::Standing
            }),
            "the edit is taken in"
        );
        if restood == Restood::Anew {
            let world = self.app.world_mut();
            let anew = scenery::spawn(world, &content, &area, RenderLayers::default());
            scenery::view_from(world, anew, self.sight);
            world.insert_resource(Lit(anew));
            assert!(
                settle(&mut self.app, Duration::from_secs(120), |app| {
                    scenery::shows_view(app.world(), anew)
                }),
                "the scenery stands anew"
            );
            let before = std::mem::replace(&mut self.stood, anew);
            scenery::despawn(self.app.world_mut(), before);
        }
        stand_whole(&mut self.app);
        restood
    }

    /// Takes the camera's picture as the world stands now, its smoothing started over.
    fn shoot(&mut self) -> Picture<'_> {
        camera::forget_history(self.app.world_mut());
        self.read()
    }

    /// Reads the camera's picture as it shows next, smoothed over the frames before.
    fn read(&mut self) -> Picture<'_> {
        let readback = self
            .app
            .world_mut()
            .spawn(Readback::texture(self.image.clone()))
            .id();
        assert!(
            settle(&mut self.app, Duration::from_secs(60), |app| {
                app.world()
                    .resource::<Read>()
                    .0
                    .iter()
                    .any(|(entity, _)| *entity == readback)
            }),
            "the picture is read back"
        );
        let pixels = self
            .app
            .world_mut()
            .resource_mut::<Read>()
            .0
            .iter()
            .find(|(entity, _)| *entity == readback)
            .map(|(_, pixels)| pixels.clone())
            .expect("the picture");
        self.app.world_mut().despawn(readback);
        assert_eq!(
            pixels.len(),
            (SIDE * SIDE * 4) as usize,
            "a picture of {SIDE}² pixels"
        );
        Picture {
            pixels,
            app: &self.app,
            camera: self.camera,
        }
    }
}

/// A view far out on a wide ground draws what the same view draws near the ground's corner: the
/// ground's picture repeats where it lies on the ground, and a prop stands and casts its shadow
/// where it is placed, held to the pixel however far from the corner the view looks.
#[test]
#[ignore = "needs a graphics card"]
fn a_view_far_out_on_a_wide_ground_draws_what_it_draws_near_the_corner() {
    let gpu = crate::gpu::exclusive();
    let near = DVec3::new(
        INWARD.0 + f64::from(FIELD) / 2.0,
        0.0,
        INWARD.0 + f64::from(FIELD) / 2.0,
    );
    let eye = |toward: DVec3| toward + DVec3::new(0.0, f64::from(EYE_HEIGHT), f64::from(EYE_BACK));
    let told = |at: DVec3| ORIGIN.render_point(at);
    let mut staged = stage(&gpu, wide(), told(eye(near)), told(near), plain_video());
    // The smoothing jitters each frame's view by a step of its own; held still, the two views
    // are drawn alike.
    let camera = staged.camera;
    staged
        .app
        .world_mut()
        .entity_mut(camera)
        .remove::<TemporalAntiAliasing>();
    let close = staged.shoot().pixels;
    let far = near + DVec3::new(far_out().0, 0.0, far_out().0);
    staged.look(eye(far), far);
    let afar = staged.shoot().pixels;
    let differing = close
        .chunks(4)
        .zip(afar.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).take(3).any(|(a, b)| a.abs_diff(*b) > 8))
        .count();
    assert!(
        differing * 200 < (SIDE * SIDE) as usize,
        "{differing} of {} pixels differ between the view near the corner and the one {} m out",
        SIDE * SIDE,
        far_out().0
    );
}

/// Land of high ranges shows its skyline from where a player stands where the land's own
/// heights put it, near and far: looking at the highest peak some 10, 40 and 150 km off, every
/// column's skyline, the peak's or that of a ridge before it, stands where a ray cast over the
/// ground at the detail a pixel shows meets it, though the eye has only just come to stand where
/// it looks from. And the skyline holds still: a step of the eye leaves its every far ridge where
/// it was, to the pixel, so a range never flickers as the player walks, and so does moving the
/// origin the views are told from.
#[test]
#[ignore = "needs a graphics card"]
fn land_shows_its_skyline_where_its_heights_put_it_and_holds_it_still_as_the_eye_steps() {
    let gpu = crate::gpu::exclusive();
    let first = DVec3::new(f64::from(LAND_SIDE) / 2.0, 0.0, f64::from(LAND_SIDE) / 2.0);
    let mut staged = stage(
        &gpu,
        landscape(),
        ORIGIN.render_point(first + DVec3::Y * 100.0),
        ORIGIN.render_point(first + DVec3::X),
        plain_video(),
    );
    let camera = staged.camera;
    staged
        .app
        .world_mut()
        .entity_mut(camera)
        .remove::<TemporalAntiAliasing>();
    let content = staged.app.world().resource::<Content>().clone();
    let land = Land::of(&content);
    let eye = land.lookout(Pos::new(first.x, first.z));
    for off in PEAKS_OFF {
        let peak = land.highest_around(eye, off);
        let toward = DVec3::new(peak.x - eye.x, 0.0, peak.z - eye.z).normalize();
        staged.look(eye, eye + toward);
        let (shown, cast) = {
            let picture = staged.shoot();
            (picture.skyline(), land.skyline(&picture, eye))
        };
        let astray: Vec<(usize, Option<f32>, f32)> = shown
            .iter()
            .zip(&cast)
            .enumerate()
            .filter(|(_, (shown, cast))| {
                shown.is_none_or(|shown| (shown - cast.row).abs() > SKYLINE_SLACK)
            })
            .map(|(column, (shown, cast))| (column, *shown, cast.row))
            .collect();
        assert!(
            astray.len() * 100 <= SIDE as usize * SKYLINE_ASTRAY_PERCENT,
            "looking at the peak {off} m off, the skyline stands where the land's heights put it \
             in all but {SKYLINE_ASTRAY_PERCENT}% of the columns; these stray (column, shown, \
             cast): {astray:?}"
        );
        let elsewhere = Pos::new(eye.x + ORIGIN_REACH.0 * 3.0, eye.z);
        staged.reorigin(eye, eye + toward, RenderOrigin::around(elsewhere));
        let reorigined = staged.shoot().skyline_either_way();
        let shifted: Vec<(usize, Option<f32>, SkylineEitherWay)> = shown
            .iter()
            .zip(&reorigined)
            .enumerate()
            .filter(|(_, (before, after))| !after.holds(**before))
            .map(|(column, (before, after))| (column, *before, *after))
            .collect();
        assert!(
            shifted.is_empty(),
            "moving the views' origin leaves the skyline toward the peak {off} m off where it \
             was; these columns moved: {shifted:?}"
        );
        let side = DVec3::new(-toward.z, 0.0, toward.x);
        staged.look(eye + side, eye + side + toward);
        let stepped = staged.shoot().skyline_either_way();
        let moved: Vec<(usize, f32, SkylineEitherWay)> = shown
            .iter()
            .zip(&stepped)
            .zip(&cast)
            .enumerate()
            .filter_map(|(column, ((before, after), cast))| {
                let (before, _) = ((*before)?, after.found?);
                let far = cast.off >= STEADY_FROM;
                (far && !after.holds(Some(before))).then_some((column, before, *after))
            })
            .collect();
        assert!(
            moved.is_empty(),
            "a step of the eye leaves the far skyline toward the peak {off} m off where it was; \
             these columns moved: {moved:?}"
        );
    }
}

/// How wide the land of [`landscape`] is, the level of its ground it is raised at, and how far off
/// the peaks looked at stand.
const LAND_SIDE: u32 = 320_000;
const LAND_LEVEL: u8 = 9;
const PEAKS_OFF: [f64; 3] = [10_000.0, 40_000.0, 150_000.0];
/// How high over the ground the eye stands, and how far round the land's middle it looks for the
/// highest ground to stand on, so it sees far.
const EYE_OVER_GROUND: f64 = 2.0;
const LOOKOUT_REACH: f64 = 3_000.0;
/// How many pixels a column's skyline may stand from where the ray cast puts it, for the ground's
/// mesh rounding the heights between its own vertices, and in how many columns in a hundred it may
/// stand farther, where a crest a pixel thin shows or hides by a hair.
const SKYLINE_SLACK: f32 = 2.0;
const SKYLINE_ASTRAY_PERCENT: usize = 8;
/// How far off a column's skyline must stand for a step of the eye to leave it where it was:
/// nearer, a step moves it by a pixel and more, as it should.
const STEADY_FROM: f64 = 1_000.0;
/// How far a pixel's colour must jump from the one over it, past how far the one over it jumped,
/// to tell an edge from the sky's shading.
const OUTLINE_STEP: f32 = 4.0;
/// One step of a pixel's colour, as the picture holds it.
const COLOUR_STEP: f32 = 1.0;

/// A field [`LAND_SIDE`] wide of ranges some three kilometres high along belts that wind across
/// lowlands, the lowest of them under the pond at height zero.
fn landscape() -> Game {
    let size = GroundSize {
        width: LAND_SIDE,
        height: LAND_SIDE,
    };
    let relief = Relief {
        lowest: Meters(-3000.0),
        highest: Meters(6000.0),
        detail: 300,
        roughness: 0,
    };
    let belts = Fbm::<Perlin>::new(7)
        .set_octaves(3)
        .set_frequency(1.0 / 70_000.0);
    let rolls = Fbm::<Perlin>::new(8)
        .set_octaves(5)
        .set_frequency(1.0 / 24_000.0);
    let ridges = RidgedMulti::<Perlin>::new(9)
        .set_octaves(4)
        .set_frequency(1.0 / 22_000.0);
    let raised = |column: u32, row: u32| {
        let spacing = TileKey::spacing(LAND_LEVEL).0;
        let at = [f64::from(column) * spacing, f64::from(row) * spacing];
        let on_range = f64::from(smoothstep(-0.1, 0.3, belts.get(at) as f32));
        let crest = ((ridges.get(at) + 1.0) / 2.0).clamp(0.0, 1.0).powf(1.8);
        Meters(100.0 + 250.0 * rolls.get(at) + 3_200.0 * on_range * crest)
    };
    let mut heights = Heightfield::flat(size, relief);
    heights.put_level(LAND_LEVEL, |column, row| {
        Some(GroundHeight::of(raised(column, row)))
    });
    let mut pond = LiquidSurface::dry(size, relief);
    pond.put_level(LAND_LEVEL, |column, row| {
        Some(match raised(column, row).0 {
            under if under < 0.0 => LiquidLevel::of(Meters(0.0)),
            _ => LiquidLevel::DRY,
        })
    });
    Game::new()
        .area_of_size("field", size, &Map::open(32, 32), json!([]))
        .edit("area", "field", |field| {
            field["relief"] = json!({ "lowest": relief.lowest, "highest": relief.highest });
        })
        .ground("field", &heights)
        .liquid("field", &pond)
        .hero("field", 2.0, 2.0)
}

/// The land of the field, as the stage loaded it.
struct Land {
    area: Arc<Area>,
}

/// Where a ray cast toward a column meets the skyline: the row it shows on, and how far off.
struct Cast {
    row: f32,
    off: f64,
}

impl Land {
    fn of(content: &Content) -> Land {
        let id = content
            .by_path::<AreaDef>(&path("area", "field"))
            .expect("the field loads");
        Land {
            area: wait_for(|off| {
                area::picture(content, area::Pictured::Area(id), area::Kept::All, off)
            })
            .expect("the field is pictured")
            .area,
        }
    }

    /// The eye standing on the highest ground within [`LOOKOUT_REACH`] of `around`.
    fn lookout(&self, around: Pos<Meters>) -> DVec3 {
        let step = TileKey::spacing(LAND_LEVEL);
        let reach = (LOOKOUT_REACH / step.0) as i64;
        (-reach..=reach)
            .flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| {
                let at = Pos::new(around.x + dx as f64 * step.0, around.y + dy as f64 * step.0);
                DVec3::new(at.x, self.surface(at, step) + EYE_OVER_GROUND, at.y)
            })
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .expect("ground round the middle")
    }

    /// The highest ground between three quarters and five quarters of `off` from `eye`.
    fn highest_around(&self, eye: DVec3, off: f64) -> DVec3 {
        let step = TileKey::spacing(LAND_LEVEL);
        let rings = (off * 0.5 / step.0) as i64;
        (0..360)
            .flat_map(|degree| {
                let bearing = f64::from(degree).to_radians();
                (0..=rings).map(move |ring| (bearing, off * 0.75 + ring as f64 * step.0))
            })
            .map(|(bearing, away)| {
                let at = Pos::new(eye.x + bearing.cos() * away, eye.z + bearing.sin() * away);
                DVec3::new(at.x, self.surface(at, step), at.y)
            })
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .expect("ground round the eye")
    }

    /// Where the skyline stands in each column of `picture`, looking from `eye`: cast over the
    /// ground along the column's ray at the detail a pixel shows at each distance.
    fn skyline(&self, picture: &Picture, eye: DVec3) -> Vec<Cast> {
        let pixel_angle = f64::from(FOV.0).to_radians() / f64::from(SIDE);
        let bounds = self.area.heights.size().bounds();
        (0..SIDE)
            .map(|column| {
                let ray = picture.ray(column);
                let ray = DVec3::new(ray.x, 0.0, ray.z).normalize();
                let mut best = Cast {
                    row: SIDE as f32,
                    off: 0.0,
                };
                let mut off = 1.0f64;
                loop {
                    let at = eye + ray * off;
                    let ground = Pos::new(at.x, at.z);
                    if !bounds.contains(ground) {
                        break best;
                    }
                    let detail = Meters(off * pixel_angle);
                    let height = self.surface(ground, detail);
                    let row = picture
                        .pixel(picture.told(DVec3::new(at.x, height, at.z)))
                        .y;
                    if row < best.row {
                        best = Cast { row, off };
                    }
                    off += (detail.0 / 2.0).max(0.5);
                }
            })
            .collect()
    }

    /// The height of the land at `at`, or of the liquid over it, at the detail of `spacing`.
    fn surface(&self, at: Pos<Meters>, spacing: Meters) -> f64 {
        let ground = self
            .area
            .heights
            .whole(testkit::off())
            .height_at_spacing(at, spacing)
            .0;
        let liquid = self
            .area
            .liquid
            .whole(testkit::off())
            .height_at_spacing(at, spacing)
            .0;
        ground.max(liquid)
    }
}

/// How far out the far view looks, east and south: some 3,000 km, a whole number of the stretches
/// the ground lays its picture over before the laying repeats, so it shows the same of it as the
/// near one.
fn far_out() -> Meters {
    let stretch = PICTURE_TILE * PICTURE_STRETCH;
    Meters((3_000_000.0 / stretch).round() * stretch)
}
/// How many metres the ground's picture spans.
const PICTURE_TILE: f64 = 3.0;
/// How far in from the ground's corner the near view looks, east and south, far enough that it
/// sees ground all round as the far one does, and a whole number of the picture's tiles.
const INWARD: Meters = Meters(300.0);

/// A ground [`far_out`] and more wide, its turf under a checkered picture repeating every three
/// metres, with a block standing `INWARD` of its corner and another as far out as [`far_out`] takes
/// it.
fn wide() -> Game {
    let row = ".".repeat(32);
    let rows: Vec<&str> = (0..32).map(|_| row.as_str()).collect();
    let (dark, light) = ([40, 40, 40, 255], [230, 230, 230, 255]);
    let checker: Vec<[u8; 4]> = (0..512 * 512)
        .map(|at: u32| {
            if (at % 512 < 256) == (at / 512 < 256) {
                dark
            } else {
                light
            }
        })
        .collect();
    let side = (far_out().0 + INWARD.0 * 2.0) as u32;
    Game::new()
        .asset("pictures/checker.png", pixels_png(512, &checker))
        .prop_of(
            "block",
            box_glb(Vec3::new(1.0, PROP_TALL, 1.0), "paint", [0.1, 0.2, 1.0, 1.0]),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::of(&rows),
            json!([
                {
                    "type": "thing",
                    "prop": path("prop", "block"),
                    "at": { "x": BLOCK.x + INWARD.0, "y": BLOCK.y + INWARD.0 },
                },
                {
                    "type": "thing",
                    "prop": path("prop", "block"),
                    "at": { "x": BLOCK.x + INWARD.0 + far_out().0, "y": BLOCK.y + INWARD.0 + far_out().0 },
                },
            ]),
        )
        .edit("area", "field", |row| {
            row["size"] = json!({ "width": side, "height": side });
        })
        .hero("field", 2.0, 2.0)
        .edit("terrain", testkit::TURF, |row| {
            row["picture"] = json!({ "image": "pictures/checker.png", "tile": PICTURE_TILE });
        })
}

/// Air a camera looks through out of a bank of fog shows only what lights it: looking up out of
/// a bank, past where any sun shaft crosses it, the air above shows as it does with no bank
/// there, the shafts' air in the bank glowing nowhere of its own.
#[test]
#[ignore = "needs a graphics card"]
fn looking_up_out_of_a_bank_of_fog_shows_the_air_above_as_it_is() {
    let gpu = crate::gpu::exclusive();
    let eye = Vec3::new(FIELD / 2.0, 1.0, FIELD / 2.0);
    let up = eye + Vec3::new(0.0, 1.0, -1.0);
    let bank = json!({
        "type": "place",
        "outlines": [testkit::box_border([1.0, 1.0, f64::from(FIELD) - 2.0, f64::from(FIELD) - 2.0])],
        "fog": { "sight": 26.0, "depth": 2.0, "edge": 1.0, "shafts": [0.02, 0.02] },
    });
    let shafts = VideoPreferences {
        light_shafts: true,
        ..plain_video()
    };
    let clear = stage(&gpu, open(json!([])), eye, up, shafts)
        .shoot()
        .luminance();
    let misty = stage(&gpu, open(json!([bank])), eye, up, shafts)
        .shoot()
        .luminance();
    assert!(
        (misty - clear).abs() < 2.0,
        "the air above the bank shows as it does with none: {misty} against {clear}"
    );
}

/// Fog fills the ground of the place it lies in, whatever its shape: seen from above, a place of
/// two boxes laid side by side round a corner lies under it from end to end, as thick where the
/// boxes meet as elsewhere, and the ground the place bends round lies clear.
#[test]
#[ignore = "needs a graphics card"]
fn fog_fills_the_shape_of_its_place_and_no_ground_round_it() {
    let gpu = crate::gpu::exclusive();
    let middle = Vec3::new(FIELD / 2.0, 0.0, FIELD / 2.0);
    let eye = middle + Vec3::new(0.0, EYE_HEIGHT, EYE_BACK);
    let bank = json!({
        "type": "place",
        "outlines": [
            testkit::box_border([4.0, 4.0, 12.0, 24.0]),
            testkit::box_border([16.0, 4.0, 12.0, 12.0]),
        ],
        "fog": { "sight": 26.0, "depth": 8.0, "edge": 1.0 },
    });
    let spots = [
        (10.0, 22.0),
        (10.0, 10.0),
        (16.0, 10.0),
        (22.0, 10.0),
        (22.0, 22.0),
        (2.0, 16.0),
    ];
    let seen = |modules: serde_json::Value| {
        let mut staged = stage(&gpu, open(modules), eye, middle, plain_video());
        let picture = staged.shoot();
        spots.map(|(x, y)| picture.around(ORIGIN.world_point(Pos::new(x, y), Meters(0.0)), 3))
    };
    let clear = seen(json!([]));
    let misty = seen(json!([bank]));
    let veiled: Vec<f32> = clear
        .iter()
        .zip(&misty)
        .map(|(clear, misty)| {
            let off = clear
                .iter()
                .zip(misty)
                .map(|(clear, misty)| (misty - clear).abs());
            off.sum()
        })
        .collect();
    let [one_end, bend, seam, other_end, notch, beside] = veiled[..] else {
        panic!("a reading a spot");
    };
    for (place, fog) in [
        ("one end", one_end),
        ("the bend", bend),
        ("the seam", seam),
        ("the other end", other_end),
    ] {
        assert!(
            fog > 0.7 * bend && fog > 30.0,
            "fog lies as thick over {place} as over the rest of the place: {veiled:?}"
        );
    }
    for (place, fog) in [
        ("the ground the place bends round", notch),
        ("the ground beside it", beside),
    ] {
        assert!(fog < 6.0, "{place} lies clear: {veiled:?}");
    }
}

/// What a model marks as glowing shines with its own colour whatever light falls on it: its side
/// in the shade is far brighter than the same side of a twin that doesn't glow, seen near and from
/// so far that both are drawn as pictures of themselves, until the twin's file marks it as glowing
/// too while the scenery stands.
#[test]
#[ignore = "needs a graphics card"]
fn what_a_model_marks_as_glowing_shines_in_the_shade() {
    let gpu = crate::gpu::exclusive();
    let size = Vec3::new(3.0, PROP_TALL, 3.0);
    let [plain, glowing] = [Pos::new(12.0, 16.0), Pos::new(20.0, 16.0)];
    let grey = |alpha: f32| box_glb(size, "paint", [0.2, 0.2, 0.2, alpha]);
    let placed = |prop: &str, at: Pos<Meters>| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": at.x, "y": at.y } });
    let game = |twin: f32| {
        open(json!([placed("plain", plain), placed("glowing", glowing)]))
            .prop_of("plain", grey(twin), json!({ "footprint": [] }))
            .prop_of("glowing", grey(0.0), json!({ "footprint": [] }))
            .edit("area", "field", |row| {
                row["light"]["sun"]["azimuth"] = json!(0.0);
            })
    };
    let middle = Vec3::new(16.0, PROP_TALL / 2.0, 16.0);
    let mut staged = stage(
        &gpu,
        game(1.0),
        middle + Vec3::Z * 16.0,
        middle,
        plain_video(),
    );
    let side = |picture: &Picture<'_>, at: Pos<Meters>| {
        let shown = ORIGIN.world_point(at, Meters(f64::from(PROP_TALL) / 2.0));
        luminance(picture.around(shown + Vec3::Z * size.z / 2.0, 2))
    };
    let mut dull = 0.0;
    for away in [80.0, 16.0] {
        let toward = ORIGIN.world_space(middle);
        let eye = toward + DVec3::Z * away;
        staged.look(eye, toward);
        staged.reorigin(eye, toward, ORIGIN);
        let picture = staged.shoot();
        let bright = side(&picture, glowing);
        dull = side(&picture, plain);
        assert!(
            bright > dull * 1.5,
            "the glowing side outshines its twin from {away} m: {bright} against {dull}"
        );
    }

    game(0.0).write_to(staged.folder.path());
    let model = format!("{}.glb", path("prop", "plain"));
    engine::core::assets::reload(staged.app.world_mut(), &model);
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut shown = dull;
    while shown < dull * 1.5 && Instant::now() < deadline {
        shown = side(&staged.shoot(), plain);
    }
    assert!(
        shown > dull * 1.5,
        "the twin glows once its file says so: {shown} against {dull}"
    );
}

/// The world is flat, and all its ground lies under one sun: seen from far above, ground
/// thousands of kilometres across lies in the same daylight from one edge of the view to the
/// other under a low sun, never darkening toward a round world's night side.
#[test]
#[ignore = "needs a graphics card"]
fn a_wide_ground_seen_from_far_above_lies_in_one_daylight_from_edge_to_edge() {
    const ACROSS: f64 = 3_000_000.0;
    let gpu = crate::gpu::exclusive();
    let middle = DVec3::new(ACROSS / 2.0, 0.0, ACROSS / 2.0);
    let eye = middle + DVec3::new(0.0, ACROSS, 1.0);
    let game = open(json!([])).edit("area", "field", |row| {
        row["size"] = json!({ "width": ACROSS as u32, "height": ACROSS as u32 });
        row["light"]["sun"]["elevation"] = json!(10.0);
        row["light"]["sun"]["azimuth"] = json!(90.0);
    });
    let told = |at: DVec3| ORIGIN.render_point(at);
    let mut staged = stage(&gpu, game, told(eye), told(middle), plain_video());
    staged.look(eye, middle);
    let picture = staged.shoot();
    let strip = |columns: std::ops::Range<u32>| {
        let all: Vec<f32> = columns
            .flat_map(|x| (0..SIDE).map(move |y| (x, y)))
            .map(|(x, y)| luminance(picture.at(x, y)))
            .collect();
        median(&all)
    };
    let edge = SIDE / 8;
    let (west, middle, east) = (
        strip(0..edge),
        strip(SIDE / 2 - edge / 2..SIDE / 2 + edge / 2),
        strip(SIDE - edge..SIDE),
    );
    for (side, lit) in [("one edge", west), ("the other", east)] {
        assert!(
            (lit - middle).abs() < middle * 0.1,
            "{side} of the view lies in the daylight its middle does: {lit} against {middle}"
        );
    }
}

/// The sky above a world's horizon is its area's sky from every height a camera reaches, over the
/// air's lower part where the day's sky shows and far over its top alike: drawn back thousands of
/// kilometres over the world, an eye looking out toward the horizon still sees the sky the ground
/// sees, never the black of the empty space past the air.
#[test]
#[ignore = "needs a graphics card"]
fn the_sky_over_the_horizon_shows_from_every_height_a_camera_reaches() {
    let gpu = crate::gpu::exclusive();
    let middle = Vec3::new(FIELD / 2.0, 0.0, FIELD / 2.0);
    let looking = |height: f32| {
        let eye = Vec3::new(middle.x, height, middle.z);
        let toward = eye + Vec3::new(0.0, -SKY_DIP.tan(), -1.0).normalize() * SKY_LOOKS;
        (eye, toward)
    };
    let (eye, toward) = looking(EYE_HEIGHT);
    let mut staged = stage(&gpu, field(), eye, toward, plain_video());
    let sky_of = |picture: &Picture| {
        let row: Vec<[f32; 3]> = (0..SIDE).map(|x| picture.at(x, SKY_ROW)).collect();
        let mean =
            |channel: usize| row.iter().map(|color| color[channel]).sum::<f32>() / SIDE as f32;
        [mean(0), mean(1), mean(2)]
    };
    let ground_sky = sky_of(&staged.shoot());
    for height in SKY_HEIGHTS {
        let (eye, toward) = looking(height);
        staged.look(ORIGIN.world_space(eye), ORIGIN.world_space(toward));
        let [r, g, b] = sky_of(&staged.shoot());
        assert!(
            luminance([r, g, b]) >= luminance(ground_sky) * SKY_KEPT && b >= r,
            "from {height} m up the sky over the horizon shows {r} {g} {b}, against {:?} from \
             near the ground",
            ground_sky
        );
    }
}

/// How far under the horizon the sky's pictures look, the picture's top row looking over it.
const SKY_DIP: f32 = 0.1;
const SKY_ROW: u32 = 4;
/// How far off the eye the point it looks at stands.
const SKY_LOOKS: f32 = 1000.0;
/// The heights over the field the sky is looked at from: under the clouds, over the air's thick
/// lower part, past its top, and as far back as an editor draws over a world thousands of
/// kilometres across.
const SKY_HEIGHTS: [f32; 4] = [2_000.0, 30_000.0, 400_000.0, 8_000_000.0];
/// How much of the sky's brightness near the ground it keeps from any height.
const SKY_KEPT: f32 = 0.5;

fn plain_video() -> VideoPreferences {
    VideoPreferences {
        shadows: ShadowQuality::Low,
        grass: GrassQuality::High,
        detail: PropDetail::High,
        ..VideoPreferences::default().at(Quality::Lowest)
    }
}

/// An open field of turf, of nothing but `modules`.
fn open(modules: serde_json::Value) -> Game {
    let row = ".".repeat(32);
    let rows: Vec<&str> = (0..32).map(|_| row.as_str()).collect();
    Game::new()
        .area("field", &Map::of(&rows), modules)
        .hero("field", 2.0, 2.0)
}

fn stage(gpu: &Gpu, game: Game, eye: Vec3, toward: Vec3, video: VideoPreferences) -> Staged {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let profile = tempfile::tempdir().expect("a scratch profile");
    game.write_to(folder.path());
    let content = game.load();
    let id = content
        .by_path::<AreaDef>(&path("area", "field"))
        .expect("the field loads");
    let area =
        wait_for(|off| area::picture(&content, area::Pictured::Area(id), area::Kept::All, off))
            .expect("the field is pictured")
            .area;
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder.path());
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>()
            .set(gpu.renderer()),
    )
    .insert_resource(Rng::new(testkit::drawn_seed()))
    .insert_resource(Handoff::NextFrame)
    .insert_resource(Profile(profile.path().to_path_buf()))
    .add_plugins((
        WorldScenePlugin,
        VfxRenderPlugin,
        SceneryPlugin,
        FrameSamplingPlugin,
    ))
    .insert_resource(testkit::look())
    .insert_resource(content.clone())
    .insert_resource(video)
    .insert_resource(CloudDrift::carried_for(0.0))
    .insert_resource(Daylight::Fixed)
    .init_resource::<Read>()
    .init_resource::<RainField>()
    .init_resource::<Shelter>()
    .init_resource::<Listener>()
    .add_observer(|read: On<ReadbackComplete>, mut taken: ResMut<Read>| {
        taken.0.push((read.entity, read.data.clone()));
    });
    let counts_on_the_card = Arc::new(AtomicBool::new(false));
    let counts = counts_on_the_card.clone();
    app.sub_app_mut(RenderApp)
        .add_systems(Render, move |support: Res<GpuPreprocessingSupport>| {
            counts.store(support.is_culling_supported(), Ordering::Relaxed);
        });
    while app.plugins_state() != PluginsState::Ready {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    app.update();
    let world = app.world_mut();
    let mut image = Image::new_target_texture(SIDE, SIDE, TextureFormat::Rgba8UnormSrgb, None);
    image.sampler = ImageSampler::linear();
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let middle = ORIGIN.ground_pos(toward);
    let look = testkit::look();
    let camera = world
        .spawn((
            Camera3d::default(),
            Camera {
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(image.clone().into()),
            camera::lens(FOV, SIDE, SIDE),
            camera::picture(look.picture),
            Transform::from_translation(eye).looking_at(toward, Vec3::Y),
        ))
        .id();
    let stood = scenery::spawn(world, &content, &area, RenderLayers::default());
    let sight = sight(ORIGIN.world_space(eye), middle);
    scenery::view_from(world, stood, sight);
    world.insert_resource(Lit(stood));
    let weather = area.weather.held_at(0, 0.0);
    let lit = area.clone();
    app.add_systems(Update, move |world: &mut World| {
        let Lit(stood) = *world.resource::<Lit>();
        scenery::light(
            world,
            &lit,
            (&weather, &weather.cloud_cover()),
            weather.wind,
            Daylight::Fixed,
            stood,
            camera,
        );
        scenery::reach_shadows(world, stood, camera);
    });
    stand_whole(&mut app);
    Staged {
        app,
        counts_on_the_card,
        camera,
        image,
        stood,
        sight,
        folder,
        _profile: profile,
    }
}

/// The scenery the light of every frame falls on.
#[derive(Resource, Clone, Copy)]
struct Lit(scenery::Scenery);

/// What an eye at `eye` sees of the field round `at`.
fn sight(eye: DVec3, at: Pos<Meters>) -> Sight {
    Sight {
        at,
        reach: Meters(f64::from(FIELD)),
        covered: Meters(1.0e6),
        horizon: None,
        lens: Lens::new(SIDE as f32, FOV),
        eyes: Eyes::standing(eye, at, Meters(0.0)),
    }
}

/// Runs `app` until its scenery has stood whole for two frames running.
fn stand_whole(app: &mut App) {
    let mut stood_before = false;
    let stood = settle(app, Duration::from_secs(240), |app| {
        let stood = !scenery::standing(app.world_mut()) && !world::readying(app.world_mut());
        let seen_whole = stood && stood_before;
        stood_before = stood;
        seen_whole
    });
    assert!(
        stood,
        "the scenery stands whole, nothing of it on its way: {}",
        world::on_its_way(app.world_mut())
    );
}

/// A field whose western half is turf strewn with white pebbles among magenta blades, and whose
/// eastern half is bare rock, where a blue block stands in the world's own material, a lantern
/// that a shader of the game's paints red, and a vane that another stands aside of its model.
fn field() -> Game {
    let row = format!("{}{}", ".".repeat(16), "#".repeat(16));
    let rows: Vec<&str> = (0..32).map(|_| row.as_str()).collect();
    let white = [1.0, 1.0, 1.0, 1.0];
    Game::new()
        .shader_of(
            "meadow",
            COVER,
            "fn vfx(uv: vec2<f32>) -> vec4<f32> {\n    return vec4<f32>(albedo().rgb * light(), 1.0);\n}\nfn sway(world: vec3<f32>, tip: f32) -> vec3<f32> {\n    return world;\n}\n",
        )
        .shader_of(
            "lamp",
            PROP,
            "fn vfx(uv: vec2<f32>) -> vec4<f32> {\n    return vec4<f32>(1.0, 0.0, 0.0, 1.0);\n}\nfn sway(world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {\n    return world;\n}\n",
        )
        .shader_of(
            "aside",
            PROP,
            &format!(
                "fn vfx(uv: vec2<f32>) -> vec4<f32> {{\n    return vec4<f32>(0.0, 1.0, 0.0, 1.0);\n}}\nfn sway(world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {{\n    return world + vec3<f32>({VANE_MOVED:?}, 0.0, 0.0);\n}}\n"
            ),
        )
        .asset("pictures/green.png", plain_png(8, 8, [0, 255, 0, 255]))
        .row("material", "print", json!({ "picture": "pictures/green.png" }))
        .prop_of(
            "poster",
            box_glb(Vec3::new(1.0, PROP_TALL, 1.0), "print", white),
            json!({
                "footprint": [],
                "materials": { "print": path("material", "print") },
            }),
        )
        .row("material", "glow", json!({ "drawn_by": { "shader": path("shader", "lamp") } }))
        .row("material", "drift", json!({ "drawn_by": { "shader": path("shader", "aside") } }))
        .prop_of(
            "pebble",
            box_glb(Vec3::splat(1.0), "stone", white),
            json!({ "footprint": [] }),
        )
        .prop_of(
            "block",
            box_glb(Vec3::new(1.0, PROP_TALL, 1.0), "paint", [0.1, 0.2, 1.0, 1.0]),
            json!({ "footprint": [] }),
        )
        .prop_of(
            "lantern",
            box_glb(Vec3::new(1.0, PROP_TALL, 1.0), "glow", white),
            json!({
                "footprint": [],
                "materials": { "glow": path("material", "glow") },
            }),
        )
        .prop_of(
            "vane",
            box_glb(Vec3::new(1.0, PROP_TALL, 1.0), "drift", white),
            json!({
                "footprint": [],
                "materials": { "drift": path("material", "drift") },
            }),
        )
        .prop_of(
            "speck",
            box_glb(Vec3::splat(SPECK), "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::of(&rows),
            json!([
                { "type": "thing", "prop": path("prop", "block"), "at": { "x": BLOCK.x, "y": BLOCK.y } },
                { "type": "thing", "prop": path("prop", "lantern"), "at": { "x": LANTERN.x, "y": LANTERN.y } },
                { "type": "thing", "prop": path("prop", "vane"), "at": { "x": VANE.x, "y": VANE.y } },
                { "type": "thing", "prop": path("prop", "poster"), "at": { "x": POSTER.x, "y": POSTER.y } },
                {
                    "type": "place",
"outlines": [testkit::box_border([SPECKS.0.x, SPECKS.0.y, SPECKS.1.x - SPECKS.0.x, SPECKS.1.y - SPECKS.0.y])],
"scatter": { "props": [path("prop", "speck")], "per_square_meter": 2.0, "seed": 11 },
                },
            ]),
        )
        .hero("field", 2.0, 2.0)
        .edit("terrain", testkit::TURF, |row| {
            row["litter"] = json!({
                "drawn_by": { "shader": path("shader", "meadow") },
                "seed": 7,
                "layers": [{
                    "props": [{ "prop": path("prop", "pebble") }],
                    "per_square_meter": 5.0,
                    "size": [0.3, 0.3],
                }, {
                    "blade": { "width": 0.5, "height": 1.5 },
                    "per_square_meter": 0.2,
                    "tint": [[255, 0, 255, 255], [255, 0, 255, 255]],
                }],
            })
        })
}

/// Open turf where a red wall that fades stands, tall and wide enough to hide what stands behind
/// it from a camera looking down over it.
fn walls() -> Game {
    let row = ".".repeat(32);
    let rows: Vec<&str> = (0..64).map(|_| row.as_str()).collect();
    let sheet = Vec3::new(2.0 * WALL_HALF as f32, 10.0, 0.1);
    let sheets: Vec<(Vec3, Vec3)> = (0..HEDGE_SHEETS)
        .map(|nth| (Vec3::NEG_Z * HEDGE_APART * f32::from(nth), sheet))
        .collect();
    Game::new()
        .prop_of(
            "hedge",
            boxes_glb(&sheets, "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "net",
            cut_out_boxes_glb(&sheets, "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "wall",
            box_glb(
                Vec3::new(2.0 * WALL_HALF as f32, 10.0, 0.5),
                "paint",
                [1.0, 0.0, 0.0, 1.0],
            ),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "ledge",
            boxes_glb(
                &[
                    (Vec3::Z * -LEDGE_BACK, Vec3::new(LEDGE_WIDE, 10.0, 0.5)),
                    (Vec3::Z * LEDGE_SILL, Vec3::new(LEDGE_WIDE, 0.1, 0.5)),
                ],
                "paint",
                [1.0, 0.0, 0.0, 1.0],
            ),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "deck",
            box_glb(Vec3::new(8.0, DECK_HIGH, 8.0), "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "step",
            boxes_glb(
                &[(Vec3::Z * STEP_AHEAD, Vec3::new(4.0, STEP_HIGH, 1.0))],
                "paint",
                [1.0, 0.0, 0.0, 1.0],
            ),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "loft",
            boxes_glb(
                &[(Vec3::Y * LOFT_HIGH, Vec3::new(8.0, DECK_HIGH, 8.0))],
                "paint",
                [1.0, 0.0, 0.0, 1.0],
            ),
            json!({ "footprint": [], "fade": true }),
        )
        .prop_of(
            "corner",
            boxes_glb(
                &[
                    (
                        Vec3::new(0.5, 0.0, -CORNER_BACK - 0.25),
                        Vec3::new(3.5, CORNER_HIGH, 0.5),
                    ),
                    (
                        Vec3::new(-CORNER_SIDE - 0.25, 0.0, 1.25),
                        Vec3::new(0.5, CORNER_HIGH, 3.5),
                    ),
                ],
                "paint",
                [1.0, 0.0, 0.0, 1.0],
            ),
            json!({ "footprint": [], "fade": true }),
        )
        .area(
            "field",
            &Map::of(&rows),
            json!([
                { "type": "thing", "prop": path("prop", "wall"), "at": { "x": WALL.x, "y": WALL.y } },
                { "type": "thing", "prop": path("prop", "corner"), "at": { "x": CORNER.x, "y": CORNER.y } },
                { "type": "thing", "prop": path("prop", "ledge"), "at": { "x": LEDGE.x, "y": LEDGE.y } },
                { "type": "thing", "prop": path("prop", "deck"), "at": { "x": DECK.x, "y": DECK.y } },
                { "type": "thing", "prop": path("prop", "loft"), "at": { "x": LOFT.x, "y": LOFT.y } },
                { "type": "thing", "prop": path("prop", "step"), "at": { "x": STEP.x, "y": STEP.y } },
                { "type": "thing", "prop": path("prop", "hedge"), "at": { "x": HEDGE.x, "y": HEDGE.y } },
                { "type": "thing", "prop": path("prop", "net"), "at": { "x": NET.x, "y": NET.y } },
            ]),
        )
        .hero("field", 2.0, 2.0)
}

/// How far along the field each wall of [`gated`] stands, how far along it its gate stands
/// when it has one, each wall's off its middle another way, so each is cut a way of its own, and
/// how far into the field the row of them.
const WALLS: [f32; 2] = [8.0, 24.0];
const GATES: [f32; 2] = [6.0, 26.0];
const GATED_ROW: f64 = 16.0;

/// A field with a red wall that gates cut standing across it at each of [`WALLS`], and a gate
/// standing in each wall of `gated`, by its place among them, at its place among [`GATES`].
fn gated(gated: &[usize]) -> Game {
    let at = |prop: &str, x: f32| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": x, "y": GATED_ROW } });
    let scene: Vec<serde_json::Value> = WALLS
        .iter()
        .map(|&x| at("wall", x))
        .chain(gated.iter().map(|&wall| at("gate", GATES[wall])))
        .collect();
    open(json!(scene))
        .prop_of(
            "wall",
            box_glb(Vec3::new(8.0, 3.0, 0.4), "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({ "footprint": box_footprint(8.0, 0.4), "carvable": true }),
        )
        .prop_of(
            "gate",
            box_glb(Vec3::new(1.5, 2.2, 0.2), "paint", [0.0, 0.0, 1.0, 1.0]),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
}

/// Where the door of the house of [`doored`] stands: in the middle of its south wall.
const DOOR: Pos<Meters> = Pos::new(16.0, 14.0);

/// Where the door of a second house stands, beside the first.
const BARN_DOOR: Pos<Meters> = Pos::new(25.0, 14.0);

/// A field with a house of grey stone on it, a door bodies go through in its south wall: a red
/// part in a blue frame, its model's part `leaf` the one that swings.
fn doored(leaf: &str) -> Game {
    let leaf = json!({ "leaf": leaf });
    housed(&[DOOR], &[]).edit("prop", "door", |door| door["opening"] = leaf)
}

/// Where in [`yard`] the door of the house far from the first stands, the reeds, and what an effect
/// plays on.
const FAR_DOOR: Pos<Meters> = Pos::new(5.0, 28.0);
const REEDS: Pos<Meters> = Pos::new(26.0, 26.0);
const SMOKES: Pos<Meters> = Pos::new(16.0, 30.0);

/// A field at night with two houses as [`doored`]'s, reeds the time sways, and a hearth an effect
/// that never ends plays on.
fn yard() -> Game {
    let thing = |prop: &str, at: Pos<Meters>| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": at.x, "y": at.y } });
    let game = housed(
        &[DOOR, FAR_DOOR],
        &[thing("reeds", REEDS), thing("hearth", SMOKES)],
    );
    at_night(game)
        .shader_with(
            "swaying",
            json!({
                "stage": "prop",
                "reach": "spread",
                "params": { "spread": { "default": 0.2, "min": 0.0, "max": 1.0 } },
            }),
            "fn vfx(uv: vec2<f32>) -> vec4<f32> {\n    return vec4<f32>(albedo().rgb * light(), 1.0);\n}\nfn sway(world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {\n    return world + vec3<f32>(params.spread * sin(weather.time), 0.0, 0.0);\n}\n",
        )
        .row(
            "material",
            "swaying",
            json!({ "drawn_by": { "shader": path("shader", "swaying") } }),
        )
        .prop_of(
            "reeds",
            box_glb(Vec3::new(0.4, 2.0, 0.4), "paint", [0.0, 1.0, 0.0, 1.0]),
            json!({ "footprint": [], "materials": { "paint": path("material", "swaying") } }),
        )
        .shader_of(
            "smoke",
            Stage::EFFECT,
            "fn fx(i: FxIn) -> vec4<f32> {\n    return vec4<f32>(0.0, 0.0, 1.0, 1.0);\n}\n",
        )
        .row(
            "effect",
            "smoke",
            json!({ "layers": [{
                "type": "shader",
                "shader": path("shader", "smoke"),
                "on": { "type": "sphere" },
                "blend": "alpha",
            }] }),
        )
        .prop_of(
            "hearth",
            box_glb(Vec3::splat(0.5), "paint", [0.0, 0.0, 0.0, 1.0]),
            json!({
                "footprint": [],
                "effects": [{ "play": { "effect": path("effect", "smoke") } }],
            }),
        )
}

/// How far south the ridge across [`ridged`] runs, how high it stands and how far it slopes.
const RIDGE: f64 = 16.0;
const RIDGE_HIGH: f64 = 2.5;
const RIDGE_SLOPES: f64 = 1.5;

/// A field at night with a ridge across it from east to west.
fn ridged() -> Game {
    at_night(open(json!([])).ground("field", &ridge(RIDGE)))
}

/// The field's ground with a ridge across it `south` of its north edge.
fn ridge(south: f64) -> Heightfield {
    let size = GroundSize {
        width: FIELD as u32,
        height: FIELD as u32,
    };
    Heightfield::from_fn(size, testkit::HEIGHTS, |_, row| {
        let y = f64::from(row) / f64::from(SAMPLES_PER_METER) + GROUND_ORIGIN.y;
        Meters(RIDGE_HIGH * (1.0 - (y - south).abs() / RIDGE_SLOPES).max(0.0))
    })
}

/// Where a lamp shines on [`screened`], and how far off it to its south a screen stands there.
const LAMPLIT: Pos<Meters> = Pos::new(16.0, 16.0);
const SCREEN_OFF: f64 = 1.8;

/// A field at night with a screen `off` south of [`LAMPLIT`], `size` times as large as it is made.
fn screened(off: f64, size: f64) -> Game {
    let screen = json!({
        "type": "thing",
        "prop": path("prop", "screen"),
        "at": { "x": LAMPLIT.x, "y": LAMPLIT.y + off },
        "scale": size,
    });
    at_night(open(json!([screen]))).prop_of(
        "screen",
        box_glb(Vec3::new(3.0, 2.4, 0.2), "paint", [0.8, 0.8, 0.8, 1.0]),
        json!({ "footprint": [] }),
    )
}

/// `game`, its field lit by nothing but what stands on it.
fn at_night(game: Game) -> Game {
    game.edit("area", "field", |row| {
        row["light"]["sun"] = json!(null);
        row["light"]["ambient"] = json!([0, 0, 0]);
    })
}

/// A field with a house of grey stone at each of `doors`, a red door bodies go through in its
/// south wall there, and with `others` among them.
fn housed(doors: &[Pos<Meters>], others: &[serde_json::Value]) -> Game {
    let stone = path("material", "stone");
    let houses = doors.iter().map(|&door| house("house", door));
    open(houses.chain(others.iter().cloned()).collect())
    .shader_on("stone", PROP)
    .row(
        "material",
        "stone",
        json!({ "drawn_by": { "shader": path("shader", "stone") }, "footstep": path("sound", testkit::STEP) }),
    )
    .row(
        "wall",
        "plain",
        json!({
            "made_of": stone, "thick": 0.2,
        }),
    )
    .row(
        "floor",
        "slab",
        json!({
            "made_of": stone,
}),
    )
    .row(
        "building",
            "house",
        json!({
            "walls": [path("wall", "plain")],
            "inner": path("wall", "plain"),
            "floor": path("floor", "slab"),
            "roof": { "shape": "flat", "eaves": 0.2, "verge": 0.2, "material": stone, "thick": 0.1 },
            "door": path("prop", "door"),
        }),
    )
    .prop_of(
        "door",
        named_boxes_glb(&[
            BoxedNode {
                name: "frame",
                boxes: &[-JAMB_OFF, JAMB_OFF].map(|off| (Vec3::new(off, 0.0, 0.0), JAMB)),
                color: [0.0, 0.0, 1.0, 1.0],
            },
            BoxedNode {
                name: "leaf",
                boxes: &[(Vec3::ZERO, LEAF)],
                color: [1.0, 0.0, 0.0, 1.0],
            },
        ]),
        json!({
            "footprint": [],
            "opening": { "leaf": "leaf" },
        }),
    )
}

/// A building of the kind `kind` whose door, in its south wall, stands at `door`.
fn house(kind: &str, door: Pos<Meters>) -> serde_json::Value {
    json!({
        "type": "building",
        "building": path("building", kind),
        "at": { "x": door.x - 4.0, "y": door.y - 4.0 },
        "storeys": [{
            "rooms": [[[0, 0], [16, 0], [16, 8], [0, 8]]],
            "openings": [{ "at": [8, 8] }],
        }],
    })
}

/// How large a door's leaf is, how large each jamb of the frame round it, and how far either
/// jamb stands off its middle.
const LEAF: Vec3 = Vec3::new(1.6, 2.2, 0.1);
const JAMB: Vec3 = Vec3::new(0.2, 2.4, 0.3);
const JAMB_OFF: f32 = 0.9;

/// What the camera read back, by the readback that asked for it.
#[derive(Resource, Default)]
struct Read(Vec<(Entity, Vec<u8>)>);

/// The picture taken, and the world it was taken of, to tell where a point of it shows.
/// Where a column's skyline shows, and the soonest and latest it would show were each pixel's
/// colour a step off either way.
#[derive(Clone, Copy, Debug)]
struct SkylineEitherWay {
    found: Option<f32>,
    soonest: Option<f32>,
    latest: Option<f32>,
}

impl SkylineEitherWay {
    /// Whether a skyline that showed at `before` holds where it was, to a pixel and a step of
    /// colour.
    fn holds(&self, before: Option<f32>) -> bool {
        match before {
            Some(before) => {
                self.soonest.is_some_and(|soonest| soonest - 1.0 <= before)
                    && self.latest.is_none_or(|latest| before <= latest + 1.0)
            }
            None => self.latest.is_none(),
        }
    }
}

struct Picture<'a> {
    pixels: Vec<u8>,
    app: &'a App,
    camera: Entity,
}

impl Picture<'_> {
    /// How many pixels within `radius` of the one showing `at` are `wanted`.
    fn counted_near(&self, at: Vec3, radius: i32, wanted: impl Fn([f32; 3]) -> bool) -> usize {
        let center = self.pixel(at);
        let mut count = 0;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (x, y) = (center.x as i32 + dx, center.y as i32 + dy);
                if (0..SIDE as i32).contains(&x)
                    && (0..SIDE as i32).contains(&y)
                    && wanted(self.at(x as u32, y as u32))
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// The colour at the pixel showing `at`, averaged `radius` pixels around.
    fn around(&self, at: Vec3, radius: i32) -> [f32; 3] {
        self.around_pixel(self.pixel(at), radius)
    }

    /// The colour at the pixel `center`, averaged `radius` pixels around.
    fn around_pixel(&self, center: Vec2, radius: i32) -> [f32; 3] {
        let mut sum = [0.0; 3];
        let mut count = 0.0f32;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (x, y) = (center.x as i32 + dx, center.y as i32 + dy);
                if (0..SIDE as i32).contains(&x) && (0..SIDE as i32).contains(&y) {
                    let color = self.at(x as u32, y as u32);
                    for (sum, color) in sum.iter_mut().zip(color) {
                        *sum += color;
                    }
                    count += 1.0;
                }
            }
        }
        sum.map(|sum| sum / count.max(1.0))
    }

    /// The first row down each column that no longer shows sky: where the colour jumps from the
    /// one over it by more than the sky's shading did a row before; none where it never does.
    fn skyline(&self) -> Vec<Option<f32>> {
        self.skyline_past(OUTLINE_STEP)
    }

    /// The skyline as [`Picture::skyline`] finds it, and where it would find it were each pixel's
    /// colour a step off either way: a far ridge's hazed top may jump past the sky's shading by
    /// no more than such a step, which the least change of the light tips either way.
    fn skyline_either_way(&self) -> Vec<SkylineEitherWay> {
        let found = self.skyline();
        let soonest = self.skyline_past(OUTLINE_STEP - COLOUR_STEP);
        let latest = self.skyline_past(OUTLINE_STEP + COLOUR_STEP);
        (0..SIDE as usize)
            .map(|column| SkylineEitherWay {
                found: found[column],
                soonest: soonest[column],
                latest: latest[column],
            })
            .collect()
    }

    /// The first row down each column where the colour jumps from the one over it by more than
    /// `step` past how far the sky's shading did a row before; none where it never does.
    fn skyline_past(&self, step: f32) -> Vec<Option<f32>> {
        let jump = |x: u32, y: u32| {
            let (here, over) = (self.at(x, y), self.at(x, y - 1));
            here.iter()
                .zip(over)
                .map(|(here, over)| (here - over).abs())
                .fold(0.0, f32::max)
        };
        (0..SIDE)
            .map(|x| {
                (2..SIDE)
                    .find(|&y| jump(x, y) > jump(x, y - 1) + step)
                    .map(|y| y as f32)
            })
            .collect()
    }

    /// Where `at`, in the world's own metres, lies as the views tell it from their origin.
    fn told(&self, at: DVec3) -> Vec3 {
        self.app.world().resource::<RenderOrigin>().render_point(at)
    }

    /// The middle luminance of the whole picture.
    fn luminance(&self) -> f32 {
        let all: Vec<f32> = (0..SIDE)
            .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
            .map(|(x, y)| luminance(self.at(x, y)))
            .collect();
        median(&all)
    }

    /// The luminance of every pixel showing the ground between `from` and `to`.
    fn luminances(&self, from: Pos<Meters>, to: Pos<Meters>) -> Vec<f32> {
        self.colors(from, to).map(luminance).collect()
    }

    /// The colour of every pixel showing the ground between `from` and `to`.
    fn colors(&self, from: Pos<Meters>, to: Pos<Meters>) -> impl Iterator<Item = [f32; 3]> + '_ {
        let corners = [
            self.pixel(ORIGIN.world_point(from, Meters(0.0))),
            self.pixel(ORIGIN.world_point(to, Meters(0.0))),
        ];
        let x0 = corners.iter().map(|at| at.x).fold(f32::MAX, f32::min) as u32;
        let x1 = corners.iter().map(|at| at.x).fold(f32::MIN, f32::max) as u32;
        let y0 = corners.iter().map(|at| at.y).fold(f32::MAX, f32::min) as u32;
        let y1 = corners.iter().map(|at| at.y).fold(f32::MIN, f32::max) as u32;
        (y0..y1).flat_map(move |y| (x0..x1).map(move |x| self.at(x, y)))
    }

    /// The five colours within `radius` of the pixel showing `at` that lean most to cyan.
    fn bluest_near(&self, at: Vec3, radius: i32) -> Vec<[f32; 3]> {
        let center = self.pixel(at);
        let mut colors = Vec::new();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (x, y) = (center.x as i32 + dx, center.y as i32 + dy);
                if (0..SIDE as i32).contains(&x) && (0..SIDE as i32).contains(&y) {
                    colors.push(self.at(x as u32, y as u32));
                }
            }
        }
        colors.sort_by(|a, b| (b[1] + b[2] - b[0]).total_cmp(&(a[1] + a[2] - a[0])));
        colors.truncate(5);
        colors
    }

    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        let index = ((y * SIDE + x) * 4) as usize;
        [
            f32::from(self.pixels[index]),
            f32::from(self.pixels[index + 1]),
            f32::from(self.pixels[index + 2]),
        ]
    }

    /// The way the camera looks through the middle of `column`, in the world's own axes.
    fn ray(&self, column: u32) -> DVec3 {
        let world = self.app.world();
        let camera = world.entity(self.camera);
        let ray = camera
            .get::<Camera>()
            .expect("the picture's camera")
            .viewport_to_world(
                camera
                    .get::<GlobalTransform>()
                    .expect("the camera's transform"),
                Vec2::new(column as f32 + 0.5, SIDE as f32 / 2.0),
            )
            .expect("a ray through the picture");
        ray.direction.as_vec3().as_dvec3()
    }

    fn pixel(&self, at: Vec3) -> Vec2 {
        let world = self.app.world();
        let camera = world.entity(self.camera);
        camera
            .get::<Camera>()
            .expect("the picture's camera")
            .world_to_viewport(
                camera
                    .get::<GlobalTransform>()
                    .expect("the camera's transform"),
                at,
            )
            .expect("a point within the picture")
    }
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn median(values: &[f32]) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted[sorted.len() / 2]
}

/// Updates `app` until `done`, within `patience`; whether it was.
fn settle(app: &mut App, patience: Duration, mut done: impl FnMut(&mut App) -> bool) -> bool {
    let deadline = Instant::now() + patience;
    app.update();
    while !done(app) {
        if Instant::now() > deadline {
            return false;
        }
        app.update();
    }
    true
}
