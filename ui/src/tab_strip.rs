//! The tabs of a window's open pages: each with an icon, its title and a cross that closes it,
//! narrowed to share the strip once they no longer fit whole.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, Galley, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, WidgetType,
};

use crate::face::TextRole;
use crate::glyph::{Icon, Mark};
use crate::{controls, ink};

pub const HEIGHT: f32 = 36.0;

#[derive(Clone, Debug)]
pub struct StripTab {
    pub icon: Icon,
    pub icon_color: Color32,
    pub title: String,
    /// What the tab holds that isn't done yet, such as edits not saved: said under the pointer,
    /// and marked beside the title.
    pub pending: Option<String>,
}

/// The strip as drawn: every tab's rect and response, in order, and what the user asked of it.
pub struct TabStripOutput {
    pub tabs: Vec<Response>,
    pub picked: Option<usize>,
    /// The tab whose cross, or which itself with the middle button, was clicked.
    pub closed: Option<usize>,
}

/// Draws `tabs` over a rule across the room left, `front` the one in front.
pub fn show(ui: &mut Ui, tabs: &[StripTab], front: usize) -> TabStripOutput {
    let (strip, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::hover());
    let room = Rect::from_min_max(
        strip.min + Vec2::new(INSET, HEIGHT - TAB_HEIGHT),
        strip.max - Vec2::new(INSET, 0.0),
    );
    let titles: Vec<Arc<Galley>> = tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| title(ui, tab, index == front, f32::INFINITY))
        .collect();
    let widths = shared_widths(&titles, room.width());
    let rule = strip.bottom() - 0.5;
    ui.painter().line_segment(
        [
            Pos2::new(strip.left(), rule),
            Pos2::new(strip.right(), rule),
        ],
        Stroke::new(1.0, ink::ink_wash(0.35)),
    );
    let mut out = TabStripOutput {
        tabs: Vec::new(),
        picked: None,
        closed: None,
    };
    let mut left = room.left();
    for (index, (tab, whole)) in tabs.iter().zip(titles).enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(left, room.top()),
            Vec2::new(widths[index], TAB_HEIGHT),
        );
        left = rect.right() + GAP;
        let fits = rect.width() - around() >= whole.size().x;
        let galley = if fits {
            whole
        } else {
            title(ui, tab, index == front, rect.width() - around())
        };
        let (response, closed) = one(ui, rect, index, tab, galley, index == front);
        if closed || response.middle_clicked() {
            out.closed = Some(index);
        } else if response.clicked() {
            out.picked = Some(index);
        }
        out.tabs.push(if fits {
            response
        } else {
            response.on_hover_text(&tab.title)
        });
    }
    out
}

const INSET: f32 = 8.0;
const TAB_HEIGHT: f32 = 30.0;
const GAP: f32 = 4.0;
const PAD: f32 = 12.0;
const ICON: f32 = 14.0;
const ICON_GAP: f32 = 8.0;
const CROSS: f32 = 20.0;
const CROSS_GAP: f32 = 4.0;
const LEAST_TITLE: f32 = 18.0;

/// What a tab takes besides its title.
fn around() -> f32 {
    PAD + ICON + ICON_GAP + CROSS_GAP + CROSS + PAD / 2.0
}

fn title(ui: &Ui, tab: &StripTab, front: bool, width: f32) -> Arc<Galley> {
    let color = if front { ink::RUBRIC } else { ink::INK2 };
    let mut job = TextRole::Tab.job(&tab.title, color);
    if tab.pending.is_some() {
        job.append(" \u{2022}", 0.0, TextRole::Tab.format(ink::OCHRE));
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// How wide each tab stands: whole while they all fit, else the widest give way first until the
/// strip holds them.
fn shared_widths(titles: &[Arc<Galley>], room: f32) -> Vec<f32> {
    let whole: Vec<f32> = titles
        .iter()
        .map(|title| title.size().x.ceil() + around())
        .collect();
    let room = room - GAP * titles.len().saturating_sub(1) as f32;
    if whole.iter().sum::<f32>() <= room {
        return whole;
    }
    let mut rising = whole.clone();
    rising.sort_by(f32::total_cmp);
    let mut left = room;
    let mut most = 0.0;
    for (at, width) in rising.iter().enumerate() {
        let share = left / (rising.len() - at) as f32;
        most = share;
        if *width > share {
            break;
        }
        left -= width;
    }
    let most = most.max(LEAST_TITLE + around());
    whole.into_iter().map(|width| width.min(most)).collect()
}

fn one(
    ui: &mut Ui,
    rect: Rect,
    index: usize,
    tab: &StripTab,
    title: Arc<Galley>,
    front: bool,
) -> (Response, bool) {
    let id = ui.id().with(("tab", index));
    let response = ui.interact(rect, id, Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, front, &tab.title));
    let cross_rect = Rect::from_center_size(
        Pos2::new(rect.right() - PAD / 2.0 - CROSS / 2.0, rect.center().y),
        Vec2::splat(CROSS),
    );
    let cross = ui.interact(cross_rect, id.with("close"), Sense::click());
    cross.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, true, format!("Close {}", tab.title))
    });
    let painter = ui.painter();
    let corners = CornerRadius {
        nw: 4,
        ne: 4,
        sw: 0,
        se: 0,
    };
    let (fill, edge) = if front {
        (ink::LIGHT, ink::ink_wash(0.5))
    } else if response.hovered() {
        (ink::gold_wash(0.2), ink::ink_wash(0.35))
    } else {
        (ink::ink_wash(0.05), ink::ink_wash(0.35))
    };
    painter.rect(
        rect,
        corners,
        fill,
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    if front {
        let lip = rect.bottom() - 0.5;
        painter.line_segment(
            [
                Pos2::new(rect.left() + 1.0, lip),
                Pos2::new(rect.right() - 1.0, lip),
            ],
            Stroke::new(1.0, ink::LIGHT),
        );
    }
    let icon = Rect::from_center_size(
        Pos2::new(rect.left() + PAD + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
    );
    tab.icon.paint(painter, icon, tab.icon_color);
    let at = Pos2::new(
        icon.right() + ICON_GAP,
        rect.center().y - title.size().y / 2.0,
    );
    painter.galley(at, title, ink::INK);
    if cross.hovered() {
        painter.rect_filled(cross_rect, controls::RADIUS, ink::ink_wash(0.08));
    }
    Mark::Cross.paint(
        painter,
        Rect::from_center_size(cross_rect.center(), Vec2::splat(11.0)),
        if front || cross.hovered() {
            ink::INK
        } else {
            ink::INK3
        },
    );
    if response.has_focus() {
        controls::focus_ring(painter, rect.shrink(2.0), controls::RADIUS);
    }
    if cross.has_focus() {
        controls::focus_ring(painter, cross_rect, controls::RADIUS);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = match &tab.pending {
        Some(pending) => response.on_hover_text(pending),
        None => response,
    };
    let closed = cross
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked();
    (response, closed)
}
