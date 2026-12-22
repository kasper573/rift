//! The search over the whole game: what is typed in the box of the top bar, and what answers it,
//! in groups.

use ui::egui::{self, Align, Id, Layout, Rect, Ui, Vec2};
use ui::face::{self, TextRole};
use ui::{controls, glyph, ink, input, theme, words};

use crate::app::Editor;
use crate::icons::{self, IconTone, KindIcon};
use crate::keymap::EditorKey;
use crate::lists;
use crate::names::title_of_file;
use crate::project::files::FolderIndex;
use crate::shown::{self, ShownAnswer, ShownSearch};
use crate::tabs::EditorPage;

#[derive(Default)]
pub struct SearchBox {
    pub text: String,
    open: bool,
    /// Whether the box is to take the keys on the next frame.
    focus: bool,
    lit: usize,
    whole: Option<&'static str>,
    found: Option<Found>,
}

/// What a search found, kept until what is typed or the game changes.
struct Found {
    text: String,
    files: u64,
    generation: u64,
    groups: Vec<SearchGroup>,
}

/// The answers of one sort, the best first.
#[derive(Clone, Debug, Default)]
pub struct SearchGroup {
    pub title: &'static str,
    pub answers: Vec<SearchAnswer>,
}

#[derive(Clone, Debug)]
pub struct SearchAnswer {
    pub name: String,
    pub detail: String,
    pub icon: KindIcon,
    pub page: EditorPage,
}

/// How many answers a group shows until it is asked for all of them.
const SHOWN: usize = 5;
const POPUP_WIDTH: f32 = 660.0;
const ROW: f32 = 32.0;

impl SearchBox {
    /// Puts the keys in the box, what was typed there last marked to type over.
    pub fn reach(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn open_for(&mut self, text: &str) {
        self.text = text.to_owned();
        self.lit = 0;
        self.reach();
    }

    fn close(&mut self) {
        self.open = false;
        self.lit = 0;
        self.whole = None;
    }
}

/// What answers `text`: every thing whose name, file or kind holds every word of it.
pub fn answers(editor: &mut Editor, text: &str) -> Vec<SearchGroup> {
    [things(editor, text)]
        .into_iter()
        .filter(|group| !group.answers.is_empty())
        .collect()
}

fn things(editor: &mut Editor, text: &str) -> SearchGroup {
    let mut group = SearchGroup {
        title: "Things",
        answers: Vec::new(),
    };
    let needle = text.trim().to_lowercase();
    let wanted: Vec<&str> = needle.split_whitespace().collect();
    let Editor { project, names, .. } = editor;
    let Some(project) = project.as_ref().filter(|_| !wanted.is_empty()) else {
        return group;
    };
    let names = names.of(project);
    let index = project.files.index();
    let mut ranked: Vec<(usize, String, SearchAnswer)> = every_thing(&index)
        .filter_map(|path| {
            let name = names.get(path).cloned();
            let name = name.unwrap_or_else(|| title_of_file(path));
            let lowered = name.to_lowercase();
            let file = path.to_lowercase();
            let list = lists::list_of(&index, path);
            let kind = list.map_or("file", |list| list.one);
            let holds = |word: &&str| {
                lowered.contains(*word) || file.contains(*word) || kind.contains(*word)
            };
            if !wanted.iter().all(holds) {
                return None;
            }
            let rank = rank(&needle, &lowered, &file);
            let answer = SearchAnswer {
                name,
                detail: kind.to_owned(),
                icon: icons::of_file(&index, path),
                page: EditorPage::of_file(&project.files, path)?,
            };
            Some((rank, lowered, answer))
        })
        .collect();
    ranked.sort_by(|(a, first, _), (b, second, _)| (a, first).cmp(&(b, second)));
    group.answers = ranked.into_iter().map(|(_, _, answer)| answer).collect();
    group
}

fn every_thing(index: &FolderIndex) -> impl Iterator<Item = &str> {
    let content = index.content.values().flatten();
    content
        .chain(&index.media)
        .chain(&index.notes)
        .map(String::as_str)
}

/// How well a thing answers `needle`, the best first: by its whole path, by how its name begins,
/// by a word of its name, by any part of its name, or by its file or kind alone.
fn rank(needle: &str, name: &str, file: &str) -> usize {
    if file == needle || file.strip_suffix(".json") == Some(needle) {
        0
    } else if name.starts_with(needle) {
        1
    } else if name.split_whitespace().any(|word| word.starts_with(needle)) {
        2
    } else if name.contains(needle) {
        3
    } else {
        4
    }
}

/// A row of the answers as the arrows walk them.
enum AnswerRow {
    Answer(EditorPage),
    More(&'static str),
}

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, room: Rect) {
    let field = Id::new("search everything");
    let focused = ui.memory(|memory| memory.has_focus(field));
    let mut confirmed = None;
    if focused && editor.search.open {
        ui.input_mut(|i| {
            if EditorKey::Cancel.consume(i) {
                editor.search.close();
            }
            let step = EditorKey::Move.arrow(i).map_or(0, |[_, step]| step);
            if step != 0 {
                EditorKey::Move.take_arrow(i);
                editor.search.lit = editor.search.lit.saturating_add_signed(step as isize);
            }
            if EditorKey::OpenInNewTab.consume(i) {
                confirmed = Some(true);
            } else if EditorKey::Confirm.consume(i) {
                confirmed = Some(false);
            }
        });
        if !editor.search.open {
            ui.memory_mut(|memory| memory.surrender_focus(field));
        }
    }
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
                    .hint_text(theme::muted("Search things"))
                    .desired_width(ui.available_width()),
            )
        })
        .inner
    });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search everything")
    });
    if std::mem::take(&mut editor.search.focus) {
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
        editor.search.lit = 0;
        editor.search.whole = None;
        editor.search.open = true;
    }
    if response.gained_focus() || response.clicked() {
        editor.search.open = true;
    }
    if !editor.search.open || editor.search.text.trim().is_empty() {
        return;
    }
    let groups = found(editor);
    let popup = popup(editor, ui, response.rect, &groups, confirmed);
    if let Some((page, apart)) = popup.opened {
        editor.search.close();
        ui.memory_mut(|memory| memory.surrender_focus(field));
        if apart {
            editor.open_page_apart(page);
        } else {
            editor.open_page(page);
        }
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

fn found(editor: &mut Editor) -> Vec<SearchGroup> {
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let (files, generation) = (project.files.revision(), project.generation);
    let text = editor.search.text.clone();
    if let Some(found) = &editor.search.found
        && (&found.text, found.files, found.generation) == (&text, files, generation)
    {
        return found.groups.clone();
    }
    let groups = answers(editor, &text);
    editor.search.found = Some(Found {
        text,
        files,
        generation,
        groups: groups.clone(),
    });
    groups
}

struct SearchPopup {
    rect: Rect,
    opened: Option<(EditorPage, bool)>,
}

fn popup(
    editor: &mut Editor,
    ui: &Ui,
    under: Rect,
    groups: &[SearchGroup],
    confirmed: Option<bool>,
) -> SearchPopup {
    let screen = ui.ctx().content_rect();
    let width = POPUP_WIDTH.min(screen.width() - 24.0);
    let left = (under.center().x - width / 2.0).clamp(12.0, screen.right() - width - 12.0);
    let mut opened = None;
    let mut told = ShownSearch {
        text: editor.search.text.clone(),
        answers: Vec::new(),
    };
    let shown = egui::Area::new(Id::new("search answers"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(left, under.bottom() + 4.0))
        .show(ui.ctx(), |ui| {
            ui::slip::show(ui, |ui| {
                ui.set_width(width - 24.0);
                let height = screen.bottom() - under.bottom() - 90.0;
                egui::ScrollArea::vertical()
                    .max_height(height.max(ROW))
                    .show(ui, |ui| {
                        opened = rows(editor, ui, groups, confirmed, &mut told);
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    for (key, does) in [
                        (EditorKey::Confirm, "opens it"),
                        (EditorKey::OpenInNewTab, "in a new tab"),
                        (EditorKey::Cancel, "closes"),
                    ] {
                        controls::key_hint(ui, &key.cap());
                        ui.label(face::small_faint(does));
                    }
                });
            });
        });
    shown::search(ui.ctx(), told);
    SearchPopup {
        rect: shown.response.rect,
        opened,
    }
}

fn rows(
    editor: &mut Editor,
    ui: &mut Ui,
    groups: &[SearchGroup],
    confirmed: Option<bool>,
    told: &mut ShownSearch,
) -> Option<(EditorPage, bool)> {
    if groups.is_empty() {
        let text = editor.search.text.trim();
        ui.label(theme::muted(format!("Nothing holds '{text}'.")));
        return None;
    }
    let whole = editor.search.whole;
    let shown_of = |group: &SearchGroup| match whole {
        Some(title) if title == group.title => group.answers.len(),
        _ => SHOWN.min(group.answers.len()),
    };
    let count: usize = groups
        .iter()
        .map(|group| shown_of(group) + usize::from(shown_of(group) < group.answers.len()))
        .sum();
    let lit = editor.search.lit.min(count - 1);
    let moved = editor.search.lit != lit || ui.input(|i| i.pointer.delta() == Vec2::ZERO);
    editor.search.lit = lit;
    let mut chosen: Option<(AnswerRow, bool)> = None;
    let mut at = 0;
    let mut row_ui = |ui: &mut Ui, row: AnswerRow, draw: &mut dyn FnMut(&mut Ui, Rect)| {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), egui::Sense::click());
        let is_lit = at == lit;
        ui.painter()
            .add(controls::row_marks(rect, response.hovered(), is_lit));
        draw(ui, rect);
        if is_lit && moved {
            response.scroll_to_me(None);
        }
        let apart = ui.input(|i| EditorKey::ToggleSelection.held(i)) || response.middle_clicked();
        if response.clicked() || response.middle_clicked() {
            chosen = Some((row, apart));
        } else if let (true, Some(apart)) = (is_lit, confirmed) {
            chosen = Some((row, apart));
        }
        at += 1;
        (response, is_lit)
    };
    for group in groups {
        ui.label(TextRole::Section.job(group.title, ink::RUBRIC));
        let shown = shown_of(group);
        for answer in &group.answers[..shown] {
            let (response, is_lit) = row_ui(
                ui,
                AnswerRow::Answer(answer.page.clone()),
                &mut |ui, rect| paint_answer(ui, rect, answer),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    is_lit,
                    format!("{}, {}", answer.name, answer.detail),
                )
            });
            told.answers.push(ShownAnswer {
                group: group.title,
                name: answer.name.clone(),
                detail: answer.detail.clone(),
                lit: is_lit,
                rect: response.rect,
            });
        }
        if shown < group.answers.len() {
            let all = format!(
                "All {} {}",
                words::thousands(group.answers.len()),
                group.title.to_lowercase()
            );
            let (response, is_lit) = row_ui(ui, AnswerRow::More(group.title), &mut |ui, rect| {
                ui.painter().text(
                    rect.left_center() + Vec2::new(40.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &all,
                    TextRole::Body.font_id(),
                    theme::MUTED,
                );
            });
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, is_lit, &all)
            });
        }
    }
    match chosen? {
        (AnswerRow::Answer(page), apart) => Some((page, apart)),
        (AnswerRow::More(title), _) => {
            editor.search.whole = Some(title);
            None
        }
    }
}

fn paint_answer(ui: &Ui, rect: Rect, answer: &SearchAnswer) {
    let icon = Rect::from_center_size(rect.left_center() + Vec2::new(20.0, 0.0), Vec2::splat(18.0));
    answer.icon.paint(ui.painter(), icon, IconTone::Normal);
    let painter = ui.painter_at(rect);
    let name = painter.text(
        rect.left_center() + Vec2::new(40.0, 0.0),
        egui::Align2::LEFT_CENTER,
        &answer.name,
        TextRole::Body.font_id(),
        theme::TEXT,
    );
    painter.text(
        egui::pos2(name.right() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &answer.detail,
        TextRole::Small.font_id(),
        theme::FAINT,
    );
    if let Some(file) = answer.page.file() {
        painter.text(
            rect.right_center() - Vec2::new(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            words::clip(&file, 44),
            TextRole::Small.font_id(),
            theme::FAINT,
        );
    }
}
