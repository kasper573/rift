//! The signature of what can be typed in an expression: its name, what it takes and what it gives,
//! each kind of value in an ink of its own.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Label, Ui};

use crate::face::TextRole;
use crate::ink;
use crate::suggest::DrawnSuggestion;

/// A kind of value as signatures name it.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueKind {
    pub name: String,
    pub ink: Color32,
}

/// Something a call takes, by its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub kinds: Vec<ValueKind>,
    pub optional: bool,
}

/// `crafting_speed(who: actor): number`, or `hour: number` for what takes nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub name: String,
    pub takes: Vec<Parameter>,
    /// What follows the brackets before the value is whole: ` is active`.
    pub then: String,
    /// None for a word that stands for itself and gives nothing.
    pub gives: Option<ValueKind>,
}

impl Signature {
    /// The signature of what takes nothing.
    pub fn plain(name: impl Into<String>, gives: Option<ValueKind>) -> Signature {
        Signature {
            name: name.into(),
            takes: Vec::new(),
            then: String::new(),
            gives,
        }
    }

    pub fn text(&self) -> String {
        self.runs().into_iter().map(|(text, _)| text).collect()
    }

    pub fn job(&self) -> LayoutJob {
        let mut job = LayoutJob::default();
        for (text, ink) in self.runs() {
            let format = TextFormat::simple(TextRole::Mono.font_id(), ink);
            job.append(&text, 0.0, format);
        }
        job
    }

    fn runs(&self) -> Vec<(String, Color32)> {
        let sign = |text: &str| (text.to_owned(), ink::INK3);
        let mut runs = vec![(self.name.clone(), ink::INK)];
        for (place, taken) in self.takes.iter().enumerate() {
            runs.push(sign(if place == 0 { "(" } else { ", " }));
            runs.push((taken.name.clone(), ink::INK2));
            runs.push(sign(if taken.optional { "?: " } else { ": " }));
            for (nth, kind) in taken.kinds.iter().enumerate() {
                if nth > 0 {
                    runs.push(sign(" | "));
                }
                runs.push((kind.name.clone(), kind.ink));
            }
        }
        if !self.takes.is_empty() {
            runs.push(sign(")"));
        }
        if !self.then.is_empty() {
            runs.push((self.then.clone(), ink::INK2));
        }
        if let Some(gives) = &self.gives {
            runs.push(sign(": "));
            runs.push((gives.name.clone(), gives.ink));
        }
        runs
    }
}

/// What stands over and under the lines of a signature that takes several.
const LINE_PAD: f32 = 3.0;

impl DrawnSuggestion for Signature {
    fn width(&self, ui: &Ui) -> f32 {
        ui.painter().layout_job(self.job()).size().x
    }

    fn height(&self, ui: &Ui, width: f32) -> f32 {
        let mut job = self.job();
        job.wrap.max_width = width;
        ui.painter().layout_job(job).size().y + 2.0 * LINE_PAD
    }

    fn draw(&self, ui: &mut Ui) {
        let fits = self.width(ui) <= ui.available_width() + 1.0;
        let label = Label::new(self.job()).selectable(false);
        ui.add(if fits { label.extend() } else { label.wrap() });
    }
}
