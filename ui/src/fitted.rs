//! A row of controls that keeps to its room: those that say something of any length share what
//! the others leave, and the longest of them are cut short first, each whole under the pointer.

use egui::{
    Align, InnerResponse, Layout, Response, RichText, TextStyle, Ui, Vec2, WidgetInfo, WidgetType,
};

use crate::glyph::Mark;
use crate::{controls, menu};

/// The controls of a row whose words are cut short where the row has no room for them all.
pub struct FittedRow {
    /// What the pass before found.
    fit: Fit,
    /// How wide each control with words of any length is with its words whole.
    whole: Vec<f32>,
    /// How wide they stand together this pass, with the words of the marked buttons that show theirs.
    taken: f32,
    /// How wide the words of the marked buttons are together, shown or not.
    marked: f32,
}

/// How the controls with words of any length share a row.
#[derive(Clone)]
struct Fit {
    /// The widest one of them may be.
    widest: f32,
    /// How wide each is with its words whole.
    whole: Vec<f32>,
    /// Whether the marked buttons stand without their words, which give way before any other's are
    /// cut.
    marks_alone: bool,
}

impl Fit {
    /// Whether the row looks the same by either: within half a point, which rounding moves.
    fn shows_as(&self, other: &Fit) -> bool {
        let near = |a: f32, b: f32| a == b || (a - b).abs() <= 0.5;
        let mut whole = self.whole.iter().zip(&other.whole);
        near(self.widest, other.widest)
            && self.marks_alone == other.marks_alone
            && self.whole.len() == other.whole.len()
            && whole.all(|(a, b)| near(*a, *b))
    }
}

impl FittedRow {
    /// Lays `contents` out from left to right in the room `ui` has left, never past it.
    pub fn show<R>(
        ui: &mut Ui,
        id_salt: impl egui::AsIdSalt,
        contents: impl FnOnce(&mut Ui, &mut FittedRow) -> R,
    ) -> R {
        let id = ui.make_persistent_id(id_salt);
        let room = ui.available_rect_before_wrap();
        let known = ui.data(|data| data.get_temp::<Fit>(id));
        let mut row = FittedRow {
            fit: known.unwrap_or(Fit {
                widest: f32::INFINITY,
                whole: Vec::new(),
                marks_alone: false,
            }),
            whole: Vec::new(),
            taken: 0.0,
            marked: 0.0,
        };
        let InnerResponse { inner, response } =
            ui.allocate_ui_with_layout(room.size(), Layout::left_to_right(Align::Center), |ui| {
                ui.shrink_clip_rect(room);
                contents(ui, &mut row)
            });
        let others = response.rect.width() - row.taken;
        let room = room.width() - others;
        let marks_alone = row.whole.iter().sum::<f32>() + row.marked > room;
        let fit = Fit {
            widest: widest_within(&row.whole, room),
            whole: row.whole,
            marks_alone,
        };
        if !fit.shows_as(&row.fit) {
            ui.data_mut(|data| data.insert_temp(id, fit));
            ui.ctx().request_discard("a row fitted to its room");
        }
        inner
    }

    /// A button saying `said` that opens a menu, open through the clicks in it where it `stays`.
    pub fn menu<R>(
        &mut self,
        ui: &mut Ui,
        (mark, said): (Option<Mark>, &str),
        card: Option<f32>,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        let cut = self.cut_to();
        let mut button = menu::MenuButton::new(said);
        if let Some(width) = cut {
            button = button.width(width);
        }
        // A button cut short gives its mark's room to its words.
        let mut left_out = 0.0;
        match (mark, cut) {
            (Some(mark), None) => button = button.marked(mark),
            (Some(mark), Some(_)) => left_out = menu::MenuButton::mark_room(ui, mark),
            (None, _) => {}
        }
        if let Some(card) = card {
            button = button.card(card);
        }
        let mut shown = button.show(ui, contents);
        shown.response = self.placed(shown.response, cut, said, left_out);
        shown
    }

    /// A button called `said` that picks a way of working, lit while it is `on`: its `mark` alone where
    /// the row has no room for all its words.
    pub fn mode(&mut self, ui: &mut Ui, mark: Mark, said: &str, on: bool) -> Response {
        let words = self.words_beside(ui, said);
        let response = controls::mode(ui, mark, words, on);
        self.called(ui, said, on, response)
    }

    /// The same of a button that keeps something going while it is `on`.
    pub fn toggle(&mut self, ui: &mut Ui, mark: Mark, said: &str, on: &mut bool) -> Response {
        let words = self.words_beside(ui, said);
        let response = controls::marked_toggle(ui, mark, words, on);
        self.called(ui, said, *on, response)
    }

    /// What of `said` shows beside the mark of a button, counted.
    fn words_beside<'s>(&mut self, ui: &Ui, said: &'s str) -> &'s str {
        let words = controls::button_words(ui, said);
        self.marked += words;
        if self.fit.marks_alone {
            return "";
        }
        self.taken += words;
        said
    }

    fn called(&self, ui: &Ui, said: &str, on: bool, response: Response) -> Response {
        if !self.fit.marks_alone {
            return response;
        }
        response
            .widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), on, said));
        response.on_hover_text(said)
    }

    /// The words `said`, set as `text`.
    pub fn label(&mut self, ui: &mut Ui, said: &str, text: impl Into<RichText>) -> Response {
        let cut = self.cut_to();
        let label = egui::Label::new(text.into());
        let response = match cut {
            Some(width) => {
                let size = Vec2::new(width, ui.text_style_height(&TextStyle::Body));
                ui.add_sized(size, label.truncate())
            }
            None => ui.add(label.extend()),
        };
        self.placed(response, cut, said, 0.0)
    }

    /// How wide the control laid next is cut to: none where it shows whole.
    fn cut_to(&self) -> Option<f32> {
        let whole = self.fit.whole.get(self.whole.len());
        whole
            .is_some_and(|whole| *whole > self.fit.widest)
            .then_some(self.fit.widest)
    }

    /// Counts what was laid, `left_out` of whose width it stands without.
    fn placed(
        &mut self,
        response: Response,
        cut: Option<f32>,
        said: &str,
        left_out: f32,
    ) -> Response {
        let stands = response.rect.width();
        let whole = response.intrinsic_size().map_or(stands, |size| size.x);
        self.whole.push(whole + left_out);
        self.taken += stands;
        if cut.is_some() {
            response.on_hover_text(said)
        } else {
            response
        }
    }
}

/// The widest each of `whole` may be for all of them to take no more than `room`: without end
/// where they fit as they are.
pub fn widest_within(whole: &[f32], room: f32) -> f32 {
    if whole.iter().sum::<f32>() <= room {
        return f32::INFINITY;
    }
    let mut sorted = whole.to_vec();
    sorted.sort_by(f32::total_cmp);
    let (mut left, mut sharing) = (room.max(0.0), sorted.len());
    for narrowest in sorted {
        let share = left / sharing as f32;
        if narrowest > share {
            return share;
        }
        left -= narrowest;
        sharing -= 1;
    }
    f32::INFINITY
}
