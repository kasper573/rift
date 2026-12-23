use editor::app::Editor;
use editor::project::RowSelection;
use editor::schema::SchemaShapes;
use editor::views::area::draw::{self, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Kind, PlainKind};
use editor::views::area::reuse::save_for_reuse;
use editor::views::area::{AreaAction, AreaSnapshot, nodes, run_action, view_key};
use engine::core::content::{Content, ContentFile};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Degrees, MeterSize, Storey};
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{self, AreaDef, AreaModule, AreaModuleKind};
use serde_json::{Value, json};
use strum::VariantArray;
use testkit::{Game, Map, box_footprint, path};

use crate::support::{self, area, names, thing};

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

/// A kind drawn on the stage lands in the area as the game takes it: a creature where the spot is
/// clicked, and a pack of it within the outline drawn.
#[test]
fn a_kind_drawn_on_the_stage_lands_in_the_area_as_the_game_takes_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .npc("wolf", 20.0, json!([]));
    let mut editor = support::open(game, &scratch);
    let spot = vec![Pos::new(2.0, 2.0)];
    let boxed = vec![Pos::new(2.0, 2.0), Pos::new(5.0, 4.0)];
    let inner = vec![Pos::new(3.0, 2.5), Pos::new(4.0, 3.5)];
    let den = vec![
        Pos::new(10.0, 10.0),
        Pos::new(16.0, 10.0),
        Pos::new(13.0, 16.0),
    ];
    let wolf = Armed::File(path("npc", "wolf"));
    let drawn = [
        (Armed::Plain(PlainKind::Spot), DrawShape::Spot, &spot),
        (Armed::Plain(PlainKind::Fog), DrawShape::Patch, &boxed),
        (Armed::Plain(PlainKind::Place), DrawShape::Patch, &boxed),
        (Armed::Plain(PlainKind::Place), DrawShape::Patch, &inner),
        (wolf.clone(), DrawShape::Spot, &spot),
        (wolf, DrawShape::Patch, &den),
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
fn a_saved_group_is_never_laid_inside_itself() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let pew = path("group", "pew");
    let pews = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } }
    ]);
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .hero(support::AREA, 10.0, 10.0)
        .engine_rows()
        .whole()
        .prop("plank", box_footprint(1.0, 1.0))
        .group("pew", pews);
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
fn new_nodes_land_in_the_selected_group_or_beside_the_selected_node() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    assert_eq!(
        snapshot.module_bounds("/0/children/1"),
        Some(Rect::new(Pos::new(2.0, 4.0), Size::new(2.0, 1.0))),
        "a copy covers on the map what it brings"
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
        vec![thing("door")],
        "Add a door"
    ));
    let scene = support::scene(&editor, &area());
    let added = nodes::node(&scene, "/0/children/2").expect("the door");
    assert_eq!(names(std::slice::from_ref(added)), ["door"]);
    assert_eq!(editor.selection.parts, ["/0/children/2"]);

    let reader = editor.reader().expect("a reader");
    let pew = SceneNode::from(GroupCopy {
        name: None,
        based_on: reader.id_of(&path("group", "pew")).expect("the pew"),
        at: Pos::new(5.0, 5.0),
        turn: Degrees(0.0),
        own: Default::default(),
    });
    nodes::select(&mut editor, &area(), vec!["/0".to_owned()]);
    nodes::add(&mut editor, &area(), vec![pew.clone(), pew], "Add pews");
    let scene = support::scene(&editor, &area());
    let name = |pointer: &str| nodes::node(&scene, pointer).and_then(SceneNode::name);
    assert_eq!(
        (name("/0/children/3"), name("/0/children/4")),
        (Some("pew (2)"), Some("pew (3)")),
        "a new copy takes its group's name numbered past its siblings"
    );
}

#[test]
fn saving_a_group_for_reuse_leaves_one_copy_and_the_area_as_it_was() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let before = shown(support::content(&mut editor));

    nodes::select(&mut editor, &area(), vec!["/0".to_owned()]);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    save_for_reuse(&mut editor, &snapshot, "Pews").expect("the pews are saved");

    let made = path("group", "pews");
    let scene = support::scene(&editor, &area());
    let reader = editor.reader().expect("a reader");
    let copy = nodes::copy_of(&scene[0]).expect("a copy");
    assert_eq!(copy.name.as_deref(), Some("Pews"));
    assert_eq!(reader.path_of(copy.based_on), Some(made.as_str()));
    assert_eq!(editor.selection.parts, ["/0"]);
    let content = support::content(&mut editor);
    let saved = content
        .by_path::<GroupDef>(&made)
        .expect("the saved group loads");
    let kinds: Vec<&str> = nodes::modules(&saved.get(content).children)
        .iter()
        .map(|module| module.module.kind().tag())
        .collect();
    assert_eq!(kinds, ["group", "group"]);
    assert_eq!(shown(content), before);

    editor.undo();
    let content = support::content(&mut editor);
    assert!(content.by_path::<GroupDef>(&made).is_none());
    assert!(nodes::is_group(&support::scene(&editor, &area())[0]));
}

#[test]
fn a_copy_made_to_stand_alone_is_a_group_of_what_it_brought_and_the_area_as_it_was() {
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
    let unpacked = nodes::node(&scene, "/0/children/1").expect("the group");
    assert!(nodes::is_group(unpacked));
    assert_eq!(unpacked.name(), Some("pew (1)"));
    let unpacked: Vec<Option<&AreaModule>> = unpacked
        .children()
        .iter()
        .map(SceneNode::as_module)
        .collect();
    assert!(matches!(
        unpacked[..],
        [Some(AreaModule::Thing(_)), Some(AreaModule::Thing(_))]
    ));
    assert_eq!(shown(support::content(&mut editor)), before);
}

/// What a copy says of its own put into its group is had by every copy but one that says something
/// else there itself, and a thing renamed in the group keeps what each copy says of it.
#[test]
fn a_change_for_every_copy_leaves_what_another_says_and_a_new_name_is_followed() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let copy = |y: f32, own: Value| json!({ "type": "group", "based_on": path("group", "cart"), "at": { "x": 2.0, "y": y }, "own": own });
    let wheel = json!({ "type": "thing", "name": "wheel", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } });
    let game = support::game()
        .prop("plank", box_footprint(1.0, 1.0))
        .group("cart", json!([wheel]))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([
                copy(1.0, json!({ "wheel": { "turn": 30.0 } })),
                copy(3.0, json!({ "wheel": { "turn": 90.0 } })),
                copy(5.0, json!({})),
            ]);
        });
    let mut editor = open(game, &scratch);
    let turned = |editor: &mut Editor| {
        let content = support::content(editor);
        let id = content.by_path::<AreaDef>(&area()).expect("the area");
        let loaded = area::load(content, id);
        let mut turned: Vec<(f64, f32)> = loaded
            .props_within(loaded.size.bounds())
            .iter()
            .map(|prop| (prop.at.y, prop.yaw.0))
            .collect();
        turned.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        turned
    };

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let every = AreaAction::ChangeForEveryCopy("/0".to_owned());
    run_action(&mut editor, &snapshot, every);
    let changed = [(1.5, 30.0), (3.5, 90.0), (5.5, 30.0)];
    assert_eq!(turned(&mut editor), changed);
    let scene = support::scene(&editor, &area());
    assert!(
        nodes::copy_of(&scene[0]).expect("a copy").own.is_empty(),
        "it follows the group from there"
    );

    let cart = path("group", "cart");
    assert!(nodes::change_scene(&mut editor, &cart, |scene| {
        scene.rename("/0", Some("hub".to_owned()))?;
        Some("Rename".to_owned())
    }));
    assert_eq!(turned(&mut editor), changed, "under the new name");
    let scene = support::scene(&editor, &area());
    let says = &nodes::copy_of(&scene[1]).expect("a copy").own;
    assert_eq!(says.keys().collect::<Vec<_>>(), ["hub"]);
}

/// A chapel: a group of two pews, copies of a saved group of two planks side by side.
fn chapel() -> Game {
    let pew = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } },
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 1.5, "y": 0.5 } }
    ]);
    support::game()
        .prop("plank", box_footprint(1.0, 1.0))
        .group("pew", pew)
        .edit_scene(support::AREA, |scene| {
            let pews = json!({ "type": "group", "name": "Pews", "children": [
                { "type": "group", "name": "pew", "based_on": path("group", "pew"), "at": { "x": 2.0, "y": 2.0 } },
                { "type": "group", "name": "pew (1)", "based_on": path("group", "pew"), "at": { "x": 2.0, "y": 4.0 } }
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
