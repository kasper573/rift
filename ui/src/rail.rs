//! A rail of sections down a window's side: each an icon over its name, the one lit picked out by
//! its light ground and a bar at its edge as well as its ink, the last few standing at the foot.

use egui::{Align2, Color32, Pos2, Rect, Response, Sense, Ui, Vec2, WidgetInfo, WidgetType};

use crate::face::Face;
use crate::glyph::Icon;
use crate::{controls, ink};

pub const WIDTH: f32 = 88.0;

#[derive(Clone, Copy)]
pub struct RailEntry<'a> {
    pub icon: Icon,
    pub label: &'a str,
}

/// Draws `entries` down the room left, the last `at_foot` of them at its bottom, and answers each
/// entry's response in their order. A rail that is `ringed` as a whole has no bar beside the ring.
pub fn show(
    ui: &mut Ui,
    entries: &[RailEntry],
    lit: Option<usize>,
    at_foot: usize,
    ringed: bool,
) -> Vec<Response> {
    let room = ui.available_rect_before_wrap();
    let above = entries.len().saturating_sub(at_foot);
    let entry_height = ENTRY.min(room.height() / entries.len().max(1) as f32);
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let top = if index < above {
                room.top() + index as f32 * entry_height
            } else {
                room.bottom() - (entries.len() - index) as f32 * entry_height
            };
            let rect = Rect::from_min_size(
                Pos2::new(room.left(), top),
                Vec2::new(room.width(), entry_height),
            );
            one(ui, rect, entry, lit == Some(index), ringed)
        })
        .collect()
}

const ENTRY: f32 = 60.0;
const ICON: f32 = 22.0;
const BAR: f32 = 3.0;

fn one(ui: &mut Ui, rect: Rect, entry: &RailEntry, lit: bool, ringed: bool) -> Response {
    let response = ui.interact(rect, ui.id().with(entry.label), Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, lit, entry.label));
    let painter = ui.painter();
    let fill = if lit {
        ink::LIGHT
    } else if response.hovered() {
        ink::gold_wash(0.2)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 0.0, fill);
    if lit && !ringed && !response.has_focus() {
        let bar = Rect::from_min_size(rect.min, Vec2::new(BAR, rect.height()));
        painter.rect_filled(bar, 0.0, ink::RUBRIC);
    }
    let color = if lit { ink::RUBRIC } else { ink::INK2 };
    let center = rect.center();
    entry.icon.paint(
        painter,
        Rect::from_center_size(center - Vec2::new(0.0, 9.0), Vec2::splat(ICON)),
        color,
    );
    let face = if lit { Face::BookBold } else { Face::Book };
    painter.text(
        center + Vec2::new(0.0, 14.0),
        Align2::CENTER_CENTER,
        entry.label,
        face.id(13.0),
        color,
    );
    if response.has_focus() {
        controls::focus_ring(painter, rect, 0.0);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
