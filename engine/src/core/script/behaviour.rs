//! What a thing does, as its file says it: what holds for as long as its state lasts, and its
//! script, whose nodes name the nodes they lead to.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use indexmap::IndexMap;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::handed::HandedOn;
use super::kinds::{defined_once, unknown_name};
use super::routine::{Ask, Handed, RoutineDef, RoutineId};
use super::steps::{HeldWay, ScriptOwner, Step, Trigger, TriggerDef, WhileRow};
use super::vocabulary::Vocabulary;
use super::{NEXT, RunnerKind};
use crate::core::content::Content;
use crate::core::content::locate::escape;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Behaviour {
    /// What undoes itself as the state it lasts for ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub while_active: Vec<WhileRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Script>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routines: Vec<RoutineUse>,
    /// What saves call whoever says its lines, where that is not its owner's own identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_as: Option<String>,
}

impl Behaviour {
    pub(super) const NOTHING: Behaviour = Behaviour {
        while_active: Vec::new(),
        script: None,
        routines: Vec::new(),
        heard_as: None,
    };

    pub fn is_empty(&self) -> bool {
        self.while_active.is_empty()
            && self.routines.is_empty()
            && self
                .script
                .as_ref()
                .is_none_or(|script| script.nodes.is_empty())
    }
}

/// Declares a kind of thing that says what it does: its own fields, then those of a behaviour,
/// which stand in its file beside them. They are fields of the struct itself, since a file's
/// errors are placed by the path serde reads them at. `lasts` calls the state its rows last through,
/// where it has one.
macro_rules! behaving {
    (
        $(lasts $lasts:literal;)?
        $(#[$on:meta])*
        pub struct $kind:ident {
            $($(#[$field_on:meta])* $shown:vis $field:ident: $ty:ty,)*
        }
    ) => {
        $(#[$on])*
        pub struct $kind {
            $($(#[$field_on])* $shown $field: $ty,)*
            /// What undoes itself as the state it lasts for ends.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            $(#[schemars(title = $lasts)])?
            #[schemars(transform = $crate::core::content::SchemaMark::Unordered.with(true))]
            pub while_active: Vec<$crate::core::script::WhileRow>,
            /// What it does, as nodes that lead to each other.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub script: Option<$crate::core::script::Script>,
            /// Shared behaviour it also has.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub routines: Vec<$crate::core::script::RoutineUse>,
            /// What saves call whoever says its lines, where that is not its own identity.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[schemars(transform = $crate::core::content::SchemaMark::Blank.with("its own identity"))]
            pub heard_as: Option<String>,
        }

        impl $kind {
            /// What it does, as its file says it.
            pub fn behaviour(&self) -> $crate::core::script::Behaviour {
                $crate::core::script::Behaviour {
                    while_active: self.while_active.clone(),
                    script: self.script.clone(),
                    routines: self.routines.clone(),
                    heard_as: self.heard_as.clone(),
                }
            }
        }
    };
}

pub(crate) use behaving;

/// Shared behaviour an owner also has, with what it fills in of what the routine asks for.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineUse {
    /// The routine it has.
    pub routine: RoutineId,
    /// What it fills in, each under the name the routine asks for it by.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub with: BTreeMap<String, Handed>,
}

/// What a thing does: its triggers and the steps they lead to, each a node.
#[derive(JsonSchema, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Script {
    /// Each node by its key, in the order they are written in, which is the order what several of
    /// its triggers do about one thing is done in.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub nodes: IndexMap<NodeKey, ScriptNode>,
    /// Where the nodes stand and how the wires between them are bent, which the game never reads.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub layout: IndexMap<NodeKey, NodeLayout>,
}

impl Script {
    pub fn triggers(&self) -> impl Iterator<Item = (&NodeKey, &Trigger)> {
        self.nodes
            .iter()
            .filter_map(|(key, node)| match &node.does {
                NodeDoes::Trigger(trigger) => Some((key, trigger)),
                NodeDoes::Step(_) => None,
            })
    }

    /// The nodes a flow that begins at `from` may come to, that one among them.
    pub fn reached_from(&self, from: &NodeKey) -> BTreeSet<NodeKey> {
        let mut reached = BTreeSet::new();
        let mut coming = vec![from];
        while let Some(key) = coming.pop() {
            if let Some(node) = self.nodes.get(key)
                && reached.insert(key.clone())
            {
                coming.extend(node.leads_to());
            }
        }
        reached
    }

    /// Where its layout tells of what the script doesn't have, as pointers from it: a node, or a wire
    /// between two.
    pub fn stray_layout(&self) -> Vec<String> {
        strays_of(&self.layout, |key| self.nodes.get(key))
    }
}

/// The wires a node has.
pub(super) trait Wired {
    fn has_wire(&self, dot: &str) -> bool;
    fn has_value_wire(&self, name: &str, from: &str) -> bool;
}

impl Wired for &ScriptNode {
    fn has_wire(&self, dot: &str) -> bool {
        self.to.contains_key(dot)
    }

    fn has_value_wire(&self, name: &str, from: &str) -> bool {
        let wires = self.reads.get(name).into_iter().flatten();
        wires
            .map(|(node, _)| node)
            .any(|node| node.as_str() == from)
    }
}

/// Where `layout` tells of a node that `node` doesn't find, or of a wire the one found hasn't, as
/// pointers from the script.
pub(super) fn strays_of<Node: Wired>(
    layout: &IndexMap<NodeKey, NodeLayout>,
    node: impl Fn(&NodeKey) -> Option<Node>,
) -> Vec<String> {
    let mut strays = Vec::new();
    for (key, layout) in layout {
        let at = format!("/{LAYOUT}/{}", escape(key.as_str()));
        let Some(node) = node(key) else {
            strays.push(at);
            continue;
        };
        let bends = layout.bends.keys().filter(|dot| !node.has_wire(dot));
        strays.extend(bends.map(|dot| format!("{at}/{BENDS}/{}", escape(dot))));
        for (name, from) in &layout.reads {
            let from = from.keys().map(NodeKey::as_str);
            let from = from.filter(|from| !node.has_value_wire(name, from));
            strays
                .extend(from.map(|from| format!("{at}/{READS}/{}/{}", escape(name), escape(from))));
        }
    }
    strays
}

pub(super) const LAYOUT: &str = field_name!(Script, layout);
const BENDS: &str = field_name!(NodeLayout, bends);

/// What names a node among those of its script.
#[derive(
    JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NodeKey(pub String);

impl NodeKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptNode {
    pub does: NodeDoes,
    /// What its designer calls it.
    pub name: Option<String>,
    /// The values its fields read, each under the name they read it by, with the nodes that hand
    /// it on and what each calls it.
    pub reads: ValueWires,
    /// The node each of its dots leads to. The script ends at a dot that leads nowhere.
    pub to: BTreeMap<String, NodeKey>,
}

pub type ValueWires = BTreeMap<String, BTreeMap<NodeKey, String>>;

impl ScriptNode {
    pub fn new(does: NodeDoes) -> ScriptNode {
        ScriptNode {
            does,
            name: None,
            reads: ValueWires::new(),
            to: BTreeMap::new(),
        }
    }

    /// The dots of its own it leads on by where its script is of an `owner`, the one it takes when
    /// all goes well first.
    pub fn dots(&self, owner: RunnerKind) -> Vec<&'static str> {
        match &self.does {
            NodeDoes::Trigger(_) => vec![NEXT],
            NodeDoes::Step(step) => step.dots(owner),
        }
    }

    /// The ways the fields of what it does lead on by.
    pub fn ways(&self) -> Vec<HeldWay<'_>> {
        match &self.does {
            NodeDoes::Trigger(_) => Vec::new(),
            NodeDoes::Step(step) => step.ways(),
        }
    }

    /// The nodes it leads to, by its dots and by its fields.
    pub fn leads_to(&self) -> impl Iterator<Item = &NodeKey> {
        let ways = self.ways().into_iter().filter_map(|way| way.to);
        self.to.values().chain(ways)
    }

    /// What it hands on in a script of `owner`. Where the script is a routine's, which asks for
    /// `asks`, a trigger hands on whatever fills those in too, and the thing that shares it.
    pub fn hands_on(
        &self,
        owner: &ScriptOwner,
        asks: Option<&BTreeMap<String, Ask>>,
    ) -> Vec<HandedOn> {
        match &self.does {
            NodeDoes::Step(step) => step.hands_on(owner),
            NodeDoes::Trigger(trigger) => with_asks(trigger.hands_on(owner), asks),
        }
    }
}

/// What a trigger that tells `told` hands on where the routine it is of asks for `asks`: what fills
/// those in too, and the thing that shares the routine.
pub(super) fn with_asks(
    told: Vec<HandedOn>,
    asks: Option<&BTreeMap<String, Ask>>,
) -> Vec<HandedOn> {
    let sharer = asks.map(|_| HandedOn::sharer());
    let asks = asks.into_iter().flatten();
    let asks = asks.map(|(name, ask)| HandedOn::input(name.clone(), ask.takes.variable()));
    told.into_iter().chain(sharer).chain(asks).collect()
}

/// A node is a trigger, which begins the script, or a step of it.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeDoes {
    Trigger(Trigger),
    Step(Step),
}

impl NodeDoes {
    /// The word the node is written with.
    pub fn name(&self) -> &'static str {
        match self {
            NodeDoes::Trigger(trigger) => trigger.name(),
            NodeDoes::Step(step) => step.name(),
        }
    }
}

pub(super) const NAME: &str = "name";
pub(super) const READS: &str = "reads";
pub(super) const TO: &str = "to";

/// The fields a node holds beside what it does, which no trigger or step may be called.
pub(super) const NODE_FIELDS: [&str; 3] = [NAME, READS, TO];

impl Serialize for ScriptNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (word, body) = match &self.does {
            NodeDoes::Trigger(trigger) => trigger.written()?,
            NodeDoes::Step(step) => step.written()?,
        };
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry(word, &body)?;
        if let Some(name) = &self.name {
            map.serialize_entry(NAME, name)?;
        }
        if !self.reads.is_empty() {
            map.serialize_entry(READS, &self.reads)?;
        }
        if !self.to.is_empty() {
            map.serialize_entry(TO, &self.to)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ScriptNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ScriptNode, D::Error> {
        struct NodeVisitor;

        impl<'de> Visitor<'de> for NodeVisitor {
            type Value = ScriptNode;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a node: a trigger or a step under its name, and where it leads")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ScriptNode, A::Error> {
                let mut does: Option<NodeDoes> = None;
                let mut name = None;
                let mut reads = ValueWires::new();
                let mut to = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        NAME => name = map.next_value()?,
                        READS => reads = map.next_value()?,
                        TO => to = map.next_value()?,
                        word => {
                            if let Some(does) = &does {
                                return Err(de::Error::custom(format!(
                                    "a node does one thing: this is `{}` and `{word}`",
                                    does.name()
                                )));
                            }
                            does = Some(read_does(word, &mut map)?);
                        }
                    }
                }
                let does = does.ok_or_else(|| {
                    de::Error::custom("a node says what it does: a trigger or a step")
                })?;
                Ok(ScriptNode {
                    does,
                    name,
                    reads,
                    to,
                })
            }
        }

        deserializer.deserialize_map(NodeVisitor)
    }
}

fn read_does<'de, A: MapAccess<'de>>(word: &str, map: &mut A) -> Result<NodeDoes, A::Error> {
    let vocabulary = Vocabulary::get();
    if let Some(body) = vocabulary.triggers.body_of(word) {
        let held = map.next_value_seed(body)?;
        return Ok(NodeDoes::Trigger(Trigger::of(held)));
    }
    if let Some(body) = vocabulary.steps.body_of(word) {
        let held = map.next_value_seed(body)?;
        return Ok(NodeDoes::Step(Step::of(held)));
    }
    let known = vocabulary.trigger_names().chain(vocabulary.step_names());
    Err(de::Error::custom(unknown_name(word, known)))
}

impl JsonSchema for ScriptNode {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ScriptNode")
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        defined_once(generator, "ScriptNode", |generator| {
            let mut beside = Map::new();
            let name = generator.subschema_for::<Option<String>>();
            beside.insert(NAME.to_owned(), Value::from(name));
            let reads = generator.subschema_for::<ValueWires>();
            beside.insert(READS.to_owned(), Value::from(reads));
            let to = generator.subschema_for::<BTreeMap<String, NodeKey>>();
            beside.insert(TO.to_owned(), Value::from(to));
            let vocabulary = Vocabulary::get();
            let mut kinds = vocabulary.triggers.keyed_schemas(generator, &beside);
            kinds.extend(vocabulary.steps.keyed_schemas(generator, &beside));
            json_schema!({ "oneOf": kinds })
        })
    }
}

/// Where a node stands on the diagram of its script, and how the wires that leave it and the value
/// wires that reach it are bent.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeLayout {
    pub at: DiagramPos,
    /// The bends of the wire from each of its dots. Those of the wire an answer or a way of its
    /// fields leads on by stay with that, which has no name to be told by.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bends: BTreeMap<String, Vec<DiagramPos>>,
    /// The bends of the value wires that reach it, by the name it reads the value by and the node
    /// that hands it on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reads: BTreeMap<String, BTreeMap<NodeKey, Vec<DiagramPos>>>,
}

/// A spot of a diagram, right and down from its corner, in points at full size.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramPos(pub i32, pub i32);

/// Whether a trigger of the kind `T` stands in `script` or in those of the routines in `routines`:
/// told from the files alone, so what a thing is by what it answers holds while its script is still
/// being compiled.
pub fn has_trigger<T: TriggerDef>(
    content: &Content,
    script: &Option<Script>,
    routines: &[RoutineUse],
) -> bool {
    let has = |script: &Option<Script>| {
        let mut triggers = script.iter().flat_map(Script::triggers);
        triggers.any(|(_, trigger)| trigger.downcast_ref::<T>().is_some())
    };
    let read = content.table::<RoutineDef>();
    has(script)
        || routines
            .iter()
            .filter_map(|used| read.get(used.routine))
            .any(|routine| has(&routine.script))
}

/// Whether every routine of `routines` was read: until then nothing is known of what a thing that
/// uses them answers.
pub fn routines_read(content: &Content, routines: &[RoutineUse]) -> bool {
    let read = content.table::<RoutineDef>();
    routines.iter().all(|used| read.get(used.routine).is_some())
}
