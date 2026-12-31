//! A part of a page that folds to a sentence: a part of a thing, or an entry of a list of larger
//! things. Its title stands over what it holds, which is set in beside a thin line that runs for as
//! long as the part goes on.

use egui::{Id, Label, Rect, Sense, Ui, WidgetInfo, WidgetType};

use crate::face;
use crate::field::{Beside, FieldRoom, FieldState, beside_of};
use crate::glyph::{self, Mark};
use crate::{controls, ink, sheet, space, theme};

pub struct FoldCard<'a> {
    pub id: Id,
    pub title: &'a str,
    /// What it holds, in a sentence, while it is folded.
    pub sentence: &'a str,
    pub state: FieldState<'a>,
    /// How its state is said beside its title, such as *Its own list*.
    pub said: Option<&'a str>,
    pub open: bool,
    pub marked: bool,
    pub room: FieldRoom,
}

pub struct FoldShown {
    pub rect: Rect,
    /// Its title's line, which folds and opens it.
    pub head: Rect,
    /// Whether its title was pressed.
    pub turned: bool,
    pub beside: Beside,
}

impl FoldCard<'_> {
    /// Shows the part, `tools` after its title and `body` under it while it is open.
    pub fn show(
        self,
        ui: &mut Ui,
        tools: impl FnOnce(&mut Ui),
        body: impl FnOnce(&mut Ui),
    ) -> FoldShown {
        self.show_with(ui, &mut (), |(), ui| tools(ui), |(), ui| body(ui))
    }

    /// Shows the part where `tools` and `body` both work on `state`.
    pub fn show_with<S: ?Sized>(
        self,
        ui: &mut Ui,
        state: &mut S,
        tools: impl FnOnce(&mut S, &mut Ui),
        body: impl FnOnce(&mut S, &mut Ui),
    ) -> FoldShown {
        self.shown(ui, state, true, tools, body)
    }

    /// Shows the part always open, for one that stands within another.
    pub fn show_open<S: ?Sized>(
        self,
        ui: &mut Ui,
        state: &mut S,
        tools: impl FnOnce(&mut S, &mut Ui),
        body: impl FnOnce(&mut S, &mut Ui),
    ) -> FoldShown {
        self.shown(ui, state, false, tools, body)
    }

    /// Shows what the part holds under a heading of the page that is its title.
    pub fn show_headed<S: ?Sized>(
        self,
        ui: &mut Ui,
        state: &mut S,
        tools: impl FnOnce(&mut S, &mut Ui),
        body: impl FnOnce(&mut S, &mut Ui),
    ) -> FoldShown {
        let shown = ui.scope(|ui| {
            let top = ui.cursor().min;
            let room = ui.available_rect_before_wrap();
            let line = room.with_min_x(room.left() - SET_IN);
            let line = egui::UiBuilder::new().max_rect(line);
            let beside = ui.scope_builder(line, |ui| {
                sheet::section_with(ui, self.title, |ui| {
                    let beside = self.aside(ui);
                    tools(state, ui);
                    if let Some(said) = self.said {
                        ui.label(face::small_faint(said));
                    }
                    beside
                })
            });
            let across = egui::pos2(ui.max_rect().right(), ui.cursor().top());
            body(state, ui);
            (Rect::from_min_max(top, across), beside.inner)
        });
        let (head, beside) = shown.inner;
        FoldShown {
            rect: shown.response.rect,
            head,
            turned: false,
            beside,
        }
    }

    fn shown<S: ?Sized>(
        self,
        ui: &mut Ui,
        state: &mut S,
        folds: bool,
        tools: impl FnOnce(&mut S, &mut Ui),
        body: impl FnOnce(&mut S, &mut Ui),
    ) -> FoldShown {
        let open = self.open || !folds;
        let ground = ui.painter().add(egui::Shape::Noop);
        let part = ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let line = egui::Vec2::new(ui.available_width(), controls::CONTROL_HEIGHT);
            let (head, _) = ui.allocate_exact_size(line, Sense::hover());
            // Under the marks beside the title, which are drawn after it, so they take their own
            // presses.
            let press = folds.then(|| {
                let press = ui.interact(head, self.id.with("head"), Sense::click());
                press.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::CollapsingHeader,
                        ui.is_enabled(),
                        open,
                        self.title,
                    )
                });
                press
            });
            let mut line = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(head)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            self.titled(&mut line, folds);
            tools(state, &mut line);
            let beside = self.aside(&mut line);
            let focused = press.as_ref().is_some_and(egui::Response::has_focus);
            let turned = press.is_some_and(|press| {
                press
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            });
            if open {
                within(ui, |ui| body(state, ui));
            }
            (head, turned, beside, focused)
        });
        let rect = part.response.rect;
        let (head, turned, beside, focused) = part.inner;
        if self.marked {
            let lit = rect.expand2(egui::vec2(4.0, 1.0));
            let lit = egui::Shape::rect_filled(lit, controls::RADIUS, ink::LIGHT);
            ui.painter().set(ground, lit);
        }
        if focused {
            controls::focus_ring(ui.painter(), rect, controls::RADIUS);
        }
        FoldShown {
            rect,
            head,
            turned,
            beside,
        }
    }

    /// The title, and while it is folded the sentence beside it, as far as the marks after it leave
    /// room for that.
    fn titled(&self, ui: &mut Ui, folds: bool) {
        ui.spacing_mut().item_spacing.x = 8.0;
        if folds {
            let caret = if self.open {
                Mark::CaretDown
            } else {
                Mark::CaretRight
            };
            glyph::show(ui, caret, 11.0, theme::FAINT);
        }
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - MARKS).max(0.0));
            ui.add(
                Label::new(theme::strong(self.title))
                    .truncate()
                    .selectable(false),
            );
            if let Some(said) = self.said {
                ui.label(face::small_faint(said));
            }
            if folds && !self.open && !self.sentence.is_empty() {
                let sentence = Label::new(face::small(self.sentence)).truncate();
                ui.add(sentence.selectable(false));
            }
        });
    }

    fn aside(&self, ui: &mut Ui) -> Beside {
        let width: f32 = match (self.state, self.room) {
            (
                FieldState::Set { off: false }
                | FieldState::Empty
                | FieldState::Mixed { .. }
                | FieldState::NotHere { .. },
                _,
            ) => return Beside::default(),
            (FieldState::HeldBySome { .. }, room) if room.is_narrow() => 40.0,
            (FieldState::HeldBySome { .. }, _) => 116.0,
            (FieldState::Lacking { .. }, FieldRoom::Page) => 168.0,
            (FieldState::Lacking { .. }, _) => 18.0,
            (FieldState::Set { off: true } | FieldState::SetForAll { .. }, _)
            | (_, FieldRoom::Narrow | FieldRoom::Named | FieldRoom::Node) => 18.0,
            (FieldState::Changed { .. } | FieldState::TakenOff { .. }, _) => 132.0,
            (FieldState::Needed, _) => 190.0,
            (FieldState::Inherited { .. }, _) => 150.0,
        };
        // The arrow of a card says what it does and not the value that returns, a whole part.
        let state = match self.state {
            FieldState::Changed { back } => FieldState::TakenOff { gone: back },
            state => state,
        };
        beside_of(ui, self.title, state, self.room, width)
    }
}

/// How far what a part holds is set in from its title.
pub const SET_IN: f32 = 14.0;
/// Where the line beside it stands from the title's left.
const LINE: f32 = 4.0;
/// The room a title leaves for the marks after it.
const MARKS: f32 = 110.0;

/// What `add` draws, as what the part titled over it holds.
pub fn within<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let room = ui.available_rect_before_wrap();
    let inside = room.with_min_x(room.left() + SET_IN);
    let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(inside), add);
    let down = shown.response.rect.y_range();
    let line = egui::Stroke::new(1.0, ink::INK3);
    ui.painter().vline(room.left() + LINE, down, line);
    space::group(ui);
    shown.inner
}
