//! The box of a colour: a patch that opens a plate to pick another on.

use egui::ecolor::Hsva;
use egui::{
    AsId, Color32, Id, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, WidgetType,
};

use crate::controls::{CONTROL_HEIGHT, RADIUS};
use crate::draft::drafted;
use crate::input::{InputField, NumberField};
use crate::{face, ink, menu, theme};

/// A patch of `rgb`, picked anew on the plate it opens. Says whether it changed. Its name tells it
/// from every other patch of the page: its plate stays open as widgets come and go before it.
pub fn solid(ui: &mut Ui, name: impl AsId, rgb: &mut [u8; 3]) -> bool {
    let [r, g, b] = *rgb;
    let mut whole = [r, g, b, u8::MAX];
    let changed = patch(ui, name, &mut whole, false);
    rgb.copy_from_slice(&whole[..3]);
    changed
}

/// A patch of `rgba`, how clear it is among it, picked anew on the plate it opens. Says whether it
/// changed. It is named as a [`solid`] one is.
pub fn clear(ui: &mut Ui, name: impl AsId, rgba: &mut [u8; 4]) -> bool {
    patch(ui, name, rgba, true)
}

/// `rgba` as it is typed, with how clear it is where it isn't solid.
pub fn hex([r, g, b, a]: [u8; 4]) -> String {
    if a == u8::MAX {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The colour `typed` says, as [`hex`] writes one.
pub fn from_hex(typed: &str) -> Option<[u8; 4]> {
    let digits = typed.trim().trim_start_matches('#');
    let bytes: Option<Vec<u8>> = (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok())
        .collect();
    match *bytes? {
        [r, g, b] => Some([r, g, b, u8::MAX]),
        [r, g, b, a] => Some([r, g, b, a]),
        _ => None,
    }
}

fn patch(ui: &mut Ui, name: impl AsId, rgba: &mut [u8; 4], clears: bool) -> bool {
    let id = ui.id().with(name);
    let (rect, _) = ui.allocate_exact_size(PATCH, Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    let shown = hex(*rgba);
    response.widget_info(|| {
        let said = format!("Colour {shown}");
        WidgetInfo::labeled(WidgetType::ColorButton, ui.is_enabled(), said)
    });
    paint_patch(ui, rect, *rgba);
    let edge = if response.hovered() {
        ink::INK
    } else {
        theme::BORDER
    };
    let edge = Stroke::new(1.0, edge);
    ui.painter()
        .rect_stroke(rect, RADIUS, edge, StrokeKind::Inside);
    if response.has_focus() {
        crate::controls::focus_ring(ui.painter(), rect, RADIUS);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let before = *rgba;
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| menu::typed_in(ui, |ui| plate(ui, id.with("plate"), rgba, clears)));
    *rgba != before
}

fn paint_patch(ui: &Ui, rect: Rect, [r, g, b, a]: [u8; 4]) {
    let painter = ui.painter();
    if a < u8::MAX {
        checks(ui, rect);
    }
    painter.rect_filled(rect, RADIUS, Color32::from_rgba_unmultiplied(r, g, b, a));
}

/// The squares a clear colour is seen over.
fn checks(ui: &Ui, rect: Rect) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    let columns = (rect.width() / CHECK).ceil() as u32;
    let rows = (rect.height() / CHECK).ceil() as u32;
    for (column, row) in (0..columns).flat_map(|column| (0..rows).map(move |row| (column, row))) {
        if (column + row) % 2 == 0 {
            let at = rect.min + Vec2::new(column as f32, row as f32) * CHECK;
            let square = Rect::from_min_size(at, Vec2::splat(CHECK));
            painter.rect_filled(square, 0.0, Color32::from_gray(200));
        }
    }
}

fn plate(ui: &mut Ui, id: Id, rgba: &mut [u8; 4], clears: bool) {
    ui.set_width(PLATE.x);
    let mut hsva = kept(ui, id, *rgba);
    let was = hsva;

    let (rect, response) = ui.allocate_exact_size(PLATE, Sense::click_and_drag());
    if let Some(at) = pulled(&response) {
        hsva.s = share(at.x, rect.left(), rect.right());
        hsva.v = 1.0 - share(at.y, rect.top(), rect.bottom());
    }
    let hue = Hsva::new(hsva.h, 1.0, 1.0, 1.0);
    // Between corners alone a square's shades would come out bent along its diagonal.
    grid(ui, rect, [SHADES, SHADES], |across, down| {
        Hsva::new(hue.h, across, 1.0 - down, 1.0).into()
    });
    let spot = Pos2::new(
        egui::lerp(rect.x_range(), hsva.s),
        egui::lerp(rect.y_range(), 1.0 - hsva.v),
    );
    let painter = ui.painter();
    painter.circle_stroke(spot, 5.0, Stroke::new(2.5, Color32::WHITE));
    painter.circle_stroke(spot, 6.0, Stroke::new(1.0, ink::INK));
    named(&response, "How strong and how bright");

    let shades = |at: f32| Hsva::new(at, 1.0, 1.0, 1.0).into();
    bar(ui, "Hue", &mut hsva.h, [SHADES, 1], shades);
    if clears {
        let plain = Hsva { a: 1.0, ..hsva };
        let [r, g, b] = plain.to_srgb();
        let shades = |at: f32| Color32::from_rgba_unmultiplied(r, g, b, (at * 255.0) as u8);
        bar(ui, "How solid", &mut hsva.a, [1, 1], shades);
    }
    if hsva != was {
        *rgba = bytes(hsva);
    }
    typed_exactly(ui, id, rgba, clears);
    ui.data_mut(|data| data.insert_temp(id, (*rgba, hsva)));
}

/// The colour as it was last picked here, which keeps the hue of a grey one, or `rgba` when it
/// changed from elsewhere since.
fn kept(ui: &Ui, id: Id, rgba: [u8; 4]) -> Hsva {
    let kept = ui.data(|data| data.get_temp::<([u8; 4], Hsva)>(id));
    let [r, g, b, a] = rgba;
    kept.filter(|(of, _)| *of == rgba)
        .map_or(Hsva::from_srgba_unmultiplied([r, g, b, a]), |(_, hsva)| {
            hsva
        })
}

fn bytes(hsva: Hsva) -> [u8; 4] {
    let [r, g, b] = Hsva { a: 1.0, ..hsva }.to_srgb();
    [r, g, b, (hsva.a * 255.0).round() as u8]
}

fn typed_exactly(ui: &mut Ui, id: Id, rgba: &mut [u8; 4], clears: bool) {
    ui.horizontal(|ui| {
        let [r, g, b, _] = *rgba;
        let held = hex([r, g, b, u8::MAX]);
        let typed = drafted(ui, id.with("typed"), &held, |ui, draft| {
            InputField::new(draft).width(HEX).show(ui)
        });
        if let Some([r, g, b, _]) = typed.as_deref().and_then(from_hex) {
            rgba[..3].copy_from_slice(&[r, g, b]);
        }
        if clears {
            ui.label(face::small("Solid"));
            let mut solid = (f32::from(rgba[3]) / 2.55).round();
            let field = NumberField::new((id, "solid"), &mut solid)
                .range(0.0..=100.0)
                .unit("%");
            if field.width(SOLID).show(ui) {
                rgba[3] = (solid * 2.55).round() as u8;
            }
        }
    });
}

/// A strip `share` of the way along which is picked, painted with `shade` of each place on it.
fn bar(ui: &mut Ui, name: &str, share: &mut f32, cells: [u32; 2], shade: impl Fn(f32) -> Color32) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(PLATE.x, BAR), Sense::click_and_drag());
    if let Some(at) = pulled(&response) {
        *share = self::share(at.x, rect.left(), rect.right());
    }
    checks(ui, rect);
    grid(ui, rect, cells, |across, _| shade(across));
    let at = egui::lerp(rect.x_range(), *share);
    let mark = Rect::from_center_size(Pos2::new(at, rect.center().y), Vec2::new(5.0, BAR + 4.0));
    ui.painter().rect(
        mark,
        1.0,
        Color32::WHITE,
        Stroke::new(1.0, ink::INK),
        StrokeKind::Inside,
    );
    named(&response, name);
}

fn named(response: &Response, name: &str) {
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Slider, true, name));
}

fn pulled(response: &Response) -> Option<Pos2> {
    let held = response.is_pointer_button_down_on() || response.clicked();
    response.interact_pointer_pos().filter(|_| held)
}

fn share(at: f32, from: f32, to: f32) -> f32 {
    egui::remap_clamp(at, from..=to, 0.0..=1.0)
}

/// Fills `rect` with what `shade` says of each place, by how far across and down it is.
fn grid(ui: &Ui, rect: Rect, [columns, rows]: [u32; 2], shade: impl Fn(f32, f32) -> Color32) {
    let mut mesh = Mesh::default();
    for row in 0..=rows {
        for column in 0..=columns {
            let (across, down) = (column as f32 / columns as f32, row as f32 / rows as f32);
            let at = rect.min + rect.size() * Vec2::new(across, down);
            mesh.colored_vertex(at, shade(across, down));
        }
    }
    let wide = columns + 1;
    for corner in (0..rows).flat_map(|row| (0..columns).map(move |column| row * wide + column)) {
        mesh.add_triangle(corner, corner + 1, corner + wide);
        mesh.add_triangle(corner + 1, corner + wide, corner + wide + 1);
    }
    ui.painter().add(Shape::mesh(mesh));
}

const PATCH: Vec2 = Vec2::new(40.0, CONTROL_HEIGHT);
const PLATE: Vec2 = Vec2::new(220.0, 150.0);
const BAR: f32 = 16.0;
const CHECK: f32 = 6.0;
const SHADES: u32 = 24;
const HEX: f32 = 90.0;
const SOLID: f32 = 62.0;
