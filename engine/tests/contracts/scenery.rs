use engine::systems::area::stages::{COVER, PROP};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use bevy::animation::AnimationPlugin;
use bevy::asset::AssetPlugin;
use bevy::camera::visibility::{RenderLayers, VisibilityPlugin};
use bevy::gltf::{Gltf, GltfPlugin};
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats, ImageLoader};
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::{CascadeShadowConfig, DirectionalLightTexture};
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy::shader::{Shader, ShaderLoader};
use bevy::world_serialization::WorldSerializationPlugin;
use engine::core::content::Content;
use engine::core::ground::{self, Heightfield, PaintMap};
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::camera::{self, Lens};
use engine::core::render::video::{PropDetail, ShadowQuality, VideoPreferences};
use engine::core::render::world::clouds::CloudSheet;
use engine::core::render::world::cover::CoverMaterial;
use engine::core::render::world::gpu::arena::{InstanceRecord, PROP_INSTANCES};
use engine::core::render::world::gpu::clipmap::GroundClipmap;
use engine::core::render::world::lights::{self, ShadowReach};
use engine::core::render::world::lod::{self, GRAIN_PIXELS};
use engine::core::render::world::sky::Daylight;
use engine::core::render::world::{self, WorldScenePlugin};
use engine::core::render::{RenderOrigin, View};
use engine::core::units::{Bytes, Degrees, MeterSize, Meters};
use engine::core::vfx::render::VfxMaterialsPlugin;
use engine::core::work::{Work, WorkKind, WorkUnderWay, wait_for};
use engine::systems::area::scenery::{CloudShade, Eyes, Restood, ShapedGround, Sight};
use engine::systems::area::{self, Area, PropDef, Weather, scenery};
use serde_json::json;
use testkit::{Game, Map, box_footprint, box_glb, path, plain_png};

/// How many pebbles and blades a square metre of the field's turf holds.
const SOWN: [f32; 2] = [7.0, 0.64];

/// A game whose field is `map` with `scene` on it, its turf strewn with `pebbles` and `blades` to
/// a square metre.
fn strewn_field([pebbles, blades]: [f32; 2], map: &Map, scene: serde_json::Value) -> Game {
    Game::new()
        .shader_on("meadow", COVER)
        .prop("pebble", json!([]))
        .prop("tuft", json!([]))
        .area("field", map, scene)
        .hero("field", 1.0, 1.0)
        .edit("terrain", testkit::TURF, |row| {
            row["litter"] = json!({
                "drawn_by": { "shader": path("shader", "meadow") },
                "seed": 7,
                "layers": [{
                    "props": [{ "prop": path("prop", "pebble") }],
                    "per_square_meter": pebbles,
                    "size": [0.2, 0.4],
                    "tint": [[60, 120, 50, 255], [90, 160, 70, 255]],
                }, {
                    "blade": { "width": 0.05, "height": 0.3 },
                    "per_square_meter": blades,
                    "size": [0.8, 1.2],
                    "tint": [[60, 120, 50, 255], [90, 160, 70, 255]],
                }],
            })
        })
}

/// A field holding `scene`, with a kind of house of stone to lay, their doors boxes.
pub fn housed(scene: serde_json::Value) -> Game {
    let stone = path("material", "stone");
    strewn_field(SOWN, &Map::open(128, 16), scene)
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
            box_glb(Vec3::new(2.0, 2.2, 0.1), "paint", [1.0, 0.0, 0.0, 1.0]),
            json!({
                "footprint": [],
                "opening": {},
            }),
        )
}

/// What a client's world holds, as the counts of every kind of asset scenery is made of, the
/// vertices of all its meshes, and its entities.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    meshes: usize,
    vertices: usize,
    images: usize,
    materials: usize,
    covers: usize,
    models: usize,
    air: usize,
    entities: u32,
}

fn held(app: &App) -> Held {
    let world = app.world();
    let meshes = world.resource::<Assets<Mesh>>();
    Held {
        meshes: meshes.len(),
        vertices: meshes.iter().map(|(_, mesh)| mesh.count_vertices()).sum(),
        images: world.resource::<Assets<Image>>().len(),
        materials: world.resource::<Assets<StandardMaterial>>().len(),
        covers: world.resource::<Assets<CoverMaterial>>().len(),
        models: world.resource::<Assets<Gltf>>().len(),
        air: world.resource::<Assets<ScatteringMedium>>().len(),
        entities: world.entities().count_spawned(),
    }
}

/// A client's world drawing `game`'s field, written to `folder`.
fn client(game: Game, folder: &Path) -> (App, Arc<Area>) {
    let (content, area) = picture(game, folder);
    (client_of(&content, folder), area)
}

/// A client's world to draw areas of `content`, a game kept in `folder`, in.
pub fn client_of(content: &Content, folder: &Path) -> App {
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder);
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        AnimationPlugin,
        GltfPlugin::default(),
        bevy::mesh::MeshPlugin,
        TransformPlugin,
        VisibilityPlugin,
    ))
    .insert_resource(CompressedImageFormatSupport(CompressedImageFormats::NONE))
    .init_asset::<Shader>()
    .init_asset_loader::<ShaderLoader>()
    .init_asset::<Image>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::NONE))
    .init_asset::<StandardMaterial>()
    .init_asset::<ScatteringMedium>()
    .add_plugins((
        bevy::pbr::PbrPlugin::default(),
        VfxMaterialsPlugin,
        WorldScenePlugin,
        scenery::SceneryPlugin,
    ))
    .insert_resource(testkit::look())
    .insert_resource(content.clone());
    app.finish();
    app.cleanup();
    app.update();
    app
}

pub fn stand(app: &mut App, area: &Arc<Area>) -> scenery::Scenery {
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, area, RenderLayers::default());
    let bounds = area.size.bounds();
    scenery::view_from(
        app.world_mut(),
        stood,
        overhead(
            bounds.center(),
            Meters(bounds.size.width.hypot(bounds.size.height)),
            10.0,
        ),
    );
    settle(app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    stood
}

fn clear(app: &mut App, stood: scenery::Scenery, to: &Held) {
    scenery::despawn(app.world_mut(), stood);
    settle(app, |app| held(app) == *to);
}

/// What `stood` comes to when asked to stand `area` of `content` in place of what it stands, once
/// what both stand alike is worked out.
pub fn restand(
    app: &mut App,
    stood: &mut scenery::Scenery,
    content: &Content,
    area: &Arc<Area>,
) -> Restood {
    let mut restood = Restood::Standing;
    testkit::until(app, |app| {
        restood = scenery::restand(app.world_mut(), stood, content, area);
        restood != Restood::Standing
    });
    restood
}

/// Steps the world until `done`, then a few frames more for what follows from it.
pub fn settle(app: &mut App, done: impl FnMut(&mut App) -> bool) {
    testkit::until(app, done);
    for _ in 0..4 {
        app.update();
    }
}

/// A picture lit without clouds beside a view under a storm, as an editor lights a still of
/// something for a list, leaves the storm's shadows over the view, and lies in none itself.
#[test]
fn a_view_lit_without_clouds_leaves_the_clouds_over_the_one_beside_it() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, area) = client(housed(json!([])), folder.path());
    let (viewed, still) = (stand(&mut app, &area), stand(&mut app, &area));
    let eye = Transform::from_xyz(8.0, 12.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y);
    let camera = (Camera3d::default(), eye);
    let camera = app.world_mut().spawn(camera).id();
    let fair = Weather::breezy();
    let storm = Weather {
        clouds: 1.0,
        water: 1.0,
        ..fair
    };
    let mut light = |stood, weather: Weather, shade| {
        let lit = (&weather, &weather.cloud_cover(), shade);
        let hour = Daylight::Fixed;
        scenery::light(
            app.world_mut(),
            &area,
            lit,
            weather.wind,
            hour,
            stood,
            camera,
        );
        let world = app.world();
        let sun = stood.sun.expect("a sun");
        let shaded = world.entity(sun).contains::<DirectionalLightTexture>();
        let sheet = world.resource::<CloudSheet>();
        (shaded, sheet.shade_over(Vec3::ZERO, DVec2::ZERO))
    };
    let (shaded, storms) = light(viewed, storm, CloudShade::Falls);
    assert!(shaded && storms > 0.1, "the storm shades it: {storms}");
    assert_eq!(light(still, fair, CloudShade::LeftOut), (false, storms));
    let (shaded, _) = light(still, fair, CloudShade::Falls);
    assert!(shaded, "the clouds come over it once it lies under them");
}

/// A run of edits, each made while the scenery works out the one before, shows every one of them in
/// its turn and ends on the last: none keeps the scenery from the others, however fast they come.
/// Each is drawn by its own code, the world going on with the edits after it meanwhile.
#[test]
fn a_run_of_edits_shows_each_in_turn_and_ends_on_the_last() {
    let field = |at: u32, code: u32| {
        let tuft = json!({ "type": "thing", "prop": path("prop", "tuft"), "at": { "x": 8 + at, "y": 8.0 } });
        let size = ground::GroundSize {
            width: 128,
            height: ground::MIN_SIDE,
        };
        let mut lies = Heightfield::new(size, testkit::HEIGHTS);
        lies.set_samples((0, 0), 8, 8, |_, _| Some(Meters(f64::from(at))));
        let blank = COVER.spec().blank;
        let source = format!("{blank}\nconst EDITED: u32 = {code}u;\n");
        strewn_field(SOWN, &Map::open(128, 16), json!([tuft]))
            .ground("field", &lies)
            .shader_of("meadow", COVER, &source)
    };
    let shown_of = |recoded: bool| {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (mut app, area) = client(field(0, 0), folder.path());
        let mut stood = stand(&mut app, &area);
        let edits = (1..=4).map(|edit| {
            let folder = tempfile::tempdir().expect("a scratch folder");
            let game = field(edit, if recoded { edit } else { 0 });
            let (content, area) = picture(game, folder.path());
            (content, area, folder)
        });
        let edits: Vec<_> = edits.collect();
        let mut shown = Vec::new();
        let last = edits.last().expect("an edit");
        for (content, area, _) in edits.iter().chain(std::iter::repeat_n(last, 2)) {
            app.insert_resource(content.clone());
            app.update();
            scenery::restand(app.world_mut(), &mut stood, content, area);
            let stands = scenery::standing_of(app.world(), stood).expect("it stands");
            let edit = (edits.iter()).position(|(_, area, _)| Arc::ptr_eq(area, stands));
            if let Some(edit) = edit.filter(|edit| shown.last() != Some(edit)) {
                shown.push(edit);
            }
            let work = app.world().resource::<Work>();
            while work.at_rest().is_none() {
                std::thread::yield_now();
            }
        }
        shown
    };
    for recoded in [false, true] {
        assert_eq!(shown_of(recoded), [0, 1, 2, 3], "recoded: {recoded}");
    }
}

/// A scenery comes to stand by the shaders of its own game, though the world goes on to a game
/// without them before it has: an edit that stands it anew is shown whatever is edited next.
#[test]
fn a_scenery_comes_to_stand_by_its_own_games_shaders_whatever_the_world_goes_on_to() {
    let [folder, next] = [(); 2].map(|()| tempfile::tempdir().expect("a scratch folder"));
    let house = json!({
        "type": "building", "building": path("building", "house"),
        "at": { "x": 8.0, "y": 4.0 },
        "storeys": [{
            "rooms": [[[0, 0], [16, 0], [16, 12], [0, 12]]],
            "openings": [{ "at": [8, 0] }],
        }],
    });
    let (mut app, area) = client(housed(json!([house])), folder.path());
    let bare = strewn_field(SOWN, &Map::open(128, 16), json!([]));
    let (without, _) = picture(bare, next.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    app.insert_resource(without);
    let sight = overhead(Pos::new(12.0, 8.0), Meters(64.0), 10.0);
    scenery::view_from(app.world_mut(), stood, sight);
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    assert_eq!(scenery::shortfalls(app.world()).total().missing, 0);
    assert!(
        scenery::arena_props(app.world(), stood) > 0,
        "the house stands"
    );
}

/// What stands of an area follows the view: its props and the copies its covers strew stand in
/// the scenery's arena chunk by chunk as the view reaches them, counted as missing until they do,
/// and the blades they grow stand within the view's reach; all go as the view leaves them behind.
/// Its ground stands finer near the view than far from it, and the copies the view takes in from
/// afar stand thinned as the view shows them, fewer than near and none too small to show, those
/// standing until what replaces them does, so a long field costs what the view takes in, not
/// what the field holds.
#[test]
fn an_areas_scenery_stands_what_the_view_takes_in_and_lets_go_of_what_it_leaves() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let game = strewn_field(
        SOWN,
        &Map::open(512, 16),
        json!((0..8).map(|index| json!({ "type": "thing", "prop": path("prop", "tuft"), "at": { "x": 488.0 + index as f32, "y": 8.0 } })).collect::<Vec<_>>()),
    );
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let reach = Meters(64.0);
    let view = |app: &mut App, sight: Sight| {
        scenery::view_from(app.world_mut(), stood, sight);
        settle(app, |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
        assert_eq!(
            scenery::shortfalls(app.world()).total().missing,
            0,
            "the view's props all stand"
        );
        (
            scenery::arena_props(app.world(), stood),
            scenery::arena_copies(app.world(), stood),
        )
    };

    let (tufts, pebbles) = view(&mut app, overhead(Pos::new(16.0, 8.0), reach, 10.0));
    let west = held(&app);
    let west_blades = scenery::grass_blades(app.world(), stood);
    assert!(west_blades > 0, "the turf grows its blades round the view");
    let (near, far) = (
        ground_stride_at(&mut app, 16.0),
        ground_stride_at(&mut app, 480.0),
    );
    assert!(
        far > near,
        "the ground stands coarser far from the view: a sample in {far} far off, in {near} near"
    );
    assert_eq!(tufts, 0, "no tuft stands far east of the view");
    assert!(pebbles > 0, "the pebbles strewn round the view stand");

    let (tufts, east_pebbles) = view(&mut app, overhead(Pos::new(496.0, 8.0), reach, 10.0));
    assert_eq!(tufts, 8, "the tufts stand once the view reaches them");
    let nodes = (0..16).map(|node| format!("/{node}"));
    let standing = scenery::instances_of(app.world(), stood, nodes);
    let origins: HashSet<String> = standing
        .iter()
        .filter_map(|&instance| scenery::origin_of(app.world(), stood, instance))
        .collect();
    assert_eq!(
        (standing.len(), origins),
        (8, (0..8).map(|node| format!("/{node}")).collect()),
        "each standing tuft names the node it was written as"
    );
    let third = scenery::instances_of(app.world(), stood, ["/3"]);
    assert_eq!(
        third
            .iter()
            .map(|&instance| scenery::origin_of(app.world(), stood, instance))
            .collect::<Vec<_>>(),
        [Some("/3".to_owned())],
        "a node outlined singles out the one tuft it stands"
    );
    assert!(
        east_pebbles > 0,
        "the pebbles strewn east stand once the view reaches them"
    );

    let (tufts, back) = view(&mut app, overhead(Pos::new(16.0, 8.0), reach, 10.0));
    assert_eq!(
        (
            tufts,
            back,
            held(&app),
            scenery::grass_blades(app.world(), stood)
        ),
        (0, pebbles, west, west_blades),
        "back west, the tufts, the pebbles and the blades the east grew are gone again"
    );

    // A pebble spans a pixel or two seen from 1500 m through the long lens, so the GPU keeps but
    // some of them there, and less than a pixel from 20 km, so none shows at all.
    let (_, thinned) = view(&mut app, overhead(Pos::new(496.0, 8.0), reach, 1500.0));
    assert!(
        thinned > 0 && thinned < east_pebbles,
        "seen from farther, the same ground keeps fewer of its pebbles: {thinned} of {east_pebbles}"
    );
    let (_, unseen) = view(&mut app, overhead(Pos::new(496.0, 8.0), reach, 20_000.0));
    assert_eq!(unseen, 0, "from high above, the pebbles don't stand");

    view(&mut app, overhead(Pos::new(496.0, 8.0), reach, 1500.0));
    scenery::view_from(
        app.world_mut(),
        stood,
        overhead(Pos::new(496.0, 8.0), reach, 10.0),
    );
    settle(&mut app, |app| {
        assert!(
            scenery::arena_copies(app.world(), stood) >= thinned,
            "coming near, the thinned pebbles stand until all of them do"
        );
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    assert_eq!(
        scenery::arena_copies(app.world(), stood),
        east_pebbles,
        "near again, every pebble stands as it did"
    );
}

/// A scenery takes in its area as an edit leaves it in place of standing anew: a prop moved
/// across the field, taken away, or of a kind the area stood none of stands where it now does or
/// goes, while every other prop and all that grows on the ground keep standing as they stood,
/// however the props before and after them in the scene changed; a
/// scatter under an object put down stands without what the object's ground now clears, and a
/// house laid stands whole, its door too, however far along its walls it stands, and one whose
/// walls are of a kind changed since stands as they are now. On the ground that stood it stands at
/// once, and the ground is drawn anew only where its files come to say otherwise. An area of a game
/// that differs in what only standing anew takes in, the kinds of prop there are, is refused and
/// changes nothing.
#[test]
fn a_scenery_takes_in_its_area_edited_standing_anew_only_what_the_edit_changed() {
    let tufts = |at: &[f32]| {
        json!(at
            .iter()
            .map(|x| json!({ "type": "thing", "prop": path("prop", "tuft"), "at": { "x": x, "y": 8.0 } }))
            .collect::<Vec<_>>())
    };
    let field = |scene| strewn_field(SOWN, &Map::open(128, 16), scene).prop("stone", json!([]));
    let folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, area) = client(field(tufts(&[41.0, 8.0, 9.0, 40.0])), folder.path());
    let mut stood = stand(&mut app, &area);
    let root = stood;
    let standing = |app: &App, node: &str| scenery::instances_of(app.world(), root, [node]);
    let kept = (standing(&app, "/1"), standing(&app, "/2"));
    let copies = scenery::arena_copies(app.world(), stood);
    let blades = scenery::grass_blades(app.world(), stood);
    assert_eq!(scenery::arena_props(app.world(), stood), 4);

    let edited_folder = tempfile::tempdir().expect("a scratch folder");
    let mut edited_scene = tufts(&[100.0, 8.0, 9.0]);
    if let serde_json::Value::Array(nodes) = &mut edited_scene {
        nodes.push(
            json!({ "type": "thing", "prop": path("prop", "stone"), "at": { "x": 60.0, "y": 8.0 } }),
        );
    }
    let (content, edited) = picture(field(edited_scene), edited_folder.path());
    assert_eq!(
        restand(&mut app, &mut stood, &content, &edited),
        Restood::Stood
    );
    app.update();
    assert_eq!(
        scenery::shortfalls(app.world()).total().missing,
        0,
        "what stood where the view looks stands on while the edit is taken in"
    );
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    assert_eq!(
        (
            scenery::arena_props(app.world(), stood),
            standing(&app, "/0").len(),
            standing(&app, "/3").len(),
        ),
        (4, 1, 1),
        "the moved tuft and the new stone stand where they now do, and the tuft taken away is gone"
    );
    assert_eq!(
        (
            (standing(&app, "/1"), standing(&app, "/2")),
            scenery::arena_copies(app.world(), stood),
            scenery::grass_blades(app.world(), stood),
        ),
        (kept, copies, blades),
        "the tufts the edit left alone and all that grows keep standing as they stood"
    );

    let raised = |to: f64| {
        let mut ground = Heightfield::new(area.ground_size(), testkit::HEIGHTS);
        ground.set_samples((0, 0), 8, 8, |_, _| Some(Meters(to)));
        field(tufts(&[100.0, 8.0, 9.0, 40.0])).ground("field", &ground)
    };
    for (case, to, comes) in [
        ("a corner raised", 1.0, true),
        ("raised higher", 2.0, true),
        ("the same ground", 2.0, false),
    ] {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (content, area) = picture(raised(to), folder.path());
        let read = samples_read(&mut app);
        assert_eq!(
            restand(&mut app, &mut stood, &content, &area),
            Restood::Stood
        );
        settle(&mut app, |app| !scenery::standing(app.world_mut()));
        let more = samples_read(&mut app) - read;
        assert_eq!(more > 0, comes, "{case}");
        assert!(more < read / 4, "{case}: all the ground is drawn anew");
    }

    let edited = || field(tufts(&[8.0, 9.0, 100.0]));
    let taller = box_glb(Vec3::new(0.2, 3.0, 0.2), "paint", [0.0, 1.0, 0.0, 1.0]);
    let cases = [
        (
            "a tuft of another shape",
            edited().prop_of("tuft", taller, json!({ "footprint": [] })),
            (Restood::Stood, 3),
        ),
        (
            "a kind of prop more in the game",
            edited().prop("zither", json!([])),
            (Restood::Stood, 3),
        ),
        (
            "a rarity, which no area shows",
            edited().rarity("fine", json!({})),
            (Restood::Stood, 3),
        ),
    ];
    for (case, game, comes_to) in cases {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let (content, area) = picture(game, folder.path());
        let restood = restand(&mut app, &mut stood, &content, &area);
        settle(&mut app, |app| !scenery::standing(app.world_mut()));
        let props = scenery::arena_props(app.world(), stood);
        assert_eq!((restood, props), comes_to, "{case}");
    }

    let strewn = |shed: bool| {
        let mut scene = vec![json!({
            "type": "place",
        "outlines": [testkit::box_border([56.0, -0.5, 16.0, 16.0])],
        "scatter": { "props": [path("prop", "tuft")], "per_square_meter": 0.5, "seed": 3 },
        })];
        if shed {
            scene.push(json!({
                "type": "thing",
                "at": { "x": 64.0, "y": 8.0 },
                "prop": path("prop", "shed"),
            }));
        }
        field(json!(scene)).prop("shed", box_footprint(8.0, 8.0))
    };
    let open_folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, open) = client(strewn(false), open_folder.path());
    let bare = held(&app);
    let mut stood = stand(&mut app, &open);
    let standing = held(&app);
    assert!(
        standing.meshes > bare.meshes && standing.entities > bare.entities,
        "the field stands: {standing:?} over {bare:?}"
    );
    let shed_folder = tempfile::tempdir().expect("a scratch folder");
    let (content, shed) = picture(strewn(true), shed_folder.path());
    assert!(
        shed.props_within(shed.size.bounds()).len() < open.props_within(open.size.bounds()).len(),
        "the shed stands where the tufts are strewn"
    );
    assert_eq!(
        restand(&mut app, &mut stood, &content, &shed),
        Restood::Stood
    );
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    assert_eq!(
        scenery::arena_props(app.world(), stood) as usize,
        shed.props_within(shed.size.bounds()).len(),
        "an object put down over a scatter clears the tufts from under it"
    );

    clear(&mut app, stood, &bare);
    let again = stand(&mut app, &open);
    assert_eq!(
        held(&app),
        standing,
        "a scenery that goes lets go of all it held, and stands again as it stood"
    );
    clear(&mut app, again, &bare);

    let house = json!([{
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": 24.0, "y": 4.0 },
        "storeys": [{
            "rooms": [[[0, 0], [32, 0], [32, 12], [0, 12]]],
            "openings": [{ "at": [28, 0] }],
        }],
    }]);
    let unbuilt_folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, unbuilt) = client(housed(json!([])), unbuilt_folder.path());
    let mut stood = stand(&mut app, &unbuilt);
    let built_folder = tempfile::tempdir().expect("a scratch folder");
    let (content, built) = picture(housed(house.clone()), built_folder.path());
    assert_eq!(
        restand(&mut app, &mut stood, &content, &built),
        Restood::Stood
    );
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    let laid = scenery::instances_of(app.world(), stood, ["/0"]).len();
    let whole_folder = tempfile::tempdir().expect("a scratch folder");
    let (mut app, whole) = client(housed(house), whole_folder.path());
    let stood = stand(&mut app, &whole);
    assert_eq!(
        laid,
        scenery::instances_of(app.world(), stood, ["/0"]).len(),
        "a house laid stands as whole as one that stood from the start"
    );
}

/// Props seen from afar thin out with distance as the view shows them, down to none where one
/// is too small to show: past the reach of the props standing whole, in the wider nodes of the
/// tree, as many still stand as the view draws there, ever fewer, rather than end at a line. A
/// view that stands still stands them once their models are known.
#[test]
fn props_seen_from_afar_thin_out_with_distance_rather_than_end_at_a_line() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let leaf = [0.2, 0.6, 0.2, 1.0];
    let mut scene: Vec<serde_json::Value> = vec![json!({
        "type": "thing", "prop": path("prop", "landmark"), "at": { "x": 4.0, "y": 4.0 },
    })];
    for &off in BANDS.iter().chain([&TOO_FAR]) {
        scene.push(json!({
            "type": "place",
"outlines": [testkit::box_border([EYE.x + off, 0.0, BAND_WIDTH, BAND_DEPTH])],
"scatter": { "props": [path("prop", "shrub")], "per_square_meter": SHRUBS_PER_SQUARE_METER, "seed": 5 },
        }));
    }
    let game = Game::new()
        .prop_of(
            "shrub",
            testkit::box_glb(bevy::math::Vec3::splat(SHRUB as f32), "leaf", leaf),
            json!({ "footprint": [] }),
        )
        .prop_of(
            "landmark",
            testkit::box_glb(bevy::math::Vec3::new(4.0, LANDMARK, 4.0), "leaf", leaf),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::open(FIELD_LENGTH, FIELD_DEPTH as usize),
            json!(scene),
        )
        .hero("field", 1.0, 1.0);
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let lens = Lens::new(720.0, Degrees(60.0));
    scenery::view_from(
        app.world_mut(),
        stood,
        Sight {
            at: EYE,
            reach: Meters(REACH),
            covered: Meters(1.0e6),
            horizon: None,
            lens,
            eyes: Eyes::standing(bevy::math::DVec3::new(EYE.x, 2.0, EYE.y), EYE, Meters(0.0)),
        },
    );
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    for (index, &off) in BANDS.iter().enumerate() {
        let origin = format!("/{}", index + 1);
        let standing = scenery::props_standing_for(app.world(), stood, &origin);
        let farthest = Meters((off + BAND_WIDTH).hypot(FIELD_DEPTH / 2.0));
        let across = SHRUB as f32 * lens.pixels_per_meter(farthest);
        let shown = lod::share_drawn(f64::from(across / GRAIN_PIXELS));
        let strewn = SHRUBS_PER_SQUARE_METER * BAND_WIDTH * BAND_DEPTH;
        let least = (strewn * shown / 2.0).max(1.0);
        assert!(
            standing as f64 >= least,
            "{standing} shrubs stand {off} m off the eye, of at least {least:.0} the view shows \
             there"
        );
    }
    let origin = format!("/{}", BANDS.len() + 1);
    let standing = scenery::props_standing_for(app.world(), stood, &origin);
    assert_eq!(
        standing, 0,
        "no shrub stands {TOO_FAR} m off the eye, where one spans an eighth of a pixel"
    );
}

/// What a view draws of ground it nears is drawn all the while: a wood far off stands in a wide
/// node of the tree, and as the view comes nearer and finer nodes take its ground over, no frame
/// draws fewer of its trees than the frame before the step did, until, near it, every tree it
/// strews is drawn; and no fewer either on the way back out, than stand once the view is back.
#[test]
fn a_wood_far_off_stays_drawn_while_finer_nodes_take_its_ground_over() {
    const WOOD: f64 = 1200.0;
    const WOOD_WIDTH: f64 = 256.0;
    const WOOD_DEPTH: f64 = 63.0;
    const TREES_PER_SQUARE_METER: f64 = 0.02;
    let folder = tempfile::tempdir().expect("a scratch folder");
    let leaf = [0.2, 0.6, 0.2, 1.0];
    let game = Game::new()
        .prop_of(
            "pine",
            testkit::box_glb(bevy::math::Vec3::new(2.0, 10.0, 2.0), "leaf", leaf),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::open(2048, 64),
            json!([{
                "type": "place",
"outlines": [testkit::box_border([WOOD, 0.0, WOOD_WIDTH, WOOD_DEPTH])],
"scatter": { "props": [path("prop", "pine")], "per_square_meter": TREES_PER_SQUARE_METER, "seed": 3 },
            }]),
        )
        .hero("field", 1.0, 1.0);
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let lens = Lens::new(720.0, Degrees(60.0));
    let sight = |east: f64| {
        let at = Pos::new(east, 32.0);
        Sight {
            at,
            reach: Meters(48.0),
            covered: Meters(1.0e6),
            horizon: None,
            lens,
            eyes: Eyes::standing(bevy::math::DVec3::new(at.x, 2.0, at.y), at, Meters(0.0)),
        }
    };
    let drawn = |app: &App| scenery::props_standing_for(app.world(), stood, "/0");
    let stands =
        |app: &mut App| !scenery::standing(app.world_mut()) && !world::readying(app.world_mut());
    scenery::view_from(app.world_mut(), stood, sight(64.0));
    settle(&mut app, stands);
    let from_afar = drawn(&app);
    assert!(from_afar > 0, "the wood shows from over a kilometre off");
    let mut before = from_afar;
    let steps: Vec<f64> = (1..=18).map(|step| 64.0 + f64::from(step) * 64.0).collect();
    for &east in &steps {
        scenery::view_from(app.world_mut(), stood, sight(east));
        testkit::until(&mut app, |app| {
            let now = drawn(app);
            assert!(
                now >= before,
                "nearing the wood, {now} of its trees are drawn {east} m east, of the {before} \
                 drawn before the step"
            );
            stands(app)
        });
        before = drawn(&app);
    }
    let strewn = (TREES_PER_SQUARE_METER * WOOD_WIDTH * WOOD_DEPTH).ceil() as usize;
    assert_eq!(before, strewn, "in the wood, every tree it strews is drawn");
    for &east in steps.iter().rev().skip(1).chain([64.0].iter()) {
        scenery::view_from(app.world_mut(), stood, sight(east));
        let mut least = before;
        testkit::until(&mut app, |app| {
            least = least.min(drawn(app));
            stands(app)
        });
        let after = drawn(&app);
        assert!(
            least >= after,
            "leaving the wood, {least} of its trees are drawn {east} m east at the fewest, of \
             the {after} that stand once the view stands"
        );
        before = after;
    }
    assert_eq!(
        before, from_afar,
        "back where it began, the view draws of the wood what it drew"
    );
}

/// A view that moves on leaves nothing to be waited for: wherever it has been, it comes to wait for
/// hardly more ground than a view that was there from the start, though none of it has been worked
/// out meanwhile.
#[test]
fn a_view_that_moves_on_waits_for_no_ground_it_has_left() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let view = || {
        let (mut app, area) = client(thickets([64.0, 1900.0]), folder.path());
        let content = app.world().resource::<Content>().clone();
        let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
        let work = app.world().resource::<Work>().clone();
        let held = work.hold(|kind| std::ptr::eq(kind, &scenery::READING_TILES));
        (app, stood, held)
    };
    let look = |app: &mut App, stood, east| {
        scenery::view_from(app.world_mut(), stood, low_over(east));
        // What a frame hands out may be done by its end, and is taken in the frame after: the plan,
        // then what is picked for it, then the ground under that.
        let picks = [&scenery::PLANNING, &scenery::PICKING];
        let mut quiet = 0;
        testkit::until(app, |app| {
            let picking = picks.iter().any(|pick| under_way(app, pick) > 0);
            quiet = if picking { 0 } else { quiet + 1 };
            quiet > picks.len() + 1
        });
    };
    let (mut alone, stood, _held) = view();
    look(&mut alone, stood, 1900.0);
    let there = under_way(&alone, &scenery::READING_TILES);
    let (mut moved, stood, _held) = view();
    for east in [64.0, 600.0, 1200.0, 1900.0] {
        look(&mut moved, stood, east);
    }
    testkit::until(&mut moved, |app| {
        under_way(app, &scenery::READING_TILES) < 2 * there
    });
}

/// How much work of `kind` is under way.
fn under_way(app: &App, kind: &WorkKind) -> u32 {
    let under_way = app.world().resource::<WorkUnderWay>().0.iter();
    let of_kind = under_way.filter(|working| std::ptr::eq(working.kind, kind));
    of_kind.map(|working| working.count).sum()
}

/// A view that has moved on stands whole where what it left behind takes up the room it needs.
#[test]
#[ignore = "bounds what every scenery of the process may hold"]
fn a_view_stands_where_what_it_left_fills_the_room_there_is() {
    let _alone = crate::gpu::alone();
    let folder = tempfile::tempdir().expect("a scratch folder");
    let thickets = [64.0, 1900.0];
    let (mut app, area) = client(self::thickets(thickets), folder.path());
    let content = app.world().resource::<Content>().clone();
    let one_thicket = BUSHES_PER_SQUARE_METER * BUSHES_WIDE * BUSHES_DEEP;
    let _room = RoomBound::of((one_thicket * 1.5) as u64);
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    for east in thickets {
        scenery::view_from(app.world_mut(), stood, low_over(east));
        settle(&mut app, |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
    }
    let near = scenery::props_standing_for(app.world(), stood, "/1");
    assert_eq!(
        near,
        one_thicket.ceil() as usize,
        "every bush near it stands"
    );
}

const BUSHES_PER_SQUARE_METER: f64 = 0.08;
const BUSHES_WIDE: f64 = 96.0;
const BUSHES_DEEP: f64 = 63.0;

/// A long field with a thicket round each of `middles` along it, and a tower that shows from end to
/// end of it.
fn thickets(middles: [f64; 2]) -> Game {
    let leaf = [0.2, 0.6, 0.2, 1.0];
    let thicket = |middle: f64| {
        let border = [middle - BUSHES_WIDE / 2.0, 0.0, BUSHES_WIDE, BUSHES_DEEP];
        json!({
            "type": "place",
            "outlines": [testkit::box_border(border)],
            "scatter": {
                "props": [path("prop", "bush")],
                "per_square_meter": BUSHES_PER_SQUARE_METER,
                "seed": 3,
            },
        })
    };
    let [first, second] = middles.map(thicket);
    let tower = json!({
        "type": "thing", "prop": path("prop", "tower"), "at": { "x": 1000.0, "y": 32.0 },
    });
    let prop = |size| testkit::box_glb(size, "leaf", leaf);
    Game::new()
        .prop_of("bush", prop(Vec3::ONE), json!({ "footprint": [] }))
        .prop_of(
            "tower",
            prop(Vec3::new(4.0, 200.0, 4.0)),
            json!({ "footprint": [] }),
        )
        .area("field", &Map::open(2048, 64), json!([first, second, tower]))
        .hero("field", 1.0, 1.0)
}

/// The sight of an eye standing on the field `east` of its corner.
fn low_over(east: f64) -> Sight {
    let at = Pos::new(east, 32.0);
    Sight {
        at,
        reach: Meters(64.0),
        covered: Meters(1.0e6),
        horizon: None,
        lens: Lens::new(720.0, Degrees(60.0)),
        eyes: Eyes::standing(bevy::math::DVec3::new(at.x, 2.0, at.y), at, Meters(0.0)),
    }
}

/// What the sceneries of the process may hold bounded for as long as this lives.
struct RoomBound;

impl RoomBound {
    fn of(instances: u64) -> RoomBound {
        PROP_INSTANCES.bound(Bytes(instances * (InstanceRecord::BYTES + 4)));
        RoomBound
    }
}

impl Drop for RoomBound {
    fn drop(&mut self) {
        PROP_INSTANCES.bound(Bytes(0));
    }
}

/// What a terrain grows follows the paint as strokes lay it: ground painted over loses what grew
/// there, and ground painted back grows it again.
#[test]
fn what_a_terrain_grows_goes_and_comes_as_its_ground_is_painted() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let green = [0.2, 0.6, 0.2, 1.0];
    let game = Game::new()
        .prop_of(
            "pine",
            box_glb(Vec3::new(1.0, 4.0, 1.0), "leaf", green),
            json!({ "footprint": [] }),
        )
        .area("field", &Map::open(128, 32), json!([]))
        .hero("field", 1.0, 1.0)
        .edit("terrain", testkit::TURF, |turf| {
            turf["stands"] = json!([{
                "props": [{ "prop": path("prop", "pine") }],
                "per_square_meter": 0.1,
                "seed": 5,
            }]);
        });
    let (mut app, area) = client(game, folder.path());
    let stood = stand(&mut app, &area);
    let content = app.world().resource::<Content>().clone();
    let rock = (area.terrains.iter())
        .position(|terrain| terrain.path(&content) == path("terrain", testkit::ROCK))
        .expect("the field has rock to paint") as u8;
    let mut painted = area.paint.clone();
    let (columns, rows) = painted.pixels();
    for (column, row) in (0..rows).flat_map(|row| (0..columns / 2).map(move |at| (at, row))) {
        painted.set(column, row, rock);
    }
    let mut standing_on = |paint: &PaintMap| {
        scenery::lay_ground(
            app.world_mut(),
            stood,
            ShapedGround {
                paint,
                ..ShapedGround::of(&area)
            },
        );
        settle(&mut app, |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
        let bounds = area.size.bounds();
        let laid = area.laid_on(&area.heights, paint, &area.liquid);
        let (stands, clearing) = (area.stands(), area.strew_clearing());
        let grown = stands.props_within((laid, testkit::off()), clearing, bounds, bounds);
        let stands = scenery::arena_props(app.world(), stood) as usize;
        assert_eq!(
            stands,
            grown.len(),
            "as many pines stand as the paint grows"
        );
        stands
    };
    let whole = standing_on(&area.paint);
    let half = standing_on(&painted);
    assert!(0 < half && half < whole, "{half} pines stand of {whole}");
    assert_eq!(standing_on(&area.paint), whole);
}

/// The far field stands all round a sight, whichever way its view turns, but only what the view
/// it is looked through may see is missing until it stands: the rest stands ahead of the view,
/// keeping no one who waits for the view, and stands all the same.
#[test]
fn the_far_field_out_of_a_view_stands_ahead_of_it() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let game = Game::new()
        .prop_of(
            "pine",
            testkit::box_glb(
                bevy::math::Vec3::new(2.0, 10.0, 2.0),
                "leaf",
                [0.2, 0.6, 0.2, 1.0],
            ),
            json!({ "footprint": [] }),
        )
        .area(
            "field",
            &Map::open(2048, 64),
            json!([{
                "type": "place",
            "outlines": [testkit::box_border([1200.0, 0.0, 256.0, 63.0])],
            "scatter": { "props": [path("prop", "pine")], "per_square_meter": 0.02, "seed": 3 },
            }]),
        )
        .hero("field", 1.0, 1.0);
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let at = Pos::new(64.0, 32.0);
    let sight = Sight {
        at,
        reach: Meters(48.0),
        covered: Meters(1.0e6),
        horizon: None,
        lens: Lens::new(720.0, Degrees(60.0)),
        eyes: Eyes::standing(bevy::math::DVec3::new(at.x, 2.0, at.y), at, Meters(0.0)),
    };
    let looking = |east: f32| {
        let eye = Transform::from_xyz(64.0, 2.0, 32.0).looking_to(Vec3::X * east, Vec3::Y);
        View::new(eye, Vec2::new(1280.0, 720.0), Degrees(60.0))
    };
    scenery::view_from(app.world_mut(), stood, sight);
    scenery::seen_through(app.world_mut(), stood, looking(1.0));
    testkit::until(&mut app, |app| scenery::shortfalls(app.world()).far.any());
    let toward = scenery::shortfalls(app.world()).far;
    scenery::seen_through(app.world_mut(), stood, looking(-1.0));
    app.update();
    let away = scenery::shortfalls(app.world()).far;
    assert!(
        away.missing < toward.missing && away.ahead > toward.ahead,
        "looking down the field its far nodes are missing, and looking away from it they stand \
         ahead of the view: {toward:?} toward, {away:?} away"
    );
    settle(&mut app, |app| {
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    assert!(
        scenery::props_standing_for(app.world(), stood, "/0") > 0,
        "the wood behind the view stands all the same"
    );
}

/// The ground a view draws follows the view and the window it is held in, never the area: the same
/// hill seen the same way in the middle of a small area and far out in one over a million times
/// larger stands in the same pieces of the same levels, each level read as one window and one
/// window more for each level the larger ground has; and a view that steps on reads the pieces
/// that come in, never a window again.
#[test]
fn the_ground_a_view_draws_follows_the_view_however_large_its_area_and_far_out_the_view() {
    const SMALL: u32 = 4096;
    const LARGE: u32 = 1 << 30;
    const FAR: u32 = SMALL * 100_000;
    let drawn = |side: u32, far: u32| {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let size = ground::GroundSize {
            width: side,
            height: side,
        };
        let from = far * ground::SAMPLES_PER_METER;
        let mut laid = ground::Heightfield::new(size, testkit::HEIGHTS);
        let middle = from + SMALL / 2 * ground::SAMPLES_PER_METER;
        laid.set_samples((middle - 300, middle - 300), 600, 600, |column, row| {
            Some(Meters(f64::from((column + row) % 40) * 0.1))
        });
        let game = Game::new()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .ground("field", &laid)
            .hero("field", 1.0, 1.0);
        let (mut app, area) = client(game, folder.path());
        let content = app.world().resource::<Content>().clone();
        let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
        let middle = f64::from(far + SMALL / 2);
        let seen = |app: &mut App, east: f64| {
            let at = Pos::new(middle + east, middle);
            scenery::view_from(app.world_mut(), stood, overhead(at, Meters(64.0), 10.0));
            settle(app, |app| {
                !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
            });
            let world = app.world_mut();
            let clipmap = (world.query::<&GroundClipmap>().iter(world).next())
                .expect("the terrain's clipmap");
            let layout = clipmap.layout().expect("its ground is laid");
            let piece = i64::from(layout.piece());
            let levels: Vec<_> = (clipmap.shown().levels.iter())
                .map(|level| {
                    let off = i64::from(from >> level.level);
                    let local = |sample: (i64, i64)| (sample.0 - off, sample.1 - off);
                    let pieces: Vec<_> = (level.pieces.iter())
                        .map(|(at, _)| (at.0 - off / piece, at.1 - off / piece))
                        .collect();
                    (
                        level.level,
                        local(level.drawn.low),
                        local(level.drawn.high),
                        pieces,
                    )
                })
                .collect();
            (layout, levels, clipmap.samples_read())
        };
        let (layout, levels, stood_read) = seen(&mut app, 0.0);
        let (_, _, stepped_read) = seen(&mut app, 16.0);
        (layout, levels, stood_read, stepped_read - stood_read)
    };
    let (small_layout, small, small_read, small_step) = drawn(SMALL, 0);
    let (large_layout, large, large_read, large_step) = drawn(LARGE, FAR);
    // The levels whose windows lie within the smaller ground, so both grounds lie under them.
    let within = 4;
    assert!(
        large_layout.levels > small_layout.levels + 12,
        "the larger ground has many levels more: {} against {}",
        large_layout.levels,
        small_layout.levels
    );
    assert_eq!(
        large[..within],
        small[..within],
        "the levels round the view draw the same pieces of the same ground"
    );
    let window = u64::from(small_layout.side).pow(2);
    assert_eq!(
        (small_read, large_read),
        (
            u64::from(small_layout.levels) * window,
            u64::from(large_layout.levels) * window
        ),
        "a view reads one window of every level its ground has"
    );
    let strip = u64::from(small_layout.side * small_layout.piece());
    assert_eq!(
        (small_step, large_step),
        (strip, strip),
        "a step onto the next piece reads the pieces that come into the finest window"
    );
}

/// A stroke over a lamp works out the ground right under it, as finely as it is walked on, where the
/// view stands the lamp, and none of it where the view is too far off to stand anything by itself.
#[test]
fn a_stroke_seen_from_afar_works_out_no_ground_nothing_there_stands_on() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let size = ground::GroundSize {
        width: 4096,
        height: 4096,
    };
    let lamp_at = Pos::new(2048.0, 2048.0);
    let game = Game::new()
        .prop_of(
            "lamp",
            box_glb(Vec3::splat(0.5), "stone", [0.5, 0.5, 0.5, 1.0]),
            json!({
                "footprint": [],
                "light": { "color": [255, 200, 90], "brightness": 2.0, "radius": 5.0, "height": 1.0 },
            }),
        )
        .area_of_size(
            "field",
            size,
            &Map::open(4, 4),
            json!([{ "type": "thing", "prop": path("prop", "lamp"), "at": lamp_at }]),
        )
        .hero("field", 1.0, 1.0);
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let mut stroked_from = |sight: Sight, height: f64| {
        scenery::view_from(app.world_mut(), stood, sight);
        settle(&mut app, |app| !scenery::standing(app.world_mut()));
        let mut heights = area.heights.clone();
        let from = ((lamp_at.x - 1.0) * f64::from(ground::SAMPLES_PER_METER)) as u32;
        heights.set_samples((from, from), 8, 8, |_, _| Some(Meters(height)));
        let ground = ShapedGround {
            heights: &heights,
            ..ShapedGround::of(&area)
        };
        scenery::lay_ground(app.world_mut(), stood, ground);
        settle(&mut app, |app| !scenery::standing(app.world_mut()));
        let mut lights = app.world_mut().query::<&PointLight>();
        (
            lights.iter(app.world()).count(),
            heights.is_warm(Rect::new(lamp_at, Size::zero())),
        )
    };
    let near = stroked_from(overhead(lamp_at, Meters(64.0), 10.0), 1.0);
    let afar = Sight {
        lens: Lens::new(720.0, Degrees(45.0)),
        ..overhead(lamp_at, Meters(0.0), 100_000.0)
    };
    let far = stroked_from(afar, 2.0);
    assert_eq!(
        [near, far],
        [(1, true), (0, false)],
        "the lamps standing and whether the ground under them is worked out, near and far"
    );
}

/// The sun's shadows fall as far as its camera sees the ground as it is drawn: no farther than
/// the ground a camera looking down on it has in view, out to where the ground ends under one
/// looking out over its edge, and over land that runs on, on past a kilometre, in more cascades
/// the farther they reach. From a single cascade they fall only as near as under a sun no camera
/// has reached.
#[test]
fn the_suns_shadows_reach_as_far_as_its_camera_sees_the_ground() {
    const LAND: u32 = 4096;
    const TO_EDGE: f32 = 64.0;
    let folder = tempfile::tempdir().expect("a scratch folder");
    let size = ground::GroundSize {
        width: LAND,
        height: LAND,
    };
    let game = Game::new()
        .area_of_size("field", size, &Map::open(4, 4), json!([]))
        .hero("field", 1.0, 1.0);
    let (mut app, area) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let stood = scenery::spawn(app.world_mut(), &content, &area, RenderLayers::default());
    let look = testkit::look();
    let sun = app
        .world_mut()
        .spawn(lights::sun(
            Color::WHITE,
            look.light.sun_lux,
            Degrees(45.0),
            Degrees(180.0),
        ))
        .id();
    let lens = camera::lens(Degrees(50.0), 1280, 720).get_clip_from_view();
    let eye = |south: f32, down: f32| {
        GlobalTransform::from(
            Transform::from_xyz(LAND as f32 / 2.0, EYE_HEIGHT, south)
                .with_rotation(Quat::from_rotation_x(-down.to_radians())),
        )
    };
    let mut cascades = |south: f32, down: f32, shadows: ShadowQuality| {
        app.world_mut().resource_mut::<VideoPreferences>().shadows = shadows;
        let at = Pos::new(f64::from(LAND / 2), f64::from(south));
        scenery::view_from(
            app.world_mut(),
            stood,
            overhead(at, Meters(64.0), EYE_HEIGHT),
        );
        settle(&mut app, |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
        let world = app.world_mut();
        let clipmap =
            (world.query::<&GroundClipmap>().iter(world).next()).expect("the terrain's clipmap");
        let reach = ShadowReach::seen(
            lens,
            &eye(south, down),
            &RenderOrigin::CORNER,
            clipmap.shown(),
        );
        world.entity_mut(sun).insert(reach);
        app.update();
        app.world()
            .entity(sun)
            .get::<CascadeShadowConfig>()
            .expect("the sun's cascades")
            .bounds
            .clone()
    };
    let middle = LAND as f32 / 2.0;

    let down = cascades(middle, 55.0, ShadowQuality::High);
    let seen = farthest_ground(lens, &eye(middle, 55.0));
    let reach = *down.last().expect("a cascade");
    assert!(
        (seen..seen * A_STEP).contains(&reach),
        "looking down, the shadows reach the farthest ground in view, {seen} m off, and little \
         farther: {reach} m"
    );

    let over_edge = cascades(TO_EDGE, 0.0, ShadowQuality::High);
    let reach = *over_edge.last().expect("a cascade");
    assert!(
        (TO_EDGE..TO_EDGE * A_STEP).contains(&reach),
        "looking out over the ground's edge, the shadows reach it, {TO_EDGE} m off, and little \
         farther: {reach} m"
    );

    let over_land = cascades(middle, 0.0, ShadowQuality::High);
    assert!(
        over_land.last().is_some_and(|reach| *reach > 1000.0),
        "looking out over the land, the shadows reach on past a kilometre: {over_land:?}"
    );
    assert!(
        over_land.len() > over_edge.len() && over_land.is_sorted(),
        "the farther the shadows reach, the more cascades they fall in: {over_land:?} over the \
         land, {over_edge:?} to the edge"
    );

    let single = cascades(middle, 0.0, ShadowQuality::Low);
    assert_eq!(
        single,
        [ShadowReach::CLOSE.0.0 as f32],
        "a single cascade reaches no farther than close by, whatever the camera sees"
    );
}

/// How high the eye stands over the ground the shadows fall on.
const EYE_HEIGHT: f32 = 10.0;
/// How much farther than a camera sees a reach may lie: it moves in steps, four to a doubling.
const A_STEP: f32 = 1.2;

/// How far along its gaze a camera with `lens` at `eye` over level ground sees the ground at the
/// farthest: where the rays through the top corners of its view land.
fn farthest_ground(lens: Mat4, eye: &GlobalTransform) -> f32 {
    let way = eye
        .affine()
        .transform_vector3(lens.inverse().project_point3(Vec3::new(1.0, 1.0, 0.5)))
        .normalize();
    EYE_HEIGHT / -way.y * way.dot(*eye.forward())
}

/// The field of `game` written to `folder`, as its content pictures it.
/// A prop's own materials are drawn in pictures kept no sharper than the player's prop detail
/// asks, and read again at that size the moment the detail is picked anew.
#[test]
fn a_props_materials_are_drawn_in_pictures_as_sharp_as_the_prop_detail_picked() {
    let folder = tempfile::tempdir().expect("a folder for the game");
    let game = strewn_field(
        [0.0; 2],
        &Map::of(&["....", "....", "....", "...."]),
        json!([]),
    )
    .asset(
        "pictures/bark.png",
        plain_png(1024, 1024, [90, 60, 30, 255]),
    )
    .row(
        "material",
        "bark",
        json!({ "picture": "pictures/bark.png" }),
    )
    .prop_of(
        "trunk",
        box_glb(Vec3::ONE, "bark", [1.0; 4]),
        json!({
            "footprint": [],
            "materials": { "bark": path("material", "bark") },
        }),
    );
    let (mut app, _) = client(game, folder.path());
    let content = app.world().resource::<Content>().clone();
    let trunk = content
        .by_path::<PropDef>(&path("prop", "trunk"))
        .expect("the trunk loads");
    let mut drawn_at = |detail| {
        app.world_mut().resource_mut::<VideoPreferences>().detail = detail;
        let mut width = None;
        testkit::until(&mut app, |app| {
            let world = app.world_mut();
            let picture = scenery::compiled_looks(world, &content, trunk.get(&content))
                .and_then(|looks| looks.into_iter().find_map(|look| look.color));
            width = picture.and_then(|picture| {
                let pictures = world.resource::<Assets<Image>>();
                pictures.get(&picture).map(Image::width)
            });
            width.is_some()
        });
        width
    };
    for (detail, width) in [
        (PropDetail::High, 1024),
        (PropDetail::Low, 512),
        (PropDetail::Medium, 1024),
        (PropDetail::Low, 512),
    ] {
        assert_eq!(drawn_at(detail), Some(width), "at {detail:?} detail");
    }
}

fn samples_read(app: &mut App) -> u64 {
    let world = app.world_mut();
    let mut clipmaps = world.query::<&GroundClipmap>();
    let clipmap = clipmaps.iter(world).next().expect("the ground's clipmap");
    clipmap.samples_read()
}

fn picture(game: Game, folder: &Path) -> (Content, Arc<Area>) {
    game.write_to(folder);
    let content = game.load();
    let area = pictured(&content);
    (content, area)
}

pub fn pictured(content: &Content) -> Arc<Area> {
    let id = testkit::area_id(content, "field");
    wait_for(|off| area::picture(content, area::Pictured::Area(id), area::Kept::All, off))
        .expect("the field is pictured")
        .area
}

/// Every how many samples the ground is drawn `x` metres along the field.
fn ground_stride_at(app: &mut App, x: f64) -> u32 {
    let world = app.world_mut();
    let column = (x * ground::SAMPLES_PER_METER as f64) as i64;
    world
        .query::<&GroundClipmap>()
        .iter(world)
        .flat_map(|clipmap| clipmap.shown().levels.clone())
        .find(|level| {
            let stride = 1 << level.level;
            (level.drawn.low.0 * stride..level.drawn.high.0 * stride).contains(&column)
        })
        .map(|level| 1 << level.level)
        .expect("ground drawn there")
}

/// A sight of `reach` around `at` from an eye `height` metres straight over it, through a lens 720
/// pixels tall long enough that a pebble a centimetre across spans pixels from hundreds of metres
/// off.
fn overhead(at: Pos<Meters>, reach: Meters, height: f32) -> Sight {
    Sight {
        at,
        reach,
        covered: Meters(1.0e6),
        horizon: None,
        lens: Lens::new(720.0, Degrees(0.1)),
        eyes: Eyes::standing(
            bevy::math::DVec3::new(at.x, f64::from(height), at.y),
            at,
            Meters(0.0),
        ),
    }
}

/// The field props are seen across from afar: where the eye stands on it, how far around it the
/// props stand whole, how long and deep the field is, how far off the eye each band of shrubs
/// begins, how wide and deep it is, how thickly they grow, how big a shrub is and how tall the landmark
/// that lets the far field reach across the whole field stands.
const EYE: Pos<Meters> = Pos::new(8.0, 16.0);
const REACH: f64 = 64.0;
const FIELD_LENGTH: usize = 8192;
const FIELD_DEPTH: f64 = 32.0;
const BANDS: [f64; 4] = [96.0, 192.0, 384.0, 512.0];
/// How far off the eye a shrub spans an eighth of a pixel: too small to show from any node of
/// the tree a view stands there.
const TOO_FAR: f64 = 5000.0;
const BAND_WIDTH: f64 = 32.0;
const BAND_DEPTH: f64 = FIELD_DEPTH - 1.0;
const SHRUBS_PER_SQUARE_METER: f64 = 0.15;
const SHRUB: f64 = 1.0;
const LANDMARK: f32 = 40.0;
