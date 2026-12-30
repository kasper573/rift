//! A row of a list that is worked in place: a grip where its order means something, what it
//! holds, and the marks that copy it and take it away, shown on the row at hand in room every row
//! keeps for them.

use egui::layers::ShapeIdx;
use egui::{
    Align, EventFilter, Id, Layout, Margin, Rangef, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::controls::{self, CONTROL_HEIGHT};
use crate::glyph::{self, Mark};
use crate::{ends, ink, theme};

pub struct ListRow<'a> {
    /// The list it is a row of.
    pub list: Id,
    pub index: usize,
    /// What it is called: *skill 2*.
    pub name: &'a str,
    /// Whether it can be carried to another place.
    pub ordered: bool,
    pub copies: bool,
    /// Why it can't be taken away, when it can't.
    pub kept: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAct {
    Copy,
    Remove,
}

pub struct RowShown {
    pub rect: Rect,
    pub act: Option<RowAct>,
    /// Whether the row itself has the keyboard, so keys act on it and not on a box within it.
    pub keys: bool,
    pub marks: RowMarks,
}

/// Where the marks of a row stand: what carries it, copies it and takes it away.
#[derive(Clone, Copy, Debug, Default)]
pub struct RowMarks {
    pub grip: Option<Rect>,
    pub copy: Option<Rect>,
    pub remove: Option<Rect>,
}

impl ListRow<'_> {
    pub fn show(self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> RowShown {
        let id = self.list.with(self.index);
        let marked = marked(ui, self.list) == Some(self.index);
        let whole = ui.available_rect_before_wrap();
        let mut act = None;
        let mut marks = RowMarks::default();
        let known: Option<Rect> = ui.data(|data| data.get_temp(id.with("rect")));
        // A row drawn for the first time stands in one line's height until its own is known: a
        // row that isn't there at all in a pass loses the keyboard it was just given.
        let size = known.map_or_else(
            || Vec2::new(whole.width().min(ui.clip_rect().width()), CONTROL_HEIGHT),
            |known| known.size(),
        );
        // Laid under what the row holds, so a press on a box within it is the box's.
        let itself = ui.interact(Rect::from_min_size(whole.min, size), id, Sense::click());
        let shown = egui::Frame::new()
            .fill(fill_of(marked))
            .stroke(edge_of(marked))
            .corner_radius(controls::RADIUS)
            .inner_margin(Margin::symmetric(PADDING.x as i8, PADDING.y as i8))
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.ordered {
                        let grip = controls::drag_handle(ui, self.list, self.index);
                        if grip.clicked() || grip.drag_started() {
                            focus(ui, self.list, self.index);
                        }
                        marks.grip = Some(grip.rect);
                    }
                    let ends = self.ends();
                    let room = (ui.available_width() - ends - 6.0).max(40.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(room, CONTROL_HEIGHT),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(room);
                            add(ui);
                        },
                    );
                    act = self.marks(ui, ends, marked, &mut marks);
                });
            });
        let rect = shown.response.rect;
        ui.data_mut(|data| data.insert_temp(id.with("rect"), rect));
        let keys = self.takes_keys(ui, &itself, rect);
        RowShown {
            rect,
            act,
            keys,
            marks,
        }
    }

    /// The row as one of `table`: its cells, each a widget `draw` adds, between its grip and its
    /// marks, and across all of them what `draw` puts under them.
    pub fn show_in(
        self,
        ui: &mut Ui,
        table: &mut RowTable,
        mut draw: impl FnMut(&mut Ui, TablePart),
    ) -> RowShown {
        let id = self.list.with(self.index);
        let marked = marked(ui, self.list) == Some(self.index);
        let top = ui.cursor().top() - PADDING.y;
        let known: Option<Rect> = ui.data(|data| data.get_temp(id.with("rect")));
        let height = known.map_or(CONTROL_HEIGHT + 2.0 * PADDING.y, |known| known.height());
        let across = table.across.unwrap_or_else(|| ui.max_rect().x_range());
        // Laid under what the row holds, so a press on a box within it is the box's.
        let itself = Rect::from_x_y_ranges(across, top..=top + height);
        let itself = ui.interact(itself, id, Sense::click());
        let ground = ui.painter().add(Shape::Noop);
        let mut marks = RowMarks::default();
        if self.ordered {
            ui.vertical(|ui| {
                let grip = controls::drag_handle(ui, self.list, self.index);
                if grip.clicked() || grip.drag_started() {
                    focus(ui, self.list, self.index);
                }
                marks.grip = Some(grip.rect);
            });
        }
        draw(ui, TablePart::Cells);
        let bottom = ui.min_rect().bottom();
        let mut act = None;
        ui.vertical(|ui| {
            let ends = self.ends();
            act = self.marks(ui, ends, marked, &mut marks);
            let under = Rect::from_x_y_ranges(across, bottom + UNDER..=f32::INFINITY);
            let under = under.shrink2(Vec2::new(PADDING.x, 0.0));
            let mut under = ui.new_child(egui::UiBuilder::new().max_rect(under));
            draw(&mut under, TablePart::Under);
            let height = under.min_rect().height();
            if height > 0.0 {
                ui.set_min_height(bottom + UNDER + height - ui.min_rect().top());
            }
        });
        let bottom = ui.min_rect().bottom().max(bottom) + PADDING.y;
        ui.end_row();
        let rect = Rect::from_x_y_ranges(across, top..=bottom);
        table.grounds.push((ground, rect.y_range(), marked));
        ui.data_mut(|data| data.insert_temp(id.with("rect"), rect));
        let keys = self.takes_keys(ui, &itself, rect);
        RowShown {
            rect,
            act,
            keys,
            marks,
        }
    }

    /// The room its marks take at its end.
    fn ends(&self) -> f32 {
        let marks = if self.copies { 2.0 } else { 1.0 };
        marks * MARK + 6.0
    }

    /// Whether the keys are about the row, `itself` being what is pressed of it beside what it holds
    /// in `rect`.
    pub fn takes_keys(&self, ui: &Ui, itself: &Response, rect: Rect) -> bool {
        itself.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), self.name)
        });
        if itself.clicked() {
            itself.request_focus();
        }
        let within = typed_within(ui, rect);
        if itself.has_focus() || within {
            mark(ui, self.list, Some(self.index));
        }
        hold_within(ui, self.list, self.index, rect);
        if itself.has_focus() {
            let filter = EventFilter {
                vertical_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(itself.id, filter));
            controls::focus_ring(ui.painter(), rect, controls::RADIUS);
        }
        itself.has_focus()
    }

    fn marks(&self, ui: &mut Ui, width: f32, marked: bool, marks: &mut RowMarks) -> Option<RowAct> {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, CONTROL_HEIGHT), Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        if let Some(kept) = self.kept {
            let lock = |(): &mut (), ui: &mut Ui| {
                glyph::show(ui, Mark::Lock, 13.0, theme::FAINT);
            };
            ends::show(&mut ui, &mut (), |(), _| {}, lock);
            response.on_hover_text(kept);
            return None;
        }
        if !marked {
            ui.multiply_opacity(UNMARKED);
        }
        let mut act = None;
        ends::show(
            &mut ui,
            &mut act,
            |_, _| {},
            |act, ui| {
                if self.copies {
                    let said = format!("Copy {}", self.name);
                    let copy = glyph::button(ui, Mark::Duplicate, MARK, ink::INK3, &said);
                    marks.copy = Some(copy.rect);
                    if copy.clicked() {
                        *act = Some(RowAct::Copy);
                    }
                }
                let remove = controls::remove(ui, &format!("Remove {}", self.name));
                marks.remove = Some(remove.rect);
                if remove.clicked() {
                    *act = Some(RowAct::Remove);
                }
            },
        );
        act
    }
}

/// What a row of a table draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TablePart {
    Cells,
    /// What stands under its cells, across all of them.
    Under,
}

/// Rows laid out as a table, every column as wide as the widest of its cells.
pub struct RowTable {
    /// From where to where its rows reach, once it was drawn.
    across: Option<Rangef>,
    grounds: Vec<(ShapeIdx, Rangef, bool)>,
}

/// The table of the list `list`, whose rows `add` shows in it, with a row of titles over them where
/// it adds one.
pub fn table<R>(ui: &mut Ui, list: Id, add: impl FnOnce(&mut Ui, &mut RowTable) -> R) -> R {
    let across = list.with("across");
    let mut rows = RowTable {
        across: ui.data(|data| data.get_temp(across)),
        grounds: Vec::new(),
    };
    let sides = Margin::symmetric(PADDING.x as i8, 0);
    let shown = egui::Frame::new().inner_margin(sides).show(ui, |ui| {
        egui::Grid::new(list.with("table"))
            .spacing(Vec2::new(PADDING.x, 2.0 * PADDING.y + BETWEEN))
            .min_col_width(0.0)
            .min_row_height(0.0)
            .show(ui, |ui| add(ui, &mut rows))
            .inner
    });
    let reaches = shown.response.rect.x_range();
    ui.data_mut(|data| data.insert_temp(across, reaches));
    for (ground, down, marked) in rows.grounds {
        let row = egui::epaint::RectShape::new(
            Rect::from_x_y_ranges(reaches, down),
            controls::RADIUS,
            fill_of(marked),
            edge_of(marked),
            StrokeKind::Inside,
        );
        ui.painter().set(ground, row);
    }
    shown.inner
}

fn fill_of(marked: bool) -> egui::Color32 {
    if marked { ink::LIGHT } else { theme::INPUT }
}

fn edge_of(marked: bool) -> Stroke {
    let edge = if marked { ink::RUBRIC } else { theme::BORDER };
    Stroke::new(1.0, edge)
}

/// The row of the list `list` that is at hand.
pub fn marked(ui: &Ui, list: Id) -> Option<usize> {
    ui.data(|data| data.get_temp::<usize>(list.with("marked")))
}

pub fn mark(ui: &Ui, list: Id, index: Option<usize>) {
    let id = list.with("marked");
    ui.data_mut(|data| match index {
        Some(index) => {
            data.insert_temp(id, index);
        }
        None => {
            data.remove_temp::<usize>(id);
        }
    });
    let held = held(ui).filter(|held| held.list == list);
    match index {
        Some(index) if held.is_none_or(|held| held.index != index) => {
            keep(ui, Some(HeldRow::of(ui, list, index)));
        }
        None if held.is_some() => keep(ui, None),
        _ => {}
    }
}

/// Of the rows marked on a page, the one its keys are about while nothing has the keyboard.
#[derive(Clone, Copy)]
struct HeldRow {
    list: Id,
    index: usize,
    /// The pass it was drawn in last.
    drawn: u64,
    /// The pass a box of it last had the keyboard in.
    typed: Option<u64>,
}

impl HeldRow {
    fn of(ui: &Ui, list: Id, index: usize) -> HeldRow {
        HeldRow {
            list,
            index,
            drawn: ui.ctx().cumulative_pass_nr(),
            typed: None,
        }
    }
}

fn held_id() -> Id {
    Id::new("row held")
}

fn held(ui: &Ui) -> Option<HeldRow> {
    ui.data(|data| data.get_temp::<Option<HeldRow>>(held_id()))
        .flatten()
}

fn keep(ui: &Ui, held: Option<HeldRow>) {
    ui.data_mut(|data| data.insert_temp(held_id(), held));
}

/// Whether a box drawn within `rect` has the keyboard. A box this pass has yet to draw is none of
/// it: a row that lands where the box stood pushes it on.
fn typed_within(ui: &Ui, rect: Rect) -> bool {
    let focused = ui.memory(|memory| memory.focused());
    let drawn = focused.and_then(|id| {
        ui.ctx()
            .viewport(|viewport| viewport.this_pass.widgets.get(id).copied())
    });
    drawn.is_some_and(|focused| {
        focused.layer_id == ui.layer_id()
            && rect.expand(1.0).contains_rect(focused.rect)
            && focused.rect.width() > 0.0
    })
}

/// Has the row at `index` of `list` be the one held where a box within `rect`, which is the row's,
/// has the keyboard, and no row set in under it holds that box itself.
pub fn hold_within(ui: &Ui, list: Id, index: usize, rect: Rect) {
    let now = ui.ctx().cumulative_pass_nr();
    let taken = held(ui).is_some_and(|held| held.typed == Some(now));
    if !taken && typed_within(ui, rect) {
        let row = HeldRow::of(ui, list, index);
        let typed = Some(row.drawn);
        keep(ui, Some(HeldRow { typed, ..row }));
    }
}

/// Whether the row at `index` of `list` is the one held.
pub fn is_held(ui: &Ui, list: Id, index: usize) -> bool {
    held(ui).is_some_and(|held| held.list == list && held.index == index)
}

/// Whether what the keys take away or copy is the row at `index` of `list`, marked as held, though
/// nothing has the keyboard. Leaving a box of the row gives the keyboard to its `head`, where it
/// has one beside what is typed in.
pub fn answers(ui: &Ui, list: Id, index: usize, head: Option<Id>) -> bool {
    let now = ui.ctx().cumulative_pass_nr();
    let row = match held(ui) {
        Some(held) if held.list == list && held.index == index => HeldRow { drawn: now, ..held },
        Some(held) if held.drawn + 1 >= now => return false,
        _ if marked(ui, list) == Some(index) => HeldRow::of(ui, list, index),
        _ => return false,
    };
    keep(ui, Some(row));
    let free = ui.memory(|memory| memory.focused().is_none() && memory.top_modal_layer().is_none());
    if !free || !ui.is_enabled() || egui::Popup::is_any_open(ui.ctx()) {
        return false;
    }
    let pressed = |key| ui.input(|input| crate::keys::pressed(input, key));
    if let Some(head) = head
        && row.typed.is_some_and(|typed| typed + 1 >= now)
        && pressed(crate::keys::CANCEL)
    {
        ui.memory_mut(|memory| memory.request_focus(head));
        return false;
    }
    pressed(crate::keys::DUPLICATE) || crate::keys::DELETE.into_iter().any(pressed)
}

/// Gives the row at `index` of the list `list` the keyboard, as pressing it would.
pub fn focus(ui: &Ui, list: Id, index: usize) {
    mark(ui, list, Some(index));
    ui.memory_mut(|memory| memory.request_focus(list.with(index)));
}

/// The button that ends a list, named for what it adds.
pub fn adder(ui: &mut Ui, enabled: bool, noun: &str) -> Response {
    let size = Vec2::new(0.0, CONTROL_HEIGHT);
    ui.add_enabled_ui(enabled, |ui| {
        let words = theme::muted(noun);
        ui.add(
            egui::Button::new((Mark::Plus.text(13.0), words))
                .frame(false)
                .min_size(size),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

const MARK: f32 = 16.0;
/// The room between the edge of a row and what it holds.
const PADDING: Vec2 = Vec2::new(6.0, 3.0);
/// The room between two rows of a table.
const BETWEEN: f32 = 4.0;
/// The room between the cells of a row and what stands under them.
const UNDER: f32 = 3.0;
/// How strongly the marks of a row that isn't at hand show.
const UNMARKED: f32 = 0.45;
