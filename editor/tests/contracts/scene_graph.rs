use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use bevy::math::Vec3;
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::core::units::MeterSize;

use editor::app::Editor;
use editor::busy::Progress;
use editor::doc::{DocModule, ModuleKey, SceneDoc};
use editor::moves::{self, PathMove};
use editor::project::RowSelection;
use editor::project::watch::FolderChange;
use editor::tabs::EditorPage;
use editor::tree::{DropAt, TreeDrop, TreeSource};
use editor::views::area::flags::SceneFlags;
use editor::views::area::kinds::Armed;
use editor::views::area::nodes::{self, Landing, SceneTree};
use editor::views::area::panel;
use editor::views::area::scene_tree::{self, SceneAction, SceneKept, SceneRow, SceneSource};
use editor::views::area::{AreaAction, AreaSnapshot, placement, run_action, shapes, view_key};
use engine::core::content::ContentFile;
use engine::systems::area::scene::{self, SceneNode, scene_file};
use engine::systems::area::{AreaDef, AreaModule, AreaModuleKind};
use serde_json::{Value, json};
use testkit::{Game, box_footprint, drawn_seed, path};
use ui::egui;
use ui::tree::RowKey;

use crate::support::{self, Frames, Window, area, group, names, thing};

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
fn a_groups_eye_reaches_what_it_holds_and_hiding_changes_no_file_of_the_game() {
    let rows = |pointers: &[&str]| pointers.iter().map(|&row| row.to_owned()).collect();
    let scene = vec![group("Pews", vec![thing("a"), thing("b")]), thing("c")];
    let flags_of = |hidden: &[&str]| SceneFlags::of(&scene, &rows(hidden));
    let flags = flags_of(&["/0", "/0/children/0"]);
    assert!(flags.hidden("/0/children/0") && flags.hidden("/0/children/1"));
    assert!(!flags.hidden("/1"));
    assert!(!flags.keep(&["/0/children/1"]));
    assert!(flags.keep(&["/1"]));
    let flags = flags_of(&["/0/children/0"]);
    assert!(
        flags.hidden("/0/children/0"),
        "a row hidden of its own stays hidden"
    );
    assert!(!flags.hidden("/0/children/1"));

    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    support::written(&mut editor);
    let game = scratch.path().join("game");
    let before = support::bytes_under(&game);
    let rows = ["/0".to_owned(), "/2".to_owned()];
    for hidden in [true, false] {
        scene_tree::toggle_hidden(&mut editor, &area(), &rows);
        let shown = support::shown(&mut editor, &area());
        assert_eq!(shown.flags.hidden("/0"), hidden);
        let view = editor.views.area.view_mut(&view_key(&area()));
        view.scene.tree.set_open([rows[0].clone()], hidden);
        support::written(&mut editor);
        assert_eq!(support::bytes_under(&game), before);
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

    scene_tree::toggle_hidden(&mut editor, &area(), std::slice::from_ref(&rug));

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
fn grouping_naming_and_deleting_groups_are_each_one_undo_step() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    let rows = ["/0".to_owned(), "/1".to_owned()];
    let scene = |editor: &Editor| support::scene(editor, &area());

    let snapshot = support::shown(&mut editor, &area());
    let (id, step) = scene_tree::group(&mut editor, &snapshot, &rows).expect("grouped");
    let snapshot = support::shown(&mut editor, &area());
    scene_tree::rename_grouped(&mut editor, &snapshot, &id, "Storage", &step);
    assert_eq!(scene(&editor)[0].name(), Some("Storage"));
    assert_eq!(names(scene(&editor)[0].children()), ["a", "b"]);
    editor.undo();
    assert_eq!(names(&scene(&editor)), ["a", "b", "c"]);

    let snapshot = support::shown(&mut editor, &area());
    let (id, _) = scene_tree::group(&mut editor, &snapshot, &rows).expect("grouped");
    let snapshot = support::shown(&mut editor, &area());
    scene_tree::delete_rows(&mut editor, &snapshot, &[id]);
    assert_eq!(
        names(&scene(&editor)),
        ["c"],
        "a group goes with all it holds"
    );
    editor.undo();
    assert_eq!(names(&scene(&editor)), ["New group", "a", "b", "c"]);
    editor.undo();

    let snapshot = support::shown(&mut editor, &area());
    let (id, step) = scene_tree::group(&mut editor, &snapshot, &rows).expect("grouped");
    let snapshot = support::shown(&mut editor, &area());
    scene_tree::rename(&mut editor, &snapshot, "/1", "crate");
    let snapshot = support::shown(&mut editor, &area());
    scene_tree::rename_grouped(&mut editor, &snapshot, &id, "Storage", &step);
    let steps = editor.project.as_ref().expect("a project").history.steps();
    let labels: Vec<&str> = steps.iter().map(|step| step.label.as_str()).collect();
    assert_eq!(
        labels[labels.len() - 3..],
        [&*step, "c renamed to crate", "New group renamed to Storage"],
        "a name given once more was done since is a step of its own"
    );
}

/// What is done to a row of the scene list is done to the node it lists, though the scene was written
/// since the list was: the files have it elsewhere by then.
#[test]
fn an_act_on_a_row_listed_before_the_scene_was_written_again_takes_the_node_it_lists() {
    type Done<'a> = &'a dyn Fn(&mut Editor, &AreaSnapshot);
    let row = ["/1".to_owned()];
    let acts: [(&str, Done, &[&str]); 4] = [
        (
            "deleted",
            &|editor, listed| scene_tree::delete_rows(editor, listed, &row),
            &["new", "a", "c"],
        ),
        (
            "renamed",
            &|editor, listed| scene_tree::rename(editor, listed, "/1", "barrel"),
            &["new", "a", "barrel", "c"],
        ),
        (
            "grouped",
            &|editor, listed| drop(scene_tree::group(editor, listed, &row)),
            &["new", "a", "New group", "b", "c"],
        ),
        (
            "moved",
            &|editor, listed| {
                scene_tree::move_rows(editor, listed, &row, "", &DropAt::End).expect("it moves");
            },
            &["new", "a", "c", "b"],
        ),
    ];
    for (act, done, left) in acts {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = open(things_game(), &scratch);
        let listed = support::shown(&mut editor, &area());
        assert!(nodes::change_scene(&mut editor, &area(), |scene| {
            let new = vec![support::thing("new")];
            let mut tree = SceneTree::new(scene);
            let made = tree.append(new);
            tree.move_nodes(&made, "", &Landing::First);
            Some("One laid before them".to_owned())
        }));
        done(&mut editor, &listed);
        assert_eq!(names(&support::scene(&editor, &area())), left, "{act}");
    }
}

/// What is asked of a row of the scene list while the editor still tells which of its nodes are which, the
/// scene having been written elsewhere, is done to the node it lists once that is told.
#[test]
fn an_act_on_a_row_waits_until_it_is_told_which_node_that_is() {
    let asks = |action: fn(String) -> SceneAction| {
        move |editor: &mut Editor, listed: &AreaSnapshot| {
            let row = names(listed.nodes()).iter().position(|name| name == "b");
            let row = format!("/{}", row.expect("b is listed"));
            panel::act(editor, &view_key(&area()), listed, action(row));
        }
    };
    type Asks<'a> = &'a dyn Fn(&mut Editor, &AreaSnapshot);
    let whole = ["new", "a", "b", "c"];
    let acts: [(&str, Asks, &[&str], &[&str]); 3] = [
        (
            "deleted from the stage",
            &|editor, listed| run_action(editor, listed, AreaAction::Delete),
            &["new", "a", "c"],
            &[],
        ),
        (
            "deleted in the list",
            &asks(|row| SceneAction::Delete(vec![row])),
            &["new", "a", "c"],
            &[],
        ),
        (
            "hidden",
            &asks(|row| SceneAction::Hide(vec![row])),
            &whole,
            &["b"],
        ),
    ];
    for (act, asks, left, hidden) in acts {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = open(things_game(), &scratch);
        editor.open_page(EditorPage::Area { key: area() });
        let listed = support::shown(&mut editor, &area());
        editor.select_nodes(&area(), vec!["/1".to_owned()]);
        editor.poll_project();
        written_elsewhere(&mut editor, &scratch, |rows| {
            rows.insert(0, thing_json("new"));
        });
        asks(&mut editor, &listed);
        assert_eq!(names(&support::scene(&editor, &area())), whole, "{act}");

        support::settled(&mut editor);
        editor.poll_project();
        assert_eq!(names(&support::scene(&editor, &area())), left, "{act}");
        if !hidden.is_empty() {
            let [_, hid, _] = kept_of(&editor);
            assert_eq!(Vec::from_iter(hid), hidden, "{act}");
        }
    }
}

/// What was asked of a row that waits to be told apart is done before the game closes, and is in it when it
/// is opened again.
#[test]
fn a_game_closed_right_after_an_act_on_a_row_holds_what_it_did() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(things_game(), &scratch);
    editor.open_page(EditorPage::Area { key: area() });
    let mut window = Window::new(1600.0);
    window.frame(&mut editor, Vec::new());
    let listed = support::shown(&mut editor, &area());
    let row = names(listed.nodes()).iter().position(|name| name == "b");
    let row = format!("/{}", row.expect("b is listed"));
    let game = support::game_name(&scratch.path().join("game"));
    window.click(&mut editor, &game);
    let close = window
        .frame(&mut editor, Vec::new())
        .leftmost("Close this game");
    written_elsewhere(&mut editor, &scratch, |rows| {
        rows.insert(0, thing_json("new"));
    });
    let delete = SceneAction::Delete(vec![row]);
    panel::act(&mut editor, &view_key(&area()), &listed, delete);
    for events in support::click(close) {
        window.pass(&mut editor, events);
    }
    support::come(&editor.work.clone(), "the game closed", || {
        window.pass(&mut editor, Vec::new());
        editor.poll_project();
        editor.poll_busy();
        editor.project.is_none().then_some(())
    });
    let reopened = support::reopen(&scratch);
    assert_eq!(
        names(&support::scene(&reopened, &area())),
        ["new", "a", "c"]
    );
}

/// What a key does to the thing selected on the stage while the editor still tells which node that is,
/// the scene having been written elsewhere, is done to that thing once it is told.
#[test]
fn a_key_pressed_on_the_stage_waits_until_it_is_told_which_node_is_selected() {
    let stands = |editor: &Editor| {
        let scene = support::scene(editor, &area());
        let b = scene.iter().find(|node| node.name() == Some("b"));
        let b = b.and_then(SceneNode::as_module).map(|module| {
            let AreaModule::Thing(b) = module else {
                panic!("b is a thing");
            };
            (b.at, b.turn, b.scale)
        });
        (names(&scene), b)
    };
    let acts = [
        ("made larger", egui::Key::Equals),
        ("deleted", egui::Key::Delete),
    ];
    for (act, key) in acts {
        let [here, elsewhere] = [false, true].map(|elsewhere| {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let mut editor = open(things_game(), &scratch);
            editor.open_page(EditorPage::Area { key: area() });
            let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
            support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
            editor.select_nodes(&area(), vec!["/1".to_owned()]);
            let on_stage = egui::Event::PointerMoved(egui::pos2(1000.0, 450.0));
            support::area_frames(&mut frames, &mut editor, &area(), vec![on_stage]);
            let (_, was) = stands(&editor);
            if elsewhere {
                written_elsewhere(&mut editor, &scratch, |rows| {
                    rows.insert(0, thing_json("new"));
                });
            }
            let pressed = support::key(key, egui::Modifiers::NONE);
            frames.run(pressed, |ui| {
                support::scene_beside_stage(&mut editor, ui, &area())
            });
            support::settled(&mut editor);
            editor.poll_project();
            let (mut left, b) = stands(&editor);
            assert_ne!(b, was, "{act}, written elsewhere: {elsewhere}");
            let new = left.iter().position(|name| name == "new");
            assert_eq!(new.map(|at| left.remove(at)).is_some(), elsewhere, "{act}");
            (left, b)
        });
        assert_eq!(here, elsewhere, "{act}");
    }
}

/// A run of like things folded into one row stays open as its members come and go, whichever of them
/// leads it.
#[test]
fn an_open_fold_stays_open_while_any_of_its_members_is_left() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = tufted().edit_scene(support::AREA, |scene| {
        *scene = json!([
            thing_json("first"),
            tuft(1.0),
            tuft(2.0),
            tuft(3.0),
            tuft(4.0)
        ]);
    });
    let mut editor = open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut listed = |editor: &mut Editor| {
        support::settled(editor);
        support::area_frames(&mut frames, editor, &area(), Vec::new());
        support::area_frames(&mut frames, editor, &area(), Vec::new())
    };
    listed(&mut editor);
    let snapshot = support::shown(&mut editor, &area());
    let fold = source(&editor, &snapshot, "").children("")[1]
        .name()
        .into_owned();
    let tree = &mut editor.views.area.view_mut(&view_key(&area())).scene.tree;
    tree.set_open([fold], true);
    listed(&mut editor);
    let is_open = |editor: &Editor, fold: &str| {
        let game = editor.remembered().expect("the game is open");
        let tree = game.scene_trees.get(&area());
        tree.is_some_and(|tree| tree.open.contains(fold))
    };
    let delete = |at: &'static str| {
        move |editor: &mut Editor| {
            let snapshot = support::shown(editor, &area());
            scene_tree::delete_rows(editor, &snapshot, &[at.to_owned()]);
        }
    };
    let undo = |editor: &mut Editor| editor.undo();
    let lay_before = |editor: &mut Editor| {
        assert!(nodes::change_scene(editor, &area(), |scene| {
            let mut tree = SceneTree::new(scene);
            let made = tree.duplicate(&["/4".to_owned()], Clone::clone);
            tree.move_nodes(&made, "", &Landing::After("/0".to_owned()));
            Some("A tuft laid before them".to_owned())
        }));
    };
    let two_from_the_first = |editor: &mut Editor| {
        delete("/0")(editor);
        delete("/0")(editor);
    };
    let acts: [(&str, Act, &str); 5] = [
        ("the first deleted", &delete("/1"), "Tuft × 3"),
        ("that undone", &undo, "Tuft × 4"),
        ("one laid before them", &lay_before, "Tuft × 5"),
        ("another before the run deleted", &delete("/0"), "Tuft × 5"),
        (
            "the first two deleted, one after the other, before it is listed again",
            &two_from_the_first,
            "Tuft × 3",
        ),
    ];
    for (act, does, told) in acts {
        does(&mut editor);
        let drawn = listed(&mut editor);
        assert!(drawn.seen(told).is_some(), "{act}: {told}");
        let snapshot = support::shown(&mut editor, &area());
        let rows = children(&source(&editor, &snapshot, ""), "");
        let fold = rows.iter().find(|row| row.contains("#fold"));
        assert!(is_open(&editor, fold.expect("the fold")), "{act}");
    }
}

/// A folded row shows what is wrong with a node it holds until the last such node is mended, however
/// the scene is written.
#[test]
fn a_folded_row_shows_a_problem_while_any_node_it_holds_has_one() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = tufted().edit_scene(support::AREA, |scene| {
        *scene = json!([tuft(1.0), tuft(2.0), tuft(3.0), tuft(4.0)]);
    });
    let mut editor = open(game, &scratch);
    support::shown(&mut editor, &area());
    let mut kept = SceneKept::default();
    let mut shown = |editor: &mut Editor| {
        editor.project.as_mut().expect("a project").settle();
        support::pictured(editor, &area());
        let snapshot = AreaSnapshot::for_bundle(editor, &area()).expect("the scene");
        let rows = source_kept(editor, &snapshot, "", &mut kept);
        let row = rows.row(&children(&rows, "")[0]);
        (row.count, row.problem.is_some())
    };
    assert_eq!(shown(&mut editor), (Some(4), false));
    let writes: [(&str, SceneChange, bool); 3] = [
        (
            "two stand outside the area",
            |nodes| {
                nodes[1]["at"]["x"] = json!(500.0);
                nodes[3]["at"]["x"] = json!(500.0);
            },
            true,
        ),
        (
            "one of them is mended",
            |nodes| nodes[1]["at"]["x"] = json!(2.0),
            true,
        ),
        (
            "the last is",
            |nodes| nodes[3]["at"]["x"] = json!(4.0),
            false,
        ),
    ];
    for (written, change, told) in writes {
        write_beside(&scratch, change);
        take_scene_in(&mut editor);
        assert_eq!(shown(&mut editor), (Some(4), told), "{written}");
    }
}

#[test]
fn a_selected_group_moves_what_it_holds_that_is_shown() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = support::game().edit_scene(support::AREA, |scene| {
        scene
            .as_array_mut()
            .expect("a scene")
            .push(group_json("Pews", vec![thing_json("a"), thing_json("b")]));
    });
    let mut editor = open(game, &scratch);
    let second = ["/0/children/1".to_owned()];
    scene_tree::toggle_hidden(&mut editor, &area(), &second);
    let snapshot = support::shown(&mut editor, &area());

    let moved = snapshot.picked(&HashSet::from(["/0".to_owned()]));

    assert_eq!(*moved.modules, ["/0/children/0"]);
    assert!((moved.folder.as_ref()).is_some_and(|(_, label)| label == "Pews"));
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
    let snapshot = support::shown(&mut editor, &area());
    let source = source(&editor, &snapshot, "");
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

#[test]
fn neighbours_of_one_kind_fold_into_one_row() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let named = json!({
        "type": "thing",
        "name": "old tuft",
        "prop": path("prop", "tuft"),
        "at": { "x": 4.0, "y": 2.0 }
    });
    let game = tufted().edit_scene(support::AREA, move |scene| {
        let rows = scene.as_array_mut().expect("a scene");
        let lawn = vec![
            tuft(1.0),
            tuft(2.0),
            tuft(3.0),
            named,
            tuft(5.0),
            thing_json("well"),
        ];
        rows.push(group_json("Lawn", lawn));
        rows.push(group_json("Verge", vec![tuft(6.0)]));
        rows.push(tuft(7.0));
    });
    let mut editor = open(game, &scratch);
    let snapshot = support::shown(&mut editor, &area());
    let rows = source(&editor, &snapshot, "");

    let lawn = children(&rows, "/0");
    let fold = lawn[0].clone();
    assert_eq!(
        lawn[1..],
        ["/0/children/3", "/0/children/4", "/0/children/5"],
        "a named one splits the fold, and a lone one is a row of its own"
    );
    assert_eq!(
        children(&rows, "/1"),
        ["/1/children/0"],
        "never across groups"
    );
    assert_eq!(children(&rows, "")[2], "/2");
    let row = rows.row(&fold);
    assert_eq!((row.name.as_str(), row.count), ("Tuft × 3", Some(3)));
    assert_eq!(rows.parent("/0/children/1"), fold);
    let members = rows.nodes_of(std::slice::from_ref(&fold));
    assert_eq!(
        members,
        ["/0/children/0", "/0/children/1", "/0/children/2"],
        "the row stands for all of them"
    );
    let found = source(&editor, &snapshot, "tuft");
    assert_eq!(
        children(&found, "/0").len(),
        5,
        "nothing folds while narrowed"
    );

    let onto_verge = TreeDrop {
        folder: "/1".to_owned(),
        at: DropAt::End,
        onto: None,
    };
    let tip = rows
        .drop_tip(std::slice::from_ref(&fold), &onto_verge)
        .expect("a fold moves");
    assert!(tip.ends_with("into Verge"), "{tip}");
    drop(rows);
    scene_tree::move_rows(&mut editor, &snapshot, &members, "/1", &DropAt::End).expect("moved");
    let east: Vec<Vec<f64>> = support::scene(&editor, &area())
        .iter()
        .map(|node| match node {
            SceneNode::Group(group) => group.children.iter().filter_map(east_of).collect(),
            module => east_of(module).into_iter().collect(),
        })
        .collect();
    assert_eq!(
        east,
        [vec![4.0, 5.0, 1.5], vec![6.0, 1.0, 2.0, 3.0], vec![7.0]]
    );
    let told = |editor: &Editor| -> String {
        let steps = &editor.project.as_ref().expect("a project").history;
        steps.steps().last().expect("a step").words.clone()
    };
    let words = told(&editor);
    assert!(words.ends_with(" moved into Verge"), "{words}");
    let snapshot = support::shown(&mut editor, &area());
    let last = ["/1/children/3".to_owned()];
    scene_tree::move_rows(&mut editor, &snapshot, &last, "/1", &DropAt::First).expect("moved");
    let words = told(&editor);
    assert!(
        words.ends_with(" moved within Verge"),
        "a row that stays in its group isn't told as one that came into it: {words}"
    );
}

#[test]
fn a_building_opens_into_its_storeys_and_what_stands_on_them() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let stool = |x: f64, storey: u8| {
        json!({
            "type": "thing",
            "prop": path("prop", "stool"),
            "at": { "x": x, "y": 4.0 },
            "storey": storey
        })
    };
    let game = housing().edit_scene(support::AREA, move |scene| {
        let house = json!({
            "type": "building",
            "name": "Bakery",
            "building": path("building", "house"),
            "at": { "x": 4.0, "y": 4.0 },
            "storeys": [{ "rooms": [[[-4, -4], [4, -4], [4, 4], [-4, 4]]] }, {}]
        });
        let rows = scene.as_array_mut().expect("a scene");
        rows.extend([
            house,
            stool(3.0, 1),
            stool(4.0, 1),
            stool(5.0, 0),
            stool(7.0, 0),
        ]);
    });
    let mut editor = open(game, &scratch);
    let snapshot = support::shown(&mut editor, &area());
    let rows = source(&editor, &snapshot, "");

    assert_eq!(
        children(&rows, "")[..2],
        ["/0", "/4"],
        "what stands inside is not listed twice"
    );
    let storeys = children(&rows, "/0");
    let named: Vec<String> = storeys.iter().map(|storey| rows.row(storey).name).collect();
    assert_eq!(named, ["Storey 1", "Storey 2"]);
    assert_eq!(children(&rows, &storeys[0]), ["/3"]);
    let upper = children(&rows, &storeys[1]);
    assert_eq!(rows.row(&upper[0]).name, "Stool × 2");
    assert_eq!(children(&rows, &upper[0]), ["/1", "/2"]);
    assert_eq!(rows.parent(&upper[0]), storeys[1]);
    assert_eq!(rows.parent(&storeys[1]), "/0");
}

/// What an act changes in a scene is taken into what its view keeps of it, so whatever the acts and
/// however they are taken back, the list, the eyes and the nodes by kind are those of the scene read
/// afresh.
#[test]
fn a_scene_edited_in_a_run_is_listed_as_one_read_afresh() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let stool = |x: f64| json!({ "type": "thing", "prop": path("prop", "stool"), "at": { "x": x, "y": 4.0 } });
    let house = json!({
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": 4.0, "y": 4.0 },
        "storeys": [{ "rooms": [[[-4, -4], [4, -4], [4, 4], [-4, 4]]] }, {}]
    });
    let quay = json!({
        "type": "place", "name": "Quay", "safe": true,
        "outlines": [testkit::box_border([1.0, 1.0, 2.0, 2.0])],
    });
    let game = housing().edit_scene(support::AREA, move |scene| {
        let cellar = group_json("Cellar", vec![stool(2.0), stool(3.0)]);
        let inn = vec![
            stool(3.0),
            house,
            stool(4.0),
            stool(7.0),
            cellar,
            stool(5.0),
        ];
        let rows = scene.as_array_mut().expect("a scene");
        rows.extend([
            stool(1.0),
            group_json("Inn", inn),
            stool(6.0),
            stool(7.0),
            group_json("Yard", vec![stool(2.0), thing_json("well")]),
            quay,
        ]);
    });
    let mut editor = open(game, &scratch);
    let seed = drawn_seed();
    let mut rng = Rng::new(seed);
    let mut kept = SceneKept::default();
    let mut acts = Vec::new();
    for nth in 0..80 {
        let snapshot = support::shown(&mut editor, &area());
        let read = SceneDoc::of(snapshot.doc.bundle().clone());
        let told = |doc: &SceneDoc| -> Vec<Vec<String>> {
            let of_kind = |&kind: &AreaModuleKind| {
                let of_kind = doc.of_kind(kind);
                of_kind.map(|module| module.pointer.to_owned()).collect()
            };
            KINDS.iter().map(of_kind).collect()
        };
        assert_eq!(told(&snapshot.doc), told(&read), "{acts:?}, of {seed}");
        for name in ["Quay", "Old"] {
            let named = |module: &DocModule| match module.module {
                AreaModule::Place(place) => place.name.as_deref() == Some(name),
                _ => false,
            };
            let there = read.modules().any(|module| named(&module));
            let key = ModuleKey::Place(name.to_owned());
            assert_eq!(snapshot.doc.has(&key), there, "{name}: {acts:?}, of {seed}");
        }
        tells_what_lies_near(&snapshot.doc, &mut rng, &format!("{acts:?}, of {seed}"));
        let hidden = |snapshot: &AreaSnapshot| -> BTreeSet<String> {
            let game = editor
                .remembered()
                .and_then(|game| game.scene_rows.get(&snapshot.bundle));
            game.map(|rows| rows.hidden.clone()).unwrap_or_default()
        };
        let flags = SceneFlags::of(snapshot.nodes(), &hidden(&snapshot));
        assert_eq!(*snapshot.flags, flags, "{acts:?}, of {seed}");
        let listed = |kept: &mut SceneKept| {
            let rows = source_kept(&editor, &snapshot, "", kept);
            let mut listed = Vec::new();
            let mut under = children(&rows, "");
            while let Some(row) = under.pop() {
                under.extend(children(&rows, &row));
                listed.push((
                    rows.parent(&row),
                    SceneRow::named(&row).is_some_and(|row| rows.is_folder(&row)),
                    row,
                ));
            }
            listed
        };
        assert_eq!(
            listed(&mut kept),
            listed(&mut SceneKept::default()),
            "{acts:?}, of {seed}"
        );
        acts.push(match nth % 8 {
            2 => act_on_the_place(&mut editor, &snapshot, Some("Old")),
            4 => act_on_the_place(&mut editor, &snapshot, None),
            5 | 6 => {
                editor.undo();
                "undone".to_owned()
            }
            _ => act_at_random(&mut editor, &snapshot, &mut rng),
        });
    }
}

const KINDS: [AreaModuleKind; 2] = [AreaModuleKind::Thing, AreaModuleKind::Building];

/// Holds what `doc` tells of the things near spots of its scene to what going over them all finds.
fn tells_what_lies_near(doc: &SceneDoc, rng: &mut Rng, told: &str) {
    let things = AreaModuleKind::Thing;
    for reach in [0.5, 3.0] {
        let [x, y] = [0, 1].map(|_| f64::from(rng.rand_float() * 10.0));
        let at = Pos::new(x, y);
        let near = Rect::new(at, Size::zero()).inflate(reach, reach);
        let lies = |module: &DocModule| {
            let bounds = shapes::bounds(module.module, None).expect("a thing lies somewhere");
            bounds.min().x <= near.max().x
                && near.min().x <= bounds.max().x
                && bounds.min().y <= near.max().y
                && near.min().y <= bounds.max().y
        };
        let within: Vec<&str> = doc.within(things, near).map(|it| it.pointer).collect();
        let there = doc.of_kind(things).filter(lies);
        let there: Vec<&str> = there.map(|it| it.pointer).collect();
        assert_eq!(within, there, "within {near:?}: {told}");

        let far = |module: &AreaModule| match module {
            AreaModule::Thing(thing) => Some(thing.at.distance_to(at)),
            _ => None,
        };
        let nearest = doc.nearest(things, at, far).map(|(_, far)| far);
        let least = doc.of_kind(things).filter_map(|it| far(it.module));
        assert_eq!(
            nearest,
            least.min_by(f64::total_cmp),
            "nearest {at:?}: {told}"
        );
    }
}

/// Names the place of the scene of `snapshot` otherwise, or takes it away, telling what.
fn act_on_the_place(editor: &mut Editor, snapshot: &AreaSnapshot, name: Option<&str>) -> String {
    let mut places = snapshot.doc.of_kind(AreaModuleKind::Place);
    let Some(place) = places.next().map(|place| place.pointer.to_owned()) else {
        return "no place".to_owned();
    };
    nodes::change_scene(editor, &area(), |scene| {
        match (name, scene.module_mut(&place)) {
            (Some(name), Some(AreaModule::Place(place))) => place.name = Some(name.to_owned()),
            _ => {
                nodes::restructure(scene, |tree| tree.remove(std::slice::from_ref(&place)));
            }
        }
        Some("Change the place".to_owned())
    });
    format!("{place} {name:?}")
}

/// Does one thing to the scene of `snapshot` as `rng` has it, telling what.
fn act_at_random(editor: &mut Editor, snapshot: &AreaSnapshot, rng: &mut Rng) -> String {
    let mut every = Vec::new();
    nodes::walk(snapshot.nodes(), &mut |pointer, node| {
        every.push((pointer.to_owned(), nodes::is_group(node)));
    });
    let groups: Vec<&String> = every
        .iter()
        .filter(|(_, group)| *group)
        .map(|(at, _)| at)
        .collect();
    let one = rng
        .choose(&every)
        .map(|(at, _)| at.clone())
        .unwrap_or_default();
    let other = rng
        .choose(&every)
        .map(|(at, _)| at.clone())
        .unwrap_or_default();
    let folder = rng
        .choose(&groups)
        .map_or_else(String::new, |at| (*at).clone());
    let east = f64::from(rng.rand_range(0..9));
    let act = rng.rand_range(0..11);
    let rows = [one.clone()];
    let mut tree = |change: &mut dyn FnMut(&mut SceneTree)| {
        nodes::change_scene(editor, &area(), |scene| {
            nodes::restructure(scene, |tree| change(tree));
            Some("Change the scene".to_owned())
        });
    };
    match act {
        0 | 1 => {
            nodes::change_scene(editor, &area(), |scene| {
                if let Some(AreaModule::Thing(thing)) = scene.module_mut(&one) {
                    thing.at.x = east;
                }
                Some("Move a thing".to_owned())
            });
        }
        2 => {
            nodes::change_scene(editor, &area(), |scene| {
                let name = (east > 4.0).then(|| "Old".to_owned());
                scene.rename(&one, name)?;
                Some("Name a node".to_owned())
            });
        }
        3 => tree(&mut |tree| {
            tree.duplicate(&rows, SceneNode::clone);
        }),
        4 => tree(&mut |tree| tree.remove(&rows)),
        5 => tree(&mut |tree| {
            tree.move_nodes(&rows, &folder, &Landing::First);
        }),
        6 => tree(&mut |tree| {
            tree.group(&[one.clone(), other.clone()], "Picked");
        }),
        7 => tree(&mut |tree| tree.ungroup(std::slice::from_ref(&folder))),
        8 => scene_tree::toggle_hidden(editor, &area(), &rows),
        9 => editor.undo(),
        _ => editor.redo(),
    }
    format!("{act} of {one}, {other}, {folder}, {east}")
}

#[test]
fn the_ground_lists_what_paints_it_and_its_rows_only_pick_up_and_frame() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(support::game(), &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let key = view_key(&area());
    editor.views.area.ensure_view(&area());
    let tree = &mut editor.views.area.view_mut(&key).scene.tree;
    tree.set_open(["#ground".to_owned()], true);
    let drawn = support::come(&editor.work.clone(), "the ground measured", || {
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        drawn.seen("100 %").is_some().then_some(drawn)
    });
    let share = drawn.at("100 %");
    let row = egui::pos2(share.x - 100.0, share.y);
    let click_holding = |modifiers, pressed| egui::Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let click = |pressed| click_holding(egui::Modifiers::NONE, pressed);
    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [
        egui::Event::PointerMoved(row),
        click(true),
        click(false),
        press(egui::Key::Delete),
    ] {
        support::area_frames(&mut frames, &mut editor, &area(), vec![event]);
    }
    let said = format!("{:?}", editor.messages.newest());
    assert!(said.contains("The ground isn't"), "{said}");

    frames.pass(Duration::from_secs(1));
    let alt = |held| egui::Event::ModifiersChanged(held);
    let picks_up = [
        alt(egui::Modifiers::ALT),
        click_holding(egui::Modifiers::ALT, true),
        click_holding(egui::Modifiers::ALT, false),
        alt(egui::Modifiers::NONE),
    ];
    for event in picks_up {
        support::area_frames(&mut frames, &mut editor, &area(), vec![event]);
    }
    let held = editor.views.area.view(&key).drawing.armed().cloned();
    assert_eq!(held, Some(Armed::File(path("terrain", testkit::TURF))));
}

#[test]
fn a_saved_group_can_hold_no_copy_that_holds_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = painted_game().group(
        "dais",
        json!([{ "type": "group", "name": "rug", "based_on": path("group", "rug"), "at": { "x": 0.0, "y": 0.0 } }]),
    );
    let editor = open(game, &scratch);
    let files = editor.project.as_ref().expect("a project");
    let rug = path("group", "rug");
    let dais = path("group", "dais");

    assert!(placement::holds_itself(files, &rug, &rug));
    assert!(placement::holds_itself(files, &rug, &dais));
    assert!(!placement::holds_itself(files, &dais, &rug));
    assert!(!placement::holds_itself(files, &area(), &dais));
}

/// What the editor's user hid, opened and selected of a scene stays with those very nodes, whatever
/// changes the scene and wherever the user was meanwhile, and what went with a node comes back with
/// it. Nothing is ever left selected in place of what is gone.
#[test]
fn what_is_kept_of_a_scene_stays_with_its_nodes() {
    let place = |name: &str, side: f64, within: Option<&str>| {
        let border = testkit::box_border([1.0, 1.0, side, side]);
        let mut place = json!({
            "type": "place", "name": name, "shows_name": "dot", "outlines": [border],
        });
        if let Some(within) = within {
            place["inside"] = json!(within);
        }
        place
    };
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = support::game().edit_scene(support::AREA, |scene| {
        *scene = json!([
            thing_json("first"),
            group_json("Market", vec![thing_json("stall"), thing_json("well")]),
            place("Quay", 4.0, None),
            place("Pier", 2.0, Some("Quay")),
            thing_json("fence"),
            thing_json("last"),
        ]);
    });
    let mut editor = open(game, &scratch);
    editor.open_page(EditorPage::Area { key: area() });
    scene_tree::toggle_hidden(
        &mut editor,
        &area(),
        &["/1/children/1", "/4"].map(str::to_owned),
    );
    editor.remember(|game| {
        let tree = game.scene_trees.entry(area()).or_default();
        tree.open.extend(["/1", GROUND].map(str::to_owned));
    });
    editor.select_nodes(&area(), vec!["/4".to_owned()]);
    editor.poll_project();

    let all = (vec!["fence"], vec!["well", "fence"], vec!["Market", GROUND]);
    let without_fence = (vec![], vec!["well"], vec!["Market", GROUND]);
    let unselected = (vec![], vec!["well", "fence"], vec!["Market", GROUND]);
    let laid = (
        vec!["barrel"],
        vec!["well", "fence"],
        vec!["Market", GROUND],
    );
    let ungrouped = (vec!["fence"], vec!["well", "fence"], vec![GROUND]);
    let without_market = (vec!["fence"], vec!["fence"], vec![GROUND]);
    let removes = |at: &'static str| {
        move |editor: &mut Editor| {
            let gone = [at.to_owned()];
            assert!(nodes::change_scene(editor, &area(), |scene| {
                nodes::restructure(scene, |tree| tree.remove(&gone));
                Some(format!("{at} deleted"))
            }));
        }
    };
    let elsewhere = |editor: &mut Editor| {
        editor.open_page_apart(EditorPage::Game);
        removes("/0")(editor);
        editor.show_tab(0);
    };
    let refused = |editor: &mut Editor| {
        let at = names(&support::scene(editor, &area()));
        let at = at.iter().position(|name| name == "Quay").expect("the quay");
        // The market's own two come before it.
        let at = format!("/{}", at - 2);
        let gone = [at, "/0".to_owned()];
        assert!(nodes::change_scene(editor, &area(), |scene| {
            nodes::restructure(scene, |tree| tree.remove(&gone));
            Some("The quay deleted".to_owned())
        }));
        support::judged(editor);
        assert!(names(&support::scene(editor, &area())).contains(&"Quay".to_owned()));
    };
    let scratch = &scratch;
    let written_beside = |change: fn(&mut Vec<Value>)| write_beside(scratch, change);
    let while_closed = |editor: &mut Editor| {
        support::close(editor);
        written_beside(|rows| {
            rows.insert(0, thing_json("newer"));
            rows.rotate_right(1);
        });
        *editor = support::start(scratch);
        support::settle(editor, Editor::poll_project);
    };
    let from_disk = |change: fn(&mut Vec<Value>)| {
        move |editor: &mut Editor| {
            support::written(editor);
            written_beside(change);
            let project = editor.project.as_mut().expect("a project");
            let taken = project.outside_changes(FolderChange::Files(vec![scene_file(&area())]));
            assert_eq!(taken, [scene_file(&area())]);
        }
    };
    let closed_unread = |editor: &mut Editor| {
        from_disk(|rows| rows.insert(0, json!({ "type": "no such module" })))(editor);
        support::settle(editor, Editor::poll_project);
        support::close(editor);
        written_beside(|rows| {
            rows[0] = thing_json("mended");
            rows.insert(0, thing_json("mended too"));
        });
        *editor = support::start(scratch);
        support::settle(editor, Editor::poll_project);
    };
    let closed_untold = |editor: &mut Editor| {
        written_elsewhere(editor, scratch, |rows| rows.insert(0, thing_json("late")));
        while_closed(editor);
    };
    // The disk's first change is matched only once an edit has been made of what it left.
    let by_turns = |name: &'static str, selects: bool| {
        move |editor: &mut Editor| {
            let scene = support::scene(editor, &area());
            let fence = scene.iter().position(|node| node.name() == Some("fence"));
            let fence = format!("/{}", fence.expect("the fence"));
            editor.select_nodes(&area(), vec![fence]);
            editor.poll_project();
            let mut laid = Vec::new();
            written_elsewhere(editor, scratch, |rows| rows.insert(0, thing_json("newest")));
            assert!(nodes::change_scene(editor, &area(), |scene| {
                laid = SceneTree::new(scene).append(vec![support::thing(name)]);
                Some(format!("{name} laid"))
            }));
            if selects {
                editor.select_nodes(&area(), laid);
            }
            from_disk(|rows| rows.insert(0, thing_json("latest")))(editor);
            support::settle(editor, Editor::poll_project);
        }
    };
    let taken_apart = |editor: &mut Editor| {
        scene_tree::ungroup(editor, &area(), &["/1".to_owned()]);
    };
    let undo = |editor: &mut Editor| editor.undo();
    let redo = |editor: &mut Editor| editor.redo();
    let moved = |editor: &mut Editor| {
        let to = PathMove::new(area(), path("area", "harbour"));
        moves::apply(editor, &[to], "Move the area".to_owned()).expect("the area moves");
    };
    let acts: [(&str, Act, &Names); 20] = [
        ("one before them deleted", &removes("/0"), &all),
        ("undone", &undo, &all),
        ("the one selected deleted", &removes("/4"), &without_fence),
        ("that undone", &undo, &all),
        ("that done again", &redo, &without_fence),
        ("that undone once more", &undo, &all),
        ("an open group deleted", &removes("/1"), &without_market),
        ("the group brought back", &undo, &all),
        ("the group taken apart", &taken_apart, &ungrouped),
        ("the group whole again", &undo, &all),
        ("what a load refuses taken back", &refused, &all),
        ("one deleted from another page", &elsewhere, &all),
        (
            "written by another program",
            &from_disk(|rows| {
                rows.insert(0, thing_json("new"));
                let fence = rows.iter().position(|row| row["name"] == "fence");
                let fence = rows.remove(fence.expect("the fence"));
                rows.insert(1, fence);
                rows[2]["children"][0]["at"]["x"] = json!(2.5);
            }),
            &all,
        ),
        ("the area moved to another file", &moved, &all),
        ("the area moved back", &undo, &all),
        (
            "written while the game wasn't open",
            &while_closed,
            &unselected,
        ),
        (
            "written elsewhere, here and there again before any is told",
            &by_turns("crate", false),
            &all,
        ),
        (
            "what was laid between the two selected",
            &by_turns("barrel", true),
            &laid,
        ),
        (
            "closed as its scene didn't read, which was mended meanwhile",
            &closed_unread,
            &unselected,
        ),
        (
            "closed before it was told what another program did",
            &closed_untold,
            &unselected,
        ),
    ];
    for (act, does, stay) in acts {
        does(&mut editor);
        editor.poll_project();
        assert_eq!(kept_of(&editor), owned(stay), "{act}");
    }
}

type SceneChange = fn(&mut Vec<Value>);

type Act<'a> = &'a dyn Fn(&mut Editor);

/// Another program writes the area's scene as `change` leaves it.
fn write_beside(scratch: &tempfile::TempDir, change: fn(&mut Vec<Value>)) {
    let file = scratch.path().join("game").join(scene_file(&area()));
    let bytes = std::fs::read(&file).expect("the scene");
    let mut rows: Vec<Value> = serde_json::from_slice(&bytes).expect("rows");
    change(&mut rows);
    std::fs::write(&file, json!(rows).to_string()).expect("written");
}

/// Another program writes the area's scene as `change` leaves it, and `editor` takes that in without
/// being told yet which node is which.
fn written_elsewhere(
    editor: &mut Editor,
    scratch: &tempfile::TempDir,
    change: fn(&mut Vec<Value>),
) {
    support::written(editor);
    support::settled(editor);
    write_beside(scratch, change);
    take_scene_in(editor);
}

/// Has `editor` take in the area's scene as another program wrote it.
fn take_scene_in(editor: &mut Editor) {
    let project = editor.project.as_mut().expect("a project");
    let changed = FolderChange::Files(vec![scene_file(&area())]);
    let read = project.reading_disk(changed).read(&Progress::default());
    assert_eq!(project.take_outside(read), [scene_file(&area())]);
}

/// The row of the scene list that holds the ground, which is none of the scene's nodes.
const GROUND: &str = "#ground";

/// The names of what is selected, hidden and open.
type Names = (Vec<&'static str>, Vec<&'static str>, Vec<&'static str>);

type Kept = [BTreeSet<String>; 3];

fn owned((selected, hidden, open): &Names) -> Kept {
    [selected, hidden, open].map(|names| names.iter().map(|&name| name.to_owned()).collect())
}

/// The names of the nodes of the selected area, or the only one, that are selected, hidden and open.
fn kept_of(editor: &Editor) -> Kept {
    let selected = editor.selection.keys.first().cloned();
    let area = &selected.unwrap_or_else(area);
    let scene = support::scene(editor, area);
    let named = |rows: &mut dyn Iterator<Item = &String>| {
        rows.map(|row| {
            if row == GROUND {
                return row.clone();
            }
            let node = nodes::node(&scene, row);
            let name = node.and_then(|node| node.name());
            name.unwrap_or("nothing there").to_owned()
        })
        .collect()
    };
    let game = editor.remembered().expect("the game is open");
    let hidden = (game.scene_rows.get(area)).map(|rows| &rows.hidden);
    let open = (game.scene_trees.get(area)).map(|tree| &tree.open);
    [
        named(&mut editor.selection.parts.iter()),
        named(&mut hidden.into_iter().flatten()),
        named(&mut open.into_iter().flatten()),
    ]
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

fn tufted() -> Game {
    support::game().prop("tuft", box_footprint(0.2, 0.2))
}

fn tuft(x: f64) -> Value {
    json!({ "type": "thing", "prop": path("prop", "tuft"), "at": { "x": x, "y": 2.0 } })
}

/// A game with a kind of house to stand in its field.
fn housing() -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    support::game()
        .prop("stool", box_footprint(0.3, 0.3))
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

/// How far east the thing of `node` stands.
fn east_of(node: &SceneNode) -> Option<f64> {
    let SceneNode::Module(module) = node else {
        return None;
    };
    match module.as_ref() {
        AreaModule::Thing(thing) => Some(thing.at.x),
        _ => None,
    }
}

/// The rows inside the row `folder`, by their names.
fn children(rows: &SceneSource, folder: &str) -> Vec<String> {
    let rows = rows.children(folder);
    rows.iter().map(|row| row.name().into_owned()).collect()
}

fn source<'a>(editor: &Editor, snapshot: &'a AreaSnapshot, filter: &str) -> SceneSource<'a> {
    source_kept(editor, snapshot, filter, &mut SceneKept::default())
}

fn source_kept<'a>(
    editor: &Editor,
    snapshot: &'a AreaSnapshot,
    filter: &str,
    kept: &mut SceneKept,
) -> SceneSource<'a> {
    let project = editor.project.as_ref().expect("a project");
    SceneSource::new(
        project,
        snapshot,
        &editor.selection.parts,
        filter,
        kept,
        false,
    )
}

fn open(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(game, scratch);
    editor.select(RowSelection::row(AreaDef::TABLE, &area()));
    editor
}
