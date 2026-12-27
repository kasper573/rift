//! The box an expression is typed in: a sign that tells it from a box for plain text, the line, and
//! a mark that explains it. The words that can go on at its caret are listed as signatures, all of
//! them once the down key asks.

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Galley, Id, Layout, Rect, Response, Stroke, TextBuffer, TextEdit, Ui};

use crate::controls::CONTROL_HEIGHT;
use crate::face::{self, Face, TextRole};
use crate::glyph::{self, Mark};
use crate::going_on::{GoingOn, Way, Ways, caret_in};
use crate::signature::ValueKind;
use crate::{field, float, ink, input};

/// What the mark beside an expression's box tells whoever meets one for the first time.
#[derive(Clone, Debug, Default)]
pub struct ExpressionHelp<'a> {
    pub about: &'a str,
    /// The kinds of value the box takes: any, where it names none.
    pub takes: &'a [ValueKind],
}

pub struct ExpressionField<'a> {
    pub id: Id,
    /// What stands in the box while it is empty.
    pub hint: &'a str,
    pub help: ExpressionHelp<'a>,
    /// Whether what stands in the box was refused.
    pub refused: bool,
    /// Whether it takes the keyboard now.
    pub focus: bool,
    /// Whether what doesn't fit on one line goes on under it.
    pub wraps: bool,
    /// Whether it stands close to other boxes, with no mark beside it: the box itself explains it.
    pub close: bool,
}

/// How the line of an expression reads.
pub trait ExpressionLanguage {
    /// The stretch of `typed` that doesn't read, where not all of it does.
    fn wrong(&self, typed: &str) -> Option<Range<usize>>;

    /// The ways to go on at `caret`, a byte of `typed`: everything that can stand there where `all`
    /// is asked for, and else what goes on with what is begun.
    fn ways(&self, typed: &str, caret: usize, all: bool) -> Ways;
}

pub struct ExpressionShown {
    /// The line that is typed in.
    pub line: Response,
    /// The whole box, without the mark beside it.
    pub rect: Rect,
    /// What explains it under the pointer.
    pub help: Rect,
    /// What is listed.
    pub offered: Vec<Way>,
}

impl ExpressionField<'_> {
    pub fn show(
        self,
        ui: &mut Ui,
        typed: &mut String,
        language: &dyn ExpressionLanguage,
    ) -> ExpressionShown {
        let row = egui::vec2(ui.available_width(), CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Min), |ui| {
            let width = if self.close {
                row.x
            } else {
                (row.x - HELP - ui.spacing().item_spacing.x).max(LEAST)
            };
            let size = egui::vec2(width, CONTROL_HEIGHT);
            let down = Layout::top_down(Align::Min);
            let boxed = ui.allocate_ui_with_layout(size, down, |ui| {
                ui.set_width(size.x);
                self.line(ui, typed, language)
            });
            let (line, offered) = boxed.inner;
            let rect = boxed.response.rect;
            let help = if self.close {
                self.explain(&line);
                rect
            } else {
                self.mark(ui)
            };
            if self.refused {
                field::refuse(ui, rect);
            }
            ExpressionShown {
                line,
                rect,
                help,
                offered,
            }
        })
        .inner
    }

    fn line(
        &self,
        ui: &mut Ui,
        typed: &mut String,
        language: &dyn ExpressionLanguage,
    ) -> (Response, Vec<Way>) {
        let going_on = GoingOn::begin_asked(ui, self.id, typed);
        let wrong = language.wrong(typed);
        let widest = Cell::new(f32::INFINITY);
        let mut lay = |ui: &Ui, text: &dyn TextBuffer, _: f32| -> Arc<Galley> {
            let mut job = written(text.as_str(), &wrong);
            job.wrap.max_width = widest.get();
            ui.painter().layout_job(job)
        };
        let line = input::boxed(ui, None, |ui| {
            ui.spacing_mut().item_spacing.x = SIGN_GAP;
            if !self.close {
                let sign = egui::RichText::new(SIGN)
                    .font(Face::Mono.id(SIGN_SIZE))
                    .color(ink::EXPRESSION);
                ui.add(egui::Label::new(sign).selectable(false));
            }
            if self.wraps {
                widest.set(ui.available_width());
            }
            let edit = input::unframed(TextEdit::singleline(typed))
                .id(self.id)
                .event_filter(going_on.keys())
                .hint_text(face::small_faint(self.hint))
                .layouter(&mut lay);
            ui.add(edit)
        });
        if self.focus {
            line.request_focus();
        }
        // A press on what is listed has already taken the keys from the box.
        let ways = if line.has_focus() || going_on.holds_keys() {
            language.ways(typed, caret_in(ui, self.id, typed), going_on.asked())
        } else {
            Ways::default()
        };
        going_on.end(ui, &line, typed, &ways);
        (line, ways.ways)
    }

    fn mark(&self, ui: &mut Ui) -> Rect {
        let size = egui::vec2(HELP, CONTROL_HEIGHT);
        let centred = Layout::centered_and_justified(egui::Direction::LeftToRight);
        let mark = ui.allocate_ui_with_layout(size, centred, |ui| {
            glyph::show(ui, Mark::Help, HELP, ink::INK3)
        });
        self.explain(&mark.inner);
        mark.inner.rect
    }

    fn explain(&self, under: &Response) {
        float::tooltip(under, |ui| {
            if !self.help.about.is_empty() {
                ui.label(self.help.about);
            }
            if !self.help.takes.is_empty() {
                ui.label(takes_job(self.help.takes));
            }
            ui.label("In the box, the down key lists everything that fits.");
        });
    }
}

/// `text` as the line shows it, the stretch `wrong` marked.
fn written(text: &str, wrong: &Option<Range<usize>>) -> LayoutJob {
    let plain = TextRole::Mono.format(ink::INK);
    let mut job = LayoutJob {
        keep_trailing_whitespace: true,
        ..LayoutJob::default()
    };
    // The line may have been typed on since the stretch was found.
    let wrong = wrong.clone().filter(|at| text.get(at.clone()).is_some());
    let Some(at) = wrong else {
        job.append(text, 0.0, plain);
        return job;
    };
    let marked = TextFormat {
        color: ink::RUBRIC,
        underline: Stroke::new(1.5, ink::RUBRIC),
        ..plain.clone()
    };
    job.append(&text[..at.start], 0.0, plain.clone());
    job.append(&text[at.clone()], 0.0, marked);
    job.append(&text[at.end..], 0.0, plain);
    job
}

fn takes_job(kinds: &[ValueKind]) -> LayoutJob {
    let mut job = LayoutJob::default();
    let words = TextRole::Tooltip.format(ink::INK);
    job.append("This one takes: ", 0.0, words.clone());
    for (place, kind) in kinds.iter().enumerate() {
        if place > 0 {
            job.append(" or ", 0.0, words.clone());
        }
        job.append(&kind.name, 0.0, TextRole::Mono.format(kind.ink));
    }
    job
}

const SIGN: &str = "ƒ";
const SIGN_SIZE: f32 = 15.0;
const SIGN_GAP: f32 = 7.0;
const HELP: f32 = 15.0;
/// How wide the box is at least.
const LEAST: f32 = 60.0;
