use std::cell::RefCell;
use std::collections::BTreeMap;

use editor::app::Editor;
use editor::shown;
use editor::views::body::{self, plays, strip};
use engine::core::content::{ModelRef, fields_file};
use engine::core::geometry::Capsule;
use engine::core::units::{Meters, MetersPerSec, Millis, Seconds};
use engine::systems::actor::BodyDef;
use engine::systems::actor::body::{
    BodyHand, BodyHitbox, BorrowedClips, ClipMarks, ClipTurns, PlantedFeet, Play, Point,
};
use engine::systems::actor::skeleton::{ClipName, JointName, PlayName};
use engine::systems::actor::stance::StanceRow;
use serde_json::json;
use testkit::{path, piece_file};
use ui::egui;

use crate::page::Page;
use crate::support::{self, Frames, click, drag, key};

const BODY: &str = "dummy";
const SWORD: &str = "sword";

fn game() -> testkit::Game {
    let mut clips = testkit::body_clips();
    clips.extend([("slash", Seconds(0.5)), ("squat", Seconds(0.8))]);
    support::game()
        .stance(SWORD, "main_hand")
        .body_of(BODY, &clips, json!({}))
}

#[test]
fn each_edit_of_the_bodys_view_lands_in_its_file() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let key = path("body", BODY);

    let marks = ClipMarks {
        hit: Some(Millis(120.0)),
        steps: vec![Millis(300.0), Millis(40.0)],
        pace: Some(MetersPerSec(Meters(1.4))),
        sounds: Vec::new(),
    };
    let slash = ClipName::new("slash");
    assert!(strip::set_marks(&mut editor, &key, &slash, marks.clone()));
    let kept = body_of(&mut editor, &key).marks[&slash].clone();
    assert_eq!(
        kept.steps,
        [Millis(40.0), Millis(300.0)],
        "in order of time"
    );
    assert_eq!((kept.hit, kept.pace), (marks.hit, marks.pace));

    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let mut laid_out = |editor: &mut Editor, events: Vec<egui::Event>| {
        let told = RefCell::new(None);
        frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            body::show(editor, ui, &key);
            told.replace(Some(shown::pass(ui.ctx())));
        });
        let pass = told.take().expect("a frame was drawn");
        let handles = pass.preview.expect("the body is on its stage").handles;
        let strip = pass.strip.expect("the clip on the stage has its strip");
        (strip, handles)
    };
    let clip = ClipName::new(laid_out(&mut editor, Vec::new()).0.clip);
    let stepped = ClipMarks {
        steps: vec![Millis(100.0)],
        ..ClipMarks::default()
    };
    assert!(strip::set_marks(&mut editor, &key, &clip, stepped));
    let (before, _) = laid_out(&mut editor, Vec::new());
    let step = before.marks[0].at;
    let there = step + egui::vec2(120.0, 0.0);
    for events in drag(step, there) {
        laid_out(&mut editor, events);
    }
    let (after, _) = laid_out(&mut editor, Vec::new());
    let moved = body_of(&mut editor, &key).marks[&clip].steps[0];
    assert!(
        moved > Millis(100.0) && (after.marks[0].at.x - there.x).abs() < 10.0,
        "a mark comes along with the pointer that pressed it: {moved:?}"
    );
    assert_eq!(
        after.playing, before.playing,
        "and the playhead is not taken"
    );

    for (moves, by) in [
        ("Hitbox height", egui::vec2(0.0, -40.0)),
        ("Hitbox radius", egui::vec2(25.0, 0.0)),
    ] {
        let mut stands = |events| {
            let (_, handles) = laid_out(&mut editor, events);
            let handle = handles.into_iter().find(|handle| handle.moves == moves);
            handle.expect("the hitbox has its handles").at
        };
        let from = stands(Vec::new());
        for events in drag(from, from + by) {
            stands(events);
        }
        let moved = stands(Vec::new());
        assert!(
            moved.distance(from + by) < 3.0,
            "{moves} comes along with the pointer that pressed it: {from} by {by} to {moved}"
        );
    }

    assert!(plays::add_stance(&mut editor, &key, SWORD));
    let struck = cell(Some(SWORD), "slash");
    let one = Play::Clip(slash.clone());
    let combo = Play::Turns(Box::new(ClipTurns {
        clips: ["slash", "attack"].map(ClipName::new).to_vec(),
        in_turn: true,
        ..ClipTurns::default()
    }));
    for play in [one, combo] {
        assert!(plays::set_play(
            &mut editor,
            &key,
            &struck,
            Some(play.clone())
        ));
        assert_eq!(in_stance(&mut editor, &key, "slash"), Some(play));
    }
    assert!(plays::set_play(&mut editor, &key, &struck, None));
    assert_eq!(
        in_stance(&mut editor, &key, "slash"),
        None,
        "a play taken away falls back to what the body plays always"
    );

    let hitbox = Capsule {
        radius: Meters(0.4),
        height: Meters(2.1),
    };
    assert!(body::set_hitbox(&mut editor, &key, hitbox));
    let kept: BodyHitbox = body_of(&mut editor, &key).hitbox;
    assert_eq!(Capsule::from(kept), hitbox);
    body::ensure_view(&mut editor, &key);
    let none = Capsule {
        radius: Meters(0.0),
        ..hitbox
    };
    assert!(!body::set_hitbox(&mut editor, &key, none));
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let drawn = frames.run(Vec::new(), |ui| body::show(&mut editor, ui, &key));
    assert!(
        drawn.any(|text| text.contains("out of range")),
        "why it can't be stands at the hitbox: {drawn:?}"
    );

    let third = BodyHand {
        name: "tail".to_owned(),
        at: Point::on("body"),
        mirrored: true,
        strap: None,
        clasp: None,
    };
    let edit = editor::project::ContentEdit::new("A third hand");
    let added = third.clone();
    assert!(editor.change(edit, &key, move |body: &mut BodyDef| {
        body.hands.insert(0, added);
        Ok(())
    }));
    assert_eq!(body_of(&mut editor, &key).hands[0], third);
}

#[test]
fn a_leg_that_is_no_chain_down_the_model_is_told() {
    for (leg, fits) in [(["hand.r", "body"], false), (["body", "hand.r"], true)] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let edit = editor::project::ContentEdit::new("Plant its feet");
        editor.change(edit, &path("body", BODY), move |body: &mut BodyDef| {
            body.feet = Some(PlantedFeet {
                legs: vec![leg.map(JointName::new).to_vec()],
                stride: Meters(0.5),
                lift: Meters(0.1),
                step: Seconds(0.2),
                settle: Seconds(0.12),
                rise: Meters(0.5),
                pitch: 0.5,
                roll: 0.0,
                lead: 0.5,
                gait: None,
                during: None,
                more: Vec::new(),
            });
            Ok(())
        });
        let planted = body_of(&mut editor, &path("body", BODY)).feet.is_some();
        assert_eq!(planted, fits, "{leg:?}");
    }
}

#[test]
fn clips_made_on_other_joints_play_once_the_joints_are_paired_with_the_bodys() {
    let mut his = testkit::rig();
    for node in &mut his.nodes {
        node.name = format!("his_{}", node.name);
    }
    let file = "seller/jab.glb";
    let game = game().asset(file, testkit::library_glb(&his, &[("jab", Seconds(0.4))]));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let key = path("body", BODY);
    let joints: BTreeMap<JointName, JointName> = (his.nodes.iter())
        .map(|node| {
            let ours = node.name.trim_start_matches("his_");
            (JointName::new(&node.name), JointName::new(ours))
        })
        .collect();
    let edit = editor::project::ContentEdit::new("Bring a seller's clips");
    assert!(editor.change(edit, &key, move |body: &mut BodyDef| {
        body.retarget.push(BorrowedClips {
            clips: vec![ModelRef::new(file)],
            joints,
        });
        Ok(())
    }));
    let jab = ClipName::new("jab");
    assert!(plays::set_play(
        &mut editor,
        &key,
        &cell(None, "attack"),
        Some(Play::Clip(jab.clone()))
    ));
    support::settled(&mut editor);
    let mut frames = Frames::new(egui::vec2(1600.0, 2400.0));
    body::ensure_view(&mut editor, &key);
    editor.views.body.views.view_mut(&key).show_clip(jab);
    let drawn = frames.run(Vec::new(), |ui| body::show(&mut editor, ui, &key));
    assert!(
        !drawn.any(|text| text.contains("holds this clip")),
        "the seller's clip stands on the timeline as the body's own do: {drawn:?}"
    );
}

#[test]
fn a_body_based_on_another_shows_the_plays_it_takes_from_it_under_its_own_names() {
    let male = "male";
    let clips = |of: &str| -> Vec<(String, Seconds)> {
        testkit::body_clips()
            .into_iter()
            .map(|(name, length)| (format!("{of}_{name}"), length))
            .collect()
    };
    let every: Vec<(String, Seconds)> = clips(male).into_iter().chain(clips("female")).collect();
    let every: Vec<(&str, Seconds)> = every
        .iter()
        .map(|(name, length)| (name.as_str(), *length))
        .collect();
    let plays: serde_json::Map<String, serde_json::Value> = testkit::body_clips()
        .iter()
        .map(|(name, _)| ((*name).to_owned(), json!(format!("male_{name}"))))
        .collect();
    let game = support::game()
        .body_of(male, &every, json!({ "plays": plays, "marks": {} }))
        .row(
            "body",
            "female",
            json!({
                "based_on": path("body", male),
                "swap": { "male": "female" },
                "plays": { "attack": "male_attack" },
            }),
        );
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let key = path("body", "female");
    let mut frames = Frames::new(egui::vec2(1600.0, 2400.0));
    let mut drawn = frames.run(Vec::new(), |ui| body::show(&mut editor, ui, &key));
    for _ in 0..2 {
        drawn = frames.run(Vec::new(), |ui| body::show(&mut editor, ui, &key));
    }
    assert!(
        drawn.any(|text| text == "female_walk") && drawn.any(|text| text == "male_attack"),
        "what its base plays under the swapped name, and what it says itself: {drawn:?}"
    );

    assert!(plays::set_play(
        &mut editor,
        &key,
        &cell(None, "talk"),
        Some(Play::Clip(ClipName::new("male_talk")))
    ));
    support::settled(&mut editor);
    let file = fields_file(&key);
    let file = support::files(&mut editor)
        .get(&file)
        .expect("its file")
        .to_vec();
    let file: serde_json::Value = serde_json::from_slice(&file).expect("JSON");
    assert_eq!(
        file.pointer("/plays"),
        Some(&json!({ "attack": "male_attack", "talk": "male_talk" })),
        "its file states what differs from its base, and nothing it takes from it"
    );
}

#[test]
fn a_clip_is_picked_for_a_play_from_the_pointer_and_from_the_keyboard() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let body_key = path("body", BODY);
    assert!(plays::add_stance(&mut editor, &body_key, SWORD));
    support::settled(&mut editor);
    let mut frames = Frames::new(egui::vec2(1800.0, 2400.0));
    let told = RefCell::new(shown::ShownPass::default());
    let mut draw = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            body::show(editor, ui, &body_key);
            told.replace(shown::pass(ui.ctx()));
        })
    };
    draw(&mut editor, Vec::new());
    let page = draw(&mut editor, Vec::new());
    let walk = egui::pos2(
        page.rect("sword")
            .expect("the stance has a column")
            .center()
            .x,
        page.rect("walk").expect("walk has a row").center().y,
    );
    for events in click(walk) {
        draw(&mut editor, events);
    }
    assert_eq!(
        body_of(&mut editor, &body_key).marks,
        support::content(&mut editor)
            .by_path::<BodyDef>(&body_key)
            .map(|id| id.get(support::content(&mut editor)).marks.clone())
            .expect("the body loads"),
        "a click on a play marks it and says nothing in the file"
    );
    draw(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    draw(&mut editor, Vec::new());
    draw(&mut editor, vec![egui::Event::Text("squ".to_owned())]);
    draw(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    draw(&mut editor, Vec::new());
    assert_eq!(
        in_stance(&mut editor, &body_key, "walk"),
        Some(Play::Clip(ClipName::new("squat"))),
        "the clip found by typing lands under the marked cell"
    );

    for events in click(walk) {
        draw(&mut editor, events);
    }
    draw(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    draw(&mut editor, Vec::new());
    let shown = told.take();
    let picker = shown.picker.as_ref().expect("a probe is told of the list");
    let attack = picker.rows.iter().find(|row| row.name == "attack");
    let attack = attack.expect("a clip in it").rect.center();
    let preview = shown.preview.as_ref().expect("and of the stage");
    let handles = preview.handles.iter().map(|handle| handle.moves.as_str());
    let handles: Vec<&str> = handles.collect();
    assert!(
        handles.contains(&"Hitbox radius") && handles.contains(&"Hitbox height"),
        "{handles:?}"
    );
    for events in click(attack) {
        draw(&mut editor, events);
    }
    draw(&mut editor, Vec::new());
    let walk = in_stance(&mut editor, &body_key, "walk").expect("still plays");
    assert_eq!(walk.clips().len(), 2, "a row pressed is a clip added");
}

/// The paint laid last lies on top, so their order in the file is the order they are laid in. A body
/// based on another lays its own over those of its base.
#[test]
fn a_paint_is_laid_over_another_by_its_grip_and_by_the_keys() {
    let scratch = tempfile::tempdir().expect("scratch");
    let paint = |label: &str| json!({ "label": label, "colour": [90, 60, 40] });
    let game = game()
        .edit("body", BODY, |body| {
            body["paints"] = json!({
                "skin": paint("Skin"), "hair": paint("Hair"), "scar": paint("Scar"),
            });
        })
        .row(
            "body",
            "twin",
            json!({
                "based_on": path("body", BODY),
                "paints": { "ash": paint("Ash"), "soot": paint("Soot") },
            }),
        );
    let mut editor = support::open(game, &scratch);
    let order = |editor: &mut Editor, name: &str| -> Vec<String> {
        let body = body_of(editor, &path("body", name));
        body.paints.keys().map(ToString::to_string).collect()
    };
    let row = |page: &Page, name: &str| {
        let mut lists = page.thing.lists.iter();
        let paints = lists.find(|list| list.pointer == "/paints");
        let mut rows = paints.expect("the paints are told").rows.iter();
        let row = rows.find(|row| row.said == name).expect("a row of it");
        let grip = row.marks.grip.expect("what carries it").center();
        (grip, row.rect.right_center() - egui::vec2(60.0, 0.0))
    };

    let mut page = Page::of(&mut editor, "body", BODY);
    let ((from, _), (to, _)) = (row(&page, "Skin"), row(&page, "Scar"));
    let onto = to + egui::vec2(0.0, 6.0);
    page.drag(&mut editor, from, onto, egui::Modifiers::NONE);
    assert_eq!(order(&mut editor, BODY), ["hair", "scar", "skin"]);
    page.click(&mut editor, row(&page, "Hair").1);
    page.press(&mut editor, egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert_eq!(order(&mut editor, BODY), ["scar", "hair", "skin"]);
    let steps = |editor: &Editor| editor.project.as_ref().map(|p| p.history.applied());
    assert_eq!(steps(&editor), Some(2), "a step each");

    let mut page = Page::of(&mut editor, "body", "twin");
    page.click(&mut editor, row(&page, "Ash").1);
    page.press(&mut editor, egui::Key::ArrowDown, egui::Modifiers::ALT);
    let laid = ["scar", "hair", "skin", "soot", "ash"];
    assert_eq!(order(&mut editor, "twin"), laid);
    page.press(&mut editor, egui::Key::ArrowUp, egui::Modifiers::ALT);
    page.press(&mut editor, egui::Key::ArrowUp, egui::Modifiers::ALT);
    assert_eq!(
        order(&mut editor, "twin"),
        ["scar", "hair", "skin", "ash", "soot"],
        "none of its own lies under what its base is painted in"
    );
}

/// An effect not chosen yet is a gap in the body, not the end of it: all else of the body shows and
/// is worked on, and what lacks stays as it stands in the file.
#[test]
fn a_body_with_a_line_not_filled_in_is_worked_on_all_the_same() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = game()
        .vfx("embers")
        .clothes(BODY, "head", &["hood"])
        .edit("body", BODY, |body| {
            body["effects"] = json!([{ "effect": path("effect", "embers") }]);
        });
    let mut editor = support::open(game, &scratch);
    let key = path("body", BODY);
    let before = Page::of(&mut editor, "body", BODY).thing.fields.len();
    let mut page = Page::of(&mut editor, "body", BODY);
    page.add_to(&mut editor, "/effects");
    let lacking = page.file(&mut editor)["effects"].clone();
    let lines = lacking.as_array().map(Vec::len);
    assert_eq!(lines, Some(2), "the new line lacks its effect: {lacking}");
    assert!(editor.read::<BodyDef>(&key).expect("there").is_err());
    assert!(
        page.drawn.any(|text| text == "hood") && page.drawn.any(|text| text == "What it plays"),
        "its clothes and what it plays show still: {:?}",
        page.drawn
    );
    let now = page.thing.fields.len();
    assert!(
        now < before + 8,
        "no more of it than before: {before}, {now}"
    );

    let slash = ClipName::new("slash");
    let marks = ClipMarks {
        hit: Some(Millis(120.0)),
        ..ClipMarks::default()
    };
    assert!(strip::set_marks(&mut editor, &key, &slash, marks));
    let edit = editor::project::ContentEdit::new("Take the first off");
    assert!(editor.change(edit, &key, |body: &mut BodyDef| {
        body.effects.clear();
        Ok(())
    }));
    support::files(&mut editor);
    let file = page.file(&mut editor);
    assert_eq!(file["marks"]["slash"]["hit"], json!(120.0));
    assert_eq!(file["effects"], json!([lacking[1]]), "what lacks stays");
}

#[test]
fn a_play_shown_on_the_stage_plays_without_being_asked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let key = path("body", BODY);
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let mut draw = |editor: &mut Editor| {
        frames.run(Vec::new(), |ui| body::show(editor, ui, &key));
        editor.views.body.views.view(&key).scrub.playhead
    };
    draw(&mut editor);
    editor
        .views
        .body
        .views
        .view_mut(&key)
        .show_clip(ClipName::new("walk"));
    let shown: Vec<Millis> = (0..4).map(|_| draw(&mut editor)).collect();
    assert!(
        shown.windows(2).all(|pair| pair[0] != pair[1]),
        "the playhead moves on frame after frame: {shown:?}"
    );
}

#[test]
fn a_piece_whose_model_does_not_fit_the_body_is_told() {
    let mut crossed = testkit::rig();
    crossed.nodes[3].parent = Some(2);
    let mut fewer = testkit::rig();
    fewer.nodes.pop();
    for (case, rig, fits) in [("crossed", crossed, false), ("fewer joints", fewer, true)] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = game()
            .clothes(BODY, "head", &["hood"])
            .asset(&piece_file("hood"), testkit::skin_glb(&rig, &[]));
        let mut editor = support::open_as_is(game, &scratch);
        support::files(&mut editor);
        let project = editor.project.as_ref().expect("a project");
        assert_eq!(
            project.loads(),
            fits,
            "{case}: {:?}",
            project.report.as_ref().map(ToString::to_string)
        );
    }
}

fn cell(stance: Option<&str>, name: &str) -> plays::PlayCell {
    plays::PlayCell {
        stance: stance.map(str::to_owned),
        name: PlayName::new(name),
    }
}

fn in_stance(editor: &mut Editor, key: &str, name: &str) -> Option<Play> {
    let body = body_of(editor, key);
    let reader = editor.reader().expect("a project");
    let stance = reader.id_of::<StanceRow>(SWORD).expect("the stance");
    body.stances
        .get(&stance)?
        .0
        .get(&PlayName::new(name))
        .cloned()
}

fn body_of(editor: &mut Editor, key: &str) -> BodyDef {
    support::settled(editor);
    editor
        .read::<BodyDef>(key)
        .expect("the body is in the project")
        .expect("the body reads")
        .as_ref()
        .clone()
}
