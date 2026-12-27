//! What stands on a page: its headings beside it, the one in view marked, each a press away.

use egui::{Align2, Rect, Sense, Ui, Vec2, WidgetInfo, WidgetType};

use crate::face::Face;
use crate::{controls, ink, sheet};

pub struct LegendEntry<'a> {
    pub title: &'a str,
    pub in_view: bool,
}

/// How wide the legend is.
pub const WIDTH: f32 = 150.0;

/// The legend *On this page* of `entries`, each with where it is drawn, and which was pressed.
pub fn show(ui: &mut Ui, entries: &[LegendEntry]) -> (Vec<Rect>, Option<usize>) {
    let mut rects = Vec::new();
    let mut picked = None;
    ui.scope(|ui| {
        ui.set_width(ui.available_width().min(WIDTH));
        ui.spacing_mut().item_spacing.y = 0.0;
        sheet::section(ui, "On this page");
        ui.add_space(2.0);
        for (index, entry) in entries.iter().enumerate() {
            let size = Vec2::new(ui.available_width(), ROW);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, true, entry.in_view, entry.title)
            });
            let painter = ui.painter_at(rect);
            if response.hovered() {
                painter.rect_filled(rect, controls::RADIUS, ink::ink_wash(0.06));
            }
            if entry.in_view && !response.has_focus() {
                let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
                painter.rect_filled(bar, 0.0, ink::RUBRIC);
            }
            let (face, color) = if entry.in_view {
                (Face::BookMedium, ink::INK)
            } else {
                (Face::Book, ink::INK2)
            };
            painter.text(
                rect.left_center() + Vec2::new(10.0, 0.0),
                Align2::LEFT_CENTER,
                entry.title,
                face.id(14.0),
                color,
            );
            if response.has_focus() {
                controls::focus_ring(ui.painter(), rect, controls::RADIUS);
            }
            rects.push(rect);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                picked = Some(index);
            }
        }
    });
    (rects, picked)
}

const ROW: f32 = 22.0;
