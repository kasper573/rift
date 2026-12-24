use std::collections::HashMap;

use bevy::ecs::world::World;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::project::RowSelection;
use editor::tabs::{EditorPage, TabsClosed};
use editor::views::area::automatic::{self, Worked};
use editor::views::area::draw::{CardSet, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::nodes::SceneTree;
use editor::views::area::pins;
use editor::views::area::scene_tree;
use editor::views::area::show::ShowTick;
use editor::views::area::warps::LeadsTo;
use editor::views::area::{AreaAction, nodes, run_action, select, view_key};
use engine::core::content::ContentFile;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Meters, Storey, StoreyPos};
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::climbs::Goer;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{AreaDef, AreaModule, OBJECT_RUNNER};
use engine::systems::build::Lattice;
use serde_json::{Value, json};
use ui::egui;

use crate::support::{self, Frames, area, key};
use engine::core::script::ScriptDef;
use testkit::{Game, Map, path};

fn barn_door() -> Value {
    json!({
        "type": "place",
        "name": "barn-doors",
        "outlines": [testkit::box_border([2.5, 2.5, 2.0, 2.0])],
        "safe": true
    })
}

fn editor_with_a_door(scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(support::game(), scratch);
    let reader = editor.reader().expect("a reader");
    let door: AreaModule = reader.from_json(&barn_door()).expect("a door");
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append("", vec![SceneNode::module(door)]);
        Some("Add a door".to_owned())
    }));
    editor
}

/// The door's node: the first of the start area's scene.
const DOOR: &str = "/0";

type Ring = Vec<Pos<Meters>>;

/// The name and the outlines of each place of the start area, in the order its scene lists them.
fn doors(editor: &Editor) -> Vec<(Option<String>, Vec<Ring>)> {
    nodes::modules(&support::scene(editor, &area()))
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Place(place) => Some((place.name.clone(), place.outlines.clone())),
            _ => None,
        })
        .collect()
}

fn duplicate(editor: &mut Editor, rows: Vec<String>) {
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), rows);
    let snapshot = support::shown(editor, &area());
    run_action(editor, &snapshot, AreaAction::Duplicate);
}

#[test]
fn duplicating_a_module_places_its_copy_a_metre_on_under_a_fresh_name_in_one_undo_step() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = editor_with_a_door(&scratch);
    let original = doors(&editor);

    duplicate(&mut editor, Vec::new());
    assert_eq!(doors(&editor), original, "nothing selected, nothing copied");

    duplicate(&mut editor, vec![DOOR.to_owned()]);
    let copies = doors(&editor);
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0], original[0]);
    let on: Vec<Vec<Pos<Meters>>> = copies[0]
        .1
        .iter()
        .map(|outline| {
            outline
                .iter()
                .map(|at| *at + Offset::new(1.0, 1.0))
                .collect()
        })
        .collect();
    assert_eq!(copies[1].1, on, "the copy lies a metre on");
    assert_ne!(copies[1].0, copies[0].0);

    editor.undo();
    assert_eq!(doors(&editor), original);
}

#[test]
fn copied_rows_are_laid_in_the_order_the_scene_lists_them_each_under_a_name_free_there() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = editor_with_a_door(&scratch);
    let reader = editor.reader().expect("a reader");
    let named = |name: &str| {
        let mut door = barn_door();
        door["name"] = json!(name);
        SceneNode::module(reader.from_json(&door).expect("a door"))
    };
    let more: Vec<SceneNode> = (2..=10).map(|n| named(&format!("door-{n}"))).collect();
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append("", more);
        Some("Add doors".to_owned())
    }));
    let snapshot = support::shown(&mut editor, &area());
    scene_tree::copy_rows(&mut editor, &snapshot, &["/9".to_owned(), "/1".to_owned()]);

    editor.views.area.ensure_view(&area());
    select::pick_up_copied(&mut editor, &view_key(&area()));
    let here = Gesture::click(DrawShape::Spot, Pos::new(5.0, 5.0));
    assert!(
        support::lay_held(&mut editor, &area(), &here),
        "what was copied is laid by a click"
    );

    let names = support::names(&support::scene(&editor, &area()));
    assert_eq!(names[names.len() - 2..], ["door-2 (1)", "door-10 (1)"]);
}

#[test]
fn ctrl_g_over_the_scene_graph_groups_the_selection() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = editor_with_a_door(&scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let over_the_panel = vec![egui::Event::PointerMoved(egui::pos2(150.0, 400.0))];
    support::area_frames(&mut frames, &mut editor, &area(), over_the_panel.clone());
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![DOOR.to_owned()]);
    support::area_frames(&mut frames, &mut editor, &area(), over_the_panel);

    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let ctrl_g = [egui::Event::ModifiersChanged(ctrl)]
        .into_iter()
        .chain(key(egui::Key::G, ctrl))
        .collect();
    support::area_frames(&mut frames, &mut editor, &area(), ctrl_g);

    let scene = support::scene(&editor, &area());
    assert_eq!(scene.len(), 1);
    assert!(nodes::is_group(&scene[0]));
    assert_eq!(scene[0].children().len(), 1);
}

#[test]
fn an_object_given_a_script_runs_the_nearest_object_script_or_one_made_for_it() {
    let warp = json!({
        "runs_on": "object",
        "variables": { "to": { "type": "place" } },
        "nodes": {
            "entered": { "type": "on", "event": "entered", "by": "characters", "next": "warp" },
            "warp": { "type": "warp", "to": { "var": "to" } },
        },
    });
    for (object_scripts, named) in [
        (vec![], path("script", "old_barn_s_doors")),
        (vec!["creak"], path("script", "creak")),
        (vec!["warp"], path("script", "warp")),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut game = support::game().script("a_talk", "npc", json!({}));
        for name in &object_scripts {
            let entered =
                json!({ "entered": { "type": "on", "event": "entered", "by": "characters" } });
            game = match *name {
                "warp" => game.row("script", name, warp.clone()),
                _ => game.script(name, "object", entered),
            };
        }
        let mut editor = support::open(game, &scratch);
        let reader = editor.reader().expect("a reader");
        let mut door = barn_door();
        door["name"] = json!("Old Barn's Doors");
        let door: AreaModule = reader.from_json(&door).expect("a door");
        assert!(nodes::change_scene(&mut editor, &area(), |scene| {
            SceneTree::new(scene).append("", vec![SceneNode::module(door)]);
            Some("Add a door".to_owned())
        }));
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![DOOR.to_owned()]);
        let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
        let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
            support::area_frames(&mut frames, editor, &area(), events)
        };
        show(&mut editor, Vec::new());
        let add = show(&mut editor, Vec::new()).at("+ Add script");

        for events in support::click(add) {
            show(&mut editor, events);
        }
        support::files(&mut editor);

        let refused = editor
            .project
            .as_mut()
            .and_then(|project| project.take_refused());
        assert!(
            refused.is_none(),
            "{object_scripts:?}: {:?}",
            refused.map(|taken| taken.refusal.sentence())
        );
        let reader = editor.reader().expect("a reader");
        let scripts: Vec<String> = nodes::modules(&support::scene(&editor, &area()))
            .iter()
            .filter_map(|module| match &module.module {
                AreaModule::Place(place) => Some(place.scripts.clone()),
                _ => None,
            })
            .flatten()
            .filter_map(|module| reader.path_of(module.script).map(str::to_owned))
            .collect();
        let told = editor.messages.newest().map(|message| message.text.clone());
        assert_eq!(
            scripts,
            std::slice::from_ref(&named),
            "{object_scripts:?}: {told:?}"
        );
        let script = editor
            .read::<ScriptDef>(&named)
            .expect("a project")
            .expect("the script reads");
        assert_eq!(script.runs_on, OBJECT_RUNNER);
    }
}

/// Opening an area's page, holding a card over it, looking at it another way and closing it
/// again writes nothing: every file of the game is byte for byte as it was.
#[test]
fn opening_and_closing_an_area_changes_no_byte() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(housing(), &scratch);
    let game = scratch.path().join("game");
    let before = support::bytes_under(&game);

    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let view = editor.views.area.ensure_view(&area());
    view.drawing.arm(Armed::Shape);
    view.show.insert(ShowTick::Heights);
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    editor.views.area.ensure_view(&area()).drawing.disarm();
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    editor.close_tabs(TabsClosed::All);
    support::written(&mut editor);

    assert_eq!(support::bytes_under(&game), before);
}

#[test]
fn the_door_back_lays_a_doors_missing_end_again_beside_where_it_arrives() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hall = path("area", "hall");
    let game = Game::new()
        .area(support::AREA, &Map::open(16, 16), json!([]))
        .area("hall", &Map::open(16, 16), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let door = Armed::Ready(ReadyCard::Door);
    let leads = |set: &mut CardSet| set.door.leads_to = Some(LeadsTo::Area(path("area", "hall")));
    let here = Gesture::click(DrawShape::Spot, Pos::new(8.0, 8.0));
    assert!(support::lay(&mut editor, &area(), &door, leads, &here));

    let far = support::shown(&mut editor, &hall);
    nodes::select(&mut editor, &hall, vec!["/0".to_owned()]);
    run_action(&mut editor, &far, AreaAction::Delete);
    support::files(&mut editor);
    assert!(
        support::scene(&editor, &hall).is_empty(),
        "the far end goes alone"
    );
    assert_eq!(
        support::scene(&editor, &area()).len(),
        1,
        "this end still leads there"
    );

    let snapshot = support::shown(&mut editor, &area());
    run_action(
        &mut editor,
        &snapshot,
        AreaAction::ReturnDoor("/0".to_owned()),
    );
    assert_eq!(support::refused(&mut editor), None);
    let told = support::told(&editor);
    assert!(
        told.starts_with("The door back stands in"),
        "the editor says where it stands: {told}"
    );
    let (this, arrives) = support::door_of(&editor, &area());
    let (back, returns) = support::door_of(&editor, &hall);
    let outside = |door: &[Vec<Pos<Meters>>], at: Option<Pos<Meters>>| {
        let at = at.expect("the door says where it leads");
        (door.iter()).all(|outline| !engine::core::geometry::inside_outline(outline, at))
    };
    assert!(
        outside(&back, arrives),
        "who goes through stands outside the door back"
    );
    assert!(
        outside(&this, returns),
        "who comes back stands outside this door"
    );

    editor.undo();
    support::files(&mut editor);
    assert!(
        support::scene(&editor, &hall).is_empty(),
        "the door back is one undo"
    );
}

#[test]
fn a_module_on_ground_nothing_reaches_moves_where_its_problem_suggests() {
    let scratch = tempfile::tempdir().expect("scratch");
    let split = Map::of(&["...#...."; 8]);
    let hermit = json!([{ "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": { "x": 6.0, "y": 4.0 } }]);
    let game = Game::new()
        .npc("hermit", 10.0, json!([]))
        .area(support::AREA, &split, hermit)
        .hero(support::AREA, 1.0, 4.0)
        .engine_rows()
        .whole();
    let mut editor = support::open_as_is(game, &scratch);
    editor.open_page(EditorPage::Problems);
    support::Window::new(1600.0).click(&mut editor, "Move it there");

    support::settled(&mut editor);
    let at = nodes::modules(&support::scene(&editor, &area()))
        .iter()
        .find_map(|module| match &module.module {
            AreaModule::Life(life) => life.at,
            _ => None,
        })
        .expect("the hermit stands in the area");
    assert!(
        at.x < 3.0,
        "the hermit stands where the hero can walk: {at:?}"
    );
}

/// What the engine works out (here the lamps a lane's kind stands along it) is left out one piece
/// at a time: it is gone and nothing takes its place, each one step to undo, and every other lamp
/// left standing.
#[test]
fn what_the_engine_worked_out_is_left_out_where_it_stands() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let lane = json!({
        "type": "way",
        "way": path("way", "lane"),
        "points": [{ "x": 2.0, "y": 4.0 }, { "x": 14.0, "y": 4.0 }],
    });
    let game = Game::new()
        .area(support::AREA, &Map::open(16, 8), json!([lane]))
        .hero(support::AREA, 1.0, 1.0)
        .prop("lamp", json!([]))
        .row(
            "way",
            "lane",
            json!({
                "width": 2.0,
                "terrain": path("terrain", testkit::TURF),
                "steepest": 8.0,
                "shoulder": 1.0,
                "along": [{ "stands": path("prop", "lamp"), "apart": 4.0 }],
            }),
        )
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let whole = Rect::new(Pos::new(0.0, 0.0), Size::new(16.0, 8.0));
    let lamps = |editor: &mut Editor| -> Vec<(Pos<Meters>, Worked)> {
        support::settled(editor);
        let snapshot = support::shown(editor, &area());
        automatic::worked_within(&snapshot, whole)
            .into_iter()
            .filter(|worked| worked.laid.piece == AutomaticPiece::Prop)
            .map(|worked| (worked.laid.middle(), worked))
            .collect()
    };
    let standing = lamps(&mut editor);
    assert_eq!(
        standing.len(),
        6,
        "a lamp every 4 m along both sides of the lane"
    );

    for left in [5, 4] {
        let (at, worked) = lamps(&mut editor)[0].clone();
        let snapshot = support::shown(&mut editor, &area());
        assert!(automatic::leave_out(&mut editor, &snapshot, &worked));
        let standing: Vec<Pos<Meters>> = lamps(&mut editor).into_iter().map(|(at, _)| at).collect();
        assert!(
            !standing.contains(&at) && standing.len() == left,
            "left out, the lamp is gone and nothing takes its place"
        );
    }

    editor.undo();
    assert_eq!(lamps(&mut editor).len(), 5, "each is one step to undo");
}

/// The smallest house of three storeys the editor lays comes with flights a player walks up,
/// from its ground storey up both flights to its top storey.
#[test]
fn the_smallest_house_the_editor_lays_is_walked_up_to_its_top_storey() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(housing(), &scratch);
    let armed = Armed::File(path("building", "house"));
    let corner = Pos::new(4.0, 4.0);
    let lay = |editor: &mut Editor, long: f64| {
        let mut gesture = Gesture::drag(
            DrawShape::Patch,
            corner,
            corner + Offset::new(long, HOUSE_DEEP),
        );
        gesture.unsnapped = true;
        support::lay(editor, &area(), &armed, |set| set.notches = 1, &gesture);
        support::settled(editor);
        !nodes::modules(&support::scene(editor, &area())).is_empty()
    };
    let long = (4..64)
        .map(|steps| f64::from(steps) * Lattice::STEP.0)
        .find(|long| lay(&mut editor, *long))
        .expect("a house laid at some length");
    let content = support::content(&mut editor).clone();
    let snapshot = support::shown(&mut editor, &area());
    let area = snapshot.area();
    let mut world = World::new();
    world.insert_resource(content);
    let goer = Goer {
        wild: false,
        climbs: true,
        sky: SkyOver::of(&world),
    };
    let middle = corner + Offset::new(long / 2.0, HOUSE_DEEP / 2.0);
    let stood = |storey: u8| {
        let at = area.walk_on(Storey(storey), false).nearest(middle);
        StoreyPos::new(
            at.expect("somewhere to stand on every storey"),
            Storey(storey),
        )
    };
    assert!(
        area.way(goer, stood(0), stood(2)).is_some(),
        "a walk from the ground storey of a house {long} m long leads up to its top storey"
    );
}

/// How far a house the test lays reaches south.
const HOUSE_DEEP: f64 = 4.0;

/// A game whose field is wide enough for a house, and a kind of house of plain walls with a flight
/// of stairs.
fn housing() -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    Game::new()
        .area(support::AREA, &Map::open(32, 32), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .sfx("creak")
        .row(
            "material",
            "stone",
            json!({
                "drawn_by": { "shader": path("shader", "stone") },
                "footstep": path("sound", "creak"),
            }),
        )
        .row(
            "wall",
            "plain",
            json!({ "made_of": path("material", "stone"), "height": 3.0, "thick": 0.3 }),
        )
        .row(
            "floor",
            "slab",
            json!({ "made_of": path("material", "stone") }),
        )
        .row(
            "building",
            "house",
            json!({
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "roof": { "shape": "flat", "material": path("material", "stone") },
                "door": path("prop", "door"),
                "windows": null,
                "stairs": {
                    "made_of": path("material", "stone"),
                    "rise": 0.2,
                    "going": 0.25,
                    "width": 1.0,
                },
            }),
        )
        .prop_of(
            "door",
            testkit::box_glb(Vec3::new(1.0, 2.0, 0.4), "wood", grey),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
}

#[test]
fn an_arrival_is_called_by_what_its_area_is_called_not_its_path() {
    let scratch = tempfile::tempdir().expect("scratch");
    let warp = json!({
        "runs_on": "object",
        "variables": { "to": { "type": "place" } },
        "nodes": {
            "entered": { "type": "on", "event": "entered", "by": "characters", "next": "warp" },
            "warp": { "type": "warp", "to": { "var": "to" } }
        }
    });
    let door = json!([{
        "type": "place",
        "name": "door",
        "outlines": [testkit::box_border([0.0, 0.0, 1.0, 1.0])],
        "scripts": [{
            "script": path("script", "warp"),
            "values": { "to": { "area": area(), "x": 1.0, "y": 1.0 } }
        }]
    }]);
    let game =
        support::game()
            .row("script", "warp", warp)
            .area("hall", &testkit::Map::open(4, 4), door);
    let editor = support::open(game, &scratch);
    let shown = HashMap::new();

    let names: Vec<(String, Option<String>)> = pins::arrivals(&editor, &area())
        .iter()
        .filter(|arrival| !arrival.initial_spawn)
        .map(|arrival| arrival.names(&editor, &shown))
        .collect();
    assert_eq!(names, [("Hall".to_owned(), Some("door".to_owned()))]);
}
