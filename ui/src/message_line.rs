//! The one line a window alerts its user on: what is wrong, what can be done about it, and how many
//! earlier messages wait behind it.

use egui::{Label, Rect, Ui};

use crate::face::Face;
use crate::glyph::{self, Mark};
use crate::keys::KeyCap;
use crate::link::{self, LinkPress};
use crate::{controls, ends, ink, menu, panel, words};

pub const HEIGHT: f32 = 34.0;

pub struct MessageLine<'a> {
    pub text: &'a str,
    pub buttons: &'a [LineButton<'a>],
    pub waiting: usize,
}

pub struct LineButton<'a> {
    pub label: &'a str,
    pub key: Option<KeyCap>,
    /// Whether it leads on to a page.
    pub leads: bool,
    /// Why it can't be pressed now, where it can't.
    pub refused: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAnswer {
    Button(usize, LinkPress),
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
    let ((), (answer, buttons)) = ends::show(
        ui,
        &mut (),
        |(), ui| {
            ui.add_space(12.0);
            glyph::show(ui, Mark::Warning, 16.0, ink::RUBRIC);
            ui.add(
                Label::new(
                    egui::RichText::new(line.text)
                        .font(Face::BookMedium.id(15.0))
                        .color(ink::INK),
                )
                .truncate(),
            );
        },
        |(), ui| answers(ui, line),
    );
    LineOutput { answer, buttons }
}

fn answers(ui: &mut Ui, line: &MessageLine) -> (Option<LineAnswer>, Vec<Rect>) {
    let mut answer = None;
    let mut buttons = Vec::new();
    if line.waiting > 0 {
        ui.label(
            egui::RichText::new(format!("· {} more", words::thousands(line.waiting)))
                .color(ink::INK2),
        );
    }
    for (index, button) in line.buttons.iter().enumerate() {
        let enabled = button.refused.is_none();
        let pressed = controls::keyed(ui, button.label, button.key.as_ref(), enabled);
        let pressed = menu::refused(pressed, button.refused);
        buttons.push(pressed.rect);
        let press = link::pressed(&pressed).filter(|press| button.leads || !press.apart);
        if let Some(press) = press {
            answer = Some(LineAnswer::Button(index, press));
        }
    }
    let close = controls::tool(ui, Mark::Cross, "Close the message", true);
    buttons.push(close.rect);
    if close.clicked() {
        answer = Some(LineAnswer::Close);
    }
    ui.add_space(12.0);
    (answer, buttons)
}
