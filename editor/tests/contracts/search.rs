use editor::app::Editor;
use editor::landing::PagePlace;
use editor::project::ContentEdit;
use editor::search::{self, AnswerSort, SearchAnswer, SearchGroup, SearchLead};
use editor::shown::{self, ShownSearch};
use editor::tabs::{EditorPage, page_in_front};
use engine::core::content::{RULES_FILE, SETTINGS_FILE, default_file, fields_file};
use engine::core::work::{WorkStep, wait_for};
use engine::systems::area::scene::scene_file;
use engine::systems::npc::NpcDef;
use serde_json::json;
use testkit::{Game, path, png, script, told};
use ui::egui::{self, Key, Modifiers};

use crate::page::node;
use crate::support::{self, Frames, Window, of_table};

const MESSAGES: &str = "game.messages.json";

/// A village with a baker who speaks and burns who wakes him, the oven's fire, and what he sells.
fn village() -> Game {
    support::game()
        .item("venom_vial", json!({ "name": "Venom Vial" }))
        .item("flask", json!({ "name": "Antivenom" }))
        .item("pudding", json!({ "name": "Crème Brûlée" }))
        .item("outcry", json!({ "name": "Out Cry" }))
        .item("outcry_far", json!({ "name": "Outcry Far" }))
        .row(
            "damage_types",
            "oven",
            json!({
                "name": "Embers",
                "icon": "icons/oven.png",
                "id": "qwxv/embers.damage_type.json",
            }),
        )
        .asset("icons/oven.png", png(32, 32))
        .routine("wakes", json!({}))
        .npc(
            "baker",
            10.0,
            json!({
                "routines": [{ "routine": path("routine", "wakes") }],
                "script": script(json!({
                    "when_talked_to": {
                        "when_talked_to": { "reach": 2.0 },
                        "to": { "next": "dialogue" },
                    },
                    "dialogue": { "dialogue": {
                        "text": "The loaves are <danger>scorched</danger> again.",
                        "by": "narrator",
                        "answers": [{ "label": "Blow on them.", "to": "damage" }],
                    } },
                    "damage": { "damage": {
                        "type": path("damage_types", "oven"),
                        "amount": 1,
                        "who": told("player"),
                    } },
                })),
            }),
        )
        .edit("npc", "baker", |npc| {
            npc["name"] = json!("Old Tom");
        })
        .edit_scene(support::AREA, |scene| {
            let oven = json!({ "type": "thing", "prop": path("prop", "oven") });
            let at = |x: f64| {
                let mut oven = oven.clone();
                oven["at"] = json!({ "x": x, "y": 2.0 });
                oven
            };
            scene
                .as_array_mut()
                .expect("a scene")
                .extend([at(2.0), at(5.0)]);
        })
        .prop("oven", json!([]))
        .edit_messages(|messages| {
            messages["interface"] = json!({ "cancel": "Nevermind" });
        })
}

fn open(scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(village(), scratch);
    search::read_now(&mut editor);
    editor
}

fn found(editor: &Editor, text: &str) -> Vec<SearchGroup> {
    wait_for(|off| search::answers(editor, text, off))
}

fn of_sort(editor: &Editor, sort: AnswerSort, text: &str) -> Vec<SearchAnswer> {
    found(editor, text)
        .into_iter()
        .filter(|group| group.sort == sort)
        .flat_map(|group| group.answers)
        .collect()
}

fn names(answers: &[SearchAnswer]) -> Vec<&str> {
    answers.iter().map(|answer| answer.name.as_str()).collect()
}

fn place(answer: &SearchAnswer) -> PagePlace {
    match &answer.leads {
        SearchLead::At(place) => place.clone(),
        other => panic!("{} leads to {other:?}", answer.name),
    }
}

/// Draws a frame with `events`, whatever is still under way, and gives the answers it shows.
fn drawn(
    frames: &mut Frames,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> Option<ShownSearch> {
    let mut shown = None;
    frames.run(events, |ui| {
        shown::begin(ui.ctx(), false, Vec::new());
        editor::shell::show(editor, ui.ctx());
        shown = shown::pass(ui.ctx()).search;
    });
    shown
}

/// Draws a frame with `events`, then as many as the answers take to come in, and gives them.
fn answered(
    frames: &mut Frames,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> Option<ShownSearch> {
    drawn(frames, editor, events);
    support::settle(editor, |editor| drawn(frames, editor, Vec::new()))
}

fn lit(shown: &ShownSearch) -> Option<&str> {
    let mut lit = shown.answers.iter().filter(|answer| answer.lit);
    lit.next().map(|answer| answer.name.as_str())
}

#[test]
fn a_thing_is_found_by_its_name_and_its_kind_and_never_by_its_file_the_start_of_a_word_first() {
    let scratch = tempfile::tempdir().expect("scratch");
    let editor = open(&scratch);
    for (typed, found) in [
        ("venom", vec!["Venom Vial", "Antivenom"]),
        ("VIAL venom", vec!["Venom Vial"]),
        ("creme brulee", vec!["Crème Brûlée"]),
        ("flask", vec![]),
        ("item venom", vec!["Venom Vial", "Antivenom"]),
        ("creature venom", vec![]),
        ("creature tom", vec!["Old Tom"]),
        ("embers", vec!["Embers"]),
        ("damage type embers", vec!["Embers"]),
        (&path("item", "flask"), vec![]),
        ("outcry", vec!["Outcry Far", "Out Cry"]),
    ] {
        let mut things = of_sort(&editor, AnswerSort::Things, typed);
        things.retain(|thing| thing.kind.as_deref() != Some("picture"));
        assert_eq!(names(&things), found, "{typed}");
    }
    let by_identity = found(&editor, "qwxv");
    let found: Vec<&str> = by_identity
        .iter()
        .flat_map(|group| names(&group.answers))
        .collect();
    assert!(
        found.is_empty(),
        "no designer reads where a row was made: {found:?}"
    );
}

#[test]
fn a_setting_and_a_field_of_a_kind_open_at_that_field_marked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let mut window = Window::new(1600.0);
    let cases = [
        (
            "longest walk",
            "System › Settings",
            EditorPage::Game,
            SETTINGS_FILE.to_owned(),
            "/walk_distance_cap",
        ),
        (
            "leash",
            "Characters › Creatures",
            EditorPage::for_row("npc", &default_file("npc")),
            default_file("npc"),
            "/leash",
        ),
        (
            "lowered by armour",
            "System › Rules › Damage types",
            of_table("damage_types"),
            RULES_FILE.to_owned(),
            "/damage_types/0/armor",
        ),
        (
            "cancel",
            "System › Text › Interface",
            EditorPage::for_row("messages", MESSAGES),
            MESSAGES.to_owned(),
            "/interface/cancel",
        ),
    ];
    for (typed, within, page, file, pointer) in cases {
        let fields = of_sort(&editor, AnswerSort::Fields, typed);
        let field = fields
            .iter()
            .find(|field| field.said.as_deref() == Some(within))
            .unwrap_or_else(|| panic!("{typed} finds a field of {within}"));
        search::follow(&mut editor, field.clone(), false);
        window.frame(&mut editor, Vec::new());
        assert_eq!(page_in_front(&editor), Some(page));
        let (marked, rect) = editor.form.landing.marked().expect("a place");
        assert_eq!(
            (marked.file.as_str(), marked.pointer.as_str()),
            (file.as_str(), pointer)
        );
        let rect = rect.expect("the field is drawn");
        assert!(
            (0.0..900.0).contains(&rect.center().y),
            "{typed} is in sight: {rect}"
        );
    }
}

#[test]
fn every_text_is_found_by_a_word_in_it_and_after_an_edit_by_the_new_word_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let baker = path("npc", "baker");
    for (typed, said, file, pointer) in [
        (
            "scorched",
            "The loaves are scorched again.",
            &baker,
            "/script/nodes/dialogue/dialogue/text",
        ),
        (
            "blow",
            "Blow on them.",
            &baker,
            "/script/nodes/dialogue/dialogue/answers/0/label",
        ),
        (
            "nevermind",
            "Nevermind",
            &MESSAGES.to_owned(),
            "/interface/cancel",
        ),
    ] {
        let texts = of_sort(&editor, AnswerSort::Words, typed);
        let [text] = &texts[..] else {
            panic!("{typed} finds {:?}", names(&texts));
        };
        assert_eq!(text.said.as_deref(), Some(said));
        assert_eq!(
            (&place(text).file, place(text).pointer.as_str()),
            (file, pointer)
        );
    }
    let spoken = of_sort(&editor, AnswerSort::Words, "scorched");
    assert_eq!(
        (names(&spoken), spoken[0].detail.as_str()),
        (vec!["Old Tom"], "Creature · When talked to")
    );

    editor.change::<NpcDef>(ContentEdit::new("Rename"), &baker, |npc| {
        npc.name = "Young Ann".into();
        Ok(())
    });
    let stale = of_sort(&editor, AnswerSort::Things, "old tom");
    assert!(names(&stale).is_empty(), "nothing goes by a name it lost");
    search::read_now(&mut editor);
    assert_eq!(
        names(&of_sort(&editor, AnswerSort::Things, "young ann")),
        ["Young Ann"]
    );
    let spoken = of_sort(&editor, AnswerSort::Words, "scorched");
    assert_eq!(
        names(&spoken),
        ["Young Ann"],
        "its lines go by its new name"
    );
}

#[test]
fn every_use_of_a_named_value_is_listed_in_words_and_opens_where_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let uses = of_sort(&editor, AnswerSort::Rows, "embers");
    let [burn] = &uses[..] else {
        panic!("{:?}", names(&uses));
    };
    assert_eq!(
        (
            burn.name.as_str(),
            burn.said.as_deref(),
            burn.detail.as_str()
        ),
        (
            "Old Tom",
            Some("Damage: Embers · Player"),
            "Creature · When talked to"
        )
    );
    let baker = path("npc", "baker");
    assert_eq!(
        place(burn),
        PagePlace {
            file: fields_file(&baker),
            pointer: "/script/nodes/damage".to_owned()
        }
    );
    let mut window = Window::new(1600.0);
    search::follow(&mut editor, burn.clone(), false);
    assert!(editor.form.landing.marked().is_none(), "not there yet");
    for _ in 0..8 {
        window.frame(&mut editor, Vec::new());
    }
    assert_eq!(
        page_in_front(&editor),
        Some(EditorPage::for_row("npc", &baker))
    );
    let (marked, rect) = editor.form.landing.marked().expect("the step is marked");
    assert_eq!(*marked, place(burn));
    let marked = rect.expect("the step shows");
    let shown = window.told(&mut editor).thing.expect("the page");
    let step = node(&shown, "damage").rect;
    assert!(step.is_positive(), "in sight: {step}");
    assert!(marked.contains_rect(step), "{marked} is round {step}");

    let stands = of_sort(&editor, AnswerSort::Rows, "oven thing");
    let scene = scene_file(&support::area());
    let [stands] = &stands[..] else {
        panic!("{:?}", names(&stands));
    };
    assert_eq!(stands.said.as_deref(), Some("Thing: Oven × 2"));
    assert_eq!(place(stands).file, scene);
    search::follow(&mut editor, stands.clone(), false);
    assert_eq!(
        page_in_front(&editor),
        Some(EditorPage::for_row("area", &support::area()))
    );
    assert_eq!(editor.selection.parts, [place(stands).pointer]);

    let runs = of_sort(&editor, AnswerSort::Rows, "wakes");
    let [runs] = &runs[..] else {
        panic!("{:?}", names(&runs));
    };
    assert_eq!(
        place(runs),
        PagePlace {
            file: fields_file(&baker),
            pointer: "/routines/0".to_owned()
        }
    );
    search::follow(&mut editor, runs.clone(), false);
    window.frame(&mut editor, Vec::new());
    let (_, rect) = editor.form.landing.marked().expect("a place");
    assert!(rect.is_some(), "the routine it runs is marked");

    let mut low = Window::low();
    let spoken = of_sort(&editor, AnswerSort::Words, "scorched");
    search::follow(&mut editor, spoken[0].clone(), false);
    let stands = |editor: &Editor| {
        let marked = editor.form.landing.marked();
        marked.and_then(|(_, rect)| rect).expect("the line shows")
    };
    low.frame(&mut editor, Vec::new());
    let came = stands(&editor);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 60.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    let over = egui::Event::PointerMoved(came.center());
    low.frame(&mut editor, vec![over, wheel]);
    let turned = stands(&editor);
    assert!(turned.top() > came.top() + 1.0, "the wheel turns the page");
    low.frame(&mut editor, Vec::new());
    assert!(
        stands(&editor).top() >= turned.top(),
        "which stays where it is turned to"
    );
}

#[test]
fn a_command_shows_only_when_it_matches_and_confirming_it_runs_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    for (typed, found) in [
        ("venom", None),
        ("ew item", Some("New item")),
        ("new item", Some("New item")),
        ("editor set", Some("Editor settings")),
        ("problems", Some("Problems")),
    ] {
        let commands = of_sort(&editor, AnswerSort::Commands, typed);
        assert_eq!(names(&commands).first().copied(), found, "{typed}");
    }
    let mut window = Window::new(1600.0);
    window.press(&mut editor, Key::P, Modifiers::COMMAND);
    window.type_text(&mut editor, "new item");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    support::settled(&mut editor);
    let new_item = EditorPage::New {
        table: "item".to_owned(),
    };
    assert_eq!(page_in_front(&editor), Some(new_item));
}

#[test]
fn the_box_walks_its_answers_and_opens_the_lit_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut game = village();
    for vat in 0..6 {
        let row = json!({ "name": format!("Cistern {vat}"), "icon": "icons/oven.png" });
        game = game.row("damage_types", &format!("vat_{vat}"), row);
    }
    let mut editor = support::open(game, &scratch);
    search::read_now(&mut editor);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut pass = |editor: &mut Editor, events| answered(&mut frames, editor, events);
    editor.search.open_for("cistern");
    let shown = pass(&mut editor, Vec::new()).expect("answers");
    let things = &shown.groups[0];
    assert_eq!((things.title, things.count), ("Things", 6));
    assert_eq!(
        shown
            .answers
            .iter()
            .filter(|answer| answer.group == "Things")
            .count(),
        5
    );
    assert_eq!(lit(&shown), Some("Cistern 0"));
    for _ in 0..5 {
        pass(&mut editor, support::key(Key::ArrowDown, Modifiers::NONE));
    }
    let whole = pass(&mut editor, support::key(Key::Enter, Modifiers::NONE)).expect("answers");
    assert_eq!(
        whole
            .answers
            .iter()
            .filter(|answer| answer.group == "Things")
            .count(),
        6
    );
    assert_eq!(
        lit(&whole),
        Some("Cistern 5"),
        "the first of the rest is lit"
    );
    assert!(pass(&mut editor, support::key(Key::Enter, Modifiers::COMMAND)).is_none());
    assert_eq!(editor.tabs.len(), 1);
    assert_eq!(page_in_front(&editor), Some(of_table("damage_types")));
    let row = whole.answers.iter().find(|answer| answer.lit);
    pass(&mut editor, Vec::new());
    let (marked, rect) = editor.form.landing.marked().expect("a place");
    assert_eq!(Some(marked), row.and_then(|answer| answer.place.as_ref()));
    assert!(rect.is_some(), "its row among the rules is marked");

    editor.search.open_for("cistern");
    pass(&mut editor, Vec::new()).expect("answers");
    let left = pass(&mut editor, support::key(Key::Escape, Modifiers::NONE));
    assert!(left.is_none(), "Esc closes the answers");

    for mistyped in ["vennom", "venmo vi", "vebom vial"] {
        editor.search.open_for(mistyped);
        let found = pass(&mut editor, Vec::new()).expect("answers");
        assert_eq!(found.groups[0].title, "Things");
        assert_eq!(found.answers[0].name, "Venom Vial", "for {mistyped}");
    }
}

#[test]
fn a_text_is_answered_by_its_own_answers_alone_however_late_they_come() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let typed = |text: &str| vec![egui::Event::Text(text.to_owned())];
    editor.search.open_for("venom");
    let venom = answered(&mut frames, &mut editor, Vec::new()).expect("answers");
    assert_eq!(lit(&venom), Some("Venom Vial"));
    let before = page_in_front(&editor);

    let hold = (editor.work).hold(|kind| kind.step == WorkStep::Preparing);
    let enter = support::key(Key::Enter, Modifiers::NONE);
    for (events, text) in [
        (typed("embers"), "embers"),
        (enter, "embers"),
        (typed(" vial"), "embers vial"),
    ] {
        let shown = drawn(&mut frames, &mut editor, events).expect("the last answers stand");
        assert_eq!(editor.search.text, text);
        assert_eq!(
            shown.text, "venom",
            "answers are told as those of their text"
        );
        assert_eq!(lit(&shown), None, "none of them answers {text}");
        assert_eq!(page_in_front(&editor), before, "nothing opens yet");
    }
    drop(hold);
    let left = answered(&mut frames, &mut editor, Vec::new());
    assert!(left.is_none(), "what was confirmed is opened");
    assert_eq!(page_in_front(&editor), Some(of_table("damage_types")));
}

/// What a search parses of a scene to read it goes once it is read, so the versions of a scene that
/// can be undone to hold no more than their files.
#[test]
fn a_scene_read_for_a_search_is_not_kept_as_parsed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let scene = scene_file(&support::area());
    let project = editor.project.as_mut().expect("a game");
    let text = project.files.text(&scene).expect("a scene");
    let edited = format!("{text}\n").into_bytes();
    project.files.insert(scene.clone(), edited.into());
    search::read_now(&mut editor);
    let project = editor.project.as_ref().expect("a game");
    assert!(!project.files.json_at_hand(&project.work, &scene));
}

#[test]
fn a_default_file_is_no_answer() {
    let scratch = tempfile::tempdir().expect("scratch");
    let editor = open(&scratch);
    let file = default_file("item");
    for typed in ["default", "item", "price", &file] {
        for group in found(&editor, typed) {
            for answer in group.answers {
                let at = match &answer.leads {
                    SearchLead::Page(page) => page.file(),
                    SearchLead::At(place) => Some(place.file.clone()),
                    SearchLead::Field(_) | SearchLead::Command(_) => None,
                };
                assert_ne!(at.as_ref(), Some(&file), "{typed} finds {}", answer.name);
            }
        }
    }
}
