//! A script as its page knows it: its nodes, where each leads, and what each hands on to those
//! after it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use engine::core::content::serial::TypeTag;
use engine::core::content::{Content, ContentFile, locate};
use engine::core::script::{
    Ask, Behaviour, Dot, Facts, HandedKind, HandedOn, NEXT, NodeDoes, RoutineDef, RunnerKind,
    Script, ScriptNode, ScriptOwner, Variable, Vocabulary, WrittenNode, written_nodes,
};
use engine::field;
use engine::systems::area::AreaModuleKind;
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::systems::skill::{AreaFrom, SkillDef, SkillTarget, Targeting};
use engine::systems::spawner::SpawnerAt;
use serde::Deserialize;
use serde_json::Value;

use super::{held_in, runs_as};
use crate::expression::{self, Comes, ValueHere, ValueIs};
use crate::forms::FormCx;
use crate::project::Project;

/// Every node of a script, in the order they are written in.
#[derive(Default)]
pub(crate) struct PageScript {
    pub nodes: Vec<PageNode>,
    at: HashMap<String, usize>,
    /// What every script of the thing that has it runs as, where that is one kind.
    pub owner: Option<RunnerKind>,
    /// Whether what its nodes hand on is known: the game never loaded while not.
    known: bool,
}

/// A node as its file has it, whether or not the game can read it.
pub(crate) struct PageNode {
    pub key: String,
    pub word: String,
    pub is_trigger: bool,
    /// What its designer calls it.
    pub name: Option<String>,
    /// The dots of its own, each with the node it leads to.
    pub dots: Vec<(String, Option<String>)>,
    /// The ways the things its fields list lead on by, each by where that stands in what the node
    /// says, with the node it leads to.
    pub ways: Vec<(String, Option<String>)>,
    pub reads: Vec<ReadValue>,
    pub hands: Vec<ValueHere>,
}

/// A value a node reads by `name`: what the node at `from` calls `value`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReadValue {
    pub name: String,
    pub from: String,
    pub value: String,
}

/// The node of a script the value at `path` of a page is in, and the thing whose script that is,
/// each by where it stands.
pub(crate) fn node_of(path: &str) -> Option<(&str, String)> {
    let (thing, within) = path.split_once(&nodes_at(""))?;
    let key = within.strip_prefix('/')?.split('/').next()?;
    Some((thing, locate::unescape(key)))
}

/// Whether what stands at `pointer` is a node of a script.
pub(crate) fn is_node(pointer: &str) -> bool {
    node_of(pointer).is_some_and(|(thing, key)| node_at(thing, &key) == pointer)
}

/// The node whose step is written at `pointer`, by where it stands: none where that is a trigger.
pub(crate) fn step_at(pointer: &str) -> Option<String> {
    let (thing, key) = node_of(pointer)?;
    let node = node_at(thing, &key);
    let word = pointer.strip_prefix(&node)?.split('/').nth(1)?;
    let mut steps = Vocabulary::get().step_names();
    steps.any(|step| step == word).then_some(node)
}

/// Where the nodes of the script of the thing at `path` stand.
pub(super) fn nodes_at(path: &str) -> String {
    format!(
        "{path}{}{}",
        field!(Behaviour, script),
        field!(Script, nodes)
    )
}

/// Where the node at `key` of the script of the thing at `path` stands.
pub(crate) fn node_at(path: &str, key: &str) -> String {
    format!("{}/{}", nodes_at(path), locate::escape(key))
}

impl PageScript {
    /// The script of the thing at `path` of the page, where it has one.
    pub fn of(cx: &mut FormCx, path: &str) -> Arc<PageScript> {
        let project = cx.project;
        let key = cx.row_key.clone().unwrap_or_default();
        let owner = runs_as(cx, path);
        let placed = cx.placed.clone().filter(|(at, _)| at == path);
        cx.state.script(project, (&key, path), |project| {
            let thing = match placed {
                Some((_, module)) => Some(module),
                None => project
                    .laid_json(&key)
                    .and_then(|laid| laid.pointer(path).cloned()),
            };
            let table = cx.row_table.as_deref().unwrap_or_default();
            thing.map_or_else(PageScript::default, |thing| {
                PageScript::read(project, table, &thing, owner)
            })
        })
    }

    fn read(
        project: &Project,
        table: &str,
        thing: &Value,
        owner: Option<RunnerKind>,
    ) -> PageScript {
        let Some(script) = thing.pointer(field!(Behaviour, script)) else {
            return PageScript::default();
        };
        let reader = project.reader();
        let content = project.content.as_ref();
        let asks = (table == RoutineDef::TABLE).then(|| asks_of(project, thing));
        let handing = Handing {
            content,
            facts: facts_of(table, thing),
            inputs: inputs_of(project, table, thing),
            asks,
            owner,
        };
        let mut read = Vec::new();
        let mut nodes: Vec<PageNode> = Vec::new();
        for (key, node) in written_nodes(script) {
            let whole = reader.from_json::<ScriptNode>(node.value).ok();
            nodes.push(page_node(key, node, whole.as_ref(), owner));
            read.push(whole);
        }
        let at = (nodes.iter().enumerate())
            .map(|(index, node)| (node.key.clone(), index))
            .collect();
        let mut script = PageScript {
            nodes,
            at,
            owner,
            known: content.is_some(),
        };
        let mut handed: Vec<Vec<HandedOn>> = (read.iter())
            .map(|node| node.as_ref().map_or_else(Vec::new, |node| handing.by(node)))
            .collect();
        // What is kept is of the type of the formula it is kept by, which may read what a node
        // before it keeps.
        let mut waiting: Vec<(usize, HandedOn)> = Vec::new();
        for (index, handed) in handed.iter_mut().enumerate() {
            for value in std::mem::take(handed) {
                if let HandedKind::Kept(_) = value.kind {
                    waiting.push((index, value));
                    continue;
                }
                script.nodes[index].hands.extend(ValueHere::of(value));
            }
        }
        let order: Vec<usize> = (script.in_order().iter())
            .map(|node| script.at[&node.key])
            .collect();
        waiting.sort_by_key(|(index, _)| order.iter().position(|read| read == index));
        for (index, value) in &waiting {
            let HandedKind::Kept(formula) = &value.kind else {
                continue;
            };
            let tree = reader.to_json(formula).unwrap_or_default();
            let comes = script.comes(project, *index, &tree);
            script.nodes[*index].hands.push(ValueHere {
                name: value.name.to_string(),
                is: ValueIs::Of(comes),
            });
        }
        script
    }

    pub fn node(&self, key: &str) -> Option<&PageNode> {
        self.at.get(key).map(|index| &self.nodes[*index])
    }

    /// The values the node at `key` reads, by the names it reads them by: none where nothing tells
    /// what one of them is.
    pub fn values_at(&self, key: &str) -> Option<Vec<ValueHere>> {
        let node = self.node(key).filter(|_| self.known)?;
        Some(self.values_of(node))
    }

    fn values_of(&self, node: &PageNode) -> Vec<ValueHere> {
        let mut values: Vec<ValueHere> = Vec::new();
        for read in &node.reads {
            let handed = self.node(&read.from).and_then(|from| {
                let mut hands = from.hands.iter();
                hands.find(|handed| handed.name == read.value)
            });
            let is = handed.map_or(ValueIs::Of(Comes::Anything), |handed| handed.is.clone());
            match values.iter_mut().find(|value| value.name == read.name) {
                Some(value) => value.is = either(value.is.clone(), is),
                None => values.push(ValueHere {
                    name: read.name.clone(),
                    is,
                }),
            }
        }
        values
    }

    /// What `tree`, which the node at `index` says, comes to.
    fn comes(&self, project: &Project, index: usize, tree: &Value) -> Comes {
        let things = |table: &str| project.names_of(table);
        let names = expression::Names {
            holds: &|table, key| held_in(project, table, key),
            values: Some(self.values_of(&self.nodes[index])),
            owner: self.owner,
            ..expression::Names::among(&things)
        };
        names.comes(tree)
    }

    /// The nodes as they are read from top to bottom: from each trigger in turn along the first
    /// way each node leads on by, then along its others, a node once, and those nothing leads to
    /// last.
    pub fn in_order(&self) -> Vec<&PageNode> {
        let mut read = Vec::new();
        let mut seen = HashSet::new();
        let triggers = self.nodes.iter().filter(|node| node.is_trigger);
        for from in triggers.chain(&self.nodes) {
            let mut coming = vec![from];
            while let Some(node) = coming.pop() {
                if !seen.insert(node.key.as_str()) {
                    continue;
                }
                read.push(node);
                let leads = node.leads_to().filter_map(|to| self.node(to));
                let leads: Vec<&PageNode> = leads.collect();
                coming.extend(leads.into_iter().rev());
            }
        }
        read
    }
}

impl PageNode {
    /// The nodes it leads to, by its own dots first.
    pub fn leads_to(&self) -> impl Iterator<Item = &str> {
        let ways = self.dots.iter().chain(&self.ways);
        ways.filter_map(|(_, to)| to.as_deref())
    }
}

/// What the page of a node tells of it, `whole` being the node where the game can read it.
fn page_node(
    key: &str,
    node: WrittenNode,
    whole: Option<&ScriptNode>,
    owner: Option<RunnerKind>,
) -> PageNode {
    let known = Vocabulary::get();
    let is_trigger = node.is_trigger();
    let has: Vec<&str> = match whole {
        Some(whole) => whole.dots(owner.unwrap_or(RunnerKind::ANY)),
        None if is_trigger => vec![NEXT],
        None if known.step_names().any(|step| step == node.word) => {
            let dots = known.step_dots(node.word).iter();
            dots.filter_map(|dot| match dot {
                Dot::Always(dot) => Some(*dot),
                Dot::Sometimes(_) | Dot::Each(_) => None,
            })
            .collect()
        }
        None => Vec::new(),
    };
    let stated = node.dots().filter(|dot| !has.contains(dot));
    let dots: Vec<&str> = has.iter().copied().chain(stated).collect();
    let to = |to: Option<&str>| to.map(str::to_owned);
    PageNode {
        key: key.to_owned(),
        word: node.word.to_owned(),
        is_trigger,
        name: node.name().map(str::to_owned),
        dots: (dots.into_iter())
            .map(|dot| (dot.to_owned(), to(node.to(dot))))
            .collect(),
        ways: (node.ways().into_iter())
            .map(|(at, leads)| (at, to(leads)))
            .collect(),
        reads: (node.reads())
            .map(|(name, from, value)| ReadValue {
                name: name.to_owned(),
                from: from.to_owned(),
                value: value.to_owned(),
            })
            .collect(),
        hands: Vec::new(),
    }
}

/// Tells what the nodes of a thing's script hand on.
struct Handing<'a> {
    content: Option<&'a Content>,
    facts: Facts,
    inputs: BTreeMap<String, Variable>,
    /// What the routine asks for, where it is one's script.
    asks: Option<BTreeMap<String, Ask>>,
    owner: Option<RunnerKind>,
}

impl Handing<'_> {
    fn by(&self, node: &ScriptNode) -> Vec<HandedOn> {
        let Some(content) = self.content else {
            return Vec::new();
        };
        let known = Vocabulary::get();
        // A trigger of a routine nothing tells the users of tells what it does for the first kind
        // that has it.
        let kind = self.owner.or_else(|| match &node.does {
            NodeDoes::Trigger(trigger) => known.trigger_owners(trigger.name()).first().copied(),
            NodeDoes::Step(step) => known.step_owners(step.name()).first().copied(),
        });
        let owner = ScriptOwner {
            content,
            kind: kind.unwrap_or(RunnerKind::ANY),
            facts: &self.facts,
            inputs: &self.inputs,
        };
        node.hands_on(&owner, self.asks.as_ref())
    }
}

/// What a feature knows of `thing`, one of `table`, that tells what its triggers hand on.
pub(super) fn facts_of(table: &str, thing: &Value) -> Facts {
    let known = Facts::default();
    if table == SkillDef::TABLE {
        return match aim_of(thing) {
            Some(aim) => known.with(aim),
            None => known,
        };
    }
    let is_life = TypeTag::of_json(thing).is_some_and(|kind| kind == AreaModuleKind::Life.tag());
    if is_life {
        known.with(SpawnerAt(0))
    } else {
        known
    }
}

/// How `skill` is aimed where it is used.
fn aim_of(skill: &Value) -> Option<Targeting> {
    let target = skill.pointer(field!(SkillDef, target))?;
    let from = skill.pointer(field!(SkillDef, area_from));
    let from = from.and_then(|from| AreaFrom::deserialize(from).ok());
    Some(Targeting::of(
        SkillTarget::deserialize(target).ok()?,
        skill.pointer(field!(SkillDef, area)).is_some(),
        from.unwrap_or_default(),
    ))
}

/// What the routine `thing` asks for, each read by itself: another may still lack a value.
fn asks_of(project: &Project, thing: &Value) -> BTreeMap<String, Ask> {
    let asks = thing.pointer(field!(RoutineDef, asks));
    let asks = asks.and_then(Value::as_object).into_iter().flatten();
    let reader = project.reader();
    asks.filter_map(|(name, ask)| Some((name.clone(), reader.from_json(ask).ok()?)))
        .collect()
}

/// What is typed after the command `thing`, where it is one, each input read by itself.
fn inputs_of(project: &Project, table: &str, thing: &Value) -> BTreeMap<String, Variable> {
    if table != TerminalCommandDef::TABLE {
        return BTreeMap::new();
    }
    let inputs = thing.pointer(field!(TerminalCommandDef, inputs));
    let inputs = inputs.and_then(Value::as_array).into_iter().flatten();
    let reader = project.reader();
    let read = inputs.filter_map(|input| reader.from_json::<CommandInputDef>(input).ok());
    read.map(|input| (input.name, input.takes.variable()))
        .collect()
}

/// What may be read where two nodes hand on what is read by one name.
fn either(one: ValueIs, other: ValueIs) -> ValueIs {
    match (one, other) {
        (ValueIs::Of(one), ValueIs::Of(other)) => ValueIs::Of(one.or(other)),
        (ValueIs::Said(mut words), ValueIs::Said(more)) => {
            let new: Vec<String> = more
                .into_iter()
                .filter(|word| !words.contains(word))
                .collect();
            words.extend(new);
            ValueIs::Said(words)
        }
        (one, _) => one,
    }
}
