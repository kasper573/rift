//! A menu down a window's side: its sections, each an icon and a title over the entries in it, the
//! one open picked out by its light ground and a bar at its edge as well as its ink.

use egui::{Align2, Color32, Pos2, Rect, Response, Sense, Ui, Vec2, WidgetInfo, WidgetType};

use crate::face::{Face, TextRole};
use crate::glyph::Icon;
use crate::{controls, ink, sheet, words};

pub const WIDTH: f32 = 232.0;

pub struct MenuSection<'a> {
    pub icon: Icon,
    pub title: &'a str,
    pub entries: Vec<MenuEntry<'a>>,
}

pub struct MenuEntry<'a> {
    pub title: &'a str,
    /// How many things stand under it, where it leads to a list of them.
    pub count: Option<usize>,
    pub open: bool,
}

/// Draws `sections` down the room left, scrolled where it is too low for them, and answers each
/// section's entries' responses in their order. A menu that is `ringed` as a whole has no bar beside
/// the ring.
pub fn show(ui: &mut Ui, sections: &[MenuSection], ringed: bool) -> Vec<Vec<Response>> {
    let area = egui::ScrollArea::vertical().auto_shrink(false);
    let shown = sheet::scroll(ui, area, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let drawn = sections
            .iter()
            .map(|section| {
                heading(ui, section);
                let entries = section.entries.iter();
                entries.map(|entry| row(ui, entry, ringed)).collect()
            })
            .collect();
        ui.add_space(6.0);
        drawn
    });
    shown.inner
}

const HEAD: f32 = 32.0;
const ROW: f32 = 22.0;
const TEXT_LEFT: f32 = 44.0;
const TEXT_RIGHT: f32 = 16.0;
const ICON: f32 = 18.0;
const BAR: f32 = 3.0;

fn heading(ui: &mut Ui, section: &MenuSection) {
    let size = Vec2::new(ui.available_width(), HEAD);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let open = section.entries.iter().any(|entry| entry.open);
    let color = if open { ink::RUBRIC } else { ink::INK2 };
    let middle = rect.bottom() - 13.0;
    let icon = Pos2::new(rect.left() + 24.0, middle);
    let icon = Rect::from_center_size(icon, Vec2::splat(ICON));
    section.icon.paint(ui.painter(), icon, color);
    let title = TextRole::Name.job(section.title, color);
    let title = ui.painter().layout_job(title);
    let at = Pos2::new(rect.left() + TEXT_LEFT, middle - title.size().y / 2.0);
    ui.painter().galley(at, title, color);
}

fn row(ui: &mut Ui, entry: &MenuEntry, ringed: bool) -> Response {
    let size = Vec2::new(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, entry.open, entry.title)
    });
    let painter = ui.painter();
    let fill = if entry.open {
        ink::LIGHT
    } else if response.hovered() {
        ink::gold_wash(0.2)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 0.0, fill);
    if entry.open && !ringed && !response.has_focus() {
        painter.rect_filled(rect.with_max_x(rect.left() + BAR), 0.0, ink::RUBRIC);
    }
    let (face, color, faint) = if entry.open {
        (Face::BookBold, ink::RUBRIC, ink::RUBRIC)
    } else {
        (Face::Book, ink::INK, ink::INK3)
    };
    painter.text(
        Pos2::new(rect.left() + TEXT_LEFT, rect.center().y),
        Align2::LEFT_CENTER,
        entry.title,
        face.id(15.0),
        color,
    );
    if let Some(count) = entry.count {
        painter.text(
            Pos2::new(rect.right() - TEXT_RIGHT, rect.center().y),
            Align2::RIGHT_CENTER,
            words::thousands(count),
            Face::Book.id(13.0),
            faint,
        );
    }
    if response.has_focus() {
        controls::focus_ring(painter, rect, 0.0);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
