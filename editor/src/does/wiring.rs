//! Edits of a script that keep it wired: a node added, or taken out from between those around it.

use std::collections::{HashMap, HashSet};

use engine::core::content::locate::escape;
use engine::core::content::{Content, ContentFile};
use engine::core::script::{
    Behaviour, DiagramPos, Dot, Facts, HandedKind, Hands, NEXT, NodeDoes, NodeKey, NodeLayout,
    RunnerKind, Script, ScriptNode, ScriptOwner, Step, StepDef, Trigger, TriggerDef, ValueType,
    Vocabulary, WrittenNode, dot_at, drop_stray_layout, read_at, written_nodes,
};
use engine::systems::skill::{AreaFrom, SKILL_RUNNER, SkillDef, SkillTarget, Targeting};
use engine::{field, field_name};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::script::facts_of;
use super::{has_nodes, row};
use crate::forms::put_at;

const READS_AT: &str = field!(ScriptNode, reads);
/// Where the bends of a wire stand, in the layout of its node and beside where an answer or the like
/// says where it leads alike.
const BENDS_AT: &str = field!(NodeLayout, bends);

/// A wire of a script, by what it joins.
#[derive(Clone, Copy)]
pub(super) enum WireAt<'a> {
    /// The one the way `dot` of the node at `from` leads by, a pointer from the node.
    Way { from: &'a str, dot: &'a str },
    /// The one that brings what the node at `to` reads by `name` from the node at `from`.
    Value {
        to: &'a str,
        name: &'a str,
        from: &'a str,
    },
}

fn layout_at(key: &str) -> String {
    format!("{}/{}", field!(Script, layout), escape(key))
}

/// Where the bends of `wire` stand, as a pointer from the script.
fn bends_at(wire: WireAt) -> String {
    let (from, dot) = match wire {
        WireAt::Way { from, dot } => (from, dot),
        WireAt::Value { to, name, from } => {
            return format!("{}/{}", bent_reads_at(to, name), escape(from));
        }
    };
    let own = dot.strip_prefix(field!(ScriptNode, to));
    match own.and_then(|own| own.strip_prefix('/')) {
        Some(own) => format!("{}{BENDS_AT}/{own}", layout_at(from)),
        None => {
            let way = dot.strip_suffix(field!(ScriptNode, to)).unwrap_or(dot);
            let nodes = field!(Script, nodes);
            format!("{nodes}/{}{way}{BENDS_AT}", escape(from))
        }
    }
}

/// Where the bends of the wires that bring what the node at `to` reads by `name` stand.
fn bent_reads_at(to: &str, name: &str) -> String {
    let reads = field!(NodeLayout, reads);
    format!("{}{reads}/{}", layout_at(to), escape(name))
}

fn written(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("whole numbers are written")
}

/// The script of a thing, as its file holds it, to be changed.
pub(crate) struct Wiring<'v> {
    script: &'v mut Value,
}

impl<'v> Wiring<'v> {
    /// The script of `thing`, given an empty one where it has none.
    pub fn of(thing: &'v mut Value) -> Option<Wiring<'v>> {
        let at = field!(Behaviour, script);
        let nodes = format!("{at}{}", field!(Script, nodes));
        if !thing.pointer(&nodes).is_some_and(Value::is_object) {
            put_at(thing, &nodes, Some(Value::Object(Map::new())));
        }
        let script = thing.pointer_mut(at)?;
        Some(Wiring { script })
    }

    pub fn written(&self) -> &Value {
        self.script
    }

    fn nodes(&mut self) -> Option<&mut Map<String, Value>> {
        self.script
            .get_mut(field_name!(Script, nodes))?
            .as_object_mut()
    }

    /// Adds `node`, by a key made of the word it is written with: the key.
    pub fn add(&mut self, node: Value) -> Option<String> {
        let word = WrittenNode::of(&node)?.word.to_owned();
        let nodes = self.nodes()?;
        let key = free_key(&word, |key| nodes.contains_key(key));
        nodes.insert(key.clone(), node);
        Some(key)
    }

    /// Adds a new node written with `word`: its key.
    pub fn add_fresh(&mut self, word: &str) -> Option<String> {
        self.add(row::fresh(word)?)
    }

    /// Has the node at `key` say `value` at `pointer`, from the node, or nothing there.
    pub fn put(&mut self, key: &str, pointer: &str, value: Option<Value>) {
        let Some(node) = self.nodes().and_then(|nodes| nodes.get_mut(key)) else {
            return;
        };
        put_at(node, pointer, value);
        // What holds wires goes with the last of them, while what a node does stays, whatever it
        // says of it.
        let holds_wires = |at: &str| at == field!(ScriptNode, to) || at.starts_with(READS_AT);
        let mut at = pointer;
        while let Some((wires, _)) = at.rsplit_once('/').filter(|(at, _)| holds_wires(at)) {
            let emptied = node.pointer(wires).and_then(Value::as_object);
            if !emptied.is_some_and(Map::is_empty) {
                break;
            }
            put_at(node, wires, None);
            at = wires;
        }
    }

    /// Has the dot `dot` of the node at `from` lead to the one at `to`.
    pub fn lead(&mut self, from: &str, dot: &str, to: &str) {
        self.put(from, &dot_at(dot), Some(to.into()));
    }

    /// Has the way `dot` of the node at `from`, a pointer from the node, lead straight to the node at
    /// `to`: nowhere, where that is none.
    pub fn wire(&mut self, from: &str, dot: &str, to: Option<&str>) {
        self.bend(WireAt::Way { from, dot }, &[]);
        self.put(from, dot, to.map(Value::from));
    }

    /// Has `wire` run through `bends`.
    pub(super) fn bend(&mut self, wire: WireAt, bends: &[DiagramPos]) {
        let written = (!bends.is_empty()).then(|| written(&bends));
        let at = bends_at(wire);
        put_at(self.script, &at, written);
        // Where no wire of a node is bent, its layout says nothing of any.
        let (WireAt::Way { from: node, .. } | WireAt::Value { to: node, .. }) = wire;
        let layout = layout_at(node);
        let mut at = at.as_str();
        while let Some((around, _)) = at.rsplit_once('/')
            && around.len() > layout.len()
            && around.starts_with(&layout)
        {
            let left = self.script.pointer(around).and_then(Value::as_object);
            if left.is_some_and(Map::is_empty) {
                put_at(self.script, around, None);
            }
            at = around;
        }
    }

    /// Has the node at `key` stand at `at` on the diagram.
    pub fn place(&mut self, key: &str, at: DiagramPos) {
        let place = format!("{}{}", layout_at(key), field!(NodeLayout, at));
        put_at(self.script, &place, Some(written(&at)));
    }

    /// Takes the nodes at `keys` off, with every wire that led to them. What another read from one of
    /// them it still reads by its name, from no node.
    pub fn remove(&mut self, keys: &[String]) {
        for key in keys {
            self.nodes().and_then(|nodes| nodes.shift_remove(key));
        }
        let mut loose = Vec::new();
        for (at, node) in written_nodes(self.script) {
            let leads = node.leads().into_iter();
            let gone = leads.filter(|(_, to)| keys.iter().any(|key| key == to));
            loose.extend(gone.map(|(dot, _)| (at.to_owned(), dot)));
        }
        for (from, dot) in loose {
            self.wire(&from, &dot, None);
        }
    }

    /// Copies the nodes at `keys`, each leading to the copy of what it leads to, where that is copied
    /// too, and else nowhere: the key of each with that of its copy.
    pub fn copy(&mut self, keys: &[String]) -> Vec<(String, String)> {
        let mut copies = Vec::new();
        for key in keys {
            let node = self.nodes().and_then(|nodes| nodes.get(key).cloned());
            let copy = node.and_then(|node| self.add(node));
            copies.extend(copy.map(|copy| (key.clone(), copy)));
        }
        let copied = |key: &str| copies.iter().find(|(from, _)| from == key);
        let mut wires = Vec::new();
        for (_, copy) in &copies {
            let mut nodes = written_nodes(self.script);
            let Some((_, node)) = nodes.find(|(at, _)| at == copy) else {
                continue;
            };
            for (dot, to) in node.leads() {
                let to = copied(to).map(|(_, copy)| copy.clone());
                wires.push((copy.clone(), dot, to));
            }
        }
        for (from, dot, to) in wires {
            self.wire(&from, &dot, to.as_deref());
        }
        copies
    }

    /// Has the node at `key` read by `name` the values `from` tells of, each by the node that hands
    /// it on.
    pub fn read(&mut self, key: &str, name: &str, from: &[(String, String)]) {
        let from = from.iter();
        let from = from.map(|(node, value)| (node.clone(), Value::from(value.as_str())));
        let at = format!("{READS_AT}/{}", escape(name));
        self.put(key, &at, Some(Value::Object(from.collect())));
    }

    /// Has the node at `key` read nothing by `name`.
    pub fn read_no_more(&mut self, key: &str, name: &str) {
        self.put(key, &format!("{READS_AT}/{}", escape(name)), None);
    }

    /// Has the node at `key` read by `new` what it read by `old`.
    pub fn rename_read(&mut self, key: &str, (old, new): (&str, &str)) {
        let reads = |node: &mut Value| rename_key(node.pointer_mut(READS_AT), (old, new));
        if let Some(node) = self.nodes().and_then(|nodes| nodes.get_mut(key)) {
            reads(node);
        }
        let bent = format!("{}{}", layout_at(key), field!(NodeLayout, reads));
        rename_key(self.script.pointer_mut(&bent), (old, new));
    }

    /// The last node of those that follow each other from the one at `from` when all goes well,
    /// with the dot it goes on by when it does: none where it has no such dot.
    pub fn end_of(&self, from: &str) -> (String, Option<&'static str>) {
        let nodes: Vec<(&str, WrittenNode)> = written_nodes(self.script).collect();
        let mut at = from.to_owned();
        let mut passed = HashSet::new();
        loop {
            passed.insert(at.clone());
            let node = nodes.iter().find(|(key, _)| *key == at);
            let Some(dot) = node.and_then(|(_, node)| goes_on_by(node)) else {
                return (at, None);
            };
            let next = node.and_then(|(_, node)| node.to(dot));
            match next.filter(|next| !passed.contains(*next)) {
                Some(next) => at = next.to_owned(),
                None => return (at, Some(dot)),
            }
        }
    }

    /// The dot the node at `key` goes on by when all goes well, where it has one.
    pub fn goes_on_by(&self, key: &str) -> Option<&'static str> {
        let mut nodes = written_nodes(self.script);
        let (_, node) = nodes.find(|(at, _)| *at == key)?;
        goes_on_by(&node)
    }

    /// Adds `node` after all that is done when it goes well from the node at `from`: its key.
    pub fn follow(&mut self, from: &str, node: Value) -> Option<String> {
        let key = self.add(node)?;
        match self.end_of(from) {
            (last, Some(dot)) => self.lead(&last, dot, &key),
            // What answers a player goes on nowhere of itself, so the node goes before it all.
            (_, None) => {
                let nodes = self.nodes()?;
                let first = WrittenNode::of(nodes.get(from)?)?.to(NEXT)?.to_owned();
                self.lead(from, NEXT, &key);
                let dot = WrittenNode::of(self.nodes()?.get(&key)?).and_then(|of| goes_on_by(&of));
                if let Some(dot) = dot {
                    self.lead(&key, dot, &first);
                }
            }
        }
        Some(key)
    }

    /// Takes the node at `key` out: what led to it leads to what it went on to when all went well,
    /// and nothing is read from it any more.
    pub fn take_out(&mut self, key: &str) {
        let Some(nodes) = self.nodes() else {
            return;
        };
        let Some(gone) = nodes.shift_remove(key) else {
            return;
        };
        let next = WrittenNode::of(&gone).and_then(|gone| {
            let dot = goes_on_by(&gone)?;
            Some(gone.to(dot)?.to_owned()).filter(|next| next != key)
        });
        let mut wires = Vec::new();
        for (at, node) in written_nodes(self.script) {
            let leads = node.leads().into_iter();
            let here = leads.filter(|(_, to)| *to == key);
            wires.extend(here.map(|(pointer, _)| (at.to_owned(), pointer, next.clone())));
            let reads = node.reads().filter(|(_, from, _)| *from == key);
            wires.extend(reads.map(|(name, from, _)| (at.to_owned(), read_at(name, from), None)));
        }
        for (at, pointer, to) in wires {
            self.put(&at, &pointer, to.map(Value::String));
        }
    }

    /// Takes the trigger at `key` off, with all that it alone leads to.
    pub fn take_off(&mut self, key: &str) {
        let triggers = written_nodes(self.script).filter(|(_, node)| node.is_trigger());
        let others = triggers.filter(|(at, _)| *at != key);
        let kept: HashSet<&str> = others
            .flat_map(|(at, _)| written_after(self.script, at))
            .map(|(at, _)| at)
            .collect();
        let after = written_after(self.script, key).into_iter();
        let its_own = after.map(|(at, _)| at).filter(|at| !kept.contains(at));
        let gone: Vec<String> = its_own.chain([key]).map(str::to_owned).collect();
        for key in gone {
            self.take_out(&key);
        }
    }
}

/// Has what `held` holds at `old` stand at `new`, in the place it had.
pub(super) fn rename_key(held: Option<&mut Value>, (old, new): (&str, &str)) {
    let Some(held) = held.and_then(Value::as_object_mut) else {
        return;
    };
    let renamed = std::mem::take(held).into_iter();
    held.extend(renamed.map(|(key, value)| {
        let key = if key == old { new.to_owned() } else { key };
        (key, value)
    }));
}

/// Where the nodes of the written `script` stand, those of them it says it of.
pub(super) fn places(script: &Value) -> HashMap<&str, DiagramPos> {
    let layout = script.pointer(field!(Script, layout));
    let layout = layout.and_then(Value::as_object).into_iter().flatten();
    let at = |place: &Value| DiagramPos::deserialize(place.pointer(field!(NodeLayout, at))?).ok();
    layout
        .filter_map(|(key, place)| Some((key.as_str(), at(place)?)))
        .collect()
}

/// The bends of `wire` in the written `script`.
pub(super) fn bends(script: &Value, wire: WireAt) -> Vec<DiagramPos> {
    let bends = script.pointer(&bends_at(wire));
    let bends = bends.and_then(|bends| Vec::deserialize(bends).ok());
    bends.unwrap_or_default()
}

/// Takes what stands for nothing off the script of `thing`: the layout of what it no longer has,
/// and all of it where no node is left.
pub(crate) fn settle(thing: &mut Value) {
    let at = field!(Behaviour, script);
    let Some(script) = thing.pointer_mut(at) else {
        return;
    };
    drop_stray_layout(script);
    if written_nodes(script).next().is_none() {
        put_at(thing, at, None);
    }
}

/// Has the script of `skill` read whom it is used on by what its use calls them, as it is aimed now:
/// one is called otherwise than all that an area holds.
pub(crate) fn follow_aim(content: &Content, skill: &mut Value) {
    if !has_nodes(skill) {
        return;
    }
    let called = |facts: &Facts| Some(about(content, row::USED, SKILL_RUNNER, facts)?.0);
    let aims = [false, true].map(|covers_area| {
        let aim = Targeting::of(SkillTarget::Enemy, covers_area, AreaFrom::Target);
        called(&Facts::default().with(aim))
    });
    let (Some(now), Some(mut script)) =
        (called(&facts_of(SkillDef::TABLE, skill)), Wiring::of(skill))
    else {
        return;
    };
    let nodes: Vec<(&str, WrittenNode)> = written_nodes(script.written()).collect();
    let is_use = |at: &str| {
        nodes
            .iter()
            .any(|(key, of)| *key == at && of.word == row::USED)
    };
    let mut stale = Vec::new();
    for (key, node) in &nodes {
        let reads = node.reads().filter(|(_, from, value)| {
            is_use(from) && *value != now && aims.iter().flatten().any(|called| called == value)
        });
        stale.extend(reads.map(|(name, from, _)| ((*key).to_owned(), read_at(name, from))));
    }
    for (key, read) in stale {
        script.put(&key, &read, Some(now.clone().into()));
    }
}

/// Adds `node` to `script`, by a key made of the word it is written with: the key.
pub(crate) fn add_to(script: &mut Script, node: ScriptNode) -> NodeKey {
    let nodes = &mut script.nodes;
    let key = free_key(node.does.name(), |key| {
        nodes.contains_key(&NodeKey(key.to_owned()))
    });
    let key = NodeKey(key);
    nodes.insert(key.clone(), node);
    key
}

fn free_key(word: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut nth = 1;
    let mut key = word.to_owned();
    while taken(&key) {
        nth += 1;
        key = format!("{word}_{nth}");
    }
    key
}

/// The dot `node` goes on by when all goes well, where it has one of its own.
fn goes_on_by(node: &WrittenNode) -> Option<&'static str> {
    if node.is_trigger() {
        return Some(NEXT);
    }
    let known = Vocabulary::get();
    if !known.step_names().any(|step| step == node.word) || !node.ways().is_empty() {
        return None;
    }
    known.step_dots(node.word).iter().find_map(|dot| match dot {
        Dot::Always(dot) | Dot::Sometimes(dot) => Some(*dot),
        Dot::Each(_) => None,
    })
}

/// The nodes that come after the one at `from` of the written `script`, as they are read from top
/// to bottom, each once.
pub(crate) fn written_after<'v>(script: &'v Value, from: &str) -> Vec<(&'v str, WrittenNode<'v>)> {
    let nodes: Vec<(&str, WrittenNode)> = written_nodes(script).collect();
    let node = |key: &str| nodes.iter().find(|(at, _)| *at == key).copied();
    let mut after = Vec::new();
    let mut seen = HashSet::new();
    let mut coming: Vec<(&str, WrittenNode)> = node(from).into_iter().collect();
    while let Some((key, at)) = coming.pop() {
        if !seen.insert(key) {
            continue;
        }
        if key != from {
            after.push((key, at));
        }
        let leads = at.leads().into_iter().rev();
        coming.extend(leads.filter_map(|(_, to)| node(to)));
    }
    after
}

/// The words of the triggers of the written `script` that lead to the node at `key`, whatever stands
/// between them: its own, where it is one.
pub(crate) fn begun_by<'v>(script: &'v Value, key: &str) -> Vec<&'v str> {
    let triggers = written_nodes(script).filter(|(_, node)| node.is_trigger());
    let leads = triggers.filter(|(trigger, _)| {
        let mut after = written_after(script, trigger).into_iter();
        *trigger == key || after.any(|(after, _)| after == key)
    });
    leads.map(|(_, trigger)| trigger.word).collect()
}

/// A trigger a file is given, as it is written there, leading nowhere yet.
pub(crate) fn trigger_of<T: TriggerDef>(trigger: T) -> ScriptNode {
    ScriptNode::new(NodeDoes::Trigger(Trigger::new(trigger)))
}

/// A step a file is given, as it is written there.
pub(crate) fn step_of<S: StepDef>(step: S) -> ScriptNode {
    ScriptNode::new(NodeDoes::Step(Step::new(step)))
}

/// The value by which a trigger written with `word` tells, in a script of a `kind`, whom it is
/// about, where it is about anyone: `facts` is what is known of the thing.
pub(crate) fn about(
    content: &Content,
    word: &str,
    kind: RunnerKind,
    facts: &Facts,
) -> Option<(String, ValueType)> {
    let owner = ScriptOwner {
        content,
        kind,
        facts,
        inputs: &Default::default(),
    };
    let hands = Vocabulary::get().trigger_hands(word, &owner).into_iter();
    let mut handed = hands.filter_map(|hands| match hands {
        Hands::Always(handed) => Some(handed),
        Hands::Sometimes(_) | Hands::ByFields => None,
    });
    handed.find_map(|handed| match handed.kind {
        HandedKind::Value(ty @ (ValueType::Actor | ValueType::Actors)) => {
            Some((handed.name.into_owned(), ty))
        }
        _ => None,
    })
}
