//! The search over the whole game: what is typed in the box of the top bar, and what answers it,
//! in groups.

mod answers;
mod commands;
mod entries;
mod fields;
mod index;
mod matching;
mod popup;

use engine::core::content::table_of;
use engine::systems::registry;
use rayon::prelude::*;
use ui::egui::{self, Align, Id, Layout, Rect, Ui};
use ui::{controls, glyph, input, theme};

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::lists;
use crate::names::title_of_file;
use crate::project::Project;
use crate::rules;
use crate::shown::{self, ShownSearchBox};

pub use answers::{AnswerSort, SearchAnswer, SearchGroup, SearchLead};
pub use commands::SearchCommand;
pub use fields::SearchedField;
use index::KeptIndex;

#[derive(Default)]
pub struct SearchBox {
    pub text: String,
    open: bool,
    /// Whether the box is to take the keys on the next frame.
    focus: bool,
    /// What had the keys before the box took them.
    came_from: Option<Id>,
    /// The row the arrows went to: none until they are used.
    lit: Option<usize>,
    /// The group shown whole.
    whole: Option<AnswerSort>,
    found: Option<FoundAnswers>,
    index: KeptIndex,
}

/// What a search found, kept until what is typed or the game changes.
struct FoundAnswers {
    text: String,
    whole: Option<AnswerSort>,
    files: u64,
    generation: u64,
    read: bool,
    playing: bool,
    groups: Vec<SearchGroup>,
}

/// How many answers a group shows until it is asked for all of them.
const SHOWN: usize = 5;

impl SearchBox {
    /// Puts the keys in the box, what was typed there last marked to type over.
    pub fn reach(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn open_for(&mut self, text: &str) {
        self.text = text.to_owned();
        self.start_over();
        self.reach();
    }

    fn start_over(&mut self) {
        self.lit = None;
        self.whole = None;
    }

    /// Whether what answers the text shows under the box.
    fn is_answering(&self) -> bool {
        self.open && !self.text.trim().is_empty()
    }

    fn close(&mut self) {
        self.open = false;
        self.start_over();
    }
}

/// Everything that answers `text`, in groups, the best of each first.
pub fn answers(editor: &mut Editor, text: &str) -> Vec<SearchGroup> {
    answers::all(editor, text, |_| usize::MAX)
}

/// Opens what `answer` leads to, `apart` in a tab of its own, or does what it names.
pub fn follow(editor: &mut Editor, answer: SearchAnswer, apart: bool) {
    match answer.leads {
        SearchLead::Page(page) if apart => editor.open_page_apart(page),
        SearchLead::Page(page) => editor.open_page(page),
        SearchLead::At(place) => editor.open_at(&place, apart),
        SearchLead::Field(field) => fields::open(editor, &field, apart),
        SearchLead::Command(command) => command.run(editor, apart),
    }
}

/// Whether the game as it stands is all read, so whatever is typed is answered whole.
pub fn is_ready(editor: &Editor) -> bool {
    let project = editor.project.as_ref();
    project.is_none_or(|project| editor.search.index.is_whole(project))
}

/// Reads what changed in the game since it was read last on this very frame, for a caller that
/// can't come back for it on a later one.
pub fn read_now(editor: &mut Editor) {
    index::read_now(editor);
}

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, room: Rect) {
    index::keep_up(editor);
    if !is_ready(editor) {
        ui.ctx().request_repaint();
    }
    let field = Id::new("search everything");
    let focused = ui.memory(|memory| memory.has_focus(field));
    let mut keys = PressedKeys::default();
    if focused {
        let answered = editor.search.is_answering();
        ui.input_mut(|i| {
            if EditorKey::Cancel.consume(i) {
                keys.left = !answered;
                editor.search.close();
            }
            if !answered {
                return;
            }
            let step = EditorKey::Move.arrow(i).map_or(0, |[_, step]| step);
            if step != 0 {
                EditorKey::Move.take_arrow(i);
                keys.step = step as isize;
            }
            if EditorKey::OpenInNewTab.consume(i) {
                keys.confirmed = Some(true);
            } else if EditorKey::Confirm.consume(i) {
                keys.confirmed = Some(false);
            }
        });
    }
    if keys.left {
        let came_from = editor.search.came_from.take();
        ui.memory_mut(|memory| {
            memory.surrender_focus(field);
            if let Some(came_from) = came_from {
                memory.request_focus(came_from);
            }
        });
    }
    let response = text_box(editor, ui, room, field);
    shown::search_box(
        ui.ctx(),
        ShownSearchBox {
            rect: response.rect,
            text: editor.search.text.clone(),
            open: editor.search.is_answering(),
        },
    );
    if !editor.search.is_answering() {
        return;
    }
    let groups = found(editor);
    let popup = popup::show(editor, ui, response.rect, &groups, keys);
    if let Some((answer, apart)) = popup.opened {
        editor.search.close();
        ui.memory_mut(|memory| memory.surrender_focus(field));
        follow(editor, answer, apart);
        return;
    }
    let pressed_away = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|at| !popup.rect.contains(at) && !response.rect.contains(at))
    });
    if pressed_away {
        editor.search.close();
    }
}

/// What the keys asked of the answers this frame.
#[derive(Clone, Copy, Default)]
struct PressedKeys {
    step: isize,
    /// Whether the box was left for what had the keys before it.
    left: bool,
    /// Whether the lit answer was confirmed, and if so whether in a tab of its own.
    confirmed: Option<bool>,
}

fn text_box(editor: &mut Editor, ui: &mut Ui, room: Rect, field: Id) -> egui::Response {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(room)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let response = input::boxed(&mut child, None, |ui| {
        glyph::show(ui, glyph::Mark::Search, 13.0, theme::MUTED);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            controls::key_hint(ui, &EditorKey::Search.cap());
            ui.add(
                input::unframed(egui::TextEdit::singleline(&mut editor.search.text))
                    .id(field)
                    // Leaving it closes the answers first, and then gives the keys back.
                    .event_filter(egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        tab: false,
                        escape: true,
                    })
                    .hint_text(theme::muted("Search things, words, settings"))
                    .desired_width(ui.available_width()),
            )
        })
        .inner
    });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search everything")
    });
    if std::mem::take(&mut editor.search.focus) {
        egui::Popup::close_all(ui.ctx());
        let before = ui.memory(|memory| memory.focused());
        if let Some(before) = before.filter(|before| *before != field) {
            editor.search.came_from = Some(before);
        }
        response.request_focus();
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(editor.search.text.chars().count()),
        );
        let mut edit = egui::TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
        edit.cursor.set_char_range(Some(all));
        edit.store(ui.ctx(), field);
    }
    if response.changed() {
        editor.search.start_over();
        editor.search.open = true;
    }
    if response.gained_focus() || response.clicked() {
        editor.search.open = true;
    }
    response
}

fn found(editor: &mut Editor) -> Vec<SearchGroup> {
    let read = is_ready(editor);
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let (files, generation) = (project.files.revision(), project.generation);
    let playing = editor.play.running.is_some();
    let (text, whole) = (editor.search.text.clone(), editor.search.whole);
    if let Some(found) = &editor.search.found
        && (&found.text, found.whole) == (&text, whole)
        && (found.files, found.generation) == (files, generation)
        && (found.read, found.playing) == (read, playing)
    {
        return found.groups.clone();
    }
    let most = |sort| {
        if whole == Some(sort) {
            usize::MAX
        } else {
            SHOWN
        }
    };
    let groups = answers::all(editor, &text, most);
    editor.search.found = Some(FoundAnswers {
        text,
        whole,
        files,
        generation,
        read,
        playing,
        groups: groups.clone(),
    });
    groups
}

/// A text a player reads that holds a word looked for, and where it is written.
#[derive(Clone, Debug)]
pub(crate) struct WrittenText {
    pub file: String,
    pub pointer: String,
    pub text: String,
    /// What the text is of: a kind, for the name of a thing, or the thing's name.
    pub of: String,
    /// Whether the word stands there by itself, rather than as a part of another.
    pub whole: bool,
}

/// Every text players read that has `word` in it, those where it stands by itself first.
pub(crate) fn texts_holding(project: &Project, word: &str) -> Vec<WrittenText> {
    let reader = &project.reader();
    let files = &project.files;
    let shapes = project.shapes;
    let searched = entries::searched_files(files, &files.index());
    let read = searched
        .par_iter()
        .map(|searched| entries::FileEntries::read(reader, files, shapes, searched));
    let mut read: Vec<entries::FileEntries> = read.collect();
    read.extend(entries::FileEntries::read_rules(reader, files, shapes));
    let mut found = Vec::new();
    for entries in &read {
        let table = match rules::row_of(&entries.thing) {
            Some((table, _)) => Some(table),
            None => table_of(&entries.thing),
        };
        let named = table.and_then(|table| Some((table, registry().name_field(table)?)));
        let mut take = |pointer: String, text: &str, of: String| {
            let places = places_of(text, word);
            if places.is_empty() {
                return;
            }
            found.push(WrittenText {
                file: entries.file.clone(),
                pointer,
                text: text.to_owned(),
                of,
                whole: places.iter().any(|(at, length)| alone(text, *at, *length)),
            });
        };
        if let (Some(name), Some((table, field))) = (&entries.name, named) {
            let pointer = format!("{}/{field}", entries.at);
            take(pointer, name, lists::one_of_kind(table));
        }
        for text in &entries.texts {
            let of = match &entries.name {
                Some(name) => name.clone(),
                None => title_of_file(&entries.thing),
            };
            take(text.pointer.clone(), &text.text, of);
        }
    }
    found.sort_by(|a, b| b.whole.cmp(&a.whole).then_with(|| a.text.cmp(&b.text)));
    found
}

/// Where `text` has `word` in it, however it is cased: from which byte, and for how many.
pub(crate) fn places_of(text: &str, word: &str) -> Vec<(usize, usize)> {
    let wanted: Vec<char> = word.to_lowercase().chars().collect();
    let mut places = Vec::new();
    let mut after = 0;
    for (at, _) in text.char_indices() {
        if at < after || wanted.is_empty() {
            continue;
        }
        let mut left = wanted.iter();
        let mut length = 0;
        for letter in text[at..].chars() {
            let mut lower = letter.to_lowercase();
            if left.as_slice().is_empty() || !lower.all(|letter| left.next() == Some(&letter)) {
                break;
            }
            length += letter.len_utf8();
            if left.as_slice().is_empty() {
                places.push((at, length));
                after = at + length;
                break;
            }
        }
    }
    places
}

fn alone(text: &str, at: usize, length: usize) -> bool {
    let before = text[..at].chars().next_back();
    let after = text[at + length..].chars().next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

/// `text` with `new` in the place of every `old`, each beginning as large as the one it replaces.
pub(crate) fn written_anew(text: &str, old: &str, new: &str) -> String {
    let mut made = String::new();
    let mut from = 0;
    for (at, length) in places_of(text, old) {
        made.push_str(&text[from..at]);
        let large = text[at..].chars().next().is_some_and(char::is_uppercase);
        if large {
            made.push_str(&ui::words::capitalised(new));
        } else {
            made.push_str(&new.to_lowercase());
        }
        from = at + length;
    }
    made.push_str(&text[from..]);
    made
}
