//! What stands on a page: its headings at the top right of it, those in view marked, each a press
//! away.

use egui::{Align2, Pos2, Rect, Sense, Shape, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType};

use crate::face::Face;
use crate::{controls, ink, sheet};

pub struct LegendEntry<'a> {
    pub title: &'a str,
    pub in_view: bool,
}

/// How much of a page's width what the page holds leaves free for its legend.
pub const ROOM: f32 = WIDTH + GAP;
/// The gap between what the page holds and its legend.
pub const GAP: f32 = 16.0;
const WIDTH: f32 = 150.0;

/// The legend *On this page* of `entries`, each with where it is drawn, and which was pressed. It
/// floats over the top right of `view`, where it stays as the page scrolls under it.
pub fn show(ui: &mut Ui, view: Rect, entries: &[LegendEntry]) -> (Vec<Rect>, Option<usize>) {
    let mut rects = Vec::new();
    let mut picked = None;
    let corner = Pos2::new(view.right() - WIDTH, view.top());
    let place = Rect::from_min_max(corner, view.max);
    ui.scope_builder(UiBuilder::new().max_rect(place), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        sheet::section(ui, "On this page");
        ui.add_space(2.0);
        let lit = ui.painter().add(Shape::Noop);
        let mut stretch: Option<Rect> = None;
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
            if entry.in_view {
                stretch = Some(stretch.map_or(rect, |stretch| stretch.union(rect)));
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
        if let Some(stretch) = stretch {
            let bar = Rect::from_min_size(stretch.min, Vec2::new(2.0, stretch.height()));
            let marks = vec![
                Shape::rect_filled(stretch, controls::RADIUS, ink::ink_wash(0.05)),
                Shape::rect_filled(bar, 0.0, ink::RUBRIC),
            ];
            ui.painter().set(lit, Shape::Vec(marks));
        }
    });
    (rects, picked)
}

const ROW: f32 = 22.0;
