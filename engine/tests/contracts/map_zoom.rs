use std::time::Duration;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, TaskPoolBuilder};
use bevy_egui::EguiUserTextures;
use engine::core::content::Content;
use engine::core::gui::GuiContext;
use engine::core::math::{Pos, Rect, Size};
use engine::core::os::Profile;
use engine::core::render::CameraRig;
use engine::core::text::KeyNames;
use engine::core::units::Meters;
use engine::systems::area::scenery::PropKinds;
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

/// How many frames a map is given for its squares to come.
const FRAMES: usize = 400;

/// A client's world showing `content`, its player standing at `at`, with what its map reads, and
/// the folder its settings are kept in.
fn map_world(content: &Content, at: Pos<Meters>) -> (World, egui::Context, tempfile::TempDir) {
    let mut world = World::new();
    engine::systems::insert_content(&mut world, content);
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
    settings::load(&mut world, &Profile(profile.path().to_owned()), false);
    let gui = egui::Context::default();
    ui::apply(&gui);
    gui.enable_accesskit();
    (world, gui, profile)
}

/// One frame of the Map tab drawn on a screen `size` large, a second after the last: whatever
/// eases has come to rest.
fn drawn(gui: &egui::Context, world: &mut World, size: Vec2) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        time: Some(gui.input(|input| input.time) + 1.0),
        ..egui::RawInput::default()
    };
    let mut output = gui.run_ui(input, |ui| MapMenuTab.show(ui, world));
    output.textures_delta.clear();
    output
}
