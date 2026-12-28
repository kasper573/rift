use std::collections::BTreeMap;

use editor::app::Editor;
use editor::findings::{self, Finding, Mend};
use editor::modal::ModalDialog;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, RowSelection};
use editor::tabs::{EditorPage, page_in_front};
use editor::views::area::view_key;
use engine::core::content::{ContentScope, ErrorPlace, RULES_FILE, default_file, fields_file};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::scene::scene_file;
use serde_json::{Value, json};
use testkit::{Game, Map, chain, path, script, told};
use ui::egui::{Key, Modifiers, PointerButton};
use ui::field::FieldState;

use crate::page::Page;
use crate::support::{self, Window, of_table};

fn camp() -> Game {
    support::game()
        .prop("plank", testkit::box_footprint(1.0, 1.0))
        .npc("orc", 10.0, json!({}))
        .npc("goblin", 8.0, json!({}))
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 2.0, "y": 2.0 } }),
            );
        })
}

/// An area is told as one nobody can reach only while nothing in the game takes a player there: a
/// warp is one way, and so is whatever else sends them, into a copy of their party's own too,
/// which they may always leave again.
#[test]
fn an_area_is_out_of_reach_only_while_nothing_in_the_game_leads_there() {
    let place = |area: &str| json!({ "area": path("area", area), "x": 4.0, "y": 4.0 });
    let sends = |area: &str| json!({ "send_to": { "to": place(area), "who": told("player") } });
    let copy = json!({ "enter_instance": {
        "to": place("vault"), "return_to": place(support::AREA), "who": told("player"),
    } });
    let private = json!({
        "players": [1, 2], "price": [{ "item": path("item", "coin") }], "cooldown": 60.0,
        "goals": [{ "task": { "task": "endure", "label": "Endure" } }],
        "says": { "empty": "Shut", "wrong": "Not that", "right": "Open" },
        "empties_after": 300.0, "closes_after": 30.0,
    });
    let unreached = Some("nobody can reach vault");
    let one_way = Some("there is no way back from vault");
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
            vec![sends("vault")],
            None,
            one_way,
        ),
        (
            "someone who stands there sends there",
            "vault",
            vec![sends("vault")],
            None,
            unreached,
        ),
        (
            "someone sends back who stands elsewhere",
            support::AREA,
            vec![sends("vault"), sends(support::AREA)],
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
        let does = if steps.is_empty() {
            json!({})
        } else {
            json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), steps.into()) })
        };
        let mut game = support::game()
            .resource("coin", 20)
            .area("vault", &Map::open(8, 8), json!([]))
            .npc("ferryman", 10.0, does)
            .edit_scene(ferryman_in, |scene| {
                scene.as_array_mut().expect("a scene").push(
                    json!({ "type": "life", "who": [{ "what": path("npc", "ferryman") }], "at": { "x": 2.0, "y": 2.0 } }),
                );
            });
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
    let mut stopping = findings::problems(editor);
    assert_eq!(stopping.len(), 1, "{stopping:?}");
    stopping.remove(0)
}

fn press(editor: &mut Editor, finding: &Finding) {
    findings::mend(editor, finding.mend.as_ref().expect("a button"));
    editor.finish_busy();
}

fn whole(editor: &mut Editor) {
    support::settled(editor);
    let left = findings::problems(editor);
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
        let mut stats = testkit::stats(1.0);
        (stats.as_object_mut().expect("stats"))
            .shift_remove("crafting_speed")
            .expect("a stat no creature needs");
        let mut own = json!({
            "climbs": true,
            "stats": stats,
            "voice": { "pitch": 1.0, "range": 1.0, "pace": 11.0, "volume": 0.2 },
        });
        let scratch = tempfile::tempdir().expect("scratch");
        let game = camp().default_file("npc", own.clone());
        let mut editor = support::open_as_is(game, &scratch);
        let before = bytes_of(&mut editor);

        let finding = only(&mut editor);
        assert_eq!(
            (finding.name.as_str(), &finding.fields[..]),
            ("Every creature", &["leash".to_owned()][..])
        );
        act(&mut editor, &finding);

        assert_eq!(changed(&mut editor, &before), std::slice::from_ref(&file));
        let taken = support::files(&mut editor)
            .json(&file)
            .expect("the default");
        let leash = &taken["leash"];
        assert!(leash.is_number(), "the value it lacked: {taken}");
        own["leash"] = leash.clone();
        assert_eq!(*taken, own, "and that value alone");
        assert_eq!(support::told(&editor), "", "what shows is not told of");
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

    let frost = format!("{RULES_FILE}/damage_types/frost");
    support::delete(&mut editor, vec![frost]);
    let project = editor.project.as_ref().expect("a project");
    let text = project.files.text(RULES_FILE).expect("the rules");
    let [gap] = &*project.gaps else {
        panic!("{:?}", project.gaps);
    };
    let ErrorPlace::Json { line, column, .. } = gap.at else {
        panic!("{gap:?}");
    };
    let told = text.lines().skip(line - 1).take(3).collect::<Vec<_>>();
    assert_eq!(column, told[0].len(), "{told:?}");
    assert!(
        told[1].contains("\"ember\""),
        "it is told where the row stands since: {told:?}"
    );
}

#[test]
fn a_value_the_rest_of_the_game_asks_of_a_thing_is_marked_needed_where_its_line_leads() {
    let scratch = tempfile::tempdir().expect("scratch");
    let strike = path("skill", "strike");
    let power = json!({ "type": "own", "own": "power" });
    let game = support::game().sword().edit("skill", "strike", |strike| {
        strike["script"] = chain(
            json!({ "when_used": {} }),
            json!([
                { "damage": { "type": "none", "amount": power, "who": told("target") } },
            ]),
        );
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
    let needs = page.problems(&mut editor);
    assert!(needs.contains("a power"), "{needs}");

    let asked = page.field("/power/0").rect.center();
    page.type_unwaited(&mut editor, asked, "2");
    let stands = |page: &Page, editor: &mut Editor| {
        let problems = findings::problems(editor).len();
        (power(page), page.has_problems, problems)
    };
    let mended = (false, false, 0);
    assert_eq!(
        stands(&page, &mut editor),
        mended,
        "before the game has loaded"
    );
    whole(&mut editor);
    page.settle(&mut editor);
    assert_eq!(stands(&page, &mut editor), mended);

    let files = support::files(&mut editor).clone();
    let mut edit = ContentEdit::new("Take its icon off");
    edit.update_json(&files, &fields_file(page.key()), |fields| {
        fields.as_object_mut()?.remove("icon").map(drop)
    })
    .expect("strike is there");
    editor.try_apply(edit).expect("it can wait for one");
    page.run(&mut editor, Vec::new());
    assert_eq!(stands(&page, &mut editor), (false, true, 1), "at once");
    editor.undo();
    page.run(&mut editor, Vec::new());
    assert_eq!(stands(&page, &mut editor), mended, "taken back at once");

    editor.undo();
    support::settled(&mut editor);
    page.settle(&mut editor);
    assert_eq!(stands(&page, &mut editor), (true, true, 1));
}

#[test]
fn what_no_player_comes_to_stops_the_game_and_leads_to_its_page() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hunt = path("quest", "hunt");
    let of_the_hunt = json!({ "quest": hunt, "who": told("player") });
    let talk = json!({ "script": script(json!({
        "talk": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "offers" } },
        "offers": { "offer_quest": of_the_hunt, "to": { "accepted": "takes" } },
        "takes": { "hand_in": of_the_hunt },
    })) });
    let quest = |name: &str| {
        json!({
            "name": name, "blurb": "Thin them out.",
            "goals": [{ "task": { "task": "thinned", "label": "Thin them out" } }],
            "hand_over": "Well done.",
        })
    };
    let game = support::game()
        .quest("errand", quest("Errand"))
        .quest("hunt", quest("The Hunt"))
        .npc("smith", 8.0, talk)
        .edit("npc", "smith", |smith| smith["name"] = json!("Smith"));
    let mut editor = support::open_as_is(game, &scratch);

    support::files(&mut editor);
    let said = |editor: &mut Editor| -> Vec<(String, String)> {
        let stopping = findings::problems(editor);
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
    let errand = findings::problems(&mut editor).remove(0);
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
    let there = page.problems(&mut editor);
    assert_eq!(there, unoffered.1, "its page says so too");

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

    let smith = path("npc", "smith");
    let mut edit = ContentEdit::new("Take the offer out");
    let silent = support::files(&mut editor).json_owned(&smith);
    let mut silent = silent.expect("it reads");
    let nodes = &mut silent["script"]["nodes"];
    (nodes.as_object_mut().expect("nodes")).shift_remove("offers");
    nodes["talk"]["to"]["next"] = json!("takes");
    edit.write(smith, silent.to_string().into_bytes().into());
    assert!(editor.apply(edit));
    support::settled(&mut editor);
    editor.tell_of_load();
    let told = editor.messages.newest().expect("told").clone();
    assert_eq!(told.text, "After this change nobody offers The Hunt");
    let places = &told.places;
    assert_eq!(places.len(), 1, "{told:?}");
    assert_eq!(places[0].file, hunt, "the quest, not who was edited");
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
    assert!(drawn.any(|text| text == "Warnings: 1"), "{drawn:?}");
    let hints = findings::warnings(&mut editor);
    let hinted: Vec<(&str, &str)> = hints
        .iter()
        .map(|hint| (hint.thing.as_str(), hint.said.as_str()))
        .collect();
    assert_eq!(
        hinted,
        [(puff.as_str(), "has no layers, so it draws nothing")],
        "what the loader warns of keeps nothing from being played"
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
    let goblin = "/2".to_owned();
    for list in ["Show", "Warnings: 2"] {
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
        assert_eq!(
            editor.selection.parts,
            [goblin.as_str()],
            "{list}: what stands wrong there"
        );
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
        editor.select(RowSelection::default());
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
    let shows = window.frame(&mut editor, Vec::new()).at("Show");
    window.click_at(&mut editor, shows, PointerButton::Primary);
    assert_eq!(page_in_front(&editor), Some(EditorPage::Problems));
    window.click(&mut editor, "Problems: 1");
    window.click(&mut editor, "Orc");
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(orc)
    );
}
