//! The script of a thing on its page: a diagram whose nodes are what starts it and what it does, and
//! whose wires say what follows what. Everything done on it is written into the thing's file.

mod acts;
mod listed;
mod node;
mod quest_card;
mod speech;

use std::collections::HashMap;

use engine::core::script::{Behaviour, DiagramPos, NEXT, WrittenNode, dot_at, written_nodes};
use engine::field;
use serde_json::Value;
use ui::controls::KeyHint;
use ui::diagram::{
    DiagramAct, DiagramAdd, DiagramDotOf, DiagramEnd, DiagramFrame, DiagramJoin, DiagramNode,
    DiagramPart, DiagramPicked, DiagramPlaying, DiagramShown, DiagramTaker, DiagramView,
    DiagramWire, NodeDiagram, WAY_BACK,
};
use ui::egui::style::ScrollAnimation;
use ui::egui::{Pos2, Rect, Ui, Vec2};
use ui::input::InputField;
use ui::{controls, draft, field, menu, sheet};

use self::node::{NodeBody, NodeSaid};
use self::speech::{NodeAsk, TalkAsk};
use super::field::ValueInHand;
use super::following::{self, ScriptOf};
use super::script::{PageNode, PageScript, ReadValue, kinds_of, node_at, node_of};
use super::wiring::{self, WireAt};
use super::{has_nodes, row, runs_as, script_in};
use crate::expression;
use crate::forms::{self, FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::shown::{self, ShownScript};
use crate::views::steps::run::NodeWalk;

pub(super) const SCRIPT: &str = field!(Behaviour, script);

type Act = DiagramAct<String, String>;
type Join = DiagramJoin<String, String>;
type Dot = DiagramDotOf<String, String>;
type Layout = ui::diagram::DiagramLayout<String, String>;

/// What the diagram of a script keeps from frame to frame. Its nodes go by their keys, a way one
/// leads on by goes by where the node says where that leads, a value one hands on and one it reads
/// by its name, and a field by where it stands on the page.
#[derive(Default)]
pub(crate) struct ScriptView {
    view: DiagramView<String, String>,
    picked: DiagramPicked<String, String>,
    adding: Option<DiagramAdd<String, String>>,
    /// Where everything stands while the file says nothing of it, and whether that was asked for.
    arranged: Option<Layout>,
    arranges: bool,
    /// Whether it was drawn before, and whether the list it is begun from is to open once the page
    /// has come to it.
    drawn: bool,
    begins: bool,
    /// The node and the name it reads a value by, while another is typed for that.
    renaming: Option<(String, String)>,
    /// The value that was held over a node when that was drawn last.
    in_hand: Option<ValueInHand>,
    /// The node a play of the page was at last, which it came into view for.
    played: Option<String>,
    /// Whether it has the whole window but for the preview.
    pub whole: bool,
}

impl ScriptView {
    /// Lets go of what was being done, as a page left behind does.
    pub fn leave(&mut self) {
        self.adding = None;
        self.renaming = None;
        self.whole = false;
    }
}

/// Draws the script of the thing `value`, which `shape` describes and which stands at `path` of the
/// page, where it has one or was just given one.
pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let at = format!("{path}{SCRIPT}");
    let folds = cx.folds_at(&at);
    if !has_nodes(value) && !cx.is_brought(&at) {
        cx.state.scripts.remove(&folds);
        return FormChange::default();
    }
    let top = ui.cursor().min;
    let removed = sheet::section_with(ui, "Script", |ui| {
        controls::remove(ui, "Remove the script").clicked()
    });
    cx.heading("Script", top);
    if removed {
        cx.state.scripts.remove(&folds);
        cx.take_off_page(&at);
        let had = has_nodes(value);
        forms::put_at(value, SCRIPT, None);
        return if had {
            FormChange::at(&at)
        } else {
            FormChange::default()
        };
    }
    let most = (ui.clip_rect().height() - AROUND - controls::HINT_LINE_HEIGHT).max(LEAST);
    let mut view = cx.state.scripts.remove(&folds).unwrap_or_default();
    let frame = DiagramFrame::AsTall { most };
    let changed = diagram(ui, cx, (shape, value, path), &mut view, frame);
    cx.state.scripts.insert(folds, view);
    changed
}

/// Draws the script of the thing `value` in all the room there is.
pub(super) fn show_whole(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let folds = cx.folds_at(&format!("{path}{SCRIPT}"));
    sheet::section(ui, "Script");
    let mut view = cx.state.scripts.remove(&folds).unwrap_or_default();
    let of = (shape, value, path);
    let foot = controls::HINT_LINE_HEIGHT + ui.spacing().item_spacing.y;
    ui.set_max_height(ui.available_height() - foot);
    let changed = diagram(ui, cx, of, &mut view, DiagramFrame::Whole);
    cx.state.scripts.insert(folds, view);
    changed
}

/// What of the height its page shows is left to what stands round a diagram, and the least a tall one
/// has.
const AROUND: f32 = 60.0;
const LEAST: f32 = 320.0;
/// Where the list a script is begun from opens in its frame.
const BEGINS: Vec2 = Vec2::new(16.0, 48.0);

fn diagram(
    ui: &mut Ui,
    cx: &mut FormCx,
    (shape, value, path): (&Value, &mut Value, &str),
    view: &mut ScriptView,
    frame: DiagramFrame,
) -> FormChange {
    let root = cx.root;
    let kinds = kinds_of(root, shape);
    let script = PageScript::of(cx, path);
    let table = cx.row_table.clone().unwrap_or_default();
    let of = ScriptOf {
        project: cx.project,
        table: &table,
        owner: runs_as(cx, path),
    };
    come_to(cx, view, &script, path);
    let written = script_in(value).into_iter().flat_map(written_nodes);
    let written: HashMap<&str, WrittenNode> = written.collect();
    // What takes a value shows its fields while the value is held over it.
    let over = view.view.handing().and_then(|dot| {
        let over = view.view.handed_over()?;
        let new = (dot.node.clone(), dot.dot.clone());
        let (value, _) = script.handed_to(script.node(over)?, &new)?;
        Some((over.clone(), value))
    });
    let said: Vec<NodeSaid> = (script.nodes.iter())
        .filter_map(|node| {
            let written = written.get(node.key.as_str())?;
            let is_picked =
                matches!(&view.picked, DiagramPicked::Nodes(picked) if picked.contains(&node.key));
            let is_open = is_picked || over.as_ref().is_some_and(|(over, _)| *over == node.key);
            let shows = (is_picked, is_open);
            Some(NodeSaid::of(
                ui,
                cx,
                kinds,
                (&script, node, written),
                shows,
                path,
            ))
        })
        .collect();
    let places = Places::of(value, view.arranged.as_ref(), &script);
    let nodes: Vec<DiagramNode<String, String>> = (said.iter().zip(&places.nodes))
        .map(|(said, at)| said.node(*at, view.renaming.as_ref()))
        .collect();
    let wires = places.wires;
    let played = super::run::played_to(ui, cx.row_key.as_deref().unwrap_or_default());
    let running = (played.as_ref()).and_then(|played| node_of(&played.at).map(|(_, key)| key));
    if view.played != running {
        view.played.clone_from(&running);
        if let Some(node) = &running {
            view.view.show_node(node.clone());
        }
    }
    let playing = played.map(|played| DiagramPlaying {
        running: running.clone(),
        walked: (played.walks.iter())
            .flat_map(|walk| walked(&script, walk))
            .collect(),
    });

    let around = cx.script.replace(script.clone());
    let mut changed = FormChange::default();
    let mut reworded: Vec<(String, Value)> = Vec::new();
    let mut asks: Vec<NodeAsk> = Vec::new();
    let ScriptView {
        view: drawn,
        picked,
        adding,
        renaming,
        in_hand,
        whole,
        ..
    } = view;
    let takes = |dot: &Dot, taker: &DiagramTaker<String, String>| match taker {
        DiagramTaker::Entry(node, name) => {
            let new = (dot.node.clone(), dot.dot.clone());
            let node = script.node(node);
            node.is_some_and(|node| script.joined(node, name, &new).is_some())
        }
        // A field is told of only while what is held over its node can stand in it.
        DiagramTaker::Place(..) => true,
    };
    let mut renamed = None;
    let taking = NodeDiagram {
        id: ui.id().with(path).with("script"),
        frame,
        nodes: &nodes,
        wires: &wires,
        picked,
        adding: adding.as_ref(),
        takes: &takes,
        playing: playing.as_ref(),
        find_hint: "Find in this script",
    };
    // A box that is typed in has the page scroll to it, by where it stands on the diagram.
    let shown = menu::typed_in(ui, |ui| {
        taking.show(ui, drawn, |ui, part| match part {
            DiagramPart::Head(key) => {
                let Some(said) = said.iter().find(|said| said.key == *key) else {
                    return;
                };
                if said.word == row::SAYS {
                    let of = (&mut *value, path, key.as_str());
                    let is_picked =
                        matches!(&*picked, DiagramPicked::Nodes(picked) if picked.contains(key));
                    changed |= speech::name(ui, cx, of, is_picked, &mut asks);
                } else {
                    said.head(ui);
                }
            }
            DiagramPart::Body(key, rows) => {
                let Some(said) = said.iter().find(|said| said.key == *key) else {
                    return;
                };
                let body = value.pointer_mut(&said.body_in_thing());
                let Some(body) = body else {
                    return;
                };
                let before = body.clone();
                let held = over.as_ref().filter(|(over, _)| over == key);
                cx.in_hand = held.map(|(_, value)| ValueInHand::new(value.clone()));
                let edited = NodeBody {
                    said,
                    kinds,
                    rows,
                    asks: &mut asks,
                }
                .show(ui, cx, body);
                if let Some(held) = cx.in_hand.take() {
                    *in_hand = Some(held);
                }
                if edited.is_some() {
                    reworded.push((key.clone(), before));
                    changed |= edited;
                }
            }
            DiagramPart::Name(node, name) => {
                let node = script.node(node);
                let Some(node) = node else {
                    return;
                };
                let (typed, left) = name_box(ui, &script, node, name);
                if left {
                    *renaming = None;
                }
                renamed = renamed
                    .take()
                    .or(typed.map(|new| (node.key.clone(), name.clone(), new)));
            }
            DiagramPart::Tools => {
                let turns = if *whole {
                    "Back to the page"
                } else {
                    "Whole window"
                };
                if controls::button(ui, turns).clicked() {
                    *whole = !*whole;
                }
            }
        })
    });
    cx.script = around;
    for (key, before) in &reworded {
        of.follow_words(value, key, (&script, before));
    }
    if let Some((node, name, new)) = &renamed {
        following::rename_read(value, node, (name, new));
        changed |= FormChange::at(&format!("{path}{SCRIPT}"));
    }
    tell(
        ui,
        cx,
        (&script, &said, path),
        (view, playing.as_ref()),
        &shown,
    );
    if std::mem::take(&mut view.begins) {
        view.adding = Some(DiagramAdd {
            at: Pos2::ZERO,
            screen: shown.rect.min + BEGINS,
            from: None,
            before: None,
        });
    }
    if !std::mem::replace(&mut view.drawn, true) && nodes.is_empty() {
        view.begins = true;
        ui.scroll_to_rect_animation(shown.rect, None, ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
    if view.arranged.is_none() && places.lacking && !view.arranges {
        view.arranges = true;
        view.view.ask_to_tidy();
        ui.ctx()
            .request_discard("the nodes of a script stand nowhere yet");
    }
    let shown_at = Layout {
        nodes: nodes
            .iter()
            .map(|node| (node.key.clone(), node.at))
            .collect(),
        bends: wires
            .iter()
            .map(|wire| (wire.join.clone(), wire.bends.clone()))
            .collect(),
    };
    // At the foot, where they hide no node and stay put as the one that is typed in grows.
    let named = asks.iter().find_map(|ask| match &ask.asks {
        TalkAsk::NameKeys(keys) => Some(&keys[..]),
        _ => None,
    });
    let hints = named.unwrap_or_default().iter();
    let hints: Vec<KeyHint> = hints.map(|(keys, does)| KeyHint { keys, does }).collect();
    controls::hint_line(ui, &hints, None);
    for ask in &asks {
        let rects = nodes.iter().zip(&shown.nodes);
        let zoom = view.view.zoom().0;
        let rects = rects.map(|(node, (_, rect))| Rect::from_min_size(node.at, rect.size() / zoom));
        let asked = acts::answer(
            &of,
            value,
            view,
            (ask, &shown_at, &rects.collect::<Vec<_>>()),
        );
        if asked {
            changed |= FormChange::at(&format!("{path}{SCRIPT}"));
        }
    }
    let acted = acts::take(ui, &of, value, view, (shown.acts, &shown_at), path);
    let free = shown.focused && !ui.ctx().text_edit_focused();
    let copies = free && ui.input_mut(|input| EditorKey::Duplicate.consume(input));
    let copied = copies && acts::copy_picked(&of, value, view, &shown_at);
    if free
        && let DiagramPicked::Nodes(picked) = &view.picked
        && let [one] = &picked[..]
        && said
            .iter()
            .any(|said| said.key == *one && said.word == row::SAYS)
        && ui.input_mut(|input| EditorKey::Rename.consume(input))
    {
        let name = speech::name_id(cx, path, one);
        ui.memory_mut(|memory| memory.request_focus(name));
    }
    let added = listed::show(ui, cx, &of, (&script, &said), view);
    let added = added.is_some_and(|picked| acts::add(&of, value, view, (picked, &shown_at)));
    if acted || copied || added {
        wiring::settle(value);
        if !has_nodes(value) {
            cx.keep_on_page(&format!("{path}{SCRIPT}"));
        }
        changed |= FormChange::at(&format!("{path}{SCRIPT}"));
    }
    changed
}

/// The box in which `node` is given another name for what it reads by `name`: the name typed, once
/// it is one the node can read it by, and whether the box was left.
fn name_box(
    ui: &mut Ui,
    script: &PageScript,
    node: &PageNode,
    name: &str,
) -> (Option<String>, bool) {
    let refused = |typed: &str| {
        if typed != name && node.read_names.iter().any(|taken| taken == typed) {
            Some("Another value goes by that name here")
        } else if !expression::may_name_a_value(typed, script.owner) {
            Some("A name is one word of letters and digits, and none of an expression's own words")
        } else {
            None
        }
    };
    let id = ui.id().with(("name of a value", name));
    let mut left = false;
    let typed = draft::drafted(ui, id, name, |ui, typed| {
        let shown = InputField::new(typed).show(ui);
        left = shown.lost_focus();
        match refused(typed.trim()) {
            Some(why) => {
                field::refuse(ui, shown.rect);
                shown.on_hover_text(why)
            }
            None => shown,
        }
    });
    let typed = typed.map(|typed| typed.trim().to_owned());
    (typed.filter(|typed| refused(typed).is_none()), left)
}

/// Has the diagram show the node the page was opened at, picked, so that what it says shows.
fn come_to(cx: &FormCx, view: &mut ScriptView, script: &PageScript, path: &str) {
    if cx.state.landing.has_arrived() {
        return;
    }
    let Some(within) = cx.landed_under(path) else {
        return;
    };
    let Some((_, key)) = node_of(&within).filter(|(_, key)| script.node(key).is_some()) else {
        return;
    };
    view.view.show_node(key.clone());
    view.picked = DiagramPicked::Nodes(vec![key]);
}

/// Where each node of a script stands, in the order it writes them, and its wires.
struct Places {
    nodes: Vec<Pos2>,
    wires: Vec<DiagramWire<String, String>>,
    /// Whether the file says of none of them where it stands.
    lacking: bool,
}

impl Places {
    fn of(value: &Value, arranged: Option<&Layout>, script: &PageScript) -> Places {
        let written = script_in(value);
        let layout = written.map_or_else(HashMap::new, wiring::places);
        let lacking = layout.is_empty() && !script.nodes.is_empty();
        let arranged = arranged.filter(|_| lacking);
        let mut at: HashMap<&str, Pos2> = HashMap::new();
        for (key, place) in &layout {
            at.insert(key, on_diagram(*place));
        }
        for (key, place) in arranged.iter().flat_map(|arranged| &arranged.nodes) {
            at.insert(key, *place);
        }
        // One a hand or another page added stands after what leads to it, clear of the rest.
        for node in &script.nodes {
            if at.contains_key(node.key.as_str()) {
                continue;
            }
            let mut leading = script.nodes.iter();
            let leads = leading.find(|from| from.leads_to().any(|to| to == node.key));
            let from = leads.and_then(|from| at.get(from.key.as_str()));
            let mut place = from.map_or(Pos2::ZERO, |from| *from + Vec2::new(APART.x, 0.0));
            while at.values().any(|taken| taken.distance(place) < CLEAR) {
                place.y += APART.y;
            }
            at.insert(&node.key, place);
        }
        let mut wires = Vec::new();
        for node in &script.nodes {
            let ways = node.wires();
            let ways = ways.filter(|(_, to)| script.node(to).is_some());
            let ways = ways.map(|(dot, to)| join(&node.key, &dot, DiagramEnd::Node(to.to_owned())));
            let reads = script.reads_wired(node);
            let values = reads.map(|read| {
                let to = DiagramEnd::Entry(node.key.clone(), read.name.clone());
                join(&read.from, &read.value, to)
            });
            for join in ways.chain(values) {
                let kept = arranged.and_then(|arranged| {
                    let mut bends = arranged.bends.iter();
                    bends
                        .find(|(of, _)| *of == join)
                        .map(|(_, bends)| bends.clone())
                });
                let bends = kept.unwrap_or_else(|| {
                    let bends = written
                        .map_or_else(Vec::new, |script| wiring::bends(script, wire_at(&join)));
                    bends.into_iter().map(on_diagram).collect()
                });
                wires.push(DiagramWire { join, bends });
            }
        }
        let nodes = script.nodes.iter().map(|node| at[node.key.as_str()]);
        Places {
            nodes: nodes.collect(),
            wires,
            lacking,
        }
    }
}

/// How far from what leads to it a node nobody placed stands, and how near another it may.
const APART: Vec2 = Vec2::new(410.0, 120.0);
const CLEAR: f32 = 100.0;

fn join(from: &str, dot: &str, to: DiagramEnd<String, String>) -> Join {
    DiagramJoin {
        from: DiagramDotOf {
            node: from.to_owned(),
            dot: dot.to_owned(),
        },
        to,
    }
}

/// The wires `walk` came by, and those that brought its nodes what they read.
fn walked(script: &PageScript, walk: &NodeWalk) -> Vec<Join> {
    let node = |at: &String| script.node(&node_of(at)?.1);
    let begins = walk.steps.first().map_or(&walk.at, |(from, _)| from);
    let mut wires = Vec::new();
    let mut passed: Vec<&PageNode> = node(begins).into_iter().collect();
    for (from, to) in &walk.steps {
        let (Some(from), Some(to)) = (node(from), node(to)) else {
            continue;
        };
        for (at, dot, led) in way_between(script, from, to) {
            wires.push(join(&at.key, &dot, DiagramEnd::Node(led.key.clone())));
            if !passed.iter().any(|known| known.key == led.key) {
                passed.push(led);
            }
        }
    }
    for (index, node) in passed.iter().enumerate() {
        let before = |read: &ReadValue| {
            let mut before = passed[..index].iter();
            before.rposition(|from| from.key == read.from)
        };
        for name in &node.read_names {
            let brought = script.reads_wired(node).filter(|read| read.name == *name);
            let brought = brought.filter_map(|read| Some((before(read)?, read)));
            wires.extend(brought.max_by_key(|(at, _)| *at).map(|(_, read)| {
                let to = DiagramEnd::Entry(node.key.clone(), name.clone());
                join(&read.from, &read.value, to)
            }));
        }
    }
    wires
}

type Way<'s> = (&'s PageNode, String, &'s PageNode);

/// The wires that lead from `from` to `to`, each by its node, its way and where it leads: past the
/// lines that are said in one box with the first, which a play comes to as one. Where several lead
/// to the same node nothing tells which was taken.
fn way_between<'s>(script: &'s PageScript, from: &'s PageNode, to: &'s PageNode) -> Vec<Way<'s>> {
    let mut way = Vec::new();
    let mut at = from;
    for _ in &script.nodes {
        let straight = at.wires().filter(|(_, led)| *led == to.key);
        let straight: Vec<Way> = straight.map(|(dot, _)| (at, dot, to)).collect();
        if !straight.is_empty() {
            way.extend(straight);
            return way;
        }
        let mut leads = at.wires().filter(|(dot, _)| *dot == dot_at(NEXT));
        let next = leads.next().filter(|_| at.word == row::SAYS);
        let Some((dot, next)) = next.and_then(|(dot, next)| Some((dot, script.node(next)?))) else {
            break;
        };
        way.push((at, dot, next));
        at = next;
    }
    Vec::new()
}

fn wire_at(join: &Join) -> WireAt<'_> {
    let DiagramDotOf { node: from, dot } = &join.from;
    match &join.to {
        DiagramEnd::Node(_) => WireAt::Way { from, dot },
        DiagramEnd::Entry(to, name) => WireAt::Value { to, name, from },
    }
}

fn on_diagram(DiagramPos(x, y): DiagramPos) -> Pos2 {
    Pos2::new(x as f32, y as f32)
}

fn in_file(at: Pos2) -> DiagramPos {
    DiagramPos(at.x.round() as i32, at.y.round() as i32)
}

/// Tells the page where each node was drawn, and a probe of all that shows.
fn tell(
    ui: &Ui,
    cx: &mut FormCx,
    (script, said, path): (&PageScript, &[NodeSaid], &str),
    (view, playing): (&ScriptView, Option<&DiagramPlaying<String, String>>),
    drawn: &DiagramShown<String, String>,
) {
    for (key, rect) in &drawn.nodes {
        let rect = rect.intersect(drawn.rect);
        let rect = if rect.is_positive() { rect } else { drawn.rect };
        cx.drawn(ui, &node_at(path, key), rect);
    }
    let running = playing.and_then(|playing| playing.running.as_ref());
    let walked = playing.map_or(&[][..], |playing| &playing.walked);
    shown::script(ui.ctx(), || {
        let zoom = view.view.zoom();
        ShownScript {
            pointer: format!("{path}{SCRIPT}"),
            rect: drawn.rect,
            whole: view.whole,
            nodes: (said.iter())
                .filter_map(|said| {
                    let node = script.node(&said.key)?;
                    let (_, rect) = drawn.nodes.iter().find(|(key, _)| *key == said.key)?;
                    let dots = drawn.dots.iter().filter(|(of, _)| of.node == said.key);
                    let entries = drawn.entries.iter().filter_map(|(end, at)| match end {
                        DiagramEnd::Entry(of, name) if *of == said.key => {
                            Some((name.as_str(), *at))
                        }
                        _ => None,
                    });
                    let told = said.told(node, path, (*rect, zoom), dots, entries);
                    Some(shown::ShownScriptNode {
                        running: running == Some(&said.key),
                        ..told
                    })
                })
                .collect(),
            wires: (drawn.wires.iter())
                .map(|wire| shown::ShownScriptWire {
                    from: node_at(path, &wire.join.from.node),
                    way: wire.join.from.dot.clone(),
                    to: node_at(path, wire.join.to.node()),
                    read_as: match &wire.join.to {
                        DiagramEnd::Node(_) => None,
                        DiagramEnd::Entry(_, name) => Some(name.clone()),
                    },
                    back: wire.stroke.color == WAY_BACK,
                    walked: walked.contains(&wire.join),
                    points: wire.points.clone(),
                })
                .collect(),
            bends: drawn.bends.clone(),
        }
    });
}
