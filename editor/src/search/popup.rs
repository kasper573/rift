//! The answers of a search, as they stand under its box.

use ui::egui::text::LayoutJob;
use ui::egui::{self, Align2, Id, Rect, Sense, Ui, Vec2};
use ui::face::{self, Face, TextRole};
use ui::{glyph, ink, menu, theme, words};

use super::answers::{AnswerSort, SearchAnswer, SearchGroup, SearchLead, called};
use super::asking::{PressedKeys, StandingAnswers};
use super::matching::{folded, marks};
use crate::app::Editor;
use crate::icons::{self, IconTone};
use crate::keymap::EditorKey;
use crate::landing::PagePlace;
use crate::shown::{self, ShownAnswer, ShownAnswerGroup, ShownSearch};

const WIDTH: f32 = 660.0;
/// How tall an answer is that is its name alone, and one that says what it answers with.
const LINE: f32 = 28.0;
const TWO_LINES: f32 = 43.0;
const EDGE: f32 = 8.0;
/// How tall the slip is but for its answers.
const FOOT: f32 = 50.0;
/// The room the slip leaves round its rows, which a lit row reaches into.
const OUT: f32 = 8.0;

pub(super) struct SearchPopup {
    pub rect: Rect,
    pub opened: Option<(SearchAnswer, bool)>,
}

pub(super) fn show(
    editor: &mut Editor,
    ui: &Ui,
    under: Rect,
    answers: &StandingAnswers,
    keys: Option<&PressedKeys>,
) -> SearchPopup {
    let screen = ui.ctx().content_rect();
    let width = WIDTH.min(screen.width() - 24.0);
    let left = (under.center().x - width / 2.0).clamp(12.0, screen.right() - width - 12.0);
    let mut opened = None;
    let mut told = ShownSearch {
        text: answers.question.text.clone(),
        groups: answers
            .answer
            .iter()
            .map(|group| ShownAnswerGroup {
                title: group.sort.title(),
                count: group.count,
            })
            .collect(),
        answers: Vec::new(),
    };
    let shown = egui::Area::new(Id::new("search answers"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(left, under.bottom() + 4.0))
        .show(ui.ctx(), |ui| {
            let height = screen.bottom() - under.bottom() - 60.0;
            // The area is as tall as its last answers were, which these may not fit in.
            ui.set_max_height(height + FOOT);
            ui::slip::show(ui, |ui| {
                ui.set_width(width - 24.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .max_height(height.max(TWO_LINES))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        opened = rows(editor, ui, answers, keys, &mut told);
                    });
                ui.add_space(4.0);
                ui.separator();
                let foot = format!(
                    "↑ ↓ choose · {} opens it there · {} in a new tab · {} closes",
                    EditorKey::Confirm.name(),
                    EditorKey::OpenInNewTab.name(),
                    EditorKey::Cancel.name()
                );
                ui.label(face::small_faint(foot));
            });
        });
    shown::search(ui.ctx(), told);
    SearchPopup {
        rect: shown.response.rect,
        opened,
    }
}

/// A row of the answers as the arrows walk them.
enum AnswerRow<'a> {
    Answer(&'a SearchAnswer),
    More(AnswerSort),
}

/// Draws the rows of `answers`, one of them lit where there are `keys` to walk them: the one
/// chosen.
fn rows(
    editor: &mut Editor,
    ui: &mut Ui,
    answers: &StandingAnswers,
    keys: Option<&PressedKeys>,
    told: &mut ShownSearch,
) -> Option<(SearchAnswer, bool)> {
    let StandingAnswers {
        question,
        answer: groups,
    } = answers;
    let typed = question.text.trim();
    let nothing = groups.iter().all(|group| group.sort == AnswerSort::Nearest);
    if nothing && question.read {
        ui.add_space(4.0);
        ui.label(face::body(format!("Nothing holds '{typed}'.")));
        ui.add_space(4.0);
    }
    let every: Vec<AnswerRow> = groups
        .iter()
        .flat_map(|group| {
            let more = (group.answers.len() < group.count).then_some(AnswerRow::More(group.sort));
            group.answers.iter().map(AnswerRow::Answer).chain(more)
        })
        .collect();
    let first = every
        .iter()
        .position(|row| matches!(row, AnswerRow::Answer(answer) if called(answer, typed)))
        .unwrap_or(0);
    let last = every.len().saturating_sub(1);
    let before = editor.search.lit.unwrap_or(first).min(last);
    let step = |lit: usize, step: &isize| lit.saturating_add_signed(*step).min(last);
    let lit = keys.map(|keys| keys.steps.iter().fold(before, step));
    let walked = keys.is_some_and(|keys| !keys.steps.is_empty());
    if walked {
        editor.search.lit = lit;
    }
    let confirmed = keys.and_then(|keys| keys.confirmed);
    let marked: Vec<String> = folded(typed)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut chosen = None;
    let mut at = 0;
    for group in groups {
        heading(ui, group);
        let more = usize::from(group.answers.len() < group.count);
        for row in &every[at..at + group.answers.len() + more] {
            let is_lit = lit == Some(at);
            at += 1;
            let response = match row {
                AnswerRow::Answer(answer) => {
                    let refused = match &answer.leads {
                        SearchLead::Command(command) => command.refused(editor),
                        _ => None,
                    };
                    let drawn = ui.add_enabled_ui(refused.is_none(), |ui| {
                        answer_row(editor, ui, answer, &marked, is_lit)
                    });
                    let response = menu::refused(drawn.inner, refused);
                    if ui.is_rect_visible(response.rect) {
                        told.answers
                            .push(told_of(editor, group, answer, is_lit, response.rect));
                    }
                    response
                }
                AnswerRow::More(sort) => more_row(ui, *sort, group.count, is_lit),
            };
            if is_lit && walked {
                response.scroll_to_me(None);
            }
            let clicked = response.clicked() || response.middle_clicked();
            let apart = ui.input(|i| EditorKey::ToggleSelection.held(i));
            if clicked {
                chosen = Some((row, apart || response.middle_clicked()));
            } else if let (true, Some(apart)) = (is_lit, confirmed) {
                chosen = Some((row, apart));
            }
        }
    }
    if !question.read {
        ui.add_space(6.0);
        ui.label(face::small_faint("Reading the game…"));
    }
    match chosen? {
        (AnswerRow::Answer(answer), apart) => Some(((*answer).clone(), apart)),
        (AnswerRow::More(sort), _) => {
            editor.search.lit = lit;
            editor.search.whole = Some(*sort);
            None
        }
    }
}

fn heading(ui: &mut Ui, group: &SearchGroup) {
    let title = group.sort.title();
    let shown = group.answers.len();
    let counted = match group.sort {
        AnswerSort::Nearest => title.to_owned(),
        _ if shown < group.count => {
            format!("{title} · {shown} of {}", words::thousands(group.count))
        }
        _ => format!("{title} · {}", words::thousands(shown)),
    };
    ui.add_space(8.0);
    ui.label(TextRole::Section.job(&counted, ink::RUBRIC));
    ui.add_space(3.0);
}

fn row(ui: &mut Ui, height: f32, is_lit: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let wash = match (is_lit, response.hovered()) {
        (true, _) => Some(ink::HONEY2),
        (false, true) => Some(ink::HONEY),
        (false, false) => None,
    };
    if let Some(wash) = wash {
        let across = rect.expand2(Vec2::new(OUT, 0.0));
        let clip = ui.clip_rect().expand2(Vec2::new(OUT, 0.0));
        ui.painter()
            .with_clip_rect(clip)
            .rect_filled(across, 0.0, wash);
    }
    response
}

fn answer_row(
    editor: &mut Editor,
    ui: &mut Ui,
    answer: &SearchAnswer,
    marked: &[String],
    is_lit: bool,
) -> egui::Response {
    let height = if answer.said.is_some() {
        TWO_LINES
    } else {
        LINE
    };
    let response = row(ui, height, is_lit);
    let rect = response.rect;
    response.widget_info(|| {
        let said = [
            Some(&answer.name),
            answer.said.as_ref(),
            Some(&answer.detail),
        ];
        let said: Vec<&str> = said.into_iter().flatten().map(String::as_str).collect();
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            is_lit,
            said.join(", "),
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let size = if answer.said.is_some() { 26.0 } else { 20.0 };
    let room = Rect::from_center_size(
        egui::pos2(rect.left() + 13.0, rect.center().y),
        Vec2::splat(size),
    );
    let picture = answer.pictured.as_ref().and_then(|path| {
        let project = editor.project.as_ref()?;
        let mut budget = icons::DECODES_PER_FRAME;
        let thumbnails = &mut editor.form.thumbnails;
        icons::listed(ui.ctx(), thumbnails, project, path, false, &mut budget)
    });
    let glyph = Rect::from_center_size(room.center(), Vec2::splat(18.0));
    let icon = if picture.is_some() { room } else { glyph };
    icons::paint_file(ui.painter(), icon, picture, answer.icon, IconTone::Normal);
    let detail = ui.painter().text(
        rect.right_center() - Vec2::new(EDGE, 0.0),
        Align2::RIGHT_CENTER,
        &answer.detail,
        TextRole::Small.font_id(),
        theme::FAINT,
    );
    let left = rect.left() + 35.0;
    let wide = detail.left() - left - 12.0;
    let name = TextRole::Body.job(&answer.name, theme::TEXT);
    match &answer.said {
        None => line(ui, name, egui::pos2(left, rect.center().y), wide),
        Some(said) => {
            line(ui, name, egui::pos2(left, rect.top() + 13.0), wide);
            let said = said_job(said, marked);
            line(ui, said, egui::pos2(left, rect.top() + 31.0), wide);
        }
    }
    response
}

/// Paints `job` on one line from `at`, the middle of its left edge, cut where it runs past `wide`.
fn line(ui: &Ui, mut job: LayoutJob, at: egui::Pos2, wide: f32) {
    job.wrap = egui::text::TextWrapping::truncate_at_width(wide.max(0.0));
    let galley = ui.painter().layout_job(job);
    let top = at.y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(at.x, top), galley, theme::TEXT);
}

/// How much of a text stands before the first typed word in it, at most, so the word shows.
const BEFORE_MARK: usize = 48;

/// `said` on one line, the typed words in it set in bold.
fn said_job(said: &str, marked: &[String]) -> LayoutJob {
    let said = said.split_whitespace().collect::<Vec<&str>>().join(" ");
    let marks = marks(&said, marked);
    let first = marks.first().map_or(0, |mark| mark.start);
    let from = said[..first]
        .char_indices()
        .rev()
        .take(BEFORE_MARK + 1)
        .last()
        .map_or(0, |(at, _)| at);
    let mut from = from;
    if from > 0 {
        from += said[from..first].find(' ').map_or(0, |space| space + 1);
    }
    let plain = TextRole::Small.format(theme::MUTED);
    let bold = egui::TextFormat {
        font_id: Face::BookBold.id(TextRole::Small.size()),
        color: theme::TEXT,
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    if from > 0 {
        job.append("… ", 0.0, plain.clone());
    }
    for mark in marks {
        job.append(&said[from..mark.start], 0.0, plain.clone());
        job.append(&said[mark.clone()], 0.0, bold.clone());
        from = mark.end;
    }
    job.append(&said[from..], 0.0, plain);
    job
}

fn more_row(ui: &mut Ui, sort: AnswerSort, count: usize, is_lit: bool) -> egui::Response {
    let response = row(ui, LINE, is_lit);
    let rect = response.rect;
    let all = format!(
        "All {} {}",
        words::thousands(count),
        sort.title().to_lowercase()
    );
    let caret = Rect::from_center_size(
        egui::pos2(rect.left() + 13.0, rect.center().y),
        Vec2::splat(14.0),
    );
    glyph::Mark::CaretDown
        .icon()
        .paint(ui.painter(), caret, theme::MUTED);
    ui.painter().text(
        egui::pos2(rect.left() + 35.0, rect.center().y),
        Align2::LEFT_CENTER,
        &all,
        TextRole::Body.font_id(),
        theme::TEXT,
    );
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, is_lit, &all));
    response
}

fn told_of(
    editor: &Editor,
    group: &SearchGroup,
    answer: &SearchAnswer,
    lit: bool,
    rect: Rect,
) -> ShownAnswer {
    let place = match &answer.leads {
        SearchLead::Page(page) => page.file().map(|file| PagePlace {
            file,
            pointer: String::new(),
        }),
        SearchLead::At(place) => Some(place.clone()),
        SearchLead::Field(field) => {
            let project = editor.project.as_ref();
            project.and_then(|project| field.place(project))
        }
        SearchLead::Command(_) => None,
    };
    ShownAnswer {
        group: group.sort.title(),
        name: answer.name.clone(),
        said: answer.said.clone(),
        detail: answer.detail.clone(),
        kind: answer.kind.clone(),
        place,
        lit,
        rect,
    }
}
