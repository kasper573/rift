//! Whether what is placed and moved snaps, alike in every view that snaps: a tap of the key turns it
//! on or off, and the key held turns it round for as long.

use ui::chip;
use ui::egui::{Context, Id, InputState, Ui};

use crate::keymap::EditorKey;

const TAP: f64 = 0.25;

#[derive(Clone, Copy, Default)]
struct Snapping {
    off: bool,
    pressed_at: Option<f64>,
}

impl Snapping {
    fn press(&mut self, input: &InputState) {
        if self.pressed_at.is_none() && EditorKey::Snapping.pressed(input) {
            self.off = !self.off;
            self.pressed_at = Some(input.time);
        }
    }

    fn release(&mut self, input: &InputState) {
        if let Some(at) = self.pressed_at
            && !EditorKey::Snapping.is_down(input)
        {
            self.pressed_at = None;
            if input.time - at > TAP {
                self.off = !self.off;
            }
        }
    }
}

fn id() -> Id {
    Id::new("snapping")
}

fn change(ctx: &Context, by: impl FnOnce(&mut Snapping, &InputState)) -> bool {
    let mut snapping: Snapping = ctx.data(|data| data.get_temp(id())).unwrap_or_default();
    ctx.input(|input| by(&mut snapping, input));
    ctx.data_mut(|data| data.insert_temp(id(), snapping));
    snapping.off
}

pub(crate) fn is_off(ctx: &Context, has_keys: bool) -> bool {
    change(ctx, |snapping, input| {
        if has_keys {
            snapping.press(input);
        }
        snapping.release(input);
    })
}

pub(crate) fn button(ui: &mut Ui) -> ui::egui::Response {
    let on = !is_off(ui.ctx(), false);
    let response = chip::toggle(ui, "Snap", on);
    if response.clicked() {
        change(ui.ctx(), |snapping, _| snapping.off = !snapping.off);
    }
    response.on_hover_text(format!("Snap ({})", EditorKey::Snapping.name()))
}
