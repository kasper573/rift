//! The menu of the styles that marked words can wear, which stands beside them and never over them.

use egui::{
    Align2, Area, EventFilter, Id, Key, Margin, Modifiers, Order, Rect, Response, Ui, Vec2,
};

use super::{StyleKind, TextStyles};
use crate::controls::{self, ComboPart, DrawnChoices, SearchWords};
use crate::{face, float, ink, keys, sheet};

const GAP: f32 = 6.0;
const PAD: f32 = 9.0;

pub(super) struct StyleMenu<'a, T: TextStyles> {
    pub id: Id,
    pub styles: &'a T,
    /// The words it is for, on screen.
    pub marked: Rect,
    /// The style of each kind that all of them wear.
    pub worn: Vec<Option<T::Style>>,
    /// Whether it takes the keys now.
    pub enters: bool,
}

pub(super) enum StyleAct<S> {
    /// Words wear this one of the kind at the place, or none of it.
    Wear(usize, Option<S>),
    Clear,
}

pub(super) struct StyleMenuShown<S> {
    pub act: Option<StyleAct<S>>,
    /// Whether it has the keys, or is being pressed.
    pub held: bool,
    /// Whether the keys go back to the text.
    pub left: bool,
    pub rect: Rect,
}

impl<T: TextStyles> StyleMenu<'_, T> {
    pub fn show(self, ui: &Ui) -> StyleMenuShown<T::Style> {
        let gui = ui.ctx();
        let screen = gui.content_rect();
        let tall = controls::CONTROL_HEIGHT + 2.0 * PAD;
        let under = self.marked.bottom() + GAP + tall <= screen.bottom();
        let (pivot, at) = if under {
            let at = self.marked.left_bottom() + Vec2::new(0.0, GAP);
            (Align2::LEFT_TOP, at)
        } else {
            let at = self.marked.left_top() - Vec2::new(0.0, GAP);
            (Align2::LEFT_BOTTOM, at)
        };
        let area = Area::new(self.id)
            .order(Order::Foreground)
            .pivot(pivot)
            .fixed_pos(at)
            .fade_in(false);
        let shown = float::anchored(gui, area, |ui| {
            sheet::note(ui, Margin::same(PAD as i8), |ui| {
                ui.horizontal(|ui| self.row(ui)).inner
            })
            .inner
        });
        let mut made = shown.inner;
        made.rect = shown.response.rect;
        made
    }

    fn row(&self, ui: &mut Ui) -> StyleMenuShown<T::Style> {
        ui.spacing_mut().item_spacing.x = 7.0;
        let mut act = None;
        let mut open = false;
        let mut buttons: Vec<Response> = Vec::new();
        for (place, kind) in self.styles.kinds().iter().enumerate() {
            let worn = self.worn.get(place).cloned().flatten();
            let at = (kind.styles.iter()).position(|(style, _)| Some(style) == worn.as_ref());
            let choices = StyleChoices {
                styles: self.styles,
                kind,
            };
            let words = SearchWords {
                hint: kind.title,
                none_found: "No style is called that",
            };
            let combo = controls::search_combo(ui, kind.title, &choices, at, words, None);
            if let Some(picked) = combo.picked {
                combo.response.request_focus();
                let style = kind.styles[picked].0.clone();
                act = Some(StyleAct::Wear(place, (Some(picked) != at).then_some(style)));
            }
            open |= combo.open;
            buttons.push(combo.response);
        }
        let clear = controls::button(ui, "Clear");
        if clear.clicked() {
            act = Some(StyleAct::Clear);
        }
        buttons.push(clear);
        if self.enters {
            buttons[0].request_focus();
        }
        let at = buttons.iter().position(|button| button.has_focus());
        let mut left = false;
        if let Some(at) = at.filter(|_| !open) {
            let holds = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            let id = buttons[at].id;
            ui.memory_mut(|memory| memory.set_focus_lock_filter(id, holds));
            let pressed = |held, key| {
                ui.input_mut(|input: &mut egui::InputState| input.consume_key(held, key))
            };
            let back =
                pressed(Modifiers::SHIFT, Key::Tab) || pressed(Modifiers::NONE, Key::ArrowLeft);
            let on =
                pressed(Modifiers::NONE, Key::Tab) || pressed(Modifiers::NONE, Key::ArrowRight);
            if back || on {
                let step = if on { 1 } else { buttons.len() - 1 };
                buttons[(at + step) % buttons.len()].request_focus();
            }
            left = pressed(Modifiers::NONE, keys::CANCEL.logical_key);
        }
        StyleMenuShown {
            act,
            held: at.is_some() || open,
            left,
            rect: ui.min_rect(),
        }
    }
}

/// The styles of a kind, each shown as words that wear it are.
struct StyleChoices<'a, T: TextStyles> {
    styles: &'a T,
    kind: &'a StyleKind<T::Style>,
}

impl<T: TextStyles> StyleChoices<'_, T> {
    fn said(&self, place: usize) -> egui::text::LayoutJob {
        let mut job = egui::text::LayoutJob::default();
        if let Some((style, name)) = self.kind.styles.get(place) {
            let plain = face::TextRole::Body.format(ink::INK);
            let worn = self.styles.lettered(std::slice::from_ref(style), plain);
            job.append(name, 0.0, worn);
        }
        job
    }
}

impl<T: TextStyles> DrawnChoices for StyleChoices<'_, T> {
    fn count(&self) -> usize {
        self.kind.styles.len()
    }

    fn name(&self, place: usize) -> String {
        let style = self.kind.styles.get(place);
        style.map_or_else(String::new, |(_, name)| name.clone())
    }

    fn widest(&self, ui: &Ui, _part: ComboPart) -> f32 {
        let wide = |job| ui.painter().layout_job(job).size().x;
        let title = wide(face::TextRole::Body.job(self.kind.title, ink::INK));
        (0..self.count())
            .map(|place| wide(self.said(place)))
            .fold(title, f32::max)
    }

    fn draw(&self, ui: &mut Ui, place: usize, _part: ComboPart) {
        let said = egui::Label::new(self.said(place));
        ui.add(said.selectable(false).wrap_mode(egui::TextWrapMode::Extend));
    }
}
