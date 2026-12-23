use std::collections::BTreeMap;

use editor::app::Editor;
use editor::findings::{self, Finding, Mend};
use editor::modal::ModalDialog;
use editor::project::watch::FolderChange;
use editor::tabs::{EditorPage, page_in_front};
use editor::templates;
use engine::core::content::{ContentScope, default_file};
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{Key, Modifiers};

use crate::page::Page;
use crate::support::{self, Window, of_table};

fn camp() -> Game {
    support::game()
        .npc("orc", 10.0, json!([]))
        .npc("goblin", 8.0, json!([]))
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 2.0, "y": 2.0 } }),
            );
        })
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
fn the_state_of_the_game_counts_things_and_leads_to_what_is_wrong_with_each() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "No problems"), "{drawn:?}");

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
