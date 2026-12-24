//! What a thing does, played on its page: a talk gone through with the game's own keys, a row at
//! a time and from the top again, with nothing written by it.

use editor::app::Editor;
use editor::shown::{self, ShownPlayer};
use editor::views::npc;
use engine::systems::input::map::{InputAction, InputBinding, InputMap};
use serde_json::json;
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Drawn, Frames};

/// A creature's page with the play of what it does, drawn frame after frame.
struct Played {
    frames: Frames,
    key: String,
    player: ShownPlayer,
    drawn: Drawn,
}

impl Played {
    fn of(editor: &mut Editor, key: String) -> Played {
        let mut played = Played {
            frames: Frames::new(egui::vec2(1600.0, 1000.0)),
            key,
            player: ShownPlayer::default(),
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

    fn click(&mut self, editor: &mut Editor, button: &str) {
        let shown = self.player.buttons.iter();
        let at = shown
            .filter(|shown| shown.label == button && shown.shows)
            .map(|shown| shown.rect.center())
            .next()
            .unwrap_or_else(|| panic!("{button} is a button of the play in sight"));
        for events in support::click(at) {
            self.run(editor, events);
        }
        self.after(editor, Vec::new());
    }

    fn buttons(&self) -> Vec<&str> {
        let buttons = self.player.buttons.iter();
        buttons.map(|button| button.label).collect()
    }

    /// Who speaks in the conversation of the play, the line on show and the answers under it.
    fn said(&self) -> Option<(&str, &str, Vec<&str>)> {
        let talk = self.player.conversation.as_ref()?;
        let answers = talk.answers.iter().map(String::as_str).collect();
        Some((talk.speaker.as_str(), talk.line.as_str(), answers))
    }

    /// The row the play is at, by its place in the talk's list.
    fn row(&self) -> Option<&str> {
        let at = self.player.at.as_deref()?;
        at.strip_prefix("/does/0/when_talked_to/do/")
    }
}

#[test]
fn a_talk_is_played_on_its_page_by_the_games_keys_row_by_row_and_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let good = json!({ "say": { "text": "<danger>Good</danger><pause>2</pause>." } });
    let steps = json!([
        { "say": { "text": "One." } },
        { "say": { "text": "Two." } },
        { "choose": [
            { "label": "Yes", "do": [{ "if": { "holds": true, "then": [good] } }] },
            { "label": "No", "do": [{ "say": { "text": "Bad." } }] },
        ] },
    ]);
    let talks = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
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
    assert_eq!(played.buttons(), ["Play", "Step", "Restart"]);
    assert_eq!(played.said(), None, "nothing plays until it is asked to");

    played.press(&mut editor, Key::F8, Modifiers::NONE);
    assert_eq!(played.buttons()[0], "Stop", "the play is on");
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));
    assert_eq!(played.row(), Some("0/say"));
    let has_keys = |played: &Played| {
        let talk = played.player.conversation.as_ref();
        talk.is_some_and(|talk| talk.has_keys)
    };
    assert!(has_keys(&played), "the conversation has the keys");

    played.game_key(&mut editor, InputAction::Advance);
    assert_eq!(
        played.said(),
        Some(("bram", "Two.", vec!["Yes", "No"])),
        "the answers show with the last line"
    );
    assert_eq!(played.row(), Some("1/say"), "the row of the line on show");

    played.game_key(&mut editor, InputAction::Choice2);
    assert_eq!(played.said(), Some(("bram", "Bad.", vec![])));
    assert_eq!(played.row(), Some("2/choose/1/do/0/say"));

    played.game_key(&mut editor, InputAction::Advance);
    assert_eq!(played.said(), None, "the talk is over after its last line");
    assert_eq!(played.buttons()[0], "Play", "and the play with it");

    played.click(&mut editor, "Step");
    assert_eq!(played.said(), Some(("bram", "One.", vec![])));
    played.click(&mut editor, "Step");
    assert_eq!(
        played.said(),
        Some(("bram", "Two.", vec!["Yes", "No"])),
        "a step goes one row on"
    );
    assert!(
        has_keys(&played),
        "a press on a button leaves the keys with the talk"
    );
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

    played.click(&mut editor, "Restart");
    assert_eq!(
        played.said(),
        Some(("bram", "One.", vec![])),
        "from the top again"
    );
    played.game_key(&mut editor, InputAction::Advance);
    played.game_key(&mut editor, InputAction::Choice1);
    assert_eq!(
        played.said(),
        Some(("bram", "Good.", vec![])),
        "the game's keys play on, whatever was stepped before"
    );
    played.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert_eq!(played.said(), None, "the key that cancels ends the play");
    assert_eq!(played.buttons()[0], "Play");

    support::written(&mut editor);
    assert!(
        support::bytes_under(&folder) == before,
        "a play writes nothing"
    );
}

/// Nobody can talk with someone hostile in the game, so the play of such a talk says that rather
/// than anything of it.
#[test]
fn a_talk_with_someone_hostile_is_told_to_be_one_nobody_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talks = json!({ "does": [
        { "when_started": { "do": [
            { "set_attitude": { "attitude": "hostile" } },
            { "wait": { "seconds": 600.0 } },
        ] } },
        { "when_talked_to": { "do": [{ "say": { "text": "One." } }] } },
    ] });
    let game = support::game_from(Game::new()).npc("bram", 8.0, talks);
    let mut editor = support::open(game, &scratch);
    let mut played = Played::of(&mut editor, path("npc", "bram"));
    played.press(&mut editor, Key::F8, Modifiers::NONE);
    let why = "None of this is said: nobody can talk with someone hostile";
    assert!(played.drawn.rect(why).is_some(), "{:?}", played.drawn);
    assert_eq!(played.said(), None);
    assert_eq!(played.buttons()[0], "Play", "nothing of it is on");
}
