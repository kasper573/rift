//! What an act on one thing does to the scenes that name it: each thing there that names it is changed
//! where it stands, and nothing else of the scene.

use editor::app::Editor;
use editor::deletion;
use editor::project::Project;
use editor::rows;
use editor::views::area::scene_tree;
use engine::core::content::RULES_FILE;
use engine::systems::area::scene::scene_file;
use engine::systems::probe::EditorSaved;
use serde_json::{Value, json};
use testkit::{Game, chain, path, said, told};

use crate::page::Page;
use crate::support::{self, area};

/// Whatever an act has things of a scene name otherwise, its file ends as it would with each changed in
/// it by hand and the whole written by the game. The act is one step, taken back and made again to the
/// byte, and is told as saved only once the file holds it.
#[test]
fn an_act_on_what_a_scene_names_changes_that_alone_in_its_file() {
    let (wolf, plank) = (path("npc", "wolf"), path("prop", "plank"));
    let (board, fire) = (
        path("prop", "board"),
        format!("{RULES_FILE}/damage_types/fire"),
    );
    let named = |from: &str, to: &str| {
        let (from, to) = (from.to_owned(), to.to_owned());
        move |scene: &str| scene.replace(&from, &to)
    };
    type Act<'a> = Box<dyn Fn(&mut Editor) + 'a>;
    type Hand<'a> = Box<dyn Fn(&str) -> String + 'a>;
    let acts: [(&str, Act, Hand); 9] = [
        (
            "a creature renamed",
            Box::new(|editor| {
                let to = rows::rename(editor, &wolf, "Warg").expect("renamed");
                assert_eq!(to, path("npc", "warg"));
            }),
            Box::new(named(&wolf, &path("npc", "warg"))),
        ),
        (
            "a prop moved",
            Box::new(|editor| {
                rows::move_into(editor, std::slice::from_ref(&plank), "wood").expect("moved")
            }),
            Box::new(named(&plank, &format!("wood/{plank}"))),
        ),
        (
            "a prop deleted",
            Box::new(|editor| deleted(editor, &plank)),
            Box::new(|scene| {
                changed(scene, |nodes| {
                    entries(&mut nodes[1]["children"]).remove(0);
                    (nodes[2].as_object_mut().expect("the sign")).remove("prop");
                })
            }),
        ),
        (
            "a creature deleted",
            Box::new(|editor| deleted(editor, &wolf)),
            Box::new(|scene| {
                changed(scene, |nodes| {
                    entries(&mut nodes[1]["children"][1]["who"]).remove(0);
                    entries(nodes).remove(0);
                })
            }),
        ),
        (
            "a prop deleted for another",
            Box::new(|editor| {
                deleted(editor, &plank);
                let told = editor.messages.newest().cloned().expect("what it left");
                deletion::use_another(editor, &told.deletion.expect("what went"), &board);
            }),
            Box::new(named(&plank, &board)),
        ),
        (
            "a row of the rules deleted for another",
            Box::new(|editor| {
                deleted(editor, &fire);
                let told = editor.messages.newest().cloned().expect("what it left");
                let frost = format!("{RULES_FILE}/damage_types/frost");
                deletion::use_another(editor, &told.deletion.expect("what went"), &frost);
            }),
            Box::new(named("\"fire\"", "\"frost\"")),
        ),
        (
            "a place renamed",
            Box::new(|editor| {
                let snapshot = support::shown(editor, &area());
                scene_tree::rename(editor, &snapshot, "/3", "Pearlmere");
            }),
            Box::new(named("Stillquay", "Pearlmere")),
        ),
        (
            "what an effect lets others set renamed",
            Box::new(|editor| {
                let mut page = Page::of(editor, "effect", "spark");
                let glow = page.drawn.at("glow");
                page.type_at(editor, glow, "shine");
            }),
            Box::new(named("\"glow\"", "\"shine\"")),
        ),
        (
            "what a routine asks for renamed",
            Box::new(|editor| {
                let mut page = Page::of(editor, "routine", "mends");
                let size = page.drawn.rect("size").expect("the box of its name");
                page.type_at(editor, size.center(), "much");
            }),
            Box::new(named("\"size\"", "\"much\"")),
        ),
    ];
    for (what, act, by_hand) in &acts {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(square(), &scratch);
        let before = scene(&mut editor);

        act(&mut editor);
        let project = editor.project.as_ref().expect("a project");
        let on_disk =
            || std::fs::read_to_string(scratch.path().join("game").join(scene_file(&area())));
        let told_saved = project.saved() == EditorSaved::Saved;
        let was_on_disk = on_disk().expect("its scene");
        support::judged(&mut editor);

        assert_eq!(support::refused(&mut editor), None, "{what}");
        let after = scene(&mut editor);
        let read = |scene: &str| serde_json::from_str::<Value>(scene).expect("json");
        assert_ne!(after, before, "{what}");
        assert!(
            !told_saved || was_on_disk == after,
            "{what}: told as saved before it is"
        );
        assert_eq!(read(&after), read(&by_hand(&before)), "{what}");
        if support::settled(&mut editor).gaps.is_empty() {
            support::written_as_the_game_writes_it(&mut editor, what);
        }
        let project = support::written(&mut editor);
        assert_eq!(project.history.applied(), 1, "{what}");
        assert_eq!(project.saved(), EditorSaved::Saved, "{what}");
        assert_eq!(on_disk().expect("its scene"), after, "{what}");

        let project = editor.project.as_mut().expect("a project");
        project.jump(0).expect("undone");
        assert_eq!(scene(&mut editor), before, "{what}, undone");
        let project = editor.project.as_mut().expect("a project");
        project.jump(1).expect("done again");
        assert_eq!(scene(&mut editor), after, "{what}, done again");
        support::written(&mut editor);
        let mut opened = support::reopen(&scratch);
        assert!(
            opened.project.as_ref().is_some_and(Project::loads),
            "{what}"
        );
        assert_eq!(scene(&mut opened), after, "{what}, opened again");
    }
}

/// A square where a wolf lies in wait and others roam a yard with a fox, by a plank a cap looks like; a
/// plank is a sign that shows a spark, burns and mends whoever reads it, and a notice tells them where
/// they are.
fn square() -> Game {
    let at = |x: f32, y: f32| json!({ "x": x, "y": y });
    let lives = |names: &[&str]| {
        let who = names
            .iter()
            .map(|name| json!({ "what": path("npc", name) }));
        who.collect::<Vec<Value>>()
    };
    let mut part = chain(
        json!({ "when_run": {} }),
        json!([{ "wait": { "seconds": told("size") } }]),
    );
    part["nodes"]["wait"]["reads"] = json!({ "size": { "when_run": "size" } });
    let shows = json!({ "effect": path("effect", "spark"), "params": { "glow": 2.0 } });
    let does = chain(
        json!({ "when_used": {} }),
        json!([
            { "show": { "play": shows, "at": told("user") } },
            { "damage": { "type": path("damage_types", "fire"), "amount": 1.0, "who": told("user") } },
            { "run": { "routine": path("routine", "mends"), "part": "when_run", "with": { "size": 5 } } },
        ]),
    );
    let tells = chain(
        json!({ "when_used": {} }),
        json!([said("You stand at <ref>start.area/Stillquay</ref>.")]),
    );
    let damage = |name: &str| json!({ "name": name, "icon": "icons/hero.png" });
    support::game()
        .npc("wolf", 8.0, json!({}))
        .npc("fox", 8.0, json!({}))
        .prop("plank", json!([]))
        .prop("board", json!([]))
        .item("cap", json!({ "category": "material", "look": path("prop", "plank") }))
        .vfx("spark")
        .edit("effect", "spark", |spark| spark["params"] = json!({ "glow": 1.0 }))
        .routine("mends", json!({ "asks": { "size": {} }, "script": part }))
        .row("damage_types", "fire", damage("Fire"))
        .row("damage_types", "frost", damage("Frost"))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([
                { "type": "life", "who": lives(&["wolf"]), "at": at(6.0, 6.0) },
                { "type": "group", "name": "yard", "children": [
                    { "type": "thing", "prop": path("prop", "plank"), "at": at(5.0, 5.0) },
                    { "type": "life", "who": lives(&["wolf", "fox"]), "outline": [at(5.0, 3.0), at(7.0, 3.0), at(7.0, 5.0)], "count": 2 },
                ] },
                { "type": "thing", "name": "sign", "prop": path("prop", "plank"), "at": at(3.0, 3.0), "use": {}, "script": does },
                { "type": "place", "name": "Stillquay", "shows_name": "dot", "outlines": [testkit::box_border([1.0, 1.0, 2.0, 2.0])] },
                { "type": "thing", "name": "notice", "at": at(4.0, 2.0), "use": {}, "script": tells },
            ]);
        })
}

fn deleted(editor: &mut Editor, at: &str) {
    deletion::delete(editor, vec![at.to_owned()]);
    support::judged(editor);
}

fn scene(editor: &mut Editor) -> String {
    let bytes = support::files(editor).get(&scene_file(&area()));
    String::from_utf8(bytes.expect("the scene").to_vec()).expect("text")
}

/// `scene` with its nodes changed by `change`.
fn changed(scene: &str, change: impl FnOnce(&mut Value)) -> String {
    let mut nodes = serde_json::from_str(scene).expect("json");
    change(&mut nodes);
    nodes.to_string()
}

fn entries(list: &mut Value) -> &mut Vec<Value> {
    list.as_array_mut().expect("a list")
}
