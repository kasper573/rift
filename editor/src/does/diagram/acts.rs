//! What is done on the diagram of a script, written into the script.

use engine::core::content::SchemaMark;
use engine::core::script::{NEXT, ScriptNode, ValueType, dot_at};
use serde_json::Value;
use ui::diagram::{DiagramAct, DiagramAdd, DiagramEnd, DiagramJoin, DiagramPicked};
use ui::egui::{Pos2, Rect, Ui, Vec2};

use super::super::row;
use super::super::script::node_at;
use super::super::wiring::Wiring;
use super::super::{
    field::ValueInHand,
    following::{self, ScriptOf},
    shape_of,
};
use super::listed::NodePicked;
use super::speech::{self, NodeAsk, TalkAsk};
use super::{Act, Dot, Join, Layout, ScriptView, in_file, wire_at};
use crate::expression::{Comes, Itself, ValueIs, value_named};
use crate::forms;
use crate::schema;

/// Does `acts` to the script of `value`, whose nodes and wires stand as `shown`: whether any of it
/// changed. The arrangement the diagram itself asked for is only shown.
pub(super) fn take(
    ui: &Ui,
    of: &ScriptOf,
    value: &mut Value,
    view: &mut ScriptView,
    (acts, shown): (Vec<Act>, &Layout),
    path: &str,
) -> bool {
    let mut changed = false;
    for act in acts {
        match act {
            DiagramAct::Pick(picked) => view.picked = picked,
            DiagramAct::Add(add) => view.adding = Some(add),
            DiagramAct::Tidy(layout) if view.arranges => {
                view.arranges = false;
                view.arranged = Some(layout);
                ui.ctx()
                    .request_discard("the nodes of a script were arranged");
            }
            DiagramAct::Rename { node, entry } => view.renaming = Some((node, entry)),
            DiagramAct::Hand { from, node, place } => {
                let held = view.in_hand.take();
                changed |= hand(of, (value, path), (&from, held), (&node, &place));
            }
            act => changed |= edit(of, value, (&act, shown)),
        }
    }
    changed
}

fn edit(of: &ScriptOf, value: &mut Value, (act, shown): (&Act, &Layout)) -> bool {
    let Some(mut script) = Wiring::of(value) else {
        return false;
    };
    script.lay(shown);
    if let DiagramAct::Join(DiagramJoin {
        from,
        to: DiagramEnd::Entry(node, name),
    }) = act
    {
        return join_value(of, value, from, (node, name));
    }
    let mut rewired = true;
    match act {
        DiagramAct::Move(layout) | DiagramAct::Tidy(layout) => {
            script.lay_over(layout);
            rewired = false;
        }
        DiagramAct::Bend { wire, bends } => {
            script.run(wire, bends);
            rewired = false;
        }
        DiagramAct::Unjoin(DiagramJoin {
            from,
            to: DiagramEnd::Entry(node, name),
        }) => {
            unjoin_value(of, value, &from.node, (node, name));
            rewired = false;
        }
        DiagramAct::Join(join) => script.join(join),
        DiagramAct::Unjoin(join) => script.wire(&join.from.node, &join.from.dot, None),
        DiagramAct::Insert { node, at, joins } => {
            script.place(node, in_file(*at));
            joins.iter().for_each(|join| script.join(join));
        }
        DiagramAct::Remove { nodes, joins } => {
            script.remove(nodes);
            joins.iter().for_each(|join| script.join(join));
        }
        _ => return false,
    }
    if rewired {
        of.follow_wires(value);
    }
    true
}

/// Has the node at `node` read by `name` the value of the dot `from` too.
fn join_value(of: &ScriptOf, value: &mut Value, from: &Dot, (node, name): (&str, &str)) -> bool {
    let script = of.read(value);
    let new = (from.node.clone(), from.dot.clone());
    let reader = script.node(node);
    let Some(joined) = reader.and_then(|reader| script.joined(reader, name, &new)) else {
        return false;
    };
    if let Some(mut wiring) = Wiring::of(value) {
        wiring.read(node, name, &joined);
    }
    true
}

/// Has the node at `node` read nothing by `name` from the one at `from`. What its lines still say it
/// reads by it, from no node.
fn unjoin_value(of: &ScriptOf, value: &mut Value, from: &str, (node, name): (&str, &str)) {
    let script = of.read(value);
    let mut left = (script.node(node)).map_or_else(Vec::new, |node| node.reads_by(name));
    left.retain(|(key, _)| key != from);
    let is_said = following::names_said(value, node)
        .iter()
        .any(|said| said == name);
    if let Some(mut wiring) = Wiring::of(value) {
        if left.is_empty() && !is_said {
            wiring.read_no_more(node, name);
        } else {
            wiring.read(node, name, &left);
        }
    }
}

/// Puts the value of the dot `from` in the field at `place` of the node at `node`, where it was held
/// over it: `path` is where the thing stands on its page.
fn hand(
    of: &ScriptOf,
    (value, path): (&mut Value, &str),
    (from, held): (&Dot, Option<ValueInHand>),
    (node, place): (&str, &str),
) -> bool {
    let script = of.read(value);
    let new = (from.node.clone(), from.dot.clone());
    let reader = script.node(node);
    let handed = reader.and_then(|reader| script.handed_to(reader, &new));
    let said = held.and_then(|held| held.said_at(place));
    let (Some((read, joined)), Some(said), Some(at)) = (handed, said, place.strip_prefix(path))
    else {
        return false;
    };
    let before = following::names_said(value, node);
    forms::put_at(value, at, Some(said));
    let now = following::names_said(value, node);
    if let Some(mut wiring) = Wiring::of(value) {
        for gone in before.iter().filter(|name| !now.contains(name)) {
            wiring.read_no_more(node, gone);
        }
        wiring.read(node, &read.name, &joined);
    }
    true
}

/// Copies the nodes that are picked beside themselves, with the wires between them, and picks the
/// copies.
pub(super) fn copy_picked(
    of: &ScriptOf,
    value: &mut Value,
    view: &mut ScriptView,
    shown: &Layout,
) -> bool {
    let DiagramPicked::Nodes(picked) = &view.picked else {
        return false;
    };
    let Some(mut script) = Wiring::of(value) else {
        return false;
    };
    script.lay(shown);
    let copies = script.copy(picked);
    for (copied, copy) in &copies {
        if let Some((_, at)) = shown.nodes.iter().find(|(key, _)| key == copied) {
            script.place(copy, in_file(*at + BESIDE));
        }
    }
    of.follow_wires(value);
    view.picked = DiagramPicked::Nodes(copies.into_iter().map(|(_, copy)| copy).collect());
    if let DiagramPicked::Nodes(copies) = &view.picked
        && let [copy, ..] = &copies[..]
    {
        view.view.show_node(copy.clone());
        return true;
    }
    false
}

/// Does what the node that says a line asks, whose nodes stand as `shown` in `rects`: whether the
/// script changed.
pub(super) fn answer(
    of: &ScriptOf,
    value: &mut Value,
    view: &mut ScriptView,
    (ask, shown, rects): (&NodeAsk, &Layout, &[Rect]),
) -> bool {
    match ask.asks {
        TalkAsk::TakeKeys => {
            view.view.go_to(ask.node.clone());
            return false;
        }
        TalkAsk::NameKeys(_) => return false,
        _ => {}
    }
    let Some(mut script) = Wiring::of(value) else {
        return false;
    };
    script.lay(shown);
    if !matches!(ask.asks, TalkAsk::SayMore) {
        speech::lead(&mut script, &ask.node, &ask.asks);
        of.follow_wires(value);
        return true;
    }
    let after = speech::leads_to(&script, &ask.node);
    let from = shown.nodes.iter().position(|(key, _)| *key == ask.node);
    let from = from.and_then(|from| rects.get(from));
    let Some((key, from)) = script.add_fresh(row::SAYS).zip(from) else {
        return false;
    };
    script.place(&key, in_file(clear_of(rects, from)));
    script.lead(&ask.node, NEXT, &key);
    if let Some(after) = after {
        script.lead(&key, NEXT, &after);
    }
    of.follow_wires(value);
    view.view.enter(key.clone());
    view.picked = DiagramPicked::Nodes(vec![key]);
    true
}

/// Where a line that goes on from the one in `from` stands: beside it, under whatever of `rects` is
/// there.
fn clear_of(rects: &[Rect], from: &Rect) -> Pos2 {
    let mut at = Pos2::new(from.right() + AFTER, from.top());
    let size = Vec2::new(from.width(), LINE_TALL);
    loop {
        let room = Rect::from_min_size(at, size).expand(BETWEEN);
        match rects.iter().find(|rect| rect.intersects(room)) {
            Some(taken) => at.y = taken.bottom() + BETWEEN + 1.0,
            None => return at,
        }
    }
}

/// How far after a line the next one stands, how tall a new one is, and the room left between nodes.
const AFTER: f32 = 60.0;
const LINE_TALL: f32 = 110.0;
const BETWEEN: f32 = 20.0;

/// How far from what it copies a copy of a node stands.
const BESIDE: Vec2 = Vec2::new(40.0, 40.0);

impl Wiring<'_> {
    /// Has everything the script says nothing of stand as `shown`.
    fn lay(&mut self, shown: &Layout) {
        let stands = super::wiring::places(self.written());
        let mut nodes = shown.nodes.iter();
        if !nodes.all(|(key, _)| stands.contains_key(key.as_str())) {
            self.lay_over(shown);
        }
    }

    fn lay_over(&mut self, layout: &Layout) {
        for (key, at) in &layout.nodes {
            self.place(key, in_file(*at));
        }
        for (wire, bends) in &layout.bends {
            self.run(wire, bends);
        }
    }

    fn run(&mut self, wire: &Join, bends: &[Pos2]) {
        let bends: Vec<_> = bends.iter().map(|at| in_file(*at)).collect();
        self.bend(wire_at(wire), &bends);
    }

    fn join(&mut self, join: &Join) {
        if let DiagramEnd::Node(to) = &join.to {
            self.wire(&join.from.node, &join.from.dot, Some(to));
        }
    }
}

/// Puts what was `picked` in the list of nodes where that was asked for: a new node, wired between
/// those it goes between, or a wire to one there is.
pub(super) fn add(
    of: &ScriptOf,
    value: &mut Value,
    view: &mut ScriptView,
    (picked, shown): (NodePicked, &Layout),
) -> bool {
    let Some(DiagramAdd {
        at, from, before, ..
    }) = view.adding.take()
    else {
        return false;
    };
    let Some(mut script) = Wiring::of(value) else {
        return false;
    };
    script.lay(shown);
    let key = match &picked {
        NodePicked::New(word) => script.add_fresh(word),
        NodePicked::There(key) => Some(key.clone()),
    };
    let Some(key) = key else {
        return false;
    };
    if let Some(from) = &from {
        script.wire(&from.node, &from.dot, Some(&key));
    }
    if let NodePicked::New(_) = picked {
        script.place(&key, in_file(at));
        if let Some(before) = &before
            && let Some(dot) = script.goes_on_by(&key)
        {
            script.wire(&key, &dot_at(dot), Some(before));
        }
    }
    of.follow_wires(value);
    if let NodePicked::New(word) = &picked {
        about_whom(of, value, &key, word);
        view.view.enter(key.clone());
    } else {
        view.view.go_to(key.clone());
    }
    view.picked = DiagramPicked::Nodes(vec![key]);
    true
}

/// Has the new node at `key`, written with `word`, be about whom the script is about there, in each
/// value it can't do without that says so: whom a trigger hands on, or else the one the script
/// belongs to.
fn about_whom(of: &ScriptOf, value: &mut Value, key: &str, word: &str) {
    let script = of.read(value);
    let Some(node) = script.node(key) else {
        return;
    };
    let mut reaching = script.reaching(node).iter();
    let handed = reaching.find(|known| known.is_someone());
    let itself = || {
        let said = Itself::of(of.owner).tree()?;
        Some((said, Comes::to(ValueType::Actor)))
    };
    let person = match handed {
        Some(handed) => match &handed.here.is {
            ValueIs::Of(comes) => Some((value_named(&handed.here.name), comes.clone())),
            ValueIs::Said(_) | ValueIs::Input(_) => None,
        },
        None => itself(),
    };
    let root = schema::of_type::<ScriptNode>();
    let (Some((said, comes)), Some(shape)) = (person, shape_of(root, root, word)) else {
        return;
    };
    let shape = schema::non_null(root, shape);
    let required = schema::required(shape);
    let needed = schema::properties(shape)
        .into_iter()
        .filter(|(name, field)| {
            let takes = schema::comes_to(root, field);
            let takes_someone = takes.is_some_and(|takes| {
                let someone = [ValueType::Actor, ValueType::Actors];
                comes.fits(&takes.types) && someone.iter().any(|ty| takes.types.contains(ty))
            });
            let needed = required.contains(&name.as_str()) || SchemaMark::Lacked.is_on(field);
            needed && takes_someone
        });
    let needed: Vec<String> = needed.map(|(name, _)| name.clone()).collect();
    if needed.is_empty() {
        return;
    }
    let body = format!("{}/{word}", node_at("", key));
    for name in &needed {
        let at = format!("{body}/{name}");
        if value.pointer(&at).is_none_or(Value::is_null) {
            forms::put_at(value, &at, Some(said.clone()));
        }
    }
    if let (Some(handed), Some(mut wiring)) = (handed, Wiring::of(value)) {
        wiring.read(key, &handed.here.name, &handed.from);
    }
}
