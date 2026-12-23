//! A row with something at each of its ends, which the keys walk as it reads: what is at the left
//! first, then what is at the right, each from left to right. Laid from the right instead, the keys
//! would run through it backwards.

use egui::{Align, Layout, Rect, Ui, UiBuilder};

/// Draws `left` in the room of `ui` that `right`, at its far end, leaves, both working on `state`.
pub fn show<S: ?Sized, L, R>(
    ui: &mut Ui,
    state: &mut S,
    left: impl FnOnce(&mut S, &mut Ui) -> L,
    right: impl FnOnce(&mut S, &mut Ui) -> R,
) -> (L, R) {
    let id = ui.next_auto_id().with("right end");
    let room = ui.available_rect_before_wrap();
    let known: f32 = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let split = (room.right() - known).max(room.left());
    let gap = if known > 0.0 {
        ui.spacing().item_spacing.x
    } else {
        0.0
    };
    let line = || UiBuilder::new().layout(Layout::left_to_right(Align::Center));
    let start = Rect::from_min_max(
        room.min,
        egui::pos2((split - gap).max(room.left()), room.bottom()),
    );
    let left = ui.scope_builder(line().max_rect(start), |ui| left(state, ui));
    let end = Rect::from_min_max(egui::pos2(split, room.top()), room.max);
    let mut there = ui.new_child(line().max_rect(end));
    let right = right(state, &mut there);
    let taken = there.min_rect();
    let width = taken.width();
    if (width - known).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(id, width));
        ui.ctx()
            .request_discard("what stands at the right end of a row found its width");
    }
    ui.advance_cursor_after_rect(taken.union(left.response.rect));
    (left.inner, right)
}
