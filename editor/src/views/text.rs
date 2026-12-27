//! The text page: every message the engine says to a player, found by the words it is read as.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use engine::core::content::{Content, ContentFile, fields_file};
use engine::core::text::{LineText, SpanInk, StyledLine, TextPiece};
use engine::systems;
use engine::systems::messages::{DeclaredMessage, Drawn, Messages, Phrase, tags};
use serde_json::Value;
use ui::egui::text::{CCursor, CCursorRange};
use ui::egui::{self, Id, Rect, Sense, Ui, Vec2};
use ui::field::{Beside, FieldShown};
use ui::glyph::{self, Mark};
use ui::ink::Ground;
use ui::{controls, face, field, input, sheet, theme, words};

use crate::app::Editor;
use crate::forms::{self, FieldOf, FormCx};
use crate::keymap::EditorKey;
use crate::mentions;
use crate::project::ContentEdit;
use crate::row_form;
use crate::schema::{self, SchemaShapes};
use crate::shown;

#[derive(Default)]
pub struct TextView {
    search: String,
    all: bool,
    open: Option<OpenMessage>,
    listed: Option<(ListedFor, Arc<Vec<ListedMessage>>)>,
    samples: Samples,
}

/// What the arguments of the messages stand for as they are shown: a thing of the game, where the
/// argument is named after a kind.
#[derive(Default)]
struct Samples {
    /// What they were worked out from: the files as they were, and whether the game had loaded.
    of: Option<(u64, bool)>,
    named: HashMap<&'static str, String>,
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
        let known = known(cx.shapes).iter();
        for (argument, _) in known.flat_map(|known| &known.declared.takes) {
            if !self.named.contains_key(argument)
                && let Some(sample) = sample_of(content, argument)
            {
                self.named.insert(argument, sample);
            }
        }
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

/// The message open above the list, and what is typed over it.
struct OpenMessage {
    pointer: String,
    typed: Option<TypedOver>,
    /// The letters selected in its box, from the first to past the last.
    selected: (usize, usize),
}

/// Words typed over a message and not taken yet, which stand while the game says what they were
/// typed over.
struct TypedOver {
    held: String,
    words: String,
}

/// What a list was worked out for.
#[derive(Clone, PartialEq, Eq)]
struct ListedFor {
    revision: u64,
    loaded: bool,
    search: String,
    all: bool,
}

/// A message of the catalog, and where its text stands in the file.
struct KnownMessage {
    pointer: String,
    section: &'static str,
    declared: DeclaredMessage,
    /// When it is said, as the code that says it tells it.
    about: String,
}

struct ListedMessage {
    /// Its place among those there are.
    index: usize,
    read: String,
    changed: bool,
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
        let open = view.open.as_ref().map(|open| &open.pointer);
        known(editor.shapes)
            .iter()
            .any(|known| known.pointer == **landed)
            && open != Some(landed)
    }) {
        view.open(&landed);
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
    fn open(&mut self, pointer: &str) {
        self.open = Some(OpenMessage {
            pointer: pointer.to_owned(),
            typed: None,
            selected: (0, 0),
        });
    }

    /// The message reworded and what it says now, where one was.
    fn show(&mut self, ui: &mut Ui, cx: &mut FormCx, value: &Value) -> Option<(String, String)> {
        input::search(ui, &mut self.search, "Words as they read in the game", None);
        let all = known(cx.shapes);
        let changed = all.iter().filter(|known| own(cx, &known.pointer)).count();
        ui.horizontal(|ui| {
            let title = |every| {
                if every {
                    format!("All {}", all.len())
                } else {
                    format!("Changed {changed}")
                }
            };
            field::kind_of(ui, "Which messages", &[false, true], title, &mut self.all);
        });
        ui.add_space(4.0);
        self.samples.follow(cx);
        let mut said = None;
        if let Some(open) = &mut self.open
            && let Some(known) = all.iter().find(|known| known.pointer == open.pointer)
        {
            let (closed, reworded) = open.show(ui, cx, known, value, &self.samples);
            said = reworded.map(|words| (known.pointer.clone(), words));
            if closed {
                self.open = None;
            }
            ui.add_space(6.0);
        }
        let listed = self.listed(cx, value);
        if listed.is_empty() {
            ui.label(theme::muted(if self.search.trim().is_empty() {
                "This game says everything as the starter does."
            } else {
                "No message reads so."
            }));
        }
        let mut pressed = None;
        egui::ScrollArea::vertical()
            .id_salt("messages")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, listed.len(), |ui, rows| {
                for message in &listed[rows] {
                    let known = &all[message.index];
                    if message.show(ui, cx, known).clicked() {
                        pressed = Some(known);
                    }
                }
            });
        if let Some(known) = pressed {
            self.open(&known.pointer);
        }
        said
    }

    /// The messages the search finds, changed ones first.
    fn listed(&mut self, cx: &FormCx, value: &Value) -> Arc<Vec<ListedMessage>> {
        let searched = self.search.trim().to_lowercase();
        let wanted = ListedFor {
            revision: cx.files.revision(),
            loaded: cx.content.is_some(),
            all: self.all || !searched.is_empty(),
            search: searched,
        };
        if let Some((known, listed)) = &self.listed
            && *known == wanted
        {
            return listed.clone();
        }
        let mut listed: Vec<ListedMessage> = known(cx.shapes)
            .iter()
            .enumerate()
            .filter_map(|(index, known)| {
                let changed = own(cx, &known.pointer);
                if !changed && !wanted.all {
                    return None;
                }
                let source = value.pointer(&known.pointer)?.as_str()?;
                let read = match cx.project.reader().within(|| known.declared.read(source)) {
                    Ok(phrase) => {
                        let line = self.samples.line(&known.declared, &phrase);
                        said_plainly(&line, cx.content.as_ref())
                    }
                    Err(_) => String::new(),
                };
                let read = if read.trim().is_empty() {
                    source.to_owned()
                } else {
                    read
                };
                let found = [read.as_str(), source, known.declared.name]
                    .iter()
                    .any(|words| words.to_lowercase().contains(&wanted.search));
                found.then_some(ListedMessage {
                    index,
                    read,
                    changed,
                })
            })
            .collect();
        listed.sort_by_key(|message| !message.changed);
        let listed = Arc::new(listed);
        self.listed = Some((wanted, listed.clone()));
        listed
    }
}

/// Whether the game says the message at `pointer` otherwise than the starter.
fn own(cx: &FormCx, pointer: &str) -> bool {
    let laid = cx.laid.as_ref();
    laid.is_some_and(|laid| laid.is_own(pointer))
}

impl ListedMessage {
    fn show(&self, ui: &mut Ui, cx: &mut FormCx, known: &KnownMessage) -> egui::Response {
        let size = Vec2::new(ui.available_width(), ROW - ui.spacing().item_spacing.y);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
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
        let ink = if self.changed {
            theme::TEXT
        } else {
            theme::MUTED
        };
        for (text, top, role, ink) in [
            (&self.read, 3.0, face::TextRole::Body, ink),
            (&known.about, 22.0, face::TextRole::Small, theme::MUTED),
        ] {
            let line = text.replace('\n', " ");
            let mut job = egui::text::LayoutJob::simple_singleline(line, role.font_id(), ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
            let galley = painter.layout_job(job);
            painter.galley(rect.min + Vec2::new(8.0, top), galley, ink);
        }
        told(ui, cx, known, (rect, None), &self.read);
        response
    }
}

impl OpenMessage {
    /// Whether it was closed, and what the message was made to say.
    fn show(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        known: &KnownMessage,
        value: &Value,
        samples: &Samples,
    ) -> (bool, Option<String>) {
        let held = value.pointer(&known.pointer).and_then(Value::as_str);
        let written = held.unwrap_or_default();
        let project = cx.project;
        let held = &*mentions::shown(project, written);
        let takes = known.declared.takes.iter();
        // An argument is no thing of the game, whatever one is called.
        let as_said: String = takes.map(|(name, _)| format!("{{{name}}}")).collect();
        let as_said = as_said + written;
        let standing = self.typed.take().filter(|typed| typed.held == held);
        let mut words = standing.map_or_else(|| held.to_owned(), |typed| typed.words);
        let mut closed = false;
        let mut said = None;
        let mut mark = None;
        let framed = sheet::note(ui, egui::Margin::same(12), |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::strong(schema::title(known.declared.name)));
                ui.label(face::small_faint(schema::title(known.section)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    closed = glyph::button(ui, Mark::Cross, 12.0, theme::MUTED, "Close").clicked();
                });
            });
            let id = Id::new(("message", &known.pointer));
            if known.declared.drawn == Drawn::Line {
                self.style_bar(ui, id, &mut words);
            }
            let edit = mentions::offering(ui, project, id, &mut words, |ui, words, holds| {
                let edit = egui::TextEdit::multiline(words)
                    .id(id)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .lock_focus(holds);
                let edit = input::ringed(ui, |ui| edit.show(ui), |shown| &shown.response.response);
                if let Some(range) = edit.state.cursor.char_range() {
                    let [from, to] = range.sorted_cursors().map(|cursor| cursor.index.0);
                    self.selected = (from, to);
                }
                edit.response.response
            });
            let typed = mentions::written(project, &words, &as_said);
            let read = project.reader().within(|| known.declared.read(&typed));
            if let Err(why) = &read {
                field::refusal(ui, why);
            }
            if !known.declared.takes.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(face::small_faint("It takes"));
                    for (name, _) in &known.declared.takes {
                        if controls::marked(ui, Mark::Plus, *name).clicked() {
                            let taken = format!("{{{name}}}");
                            self.put(ui, id, &mut words, (&taken, ""));
                        }
                    }
                });
            }
            if !known.about.is_empty() {
                ui.label(face::small_faint(format!(
                    "When it is said: {}",
                    known.about
                )));
            }
            ui::form::divider(ui, "as a player reads it");
            if let (Ok(phrase), Some(content)) = (&read, &cx.content) {
                let line = samples.line(&known.declared, phrase).styled(content);
                ui.label(read_as(&line));
            }
            let sends = edit.has_focus()
                && ui.input(|input| input.modifiers.command && input.key_pressed(egui::Key::Enter));
            if (edit.lost_focus() || sends) && read.is_ok() && words != held {
                let given_up = ui.input(|input| EditorKey::Cancel.pressed(input));
                if given_up {
                    words = held.to_owned();
                } else {
                    said = Some(typed.clone());
                }
            }
            if own(cx, &known.pointer) {
                let beneath = cx.laid.as_ref().and_then(|laid| {
                    let (said, whose) = laid.beneath(&known.pointer)?;
                    let whose = words::capitalised(whose);
                    let said = mentions::shown(project, said.as_str()?);
                    Some(format!("{whose} says: {said}"))
                });
                ui.horizontal(|ui| {
                    let back = controls::marked(ui, Mark::Undo, field::BACK_TO_INHERITED);
                    mark = Some(back.rect);
                    if back.clicked() {
                        cx.actions.push(forms::FormAction::BackToInherited {
                            pointer: known.pointer.clone(),
                        });
                    }
                    if let Some(beneath) = beneath {
                        ui.label(face::small_faint(beneath));
                    }
                });
            }
        });
        let rect = framed.response.rect;
        told(ui, cx, known, (rect, mark), held);
        self.typed = (words != held).then(|| TypedOver {
            held: held.to_owned(),
            words,
        });
        (closed, said)
    }

    /// The styles a line takes, each put round what is selected.
    fn style_bar(&mut self, ui: &mut Ui, id: Id, words: &mut String) {
        ui.horizontal_wrapped(|ui| {
            let (from, to) = self.selected;
            for (name, _) in tags::styles() {
                let button = controls::button_if(ui, from < to, name);
                if button
                    .on_disabled_hover_text("Select the words to style")
                    .clicked()
                {
                    let round = (&*format!("<{name}>"), &*format!("</{name}>"));
                    self.put(ui, id, words, round);
                }
            }
        });
    }

    /// Puts `before` and `after` round what is selected of `words`, in the place of it where there
    /// is no `after`, and the caret behind them.
    fn put(&mut self, ui: &Ui, id: Id, words: &mut String, (before, after): (&str, &str)) {
        let letters: Vec<char> = words.chars().collect();
        let to = self.selected.1.min(letters.len());
        let from = self.selected.0.min(to);
        let within: String = match after {
            "" => String::new(),
            _ => letters[from..to].iter().collect(),
        };
        let put = format!("{before}{within}{after}");
        let caret = from + put.chars().count();
        let around = |letters: &[char]| letters.iter().collect::<String>();
        *words = format!(
            "{}{put}{}",
            around(&letters[..from]),
            around(&letters[to..])
        );
        self.selected = (caret, caret);
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            let caret = CCursorRange::one(CCursor::new(caret));
            state.cursor.set_char_range(Some(caret));
            state.store(ui.ctx(), id);
        }
        ui.memory_mut(|memory| memory.request_focus(id));
    }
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
