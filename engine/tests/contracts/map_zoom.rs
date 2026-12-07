use bevy::prelude::*;
use engine::core::math::{Pos, Rect, Size};
use engine::core::os::Profile;
use engine::core::render::CameraRig;
use engine::core::text::KeyNames;
use engine::core::units::Meters;
use engine::systems::area::{AreaDef, AreaTag};
use engine::systems::area_map::pictures::MapPictures;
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

/// The map names the place at its middle, which is where its viewer stands only while the map
/// can centre on them: zoomed out over the whole area, it names the place in the area's middle.
#[test]
fn the_map_names_the_place_at_its_middle_wherever_its_viewer_stands() {
    let content = Game::new()
        .bound(&[])
        .area(
            "land",
            &Map::open(100, 100),
            json!([{
                "type": "region",
                "key": "middle",
                "name": "Middle",
                "border": [
                    { "x": 40.0, "y": 40.0 },
                    { "x": 60.0, "y": 40.0 },
                    { "x": 60.0, "y": 60.0 },
                    { "x": 40.0, "y": 60.0 },
                ],
            }]),
        )
        .hero("land", 5.0, 5.0)
        .edit("area", "land", |land| land["name"] = json!("Land"))
        .load();
    let mut world = World::new();
    engine::systems::insert_content(&mut world, &content);
    let area = content
        .by_path::<AreaDef>(&path("area", "land"))
        .expect("the land");
    let me = world
        .spawn((AreaTag { area }, RenderPosition(Pos::new(5.0, 5.0))))
        .id();
    world.insert_resource(MyCharacter(Some(me)));
    world.insert_resource(CameraRig::new(testkit::look().camera));
    world.insert_resource(KeyNames::default());
    world.init_resource::<MapTabLook>();
    world.init_resource::<MapPictures>();
    world.init_resource::<MarksShown>();
    world.insert_resource(InputMap::new(&content));
    world.insert_resource(InputScope::World);
    world.init_resource::<ButtonInput<KeyCode>>();
    world.init_resource::<ButtonInput<MouseButton>>();
    let profile = tempfile::tempdir().expect("a profile folder");
    settings::load(&mut world, &Profile(profile.path().to_owned()), false);
    let gui = egui::Context::default();
    ui::apply(&gui);
    gui.enable_accesskit();

    let mut named = None;
    for _ in 0..2 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(900.0, 450.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = gui.run_ui(input, |ui| MapMenuTab.show(ui, &mut world));
        output.textures_delta.clear();
        named = output.platform_output.accesskit_update.and_then(|tree| {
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
            .is_some_and(|said| said.starts_with("Map of Middle,")),
        "zoomed out over the whole area, the map names the region at its middle: {named:?}"
    );
}
