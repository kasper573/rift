use std::collections::BTreeMap;

use editor::app::Editor;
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

use crate::support::{self, Frames, click, key};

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
    let mut draw = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| body::show(editor, ui, &body_key))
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
