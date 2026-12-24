//! Chips: small framed labels that pick, filter or say a mode, set in a row of controls.

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Response, RichText, Sense, Stroke, TextureId, Ui,
    Vec2,
};

use crate::controls::{self, Pill};
use crate::glyph::{self, Icon, Mark};
use crate::{ink, theme};

pub fn plain(ui: &mut Ui, text: impl Into<RichText>) -> Response {
    colored(ui, text, theme::RAISED, theme::TEXT)
}

pub fn colored(ui: &mut Ui, text: impl Into<RichText>, fill: Color32, ink: Color32) -> Response {
    framed(ui, None, text.into(), fill, ink, false)
}

/// A chip that opens a list to choose from, its caret on the right.
pub fn picker(ui: &mut Ui, text: impl Into<RichText>, fill: Color32, ink: Color32) -> Response {
    framed(ui, None, text.into(), fill, ink, true)
}

/// A chip that is on or off, such as a filter.
pub fn toggle(ui: &mut Ui, text: &str, on: bool) -> Response {
    let (fill, ink) = if on {
        (theme::ACCENT_SOFT, theme::TEXT)
    } else {
        (theme::RAISED, theme::MUTED)
    };
    colored(ui, text, fill, ink)
}

/// A colour shown as a small square before its name.
pub fn swatch(ui: &mut Ui, text: impl Into<RichText>, colour: Color32) -> Response {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        ui.painter().rect(
            rect,
            RADIUS,
            colour,
            Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        ui.label(text.into())
    })
    .inner
}

/// A colour and an icon before a name.
pub fn emblem(
    ui: &mut Ui,
    text: impl Into<RichText>,
    colour: Color32,
    icon: TextureId,
) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(EMBLEM), Sense::hover());
        ui.painter().rect(
            rect,
            RADIUS,
            colour,
            Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        let within = rect.shrink(1.0);
        egui::Image::new((icon, within.size())).paint_at(ui, within);
        ui.label(text.into())
    })
    .inner
}

/// One of a few chips of which one is the mode in use.
pub fn mode(ui: &mut Ui, text: impl Into<RichText>, on: bool) -> Response {
    let (fill, ink) = mode_look(on);
    colored(ui, text, fill, ink)
}

/// One of a few chips of which one is the mode in use, its `icon` before its name.
pub fn mode_marked(ui: &mut Ui, icon: Icon, text: impl Into<RichText>, on: bool) -> Response {
    let (fill, ink) = mode_look(on);
    framed(ui, Some(icon), text.into(), fill, ink, false)
}

fn mode_look(on: bool) -> (Color32, Color32) {
    if on {
        (ink::LIGHT, ink::RUBRIC)
    } else {
        (ink::ink_wash(0.05), ink::INK2)
    }
}

/// A pill of what narrows something, and whether its cross was clicked to take it away.
pub fn closable(ui: &mut Ui, text: &str) -> (Response, bool) {
    let mut closed = false;
    let response = controls::pill_with(ui, Pill::Rubric, |ui| {
        ui.label(text);
        if glyph::button(ui, Mark::Cross, 11.0, theme::MUTED, "Remove").clicked() {
            closed = true;
        }
    })
    .response;
    (response.interact(Sense::click()), closed)
}

/// A chip around controls of its own, such as a key to press and a cross that takes it away.
pub fn holding<R>(
    ui: &mut Ui,
    fill: Color32,
    border: Color32,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| ui.horizontal(add).inner)
}

/// A label painted where no layout reaches, such as over a canvas, `anchor`ed at `at`.
pub fn floating(
    painter: &Painter,
    at: Pos2,
    anchor: Align2,
    text: &str,
    fill: Color32,
    ink: Color32,
    size: f32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), ink);
    let rect = anchor.anchor_size(at, galley.size() + Vec2::new(8.0, 2.0));
    painter.rect_filled(rect, RADIUS, fill);
    painter.rect_stroke(
        rect,
        RADIUS,
        Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Outside,
    );
    painter.galley(rect.min + Vec2::new(4.0, 1.0), galley, ink);
    rect
}

const HEIGHT: f32 = 20.0;
const EMBLEM: f32 = 16.0;
const ICON: f32 = 13.0;
const RADIUS: f32 = 3.0;
const PADDING: f32 = 6.0;
const GAP: f32 = 4.0;

/// Drawn at a fixed height under the controls' own, so a chip appearing in a row of controls
/// never makes the row taller.
fn framed(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: RichText,
    fill: Color32,
    ink: Color32,
    caret: bool,
) -> Response {
    let galley = |text: RichText| {
        egui::WidgetText::from(text.color(ink)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        )
    };
    let label = galley(text.size(12.5));
    let mark = caret.then(|| galley(Mark::CaretDown.text(10.0)));
    let marked = mark.as_ref().map_or(0.0, |mark| mark.size().x + GAP);
    let led = icon.map_or(0.0, |_| ICON + GAP);
    let size = Vec2::new(led + label.size().x + marked + 2.0 * PADDING, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label.text())
    });
    let painter = ui.painter();
    painter.rect(
        rect,
        RADIUS,
        fill,
        Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    if let Some(icon) = icon {
        let at = egui::pos2(rect.left() + PADDING, rect.center().y - ICON / 2.0);
        icon.paint(painter, Rect::from_min_size(at, Vec2::splat(ICON)), ink);
    }
    let left = rect.left() + PADDING + led;
    let at = |x: f32, height: f32| egui::pos2(x, rect.center().y - height / 2.0);
    let mark_x = left + label.size().x + GAP;
    painter.galley(at(left, label.size().y), label, ink);
    if let Some(mark) = mark {
        painter.galley(at(mark_x, mark.size().y), mark, ink);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The steps of a task in a row, each a chip: the one open inked, those before it lit as done,
/// those after it plain. Says the step clicked, by its index, while `enabled`.
pub fn steps(
    ui: &mut Ui,
    id: egui::Id,
    labels: &[&str],
    open: usize,
    enabled: bool,
) -> Option<usize> {
    let font = crate::face::Face::BookMedium.id(STEP_TEXT);
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = STEP_GAP;
        for (index, label) in labels.iter().enumerate() {
            let text = ui
                .painter()
                .layout_no_wrap((*label).to_owned(), font.clone(), ink::INK);
            let size = Vec2::new(text.size().x + 2.0 * STEP_PAD, STEP_HEIGHT);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let response = ui
                .interact(rect, id.with(index), Sense::click())
                .union(response);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, index == open, *label)
            });
            let (fill, color) = match index.cmp(&open) {
                std::cmp::Ordering::Equal => (ink::INK, ink::CREAM),
                std::cmp::Ordering::Less => (ink::HONEY, ink::INK),
                std::cmp::Ordering::Greater => (ink::LIGHT, ink::INK3),
            };
            let painter = ui.painter();
            painter.rect(
                rect,
                STEP_HEIGHT / 2.0,
                fill,
                Stroke::new(1.0, ink::ink_wash(0.35)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font.clone(),
                color,
            );
            if enabled
                && response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                clicked = Some(index);
            }
        }
    });
    clicked
}

const STEP_TEXT: f32 = 14.0;
const STEP_HEIGHT: f32 = 30.0;
const STEP_PAD: f32 = 13.0;
const STEP_GAP: f32 = 8.0;
