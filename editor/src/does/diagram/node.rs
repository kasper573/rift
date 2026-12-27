//! What a node of a script says on its diagram: what it is and what it holds in its head, and in its
//! body the condition, the ways or the answers it always shows, and its fields while it is picked.

use engine::core::script::{CHANCE_WAYS, IF_UNABLE, IfStep, NEXT, ScriptNode, WrittenNode};
use engine::{field, field_name};
use serde_json::Value;
use ui::diagram::{
    DiagramDot, DiagramDotOf, DiagramDotPlace, DiagramDotShows, DiagramEntry, DiagramNode,
    DiagramNodeLook, DiagramRows, DiagramZoom,
};
use ui::egui::{self, Id, Margin, Pos2, Rect, RichText, Ui};
use ui::face::{Face, TextRole};
use ui::field::{self, FieldRoom};
use ui::list_row::{self, ListRow, RowAct};
use ui::{controls, face, ink, paint, theme};

use super::super::keeps_for_all;
use super::super::row::{self, Laid, Look, Piece};
use super::super::script::{PageNode, PageScript, node_at, way_at};
use super::super::{ranks, shape_of};
use super::speech::{NodeAsk, TalkAsk};
use super::{quest_card, speech};
use crate::forms::{self, FormChange, FormCx, ListEdit, lists};
use crate::keymap::EditorKey;
use crate::schema;
use crate::shown::{self, ShownScriptDot, ShownScriptNode, ShownScriptValue};

/// A node as its diagram words it.
pub(super) struct NodeSaid {
    pub key: String,
    pub word: String,
    is_trigger: bool,
    /// What it is, at its head, and what it holds after that.
    kind: String,
    pub(super) holds: Vec<Piece>,
    beside: Vec<Piece>,
    /// All of its sentence.
    pub said: String,
    /// What it is found by beside its kind.
    words: String,
    name: Option<String>,
    pub(super) dots: Vec<DotSaid>,
    /// The names it reads values by.
    reads: Vec<String>,
    /// Where it stands on its page.
    pointer: String,
    pub(super) picked: bool,
    /// Whether its fields show, being picked.
    pub(super) opened: bool,
    refused: Option<String>,
    width: f32,
}

/// A way a node goes on by, or a value it hands on, as the diagram has it.
pub(super) struct DotSaid {
    /// Where the node says where it leads, as a pointer from the node, or the name of the value.
    pub at: String,
    pub name: String,
    pub place: DiagramDotPlace,
    /// Whether it is there only where the node was unable to do what it does.
    is_of_failure: bool,
}

const NARROWEST: f32 = 110.0;
const WIDEST: f32 = 270.0;
/// The most a condition widens its node before it goes on under itself.
const WIDEST_CONDITION: f32 = 400.0;
/// How wide a node is while its fields show, and one that says a line.
const OPENED: f32 = 340.0;
const SPEAKS: f32 = 350.0;
/// The room round what the head of a node says: its edges, its grip and its dot.
const ROUND_HEAD: f32 = 52.0;
const ROUND_BODY: f32 = 90.0;
/// Between the name of a node and what stands round it.
const BESIDE_NAME: f32 = 14.0;

impl NodeSaid {
    pub fn of(
        ui: &Ui,
        cx: &FormCx,
        kinds: &Value,
        (script, node, written): (&PageScript, &PageNode, &WrittenNode),
        (picked, open): (bool, bool),
        path: &str,
    ) -> NodeSaid {
        let word = node.word.as_str();
        let shape = shape_of(cx.root, kinds, word).unwrap_or(&Value::Null);
        let laid = match row::says(word) {
            Some(_) => {
                let said = (shape, written.body);
                row::lay(cx.project, cx.root, word, said, script.owner)
            }
            None => Laid::plain(word),
        };
        let said = laid.words();
        let (kind, holds) = headed(word, laid.pieces);
        let speaks = word == row::SAYS;
        let ways: Vec<DotSaid> = (node.ways.iter())
            .map(|(at, _)| DotSaid {
                at: way_at(word, at),
                name: way_said(cx, script, (word, shape), written.body, at).words(),
                place: DiagramDotPlace::Body,
                is_of_failure: false,
            })
            .collect();
        let own = node.dots.iter().map(|(dot, _)| DotSaid {
            at: engine::core::script::dot_at(dot),
            name: dot.replace('_', " "),
            place: if dot == NEXT {
                DiagramDotPlace::Head
            } else {
                DiagramDotPlace::Row
            },
            is_of_failure: dot == IF_UNABLE,
        });
        let values = node.hands.iter().map(|handed| DotSaid {
            at: handed.here.name.clone(),
            name: handed.here.name.clone(),
            place: DiagramDotPlace::Value,
            is_of_failure: handed.on == Some(IF_UNABLE),
        });
        let pointer = node_at(path, &node.key);
        let has_fields = !schema::properties(schema::non_null(cx.root, shape)).is_empty();
        // One that says a line shows all it holds, picked or not, and keeps its size.
        let opened = open && has_fields && !speaks;
        let found_by: Vec<&str> = (node.name.iter().map(String::as_str))
            .chain([said.as_str()])
            .chain(ways.iter().map(|way| way.name.as_str()))
            .collect();
        let mut made = NodeSaid {
            key: node.key.clone(),
            word: word.to_owned(),
            is_trigger: node.is_trigger,
            words: found_by.join(" "),
            dots: own.chain(ways).chain(values).collect(),
            reads: node.read_names.clone(),
            refused: cx.wrong_under(&pointer, |_| false),
            name: node.name.clone(),
            beside: laid.beside,
            pointer,
            kind,
            holds,
            said,
            picked,
            opened,
            width: 0.0,
        };
        made.width = if opened && word != row::BRANCHES_ON {
            OPENED
        } else if speaks {
            SPEAKS
        } else {
            made.fitting(ui)
        };
        made
    }

    /// How wide the node is for what it says to stand on one line, where that is not too wide.
    fn fitting(&self, ui: &Ui) -> f32 {
        let wide = |text: &str, font| paint::text_size(ui.ctx(), text, font).x;
        let pieces = |pieces: &[Piece]| -> f32 {
            let each = pieces.iter().map(|piece| match piece {
                Piece::Value {
                    said,
                    look: Look::Formula,
                    ..
                } => wide(said, TextRole::Mono.font_id()),
                Piece::Value { said: text, .. } | Piece::Words { text, .. } => {
                    wide(text, TextRole::Body.font_id())
                }
            });
            each.sum()
        };
        let kind = wide(&self.kind, Face::SmallCapsBold.id(TextRole::Section.size()));
        let named = self.name.as_deref().or(self.picked.then_some(NAME));
        let named = named.map_or(0.0, |name| {
            wide(name, Face::BookBold.id(TextRole::Body.size())) + BESIDE_NAME
        });
        let kind = kind + named;
        let head = if self.word == row::BRANCHES_ON {
            kind
        } else {
            kind + pieces(&self.holds)
        };
        let body = if self.word == row::BRANCHES_ON {
            pieces(&self.holds) + ROUND_BODY
        } else {
            0.0
        };
        let least = if body > 0.0 || self.holds_ways() {
            LEAST_BODY
        } else {
            NARROWEST
        };
        let most = if body > 0.0 { WIDEST_CONDITION } else { WIDEST };
        (head + ROUND_HEAD).max(body).clamp(least, most).ceil()
    }

    fn holds_ways(&self) -> bool {
        let mut dots = self.dots.iter();
        dots.any(|dot| dot.place == DiagramDotPlace::Body)
    }

    /// The node as it stands `at` its place, the name of what it reads being typed anew where that is
    /// the one that is `renaming`.
    pub fn node(
        &self,
        at: Pos2,
        renaming: Option<&(String, String)>,
    ) -> DiagramNode<'_, String, String> {
        let dots = self.dots.iter().map(|dot| DiagramDot {
            key: dot.at.clone(),
            name: &dot.name,
            place: dot.place,
            shows: if dot.is_of_failure {
                DiagramDotShows::PickedOrWired
            } else {
                DiagramDotShows::Always
            },
        });
        let entries = self.reads.iter().map(|name| DiagramEntry {
            key: name.clone(),
            name,
            renaming: renaming.is_some_and(|(node, read)| *node == self.key && read == name),
        });
        DiagramNode {
            key: self.key.clone(),
            at,
            width: self.width,
            look: match self.word.as_str() {
                _ if self.is_trigger => DiagramNodeLook::Start,
                row::BRANCHES_ON | row::BY_CHANCE => DiagramNodeLook::Choice,
                _ => DiagramNodeLook::Step,
            },
            kind: &self.kind,
            words: &self.words,
            dots: dots.collect(),
            entries: entries.collect(),
        }
    }

    /// What it goes by among the others: its name, or what it does.
    pub fn called(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.said)
    }

    /// Where what the node says stands in its thing.
    pub fn body_in_thing(&self) -> String {
        format!("{}/{}", node_at("", &self.key), self.word)
    }

    /// Draws what the node holds, after what it is and its name: nothing where its body shows that.
    pub fn head(&self, ui: &mut Ui) {
        let in_body = self.opened || [row::BRANCHES_ON, row::SAYS].contains(&self.word.as_str());
        if in_body || self.holds.is_empty() {
            return;
        }
        ui.spacing_mut().item_spacing.x = 0.0;
        pieces(ui, &self.holds);
    }

    /// The node as a probe is told of it.
    pub fn told<'d>(
        &self,
        node: &PageNode,
        path: &str,
        (rect, zoom): (Rect, DiagramZoom),
        dots: impl Iterator<Item = &'d (DiagramDotOf<String, String>, Pos2)>,
        entries: impl Iterator<Item = (&'d str, Pos2)>,
    ) -> ShownScriptNode {
        let to = |dot: &str| {
            let mut wires = node.wires();
            wires
                .find(|(at, _)| at == dot)
                .map(|(_, to)| node_at(path, to))
        };
        let value = |name: &str, at| ShownScriptValue {
            name: name.to_owned(),
            at,
        };
        let mut ways = Vec::new();
        let mut hands = Vec::new();
        for (of, at) in dots {
            match self.dots.iter().find(|dot| dot.at == of.dot) {
                Some(dot) if dot.place == DiagramDotPlace::Value => {
                    hands.push(value(&dot.name, *at));
                }
                Some(dot) => ways.push(ShownScriptDot {
                    way: dot.at.clone(),
                    said: dot.name.clone(),
                    to: to(&dot.at),
                    at: *at,
                }),
                None => {}
            }
        }
        ShownScriptNode {
            pointer: self.pointer.clone(),
            word: self.word.clone(),
            kind: self.kind.clone(),
            name: self.name.clone(),
            said: self.said.clone(),
            reads: entries.map(|(name, at)| value(name, at)).collect(),
            hands,
            dots: ways,
            picked: self.picked,
            running: false,
            refused: self.refused.clone(),
            grip: ui::diagram::grip(rect, zoom),
            rect,
        }
    }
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

const NAME: &str = "Name";
const CARET: f32 = 4.0;

const LEAST_BODY: f32 = 180.0;

/// The body of a node, drawn into `rows`.
pub(super) struct NodeBody<'a, 'r> {
    pub said: &'a NodeSaid,
    pub kinds: &'a Value,
    pub rows: &'r mut DiagramRows<String>,
    pub asks: &'a mut Vec<NodeAsk>,
}

impl NodeBody<'_, '_> {
    /// Draws it, `body` being what the node says: what of that was changed.
    pub fn show(mut self, ui: &mut Ui, cx: &mut FormCx, body: &mut Value) -> FormChange {
        let word = self.said.word.as_str();
        let shape = shape_of(cx.root, self.kinds, word).unwrap_or(&Value::Null);
        let at = format!("{}/{word}", self.said.pointer);
        let room = std::mem::replace(&mut cx.room, FieldRoom::Node);
        let changed = shown::on_canvas(ui, |ui| match word {
            row::BRANCHES_ON => condition(ui, cx, shape, body, &at),
            row::BY_CHANCE => self.ways(ui, cx, shape, body, &at),
            row::SAYS => {
                let of = (shape, &mut *body, &*at);
                speech::show(ui, cx, self.said, of, self.rows, self.asks)
            }
            row::OFFERS | row::HANDS_IN => quest_card::show(ui, cx, self.said, (shape, body, &at)),
            _ => self.fields(ui, cx, shape, body, &at),
        });
        cx.room = room;
        for place in cx.in_hand.iter().flat_map(|held| &held.places) {
            self.rows.place(place.at.clone(), place.room);
        }
        self.aside(ui, cx, body, &at);
        if self.said.opened {
            forms::error_line(ui, cx, &self.said.pointer);
        } else if let Some(refused) = &self.said.refused {
            field::refusal(ui, refused);
        }
        changed
    }

    fn fields(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        shape: &Value,
        body: &mut Value,
        at: &str,
    ) -> FormChange {
        if !self.said.opened {
            return FormChange::default();
        }
        forms::node_fields(ui, cx, shape, body, at, &[])
    }

    /// The ways of a node that goes one of them by chance, each with its share.
    fn ways(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        shape: &Value,
        body: &mut Value,
        at: &str,
    ) -> FormChange {
        let Some(item) = schema::item_of(cx.root, shape) else {
            return FormChange::default();
        };
        let item = schema::non_null(cx.root, item);
        let share = schema::property(item, row::SHARE);
        let list = ui.id().with(at);
        let mut changed = FormChange::default();
        // Made of the ways once all are drawn, and whether by a key, which goes with its row.
        let mut edit = None;
        let mut keyed = false;
        let mut rows = Vec::new();
        let count = body.as_array().map_or(0, Vec::len);
        let (takes_off, takes_more) = (count > *CHANCE_WAYS.start(), count < *CHANCE_WAYS.end());
        let fewest = format!("It goes one of at least {} ways", CHANCE_WAYS.start());
        for index in 0..count {
            let way = format!("/{index}");
            let Some(held) = body.pointer_mut(&format!("{way}/{}", row::SHARE)) else {
                continue;
            };
            let name = format!("way {}", index + 1);
            let shown = ListRow {
                list,
                index,
                name: &name,
                ordered: count > 1,
                copies: false,
                kept: (!takes_off).then_some(&*fewest),
            }
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let room = egui::vec2(SHARE_BOX, controls::CONTROL_HEIGHT);
                    ui.allocate_ui(room, |ui| {
                        let at = format!("{at}{way}/{}", row::SHARE);
                        changed |= forms::value(ui, cx, share, held, &at);
                    });
                    let said = if held.as_u64() == Some(1) {
                        "share"
                    } else {
                        "shares"
                    };
                    words(ui, face::body(said));
                });
            });
            rows.push((index, shown.rect));
            self.rows.beside(way_at(row::BY_CHANCE, &way), shown.rect);
            if shown.act == Some(RowAct::Remove) {
                edit = Some(ListEdit::Remove(index));
            }
            if shown.keys {
                self.hint_way(takes_more, takes_off);
                let pressed = lists::row_keys(ui, list, index, count);
                let pressed = pressed.filter(|pressed| match pressed {
                    ListEdit::Remove(_) => takes_off,
                    ListEdit::Below(_) => takes_more,
                    ListEdit::Copy(_) => false,
                    ListEdit::Move(..) => true,
                });
                keyed = pressed.is_some();
                edit = edit.or(pressed);
            }
        }
        if let Some((from, to)) = controls::dropped_row(ui, list, &rows) {
            edit = Some(ListEdit::Move(from, to.min(count - 1)));
        }
        if takes_more && list_row::adder(ui, true, "Way").clicked() {
            edit = Some(ListEdit::Below(count.saturating_sub(1)));
        }
        if let Some((edit, ways)) = edit.zip(body.as_array_mut()) {
            let way = format!("/{}/0", row::BY_CHANCE);
            let fresh = |_: &[Value]| row::fresh(row::BY_CHANCE)?.pointer(&way).cloned();
            let stands = edit.make(ways, fresh);
            if let Some(index) = stands.filter(|_| keyed) {
                list_row::focus(ui, list, index);
            }
            changed |= FormChange::at(at);
        }
        changed
    }

    /// Names the keys that work on the way that has the keyboard.
    fn hint_way(&mut self, takes_more: bool, takes_off: bool) {
        let keys = [
            (takes_more, EditorKey::Confirm, "next way"),
            (true, EditorKey::Reorder, "move it"),
            (takes_off, EditorKey::Delete, "remove it"),
        ];
        let work = keys.into_iter().filter(|(works, ..)| *works);
        self.asks.push(NodeAsk {
            node: self.said.key.clone(),
            asks: TalkAsk::NameKeys(work.map(|(_, key, does)| (key.cap(), does)).collect()),
        });
    }

    /// What is said of a node under what it holds: what a blow comes to, that what is kept is one
    /// value for everyone, and what a line is said with.
    fn aside(&self, ui: &mut Ui, cx: &mut FormCx, body: &Value, at: &str) {
        let (comes_to, amount) = row::COMES_TO;
        let mut said = Vec::new();
        if !self.said.opened
            && self.said.word == comes_to
            && let Some(asked) = body.get(amount)
            && let Some(result) = ranks::said_at_ranks(cx, &format!("{at}/{amount}"), asked)
        {
            said.push(format!("= {result}"));
        }
        let (keeps, for_good) = row::KEEPS_FOR_GOOD;
        let kept =
            self.said.word == keeps && body.get(for_good).and_then(Value::as_bool) == Some(true);
        if kept && keeps_for_all(cx) {
            said.push("one value for everyone in the area".to_owned());
        }
        for said in said {
            ui.add(
                egui::Label::new(face::small_faint(said))
                    .selectable(false)
                    .wrap(),
            );
        }
        if !self.said.opened && !self.said.beside.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                pieces(ui, &self.said.beside);
            });
        }
    }
}

const SHARE_BOX: f32 = 56.0;

/// The box of the condition a node goes on by.
fn condition(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    body: &mut Value,
    at: &str,
) -> FormChange {
    let name = field_name!(IfStep, holds);
    let of = schema::property(schema::non_null(cx.root, shape), name);
    let at = format!("{at}/{name}");
    let mut held = body.get(name).cloned().unwrap_or(Value::Null);
    let changed = forms::node_value(ui, cx, of, &mut held, &at);
    if changed.is_some() {
        forms::put_at(body, &format!("/{name}"), Some(held));
    }
    changed
}

/// What a node written with `word` is, of the sentence `pieces` say, and what is left to hold.
fn headed(word: &str, mut pieces: Vec<Piece>) -> (String, Vec<Piece>) {
    const APART: [char; 4] = [' ', ':', '·', ','];
    let named = row::says(word).map_or(word, |says| says.name);
    let Some(Piece::Words { text, .. }) = pieces.first_mut() else {
        return (named.to_owned(), pieces);
    };
    if word == row::SAYS || text.trim().is_empty() {
        return (named.to_owned(), pieces);
    }
    let (kind, on) = text.split_once(&APART[1..]).unwrap_or((text.as_str(), ""));
    let kind = kind.trim().to_owned();
    *text = on.trim_start_matches(APART).to_owned();
    if text.is_empty() {
        pieces.remove(0);
        if let Some(Piece::Words { text, .. }) = pieces.first_mut() {
            *text = text.trim_start_matches(APART).to_owned();
        }
    }
    // Laid out with nothing in it, a piece has the next one drawn over what stands before it.
    pieces.retain(|piece| !matches!(piece, Piece::Words { text, .. } if text.is_empty()));
    let is_order = kind.eq_ignore_ascii_case(named) && row::ORDERS.contains(&word);
    (if is_order { named.to_owned() } else { kind }, pieces)
}

/// How the thing at `at` of what a node written with `word` says reads, which it leads on by.
fn way_said(
    cx: &FormCx,
    script: &PageScript,
    (word, shape): (&str, &Value),
    body: &Value,
    at: &str,
) -> Laid {
    let (Some(way), Some((list, _))) = (body.pointer(at), at.rsplit_once('/')) else {
        return Laid::default();
    };
    let field = list.trim_start_matches('/');
    let listed = match field {
        "" => shape,
        field => schema::property(schema::non_null(cx.root, shape), field),
    };
    let shape = schema::item_of(cx.root, listed).unwrap_or(&Value::Null);
    row::lay_part(
        cx.project,
        cx.root,
        (word, field),
        (shape, way),
        script.owner,
    )
}

fn words(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).selectable(false));
}

fn pieces(ui: &mut Ui, pieces: &[Piece]) {
    for piece in pieces {
        words(ui, worded(piece));
    }
}

/// A piece of a sentence in the letters and the ink of what it is.
fn worded(piece: &Piece) -> RichText {
    match piece {
        Piece::Words { text, .. } => face::body(text.as_str()),
        Piece::Value { said, look, .. } => match look {
            Look::Formula => face::mono(said.as_str()).color(ink::OCHRE),
            Look::Thing => face::body(said.as_str()).color(ink::AZURE),
            Look::Unset => face::body(said.as_str()).color(ink::INK3),
            // Its spaces hold it together at the end of a line.
            Look::Needed => face::mono(said.replace(' ', "\u{a0}")).color(ink::RUBRIC),
            Look::Plain => face::body(said.as_str()),
        },
    }
}
