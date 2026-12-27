use engine::systems::area::stages::PROP;
use std::path::Path;
use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::window::ExitCondition;
use engine::core::audio::playback::Listener;
use engine::core::content::Content;
use engine::core::jobs::Handoff;
use engine::core::math::{Pos, Rng};
use engine::core::os::Profile;
use engine::core::render::RenderOrigin;
use engine::core::render::camera::{self, Lens};
use engine::core::render::video::{Quality, VideoPreferences};
use engine::core::render::world::clouds::CloudDrift;
use engine::core::render::world::gpu::impostor::{
    ATLAS_PIXELS, CELL_PIXELS, CellView, IMPOSTORS, ImpostorBlocks, ImpostorStore, ImpostorTexels,
    cell_of,
};
use engine::core::render::world::gpu::kind::KindSeenFromAbove;
use engine::core::render::world::sky::Daylight;
use engine::core::render::world::{self, WorldScenePlugin};
use engine::core::units::{Bytes, Degrees, Meters};
use engine::core::vfx::render::VfxMaterialsPlugin;
use engine::core::work::{Work, wait_for};
use engine::systems::area::prop::PropDef;
use engine::systems::area::rain::{RainField, Shelter};
use engine::systems::area::scenery::{self, Eyes, PropKindAsked, PropKinds, SceneryPlugin, Sight};
use engine::systems::area::{self, AreaDef};
use engine::systems::launch::LOCAL_DERIVED_MOST;
use serde_json::json;
use testkit::{Game, Map, box_glb, path};

use crate::gpu::Gpu;

/// Where the views of these tests tell positions from: the ground's corner, as every world's
/// origin starts.
const ORIGIN: RenderOrigin = RenderOrigin::CORNER;

const FIELD: f64 = 32.0;
const SIDE: u32 = 256;
const FOV: Degrees = Degrees(50.0);
/// How far the block's shader stretches it sideways past its mesh.
const OVERHANG: f32 = 2.0;
const BLOCK: Pos<Meters> = Pos::new(16.0, 16.0);
/// The block is a tall slab, so from the horizon it fills its cell's height and from above it
/// shows a narrow top.
const BLOCK_SIZE: Vec3 = Vec3::new(1.0, 4.0, 2.0);
/// How high over the field's middle and how far back from it the eye stands: far enough off for
/// the blocks, framed with their overhang, to fall under the band and draw as their impostors.
const FAR: Vec3 = Vec3::new(0.0, 36.0, 56.0);
/// The eye a third of the way in along the same line, where the blocks draw as their meshes, lit
/// from the same side.
const NEAR: Vec3 = Vec3::new(0.0, 12.0, 18.7);
/// How far round the picture's middle the blocks are looked for, from each eye.
const FAR_WINDOW: u32 = 32;
const NEAR_WINDOW: u32 = 100;
/// A plain block, in its glTF's magenta with no shader of the game's, stands west of the painted
/// one.
const PLAIN: Pos<Meters> = Pos::new(11.0, 16.0);
const PLAIN_SIZE: Vec3 = Vec3::new(2.0, 4.0, 2.0);
/// The field's models, the painted block's and the plain one's, each kept as an atlas of its own.
const MODELS: usize = 2;
/// How far an impostor's brightness may stray from its mesh's, seen from the same side.
const ALIKE: f32 = 0.3;
/// A texel in the upper and in the lower half of the block as a horizon cell frames it, on the
/// cell's middle column: the block spans the middle half of the cell's height.
const UPPER: UVec2 = UVec2::new(CELL_PIXELS / 2, 3 * CELL_PIXELS / 8);
const LOWER: UVec2 = UVec2::new(CELL_PIXELS / 2, 5 * CELL_PIXELS / 8);

/// A prop's model gets an impostor once it stands before a camera: an atlas looking at the model
/// from every way round the upper hemisphere, each cell showing the model where it covers the
/// cell and nothing where it doesn't, the way up it stands, as the model's own shaders draw it,
/// in white light: the block's glTF is one blue, but the game's shader paints its upper half red
/// and its lower half blue, so that is what the atlas shows, red over blue; and the shader
/// stretches the block sideways past its mesh, as far as its shader's `reach` says, so the
/// atlas frames the stretched block and shows red beyond the mesh. The camera, far enough off
/// for the blocks to draw as their impostors, sees the painted one the way up it stands, and
/// each impostor, the painted block's and a plain magenta block's drawn by no shader of the
/// game's, as bright as the camera sees its mesh from the same side up close. The atlases are
/// kept under the profile, and the next start of the same game on the same profile reads them
/// from there instead of baking them again: kept atlases made read-only are still as they were.
/// How each model is seen from above is kept there with them, and the next start knows it as it
/// is kept.
///
/// The atlas holds no more than its pool may. With both blocks standing as their impostors, the
/// pool is bounded to one atlas: the block whose atlas loses its layer draws as its model, so
/// the camera sees both as bright as before, and the pool holds what it may. Once the bound is
/// lifted the atlas grows for the one that lost its layer, read from the profile as it was kept.
#[test]
fn a_prop_models_impostor_is_baked_once_and_read_from_the_profile_after() {
    let alone = crate::gpu::alone();
    let gpu = &alone.gpu;
    let folder = tempfile::tempdir().expect("a scratch folder");
    let profile = tempfile::tempdir().expect("a scratch profile");
    field().write_to(folder.path());
    Profile(profile.path().to_path_buf()).install_derived(LOCAL_DERIVED_MOST);

    let (mut baked, image) = stand(gpu, field(), folder.path(), profile.path(), FAR);
    assert!(
        settle(&mut baked, Duration::from_secs(60), |_| {
            kept_atlases(profile.path()).len() >= MODELS
        }),
        "an atlas kept under the profile for each of the game's models"
    );
    let atlases = kept_atlases(profile.path());
    let written: Vec<(std::path::PathBuf, Vec<u8>)> = atlases
        .iter()
        .map(|(path, _)| {
            let mut kept = std::fs::metadata(path)
                .expect("the atlas file")
                .permissions();
            kept.set_readonly(true);
            std::fs::set_permissions(path, kept).expect("the atlas made read-only");
            (path.clone(), std::fs::read(path).expect("the atlas file"))
        })
        .collect();
    let from_above = cell_of(Vec3::Y).floor().as_uvec2();
    let texels = atlases
        .into_iter()
        .map(|(_, texels)| texels)
        .find(|texels| {
            let middle = middle_of(texels, from_above);
            middle[0] > middle[2]
        })
        .expect("the painted block's atlas, red from above");
    let seen = picture(&mut baked, &image);
    let bound = PoolBound::of_one_atlas();
    assert!(
        settle(&mut baked, Duration::from_secs(60), |app| {
            IMPOSTORS.held() <= ONE_ATLAS && !world::readying(app.world_mut())
        }),
        "the pool holds no more than it may: {:?}",
        IMPOSTORS.held()
    );
    let crowded = picture(&mut baked, &image);
    drop(bound);
    assert!(
        settle(&mut baked, Duration::from_secs(60), |app| {
            IMPOSTORS.held() > ONE_ATLAS && !world::readying(app.world_mut())
        }),
        "with room again, the atlas grows for the one that lost its layer"
    );
    let back = picture(&mut baked, &image);
    drop(baked);
    for (what, wanted) in [
        ("the painted block", is_painted as fn([u8; 3]) -> bool),
        ("the plain block", is_magenta),
    ] {
        let before = mean_luma(&pixels_of(&seen, FAR_WINDOW, wanted));
        for (when, seen) in [("without room", &crowded), ("with room again", &back)] {
            let pixels = pixels_of(seen, FAR_WINDOW, wanted);
            assert!(!pixels.is_empty(), "{what} shows {when}");
            let now = mean_luma(&pixels);
            assert!(
                (now - before).abs() <= ALIKE * before,
                "{what} is as bright {when} as it was: {now} against {before}"
            );
        }
    }

    let middle = middle_of(&texels, from_above);
    assert!(
        middle[3] == 255 && middle[0] > middle[2] && middle[0] > middle[1],
        "seen from above, the middle of the cell shows the block's top as its shader paints it, red: {middle:?}"
    );
    let corner = corner_of(&texels, from_above);
    assert_eq!(corner[3], 0, "the cell's corner shows nothing: {corner:?}");
    let horizon = CellView::all().next().expect("a first cell");
    let upper = albedo_at(&texels, horizon.cell * CELL_PIXELS + UPPER);
    let lower = albedo_at(&texels, horizon.cell * CELL_PIXELS + LOWER);
    assert!(
        upper[3] == 255 && upper[0] > upper[2] && lower[3] == 255 && lower[2] > lower[0],
        "seen from the horizon, the cell shows the block's side the way up it stands, red over \
         blue: {upper:?} over {lower:?}"
    );
    let framed = BLOCK_SIZE.length() / 2.0 + OVERHANG;
    let beyond = (BLOCK_SIZE.length() / 2.0 + 0.1) / framed * (CELL_PIXELS / 2) as f32;
    let beyond = albedo_at(
        &texels,
        horizon.cell * CELL_PIXELS + UPPER + UVec2::new(beyond as u32, 0),
    );
    assert!(
        beyond[3] == 255 && beyond[0] > beyond[2],
        "past the mesh's own sphere the cell still shows the stretched block, red: {beyond:?}"
    );
    let past = past_edge(&texels, horizon.cell);
    assert!(
        past[3] == 0 && past[0] > past[2],
        "the texel just past the block's top shows nothing of it but keeps its red, for the reads \
         that blend across the edge: {past:?}"
    );
    let (red, blue) = (
        pixels_of(&seen, FAR_WINDOW, is_red),
        pixels_of(&seen, FAR_WINDOW, is_blue),
    );
    assert!(
        !red.is_empty() && !blue.is_empty() && mean_row(&red) < mean_row(&blue),
        "the camera sees the block's impostor the way up it stands, red over blue: red on rows \
         {:?}, blue on rows {:?}",
        rows(&red),
        rows(&blue)
    );

    let (mut again, image) = stand(gpu, field(), folder.path(), profile.path(), NEAR);
    let near = picture(&mut again, &image);
    for (what, wanted) in [
        ("the painted block", is_painted as fn([u8; 3]) -> bool),
        ("the plain block", is_magenta),
    ] {
        let far = pixels_of(&seen, FAR_WINDOW, wanted);
        let close = pixels_of(&near, NEAR_WINDOW, wanted);
        assert!(
            !far.is_empty() && !close.is_empty(),
            "{what} shows from both eyes: {} pixels far, {} near",
            far.len(),
            close.len()
        );
        let (far, close) = (mean_luma(&far), mean_luma(&close));
        assert!(
            (far - close).abs() <= ALIKE * close,
            "{what}'s impostor is as bright as its mesh seen from the same side: {far} far \
             against {close} near"
        );
    }
    for (path, bytes) in written {
        let still = std::fs::metadata(&path).expect("the atlas file");
        assert!(
            still.permissions().readonly() && std::fs::read(&path).ok() == Some(bytes),
            "the atlas was read, not baked and written again: {}",
            path.display()
        );
    }
    assert_eq!(
        again.world().resource::<ImpostorStore>().pending(),
        0,
        "every impostor stands"
    );
    let content = again.world().resource::<Content>().clone();
    for name in ["block", "plain"] {
        let prop = content
            .by_path::<PropDef>(&path("prop", name))
            .expect("the prop loads");
        let key = PropKinds::key(&content, prop);
        let kept = KindSeenFromAbove::kept(&key);
        let work = again.world().resource::<Work>().clone();
        let asked = again
            .world_mut()
            .resource_mut::<PropKinds>()
            .ask(&work, (&key, &content, prop));
        assert!(
            matches!((&kept, &asked), (Some(kept), PropKindAsked::Seen(seen)) if **seen == *kept),
            "how the {name} is seen from above is kept under the profile, and the next start \
             knows it as it is kept"
        );
    }
}

/// Room for one atlas and not for two.
const ONE_ATLAS: Bytes = Bytes::mebibytes(1);

/// The impostors' pool bounded to one atlas for as long as this lives.
struct PoolBound;

impl PoolBound {
    fn of_one_atlas() -> PoolBound {
        IMPOSTORS.bound(ONE_ATLAS);
        PoolBound
    }
}

impl Drop for PoolBound {
    fn drop(&mut self) {
        IMPOSTORS.bound(Bytes(0));
    }
}

/// A prop that varies shows each of its instances in a colour of its own, alike near and far: a
/// field of green blocks whose hue may stray as far as a cyan or a yellow shows its blocks in
/// hues spread far wider than a field of the same blocks that doesn't vary, whether the camera
/// stands near enough to see their meshes or far enough off to see their impostors.
#[test]
fn a_prop_that_varies_shows_each_instance_in_a_colour_of_its_own_alike_near_and_far() {
    let alone = crate::gpu::alone();
    let gpu = &alone.gpu;
    let profile = tempfile::tempdir().expect("a scratch profile");
    let spread = |varies: bool, eye: Vec3, window: u32| {
        let folder = tempfile::tempdir().expect("a scratch folder");
        grove(varies).write_to(folder.path());
        let (mut app, image) = stand(gpu, grove(varies), folder.path(), profile.path(), eye);
        let seen = picture(&mut app, &image);
        let hues: Vec<f32> = pixels_of(&seen, window, is_vivid)
            .into_iter()
            .map(|(_, color)| hue(color))
            .collect();
        assert!(hues.len() > 20, "the blocks show from {eye}");
        let mean = hues.iter().sum::<f32>() / hues.len() as f32;
        (hues.iter().map(|hue| (hue - mean).powi(2)).sum::<f32>() / hues.len() as f32).sqrt()
    };
    for (what, eye, window) in [("near", NEAR, NEAR_WINDOW), ("far", FAR, FAR_WINDOW)] {
        let plain = spread(false, eye, window);
        let varied = spread(true, eye, window);
        assert!(
            varied > plain + STRAYS_AT_LEAST,
            "seen {what}, the varied blocks' hues spread wider than the plain ones': \
             {varied}° against {plain}°"
        );
    }
}

/// How far the hues of a field of blocks that vary by `GROVE_HUE` either way spread at least
/// past those of a field that doesn't, in degrees.
const STRAYS_AT_LEAST: f32 = 15.0;
/// How far the grove's blocks may turn their hue either way.
const GROVE_HUE: f32 = 60.0;

/// A field of small green blocks in rows round its middle, their hue varying by `GROVE_HUE`
/// either way if it `varies`.
fn grove(varies: bool) -> Game {
    let rows: Vec<String> = (0..32).map(|_| ".".repeat(32)).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let mut fields = json!({ "footprint": [] });
    if varies {
        fields["varies"] = json!({ "hue": GROVE_HUE, "brightness": 0.0 });
    }
    let blocks: Vec<serde_json::Value> = (0..5)
        .flat_map(|row| (0..5).map(move |column| (row, column)))
        .map(|(row, column)| {
            json!({
                "type": "thing",
                "prop": path("prop", "block"),
                "at": {
                    "x": BLOCK.x + 2.5 * (f64::from(column) - 2.0),
                    "y": BLOCK.y + 2.5 * (f64::from(row) - 2.0),
                },
            })
        })
        .collect();
    Game::new()
        .prop_of(
            "block",
            box_glb(Vec3::new(1.0, 1.5, 1.0), "paint", [0.1, 0.8, 0.1, 1.0]),
            fields,
        )
        .area("field", &Map::of(&rows), serde_json::Value::Array(blocks))
        .hero("field", 2.0, 2.0)
}

/// Whether `color` is coloured enough for its hue to tell: its channels far apart for how
/// bright it is.
fn is_vivid([r, g, b]: [u8; 3]) -> bool {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    high > 40 && f32::from(high - low) > 0.5 * f32::from(high)
}

/// The hue of `color` round the colour wheel, in degrees.
fn hue([r, g, b]: [u8; 3]) -> f32 {
    let [r, g, b] = [r, g, b].map(f32::from);
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let span = high - low;
    let sixth = if high == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if high == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    sixth * 60.0
}

/// `game`'s field, standing before a camera `eye` off the field's middle through the whole render
/// app on `profile` until nothing is readying: the app, kept so what it holds can be asked, and
/// the camera's picture.
fn stand(gpu: &Gpu, game: Game, folder: &Path, profile: &Path, eye: Vec3) -> (App, Handle<Image>) {
    let content = game.load();
    let id = content
        .by_path::<AreaDef>(&path("area", "field"))
        .expect("the field loads");
    let area =
        wait_for(|off| area::picture(&content, area::Pictured::Area(id), area::Kept::All, off))
            .expect("the field is pictured")
            .area;
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder);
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
    .insert_resource(Profile(profile.to_path_buf()))
    .add_plugins((WorldScenePlugin, VfxMaterialsPlugin, SceneryPlugin))
    .insert_resource(testkit::look())
    .insert_resource(content.clone())
    .insert_resource(VideoPreferences::default().at(Quality::Lowest))
    .insert_resource(CloudDrift::carried_for(0.0))
    .insert_resource(Daylight::Fixed)
    .init_resource::<RainField>()
    .init_resource::<Shelter>()
    .init_resource::<Listener>()
    .init_resource::<Read>()
    .add_observer(|read: On<ReadbackComplete>, mut taken: ResMut<Read>| {
        taken.0.push((read.entity, read.data.clone()));
    });
    while app.plugins_state() != PluginsState::Ready {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    assert!(
        settle(&mut app, Duration::from_secs(120), |app| {
            let world = app.world();
            scenery::shaders_ready(world, world.resource::<Content>(), &area)
        }),
        "the shaders compile"
    );
    let world = app.world_mut();
    let middle = Pos::new(FIELD / 2.0, FIELD / 2.0);
    let eye = ORIGIN.world_point(
        Pos::new(middle.x, middle.y + f64::from(eye.z)),
        Meters(f64::from(eye.y)),
    );
    let mut image = Image::new_target_texture(SIDE, SIDE, TextureFormat::Rgba8UnormSrgb, None);
    image.sampler = ImageSampler::linear();
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = world.resource_mut::<Assets<Image>>().add(image);
    world.spawn((
        Camera3d::default(),
        RenderTarget::Image(image.clone().into()),
        camera::lens(FOV, SIDE, SIDE),
        camera::picture(testkit::look().picture),
        Transform::from_translation(eye)
            .looking_at(ORIGIN.world_point(middle, Meters(0.0)), Vec3::Y),
    ));
    let stood = scenery::spawn(world, &content, &area, RenderLayers::default());
    scenery::view_from(
        world,
        stood,
        Sight {
            at: middle,
            reach: Meters(FIELD),
            horizon: None,
            lens: Lens::new(SIDE as f32, FOV),
            eyes: Eyes::standing(ORIGIN.world_space(eye), middle, Meters(0.0)),
        },
    );
    assert!(
        settle(&mut app, Duration::from_secs(240), |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        }),
        "the scenery stands whole, its impostors with it"
    );
    (app, image)
}

/// The camera's picture as the world stands now, four bytes a pixel, `SIDE` square.
fn picture(app: &mut App, image: &Handle<Image>) -> Vec<u8> {
    camera::forget_history(app.world_mut());
    let readback = app.world_mut().spawn(Readback::texture(image.clone())).id();
    assert!(
        settle(app, Duration::from_secs(60), |app| {
            app.world()
                .resource::<Read>()
                .0
                .iter()
                .any(|(entity, _)| *entity == readback)
        }),
        "the picture is read back"
    );
    let pixels = app
        .world_mut()
        .resource_mut::<Read>()
        .0
        .iter()
        .find(|(entity, _)| *entity == readback)
        .map(|(_, pixels)| pixels.clone())
        .expect("the picture");
    app.world_mut().despawn(readback);
    assert_eq!(
        pixels.len(),
        (SIDE * SIDE * 4) as usize,
        "a picture of {SIDE}² pixels"
    );
    pixels
}

/// What the camera read back, by the readback that asked for it.
#[derive(Resource, Default)]
struct Read(Vec<(Entity, Vec<u8>)>);

/// The pixels within `window` of the picture's middle that are `wanted`: each one's row and
/// colour.
fn pixels_of(pixels: &[u8], window: u32, wanted: impl Fn([u8; 3]) -> bool) -> Vec<(u32, [u8; 3])> {
    let middle = SIDE / 2;
    (middle - window..middle + window)
        .flat_map(|row| (middle - window..middle + window).map(move |column| (row, column)))
        .filter_map(|(row, column)| {
            let at = ((row * SIDE + column) * 4) as usize;
            let color = [pixels[at], pixels[at + 1], pixels[at + 2]];
            wanted(color).then_some((row, color))
        })
        .collect()
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > b.saturating_add(40) && r > g.saturating_add(40)
}

fn is_blue([r, g, b]: [u8; 3]) -> bool {
    b > r.saturating_add(40) && b > g.saturating_add(40)
}

fn is_painted(color: [u8; 3]) -> bool {
    is_red(color) || is_blue(color)
}

fn is_magenta([r, g, b]: [u8; 3]) -> bool {
    r > g.saturating_add(40) && b > g.saturating_add(40)
}

fn rows(pixels: &[(u32, [u8; 3])]) -> Vec<u32> {
    pixels.iter().map(|(row, _)| *row).collect()
}

fn mean_row(pixels: &[(u32, [u8; 3])]) -> f32 {
    rows(pixels).iter().sum::<u32>() as f32 / pixels.len() as f32
}

fn mean_luma(pixels: &[(u32, [u8; 3])]) -> f32 {
    pixels
        .iter()
        .map(|(_, [r, g, b])| 0.299 * f32::from(*r) + 0.587 * f32::from(*g) + 0.114 * f32::from(*b))
        .sum::<f32>()
        / pixels.len() as f32
}

fn field() -> Game {
    let rows: Vec<String> = (0..32).map(|_| ".".repeat(32)).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    Game::new()
        .shader_with(
            "red",
            json!({
                "stage": PROP,
                "reach": "spread",
                "params": { "spread": { "default": OVERHANG, "min": 0.0, "max": 10.0 } },
            }),
            &format!(
                "fn vfx(uv: vec2<f32>) -> vec4<f32> {{\n    let paint = select(vec4<f32>(0.0, 0.0, 1.0, 1.0), vec4<f32>(1.0, 0.0, 0.0, 1.0), local().y > {:?});\n    return paint * vec4<f32>(light(), 1.0);\n}}\nfn sway(world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {{\n    return world + screen_right() * local().x / {:?} * {OVERHANG:?};\n}}\n",
                BLOCK_SIZE.y / 2.0,
                BLOCK_SIZE.x / 2.0
            ),
        )
        .row(
            "material",
            "red",
            json!({ "drawn_by": { "shader": path("shader", "red") } }),
        )
        .prop_of(
            "block",
            box_glb(BLOCK_SIZE, "paint", [0.1, 0.2, 1.0, 1.0]),
            json!({
                "footprint": [],
                "materials": { "paint": path("material", "red") },
            }),
        )
        .prop_of(
            "plain",
            box_glb(PLAIN_SIZE, "paint", [1.0, 0.0, 1.0, 1.0]),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::of(&rows),
            json!([
                { "type": "thing", "prop": path("prop", "block"), "at": { "x": BLOCK.x, "y": BLOCK.y } },
                { "type": "thing", "prop": path("prop", "plain"), "at": { "x": PLAIN.x, "y": PLAIN.y } },
            ]),
        )
        .hero("field", 2.0, 2.0)
}

/// The atlas files under `profile` that read whole, sorted by path, each with the texels its
/// blocks show.
fn kept_atlases(profile: &Path) -> Vec<(std::path::PathBuf, ImpostorTexels)> {
    let mut folders = vec![profile.to_path_buf()];
    let mut kept = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Some(texels) = std::fs::read(&path)
                .ok()
                .and_then(|file| ImpostorBlocks::from_file(&file))
                .map(|blocks| blocks.texels())
            {
                kept.push((path, texels));
            }
        }
    }
    kept.sort_by(|(a, _), (b, _)| a.cmp(b));
    kept
}

/// The albedo and coverage at the middle of `cell`.
fn middle_of(texels: &ImpostorTexels, cell: UVec2) -> [u8; 4] {
    albedo_at(texels, cell * CELL_PIXELS + UVec2::splat(CELL_PIXELS / 2))
}

/// The albedo and coverage a pixel in from `cell`'s top left corner.
fn corner_of(texels: &ImpostorTexels, cell: UVec2) -> [u8; 4] {
    albedo_at(texels, cell * CELL_PIXELS + UVec2::ONE)
}

/// The first uncovered texel up the middle column of `cell` from its middle.
fn past_edge(texels: &ImpostorTexels, cell: UVec2) -> [u8; 4] {
    (0..CELL_PIXELS / 2)
        .rev()
        .map(|row| {
            albedo_at(
                texels,
                cell * CELL_PIXELS + UVec2::new(CELL_PIXELS / 2, row),
            )
        })
        .find(|texel| texel[3] == 0)
        .expect("the block ends within its cell")
}

fn albedo_at(texels: &ImpostorTexels, at: UVec2) -> [u8; 4] {
    let index = ((at.y * ATLAS_PIXELS + at.x) * 4) as usize;
    texels.albedo[index..index + 4]
        .try_into()
        .expect("four bytes a pixel")
}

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
