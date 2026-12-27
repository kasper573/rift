use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::util::undoer::Undoer;
use egui::{
    Align2, Event, Galley, Id, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Response, Stroke,
    TextBuffer, TextEdit, Ui, Vec2,
};

use super::menu::{StyleAct, StyleMenu, StyleMenuShown};
use super::words::StyledBuffer;
use super::{StyledCell, StyledCellIs, StyledWords, TextStyles};
use crate::face::{self, Face, TextRole};
use crate::going_on::{GoingOn, Way, Ways};
use crate::{float, ink, input, keys};

/// A box, or a line of a row, that styled text is typed in. It draws no frame of its own.
pub struct StyledField<'a, T: TextStyles> {
    pub id: Id,
    pub styles: &'a T,
    /// What stands in it while it is empty.
    pub hint: &'a str,
    /// Whether what it says stands between quotation marks.
    pub quoted: bool,
    /// Whether it is only as wide as what it says, where that is less than the room there is.
    pub hugs: bool,
    /// The keys that are the caller's while it has the keyboard: the first that is pressed leaves
    /// the field and is told.
    pub keys: &'a [FieldKey],
    /// What can go on with the text before the caret as a mark.
    pub offers: &'a dyn Fn(&str) -> MarkOffers<T::Mark>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldKey {
    pub key: KeyboardShortcut,
    pub when: FieldKeyWhen,
}

/// When a key of a field is its caller's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKeyWhen {
    Always,
    /// While nothing stands in it.
    Empty,
    /// While no words are marked that a style could be given.
    NothingMarked,
    /// While the caret is on its first row.
    FirstRow,
    /// While the caret is on its last row.
    LastRow,
}

/// Marks that can take the place of what is begun before the caret.
pub struct MarkOffers<M> {
    /// Where that begins, as a byte of the text.
    pub begins: usize,
    pub heading: String,
    pub offers: Vec<MarkOffer<M>>,
}

impl<M> Default for MarkOffers<M> {
    fn default() -> Self {
        MarkOffers {
            begins: 0,
            heading: String::new(),
            offers: Vec::new(),
        }
    }
}

pub struct MarkOffer<M> {
    pub way: Way,
    pub mark: M,
}

pub struct StyledFieldShown {
    pub response: Response,
    /// The key of the caller's that was pressed.
    pub pressed: Option<KeyboardShortcut>,
    /// Whether words were given a style or lost one, which leaves nothing to be typed on.
    pub styled: bool,
    /// Every mark, where it stands in the caller's ui.
    pub marks: Vec<StyledMarkShown>,
    /// The mark that is picked by itself, by its place among the letters and marks.
    pub picked: Option<usize>,
    /// Whether words are marked that a style can be given.
    pub marked: bool,
    /// Whether what can go on with the text is listed, which has the keys.
    pub offering: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyledMarkShown {
    pub place: usize,
    pub rect: Rect,
}

const MARK_PAD: f32 = 4.0;
const QUOTE: f32 = 11.0;
/// Stands in the laid out text for a mark, as wide as what the mark says, and is not seen.
const ROOM: char = '—';

/// What a field keeps from frame to frame.
#[derive(Clone)]
struct Kept<S, M> {
    marked: Range<usize>,
    first_row: bool,
    last_row: bool,
    /// Whether words were marked that can wear a style.
    wearing: bool,
    /// Whether the menu of styles has the keys.
    in_menu: bool,
    /// Where that menu stands on screen, while it shows.
    menu: Option<Rect>,
    undoer: Undoer<(StyledWords<S, M>, (usize, usize))>,
}

impl<S: Clone + PartialEq, M: Clone + PartialEq> Default for Kept<S, M> {
    fn default() -> Self {
        Kept {
            marked: 0..0,
            first_row: true,
            last_row: true,
            wearing: false,
            in_menu: false,
            menu: None,
            undoer: Undoer::default(),
        }
    }
}

type Words<T> = StyledWords<<T as TextStyles>::Style, <T as TextStyles>::Mark>;
type KeptOf<T> = Kept<<T as TextStyles>::Style, <T as TextStyles>::Mark>;

impl<T: TextStyles> StyledField<'_, T> {
    pub fn show(self, ui: &mut Ui, words: &mut Words<T>) -> StyledFieldShown {
        let id = self.id;
        let kept_id = id.with("styled");
        let mut kept: KeptOf<T> = ui.data(|data| data.get_temp(kept_id)).unwrap_or_default();
        let going_on = GoingOn::begin(ui, id);
        let has_keys = ui.memory(|memory| memory.has_focus(id));
        let mut enters = false;
        let mut pressed = None;
        let mut confirmed = false;
        if has_keys {
            let into_menu = KeyboardShortcut::new(Modifiers::ALT, Key::ArrowDown);
            enters = kept.wearing && taken(ui, into_menu);
            pressed = self.pressed(ui, words, &kept);
            confirmed = ui.input(|input| {
                input.key_pressed(keys::CONFIRM.logical_key) && !input.modifiers.shift
            });
            self.undo(ui, words, &mut kept);
            keep_copied(ui, words, &kept.marked);
        }

        let worn_whole = self.worn_whole(words);
        let shaded = kept.in_menu.then(|| kept.marked.clone());
        let quote = if self.quoted { QUOTE } else { 0.0 };
        let marks_wide: Vec<f32> = self.marks_wide(ui, words);
        let held = RefCell::new(std::mem::take(words));
        let copied = ui.data(|data| data.get_temp(copied_id()));
        let mut buffer = StyledBuffer::new(&held, copied);
        let lay = |ui: &Ui, wide: f32| -> Arc<Galley> {
            let words = held.borrow();
            // What was typed this frame may have brought or taken a mark.
            let wides = if words.marks().count() == marks_wide.len() {
                marks_wide.clone()
            } else {
                self.marks_wide(ui, &words)
            };
            let mut job = self.laid(ui, &words, &wides, shaded.as_ref());
            job.wrap.max_width = (wide - quote).max(1.0);
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let room = ui.available_width();
        let wide = if self.hugs {
            let says = if held.borrow().0.is_empty() {
                let hint = face::small_faint(self.hint);
                let hint = egui::WidgetText::from(hint);
                let whole = Some(egui::TextWrapMode::Extend);
                hint.into_galley(ui, whole, f32::INFINITY, egui::TextStyle::Body)
            } else {
                lay(ui, room - quote)
            };
            (says.size().x + 2.0 * quote + CARET).min(room)
        } else {
            room
        };
        let mut layouter = |ui: &Ui, _: &dyn TextBuffer, wide: f32| lay(ui, wide);
        let edit = input::unframed(TextEdit::multiline(&mut buffer))
            .id(id)
            .desired_rows(1)
            .desired_width(wide)
            .margin(egui::Margin {
                left: quote as i8,
                right: 0,
                top: 2,
                bottom: 2,
            })
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
            .event_filter(going_on.keys())
            .hint_text(face::small_faint(self.hint))
            .layouter(&mut layouter)
            .show(ui);
        *words = held.into_inner();
        let mut response = edit.response.response;
        let (galley, at) = (edit.galley, edit.galley_pos);

        let mut marked = match edit.cursor_range {
            Some(range) => range.as_sorted_char_range(),
            None => {
                egui::text::CharIndex(kept.marked.start)..egui::text::CharIndex(kept.marked.end)
            }
        };
        let mut caret = edit
            .cursor_range
            .map_or(marked.end, |range| range.primary.index);
        let offers = if response.has_focus() || going_on.holds_keys() {
            self.offers_at(words, caret.0)
        } else {
            MarkOffers::default()
        };
        let offering = response.has_focus() && !offers.offers.is_empty();
        if let Some(place) = take_offer(going_on, ui, &response, (words, caret.0), offers) {
            caret = egui::text::CharIndex(place);
            marked = caret..caret;
            input::caret_to(ui.ctx(), id, place);
            response.mark_changed();
        }
        if let Some(worn) = worn_whole.filter(|_| response.changed()) {
            for cell in &mut words.0 {
                if self.takes_styles(cell) {
                    cell.worn.clone_from(&worn);
                }
            }
        }
        let mut marked = marked.start.0..marked.end.0;

        let on_screen = |rect: Rect| float::on_screen(ui.ctx(), response.layer_id, rect);
        let cell_rect = |place: usize| {
            // What begins a row stands in it, not past the end of the one before.
            let from = galley.pos_from_cursor(CCursor {
                prefer_next_row: true,
                ..CCursor::new(place)
            });
            let to = galley.pos_from_cursor(CCursor::new(place + 1));
            Rect::from_min_max(from.left_top(), to.right_bottom()).translate(at.to_vec2())
        };
        // The text was laid out before a mark was put in it, which shows from the next frame on.
        let as_laid = galley.end().index.0 == words.0.len();
        let mut marks = Vec::new();
        if as_laid {
            marks = (words.marks())
                .map(|(place, _)| StyledMarkShown {
                    place,
                    rect: cell_rect(place),
                })
                .collect();
            self.paint_marks(ui, words, &marks);
            if self.quoted && !words.0.is_empty() {
                let ends = (!response.has_focus()).then(|| {
                    let end = galley.pos_from_cursor(galley.end());
                    end.translate(at.to_vec2()).left_top()
                });
                paint_quotes(ui, at, ends);
            }
            if response.clicked()
                && let Some(pointer) = response.interact_pointer_pos()
                && let Some(mark) = marks.iter().find(|mark| mark.rect.contains(pointer))
            {
                marked = mark.place..mark.place + 1;
                mark_in(ui, id, &marked);
            }
        }

        if response.gained_focus() {
            kept.undoer = Undoer::default();
        }
        if response.has_focus() {
            kept.in_menu = false;
            let row = |place: usize| galley.pos_from_cursor(CCursor::new(place)).center().y;
            kept.first_row = row(caret.0) <= row(0);
            kept.last_row = row(caret.0) >= row(words.0.len());
            let now = ui.input(|input| input.time);
            (kept.undoer).feed_state(now, &(words.clone(), (marked.start, marked.end)));
        }
        marked.end = marked.end.min(words.0.len());
        marked.start = marked.start.min(marked.end);
        let has_styles = !self.styles.kinds().is_empty();
        kept.wearing = has_styles
            && words.0[marked.clone()]
                .iter()
                .any(|cell| self.can_wear(cell));
        kept.marked = marked.clone();

        let marking = response.is_pointer_button_down_on();
        let mut styled = false;
        // A press on the menu is one outside the text, which lets go of the keys for it.
        kept.in_menu |= kept.menu.take().is_some_and(|menu| pressed_in(ui, menu));
        let shows = (response.has_focus() && !marking || kept.in_menu) && as_laid;
        if shows && kept.wearing && pressed.is_none() {
            let rect = (marked.clone())
                .map(cell_rect)
                .fold(Rect::NOTHING, Rect::union);
            let menu = StyleMenu {
                id: id.with("style menu"),
                styles: self.styles,
                marked: on_screen(rect),
                worn: self.worn_by_all(&words.0[marked.clone()]),
                enters,
            };
            let StyleMenuShown {
                act,
                held,
                left,
                rect,
            } = menu.show(ui);
            kept.menu = Some(rect);
            kept.in_menu = held && !response.has_focus();
            let clears = matches!(act, Some(StyleAct::Clear));
            if let Some(act) = act {
                let wears = if self.styles.wears_as_one() {
                    0..words.0.len()
                } else {
                    marked.clone()
                };
                let caret = (marked.start, marked.end);
                kept.undoer.add_undo(&(words.clone(), caret));
                self.wear(&mut words.0[wears], act);
                kept.undoer.add_undo(&(words.clone(), caret));
                styled = true;
                response.mark_changed();
            }
            if left || clears {
                kept.in_menu = false;
                response.request_focus();
                mark_in(ui, id, &marked);
            }
            if held {
                ui.ctx().request_repaint();
            }
        } else {
            kept.in_menu = false;
        }
        if pressed.is_some() || confirmed {
            response.surrender_focus();
        }
        let picked = match &words.0[marked.clone()] {
            [cell] if matches!(cell.is, StyledCellIs::Mark(_)) => Some(marked.start),
            _ => None,
        };
        let shows_menu = kept.wearing && response.has_focus();
        ui.data_mut(|data| data.insert_temp(kept_id, kept));
        StyledFieldShown {
            response,
            pressed,
            styled,
            marks,
            picked,
            marked: shows_menu,
            offering,
        }
    }

    fn pressed(&self, ui: &Ui, words: &Words<T>, kept: &KeptOf<T>) -> Option<KeyboardShortcut> {
        let stands = |when: FieldKeyWhen| match when {
            FieldKeyWhen::Always => true,
            FieldKeyWhen::Empty => words.0.is_empty(),
            FieldKeyWhen::NothingMarked => !kept.wearing,
            FieldKeyWhen::FirstRow => kept.first_row && kept.marked.is_empty(),
            FieldKeyWhen::LastRow => kept.last_row && kept.marked.is_empty(),
        };
        let mut own = self.keys.iter().filter(|key| stands(key.when));
        own.find(|key| taken(ui, key.key)).map(|key| key.key)
    }

    /// Takes back what was typed or styled, or does it again, as the keys ask: a text box knows the
    /// letters alone.
    fn undo(&self, ui: &Ui, words: &mut Words<T>, kept: &mut KeptOf<T>) {
        let now = (words.clone(), (kept.marked.start, kept.marked.end));
        let again = [
            KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
            KeyboardShortcut::new(Modifiers::COMMAND, Key::Y),
        ];
        let was = if again.into_iter().any(|key| taken(ui, key)) {
            kept.undoer.redo(&now)
        } else if taken(ui, KeyboardShortcut::new(Modifiers::COMMAND, Key::Z)) {
            kept.undoer.undo(&now)
        } else {
            None
        };
        if let Some((was, marked)) = was {
            *words = was.clone();
            mark_in(ui, self.id, &(marked.0..marked.1));
        }
    }

    fn offers_at(&self, words: &Words<T>, caret: usize) -> MarkOffers<T::Mark> {
        let before: String = words.plain().chars().take(caret).collect();
        (self.offers)(&before)
    }

    fn marks_wide(&self, ui: &Ui, words: &Words<T>) -> Vec<f32> {
        let wide = |mark| {
            let says = self.styles.mark_says(mark);
            crate::paint::text_size(ui.ctx(), &says, mark_font()).x + 2.0 * MARK_PAD
        };
        words.marks().map(|(_, mark)| wide(mark)).collect()
    }

    /// The text as players read it, with the room each mark takes.
    fn laid(
        &self,
        ui: &Ui,
        words: &Words<T>,
        marks_wide: &[f32],
        shaded: Option<&Range<usize>>,
    ) -> LayoutJob {
        let plain = TextRole::Body.format(ink::INK);
        let mut job = LayoutJob {
            keep_trailing_whitespace: true,
            ..LayoutJob::default()
        };
        let shade = |format: &mut TextFormat, place: usize| {
            if shaded.is_some_and(|shaded| shaded.contains(&place)) {
                format.background = ui.visuals().selection.bg_fill;
            }
        };
        let mut marks_wide = marks_wide.iter();
        let mut run = String::new();
        for (place, cell) in words.0.iter().enumerate() {
            let is_shaded = |place| shaded.is_some_and(|shaded| shaded.contains(&place));
            match &cell.is {
                StyledCellIs::Letter(letter) => {
                    run.push(*letter);
                    let goes_on = words.0.get(place + 1).is_some_and(|next| {
                        matches!(next.is, StyledCellIs::Letter(_))
                            && next.worn == cell.worn
                            && is_shaded(place) == is_shaded(place + 1)
                    });
                    if !goes_on {
                        let mut worn = self.styles.lettered(&cell.worn, plain.clone());
                        shade(&mut worn, place);
                        job.append(&run, 0.0, worn);
                        run.clear();
                    }
                }
                StyledCellIs::Mark(_) => {
                    let wide = marks_wide.next().copied().unwrap_or_default();
                    let whole = Face::Mono.id(MEASURED);
                    let own = ui.fonts_mut(|fonts| fonts.glyph_width(&whole, ROOM));
                    let size = wide / own.max(1.0) * MEASURED;
                    let mut room = TextFormat {
                        font_id: Face::Mono.id(size),
                        line_height: plain.line_height,
                        ..TextFormat::simple(Face::Mono.id(size), egui::Color32::TRANSPARENT)
                    };
                    shade(&mut room, place);
                    job.append(&ROOM.to_string(), 0.0, room);
                }
            }
        }
        if words.0.is_empty() {
            job.append("", 0.0, plain);
        }
        job
    }

    fn paint_marks(&self, ui: &Ui, words: &Words<T>, marks: &[StyledMarkShown]) {
        let painter = ui.painter();
        for ((_, mark), shown) in words.marks().zip(marks) {
            let chip = shown.rect.shrink2(Vec2::new(1.0, 2.0));
            painter.rect(
                chip,
                3.0,
                ink::gold_wash(0.3),
                Stroke::NONE,
                egui::StrokeKind::Inside,
            );
            painter.text(
                chip.center(),
                Align2::CENTER_CENTER,
                self.styles.mark_says(mark),
                mark_font(),
                ink::INK2,
            );
        }
    }

    fn can_wear(&self, cell: &StyledCell<T::Style, T::Mark>) -> bool {
        match &cell.is {
            StyledCellIs::Letter(letter) => !letter.is_whitespace(),
            StyledCellIs::Mark(mark) => self.styles.mark_wears(mark),
        }
    }

    fn takes_styles(&self, cell: &StyledCell<T::Style, T::Mark>) -> bool {
        match &cell.is {
            StyledCellIs::Letter(_) => true,
            StyledCellIs::Mark(mark) => self.styles.mark_wears(mark),
        }
    }

    /// What `words` wear that wear styles as one, which what is typed among them then wears too.
    fn worn_whole(&self, words: &Words<T>) -> Option<Vec<T::Style>> {
        let mut cells = words.0.iter().filter(|_| self.styles.wears_as_one());
        let first = cells.find(|cell| self.takes_styles(cell))?;
        Some(first.worn.clone())
    }

    fn worn_by_all(&self, cells: &[StyledCell<T::Style, T::Mark>]) -> Vec<Option<T::Style>> {
        let kinds = self.styles.kinds().iter();
        let worn = kinds.map(|kind| {
            let of_kind = |cell: &StyledCell<T::Style, T::Mark>| {
                let mut styles = kind.styles.iter().map(|(style, _)| style);
                styles.find(|style| cell.worn.contains(style)).cloned()
            };
            let mut each = cells.iter().filter(|cell| self.can_wear(cell)).map(of_kind);
            let first = each.next().flatten();
            first.filter(|first| each.all(|other| other.as_ref() == Some(first)))
        });
        worn.collect()
    }

    fn wear(&self, cells: &mut [StyledCell<T::Style, T::Mark>], act: StyleAct<T::Style>) {
        for cell in cells {
            if !self.takes_styles(cell) {
                continue;
            }
            match &act {
                StyleAct::Clear => cell.worn.clear(),
                StyleAct::Wear(kind, style) => {
                    let of_kind = &self.styles.kinds()[*kind].styles;
                    let is_of_kind = |worn: &T::Style| of_kind.iter().any(|(own, _)| own == worn);
                    cell.worn.retain(|worn| !is_of_kind(worn));
                    cell.worn.extend(style.clone());
                }
            }
        }
    }
}

const CARET: f32 = 3.0;
/// The size a glyph is measured at that is then set in the size its width asks for.
const MEASURED: f32 = 100.0;

/// Puts the mark that was taken of `offers`, or typed out, where what it goes on with stands before
/// the caret: where the caret goes then.
fn take_offer<S: Clone, M: Clone>(
    going_on: GoingOn,
    ui: &Ui,
    shown: &Response,
    (words, caret): (&mut StyledWords<S, M>, usize),
    offers: MarkOffers<M>,
) -> Option<usize> {
    let plain = words.plain();
    let ends = plain.char_indices().nth(caret);
    let ends = ends.map_or(plain.len(), |(at, _)| at);
    let (listed, marks): (Vec<Way>, Vec<M>) = (offers.offers.into_iter())
        .map(|offer| (offer.way, offer.mark))
        .unzip();
    let ways = Ways {
        stretch: offers.begins.min(ends)..ends,
        heading: offers.heading,
        ways: listed,
    };
    let whole = ways.ways.iter();
    let mut whole = whole.map(|way| way.types == plain[ways.stretch.clone()]);
    let whole = whole.position(|whole| whole);
    let taken = going_on.taken(ui, shown, &plain, &ways).or(whole)?;
    let from = plain[..ways.stretch.start].chars().count();
    let worn = words
        .0
        .get(from)
        .map_or_else(Vec::new, |cell| cell.worn.clone());
    let mark = StyledCell {
        is: StyledCellIs::Mark(marks[taken].clone()),
        worn,
    };
    words.0.splice(from..caret, [mark]);
    Some(from + 1)
}

fn paint_quotes(ui: &Ui, begins: Pos2, ends: Option<Pos2>) {
    let laid = |quote: &str| {
        let mut job = LayoutJob::default();
        job.append(quote, 0.0, TextRole::Body.format(ink::INK));
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let opens = laid("“");
    let before = begins - Vec2::new(opens.size().x, 0.0);
    ui.painter().galley(before, opens, ink::INK);
    if let Some(ends) = ends {
        ui.painter().galley(ends, laid("”"), ink::INK);
    }
}

fn mark_font() -> egui::FontId {
    Face::Mono.id(12.0)
}

fn mark_in(ui: &Ui, id: Id, marked: &Range<usize>) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let range = CCursorRange::two(CCursor::new(marked.start), CCursor::new(marked.end));
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), id);
}

/// Whether `key` was pressed with just the modifiers it names, which nothing else then sees.
fn taken(ui: &Ui, key: KeyboardShortcut) -> bool {
    ui.input(|input| keys::pressed(input, key))
        && ui.input_mut(|input| input.consume_key(key.modifiers, key.logical_key))
}

/// Whether the pointer went down in `rect` of the screen and is down or let go now.
fn pressed_in(ui: &Ui, rect: Rect) -> bool {
    ui.input(|input| {
        let pointer = &input.pointer;
        let pressed = pointer.any_down() || pointer.any_released();
        let from = pointer.press_origin().or(pointer.interact_pos());
        pressed && from.is_some_and(|at| rect.contains(at))
    })
}

fn copied_id() -> Id {
    Id::new("styled words copied")
}

/// Keeps what is copied or cut in its styles, which the clipboard loses.
fn keep_copied<S, M>(ui: &Ui, words: &StyledWords<S, M>, marked: &Range<usize>)
where
    S: Clone + Send + Sync + 'static,
    M: Clone + Send + Sync + 'static,
{
    let copies = ui.input(|input| {
        let mut events = input.events.iter();
        events.any(|event| matches!(event, Event::Copy | Event::Cut))
    });
    if let Some(cells) = words.0.get(marked.clone()).filter(|_| copies) {
        let copied = StyledWords(cells.to_vec());
        ui.data_mut(|data| data.insert_temp(copied_id(), copied));
    }
}
