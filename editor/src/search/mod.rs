//! The search over the whole game: what is typed in the box of the top bar, and what answers it,
//! in groups.

mod answers;
mod commands;
mod entries;
mod fields;
mod index;
mod matching;
mod popup;

use ui::egui::{self, Align, Id, Layout, Rect, Ui};
use ui::{controls, glyph, input, theme};

use crate::app::Editor;
use crate::keymap::EditorKey;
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
