//! The body of a node that says a line: the line, the answers to it, each with fields of its own,
//! and how it is delivered.

use engine::core::script::{ScriptNode, Vocabulary, WrittenNode};
use engine::systems::dialogue::steps::{DialogueStep, OfferedAnswer, says_its_lines};
use engine::{field, field_name};
use serde_json::Value;
use ui::diagram::DiagramRows;
use ui::egui::{self, Align, Id, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect, Ui, Vec2};
use ui::face::TextRole;
use ui::glyph::{self, Mark};
use ui::keys::{CapFace, KeyCap};
use ui::list_row::{self, ListRow, RowAct, RowMarks};
use ui::styled_text::{FieldKey, FieldKeyWhen};
use ui::{controls, face, ink, input, keys, paint, sheet, theme, words};

use super::super::line::{self, LineBox, LineHolds, LineLook, LineNames, LineShown};
use super::super::script::{node_at, node_of};
use super::super::wiring::Wiring;
use super::super::{row, runs_as};
use super::node::NodeSaid;
use crate::forms::{self, FormChange, FormCx, ListEdit, lists};
use crate::keymap::EditorKey;
use crate::schema;
use crate::shown::{self, ShownList, ShownListRow};

/// What the node at `node`, which says a line, asks of the script around it.
pub(super) struct NodeAsk {
    pub node: String,
    pub asks: TalkAsk,
}

pub(super) enum TalkAsk {
    /// To go on in a new node after it.
    SayMore,
    /// To have the keyboard itself, being left.
    TakeKeys,
    /// To lead by its first answer where it led by its line.
    LeadByAnswer,
    /// To lead by its line to where its last answer led.
    LeadByLine(String),
    /// To have the keys named that work where the keyboard is in it, each with what it does.
    NameKeys(Vec<(KeyCap, &'static str)>),
}

const TEXT: &str = field!(DialogueStep, text);
const SPEAKER: &str = field!(DialogueStep, by);
const ANSWERS: &str = field!(DialogueStep, answers);
const LABEL: &str = field!(OfferedAnswer, label);
const REQUIRES: &str = field!(OfferedAnswer, requires);
const REVEAL: &str = field!(OfferedAnswer, reveal);
const LEADS_TO: &str = field!(OfferedAnswer, to);
/// Where the page keeps whether the fields of how a line is delivered show.
const DELIVERY: &str = "/delivery";

const UP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::ArrowUp);
const DOWN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::ArrowDown);
const BACKSPACE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Backspace);

/// Draws the node `said`, whose body `body`, at `at` of its page, has the shape `shape`, each answer
/// on a row of its own in `rows`.
pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    said: &NodeSaid,
    (shape, body, at): (&Value, &mut Value, &str),
    rows: &mut DiagramRows<String>,
    asks: &mut Vec<NodeAsk>,
) -> FormChange {
    let owner = node_of(at).and_then(|(thing, _)| runs_as(cx, thing));
    let speaker = body.pointer(SPEAKER).unwrap_or(&Value::Null);
    let mut talk = Talk {
        at,
        shape: schema::non_null(cx.root, shape),
        answered: owner.is_none_or(|kind| !Vocabulary::get().spec(kind).remarks),
        unsaid: speaker.is_null() && owner.is_some_and(|kind| !says_its_lines(kind)),
        list: Id::new(("answers", cx.folds_at(at))),
        changed: FormChange::default(),
        asks: Vec::new(),
        told: Vec::new(),
        hints: Vec::new(),
    };
    let mut answers = match body.pointer_mut(ANSWERS).map(Value::take) {
        Some(Value::Array(answers)) => answers,
        _ => Vec::new(),
    };
    let adds = talk.line(ui, cx, body, answers.len());
    let edit = talk.answers(ui, cx, &mut answers, rows).or(adds);
    let adds = talk.foot(ui, cx, body, answers.len());
    if let Some(edit) = edit.or(adds) {
        talk.edit(ui, cx, &mut answers, edit);
    }
    let answers = Some(answers).filter(|answers| !answers.is_empty());
    forms::put_at(body, ANSWERS, answers.map(Value::Array));
    if !talk.hints.is_empty() && cx.wrong_under(at, |_| false).is_none() {
        talk.asks.push(TalkAsk::NameKeys(talk.hints));
    }
    asks.extend(talk.asks.into_iter().map(|asks| NodeAsk {
        node: said.key.clone(),
        asks,
    }));
    talk.changed
}

/// Draws the name of the node at `key` of `thing`, which stands at `path` of the page, typed where
/// it stands. One without a name offers it while it is `picked`, and one that was given a name has
/// the keyboard again.
pub(super) fn name(
    ui: &mut Ui,
    cx: &mut FormCx,
    (thing, path, key): (&mut Value, &str, &str),
    picked: bool,
    asks: &mut Vec<NodeAsk>,
) -> FormChange {
    let in_thing = format!("{}{}", node_at("", key), field!(ScriptNode, name));
    let at = format!("{path}{in_thing}");
    let id = name_id(cx, path, key);
    let named = thing.pointer(&in_thing).and_then(Value::as_str);
    let named = named.unwrap_or_default().to_owned();
    let had_keys = ui.memory(|memory| memory.has_focus(id));
    if named.is_empty() && !picked && !had_keys {
        return FormChange::default();
    }
    let typed = forms::boxed(ui, cx, id.with("draft"), &named, &at, |ui, draft| {
        let font = face::Face::BookBold.id(TextRole::Body.size());
        let shows = if draft.is_empty() { NAME } else { &**draft };
        let wide = paint::text_size(ui.ctx(), shows, font.clone()).x + CARET;
        let edit = egui::TextEdit::singleline(draft)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(Margin::ZERO)
            .font(font)
            .text_color(ink::INK)
            .hint_text(theme::muted(NAME))
            .desired_width(wide.min(ui.max_rect().width()));
        ui.add(edit)
    });
    let left = had_keys && !ui.memory(|memory| memory.has_focus(id));
    if left && ui.input(|input| EditorKey::Confirm.pressed(input)) {
        asks.push(NodeAsk {
            node: key.to_owned(),
            asks: TalkAsk::TakeKeys,
        });
    }
    let Some(typed) = typed else {
        return FormChange::default();
    };
    cx.state.accept(&at);
    let typed = Some(typed.trim().to_owned()).filter(|typed| !typed.is_empty());
    forms::put_at(thing, &in_thing, typed.map(Value::String));
    FormChange::at(&at)
}

/// What the box of the name of the node at `key` goes by.
pub(super) fn name_id(cx: &FormCx, path: &str, key: &str) -> Id {
    Id::new(("node name", cx.folds_at(&node_at(path, key))))
}

pub(super) const NAME: &str = "Name";
const CARET: f32 = 4.0;

/// Has the script lead on as the answers of its node at `key` do now, as it `asks`.
pub(super) fn lead(script: &mut Wiring, key: &str, asks: &TalkAsk) {
    let by_line = engine::core::script::dot_at(engine::core::script::NEXT);
    let by_answer = format!("/{}{ANSWERS}/0{LEADS_TO}", row::SAYS);
    match asks {
        TalkAsk::LeadByAnswer => {
            if let Some(led) = leads_to(script, key) {
                script.wire(key, &by_line, None);
                script.wire(key, &by_answer, Some(&led));
            }
        }
        TalkAsk::LeadByLine(led) => script.wire(key, &by_line, Some(led)),
        TalkAsk::SayMore | TalkAsk::TakeKeys | TalkAsk::NameKeys(_) => {}
    }
}

/// The node that the one at `key` of `script` goes on to.
pub(super) fn leads_to(script: &Wiring, key: &str) -> Option<String> {
    let mut nodes = engine::core::script::written_nodes(script.written());
    let (_, node): (_, WrittenNode) = nodes.find(|(at, _)| *at == key)?;
    node.to(engine::core::script::NEXT).map(str::to_owned)
}

/// The node as it is drawn.
struct Talk<'a> {
    at: &'a str,
    shape: &'a Value,
    /// Whether the player can answer what it says, which they can't what is said in passing.
    answered: bool,
    /// Whether nobody says it yet, whose script it is in saying nothing by itself.
    unsaid: bool,
    /// What its rows go by.
    list: Id,
    changed: FormChange,
    asks: Vec<TalkAsk>,
    /// Its rows, for a probe.
    told: Vec<ShownListRow>,
    /// The keys that work where the keyboard is, and what each does.
    hints: Vec<(KeyCap, &'static str)>,
}

/// An edit of the answers, and where the keyboard goes with it.
struct AnswerEdit {
    edit: ListEdit,
    then: KeysGo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeysGo {
    /// To the words of the answer the edit is about, or of the line where none is left.
    Words,
    /// To the words before it.
    WordsBefore,
    /// To its row.
    Row,
    /// Nowhere else than they are.
    Stay,
}

impl Talk<'_> {
    /// The box of the line, and what is done to its `count` answers from it.
    fn line(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        body: &mut Value,
        count: usize,
    ) -> Option<AnswerEdit> {
        let at = format!("{}{TEXT}", self.at);
        let shape = schema::property(self.shape, field_name!(DialogueStep, text));
        let text = body.pointer(TEXT).cloned().unwrap_or(Value::Null);
        if !text.is_null() && !text.is_string() {
            let mut text = text;
            self.changed |= forms::node_value(ui, cx, shape, &mut text, &at);
            forms::put_at(body, TEXT, Some(text));
            return None;
        }
        let answered = count > 0;
        let hint = schema::blank_words(cx.root, shape).filter(|_| answered);
        cx.says_while_empty(Some(hint.unwrap_or("Line").to_owned()));
        let mut own = vec![always(EditorKey::Confirm)];
        if self.answered {
            own.push(always(EditorKey::AddAnswer));
        }
        if answered {
            own.push(FieldKey {
                key: DOWN,
                when: FieldKeyWhen::LastRow,
            });
        }
        let line = LineBox {
            at: &at,
            look: LineLook::Said,
            holds: LineHolds::of(None),
            names: LineNames::Here,
            keys: &own,
        };
        let shown = line.show(ui, cx, text.as_str().unwrap_or_default());
        forms::error_line(ui, cx, &at);
        if let Some(written) = &shown.written {
            let written = Some(written.clone()).filter(|written| !written.is_empty());
            forms::put_at(body, TEXT, written.map(Value::String));
            self.changed |= FormChange::at(&at);
        }
        self.hint_line(&shown, answered);
        let pressed = shown.pressed?;
        if is(pressed, EditorKey::AddAnswer) {
            return Some(AnswerEdit::add(count));
        }
        if answered {
            self.to_words(ui, cx, Some(0));
        } else if shown.typed.trim().is_empty() {
            self.asks.push(TalkAsk::TakeKeys);
        } else {
            self.asks.push(TalkAsk::SayMore);
        }
        None
    }

    fn hint_line(&mut self, shown: &LineShown, answered: bool) {
        if !shown.response.has_focus() || shown.offering {
            return;
        }
        if shown.marked {
            self.hint("Alt ↓", "their styles");
        }
        if answered {
            self.hint(&EditorKey::Confirm.name(), "the answers");
        } else if !shown.typed.trim().is_empty() {
            self.hint(&EditorKey::Confirm.name(), "the next line, in a new node");
        }
        self.hint("{", "a name, a key, a pause or a thing");
        if self.answered {
            self.hint(&EditorKey::AddAnswer.name(), "an answer");
        }
        if !answered {
            self.hint(&with_command("/"), "another node");
        }
    }

    fn hint(&mut self, keys: &str, does: &'static str) {
        self.hints.push((caps(keys), does));
    }

    /// A row for each of `answers`, and what is done to them.
    fn answers(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        answers: &mut [Value],
        rows: &mut DiagramRows<String>,
    ) -> Option<AnswerEdit> {
        if answers.is_empty() {
            return None;
        }
        sheet::section(ui, "Answers");
        let count = answers.len();
        let mut edit = None;
        let mut drawn = Vec::new();
        let mut told = Vec::new();
        let mut has_keys = false;
        for (index, answer) in answers.iter_mut().enumerate() {
            let shown = self.answer(ui, cx, answer, (index, count));
            rows.beside(
                format!("/{}{ANSWERS}/{index}{LEADS_TO}", row::SAYS),
                shown.rect,
            );
            drawn.push((index, shown.rect));
            if shown::probed(ui.ctx()) {
                let pointer = self.answer_at(index);
                let label = answer.pointer(LABEL).and_then(Value::as_str);
                told.push(ShownListRow {
                    said: line::plainly(cx.project, label.unwrap_or_default()),
                    rect: shown.rect,
                    open: Some(cx.entry_open(&pointer)),
                    marked: list_row::marked(ui, self.list) == Some(index),
                    marks: shown.marks,
                    pointer,
                });
            }
            has_keys |= shown.has_keys;
            edit = edit.or(shown.edit);
        }
        self.told = told;
        // A row left behind is one of the rows again.
        if !has_keys && list_row::marked(ui, self.list).is_some() {
            list_row::mark(ui, self.list, None);
        }
        let dropped = controls::dropped_row(ui, self.list, &drawn);
        edit.or(dropped.map(|(from, to)| AnswerEdit {
            edit: ListEdit::Move(from, to.min(count - 1)),
            then: KeysGo::Row,
        }))
    }

    fn answer(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        answer: &mut Value,
        (index, count): (usize, usize),
    ) -> AnswerShown {
        let path = self.answer_at(index);
        let at = format!("{path}{LABEL}");
        let open = cx.entry_open(&path);
        let mut own = vec![
            always(EditorKey::Confirm),
            always(EditorKey::AnswerFields),
            FieldKey {
                key: BACKSPACE,
                when: FieldKeyWhen::Empty,
            },
            FieldKey {
                key: UP,
                when: FieldKeyWhen::FirstRow,
            },
        ];
        if index + 1 < count {
            own.push(FieldKey {
                key: DOWN,
                when: FieldKeyWhen::LastRow,
            });
        }
        let moves = EditorKey::Reorder.chords().into_iter();
        own.extend(moves.map(|key| FieldKey {
            key,
            when: FieldKeyWhen::NothingMarked,
        }));
        let source = answer.pointer(LABEL).and_then(Value::as_str);
        let source = source.unwrap_or_default().to_owned();
        let row = ListRow {
            list: self.list,
            index,
            name: &format!("answer {}", index + 1),
            ordered: true,
            copies: false,
            kept: None,
        };
        let mut line = None;
        let mut turns = false;
        let shown = row.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                let says = holds_of(answer);
                let says = says.into_iter();
                let says: Vec<_> = says
                    .map(|(word, ink)| face::small(word).color(ink))
                    .collect();
                let wide = |says: &egui::RichText| {
                    let font = TextRole::Small.font_id();
                    paint::text_size(ui.ctx(), says.text(), font).x + GAP
                };
                let ends: f32 = says.iter().map(wide).sum();
                let room = (ui.available_width() - ends - CHEVRON - GAP).max(LEAST_WORDS);
                cx.says_while_empty(Some("Answer".to_owned()));
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    let words = LineBox {
                        at: &at,
                        look: LineLook::OnRow,
                        holds: LineHolds::of(None),
                        names: LineNames::Here,
                        keys: &own,
                    };
                    line = Some(words.show(ui, cx, &source));
                });
                turns = chevron(ui, open, &format!("Fields of answer {}", index + 1));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for says in says.into_iter().rev() {
                        ui.add(egui::Label::new(says).selectable(false));
                    }
                });
            });
        });
        let line = line.expect("a row draws what it holds");
        forms::error_line(ui, cx, &at);
        if let Some(written) = &line.written {
            forms::put_at(answer, LABEL, Some(Value::from(written.as_str())));
            self.changed |= FormChange::at(&at);
        }
        let typing = line.response.has_focus();
        if typing {
            controls::focus_ring(ui.painter(), shown.rect, controls::RADIUS);
        }
        let mut edit = match shown.act {
            Some(RowAct::Remove) => Some(AnswerEdit {
                edit: ListEdit::Remove(index),
                then: KeysGo::Stay,
            }),
            Some(RowAct::Copy) | None => None,
        };
        if shown.keys {
            turns |= ui.input_mut(|input| EditorKey::AnswerFields.consume(input));
            edit = edit.or_else(|| {
                let edit = lists::row_keys(ui, self.list, index, count)
                    .filter(|edit| self.answered || !matches!(edit, ListEdit::Below(_)))?;
                let then = match edit {
                    ListEdit::Below(_) => KeysGo::Words,
                    _ => KeysGo::Row,
                };
                Some(AnswerEdit { edit, then })
            });
        }
        if let Some(pressed) = line.pressed {
            if is(pressed, EditorKey::AnswerFields) {
                turns = true;
            } else {
                edit = self.pressed(ui, cx, (pressed, &line), (index, count));
            }
        }
        self.hint_answer(&line, shown.keys, (count, open));
        let mut within = false;
        if open {
            within = self.fields(ui, cx, answer, index, &mut turns);
        }
        if turns {
            cx.turn_card(&path, open);
            if open {
                if within || line.pressed.is_some() {
                    self.to_words(ui, cx, Some(index));
                }
            } else {
                cx.waits_at(&format!("{path}{REQUIRES}"));
            }
        }
        AnswerShown {
            rect: shown.rect,
            marks: shown.marks,
            edit,
            has_keys: typing || shown.keys || within,
        }
    }

    /// What `pressed`, a key of the row's while its words are typed, does to the answers.
    fn pressed(
        &mut self,
        ui: &Ui,
        cx: &FormCx,
        (pressed, line): (KeyboardShortcut, &LineShown),
        (index, count): (usize, usize),
    ) -> Option<AnswerEdit> {
        let edited = |edit, then| Some(AnswerEdit { edit, then });
        let [up, down] = EditorKey::Reorder.chords()[..] else {
            return None;
        };
        match pressed {
            UP => self.to_words(ui, cx, index.checked_sub(1)),
            DOWN => self.to_words(ui, cx, Some(index + 1)),
            BACKSPACE => return edited(ListEdit::Remove(index), KeysGo::WordsBefore),
            key if key == up || key == down => {
                let to = if key == up {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(count - 1)
                };
                if to != index {
                    return edited(ListEdit::Move(index, to), KeysGo::Words);
                }
                self.to_words(ui, cx, Some(index));
            }
            _ if line.typed.trim().is_empty() || !self.answered => {
                self.asks.push(TalkAsk::TakeKeys)
            }
            _ => return edited(ListEdit::Below(index), KeysGo::Words),
        }
        None
    }

    fn hint_answer(&mut self, line: &LineShown, row: bool, (count, open): (usize, bool)) {
        let typing = line.response.has_focus();
        if !(typing || row) || line.offering {
            return;
        }
        if line.marked {
            self.hint("Alt ↓", "their styles");
        }
        let empty = line.typed.trim().is_empty();
        if self.answered && (row || !empty) {
            self.hint(&EditorKey::Confirm.name(), "next answer");
        }
        if count > 1 && !line.marked {
            self.hint(&EditorKey::Reorder.name(), "move it");
        }
        let turns = if open {
            "close its fields"
        } else {
            "its condition"
        };
        self.hint(&EditorKey::AnswerFields.name(), turns);
        if typing {
            self.hint(&with_command("→"), "what it leads to");
        }
        if row {
            self.hint(&EditorKey::Delete.name(), "remove it");
        } else if line.typed.is_empty() {
            self.hint("Backspace", "remove it");
        }
    }

    /// The fields of `answer`, set in under its row: whether one of them had the keyboard. The key
    /// that opens them closes them from within, which `turns` them.
    fn fields(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        answer: &mut Value,
        index: usize,
        turns: &mut bool,
    ) -> bool {
        let path = self.answer_at(index);
        let room = self.list.with(index).with("fields");
        let was: Option<Rect> = ui.data(|data| data.get_temp(room));
        let focused = keys::focused(ui.ctx());
        let within = was.zip(focused).is_some_and(|(was, focused)| {
            focused.layer_id == ui.layer_id() && was.contains_rect(focused.rect)
        });
        *turns |= within && ui.input_mut(|input| EditorKey::AnswerFields.consume(input));
        let confirmed = within && ui.input(|input| EditorKey::Confirm.pressed(input));
        let listed = schema::property(self.shape, field_name!(DialogueStep, answers));
        let shape = schema::item_of(cx.root, listed).unwrap_or(&Value::Null);
        let shape = schema::non_null(cx.root, shape);
        let inset = Margin {
            left: INSET,
            right: 0,
            top: 2,
            bottom: 4,
        };
        let drawn = egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            let requires = field_name!(OfferedAnswer, requires);
            let field = schema::property(shape, requires);
            let at = format!("{path}{REQUIRES}");
            labelled(ui, &schema::label(requires, field), |ui| {
                let mut held = answer.pointer(REQUIRES).cloned().unwrap_or(Value::Null);
                let blank = schema::blank_words(cx.root, field);
                cx.says_while_empty(blank.map(str::to_owned));
                let changed = forms::node_value(ui, cx, field, &mut held, &at);
                if changed.is_some() {
                    let held = Some(held).filter(|held| !held.is_null());
                    forms::put_at(answer, REQUIRES, held);
                    self.changed |= changed;
                }
            });
            let reveal = field_name!(OfferedAnswer, reveal);
            let field = schema::property(shape, reveal);
            labelled(ui, &schema::label(reveal, field), |ui| {
                if tells(ui, cx, (field, answer), &path) {
                    self.changed |= FormChange::at(&format!("{path}{REVEAL}"));
                }
            });
        });
        ui.data_mut(|data| data.insert_temp(room, drawn.response.rect));
        let left = ui.memory(|memory| memory.focused().is_none());
        let refused = cx.wrong_at(&format!("{path}{REQUIRES}")).is_some();
        if confirmed && left && !refused {
            self.to_words(ui, cx, Some(index));
        }
        within
    }

    /// What ends the node: the button that adds an answer, and how its line is delivered.
    fn foot(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        body: &mut Value,
        count: usize,
    ) -> Option<AnswerEdit> {
        let path = format!("{}{DELIVERY}", self.at);
        if self.unsaid && !cx.entry_open(&path) {
            cx.turn_card(&path, false);
        }
        let open = cx.entry_open(&path);
        let mut elsewhere = row::SAID_IN_NODE.to_vec();
        if !self.answered {
            elsewhere.push(field_name!(DialogueStep, id));
        }
        let set: Vec<String> = (schema::properties(self.shape).into_iter())
            .filter(|(name, _)| !elsewhere.contains(&name.as_str()))
            .filter_map(|(name, field)| {
                let held = body.get(name).filter(|held| !held.is_null())?;
                Some(forms::said_in(cx.project, cx.root, field, held))
            })
            .collect();
        let says = body.pointer(TEXT).is_some_and(|text| !text.is_null());
        let mut adds = false;
        let mut turns = false;
        ui.horizontal(|ui| {
            let adder = (self.answered).then(|| list_row::adder(ui, true, "Answer"));
            adds = adder.as_ref().is_some_and(|adder| adder.clicked());
            shown::list(
                ui.ctx(),
                ShownList {
                    pointer: format!("{}{ANSWERS}", self.at),
                    heading: "Answers".to_owned(),
                    rows: std::mem::take(&mut self.told),
                    add: adder.map(|adder| adder.rect),
                },
            );
            if self.unsaid || !says && set.is_empty() && count > 0 {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                turns = chevron(ui, open, "How the line is delivered");
                let says = if set.is_empty() || open {
                    "Delivery".to_owned()
                } else {
                    words::clip(&set.join(" · "), DELIVERY_SAYS)
                };
                let says = egui::Label::new(face::small_faint(says)).selectable(false);
                turns |= ui.add(says.sense(egui::Sense::click())).clicked();
            });
        });
        if turns {
            cx.turn_card(&path, open);
        }
        if open {
            self.changed |= forms::node_fields(ui, cx, self.shape, body, self.at, &elsewhere);
        }
        adds.then(|| AnswerEdit::add(count))
    }

    /// Makes `edit` of `answers` and gives the keyboard to where it goes.
    fn edit(&mut self, ui: &Ui, cx: &FormCx, answers: &mut Vec<Value>, edit: AnswerEdit) {
        let AnswerEdit { edit, then } = edit;
        let was = answers.len();
        let caret = match edit {
            ListEdit::Move(from, _) => input::caret(ui.ctx(), self.words_id(cx, from)),
            _ => None,
        };
        let gone = match edit {
            ListEdit::Remove(index) => {
                let led = answers[index].pointer(LEADS_TO).and_then(Value::as_str);
                Some((index, led.map(str::to_owned)))
            }
            _ => None,
        };
        let listed = schema::property(self.shape, field_name!(DialogueStep, answers));
        let shape = schema::item_of(cx.root, listed).unwrap_or(&Value::Null);
        let fresh = schema::template(cx.root, shape, cx.nearby());
        let stands = match edit {
            ListEdit::Below(_) if was == 0 => {
                answers.push(fresh);
                Some(0)
            }
            edit => edit.make(answers, |_| Some(fresh)),
        };
        self.changed |= FormChange::at(&format!("{}{ANSWERS}", self.at));
        match (then, stands) {
            (KeysGo::Stay, _) => {}
            (KeysGo::Row, Some(index)) => list_row::focus(ui, self.list, index),
            (KeysGo::WordsBefore, _) => {
                let before = gone.as_ref().and_then(|(index, _)| index.checked_sub(1));
                self.to_words(ui, cx, before);
            }
            (KeysGo::Row | KeysGo::Words, index) => self.to_words(ui, cx, index),
        }
        if let (Some(caret), Some(index)) = (caret, stands) {
            input::caret_to(ui.ctx(), self.words_id(cx, index), caret);
        }
        if was == 0 {
            self.asks.push(TalkAsk::LeadByAnswer);
        } else if let Some((_, Some(led))) = gone.filter(|_| answers.is_empty()) {
            self.asks.push(TalkAsk::LeadByLine(led));
        }
    }

    fn answer_at(&self, index: usize) -> String {
        format!("{}{ANSWERS}/{index}", self.at)
    }

    fn words_id(&self, cx: &FormCx, index: usize) -> Id {
        line::box_id(cx, &format!("{}{LABEL}", self.answer_at(index)))
    }

    /// Gives the keyboard to the words of the answer at `index`, or to the line.
    fn to_words(&self, ui: &Ui, cx: &FormCx, index: Option<usize>) {
        let id = match index {
            Some(index) => self.words_id(cx, index),
            None => line::box_id(cx, &format!("{}{TEXT}", self.at)),
        };
        ui.memory_mut(|memory| memory.request_focus(id));
    }
}

impl AnswerEdit {
    /// Adds an answer after the `count` there are.
    fn add(count: usize) -> AnswerEdit {
        AnswerEdit {
            edit: ListEdit::Below(count.saturating_sub(1)),
            then: KeysGo::Words,
        }
    }
}

struct AnswerShown {
    rect: Rect,
    marks: RowMarks,
    edit: Option<AnswerEdit>,
    /// Whether the keyboard is on the row or in what it holds.
    has_keys: bool,
}

const GAP: f32 = 6.0;
const CHEVRON: f32 = 16.0;
const LEAST_WORDS: f32 = 60.0;
const INSET: i8 = 26;
const LABELS: f32 = 84.0;
const DELIVERY_SAYS: usize = 34;

/// What the row of `answer` says it holds, each in an ink of its own.
fn holds_of(answer: &Value) -> Vec<(&'static str, egui::Color32)> {
    let conditional = answer.pointer(REQUIRES).is_some_and(|held| !held.is_null());
    let tells = answer.pointer(REVEAL).and_then(Value::as_array);
    let tells = tells.is_some_and(|tells| !tells.is_empty());
    let says = [
        (conditional, "Conditional", ink::OCHRE),
        (tells, "Tells", ink::VERDIGRIS),
    ];
    let held = says.into_iter().filter(|(held, ..)| *held);
    held.map(|(_, word, ink)| (word, ink)).collect()
}

/// The choice of what `answer`, at `path`, tells the player before it is picked, of what `field`
/// lists: whether it changed.
fn tells(ui: &mut Ui, cx: &FormCx, (field, answer): (&Value, &mut Value), path: &str) -> bool {
    let kind = schema::item_of(cx.root, field).unwrap_or(&Value::Null);
    let all = schema::words_of(cx.root, kind);
    let told = answer.pointer(REVEAL).and_then(Value::as_array);
    let told: Vec<&str> = told
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut told: Vec<String> = told.into_iter().map(str::to_owned).collect();
    let called = |word: &str| schema::called(cx.root, kind, word).to_lowercase();
    let says: Vec<String> = told.iter().map(|word| called(word)).collect();
    let says = if says.is_empty() {
        schema::blank_words(cx.root, field)
            .unwrap_or_default()
            .to_owned()
    } else {
        words::join_and(&says)
    };
    let mut changed = false;
    controls::combo(Id::new(path).with("tells"))
        .named(schema::label(field_name!(OfferedAnswer, reveal), field))
        .selected_text(says)
        .width(TELLS)
        .stays_open()
        .show_ui(ui, |ui| {
            for word in &all {
                let mut on = told.contains(word);
                if controls::check(ui, &mut on, called(word)).changed() {
                    if on {
                        told.push(word.clone());
                    } else {
                        told.retain(|other| other != word);
                    }
                    changed = true;
                }
            }
        });
    if changed {
        let told = all.into_iter().filter(|word| told.contains(word));
        let told: Vec<Value> = told.map(Value::String).collect();
        let told = Some(told).filter(|told| !told.is_empty());
        forms::put_at(answer, REVEAL, told.map(Value::Array));
    }
    changed
}

const TELLS: f32 = 120.0;

fn labelled(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let room = Vec2::new(LABELS, controls::CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(room, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(LABELS);
            ui.add(egui::Label::new(face::body(label)).selectable(false));
        });
        ui.vertical(add);
    });
}

/// The mark that opens or closes fields, being `open` or not: whether it was pressed.
fn chevron(ui: &mut Ui, open: bool, label: &str) -> bool {
    let mark = if open {
        Mark::CaretDown
    } else {
        Mark::CaretRight
    };
    glyph::button(ui, mark, CHEVRON, ink::INK3, label).clicked()
}

fn always(key: EditorKey) -> FieldKey {
    FieldKey {
        key: key.chords()[0],
        when: FieldKeyWhen::Always,
    }
}

fn is(pressed: KeyboardShortcut, key: EditorKey) -> bool {
    key.chords().contains(&pressed)
}

/// `key` as a cap names it with the key that commands held.
fn with_command(key: &str) -> String {
    let held = EditorKey::ToggleSelection.name();
    format!("{held} {key}")
}

/// `keys` as caps: one for the key that is held, which stands first, and one for what is pressed
/// with it.
fn caps(keys: &str) -> KeyCap {
    let (held, pressed) = match keys.split_once(' ') {
        Some((held, pressed)) => (vec![held.to_owned()], pressed),
        None => (Vec::new(), keys),
    };
    KeyCap {
        held,
        face: CapFace::Text(pressed.to_owned()),
        name: keys.to_owned(),
    }
}
