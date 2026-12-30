//! The text page: every message the engine says to a player, found by the words it is read as.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use engine::core::content::{Content, ContentFile, fields_file};
use engine::core::text::{LineText, SpanInk, StyledLine, TextPiece};
use engine::systems;
use engine::systems::dialogue::text::LineTakes;
use engine::systems::messages::{DeclaredMessage, Drawn, Messages, Phrase};
use serde_json::Value;
use ui::egui::{self, Rect, Sense, Ui, Vec2};
use ui::field::{Beside, FieldShown};
use ui::find::Sought;
use ui::glyph::{self, Mark};
use ui::ink::Ground;
use ui::{controls, face, field, input, sheet, theme, words};

use crate::app::Editor;
use crate::does::line::{self, LineBox, LineHolds, LineLook, LineNames};
use crate::forms::{self, FieldOf, FormCx};
use crate::mentions;
use crate::project::ContentEdit;
use crate::row_form;
use crate::schema::{self, SchemaShapes};
use crate::shown;

#[derive(Default)]
pub struct TextView {
    search: String,
    all: bool,
    /// The message open above the list, by where its text stands.
    open: Option<String>,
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
        let open = view.open.as_ref();
        known(editor.shapes)
            .iter()
            .any(|known| known.pointer == **landed)
            && open != Some(landed)
    }) {
        view.open = Some(landed);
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
        if let Some(open) = &self.open
            && let Some(known) = all.iter().find(|known| known.pointer == *open)
        {
            let held = value.pointer(open).and_then(Value::as_str);
            let held = held.unwrap_or_default();
            let (closed, reworded) = open_message(ui, cx, known, held, &self.samples);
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
            self.open = Some(known.pointer.clone());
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
        let sought = Sought::of(&wanted.search);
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
                    .any(|words| sought.near_in_text(words).is_some());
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

/// The message `known` as it is typed over: whether it was closed, and what it was made to say.
fn open_message(
    ui: &mut Ui,
    cx: &mut FormCx,
    known: &KnownMessage,
    held: &str,
    samples: &Samples,
) -> (bool, Option<String>) {
    let at = known.pointer.as_str();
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
        let read = reader.within(|| known.declared.read(&shown.typed));
        if cx.wrong_at(at).is_none()
            && let Err(why) = &read
        {
            field::refusal(ui, why);
        }
        if !takes.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(face::small_faint("It takes"));
                for (name, says) in &takes {
                    if controls::marked(ui, Mark::Plus, *name).clicked() {
                        written = line::filled_in(ui, cx, (at, &shown.typed), says);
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
        if let Some(written) = written {
            match reader.within(|| known.declared.read(&written)) {
                Ok(_) => said = Some(written),
                Err(why) => cx.state.refuse(at, written, why),
            }
        }
        if own(cx, at) {
            let beneath = cx.laid.as_ref().and_then(|laid| {
                let (said, whose) = laid.beneath(at)?;
                let whose = words::capitalised(whose);
                let said = mentions::shown(cx.project, said.as_str()?);
                Some(format!("{whose} says: {said}"))
            });
            ui.horizontal(|ui| {
                let back = controls::marked(ui, Mark::Undo, field::BACK_TO_INHERITED);
                mark = Some(back.rect);
                if back.clicked() {
                    cx.back_to_inherited(at);
                }
                if let Some(beneath) = beneath {
                    ui.label(face::small_faint(beneath));
                }
            });
        }
    });
    told(ui, cx, known, (framed.response.rect, mark), held);
    (closed, said)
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
