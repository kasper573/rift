use engine::core::units::MeterSize;
use std::collections::HashSet;

use editor::app::Editor;
use editor::project::RowSelection;
use editor::tree::{DropAt, RowToggle, TreeDrop, TreeSource};
use editor::user::{SceneRows, TreeView};
use editor::views::area::flags::{SceneFlags, SceneLevel};
use editor::views::area::nodes::{self, Landing, SceneTree};
use editor::views::area::scene_tree::{self, SceneNarrowing, SceneSource};
use editor::views::area::{AreaSnapshot, drop_gone, placement};
use engine::core::content::{ContentFile, write};
use engine::systems::area::AreaDef;
use engine::systems::area::scene::{self, SceneNode, scene_file};
use engine::systems::registry;
use serde_json::{Value, json};
use testkit::{Game, box_footprint, path};

use crate::support::{self, area, group, names, thing};

fn thing_json(name: &str) -> Value {
    json!({ "type": "thing", "name": name, "at": { "x": 1.5, "y": 1.5 }, "use": {} })
}

fn group_json(name: &str, children: Vec<Value>) -> Value {
    json!({ "type": "group", "name": name, "children": children })
}

#[test]
fn restructuring_a_scene_lands_each_row_where_asked() {
    {
        let mut scene = vec![thing("a"), thing("b"), thing("c"), thing("d")];

        let made = support::restructured(&mut scene, |tree| {
            tree.group(&["/2".to_owned(), "/1".to_owned()], "Storage")
        });

        assert_eq!(made.as_deref(), Some("/1"));
        assert_eq!(names(&scene), ["a", "Storage", "b", "c", "d"]);
        assert_eq!(scene[1].children().len(), 2);

        let mut scene = vec![
            group("Hall", vec![thing("a"), thing("b")]),
            group("Altar", vec![thing("c")]),
            thing("d"),
        ];
        let made = support::restructured(&mut scene, |tree| {
            tree.group(
                &["/0/children/1".to_owned(), "/1/children/0".to_owned()],
                "Picked",
            )
        });
        assert_eq!(
            made.as_deref(),
            Some("/0"),
            "rows of several folders group in the one holding them all"
        );
        assert_eq!(scene[0].name(), Some("Picked"));
        assert_eq!(names(scene[0].children()), ["b", "c"]);
        assert_eq!(names(scene[1].children()), ["a"]);
    }
    {
        let mut scene = vec![
            thing("a"),
            group("Hall", vec![thing("b"), thing("c")]),
            thing("d"),
        ];

        support::restructured(&mut scene, |tree| tree.ungroup(&["/1".to_owned()]));

        assert_eq!(names(&scene), ["a", "b", "c", "d"]);
    }
    {
        let mut scene = vec![thing("a"), thing("b"), group("Hall", vec![thing("c")])];

        let landed = support::restructured(&mut scene, |tree| {
            tree.move_nodes(&["/0".to_owned()], "/2", &Landing::First)
        })
        .expect("the move");

        assert_eq!(landed, ["/1/children/0"]);
        assert_eq!(names(&scene), ["b", "Hall", "a", "c"]);

        support::restructured(&mut scene, |tree| tree.reorder(&["/1".to_owned()], -1));
        assert_eq!(names(&scene), ["Hall", "a", "c", "b"]);
    }
    {
        let mut scene = vec![group("Hall", vec![group("Nave", vec![])])];
        let before = scene::write_nodes(&scene).expect("written");

        let moved = support::restructured(&mut scene, |tree| {
            tree.move_nodes(&["/0".to_owned()], "/0/children/0", &Landing::End)
        });

        assert!(moved.is_none());
        assert_eq!(scene::write_nodes(&scene).expect("written"), before);
    }
    {
        let mut scene = vec![
            thing("a"),
            group("Hall", vec![thing("b"), thing("c")]),
            thing("d"),
        ];

        support::restructured(&mut scene, |tree| {
            tree.remove(&["/1/children/0".to_owned(), "/2".to_owned(), "/0".to_owned()])
        });

        assert_eq!(names(&scene), ["Hall", "c"]);
    }
    {
        let mut scene = vec![
            group(
                "Pews",
                vec![group("Pew", Vec::new()), group("Pew (1)", Vec::new())],
            ),
            thing("door"),
        ];

        let made = support::restructured(&mut scene, |tree| {
            tree.duplicate(
                &["/0/children/0".to_owned(), "/1".to_owned()],
                SceneNode::clone,
            )
        });

        assert_eq!(made, ["/0/children/1", "/2"]);
        assert_eq!(names(scene[0].children()), ["Pew", "Pew (2)", "Pew (1)"]);
        assert_eq!(names(&scene[2..]), ["door (1)"]);
    }
}

#[test]
fn a_groups_hide_and_lock_reach_what_it_holds_and_each_row_keeps_its_own() {
    let rows = |pointers: &[&str]| pointers.iter().map(|&row| row.to_owned()).collect();
    {
        let scene = vec![
            group("Pews", vec![thing("a"), thing("b")]),
            group("Guards", vec![thing("c")]),
            thing("d"),
        ];
        let flags_of = |hidden: &[&str]| {
            SceneFlags::of(
                &[SceneLevel {
                    under: String::new(),
                    scene: &scene,
                    flagged: SceneRows {
                        hidden: rows(hidden),
                        locked: rows(&["/1"]),
                    },
                }],
                None,
            )
        };

        let flags = flags_of(&["/0", "/0/children/0"]);
        assert!(flags.hidden("/0/children/0") && flags.hidden("/0/children/1"));
        assert!(flags.locked("/1/children/0"));
        assert!(!flags.hidden("/2") && !flags.locked("/2"));
        assert!(!flags.keep(&["/0/children/1"]));
        assert!(flags.keep(&["/2"]));

        let flags = flags_of(&["/0/children/0"]);
        assert!(
            flags.hidden("/0/children/0"),
            "a row hidden of its own stays hidden"
        );
        assert!(!flags.hidden("/0/children/1"));
    }
    {
        let scene = vec![group("Pews", vec![thing("a")]), thing("b")];

        let flags = SceneFlags::of(
            &[SceneLevel {
                under: String::new(),
                scene: &scene,
                flagged: SceneRows::default(),
            }],
            Some("/0"),
        );

        assert!(!flags.hidden("/0"));
        assert!(!flags.hidden("/0/children/0"));
        assert!(flags.hidden("/1"));
    }
}

#[test]
fn hiding_a_row_shows_in_the_open_view_before_the_folder_loads_again() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(painted_game(), &scratch);
    support::settled(&mut editor);
    editor.views.area.ensure_view(&area());
    let shown = support::shown(&mut editor, &area());
    let rug = nodes::modules(shown.nodes())
        .into_iter()
        .find(|module| module.module.name() == Some("rug"))
        .expect("the copy of the rug")
        .pointer;

    scene_tree::toggle(
        &mut editor,
        &area(),
        std::slice::from_ref(&rug),
        RowToggle::Hide,
    );

    let hidden = support::shown(&mut editor, &area());
    assert!(hidden.flags.hidden(&rug));
    let props = |snapshot: &AreaSnapshot| {
        let area = &snapshot.picture.area;
        area.props_within(area.size.bounds())
    };
    assert_ne!(props(&hidden), props(&shown));
    support::settled(&mut editor);
    let loaded = support::shown(&mut editor, &area());
    assert_eq!(props(&loaded), props(&hidden));
}

#[test]
fn grouping_naming_deleting_and_making_groups_are_each_one_undo_step() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    let rows = ["/0".to_owned(), "/1".to_owned()];
    let scene = |editor: &Editor| support::scene(editor, &area());

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let (id, step) = scene_tree::group(&mut editor, &snapshot, &rows).expect("grouped");
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::rename_grouped(&mut editor, &snapshot, &id, "Storage", &step);
    assert_eq!(scene(&editor)[0].name(), Some("Storage"));
    assert_eq!(names(scene(&editor)[0].children()), ["a", "b"]);
    editor.undo();
    assert_eq!(names(&scene(&editor)), ["a", "b", "c"]);

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let (id, _) = scene_tree::group(&mut editor, &snapshot, &rows).expect("grouped");
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    scene_tree::delete_rows(&mut editor, &snapshot, &[id]);
    assert_eq!(
        names(&scene(&editor)),
        ["c"],
        "a group goes with all it holds"
    );
    editor.undo();
    assert_eq!(names(&scene(&editor)), ["New group", "a", "b", "c"]);
    editor.undo();

    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let first = scene_tree::new_folder(&mut editor, &snapshot, "").expect("a group");
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let inside = scene_tree::new_folder(&mut editor, &snapshot, &first).expect("a group");
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let beside = scene_tree::new_folder(&mut editor, &snapshot, "").expect("a group");
    assert!(
        inside.starts_with(&format!("{first}/children/")),
        "a new group lands in the insertion group: {inside}"
    );
    let made = scene(&editor);
    let name = |id: &str| nodes::node(&made, id).and_then(SceneNode::name);
    assert_ne!(
        name(&first),
        name(&beside),
        "a new group never shares a name"
    );
}

#[test]
fn a_scene_the_editor_saves_reads_as_the_engine_writes_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    nodes::change_scene(&mut editor, &area(), |scene| {
        let mut tree = SceneTree::new(scene);
        tree.group(&["/0".to_owned(), "/1".to_owned()], "Guards")?;
        Some("Group the guards".to_owned())
    });
    support::written(&mut editor);

    let content = support::content(&mut editor).clone();
    let written = scratch.path().join("written");
    write(registry(), content, &written).expect("the engine writes the game");
    let file = scene_file(&area());
    let read = |root: &std::path::Path| std::fs::read_to_string(root.join(&file)).expect("a scene");
    assert_eq!(read(&scratch.path().join("game")), read(&written));
}

#[test]
fn a_selected_group_moves_what_it_holds_that_is_shown_and_unlocked() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = support::game().edit_scene(support::AREA, |scene| {
        scene
            .as_array_mut()
            .expect("a scene")
            .push(group_json("Pews", vec![thing_json("a"), thing_json("b")]));
    });
    let mut editor = open(game, &scratch);
    let second = ["/0/children/1".to_owned()];
    scene_tree::toggle(&mut editor, &area(), &second, RowToggle::Lock);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");

    let moved = snapshot.selected_modules(&HashSet::from(["/0".to_owned()]));

    assert_eq!(moved, ["/0/children/0"]);
    assert!(
        snapshot
            .folder_box(&HashSet::from(["/0".to_owned()]))
            .is_some_and(|(_, label)| label == "Pews")
    );
}

#[test]
fn rows_never_drop_onto_a_copy_or_into_themselves() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = support::game()
        .group("pew", json!([thing_json("seat")]))
        .edit_scene(support::AREA, |scene| {
            let rows = scene.as_array_mut().expect("a scene");
            rows.push(group_json("Hall", vec![group_json("Nave", vec![])]));
            rows.push(json!({
                "type": "group",
                "name": "pew",
                "based_on": path("group", "pew"),
                "at": { "x": 1.0, "y": 1.0 }
            }));
        });
    let mut editor = open(game, &scratch);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let project = editor.project.as_ref().expect("a project");
    let source = SceneSource::new(
        project,
        &snapshot,
        &editor.selection,
        SceneNarrowing {
            filter: "",
            view: &TreeView::default(),
            kept: &mut None,
        },
        &mut None,
        false,
    );
    let into = |folder: &str| TreeDrop {
        folder: folder.to_owned(),
        at: DropAt::End,
        onto: None,
    };

    assert!(source.drop_tip(&["/1".to_owned()], &into("/0")).is_ok());
    assert!(
        source
            .drop_tip(&["/0".to_owned()], &into("/0/children/0"))
            .is_err()
    );
    let onto_a_copy = TreeDrop {
        onto: Some("/1".to_owned()),
        ..into("")
    };
    assert!(source.drop_tip(&["/0".to_owned()], &onto_a_copy).is_err());
}

/// A group holding many scatters lists them under one row of their own, where the first of them
/// was, which opens on them all, selects them all from its menu, and takes a drop as the group.
#[test]
fn many_strewn_patches_in_a_group_fold_into_one_row() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let scatter = |seed: u32| {
        testkit::strewn_over(
            json!({ "props": [path("prop", "tuft")], "per_square_meter": 0.5 }),
            [5.0, 5.0, 2.0, 2.0],
            u64::from(seed),
        )
    };
    let game = support::game()
        .prop("tuft", box_footprint(0.2, 0.2))
        .edit_scene(support::AREA, |scene| {
            let rows = scene.as_array_mut().expect("a scene");
            let few = group_json("Few", (0..3).map(scatter).collect());
            let mut many: Vec<Value> = vec![thing_json("well")];
            many.extend((0..40).map(scatter));
            many.push(thing_json("gate"));
            rows.extend([few, group_json("Many", many)]);
        });
    let mut editor = open(game, &scratch);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area is open");
    let project = editor.project.as_ref().expect("a project");
    let source = SceneSource::new(
        project,
        &snapshot,
        &editor.selection,
        SceneNarrowing {
            filter: "",
            view: &TreeView::default(),
            kept: &mut None,
        },
        &mut None,
        false,
    );
    let few = snapshot.nodes().len() - 2;
    let (few, many) = (format!("/{few}"), format!("/{}", few + 1));

    assert_eq!(
        source.children(&few).len(),
        3,
        "a few scatters stay rows of their own"
    );
    let listed = source.children(&many);
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert_eq!(listed[0], format!("{many}/children/0"));
    assert_eq!(listed[2], format!("{many}/children/41"));
    let folded = &listed[1];
    let row = source.row(folded);
    assert!(row.folder && source.is_folder(folded));
    assert_eq!((row.name.as_str(), row.detail.as_str()), ("Places", "40"));
    let members = source.children(folded);
    assert_eq!(members.len(), 40);
    assert_eq!(members[0], format!("{many}/children/1"));
    assert!(
        members
            .iter()
            .all(|member| source.parent(member) == *folded)
    );
    assert_eq!(source.parent(folded), many);
    let into = TreeDrop {
        folder: folded.clone(),
        at: DropAt::End,
        onto: None,
    };
    let tip = source
        .drop_tip(&[format!("{few}/children/0")], &into)
        .expect("a drop on the folded row lands in its group");
    assert!(tip.ends_with("into Many"), "{tip}");
}

#[test]
fn a_saved_group_that_would_hold_itself_is_refused_with_the_chain() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = painted_game().group(
        "dais",
        json!([{ "type": "group", "name": "rug", "based_on": path("group", "rug"), "at": { "x": 0.0, "y": 0.0 } }]),
    );
    let editor = open(game, &scratch);
    let files = editor.project.as_ref().expect("a project");
    let rug = path("group", "rug");
    let dais = path("group", "dais");

    assert!(placement::holds_itself(files, &rug, &rug).is_some());
    let reason = placement::holds_itself(files, &rug, &dais).expect("refused");
    assert!(reason.contains("dais"), "{reason}");
    assert!(placement::holds_itself(files, &dais, &rug).is_none());
    assert!(placement::holds_itself(files, &area(), &dais).is_none());
}

#[test]
fn a_change_on_disk_drops_only_the_selected_nodes_it_took_away() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    editor.selection = RowSelection::parts(
        AreaDef::TABLE,
        &area(),
        vec!["/1".to_owned(), "/9".to_owned()],
    );

    let said = drop_gone(&mut editor).expect("one was dropped");

    assert_eq!(editor.selection.parts, ["/1"]);
    assert!(said.contains("changed on disk"), "{said}");
    assert!(drop_gone(&mut editor).is_none());
}

/// An area of three things.
fn things_game() -> Game {
    support::game().edit_scene(support::AREA, |scene| {
        let rows = scene.as_array_mut().expect("a scene");
        rows.extend([thing_json("a"), thing_json("b"), thing_json("c")]);
    })
}

/// An area with a copy of a rug, a saved group of one mat.
fn painted_game() -> Game {
    support::game()
        .prop("mat", box_footprint(1.0, 1.0))
        .group(
            "rug",
            json!([{ "type": "thing", "prop": path("prop", "mat"), "at": { "x": 0.0, "y": 0.0 } }]),
        )
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "group",
                "name": "rug",
                "based_on": path("group", "rug"),
                "at": { "x": 3.0, "y": 3.0 }
            }));
        })
}

fn open(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(game, scratch);
    editor.selection = RowSelection::row(AreaDef::TABLE, &area());
    editor
}
