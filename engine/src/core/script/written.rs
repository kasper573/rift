//! The nodes of a script as its file has them, for whoever shows or counts them while one lacks
//! what the game can't read it without.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::behaviour::{
    LAYOUT, NAME, NODE_FIELDS, NodeKey, READS, TO, Wired, strays_of, with_asks,
};
use super::handed::HandedOn;
use super::steps::{self, Dot, ScriptOwner};
use super::vocabulary::Vocabulary;
use super::{Ask, Script};
use crate::core::content::FolderReader;
use crate::core::content::locate::{escape, unescape};

/// The node at each key of `script`, in the order they are written in.
pub fn written_nodes(script: &Value) -> impl Iterator<Item = (&str, WrittenNode<'_>)> {
    let nodes = script.pointer(field!(Script, nodes));
    let nodes = nodes.and_then(Value::as_object).into_iter().flatten();
    nodes.filter_map(|(key, node)| Some((key.as_str(), WrittenNode::of(node)?)))
}

/// Takes out of the layout of `script` what tells of a node or a wire the script doesn't have.
pub fn drop_stray_layout(script: &mut Value) {
    let layout = script.get(LAYOUT);
    let layout = layout.and_then(|layout| Deserialize::deserialize(layout).ok());
    let nodes: Vec<(&str, WrittenNode)> = written_nodes(script).collect();
    let node = |key: &NodeKey| {
        let mut nodes = nodes.iter();
        nodes
            .find(|(at, _)| *at == key.as_str())
            .map(|(_, node)| *node)
    };
    let strays = layout
        .map(|layout| strays_of(&layout, node))
        .unwrap_or_default();
    for stray in strays {
        let mut at = stray.as_str();
        // What a stray leaves empty goes with it, up to the layout itself.
        while let Some((around, name)) = at.rsplit_once('/') {
            let holds = script.pointer_mut(around).and_then(Value::as_object_mut);
            let Some(holds) = holds else {
                break;
            };
            holds.shift_remove(&*unescape(name));
            if !holds.is_empty() || around.is_empty() {
                break;
            }
            at = around;
        }
    }
}

/// Where a node says where its dot `dot` leads, as a pointer from the node.
pub fn dot_at(dot: &str) -> String {
    format!("/{TO}/{}", escape(dot))
}

/// Where a node says what of the node at `from` it reads by `name`, as a pointer from the node.
pub fn read_at(name: &str, from: &str) -> String {
    format!("/{READS}/{}/{}", escape(name), escape(from))
}

#[derive(Clone, Copy)]
pub struct WrittenNode<'v> {
    /// What the node is written with: a step or a trigger, where the game has one it calls so.
    pub word: &'v str,
    /// What the node says under that word.
    pub body: &'v Value,
    /// The node whole.
    pub value: &'v Value,
    node: &'v Map<String, Value>,
}

impl<'v> WrittenNode<'v> {
    pub fn of(value: &'v Value) -> Option<WrittenNode<'v>> {
        let node = value.as_object()?;
        let does = |field: &&String| !NODE_FIELDS.contains(&field.as_str());
        let word = node.keys().find(does)?;
        Some(WrittenNode {
            word,
            body: &node[word],
            value,
            node,
        })
    }

    pub fn is_trigger(&self) -> bool {
        let mut triggers = Vocabulary::get().trigger_names();
        triggers.any(|trigger| trigger == self.word)
    }

    /// What its designer calls it.
    pub fn name(&self) -> Option<&'v str> {
        self.node.get(NAME)?.as_str()
    }

    /// Every way it leads on by, its own dots first in the order a node of its kind has them: where
    /// it says where the way leads, as a pointer from the node, and the node that is.
    pub fn leads(&self) -> Vec<(String, &'v str)> {
        let kind = Vocabulary::get();
        let dots: &[Dot] = if kind.step_names().any(|step| step == self.word) {
            kind.step_dots(self.word)
        } else {
            &[]
        };
        let place = |dot: &str| {
            let is = |of: &Dot| matches!(of, Dot::Always(of) | Dot::Sometimes(of) if *of == dot);
            dots.iter().position(is).unwrap_or(dots.len())
        };
        let mut own: Vec<&str> = self.dots().collect();
        own.sort_by_key(|dot| place(dot));
        let own = own.into_iter().map(|dot| (dot_at(dot), self.to(dot)));
        let ways = self.ways().into_iter();
        let ways = ways.map(|(at, to)| (format!("/{}{at}/{}", escape(self.word), steps::TO), to));
        own.chain(ways)
            .filter_map(|(at, to)| Some((at, to?)))
            .collect()
    }

    /// The dots of its own it says where they lead.
    pub fn dots(&self) -> impl Iterator<Item = &'v str> + use<'v> {
        let to = self.node.get(TO).and_then(Value::as_object);
        to.into_iter().flatten().map(|(dot, _)| dot.as_str())
    }

    /// The node its dot `dot` leads to.
    pub fn to(&self, dot: &str) -> Option<&'v str> {
        self.node.get(TO)?.get(dot)?.as_str()
    }

    /// The ways the things its fields list lead on by: where each of them stands in what the node
    /// says, and the node it leads to.
    pub fn ways(&self) -> Vec<(String, Option<&'v str>)> {
        if self.is_trigger() || !Vocabulary::get().step_names().any(|step| step == self.word) {
            return Vec::new();
        }
        let dots = Vocabulary::get().step_dots(self.word).iter();
        let lists = dots.filter_map(|dot| match dot {
            Dot::Each(list) => Some(*list),
            Dot::Always(_) | Dot::Sometimes(_) => None,
        });
        let ways = lists.flat_map(|list| {
            let each = self.body.pointer(list).and_then(Value::as_array);
            let each = each.into_iter().flatten().enumerate();
            each.map(move |(index, one)| {
                let to = one.get(steps::TO).and_then(Value::as_str);
                (format!("{list}/{index}"), to)
            })
        });
        ways.collect()
    }

    /// What the node hands on while the game can't read it, as far as the fields of it that `reader`
    /// can read tell. In a script of `owner`, and of a routine that asks for `asks`, where it is of
    /// one.
    pub fn hands_so_far(
        &self,
        reader: &FolderReader,
        owner: &ScriptOwner,
        asks: Option<&BTreeMap<String, Ask>>,
    ) -> Vec<HandedOn> {
        let stated = Stated {
            reader,
            body: self.body,
        };
        let known = Vocabulary::get();
        if self.is_trigger() {
            return with_asks(known.trigger_hands_so_far(self.word, &stated, owner), asks);
        }
        if !known.step_names().any(|step| step == self.word) {
            return Vec::new();
        }
        let dots = known.step_dots(self.word);
        let has = |on: &str| {
            let always = |dot: &Dot| matches!(dot, Dot::Always(dot) if *dot == on);
            dots.iter().any(always) || self.to(on).is_some()
        };
        let mut handed = known.step_hands_so_far(self.word, &stated, owner);
        handed.retain(|handed| handed.on.is_none_or(has));
        handed
    }

    /// The names it reads values by, those among them that no node hands on yet.
    pub fn read_names(&self) -> impl Iterator<Item = &'v str> + use<'v> {
        let reads = self.node.get(READS).and_then(Value::as_object);
        reads.into_iter().flatten().map(|(name, _)| name.as_str())
    }

    /// The values it reads: the name it reads each by, the node that hands it on and what that
    /// calls it.
    pub fn reads(&self) -> impl Iterator<Item = (&'v str, &'v str, &'v str)> + use<'v> {
        let reads = self.node.get(READS).and_then(Value::as_object);
        reads.into_iter().flatten().flat_map(|(name, from)| {
            let from = from.as_object().into_iter().flatten();
            from.filter_map(|(node, value)| Some((name.as_str(), node.as_str(), value.as_str()?)))
        })
    }
}

/// What a node says, each field read by itself: another may lack or hold what the game can't read.
pub struct Stated<'v> {
    reader: &'v FolderReader,
    body: &'v Value,
}

impl Stated<'_> {
    pub fn read<T: DeserializeOwned>(&self, field: &str) -> Option<T> {
        self.reader.from_json(self.body.get(field)?).ok()
    }
}

impl Wired for WrittenNode<'_> {
    fn has_wire(&self, dot: &str) -> bool {
        self.to(dot).is_some()
    }

    fn has_value_wire(&self, name: &str, from: &str) -> bool {
        self.reads()
            .any(|(read, node, _)| read == name && node == from)
    }
}
