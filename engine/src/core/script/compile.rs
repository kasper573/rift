use super::PlaceDef;
use crate::core::script::EventDef;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy_ecs::prelude::*;

use super::dialogue::{DialogueNode, MAX_CHOICES, MAX_LINES, check_reveals_unique};
use super::expr::{self, Expr};
use super::lasting::{Hold, in_line, ways};
use super::may_do::MayDo;
use super::node::{
    MAX_CALL_DEPTH, MAX_NODES, MAX_REPEAT, MAX_SLOTS, MAX_STEPS, MAX_TRIGGERS, MAX_WAIT, Node,
    Target,
};
use super::run::{FlowCx, FlowKey};
use super::value::{Value, ValueType};
use super::vocabulary::Vocabulary;
use super::{
    Arrow, DialogueCamera, EventKind, Fill, PlaceValue, Reach, ReachDef, Run, RunnerKind,
    ScriptEffect, ScriptError, ScriptEvent, ScriptFault, ScriptId, ScriptModule, VarValue,
    Variable, VariableType, saved_label,
};
use crate::core::audio::playback::{SfxDef, SfxId};
use crate::core::content::id::nearest;
use crate::core::content::{Content, ContentFile, ContentId, ContentScope};
use crate::core::units::Seconds;

pub type Eval = Box<dyn Fn(&World, &FlowCx) -> Value + Send + Sync>;
pub type EffectCall = Box<dyn Fn(&mut World, FlowKey, &mut FlowCx) -> EffectStep + Send + Sync>;

/// A look at the world telling what an effect answers when it has nothing to do there, or `None`
/// when it must act.
pub type EffectLook = Box<dyn Fn(&World, FlowKey, &FlowCx) -> Option<EffectStep> + Send + Sync>;

pub enum EffectStep {
    /// Along the effect's first output: its way on when all went as planned.
    Done,
    Output(&'static str),
    Pause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OwnerRow {
    pub kind: RunnerKind,
    pub row: u32,
    pub object: Option<u32>,
}

/// A row of a table, as a script variable names it, whichever table it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowValue {
    pub table: &'static str,
    pub raw: u32,
}

impl RowValue {
    pub fn of(content: &Content, table: &str, key: &str) -> Option<RowValue> {
        let table = content.table_named(table)?;
        Some(RowValue {
            table: table.name(),
            raw: table.raw_of(key)?,
        })
    }
}

impl OwnerRow {
    pub fn id<Row: ContentFile>(&self) -> ContentId<Row> {
        ContentId::new(self.row)
    }
}

/// A reach of one owner's scripts, with the owner and what it is called in errors.
pub struct Reached<'s, R> {
    pub row: OwnerRow,
    pub label: &'s str,
    pub reach: R,
}

/// An event one owner's scripts answer, with the owner and what it is called in errors.
pub struct Answered<'s, E> {
    pub row: OwnerRow,
    pub label: &'s str,
    pub event: &'s E,
}

#[derive(Resource, Clone, Default)]
pub struct Scripts(pub Arc<ByOwner>);

type ByOwner = HashMap<OwnerRow, Vec<Arc<Procedure>>>;

impl Scripts {
    pub fn of(&self, owner: OwnerRow) -> &[Arc<Procedure>] {
        self.0.get(&owner).map_or(&[], Vec::as_slice)
    }

    pub fn may_do(&self, owner: OwnerRow) -> MayDo {
        MayDo::owned(self.of(owner).iter().map(|procedure| &procedure.may_do))
    }

    pub fn owners(&self) -> impl Iterator<Item = (&OwnerRow, &Vec<Arc<Procedure>>)> {
        self.0.iter()
    }

    /// Every event of the kind `E` any owner's scripts answer.
    pub fn hearing<E: EventDef>(&self) -> Vec<Answered<'_, E>> {
        self.0
            .iter()
            .flat_map(|(row, procedures)| {
                let label = procedures
                    .first()
                    .map_or("", |procedure| procedure.label.as_str());
                procedures
                    .iter()
                    .flat_map(|procedure| procedure.entry(EventKind::of::<E>()))
                    .filter_map(|(_, event)| event.downcast_ref::<E>())
                    .map(|event| Answered {
                        row: *row,
                        label,
                        event,
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Every reach of the kind `R` any owner's scripts may have.
    pub fn reaching<R: ReachDef + Clone>(&self) -> Vec<Reached<'_, R>> {
        self.0
            .iter()
            .flat_map(|(row, procedures)| {
                let label = procedures
                    .first()
                    .map_or("", |procedure| procedure.label.as_str());
                let may_do = MayDo::owned(procedures.iter().map(|procedure| &procedure.may_do));
                may_do
                    .reaches
                    .iter()
                    .filter_map(Reach::downcast_ref::<R>)
                    .map(|reach| Reached {
                        row: *row,
                        label,
                        reach: reach.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StepIndex(pub(super) usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcedureId(u64);

pub struct Procedure {
    pub id: ProcedureId,
    pub owner: RunnerKind,
    pub label: String,
    /// What saves call it by.
    pub identity: String,
    pub camera: DialogueCamera,
    pub names: Vec<String>,
    pub steps: Vec<Step>,
    pub entries: Vec<(StepIndex, ScriptEvent)>,
    /// What the owner holds for as long as its state lasts, in the order its script comes to it.
    rows: Vec<Hold>,
    pub state: Vec<(String, ValueType)>,
    pub locals: Vec<(String, ValueType)>,
    pub may_do: MayDo,
    pub returns: Vec<ValueType>,
    pub needs_subject: bool,
}

pub enum Step {
    On {
        next: Option<StepIndex>,
    },
    If {
        test: Eval,
        yes: Option<StepIndex>,
        no: Option<StepIndex>,
    },
    Random {
        weights: Vec<u32>,
        outputs: Vec<Option<StepIndex>>,
    },
    Repeat {
        times: Eval,
        at_most: u32,
        each: Option<StepIndex>,
        then: Option<StepIndex>,
    },
    Wait {
        seconds: Eval,
        at_most: Seconds,
        next: Option<StepIndex>,
    },
    Set {
        values: Vec<(Slot, Eval)>,
        next: Option<StepIndex>,
    },
    Run {
        callee: Arc<Procedure>,
        entry: StepIndex,
        into: Option<usize>,
        next: Option<StepIndex>,
    },
    Return {
        value: Option<Eval>,
    },
    Dialogue {
        node: DialogueNode,
        values: Vec<Vec<Eval>>,
        labels: Vec<Vec<Eval>>,
        requires: Vec<Option<Eval>>,
        choices: Vec<Option<StepIndex>>,
        next: Option<StepIndex>,
        left: Option<StepIndex>,
    },
    Effect {
        def: ScriptEffect,
        call: EffectCall,
        look: Option<EffectLook>,
        outputs: Vec<(&'static str, Option<StepIndex>)>,
        pauses: bool,
        keeps_box: bool,
    },
    /// What the owner holds from the start of its state, which a flow passes over.
    Held {
        next: Option<StepIndex>,
    },
    /// A node the script's values keep it from ever reaching: an `if` on `given` settled the way
    /// that leads elsewhere. It is not compiled, and ends a flow that somehow reaches it.
    Settled {
        exits: Vec<Option<StepIndex>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Local(usize),
    State(usize),
}

impl Procedure {
    pub fn entry(&self, kind: EventKind) -> Vec<(StepIndex, &ScriptEvent)> {
        self.entries
            .iter()
            .filter(|(_, event)| event.kind() == kind)
            .map(|(node, event)| (*node, event))
            .collect()
    }

    fn run_entry(&self) -> Option<StepIndex> {
        self.entries
            .iter()
            .find(|(_, event)| event.is::<Run>())
            .map(|(node, _)| *node)
    }

    /// Puts on whoever `cx` is about what the owner holds for as long as its state lasts.
    pub fn hold_rows(&self, world: &mut World, cx: &FlowCx) {
        for hold in &self.rows {
            hold(world, cx);
        }
    }

    /// Whether the event at `entry` leads to anything but what is held without a flow.
    pub(super) fn starts_flow(&self, entry: StepIndex) -> bool {
        let Step::On { next } = self.step(entry) else {
            return true;
        };
        let mut at = *next;
        while let Some(Step::Held { next }) = at.map(|at| self.step(at)) {
            if next.is_none() {
                return false;
            }
            at = *next;
        }
        true
    }

    pub fn step(&self, at: StepIndex) -> &Step {
        &self.steps[at.0]
    }

    pub fn successors(&self, at: StepIndex) -> Vec<StepIndex> {
        step_successors(self.step(at))
    }

    pub fn name(&self, at: StepIndex) -> &str {
        &self.names[at.0]
    }
}

#[derive(Clone, Copy)]
pub struct Call<'c> {
    pub script: ScriptId,
    pub values: &'c BTreeMap<String, VarValue>,
}

impl<'c> Call<'c> {
    pub fn of(module: &'c ScriptModule) -> Call<'c> {
        Call {
            script: module.script,
            values: &module.values,
        }
    }
}

pub struct Binding<'c> {
    pub owner: RunnerKind,
    pub row: Option<OwnerRow>,
    pub label: String,
    pub call: Call<'c>,
}

#[derive(Clone)]
pub enum Bound<'c> {
    Integer(i64),
    Number(f64),
    Boolean(bool),
    Text(&'c str),
    Name(&'c str),
    Place(PlaceValue),
    Row(RowValue),
    Audio(SfxId),
    Condition(&'c Expr),
    LocalPlayer(&'c str),
    Actor(&'c Expr),
    GlobalPlayer(&'c str),
    GlobalActor(&'c Expr),
}

/// Why one of a row's script modules, the one at `module` among them, did not compile.
#[derive(Debug)]
pub struct ModuleError {
    pub module: usize,
    pub error: ScriptError,
}

pub fn compile_owner<'c>(
    content: &'c Content,
    owner: RunnerKind,
    label: &str,
    modules: &[&'c ScriptModule],
) -> Result<Vec<Arc<Procedure>>, Vec<ModuleError>> {
    compile_modules(content, owner, None, label, modules)
}

/// The scripts of one row, which may then read which row they belong to.
pub fn compile_row<'c>(
    content: &'c Content,
    row: OwnerRow,
    label: &str,
    modules: &[&'c ScriptModule],
) -> Result<Vec<Arc<Procedure>>, Vec<ModuleError>> {
    compile_modules(content, row.kind, Some(row), label, modules)
}

fn compile_modules<'c>(
    content: &'c Content,
    owner: RunnerKind,
    row: Option<OwnerRow>,
    label: &str,
    modules: &[&'c ScriptModule],
) -> Result<Vec<Arc<Procedure>>, Vec<ModuleError>> {
    let mut procedures = Vec::new();
    let mut errors = Vec::new();
    let mut answered: HashMap<(EventKind, String), Vec<String>> = HashMap::new();
    let mut triggers = 0;
    for (index, module) in modules.iter().enumerate() {
        let procedure = match compile_binding(
            content,
            &Binding {
                owner,
                row,
                label: label.to_owned(),
                call: Call::of(module),
            },
        ) {
            Ok(procedure) => procedure,
            Err(error) => {
                errors.push(ModuleError {
                    module: index,
                    error,
                });
                continue;
            }
        };
        for (node, event) in &procedure.entries {
            let twice = answered
                .entry((event.kind(), event.narrowing()))
                .or_default();
            if let Some(first) = twice.first() {
                errors.push(ModuleError {
                    module: index,
                    error: ScriptError {
                        rule: "answered twice",
                        owner: label.to_owned(),
                        node: Some(procedure.name(*node).to_owned()),
                        expected: format!(
                            "one answer to {:?} per owner; {first} answers it too",
                            event.kind()
                        ),
                        script: None,
                    },
                });
            }
            twice.push(procedure.name(*node).to_owned());
        }
        let before = triggers;
        triggers += procedure.entries.len();
        if before <= MAX_TRIGGERS && triggers > MAX_TRIGGERS {
            errors.push(ModuleError {
                module: index,
                error: ScriptError {
                    rule: "too many triggers",
                    owner: label.to_owned(),
                    node: None,
                    expected: format!(
                        "at most {MAX_TRIGGERS} events answered by one owner; this script brings \
                         it to {triggers}"
                    ),
                    script: None,
                },
            });
        }
        procedures.push(procedure);
    }
    if errors.is_empty() {
        Ok(procedures)
    } else {
        Err(errors)
    }
}

fn compile_binding<'c>(
    content: &'c Content,
    binding: &Binding<'c>,
) -> Result<Arc<Procedure>, ScriptError> {
    compile_source(content, binding, &[])
}

fn slots(declared: &BTreeMap<String, ValueType>) -> Vec<(&str, ValueType)> {
    declared
        .iter()
        .map(|(name, ty)| (name.as_str(), *ty))
        .collect()
}

fn resolve_value<'c>(
    content: &Content,
    name: &str,
    declared: &'c Variable,
    value: &'c VarValue,
) -> Result<Bound<'c>, ScriptFault> {
    let mismatch = || {
        ScriptFault::new(
            "wrong type",
            format!("{name} is a {:?}, given {}", declared.ty, value.kind()),
        )
    };
    Ok(match (declared.ty, value) {
        (VariableType::Integer, VarValue::Integer(value)) => Bound::Integer(*value),
        (VariableType::Number, VarValue::Integer(value)) => Bound::Number(*value as f64),
        (VariableType::Number, VarValue::Number(value)) => Bound::Number(*value),
        (VariableType::Boolean, VarValue::Boolean(value)) => Bound::Boolean(*value),
        (VariableType::Text, VarValue::Str(value)) => Bound::Text(value),
        (VariableType::Name, VarValue::Str(value)) => Bound::Name(value),
        (VariableType::Place, VarValue::Place(place)) => Bound::Place(place.clone()),
        (VariableType::Row, VarValue::Str(key)) => {
            let table = declared.table.as_deref().ok_or_else(|| {
                ScriptFault::new(
                    "wrong type",
                    format!("{name} is a row variable that names no table"),
                )
            })?;
            Bound::Row(RowValue::of(content, table, key).ok_or_else(|| {
                ScriptFault::new(
                    "unknown row",
                    format!("{key:?} is not the key of a {table} row"),
                )
            })?)
        }
        (VariableType::Audio, VarValue::Str(key)) => {
            Bound::Audio(content.by_path::<SfxDef>(key).ok_or_else(|| {
                ScriptFault::new("unknown row", format!("{key:?} is not the key of a sound"))
            })?)
        }
        (VariableType::Condition, VarValue::Condition(expr)) => Bound::Condition(expr),
        (VariableType::LocalPlayer, VarValue::Str(name)) => Bound::LocalPlayer(name),
        (VariableType::LocalPlayer, VarValue::Condition(expr)) => Bound::Actor(expr),
        (VariableType::GlobalPlayer, VarValue::Str(name)) => Bound::GlobalPlayer(name),
        (VariableType::GlobalPlayer, VarValue::Condition(expr)) => Bound::GlobalActor(expr),
        (VariableType::Condition, VarValue::Boolean(value)) => Bound::Boolean(*value),
        _ => return Err(mismatch()),
    })
}

fn compile_source<'c>(
    content: &'c Content,
    binding: &Binding<'c>,
    stack: &[ScriptId],
) -> Result<Arc<Procedure>, ScriptError> {
    let Call { script, values } = binding.call;
    let at_call = |rule: &'static str, expected: String| ScriptError {
        rule,
        owner: binding.label.clone(),
        node: None,
        expected,
        script: None,
    };
    let def = script.get(content);
    if !stack.is_empty() {
        if def.runs_on != RunnerKind::ANY && def.runs_on != binding.owner {
            return Err(at_call(
                "run by another kind",
                format!(
                    "{} is {}'s, run by {}",
                    script.path(content),
                    def.runs_on.name(),
                    binding.owner.name()
                ),
            ));
        }
    } else if def.runs_on != binding.owner {
        return Err(at_call(
            "run by another kind",
            format!("{} is {}'s", script.path(content), def.runs_on.name()),
        ));
    }
    compile_written(
        content,
        binding.owner,
        binding.row,
        &binding.label,
        Written {
            source: Source {
                state: slots(&def.state),
                locals: slots(&def.locals),
                nodes: &def.nodes,
                label: script.path(content).to_owned(),
                identity: script.identity(content).to_owned(),
                camera: def.camera,
            },
            file: Some(script.path(content).to_owned()),
            values: Some(values),
            declared: Some(&def.variables),
        },
        stack,
    )
}

/// Compiles `nodes` the engine wrote itself for `row`, as it compiles a script file's: what a
/// row says through the scripting it would otherwise need a file for.
pub fn compile_nodes<'c>(
    content: &'c Content,
    row: OwnerRow,
    label: &str,
    nodes: &'c BTreeMap<String, Node>,
) -> Result<Arc<Procedure>, ScriptError> {
    compile_written(
        content,
        row.kind,
        Some(row),
        label,
        Written {
            source: Source {
                state: Vec::new(),
                locals: Vec::new(),
                nodes,
                label: label.to_owned(),
                identity: saved_label(&ContentScope::of(content), label),
                camera: DialogueCamera::default(),
            },
            file: None,
            values: None,
            declared: None,
        },
        &[],
    )
}

/// Nodes to compile, with the file they were written in and the variables it declares and is
/// called with, when they come from one.
struct Written<'c> {
    source: Source<'c>,
    file: Option<String>,
    values: Option<&'c BTreeMap<String, VarValue>>,
    declared: Option<&'c BTreeMap<String, Variable>>,
}

fn compile_written<'c>(
    content: &'c Content,
    owner: RunnerKind,
    row: Option<OwnerRow>,
    label: &str,
    written: Written<'c>,
    stack: &[ScriptId],
) -> Result<Arc<Procedure>, ScriptError> {
    let Written {
        source,
        file,
        values,
        declared,
    } = written;
    let fail = |rule: &'static str, node: Option<&str>, expected: String| ScriptError {
        rule,
        owner: label.to_owned(),
        node: node.map(str::to_owned),
        expected,
        script: file.clone(),
    };
    let at_call = |rule: &'static str, expected: String| ScriptError {
        rule,
        owner: label.to_owned(),
        node: None,
        expected,
        script: None,
    };
    if source.nodes.len() > MAX_NODES {
        return Err(fail(
            "out of range",
            None,
            format!("at most {MAX_NODES} nodes, found {}", source.nodes.len()),
        ));
    }
    for (what, count) in [
        ("variables", declared.map_or(0, BTreeMap::len)),
        ("locals", source.locals.len()),
        ("state", source.state.len()),
    ] {
        if count > MAX_SLOTS {
            return Err(fail(
                "out of range",
                None,
                format!("at most {MAX_SLOTS} {what}, found {count}"),
            ));
        }
    }
    if !source.state.is_empty() && !owner.keeps_state() {
        return Err(fail(
            "state kept nowhere",
            None,
            format!(
                "{} scripts keep no state; found {}",
                owner.name(),
                source.state[0].0
            ),
        ));
    }
    let mut variables: HashMap<&'c str, (VariableType, Option<Bound<'c>>)> = HashMap::new();
    if let Some(declared) = declared {
        for (name, variable) in declared {
            let default = match &variable.default {
                Some(default) => Some(
                    resolve_value(content, name, variable, default)
                        .map_err(|fault| fail(fault.rule, None, fault.expected))?,
                ),
                None => None,
            };
            variables.insert(name.as_str(), (variable.ty, default));
        }
    }
    for (name, value) in values.into_iter().flatten() {
        let Some(variable) = declared.and_then(|declared| declared.get(name)) else {
            return Err(at_call(
                "unknown variable",
                format!(
                    "{name} is not a variable of {}{}",
                    source.label,
                    nearest_note(
                        name,
                        declared
                            .into_iter()
                            .flat_map(|declared| declared.keys().map(String::as_str))
                    )
                ),
            ));
        };
        let bound = resolve_value(content, name, variable, value)
            .map_err(|fault| at_call(fault.rule, fault.expected))?;
        variables.get_mut(name.as_str()).expect("declared above").1 = Some(bound);
    }
    let names: Vec<&'c str> = source.nodes.keys().map(String::as_str).collect();
    let mut seen = HashSet::new();
    for name in &names {
        if !super::valid_node_name(name) {
            return Err(fail(
                "invalid name",
                Some(name),
                "letters, digits and underscores".to_owned(),
            ));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(fail(
                "duplicate name",
                Some(name),
                "unique node names".to_owned(),
            ));
        }
    }
    let index_of = |name: &str| names.iter().position(|known| *known == name).map(StepIndex);
    let arrow = |arrow: &'c Arrow, at: &'c str| -> Result<Option<StepIndex>, ScriptError> {
        match arrow.to() {
            None => Ok(None),
            Some(name) => index_of(name).map(Some).ok_or_else(|| {
                fail(
                    "unknown node",
                    Some(at),
                    format!("{name:?}{}", nearest_note(name, names.iter().copied())),
                )
            }),
        }
    };
    let mut cx = Compiler {
        content,
        owner,
        row,
        identity: source.identity.clone(),
        variables,
        state: source.state.clone(),
        locals: source.locals.clone(),
        node: None,
        used_vars: HashSet::new(),
        stack: stack.to_vec(),
        subject_read: false,
        flow_read: None,
        holds: None,
        reached: Vec::new(),
        event_fields: &[],
        beside: None,
        camera: source.camera,
    };
    let mut steps = Vec::with_capacity(source.nodes.len());
    let mut entries = Vec::new();
    let event_fields = event_fields_by_node(source.nodes);
    let mut may_do = MayDo::default();
    let mut needs_subject = vec![false; names.len()];
    let mut returns = Vec::new();
    let settled = settled_live(source.nodes, &cx.variables);
    let from_the_start: Vec<&str> = source
        .nodes
        .iter()
        .filter(|(_, node)| {
            cx.stack.is_empty() && matches!(node, Node::On { event, .. } if event.begins())
        })
        .flat_map(|(name, _)| in_line(source.nodes, name, |var| is_given(&cx.variables, var)))
        .collect();
    let mut rows: Vec<(usize, Hold)> = Vec::new();
    for (index, (name, node)) in source.nodes.iter().enumerate() {
        let name: &'c str = name.as_str();
        if !settled[index] {
            steps.push(Step::Settled {
                exits: node
                    .exits()
                    .into_iter()
                    .map(|(_, to)| arrow(to, name))
                    .collect::<Result<_, _>>()?,
            });
            continue;
        }
        cx.node = Some(name);
        cx.event_fields = event_fields.get(name).copied().unwrap_or(&[]);
        let node_fail = |rule: &'static str, expected: String| fail(rule, Some(name), expected);
        let step = match node {
            Node::On { event, next } => {
                let function =
                    event.is::<Run>() && (owner == RunnerKind::ANY || !cx.stack.is_empty());
                if !event.owners().contains(&owner) && !function {
                    return Err(node_fail(
                        "event not raised here",
                        format!(
                            "{} is never raised for {}",
                            event.kind().name(),
                            owner.name()
                        ),
                    ));
                }
                if let Err(fault) = event.check() {
                    return Err(node_fail(fault.rule, fault.expected));
                }
                if cx.stack.is_empty() && event.is::<Run>() && owner != RunnerKind::ANY {
                    return Err(node_fail(
                        "event not raised here",
                        "run starts only a script another runs".to_owned(),
                    ));
                }
                entries.push((StepIndex(index), event.clone()));
                may_do.answers.push(event.kind());
                Step::On {
                    next: arrow(next, name)?,
                }
            }
            Node::If { test, yes, no } => {
                let (test, uses) = cx
                    .expr_tracking(test, ValueType::Boolean)
                    .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                needs_subject[index] |= uses;
                Step::If {
                    test,
                    yes: arrow(yes, name)?,
                    no: arrow(no, name)?,
                }
            }
            Node::Random { weights, outputs } => {
                if weights.len() < 2 || weights.len() > 8 || weights.len() != outputs.len() {
                    return Err(node_fail(
                        "out of range",
                        "2 to 8 weights, one output each".to_owned(),
                    ));
                }
                if weights.iter().any(|weight| !(1..=1_000).contains(weight)) {
                    return Err(node_fail("out of range", "weights 1 to 1,000".to_owned()));
                }
                Step::Random {
                    weights: weights.clone(),
                    outputs: outputs
                        .iter()
                        .map(|output| arrow(output, name))
                        .collect::<Result<_, _>>()?,
                }
            }
            Node::Repeat {
                times,
                at_most,
                each,
                then,
            } => {
                if !(1..=MAX_REPEAT).contains(at_most) {
                    return Err(node_fail(
                        "out of range",
                        format!("at_most 1 to {MAX_REPEAT}"),
                    ));
                }
                let (times, uses) = cx
                    .expr_tracking(times, ValueType::Integer)
                    .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                needs_subject[index] |= uses;
                Step::Repeat {
                    times,
                    at_most: *at_most,
                    each: arrow(each, name)?,
                    then: arrow(then, name)?,
                }
            }
            Node::Wait {
                seconds,
                at_most,
                next,
            } => {
                if !(at_most.0 > 0.0 && *at_most <= MAX_WAIT) {
                    return Err(node_fail(
                        "out of range",
                        format!("at_most up to {} seconds", MAX_WAIT.0),
                    ));
                }
                let (seconds, uses) = cx
                    .expr_tracking(seconds, ValueType::Number)
                    .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                needs_subject[index] |= uses;
                may_do.waits = true;
                Step::Wait {
                    seconds,
                    at_most: *at_most,
                    next: arrow(next, name)?,
                }
            }
            Node::Set { values, next } => {
                let mut compiled = Vec::new();
                for assignment in values.iter() {
                    let (slot, ty) = match &assignment.target {
                        Target::Local(local) => {
                            cx.local(local).map(|(index, ty)| (Slot::Local(index), ty))
                        }
                        Target::State(state) => {
                            cx.state(state).map(|(index, ty)| (Slot::State(index), ty))
                        }
                    }
                    .ok_or_else(|| {
                        node_fail("unknown variable", format!("{:?}", assignment.target))
                    })?;
                    let (to, uses) = cx
                        .expr_tracking(&assignment.to, ty)
                        .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                    needs_subject[index] |= uses;
                    compiled.push((slot, to));
                }
                Step::Set {
                    values: compiled,
                    next: arrow(next, name)?,
                }
            }
            Node::Run {
                script,
                values,
                into,
                next,
            } => {
                if cx.stack.contains(script) {
                    return Err(node_fail(
                        "runs itself",
                        format!("{} reaches itself", script.path(content)),
                    ));
                }
                if cx.stack.len() + 1 > MAX_CALL_DEPTH {
                    return Err(node_fail(
                        "runs itself",
                        format!("calls nest past {MAX_CALL_DEPTH}"),
                    ));
                }
                let mut deeper = cx.stack.clone();
                deeper.push(*script);
                let callee = compile_source(
                    content,
                    &Binding {
                        owner,
                        row,
                        label: format!("{} › script/{}", source.label, script.path(content)),
                        call: Call {
                            script: *script,
                            values,
                        },
                    },
                    &deeper,
                )?;
                let entry = callee.run_entry().ok_or_else(|| {
                    node_fail(
                        "event not raised here",
                        format!("{} has no run node", script.path(content)),
                    )
                })?;
                let into = match into {
                    Some(local) => {
                        let (slot, ty) = cx.local(local).ok_or_else(|| {
                            node_fail("unknown variable", format!("local {local}"))
                        })?;
                        for returned in callee.returns.iter().copied() {
                            if !ty.accepts(returned) {
                                return Err(node_fail(
                                    "wrong type",
                                    format!(
                                        "{local} is {} but script/{} returns {}",
                                        ty.name(),
                                        script.path(content),
                                        returned.name()
                                    ),
                                ));
                            }
                        }
                        Some(slot)
                    }
                    None => None,
                };
                may_do.absorb(&callee.may_do);
                may_do.calls.push(script.path(content).to_owned());
                needs_subject[index] |= callee.needs_subject;
                Step::Run {
                    callee,
                    entry,
                    into,
                    next: arrow(next, name)?,
                }
            }
            Node::Return { value } => {
                if cx.stack.is_empty() {
                    return Err(node_fail(
                        "event not raised here",
                        "return belongs in a script another runs".to_owned(),
                    ));
                }
                let value = match value {
                    Some(value) => {
                        let (eval, ty, uses) = cx
                            .typed_tracking(value)
                            .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                        needs_subject[index] |= uses;
                        returns.push(ty);
                        Some(eval)
                    }
                    None => None,
                };
                Step::Return { value }
            }
            Node::Dialogue(dialogue) => {
                if dialogue.lines.is_empty() || dialogue.lines.len() > MAX_LINES {
                    return Err(node_fail("out of range", format!("1 to {MAX_LINES} lines")));
                }
                if dialogue.choices.len() > MAX_CHOICES {
                    return Err(node_fail(
                        "out of range",
                        format!("at most {MAX_CHOICES} choices"),
                    ));
                }
                if dialogue.next.to().is_some() && !dialogue.choices.is_empty() {
                    return Err(node_fail(
                        "wrong type",
                        "next only without choices".to_owned(),
                    ));
                }
                needs_subject[index] = true;
                may_do.dialogue.push(name.to_owned());
                let mut values = Vec::new();
                for line in &dialogue.lines {
                    line.check(content)
                        .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                    let mut evals = Vec::new();
                    for value in line.values() {
                        evals.push(
                            cx.typed(value)
                                .map_err(|fault| node_fail(fault.rule, fault.expected))?
                                .0,
                        );
                    }
                    values.push(evals);
                }
                let mut labels = Vec::new();
                let mut requires = Vec::new();
                let mut choices = Vec::new();
                for choice in &dialogue.choices {
                    let mut evals = Vec::new();
                    for value in choice.label.values() {
                        evals.push(
                            cx.typed(value)
                                .map_err(|fault| node_fail(fault.rule, fault.expected))?
                                .0,
                        );
                    }
                    labels.push(evals);
                    check_reveals_unique(&choice.reveal)
                        .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                    if choice
                        .warn
                        .as_ref()
                        .is_some_and(|warn| warn.chars().count() > 60)
                    {
                        return Err(node_fail(
                            "out of range",
                            "warn at most 60 characters".to_owned(),
                        ));
                    }
                    requires.push(match &choice.requires {
                        Some(expr) => Some(
                            cx.expr(expr, ValueType::Boolean)
                                .map_err(|fault| node_fail(fault.rule, fault.expected))?,
                        ),
                        None => None,
                    });
                    choices.push(arrow(&choice.to, name)?);
                }
                Step::Dialogue {
                    node: dialogue.clone(),
                    values,
                    labels,
                    requires,
                    choices,
                    next: arrow(&dialogue.next, name)?,
                    left: arrow(&dialogue.left, name)?,
                }
            }
            Node::Effect(effect) => {
                let owners = effect.owners();
                if !owners.is_empty() && !owners.contains(&owner) && owner != RunnerKind::ANY {
                    return Err(node_fail(
                        "not for this owner",
                        format!("not for {} owners", owner.name()),
                    ));
                }
                cx.subject_read = false;
                cx.flow_read = None;
                cx.holds = None;
                let call = effect
                    .compile(&mut cx)
                    .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                let look = effect
                    .look(&mut cx)
                    .map_err(|fault| node_fail(fault.rule, fault.expected))?;
                needs_subject[index] |= effect.needs_subject() || cx.subject_read;
                let reaches = effect.reach(&cx);
                cx.reached
                    .extend(reaches.into_iter().map(|reach| (Some(name), reach)));
                let outputs = effect
                    .outputs()
                    .into_iter()
                    .map(|(output, to)| match to.to() {
                        None => Ok((output, None)),
                        Some(to) => index_of(to).map(|to| (output, Some(to))).ok_or_else(|| {
                            node_fail(
                                "unknown node",
                                format!("{to:?}{}", nearest_note(to, names.iter().copied())),
                            )
                        }),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let place = from_the_start.iter().position(|held| *held == name);
                if let (Some(place), Some(hold)) = (place, cx.holds.take()) {
                    if let Some(read) = cx.flow_read {
                        return Err(node_fail(
                            "held before the flow",
                            format!(
                                "what is held from the start of a state is worked out before any \
                                 step runs: it cannot read {read}"
                            ),
                        ));
                    }
                    rows.push((place, hold));
                    Step::Held {
                        next: outputs.first().and_then(|(_, to)| *to),
                    }
                } else {
                    Step::Effect {
                        def: effect.clone(),
                        call,
                        look,
                        outputs,
                        pauses: effect.pauses(),
                        keeps_box: effect.keeps_box(),
                    }
                }
            }
        };
        steps.push(step);
    }
    cx.node = None;
    may_do
        .reaches
        .extend(cx.reached.iter().map(|(_, reach)| reach.clone()));
    for (node, reach) in &cx.reached {
        if let Some(fault) = reach.unmet(&may_do.reaches) {
            return Err(fail(fault.rule, *node, fault.expected));
        }
    }
    if entries.is_empty() {
        return Err(fail("unreachable node", None, "no on node".to_owned()));
    }
    for name in cx.variables.keys() {
        if !cx.used_vars.contains(name) {
            return Err(fail(
                "unused variable",
                None,
                format!("{name} is never used"),
            ));
        }
    }
    may_do.sure = sure_reaches(&steps, &entries, &names, &cx.reached);
    let successors: Vec<Vec<StepIndex>> = steps.iter().map(step_successors).collect();
    let mut reachable = vec![false; names.len()];
    let mut subject_free = vec![false; names.len()];
    for (entry, event) in &entries {
        let mut todo = vec![*entry];
        while let Some(StepIndex(node)) = todo.pop() {
            if reachable[node] && (event.has_subject() || subject_free[node]) {
                continue;
            }
            reachable[node] = true;
            if !event.has_subject() {
                subject_free[node] = true;
            }
            todo.extend(successors[node].iter().copied());
        }
    }
    for (index, name) in names.iter().enumerate() {
        if !reachable[index] {
            return Err(fail(
                "unreachable node",
                Some(name),
                "no on node leads here".to_owned(),
            ));
        }
        if subject_free[index] && needs_subject[index] {
            return Err(fail(
                "no subject here",
                Some(name),
                "reached from an event without a subject".to_owned(),
            ));
        }
    }
    let pauses: Vec<bool> = source.nodes.values().map(Node::pauses).collect();
    bound_steps(&steps, &pauses, &names, &successors, &entries, &fail)?;
    rows.sort_by_key(|(place, _)| *place);
    let any_needs_subject = needs_subject.iter().any(|needs| *needs);
    Ok(Arc::new(Procedure {
        id: ProcedureId(NEXT_PROCEDURE.fetch_add(1, Ordering::Relaxed)),
        owner,
        label: source.label,
        identity: source.identity,
        camera: source.camera,
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        steps,
        entries,
        rows: rows.into_iter().map(|(_, hold)| hold).collect(),
        state: owned_slots(&source.state),
        locals: owned_slots(&source.locals),
        may_do,
        returns,
        needs_subject: any_needs_subject,
    }))
}

static NEXT_PROCEDURE: AtomicU64 = AtomicU64::new(1);

struct Source<'c> {
    state: Vec<(&'c str, ValueType)>,
    locals: Vec<(&'c str, ValueType)>,
    nodes: &'c BTreeMap<String, Node>,
    label: String,
    identity: String,
    camera: DialogueCamera,
}

fn owned_slots(slots: &[(&str, ValueType)]) -> Vec<(String, ValueType)> {
    slots
        .iter()
        .map(|(name, ty)| ((*name).to_owned(), *ty))
        .collect()
}

/// The event fields a node can read: those of the event every entry reaching it raises. A node
/// reached by entries that raise different fields reads none, since a flow carries only the fields
/// of the entry that started it.
fn event_fields_by_node(
    nodes: &BTreeMap<String, Node>,
) -> HashMap<&str, &'static [(&'static str, ValueType)]> {
    let mut fields: HashMap<&str, Option<&'static [(&'static str, ValueType)]>> = HashMap::new();
    for (entry, node) in nodes {
        let Node::On { event, .. } = node else {
            continue;
        };
        let raised = event.fields();
        let mut seen = HashSet::new();
        let mut todo = vec![entry.as_str()];
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            let slot = fields.entry(name).or_insert(Some(raised));
            if slot.is_some_and(|known| known != raised) {
                *slot = None;
            }
            if let Some(node) = nodes.get(name) {
                todo.extend(node_arrows(node));
            }
        }
    }
    fields
        .into_iter()
        .filter_map(|(name, fields)| fields.map(|fields| (name, fields)))
        .collect()
}

fn node_arrows(node: &Node) -> Vec<&str> {
    node.exits()
        .into_iter()
        .filter_map(|(_, arrow)| arrow.to())
        .collect()
}

/// The reaches each event surely leads to: what is held from the start of the state it begins, and
/// what its flow comes to along its one way on, before a step that could stop it or ask: a test, a
/// chance, a wait, a loop, a call, a conversation, or an effect with more than one way out, which
/// may be refused.
fn sure_reaches(
    steps: &[Step],
    entries: &[(StepIndex, ScriptEvent)],
    names: &[&str],
    reached: &[(Option<&str>, Reach)],
) -> Vec<(EventKind, Reach)> {
    let of_step = move |step: usize| {
        reached
            .iter()
            .filter(move |(node, _)| *node == Some(names[step]))
            .map(|(_, reach)| reach.clone())
    };
    let mut sure = Vec::new();
    for (entry, event) in entries {
        if event.begins() {
            let held = (0..steps.len()).filter(|step| matches!(steps[*step], Step::Held { .. }));
            sure.extend(held.flat_map(of_step).map(|reach| (event.kind(), reach)));
        }
        let mut passed = HashSet::new();
        let mut at = Some(*entry);
        while let Some(step) = at.filter(|step| passed.insert(*step)) {
            at = match &steps[step.0] {
                Step::On { next } | Step::Set { next, .. } | Step::Held { next } => *next,
                Step::Effect { outputs, .. } if outputs.len() <= 1 => {
                    sure.extend(of_step(step.0).map(|reach| (event.kind(), reach)));
                    outputs.first().and_then(|(_, next)| *next)
                }
                _ => None,
            };
        }
    }
    sure
}

/// Which of `nodes` a flow can reach with the values `variables` hold: every node, but past an
/// `if` on `given` only the way its variable leads.
fn settled_live(
    nodes: &BTreeMap<String, Node>,
    variables: &HashMap<&str, (VariableType, Option<Bound>)>,
) -> Vec<bool> {
    let names: Vec<&str> = nodes.keys().map(String::as_str).collect();
    let index_of = |name: &str| names.iter().position(|known| *known == name);
    let mut live = vec![false; names.len()];
    let mut todo: Vec<usize> = nodes
        .values()
        .enumerate()
        .filter(|(_, node)| matches!(node, Node::On { .. }))
        .map(|(index, _)| index)
        .collect();
    let structural: Vec<bool> = {
        let mut reached = vec![false; names.len()];
        let mut todo = todo.clone();
        while let Some(at) = todo.pop() {
            if std::mem::replace(&mut reached[at], true) {
                continue;
            }
            let node = &nodes[names[at]];
            todo.extend(
                node.exits()
                    .into_iter()
                    .filter_map(|(_, to)| index_of(to.to()?)),
            );
        }
        reached
    };
    while let Some(at) = todo.pop() {
        if std::mem::replace(&mut live[at], true) {
            continue;
        }
        let node = &nodes[names[at]];
        let ways = ways(node, |var| is_given(variables, var));
        todo.extend(ways.into_iter().filter_map(|to| index_of(to.to()?)));
    }
    // A node no flow reaches at all is the unreachable-node rule's to refuse, so it compiles.
    live.iter()
        .zip(structural)
        .map(|(live, reached)| *live || !reached)
        .collect()
}

/// Whether the variable `name` holds a value, when there is one of the name.
fn is_given(variables: &HashMap<&str, (VariableType, Option<Bound>)>, name: &str) -> Option<bool> {
    variables.get(name).map(|(_, value)| value.is_some())
}

fn step_successors(step: &Step) -> Vec<StepIndex> {
    let arrows: Vec<Option<StepIndex>> = match step {
        Step::On { next }
        | Step::Held { next }
        | Step::Wait { next, .. }
        | Step::Set { next, .. } => vec![*next],
        Step::If { yes, no, .. } => vec![*yes, *no],
        Step::Random { outputs, .. } => outputs.clone(),
        Step::Repeat { each, then, .. } => vec![*each, *then],
        Step::Run { next, .. } => vec![*next],
        Step::Return { .. } => vec![],
        Step::Settled { exits } => exits.clone(),
        Step::Dialogue {
            choices,
            next,
            left,
            ..
        } => {
            let mut all = choices.clone();
            all.push(*next);
            all.push(*left);
            all
        }
        Step::Effect { outputs, .. } => outputs.iter().map(|(_, to)| *to).collect(),
    };
    arrows.into_iter().flatten().collect()
}

fn bound_steps(
    steps: &[Step],
    pauses: &[bool],
    names: &[&str],
    successors: &[Vec<StepIndex>],
    entries: &[(StepIndex, ScriptEvent)],
    fail: &impl Fn(&'static str, Option<&str>, String) -> ScriptError,
) -> Result<(), ScriptError> {
    let mut walk = Walk {
        steps,
        pauses,
        names,
        successors,
        path: Vec::new(),
        memo: HashMap::new(),
        fail,
    };
    let mut sources: Vec<StepIndex> = entries.iter().map(|(entry, _)| *entry).collect();
    sources.extend((0..steps.len()).filter(|node| pauses[*node]).map(StepIndex));
    for source in sources {
        let starts: Vec<StepIndex> = if pauses[source.0] {
            successors[source.0].clone()
        } else {
            vec![source]
        };
        for start in starts {
            walk.longest(start)?;
        }
    }
    Ok(())
}

struct Walk<'a, F> {
    steps: &'a [Step],
    pauses: &'a [bool],
    names: &'a [&'a str],
    successors: &'a [Vec<StepIndex>],
    path: Vec<StepIndex>,
    memo: HashMap<StepIndex, usize>,
    fail: &'a F,
}

impl<F: Fn(&'static str, Option<&str>, String) -> ScriptError> Walk<'_, F> {
    fn longest(&mut self, node: StepIndex) -> Result<usize, ScriptError> {
        if self.pauses[node.0] {
            return Ok(1);
        }
        if let Some(known) = self.memo.get(&node) {
            return Ok(*known);
        }
        if self.path.contains(&node) {
            let cycle: Vec<&str> = self
                .path
                .iter()
                .skip_while(|seen| **seen != node)
                .map(|seen| self.names[seen.0])
                .chain([self.names[node.0]])
                .collect();
            return Err((self.fail)(
                "loop without a wait",
                Some(self.names[node.0]),
                cycle.join(" → "),
            ));
        }
        self.path.push(node);
        let cost = match &self.steps[node.0] {
            Step::Repeat {
                at_most,
                each,
                then,
                ..
            } => {
                let body = match each {
                    Some(each) => self.longest(*each)?,
                    None => 0,
                };
                let after = match then {
                    Some(then) => self.longest(*then)?,
                    None => 0,
                };
                (*at_most as usize) * (1 + body) + 1 + after
            }
            _ => {
                let mut most = 0;
                for next in &self.successors[node.0] {
                    most = most.max(self.longest(*next)?);
                }
                1 + most
            }
        };
        self.path.pop();
        if cost > MAX_STEPS {
            return Err((self.fail)(
                "too many steps",
                Some(self.names[node.0]),
                format!("{cost} steps between pauses, at most {MAX_STEPS}"),
            ));
        }
        self.memo.insert(node, cost);
        Ok(cost)
    }
}

pub struct Compiler<'c> {
    pub content: &'c Content,
    owner: RunnerKind,
    row: Option<OwnerRow>,
    identity: String,
    variables: HashMap<&'c str, (VariableType, Option<Bound<'c>>)>,
    state: Vec<(&'c str, ValueType)>,
    locals: Vec<(&'c str, ValueType)>,
    node: Option<&'c str>,
    used_vars: HashSet<&'c str>,
    stack: Vec<ScriptId>,
    subject_read: bool,
    /// What the values compiled read that only a flow's steps put there.
    flow_read: Option<&'static str>,
    /// What the effect compiled holds, when it is one that lasts.
    holds: Option<Hold>,
    reached: Vec<(Option<&'c str>, Reach)>,
    event_fields: &'static [(&'static str, ValueType)],
    /// A value whoever runs what is being compiled tells it beside the event's fields.
    beside: Option<(&'static str, ValueType)>,
    camera: DialogueCamera,
}

type Arithmetic = (fn(i64, i64) -> i64, fn(f64, f64) -> f64);

impl<'c> Compiler<'c> {
    pub fn standalone(content: &'c Content) -> Compiler<'c> {
        Compiler {
            content,
            owner: RunnerKind::ANY,
            row: None,
            identity: "condition".to_owned(),
            variables: HashMap::new(),
            state: Vec::new(),
            locals: Vec::new(),
            node: None,
            used_vars: HashSet::new(),
            stack: Vec::new(),
            subject_read: false,
            flow_read: None,
            holds: None,
            reached: Vec::new(),
            event_fields: &[],
            beside: None,
            camera: DialogueCamera::default(),
        }
    }

    pub fn owner(&self) -> RunnerKind {
        self.owner
    }

    /// The row whose script this is, when it is a row's own.
    pub fn owner_row(&self) -> Option<OwnerRow> {
        self.row
    }

    /// What saves call the script being compiled by.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// How the dialogue of the script being compiled is seen.
    pub fn camera(&self) -> DialogueCamera {
        self.camera
    }

    pub fn node(&self) -> Option<&'c str> {
        self.node
    }

    /// Compiles with `compile` what reads the fields of another event than the one that reaches
    /// the node: a test that is judged apart from the flow, on a happening of its own.
    pub fn reading_event<R>(
        &mut self,
        fields: &'static [(&'static str, ValueType)],
        compile: impl FnOnce(&mut Compiler<'c>) -> R,
    ) -> R {
        let flows = std::mem::replace(&mut self.event_fields, fields);
        let subject_read = self.subject_read;
        let compiled = compile(self);
        self.event_fields = flows;
        self.subject_read = subject_read;
        compiled
    }

    /// Notes that what is being compiled acts on the flow's subject.
    pub fn reads_subject(&mut self) {
        self.subject_read = true;
    }

    /// The call of an effect that holds something for as long as its owner's state lasts, which
    /// `hold` puts on: made without a flow where the script holds it from the state's start.
    pub fn lasting(
        &mut self,
        hold: impl Fn(&mut World, &FlowCx) + Send + Sync + 'static,
    ) -> EffectCall {
        let hold: Hold = Arc::new(hold);
        self.holds = Some(Arc::clone(&hold));
        Box::new(move |world, _, cx| {
            hold(world, cx);
            EffectStep::Done
        })
    }

    /// Compiles with `compile` what also reads `field` as an event value: one that whoever runs
    /// it tells it after the fields of the event that reaches the node, at the place this
    /// returns among a flow's event values.
    pub fn reading_beside<R>(
        &mut self,
        field: (&'static str, ValueType),
        compile: impl FnOnce(&mut Compiler<'c>) -> R,
    ) -> (R, usize) {
        let outer = self.beside.replace(field);
        let compiled = compile(self);
        self.beside = outer;
        (compiled, self.event_fields.len())
    }

    /// Notes that what is being compiled reaches `reach`, for what only reads to tell the
    /// loader's checks what its script depends on.
    pub fn reaching(&mut self, reach: Reach) {
        self.reached.push((self.node, reach));
    }

    pub fn expr(&mut self, expr: &'c Expr, want: ValueType) -> Result<Eval, ScriptFault> {
        let (eval, ty) = self.typed(expr)?;
        fitted(expr, eval, ty, want)
    }

    pub fn opt_expr(
        &mut self,
        expr: Option<&'c Expr>,
        want: ValueType,
    ) -> Result<Option<Eval>, ScriptFault> {
        expr.map(|expr| self.expr(expr, want)).transpose()
    }

    pub fn actor(&mut self, expr: Option<&'c Expr>) -> Result<Eval, ScriptFault> {
        match expr {
            Some(expr) => self.expr(expr, ValueType::Actor),
            None => {
                self.subject_read = true;
                Ok(Box::new(|_, cx: &FlowCx| Value::Actor(cx.subject)))
            }
        }
    }

    /// One actor or a set of them; the subject alone when nothing is named.
    pub fn actors(&mut self, expr: Option<&'c Expr>) -> Result<Eval, ScriptFault> {
        match expr {
            Some(expr) => self.expr(expr, ValueType::Actors),
            None => {
                self.subject_read = true;
                Ok(Box::new(|_, cx: &FlowCx| {
                    Value::Actors(cx.subject.into_iter().collect())
                }))
            }
        }
    }

    /// An actor here or a player wherever they play; the subject when nothing is named.
    pub fn actor_anywhere(&mut self, expr: Option<&'c Expr>) -> Result<Eval, ScriptFault> {
        match expr {
            Some(expr) => self.anywhere(expr, ValueType::Actor),
            None => self.actor(None),
        }
    }

    /// Actors here or a player wherever they play; the subject alone when nothing is named.
    pub fn actors_anywhere(&mut self, expr: Option<&'c Expr>) -> Result<Eval, ScriptFault> {
        match expr {
            Some(expr) => self.anywhere(expr, ValueType::Actors),
            None => self.actors(None),
        }
    }

    fn anywhere(&mut self, expr: &'c Expr, here: ValueType) -> Result<Eval, ScriptFault> {
        let (eval, ty) = self.typed(expr)?;
        if ty == ValueType::GlobalPlayer {
            Ok(eval)
        } else {
            fitted(expr, eval, ty, here)
        }
    }

    pub fn fill<T: Clone>(
        &mut self,
        fill: &Fill<T>,
        ty: VariableType,
        extract: impl Fn(&Bound) -> Option<T>,
    ) -> Result<T, ScriptFault> {
        match fill {
            Fill::Const(value) => Ok(value.clone()),
            Fill::Var { var } => {
                let value = self.var(var)?;
                extract(value)
                    .ok_or_else(|| ScriptFault::new("wrong type", format!("{var} is not a {ty:?}")))
            }
        }
    }

    pub fn peek<T: Clone>(
        &self,
        fill: &Fill<T>,
        extract: impl Fn(&Bound) -> Option<T>,
    ) -> Option<T> {
        match fill {
            Fill::Const(value) => Some(value.clone()),
            Fill::Var { var } => self
                .variables
                .get(var.as_str())
                .and_then(|(_, value)| value.as_ref().and_then(extract)),
        }
    }

    /// The place a place variable holds, when `fill` is one and it has a value already.
    pub fn peek_place<P: PlaceDef + Clone>(&self, fill: &Fill<P>) -> Option<P> {
        self.peek(fill, |value| match value {
            Bound::Place(place) => place.downcast_ref::<P>().cloned(),
            _ => None,
        })
    }

    pub fn peek_audio(&self, fill: &Fill<SfxId>) -> Option<SfxId> {
        self.peek(fill, |value| match value {
            Bound::Audio(audio) => Some(*audio),
            _ => None,
        })
    }

    pub fn place<P: PlaceDef + Clone>(&mut self, fill: &Fill<P>) -> Result<P, ScriptFault> {
        self.fill(fill, VariableType::Place, |value| match value {
            Bound::Place(place) => place.downcast_ref::<P>().cloned(),
            _ => None,
        })
    }

    pub fn row<Row: ContentFile>(
        &mut self,
        fill: &Fill<ContentId<Row>>,
    ) -> Result<ContentId<Row>, ScriptFault> {
        self.fill(fill, VariableType::Row, |value| match value {
            Bound::Row(row) if row.table == Row::TABLE => Some(ContentId::new(row.raw)),
            _ => None,
        })
    }

    pub fn audio(&mut self, fill: &Fill<SfxId>) -> Result<SfxId, ScriptFault> {
        self.fill(fill, VariableType::Audio, |value| match value {
            Bound::Audio(audio) => Some(*audio),
            _ => None,
        })
    }

    pub fn var(&mut self, name: &str) -> Result<&Bound<'c>, ScriptFault> {
        let Some((name, _)) = self.variables.get_key_value(name) else {
            return Err(ScriptFault::new(
                "unknown variable",
                format!(
                    "{name}{}",
                    nearest_note(name, self.variables.keys().copied())
                ),
            ));
        };
        let name: &'c str = name;
        self.used_vars.insert(name);
        self.variables[name].1.as_ref().ok_or(ScriptFault::new(
            "missing value",
            format!("{name} has no value"),
        ))
    }

    fn expr_tracking(
        &mut self,
        expr: &'c Expr,
        want: ValueType,
    ) -> Result<(Eval, bool), ScriptFault> {
        self.subject_read = false;
        let eval = self.expr(expr, want)?;
        Ok((eval, self.subject_read))
    }

    fn typed_tracking(&mut self, expr: &'c Expr) -> Result<(Eval, ValueType, bool), ScriptFault> {
        self.subject_read = false;
        let (eval, ty) = self.typed(expr)?;
        Ok((eval, ty, self.subject_read))
    }

    fn event_field(&self, name: &str) -> Option<(usize, ValueType)> {
        self.event_fields
            .iter()
            .position(|(known, _)| *known == name)
            .map(|index| (index, self.event_fields[index].1))
            .or_else(|| {
                let (known, ty) = self.beside?;
                (known == name).then_some((self.event_fields.len(), ty))
            })
    }

    fn local(&self, name: &str) -> Option<(usize, ValueType)> {
        self.locals
            .iter()
            .position(|(known, _)| *known == name)
            .map(|index| (index, self.locals[index].1))
    }

    fn state(&self, name: &str) -> Option<(usize, ValueType)> {
        self.state
            .iter()
            .position(|(known, _)| *known == name)
            .map(|index| (index, self.state[index].1))
    }

    pub fn typed(&mut self, expr: &'c Expr) -> Result<(Eval, ValueType), ScriptFault> {
        if expr.depth() > expr::MAX_DEPTH {
            return Err(ScriptFault::new(
                "out of range",
                format!("expressions nest at most {} deep", expr::MAX_DEPTH),
            ));
        }
        if expr.size() > expr::MAX_EXPR_NODES {
            return Err(ScriptFault::new(
                "out of range",
                format!("expressions hold at most {} nodes", expr::MAX_EXPR_NODES),
            ));
        }
        self.typed_inner(expr)
    }

    fn typed_inner(&mut self, expr: &'c Expr) -> Result<(Eval, ValueType), ScriptFault> {
        Ok(match expr {
            Expr::Bool(value) => (constant(Value::Bool(*value)), ValueType::Boolean),
            Expr::Int(value) => (constant(Value::Int(*value)), ValueType::Integer),
            Expr::Num(value) => (constant(Value::Num(*value)), ValueType::Number),
            Expr::Text(value) => (constant(Value::Text(value.clone())), ValueType::Text),
            Expr::Given { var: name } => {
                let Some((name, (_, value))) = self.variables.get_key_value(name.as_str()) else {
                    return Err(ScriptFault::new(
                        "unknown variable",
                        format!(
                            "{name}{}",
                            nearest_note(name, self.variables.keys().copied())
                        ),
                    ));
                };
                let (name, given): (&'c str, bool) = (name, value.is_some());
                self.used_vars.insert(name);
                (constant(Value::Bool(given)), ValueType::Boolean)
            }
            Expr::Var { var: name } => match *self.var(name)? {
                Bound::Integer(value) => (constant(Value::Int(value)), ValueType::Integer),
                Bound::Number(value) => (constant(Value::Num(value)), ValueType::Number),
                Bound::Boolean(value) => (constant(Value::Bool(value)), ValueType::Boolean),
                Bound::Text(value) => (constant(Value::Text(value.to_owned())), ValueType::Text),
                Bound::Condition(condition) => (
                    self.expr(condition, ValueType::Boolean)?,
                    ValueType::Boolean,
                ),
                Bound::LocalPlayer(named) => {
                    let named = named.to_owned();
                    (
                        Box::new(move |world, _| {
                            Value::Actor((Vocabulary::get().players_host().local)(world, &named))
                        }),
                        ValueType::Actor,
                    )
                }
                Bound::Actor(found) => (self.actor(Some(found))?, ValueType::Actor),
                Bound::GlobalPlayer(named) => {
                    let named = named.to_owned();
                    (
                        Box::new(move |world, _| {
                            Value::GlobalPlayer((Vocabulary::get().players_host().global)(
                                world, &named,
                            ))
                        }),
                        ValueType::GlobalPlayer,
                    )
                }
                Bound::GlobalActor(found) => {
                    let found = self.actor(Some(found))?;
                    (
                        Box::new(move |world, cx| {
                            Value::GlobalPlayer(found(world, cx).as_actor().and_then(|actor| {
                                (Vocabulary::get().players_host().global_of)(world, actor)
                            }))
                        }),
                        ValueType::GlobalPlayer,
                    )
                }
                Bound::Place(ref place) => {
                    let place = place.clone();
                    (
                        Box::new(move |world, _| Value::Point(place.point_in(world))),
                        ValueType::Point,
                    )
                }
                Bound::Name(_) | Bound::Row(_) | Bound::Audio(_) => {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("{name} is not a value an expression can read"),
                    ));
                }
            },
            Expr::Local { local: name } => {
                let (index, ty) = self
                    .local(name)
                    .ok_or_else(|| ScriptFault::new("unknown variable", format!("local {name}")))?;
                self.flow_read = Some("a local");
                (Box::new(move |_, cx: &FlowCx| cx.locals[index].clone()), ty)
            }
            Expr::State { state: name } => {
                let (index, ty) = self
                    .state(name)
                    .ok_or_else(|| ScriptFault::new("unknown variable", format!("state {name}")))?;
                self.flow_read = Some("the state");
                (Box::new(move |_, cx: &FlowCx| cx.state[index].clone()), ty)
            }
            Expr::Event { event: name } => {
                let (index, ty) = self.event_field(name).ok_or_else(|| {
                    ScriptFault::new("unknown field", format!("the event has no field {name}"))
                })?;
                (Box::new(move |_, cx: &FlowCx| cx.event_field(index)), ty)
            }
            Expr::Query(query) => {
                let ty = query.value_type(self);
                if query.reads_subject() {
                    self.subject_read = true;
                }
                (query.compile(self)?, ty)
            }
            Expr::All { of: list } | Expr::Any { of: list } => {
                let all = matches!(expr, Expr::All { .. });
                let parts = self.list(list, ValueType::Boolean)?;
                (
                    Box::new(move |world, cx| {
                        let mut result = all;
                        for part in &parts {
                            let held = part(world, cx).truthy();
                            if all && !held {
                                result = false;
                                break;
                            }
                            if !all && held {
                                result = true;
                                break;
                            }
                        }
                        Value::Bool(result)
                    }),
                    ValueType::Boolean,
                )
            }
            Expr::Not { of } => {
                let of = self.expr(of, ValueType::Boolean)?;
                (
                    Box::new(move |world, cx| Value::Bool(!of(world, cx).truthy())),
                    ValueType::Boolean,
                )
            }
            Expr::Equal { a, b } | Expr::NotEqual { a, b } => {
                let negate = matches!(expr, Expr::NotEqual { .. });
                let (a, ta) = self.typed_inner(a)?;
                let (b, tb) = self.typed_inner(b)?;
                if !(ta.accepts(tb) || tb.accepts(ta)) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("comparing {} with {}", ta.name(), tb.name()),
                    ));
                }
                (
                    Box::new(move |world, cx| {
                        let a = a(world, cx);
                        let b = b(world, cx);
                        let equal = match (&a, &b) {
                            (Value::Int(a), Value::Int(b)) => a == b,
                            (Value::Text(a), Value::Text(b)) => a == b,
                            (Value::Bool(a), Value::Bool(b)) => a == b,
                            (Value::Actor(a), Value::Actor(b)) => a == b,
                            (Value::GlobalPlayer(a), Value::GlobalPlayer(b)) => a == b,
                            (Value::Point(a), Value::Point(b)) => a == b,
                            _ => a.as_num() == b.as_num(),
                        };
                        Value::Bool(equal != negate)
                    }),
                    ValueType::Boolean,
                )
            }
            Expr::Less { a, b }
            | Expr::AtMost { a, b }
            | Expr::More { a, b }
            | Expr::AtLeast { a, b } => {
                let (a, b, _) = self.numeric(a, b)?;
                let compare: fn(f64, f64) -> bool = match expr {
                    Expr::Less { .. } => |a, b| a < b,
                    Expr::AtMost { .. } => |a, b| a <= b,
                    Expr::More { .. } => |a, b| a > b,
                    _ => |a, b| a >= b,
                };
                (
                    Box::new(move |world, cx| {
                        Value::Bool(compare(a(world, cx).as_num(), b(world, cx).as_num()))
                    }),
                    ValueType::Boolean,
                )
            }
            Expr::Add { a, b }
            | Expr::Subtract { a, b }
            | Expr::Multiply { a, b }
            | Expr::Min { a, b }
            | Expr::Max { a, b } => {
                let (a, b, integer) = self.numeric(a, b)?;
                let (on_ints, on_nums): Arithmetic = match expr {
                    Expr::Add { .. } => (i64::saturating_add, |a, b| a + b),
                    Expr::Subtract { .. } => (i64::saturating_sub, |a, b| a - b),
                    Expr::Multiply { .. } => (i64::saturating_mul, |a, b| a * b),
                    Expr::Min { .. } => (i64::min, f64::min),
                    _ => (i64::max, f64::max),
                };
                if integer {
                    (
                        Box::new(move |world, cx| {
                            Value::Int(on_ints(a(world, cx).as_int(), b(world, cx).as_int()))
                        }),
                        ValueType::Integer,
                    )
                } else {
                    (
                        Box::new(move |world, cx| {
                            Value::Num(on_nums(a(world, cx).as_num(), b(world, cx).as_num()))
                        }),
                        ValueType::Number,
                    )
                }
            }
            Expr::Divide { a, b } => {
                let (a, b, _) = self.numeric(a, b)?;
                (
                    Box::new(move |world, cx| {
                        let divisor = b(world, cx).as_num();
                        Value::Num(if divisor == 0.0 {
                            0.0
                        } else {
                            a(world, cx).as_num() / divisor
                        })
                    }),
                    ValueType::Number,
                )
            }
            Expr::Round { of } => {
                let of = self.expr(of, ValueType::Number)?;
                (
                    Box::new(move |world, cx| Value::Int(of(world, cx).as_num().round() as i64)),
                    ValueType::Integer,
                )
            }
            Expr::Join { of: list } => {
                if list.len() > expr::MAX_LIST {
                    return Err(ScriptFault::new(
                        "out of range",
                        format!("at most {} parts", expr::MAX_LIST),
                    ));
                }
                let mut parts = Vec::new();
                for part in list.iter() {
                    parts.push(self.typed_inner(part)?.0);
                }
                (
                    Box::new(move |world, cx| {
                        Value::Text(parts.iter().map(|part| part(world, cx).as_text()).collect())
                    }),
                    ValueType::Text,
                )
            }
        })
    }

    fn list(&mut self, list: &'c [Expr], want: ValueType) -> Result<Vec<Eval>, ScriptFault> {
        if list.len() > expr::MAX_LIST {
            return Err(ScriptFault::new(
                "out of range",
                format!("at most {} parts", expr::MAX_LIST),
            ));
        }
        list.iter().map(|part| self.expr(part, want)).collect()
    }

    fn numeric(&mut self, a: &'c Expr, b: &'c Expr) -> Result<(Eval, Eval, bool), ScriptFault> {
        let (a, ta) = self.typed_inner(a)?;
        let (b, tb) = self.typed_inner(b)?;
        for ty in [ta, tb] {
            if !ValueType::Number.accepts(ty) {
                return Err(ScriptFault::new(
                    "wrong type",
                    format!("{} is not a number", ty.name()),
                ));
            }
        }
        Ok((a, b, ta == ValueType::Integer && tb == ValueType::Integer))
    }
}

fn constant(value: Value) -> Eval {
    Box::new(move |_, _| value.clone())
}

fn nearest_note<'a>(wanted: &str, known: impl Iterator<Item = &'a str>) -> String {
    let known: Vec<String> = known.map(str::to_owned).collect();
    nearest(&known, wanted)
        .map(|near| format!(" · nearest {near:?}"))
        .unwrap_or_default()
}

/// `eval` as a value of the type `want`, when what `expr` gives can stand for one.
fn fitted(expr: &Expr, eval: Eval, ty: ValueType, want: ValueType) -> Result<Eval, ScriptFault> {
    if !want.accepts(ty) {
        return Err(ScriptFault::new(
            "wrong type",
            format!(
                "{} is {}, expected {}",
                expr.kind().name(),
                ty.name(),
                want.name()
            ),
        ));
    }
    Ok(if ty == want {
        eval
    } else {
        Box::new(move |world, cx| eval(world, cx).widened(want))
    })
}
