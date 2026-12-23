use engine::systems::area::OBJECT_RUNNER;
use ui::egui;

use bevy::ecs::world::World;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::project::RowSelection;
use editor::tabs::EditorPage;
use editor::views::area::automatic::{self, TakeOver, Worked};
use editor::views::area::draw::{self, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Kind};
use editor::views::area::nodes::SceneTree;
use editor::views::area::pins;
use editor::views::area::scene_tree;
use editor::views::area::view_key;
use editor::views::area::{AreaAction, AreaSnapshot, nodes, run_action};
use engine::core::content::ContentFile;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{MeterPos, Meters, Storey, StoreyPos};
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::climbs::Goer;
use engine::systems::area::object::ObjectShape;
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{AreaDef, AreaModule};
use engine::systems::build::Lattice;
use serde_json::{Value, json};

use crate::support::{self, Frames, area, key};
use engine::core::script::ScriptDef;
use testkit::{Game, Map, path};

fn barn_door() -> Value {
    json!({
        "type": "object",
        "name": "barn-doors",
        "shape": { "type": "rect", "x": 2.5, "y": 2.5, "w": 2.0, "h": 2.0 }
    })
}

fn editor_with_a_door(scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(support::game(), scratch);
    let reader = editor.reader().expect("a reader");
    let door: AreaModule = reader.from_json(&barn_door()).expect("a door");
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append("", vec![SceneNode::module(ModuleNode::new(door))]);
        Some("Add a door".to_owned())
    }));
    editor
}

/// The door's node: the first of the start area's scene.
const DOOR: &str = "/0";

/// The name and shape of each object of the start area, in the order its scene lists them.
fn doors(editor: &Editor) -> Vec<(Option<String>, ObjectShape)> {
    nodes::modules(&support::scene(editor, &area()))
        .iter()
        .filter_map(|module| match module.module() {
            AreaModule::Object(object) => Some((object.name.clone(), object.shape)),
            _ => None,
        })
        .collect()
}

fn duplicate(editor: &mut Editor, rows: Vec<String>) {
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), rows);
    let snapshot = AreaSnapshot::for_bundle(editor, &area()).expect("the area is open");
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
    let (ObjectShape::Rect(was), ObjectShape::Rect(copy)) = (copies[0].1, copies[1].1) else {
        panic!("the doors are rects");
    };
    assert_eq!(
        (copy.origin.x - was.origin.x, copy.origin.y - was.origin.y),
        (1.0, 1.0),
        "the copy sits a metre on"
    );
    assert_ne!(copies[1].0, copies[0].0);

    editor.undo();
    assert_eq!(doors(&editor), original);
}

#[test]
fn copied_rows_paste_in_the_order_the_scene_lists_them_each_under_a_label_free_there() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = editor_with_a_door(&scratch);
    let reader = editor.reader().expect("a reader");
    let named = |name: &str| {
        let mut door = barn_door();
        door["name"] = json!(name);
        SceneNode::module(ModuleNode::new(reader.from_json(&door).expect("a door")))
    };
    let more: Vec<SceneNode> = (2..=10).map(|n| named(&format!("door-{n}"))).collect();
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append("", more);
        Some("Add doors".to_owned())
    }));
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::copy_rows(&mut editor, &snapshot, &["/9".to_owned(), "/1".to_owned()]);

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::paste_rows(&mut editor, &snapshot, "");

    let names = support::names(&support::scene(&editor, &area()));
    assert_eq!(names[names.len() - 2..], ["door-2", "door-10"]);

    let SceneNode::Module(mut stable) = named("stable-door") else {
        unreachable!("a door is a module");
    };
    stable.label = Some("Stable".to_owned());
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append("", vec![SceneNode::Module(stable)]);
        Some("Add a labelled door".to_owned())
    }));
    let last = format!("/{}", support::scene(&editor, &area()).len() - 1);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::copy_rows(&mut editor, &snapshot, &[last]);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::paste_rows(&mut editor, &snapshot, "");

    let scene = support::scene(&editor, &area());
    let labels: Vec<&str> = scene.iter().filter_map(SceneNode::label).collect();
    assert_eq!(labels, ["Stable", "Stable (1)"]);
}

#[test]
fn ctrl_g_over_the_scene_graph_groups_the_selection_into_a_new_folder() {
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
    assert!(nodes::is_folder(&scene[0]));
    assert_eq!(nodes::children_of(&scene[0]).len(), 1);
}

#[test]
fn an_optional_field_set_to_what_the_game_reads_without_it_stays_shown_to_edit_in_that_file_alone()
{
    let scratch = tempfile::tempdir().expect("scratch");
    let tuft =
        json!({ "type": "prop", "prop": path("prop", "tuft"), "at": { "x": 4.0, "y": 4.0 } });
    let game = Game::new()
        .prop("tuft", json!({ "type": "none" }))
        .area(support::AREA, &Map::open(8, 8), json!([tuft.clone()]))
        .area("cellar", &Map::open(8, 8), json!([tuft]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut show = |editor: &mut Editor, area: &str, events: Vec<egui::Event>| {
        editor.selection = RowSelection::parts(AreaDef::TABLE, area, vec!["/0".to_owned()]);
        support::area_frames(&mut frames, editor, area, events)
    };
    show(&mut editor, &area(), Vec::new());
    let set_scale = show(&mut editor, &area(), Vec::new()).at("+ scale");

    for events in support::click(set_scale) {
        show(&mut editor, &area(), events);
    }

    let drawn = show(&mut editor, &area(), Vec::new());
    assert!(!drawn.any(|text| text == "+ scale"), "{drawn:?}");
    assert!(drawn.any(|text| text == "scale"), "{drawn:?}");
    let cellar = path("area", "cellar");
    show(&mut editor, &cellar, Vec::new());
    let drawn = show(&mut editor, &cellar, Vec::new());
    assert!(drawn.any(|text| text == "+ scale"), "{drawn:?}");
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
        (vec![], path("script", "barn-doors")),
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
        let door: AreaModule = reader.from_json(&barn_door()).expect("a door");
        assert!(nodes::change_scene(&mut editor, &area(), |scene| {
            SceneTree::new(scene).append("", vec![SceneNode::module(ModuleNode::new(door))]);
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
            .filter_map(|module| match module.module() {
                AreaModule::Object(object) => Some(object.scripts.clone()),
                _ => None,
            })
            .flatten()
            .filter_map(|module| reader.path_of(module.script).map(str::to_owned))
            .collect();
        assert_eq!(scripts, std::slice::from_ref(&named), "{object_scripts:?}");
        let script = editor
            .read::<ScriptDef>(&named)
            .expect("a project")
            .expect("the script reads");
        assert_eq!(script.runs_on, OBJECT_RUNNER);
    }
}

#[test]
fn a_spawner_given_a_rect_first_spawns_over_the_whole_area_it_spawned_over_without_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let wolves = json!({
        "type": "spawner",
        "populations": [{ "population": path("population", "wolves"), "max_spawned_at_once": 2 }],
    });
    let game = Game::new()
        .npc("wolf", 20.0, json!([]))
        .population(
            "wolves",
            json!({ "spawns": [{ "type": "npc", "npc": path("npc", "wolf") }] }),
        )
        .area(support::AREA, &Map::open(10, 8), json!([wolves]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::area_frames(&mut frames, editor, &area(), events)
    };
    show(&mut editor, Vec::new());
    let set_within = show(&mut editor, Vec::new()).at("+ within");

    for events in support::click(set_within) {
        show(&mut editor, events);
    }
    support::files(&mut editor);

    let within: Vec<_> = nodes::modules(&support::scene(&editor, &area()))
        .iter()
        .filter_map(|module| match module.module() {
            AreaModule::Spawner(spawner) => Some(spawner.within),
            _ => None,
        })
        .collect();
    let whole = Rect::new(Pos::new(-0.5, -0.5), Size::new(10.0, 8.0));
    assert_eq!(within, [Some(whole)]);
}

#[test]
fn a_door_back_from_a_warps_destination_stands_beside_where_the_warp_lands() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hall = path("area", "hall");
    let door = json!({
        "type": "object",
        "name": "door",
        "shape": { "type": "point", "x": 4.0, "y": 4.0 },
        "scripts": [{
            "script": path("script", "warp"),
            "values": { "to": { "area": hall, "x": 3.0, "y": 3.0 } },
        }],
    });
    let warp = json!({
        "runs_on": "object",
        "variables": { "to": { "type": "place" } },
        "nodes": {
            "entered": { "type": "on", "event": "entered", "by": "characters", "next": "warp" },
            "warp": { "type": "warp", "to": { "var": "to" } },
        },
    });
    let game = Game::new()
        .row("script", "warp", warp)
        .area(support::AREA, &Map::open(8, 8), json!([door]))
        .area("hall", &Map::open(8, 8), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");

    run_action(
        &mut editor,
        &snapshot,
        AreaAction::ReturnDoor("/0".to_owned()),
    );
    support::files(&mut editor);

    let refused = editor
        .project
        .as_mut()
        .and_then(|project| project.take_refused());
    assert!(
        refused.is_none(),
        "{:?}",
        refused.map(|taken| taken.refusal.sentence())
    );
    let doors: Vec<ObjectShape> = nodes::modules(&support::scene(&editor, &hall))
        .iter()
        .filter_map(|module| match module.module() {
            AreaModule::Object(object) => Some(object.shape),
            _ => None,
        })
        .collect();
    let [ObjectShape::Point(back)] = doors.as_slice() else {
        panic!("one door back: {doors:?}");
    };
    let door = Pos::<Meters>::new(3.0, 3.0);
    let spacing = support::spacing(&editor);
    assert!(
        back.distance(door) >= spacing && back.distance(door) <= Meters(spacing.0 * 3.0),
        "{back:?}"
    );
}

#[test]
fn a_module_on_ground_nothing_reaches_moves_where_its_problem_suggests() {
    let scratch = tempfile::tempdir().expect("scratch");
    let split = Map::of(&["...#...."; 8]);
    let hermit =
        json!([{ "type": "resident", "npc": path("npc", "hermit"), "at": { "x": 6.0, "y": 4.0 } }]);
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
        .find_map(|module| match module.module() {
            AreaModule::Resident(resident) => Some(resident.at),
            _ => None,
        })
        .expect("the hermit stands in the area");
    assert!(
        at.x < 3.0,
        "the hermit stands where the hero can walk: {at:?}"
    );
}

/// What the engine works out (here the lamps a lane's kind stands along it) is taken over one
/// piece at a time: detached, it becomes an ordinary node where it stood and the lane stops
/// standing it there; removed here, it is gone and nothing takes its place; each one step to
/// undo, and every other lamp left standing.
#[test]
fn what_the_engine_worked_out_is_detached_as_a_node_or_removed_where_it_stands() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let lane = json!({
        "type": "way",
        "way": path("way", "lane"),
        "points": [{ "x": 2.0, "y": 4.0 }, { "x": 14.0, "y": 4.0 }],
    });
    let game = Game::new()
        .area(support::AREA, &Map::open(16, 8), json!([lane]))
        .hero(support::AREA, 1.0, 1.0)
        .prop("lamp", json!({ "type": "none" }))
        .row(
            "way",
            "lane",
            json!({
                "name": "Lane",
                "width": 2.0,
                "terrain": path("terrain", testkit::TURF),
                "steepest": 8.0,
                "shoulder": 1.0,
                "edges": [{ "type": "props", "prop": path("prop", "lamp"), "every": 4.0 }],
            }),
        )
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let whole = Rect::new(Pos::new(0.0, 0.0), Size::new(16.0, 8.0));
    let lamps = |editor: &mut Editor| -> Vec<(Pos<Meters>, Worked)> {
        support::settled(editor);
        let snapshot = AreaSnapshot::for_bundle(editor, &area()).expect("the area is open");
        automatic::worked_within(&snapshot, whole)
            .into_iter()
            .filter(|worked| worked.laid.piece == AutomaticPiece::Prop)
            .map(|worked| (worked.laid.middle(), worked))
            .collect()
    };
    let take = |editor: &mut Editor, worked: &Worked, how: TakeOver| {
        let snapshot = AreaSnapshot::for_bundle(editor, &area()).expect("the area is open");
        assert!(automatic::take_over(editor, &snapshot, worked, how));
    };
    let placed = |editor: &Editor| -> Vec<Pos<Meters>> {
        nodes::modules(&support::scene(editor, &area()))
            .iter()
            .filter_map(|module| match module.module() {
                AreaModule::Prop(placed) => Some(placed.at),
                _ => None,
            })
            .collect()
    };
    let standing = lamps(&mut editor);
    assert_eq!(
        standing.len(),
        6,
        "a lamp every 4 m along both sides of the lane"
    );

    let (detached, worked) = standing[0].clone();
    take(&mut editor, &worked, TakeOver::Detach);
    assert_eq!(
        placed(&editor),
        [detached],
        "detached, the lamp is a node where it stood"
    );
    let left: Vec<Pos<Meters>> = lamps(&mut editor).into_iter().map(|(at, _)| at).collect();
    assert!(
        !left.contains(&detached) && left.len() == 5,
        "and the lane no longer stands it there, nor anything more"
    );

    let (removed, worked) = lamps(&mut editor)[0].clone();
    take(&mut editor, &worked, TakeOver::RemoveHere);
    let left: Vec<Pos<Meters>> = lamps(&mut editor).into_iter().map(|(at, _)| at).collect();
    assert!(
        !left.contains(&removed) && left.len() == 4 && placed(&editor) == [detached],
        "removed here, the lamp is gone and nothing takes its place"
    );

    editor.undo();
    assert_eq!(lamps(&mut editor).len(), 5, "each is one step to undo");
}

/// The smallest house of three storeys the editor lays comes with flights a player walks up,
/// from its ground storey up both flights to its top storey.
#[test]
fn the_smallest_house_the_editor_lays_is_walked_up_to_its_top_storey() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(housing(), &scratch);
    let armed = Armed::File(path("building_style", "house"));
    let corner = Pos::new(4.0, 4.0);
    let lay = |editor: &mut Editor, long: f64| {
        let snapshot = AreaSnapshot::for_bundle(editor, &area()).expect("the area opens");
        let kind = Kind::of(&armed, &snapshot.reader).expect("the style is a kind");
        let gesture = Gesture {
            shape: DrawShape::Patch,
            points: vec![corner, corner + Offset::new(long, HOUSE_DEEP)],
            storey: Storey::GROUND,
            whole: false,
            take_away: false,
            unsnapped: true,
            amount: 1,
            height: None,
        };
        draw::lay(
            editor,
            &view_key(&area()),
            &snapshot,
            &armed,
            &kind,
            &gesture,
        );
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

/// A game whose field is wide enough for a house, and a style of plain walls with a flight of
/// stairs to lay houses of.
fn housing() -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let stone = path("prop_material", "stone");
    Game::new()
        .area(support::AREA, &Map::open(32, 32), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "prop_material",
            "stone",
            json!({ "shader": path("vfx_shader", "stone") }),
        )
        .row(
            "wall",
            "plain",
            json!({
                "name": "Plain wall",
                "height": 3.0,
                "thick": 0.3,
                "look": { "type": "faced", "material": stone, "tile": 2.0 },
            }),
        )
        .row(
            "floor",
            "slab",
            json!({
                "name": "Slab",
                "look": {
                    "type": "slab", "material": stone, "tile": 2.0, "thick": 0.2,
                    "surface": path("surface", "boards"),
                },
            }),
        )
        .sfx("creak")
        .row(
            "surface",
            "boards",
            json!({ "name": "Boards", "footstep": path("sfx", "creak") }),
        )
        .row(
            "roof",
            "flat",
            json!({
                "name": "Flat",
                "shape": { "type": "flat" },
                "eaves": 0.2,
                "verge": 0.2,
                "cover": { "type": "sheet", "material": stone, "tile": 2.0, "thick": 0.1 },
            }),
        )
        .row(
            "climb",
            "stairs",
            json!({
                "name": "Stairs",
                "gait": { "type": "walked" },
                "look": {
                    "type": "steps", "material": stone, "tile": 2.0,
                    "rise": 0.2, "going": 0.25, "width": 1.0,
                },
            }),
        )
        .row(
            "building_style",
            "house",
            json!({
                "name": "House",
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "roof": path("roof", "flat"),
                "door": path("prop", "door"),
                "flight": path("climb", "stairs"),
            }),
        )
        .prop_of(
            "door",
            testkit::box_glb(Vec3::new(1.0, 2.0, 0.4), "wood", grey),
            json!({ "footprint": { "type": "none" }, "opening": { "through": "z" } }),
        )
}

#[test]
fn an_arrival_is_called_by_its_files_name_not_its_path() {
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
        "type": "object",
        "name": "door",
        "shape": { "type": "rect", "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0 },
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

    let names: Vec<(String, Option<String>)> = pins::arrivals(&editor, &area())
        .iter()
        .filter(|arrival| !arrival.initial_spawn)
        .map(|arrival| arrival.names(&editor))
        .collect();
    assert_eq!(names, [("hall".to_owned(), Some("door".to_owned()))]);
}
