//! Ways to go on with what is being typed, listed by the field it is typed in: what a code editor
//! shows at its caret.

use egui::{
    Align, Align2, Area, Context, Id, Layout, Margin, Order, Rect, ScrollArea, Sense, Stroke, Ui,
    UiBuilder, Vec2, WidgetInfo, WidgetType,
};

use crate::face::TextRole;
use crate::{float, form, ink, sheet};

/// One way to go on: what would be typed, what it is besides, and whether it is dimmed for being
/// refused for now. A suggestion that names a thing shows as `drawn` draws it, where it has a way.
pub struct Suggestion<'a> {
    pub text: &'a str,
    pub detail: &'a str,
    pub muted: bool,
    pub drawn: Option<&'a dyn DrawnSuggestion>,
}

/// A suggestion that shows as more than words: how wide it is, how tall where it has no more than
/// `width`, and how it draws itself in that room.
pub trait DrawnSuggestion {
    fn width(&self, ui: &Ui) -> f32;
    fn height(&self, _ui: &Ui, _width: f32) -> f32 {
        ROW
    }
    fn draw(&self, ui: &mut Ui);
}

const ROW: f32 = 22.0;
const PAD: f32 = 8.0;
/// How far the list hangs from its field, and how far a row's detail stands from its text.
const GAP: f32 = 4.0;
const APART: f32 = 24.0;
/// How many rows stand in sight at once, the others a scroll away.
const IN_SIGHT: usize = 12;

/// Lists `suggestions` by the field at `field`: under it where the screen has the room, over it
/// otherwise, as wide as its longest row. One the window has no room for goes on over more lines,
/// with what it is besides under it. `heading`, when there is one, says what is being typed;
/// the `selected` suggestion is lit, and in sight as it comes to be. Returns the place of the
/// suggestion clicked.
pub fn suggestions(
    gui: &Context,
    id: Id,
    field: Rect,
    heading: &str,
    suggestions: &[Suggestion],
    selected: usize,
) -> Option<usize> {
    // The side is that of the longest list there could be, so it stays as typing shortens the list.
    let rows = IN_SIGHT + usize::from(!heading.is_empty());
    let tall = rows as f32 * ROW + 2.0 * PAD;
    let under = field.bottom() + GAP + tall <= gui.content_rect().bottom();
    let (pivot, at) = if under {
        (Align2::LEFT_TOP, field.left_bottom() + Vec2::new(0.0, GAP))
    } else {
        (Align2::LEFT_BOTTOM, field.left_top() - Vec2::new(0.0, GAP))
    };
    let area = Area::new(id)
        .order(Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(at)
        .fade_in(false);
    float::anchored(gui, area, |ui| {
        sheet::note(ui, Margin::same(PAD as i8), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = |role: TextRole, text: &str| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), role.font_id(), ink::INK)
                    .size()
                    .x
            };
            let bar = ui.spacing().scroll.allocated_width();
            let most = gui.content_rect().width() - bar - 4.0 * PAD;
            let widths = suggestions.iter().map(|suggestion| {
                let own = suggestion.drawn.map_or_else(
                    || width(TextRole::Mono, suggestion.text),
                    |drawn| drawn.width(ui),
                );
                (own, width(TextRole::Small, suggestion.detail))
            });
            let widths: Vec<(f32, f32)> = widths.collect();
            let beside = |(own, detail): (f32, f32)| own + APART + detail + 2.0 * PAD;
            let wide = (widths.iter())
                .map(|row| beside(*row))
                .fold(width(TextRole::Small, heading) + 2.0 * PAD, f32::max)
                .min(most);
            if !heading.is_empty() {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(wide, ROW), Sense::hover());
                ui.painter().text(
                    rect.left_center() + Vec2::new(PAD, 0.0),
                    Align2::LEFT_CENTER,
                    heading,
                    TextRole::Small.font_id(),
                    ink::INK2,
                );
                if !suggestions.is_empty() {
                    form::rule_with(ui, Stroke::new(1.0, ink::ink_wash(0.18)));
                }
            }
            let lit_id = id.with("lit");
            let was_lit: Option<usize> = ui.data(|data| data.get_temp(lit_id));
            let comes_lit = was_lit != Some(selected);
            ui.data_mut(|data| data.insert_temp(lit_id, selected));
            let mut clicked = None;
            let mut list = |ui: &mut Ui| {
                for (place, (suggestion, widths)) in suggestions.iter().zip(&widths).enumerate() {
                    let stacked = beside(*widths) > wide;
                    let own = match suggestion.drawn {
                        Some(drawn) if stacked => drawn.height(ui, wide - 2.0 * PAD),
                        _ => ROW,
                    };
                    let detail = if stacked && !suggestion.detail.is_empty() {
                        ROW
                    } else {
                        0.0
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(wide, own + detail), Sense::click());
                    response.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, true, suggestion.text)
                    });
                    if place == selected {
                        if comes_lit {
                            response.scroll_to_me(None);
                        }
                        ui.painter().rect_filled(rect, 2.0, ink::HONEY2);
                    } else if response.hovered() {
                        ui.painter()
                            .rect_filled(rect, 2.0, ink::wash(ink::HONEY2, 0.45));
                    }
                    let ink = if suggestion.muted {
                        ink::INK3
                    } else {
                        ink::INK
                    };
                    let line = Rect::from_min_size(rect.min, Vec2::new(wide, own));
                    match suggestion.drawn {
                        Some(drawn) => {
                            let room = UiBuilder::new()
                                .max_rect(line.shrink2(Vec2::new(PAD, 0.0)))
                                .layout(Layout::left_to_right(Align::Center));
                            drawn.draw(&mut ui.new_child(room));
                        }
                        None => {
                            ui.painter().text(
                                line.left_center() + Vec2::new(PAD, 0.0),
                                Align2::LEFT_CENTER,
                                suggestion.text,
                                TextRole::Mono.font_id(),
                                ink,
                            );
                        }
                    }
                    let end = Rect::from_min_max(rect.max - Vec2::new(wide, ROW), rect.max);
                    let end = if stacked { end } else { line };
                    ui.painter().text(
                        end.right_center() - Vec2::new(PAD, 0.0),
                        Align2::RIGHT_CENTER,
                        suggestion.detail,
                        TextRole::Small.font_id(),
                        ink::INK2,
                    );
                    if response.clicked() {
                        clicked = Some(place);
                    }
                }
            };
            if suggestions.len() > IN_SIGHT {
                ScrollArea::vertical()
                    .max_height(IN_SIGHT as f32 * ROW)
                    .show(ui, |ui| {
                        ui.set_width(wide + bar);
                        list(ui);
                    });
            } else {
                list(ui);
            }
            clicked
        })
        .inner
    })
    .inner
}
