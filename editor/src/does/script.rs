//! A script as its page knows it: its nodes, where each leads, and what each hands on to those
//! after it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use engine::core::content::serial::TypeTag;
use engine::core::content::{Content, ContentFile, FolderReader, locate};
use engine::core::script::{
    Ask, Behaviour, Dot, Facts, HandedKind, HandedOn, NEXT, RoutineDef, RunnerKind, Script,
    ScriptNode, ScriptOwner, ValueType, Variable, Vocabulary, WrittenNode, dot_at, written_nodes,
};
use engine::systems::area::AreaModuleKind;
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::systems::skill::{AreaFrom, SkillDef, SkillTarget, Targeting};
use engine::systems::spawner::LifeOf;
use engine::{field, field_name};
use serde::Deserialize;
use serde_json::Value;

use super::wiring::about;
use super::{held_in, runs_as};
use crate::expression::{self, Comes, ValueHere, ValueIs};
use crate::forms::FormCx;
use crate::project::Project;
use crate::schema::{self, SchemaKind};

/// Every node of a script, in the order they are written in.
#[derive(Default)]
pub(crate) struct PageScript {
    pub nodes: Vec<PageNode>,
    at: HashMap<String, usize>,
    /// What every script of the thing that has it runs as, where that is one kind.
    pub owner: Option<RunnerKind>,
    /// Whether what its nodes hand on is known: the game never loaded while not.
    known: bool,
    /// What a trigger may call whom it is about.
    people: HashSet<String>,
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
    /// The names it reads values by, those among them that no node hands on yet.
    pub read_names: Vec<String>,
    pub hands: Vec<HandedValue>,
    /// Whether the game can read it: one it can't may hand on more than is told of.
    reads_whole: bool,
    reaching: OnceLock<Vec<ReachingValue>>,
}

/// A value a node hands on.
pub(crate) struct HandedValue {
    pub here: ValueHere,
    /// The one dot it is handed on by, where it is not by every one.
    pub on: Option<&'static str>,
    /// Whether it is there whichever way the script came.
    for_good: bool,
}

impl ReachingValue {
    /// Whether it is someone, or several.
    pub fn is_someone(&self) -> bool {
        is_someone(&self.here)
    }
}

fn is_someone(value: &ValueHere) -> bool {
    let someone = [ValueType::Actor, ValueType::Actors];
    matches!(&value.is, ValueIs::Of(Comes::To(types))
        if !types.is_empty() && types.iter().all(|ty| someone.contains(ty)))
}

/// A value that every way to a node hands on, by the name it would be read by there, with each node
/// that hands it on and what that calls it.
pub(crate) struct ReachingValue {
    pub here: ValueHere,
    pub from: Vec<(String, String)>,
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

/// The node that what stands at `pointer` is a part of, by where the node stands.
pub(crate) fn node_around(pointer: &str) -> Option<String> {
    let (thing, key) = node_of(pointer)?;
    Some(node_at(thing, &key))
}

/// The node whose step is written at `pointer`, by where it stands: none where that is a trigger.
pub(crate) fn step_at(pointer: &str) -> Option<String> {
    let node = node_around(pointer)?;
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

impl PageScript {
    /// The script of the thing at `path` of the page, where it has one.
    pub fn of(cx: &mut FormCx, path: &str) -> Arc<PageScript> {
        let project = cx.project;
        let key = cx.row_key.clone().unwrap_or_default();
        let owner = runs_as(cx, path);
        let thing = cx.thing();
        cx.state.script(project, (&key, path), |project| {
            let table = cx.row_table.as_deref().unwrap_or_default();
            let read = |thing: &Value| PageScript::read(project, table, thing, owner);
            thing.holds(project, path, read).unwrap_or_default()
        })
    }

    /// The script `thing`, one of `table` that runs as `owner`, holds.
    pub fn read(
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
            read.push(handing.by(&reader, &node, whole.as_ref()));
        }
        let at = (nodes.iter().enumerate())
            .map(|(index, node)| (node.key.clone(), index))
            .collect();
        let mut script = PageScript {
            nodes,
            at,
            owner,
            known: content.is_some(),
            people: handing.people(),
        };
        // What is kept is of the type of the formula it is kept by, which may read what a node
        // before it keeps.
        let mut waiting: Vec<(usize, HandedOn)> = Vec::new();
        for (index, handed) in read.into_iter().enumerate() {
            for value in handed {
                if let HandedKind::Kept(_) = value.kind {
                    waiting.push((index, value));
                    continue;
                }
                script.nodes[index].hands.extend(HandedValue::of(value));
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
            let comes = formula.as_ref().map_or(Comes::Anything, |formula| {
                let tree = reader.to_json(formula).unwrap_or_default();
                script.comes(project, *index, &tree)
            });
            script.nodes[*index].hands.push(HandedValue {
                here: ValueHere {
                    name: value.name.to_string(),
                    is: ValueIs::Of(comes),
                    means: value.means,
                },
                on: value.on,
                for_good: value.is_for_good(),
            });
        }
        script
    }

    pub fn node(&self, key: &str) -> Option<&PageNode> {
        self.at.get(key).map(|index| &self.nodes[*index])
    }

    /// The values a line of the node at `key` can name: those it reads, and those every way there
    /// hands on. None where nothing tells what one of them is.
    pub fn values_at(&self, key: &str) -> Option<Vec<ValueHere>> {
        let node = self.node(key).filter(|_| self.known)?;
        let mut values = self.values_of(node);
        for reaching in self.reaching(node) {
            if !values.iter().any(|value| value.name == reaching.here.name) {
                values.push(reaching.here.clone());
            }
        }
        Some(values)
    }

    /// Whether the node at `key` reads one of `names` from no node, though every way there hands
    /// that on.
    pub fn waits_for(&self, key: &str, names: &[String]) -> bool {
        self.node(key).is_some_and(|node| {
            let mut reaching = self.reaching(node).iter();
            reaching.any(|known| {
                let name = &known.here.name;
                names.contains(name) && node.reads_by(name).is_empty()
            })
        })
    }

    fn values_of(&self, node: &PageNode) -> Vec<ValueHere> {
        let mut values: Vec<ValueHere> = Vec::new();
        for read in &node.reads {
            let handed = self
                .node(&read.from)
                .and_then(|from| from.handed(&read.value).map(|handed| &handed.here));
            let is = handed.map_or(ValueIs::Of(Comes::Anything), |handed| handed.is.clone());
            match values.iter_mut().find(|value| value.name == read.name) {
                Some(value) => value.is = either(value.is.clone(), is),
                None => values.push(ValueHere {
                    name: read.name.clone(),
                    is,
                    means: handed.map_or("", |handed| handed.means),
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

/// How values come to the nodes that read them.
impl PageScript {
    /// The nodes a way leads to from the one at `from`, that one among them.
    fn after<'s>(&'s self, from: &'s PageNode) -> HashSet<&'s str> {
        self.after_but(from, &|_, _| false)
    }

    /// The nodes a way leads to from the one at `from` by no wire that is `stopped`, that one among
    /// them.
    fn after_but<'s>(
        &'s self,
        from: &'s PageNode,
        stopped: &dyn Fn(&PageNode, &str) -> bool,
    ) -> HashSet<&'s str> {
        let mut after = HashSet::new();
        let mut coming = vec![from];
        while let Some(node) = coming.pop() {
            if after.insert(node.key.as_str()) {
                let on = node.wires().filter(|(at, _)| !stopped(node, at));
                coming.extend(on.filter_map(|(_, to)| self.node(to)));
            }
        }
        after
    }

    /// The triggers a way leads from to `node`.
    fn begun_by<'s>(&'s self, node: &'s PageNode) -> Vec<&'s PageNode> {
        let triggers = self.nodes.iter().filter(|other| other.is_trigger);
        triggers
            .filter(|trigger| self.after(trigger).contains(node.key.as_str()))
            .collect()
    }

    /// Whether every way from `trigger` to `node` hands on one of the values `from` tells of.
    fn hands_on(&self, trigger: &PageNode, node: &PageNode, from: &[(String, String)]) -> bool {
        let for_good = from.iter().any(|from| {
            let handed = self.handed(from);
            handed.is_some_and(|handed| handed.for_good)
        });
        let stopped = |at: &PageNode, wire: &str| {
            let here = from.iter().find(|(key, _)| *key == at.key);
            here.is_some_and(|(_, value)| match at.handed(value) {
                Some(handed) => handed.on.is_none_or(|on| dot_at(on) == wire),
                None => at.may_hand(value),
            })
        };
        for_good
            || !self
                .after_but(trigger, &stopped)
                .contains(node.key.as_str())
    }

    /// What `node` reads from nodes that hand it on: a wire each.
    pub fn reads_wired<'s>(&'s self, node: &'s PageNode) -> impl Iterator<Item = &'s ReadValue> {
        let mut reads = node.reads.iter().collect::<Vec<_>>();
        reads.retain(|read| {
            let from = self.node(&read.from);
            from.is_some_and(|from| from.handed(&read.value).is_some())
        });
        reads.into_iter()
    }

    /// Whether every way to `node` hands on one of the values `from` tells of.
    fn comes_everywhere(&self, node: &PageNode, from: &[(String, String)]) -> bool {
        let triggers = self.begun_by(node);
        let mut each = triggers.iter();
        !triggers.is_empty() && each.all(|trigger| self.hands_on(trigger, node, from))
    }

    /// The values every way to `node` hands on.
    pub fn reaching<'s>(&'s self, node: &'s PageNode) -> &'s [ReachingValue] {
        node.reaching.get_or_init(|| {
            let triggers = self.begun_by(node);
            let Some(first) = triggers.first() else {
                return Vec::new();
            };
            let leads_here = |from: &&PageNode| {
                from.key != node.key && self.after(from).contains(node.key.as_str())
            };
            let before: Vec<&PageNode> = self.nodes.iter().filter(leads_here).collect();
            let mut reaching: Vec<ReachingValue> = Vec::new();
            for handed in before.iter().flat_map(|from| &from.hands) {
                let name = &handed.here.name;
                if reaching.iter().any(|known| known.here.name == *name) {
                    continue;
                }
                let hand = before.iter().filter(|from| from.handed(name).is_some());
                let from: Vec<(String, String)> =
                    hand.map(|from| (from.key.clone(), name.clone())).collect();
                if self.comes_everywhere(node, &from) {
                    let here = handed.here.clone();
                    reaching.push(ReachingValue { here, from });
                }
            }
            // Whom each trigger is about goes by the name of the first, where they differ in it.
            let people = triggers.iter().map(|trigger| {
                let person = trigger.person()?.here.name.clone();
                Some((trigger.key.clone(), person))
            });
            if let Some(from) = people.collect::<Option<Vec<_>>>()
                && let Some(person) = first.person()
                && !(reaching.iter()).any(|known| known.here.name == person.here.name)
            {
                let here = person.here.clone();
                reaching.push(ReachingValue { here, from });
            }
            reaching
        })
    }

    fn handed(&self, (from, value): &(String, String)) -> Option<&HandedValue> {
        self.node(from)?.handed(value)
    }

    /// Where `node` reads something by `name` from, once it reads that from `new` too: beside the
    /// nodes it does already those that hand the same on along the ways `new` is on none of. None
    /// where the game would refuse it.
    pub fn joined(
        &self,
        node: &PageNode,
        name: &str,
        new: &(String, String),
    ) -> Option<Vec<(String, String)>> {
        let added = self.handed(new)?;
        let is_same = |from: &(String, String)| {
            self.handed(from).is_some_and(|handed| {
                handed.for_good == added.for_good && handed.here.is_read_as(&added.here)
            })
        };
        let mut from = node.reads_by(name);
        from.retain(|(key, _)| *key != new.0);
        from.push(new.clone());
        if !self.comes_everywhere(node, &from) {
            let reaching = self.reaching(node).iter();
            let mut alike = reaching.filter(|known| known.from.contains(new));
            for beside in &alike.next()?.from {
                if !from.iter().any(|(key, _)| *key == beside.0) {
                    from.push(beside.clone());
                }
            }
        }
        (self.comes_before(node, new) && from.iter().all(is_same)).then_some(from)
    }

    fn comes_before(&self, node: &PageNode, (from, _): &(String, String)) -> bool {
        let leads_here = |from: &PageNode| self.after(from).contains(node.key.as_str());
        *from != node.key && self.node(from).is_some_and(leads_here)
    }

    /// The name `node` reads the value `new` by, and where it reads that from, once it was handed
    /// to it: the name it reads it by already, or else what whoever hands it on calls it. None
    /// where the game would refuse it.
    pub fn handed_to(
        &self,
        node: &PageNode,
        new: &(String, String),
    ) -> Option<(ValueHere, Vec<(String, String)>)> {
        let is_new = |read: &&ReadValue| read.from == new.0 && read.value == new.1;
        let name = match node.reads.iter().find(is_new) {
            Some(read) => read.name.clone(),
            None => {
                // What it reads along some of the ways there only waits for the rest of them.
                let taken = |name: &String| {
                    node.read_names.contains(name)
                        && self.comes_everywhere(node, &node.reads_by(name))
                };
                let nth = (2..).map(|nth| format!("{}_{nth}", new.1));
                let mut names = std::iter::once(new.1.clone()).chain(nth);
                names.find(|name| !taken(name))?
            }
        };
        let from = self.joined(node, &name, new)?;
        let here = self.handed(new)?.here.clone();
        Some((ValueHere { name, ..here }, from))
    }

    /// The nodes that hand on what `node` reads by `name` as its wires now lead there: those that
    /// did, or may once the game can read them, and beside them whom each trigger that hands on none
    /// of it is about. None at all where some way there hands nothing on, and as they were, but for
    /// those that are gone, where nothing tells what is handed on or no trigger leads there.
    pub fn followed(&self, node: &PageNode, name: &str) -> Vec<(String, String)> {
        let mut from = node.reads_by(name);
        from.retain(|(key, _)| self.node(key).is_some());
        let triggers = self.begun_by(node);
        if triggers.is_empty() || !self.known {
            return from;
        }
        from.retain(|(key, value)| self.node(key).is_some_and(|from| from.may_hand(value)));
        let is_someone =
            |from: &(String, String)| self.handed(from).is_some_and(HandedValue::is_someone);
        let is_person = from.iter().any(is_someone) || self.people.contains(name);
        from.retain(|(key, value)| {
            let source = self.node(key);
            source.is_some_and(|source| {
                source.handed(value).is_some_and(|handed| handed.for_good)
                    || self.after(source).contains(node.key.as_str())
            })
        });
        for trigger in triggers {
            if self.hands_on(trigger, node, &from) {
                continue;
            }
            let person = trigger.person().filter(|_| is_person);
            match trigger.handed(name).or(person) {
                Some(value) => from.push((trigger.key.clone(), value.here.name.clone())),
                None => {
                    let reaching = self.reaching(node).iter();
                    let mut named = reaching.filter(|known| known.here.name == name);
                    return named
                        .next()
                        .map_or_else(Vec::new, |known| known.from.clone());
                }
            }
        }
        from
    }
}

impl PageNode {
    /// Where it reads something by `name` from: each node with what that calls it.
    pub fn reads_by(&self, name: &str) -> Vec<(String, String)> {
        let reads = self.reads.iter().filter(|read| read.name == name);
        reads
            .map(|read| (read.from.clone(), read.value.clone()))
            .collect()
    }

    /// The nodes it leads to, by its own dots first.
    pub fn leads_to(&self) -> impl Iterator<Item = &str> {
        let ways = self.dots.iter().chain(&self.ways);
        ways.filter_map(|(_, to)| to.as_deref())
    }

    /// Every way it goes on by, each a pointer from the node to where it says where that leads, with
    /// the node it leads to.
    pub fn wires(&self) -> impl Iterator<Item = (String, &str)> {
        let own = self.dots.iter().map(|(dot, to)| (dot_at(dot), to));
        let ways = self.ways.iter();
        let ways = ways.map(|(at, to)| (way_at(&self.word, at), to));
        own.chain(ways)
            .filter_map(|(at, to)| Some((at, to.as_deref()?)))
    }

    pub fn handed(&self, value: &str) -> Option<&HandedValue> {
        self.hands.iter().find(|handed| handed.here.name == value)
    }

    /// Whether it hands on `value`, or may once the game can read it.
    fn may_hand(&self, value: &str) -> bool {
        self.handed(value).is_some() || !self.reads_whole
    }

    /// What it calls whom it is about, where it is about anyone.
    fn person(&self) -> Option<&HandedValue> {
        self.hands.iter().find(|handed| handed.is_someone())
    }
}

/// Where the thing at `at` of what a node written with `word` says tells where it leads, as a
/// pointer from the node.
pub(super) fn way_at(word: &str, at: &str) -> String {
    format!(
        "/{}{at}/{}",
        locate::escape(word),
        field_name!(ScriptNode, to)
    )
}

impl HandedValue {
    fn of(handed: HandedOn) -> Option<HandedValue> {
        let (on, for_good) = (handed.on, handed.is_for_good());
        Some(HandedValue {
            here: ValueHere::of(handed)?,
            on,
            for_good,
        })
    }

    fn is_someone(&self) -> bool {
        is_someone(&self.here)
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
        read_names: node.read_names().map(str::to_owned).collect(),
        reads: (node.reads())
            .map(|(name, from, value)| ReadValue {
                name: name.to_owned(),
                from: from.to_owned(),
                value: value.to_owned(),
            })
            .collect(),
        hands: Vec::new(),
        reads_whole: whole.is_some(),
        reaching: OnceLock::new(),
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
    /// What the triggers a script of the thing can have may call whom they are about.
    fn people(&self) -> HashSet<String> {
        let (Some(content), Some(kind)) = (self.content, self.owner) else {
            return HashSet::new();
        };
        let words = Vocabulary::get().trigger_names();
        let about = words.filter_map(|word| about(content, word, kind, &self.facts));
        about.map(|(name, _)| name).collect()
    }

    /// What `node` hands on, `whole` being it where the game can read it.
    fn by(
        &self,
        reader: &FolderReader,
        node: &WrittenNode,
        whole: Option<&ScriptNode>,
    ) -> Vec<HandedOn> {
        let Some(content) = self.content else {
            return Vec::new();
        };
        let known = Vocabulary::get();
        // A trigger of a routine nothing tells the users of tells what it does for the first kind
        // that has it.
        let kind = self.owner.or_else(|| {
            let owners = if node.is_trigger() {
                known.trigger_owners(node.word)
            } else if known.step_names().any(|step| step == node.word) {
                known.step_owners(node.word)
            } else {
                &[]
            };
            owners.first().copied()
        });
        let owner = ScriptOwner {
            content,
            kind: kind.unwrap_or(RunnerKind::ANY),
            facts: &self.facts,
            inputs: &self.inputs,
        };
        let asks = self.asks.as_ref();
        match whole {
            Some(whole) => whole.hands_on(&owner, asks),
            None => node.hands_so_far(reader, &owner, asks),
        }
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
        known.with(LifeOf::default())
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
