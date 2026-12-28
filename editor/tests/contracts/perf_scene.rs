//! A large scene stays light to work in: selecting a module or moving the pointer over the stage
//! costs a frame about the same however many nodes the scene holds, so neither copies or walks
//! the scene; and an edit has made again what follows from it, the same however large the area is.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;

use editor::app::Editor;
use editor::doc::SceneEdit;
use editor::project::{Project, RowSelection};
use editor::views::area::nodes::{self, Landing};
use editor::views::area::overlays::GroundLines;
use editor::views::area::view_key;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::parts::KindWork;
use engine::core::units::{Degrees, Meters};
use engine::systems::area::AreaModule;
use serde_json::{Value, json};
use testkit::{Game, Map, box_footprint, path};
use ui::egui;

use crate::support::{self, Frames, area};

#[test]
fn selecting_or_hovering_in_a_large_scene_costs_a_frame_no_more_than_in_a_small_one() {
    let small = costs(SMALL);
    let large = costs(LARGE);
    for (what, small, large) in [
        ("selecting a module", small.selected, large.selected),
        (
            "moving the pointer over the stage",
            small.hovering,
            large.hovering,
        ),
    ] {
        assert!(
            large <= small + 1000,
            "{what} adds {large} allocations to a frame of a scene of {} nodes against {small} in \
             one of {}",
            nodes(LARGE),
            nodes(SMALL),
        );
    }
}

/// The shapes of what stands in a scene are laid for the viewport to draw once they come in sight, and
/// not again as the view moves with the same of them in sight, nor drawn over its picture by the frame.
#[test]
fn moving_the_view_lays_the_shapes_of_what_is_in_sight_no_more_than_once() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let planks = (0..100).map(|nth| {
        json!({
            "type": "thing",
            "prop": path("prop", "plank"),
            "at": { "x": 40.0 + f64::from(nth % 10), "y": 40.0 + f64::from(nth / 10) },
        })
    });
    let game = Game::new()
        .area(support::AREA, &Map::open(80, 80), planks.collect())
        .hero(support::AREA, 1.0, 1.0)
        .prop("plank", box_footprint(0.4, 0.4))
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let around = Rect::new(Pos::new(38.0, 38.0), Size::new(13.0, 13.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let view = view_key(&area());
    editor.views.area.view_mut(&view).camera.frame(around);
    let shapes = |editor: &Editor| editor.views.area.view(&view).outlines.shapes();
    let marked = |shapes: &GroundLines| {
        let at = |nth: i32| -> Pos<Meters> {
            Pos::new(40.0 + f64::from(nth % 10), 40.0 + f64::from(nth / 10))
        };
        (0..100).all(|nth| {
            (shapes.runs.iter()).any(|line| {
                let ground = line.points.iter().map(|point| Pos::new(point.x, point.z));
                Rect::from_points(ground).contains(at(nth))
            })
        })
    };
    support::come(&editor.work.clone(), "every plank's shape", || {
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        marked(&shapes(&editor)).then_some(())
    });
    let laid = shapes(&editor).revision;
    for step in 1..5 {
        let beside = around.translate(Offset::new(f64::from(step) * 0.2, 0.0));
        editor.views.area.view_mut(&view).camera.frame(beside);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        assert_eq!(shapes(&editor).revision, laid, "after {step} moves");
    }
}

/// Each edit of a chain has the same made again, looked for and compared in the area and in the map of
/// its scene, whether the area holds a thousand modules or many times as many away from what it edits.
#[test]
fn an_edit_has_as_much_made_again_in_a_large_area_as_in_a_small_one() {
    let [small, large] = AWAY.map(edits_cost);
    for ((what, small), (_, large)) in small.into_iter().zip(large) {
        assert_eq!(large, small, "{what}");
    }
}

/// What an act leaves alone stays shared with the scene as it was, so making it takes no more memory for
/// the many folders of a large scene.
#[test]
fn an_act_on_a_thing_copies_nothing_of_the_folders_beside_it() {
    let [small, large] = AWAY.map(acts_take);
    for ((what, small), (_, large)) in small.into_iter().zip(large) {
        assert!(
            large <= small + 40_000,
            "{what} takes {large} bytes beside {} things against {small} beside {}",
            AWAY[1],
            AWAY[0],
        );
    }
}

/// How many bytes making each act takes on the frame, beside `away` things in folders.
fn acts_take(away: usize) -> Vec<(&'static str, usize)> {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(beside(away), &scratch);
    support::shown(&mut editor, &area());
    let doubled = |scene: &mut SceneEdit| {
        nodes::restructure(scene, |tree| {
            tree.duplicate(&["/1".to_owned()], Clone::clone)
        });
    };
    let deleted = |scene: &mut SceneEdit| {
        nodes::restructure(scene, |tree| tree.remove(&["/1".to_owned()]));
    };
    let acts: [(&str, Edit); 3] = [
        ("the first act", &doubled),
        ("a thing doubled", &doubled),
        ("a thing deleted", &deleted),
    ];
    let take = |(what, act): (&'static str, Edit)| {
        let taken = bytes(|| {
            let made = nodes::change_scene(&mut editor, &area(), |scene| {
                act(scene);
                Some(what.to_owned())
            });
            assert!(made, "{what}: {}", support::told(&editor));
        });
        support::shown(&mut editor, &area());
        (what, taken)
    };
    // What the first act of all reads for those after it is no part of what an act takes.
    acts.into_iter().map(take).skip(1).collect()
}

/// How many modules lie away from those edited, in the small area and in the large one.
const AWAY: [usize; 2] = [1_000, 5_000];

/// What a kind had made again, found, compared and changed by an edit.
type Cost = BTreeMap<&'static str, [usize; 4]>;

type Edit<'e> = &'e dyn Fn(&mut SceneEdit);

/// What each edit of the chain costs an area of `away` modules besides those edited.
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

/// A folder and a thing to edit, with `away` things in folders of fifty where nothing of those reaches.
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

/// How many more times the main thread allocates in a frame of a scene of `GROUPS` groups of
/// `per_group` modules each than in a frame where nothing is selected and the pointer rests: with
/// a module selected, and with the pointer moving over the stage, the most of a few frames each.
struct Costs {
    selected: usize,
    hovering: usize,
}

fn costs(per_group: usize) -> Costs {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = Game::new()
        .area(support::AREA, &Map::open(SIDE, SIDE), scene(per_group))
        .hero(support::AREA, 1.0, 1.0)
        .prop("plank", box_footprint(0.4, 0.4))
        .npc("wren", 10.0, json!({}))
        .file("audio/wind.wav", testkit::wav())
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        allocations(|| {
            frames.run(events, |ui| editor::views::area::show(editor, ui, &area()));
        })
    };
    let rest = egui::pos2(1590.0, 890.0);
    support::shown(&mut editor, &area());
    let still = |editor: &mut Editor,
                 frame: &mut dyn FnMut(&mut Editor, Vec<egui::Event>) -> usize| {
        (0..4)
            .map(|_| frame(editor, vec![egui::Event::PointerMoved(rest)]))
            .skip(1)
            .min()
            .unwrap_or_default()
    };
    let resting = still(&mut editor, &mut frame);
    editor.select_nodes(&area(), vec![format!("/{GROUPS}")]);
    let selected = (0..4)
        .map(|_| frame(&mut editor, vec![egui::Event::PointerMoved(rest)]))
        .skip(1)
        .max()
        .unwrap_or_default();
    editor.select(RowSelection::default());
    let resting_again = still(&mut editor, &mut frame);
    let hovering = (0..12)
        .map(|step| {
            let at = egui::pos2(640.0 + step as f32 * 30.0, 380.0 + step as f32 * 10.0);
            frame(&mut editor, vec![egui::Event::PointerMoved(at)])
        })
        .skip(1)
        .max()
        .unwrap_or_default();
    Costs {
        selected: selected.saturating_sub(resting),
        hovering: hovering.saturating_sub(resting_again),
    }
}

/// The top-level groups of every scene, each holding things and sounding places among its props, and
/// the first a resident; the well, a thing, follows them.
const GROUPS: usize = 20;
/// How many modules each group of the small scene and of the large one holds: the large one
/// enough that a frame walking or copying it would allocate past the margin allowed.
const SMALL: usize = 5;
const LARGE: usize = 250;
/// The side of the area, in metres.
const SIDE: usize = 1280;

/// How many nodes the scene of `per_group` modules a group holds.
fn nodes(per_group: usize) -> usize {
    GROUPS * (per_group + 1) + 1
}

fn scene(per_group: usize) -> Value {
    let place = |index: usize, off: f32| {
        json!({
            "x": 2.0 + off + (index * 7 % (SIDE - 4)) as f32,
            "y": 2.0 + off + (index * 13 % (SIDE - 4)) as f32,
        })
    };
    let at = |index: usize| place(index, 0.0);
    let between = |index: usize| place(index, 0.5);
    let module = |index: usize| match index % 50 {
        _ if index == 0 => {
            json!({ "type": "life", "who": [{ "what": path("npc", "wren") }], "at": between(index) })
        }
        1 => json!({
            "type": "thing",
            "name": format!("post-{index}"),
            "at": { "x": between(index)["x"], "y": between(index)["y"] }, "use": {},
        }),
        2 => {
            let corner = |east: f32, south: f32| {
                json!({
                    "x": 2.0 + east + (index * 7 % (SIDE - 4)) as f32,
                    "y": 2.0 + south + (index * 13 % (SIDE - 4)) as f32,
                })
            };
            json!({
                "type": "place",
                "outlines": [[corner(0.0, 0.0), corner(4.0, 0.0), corner(4.0, 4.0), corner(0.0, 4.0)]],
                "sounds": [{ "sound": "audio/wind.wav", "reach": 2.0, "layer": "music" }],
            })
        }
        _ => json!({ "type": "thing", "prop": path("prop", "plank"), "at": at(index) }),
    };
    let named = |index: usize| {
        let mut node = module(index);
        if index.is_multiple_of(4) {
            node["name"] = json!(format!("plank {index}"));
        }
        node
    };
    let groups = (0..GROUPS).map(|group| {
        json!({
            "type": "group",
            "name": format!("quarter {group}"),
            "children": (0..per_group)
                .map(|index| named(group * per_group + index))
                .collect::<Vec<_>>(),
        })
    });
    let well = json!({
        "type": "thing",
        "name": "well",
        "at": { "x": 1.5, "y": 1.5 }, "use": {},
    });
    Value::Array(groups.chain([well]).collect())
}

/// How many times `run` allocates on this thread.
fn allocations(run: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.with(Cell::get);
    run();
    ALLOCATIONS.with(Cell::get) - before
}

/// How many bytes `run` allocates on this thread.
fn bytes(run: impl FnOnce()) -> usize {
    let before = BYTES.with(Cell::get);
    run();
    BYTES.with(Cell::get) - before
}

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

/// The system's allocator, counting each thread's allocations and their bytes.
struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

// SAFETY: every call goes to the system allocator as it came; counting touches only a
// thread-local cell, which allocates nothing and is gone with its thread.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller's layout, passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: a pointer this allocator gave out with this layout, passed on unchanged.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        // SAFETY: a pointer this allocator gave out with this layout, passed on unchanged.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn count(size: usize) {
    let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + size));
    let _ = ALLOCATIONS.try_with(|allocations| allocations.set(allocations.get() + 1));
}
