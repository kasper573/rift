//! A row of a list that is worked in place: a grip where its order means something, what it
//! holds, and the marks that copy it and take it away, shown on the row at hand in room every row
//! keeps for them.

use egui::{Align, EventFilter, Id, Layout, Margin, Rect, Response, Sense, Stroke, Ui, Vec2};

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
        let edge = if marked { ink::RUBRIC } else { theme::BORDER };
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
            .fill(if marked { ink::LIGHT } else { theme::INPUT })
            .stroke(Stroke::new(1.0, edge))
            .corner_radius(controls::RADIUS)
            .inner_margin(Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.ordered {
                        let grip = controls::drag_handle(ui, self.list, self.index);
                        if grip.clicked() {
                            focus(ui, self.list, self.index);
                        }
                        marks.grip = Some(grip.rect);
                    }
                    let ends = if self.copies { 2.0 } else { 1.0 } * MARK + 6.0;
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

    fn takes_keys(&self, ui: &Ui, itself: &Response, rect: Rect) -> bool {
        itself.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), self.name)
        });
        if itself.clicked() {
            itself.request_focus();
        }
        let within = crate::keys::focused(ui.ctx()).is_some_and(|focused| {
            focused.layer_id == ui.layer_id()
                && rect.expand(1.0).contains_rect(focused.rect)
                && focused.rect.width() > 0.0
        });
        if itself.has_focus() || within {
            mark(ui, self.list, Some(self.index));
        }
        if itself.has_focus() {
            let filter = EventFilter {
                vertical_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(itself.id, filter));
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
                    if copy.on_hover_text(&said).clicked() {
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
/// How strongly the marks of a row that isn't at hand show.
const UNMARKED: f32 = 0.45;
