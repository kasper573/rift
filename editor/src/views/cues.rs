//! A clip being looked at: its playhead played and scrubbed, and the moments it crosses.

use engine::core::units::{Millis, Seconds};
use engine::systems::actor::model::crossed_cues;
use engine::systems::actor::skeleton::Cue;
use ui::egui::Ui;

use crate::keymap::EditorKey;
use crate::views::rounds::REST;

/// How far a step key moves the playhead.
pub const STEP: Millis = Millis(10.0);

/// Where a clip is being looked at, which plays from the moment it is shown, as a body plays it.
#[derive(Default)]
pub struct Scrub {
    pub playhead: Millis,
    /// Where the playhead went from and to this frame as it played on, counted on past the clip's
    /// end when it looped.
    passed: Option<(Millis, Millis)>,
    rested: Seconds,
}

impl Scrub {
    /// Back to the start of a clip.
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

    /// Plays on through a clip `length` long: over and over as the game loops it, or where it is
    /// played `once`, in rounds with a rest between them.
    pub fn advance(&mut self, ui: &Ui, length: Millis, once: bool) {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let from = self.playhead;
        let to = Millis(from.0 + dt * 1000.0);
        self.passed = None;
        if once && from >= length {
            self.rested += Seconds(dt);
            if self.rested >= REST {
                self.restart();
            }
        } else if once && to >= length {
            self.passed = Some((from, length));
            self.playhead = length;
            self.rested = Seconds(0.0);
        } else {
            self.passed = Some((from, to));
            self.playhead = Millis(to.0 % length.0.max(1.0));
        }
        ui.ctx().request_repaint();
    }

    /// Steps along a clip `length` long by the keys that do: whether one was pressed.
    pub fn stepped(&mut self, ui: &Ui, length: Millis) -> bool {
        if ui.ctx().text_edit_focused() {
            return false;
        }
        let (back, on) = ui.input_mut(|input| {
            (
                EditorKey::StepBack.consume(input),
                EditorKey::StepOn.consume(input),
            )
        });
        let from = self.playhead;
        if back {
            self.playhead = Millis((from.0 - STEP.0).max(0.0));
        }
        if on {
            self.playhead = Millis((from.0 + STEP.0).min(length.0));
            self.passed = Some((from, self.playhead));
        }
        back || on
    }

    /// Stands still this frame.
    pub fn stand(&mut self) {
        self.passed = None;
    }
}
