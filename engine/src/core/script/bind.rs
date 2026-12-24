use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::compile::{Compiler, OwnerRow, Procedure, Scripts, compile_lowered, compile_nodes};
use super::formula::Formula;
use super::lower::{Behaving, Facts, Lowered, Me, StepFault, Them, lower_behaviour, lower_formula};
use super::steps::Behaviour;
use super::vocabulary::Vocabulary;
use super::{Expr, Instances, Node, Owner, RunnerKind, ScriptError, ValueType, Variable};
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, ContentRegistry, ContentScope, LoadStep,
    Loading, fields_file,
};
use bevy_ecs::prelude::Resource;
use bevy_ecs::prelude::World;

/// A kind of thing whose files say what it does.
pub trait BehavingRow: ContentFile {
    const OWNER: RunnerKind;

    fn behaviour(&self) -> Behaviour;

    /// What its own fields tell the lowering of its steps.
    fn facts(&self, _content: &Content, _id: ContentId<Self>) -> Facts {
        Facts::default()
    }
}

impl OwnerRow {
    pub fn of_row<Row: BehavingRow>(id: ContentId<Row>) -> OwnerRow {
        OwnerRow {
            kind: Row::OWNER,
            row: id.raw(),
            object: None,
        }
    }
}

impl<'a> Behaving<'a> {
    /// The thing `id` as what does something, with the `facts` its fields tell.
    pub fn of_row<Row: BehavingRow>(
        content: &'a Content,
        id: ContentId<Row>,
        facts: Facts,
    ) -> Behaving<'a> {
        let path = id.path(content);
        Behaving {
            content,
            row: OwnerRow::of_row(id),
            site: ScriptSite {
                file: fields_file(path),
                pointer: String::new(),
            },
            label: owner_label(path, None),
            identity: id.identity(content).to_owned(),
            inputs: BTreeMap::<String, Variable>::new(),
            facts,
        }
    }
}

/// Where a script is written: the file and the place in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScriptSite {
    pub file: String,
    pub pointer: String,
}

/// How a feature compiles what the things it owns do as the game loads.
pub type Binder = fn(&mut Loading, &Content, &mut Bind);

/// What was compiled so far as the game loads, and what refused to compile.
#[derive(Default)]
pub struct Bind {
    all: HashMap<OwnerRow, Vec<Arc<Procedure>>>,
    lowered: HashMap<OwnerRow, Vec<Arc<Lowered>>>,
    conditions: HashMap<(OwnerRow, &'static str), Expr>,
    refused: Vec<(ScriptSite, ContentProblem)>,
}

/// What the steps of every owner that says what it does in steps were lowered to as the game
/// loaded: its rows and each of its headings, in the order it holds them.
#[derive(Resource, Clone, Default)]
pub struct LoweredOwners(Arc<HashMap<OwnerRow, Vec<Arc<Lowered>>>>);

impl LoweredOwners {
    pub fn of(&self, row: OwnerRow) -> &[Arc<Lowered>] {
        self.0.get(&row).map_or(&[], Vec::as_slice)
    }

    /// Every node the steps of the game were lowered to, those of the topics they run among them,
    /// in the order of the files they are written in. A step several owners do, as things do what
    /// their prop does, is there once.
    pub fn nodes(&self) -> Vec<LoweredNode<'_>> {
        let mut todo: Vec<&Arc<Lowered>> = self.0.values().flatten().collect();
        let mut seen = HashSet::new();
        let mut nodes = Vec::new();
        while let Some(lowered) = todo.pop() {
            if !seen.insert(Arc::as_ptr(lowered)) {
                continue;
            }
            for (name, node) in &lowered.nodes {
                if let Node::RunTopic(run) = node {
                    todo.push(&run.callee);
                }
                nodes.push(LoweredNode {
                    label: &lowered.label,
                    name,
                    node,
                    site: lowered.sites.get(name),
                });
            }
        }
        nodes.sort_by_key(|node| (node.site, node.name, node.label));
        nodes.dedup_by_key(|node| (node.site.is_some(), node.site, node.name));
        nodes
    }
}

/// A node the steps of an owner were lowered to.
pub struct LoweredNode<'l> {
    /// What errors call its owner.
    pub label: &'l str,
    name: &'l str,
    pub node: &'l Node,
    /// The step it comes from.
    pub site: Option<&'l ScriptSite>,
}

/// The conditions things state by themselves in a field of their own, apart from any list: each
/// a formula where *me* is whoever it is asked of, lowered as the game loads.
#[derive(Resource, Clone, Default)]
pub struct Conditions(Arc<HashMap<(OwnerRow, &'static str), Expr>>);

impl Conditions {
    /// What the field `field` of `row` asks, where it asks anything.
    pub fn of(&self, row: OwnerRow, field: &'static str) -> Option<&Expr> {
        self.0.get(&(row, field))
    }
}

impl Bind {
    /// Lowers the condition the thing `behaving` states in its field `field`, asked of whoever is
    /// its *me*, apart from what the thing does. Tells whether it can be asked.
    pub fn judge(&mut self, behaving: &Behaving, field: &'static str, condition: &Formula) -> bool {
        let pointer = format!("/{field}");
        let lowered = lower_formula(behaving, &pointer, condition, Me::Subject, Them::Nobody);
        let asked = self.asked(
            behaving,
            &pointer,
            lowered,
            Compiler::standalone(behaving.content),
        );
        let judged = asked.is_some();
        self.conditions
            .extend(asked.map(|asked| ((behaving.row, field), asked)));
        judged
    }

    /// Holds a condition at `pointer` in the file of `behaving`, whose *me* is the thing itself
    /// and whose *them* whoever it acts on, to what a condition can be there, where no list may
    /// read it. Tells whether it can be asked.
    pub fn check_condition(
        &mut self,
        behaving: &Behaving,
        pointer: &str,
        condition: &Formula,
    ) -> bool {
        let lowered = lower_formula(behaving, pointer, condition, Me::Owner, Them::Subject);
        let compiler = Compiler::of_owner(behaving.content, behaving.row);
        self.asked(behaving, pointer, lowered, compiler).is_some()
    }

    /// The tree a condition at `pointer` was lowered to, where it answers yes or no as `compiler`
    /// reads it: what keeps it from that is told there.
    fn asked(
        &mut self,
        behaving: &Behaving,
        pointer: &str,
        lowered: Result<Expr, Vec<StepFault>>,
        compiler: Compiler,
    ) -> Option<Expr> {
        let judged = lowered.and_then(|tree| {
            let mut compiler = compiler;
            match compiler.expr(&tree, ValueType::Boolean).map(|_| ()) {
                Ok(()) => Ok(tree),
                Err(fault) => Err(vec![StepFault {
                    rule: fault.rule,
                    site: ScriptSite {
                        file: behaving.site.file.clone(),
                        pointer: format!("{}{pointer}", behaving.site.pointer),
                    },
                    expected: fault.expected,
                    lacking: false,
                }]),
            }
        });
        judged.map_err(|faults| self.fault(behaving, faults)).ok()
    }

    fn fault(&mut self, behaving: &Behaving, faults: Vec<StepFault>) {
        self.refused.extend(faults.into_iter().map(|fault| {
            let problem = fault_problem(&behaving.label, &fault);
            (fault.site, problem)
        }));
    }

    /// Lowers and compiles what `behaving` does. Tells whether it all compiled: a thing whose
    /// steps don't has failed, so the rules about what it does leave it to its own errors.
    pub fn behave(&mut self, behaving: &Behaving, behaviour: &Behaviour) -> bool {
        if behaviour.is_empty() {
            return true;
        }
        let lowered = match lower_behaviour(behaving, behaviour) {
            Ok(lowered) => lowered,
            Err(faults) => {
                self.fault(behaving, faults);
                return false;
            }
        };
        let told = BTreeMap::new();
        let mut procedures = Vec::new();
        let mut compiled = true;
        for heading in &lowered {
            match compile_lowered(
                behaving.content,
                behaving.row,
                &behaving.label,
                heading,
                &told,
            ) {
                Ok(procedure) => procedures.push(procedure),
                Err(error) => {
                    compiled = false;
                    self.refused
                        .push(error_at_step(&behaving.site, heading, error));
                }
            }
        }
        if compiled {
            self.all.entry(behaving.row).or_default().extend(procedures);
            self.keep_lowered(behaving.row, lowered);
        }
        compiled
    }

    /// Keeps what the steps of `row` were lowered to, for whoever compiles or reads them later.
    pub fn keep_lowered(&mut self, row: OwnerRow, lowered: Vec<Arc<Lowered>>) {
        self.lowered.entry(row).or_default().extend(lowered);
    }

    /// Refuses what is written at `site`.
    pub fn refuse(&mut self, site: ScriptSite, problem: ContentProblem) {
        self.refused.push((site, problem));
    }

    /// Compiles `nodes` the engine wrote for `row` itself, which a file at `site` stands for in
    /// errors.
    pub fn bind_nodes(
        &mut self,
        content: &Content,
        row: OwnerRow,
        label: &str,
        nodes: &BTreeMap<String, Node>,
        site: ScriptSite,
    ) {
        match compile_nodes(content, row, label, nodes) {
            Ok(procedure) => {
                self.all.insert(row, vec![procedure]);
            }
            Err(error) => self.refused.push(error_in_nodes(&site, error)),
        }
    }

    /// What was compiled for `row` so far.
    pub fn of(&self, row: OwnerRow) -> &[Arc<Procedure>] {
        self.all.get(&row).map_or(&[][..], Vec::as_slice)
    }

    /// Binds what every thing of the kind `Row` does.
    pub fn behave_table<Row: BehavingRow>(&mut self, loading: &mut Loading, content: &Content) {
        for (id, def) in loading.rows::<Row>(content) {
            let behaving = Behaving::of_row(content, id, def.facts(content, id));
            if !self.behave(&behaving, &def.behaviour()) {
                loading.fail(id);
            }
        }
    }
}

/// What a script's owner is called in errors: the file, and the object within it when there is one.
pub fn owner_label(path: &str, object: Option<&str>) -> String {
    match object {
        Some(object) => format!("{path}{OF_ROW}{object}"),
        None => path.to_owned(),
    }
}

/// What saves call the scripts content calls `label`, a file or an object of a row: the file by
/// its identity.
pub fn saved_label(content: &Content, label: &str) -> String {
    let (path, object) = match label.split_once(OF_ROW) {
        Some((path, object)) => (path, Some(object)),
        None => (label, None),
    };
    let scope = ContentScope::of(content);
    owner_label(scope.identity_at(path).unwrap_or(path), object)
}

/// Parts a row's path from the object of it a label names.
const OF_ROW: &str = " › ";

/// Where what `row` does is written.
pub fn owner_site(content: &Content, row: OwnerRow) -> ScriptSite {
    (Vocabulary::get().spec(row.kind).site)(content, row)
}

/// What the file the scripts of `row` run in is called, where it has a name of its own.
pub fn owner_name(content: &Content, row: OwnerRow) -> Option<String> {
    (Vocabulary::get().spec(row.kind).name)(content, row)
}

pub(super) fn any_site(_: &Content, _: OwnerRow) -> ScriptSite {
    ScriptSite {
        file: fields_file(""),
        pointer: String::new(),
    }
}

/// Registers the compiling of what every thing does as the game loads.
pub fn content(registry: &mut ContentRegistry) {
    registry.hook(LoadStep::Expand, build_all);
}

fn build_all(loading: &mut Loading) {
    let content = loading.content();
    let mut bind = Bind::default();
    for binder in Vocabulary::get().binders() {
        binder(loading, &content, &mut bind);
    }
    for (site, problem) in bind.refused {
        loading.thing_error(site.file, &site.pointer, problem);
    }
    loading.built(Scripts(Arc::new(bind.all)));
    loading.built(LoweredOwners(Arc::new(bind.lowered)));
    loading.built(Conditions(Arc::new(bind.conditions)));
}

/// What a step that can't be is told as.
pub fn fault_problem(label: &str, fault: &StepFault) -> ContentProblem {
    let problem = ContentProblem::new(fault.rule, label, fault.expected.clone());
    if fault.lacking {
        problem.gap()
    } else {
        problem
    }
}

/// What the compiler refuses of a heading, at the step or the row it was lowered from.
pub fn error_at_step(
    owner: &ScriptSite,
    heading: &Lowered,
    error: ScriptError,
) -> (ScriptSite, ContentProblem) {
    let of_node = |node: &String| {
        let row = || heading.rows.iter().find(|row| row.name == *node);
        heading
            .sites
            .get(node)
            .or_else(|| row().map(|row| &row.site))
    };
    let site = (error.site.as_deref())
        .or_else(|| error.node.as_ref().and_then(of_node))
        .unwrap_or(owner)
        .clone();
    (
        site,
        ContentProblem::new(error.rule, error.owner, error.expected),
    )
}

fn error_in_nodes(site: &ScriptSite, error: ScriptError) -> (ScriptSite, ContentProblem) {
    let found = match &error.node {
        Some(node) => format!("{node} in {}", error.owner),
        None => error.owner.clone(),
    };
    (
        site.clone(),
        ContentProblem::new(error.rule, found, error.expected),
    )
}

/// Starts the scripts of every owner that lives as long as a world of the game does.
pub fn spawn_world_owners(world: &mut World) {
    let scripts = world.resource::<Scripts>().clone();
    let vocabulary = Vocabulary::get();
    let mut instances = world.resource_mut::<Instances>();
    for (row, procedures) in scripts.owners() {
        if vocabulary.spec(row.kind).starts_with_world {
            instances.spawn_owner(Owner::Row(row.kind, row.row), procedures.clone());
        }
    }
}
