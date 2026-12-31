//! A clip being looked at: its playhead played, stepped and scrubbed, and the moments it crosses.

use engine::core::units::{Millis, Seconds};
use engine::systems::actor::model::crossed_cues;
use engine::systems::actor::skeleton::Cue;
use ui::egui::Ui;

use crate::keymap::EditorKey;
use crate::views::rounds::Rounds;

/// How far a step key moves the playhead.
pub const STEP: Millis = Millis(10.0);

/// Where a clip is being looked at: the playhead, and whether it plays on.
/// A clip plays from the moment it is shown, as a body plays it, until the designer stops it.
pub struct Scrub {
    pub playhead: Millis,
    pub playing: bool,
    /// Where the playhead went from and to this frame as it played or stepped on, counted on past
    /// the clip's end when it looped.
    passed: Option<(Millis, Millis)>,
    rested: Seconds,
    is_over: bool,
}

impl Default for Scrub {
    fn default() -> Scrub {
        Scrub {
            playhead: Millis(0.0),
            playing: true,
            passed: None,
            rested: Seconds(0.0),
            is_over: false,
        }
    }
}

impl Scrub {
    /// At the start of a clip, not playing.
    pub fn still() -> Scrub {
        Scrub {
            playing: false,
            ..Scrub::default()
        }
    }

    pub fn goes_on(&self) -> bool {
        self.playing && !self.is_over
    }

    pub fn turn(&mut self) {
        if self.is_over {
            self.restart();
        } else {
            self.playing = !self.playing;
        }
    }

    /// Back to the start of a clip, playing.
    pub fn restart(&mut self) {
        *self = Scrub::default();
    }

    /// The `cues` of a clip `length` long the playhead crossed this frame, as the game crosses a
    /// body's.
    pub fn crossed(&self, cues: &[Cue], length: Millis) -> Vec<Cue> {
        self.passed.map_or_else(Vec::new, |(from, to)| {
            crossed_cues(cues, length, false, Some(from), to)
                .into_iter()
                .cloned()
                .collect()
        })
    }
}

/// Keys every timeline answers, and what a page says of them at its foot.
pub(crate) const KEYS: &str = "F8 pauses or plays · , . step 10 ms";

pub fn advance(ui: &mut Ui, scrub: &mut Scrub, length: Option<Millis>, rounds: Option<Rounds>) {
    scrub.passed = None;
    let Some(length) = length else {
        return;
    };
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let typing = ui.ctx().text_edit_focused();
    let (play, back, on) = if typing {
        (false, false, false)
    } else {
        ui.input_mut(|i| {
            (
                EditorKey::PlayPreview.consume(i),
                EditorKey::StepBack.consume(i),
                EditorKey::StepOn.consume(i),
            )
        })
    };
    if play {
        scrub.turn();
    }
    if back {
        scrub.playing = false;
        scrub.playhead = Millis((scrub.playhead.0 - STEP.0).max(0.0));
    }
    if on {
        scrub.playing = false;
        let from = scrub.playhead;
        scrub.playhead = Millis((from.0 + STEP.0).min(length.0));
        scrub.passed = Some((from, scrub.playhead));
    }
    if scrub.playing {
        let from = scrub.playhead;
        let to = Millis(from.0 + dt * 1000.0);
        match rounds.filter(|rounds| !rounds.unbroken()) {
            Some(rounds) if from >= length => {
                scrub.rested += Seconds(dt);
                if rounds.begins_again(scrub.rested) {
                    scrub.restart();
                }
            }
            Some(_) if to >= length => {
                scrub.passed = Some((from, length));
                scrub.playhead = length;
                scrub.rested = Seconds(0.0);
            }
            _ => {
                scrub.passed = Some((from, to));
                scrub.playhead = Millis(to.0 % length.0.max(1.0));
            }
        }
        ui.ctx().request_repaint();
    }
    let ends = rounds.is_some_and(|rounds| !rounds.looped);
    scrub.is_over = ends && scrub.playing && scrub.playhead >= length;
    scrub.playhead = Millis(scrub.playhead.0.min(length.0));
}
