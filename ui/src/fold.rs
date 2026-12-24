//! A card that folds to a sentence: a part of a thing, or an entry of a list of larger things.

use egui::{Id, Label, Rect, Sense, Ui, WidgetInfo, WidgetType};

use crate::face;
use crate::field::{Beside, FieldRoom, FieldState, beside_of};
use crate::glyph::{self, Mark};
use crate::{controls, ends, panel, theme};

pub struct FoldCard<'a> {
    pub id: Id,
    pub title: &'a str,
    /// What it is for, under its title while it is open.
    pub about: Option<&'a str>,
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
    /// Shows the card, `tools` at the right of its title and `body` under it while it is open.
    pub fn show(
        self,
        ui: &mut Ui,
        tools: impl FnOnce(&mut Ui),
        body: impl FnOnce(&mut Ui),
    ) -> FoldShown {
        self.show_with(ui, &mut (), |(), ui| tools(ui), |(), ui| body(ui))
    }

    /// Shows the card where `tools` and `body` both work on `state`.
    pub fn show_with<S: ?Sized>(
        self,
        ui: &mut Ui,
        state: &mut S,
        tools: impl FnOnce(&mut S, &mut Ui),
        body: impl FnOnce(&mut S, &mut Ui),
    ) -> FoldShown {
        let mut shown = FoldShown {
            rect: Rect::NOTHING,
            head: Rect::NOTHING,
            turned: false,
            beside: Beside::default(),
        };
        let card = panel::tile_across(ui, self.marked, |ui| {
            let line = egui::Vec2::new(ui.available_width(), controls::CONTROL_HEIGHT);
            let (rect, _) = ui.allocate_exact_size(line, Sense::hover());
            // Under the marks beside the title, which are drawn after it, so they take their own
            // presses.
            let head = ui.interact(rect, self.id.with("head"), Sense::click());
            head.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::CollapsingHeader,
                    ui.is_enabled(),
                    self.open,
                    self.title,
                )
            });
            let mut line = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let (sentence_beside, aside) = ends::show(
                &mut line,
                &mut *state,
                |_, ui| self.titled(ui),
                |state, ui| {
                    tools(state, ui);
                    self.aside(ui)
                },
            );
            shown.beside = aside;
            if head.has_focus() {
                controls::focus_ring(ui.painter(), rect.expand(2.0), controls::RADIUS);
            }
            shown.head = rect;
            shown.turned = head
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            if !self.open && !sentence_beside {
                let sentence = Label::new(face::small(self.sentence)).truncate();
                let under = ui
                    .add(sentence.sense(Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                shown.turned |= under.clicked();
            }
            if self.open {
                if let Some(about) = self.about {
                    ui.add(Label::new(face::small_faint(about)).wrap());
                }
                ui.add_space(2.0);
                body(state, ui);
            }
        });
        shown.rect = card.response.rect;
        shown
    }

    /// The title's line, and whether the sentence stands on it: in a narrow column it goes on a
    /// line of its own rather than be cut.
    fn titled(&self, ui: &mut Ui) -> bool {
        ui.spacing_mut().item_spacing.x = 8.0;
        let caret = if self.open {
            Mark::CaretDown
        } else {
            Mark::CaretRight
        };
        glyph::show(ui, caret, 11.0, theme::FAINT);
        ui.label(theme::strong(self.title));
        if let Some(said) = self.said {
            ui.label(face::small_faint(said));
        }
        let sentence = egui::WidgetText::from(face::small(self.sentence));
        let whole = sentence.clone().into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let beside = !self.room.is_narrow() || whole.size().x <= ui.available_width();
        if !self.open && beside {
            ui.add(Label::new(sentence).truncate());
        }
        beside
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
            (FieldState::HeldBySome { .. }, FieldRoom::Narrow | FieldRoom::Named) => 40.0,
            (FieldState::HeldBySome { .. }, _) => 116.0,
            (FieldState::Lacking { .. }, FieldRoom::Page) => 168.0,
            (FieldState::Lacking { .. }, _) => 18.0,
            (FieldState::Set { off: true } | FieldState::SetForAll { .. }, _)
            | (_, FieldRoom::Narrow | FieldRoom::Named) => 18.0,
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
