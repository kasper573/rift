use std::fmt::Display;
use std::ops::RangeInclusive;
use std::str::FromStr;

use egui::{AsId, Id, InputState, Key, KeyboardShortcut, Modifiers, Response, TextEdit, Ui};

use crate::draft::{Typed, clear_draft, draft_of, in_box, set_draft, typed};
use crate::keys::KeyCap;
use crate::{controls, ink, keys, menu, theme, words};

/// The text field: a line, or `rows` of them, typed in the input box.
pub struct InputField<'t> {
    text: &'t mut String,
    id: Option<Id>,
    unit: Option<&'t str>,
    hint: Option<&'t str>,
    rows: Option<usize>,
    width: Option<f32>,
    char_limit: Option<usize>,
    return_key: Option<Option<KeyboardShortcut>>,
    holds_focus: bool,
}

impl<'t> InputField<'t> {
    pub fn new(text: &'t mut String) -> Self {
        Self {
            text,
            id: None,
            unit: None,
            hint: None,
            rows: None,
            width: None,
            char_limit: None,
            return_key: None,
            holds_focus: false,
        }
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn unit(mut self, unit: &'t str) -> Self {
        self.unit = Some(unit);
        self
    }

    pub fn hint(mut self, hint: &'t str) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = Some(rows);
        self
    }

    /// Narrower than the room it's in, which it otherwise fills.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn char_limit(mut self, char_limit: usize) -> Self {
        self.char_limit = Some(char_limit);
        self
    }

    /// The key that sends what's typed and leaves the field; none keeps the field on every key.
    pub fn return_key(mut self, return_key: Option<KeyboardShortcut>) -> Self {
        self.return_key = Some(return_key);
        self
    }

    /// Keeps the field focused through the key that would move on to the next widget, for
    /// whoever shows the field to read that key as its own.
    pub fn holds_focus(mut self) -> Self {
        self.holds_focus = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let Self {
            text,
            id,
            unit,
            hint,
            rows,
            width,
            char_limit,
            return_key,
            holds_focus,
        } = self;
        within(ui, width, |ui| {
            boxed(ui, unit, |ui| {
                let edit = match rows {
                    Some(rows) => TextEdit::multiline(text).desired_rows(rows),
                    None => TextEdit::singleline(text),
                };
                let mut edit = unframed(edit);
                if let Some(id) = id {
                    edit = edit.id(id);
                }
                if let Some(hint) = hint {
                    edit = edit.hint_text(theme::muted(hint));
                }
                if let Some(char_limit) = char_limit {
                    edit = edit.char_limit(char_limit);
                }
                if let Some(return_key) = return_key {
                    edit = edit.return_key(return_key);
                }
                ui.add(edit.lock_focus(holds_focus))
            })
        })
    }
}

/// Puts the caret of the field `id` after the last character of `text`, the text it holds.
pub fn caret_to_end(ctx: &egui::Context, id: Id, text: &str) {
    caret_to(ctx, id, text.chars().count());
}

/// Marks all of `text`, the text the field `id` holds, so that typing replaces it.
pub fn select_all(ctx: &egui::Context, id: Id, text: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let all = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(text.chars().count()),
    );
    state.cursor.set_char_range(Some(all));
    state.store(ctx, id);
}

/// Puts the caret of the field `id` after character `place` of the text it holds.
pub fn caret_to(ctx: &egui::Context, id: Id, place: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let at = egui::text::CCursor::new(place);
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(at)));
    state.store(ctx, id);
}

/// How many characters of its text stand before the caret of the field `id`, once it has one.
pub fn caret(ctx: &egui::Context, id: Id) -> Option<usize> {
    let range = TextEdit::load_state(ctx, id)?.cursor.char_range()?;
    Some(range.primary.index.0)
}

/// A number within `range` on a slider, beside the field it can be typed into exactly.
pub struct SliderField<'v> {
    name: Id,
    value: &'v mut f32,
    range: RangeInclusive<f32>,
}

impl<'v> SliderField<'v> {
    pub fn new(name: impl AsId, value: &'v mut f32, range: RangeInclusive<f32>) -> Self {
        Self {
            name: Id::new(name),
            value,
            range,
        }
    }

    /// Whether the number moved.
    pub fn show(self, ui: &mut Ui) -> bool {
        let Self { name, value, range } = self;
        ui.horizontal(|ui| {
            let slid = controls::slider(ui, value, range.clone()).changed();
            let typed = NumberField::new(name, value)
                .range(range)
                .width(SLIDER_FIELD_WIDTH)
                .show(ui);
            slid || typed
        })
        .inner
    }
}

/// Numbers typed in an [`InputField`], `, ` between them, taken on Enter or when the field loses
/// focus. One past the range is taken as the nearest it allows; text that doesn't read as the
/// numbers is dropped. Its name tells it from every other field of the page: what is typed stays
/// with it as widgets come and go before it.
pub struct NumberField<'v, N, const K: usize> {
    name: Id,
    values: [&'v mut N; K],
    range: Option<RangeInclusive<N>>,
    unit: Option<&'v str>,
    width: Option<f32>,
    widening: bool,
    grouped: bool,
}

impl<'v, N> NumberField<'v, N, 1> {
    pub fn new(name: impl AsId, value: &'v mut N) -> Self {
        Self::of(name, [value])
    }

    /// Shows its number in thousands, *10,000*, and takes one typed so.
    pub fn grouped(mut self) -> Self {
        self.grouped = true;
        self
    }
}

impl<'v, N, const K: usize> NumberField<'v, N, K> {
    pub fn of(name: impl AsId, values: [&'v mut N; K]) -> Self {
        Self {
            name: Id::new(name),
            values,
            range: None,
            unit: None,
            width: None,
            widening: false,
            grouped: false,
        }
    }

    pub fn range(mut self, range: RangeInclusive<N>) -> Self {
        self.range = Some(range);
        self
    }

    pub fn unit(mut self, unit: &'v str) -> Self {
        self.unit = Some(unit);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Stands wider than its width where its numbers are written longer, so they show whole: for
    /// numbers of no known length.
    pub fn widening(mut self) -> Self {
        self.widening = true;
        self
    }
}

impl<N: Copy + PartialOrd + Display + FromStr, const K: usize> NumberField<'_, N, K> {
    /// Whether new numbers were taken.
    pub fn show(self, ui: &mut Ui) -> bool {
        let Self {
            name,
            values,
            range,
            unit,
            width,
            widening,
            grouped,
        } = self;
        let id = ui.id().with(name);
        let written = |value: &&mut N| {
            if grouped {
                words::grouped(value)
            } else {
                words::with_minus(value)
            }
        };
        let current = values.iter().map(written).collect::<Vec<_>>().join(", ");
        let width = width.map(|width| {
            if widening {
                width.max(width_holding(ui, &current, unit))
            } else {
                width
            }
        });
        let typed = typed(ui, id, &current, |ui, draft| {
            let mut field = InputField::new(draft);
            if let Some(unit) = unit {
                field = field.unit(unit);
            }
            if let Some(width) = width {
                field = field.width(width);
            }
            field.show(ui)
        });
        let Typed::Committed(draft) = typed else {
            return false;
        };
        let draft = if grouped {
            draft.replace(',', "")
        } else {
            draft
        };
        let Some(typed) = draft
            .split(',')
            .map(|part| words::read_number(part).and_then(|n| nearest(n, &range)))
            .collect::<Option<Vec<N>>>()
            .filter(|typed| typed.len() == K)
        else {
            return false;
        };
        let mut changed = false;
        for (value, typed) in values.into_iter().zip(typed) {
            if *value != typed {
                *value = typed;
                changed = true;
            }
        }
        changed
    }
}

/// A number typed in an [`InputField`], or none while the field is empty: taken with every key it
/// reads as a number after, for what shows it as it is typed. What doesn't read as one yet, such
/// as a lone minus sign, stays in the field and leaves the number as it was, and one past the
/// range is taken as the nearest it allows. Its name is as a [`NumberField`]'s.
pub struct OptionalNumberField<'v, N> {
    name: Id,
    value: &'v mut Option<N>,
    range: Option<RangeInclusive<N>>,
    unit: Option<&'v str>,
    width: Option<f32>,
}

impl<'v, N> OptionalNumberField<'v, N> {
    pub fn new(name: impl AsId, value: &'v mut Option<N>) -> Self {
        Self {
            name: Id::new(name),
            value,
            range: None,
            unit: None,
            width: None,
        }
    }

    pub fn range(mut self, range: RangeInclusive<N>) -> Self {
        self.range = Some(range);
        self
    }

    pub fn unit(mut self, unit: &'v str) -> Self {
        self.unit = Some(unit);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

impl<N: Copy + PartialOrd + Display + FromStr> OptionalNumberField<'_, N> {
    /// Whether another number, or none, was taken.
    pub fn show(self, ui: &mut Ui) -> bool {
        let Self {
            name,
            value,
            range,
            unit,
            width,
        } = self;
        let id = ui.id().with(name);
        let current = value.map_or_else(String::new, words::with_minus);
        let mut draft = draft_of(ui, id).unwrap_or(current);
        let mut field = InputField::new(&mut draft);
        field.unit = unit;
        field.width = width;
        let response = in_box(ui, id, |ui| field.show(ui));
        if response.has_focus() {
            set_draft(ui, id, &draft);
        } else {
            clear_draft(ui, id);
        }
        if !response.changed() {
            return false;
        }
        let typed = match draft.trim() {
            "" => None,
            typed => match words::read_number(typed).and_then(|n| nearest(n, &range)) {
                Some(typed) => Some(typed),
                None => return false,
            },
        };
        let changed = *value != typed;
        *value = typed;
        changed
    }
}

/// A search: the field the narrowing of a list is typed in, `key` the shortcut that reaches it.
pub fn search(ui: &mut Ui, text: &mut String, hint: &str, key: Option<&KeyCap>) -> Response {
    boxed(ui, None, |ui| {
        crate::glyph::show(ui, crate::glyph::Mark::Search, 13.0, theme::MUTED);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(key) = key {
                controls::key_hint(ui, key);
            }
            ui.add(
                unframed(TextEdit::singleline(text))
                    .hint_text(theme::muted(hint))
                    .desired_width(ui.available_width()),
            )
        })
        .inner
    })
}

/// A search whose box holds a cross that clears what is typed, there while something is. `clear`
/// is what a screen reader calls the cross.
pub fn clearable_search(ui: &mut Ui, text: &mut String, hint: &str, clear: &str) -> Response {
    let mut cleared = false;
    let response = boxed(ui, None, |ui| {
        crate::glyph::show(ui, crate::glyph::Mark::Search, 13.0, theme::MUTED);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !text.is_empty() {
                let cross = ui
                    .add(egui::Button::new(crate::glyph::Mark::Cross.text(11.0)).frame(false))
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                cross.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, clear)
                });
                cleared = cross.clicked();
            }
            // The cross comes and goes ahead of the field, so the field's id can't be counted
            // from what was laid out before it, or typing the first letter would unfocus it.
            ui.add(
                unframed(TextEdit::singleline(text))
                    .id_salt("search")
                    .hint_text(theme::muted(hint))
                    .desired_width(ui.available_width()),
            )
        })
        .inner
    });
    if cleared {
        text.clear();
    }
    response
}

/// The input box a field sits in, beside its `unit`: an [`InputField`]'s, or one framing a field
/// of its own (a search, a line of styled text, a value shown where it can't be typed). A line of
/// it stands as tall as every control, and focus rings it on its border, never outside it.
pub fn boxed(ui: &mut Ui, unit: Option<&str>, field: impl FnOnce(&mut Ui) -> Response) -> Response {
    let focused_id = ui.ctx().memory(|m| m.focused());
    let mut framed = frame().begin(ui);
    let response = {
        let ui = &mut framed.content_ui;
        ui.set_width(ui.available_width());
        ui.spacing_mut().interact_size.y = ROW_HEIGHT;
        ui.horizontal(|ui| match unit {
            Some(unit) => {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(unit_text(unit));
                    field(ui)
                })
                .inner
            }
            None => field(ui),
        })
        .inner
    };
    let framed = framed.end(ui);
    if focused_id == Some(response.id) || response.has_focus() {
        controls::focus_ring(ui.painter(), framed.rect, controls::RADIUS);
    }
    response
}

/// Draws with `show` a text box that frames itself, the one of what it answers that `typed_in` tells,
/// and rings it as [`boxed`] rings its field while it has the keyboard.
pub fn ringed<R>(
    ui: &mut Ui,
    show: impl FnOnce(&mut Ui) -> R,
    typed_in: impl FnOnce(&R) -> &Response,
) -> R {
    let framed = ui.scope(show);
    if typed_in(&framed.inner).has_focus() {
        controls::focus_ring(ui.painter(), framed.response.rect, controls::RADIUS);
    }
    framed.inner
}

/// A box of text that runs on, two rows tall until it is dragged taller by its corner: what doesn't
/// fit scrolls. Enter confirms it as it does any box, and with Shift breaks the line. `id` keeps how
/// tall it was left.
pub fn text_area(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    hint: &str,
    holds_focus: bool,
) -> Response {
    let line = ui.text_style_height(&egui::TextStyle::Body);
    let least = line * AREA_ROWS as f32 + 2.0 * AREA_MARGIN;
    let tall = id.with("tall");
    let height = ui.data(|data| data.get_temp(tall)).unwrap_or(least);
    let width = ui.available_width();
    let top = ui.cursor().min;
    let response = boxed(ui, None, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                let rows = ((height - 2.0 * AREA_MARGIN) / line) as usize;
                let edit = unframed(TextEdit::multiline(text).desired_rows(rows.max(AREA_ROWS)));
                let breaks = KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter);
                let edit = edit.return_key(breaks).hint_text(theme::muted(hint));
                let edit = edit.id(id).lock_focus(holds_focus);
                let typed = ui.add(edit);
                let confirmed =
                    |input: &InputState| input.key_pressed(Key::Enter) && !input.modifiers.shift;
                if typed.has_focus() && ui.input(confirmed) {
                    typed.surrender_focus();
                }
                typed
            })
            .inner
    });
    let corner = top + egui::vec2(width, height + 2.0 * BORDER_WIDTH);
    let corner = egui::Rect::from_min_max(corner - egui::Vec2::splat(CORNER), corner);
    let grip = ui.interact(corner, id.with("corner"), egui::Sense::drag());
    let taller = height + grip.drag_delta().y;
    if grip.dragged() {
        ui.data_mut(|data| data.insert_temp(tall, taller.max(least)));
    }
    let ink = if grip.hovered() || grip.dragged() {
        ink::INK2
    } else {
        ink::INK3
    };
    for inset in [3.0, 7.0] {
        let from = egui::pos2(corner.right() - 3.0, corner.bottom() - inset - 3.0);
        let to = egui::pos2(corner.right() - inset - 3.0, corner.bottom() - 3.0);
        ui.painter()
            .line_segment([from, to], egui::Stroke::new(1.0, ink));
    }
    grip.on_hover_cursor(egui::CursorIcon::ResizeVertical);
    response
}

const AREA_ROWS: usize = 2;
const AREA_MARGIN: f32 = 2.0;
/// How large the corner is that a text area is dragged by.
const CORNER: f32 = 14.0;

/// The input box's look, for what sits among fields without being typed in (a pick, a key being
/// captured); its contents keep to one row of [`ROW_HEIGHT`], so it stands as tall as a control.
pub fn frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::INPUT)
        .stroke(egui::Stroke::new(BORDER_WIDTH, theme::BORDER))
        .corner_radius(controls::RADIUS)
        .inner_margin(egui::Margin::symmetric(8, 0))
}

/// How tall a row of an input box is within its border.
pub const ROW_HEIGHT: f32 = controls::CONTROL_HEIGHT - 2.0 * BORDER_WIDTH;

/// `edit` as fields type in the input box, for a field [`boxed`] frames itself.
pub fn unframed(edit: TextEdit<'_>) -> TextEdit<'_> {
    edit.frame(egui::Frame::NONE)
        .margin(egui::Margin::symmetric(0, 2))
        .font(egui::TextStyle::Body)
        .desired_width(f32::INFINITY)
}

/// The font fields type in, for a field that lays its text out itself.
pub fn font(ui: &Ui) -> egui::FontId {
    egui::TextStyle::Body.resolve(ui.style())
}

/// Whether a field was left without [`keys::CANCEL`], taking what was typed.
pub fn committed(ui: &Ui, response: &Response) -> bool {
    response.lost_focus() && !ui.input(|i| keys::pressed(i, keys::CANCEL))
}

/// Focus on `response` as what holds it opens, whatever had it before, and while nothing else has
/// it, so a dialog opens typing.
pub fn default_focus(ui: &Ui, response: &Response) {
    let opened = menu::opened_afresh(ui, response.id);
    if opened || ui.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
}

fn unit_text(unit: &str) -> egui::RichText {
    theme::faint(unit).size(12.0)
}

/// How wide an input box stands to show `text` whole, with `unit` after it.
fn width_holding(ui: &Ui, text: &str, unit: Option<&str>) -> f32 {
    let typed = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(ui), theme::TEXT);
    let unit = unit.map_or(0.0, |unit| {
        let unit = egui::WidgetText::from(unit_text(unit)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        unit.size().x + ui.spacing().item_spacing.x
    });
    typed.size().x + unit + frame().total_margin().sum().x
}

fn within(ui: &mut Ui, width: Option<f32>, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    match width {
        Some(width) => {
            ui.scope(|ui| {
                ui.set_max_width(width);
                add(ui)
            })
            .inner
        }
        None => add(ui),
    }
}

fn nearest<N: Copy + PartialOrd>(number: N, range: &Option<RangeInclusive<N>>) -> Option<N> {
    number.partial_cmp(&number)?;
    Some(match range {
        Some(range) if number < *range.start() => *range.start(),
        Some(range) if number > *range.end() => *range.end(),
        _ => number,
    })
}

const SLIDER_FIELD_WIDTH: f32 = 64.0;

const BORDER_WIDTH: f32 = 1.0;
