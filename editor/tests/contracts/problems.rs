use std::collections::BTreeMap;

use editor::app::Editor;
use editor::findings::{self, Finding, Mend};
use editor::modal::ModalDialog;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, RowSelection};
use editor::tabs::{EditorPage, page_in_front};
use editor::templates;
use editor::views::area::view_key;
use engine::core::content::{ContentScope, default_file};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::scene::scene_file;
use serde_json::{Value, json};
use testkit::{Game, Map, path};
use ui::egui::{Key, Modifiers, PointerButton};
use ui::field::FieldState;

use crate::page::Page;
use crate::support::{self, Window, of_table};

fn camp() -> Game {
    support::game()
        .prop("plank", testkit::box_footprint(1.0, 1.0))
        .npc("orc", 10.0, json!([]))
        .npc("goblin", 8.0, json!([]))
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 2.0, "y": 2.0 } }),
            );
        })
}

/// An area is told as one nobody can reach only while nothing in the game takes a player there: a
/// door is one way, and so is whatever else sends them, into a copy of their party's own too,
/// which they may always leave again.
#[test]
fn an_area_is_out_of_reach_only_while_nothing_in_the_game_leads_there() {
    let place = |area: &str| json!({ "area": path("area", area), "x": 4.0, "y": 4.0 });
    let warp = |area: &str| json!({ "type": "warp", "to": place(area) });
    let copy = json!({
        "type": "enter_instance", "to": place("vault"), "rewards": {},
        "return_to": place(support::AREA),
    });
    let private = json!({
        "players": [1, 2], "price": [{ "item": path("item", "coin") }], "cooldown": 60.0,
        "goals": [{ "task": { "task": "endure", "label": "Endure" } }],
        "says": { "empty": "Shut", "wrong": "Not that", "right": "Open" },
        "empties_after": 300.0, "closes_after": 30.0,
    });
    let unreached = Some("nobody can reach vault");
    let one_way = Some("no way back from vault");
    for (case, ferryman_in, steps, private, told) in [
        (
            "nothing leads there",
            support::AREA,
            vec![],
            None,
            unreached,
        ),
        (
            "someone sends there",
            support::AREA,
            vec![warp("vault")],
            None,
            one_way,
        ),
        (
            "someone who stands there sends there",
            "vault",
            vec![warp("vault")],
            None,
            unreached,
        ),
        (
            "someone sends back who stands elsewhere",
            support::AREA,
            vec![warp("vault"), warp(support::AREA)],
            None,
            one_way,
        ),
        (
            "someone lets a party into their own",
            support::AREA,
            vec![copy],
            Some(private),
            None,
        ),
    ] {
        let mut nodes = serde_json::Map::new();
        let last = steps.len();
        for (nth, mut step) in steps.into_iter().enumerate() {
            if nth == 0 {
                let asked = json!({ "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "send_0" });
                nodes.insert("asked".to_owned(), asked);
            }
            if nth + 1 < last {
                step["next"] = json!(format!("send_{}", nth + 1));
            }
            nodes.insert(format!("send_{nth}"), step);
        }
        let runs = if nodes.is_empty() {
            json!([])
        } else {
            json!([{ "type": "script", "script": path("script", "ferry") }])
        };
        let mut game = support::game()
            .resource("coin", 20)
            .area("vault", &Map::open(8, 8), json!([]))
            .npc("ferryman", 10.0, runs)
            .edit_scene(ferryman_in, |scene| {
                scene.as_array_mut().expect("a scene").push(
                    json!({ "type": "life", "who": [{ "what": path("npc", "ferryman") }], "at": { "x": 2.0, "y": 2.0 } }),
                );
            });
        if !nodes.is_empty() {
            game = game.script("ferry", "npc", Value::Object(nodes));
        }
        if let Some(private) = private {
            game = game.edit("area", "vault", |vault| vault["private"] = private);
        }
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game, &scratch);
        let project = support::settled(&mut editor);
        let hints: Vec<String> = (project.hints.iter())
            .map(|hint| hint.problem.found.clone())
            .collect();
        let said = |words: &str| hints.iter().any(|hint| hint.contains(words));
        match told {
            Some(words) => assert!(said(words), "{case}: {hints:?}"),
            None => assert!(hints.is_empty(), "{case}: {hints:?}"),
        }
        assert_eq!(
            said("nobody can reach"),
            told == unreached,
            "{case}: {hints:?}"
        );
    }
}

fn bytes_of(editor: &mut Editor) -> BTreeMap<String, Vec<u8>> {
    let files = support::files(editor);
    files
        .paths()
        .filter_map(|file| Some((file.clone(), files.get(file)?.to_vec())))
        .collect()
}

/// The files that hold something else than they did in `before`.
fn changed(editor: &mut Editor, before: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let now = bytes_of(editor);
    let mut changed: Vec<String> = now
        .iter()
        .filter(|(file, bytes)| before.get(*file) != Some(bytes))
        .map(|(file, _)| file.clone())
        .collect();
    changed.extend(
        before
            .keys()
            .filter(|file| !now.contains_key(*file))
            .cloned(),
    );
    changed
}

/// Writes `file` as another program would, and has the editor see it.
fn write_outside(editor: &mut Editor, file: &str, bytes: &[u8]) {
    let project = editor.project.as_mut().expect("a project");
    std::fs::write(project.root.join(file), bytes).expect("written");
    project.outside_changes(FolderChange::Files(vec![file.to_owned()]));
}

/// The one thing that stops the game open in `editor`.
fn only(editor: &mut Editor) -> Finding {
    support::files(editor);
    let mut stopping = findings::stopping(editor);
    assert_eq!(stopping.len(), 1, "{stopping:?}");
    stopping.remove(0)
}

fn press(editor: &mut Editor, finding: &Finding) {
    findings::mend(editor, finding.mend.as_ref().expect("a button"));
    editor.finish_busy();
}

fn whole(editor: &mut Editor) {
    support::settled(editor);
    let left = findings::stopping(editor);
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_file_that_stopped_reading_is_put_back_as_it_last_read() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let before = bytes_of(&mut editor);
    let orc = path("npc", "orc");
    write_outside(
        &mut editor,
        &orc,
        b"{\n  \"name\": \"orc\"\n  \"leash\": 1\n}",
    );

    let finding = only(&mut editor);
    assert_eq!(
        finding.said, "can't be read: a comma is missing in line 2",
        "{finding:?}"
    );
    let page = Page::of(&mut editor, "npc", "orc");
    for said in [
        format!("{}.", finding.sentence()).as_str(),
        "Put back the last good one",
    ] {
        assert!(
            page.drawn.rect(said).is_some(),
            "its page says {said}: {:?}",
            page.drawn
        );
    }
    press(&mut editor, &finding);

    assert_eq!(changed(&mut editor, &before), [""; 0]);
    whole(&mut editor);
}

#[test]
fn a_name_that_leads_nowhere_is_pointed_at_what_is_picked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().edit_scene(support::AREA, |scene| {
        let nodes = scene.as_array_mut().expect("a scene");
        nodes.last_mut().expect("the orc")["who"] = json!([{ "what": path("npc", "ghost") }]);
    });
    let mut editor = support::open_as_is(game, &scratch);
    let before = bytes_of(&mut editor);

    let finding = only(&mut editor);
    assert_eq!(
        finding.said, "names the creature ghost, which isn't there",
        "{finding:?}"
    );
    press(&mut editor, &finding);
    let Some(ModalDialog::PickRow(picker)) = editor.dialogs.pop() else {
        panic!("it asks what to name instead");
    };
    assert!(picker.options.contains(&path("npc", "goblin")));
    let Some(Mend::PointTo { thing, missing }) = &finding.mend else {
        panic!("{finding:?}");
    };
    findings::point_to(&mut editor, thing, missing, &path("npc", "goblin")).expect("pointed");

    let scene = format!("{}/scene.json", support::area());
    assert_eq!(changed(&mut editor, &before), [scene]);
    assert_eq!(support::residents(&mut editor), [path("npc", "goblin")]);
    whole(&mut editor);
}

#[test]
fn what_names_a_file_moved_outside_the_editor_is_pointed_there() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let root = editor.project.as_ref().expect("a project").root.clone();
    let (orc, moved) = (path("npc", "orc"), format!("wilds/{}", path("npc", "orc")));
    std::fs::create_dir_all(root.join("wilds")).expect("a folder");
    std::fs::rename(root.join(&orc), root.join(&moved)).expect("moved by hand");
    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![orc, moved.clone()]));

    let finding = only(&mut editor);
    assert_eq!(finding.mend, Some(Mend::PointThere));
    press(&mut editor, &finding);

    assert_eq!(support::residents(&mut editor), [moved]);
    whole(&mut editor);
}

/// The starter's value is taken one way, from the line of the problems and from beside the field
/// on the default's page: the value that lacks alone, whatever else the starter's states that the
/// game's default doesn't.
#[test]
fn a_default_takes_the_starters_value_for_what_it_lacks_and_keeps_all_it_says() {
    type Act = fn(&mut Editor, &Finding);
    let file = default_file("npc");
    let from_the_line: Act = |editor, finding| press(editor, finding);
    let from_beside_the_field: Act = |editor, _| {
        let mut page = Page::at(editor, "npc", vec![default_file("npc")]);
        page.take_offer(editor, "/leash");
        editor.finish_busy();
    };
    for act in [from_the_line, from_beside_the_field] {
        let starters = templates::starters_default("npc").expect("the starter's");
        let mut own: Value = serde_json::from_slice(starters).expect("json");
        let fields = own.as_object_mut().expect("fields");
        let leash = fields.shift_remove("leash").expect("the starter says it");
        fields.insert("attitude".to_owned(), json!("hostile"));
        let stats = own["stats"].as_object_mut().expect("the starter's stats");
        stats
            .shift_remove("crafting_speed")
            .expect("a stat the starter's states and no creature needs");
        let scratch = tempfile::tempdir().expect("scratch");
        let game = camp().file(&file, serde_json::to_vec_pretty(&own).expect("json"));
        let mut editor = support::open_as_is(game, &scratch);
        let before = bytes_of(&mut editor);

        let finding = only(&mut editor);
        assert_eq!(
            (finding.name.as_str(), &finding.fields[..]),
            ("Every creature", &["leash".to_owned()][..])
        );
        act(&mut editor, &finding);

        assert_eq!(changed(&mut editor, &before), std::slice::from_ref(&file));
        own["leash"] = leash;
        let taken = support::files(&mut editor)
            .json(&file)
            .expect("the default");
        assert_eq!(*taken, own);
        let told = editor.messages.newest().map(|told| told.text.as_str());
        assert_eq!(told, Some("Every creature takes the starter's leash now"));
        whole(&mut editor);
    }
}

#[test]
fn a_row_of_the_rules_lacking_a_value_is_told_by_its_name_and_the_rest_loads_without_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let kind = |name: &str| json!({ "name": name, "icon": "icons/ember.png" });
    let blade = json!({
        "name": "Blade", "held": "hand", "stance": path("stances", "blade"),
        "damage_type": path("damage_types", "ember"), "sounds": "hushed",
    });
    let hush = path("sound", "hush");
    let game = camp()
        .sfx("hush")
        .stance("blade", "main_hand")
        .asset("icons/ember.png", testkit::png(2, 2))
        .row("damage_types", "frost", kind("Frost"))
        .row("damage_types", "ember", json!({ "name": "Ember" }))
        .row(
            "sounds",
            "hushed",
            json!({ "pick_up": hush, "trade": hush, "drop": hush }),
        )
        .row("categories", "blade", blade);
    let mut editor = support::open_as_is(game, &scratch);

    let finding = only(&mut editor);
    assert_eq!(finding.sentence(), "Ember needs an icon");
    let project = editor.project.as_ref().expect("a project");
    let loaded = project.content.as_ref().expect("the rest loads");
    let words = |table: &str| {
        let scope = ContentScope::of(loaded);
        let names = scope.files_named(table).expect("the table");
        names.paths().to_vec()
    };
    let kinds = words("damage_types");
    assert!(
        kinds.contains(&"frost".to_owned()) && !kinds.contains(&"ember".to_owned()),
        "{kinds:?}"
    );
    assert!(
        words("categories").contains(&"blade".to_owned()),
        "what names it goes without it alone"
    );

    findings::go_to(&mut editor, &finding);
    assert_eq!(page_in_front(&editor), Some(of_table("damage_types")));
}

#[test]
fn a_value_the_rest_of_the_game_asks_of_a_thing_is_marked_needed_where_its_line_leads() {
    let scratch = tempfile::tempdir().expect("scratch");
    let strike = path("skill", "strike");
    let power = json!({ "type": "skill_stat", "skill": strike, "stat": "power" });
    let strikes = json!({
        "used": { "type": "on", "event": "used", "next": "hit" },
        "hit": { "type": "damage", "who": { "type": "skill_targets" }, "by": power },
    });
    let game = support::game()
        .sword()
        .script("strike", "skill", strikes)
        .edit("skill", "strike", |strike| {
            strike.as_object_mut().expect("fields").remove("power");
        });
    let mut editor = support::open_as_is(game, &scratch);

    let finding = only(&mut editor);
    assert_eq!(finding.sentence(), "Strike needs a power");
    findings::go_to(&mut editor, &finding);
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(strike)
    );
    let mut page = Page::of(&mut editor, "skill", "strike");
    let power = |page: &Page| page.field("/power/0").stands.state() == FieldState::Needed;
    assert!(power(&page), "the box its line leads to is marked");
    let needs = page.needs.clone().unwrap_or_default();
    assert!(needs.contains("a power"), "{needs}");

    page.type_in(&mut editor, "/power/0", "2");
    whole(&mut editor);
    page.settle(&mut editor);
    assert!(!power(&page) && page.needs.is_none());
}

#[test]
fn what_no_player_comes_to_stops_the_game_and_is_mended_where_it_appears() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hunt = path("quest", "hunt");
    let talk = json!({
        "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "offer" },
        "offer": { "type": "offer_quest", "quest": hunt, "accepted": "hand" },
        "hand": { "type": "turn_in", "quest": hunt },
    });
    let quest = |title: &str| {
        json!({ "title": title, "blurb": "Thin them out.", "modules": [
            { "type": "task", "task": "thinned", "label": "Thin them out" },
            { "type": "hand_over", "text": "Well done." },
        ] })
    };
    let game = support::game()
        .quest("errand", quest("Errand"))
        .quest("hunt", quest("The Hunt"))
        .script("smith_talk", "npc", talk)
        .npc(
            "smith",
            8.0,
            json!([{ "type": "script", "script": path("script", "smith_talk") }]),
        )
        .edit("npc", "smith", |smith| smith["name"] = json!("Smith"));
    let mut editor = support::open_as_is(game, &scratch);

    support::files(&mut editor);
    let said = |editor: &mut Editor| -> Vec<(String, String)> {
        let stopping = findings::stopping(editor);
        let said = stopping.iter();
        said.map(|found| (found.name.clone(), found.under_its_name()))
            .collect()
    };
    let unoffered = (
        "Errand".to_owned(),
        "Nobody offers this quest, and nobody takes it back.".to_owned(),
    );
    let nowhere = "Smith offers it and lives nowhere, and Smith takes it back and lives nowhere.";
    assert_eq!(
        said(&mut editor),
        [
            unoffered.clone(),
            ("The Hunt".to_owned(), nowhere.to_owned())
        ]
    );
    let errand = findings::stopping(&mut editor).remove(0);
    assert_eq!(
        errand.sentence(),
        "Nobody offers Errand, and nobody takes it back"
    );

    findings::go_to(&mut editor, &errand);
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(path("quest", "errand"))
    );
    let page = Page::of(&mut editor, "quest", "errand");
    let (_, marked) = editor.form.landing.marked().expect("a place");
    assert!(
        marked.is_some(),
        "the page comes to where the quest appears"
    );
    assert_eq!(
        page.needs, None,
        "the line under its name is for what it lacks itself"
    );

    let scene = format!("{}/scene.json", support::area());
    let lives = json!([{ "type": "life", "who": [{ "what": path("npc", "smith") }], "at": { "x": 4.0, "y": 4.0 } }]);
    write_outside(
        &mut editor,
        &scene,
        &serde_json::to_vec(&lives).expect("json"),
    );
    support::files(&mut editor);
    assert_eq!(
        said(&mut editor),
        [unoffered],
        "who offers it lives somewhere"
    );
}

#[test]
fn the_state_of_the_game_counts_things_and_leads_to_what_is_wrong_with_each() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "No problems"), "{drawn:?}");

    let puff = path("effect", "puff");
    write_outside(&mut editor, &puff, br#"{ "lasts": 1.0, "layers": [] }"#);
    support::files(&mut editor);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "1 to look at"), "{drawn:?}");
    let hints = findings::to_look_at(&mut editor);
    let hinted: Vec<(&str, &str)> = hints
        .iter()
        .map(|hint| (hint.thing.as_str(), hint.said.as_str()))
        .collect();
    assert_eq!(
        hinted,
        [(puff.as_str(), "has no layers, so it draws nothing")],
        "what the loader warns of stops nothing and is to look at"
    );

    let scene = scene_file(&support::area());
    let mut stands = support::files(&mut editor).json_owned(&scene);
    let nodes = stands.as_mut().and_then(Value::as_array_mut);
    nodes.expect("a scene").extend([
        json!({ "type": "thing", "prop": path("prop", "plank"), "at": { "x": 5.0, "y": 6.0 } }),
        json!({ "type": "life", "who": [{ "what": path("npc", "goblin") }], "at": { "x": 5.0, "y": 6.0 } }),
    ]);
    let mut edit = ContentEdit::new("Stand a goblin in a plank");
    edit.write(
        scene,
        stands.expect("a scene").to_string().into_bytes().into(),
    );
    assert!(editor.apply(edit));
    support::settled(&mut editor);
    editor.tell_of_load();
    let area = editor.name_of(&support::area());
    let goblin = RowSelection::parts("area", &support::area(), vec!["/2".to_owned()]);
    for list in ["Show", "2 to look at"] {
        window.click(&mut editor, list);
        let told = window.told(&mut editor);
        let places = told.line.iter().flat_map(|line| &line.places);
        let places = places.map(|place| (&place.name, place.rect));
        let problems = told.problems.iter().map(|found| (&found.name, found.rect));
        let mut rows = places.chain(problems);
        let (_, row) = rows.find(|(name, _)| **name == area).expect("its row");
        window.click_at(&mut editor, row.center(), PointerButton::Primary);
        assert_eq!(
            page_in_front(&editor).and_then(|page| page.file()),
            Some(support::area()),
            "{list}"
        );
        assert_eq!(editor.selection, goblin, "{list}: what stands wrong there");
        let camera = &mut editor
            .views
            .area
            .view_mut(&view_key(&support::area()))
            .camera;
        assert_eq!(camera.target, Pos::new(5.0, 6.0), "{list}: in sight");
        assert!(
            camera.distance < Meters(100.0),
            "{list}: near enough to see"
        );
        (camera.target, camera.distance) = (Pos::new(0.0, 0.0), Meters(100_000.0));
        editor.selection = RowSelection::default();
    }
    editor.close_message();
    editor.undo();
    support::settled(&mut editor);

    let orc = path("npc", "orc");
    let lacking = json!({ "name": "Orc" });
    write_outside(
        &mut editor,
        &orc,
        &serde_json::to_vec(&lacking).expect("json"),
    );
    support::files(&mut editor);
    window.press(&mut editor, Key::F5, Modifiers::NONE);
    let told = editor.messages.newest().expect("why play doesn't start");
    assert!(
        told.alarming && told.text.contains("Orc needs"),
        "{}",
        told.text
    );
    editor.close_message();

    window.click(&mut editor, "Stops the game: 1");
    assert_eq!(page_in_front(&editor), Some(EditorPage::Problems));
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(
        drawn.any(|text| text == "The game starts when these are fixed. Everything opens and edits."),
        "{drawn:?}"
    );
    window.click(&mut editor, "Orc");
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(orc)
    );
}
