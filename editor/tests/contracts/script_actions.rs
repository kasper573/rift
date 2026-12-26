//! What a thing does, as its page works it: a row as a sentence of the fields its kind has, a
//! formula typed on its line, a line typed with its tags, and what each act on the outline leaves
//! in the file.

use std::collections::HashSet;

use editor::does::row;
use editor::does::talk::{Line, LinePart};
use editor::expression::{self, Comes, InputName, KeptHere, Names};
use editor::landing::PagePlace;
use editor::schema::{self, Nearby, SchemaKind};
use editor::tabs::EditorPage;
use engine::core::script::{Behaviour, ComesTo, Formula, Takes, ValueType, Vocabulary};
use engine::core::text::{TextFx, TextInk};
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers};

use crate::appears::{adds, group, pick};
use crate::page::{Page, TallPage, file_of};
use crate::support;

/// A game of one skill, which does nothing yet.
fn one_skill() -> Game {
    support::game()
        .file("icons/flame.png", testkit::png(32, 32))
        .row(
            "skill_types",
            "fire",
            json!({ "name": "fire", "icon": "icons/flame.png" }),
        )
        .row(
            "skill",
            "strike",
            json!({ "name": "Strike", "icon": "icons/flame.png", "types": ["fire"] }),
        )
}

/// Adds the step the menu finds for `typed` to the list the page shows whose place ends in
/// `list`.
pub fn add_step(page: &mut Page, editor: &mut editor::app::Editor, list: &str, typed: &str) {
    let add = shown_list(page, list)
        .add
        .expect("the list ends in what adds a step");
    page.click(editor, add.center());
    page.run(editor, vec![egui::Event::Text(typed.to_owned())]);
    page.settle(editor);
    page.press(editor, Key::Enter, Modifiers::NONE);
}

fn shown_list<'p>(page: &'p Page, list: &str) -> &'p editor::shown::ShownList {
    let lists = &page.thing.lists;
    let found = lists.iter().find(|shown| shown.pointer.ends_with(list));
    let shown = || lists.iter().map(|shown| shown.pointer.as_str());
    found.unwrap_or_else(|| panic!("{list} shows among {:?}", shown().collect::<Vec<_>>()))
}

fn said_in(page: &Page, list: &str) -> Vec<String> {
    let rows = shown_list(page, list).rows.iter();
    rows.map(|row| row.said.clone()).collect()
}

#[test]
fn the_menu_of_steps_lists_only_what_the_thing_can_run() {
    let scratch = tempfile::tempdir().expect("scratch");
    let appears = json!({ "does": [{ "when_started": { "do": [{ "wait": { "seconds": 1 } }] } }] });
    let game = one_skill().npc("crier", 8.0, appears);
    let mut editor = support::open(game, &scratch);
    for (table, name, list, calls_out) in [
        ("skill", "strike", "/when_used/do", false),
        ("npc", "crier", "/when_started/do", true),
    ] {
        let mut page = Page::of(&mut editor, table, name);
        let add = shown_list(&page, list).add.expect("what adds a step");
        page.click(&mut editor, add.center());
        page.run(&mut editor, vec![ui::egui::Event::Text("call".to_owned())]);
        page.settle(&mut editor);
        let offered = |title: &str| {
            let drawn = page.drawn.0.iter();
            drawn
                .filter_map(|(text, _)| text.lines().next())
                .any(|first| first == title)
        };
        assert_eq!(offered("Call out"), calls_out, "{table}: {:?}", page.drawn);
        let told = offered("Only steps a skill can run are listed.");
        assert_eq!(told, !calls_out, "{table}: {:?}", page.drawn);
    }
}

#[test]
fn a_step_is_added_set_in_carried_copied_and_taken_away_on_the_outline() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(one_skill(), &scratch);
    let mut page = Page::of(&mut editor, "skill", "strike");
    let steps = |page: &Page, editor: &mut editor::app::Editor| {
        let file = page.file(editor);
        file.pointer("/does/0/when_used/do")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let wait = json!({ "wait": { "seconds": 1 } });
    let repeat = |within: Value| json!({ "repeat": { "do": within, "times": 2 } });
    assert!(page.file(&mut editor).get("does").is_none(), "nothing yet");

    add_step(&mut page, &mut editor, "/when_used/do", "wait");
    assert_eq!(steps(&page, &mut editor), json!([wait]), "the first step");
    let at_hand = page
        .formulas
        .iter()
        .any(|line| line.pointer.ends_with("/wait/seconds"));
    assert!(at_hand, "its card opens as any later step's does");

    add_step(&mut page, &mut editor, "/when_used/do", "repeat");
    assert_eq!(
        steps(&page, &mut editor),
        json!([wait, repeat(json!([]))]),
        "a repeat stands in the file while its first step is still to be written"
    );
    assert_eq!(
        said_in(&page, "/when_used/do"),
        ["wait 1 s", "repeat 2 times"]
    );
    let waiting = shown_list(&page, "/when_used/do").rows.last();
    let lacks = waiting.and_then(|row| row.step.as_ref()?.lacks.clone());
    assert_eq!(lacks.as_deref(), Some("a step"));

    add_step(&mut page, &mut editor, "/repeat/do", "wait");
    assert_eq!(
        steps(&page, &mut editor),
        json!([wait, repeat(json!([wait]))]),
        "its first step, which is at hand"
    );

    for (pressed, held, left) in [
        (
            Key::D,
            Modifiers::COMMAND,
            json!([wait, repeat(json!([wait, wait]))]),
        ),
        (
            Key::Tab,
            Modifiers::SHIFT,
            json!([wait, repeat(json!([wait])), wait]),
        ),
        (
            Key::ArrowUp,
            Modifiers::ALT,
            json!([wait, wait, repeat(json!([wait]))]),
        ),
        (
            Key::ArrowDown,
            Modifiers::ALT,
            json!([wait, repeat(json!([wait])), wait]),
        ),
        (
            Key::Tab,
            Modifiers::NONE,
            json!([wait, repeat(json!([wait, wait]))]),
        ),
        (
            Key::Delete,
            Modifiers::NONE,
            json!([wait, repeat(json!([wait]))]),
        ),
    ] {
        page.press(&mut editor, pressed, held);
        assert_eq!(steps(&page, &mut editor), left, "{pressed:?} {held:?}");
    }
    assert_eq!(
        said_in(&page, "/when_used/do"),
        ["wait 1 s", "repeat 2 times"]
    );
    assert_eq!(said_in(&page, "/repeat/do"), ["wait 1 s"]);
}

/// A list goes on past a step that failed where that step says so, and the row it then goes on to
/// says it as well.
#[test]
fn the_row_after_a_step_the_list_goes_on_past_says_it_runs_either_way() {
    let scratch = tempfile::tempdir().expect("scratch");
    let take = |failing: Option<&str>| {
        let coin = json!({ "item": path("item", "coin"), "count": 1 });
        let mut take = json!({ "items": [coin], "who": { "type": "me" } });
        if let Some(failing) = failing {
            take["else"] = json!(failing);
        }
        json!({ "take": take })
    };
    let wait = json!({ "wait": { "seconds": 1 } });
    let steps = [take(Some("go_on")), wait.clone(), take(None), wait];
    let game = one_skill()
        .resource("coin", 20)
        .edit("skill", "strike", |strike| {
            strike["does"] = json!([{ "when_used": { "do": steps } }]);
        });
    let mut editor = support::open(game, &scratch);
    let page = Page::of(&mut editor, "skill", "strike");
    let rows = shown_list(&page, "/when_used/do").rows.iter();
    let beside: Vec<_> = rows
        .map(|row| row.step.as_ref().expect("a step").beside.clone())
        .collect();
    assert_eq!(beside, ["", "runs either way", "", ""]);
}

#[test]
fn a_quest_put_into_someones_talk_goes_where_their_talk_has_room() {
    let talk =
        |steps: Value| json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
    let game = || {
        support::game()
            .quest(
                "hunt",
                json!({
                    "name": "Hunt",
                    "blurb": "Thin them out.",
                    "goals": [{ "task": { "task": "read", "label": "Read it" } }],
                    "hand_over": "Done.",
                }),
            )
            .npc("silent", 8.0, json!({}))
            .npc(
                "chatty",
                8.0,
                talk(json!([{ "say": { "text": "Hello." } }, { "choose": [{ "label": "Bye" }] }])),
            )
            .npc(
                "teller",
                8.0,
                talk(json!([{ "say": { "text": "One." } }, { "say": { "text": "Two." } }])),
            )
    };
    let quest = path("quest", "hunt");
    let whole = "offered and handed in, in someone's talk…";
    let hand_in = "handed in only, in someone's talk…";
    for (person, part, at, offers) in [
        ("silent", whole, "/does/0/when_talked_to/do/0", true),
        (
            "chatty",
            whole,
            "/does/0/when_talked_to/do/1/choose/0/do/0",
            true,
        ),
        (
            "teller",
            whole,
            "/does/0/when_talked_to/do/2/choose/0/do/0",
            true,
        ),
        ("silent", hand_in, "/does/0/when_talked_to/do/0", false),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let who = path("npc", person);
        let name = editor.name_of(&who);
        let mut page = TallPage::of(&mut editor, EditorPage::for_row("quest", &quest));
        let at_add = adds(&page, part);
        page.click(&mut editor, at_add);
        pick(&mut page, &mut editor, &name);
        let project = editor.project.as_mut().expect("a game");
        project.settle();
        if let Some(refused) = project.take_refused() {
            panic!(
                "{person} {part:?}: taken back, {}",
                refused.refusal.sentence()
            );
        }
        let file = file_of(&mut editor, &who);
        let put = file
            .pointer(at)
            .unwrap_or_else(|| panic!("{person}: {at} of {}", file["does"]));
        let hands_in = put.pointer("/if/then/1/hand_in/quest");
        assert_eq!(hands_in, Some(&json!(quest)), "{person} {part:?}: {put}");
        let offered = put.pointer("/if/else/0/if/else/1/offer_quest/quest");
        assert_eq!(offered.is_some(), offers, "{person} {part:?}: {put}");
        page.settle(&mut editor);
        let told = |title: &str| -> Vec<&str> {
            let rows = group(&page, title).rows.iter();
            rows.map(|row| row.name.as_str()).collect()
        };
        assert_eq!(told("Handed in to"), [name.as_str()], "{person} {part:?}");
        let offered_by = if offers {
            vec![name.as_str()]
        } else {
            Vec::new()
        };
        assert_eq!(told("Offered by"), offered_by, "{person} {part:?}");
        if person == "chatty" {
            let answer = file
                .pointer("/does/0/when_talked_to/do/1/choose/0")
                .expect("it");
            assert_eq!(answer["label"], json!("Hunt"), "{answer}");
            assert!(
                answer.get("requires").is_some(),
                "said until it is done: {answer}"
            );
            let kept = file.pointer("/does/0/when_talked_to/do/1/choose/1/label");
            assert_eq!(kept, Some(&json!("Bye")), "the answers it had stay");
        }
        if person == "teller" {
            let kept = [0, 1].map(|at| {
                file.pointer(&format!("/does/0/when_talked_to/do/{at}/say/text"))
                    .cloned()
            });
            let lines = [Some(json!("One.")), Some(json!("Two."))];
            assert_eq!(kept, lines, "the lines it had stay");
        }
    }
}

#[test]
fn a_talk_is_typed_line_by_line_with_a_sign_for_an_answer_a_topic_and_a_step() {
    let hello = json!([{ "say": { "text": "Hello." } }]);
    let talks = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": hello } }] });
    let list = "/when_talked_to/do";
    let row = |at: &str| format!("/does/0{list}/1{at}");
    for (typed, held) in [
        (
            vec![("Fine day.", true)],
            vec![(row("/say/text"), json!("Fine day."))],
        ),
        (
            vec![("> Who are you?", true), ("> Bye", true)],
            vec![
                (row("/choose/0/label"), json!("Who are you?")),
                (row("/choose/1/label"), json!("Bye")),
            ],
        ),
        (
            vec![
                ("# rumours", true),
                ("> Heard the news?", true),
                ("> No", true),
            ],
            vec![
                (row("/go_to/topic"), json!("rumours")),
                (
                    "/topics/rumours/0/choose/0/label".to_owned(),
                    json!("Heard the news?"),
                ),
                ("/topics/rumours/0/choose/1/label".to_owned(), json!("No")),
            ],
        ),
        (
            vec![("Press {inter", true), (" to go on.", true)],
            vec![(
                row("/say/text"),
                json!("Press <key>interact</key> to go on."),
            )],
        ),
        (
            vec![("/", false), ("wait", true)],
            vec![(row("/wait/seconds"), json!(1))],
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game().npc("bram", 8.0, talks.clone());
        let mut editor = support::open(game, &scratch);
        let mut page = Page::of(&mut editor, "npc", "bram");
        let add = shown_list(&page, list)
            .add
            .expect("the box a line is typed in");
        page.click(&mut editor, add.center());
        for (line, entered) in &typed {
            page.type_text(&mut editor, line);
            if *entered {
                page.press(&mut editor, Key::Enter, Modifiers::NONE);
            }
        }
        let file = page.file(&mut editor);
        for (at, value) in held {
            assert_eq!(file.pointer(&at), Some(&value), "{typed:?}: {at} of {file}");
        }
    }
}

/// The box the next line is typed in keeps the keyboard and stays in sight, however far down the
/// page the talk grows, and no line typed opens in its place.
#[test]
fn the_box_of_the_next_line_stays_in_sight_with_the_keyboard_as_a_talk_grows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hello = json!([{ "say": { "text": "Hello." } }]);
    let talks = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": hello } }] });
    let game = support::game().npc("bram", 8.0, talks);
    let mut editor = support::open(game, &scratch);
    let window = egui::vec2(1000.0, 500.0);
    let bram = vec![path("npc", "bram")];
    let mut page = Page::in_window(&mut editor, "npc", bram, window);
    let list = "/when_talked_to/do";
    let turn = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -100.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    };
    for _ in 0..60 {
        if shown_list(&page, list).add.is_some() {
            break;
        }
        let at = egui::Event::PointerMoved(egui::pos2(300.0, 300.0));
        page.run(&mut editor, vec![at, turn.clone()]);
        page.settle(&mut editor);
    }
    let add = shown_list(&page, list).add.expect("the box of a line");
    page.click(&mut editor, add.center());

    for line in 1..=8 {
        for typed in [format!("Line {line}"), format!("> Answer {line}")] {
            page.type_text(&mut editor, &typed);
            page.press(&mut editor, Key::Enter, Modifiers::NONE);

            let add = shown_list(&page, list).add;
            let add = add.unwrap_or_else(|| panic!("out of sight after {typed}"));
            assert!(
                (0.0..window.y).contains(&add.center().y),
                "{add:?} after {typed}"
            );
            let keys = page.focused().expect("the keyboard");
            assert_eq!(keys, add, "the next line has the keyboard after {typed}");
            let lists = page.thing.lists.iter();
            let open = lists.flat_map(|list| &list.rows).find(|row| row.marked);
            assert_eq!(open.map(|row| &row.said), None, "after {typed}");
        }
    }
}

/// The words of each step of the history.
fn steps_told(editor: &editor::app::Editor) -> Vec<String> {
    let project = editor.project.as_ref().expect("a project");
    let steps = project.history.steps().iter();
    steps.map(|step| step.words.clone()).collect()
}

#[test]
fn a_topic_added_or_renamed_in_a_talk_is_one_step_told_as_that() {
    let scratch = tempfile::tempdir().expect("scratch");
    let says = |text: &str| json!({ "say": { "text": text } });
    let answers = json!({ "choose": [{ "label": "Any news?" }] });
    let talks = json!([{ "when_talked_to": { "reach": 2.0, "do": [says("Hello."), answers] } }]);
    let game = support::game().npc("bram", 8.0, json!({ "does": talks }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let add = shown_list(&page, "/when_talked_to/do").add;
    page.click(
        &mut editor,
        add.expect("the box a line is typed in").center(),
    );
    for typed in ["# rumours", "The well is dry."] {
        page.type_text(&mut editor, typed);
        page.press(&mut editor, Key::Enter, Modifiers::NONE);
    }
    let file = page.file(&mut editor);
    assert_eq!(file["topics"]["rumours"], json!([says("The well is dry.")]));
    let goes_to = file.pointer("/does/0/when_talked_to/do/2/go_to/topic");
    assert_eq!(goes_to, Some(&json!("rumours")), "{file}");
    assert_eq!(steps_told(&editor), ["bram · # rumours added"]);

    page.type_over(&mut editor, "rumours", "news");
    let file = page.file(&mut editor);
    let goes_to = file.pointer("/does/0/when_talked_to/do/2/go_to/topic");
    assert_eq!(goes_to, Some(&json!("news")), "{file}");
    assert_eq!(
        steps_told(&editor)[1..],
        ["bram · # rumours renamed to # news"]
    );
}

#[test]
fn what_is_open_and_folded_goes_with_its_row_when_the_row_is_moved_and_moved_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let says = |text: &str| json!([{ "say": { "text": text } }]);
    let answer = |label: &str| json!({ "label": label, "do": says(label) });
    let answers = json!({ "choose": [answer("One"), answer("Two"), answer("Three")] });
    let answers = json!([{ "say": { "text": "Hello." } }, answers]);
    let talks = json!([{ "when_talked_to": { "reach": 2.0, "do": answers } }]);
    let skills = json!([
        { "skill": path("skill", "strike"), "rank": 1 },
        { "skill": path("skill", "bash"), "rank": 1 },
    ]);
    let bash = json!({ "name": "Bash", "icon": "icons/flame.png", "types": ["fire"] });
    let game = one_skill().row("skill", "bash", bash).npc(
        "bram",
        8.0,
        json!({ "does": talks, "skills": skills }),
    );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let open = |page: &Page, list: &str| -> Vec<(String, bool)> {
        let rows = shown_list(page, list).rows.iter();
        let called = |said: &str| said.split(" · ").next().unwrap_or_default().to_owned();
        rows.map(|row| (called(&row.said), row.open == Some(true)))
            .collect()
    };
    let above_first = |page: &Page, list: &str, from: usize| {
        let rows = &shown_list(page, list).rows;
        let grip = rows[from].marks.grip.expect("a grip").center();
        (grip, rows[0].rect.center_top() + ui::egui::vec2(0.0, 2.0))
    };
    for (list, turned, moved) in [("/skills", 1, 1), ("/choose", 0, 2)] {
        let title = &shown_list(&page, list).rows[turned];
        let at = match list {
            "/skills" => title.rect.left_top() + ui::egui::vec2(60.0, 16.0),
            _ => {
                let folds = page.drawn.0.iter().filter(|(text, rect)| {
                    text == ui::glyph::Mark::CaretDown.icon().glyph
                        && title.rect.contains(rect.center())
                });
                folds.map(|(_, rect)| rect.center()).next().expect("a fold")
            }
        };
        page.click(&mut editor, at);
        let before = open(&page, list);
        assert_ne!(
            before[0].1, before[1].1,
            "one of them was turned: {before:?}"
        );

        let (from, to) = above_first(&page, list, moved);
        page.drag(&mut editor, from, to, Modifiers::NONE);
        let mut after = before.clone();
        after[..=moved].rotate_right(1);
        assert_eq!(open(&page, list), after, "{list}");

        editor.undo();
        page.settle(&mut editor);
        assert_eq!(open(&page, list), before, "{list} undone");
    }
}

#[test]
fn delete_after_leaving_a_box_takes_away_the_row_it_is_of_and_never_the_thing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let lines = ["One.", "Two.", "Three."].map(|text| json!({ "say": { "text": text } }));
    let talks = json!([{ "when_talked_to": { "reach": 2.0, "do": lines } }]);
    let game = support::game().resource("ore", 10).npc(
        "bram",
        8.0,
        json!({
            "does": talks,
            "drops": [{ "item": path("item", "ore"), "count": 7 }],
        }),
    );
    let mut editor = support::open(game, &scratch);
    let bram = path("npc", "bram");
    editor.open_path(&bram);
    let mut window = support::Window::tall();
    let left = |editor: &mut editor::app::Editor| {
        let file = file_of(editor, &bram);
        let lines = file.pointer("/does/0/when_talked_to/do").cloned();
        let lines = lines.and_then(|lines| Some(lines.as_array()?.len()));
        let drops = file["drops"].as_array().map_or(0, Vec::len);
        (lines.unwrap_or_default(), drops)
    };
    window.click(&mut editor, "Two.");
    window.type_text(&mut editor, "Well, ");
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(left(&mut editor), (2, 1), "the line is gone");
    window.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(left(&mut editor), (1, 1), "and then the one after it");

    window.click(&mut editor, "7");
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(
        left(&mut editor),
        (1, 0),
        "a row left by a second Escape too"
    );
}

#[test]
fn a_topic_another_thing_runs_stays_and_the_refusal_says_whose_step_runs_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let greets = json!({ "topics": { "greet": [{ "wait": { "seconds": 1 } }] } });
    let runs = json!({ "run": { "routine": path("routine", "errands"), "topic": "greet" } });
    let game = support::game().row("routine", "errands", greets).npc(
        "bram",
        8.0,
        json!({ "does": [{ "when_attacked": { "do": [runs] } }] }),
    );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "routine", "errands");
    let before = page.file(&mut editor);
    let heading = page.drawn.rect("# greet").expect("the topic's heading");
    let line = shown_list(&page, "/topics/greet").rows[0].rect;
    page.click(
        &mut editor,
        ui::egui::pos2(line.right() - 8.0, heading.center().y),
    );
    let told = support::refused(&mut editor).expect("the topic stays");
    assert_eq!(page.file(&mut editor), before);
    for why in ["runs the topic \"greet\"", "Have that step run another"] {
        assert!(told.contains(why), "{told}");
    }
}

#[test]
fn a_topic_taken_away_leaves_each_step_that_went_to_it_needing_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let goes = |topic: &str| json!({ "go_to": { "topic": topic } });
    let says = |text: &str| json!({ "say": { "text": text } });
    let asks = json!({ "choose": [
        { "label": "News?", "do": [goes("rumours")] },
        { "label": "Bye", "do": [goes("bye")] },
    ] });
    let talks = json!({
        "does": [{ "when_talked_to": { "reach": 2.0, "do": [says("Hello."), asks] } }],
        "topics": { "bye": [says("Bye.")], "rumours": [{ "wait": { "seconds": 1 } }, goes("bye")] },
    });
    let game = support::game().npc("bram", 8.0, talks);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let before = page.file(&mut editor);

    let heading = page.drawn.rect("# bye").expect("the topic's heading");
    let line = shown_list(&page, "/topics/bye").rows[0].rect;
    let cross = ui::egui::pos2(line.right() - 8.0, heading.center().y);
    page.click(&mut editor, cross);

    assert_eq!(support::refused(&mut editor), None);
    let file = page.file(&mut editor);
    let mut left = before.clone();
    left["topics"]
        .as_object_mut()
        .expect("topics")
        .remove("bye");
    left["topics"]["rumours"][1] = json!({ "go_to": {} });
    left["does"][0]["when_talked_to"]["do"][1]["choose"][1]["do"][0] = json!({ "go_to": {} });
    assert_eq!(file, left);
    let gone_to = shown_list(&page, "/topics/rumours").rows[1].step.as_ref();
    let lacks = gone_to.and_then(|step| step.lacks.as_deref());
    assert_eq!(lacks, Some("a topic"));
    let needs = editor::findings::needs(&mut editor, page.key()).unwrap_or_default();
    assert!(needs.contains("a topic for Go to in 2 places"), "{needs}");
    assert_eq!(steps_told(&editor), ["bram · # bye removed"]);

    editor.undo();
    assert_eq!(page.file(&mut editor), before, "one step brings all back");
}

#[test]
fn a_formula_line_takes_what_it_offers_by_the_keys_and_is_written_when_confirmed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let waits = json!({ "does": [{ "when_attacked": { "do": [{ "wait": { "seconds": 1 } }] } }] });
    let mut editor = support::open(support::game().npc("guard", 8.0, waits), &scratch);
    let mut page = Page::of(&mut editor, "npc", "guard");
    let row = shown_list(&page, "/when_attacked/do").rows[0].rect;
    page.click(&mut editor, row.right_center() - ui::egui::vec2(120.0, 0.0));
    let line = |page: &Page| {
        let mut lines = page.formulas.iter();
        let shown = lines.rfind(|line| line.pointer.ends_with("/wait/seconds"));
        shown
            .cloned()
            .unwrap_or_else(|| panic!("the line of the wait shows: {:?}", page.drawn))
    };
    let seconds = |page: &Page, editor: &mut editor::app::Editor| {
        let file = page.file(editor);
        let seconds = file.pointer("/does/0/when_attacked/do/0/wait/seconds");
        seconds.cloned().expect("the wait has its seconds")
    };
    let nothing = |_: &str| Vec::new();
    let names = Names::among(&nothing);
    let tree = |typed: &str| expression::read(typed, &names).expect("it reads");
    let type_over = |page: &mut Page, editor: &mut editor::app::Editor, typed: &str| {
        let at = line(page).rect.center();
        page.click(editor, at);
        page.press(editor, Key::A, Modifiers::COMMAND);
        page.type_text(editor, typed);
    };

    type_over(&mut page, &mut editor, "1 + lev");
    assert_eq!(line(&page).offers, ["level(who: actor): int"]);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(line(&page).text, "1 + level(");
    assert_eq!(line(&page).offers[..2], ["me: actor", "them: actor"]);
    page.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let taken = line(&page);
    assert_eq!(
        (taken.text.as_str(), taken.typing),
        ("1 + level(them)", true),
        "the key that confirms takes the offer the arrows lit, and the line keeps the keys"
    );
    assert_eq!(
        seconds(&page, &mut editor),
        json!(1),
        "nothing is written yet"
    );
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let written = seconds(&page, &mut editor);
    assert!(
        alike(&written, &tree("1 + level(them)")),
        "with no offer left to take, the key that confirms writes the line: {written}"
    );

    type_over(&mut page, &mut editor, "lev");
    page.press(&mut editor, Key::Tab, Modifiers::NONE);
    let taken = line(&page);
    assert_eq!(
        (taken.text.as_str(), taken.typing),
        ("level(", true),
        "the key that moves on takes the first offer"
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    let kept = seconds(&page, &mut editor);
    assert!(
        alike(&kept, &tree("1 + level(them)")),
        "the key that cancels leaves what was written: {kept}"
    );

    type_over(&mut page, &mut editor, "them");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let shown = line(&page);
    assert_eq!(shown.text, "them", "what the field can't take stays");
    let kept = seconds(&page, &mut editor);
    assert!(alike(&kept, &tree("1 + level(them)")), "the file: {kept}");
    let why = "A number goes here, not an actor";
    assert!(page.drawn.rect(why).is_some(), "with why: {:?}", page.drawn);
    if !shown.typing {
        page.click(&mut editor, shown.rect.center());
    }
    page.type_text(&mut editor, "x");
    assert_eq!(line(&page).text, "themx");
    assert!(
        page.drawn.rect(why).is_none(),
        "the refusal goes as the line is corrected: {:?}",
        page.drawn
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    if line(&page).typing {
        page.press(&mut editor, Key::Escape, Modifiers::NONE);
    }
    assert_eq!(line(&page).text, "1 + level(them)", "until it is left");

    type_over(&mut page, &mut editor, "level(");
    let them = page.drawn.at("them: actor");
    page.click(&mut editor, them);
    let taken = line(&page);
    assert_eq!((taken.text.as_str(), taken.typing), ("level(them)", true));

    type_over(&mut page, &mut editor, "armo");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(line(&page).text, "armor(", "a stat is taken like a word");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(line(&page).text, "armor(me)", "and so is whose it is");

    type_over(&mut page, &mut editor, "");
    page.press(&mut editor, Key::Backspace, Modifiers::NONE);
    assert!(line(&page).offers.is_empty(), "nothing is asked for");
    page.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    let every = line(&page).offers;
    for (signature, fits) in [
        ("level(who: actor): int", true),
        ("hour: number", true),
        ("me: actor", false),
        ("in_combat(who: actor): bool", false),
    ] {
        let listed = every.iter().any(|offer| offer == signature);
        assert_eq!(listed, fits, "{signature} where a number goes: {every:?}");
    }
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    let closed = line(&page);
    assert!(
        closed.offers.is_empty() && closed.typing,
        "the list alone is closed"
    );

    type_over(&mut page, &mut editor, "levle(me) + 1");
    let mistaken = line(&page);
    assert_eq!(mistaken.offers, ["level"], "{:?}", mistaken.wrong);
    let right = page.drawn.at("level");
    page.click(&mut editor, right);
    let mended = line(&page);
    assert_eq!(
        (mended.text.as_str(), mended.wrong),
        ("level(me) + 1", None)
    );
}

/// The marks over whoever is talked to are picked from those the game has, by what each is called.
#[test]
fn the_marks_of_a_talk_are_picked_from_the_games_by_what_they_are_called() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talks = json!({ "does": [{ "when_talked_to": {
        "reach": 2.0, "marks": ["news"], "do": [{ "say": { "text": "Hello." } }],
    } }] });
    let mut editor = support::open(support::game().npc("bram", 8.0, talks), &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let marks = "/does/0/when_talked_to/marks";
    let place = PagePlace {
        file: path("npc", "bram"),
        pointer: marks.to_owned(),
    };
    editor.open_at(&place, false);
    page.settle(&mut editor);
    assert_eq!(said_in(&page, marks), ["News"]);

    page.add_to(&mut editor, marks);
    let second = |page: &Page| shown_list(page, marks).rows[1].clone();
    let begun = second(&page).said;
    page.click_on(&mut editor, &begun);
    page.click_on(&mut editor, "Talking");

    assert_eq!(second(&page).said, "Talking");
    let file = page.file(&mut editor);
    assert_eq!(file.pointer(marks), Some(&json!(["news", "talking"])));
    assert_eq!(support::refused(&mut editor), None);
}

/// A line at hand is styled, paused and answered from the boxes over and under its own.
#[test]
fn a_line_at_hand_wears_one_style_of_each_sort_holds_pauses_and_takes_an_answer() {
    let scratch = tempfile::tempdir().expect("scratch");
    let run = json!([{ "say": { "text": "Run, now." } }]);
    let talks = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": run } }] });
    let mut editor = support::open(support::game().npc("bram", 8.0, talks), &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let list = "/when_talked_to/do";
    let written = |page: &Page, editor: &mut editor::app::Editor| {
        let file = page.file(editor);
        let text = file.pointer(&format!("/does/0{list}/0/say/text"));
        text.and_then(Value::as_str).expect("its words").to_owned()
    };
    let row = shown_list(&page, list).rows[0].rect;
    page.click(&mut editor, row.right_center() - ui::egui::vec2(120.0, 0.0));
    let words = page.drawn.at("Run, now.");
    page.click(&mut editor, words);
    page.press(&mut editor, Key::Home, Modifiers::NONE);
    for _ in "Run".chars() {
        page.press(&mut editor, Key::ArrowRight, Modifiers::SHIFT);
    }
    for (sort, worn, style, left) in [
        ("Ink", "none", "Danger", "<danger>Run</danger>, now."),
        (
            "Voice",
            "none",
            "Slow",
            "<danger><slow>Run</slow></danger>, now.",
        ),
        (
            "Voice",
            "Slow",
            "Shout",
            "<danger><shout>Run</shout></danger>, now.",
        ),
        ("Ink", "Danger", "Danger", "<shout>Run</shout>, now."),
    ] {
        let opens = page.drawn.following(sort, worn);
        page.click(&mut editor, opens);
        page.click_on(&mut editor, style);
        assert_eq!(written(&page, &mut editor), left, "{sort}: {style}");
    }

    page.click_on(&mut editor, "Pause");
    let paused = |seconds: &str| format!("<shout>Run</shout><pause>{seconds}</pause>, now.");
    assert_eq!(written(&page, &mut editor), paused("0.5"));
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.type_text(&mut editor, "1.5");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(written(&page, &mut editor), paused("1.5"), "its length");

    let words = page.drawn.rect(&paused("1.5")).expect("the line");
    page.click(&mut editor, words.right_center() - ui::egui::vec2(1.0, 0.0));
    page.type_text(&mut editor, "!");
    page.click(&mut editor, ui::egui::pos2(4.0, 4.0));
    assert_eq!(
        written(&page, &mut editor),
        format!("{}!", paused("1.5")),
        "a click lands where it was pressed, whatever it brings in sight"
    );

    let words = page.drawn.at(&format!("{}!", paused("1.5")));
    page.click(&mut editor, words);
    page.press(&mut editor, Key::End, Modifiers::NONE);
    for _ in ", now.!".chars() {
        page.press(&mut editor, Key::ArrowLeft, Modifiers::NONE);
    }
    page.press(&mut editor, Key::Backspace, Modifiers::NONE);
    page.click(&mut editor, ui::egui::pos2(4.0, 4.0));
    assert_eq!(
        written(&page, &mut editor),
        "<shout>Run</shout>, now.!",
        "the key that takes a letter off takes the pause whole"
    );

    page.click_on(&mut editor, "Answer");
    page.type_text(&mut editor, "Where?");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let file = page.file(&mut editor);
    let answer = file.pointer(&format!("/does/0{list}/1/choose/0/label"));
    assert_eq!(answer, Some(&json!("Where?")), "{file}");
}

/// A step is found by what it acts on, wherever it holds it: a thing where a formula could stand
/// and one named a level down.
#[test]
fn a_step_is_found_by_the_thing_typed_wherever_the_step_holds_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let kind = json!({ "name": "fire", "icon": "icons/flame.png", "harmful": true });
    let burning = json!({
        "name": "Burning",
        "icon": "icons/flame.png",
        "kind": "fire",
        "description": "It burns",
    });
    let mut soaked = burning.clone();
    soaked["name"] = json!("Soaked");
    let game = one_skill()
        .row("status_types", "fire", kind)
        .row("status_effect", "burning", burning)
        .vfx("burning_trail")
        .resource("boots", 1)
        .row("status_effect", "drizzle", soaked.clone())
        .row("status_effect", "flood", soaked);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "strike");
    let list = "/when_used/do";
    let add = shown_list(&page, list).add.expect("what adds a step");
    page.click(&mut editor, add.center());
    page.run(&mut editor, vec![ui::egui::Event::Text("burn".to_owned())]);
    page.settle(&mut editor);
    let drawn = page.drawn.0.iter();
    let offered: Vec<&str> = drawn.filter_map(|(text, _)| text.lines().next()).collect();
    for title in ["Give Burning", "Remove Burning"] {
        assert!(offered.contains(&title), "{title}: {offered:?}");
    }
    let shown = |title: &&str| title.starts_with("Show ") && title.contains("urning");
    assert!(offered.iter().any(shown), "its effect too: {offered:?}");

    let trail = |title: &str| {
        let mut said = offered.iter().filter(|said| said.contains("urning"));
        said.position(|said| said.starts_with(title))
    };
    let (shows, moves) = (trail("Show "), trail("Move · "));
    assert!(
        moves.is_some() && shows < moves,
        "a step about it is first: {offered:?}"
    );

    let removes = page.drawn.choice("Remove Burning");
    page.click(&mut editor, removes);
    let steps = page.file(&mut editor);
    let steps = steps.pointer("/does/0/when_used/do").cloned();
    let removes =
        json!({ "remove": { "statuses": { "status": path("status_effect", "burning") } } });
    assert_eq!(
        steps,
        Some(json!([removes])),
        "written with the thing in place"
    );

    let add = shown_list(&page, list).add.expect("what adds a step");
    page.click(&mut editor, add.center());
    page.type_text(&mut editor, "boots");
    for title in ["Put boots on", "Take boots off"] {
        let is = |text: &str| text.lines().next() == Some(title);
        assert!(page.drawn.any(is), "{title}: {:?}", page.drawn);
    }
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.type_text(&mut editor, "soak");
    for file in ["drizzle", "flood"] {
        let file = path("status_effect", file);
        let told = format!("Give Soaked\n{} · ", file.trim_end_matches(".json"));
        let is = |text: &str| text.starts_with(&told);
        assert!(page.drawn.any(is), "which of one name: {:?}", page.drawn);
    }
}

/// What an effect lets whoever shows it set is a line a formula is typed on, by the name the effect
/// gives it.
#[test]
fn a_value_an_effect_takes_is_worked_out_by_the_step_that_shows_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let shows = json!({ "effect": path("effect", "slash"), "params": { "angle": 45 } });
    let game = one_skill()
        .vfx("slash")
        .edit("effect", "slash", |slash| {
            slash["params"] = json!({ "angle": 30.0, "tilt": 5.0 })
        })
        .edit("skill", "strike", |strike| {
            strike["does"] = json!([{ "when_used": { "do": [{ "show": { "play": shows } }] } }]);
        });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "strike");
    let row = shown_list(&page, "/when_used/do").rows[0].rect;
    page.click(&mut editor, row.center());
    for (value, typed) in [("angle", "level(me) * 10"), ("tilt", "power * 10")] {
        let at = format!("/play/params/{value}");
        let line = page
            .formulas
            .iter()
            .find(|line| line.pointer.ends_with(&at));
        let line = line.unwrap_or_else(|| panic!("{value} is typed on a line: {:?}", page.drawn));
        let (pointer, center) = (line.pointer.clone(), line.rect.center());
        page.type_at(&mut editor, center, typed);
        assert_eq!(support::refused(&mut editor), None, "{typed}");
        let file = page.file(&mut editor);
        assert!(
            file.pointer(&pointer).is_some_and(Value::is_object),
            "{typed}: {file}"
        );
    }
}

/// A part of a whole is told and typed in percent, with the sign or without it. Where all of it is a
/// kind of its own, that is picked in place of the percentage, which is typed at once when it is
/// picked again.
#[test]
fn a_share_is_told_and_typed_in_percent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let tough = json!({ "while_active": [{ "resist": { "by": 0.5 } }] });
    let mut editor = support::open(support::game().npc("guard", 8.0, tough), &scratch);
    let mut page = Page::of(&mut editor, "npc", "guard");
    let row = shown_list(&page, "/while_active").rows[0].clone();
    assert!(row.said.contains("50 percent"), "{}", row.said);
    page.click(&mut editor, row.rect.center());
    for (typed, by, told) in [
        ("25%", json!(0.25), "25"),
        ("30", json!(0.3), "30"),
        ("12.5 %", json!(0.125), "12.5"),
        ("-5%", json!(-0.05), "-5"),
    ] {
        let mut lines = page.formulas.iter();
        let line = lines.rfind(|line| line.pointer.ends_with("/resist/by"));
        let at = line.expect("its line").rect.center();
        page.click(&mut editor, at);
        page.press(&mut editor, Key::A, Modifiers::COMMAND);
        page.type_text(&mut editor, typed);
        page.press(&mut editor, Key::Enter, Modifiers::NONE);
        assert_eq!(support::refused(&mut editor), None, "{typed}");
        let file = page.file(&mut editor);
        assert_eq!(file["while_active"][0]["resist"]["by"], by, "{typed}");
        let mut lines = page.formulas.iter();
        let line = lines.rfind(|line| line.pointer.ends_with("/resist/by"));
        assert_eq!(line.expect("its line").text, told, "{typed}");
    }

    let by = |page: &Page, editor: &mut editor::app::Editor| {
        page.file(editor)["while_active"][0]["resist"]["by"].clone()
    };
    let typed_in = |page: &Page| {
        let mut lines = page.formulas.iter();
        lines.any(|line| line.pointer.ends_with("/resist/by"))
    };
    page.switch(&mut editor, "Percentage", "Immune");
    assert_eq!(by(&page, &mut editor), json!("immune"));
    assert!(!typed_in(&page), "nothing to type: {:?}", page.drawn);
    page.switch(&mut editor, "Immune", "Percentage");
    page.type_text(&mut editor, "40");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(by(&page, &mut editor), json!(0.4));
}

/// Whatever kind of thing an input names, a step that takes one of the kind lists the input before
/// the game's own, though the step lacks the thing until then; and the row beside it reads as its
/// own file has it all the while, as does how a command is typed.
#[test]
fn a_step_takes_an_input_wherever_it_takes_a_thing_of_the_inputs_kind() {
    let shows = json!({ "show_item": { "item": { "type": "input", "input": "shown" } } });
    for (table, takes, word, body, field, fitting) in [
        (
            "command",
            "item",
            "give",
            json!({}),
            "item",
            &["shown", "what"][..],
        ),
        (
            "command",
            "npc",
            "spawn",
            json!({ "spread": 1.0 }),
            "npc",
            &["what"],
        ),
        (
            "command",
            "status_effect",
            "apply",
            json!({ "for": 1 }),
            "status",
            &["what"],
        ),
        ("routine", "sound", "sound", json!({}), "sound", &["what"]),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let lacking = json!({ word: body });
        let thing = if table == "command" {
            json!({
                "inputs": [{ "name": "shown", "takes": "item" }, { "name": "what", "takes": takes }],
                "does": [{ "when_sent": { "do": [lacking, shows] } }],
            })
        } else {
            json!({
                "asks": { "what": { "label": "What", "takes": takes } },
                "does": [{ "when_started": { "do": [lacking] } }],
            })
        };
        let game = support::game()
            .resource("ore", 10)
            .row(table, "asks", thing);
        let mut editor = support::open_as_is(game, &scratch);
        let mut page = Page::of(&mut editor, table, "asks");
        let said = said_in(&page, "/do");
        let reads_as_told = |page: &Page| {
            let now = said_in(page, "/do");
            assert_eq!(now[1..], said[1..], "{takes}: whatever its neighbour lacks");
            assert!(now[1..].iter().all(|row| row == "show me shown"), "{now:?}");
            if table == "command" {
                let typed = page.drawn.rect("/asks <shown>, <what>");
                assert!(typed.is_some(), "how it is typed: {:?}", page.drawn);
            }
        };
        reads_as_told(&page);

        let row = shown_list(&page, "/do").rows[0].rect;
        page.click(&mut editor, row.right_center() - ui::egui::vec2(120.0, 0.0));
        page.click_on(&mut editor, "Choose…");
        let open = page.picker.as_ref().expect("the list of what it takes");
        let first = open
            .rows
            .iter()
            .take_while(|row| row.group.as_deref() == Some("Inputs"));
        let first: Vec<&str> = first.map(|row| row.name.as_str()).collect();
        assert_eq!(first, fitting, "{takes}");
        page.pick(&mut editor, "what");
        let what = json!({ "type": "input", "input": "what" });
        let held = |editor: &mut editor::app::Editor, page: &Page| {
            let file = page.file(editor);
            let heading = file["does"][0].as_object().expect("a heading");
            let steps = heading.values().next().expect("its steps");
            steps["do"][0][word].get(field).cloned()
        };
        assert_eq!(held(&mut editor, &page), Some(what), "{takes}: picked");
        support::settled(&mut editor);
        reads_as_told(&page);
    }
}

/// What is typed takes the step it names before any other that only holds it, and that step stands
/// above whatever could be made by the name typed.
#[test]
fn a_steps_own_word_takes_that_step_first() {
    let scratch = tempfile::tempdir().expect("scratch");
    let waits = json!({ "does": [{ "when_attacked": { "do": [{ "wait": { "seconds": 1 } }] } }] });
    let game = support::game().npc("guard", 8.0, waits).vfx("drift");
    let mut editor = support::open(game, &scratch);
    let list = "/when_attacked/do";
    let mut page = Page::of(&mut editor, "npc", "guard");
    let add = shown_list(&page, list).add.expect("what adds a step");
    page.click(&mut editor, add.center());
    page.type_text(&mut editor, "drif");
    let drawn = page.drawn.0.iter();
    let titles: Vec<&str> = drawn.filter_map(|(text, _)| text.lines().next()).collect();
    let place = |wanted: &str| titles.iter().position(|title| *title == wanted);
    let (acts, makes) = (place("Show Drift"), place("New effect “drif”"));
    assert!(acts.is_some() && acts < makes, "{titles:?}");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    for word in ["if", "take", "say"] {
        let mut page = Page::of(&mut editor, "npc", "guard");
        add_step(&mut page, &mut editor, list, word);
        let rows = &shown_list(&page, list).rows;
        let last = rows.last().and_then(|row| row.step.as_ref()?.kind.clone());
        assert_eq!(last.as_deref(), Some(word), "{:?}", said_in(&page, list));
    }
}

/// A move a step asks for says how many bodies play something of their own for it, and unfolded
/// what each of them plays.
#[test]
fn a_move_a_step_asks_for_says_which_bodies_play_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let lunges = json!([{ "when_used": { "do": [{ "animate": { "move": "lunge" } }] } }]);
    let game = one_skill()
        .body("elf", 1.5)
        .plays("elf", json!({ "lunge": "attack" }))
        .edit("skill", "strike", |skill| skill["does"] = lunges);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "strike");
    let step = shown_list(&page, "/when_used/do").rows[0].rect;
    page.click(&mut editor, step.center());

    let told = |page: &Page, part: &str| {
        let mut drawn = page.drawn.0.iter();
        drawn.find_map(|(text, _)| text.contains(part).then(|| text.clone()))
    };
    let plays = told(&page, "bodies play lunge").expect("who plays it");
    assert!(plays.starts_with("1 of "), "{plays}");
    assert!(plays.ends_with("The others play their attack."), "{plays}");
    assert_eq!(told(&page, "Always →"), None, "folded");

    page.click_on(&mut editor, "What each body plays");
    assert!(told(&page, "Always → attack").is_some(), "{:?}", page.drawn);
}

/// The shape of what the row written with `word` holds, among the rows of the lists of what a
/// thing does.
fn shape_of(word: &str) -> Option<(&'static Value, &'static Value)> {
    let root = schema::of_type::<Behaviour>();
    let mut found = None;
    walk(
        root,
        schema::resolve(root, root),
        &mut HashSet::new(),
        &mut |one| {
            if found.is_none()
                && let Some((written, shape)) = schema::only_field(one)
                && written == word
            {
                found = Some(shape);
            }
        },
    );
    found.map(|shape| (root, shape))
}

/// Every shape `shape` holds, itself among them, each once.
fn walk<'a>(
    root: &'a Value,
    shape: &'a Value,
    seen: &mut HashSet<*const Value>,
    see: &mut impl FnMut(&'a Value),
) {
    let shape = schema::resolve(root, shape);
    if !seen.insert(std::ptr::from_ref(shape)) {
        return;
    }
    see(shape);
    for one in schema::alternatives(shape) {
        walk(root, one, seen, see);
    }
    for (_, field) in schema::properties(shape) {
        walk(root, field, seen, see);
    }
    match schema::kind(root, shape) {
        SchemaKind::Array(items) | SchemaKind::Map(items) => walk(root, items, seen, see),
        _ => {}
    }
}

/// Whether `shape`, or a shape it is one of or holds a list of, has the field `named`: `a.b` a
/// field of a field.
fn has_field(root: &Value, shape: &Value, named: &str) -> bool {
    let (first, rest) = named
        .split_once('.')
        .map_or((named, None), |(a, b)| (a, Some(b)));
    let shape = schema::non_null(root, shape);
    let own = schema::property(shape, first);
    if !own.is_null() {
        return rest.is_none_or(|rest| has_field(root, own, rest));
    }
    let among = schema::alternatives(shape).iter();
    let items = match schema::kind(root, shape) {
        SchemaKind::Array(items) => Some(items),
        _ => None,
    };
    among.chain(items).any(|one| has_field(root, one, named))
}

#[test]
fn every_row_reads_as_a_sentence_of_fields_its_kind_has() {
    engine::systems::registry();
    let known = Vocabulary::get();
    let mut wrong = Vec::new();
    for (words, said) in [
        (known.step_names().collect::<Vec<_>>(), row::STEPS),
        (known.trigger_names().collect(), row::HEADINGS),
        (known.row_names().collect(), row::ROWS),
    ] {
        for word in &words {
            if !said.iter().any(|said| said.word == *word) {
                wrong.push(format!("{word} has no sentence"));
            }
        }
        for said in said {
            if !words.contains(&said.word) {
                wrong.push(format!("{} is no word of the game", said.word));
            }
            if serde_json::from_str::<Value>(said.starts).is_err() {
                wrong.push(format!("{} starts with what doesn't read", said.word));
            }
        }
    }
    for (word, field) in row::fields_named() {
        match shape_of(word) {
            Some((root, shape)) if has_field(root, shape, &field) => {}
            Some(_) => wrong.push(format!("{word} has no {field}")),
            None => wrong.push(format!("{word} is in no list")),
        }
    }
    let no_name = [
        "at", "by", "for", "from", "holds", "in", "of", "to", "toward", "turns", "until", "within",
    ];
    for said in row::STEPS.iter().chain(row::HEADINGS).chain(row::ROWS) {
        let (root, shape) = shape_of(said.word).expect("its shape");
        let needs = schema::required(schema::non_null(root, shape));
        for lacks in &needs {
            let others = needs.iter().filter(|field| *field != lacks);
            let body: Value = others
                .map(|field| ((*field).to_owned(), json!(1)))
                .collect();
            let told = row::lacked(root, shape, &body).unwrap_or_default();
            let named = told
                .split_once(' ')
                .map_or(told.as_str(), |(_, named)| named);
            if no_name.contains(&named) {
                wrong.push(format!("{} without {lacks} needs {told:?}", said.word));
            }
        }
    }
    for said in row::BRANCHES {
        let fields: Value = serde_json::from_str(said.starts).expect("its start reads");
        let (root, shape) = shape_of(said.word).expect("its step");
        for field in fields.as_object().expect("an object").keys() {
            if !has_field(root, shape, field) {
                wrong.push(format!("a row of {} has no {field}", said.word));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A tree of the word `variant` describes: what a fresh one holds, with a thing of the game
/// wherever it names one, and for the words a fresh tree of which says nothing, one that does.
fn sample(root: &Value, variant: &schema::SchemaVariant, nearby: Nearby) -> Value {
    let said = match variant.tag.as_str() {
        "about" => Some(
            json!({ "type": "about", "who": { "type": "them" }, "value": { "type": "level" } }),
        ),
        "kept" => Some(json!({ "type": "kept", "kept": "target" })),
        "input" => Some(json!({ "type": "input", "input": "amount" })),
        "and" | "or" => Some(json!({ "type": variant.tag, "of": [true, false] })),
        "count" => Some(json!({ "type": "count", "of": { "type": "kept", "kept": "target" } })),
        _ => None,
    };
    if let Some(said) = said {
        return said;
    }
    let mut tree = schema::variant_template(root, variant, nearby);
    for (name, field) in schema::properties(variant.schema) {
        if let Some(takes) = ComesTo::on(field).filter(|_| tree.get(name.as_str()).is_some()) {
            tree[name.as_str()] = match takes.types.first() {
                Some(ValueType::Boolean) => json!(true),
                Some(ValueType::Integer | ValueType::Number) => json!(1),
                _ => json!({ "type": "me" }),
            };
            continue;
        }
        let held = schema::non_null(root, field);
        let listed = match schema::kind(root, held) {
            SchemaKind::Array(items) => schema::table_of(schema::non_null(root, items)),
            _ => None,
        };
        let within = schema::properties(held)
            .into_iter()
            .find_map(|(inner, shape)| {
                Some((inner, schema::table_of(schema::non_null(root, shape))?))
            });
        if let Some(table) = schema::table_of(held) {
            tree[name.as_str()] = json!(path(table, "sample"));
        } else if let Some(table) = listed {
            tree[name.as_str()] = json!([path(table, "sample")]);
        } else if let Some((inner, table)) = within {
            let mut block = serde_json::Map::new();
            block.insert(inner.clone(), json!(path(table, "sample")));
            tree[name.as_str()] = Value::Object(block);
        }
    }
    tree
}

/// Whether two trees are the same, a whole number being the same however it is written.
fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(name, held)| b.get(name).is_some_and(|other| alike(held, other)))
        }
        (a, b) => a == b,
    }
}

#[test]
fn a_formula_typed_on_the_line_reads_back_as_the_same_tree_for_every_word() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let project = support::settled(&mut editor);
    let things = |table: &str| vec![path(table, "sample")];
    let input = |(name, takes): (&str, &str)| InputName {
        name: name.to_owned(),
        takes: Takes::named(takes).expect("something an input takes"),
    };
    let names = Names {
        kept: Some(
            ["target", "spot"]
                .map(|name| KeptHere {
                    name: name.to_owned(),
                    comes: Comes::Anything,
                })
                .to_vec(),
        ),
        inputs: [
            ("amount", "number"),
            ("a_player", "player_here"),
            ("a_prop", "prop"),
        ]
        .map(input)
        .to_vec(),
        times: vec!["Night".to_owned()],
        ..Names::among(&things)
    };
    let nearby = Nearby {
        files: &project.files,
        from: None,
        loaded: project.content.as_ref(),
    };
    let root = schema::of_type::<Formula>();
    let words = schema::tagged_variants(root, root);
    let typed: Vec<&str> = expression::words_typed().collect();
    let mut wrong = Vec::new();
    for word in Vocabulary::get().word_names() {
        if !typed.contains(&word) {
            wrong.push(format!("{word} can't be typed"));
            continue;
        }
        let Some(variant) = words.iter().find(|variant| variant.tag == word) else {
            wrong.push(format!("{word} is in no formula"));
            continue;
        };
        let tree = sample(root, variant, nearby);
        let Some(line) = expression::typed(&tree, &names) else {
            wrong.push(format!("{word} is typed as nothing: {tree}"));
            continue;
        };
        match expression::read(&line, &names) {
            Ok(read) if alike(&read, &tree) => {}
            Ok(read) => wrong.push(format!("{word}: {line} reads as {read}, not {tree}")),
            Err(refused) => wrong.push(format!("{word}: {line} is refused, {}", refused.said)),
        }
    }
    for (line, tree) in [
        (
            "1 + 2 * 3",
            "{\"type\":\"+\",\"a\":1,\"b\":{\"type\":\"*\",\"a\":2,\"b\":3}}",
        ),
        (
            "(1 + 2) * 3",
            "{\"type\":\"*\",\"a\":{\"type\":\"+\",\"a\":1,\"b\":2},\"b\":3}",
        ),
        ("12", "12"),
        ("spot", "{\"type\":\"kept\",\"kept\":\"spot\"}"),
        ("yes", "true"),
    ] {
        let tree: Value = serde_json::from_str(tree).expect("the tree reads");
        match expression::read(line, &names) {
            Ok(read) if alike(&read, &tree) => {}
            Ok(read) => wrong.push(format!("{line} reads as {read}, not {tree}")),
            Err(refused) => wrong.push(format!("{line} is refused, {}", refused.said)),
        }
    }
    for (line, stretch) in [
        ("1 + helth(them)", "helth"),
        ("level >", ">"),
        ("2 * (3", "(3"),
    ] {
        match expression::read(line, &names) {
            Ok(read) => wrong.push(format!("{line} reads, as {read}")),
            Err(refused) if line[refused.at.clone()].trim() != stretch => wrong.push(format!(
                "{line} is wrong at {:?}, not at {stretch:?}",
                &line[refused.at]
            )),
            Err(_) => {}
        }
    }
    let (_, offers) = expression::offers("nig", 3, &names, false);
    if !offers.iter().any(|offer| offer.types == "during(Night)") {
        wrong.push("a time of day begun is not offered".to_owned());
    }
    for (line, input) in [("resources(", "a_prop"), ("level(", "a_player")] {
        let (_, offers) = expression::offers(line, line.len(), &names, false);
        if !offers.iter().any(|offer| offer.signature.name == input) {
            wrong.push(format!("{input} is not offered after {line}: {offers:?}"));
        }
    }
    let bare = expression::read("night", &names).err();
    if bare.and_then(|wrong| wrong.nearest).as_deref() != Some("during(Night)") {
        wrong.push("a time of day by itself doesn't say how it is asked for".to_owned());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_line_typed_with_a_brace_a_tag_and_a_contraction_is_said_as_typed() {
    let plain = |text: &str| LinePart::Words {
        text: text.to_owned(),
        fx: Vec::new(),
    };
    let danger = |text: &str| LinePart::Words {
        text: text.to_owned(),
        fx: vec![TextFx::Ink(TextInk::Danger)],
    };
    for (typed, spans) in [
        (
            "Use { here <danger>now</danger>, don't wait",
            vec![plain("Use { here "), danger("now"), plain(", don't wait")],
        ),
        (
            "It's '{' they say'<danger>run</danger>",
            vec![plain("It's '{' they say'"), danger("run")],
        ),
        (
            "a < b > c, <b>bold</b>",
            vec![plain("a < b > c, <b>bold</b>")],
        ),
        ("don'", vec![plain("don'")]),
    ] {
        let source = Line::typed(typed).source();
        let read = Line::read(&source).unwrap_or_else(|wrong| {
            panic!("{typed} is written as {source}, which doesn't read: {wrong}")
        });
        assert_eq!(read.0, spans, "{typed} as {source}");
        assert_eq!(read.shown(), typed, "what the box shows of {source}");
    }
    let valued = Line::typed("Hello {name}, <slow>wait</slow><pause>0.5</pause>").source();
    let read = Line::read(&valued).expect("it reads");
    let named = read.0.iter().filter_map(|part| match part {
        LinePart::Named { name, .. } => Some(name.as_str()),
        _ => None,
    });
    assert_eq!(named.collect::<Vec<_>>(), ["name"], "{valued}");
}
