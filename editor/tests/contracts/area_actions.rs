use std::collections::HashMap;

use bevy::ecs::world::World;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::moves::{self, PathMove};
use editor::shown::{ShownList, ShownListRow};
use editor::tabs::{EditorPage, TabsClosed};
use editor::views::area::area_places::AreaWarp;
use editor::views::area::area_told;
use editor::views::area::automatic::{self, Worked};
use editor::views::area::catalogue;
use editor::views::area::draw::{CardSet, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::nodes::SceneTree;
use editor::views::area::pins;
use editor::views::area::scene_tree;
use editor::views::area::show::ShowTick;
use editor::views::area::warps::LeadsTo;
use editor::views::area::{AreaAction, nodes, run_action, select, view_key};
use editor::views::sound::SourcePick;
use engine::core::content::{ContentFile, fields_file};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Meters, Storey, StoreyPos};
use engine::core::work::WorkStep;
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::climbs::Goer;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{AreaDef, AreaModule};
use engine::systems::build::Lattice;
use serde_json::{Value, json};
use ui::egui;

use crate::page::node;
use crate::support::{self, Frames, area, key};
use testkit::{Game, Map, chain, path, script, told};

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
    editor.select_nodes(&area(), rows);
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
    let warp = Armed::Ready(ReadyCard::Warp);
    let leads = |set: &mut CardSet| {
        set.warp.leads_to = Some(LeadsTo::Area(path("area", "hall")));
        set.warp.marked_by = Some(path("prop", "arch"));
    };
    let here = Gesture::click(DrawShape::Spot, Pos::new(8.0, 8.0));
    assert!(support::lay(&mut editor, &area(), &warp, leads, &here));

    let far = support::shown(&mut editor, &hall);
    editor.select_nodes(&hall, vec!["/0".to_owned()]);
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
        .expect("the warp's place");
    let snapshot = support::shown(&mut editor, &area());
    run_action(&mut editor, &snapshot, AreaAction::ReturnWarp(place));
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(marks(&editor, &hall), marked, "marked as this end is");
    assert_eq!(
        support::told(&editor),
        "",
        "the scene shows where it stands"
    );
    let (this, arrives) = support::warp_of(&editor, &area());
    let (back, returns) = support::warp_of(&editor, &hall);
    let outside = |warp: &[Vec<Pos<Meters>>], at: Option<Pos<Meters>>| {
        let at = at.expect("the warp says where it leads");
        (warp.iter()).all(|outline| !engine::core::geometry::inside_outline(outline, at))
    };
    assert!(
        outside(&back, arrives),
        "who goes through stands outside the warp back"
    );
    assert!(
        outside(&this, returns),
        "who comes back stands outside this warp"
    );

    editor.undo();
    support::files(&mut editor);
    assert!(
        support::scene(&editor, &hall).is_empty(),
        "the warp back is one undo"
    );
}

/// A game opened with something wrong goes on without the files that don't load, and numbers its
/// things otherwise than its files do for as long as that is wrong.
#[test]
fn a_way_back_is_marked_as_the_games_warps_are_beside_a_file_that_doesnt_load() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hall = path("area", "hall");
    let game = Game::new()
        .area(support::AREA, &Map::open(16, 16), json!([]))
        .area("hall", &Map::open(16, 16), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .prop("anvil", json!([]))
        .prop("arch", json!([]))
        .prop("barrel", json!([]));
    let mut editor = support::open(game, &scratch);
    let warp = Armed::Ready(ReadyCard::Warp);
    let leads = |set: &mut CardSet| {
        set.warp.leads_to = Some(LeadsTo::Area(path("area", "hall")));
        set.warp.marked_by = Some(path("prop", "barrel"));
    };
    let here = Gesture::click(DrawShape::Spot, Pos::new(8.0, 8.0));
    assert!(support::lay(&mut editor, &area(), &warp, leads, &here));
    let alone = nodes::change_scene(&mut editor, &area(), |scene| {
        let place = nodes::modules(scene.nodes()).into_iter();
        let mut place = place.filter(|placed| matches!(placed.module, AreaModule::Place(_)));
        let place = place.next().expect("the warp's place").module;
        SceneTree::new(scene).append(vec![SceneNode::module(place)]);
        Some("A warp in no group".to_owned())
    });
    assert!(alone, "{}", support::told(&editor));
    nodes::change_scene(&mut editor, &hall, |scene| {
        SceneTree::new(scene).remove(&["/0".to_owned()]);
        Some("Take the far end away".to_owned())
    });
    support::settled(&mut editor);

    support::close(&mut editor);
    let anvil = scratch
        .path()
        .join("game")
        .join(fields_file(&path("prop", "anvil")));
    let stated = std::fs::read(&anvil).expect("the anvil");
    let mut stated: Value = serde_json::from_slice(&stated).expect("its fields");
    let fields = stated.as_object_mut().expect("fields");
    fields.insert("no_such_field".to_owned(), json!(true));
    std::fs::write(&anvil, stated.to_string()).expect("written");
    let mut editor = support::reopen(&scratch);
    assert!(!editor.project.as_ref().expect("a project").loads());
    let content = editor.loaded().expect("the rest of the game");
    let anvil = content.by_path::<PropDef>(&path("prop", "anvil"));
    assert!(anvil.is_none(), "the game goes on without the anvil");
    let snapshot = support::shown(&mut editor, &area());
    run_action(
        &mut editor,
        &snapshot,
        AreaAction::ReturnWarp("/1".to_owned()),
    );
    editor.finish_busy();

    let reader = editor.reader().expect("a reader");
    let modules = nodes::modules(&support::scene(&editor, &hall));
    let mark = modules.iter().find_map(|placed| match &placed.module {
        AreaModule::Thing(thing) => Some(reader.path_of(thing.prop?)?.to_owned()),
        _ => None,
    });
    let said = support::told(&editor);
    assert_eq!(mark, Some(path("prop", "barrel")), "{said}");
}

/// The cards at hand, the group whose kinds are shown and what a warp's card names are of files,
/// and go where those go.
#[test]
fn the_cards_at_hand_go_with_the_files_they_are_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .prop("barrel", json!([]))
        .prop("arch", json!([]))
        .group("pew", json!([{ "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 0.5, "y": 0.5 } }]));
    let mut editor = support::open(game, &scratch);
    editor.open_path(&area());
    let barrel = Armed::File(path("prop", "barrel"));
    editor.views.area.ensure_view(&area());
    catalogue::used(&mut editor, barrel.clone());
    catalogue::arm(&mut editor, &view_key(&area()), barrel.clone());
    let slot = catalogue::hotbar(&editor).slot_of(&barrel).expect("a slot");
    catalogue::keep(&mut editor, slot);
    let view = editor.views.area.ensure_view(&area());
    view.catalogue.opened = Some((Armed::File(path("group", "pew")), "pew".to_owned()));
    view.drawing.set.warp.marked_by = Some(path("prop", "arch"));

    let kept = |file: &str| format!("kept/{file}");
    let of = [("prop", "barrel"), ("prop", "arch"), ("group", "pew")];
    let moved = of.map(|(table, name)| path(table, name));
    let moves = moved.clone().map(|file| PathMove::new(&file, kept(&file)));
    moves::apply(&mut editor, &moves, "Keep them".to_owned()).expect("moved");
    support::settled(&mut editor);
    let at_hand = |editor: &Editor| {
        let view = editor.views.area.view(&view_key(&area()));
        let opened = view.catalogue.opened.as_ref().map(|(card, _)| card.clone());
        (
            [
                catalogue::hotbar(editor).slot(slot).cloned(),
                view.drawing.armed().cloned(),
                opened,
            ],
            view.drawing.set.warp.marked_by.clone(),
        )
    };
    let cards = |[barrel, arch, pew]: [String; 3]| {
        let [barrel, pew] = [barrel, pew].map(|file| Some(Armed::File(file)));
        ([barrel.clone(), barrel, pew], Some(arch))
    };
    assert_eq!(
        at_hand(&editor),
        cards(moved.clone().map(|file| kept(&file)))
    );

    editor.undo();
    support::settled(&mut editor);
    assert_eq!(at_hand(&editor), cards(moved), "and back with them");
}

/// What *Listen* plays is of the scene as it is now, and so is what a click on a sound's name picks.
#[test]
fn listening_follows_the_scene_with_the_camera_still() {
    let scratch = tempfile::tempdir().expect("scratch");
    let whole = testkit::box_border([0.0, 0.0, 16.0, 16.0]);
    let clip = |name: &str| format!("audio/{name}.wav");
    let scene = json!([
        { "type": "thing", "name": "Yard", "at": { "x": 1.5, "y": 1.5 }, "use": {} },
        { "type": "place", "name": "Mill", "outlines": [whole], "sounds": [{ "sound": clip("wind") }] },
    ]);
    let game = support::game()
        .asset(&clip("wind"), testkit::wav())
        .asset(&clip("bell"), testkit::wav())
        .area(support::AREA, &Map::open(16, 16), scene);
    let mut editor = support::open(game, &scratch);
    editor.views.area.ensure_view(&area()).listens = true;
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let hears = |editor: &mut Editor, frames: &mut Frames, name: &str| {
        support::come(&editor.work.clone(), name, || {
            support::area_frames(frames, editor, &area(), Vec::new());
            let listening = editor.views.sound.listening.as_ref()?;
            let zone = listening.heard.first()?;
            let clip = zone.zone.layers.first()?.src.as_str();
            clip.contains(name).then_some(())
        });
    };
    hears(&mut editor, &mut frames, "wind");
    let listening = editor.views.sound.listening.as_mut();
    listening.expect("what is heard").solo = Some((0, 0));

    let bell = json!({ "type": "place", "name": "Mill", "outlines": [whole], "sounds": [{ "sound": clip("bell") }] });
    let reader = editor.reader().expect("a reader");
    let bell: AreaModule = reader.from_json(&bell).expect("a place");
    let changed = nodes::change_scene(&mut editor, &area(), |scene| {
        *scene.module_mut("/1")? = bell;
        SceneTree::new(scene).remove(&["/0".to_owned()]);
        Some("Ring a bell".to_owned())
    });
    assert!(changed, "{}", support::told(&editor));
    support::settled(&mut editor);
    hears(&mut editor, &mut frames, "bell");
    let listening = editor
        .views
        .sound
        .listening
        .as_ref()
        .expect("what is heard");
    assert_eq!(listening.solo, Some((0, 0)), "it plays alone still");
    let Some(SourcePick::Node(node)) = &listening.heard[0].source.pick else {
        panic!("a place makes the sound");
    };
    let project = editor.project.as_ref().expect("a project");
    let version = project.files.scene_version(&area()).expect("a scene");
    assert_eq!(node.place(project, version).as_deref(), Ok("/0"));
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
        automatic::leave_out(&mut editor, &snapshot, &worked);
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
        let at = area
            .whole(testkit::off())
            .walk_on(Storey(storey), false)
            .nearest(middle);
        StoreyPos::new(
            at.expect("somewhere to stand on every storey"),
            Storey(storey),
        )
    };
    assert!(
        area.whole(testkit::off())
            .way(goer, stood(0), stood(2))
            .is_some(),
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
    let warp = json!([{
        "type": "place",
        "name": "warp",
        "outlines": [testkit::box_border([0.0, 0.0, 1.0, 1.0])],
        "script": chain(json!({ "when_entered": { "who": "characters" } }), json!([{ "send_to": {
            "to": { "area": area(), "x": 1.0, "y": 1.0 },
            "who": told("visitor"),
        } }])),
    }]);
    let game = support::game().area("hall", &testkit::Map::open(4, 4), warp);
    let editor = support::open(game, &scratch);
    let shown = HashMap::new();

    let project = editor.project.as_ref().expect("a project");
    let reader = project.reader();
    let files = (&project.files, &*project.usages, &*reader);
    let names: Vec<(String, Option<String>)> = pins::arrivals(files, &area())
        .iter()
        .filter(|arrival| !arrival.initial_spawn)
        .map(|arrival| arrival.names(&editor, &shown))
        .collect();
    assert_eq!(names, [("Hall".to_owned(), Some("warp".to_owned()))]);
}

/// The warps in and out of an area count those that copies of saved groups bring, a copy inside
/// another too, each going to its copy: a warp a copy leaves out is none. Every scene of the game is
/// gone through for them, which no frame waits for.
#[test]
fn the_warps_in_and_out_of_an_area_hold_those_its_copies_bring() {
    let scratch = tempfile::tempdir().expect("scratch");
    let warp = |to: String| {
        json!([{
            "type": "place",
            "name": "warp",
            "outlines": [testkit::box_border([0.0, 0.0, 1.0, 1.0])],
            "script": chain(json!({ "when_entered": { "who": "characters" } }), json!([{ "send_to": {
                "to": { "area": to, "x": 3.5, "y": 3.5 },
                "who": told("visitor"),
            } }])),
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
    shut["own"] = json!({ "warp": null });
    let game = support::game()
        .group("gate", warp(path("area", "hall")))
        .group("back", warp(area()))
        .group("porch", json!([copy("back", 0.0)]))
        .area("hall", &Map::open(8, 8), json!([copy("porch", 1.0)]))
        .area(
            support::AREA,
            &Map::open(8, 8),
            json!([shut, copy("gate", 4.0)]),
        );
    let mut editor = support::open(game, &scratch);
    support::shown(&mut editor, &area());
    let warp = |node: &str| AreaWarp {
        area: path("area", "hall"),
        node: node.to_owned(),
    };
    let hold = editor.work.hold(|kind| kind.step == WorkStep::Preparing);
    assert!(area_told::warps(&mut editor, &area()).is_none());
    drop(hold);
    let warps = support::come(&editor.work.clone(), "the warps", || {
        area_told::warps(&mut editor, &area())
    });
    assert_eq!(warps.inward, [warp("/0")]);
    assert_eq!(warps.outward, [warp("/1")]);
}

/// What a thing, a place or a life does is read on its card in the panel, in one place.
#[test]
fn what_is_placed_does_stands_once_on_its_card() {
    let scratch = tempfile::tempdir().expect("scratch");
    let waits = |trigger: &str| {
        chain(
            json!({ trigger: {} }),
            json!([{ "wait": { "seconds": 1 } }]),
        )
    };
    let bell = json!({
        "type": "thing",
        "name": "bell",
        "at": { "x": 4.0, "y": 4.0 }, "use": {},
        "script": waits("when_used"),
    });
    let yard = json!({
        "type": "place",
        "name": "yard",
        "outlines": [[{ "x": 1.0, "y": 1.0 }, { "x": 3.0, "y": 1.0 }, { "x": 3.0, "y": 3.0 }]],
        "script": waits("when_entered"),
    });
    let pack = json!({
        "type": "life",
        "name": "pack",
        "waves": { "rounds": [{ "who": [{ "what": path("npc", "wolf") }] }] },
        "script": waits("when_round_cleared"),
    });
    let game = support::game()
        .npc("wolf", 8.0, json!({}))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([bell, yard, pack]);
        });
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let mut window = support::Window::tall();
    window.frame(&mut editor, Vec::new());
    support::shown(&mut editor, &area());
    for (node, trigger) in [
        ("/0", "When used"),
        ("/1", "When entered"),
        ("/2", "When round"),
    ] {
        editor.select_nodes(&area(), vec![node.to_owned()]);
        let drawn = window.frame(&mut editor, Vec::new());
        let times = |text: &str| {
            let shown = drawn.0.iter().filter(|(shown, _)| shown.starts_with(text));
            shown.count()
        };
        assert_eq!(times("Script"), 1, "{node}: {drawn:?}");
        assert_eq!(times(trigger), 1, "{node}: {drawn:?}");
    }

    let told = window.told(&mut editor).thing.expect("the panel's script");
    let head = node(&told, "when_round_cleared").rect.center_top() + egui::vec2(0.0, 18.0);
    window.click_at(&mut editor, head, egui::PointerButton::Primary);
    window.press(&mut editor, egui::Key::Escape, egui::Modifiers::NONE);
    window.press(&mut editor, egui::Key::Slash, egui::Modifiers::COMMAND);
    window.type_text(&mut editor, "When a round");
    let list = window.told(&mut editor).picker.expect("the list of nodes");
    let offered: Vec<&str> = list.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(offered, ["When a round begins", "When a round is cleared"]);
}

/// The one list the panel shows whose place ends in `list`.
fn list_shown(window: &mut support::Window, editor: &mut Editor, list: &str) -> ShownList {
    window.frame(editor, Vec::new());
    let told = window.told(editor);
    let lists = told.thing.expect("the panel tells of its lists").lists;
    let places: Vec<String> = lists.iter().map(|shown| shown.pointer.clone()).collect();
    let found = lists
        .into_iter()
        .find(|shown| shown.pointer.ends_with(list));
    found.unwrap_or_else(|| panic!("{list} shows among {places:?}"))
}

/// The rounds of a life, one standing or the next one to be laid, are told to a probe as the rows
/// of any list: each goes where its header is dragged, and its cross takes it off. What the life
/// does as one of them is cleared stays with it, and goes with it.
#[test]
fn a_round_goes_where_its_header_is_dragged_and_its_cross_takes_it_off() {
    let round = |count: u32| json!({ "who": [{ "what": path("npc", "wolf") }], "count": count });
    let cleared = |round: u32, to: &str| json!({ "when_round_cleared": { "round": round }, "to": { "next": to } });
    let wait = json!({ "seconds": 1 });
    let life = json!({
        "type": "life", "name": "pack", "waves": { "rounds": [round(2), round(3), round(4)] },
        "script": script(json!({
            "of_two": cleared(1, "for_all"), "of_three": cleared(2, "for_all"),
            "of_four": cleared(3, "its_own"),
            "its_own": { "wait": wait, "to": { "next": "for_all" } }, "for_all": { "wait": wait },
        })),
    });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .edit_scene(support::AREA, |scene| *scene = json!([life]));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let mut window = support::Window::tall();
    support::shown(&mut editor, &area());
    let list = "/waves/rounds";
    let counts = |editor: &mut Editor| -> Vec<Value> {
        let scene = scene_file(editor, &scratch);
        let rounds = scene.pointer("/0/waves/rounds").and_then(Value::as_array);
        let rounds = rounds.expect("the rounds").iter();
        rounds.map(|round| round["count"].clone()).collect()
    };
    let told = |editor: &mut Editor| -> Vec<(String, Option<u64>)> {
        let scene = scene_file(editor, &scratch);
        let nodes = scene.pointer("/0/script/nodes").and_then(Value::as_object);
        let round = |node: &Value| node["when_round_cleared"]["round"].as_u64();
        let nodes = nodes.expect("its script").iter();
        nodes
            .map(|(key, node)| (key.clone(), round(node)))
            .collect()
    };
    let of = |key: &str, round: Option<u64>| (key.to_owned(), round);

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
    assert_eq!(
        told(&mut editor),
        [
            of("of_two", Some(3)),
            of("of_three", Some(1)),
            of("of_four", Some(2)),
            of("its_own", None),
            of("for_all", None),
        ]
    );
    let step = |editor: &Editor| {
        let steps = editor.project.as_ref().expect("a project").history.steps();
        steps.last().expect("a step").words.clone()
    };
    assert_eq!(step(&editor), "pack · Round 1 moved to 3");

    let rows = list_shown(&mut window, &mut editor, list).rows;
    let cross = rows[1].marks.remove.expect("a round has its cross");
    window.click_at(&mut editor, cross.center(), egui::PointerButton::Primary);
    assert_eq!(counts(&mut editor), [3, 2]);
    assert_eq!(
        told(&mut editor),
        [
            of("of_two", Some(2)),
            of("of_three", Some(1)),
            of("for_all", None)
        ],
        "what the one gone alone began went with it"
    );
    assert_eq!(step(&editor), "pack · Round 2 removed");
    window.click(&mut editor, "In order");
    window.click(&mut editor, "At random");
    assert_eq!(step(&editor), "pack · Order → At random");
    window.click(&mut editor, "again and again");
    assert_eq!(step(&editor), "pack · Again and again on");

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
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let mut window = support::Window::tall();
    support::shown(&mut editor, &area());
    let respawn = |editor: &mut Editor| scene_file(editor, &scratch)[0].get("respawn").cloned();

    let drawn = window.frame(&mut editor, Vec::new());
    let kind = drawn.rect("respawns after").expect("its kind");
    let time = drawn.rect("45").expect("its time");
    assert!(
        time.left() > kind.right() && time.y_range().contains(kind.center().y),
        "the time stands beside the kind: {drawn:?}"
    );

    window.click(&mut editor, "respawns after");
    window.click(&mut editor, "doesn't respawn");
    assert_eq!(respawn(&mut editor), Some(Value::Null));
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.rect("respawns after").is_none(), "{drawn:?}");

    window.click(&mut editor, "doesn't respawn");
    window.click(&mut editor, "respawns after");
    let time = respawn(&mut editor).expect("a time to begin with");
    assert!(time.is_number(), "{time}");
}
/// The scene of the start area as its file on disk holds it once all is written.
fn scene_file(editor: &mut Editor, scratch: &tempfile::TempDir) -> Value {
    support::written(editor);
    let file = scratch.path().join("game").join(area()).join("scene.json");
    serde_json::from_slice(&std::fs::read(file).expect("the scene")).expect("reads")
}
