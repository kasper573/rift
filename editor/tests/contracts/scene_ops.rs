//! A scene changes as a list of changes, each answering the change that takes it back: whatever
//! is done to a scene, undoing it in reverse leaves the scene as it was and redoing it leaves it
//! as it was made, a node followed through the changes is found where they put it, and the history
//! keeps a large scene's small edits by what they changed, not by the scene's whole file.

use crate::support::{self, area, group, thing};
use editor::doc::ops::{Held, SceneOp, apply_all, follow_through};
use editor::doc::{DocModule, ModuleKey, SceneEdit, node_at, path_of, pointer_of};
use editor::views::area::nodes::{self, Landing, SceneTree};
use editor::views::area::shapes;
use engine::core::content::{ContentScope, with_content};
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::systems::area::scene::{self, SceneNode, scene_file};
use engine::systems::area::{AreaModule, AreaModuleKind};
use serde_json::{Value, json};

#[test]
fn whatever_is_done_to_a_scene_undoes_and_redoes_exactly_and_follows_each_node() {
    let seed = Rng::random_seed();
    let mut rng = Rng::new(seed);
    for round in 0..ROUNDS {
        let original = random_scene(&mut rng);
        let mut scene = original.clone();
        let mut steps = Vec::new();
        for _ in 0..STEPS {
            let before = scene.clone();
            let mut edit = SceneEdit::new(&mut scene);
            random_change(&mut edit, &mut rng);
            let moves = edit.moves().to_vec();
            let changes = edit.finish(&ContentScope::new());
            nodes::walk(&before, &mut |pointer, node| {
                if nodes::is_group(node) {
                    return;
                }
                let path = path_of(pointer).expect("a node's pointer");
                if let Some(now) = follow_through(&moves, &path) {
                    let found = node_at(&scene, &now).expect("a node where it was followed to");
                    assert_eq!(
                        identity(found),
                        identity(node),
                        "seed {seed}, round {round}: {pointer} followed to {}",
                        pointer_of(&now)
                    );
                }
            });
            steps.push((changes.undo, written(&scene)));
        }
        let made = written(&scene);
        let mut redo = Vec::new();
        for (undo, after) in steps.into_iter().rev() {
            assert_eq!(written(&scene), after, "seed {seed}, round {round}");
            redo.push(apply_all(&mut scene, undo).expect("each change undoes"));
        }
        assert_eq!(
            written(&scene),
            written(&original),
            "seed {seed}, round {round}: undone"
        );
        for ops in redo.into_iter().rev() {
            apply_all(&mut scene, ops).expect("each change redoes");
        }
        assert_eq!(written(&scene), made, "seed {seed}, round {round}: redone");
    }
}

#[test]
fn a_large_scene_keeps_a_thousand_small_edits_to_undo_and_its_file_follows_them() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(support::large_game(), &scratch);
    let file = scene_file(&area());
    let at_start = support::scene(&editor, &area());

    for step in 0..EDITS {
        let pointer = format!(
            "/{}/children/{}",
            step % support::LARGE_GROUPS,
            step % support::LARGE_PER_GROUP
        );
        assert!(nodes::change_scene(&mut editor, &area(), |scene| {
            scene.module_mut(&pointer)?.shift(0.5, 0.0);
            Some(format!("Move {pointer}"))
        }));
    }
    let project = support::settled(&mut editor);
    assert_eq!(project.history.steps().len(), EDITS, "every edit is kept");
    assert!(project.files.differs_from_disk(&file));
    let written = project.files.get(&file).expect("the scene file");
    let read: Vec<Value> = serde_json::from_slice(&written).expect("a scene file");
    let held = support::scene(&editor, &area());
    assert_eq!(
        read.len(),
        held.len(),
        "the file holds the scene as the editor does"
    );
    assert_eq!(written_among(&editor, &held), Value::Array(read));

    for _ in 0..EDITS {
        editor.undo();
    }
    let project = support::settled(&mut editor);
    assert!(
        !project.files.differs_from_disk(&file),
        "undone, the scene is as the disk holds it"
    );
    assert_eq!(
        written_among(&editor, &support::scene(&editor, &area())),
        written_among(&editor, &at_start)
    );
    editor.redo();
    let project = support::settled(&mut editor);
    assert!(project.files.differs_from_disk(&file));
}

/// Changes one of which can't be made leave the scene as it was, whatever those before it took up.
#[test]
fn changes_that_cannot_all_be_made_leave_the_scene_as_it_was() {
    let as_it_was = vec![thing("one"), group("held", vec![thing("two")])];
    let mut scene = as_it_was.clone();
    let held = Held(0);
    let ops = vec![
        SceneOp::Remove { at: vec![1, 0] },
        SceneOp::Lift { at: vec![0], held },
        SceneOp::Land {
            at: vec![7, 0],
            held,
        },
    ];
    let missed = apply_all(&mut scene, ops).err().expect("it can't be made");
    assert_eq!(missed.at, [7, 0]);
    assert_eq!(written(&scene), written(&as_it_was));
}

/// A scene tells whether it has a place of a name as going over it all would, through edits that name
/// places otherwise, lay more and take some away.
#[test]
fn a_scene_tells_whether_it_has_a_place_of_a_name_after_any_edits() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(support::game(), &scratch);
    let seed = Rng::random_seed();
    let mut rng = Rng::new(seed);
    let names = ["Mill", "Quay", "Yard", "Ford"];
    let named = |module: &AreaModule| match module {
        AreaModule::Place(place) => place.name.clone(),
        _ => None,
    };
    let laid = support::scene(&editor, &area()).len();
    let mut places = 0;
    for round in 0..60 {
        let snapshot = support::shown(&mut editor, &area());
        let doc = &snapshot.doc;
        for name in names {
            let key = ModuleKey::Place(name.to_owned());
            let there = doc
                .modules()
                .any(|it| named(it.module).as_deref() == Some(name));
            assert_eq!(doc.has(&key), there, "seed {seed}, round {round}: {name}");
        }
        let name = names[rng.rand_range(0..4) as usize];
        let reader = editor.reader().expect("a reader");
        let edited = nodes::change_scene(&mut editor, &area(), |scene| {
            if places == 0 || round % 15 == 0 {
                let place = json!({
                    "type": "place",
                    "name": name,
                    "safe": true,
                    "outlines": [testkit::box_border([1.0, 1.0, 2.0, 2.0])],
                });
                let place: AreaModule = reader.from_json(&place).expect("a place");
                SceneTree::new(scene).append(vec![SceneNode::module(place)]);
                places += 1;
            } else if round % 7 == 6 {
                places -= 1;
                SceneTree::new(scene).remove(&[format!("/{}", laid + places)]);
            } else {
                let pointer = format!("/{}", laid + round % places);
                let AreaModule::Place(place) = scene.module_mut(&pointer)? else {
                    return None;
                };
                place.name = Some(format!("{name} {round}"));
                if round % 2 == 0 {
                    place.name = Some(name.to_owned());
                }
            }
            Some("Change a place".to_owned())
        });
        assert!(edited, "seed {seed}, round {round}");
    }
}

/// What a scene tells of the things near a place is what lies there, by whichever edits it came
/// to be as it is.
#[test]
fn a_scene_tells_what_lies_near_a_place_after_any_edits() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(support::large_game(), &scratch);
    let seed = Rng::random_seed();
    let mut rng = Rng::new(seed);
    let things = AreaModuleKind::Thing;
    let mut spot = |across: f32| {
        let mut along = || f64::from(rng.rand_float() * across);
        Pos::new(along(), along())
    };
    for round in 0..40 {
        let snapshot = support::shown(&mut editor, &area());
        let doc = &snapshot.doc;
        for reach in [0.5, 6.0, 40.0] {
            let at = spot(64.0);
            let near = Rect::new(at, Size::zero()).inflate(reach, reach);
            let lies = |module: &DocModule| {
                let bounds = shapes::bounds(module.module, None).expect("a thing lies somewhere");
                bounds.min().x <= near.max().x
                    && near.min().x <= bounds.max().x
                    && bounds.min().y <= near.max().y
                    && near.min().y <= bounds.max().y
            };
            let told: Vec<&str> = doc.within(things, near).map(|it| it.pointer).collect();
            let there: Vec<&str> = (doc.of_kind(things).filter(lies))
                .map(|it| it.pointer)
                .collect();
            assert_eq!(told, there, "seed {seed}, round {round}: within {near:?}");

            let far = |module: &AreaModule| match module {
                AreaModule::Thing(thing) => Some(thing.at.distance_to(at)),
                _ => None,
            };
            let nearest = doc.nearest(things, at, far).map(|(_, far)| far);
            let least = doc.of_kind(things).filter_map(|it| far(it.module));
            let least = least.min_by(f64::total_cmp);
            assert_eq!(nearest, least, "seed {seed}, round {round}: nearest {at:?}");
        }
        let to = spot(90.0);
        let edited = nodes::change_scene(&mut editor, &area(), |scene| {
            let pointer = format!("/{}/children/{round}", round % support::LARGE_GROUPS);
            if round % 20 == 19 {
                SceneTree::new(scene).remove(&[pointer]);
            } else {
                scene.module_mut(&pointer)?.shift(to.x, to.y);
            }
            Some("Move one".to_owned())
        });
        assert!(edited, "round {round}");
    }
}

const ROUNDS: usize = 40;
const STEPS: usize = 6;
const EDITS: usize = 1000;

/// A scene of a few groups, some nested, of uniquely named things.
fn random_scene(rng: &mut Rng) -> Vec<SceneNode> {
    let mut top = Vec::new();
    for f in 0..3 + rng.rand_range(0..4) {
        if rng.rand_range(0..3) == 0 {
            top.push(thing(&format!("o{f}")));
            continue;
        }
        let mut held = Vec::new();
        for inner in 0..rng.rand_range(0..5) {
            let name = format!("o{f}.{inner}");
            held.push(match rng.rand_range(0..4) {
                0 => group(
                    &format!("f{f}.{inner}"),
                    vec![thing(&format!("{name}a")), thing(&format!("{name}b"))],
                ),
                _ => thing(&name),
            });
        }
        top.push(group(&format!("f{f}"), held));
    }
    top
}

/// One edit of the kinds the editor makes, on nodes picked at random.
fn random_change(edit: &mut SceneEdit, rng: &mut Rng) {
    let pointers = pointers(edit);
    let pick = |rng: &mut Rng| -> Option<String> { rng.choose(&pointers).cloned() };
    let picked: Vec<String> = (0..1 + rng.rand_range(0..3))
        .filter_map(|_| pick(rng))
        .collect();
    let Some(one) = picked.first().cloned() else {
        SceneTree::new(edit).append(vec![thing("added")]);
        return;
    };
    match rng.rand_range(0..8) {
        0 => {
            SceneTree::new(edit).remove(&picked);
        }
        1 => {
            SceneTree::new(edit).duplicate(&picked, SceneNode::clone);
        }
        2 => {
            SceneTree::new(edit).group(&distinct(picked), "group");
        }
        3 => SceneTree::new(edit).ungroup(&picked),
        4 => SceneTree::new(edit).reorder(
            &distinct(picked),
            if rng.rand_range(0..2) == 0 { -1 } else { 1 },
        ),
        5 => {
            let folder = pick(rng).filter(|f| edit.node(f).is_some_and(nodes::is_group));
            let landing = [Landing::First, Landing::End][rng.rand_range(0..2) as usize].clone();
            SceneTree::new(edit).move_nodes(
                &distinct(picked),
                &folder.unwrap_or_default(),
                &landing,
            );
        }
        6 => {
            if let Some(module) = edit.module_mut(&one) {
                module.shift(1.0, -0.5);
            }
        }
        _ => {
            if edit.module(&one).is_none() {
                edit.rename(&one, Some(format!("renamed {one}")));
            }
        }
    }
}

fn pointers(nodes: &[SceneNode]) -> Vec<String> {
    let mut found = Vec::new();
    nodes::walk(nodes, &mut |pointer, _| found.push(pointer.to_owned()));
    found
}

fn distinct(mut pointers: Vec<String>) -> Vec<String> {
    pointers.sort();
    pointers.dedup();
    pointers
}

/// What tells a module apart through every change but its own taking away: how its thing is used, which holds a title.
fn identity(node: &SceneNode) -> Option<String> {
    match node.as_module() {
        Some(AreaModule::Thing(thing)) => serde_json::to_string(&thing.used).ok(),
        _ => None,
    }
}

/// `nodes` as a scene file holds them.
fn written(nodes: &[SceneNode]) -> Value {
    with_content(ContentScope::new(), || scene::write_nodes(nodes))
        .0
        .expect("things of no other file write anywhere")
}

/// `nodes` as the scene file of the project open in `editor` holds them.
fn written_among(editor: &editor::app::Editor, nodes: &[SceneNode]) -> Value {
    let reader = editor.reader().expect("a project");
    nodes::CopiedNodes::of(&reader, nodes)
        .expect("the scene writes")
        .into_json()
}
