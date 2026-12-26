use std::collections::HashMap;

use bevy::ecs::world::World;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::project::RowSelection;
use editor::shown::{ShownFormula, ShownList, ShownListRow};
use editor::tabs::{EditorPage, TabsClosed};
use editor::views::area::area_places::{self, Way};
use editor::views::area::automatic::{self, Worked};
use editor::views::area::draw::{CardSet, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::nodes::SceneTree;
use editor::views::area::pins;
use editor::views::area::scene_tree;
use editor::views::area::show::ShowTick;
use editor::views::area::warps::LeadsTo;
use editor::views::area::{AreaAction, AreaSnapshot, nodes, run_action, select, view_key};
use engine::core::content::ContentFile;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Meters, Storey, StoreyPos};
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::climbs::Goer;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{AreaDef, AreaModule};
use engine::systems::build::Lattice;
use serde_json::{Value, json};
use ui::egui;

use crate::support::{self, Frames, area, key};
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
        SceneTree::new(scene).append(vec![SceneNode::module(door)]);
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
        SceneTree::new(scene).append(more);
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
fn ctrl_g_groups_the_selection_once_wherever_the_pointer_is() {
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let (over_the_list, over_the_stage) = (egui::pos2(150.0, 400.0), egui::pos2(800.0, 300.0));
    for pointer in [over_the_list, over_the_stage] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = editor_with_a_door(&scratch);
        let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
        let mut frame = |events: Vec<egui::Event>| {
            support::area_frames(&mut frames, &mut editor, &area(), events)
        };
        frame(Vec::new());
        for events in support::click(frame(Vec::new()).leftmost("barn-doors")) {
            frame(events);
        }
        frame(vec![egui::Event::PointerMoved(pointer)]);
        let ctrl_g = [egui::Event::ModifiersChanged(ctrl)]
            .into_iter()
            .chain(key(egui::Key::G, ctrl))
            .collect();
        frame(ctrl_g);

        let scene = support::scene(&editor, &area());
        assert_eq!(scene.len(), 1);
        assert!(
            nodes::is_group(&scene[0]),
            "with the pointer at {pointer:?}"
        );
        let held = support::names(scene[0].children());
        assert_eq!(held, ["barn-doors"], "with the pointer at {pointer:?}");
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
        .whole()
        .prop("arch", json!([]));
    let mut editor = support::open(game, &scratch);
    let door = Armed::Ready(ReadyCard::Door);
    let leads = |set: &mut CardSet| {
        set.door.leads_to = Some(LeadsTo::Area(path("area", "hall")));
        set.door.marked_by = Some(path("prop", "arch"));
    };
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

    let marks = |editor: &Editor, bundle: &str| {
        let modules = nodes::modules(&support::scene(editor, bundle));
        let things = modules.iter().filter_map(|placed| match &placed.module {
            AreaModule::Thing(thing) => Some(thing.prop),
            _ => None,
        });
        things.collect::<Vec<_>>()
    };
    let marked = marks(&editor, &area());
    assert_eq!(marked.len(), 1, "its mark stands at it");
    let place = nodes::modules(&support::scene(&editor, &area()))
        .iter()
        .find(|placed| matches!(placed.module, AreaModule::Place(_)))
        .map(|placed| placed.pointer.clone())
        .expect("the door's place");
    let snapshot = support::shown(&mut editor, &area());
    run_action(&mut editor, &snapshot, AreaAction::ReturnDoor(place));
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(marks(&editor, &hall), marked, "marked as this end is");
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
        .npc("hermit", 10.0, json!({}))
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
    let door = json!([{
        "type": "place",
        "name": "door",
        "outlines": [testkit::box_border([0.0, 0.0, 1.0, 1.0])],
        "does": [{ "when_entered": { "who": "characters", "do": [
            { "send_to": { "to": { "area": area(), "x": 1.0, "y": 1.0 } } },
        ] } }],
    }]);
    let game = support::game().area("hall", &testkit::Map::open(4, 4), door);
    let editor = support::open(game, &scratch);
    let shown = HashMap::new();

    let names: Vec<(String, Option<String>)> = pins::arrivals(&editor, &area())
        .iter()
        .filter(|arrival| !arrival.initial_spawn)
        .map(|arrival| arrival.names(&editor, &shown))
        .collect();
    assert_eq!(names, [("Hall".to_owned(), Some("door".to_owned()))]);
}

/// The ways in and out of an area count the doors that copies of saved groups bring, a copy inside
/// another too, each going to its copy: a door a copy leaves out is none.
#[test]
fn the_ways_in_and_out_of_an_area_hold_the_doors_its_copies_bring() {
    let scratch = tempfile::tempdir().expect("scratch");
    let door = |to: String| {
        json!([{
            "type": "place",
            "name": "door",
            "outlines": [testkit::box_border([0.0, 0.0, 1.0, 1.0])],
            "does": [{ "when_entered": { "who": "characters", "do": [
                { "send_to": { "to": { "area": to, "x": 3.5, "y": 3.5 } } },
            ] } }],
        }])
    };
    let copy = |group: &str, at: f64| {
        json!({
            "type": "group",
            "based_on": path("group", group),
            "at": { "x": at, "y": 1.0 },
        })
    };
    let mut shut = copy("gate", 6.0);
    shut["own"] = json!({ "door": null });
    let game = support::game()
        .group("gate", door(path("area", "hall")))
        .group("back", door(area()))
        .group("porch", json!([copy("back", 0.0)]))
        .area("hall", &Map::open(8, 8), json!([copy("porch", 1.0)]))
        .area(
            support::AREA,
            &Map::open(8, 8),
            json!([shut, copy("gate", 4.0)]),
        );
    let mut editor = support::open(game, &scratch);
    support::shown(&mut editor, &area());
    let way = |node: &str| Way {
        area: path("area", "hall"),
        node: node.to_owned(),
    };
    assert_eq!(area_places::ways_in(&editor, &area()), [way("/0")]);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area shows");
    assert_eq!(area_places::ways_out(&snapshot), [way("/1")]);
}

/// What a thing or a place does is read and added to on its card in the panel, in one place.
#[test]
fn what_a_thing_and_a_place_do_stands_once_on_their_cards() {
    let scratch = tempfile::tempdir().expect("scratch");
    let does = |heading: &str| json!([{ heading: { "do": [{ "wait": { "seconds": 1 } }] } }]);
    let bell = json!({
        "type": "thing",
        "name": "bell",
        "at": { "x": 4.0, "y": 4.0 }, "use": {},
        "does": does("when_used"),
    });
    let yard = json!({
        "type": "place",
        "name": "yard",
        "outlines": [[{ "x": 1.0, "y": 1.0 }, { "x": 3.0, "y": 1.0 }, { "x": 3.0, "y": 3.0 }]],
        "does": does("when_entered"),
    });
    let game = support::game().edit_scene(support::AREA, |scene| {
        *scene = json!([bell, yard]);
    });
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let mut window = support::Window::tall();
    window.frame(&mut editor, Vec::new());
    support::shown(&mut editor, &area());
    for (node, heading) in [("/0", "When used"), ("/1", "When entered")] {
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![node.to_owned()]);
        let drawn = window.frame(&mut editor, Vec::new());
        let times = |text: &str| drawn.0.iter().filter(|(shown, _)| shown == text).count();
        assert_eq!(times("What it does"), 1, "{node}: {drawn:?}");
        assert_eq!(times(heading), 1, "{node}: {drawn:?}");
    }
}

/// Draws the page of the area until it stands on what its files hold now.
fn stand(window: &mut support::Window, editor: &mut Editor) -> support::Drawn {
    support::come(&editor.work.clone(), "the scene's document", || {
        let drawn = window.frame(editor, Vec::new());
        (!editor.views.area.view(&view_key(&area())).making_doc()).then_some(drawn)
    })
}

/// Presses the box of the panel that waits for a thing.
fn choose(window: &mut support::Window, editor: &mut Editor) {
    let drawn = stand(window, editor);
    let mut boxes = drawn.0.iter();
    let waits = boxes.rfind(|(text, _)| text == "Choose…");
    let (_, rect) = waits.unwrap_or_else(|| panic!("a box waits for a thing: {drawn:?}"));
    window.click_at(editor, rect.center(), egui::PointerButton::Primary);
}

/// The one list of steps the panel shows whose place ends in `list`.
fn list_shown(window: &mut support::Window, editor: &mut Editor, list: &str) -> ShownList {
    stand(window, editor);
    let told = window.told(editor);
    let lists = told.thing.expect("the panel tells of its lists").lists;
    let places: Vec<String> = lists.iter().map(|shown| shown.pointer.clone()).collect();
    let found = lists
        .into_iter()
        .find(|shown| shown.pointer.ends_with(list));
    found.unwrap_or_else(|| panic!("{list} shows among {places:?}"))
}

/// Adds the step the menu finds for `typed` to the list whose place ends in `list`.
fn add_step(window: &mut support::Window, editor: &mut Editor, list: &str, typed: &str) {
    let add = list_shown(window, editor, list).add;
    let add = add.expect("the list ends in what adds a step").center();
    window.click_at(editor, add, egui::PointerButton::Primary);
    window.type_text(editor, typed);
    window.press(editor, egui::Key::Enter, egui::Modifiers::NONE);
    support::files(editor);
}

/// What each row of the list whose place ends in `list` says it lacks.
fn lacking(window: &mut support::Window, editor: &mut Editor, list: &str) -> Vec<Option<String>> {
    let rows = list_shown(window, editor, list).rows.into_iter();
    rows.map(|row| row.step.and_then(|step| step.lacks))
        .collect()
}

/// A step that is of another thing of the game stands on the panel saying so until that thing is
/// picked, and is written with it.
#[test]
fn a_step_of_a_thing_not_picked_yet_waits_on_the_panel_and_is_written_once_it_is() {
    let bell = json!({
        "type": "thing", "name": "bell", "at": { "x": 4.0, "y": 4.0 }, "use": {},
        "does": [{ "when_used": { "do": [{ "wait": { "seconds": 1 } }] } }],
    });
    let (coin, spark) = (path("item", "coin"), path("effect", "spark"));
    for (typed, lacks, picked, written) in [
        (
            "drop loot",
            "an item",
            "coin",
            json!({ "drop_loot": { "items": [{ "item": coin }] } }),
        ),
        (
            "show an effect",
            "an effect",
            "spark",
            json!({ "show": { "play": { "effect": spark } } }),
        ),
        (
            "give an item",
            "an item",
            "coin",
            json!({ "give": { "item": coin } }),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game()
            .item("coin", json!({}))
            .vfx("spark")
            .edit_scene(support::AREA, |scene| *scene = json!([bell]));
        let mut editor = support::open(game, &scratch);
        editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
        let mut window = support::Window::tall();
        support::shown(&mut editor, &area());
        let list = "/when_used/do";
        let before = scene_file(&mut editor, &scratch);

        add_step(&mut window, &mut editor, list, typed);
        assert_eq!(
            lacking(&mut window, &mut editor, list),
            [None, Some(lacks.to_owned())],
            "{typed}"
        );
        assert_eq!(scene_file(&mut editor, &scratch), before, "{typed} waits");

        choose(&mut window, &mut editor);
        window.type_text(&mut editor, picked);
        window.press(&mut editor, egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(support::refused(&mut editor), None, "{typed}");
        assert_eq!(lacking(&mut window, &mut editor, list), [None, None]);
        let scene = scene_file(&mut editor, &scratch);
        let step = scene.pointer("/0/does/0/when_used/do/1");
        assert_eq!(step, Some(&written), "{typed}");
    }
}

/// The formula box of the panel whose place ends in `at`, pressed.
fn press_formula(window: &mut support::Window, editor: &mut Editor, at: &str) -> ShownFormula {
    let find = |window: &mut support::Window, editor: &mut Editor| {
        stand(window, editor);
        let told = window.told(editor);
        let mut boxes = told.formulas.into_iter();
        let found = boxes.find(|shown| shown.pointer.ends_with(at));
        found.unwrap_or_else(|| panic!("a box for {at}"))
    };
    let shown = find(window, editor).rect.center();
    window.click_at(editor, shown, egui::PointerButton::Primary);
    find(window, editor)
}

/// Types `typed` over the formula whose place ends in `at`: why the game refused it, where it did.
fn type_formula(
    window: &mut support::Window,
    editor: &mut Editor,
    at: &str,
    typed: &str,
) -> Option<String> {
    press_formula(window, editor, at);
    window.press(editor, egui::Key::A, egui::Modifiers::COMMAND);
    window.type_text(editor, typed);
    window.press(editor, egui::Key::Enter, egui::Modifiers::NONE);
    let refused = support::refused(editor);
    stand(window, editor);
    refused
}

/// The panel of a life whose one round, which is open, wakes the life as it is cleared.
fn a_round_open(
    scratch: &tempfile::TempDir,
    mut window: support::Window,
) -> (Editor, support::Window) {
    let round = json!({
        "who": [{ "what": path("npc", "wolf") }],
        "when_cleared": [{ "wake": { "life": "pack" } }],
    });
    let life = json!({ "type": "life", "name": "pack", "waves": { "rounds": [round] } });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .prop("fire", json!([]))
        .edit_scene(support::AREA, |scene| *scene = json!([life]));
    let mut editor = support::open(game, scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    support::shown(&mut editor, &area());
    stand(&mut window, &mut editor);
    window.click(&mut editor, "Round 1");
    (editor, window)
}

/// The rounds of a life, one standing or the next one to be laid, are told to a probe as the rows
/// of any list: each goes where its header is dragged, and its cross takes it off.
#[test]
fn a_round_goes_where_its_header_is_dragged_and_its_cross_takes_it_off() {
    let round = |count: u32| json!({ "who": [{ "what": path("npc", "wolf") }], "count": count });
    let life = json!({
        "type": "life", "name": "pack", "waves": { "rounds": [round(2), round(3), round(4)] },
    });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .edit_scene(support::AREA, |scene| *scene = json!([life]));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut window = support::Window::tall();
    support::shown(&mut editor, &area());
    let list = "/waves/rounds";
    let counts = |editor: &mut Editor| -> Vec<Value> {
        let scene = scene_file(editor, &scratch);
        let rounds = scene.pointer("/0/waves/rounds").and_then(Value::as_array);
        let rounds = rounds.expect("the rounds").iter();
        rounds.map(|round| round["count"].clone()).collect()
    };

    let rows = list_shown(&mut window, &mut editor, list).rows;
    let from = rows[0]
        .marks
        .grip
        .expect("a round is carried by its header");
    let to = egui::pos2(from.center().x, rows[2].rect.bottom() - 2.0);
    for events in support::drag(from.center(), to) {
        window.frame(&mut editor, events);
    }
    assert_eq!(counts(&mut editor), [3, 4, 2]);
    let step = |editor: &Editor| {
        let steps = editor.project.as_ref().expect("a project").history.steps();
        steps.last().expect("a step").words.clone()
    };
    assert_eq!(step(&editor), "wolf living · Round 1 moved to 3");

    let rows = list_shown(&mut window, &mut editor, list).rows;
    let cross = rows[1].marks.remove.expect("a round has its cross");
    window.click_at(&mut editor, cross.center(), egui::PointerButton::Primary);
    assert_eq!(counts(&mut editor), [3, 2]);
    assert_eq!(step(&editor), "wolf living · Round 2 removed");
    window.click(&mut editor, "In order");
    window.click(&mut editor, "At random");
    assert_eq!(step(&editor), "wolf living · Order → At random");
    window.click(&mut editor, "again and again");
    assert_eq!(step(&editor), "wolf living · Again and again on");

    let standing = support::scene(&editor, &area());
    let Some(SceneNode::Module(life)) = standing.first() else {
        panic!("the life stands in the scene");
    };
    let drawing = &mut editor.views.area.ensure_view(&area()).drawing;
    drawing.arm(Armed::File(path("npc", "wolf")));
    drawing.set.next = Some(life.as_ref().clone());
    let rows = list_shown(&mut window, &mut editor, list).rows;
    let told = |row: &ShownListRow| row.marks.grip.is_some() && row.marks.remove.is_some();
    assert!(rows.len() == 2 && rows.iter().all(told), "of the next one");
}

/// Whether a creature that is gone respawns is picked by its kind, and only what respawns has a time,
/// beside its kind.
#[test]
fn what_becomes_of_a_creature_once_it_is_gone_is_picked_and_its_time_typed_beside_it() {
    let life = json!({
        "type": "life", "who": [{ "what": path("npc", "wolf") }], "count": 3, "respawn": 45.0,
        "outline": [[2.0, 2.0], [6.0, 2.0], [6.0, 6.0]],
    });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .edit_scene(support::AREA, |scene| *scene = json!([life]));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut window = support::Window::tall();
    support::shown(&mut editor, &area());
    let respawn = |editor: &mut Editor| scene_file(editor, &scratch)[0].get("respawn").cloned();

    let drawn = stand(&mut window, &mut editor);
    let kind = drawn.rect("respawns after").expect("its kind");
    let time = drawn.rect("45").expect("its time");
    assert!(
        time.left() > kind.right() && time.y_range().contains(kind.center().y),
        "the time stands beside the kind: {drawn:?}"
    );

    window.click(&mut editor, "respawns after");
    window.click(&mut editor, "doesn't respawn");
    assert_eq!(respawn(&mut editor), Some(Value::Null));
    let drawn = stand(&mut window, &mut editor);
    assert!(drawn.rect("respawns after").is_none(), "{drawn:?}");

    window.click(&mut editor, "doesn't respawn");
    window.click(&mut editor, "respawns after");
    let time = respawn(&mut editor).expect("a time to begin with");
    assert!(time.is_number(), "{time}");
}

/// Nobody is known where a round is cleared: a step added there says from the start that it needs
/// someone or a spot, its box offers those a round has, and what the game refuses of it is taken
/// back alone, the step staying as it stood.
#[test]
fn a_step_of_a_round_says_whom_or_where_it_is_for_and_outlasts_a_refusal() {
    let everyone = "everyone(characters, 60)";
    let fire = path("prop", "fire");
    let there = json!({ "type": "there" });
    let round_there = json!({
        "type": "everyone", "among": "characters", "within": 60, "from": there,
    });
    let cases = [
        (
            "place a prop",
            "a prop and a spot",
            Some(("a spot", "fire")),
            ("there: point", "everyone("),
            ("/place/at", "sought", "there"),
            json!({ "place": { "prop": fire, "at": there } }),
        ),
        (
            "remove a status",
            "someone it is for",
            None,
            ("everyone(", "there: point"),
            (
                "/remove/who",
                everyone,
                "everyone(characters, 60, from there)",
            ),
            json!({ "remove": { "who": round_there } }),
        ),
    ];
    for (typed, lacks, picks, (fits, never), (at, refused, taken), written) in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let (mut editor, mut window) = a_round_open(&scratch, support::Window::tall());
        let list = "/when_cleared";

        add_step(&mut window, &mut editor, list, typed);
        assert_eq!(
            lacking(&mut window, &mut editor, list),
            [None, Some(lacks.to_owned())]
        );
        let drawn = stand(&mut window, &mut editor);
        assert!(
            !drawn.any(|text| text.contains("missing field")),
            "{drawn:?}"
        );
        let first = typed.split(' ').next().expect("a word");
        let sentence = drawn.0.iter().filter(|(text, _)| text.starts_with(first));
        let sentence = sentence.map(|(_, rect)| rect.bottom()).reduce(f32::min);
        let needs = drawn.rect(&format!("needs {lacks}")).expect("it says so");
        assert!(
            sentence.is_some_and(|bottom| bottom <= needs.top()),
            "{typed}: what it lacks stands under its words, which have the width: {drawn:?}"
        );
        let mut still = lacks;
        if let Some((left, picked)) = picks {
            choose(&mut window, &mut editor);
            window.type_text(&mut editor, picked);
            window.press(&mut editor, egui::Key::Enter, egui::Modifiers::NONE);
            still = left;
        }
        assert_eq!(
            support::refused(&mut editor),
            None,
            "{typed} is only unfinished"
        );
        let before = scene_file(&mut editor, &scratch);
        press_formula(&mut window, &mut editor, at);
        window.press(&mut editor, egui::Key::ArrowDown, egui::Modifiers::NONE);
        let told = window.told(&mut editor).formulas;
        let shown = told.iter().find(|shown| shown.pointer.ends_with(at));
        let offered = &shown.expect("its box").offers;
        let has = |name: &str| offered.iter().any(|offer| offer.starts_with(name));
        assert!(has(fits), "{typed}: {offered:?}");
        for unfit in [never, "me: ", "them: "] {
            assert!(!has(unfit), "{typed} takes no {unfit}: {offered:?}");
        }

        let why = type_formula(&mut window, &mut editor, at, refused);
        assert!(why.is_some(), "{typed}: {refused} is refused");
        assert_eq!(scene_file(&mut editor, &scratch), before, "{typed} stays");
        assert_eq!(
            lacking(&mut window, &mut editor, list),
            [None, Some(still.to_owned())]
        );

        assert_eq!(
            type_formula(&mut window, &mut editor, at, taken),
            None,
            "{typed}"
        );
        assert_eq!(lacking(&mut window, &mut editor, list), [None, None]);
        let scene = scene_file(&mut editor, &scratch);
        let step = scene.pointer("/0/waves/rounds/0/when_cleared/1");
        assert_eq!(step, Some(&written), "{typed}");
    }
}

/// A step the file never held stands on the panel after the game refused it, as it was.
#[test]
fn a_step_refused_as_it_is_first_written_stays_on_the_panel() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut window) = a_round_open(&scratch, support::Window::tall());
    let list = "/when_cleared";
    let before = scene_file(&mut editor, &scratch);
    add_step(&mut window, &mut editor, list, "place a prop");
    let at = "/place/at";
    assert_eq!(type_formula(&mut window, &mut editor, at, "sought"), None);
    choose(&mut window, &mut editor);
    window.type_text(&mut editor, "fire");
    window.press(&mut editor, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        support::refused(&mut editor).is_some(),
        "nothing is kept as sought"
    );
    assert_eq!(
        scene_file(&mut editor, &scratch),
        before,
        "nothing is written"
    );
    assert_eq!(lacking(&mut window, &mut editor, list), [None, None]);

    assert_eq!(type_formula(&mut window, &mut editor, at, "there"), None);
    let scene = scene_file(&mut editor, &scratch);
    let place = json!({ "place": { "prop": path("prop", "fire"), "at": { "type": "there" } } });
    let step = scene.pointer("/0/waves/rounds/0/when_cleared/1");
    assert_eq!(step, Some(&place));
}

/// The scene of the start area as its file on disk holds it once all is written.
fn scene_file(editor: &mut Editor, scratch: &tempfile::TempDir) -> Value {
    support::written(editor);
    let file = scratch.path().join("game").join(area()).join("scene.json");
    serde_json::from_slice(&std::fs::read(file).expect("the scene")).expect("reads")
}
