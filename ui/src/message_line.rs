//! The one line a window tells its user things on: what happened, what can be done about it, and
//! how many earlier messages wait behind it.

use egui::{Align, Label, Layout, Rect, Ui};

use crate::face::Face;
use crate::glyph::{self, Mark};
use crate::keys::KeyCap;
use crate::{controls, ink, panel, words};

pub const HEIGHT: f32 = 38.0;

pub struct MessageLine<'a> {
    pub text: &'a str,
    /// Whether it tells of something that went wrong or was refused, which its sign says too.
    pub alarming: bool,
    pub buttons: &'a [LineButton<'a>],
    pub waiting: usize,
}

pub struct LineButton<'a> {
    pub label: &'a str,
    pub key: Option<KeyCap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAnswer {
    Button(usize),
    Close,
}

/// The line as drawn: what was pressed on it, and where each of its buttons stands, the cross
/// that closes it last.
pub struct LineOutput {
    pub answer: Option<LineAnswer>,
    pub buttons: Vec<Rect>,
}

/// Draws the line across the room left, which it fills.
pub fn show(ui: &mut Ui, line: &MessageLine) -> LineOutput {
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, ink::gold_wash(0.18));
    panel::divide(ui, rect, panel::Edge::Bottom);
    let mut answer = None;
    let mut buttons = Vec::new();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(12.0);
        let close = controls::tool(ui, Mark::Cross, "Close the message", true);
        let cross = close.rect;
        if close.clicked() {
            answer = Some(LineAnswer::Close);
        }
        for (index, button) in line.buttons.iter().enumerate().rev() {
            let pressed = controls::keyed(ui, button.label, button.key.as_ref(), true);
            buttons.push(pressed.rect);
            if pressed.clicked() {
                answer = Some(LineAnswer::Button(index));
            }
        }
        buttons.reverse();
        buttons.push(cross);
        if line.waiting > 0 {
            ui.label(
                egui::RichText::new(format!("· {} more", words::thousands(line.waiting)))
                    .color(ink::INK2),
            );
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(12.0);
            let (mark, color) = if line.alarming {
                (Mark::Warning, ink::RUBRIC)
            } else {
                (Mark::Fine, ink::VERDIGRIS)
            };
            glyph::show(ui, mark, 16.0, color);
            ui.add(
                Label::new(
                    egui::RichText::new(line.text)
                        .font(Face::BookMedium.id(15.0))
                        .color(ink::INK),
                )
                .truncate(),
            );
        });
    });
    LineOutput { answer, buttons }
}
