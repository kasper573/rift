//! What a thing does, played on its page over and over: a talk gone through with the game's own
//! keys, with nothing written by it.

use std::time::Duration;

use editor::app::Editor;
use editor::project::ContentEdit;
use editor::shown::{self, ShownPlayer, ShownScript};
use editor::views::npc;
use engine::core::content::fields_file;
use engine::systems::input::map::{InputAction, InputBinding, InputMap};
use engine::systems::npc::{Npc, NpcDef};
use serde_json::{Value, json};
use testkit::{Game, Map, box_footprint, leads, path, script};
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Drawn, Frames};

/// A creature's page with the play of what it does, drawn frame after frame.
struct Played {
    frames: Frames,
    key: String,
    player: ShownPlayer,
    script: Option<ShownScript>,
    drawn: Drawn,
}

impl Played {
    fn of(editor: &mut Editor, key: String) -> Played {
        let mut played = Played {
            frames: Frames::new(egui::vec2(1600.0, 1000.0)),
            key,
            player: ShownPlayer::default(),
            script: None,
            drawn: Drawn::default(),
        };
        played.after(editor, Vec::new());
        played
    }

    fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        let mut pass = shown::ShownPass::default();
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            npc::show(editor, ui, &self.key);
            pass = shown::pass(ui.ctx());
        });
        self.player = pass.player.unwrap_or_default();
        self.script = pass
            .thing
            .and_then(|thing| thing.scripts.into_iter().next());
    }

    /// Draws a frame of `events`, then those it takes for what they began to show.
    fn after(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        self.run(editor, events);
        support::settle(editor, |editor| self.run(editor, Vec::new()));
    }

    fn press(&mut self, editor: &mut Editor, key: Key, held: Modifiers) {
        self.after(editor, support::key(key, held));
    }

    /// Presses the key the game gives `action`.
    fn game_key(&mut self, editor: &mut Editor, action: InputAction) {
        let keys = InputMap::new(support::content(editor));
        let shortcut = keys.shortcut(action).expect("the game has a key for it");
        self.press(editor, shortcut.logical_key, shortcut.modifiers);
    }

    fn click(&mut self, editor: &mut Editor, at: egui::Pos2) {
        for events in support::click(at) {
            self.run(editor, events);
        }
        self.after(editor, Vec::new());
    }

    /// Has the preview show `picked` of what it can.
    fn show(&mut self, editor: &mut Editor, picked: &str) {
        self.click(editor, self.drawn.following("Shows", IDLE));
        self.click(editor, self.drawn.choice(picked));
    }

    /// Draws frames that take `time` between them.
    fn wait(&mut self, editor: &mut Editor, time: Duration) {
        for _ in 0..WAITED_IN {
            self.frames.pass(time / WAITED_IN);
            self.run(editor, Vec::new());
        }
    }

    /// Who speaks in the conversation of the play, the line on show and the answers under it.
    fn said(&self) -> Option<(&str, &str, Vec<&str>)> {
        let talk = self.player.conversation.as_ref()?;
        let answers = talk.answers.iter().map(String::as_str).collect();
        Some((talk.speaker.as_str(), talk.line.as_str(), answers))
    }

    /// Whether the diagram has the node the play is at in view, marked.
    fn shows_the_node(&self) -> bool {
        let script = self.script.as_ref().expect("the script of the page");
        let mut running = script.nodes.iter().filter(|node| node.running);
        running
            .next()
            .is_some_and(|node| script.rect.contains_rect(node.rect))
    }

    /// The wires the diagram marks as come by, each by the keys of the nodes it joins.
    fn walked(&self) -> Vec<(&str, &str)> {
        let script = self.script.as_ref().expect("the script of the page");
        let walked = script.wires.iter().filter(|wire| wire.walked);
        let mut walked: Vec<(&str, &str)> = walked
            .map(|wire| (key_of(&wire.from), key_of(&wire.to)))
            .collect();
        walked.sort_unstable();
        walked
    }

    /// The node the play is at, by its key.
    fn node(&self) -> Option<&str> {
        let at = self.player.at.as_deref()?;
        at.strip_prefix("/script/nodes/")
    }
}

/// What a creature's preview shows until something else is picked.
const IDLE: &str = "idle";
const TALKED_TO: &str = "When talked to";
/// In how many frames a wait is drawn: a frame counts no more than a moment.
const WAITED_IN: u32 = 40;
/// Longer than a preview rests between its rounds.
const REST: Duration = Duration::from_millis(1500);

fn key_of(node: &str) -> &str {
    node.strip_prefix("/script/nodes/").unwrap_or(node)
}

#[test]
fn a_talk_is_played_on_its_page_by_the_games_keys_over_and_over_and_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let says = |text: &str| json!({ "dialogue": { "text": text } });
    let talks = json!({ "script": script(json!({
        "talk": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "one" } },
        "one": leads(says("One."), json!({ "next": "two" })),
        "two": { "dialogue": { "text": "Two.", "answers": [
            { "label": "Yes", "to": "sure" },
            { "label": "No", "to": "bad" },
        ] } },
        "sure": { "if": { "holds": true }, "to": { "yes": "good" } },
        "good": says("<danger>Good</danger><pause>2</pause>."),
        "bad": says("Bad."),
    })) });
    let key = |key: &str| -> InputBinding {
        serde_json::from_value(json!({ "type": "key", "key": key })).expect("a key")
    };
    let keys = [
        (InputAction::Advance, key("Space")),
        (InputAction::Choice1, key("Digit1")),
        (InputAction::Choice2, key("Digit2")),
    ];
    let game = support::game_from(Game::new().bound(&keys)).npc("bram", 8.0, talks);
    let mut editor = support::open(game, &scratch);
    let folder = scratch.path().join("game");
    let before = support::bytes_under(&folder);
    let mut played = Played::of(&mut editor, path("npc", "bram"));
    assert_eq!(played.said(), None, "at rest until it is to talk");

    played.show(&mut editor, TALKED_TO);
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));
    assert_eq!(played.node(), Some("one"));
    let has_keys = |played: &Played| {
        let talk = played.player.conversation.as_ref();
        talk.is_some_and(|talk| talk.has_keys)
    };
    assert!(!has_keys(&played), "the keys stay with the page");
    played.click(&mut editor, played.drawn.at("One."));
    assert!(
        has_keys(&played),
        "a press on the conversation gives it the keys"
    );

    played.game_key(&mut editor, InputAction::Advance);
    assert_eq!(
        played.said(),
        Some(("bram", "Two.", vec!["Yes", "No"])),
        "the answers show with the last line"
    );
    assert_eq!(played.node(), Some("two"), "the node of the line on show");

    played.game_key(&mut editor, InputAction::Choice2);
    assert_eq!(played.said(), Some(("bram", "Bad.", vec![])));
    assert_eq!(played.node(), Some("bad"));
    assert!(played.shows_the_node(), "however far on it stands");
    let came_by = [("one", "two"), ("talk", "one"), ("two", "bad")];
    assert_eq!(played.walked(), came_by, "and no other wire is marked");

    played.game_key(&mut editor, InputAction::Advance);
    assert_eq!(played.said(), None, "the talk is over after its last line");
    played.wait(&mut editor, REST);
    assert_eq!(
        played.said(),
        Some(("bram", "One.", vec![])),
        "and begins again after a rest"
    );

    played.click(&mut editor, played.drawn.at("One."));
    played.game_key(&mut editor, InputAction::Advance);
    played.game_key(&mut editor, InputAction::Choice1);
    for typing in [true, false] {
        let talk = played.player.conversation.as_ref();
        let types = talk.map(|talk| talk.typing);
        assert_eq!(types, Some(typing), "a pause is waited out, or skipped");
        assert_eq!(played.said(), Some(("bram", "Good.", vec![])));
        if typing {
            played.game_key(&mut editor, InputAction::Advance);
        }
    }

    played.press(&mut editor, Key::F8, Modifiers::NONE);
    played.game_key(&mut editor, InputAction::Advance);
    played.wait(&mut editor, REST);
    assert_eq!(played.said(), None, "paused, nothing begins again");
    played.press(&mut editor, Key::F8, Modifiers::NONE);
    played.wait(&mut editor, REST);
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));

    played.click(&mut editor, played.drawn.at("One."));
    assert!(has_keys(&played));
    played.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert!(!has_keys(&played), "the key that cancels gives the keys up");

    support::written(&mut editor);
    assert!(
        support::bytes_under(&folder) == before,
        "a play writes nothing"
    );
}

/// A play asked for while the area it is in is yet to stand as an edit has it begins once it does.
#[test]
fn a_play_asked_for_right_after_an_edit_begins_once_the_area_stands_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talks = json!({ "script": script(json!({
        "talk": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "one" } },
        "one": { "dialogue": { "text": "One." } },
    })) });
    let game = support::game_from(Game::new())
        .npc("bram", 8.0, talks)
        .prop("crate", box_footprint(1.0, 1.0))
        .edit_scene(support::AREA, |scene| {
            let stands =
                json!({ "type": "thing", "prop": path("prop", "crate"), "at": { "x": 3.0, "y": 3.0 } });
            scene.as_array_mut().expect("nodes").push(stands);
        });
    let mut editor = support::open(game, &scratch);
    let mut played = Played::of(&mut editor, path("npc", "bram"));
    let mut edit = ContentEdit::new("Widen it");
    let files = support::files(&mut editor).clone();
    edit.update_json(&files, &fields_file(&path("prop", "crate")), |fields| {
        fields["footprint"] = box_footprint(2.0, 2.0);
        Some(())
    })
    .expect("its fields are there");
    editor.try_apply(edit).expect("it reads");
    let shows = played.drawn.following("Shows", IDLE);
    for events in support::click(shows) {
        played.run(&mut editor, events);
    }
    played.run(&mut editor, Vec::new());
    for events in support::click(played.drawn.choice(TALKED_TO)) {
        played.run(&mut editor, events);
    }
    assert_eq!(played.said(), None, "the area is yet to stand");
    support::come(&editor.work.clone(), "the play", || {
        editor.poll_project();
        played.run(&mut editor, Vec::new());
        played.said().is_some().then_some(())
    });
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));
}

/// Nobody can talk with someone hostile in the game, so the play of such a talk says that rather
/// than anything of it.
#[test]
fn a_talk_with_someone_hostile_is_told_to_be_one_nobody_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talks = json!({ "script": script(json!({
        "when_started": { "when_started": {}, "to": { "next": "set_attitude" } },
        "when_talked_to": { "when_talked_to": {}, "to": { "next": "dialogue" } },
        "set_attitude": { "set_attitude": { "attitude": "hostile" }, "to": { "next": "wait" } },
        "wait": { "wait": { "seconds": 600.0 } },
        "dialogue": { "dialogue": { "text": "One." } },
    })) });
    let game = support::game_from(Game::new()).npc("bram", 8.0, talks);
    let mut editor = support::open(game, &scratch);
    let mut played = Played::of(&mut editor, path("npc", "bram"));
    played.show(&mut editor, TALKED_TO);
    let why = "None of this is said: nobody can talk with someone hostile";
    assert!(played.drawn.rect(why).is_some(), "{:?}", played.drawn);
    assert_eq!(played.said(), None);
}

#[test]
fn whoever_lives_in_a_crowded_place_is_played_as_the_one_who_stands_there() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talks = json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": {}, "to": { "next": "dialogue" } },
        "dialogue": { "dialogue": { "text": "One." } },
    })) });
    let corner = |x: f32, y: f32| json!({ "x": x, "y": y });
    let crates = (0..200).map(|at| {
        let at = corner(2.0 + (at % 17) as f32, 2.0 + (at / 17) as f32);
        json!({ "type": "thing", "prop": path("prop", "crate"), "at": at })
    });
    let who = json!([{ "what": path("npc", "bram") }]);
    let lives = json!({ "type": "life", "who": who, "at": corner(10.5, 16.5) });
    let square: Vec<Value> = crates.chain([lives]).collect();
    let game = support::game_from(Game::new())
        .npc("bram", 8.0, talks)
        .prop("crate", box_footprint(0.2, 0.2))
        .area("square", &Map::open(20, 20), json!(square));
    let mut editor = support::open(game, &scratch);
    let bram = support::content(&mut editor)
        .by_path::<NpcDef>(&path("npc", "bram"))
        .expect("the creature");
    let mut played = Played::of(&mut editor, path("npc", "bram"));
    played.show(&mut editor, TALKED_TO);
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));
    let run = editor.views.steps.run.as_ref().expect("the play");
    let everyone = run.world().iter_entities();
    let stand = everyone.filter(|one| one.get::<Npc>().is_some_and(|npc| npc.def == bram));
    assert_eq!(stand.count(), 1, "nobody stands there twice");
}
