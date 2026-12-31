//! The text page: every message the engine says to a player, as the starter says it beside as the
//! game does, found by the words it is read as and worded where it stands.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use engine::core::content::{Content, ContentFile, fields_file};
use engine::core::text::{LineText, SpanInk, StyledLine, TextPiece};
use engine::systems;
use engine::systems::dialogue::text::LineTakes;
use engine::systems::messages::{DeclaredMessage, Drawn, Locale, Messages, Phrase};
use serde_json::Value;
use strum::VariantArray;
use ui::egui::{self, Rect, Sense, Ui, Vec2};
use ui::field::{Beside, FieldShown};
use ui::find::Sought;
use ui::glyph::Mark;
use ui::ink::Ground;
use ui::{controls, face, field, input, sheet, space, theme};

use crate::app::Editor;
use crate::does::line::{self, LineBox, LineHolds, LineLook, LineNames};
use crate::forms::{self, FieldOf, FormCx};
use crate::keymap::EditorKey;
use crate::project::ContentEdit;
use crate::row_form;
use crate::schema::{self, SchemaShapes};
use crate::shown;

#[derive(Default)]
pub struct TextView {
    search: String,
    shows: Shows,
    section: Option<&'static str>,
    open: Option<String>,
    open_height: f32,
    comes_to_open: bool,
    said: Option<(SaidFor, Arc<Vec<SaidMessage>>)>,
    samples: Samples,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
enum Shows {
    #[default]
    All,
    AsTheStarter,
    Reworded,
    Problems,
}

impl Shows {
    fn says(self) -> &'static str {
        match self {
            Shows::All => "All",
            Shows::AsTheStarter => "As the starter says",
            Shows::Reworded => "Reworded",
            Shows::Problems => "With problems",
        }
    }

    fn holds(self, message: &SaidMessage) -> bool {
        match self {
            Shows::All => true,
            Shows::AsTheStarter => message.starters.is_none(),
            Shows::Reworded => message.starters.is_some(),
            Shows::Problems => message.is_wrong,
        }
    }
}

/// What the arguments of the messages stand for as they are shown: a thing of the game, where the
/// argument is named after a kind.
#[derive(Default)]
struct Samples {
    /// What they were worked out from: the files as they were, and whether the game had loaded.
    of: Option<(u64, bool)>,
    named: HashMap<&'static str, String>,
    locale: Locale,
}

impl Samples {
    fn follow(&mut self, cx: &FormCx) {
        let of = Some((cx.files.revision(), cx.content.is_some()));
        if self.of == of {
            return;
        }
        self.of = of;
        self.named.clear();
        let Some(content) = &cx.content else {
            return;
        };
        self.locale = content.built::<Messages>().locale.clone();
        let known = known(cx.shapes).iter();
        for (argument, _) in known.flat_map(|known| &known.declared.takes) {
            if !self.named.contains_key(argument)
                && let Some(sample) = sample_of(content, argument)
            {
                self.named.insert(argument, sample);
            }
        }
    }

    fn read(&self, declared: &DeclaredMessage, source: &str) -> Result<Phrase, String> {
        let mut phrase = declared.read(source)?;
        phrase.localize(&self.locale);
        Ok(phrase)
    }

    fn forms(&self, declared: &DeclaredMessage, phrase: &Phrase) -> Vec<(String, LineText)> {
        declared.sample_forms(phrase, |argument| self.named.get(argument).cloned())
    }

    fn line(&self, declared: &DeclaredMessage, phrase: &Phrase) -> LineText {
        declared.sample(phrase, |argument| self.named.get(argument).cloned())
    }
}

/// The first thing of `content` of the kind an argument is named after: two of them where it is
/// named after several.
fn sample_of(content: &Content, argument: &str) -> Option<String> {
    let registry = systems::registry();
    let first = |table: &str| {
        let names = registry.shown_names(content, table)?.into_iter();
        names
            .map(|(_, name)| name)
            .find(|name| !name.trim().is_empty())
    };
    first(argument).or_else(|| Some(format!("2 {}", first(argument.strip_suffix('s')?)?)))
}

#[derive(Clone, PartialEq, Eq)]
struct SaidFor {
    revision: u64,
    loaded: bool,
}

/// A message of the catalog, and where its text stands in the file.
struct KnownMessage {
    pointer: String,
    section: &'static str,
    declared: DeclaredMessage,
    /// When it is said, as the code that says it tells it.
    about: String,
}

struct SaidMessage {
    read: String,
    starters: Option<String>,
    is_wrong: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextRow {
    Section(&'static str),
    Message(usize),
}

/// Every message of the catalog, worked out once from its shape among `shapes`.
fn known(shapes: &SchemaShapes) -> &'static [KnownMessage] {
    static KNOWN: OnceLock<Vec<KnownMessage>> = OnceLock::new();
    let root = shapes.shape_of(Messages::TABLE);
    KNOWN.get_or_init(|| {
        Messages::declared()
            .into_iter()
            .flat_map(|(section, messages)| {
                let of = schema::resolve(root, schema::property(root, section));
                messages.into_iter().map(move |declared| KnownMessage {
                    pointer: format!("/{section}/{}", declared.name),
                    section,
                    about: forms::explanation(root, schema::property(of, declared.name))
                        .unwrap_or_default()
                        .replace('`', ""),
                    declared,
                })
            })
            .collect()
    })
}

const ROW: f32 = 44.0;
const SECTION_LINE: f32 = 20.0;
const COLUMN_GAP: f32 = 16.0;

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::padded(ui, |ui| {
        shown::thing(ui.ctx(), |thing| {
            thing.path = key.to_owned();
            thing.kind = Messages::TABLE.to_owned();
        });
        page(editor, ui, key);
    });
}

fn page(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(value) = editor.fields_json(key) else {
        return;
    };
    let mut view = std::mem::take(&mut editor.views.text);
    let landed = editor.form.landing.place().and_then(|place| {
        let ours = place.file == fields_file(key);
        ours.then(|| place.pointer.clone())
    });
    if let Some(landed) = landed.filter(|landed| {
        let open = view.open.as_ref();
        known(editor.shapes)
            .iter()
            .any(|known| known.pointer == **landed)
            && open != Some(landed)
    }) {
        view.open = Some(landed);
        view.comes_to_open = true;
        view.shows = Shows::All;
        view.section = None;
        view.search.clear();
    }
    let changed = {
        let shapes = editor.shapes;
        let mut actions = Vec::new();
        let Editor { project, form, .. } = &mut *editor;
        let project = project.as_ref().expect("a project");
        let table = Messages::TABLE;
        let mut cx = FormCx::new(project, shapes.shape_of(table), shapes, form, &mut actions)
            .editing(table, Some(key))
            .page_of(key, ui.available_width());
        let changed = view.show(ui, &mut cx, &value);
        (changed, actions)
    };
    editor.views.text = view;
    let (changed, actions) = changed;
    if let Some((pointer, said)) = changed {
        let mut value = value;
        if let Some(held) = value.pointer_mut(&pointer) {
            *held = Value::String(said);
        }
        let name = pointer.rsplit('/').next().unwrap_or_default();
        let mut edit = ContentEdit::new(format!("Reword {}", schema::title(name)));
        if let Some(project) = &editor.project {
            edit.write_laid(project, key, &value);
        }
        editor.apply(edit);
    }
    for action in actions {
        row_form::act(editor, action, Messages::TABLE, key);
    }
}

impl TextView {
    /// The message reworded and what it says now, where one was.
    fn show(&mut self, ui: &mut Ui, cx: &mut FormCx, value: &Value) -> Option<(String, String)> {
        input::search(ui, &mut self.search, "Words as they read in the game", None);
        self.samples.follow(cx);
        let all = known(cx.shapes);
        let said = self.said(cx, value);
        self.narrowed(ui, all, &said);
        space::group(ui);
        let rows = self.rows(all, &said);
        if rows.is_empty() {
            ui.label(theme::muted(self.why_empty()));
        }
        head(ui);
        self.list(ui, cx, value, (all, &said, &rows))
    }

    fn narrowed(&mut self, ui: &mut Ui, all: &[KnownMessage], said: &[SaidMessage]) {
        ui.horizontal(|ui| {
            let count = |shows: Shows| said.iter().filter(|message| shows.holds(message)).count();
            let wrong = count(Shows::Problems);
            let shown: Vec<Shows> = (Shows::VARIANTS.iter().copied())
                .filter(|shows| *shows != Shows::Problems || wrong > 0 || self.shows == *shows)
                .collect();
            let title = |shows: Shows| format!("{} · {}", shows.says(), count(shows));
            field::kind_of(ui, "Which messages", &shown, title, &mut self.shows);
            let mut sections: Vec<Option<&'static str>> = vec![None];
            for known in all {
                if sections.last() != Some(&Some(known.section)) {
                    sections.push(Some(known.section));
                }
            }
            let title = |section: Option<&'static str>| match section {
                Some(section) => schema::title(section),
                None => "Everywhere".to_owned(),
            };
            field::kind_of(ui, "Said where", &sections, title, &mut self.section);
        });
    }

    fn why_empty(&self) -> &'static str {
        match self.shows {
            _ if !self.search.trim().is_empty() => "No message reads so.",
            Shows::Reworded => "This game says everything as the starter does.",
            Shows::AsTheStarter => "This game words everything itself.",
            Shows::Problems => "Nothing is wrong with any message.",
            Shows::All => "",
        }
    }

    /// The messages asked for in the order the game has them, each section under its name. The one
    /// worded now stays, though its new words are no longer what was asked for.
    fn rows(&self, all: &[KnownMessage], said: &[SaidMessage]) -> Vec<TextRow> {
        let searched = self.search.trim().to_lowercase();
        let sought = Sought::of(&searched);
        let finds = |known: &KnownMessage, message: &SaidMessage| {
            let starters = message.starters.as_deref().unwrap_or_default();
            [&message.read, starters, known.declared.name, &known.about]
                .iter()
                .any(|words| sought.near_in_text(words).is_some())
        };
        let mut rows = Vec::new();
        let mut section = None;
        for (index, (known, message)) in all.iter().zip(said).enumerate() {
            let is_open = self.open.as_deref() == Some(&known.pointer);
            let is_asked_for = self.section.is_none_or(|section| section == known.section)
                && self.shows.holds(message)
                && (searched.is_empty() || finds(known, message));
            if !is_open && !is_asked_for {
                continue;
            }
            if section != Some(known.section) {
                section = Some(known.section);
                rows.push(TextRow::Section(known.section));
            }
            rows.push(TextRow::Message(index));
        }
        rows
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        value: &Value,
        (all, said, rows): (&'static [KnownMessage], &[SaidMessage], &[TextRow]),
    ) -> Option<(String, String)> {
        let open = (rows.iter()).position(|row| match row {
            TextRow::Message(index) => self.open.as_deref() == Some(&all[*index].pointer),
            TextRow::Section(_) => false,
        });
        let open_height = self.open_height.max(ROW);
        let top_of = |row: usize| {
            let grown = open.is_some_and(|open| open < row);
            row as f32 * ROW + if grown { open_height - ROW } else { 0.0 }
        };
        let mut reworded = None;
        let mut opens = None;
        egui::ScrollArea::vertical()
            .id_salt("messages")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, seen| {
                ui.set_height(top_of(rows.len()));
                let (left, top) = (ui.max_rect().left(), ui.max_rect().top());
                let width = ui.available_width();
                let place = |row: usize, height: f32| {
                    let at = egui::pos2(left, top + top_of(row));
                    Rect::from_min_size(at, Vec2::new(width, height))
                };
                if self.comes_to_open
                    && let Some(open) = open
                {
                    ui.scroll_to_rect(place(open, open_height), None);
                }
                for (row, shown) in rows.iter().enumerate() {
                    let height = if open == Some(row) { open_height } else { ROW };
                    if top_of(row) + height < seen.min.y || top_of(row) > seen.max.y {
                        continue;
                    }
                    let rect = place(row, height);
                    let mut within = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    match *shown {
                        TextRow::Section(section) => {
                            within.add_space(ROW - SECTION_LINE);
                            space::starts(&within);
                            sheet::section(&mut within, &schema::title(section));
                        }
                        TextRow::Message(index) if open == Some(row) => {
                            let next = rows[row + 1..].iter().find_map(|row| match row {
                                TextRow::Message(index) => Some(&all[*index]),
                                TextRow::Section(_) => None,
                            });
                            let worded = Worded {
                                known: &all[index],
                                said: &said[index],
                                has_next: next.is_some(),
                                takes_keyboard: std::mem::take(&mut self.comes_to_open),
                            };
                            let done = worded.show(&mut within, cx, value, &self.samples);
                            let drawn = within.min_rect().height() + ui.spacing().item_spacing.y;
                            if drawn != self.open_height {
                                self.open_height = drawn;
                                ui.ctx().request_repaint();
                            }
                            reworded = done
                                .written
                                .map(|words| (all[index].pointer.clone(), words));
                            match done.goes {
                                Some(Goes::On) => opens = Some(next),
                                Some(Goes::Away) => opens = Some(None),
                                None => {}
                            }
                        }
                        TextRow::Message(index) => {
                            let known = &all[index];
                            if said[index].show(&mut within, cx, known, rect).clicked() {
                                opens = Some(Some(known));
                            }
                        }
                    }
                }
            });
        if let Some(opened) = opens {
            self.open = opened.map(|known| known.pointer.clone());
            self.comes_to_open = self.open.is_some();
        }
        reworded
    }

    fn said(&mut self, cx: &FormCx, value: &Value) -> Arc<Vec<SaidMessage>> {
        let wanted = SaidFor {
            revision: cx.files.revision(),
            loaded: cx.content.is_some(),
        };
        if let Some((of, said)) = &self.said
            && *of == wanted
        {
            return said.clone();
        }
        let read = |known: &KnownMessage, source: &str| {
            let phrase =
                (cx.project.reader()).within(|| self.samples.read(&known.declared, source));
            let read = phrase.as_ref().ok().map(|phrase| {
                let line = self.samples.line(&known.declared, phrase);
                said_plainly(&line, cx.content.as_ref())
            });
            let read = read.filter(|read| !read.trim().is_empty());
            (read.unwrap_or_else(|| source.to_owned()), phrase.is_err())
        };
        let said = known(cx.shapes).iter().map(|known| {
            let source = value.pointer(&known.pointer).and_then(Value::as_str);
            let (words, is_wrong) = read(known, source.unwrap_or_default());
            let beneath = (cx.laid.as_ref())
                .filter(|laid| laid.is_own(&known.pointer))
                .map(|laid| laid.beneath(&known.pointer));
            SaidMessage {
                read: words,
                starters: beneath.map(|beneath| {
                    let source = beneath.and_then(|(said, _)| said.as_str());
                    read(known, source.unwrap_or_default()).0
                }),
                is_wrong,
            }
        });
        let said = Arc::new(said.collect());
        self.said = Some((wanted, Arc::clone(&said)));
        said
    }
}

fn halves(rect: Rect) -> [Rect; 2] {
    let (left, right) = rect
        .shrink2(Vec2::new(8.0, 3.0))
        .split_left_right_at_fraction(0.5);
    let (mut left, mut right) = (left, right);
    left.max.x -= COLUMN_GAP / 2.0;
    right.min.x += COLUMN_GAP / 2.0;
    [left, right]
}

fn head(ui: &mut Ui) {
    let size = Vec2::new(ui.available_width(), face::TextRole::Small.size() + 10.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    for (half, says) in halves(rect)
        .into_iter()
        .zip(["The starter says", "This game says"])
    {
        let font = face::TextRole::Small.font_id();
        (ui.painter()).text(half.min, egui::Align2::LEFT_TOP, says, font, theme::MUTED);
    }
}

/// Whether the game says the message at `pointer` otherwise than the starter.
fn own(cx: &FormCx, pointer: &str) -> bool {
    let laid = cx.laid.as_ref();
    laid.is_some_and(|laid| laid.is_own(pointer))
}

impl SaidMessage {
    fn starters(&self) -> &str {
        self.starters.as_deref().unwrap_or(&self.read)
    }

    fn show(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        known: &KnownMessage,
        rect: Rect,
    ) -> egui::Response {
        let rect = rect.with_max_y(rect.max.y - ui.spacing().item_spacing.y);
        let response = ui.allocate_rect(rect, Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, self.read.as_str())
        });
        let painter = ui.painter_at(rect);
        let marks = controls::RowMarked {
            hovered: response.hovered(),
            focused: response.has_focus(),
            selected: false,
        };
        painter.add(controls::row_marks(rect, marks));
        let [starters, games] = halves(rect);
        let one_line = |text: &str, at: Rect, down: f32, role: face::TextRole, ink| {
            let line = text.replace('\n', " ");
            let mut job = egui::text::LayoutJob::simple_singleline(line, role.font_id(), ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(at.width());
            let galley = painter.layout_job(job);
            painter.galley(at.min + Vec2::new(0.0, down), galley, ink);
        };
        let body = face::TextRole::Body;
        one_line(self.starters(), starters, 0.0, body, theme::MUTED);
        let small = face::TextRole::Small;
        one_line(&known.about, starters, 19.0, small, theme::MUTED);
        if self.is_wrong {
            one_line(&self.read, games, 0.0, body, theme::DANGER);
        } else if self.starters.is_some() {
            one_line(&self.read, games, 0.0, body, theme::TEXT);
        }
        told(ui, cx, known, (rect, None), &self.read);
        response
    }
}

struct Worded<'a> {
    known: &'a KnownMessage,
    said: &'a SaidMessage,
    has_next: bool,
    takes_keyboard: bool,
}

struct WordedDone {
    written: Option<String>,
    goes: Option<Goes>,
}

enum Goes {
    On,
    Away,
}

impl Worded<'_> {
    fn show(self, ui: &mut Ui, cx: &mut FormCx, value: &Value, samples: &Samples) -> WordedDone {
        let known = self.known;
        let held = value.pointer(&known.pointer).and_then(Value::as_str);
        let held = held.unwrap_or_default();
        let mut done = WordedDone {
            written: None,
            goes: None,
        };
        let mut mark = None;
        let framed = sheet::note(ui, egui::Margin::symmetric(8, 8), |ui| {
            ui.set_min_width(ui.available_width());
            let width = (ui.available_width() - COLUMN_GAP) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                ui.vertical(|ui| {
                    ui.set_width(width);
                    self.starters_side(ui);
                });
                ui.vertical(|ui| {
                    ui.set_width(width);
                    mark = self.games_side(ui, cx, (held, samples), &mut done);
                });
            });
        });
        told(ui, cx, known, (framed.response.rect, mark), held);
        done
    }

    fn starters_side(&self, ui: &mut Ui) {
        ui.label(theme::muted(self.said.starters()));
        if !self.known.about.is_empty() {
            ui.label(face::small_faint(self.known.about.as_str()));
        }
        ui.label(face::small_faint(schema::title(self.known.declared.name)));
    }

    fn games_side(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        (held, samples): (&str, &Samples),
        done: &mut WordedDone,
    ) -> Option<Rect> {
        let known = self.known;
        let at = known.pointer.as_str();
        if self.takes_keyboard {
            ui.memory_mut(|memory| memory.request_focus(line::box_id(cx, at)));
        }
        let next = ui.input_mut(|input| EditorKey::NextMessage.consume(input));
        let leaves = ui.input(|input| EditorKey::Cancel.pressed(input));
        let takes = known.declared.takes.iter();
        let takes: Vec<(&'static str, String)> = takes
            .map(|(name, holds)| (*name, holds.said(name)))
            .collect();
        let line = LineBox {
            at,
            look: LineLook::Field,
            holds: match known.declared.drawn {
                Drawn::Line => LineHolds::of(Some(LineTakes::Styles)),
                Drawn::Plain => LineHolds::PLAIN,
            },
            names: LineNames::Given(&takes),
            keys: &[],
        };
        let shown = line.show(ui, cx, held);
        let mut written = shown.written;
        forms::error_line(ui, cx, at);
        let reader = cx.project.reader();
        let read = reader.within(|| samples.read(&known.declared, &shown.typed));
        if cx.wrong_at(at).is_none()
            && let Err(why) = &read
        {
            field::refusal(ui, why);
        }
        let goes_on = next && read.is_ok();
        if goes_on && shown.typed != held {
            written = Some(shown.typed.clone());
        }
        if !takes.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (name, says) in &takes {
                    if controls::marked(ui, Mark::Plus, *name).clicked() {
                        written = line::filled_in(ui, cx, (at, &shown.typed), says);
                    }
                }
            });
        }
        if let (Ok(phrase), Some(content)) = (&read, &cx.content) {
            as_read(ui, content, samples, (known, phrase));
        }
        if let Some(written) = written {
            match reader.within(|| known.declared.read(&written)) {
                Ok(_) => done.written = Some(written),
                Err(why) => cx.state.refuse(at, written, why),
            }
        }
        let mut mark = None;
        ui.horizontal(|ui| {
            let cap = EditorKey::NextMessage.cap();
            if controls::keyed(ui, "Next", Some(&cap), self.has_next).clicked() || goes_on {
                done.goes = Some(Goes::On);
            }
            if own(cx, at) {
                let back = controls::marked(ui, Mark::Undo, field::BACK_TO_INHERITED);
                mark = Some(back.rect);
                if back.clicked() {
                    cx.back_to_inherited(at);
                }
            }
        });
        if leaves && !shown.offering {
            done.goes = Some(Goes::Away);
        }
        mark
    }
}

fn as_read(
    ui: &mut Ui,
    content: &Content,
    samples: &Samples,
    (known, phrase): (&KnownMessage, &Phrase),
) {
    let forms = samples.forms(&known.declared, phrase);
    ui::form::divider(ui, "as a player reads it");
    if forms.is_empty() {
        let line = samples.line(&known.declared, phrase).styled(content);
        ui.label(read_as(&line));
        return;
    }
    egui::Grid::new(("forms", known.pointer.as_str()))
        .num_columns(2)
        .show(ui, |ui| {
            for (value, line) in forms {
                ui.label(face::small_faint(value));
                ui.label(read_as(&line.styled(content)));
                ui.end_row();
            }
        });
}

fn said_plainly(line: &LineText, content: Option<&Content>) -> String {
    content.map_or_else(String::new, |content| line.plain_words(content))
}

/// `line` in the inks it has on paper.
fn read_as(line: &StyledLine) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = face::TextRole::Line.font_id();
    for piece in &line.pieces {
        let TextPiece::Span(span) = piece else {
            continue;
        };
        let ink = match span.ink {
            Some(SpanInk::Prose(ink)) => ink.on(Ground::Paper),
            Some(SpanInk::Fixed(ink) | SpanInk::Legible(ink)) => ink,
            Some(SpanInk::Lit(_)) | None => theme::TEXT,
        };
        job.append(&span.text, 0.0, egui::TextFormat::simple(font.clone(), ink));
    }
    job
}

/// Tells the page and a probe of the message drawn in `rect`.
fn told(
    ui: &Ui,
    cx: &mut FormCx,
    known: &KnownMessage,
    (rect, mark): (Rect, Option<Rect>),
    said: &str,
) {
    let field = FieldOf {
        name: known.declared.name,
        schema: &Value::Null,
        required: true,
    };
    let held = Value::String(said.to_owned());
    let stands = forms::standing(cx, field, Some(&held), &known.pointer);
    let label = schema::title(known.declared.name);
    let beside = Beside {
        mark,
        ..Beside::default()
    };
    let told = (label.as_str(), &stands, known.pointer.as_str());
    forms::report(
        ui,
        cx,
        told,
        Some(said.to_owned()),
        &FieldShown {
            rect,
            boxed: rect,
            beside,
        },
    );
}
