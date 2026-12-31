//! An edit has made again what follows from it, the same however large the area is.

use std::collections::BTreeMap;

use editor::doc::SceneEdit;
use editor::project::Project;
use editor::views::area::nodes::{self, Landing};
use engine::core::math::Pos;
use engine::core::parts::KindWork;
use engine::core::units::Degrees;
use engine::systems::area::AreaModule;
use serde_json::{Value, json};
use testkit::{Game, Map, box_footprint, path};

use crate::support::{self, area};

/// Each edit of a chain has the same made again, looked for and compared in the area and in the map of
/// its scene, whether the area holds a thousand modules or many times as many away from what it edits.
#[test]
fn an_edit_has_as_much_made_again_in_a_large_area_as_in_a_small_one() {
    let [small, large] = AWAY.map(edits_cost);
    for ((what, small), (_, large)) in small.into_iter().zip(large) {
        assert_eq!(large, small, "{what}");
    }
}

const AWAY: [usize; 2] = [1_000, 5_000];

/// What a kind had made again, found, compared and changed by an edit.
type Cost = BTreeMap<&'static str, [usize; 4]>;

type Edit<'e> = &'e dyn Fn(&mut SceneEdit);

fn edits_cost(away: usize) -> Vec<(&'static str, Cost)> {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(beside(away), &scratch);
    support::shown(&mut editor, &area());
    let turned = |scene: &mut SceneEdit, pointer: &str| match scene.module_mut(pointer) {
        Some(AreaModule::Thing(thing)) => thing.turn = Degrees(90.0),
        other => panic!(
            "{pointer} is a thing: {:?}",
            other.map(|other| other.kind())
        ),
    };
    let moved = |scene: &mut SceneEdit| match scene.module_mut("/0/children/1") {
        Some(AreaModule::Life(life)) => life.at = Some(Pos::new(10.0, 12.0)),
        other => panic!(
            "the wren lives there: {:?}",
            other.map(|other| other.kind())
        ),
    };
    let edits: [(&str, Edit); 6] = [
        ("a thing turned", &|scene| turned(scene, "/0/children/0")),
        ("a creature moved", &moved),
        ("a thing doubled", &|scene| {
            nodes::restructure(scene, |tree| {
                tree.duplicate(&["/1".to_owned()], Clone::clone)
            });
        }),
        ("a thing put in a folder", &|scene| {
            let into = |tree: &mut nodes::SceneTree| {
                tree.move_nodes(&["/1".to_owned()], "/0", &Landing::First)
            };
            let (landed, _) = nodes::restructure(scene, into);
            landed.expect("it lands there");
        }),
        ("a thing turned where it was put", &|scene| {
            turned(scene, "/0/children/0")
        }),
        ("a folder deleted", &|scene| {
            nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
        }),
    ];
    let cost = |(what, edit): (&'static str, Edit)| {
        let made = nodes::change_scene(&mut editor, &area(), |scene| {
            edit(scene);
            Some(what.to_owned())
        });
        assert!(made, "{what}: {}", support::told(&editor));
        support::shown(&mut editor, &area());
        let project = editor.project.as_ref();
        let (_, work) = project
            .and_then(Project::area_work)
            .expect("it was followed");
        let of = |work: &KindWork| [work.made, work.found, work.compared, work.changed];
        (
            what,
            work.iter().map(|(kind, work)| (*kind, of(work))).collect(),
        )
    };
    edits.into_iter().map(cost).collect()
}

fn beside(away: usize) -> Game {
    Game::new()
        .area(support::AREA, &Map::open(SIDE, SIDE), edited_beside(away))
        .hero(support::AREA, 1.0, 1.0)
        .prop("plank", box_footprint(0.4, 0.4))
        .npc("wren", 10.0, json!({}))
        .engine_rows()
        .whole()
}

fn edited_beside(away: usize) -> Value {
    let plank = |x: usize, y: usize| json!({ "type": "thing", "prop": path("prop", "plank"), "at": { "x": x, "y": y } });
    let folder = |children: Vec<Value>| json!({ "type": "group", "children": children });
    let wren = json!({
        "type": "life", "who": [{ "what": path("npc", "wren") }], "at": { "x": 12, "y": 8 },
    });
    let far: Vec<Value> = (0..away)
        .map(|nth| plank(4 + nth % 200 * 6, 260 + nth / 200 * 6))
        .collect();
    let far = far.chunks(50).map(|chunk| folder(chunk.to_vec()));
    let edited = [folder(vec![plank(8, 8), wren]), plank(16, 8)];
    Value::Array(edited.into_iter().chain(far).collect())
}

const SIDE: usize = 1280;
