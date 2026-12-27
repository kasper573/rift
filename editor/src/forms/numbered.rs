//! Numbers told step by step: a column for each rank of a skill or level of a class, a row for each
//! number it has there.

use serde_json::Value;
use ui::egui::{self, Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2};
use ui::{controls, face, list_row, theme};

use super::{FormChange, FormCx, Standing, error_line, report, values};
use crate::landing;
use crate::shown;
use ui::field::{Beside, FieldAct, FieldRoom, FieldShown, FieldState, INHERITED, beside_of};

/// One number at every step.
pub(crate) struct NumberedRow {
    pub label: String,
    pub about: Option<String>,
    /// What one of its numbers is, as its type has it.
    pub of: Value,
    /// Where they are held.
    pub at: String,
    pub held: Numbers,
    /// Whether each step's number stands by itself in the file, even where all are one.
    pub apart: bool,
    /// Whether taking it off leaves the thing whole.
    pub may_go: bool,
    pub stands: Standing,
    /// Told beside the row, where that says more than what it is for.
    pub beside: Option<String>,
    /// Whether its numbers follow from something else on the page, so that none is typed here.
    pub worked_out: bool,
    /// What on the page its numbers follow from, on a line under them, where rows of one name
    /// follow from more than one thing.
    pub follows: Option<String>,
}

/// What a number is at each step: one for all of them, or one each.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Numbers {
    each: Vec<Value>,
    /// Whether they are held as a list.
    listed: bool,
}

impl Numbers {
    pub fn of(value: Option<&Value>) -> Numbers {
        let listed = matches!(value, Some(Value::Array(_)));
        let each = match value {
            Some(Value::Array(each)) => each.clone(),
            None | Some(Value::Null) => Vec::new(),
            Some(all) => vec![all.clone()],
        };
        Numbers { each, listed }
    }

    pub fn is_empty(&self) -> bool {
        self.each.is_empty()
    }

    pub fn len(&self) -> usize {
        self.each.len()
    }

    /// Whether each step has a number of its own, be they all one.
    pub fn is_listed(&self) -> bool {
        self.listed
    }

    /// Gives each of `steps` a number of its own.
    pub fn tell_apart(&mut self, steps: usize) {
        self.each = self.for_each(steps);
        self.listed = true;
    }

    /// How many steps it tells apart: none where one number is for all of them.
    pub fn told_apart(&self) -> Option<usize> {
        (self.each.len() > 1).then_some(self.each.len())
    }

    /// The number at `step`, which past the last told is that one still.
    pub fn at(&self, step: usize) -> Option<&Value> {
        self.each.get(step).or(self.each.last())
    }

    /// Whether the number at `step` only repeats the one before it.
    pub fn repeats(&self, step: usize) -> bool {
        step > 0 && self.at(step) == self.at(step - 1)
    }

    /// Has the number at `step` of `steps` be `value`, and those after it that repeated it follow.
    pub fn set(&mut self, step: usize, value: Value, steps: usize) {
        let mut each = self.for_each(steps);
        if each.is_empty() {
            each = vec![value.clone(); steps];
        }
        let before = std::mem::replace(&mut each[step], value.clone());
        for after in &mut each[step + 1..] {
            if *after != before {
                break;
            }
            *after = value.clone();
        }
        self.each = each;
    }

    /// One more step after `steps`, which begins as the last.
    pub fn add_step(&mut self, steps: usize) {
        if let Some(last) = self.at(steps.saturating_sub(1)).cloned() {
            let mut each = self.for_each(steps);
            each.push(last);
            self.each = each;
        }
    }

    pub fn remove_step(&mut self, step: usize, steps: usize) {
        let mut each = self.for_each(steps);
        if step < each.len() {
            each.remove(step);
        }
        self.each = each;
    }

    fn for_each(&self, steps: usize) -> Vec<Value> {
        (0..steps)
            .filter_map(|step| self.at(step).cloned())
            .collect()
    }

    /// The numbers as a file holds them: one alone where all are the same, unless each stands
    /// `apart`.
    pub fn told(&self, apart: bool) -> Value {
        match self.each.as_slice() {
            [] => Value::Null,
            [first, rest @ ..] if !apart && rest.iter().all(|number| number == first) => {
                first.clone()
            }
            each => Value::Array(each.to_vec()),
        }
    }
}

/// What was done to the table, besides its numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NumberedAct {
    AddStep,
    RemoveStep(usize),
    RemoveRow(usize),
    /// The row goes back to what lies under it.
    Back(usize),
}

pub(crate) struct NumberedTable<'a> {
    /// What one step is called: *rank*.
    pub step: &'a str,
    pub steps: usize,
    /// Why no step can be added or taken away here, where none can.
    pub fixed: Option<&'a str>,
}

/// What was changed: a number, whose row and place is told, or the table itself.
#[derive(Default)]
pub(crate) struct NumberedShown {
    pub changed: FormChange,
    /// Which row a number was changed in.
    pub row: Option<usize>,
    pub act: Option<NumberedAct>,
}

const LABELS: f32 = 120.0;
const CELL: f32 = 72.0;
const BETWEEN: f32 = 8.0;
/// The room of the mark beside a row's name.
const MARK: f32 = 18.0;
const LINE: f32 = controls::CONTROL_HEIGHT + 6.0;
/// The line under a row that says what its numbers follow from.
const FOLLOWS: f32 = 16.0;
/// The least room for what a row is for to stand beside it.
const ABOUT: f32 = 170.0;
const ADDER: f32 = 84.0;

/// How far under the top of the table the row at `index` of `rows` begins, or where they end.
fn top_of(rows: &[NumberedRow], index: usize) -> f32 {
    let before = rows[..index].iter();
    let said = before.filter(|row| row.follows.is_some()).count();
    LINE * (index + 1) as f32 + FOLLOWS * said as f32
}

impl NumberedTable<'_> {
    pub fn show(self, ui: &mut Ui, cx: &mut FormCx, rows: &mut [NumberedRow]) -> NumberedShown {
        let mut shown = NumberedShown::default();
        let adder = if self.fixed.is_none() { ADDER } else { 0.0 };
        let whole = self.steps as f32 * (CELL + BETWEEN) + adder;
        let room = ui.available_width() - LABELS;
        let bar = if whole > room { 12.0 } else { 0.0 };
        let height = top_of(rows, rows.len()) + bar;
        let size = Vec2::new(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        shown.act = self.labels(ui, rect, rows, whole + ABOUT <= room);
        let cells = Rect::from_min_max(rect.min + Vec2::new(LABELS, 0.0), rect.max);
        let mut within = ui.new_child(UiBuilder::new().max_rect(cells));
        ScrollArea::horizontal()
            .id_salt(("numbered", self.step))
            .max_width(room)
            .auto_shrink([false, false])
            .show(&mut within, |ui| {
                ui.set_width(whole.min(whole.max(1.0)));
                ui.set_height(top_of(rows, rows.len()));
                let origin = ui.min_rect().min;
                self.headings(ui, origin, &mut shown);
                for index in 0..rows.len() {
                    let top = origin + Vec2::new(0.0, top_of(rows, index));
                    if self.numbers(ui, cx, top, &mut rows[index], &mut shown.changed) {
                        shown.row = Some(index);
                    }
                }
            });
        if whole + ABOUT <= room {
            for (index, row) in rows.iter().enumerate() {
                let left = cells.left() + whole;
                let top = cells.top() + top_of(rows, index);
                let place = Rect::from_min_max(
                    egui::pos2(left, top),
                    egui::pos2(rect.right(), top + controls::CONTROL_HEIGHT),
                );
                let from = match &row.stands {
                    Standing::Inherited { from, .. } => Some(from.as_str()),
                    Standing::Changed { back } => Some(back.as_str()),
                    _ => None,
                };
                let words = row.beside.as_deref().or(from).or(row.about.as_deref());
                let mut aside = ui.new_child(
                    UiBuilder::new()
                        .max_rect(place)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if let Some(words) = words {
                    let words = face::small_faint(words);
                    aside.add(egui::Label::new(words).truncate());
                }
            }
        }
        for row in rows.iter().filter(|row| !row.worked_out) {
            error_line(ui, cx, &row.at);
            for step in 0..self.steps {
                error_line(ui, cx, &format!("{}/{step}", row.at));
            }
        }
        shown
    }

    /// The names of the rows, each with the mark that takes it off or brings back what lies under.
    fn labels(
        &self,
        ui: &mut Ui,
        rect: Rect,
        rows: &[NumberedRow],
        told: bool,
    ) -> Option<NumberedAct> {
        let mut act = None;
        let name = |ui: &mut Ui, top: f32, add: &mut dyn FnMut(&mut Ui)| {
            let place = Rect::from_min_size(
                rect.min + Vec2::new(0.0, top),
                Vec2::new(LABELS - 6.0, controls::CONTROL_HEIGHT),
            );
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            add(&mut ui.new_child(UiBuilder::new().max_rect(place).layout(layout)));
        };
        name(ui, 0.0, &mut |ui| {
            ui.label(face::small_faint(ui::words::capitalised(self.step)));
        });
        for (index, row) in rows.iter().enumerate() {
            let top = top_of(rows, index);
            if let Some(follows) = &row.follows {
                let place = Rect::from_min_size(
                    rect.min + Vec2::new(0.0, top + controls::CONTROL_HEIGHT),
                    Vec2::new(rect.width(), FOLLOWS),
                );
                let mut under = ui.new_child(UiBuilder::new().max_rect(place));
                under.add(egui::Label::new(face::small_faint(follows)).truncate());
            }
            name(ui, top, &mut |ui| {
                let label = theme::muted(&row.label).color(ui::ink::INK);
                let room = (ui.available_width() - MARK - 4.0).max(20.0);
                let label = ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(egui::Label::new(label).truncate())
                });
                let label = label.inner;
                if let Some(about) = row.about.as_deref().filter(|_| !told) {
                    label.on_hover_text(about);
                }
                if row.worked_out {
                    return;
                }
                let state = match row.stands.state() {
                    FieldState::Set { .. } | FieldState::Empty => FieldState::Set {
                        off: row.may_go && !row.held.is_empty(),
                    },
                    state => state,
                };
                let beside = beside_of(ui, &row.label, state, FieldRoom::Narrow, MARK);
                act = act.or(beside.act.map(|act| match act {
                    FieldAct::BackToInherited => NumberedAct::Back(index),
                    _ => NumberedAct::RemoveRow(index),
                }));
            });
        }
        act
    }

    fn headings(&self, ui: &mut Ui, origin: egui::Pos2, shown: &mut NumberedShown) {
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        for step in 0..self.steps {
            let place = Rect::from_min_size(
                origin + Vec2::new((CELL + BETWEEN) * step as f32, 0.0),
                Vec2::new(CELL, controls::CONTROL_HEIGHT),
            );
            let mut ui = ui.new_child(UiBuilder::new().max_rect(place).layout(layout));
            ui.label(theme::strong((step + 1).to_string()));
            if self.fixed.is_none() && self.steps > 1 {
                let said = format!("Remove {} {}", self.step, step + 1);
                if controls::remove(&mut ui, &said).clicked() {
                    shown.act = Some(NumberedAct::RemoveStep(step));
                }
            }
        }
        if self.fixed.is_some() {
            return;
        }
        let place = Rect::from_min_size(
            origin + Vec2::new((CELL + BETWEEN) * self.steps as f32, 0.0),
            Vec2::new(ADDER, controls::CONTROL_HEIGHT),
        );
        let mut ui = ui.new_child(UiBuilder::new().max_rect(place).layout(layout));
        let step = ui::words::capitalised(self.step);
        if list_row::adder(&mut ui, true, &step).clicked() {
            shown.act = Some(NumberedAct::AddStep);
        }
    }

    /// The boxes of one row. Gives whether a number was typed in one.
    fn numbers(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        top: egui::Pos2,
        row: &mut NumberedRow,
        changed: &mut FormChange,
    ) -> bool {
        let mut typed = false;
        for step in 0..self.steps {
            let left = (CELL + BETWEEN) * step as f32;
            let place = Rect::from_min_size(
                top + Vec2::new(left, 0.0),
                Vec2::new(CELL, controls::CONTROL_HEIGHT),
            );
            let at = format!("{}/{step}", row.at);
            let mut number = row.held.at(step).cloned().unwrap_or(Value::Null);
            let repeats = row.held.repeats(step);
            let mut cell = ui.new_child(UiBuilder::new().max_rect(place).id_salt((&row.at, step)));
            if row.worked_out {
                let said = number.as_f64().map(crate::expression::result_typed);
                let layout = egui::Layout::left_to_right(egui::Align::Center);
                cell.with_layout(layout, |ui| {
                    ui.add_space(6.0);
                    ui.label(face::body(said.as_deref().unwrap_or("–")).color(theme::MUTED));
                });
                if ui.clip_rect().intersects(place) {
                    let stands = Standing::Inherited {
                        from: "worked out".to_owned(),
                        off: false,
                    };
                    let shown = FieldShown {
                        rect: place,
                        boxed: place,
                        beside: Beside::default(),
                    };
                    report(ui, cx, (&row.label, &stands, &at), said, &shown);
                }
                continue;
            }
            let inherited = matches!(row.stands, Standing::Inherited { .. });
            if repeats || inherited {
                cell.multiply_opacity(INHERITED);
            }
            cx.empty = Some("0".to_owned());
            cx.named = Some((
                at.clone(),
                format!("{} {} {}", row.label, self.step, step + 1),
            ));
            let did = values::plain(&mut cell, cx, &row.of, &mut number, &at);
            cx.empty = None;
            if did.is_some() {
                if number.is_null() {
                    number = Value::from(0);
                }
                row.held.set(step, number.clone(), self.steps);
                *changed |= FormChange::at(&row.at);
                typed = true;
            }
            if ui.clip_rect().intersects(place) {
                let stands = if inherited || row.stands == Standing::Needed {
                    row.stands.clone()
                } else if repeats {
                    Standing::Inherited {
                        from: format!("as at {} {step}", self.step),
                        off: false,
                    }
                } else if row.held.is_empty() {
                    Standing::Empty
                } else {
                    Standing::Set { off: false }
                };
                let said = shown::probed(ui.ctx()).then(|| {
                    let shown = row.held.at(step).and_then(Value::as_f64);
                    shown.map_or_else(|| "0".to_owned(), ui::words::figure)
                });
                let shown = FieldShown {
                    rect: place,
                    boxed: place,
                    beside: Beside::default(),
                };
                report(ui, cx, (&row.label, &stands, &at), said, &shown);
            }
        }
        let boxes = Vec2::new(
            (CELL + BETWEEN) * self.steps as f32 - BETWEEN,
            controls::CONTROL_HEIGHT,
        );
        if !row.worked_out {
            let boxes = Rect::from_min_size(top, boxes);
            cx.drawn(ui, &row.at, landing::around(boxes));
        }
        typed
    }
}
