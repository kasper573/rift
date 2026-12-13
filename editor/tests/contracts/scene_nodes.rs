use editor::app::Editor;
use editor::project::RowSelection;
use editor::schema::{self, SchemaShapes};
use editor::views::area::draw::{self, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Kind, PlainKind};
use editor::views::area::{AreaAction, AreaSnapshot, nodes, placement, run_action, view_key};
use engine::core::content::{Content, ContentFile};
use engine::core::math::{Pos, Rect, Size};
use engine::core::script::VariableType;
use engine::core::units::{MeterSize, Meters, Storey};
use engine::systems::area::blueprint::{self, BlueprintDef, Placement};
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::area::{self, AreaDef, AreaModule, AreaModuleKind};
use serde_json::json;
use strum::VariantArray;
use testkit::{Game, Map, path};

use crate::support::{self, area, names, object};

#[test]
fn every_kind_of_scene_module_has_a_shape_to_add_it_from() {
    let shapes = SchemaShapes::load();
    let offered: Vec<String> = shapes
        .scene_variants()
        .iter()
        .map(|variant| variant.tag.clone())
        .collect();

    for kind in AreaModuleKind::VARIANTS {
        assert!(
            offered.iter().any(|tag| tag == kind.tag()),
            "{}",
            kind.tag()
        );
    }
}

/// A kind drawn on the stage lands in the area as the game takes it: a strew along a stroke too,
/// however a hand wavers along it and however long it runs.
#[test]
fn a_kind_drawn_on_the_stage_lands_in_the_area_as_the_game_takes_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .prop("tuft", json!({ "type": "none" }))
        .row(
            "strew",
            "tufts",
            json!({
                "name": "Tufts",
                "mix": { "props": [path("prop", "tuft")], "per_square_meter": 0.5 },
            }),
        );
    let mut editor = support::open(game, &scratch);
    let spot = vec![Pos::new(2.0, 2.0)];
    let boxed = vec![Pos::new(2.0, 2.0), Pos::new(5.0, 4.0)];
    let inner = vec![Pos::new(3.0, 2.5), Pos::new(4.0, 3.5)];
    let wavering = vec![
        Pos::new(6.5, 8.0),
        Pos::new(7.7, 9.7),
        Pos::new(7.8, 6.3),
        Pos::new(9.0, 9.7),
        Pos::new(9.5, 8.0),
    ];
    let long_wavering: Vec<Pos<Meters>> = (0..56)
        .map(|step| {
            let side = if step % 4 < 2 { 3.0 } else { -3.0 };
            Pos::new(4.0 + f64::from(step), 32.0 + side)
        })
        .collect();
    let tufts = Armed::File(path("strew", "tufts"));
    let drawn = [
        (Armed::Plain(PlainKind::Object), DrawShape::Spot, &spot),
        (Armed::Plain(PlainKind::Light), DrawShape::Spot, &spot),
        (Armed::Plain(PlainKind::Fog), DrawShape::Patch, &boxed),
        (Armed::Plain(PlainKind::Region), DrawShape::Patch, &boxed),
        (Armed::Plain(PlainKind::Region), DrawShape::Patch, &inner),
        (tufts.clone(), DrawShape::Line, &wavering),
        (tufts, DrawShape::Line, &long_wavering),
    ];

    for (armed, shape, points) in drawn {
        let before = support::scene(&editor, &area()).len();
        let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area opens");
        let kind = Kind::of(&armed, &snapshot.reader).expect("a kind the game holds");
        let gesture = Gesture {
            shape,
            points: points.clone(),
            storey: Storey::GROUND,
            whole: false,
            take_away: false,
            unsnapped: false,
            amount: 0,
            height: None,
        };
        draw::lay(
            &mut editor,
            &view_key(&area()),
            &snapshot,
            &armed,
            &kind,
            &gesture,
        );
        support::files(&mut editor);

        let refused = editor
            .project
            .as_mut()
            .and_then(|project| project.take_refused());
        assert!(
            support::scene(&editor, &area()).len() == before + 1 && refused.is_none(),
            "{armed:?}: {:?}",
            refused.map(|taken| taken.refusal.sentence())
        );
    }
}

#[test]
fn a_blueprint_is_never_laid_inside_itself() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let pew = path("blueprint", "pew");
    let pews = json!([
        { "type": "prop", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } }
    ]);
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .hero(support::AREA, 10.0, 10.0)
        .engine_rows()
        .whole()
        .prop(
            "plank",
            json!({ "type": "box", "width": 1.0, "depth": 1.0 }),
        )
        .blueprint("pew", (1, 1), json!({}), pews);
    let mut editor = open(game, &scratch);
    let armed = Armed::File(pew.clone());
    for (bundle, laid) in [(area(), true), (pew.clone(), false)] {
        let placed = |editor: &Editor| nodes::modules(&support::scene(editor, &bundle)).len();
        let before = placed(&editor);
        let snapshot = AreaSnapshot::for_bundle(&mut editor, &bundle).expect("the scene opens");
        let kind = Kind::of(&armed, &snapshot.reader).expect("the pew is a kind");
        let gesture = Gesture {
            shape: DrawShape::Spot,
            points: vec![Pos::new(1.0, 1.0)],
            storey: Storey::GROUND,
            whole: false,
            take_away: false,
            unsnapped: false,
            amount: 0,
            height: None,
        };
        draw::lay(
            &mut editor,
            &view_key(&bundle),
            &snapshot,
            &armed,
            &kind,
            &gesture,
        );
        support::files(&mut editor);
        assert_eq!(
            placed(&editor),
            before + usize::from(laid),
            "a pew is laid in {bundle} only when it doesn't hold itself there"
        );
    }
}

#[test]
fn new_nodes_land_in_the_selected_folder_or_beside_the_selected_node() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    assert_eq!(
        snapshot.module_bounds("/0/children/1"),
        Some(Rect::new(Pos::new(2.0, 4.0), Size::new(2.0, 1.0))),
        "a placement covers on the map what it places"
    );
    assert_eq!(
        snapshot.hit(Pos::new(3.5, 4.5)).as_deref(),
        Some("/0/children/1")
    );

    nodes::select(&mut editor, &area(), vec!["/0".to_owned()]);
    assert_eq!(nodes::insertion_folder(&editor, &area()), "/0");
    nodes::select(&mut editor, &area(), vec!["/0/children/0".to_owned()]);
    assert_eq!(nodes::insertion_folder(&editor, &area()), "/0");
    nodes::select(&mut editor, &area(), Vec::new());
    assert_eq!(nodes::insertion_folder(&editor, &area()), "");

    nodes::select(&mut editor, &area(), vec!["/0/children/1".to_owned()]);
    assert!(nodes::add(
        &mut editor,
        &area(),
        vec![object("door")],
        "Add a door"
    ));
    let scene = support::scene(&editor, &area());
    let added = nodes::node(&scene, "/0/children/2").expect("the door");
    assert_eq!(names(std::slice::from_ref(added)), ["door"]);
    assert_eq!(editor.selection.parts, ["/0/children/2"]);

    let reader = editor.reader().expect("a reader");
    let pew = SceneNode::Module(ModuleNode::new(AreaModule::Blueprint(Placement {
        blueprint: reader
            .id_of(&path("blueprint", "pew"))
            .expect("the pew blueprint"),
        at: Pos::new(5.0, 5.0),
        yaw: Default::default(),
        values: Default::default(),
    })));
    nodes::select(&mut editor, &area(), vec!["/0".to_owned()]);
    nodes::add(&mut editor, &area(), vec![pew.clone(), pew], "Add pews");
    let scene = support::scene(&editor, &area());
    let label = |pointer: &str| nodes::node(&scene, pointer).and_then(SceneNode::label);
    assert_eq!(
        (label("/0/children/3"), label("/0/children/4")),
        (Some("pew (2)"), Some("pew (3)")),
        "a new placement takes its blueprint's name numbered past its siblings"
    );
}

#[test]
fn a_blueprint_made_of_modules_with_holes_takes_their_variables_and_its_placement_fills_them() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(signposted(), &scratch);
    let signpost = path("blueprint", "signpost");
    let read = editor
        .read::<BlueprintDef>(&signpost)
        .and_then(Result::ok)
        .expect("the signpost reads");
    let reader = editor.reader().expect("a reader");
    assert_eq!(
        placement::variable_default(&reader, &read.variables["spot"]),
        Some(spot()),
        "a variable left unset takes its default, even one naming content"
    );

    let door = "/0".to_owned();
    editor.selection = RowSelection::parts(BlueprintDef::TABLE, &signpost, vec![door.clone()]);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &signpost).expect("the signpost is open");
    run_action(&mut editor, &snapshot, AreaAction::MakeBlueprint);

    let content = support::content(&mut editor);
    let made = content
        .by_path::<BlueprintDef>(&path("blueprint", "door"))
        .expect("the new blueprint loads");
    assert!(made.get(content).variables.contains_key("spot"));
    let scene = support::scene(&editor, &signpost);
    let Some(SceneNode::Module(placed)) = nodes::node(&scene, &door) else {
        panic!("a placement where the door was");
    };
    assert!(matches!(placed.module, AreaModule::Blueprint(_)));
    assert_eq!(
        blueprint::variables_of(&placed.holes).collect::<Vec<_>>(),
        ["spot"],
        "the placement fills the new blueprint's variable from the signpost's"
    );
}

#[test]
fn making_a_blueprint_of_a_folder_leaves_one_placement_and_the_area_as_it_was() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let before = shown(support::content(&mut editor));

    nodes::select(&mut editor, &area(), vec!["/0".to_owned()]);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    run_action(&mut editor, &snapshot, AreaAction::MakeBlueprint);

    let made = path("blueprint", "pews");
    let scene = support::scene(&editor, &area());
    let reader = editor.reader().expect("a reader");
    let placed = nodes::placement_of(&scene[0]).expect("a placement");
    assert_eq!(scene[0].label(), Some("Pews"));
    assert_eq!(reader.path_of(placed.blueprint), Some(made.as_str()));
    assert_eq!(editor.selection.parts, ["/0"]);
    let content = support::content(&mut editor);
    let blueprint = content
        .by_path::<BlueprintDef>(&made)
        .expect("the new blueprint loads");
    let kinds: Vec<&str> = nodes::modules(&blueprint.get(content).scene)
        .iter()
        .map(|module| module.module().kind().tag())
        .collect();
    assert_eq!(kinds, ["blueprint", "blueprint"]);
    assert_eq!(shown(content), before);

    editor.undo();
    let content = support::content(&mut editor);
    assert!(content.by_path::<BlueprintDef>(&made).is_none());
    assert!(nodes::is_folder(&support::scene(&editor, &area())[0]));
}

#[test]
fn unpacking_a_placement_leaves_a_folder_of_what_it_placed_and_the_area_as_it_was() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let before = shown(support::content(&mut editor));

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    run_action(
        &mut editor,
        &snapshot,
        AreaAction::Unpack("/0/children/1".to_owned()),
    );

    let scene = support::scene(&editor, &area());
    let unpacked = nodes::node(&scene, "/0/children/1").expect("the folder");
    assert!(nodes::is_folder(unpacked));
    assert_eq!(unpacked.label(), Some("pew (1)"));
    assert!(matches!(
        nodes::children_of(unpacked),
        [
            SceneNode::Module(ModuleNode {
                module: AreaModule::Prop(_),
                ..
            }),
            SceneNode::Module(ModuleNode {
                module: AreaModule::Prop(_),
                ..
            })
        ]
    ));
    assert_eq!(shown(support::content(&mut editor)), before);
}

fn spot() -> serde_json::Value {
    json!({ "area": area(), "x": 3.0, "y": 4.0 })
}

/// The chapel with a signpost blueprint, whose door warps to the place its `spot` variable holds.
fn signposted() -> Game {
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
        "scripts": [{ "script": path("script", "warp"), "values": { "to": { "var": "spot" } } }]
    }]);
    chapel().row("script", "warp", warp).blueprint(
        "signpost",
        (1, 1),
        json!({ "spot": { "type": "place", "default": spot() } }),
        door,
    )
}

/// A chapel: a folder of two pews placed from a blueprint of two planks side by side.
fn chapel() -> Game {
    let pew = json!([
        { "type": "prop", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } },
        { "type": "prop", "prop": path("prop", "plank"), "at": { "x": 1.5, "y": 0.5 } }
    ]);
    support::game()
        .prop("plank", json!({ "type": "box", "width": 1.0, "depth": 1.0 }))
        .blueprint("pew", (2, 1), json!({}), pew)
        .edit_scene("area", support::AREA, |scene| {
            let pews = json!({ "type": "folder", "label": "Pews", "children": [
                { "type": "blueprint", "label": "pew", "blueprint": path("blueprint", "pew"), "at": { "x": 2.0, "y": 2.0 } },
                { "type": "blueprint", "label": "pew (1)", "blueprint": path("blueprint", "pew"), "at": { "x": 2.0, "y": 4.0 } }
            ] });
            scene.as_array_mut().expect("a scene").push(pews);
        })
}

/// What an area shows of its props, wherever in its scene each piece comes from.
fn shown(content: &Content) -> Vec<String> {
    let id = content.by_path::<AreaDef>(&area()).expect("the area");
    let area = area::load(content, id);
    let mut shown: Vec<String> = area
        .props_within(area.size.bounds())
        .iter()
        .map(|prop| {
            format!(
                "{} at {:?} turned {:?}",
                prop.prop.path(content),
                prop.at,
                prop.yaw
            )
        })
        .collect();
    shown.sort();
    shown
}

fn open(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(game, scratch);
    editor.selection = RowSelection::row(AreaDef::TABLE, &area());
    editor
}

#[test]
fn every_field_of_a_module_a_variable_could_fill_is_offered_as_a_hole() {
    let door = json!({
        "type": "object",
        "name": "door",
        "title": "Chapel door",
        "shape": { "type": "rect", "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0 },
        "scripts": [{ "script": path("script", "warp") }],
    });

    let offered: Vec<(String, VariableType)> =
        schema::holeable_fields(schema::of_type::<AreaModule>(), &door)
            .into_iter()
            .map(|field| (field.pointer, field.kind))
            .collect();

    for wanted in [
        ("/name", VariableType::Name),
        ("/title", VariableType::Text),
        ("/scripts/0/script", VariableType::Row),
    ] {
        assert!(
            offered
                .iter()
                .any(|(pointer, kind)| (pointer.as_str(), *kind) == wanted),
            "{wanted:?} in {offered:?}"
        );
    }
    assert!(!offered.iter().any(|(pointer, _)| pointer == "/type"));
}
