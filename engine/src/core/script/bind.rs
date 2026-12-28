use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Bound::{Excluded, Included};
use std::sync::Arc;

use super::behaviour::{Behaviour, Script};
use super::compile::{
    ByOwner, Compiler, OwnerRow, Procedure, Scripts, compile_lowered, compile_nodes,
};
use super::formula::Formula;
use super::handed::HandedOn;
use super::lower::{
    Behaving, Facts, Lowered, LoweredRow, Stands, StepFault, lower_behaviour, lower_formula,
};
use super::node::RunPart;
use super::routine::RoutineDef;
use super::vocabulary::Vocabulary;
use super::{Expr, Instances, Node, Owner, RunnerKind, ScriptError, ValueType, Variable};
use crate::core::content::{
    BuiltOfRows, Content, ContentFile, ContentId, ContentProblem, ContentRegistry, ContentScope,
    LoadStep, Loading, fields_file, pieces_of,
};
use crate::core::work::OffFrame;
use bevy_ecs::prelude::Resource;
use bevy_ecs::prelude::World;
use imbl::OrdMap;
use serde::Serialize;

/// A kind of thing whose files say what it does.
pub trait BehavingRow: ContentFile {
    const OWNER: RunnerKind;

    fn behaviour(&self) -> Behaviour;

    /// What its own fields tell the lowering of its script.
    fn facts(&self, _content: &Content, _id: ContentId<Self>) -> Facts {
        Facts::default()
    }
}

impl OwnerRow {
    pub fn of_row<Row: BehavingRow>(id: ContentId<Row>) -> OwnerRow {
        OwnerRow {
            kind: Row::OWNER,
            table: Row::TABLE,
            row: id.raw(),
            object: None,
        }
    }

    /// What it is, by the path of its file in `content`.
    pub fn told(&self, content: &Content) -> String {
        let table = content.table_named(self.table);
        let path = table.and_then(|table| table.files().path(self.row));
        let object =
            (self.object).map(|_| (Vocabulary::get().spec(self.kind).laid_at)(content, *self));
        format!("{:?} of {path:?}, object {object:?}", self.kind)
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
            site: ScriptSite::of_file(fields_file(path)),
            label: owner_label(path, None),
            identity: id.identity(content).to_owned(),
            inputs: BTreeMap::<String, Variable>::new(),
            facts,
        }
    }
}

/// What a value wire that nothing reads should have been.
const UNREAD: &str = "a value something the node says reads, or no wire";

/// Where a script is written: the file and the place in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScriptSite {
    pub file: String,
    /// The thing laid in the file that the pointer is told from, where it has one: such a thing is
    /// at another place in the file once others before it come or go.
    within: Option<OwnerRow>,
    pub(super) pointer: String,
}

impl ScriptSite {
    pub fn of_file(file: impl Into<String>) -> ScriptSite {
        ScriptSite::at(file, "")
    }

    pub fn at(file: impl Into<String>, pointer: impl Into<String>) -> ScriptSite {
        ScriptSite {
            file: file.into(),
            within: None,
            pointer: pointer.into(),
        }
    }

    /// Where `laid`, a thing laid in `file`, is written, wherever in it that comes to be.
    pub fn of_laid(file: impl Into<String>, laid: OwnerRow) -> ScriptSite {
        ScriptSite {
            within: Some(laid),
            ..ScriptSite::of_file(file)
        }
    }

    /// The place in the file, as the files of `content` hold it.
    pub fn pointer(&self, content: &Content) -> String {
        match self.within {
            Some(laid) => {
                let laid = owner_site(content, laid);
                format!("{}{}", laid.pointer(content), self.pointer)
            }
            None => self.pointer.clone(),
        }
    }

    /// What is at `within`, a pointer from here on.
    pub fn beneath(&self, within: &str) -> ScriptSite {
        self.with_pointer(format!("{}{within}", self.pointer))
    }

    pub(super) fn with_pointer(&self, pointer: String) -> ScriptSite {
        ScriptSite {
            file: self.file.clone(),
            within: self.within,
            pointer,
        }
    }
}

/// How a feature compiles what the things it owns do as the game loads.
pub type Binder = fn(&mut Loading, &Content, &mut Bind, &OffFrame);

/// What a thing does, compiled apart from all else.
#[derive(Default)]
pub struct BoundBehaviour {
    /// None where any of it was refused.
    pub does: Option<CompiledBehaviour>,
    pub refused: Vec<(ScriptSite, ContentProblem)>,
}

/// What was compiled does what no comparison can tell, so one compiled again is another.
impl PartialEq for BoundBehaviour {
    fn eq(&self, other: &BoundBehaviour) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Default)]
pub struct CompiledBehaviour {
    pub procedures: Vec<Arc<Procedure>>,
    pub lowered: Vec<Arc<Lowered>>,
}

impl BoundBehaviour {
    /// Lowers and compiles what `behaving` does.
    pub fn of(behaving: &Behaving, behaviour: &Behaviour) -> BoundBehaviour {
        let mut bind = Bind::default();
        let lowered = bind.lower(behaving, behaviour);
        let mut refused = bind.refused;
        let does = lowered.and_then(|lowered| {
            let told = BTreeMap::new();
            let mut procedures = Vec::new();
            for of_trigger in &lowered {
                let (content, row) = (behaving.content, behaving.row);
                match compile_lowered(content, row, &behaving.label, of_trigger, &told) {
                    Ok(procedure) => procedures.push(procedure),
                    Err(error) => refused.push(error_at_step(&behaving.site, of_trigger, error)),
                }
            }
            (procedures.len() == lowered.len()).then_some(CompiledBehaviour {
                procedures,
                lowered,
            })
        });
        BoundBehaviour { does, refused }
    }
}

/// What was compiled so far as the game loads, and what refused to compile.
#[derive(Default)]
pub struct Bind {
    all: Scripts,
    lowered: ByOwner<Arc<Lowered>>,
    conditions: AskedOfOwners,
    refused: Vec<(ScriptSite, ContentProblem)>,
    /// The rows something was refused of, wherever that is written.
    refused_of: BTreeSet<(&'static str, u32)>,
}

/// What the script of every owner that has one was lowered to as the game loaded: its rows, and
/// what each of its triggers leads to, in the order they are written in.
#[derive(Resource, Clone, Default)]
pub struct LoweredOwners(ByOwner<Arc<Lowered>>);

impl BuiltOfRows for LoweredOwners {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let does = self.0.iter().filter(|(_, lowered)| !lowered.is_empty());
        let owners = does.map(|(owner, lowered)| {
            let lowered = lowered.iter().map(|lowered| told(content, lowered));
            let lowered: Vec<String> = lowered.collect();
            (owner.told(content), lowered)
        });
        pieces_of(owners)
    }
}

/// All that `lowered` says, each id as the path it stands for.
fn told(content: &Content, lowered: &Lowered) -> String {
    let Lowered {
        label,
        identity,
        camera,
        nodes,
        rows,
        state,
        locals,
        inputs,
        values,
        called,
        sites,
        scope,
        unread,
    } = lowered;
    let nodes: Vec<String> = nodes
        .iter()
        .map(|(name, node)| match node {
            Node::RunPart(run) => {
                let RunPart {
                    callee,
                    hands,
                    keeps,
                    next,
                } = run;
                let hands = written(hands);
                let callee = told(content, callee);
                format!("{name}: {callee} {hands} {keeps:?} {next:?}")
            }
            node => format!("{name}: {}", written(node)),
        })
        .collect();
    let rows = rows.iter().map(|row| {
        let LoweredRow {
            effect,
            identity,
            name,
            site,
        } = row;
        let at = site_told(content, site);
        format!("{} {identity} {name} {at}", written(effect))
    });
    let inputs = inputs.iter().map(|(name, input)| {
        let Variable { ty, table, default } = input;
        format!("{name}: {ty:?} {table:?} {}", written(default))
    });
    let sites = sites
        .iter()
        .map(|(name, site)| (name, site_told(content, site)));
    let unread = unread.iter().map(|site| site_told(content, site));
    format!(
        "{label} {identity} {camera:?} {nodes:?} {:?} {state:?} {locals:?} {:?} {} {called:?} \
         {:?} {scope:?} {:?}",
        rows.collect::<Vec<_>>(),
        inputs.collect::<Vec<_>>(),
        written(values),
        sites.collect::<Vec<_>>(),
        unread.collect::<Vec<_>>(),
    )
}

fn site_told(content: &Content, site: &ScriptSite) -> String {
    format!("{}{}", site.file, site.pointer(content))
}

pub(super) fn written(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| error.to_string())
}

impl LoweredOwners {
    pub fn of(&self, row: OwnerRow) -> &[Arc<Lowered>] {
        self.0.get(&row).map_or(&[], Vec::as_slice)
    }

    /// Every node the scripts of the game were lowered to, those of the parts they run among them,
    /// in the order of the files they are written in. A node of a script several owners share, as
    /// things do what their prop does, is there once.
    pub fn nodes(&self) -> Vec<LoweredNode<'_>> {
        let mut todo: Vec<&Arc<Lowered>> = self.0.values().flatten().collect();
        let mut seen = HashSet::new();
        let mut nodes = Vec::new();
        while let Some(lowered) = todo.pop() {
            if !seen.insert(Arc::as_ptr(lowered)) {
                continue;
            }
            for (name, node) in &lowered.nodes {
                if let Node::RunPart(run) = node {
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

/// A node the script of an owner was lowered to.
pub struct LoweredNode<'l> {
    /// What errors call its owner.
    pub label: &'l str,
    name: &'l str,
    pub node: &'l Node,
    /// The node of the file it comes from.
    pub site: Option<&'l ScriptSite>,
}

/// The conditions things state by themselves in a field of their own, apart from any script: each
/// a formula asked of whoever stands for the thing, lowered as the game loads.
#[derive(Resource, Clone, Default)]
pub struct Conditions(AskedOfOwners);

type AskedOfOwners = OrdMap<(OwnerRow, &'static str), Expr>;

impl BuiltOfRows for Conditions {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let asked = self.0.iter();
        pieces_of(asked.map(|((owner, field), asked)| {
            let of = (owner.told(content), field);
            (of, written(asked))
        }))
    }
}

impl Conditions {
    /// What the field `field` of `row` asks, where it asks anything.
    pub fn of(&self, row: OwnerRow, field: &'static str) -> Option<&Expr> {
        self.0.get(&(row, field))
    }
}

impl Bind {
    /// What was compiled of every owner whose row stands as it did. The binders compile the rest,
    /// which is all of what [`Loading::rows_to_build`] gives of each type, but for the types whose
    /// binder tells by itself which of a row's things are otherwise.
    fn beside(loading: &Loading) -> Bind {
        let Some((stood, over)) = loading.beside().zip(loading.over()) else {
            return Bind::default();
        };
        let mut bind = Bind {
            all: stood.built::<Scripts>().clone(),
            lowered: stood.built::<LoweredOwners>().0.clone(),
            conditions: stood.built::<Conditions>().0.clone(),
            ..Bind::default()
        };
        let apart = Vocabulary::get().bound_apart();
        for (table, row) in over.filter(|(table, _)| !apart.contains(table)) {
            bind.forget_row(table, row);
        }
        bind
    }

    /// Has nothing be compiled of the owners `row` of `table` is, or lays.
    pub fn forget_row(&mut self, table: &'static str, row: u32) {
        let first = |row| OwnerRow {
            table,
            row,
            object: None,
            kind: RunnerKind::new(""),
        };
        let (from, to) = (first(row), first(row + 1));
        let owners = self.lowered.range(from..to).map(|(owner, _)| *owner);
        let owners: BTreeSet<OwnerRow> = owners.chain(self.all.owners_among(from..to)).collect();
        for owner in owners {
            self.forget(owner);
        }
        let asked = (Included((from, "")), Excluded((to, "")));
        let asked = self.conditions.range(asked).map(|(asked, _)| *asked);
        for asked in asked.collect::<Vec<_>>() {
            self.conditions.remove(&asked);
        }
    }

    pub fn forget(&mut self, owner: OwnerRow) {
        self.all.forget(owner);
        self.lowered.remove(&owner);
    }

    /// Lowers the condition the thing `behaving` states in its field `field`, asked of whoever
    /// stands for it, apart from what the thing does. Tells whether it can be asked.
    pub fn judge(&mut self, behaving: &Behaving, field: &'static str, condition: &Formula) -> bool {
        let pointer = format!("/{field}");
        let lowered = lower_formula(behaving, &pointer, condition, Stands::AsSubject, Vec::new());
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

    /// Holds a condition at `pointer` in the file of `behaving`, a thing with a body of its own that
    /// is told `told` there, to what a condition can be, where no script may read it. Tells whether
    /// it can be asked.
    pub fn check_condition(
        &mut self,
        behaving: &Behaving,
        pointer: &str,
        condition: &Formula,
        told: Vec<HandedOn>,
    ) -> bool {
        let lowered = lower_formula(behaving, pointer, condition, Stands::AsItself, told);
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
                    site: behaving
                        .site
                        .with_pointer(format!("{}{pointer}", behaving.site.pointer)),
                    expected: fault.expected,
                    lacking: false,
                }]),
            }
        });
        judged.map_err(|faults| self.fault(behaving, faults)).ok()
    }

    fn fault(&mut self, behaving: &Behaving, faults: Vec<StepFault>) {
        for fault in faults {
            let problem = fault_problem(&behaving.label, &fault);
            self.refuse(behaving.row, fault.site, problem);
        }
    }

    /// Lowers what `behaving` does, unless something of it is refused, which is told.
    pub fn lower(
        &mut self,
        behaving: &Behaving,
        behaviour: &Behaviour,
    ) -> Option<Vec<Arc<Lowered>>> {
        let script = behaviour.script.as_ref();
        for (site, problem) in stray_layout(&behaving.label, &behaving.site, script) {
            self.refuse(behaving.row, site, problem);
        }
        if behaviour.is_empty() {
            return Some(Vec::new());
        }
        let lowered = match lower_behaviour(behaving, behaviour) {
            Ok(lowered) => lowered,
            Err(faults) => {
                self.fault(behaving, faults);
                return None;
            }
        };
        for of_trigger in &lowered {
            for site in &of_trigger.unread {
                let problem = ContentProblem::new("never read", &of_trigger.label, UNREAD).flaw();
                self.refuse(behaving.row, site.clone(), problem);
            }
        }
        Some(lowered)
    }

    /// Lowers and compiles what `behaving` does. Tells whether it all compiled: a thing whose
    /// script doesn't has failed, so the rules about what it does leave it to its own errors.
    pub fn behave(&mut self, behaving: &Behaving, behaviour: &Behaviour) -> bool {
        let bound = BoundBehaviour::of(behaving, behaviour);
        for (site, problem) in bound.refused {
            self.refuse(behaving.row, site, problem);
        }
        let compiled = bound.does.is_some();
        self.keep(behaving.row, bound.does.iter());
        compiled
    }

    /// Has `row` do all that `does` says, and nothing else.
    pub fn keep<'d>(&mut self, row: OwnerRow, does: impl Iterator<Item = &'d CompiledBehaviour>) {
        let (mut procedures, mut lowered) = (Vec::new(), Vec::new());
        for does in does {
            procedures.extend(does.procedures.iter().cloned());
            lowered.extend(does.lowered.iter().cloned());
        }
        self.all.keep(row, procedures);
        self.keep_lowered(row, lowered);
    }

    /// Keeps what the script of `row` was lowered to, for whoever compiles or reads them later.
    pub fn keep_lowered(&mut self, row: OwnerRow, lowered: Vec<Arc<Lowered>>) {
        self.lowered.insert(row, lowered);
    }

    /// Tells of what is wrong of `row` with what is written at `site`, once however many things share
    /// it.
    pub fn refuse(&mut self, row: OwnerRow, site: ScriptSite, problem: ContentProblem) {
        self.refused_of.insert((row.table, row.row));
        let told = (site, problem);
        if !self.refused.contains(&told) {
            self.refused.push(told);
        }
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
                self.all.keep(row, vec![procedure]);
            }
            Err(error) => {
                let (site, problem) = error_in_nodes(&site, error);
                self.refuse(row, site, problem);
            }
        }
    }

    /// What was compiled for `row` so far.
    pub fn of(&self, row: OwnerRow) -> &[Arc<Procedure>] {
        self.all.of(row)
    }

    /// Binds what every thing of the kind `Row` does.
    pub fn behave_table<Row: BehavingRow>(&mut self, loading: &mut Loading, content: &Content) {
        for (id, def) in loading.rows_to_build::<Row>(content) {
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
    ScriptSite::of_file(fields_file(""))
}

/// Registers the compiling of what every thing does as the game loads.
pub fn content(registry: &mut ContentRegistry) {
    registry.builds(LoadStep::Expand, build_all);
}

/// Compiles what everything that is to be worked out does, beside what was compiled of all else.
fn build_all(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let mut bind = Bind::beside(loading);
    for (id, routine) in loading.rows_to_build::<RoutineDef>(&content) {
        let path = id.path(&content);
        let site = ScriptSite::of_file(fields_file(path));
        bind.refused
            .extend(stray_layout(path, &site, routine.script.as_ref()));
    }
    for binder in Vocabulary::get().binders() {
        binder(loading, &content, &mut bind, off);
    }
    loading.told_of_rows(bind.refused_of);
    for (site, problem) in bind.refused {
        let pointer = site.pointer(&content);
        loading.thing_error(site.file, &pointer, problem);
    }
    loading.built(bind.all);
    loading.built(LoweredOwners(bind.lowered));
    loading.built(Conditions(bind.conditions));
}

/// Where the layout of `script`, which `site` holds, is of nothing the script has.
fn stray_layout(
    label: &str,
    site: &ScriptSite,
    script: Option<&Script>,
) -> Vec<(ScriptSite, ContentProblem)> {
    let stray = script.into_iter().flat_map(Script::stray_layout);
    let told = stray.map(|stray| {
        let site = site.with_pointer(format!("{}/script{stray}", site.pointer));
        let expected = "the layout of a node or a wire the script has";
        let problem = ContentProblem::new("stray layout", label, expected).flaw();
        (site, problem)
    });
    told.collect()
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

/// What the compiler refuses of what a trigger leads to, at the node or the row it was lowered from.
pub fn error_at_step(
    owner: &ScriptSite,
    of_trigger: &Lowered,
    error: ScriptError,
) -> (ScriptSite, ContentProblem) {
    let of_node = |node: &String| {
        let row = || of_trigger.rows.iter().find(|row| row.name == *node);
        of_trigger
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
