//! The script of a thing on its page, read from top to bottom: each node with what it does in a
//! sentence, the values it reads, and where every way it goes on by leads.

use std::collections::HashMap;

use engine::core::content::{ContentFile, table_of};
use engine::core::script::{Behaviour, NEXT, Script, Scripts, WrittenNode, written_nodes};
use engine::systems::quest::QuestDef;
use engine::systems::shop::OpensShop;
use engine::systems::status::effects::Applies;
use engine::{field, field_name};
use serde_json::{Map, Value};
use ui::egui::{self, Rect, RichText, Sense, Stroke, Ui};
use ui::glyph::Icon;
use ui::{controls, face, field, ink, words};

use super::row::{self, Laid, Look, Piece};
use super::script::{PageNode, PageScript, ReadValue, node_at};
use super::{keeps_for_all, ranks, shape_of};
use crate::forms::{self, FormCx};
use crate::reaches::{ItemVerb, QuestVerb, item_reach, quest_reach};
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownScript, ShownScriptNode, ShownScriptWay};

/// Draws the script of the thing `value`, which `shape` describes and which stands at `path` of
/// the page.
pub(super) fn show(ui: &mut Ui, cx: &mut FormCx, shape: &Value, value: &Value, path: &str) {
    let script = PageScript::of(cx, path);
    let nodes = value.pointer(field!(Behaviour, script)).into_iter();
    let written: HashMap<&str, WrittenNode> = nodes.flat_map(written_nodes).collect();
    let key = cx.row_key.clone().unwrap_or_default();
    let order = script.in_order();
    let numbers = (order.iter().enumerate())
        .map(|(index, node)| (node.key.as_str(), index + 1))
        .collect();
    let drawing = Drawing {
        script: &script,
        kinds: kinds_of(cx.root, shape),
        numbers,
        running: super::run::running_node(ui, &key),
        path,
    };
    let around = cx.script.replace(script.clone());
    let mut told = Vec::new();
    for node in &order {
        if let Some(written) = written.get(node.key.as_str()) {
            told.push(drawing.node(ui, cx, node, written));
        }
    }
    cx.script = around;
    shown::script(ui.ctx(), || ShownScript {
        pointer: format!("{path}{}", field!(Behaviour, script)),
        nodes: told,
    });
}

/// What the nodes of the script of what `shape` describes may be.
pub(super) fn kinds_of<'a>(root: &'a Value, shape: &'a Value) -> &'a Value {
    kinds_in(
        root,
        schema::property(shape, field_name!(Behaviour, script)),
    )
}

/// What the nodes of a script, which `script` describes, may be.
pub(crate) fn kinds_in<'a>(root: &'a Value, script: &'a Value) -> &'a Value {
    let nodes = schema::property(schema::non_null(root, script), field_name!(Script, nodes));
    match schema::kind(root, schema::non_null(root, nodes)) {
        SchemaKind::Map(node) => node,
        _ => &Value::Null,
    }
}

struct Drawing<'a> {
    script: &'a PageScript,
    kinds: &'a Value,
    /// The number each node goes by on the page.
    numbers: HashMap<&'a str, usize>,
    /// The node a play of the page is at.
    running: Option<String>,
    path: &'a str,
}

const NUMBER: f32 = 22.0;
const ICON: f32 = 22.0;
/// The room that where a way leads takes on its line.
const LEADS: f32 = 40.0;
/// The room between things said on one line.
const APART: f32 = 8.0;

impl Drawing<'_> {
    fn node(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        node: &PageNode,
        written: &WrittenNode,
    ) -> ShownScriptNode {
        let word = node.word.as_str();
        let pointer = node_at(self.path, &node.key);
        let body_at = format!("{pointer}/{word}");
        let shape = shape_of(cx.root, self.kinds, word).unwrap_or(&Value::Null);
        let laid = match row::says(word) {
            Some(_) => {
                let said = (shape, written.body);
                row::lay(cx.project, cx.root, word, said, self.script.owner)
            }
            None => Laid::plain(word),
        };
        let number = self.numbers[node.key.as_str()];
        let refused = cx.wrong_under(&pointer, |_| false);
        let folds = cx.folds_at(&pointer);
        let landed = cx.landed_under(&body_at).is_some_and(|at| !at.is_empty());
        let open = landed || cx.state.unfolded.contains(&folds);
        let aside = self.aside(cx, node, written.body, &body_at);
        if node.is_trigger {
            ui.add_space(6.0);
        }
        let (mut turned, mut said_at) = (false, Rect::NOTHING);
        let mut ways = Vec::new();
        let drawn = ui.scope(|ui| {
            ui.horizontal_top(|ui| {
                let line = egui::vec2(NUMBER, controls::CONTROL_HEIGHT);
                let place = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(line, place, |ui| {
                    ui.label(face::small_faint(number.to_string()));
                });
                icon(ui, row::icon(word));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.set_row_height(controls::CONTROL_HEIGHT);
                    (turned, said_at) = sentence(ui, &laid);
                    if let Some(name) = &node.name {
                        apart(ui, 0.0);
                        ui.label(face::italic(name));
                    }
                    for said in &aside {
                        apart(ui, 0.0);
                        ui.label(face::small_faint(said));
                    }
                    if let Some(only) = node.goes_one_way() {
                        ways.push(self.way(ui, cx, NEXT, None, only));
                    }
                });
            });
            let goes_ways = node.goes_one_way().is_none();
            if node.reads.is_empty() && !goes_ways && !open && refused.is_none() {
                return;
            }
            ui.horizontal(|ui| {
                ui.add_space(NUMBER + ICON + 2.0 * ui.spacing().item_spacing.x);
                ui.vertical(|ui| {
                    self.reads(ui, node);
                    if goes_ways {
                        let mut line = |ui: &mut Ui, cx: &mut FormCx, way: &str, said, to| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ways.push(self.way(ui, cx, way, Some(&said), to));
                            });
                        };
                        for (at, to) in &node.ways {
                            let said = self.way_said(cx, (word, shape), written.body, at);
                            line(ui, cx, at, said, to.as_deref());
                        }
                        for (dot, to) in &node.dots {
                            line(ui, cx, dot, Laid::plain(dot_said(dot)), to.as_deref());
                        }
                    }
                    if let Some(refused) = refused.as_ref().filter(|_| !open) {
                        field::refusal(ui, refused);
                    }
                    if open {
                        let mut body = written.body.clone();
                        forms::shown_fields(ui, cx, shape, &mut body, &body_at);
                        forms::error_line(ui, cx, &pointer);
                    }
                });
            });
        });
        let rect = drawn.response.rect;
        let running = self.running.as_deref() == Some(pointer.as_str());
        if running {
            let frame = Stroke::new(2.0, ink::RUBRIC);
            let around = rect.expand(1.0);
            let outside = egui::StrokeKind::Outside;
            (ui.painter()).rect_stroke(around, controls::RADIUS, frame, outside);
        }
        if turned {
            cx.state.turn(&folds, open);
        }
        // A place names the node, or something it says.
        cx.drawn(ui, &pointer, rect);
        cx.drawn(ui, &body_at, rect);
        ShownScriptNode {
            pointer,
            number,
            kind: word.to_owned(),
            name: node.name.clone(),
            said: laid.words(),
            reads: node.reads.iter().map(|read| self.read_said(read)).collect(),
            ways,
            open,
            refused,
            running,
            rect: said_at.intersect(ui.clip_rect()),
        }
    }

    /// What `node` reads, and from where.
    fn reads(&self, ui: &mut Ui, node: &PageNode) {
        if node.reads.is_empty() {
            return;
        }
        let said: Vec<String> = node.reads.iter().map(|read| self.read_said(read)).collect();
        let said = format!("reads {}", said.join(", "));
        ui.label(face::small(said).color(ink::OCHRE));
    }

    fn read_said(&self, read: &ReadValue) -> String {
        let from = match self.numbers.get(read.from.as_str()) {
            Some(number) => number.to_string(),
            None => read.from.clone(),
        };
        if read.name == read.value {
            format!("{} from {from}", read.name)
        } else {
            format!("{} ({} from {from})", read.name, read.value)
        }
    }

    /// A way on, called what `said` lays out where it isn't the only one, to the node `to`, on a
    /// line that wraps.
    fn way(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        dot: &str,
        said: Option<&Laid>,
        to: Option<&str>,
    ) -> ShownScriptWay {
        let number = to.and_then(|to| self.numbers.get(to).copied());
        let mut led = Rect::NOTHING;
        if let Some(said) = said {
            pieces(ui, said);
        }
        apart(ui, LEADS);
        match (number, to) {
            (Some(number), Some(to)) => {
                let leads = controls::leads_to(ui, &number.to_string());
                led = leads.rect;
                if leads.clicked() {
                    cx.come_to(&node_at(self.path, to));
                }
            }
            _ => {
                ui.label(face::small_faint("ends"));
            }
        }
        ShownScriptWay {
            way: dot.to_owned(),
            said: said.map_or_else(String::new, Laid::words),
            to: number,
            rect: led.intersect(ui.clip_rect()),
        }
    }

    /// How the thing at `at` of what a node written with `word` says reads, which it leads on by.
    fn way_said(&self, cx: &FormCx, (word, shape): (&str, &Value), body: &Value, at: &str) -> Laid {
        let (Some(way), Some((list, _))) = (body.pointer(at), at.rsplit_once('/')) else {
            return Laid::default();
        };
        let field = list.trim_start_matches('/');
        let listed = match field {
            "" => shape,
            field => schema::property(schema::non_null(cx.root, shape), field),
        };
        let shape = schema::item_of(cx.root, listed).unwrap_or(&Value::Null);
        let said = (shape, way);
        row::lay_part(cx.project, cx.root, (word, field), said, self.script.owner)
    }

    /// What is said of a node beside its sentence: what a blow comes to, and that what is kept is
    /// one value for everyone.
    fn aside(&self, cx: &mut FormCx, node: &PageNode, body: &Value, at: &str) -> Vec<String> {
        let (comes_to, amount) = row::COMES_TO;
        let mut said = Vec::new();
        if node.word == comes_to
            && let Some(asked) = body.get(amount)
            && let Some(result) = ranks::said_at_ranks(cx, &format!("{at}/{amount}"), asked)
        {
            said.push(format!("= {result}"));
        }
        let (keeps, for_good) = row::KEEPS_FOR_GOOD;
        let kept = node.word == keeps && body.get(for_good).and_then(Value::as_bool) == Some(true);
        if kept && keeps_for_all(cx) {
            said.push("one value for everyone in the area".to_owned());
        }
        said
    }
}

impl PageNode {
    /// Where it leads, where it goes on by one way alone that is taken when all goes well.
    fn goes_one_way(&self) -> Option<Option<&str>> {
        match (self.dots.as_slice(), self.ways.as_slice()) {
            ([(dot, to)], []) if dot == NEXT => Some(to.as_deref()),
            _ => None,
        }
    }
}

/// What a way on by the dot `dot` is called.
fn dot_said(dot: &str) -> String {
    dot.replace('_', " ")
}

/// The sentence of a node, pressed to open and close what the node says: whether it was, and where
/// it stands.
fn sentence(ui: &mut Ui, laid: &Laid) -> (bool, Rect) {
    let (mut pressed, mut stands) = (false, Rect::NOTHING);
    let mut press = |ui: &mut Ui, piece: &Piece| {
        let words = egui::Label::new(worded(piece)).selectable(false);
        let drawn = ui.add(words.sense(Sense::click()));
        stands = stands.union(drawn.rect);
        pressed |= drawn
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    };
    laid.pieces.iter().for_each(|piece| press(ui, piece));
    if !laid.beside.is_empty() {
        apart(ui, 0.0);
        laid.beside.iter().for_each(|piece| press(ui, piece));
    }
    (pressed, stands)
}

/// Sets what comes next, `wide` at the least, apart from what stands before it on its line: on the
/// next one, where this has no room.
fn apart(ui: &mut Ui, wide: f32) {
    if ui.available_size_before_wrap().x < APART + wide {
        ui.end_row();
    } else {
        ui.add_space(APART);
    }
}

fn pieces(ui: &mut Ui, laid: &Laid) {
    for piece in &laid.pieces {
        ui.add(egui::Label::new(worded(piece)).selectable(false));
    }
}

/// A piece of a sentence in the letters and the ink of what it is.
fn worded(piece: &Piece) -> RichText {
    match piece {
        Piece::Words { text, strong } if *strong => face::bold(text.as_str()),
        Piece::Words { text, .. } => face::body(text.as_str()),
        Piece::Value {
            said, look, strong, ..
        } => match look {
            Look::Formula => face::mono(said.as_str()).color(ink::OCHRE),
            Look::Thing => face::body(said.as_str()).color(ink::AZURE),
            Look::Unset if *strong => face::bold(said.as_str()),
            Look::Unset => face::body(said.as_str()).color(ink::INK3),
            Look::Needed => face::mono(said.as_str()).color(ink::RUBRIC),
            Look::Plain if *strong => face::bold(said.as_str()),
            Look::Plain => face::body(said.as_str()),
        },
    }
}

fn icon(ui: &mut Ui, glyph: &'static str) {
    let place = egui::vec2(ICON, controls::CONTROL_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(place, Sense::hover());
    if ui.is_rect_visible(rect) {
        let square = Rect::from_center_size(rect.center(), egui::Vec2::splat(ICON));
        ui.painter()
            .rect_filled(square, 4.0, ink::wash(ink::HONEY2, 0.55));
        Icon::regular(glyph).paint(ui.painter(), square.shrink(4.0), ink::INK2);
    }
}

/// One grey line of what the script of the thing may lead to, as the game worked it out.
pub(super) fn may_do(ui: &mut Ui, cx: &FormCx) {
    let (Some(content), Some(table), Some(key)) = (&cx.content, &cx.row_table, &cx.row_key) else {
        return;
    };
    let Some(owner) = crate::views::steps::run::owner_row(content, table, key, "") else {
        return;
    };
    let may = content.built::<Scripts>().may_do(owner.row);
    let named = |path: &str| forms::name_of_thing(cx.project, path);
    let mut said: Vec<String> = Vec::new();
    for reach in &may.reaches {
        let does = if let Some((verb, item)) = item_reach(reach) {
            let verb = match verb {
                ItemVerb::Takes => "takes",
                ItemVerb::Gives => "gives",
                ItemVerb::Drops => "drops",
            };
            format!("{verb} {}", named(item.path(content)))
        } else if let Some((verb, quest)) = quest_reach(reach) {
            let verb = match verb {
                QuestVerb::Offers | QuestVerb::Accepts => "gives",
                QuestVerb::TurnsIn => "takes back",
                QuestVerb::Fails => "fails",
                QuestVerb::Completes => "counts a task of",
                QuestVerb::Decides => "decides",
            };
            format!("{verb} {}", named(quest.path(content)))
        } else if let Some(OpensShop(shop)) = reach.downcast_ref() {
            format!("opens {}", named(shop.path(content)))
        } else if let Some(Applies(status)) = reach.downcast_ref() {
            format!("gives {}", named(status.path(content)))
        } else {
            continue;
        };
        if !said.contains(&does) {
            said.push(does);
        }
    }
    // The game leaves out a script that still lacks something.
    let laid = cx.project.laid_json(key);
    let script = laid
        .as_deref()
        .and_then(|laid| laid.pointer(field!(Behaviour, script)));
    for (_, node) in script.into_iter().flat_map(written_nodes) {
        let verb = match node.word {
            row::OFFERS => "gives",
            row::HANDS_IN => "takes back",
            _ => continue,
        };
        let held = node.body.as_object().into_iter().flat_map(Map::values);
        let mut held = held.filter_map(Value::as_str);
        let quest = held.find(|held| table_of(held) == Some(QuestDef::TABLE));
        let does = quest.map(|quest| format!("{verb} {}", named(quest)));
        said.extend(does.filter(|does| !said.contains(does)));
    }
    if !said.is_empty() {
        ui.label(face::small_faint(words::capitalised(&said.join(", "))));
    }
}
