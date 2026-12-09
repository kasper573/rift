use std::time::Duration;

use bevy::animation::AnimationPlugin;
use bevy::asset::AssetPlugin;
use bevy::camera::visibility::VisibilityPlugin;
use bevy::gltf::GltfPlugin;
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats};
use bevy::light::atmosphere::ScatteringMedium;
use bevy::prelude::*;
use bevy::shader::{Shader, ShaderLoader};
use bevy::tasks::{AsyncComputeTaskPool, TaskPoolBuilder};
use bevy::world_serialization::WorldSerializationPlugin;
use bevy_egui::EguiUserTextures;
use engine::core::content::Content;
use engine::core::gui::GuiContext;
use engine::core::math::{Pos, Rect, Size};
use engine::core::os::Profile;
use engine::core::render::CameraRig;
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::gpu::impostor::ImpostorStore;
use engine::core::text::KeyNames;
use engine::core::units::Meters;
use engine::core::vfx::render::VfxMaterialsPlugin;
use engine::core::work::Work;
use engine::systems::area::scenery::{PropKinds, SceneryPlugin};
use engine::systems::area::{AreaDef, AreaTag};
use engine::systems::area_map::pictures::{self, MapPictures, MapTileCounts};
use engine::systems::area_map::tab::{MapMenuTab, MapTabLook};
use engine::systems::area_map::{MapReaches, MarksShown, sheet_span};
use engine::systems::hud::menu::MenuTab;
use engine::systems::input::map::InputMap;
use engine::systems::input::scope::InputScope;
use engine::systems::movement::RenderPosition;
use engine::systems::player::session::MyCharacter;
use engine::systems::settings;
use serde_json::json;
use testkit::{Game, Map, path};
use ui::egui::{self, Vec2};

#[test]
fn the_full_map_zooms_out_in_the_games_steps_until_it_shows_the_whole_area() {
    let reaches = MapReaches(vec![Meters(16.0), Meters(32.0), Meters(64.0)]);
    let sheet = Vec2::new(900.0, 450.0);
    for side in [40.0, 500.0, 10_000_000.0] {
        let area = Rect::new(Pos::new(0.0, 0.0), Size::new(side, side));
        let steps = reaches.steps_over(area, sheet);
        let whole = *steps.last().expect("a step");
        let widest = sheet_span(whole, sheet);
        assert!(
            widest.width >= side * 0.999 && widest.height >= side * 0.999,
            "the widest step shows the whole {side} m area: {widest:?}"
        );
        assert!(
            (widest.width - side).abs() < side * 1e-6 || (widest.height - side).abs() < side * 1e-6,
            "the whole {side} m area fills the sheet one way at its widest: {widest:?}"
        );
        let games: Vec<Meters> = reaches
            .0
            .iter()
            .copied()
            .filter(|reach| reach.0 < whole.0)
            .collect();
        assert!(
            steps.starts_with(&games),
            "the map zooms through the game's own reaches first"
        );
        for pair in steps.windows(2) {
            assert!(
                pair[1].0 > pair[0].0 && pair[1].0 / pair[0].0 <= 2.0 + 1e-9,
                "no step over the {side} m area jumps further than the game's own: {steps:?}"
            );
        }
    }
}

/// Where the ground of a 100 m area begins and ends each way: its samples stand on whole metres,
/// each the middle of its own metre.
const EDGE: [f64; 2] = [-0.5, 99.5];

/// The map names the smallest place holding all it shows, wherever its viewer stands: zoomed
/// out over two regions, it names the region they lie in, not the one its viewer stands in.
#[test]
fn the_map_names_the_smallest_place_holding_all_it_shows() {
    let square = |key: &str, within: Option<&str>, [from_x, to_x]: [f64; 2]| {
        let mut region = json!({
            "type": "region",
            "key": key,
            "name": format!("{}{}", key[..1].to_uppercase(), &key[1..]),
            "border": [
                { "x": from_x, "y": EDGE[0] },
                { "x": to_x, "y": EDGE[0] },
                { "x": to_x, "y": EDGE[1] },
                { "x": from_x, "y": EDGE[1] },
            ],
        });
        if let Some(within) = within {
            region["within"] = json!(within);
        }
        region
    };
    let content = Game::new()
        .bound(&[])
        .area(
            "land",
            &Map::open(100, 100),
            json!([
                square("vale", None, EDGE),
                square("west", Some("vale"), [EDGE[0], 60.0]),
                square("east", Some("vale"), [60.0, EDGE[1]]),
            ]),
        )
        .hero("land", 5.0, 5.0)
        .edit("area", "land", |land| land["name"] = json!("Land"))
        .load();
    let (mut world, gui, _profile) = map_world(&content, Pos::new(5.0, 5.0));

    let mut named = None;
    for _ in 0..2 {
        named = drawn(&gui, &mut world, Vec2::new(900.0, 450.0))
            .platform_output
            .accesskit_update
            .and_then(|tree| {
                tree.nodes.iter().find_map(|(_, node)| {
                    node.label()
                        .or(node.value())
                        .filter(|label| label.starts_with("Map of "))
                        .map(str::to_owned)
                })
            });
    }

    assert!(
        named
            .as_deref()
            .is_some_and(|said| said.starts_with("Map of Vale,")),
        "zoomed out over both regions, the map names the one they lie in: {named:?}"
    );
}

/// A region the map marks with a dot is named beside its dot as soon as the region it lies in
/// spans the map, however small it is; one of the same size marked by its border is named only
/// once its name fits inside it.
#[test]
fn a_region_marked_with_a_dot_is_named_beside_it_however_small() {
    let speck = |key: &str, x: f64, indicator: &str| {
        json!({
            "type": "region",
            "key": key,
            "name": format!("{}{}", key[..1].to_uppercase(), &key[1..]),
            "within": "vale",
            "map_indicator": indicator,
            "border": [
                { "x": x, "y": 300.0 },
                { "x": x + 0.5, "y": 300.0 },
                { "x": x + 0.5, "y": 300.5 },
                { "x": x, "y": 300.5 },
            ],
        })
    };
    let content = Game::new()
        .bound(&[])
        .area(
            "land",
            &Map::open(2000, 2000),
            json!([
                {
                    "type": "region",
                    "key": "vale",
                    "name": "Vale",
                    "border": [
                        { "x": -0.5, "y": -0.5 },
                        { "x": 1999.5, "y": -0.5 },
                        { "x": 1999.5, "y": 1999.5 },
                        { "x": -0.5, "y": 1999.5 },
                    ],
                },
                speck("hut", 296.0, "dot"),
                speck("barn", 304.0, "border"),
            ]),
        )
        .hero("land", 300.0, 296.0)
        .load();
    let (mut world, gui, _profile) = map_world(&content, Pos::new(300.0, 296.0));

    let mut labels = Vec::new();
    for _ in 0..2 {
        labels = drawn(&gui, &mut world, Vec2::new(900.0, 450.0))
            .platform_output
            .accesskit_update
            .map(|tree| {
                tree.nodes
                    .iter()
                    .filter_map(|(_, node)| node.label().or(node.value()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
    }

    assert!(
        labels.iter().any(|label| label == "Hut"),
        "the hut, marked with a dot, is named beside it: {labels:?}"
    );
    assert!(
        !labels.iter().any(|label| label == "Barn"),
        "the barn, marked by its border, is too small to hold its name: {labels:?}"
    );
}

/// Every square of ground the map shows comes, however many it asks for at once: it starts only
/// so many at a time, and the rest as those come.
#[test]
fn every_square_the_map_shows_comes_however_many_it_asks_for() {
    let content = Game::new()
        .bound(&[])
        .area("land", &Map::open(400, 400), json!([]))
        .hero("land", 5.0, 5.0)
        .edit("area", "land", |land| land["map_detail"] = json!(3.0))
        .load();
    let (mut world, gui, _profile) = map_world(&content, Pos::new(5.0, 5.0));
    world.insert_resource(GuiContext(gui.clone()));
    world.init_resource::<Assets<Image>>();
    world.init_resource::<EguiUserTextures>();
    world.init_resource::<PropKinds>();
    // Two threads start one square at a time, fewer than the map asks for at once.
    AsyncComputeTaskPool::get_or_init(|| TaskPoolBuilder::new().num_threads(2).build());

    let mut tiles = MapTileCounts::default();
    for _ in 0..FRAMES {
        drawn(&gui, &mut world, Vec2::new(900.0, 450.0));
        pictures::keep(&mut world);
        tiles = world.resource::<MapPictures>().tiles();
        if tiles.wanted > 0 && tiles.shown == tiles.wanted {
            break;
        }
        // Long enough for every square on its way to come between two frames.
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(
        tiles.wanted > 1,
        "the map asks for more squares at once than it starts: {tiles:?}"
    );
    assert_eq!(tiles.shown, tiles.wanted, "every square comes: {tiles:?}");
}

/// A square drawn while the plans of the props it shows are still coming stands in until they
/// come, then is drawn again; the new picture fades in over the old one, so the map never shows
/// the bare ground where it already showed the square.
#[test]
fn a_square_drawn_again_fades_in_over_its_old_picture() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let game = Game::new()
        .bound(&[])
        .prop_of(
            "hut",
            testkit::box_glb(bevy::math::Vec3::new(4.0, 3.0, 4.0), "roof", [0.7, 0.2, 0.1, 1.0]),
            json!({ "footprint": { "type": "box", "width": 4.0, "depth": 4.0 } }),
        )
        .area(
            "land",
            &Map::open(100, 100),
            json!([{ "type": "prop", "prop": path("prop", "hut"), "at": { "x": 50.0, "y": 50.0 } }]),
        )
        .hero("land", 40.0, 40.0);
    game.write_to(folder.path());
    let content = game.load();
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, folder.path());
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
    .init_asset::<StandardMaterial>()
    .init_asset::<ScatteringMedium>()
    .add_plugins((
        bevy::pbr::PbrPlugin::default(),
        VfxMaterialsPlugin,
        WorldScenePlugin,
        SceneryPlugin,
    ))
    .insert_resource(testkit::look());
    app.finish();
    app.cleanup();
    // With no renderer to bake impostors, a prop's plan from above is known never to come, as
    // soon as it is asked for.
    app.world_mut().remove_resource::<ImpostorStore>();
    let (gui, _profile) = map_reads(app.world_mut(), &content, Pos::new(40.0, 40.0));
    app.world_mut().insert_resource(GuiContext(gui.clone()));
    app.world_mut().init_resource::<EguiUserTextures>();

    let (mut before, mut drawn_again): (Vec<egui::Mesh>, usize) = (Vec::new(), 0);
    for frame in 0..FRAMES * 10 {
        app.update();
        let output = drawn_after(&gui, app.world_mut(), Vec2::new(900.0, 450.0), 1.0 / 60.0);
        pictures::keep(app.world_mut());
        let laid = ground_pictures(&output);
        for spot in laid.iter().map(middle) {
            let (was, is) = (shown_at(&before, spot), shown_at(&laid, spot));
            assert!(
                is >= was - 0.01,
                "frame {frame}: the square at {spot:?} shows less of its picture than a frame \
                 before ({is} against {was}), as if over bare ground"
            );
            let new = laid.iter().any(|picture| {
                covers(picture, spot)
                    && !before
                        .iter()
                        .any(|old| old.texture_id == picture.texture_id)
            });
            if new && was > 0.0 {
                drawn_again += 1;
            }
        }
        let still = laid.iter().all(opaque);
        before = laid;
        if drawn_again > 0 && still && !before.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(
        drawn_again > 0,
        "the square is drawn again once the hut's plans come, over its picture"
    );
}

/// How much of a picture shows at `spot` of the `laid` pictures, from 0 for the bare ground to 1.
fn shown_at(laid: &[egui::Mesh], spot: egui::Pos2) -> f32 {
    let through: f32 = laid
        .iter()
        .filter(|picture| covers(picture, spot))
        .map(|picture| {
            let alpha = picture.vertices.iter().map(|vertex| vertex.color.a()).min();
            1.0 - f32::from(alpha.unwrap_or(0)) / 255.0
        })
        .product();
    1.0 - through
}

/// How many frames a map is given for its squares to come.
const FRAMES: usize = 400;

/// A client's world showing `content`, its player standing at `at`, with what its map reads, and
/// the folder its settings are kept in.
fn map_world(content: &Content, at: Pos<Meters>) -> (World, egui::Context, tempfile::TempDir) {
    let mut world = World::new();
    world.init_resource::<Work>();
    let (gui, profile) = map_reads(&mut world, content, at);
    (world, gui, profile)
}

/// Readies `world` to show `content`'s map, its player standing at `at`: what its map reads, and
/// the folder its settings are kept in.
fn map_reads(
    world: &mut World,
    content: &Content,
    at: Pos<Meters>,
) -> (egui::Context, tempfile::TempDir) {
    engine::systems::insert_content(world, content);
    let area = content
        .by_path::<AreaDef>(&path("area", "land"))
        .expect("the land");
    let me = world.spawn((AreaTag { area }, RenderPosition(at))).id();
    world.insert_resource(MyCharacter(Some(me)));
    world.insert_resource(CameraRig::new(testkit::look().camera));
    world.insert_resource(KeyNames::default());
    world.init_resource::<MapTabLook>();
    world.init_resource::<MapPictures>();
    world.init_resource::<MarksShown>();
    world.insert_resource(InputMap::new(content));
    world.insert_resource(InputScope::World);
    world.init_resource::<ButtonInput<KeyCode>>();
    world.init_resource::<ButtonInput<MouseButton>>();
    let profile = tempfile::tempdir().expect("a profile folder");
    settings::load(world, &Profile(profile.path().to_owned()), false);
    let gui = egui::Context::default();
    ui::apply(&gui);
    gui.enable_accesskit();
    (gui, profile)
}

/// One frame of the Map tab drawn on a screen `size` large, a second after the last: whatever
/// eases has come to rest.
fn drawn(gui: &egui::Context, world: &mut World, size: Vec2) -> egui::FullOutput {
    drawn_after(gui, world, size, 1.0)
}

/// One frame of the Map tab drawn on a screen `size` large, `later` seconds after the last.
fn drawn_after(gui: &egui::Context, world: &mut World, size: Vec2, later: f64) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        time: Some(gui.input(|input| input.time) + later),
        ..egui::RawInput::default()
    };
    let mut output = gui.run_ui(input, |ui| MapMenuTab.show(ui, world));
    output.textures_delta.clear();
    output
}

/// The pictures of the ground a frame lays down, in the order it lays them.
fn ground_pictures(output: &egui::FullOutput) -> Vec<egui::Mesh> {
    fn gather(shape: &egui::Shape, into: &mut Vec<egui::Mesh>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| gather(shape, into)),
            egui::Shape::Mesh(mesh) if matches!(mesh.texture_id, egui::TextureId::User(_)) => {
                into.push((**mesh).clone());
            }
            _ => {}
        }
    }
    let mut meshes = Vec::new();
    for clipped in &output.shapes {
        gather(&clipped.shape, &mut meshes);
    }
    meshes
}

fn opaque(mesh: &egui::Mesh) -> bool {
    mesh.vertices.iter().all(|vertex| vertex.color.a() == 255)
}

fn covers(mesh: &egui::Mesh, point: egui::Pos2) -> bool {
    mesh.indices.as_chunks::<3>().0.iter().any(|triangle| {
        let [a, b, c] = triangle.map(|at| mesh.vertices[at as usize].pos);
        let side = |from: egui::Pos2, to: egui::Pos2| {
            (to - from).x * (point - from).y - (to - from).y * (point - from).x
        };
        let sides = [side(a, b), side(b, c), side(c, a)];
        sides.iter().all(|side| *side >= -0.01) || sides.iter().all(|side| *side <= 0.01)
    })
}

fn middle(mesh: &egui::Mesh) -> egui::Pos2 {
    let sum = mesh
        .vertices
        .iter()
        .fold(Vec2::ZERO, |sum, vertex| sum + vertex.pos.to_vec2());
    (sum / mesh.vertices.len() as f32).to_pos2()
}
