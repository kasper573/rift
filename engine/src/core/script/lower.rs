//! How the script of a thing becomes the nodes flows run over: for each trigger the nodes it leads
//! to, with what is handed from one to another in reach of those that read it.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Deref;
use std::sync::Arc;

use super::behaviour::{Behaviour, NodeDoes, NodeKey, READS, Script, ScriptNode};
use super::bind::ScriptSite;
use super::comes_to::{Who, WholeFormula};
use super::compile::OwnerRow;
use super::dialogue::{DialogueNode, MAX_CHOICES, MAX_LINES};
use super::formula::{Formula, UnableReason, WordDef};
use super::handed::{HandedBy, HandedKind, HandedOn, SHARER};
use super::node::{Assignment, MAX_CALL_DEPTH, MAX_NODES, MAX_TRIGGERS, Node, RunPart, Target};
use super::order::WhenRun;
use super::routine::{Ask, Handed, RoutineDef, RoutineId, Takes};
use super::steps::{Failure, NoTrigger, ScriptOwner, Spoken, Step, Trigger, WhileRow};
use super::vocabulary::Vocabulary;
use super::{
    Arrow, Compiler, DialogueCamera, EffectDef, Expr, IF_UNABLE, NEXT, Run, RunnerKind,
    ScriptEffect, ScriptEvent, ValueType, VarValue, Variable, VariableType, valid_node_name,
};
use crate::core::content::id::nearest;
use crate::core::content::locate::escape;
use crate::core::content::{Content, NEEDED};

/// Who the owner of a script is to those it runs about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// Whoever the flow is about, as who wears an item is.
    AsSubject,
    /// A thing with a body of its own.
    AsItself,
    /// Nobody anything can be asked of.
    Nowhere,
}

/// What a feature knows of an owner that the lowering of its script needs, by type.
#[derive(Default)]
pub struct Facts(Vec<Box<dyn Any>>);

impl Facts {
    pub fn with<F: Any>(mut self, fact: F) -> Facts {
        self.0.push(Box::new(fact));
        self
    }

    pub fn get<F: Any>(&self) -> Option<&F> {
        self.0.iter().find_map(|fact| fact.downcast_ref())
    }
}

/// A thing whose behaviour is lowered.
pub struct Behaving<'a> {
    pub content: &'a Content,
    pub row: OwnerRow,
    /// Where its behaviour is written.
    pub site: ScriptSite,
    /// What errors call it.
    pub label: String,
    /// What saves call it.
    pub identity: String,
    /// What it is told each time it does something, as a command is what was typed after it.
    pub inputs: BTreeMap<String, Variable>,
    pub facts: Facts,
}

impl<'a> Behaving<'a> {
    fn nowhere(content: &'a Content, kind: RunnerKind) -> Behaving<'a> {
        Behaving {
            content,
            row: OwnerRow {
                kind,
                table: "",
                row: 0,
                object: None,
            },
            site: ScriptSite::of_file(""),
            label: String::new(),
            identity: String::new(),
            inputs: BTreeMap::new(),
            facts: Facts::default(),
        }
    }

    fn as_owner(&self) -> ScriptOwner<'_> {
        ScriptOwner {
            content: self.content,
            kind: self.row.kind,
            facts: &self.facts,
            inputs: &self.inputs,
        }
    }
}

/// Where a node is entered.
#[derive(Clone)]
pub enum Entry {
    Node(NodeName),
    /// It does nothing of its own: where it leads.
    Through(Arrow),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeName(String);

impl Entry {
    /// An arrow that leads to it.
    pub fn arrow(&self) -> Arrow {
        match self {
            Entry::Node(NodeName(name)) => arrow_to(name),
            Entry::Through(arrow) => arrow.clone(),
        }
    }
}

/// Why something a thing does can't be, and where it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepFault {
    pub rule: &'static str,
    pub site: ScriptSite,
    pub expected: String,
    /// Whether it is something still to be written, rather than something that can't be.
    pub lacking: bool,
}

/// The nodes one trigger leads to, or the rows an owner holds, ready to compile.
#[derive(Clone)]
pub struct Lowered {
    /// What errors call the owner of what it does.
    pub label: String,
    /// What saves call whoever says its lines.
    pub identity: String,
    pub camera: DialogueCamera,
    pub nodes: BTreeMap<String, Node>,
    pub rows: Vec<LoweredRow>,
    pub state: BTreeMap<String, ValueType>,
    pub locals: BTreeMap<String, ValueType>,
    pub inputs: BTreeMap<String, Variable>,
    pub values: BTreeMap<String, VarValue>,
    /// What saves call its lines.
    pub called: BTreeMap<String, String>,
    /// The node of the file each node comes from.
    pub sites: BTreeMap<String, ScriptSite>,
    pub scope: StateScope,
    /// The value wires that nothing their nodes say reads.
    pub unread: Vec<ScriptSite>,
}

#[derive(Clone)]
pub struct LoweredRow {
    pub effect: ScriptEffect,
    /// What saves call the row by: whose it is, and its name there.
    pub identity: String,
    pub name: String,
    pub site: ScriptSite,
}

/// What shares the values an owner keeps for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StateScope {
    /// What the owner's own file says it does.
    Own,
    Routine(RoutineId),
}

/// Lowers what `behaving` does: its rows, then what each of its triggers leads to in the order they
/// are written in, then those of each routine it uses.
pub fn lower_behaviour<'a>(
    behaving: &'a Behaving<'a>,
    behaviour: &'a Behaviour,
) -> Result<Vec<Arc<Lowered>>, Vec<StepFault>> {
    let spec = Vocabulary::get().spec(behaving.row.kind);
    let mut cx = Lowering::new(behaving, spec.stands, spec.camera);
    let own = cx.own_scope(behaviour);
    let mut roots = cx.lower_part(own, &behaviour.while_active);
    for (index, used) in behaviour.routines.iter().enumerate() {
        let def = used.routine.get(behaving.content);
        cx.here = Here::of(own, format!("{}/routines/{index}", behaving.site.pointer));
        let Some(scope) = cx.routine_scope(used.routine, def, &used.with, Filling::Attached) else {
            continue;
        };
        roots.extend(cx.lower_part(scope, &def.while_active));
    }
    let triggers = cx.triggers;
    if triggers > MAX_TRIGGERS {
        cx.here = Here::of(own, behaving.site.pointer.clone());
        cx.fault(
            "too many triggers",
            format!("at most {MAX_TRIGGERS} triggers: this has {triggers}"),
        );
    }
    cx.finish(roots)
}

pub fn can_share(content: &Content, kind: RunnerKind, facts: Facts, routine: RoutineId) -> bool {
    static NOTHING_DONE: Behaviour = Behaviour::NOTHING;
    let behaving = Behaving {
        facts,
        ..Behaving::nowhere(content, kind)
    };
    let spec = Vocabulary::get().spec(kind);
    let mut cx = Lowering::new(&behaving, spec.stands, spec.camera);
    let own = cx.own_scope(&NOTHING_DONE);
    cx.here = Here::of(own, String::new());
    let def = routine.get(content);
    let scope = cx.routine_scope(routine, def, &BTreeMap::new(), Filling::Untold);
    let roots = scope.map(|scope| cx.lower_part(scope, &def.while_active));
    match cx.finish(roots.unwrap_or_default()) {
        Ok(_) => true,
        Err(faults) => faults.iter().all(|fault| fault.lacking),
    }
}

/// Lowers a formula that stands by itself in the file of `behaving`, at `pointer`: one judged
/// apart from any script, where the owner stands as `stands`, and what it is judged on tells
/// `told`.
pub fn lower_formula<'a>(
    behaving: &'a Behaving<'a>,
    pointer: &str,
    formula: &Formula,
    stands: Stands,
    told: Vec<HandedOn>,
) -> Result<Expr, Vec<StepFault>> {
    static NOTHING_DONE: Behaviour = Behaviour::NOTHING;
    let mut cx = Lowering::new(behaving, stands, DialogueCamera::default());
    let scope = cx.own_scope(&NOTHING_DONE);
    cx.begin(scope, None);
    cx.here.pointer = format!("{}{pointer}", behaving.site.pointer);
    let lowered = cx.telling(told, |cx| cx.formula(formula));
    if cx.faults.is_empty() {
        Ok(lowered)
    } else {
        Err(cx.faults)
    }
}

/// Lowers a formula a file states where no thing does anything: a condition of a game of `content`
/// that is asked of whoever it is about, and knows nobody else.
pub fn lower_condition(content: &Content, formula: &Formula) -> Result<Expr, Vec<StepFault>> {
    let asked = Behaving::nowhere(content, RunnerKind::ANY);
    lower_formula(&asked, "", formula, Stands::AsSubject, Vec::new())
}

pub struct Lowering<'a> {
    behaving: &'a Behaving<'a>,
    stands: Stands,
    camera: DialogueCamera,
    scopes: Vec<Scope<'a>>,
    drafts: Vec<Draft>,
    here: Here,
    running: Vec<(RoutineId, NodeKey)>,
    triggers: usize,
    nodes_left: usize,
    faults: Vec<StepFault>,
}

/// What a piece of behaviour stands in: its script, its inputs and what it keeps for good.
struct Scope<'a> {
    id: StateScope,
    site: ScriptSite,
    label: String,
    identity: String,
    script: Option<&'a Script>,
    /// What its triggers hand on beside what each tells, where it is a routine.
    asks: Option<&'a BTreeMap<String, Ask>>,
    inputs: BTreeMap<String, Given>,
    outer: Option<usize>,
}

/// What an input holds, as nodes come to read it.
#[derive(Clone)]
enum Given {
    /// One value, known as the owner's behaviour is compiled.
    Value {
        variable: Variable,
        value: Option<VarValue>,
    },
    /// What whoever attached the routine wrote, worked out where it is read.
    Formula(Formula),
    /// What was worked out as the part was run.
    Handed(ValueType),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filling {
    Attached,
    Run,
    Untold,
}

/// Where the lowering stands.
#[derive(Clone)]
struct Here {
    draft: usize,
    scope: usize,
    /// The node that is lowered, whose value wires name what it reads.
    node: Option<NodeKey>,
    pointer: String,
    /// What the happening tells that a test is judged on apart from any script.
    told: Vec<HandedOn>,
    asked: Option<Expr>,
    moving: bool,
    /// Whether what is lowered is asked again and again as the flow stands still.
    asked_again: bool,
}

impl Here {
    fn of(scope: usize, pointer: String) -> Here {
        Here {
            draft: 0,
            scope,
            node: None,
            pointer,
            told: Vec::new(),
            asked: None,
            moving: false,
            asked_again: false,
        }
    }
}

/// What a node reads by one of its names, as a formula comes to it.
#[derive(Clone)]
enum ReadAs {
    Value(Expr),
    /// Each word it can be said to be, with what tells whether it is.
    Said(Vec<(&'static str, Expr)>),
    Input(String),
}

/// The nodes one trigger leads to, named by their numbers until they all are there.
struct Draft {
    scope: usize,
    event: Option<ScriptEvent>,
    /// The nodes of the script its flow may come to, the trigger among them.
    reached: BTreeSet<NodeKey>,
    nodes: Vec<DraftNode>,
    rows: Vec<LoweredRow>,
    /// Where each node of the script that was lowered is entered.
    entries: BTreeMap<NodeKey, Entry>,
    /// The nodes something leads to, to be lowered.
    waiting: VecDeque<NodeKey>,
    led_to: BTreeSet<NodeKey>,
    /// What each node reads by each of its names: nothing while that is being found out.
    read: BTreeMap<(NodeKey, String), Option<ReadAs>>,
    /// The names of those that something its nodes say reads.
    used: BTreeSet<(NodeKey, String)>,
    /// The locals that hold what one of several nodes handed on last, by those nodes and what each
    /// calls it.
    held: BTreeMap<Vec<(NodeKey, String)>, String>,
    /// What each of those locals holds, where the nodes that write it say.
    holds: BTreeMap<String, ValueType>,
    written: Vec<Written>,
    inputs: BTreeSet<String>,
    handed: BTreeMap<String, ValueType>,
}

struct DraftNode {
    /// The node of the script it was made for.
    of: Option<NodeKey>,
    site: ScriptSite,
    called: Option<String>,
    body: DraftBody,
}

enum DraftBody {
    Node(Node),
    Run {
        draft: usize,
        hands: Vec<(String, Expr)>,
        keeps: Vec<(String, String)>,
        next: Arrow,
    },
}

/// A name written, and what tells its type.
struct Written {
    name: String,
    for_good: bool,
    from: WrittenFrom,
    site: ScriptSite,
}

enum WrittenFrom {
    Expr(Expr),
    Part { draft: usize, name: String },
}

/// A node that hands something on to a reader, and what.
struct Source {
    node: NodeKey,
    value: HandedOn,
}

/// The parts of the lowering that steps, triggers, rows and words use.
impl<'a> Lowering<'a> {
    pub fn content(&self) -> &'a Content {
        self.behaving.content
    }

    pub fn owner(&self) -> OwnerRow {
        self.behaving.row
    }

    pub fn fact<F: Any>(&self) -> Option<&'a F> {
        self.behaving.facts.get()
    }

    /// Notes that what is written here can't be.
    pub fn fault(&mut self, rule: &'static str, expected: impl Into<String>) {
        self.note(rule, expected.into(), false);
    }

    /// Notes that what is written here still lacks `needed`: it is no mistake, only unfinished.
    pub fn lacks(&mut self, needed: impl Into<String>) {
        self.note(NEEDED, needed.into(), true);
    }

    fn note(&mut self, rule: &'static str, expected: String, lacking: bool) {
        let fault = StepFault {
            rule,
            site: self.site(),
            expected,
            lacking,
        };
        // A node several triggers lead to is lowered for each of them.
        if !self.faults.contains(&fault) {
            self.faults.push(fault);
        }
    }

    /// Notes that what is written here can't be, and stands in for what it would have given.
    pub fn wrong(&mut self, rule: &'static str, expected: impl Into<String>) -> Expr {
        self.fault(rule, expected);
        Expr::Bool(false)
    }

    /// A node that does `effect` and goes on.
    pub fn effect(&mut self, effect: impl EffectDef) -> Entry {
        let next = self.out(NEXT);
        self.effect_to(effect, next)
    }

    /// A node that does `effect` and goes on to `next`, whatever the node of the script leads to.
    pub fn effect_to(&mut self, effect: impl EffectDef, next: Arrow) -> Entry {
        let mut effect = ScriptEffect::new(effect);
        if let Some((_, first)) = effect.outputs_mut().into_iter().next() {
            *first = next;
        }
        self.emit(Node::Effect(effect))
    }

    /// A node that does `effect`, goes on, and takes the dot of being unable where it fails as one
    /// of `failures`.
    ///
    /// A failure whose dot leads nowhere stays unwired: an effect tells the player why only then.
    pub fn failing(&mut self, effect: impl EffectDef, failures: &[Failure]) -> Entry {
        let next = self.out(NEXT);
        self.failing_to(effect, next, failures)
    }

    /// As `failing`, going on to `next`, whatever the node of the script leads to.
    pub fn failing_to(
        &mut self,
        effect: impl EffectDef,
        next: Arrow,
        failures: &[Failure],
    ) -> Entry {
        let unable = failures
            .iter()
            .map(|(output, reason)| (*output, self.unable(*reason)));
        let unable = unable.collect();
        self.answering(effect, next, unable)
    }

    /// A node that does `effect`, goes on to `next`, and takes each of `answers` from the output it
    /// names.
    pub fn answering(
        &mut self,
        effect: impl EffectDef,
        next: Arrow,
        answers: Vec<(&'static str, Arrow)>,
    ) -> Entry {
        let mut effect = ScriptEffect::new(effect);
        for (index, (output, arrow)) in effect.outputs_mut().into_iter().enumerate() {
            if index == 0 {
                *arrow = next.clone();
            } else if let Some((_, to)) = answers.iter().find(|(named, _)| *named == output) {
                *arrow = to.clone();
            }
        }
        self.emit(Node::Effect(effect))
    }

    /// An arrow to where the dot `dot` of the node leads: nowhere where it has no wire.
    pub fn out(&mut self, dot: &str) -> Arrow {
        self.out_told(dot, None)
    }

    /// An arrow to where the node leads when it was unable to do what it says, for `reason`.
    pub fn unable(&mut self, reason: UnableReason) -> Arrow {
        self.out_told(IF_UNABLE, Some(reason))
    }

    /// An arrow to the node `to`, which a field of the node names.
    pub fn way(&mut self, to: &Option<NodeKey>) -> Arrow {
        match to {
            Some(to) => self.leads(to),
            None => Arrow::default(),
        }
    }

    pub fn emit(&mut self, node: Node) -> Entry {
        let index = self.put(DraftBody::Node(node), None);
        Entry::Node(name_of(index))
    }

    /// The nodes that write `values` in order.
    pub fn write(&mut self, values: Vec<Assignment>, next: Arrow) -> Entry {
        let site = self.site();
        for value in &values {
            let (name, for_good) = match &value.target {
                Target::Local(name) => (name, false),
                Target::State(name) => (name, true),
            };
            if for_good && !Vocabulary::get().spec(self.behaving.row.kind).remembers {
                self.fault(
                    "kept nowhere",
                    format!("nothing remembers {name} for good here"),
                );
            }
            self.draft().written.push(Written {
                name: name.clone(),
                for_good,
                from: WrittenFrom::Expr(value.to.clone()),
                site: site.clone(),
            });
        }
        self.emit(Node::Set { values, next })
    }

    /// The node that keeps `value` under `name`, for good or for those the node leads to.
    pub fn keep(&mut self, name: &str, value: &Formula, for_good: bool) -> Entry {
        let to = self.formula(value);
        let next = self.out(NEXT);
        if for_good {
            let target = Target::State(name.to_owned());
            return self.write(vec![Assignment { target, to }], next);
        }
        let mut locals = self.locals_of(name);
        if locals.is_empty()
            && let Some(node) = self.here.node.clone()
        {
            locals.push(self.local_of(vec![(node, name.to_owned())]));
        }
        let first = locals.first().cloned();
        let copied = |first: &String| Expr::Local {
            local: first.clone(),
        };
        let values = locals.into_iter().enumerate().map(|(index, local)| {
            let copy = (index > 0).then(|| first.as_ref().map(copied)).flatten();
            Assignment {
                target: Target::Local(local),
                to: copy.unwrap_or_else(|| to.clone()),
            }
        });
        let values = values.collect();
        self.write(values, next)
    }

    /// Does the part `part` of `routine`, and goes on after it with what it kept.
    pub fn run_part(
        &mut self,
        routine: RoutineId,
        part: &NodeKey,
        with: &BTreeMap<String, Handed>,
    ) -> Entry {
        let nowhere = Entry::Through(Arrow::default());
        let content = self.behaving.content;
        let def = routine.get(content);
        if !is_part(def, part) {
            let near = nearest_note(part.as_str(), parts(def).map(|(key, _)| key.as_str()));
            let (who, routine) = (self.scope().label.clone(), routine.path(content));
            self.fault(
                "unknown part",
                format!(
                    "{who} runs the part {part:?} of {routine}{near}. \
                     Have that step run another, or take it out.",
                    part = part.as_str()
                ),
            );
            return nowhere;
        }
        if self.nodes_left == 0 {
            return nowhere;
        }
        let call = (routine, part.clone());
        if self.running.contains(&call) {
            self.fault(
                "runs itself",
                format!(
                    "{:?} of {} runs itself",
                    part.as_str(),
                    routine.path(content)
                ),
            );
            return nowhere;
        }
        if self.running.len() + 1 > MAX_CALL_DEPTH {
            self.fault(
                "runs itself",
                format!("parts run at most {MAX_CALL_DEPTH} deep in each other"),
            );
            return nowhere;
        }
        let Some(scope) = self.routine_scope(routine, def, with, Filling::Run) else {
            return nowhere;
        };
        let mut hands = Vec::new();
        for (name, handed) in with {
            if let Some(&Given::Handed(ty)) = self.scopes[scope].inputs.get(name)
                && let Handed::Formula(formula) = handed
            {
                hands.push((handed_name(name), self.formula(formula), ty));
            }
        }
        let read: BTreeSet<String> = match &self.here.node {
            Some(node) => {
                let held = self.drafts[self.here.draft].held.keys().flatten();
                let read = held.filter(|(from, _)| from == node);
                read.map(|(_, name)| name.clone()).collect()
            }
            None => BTreeSet::new(),
        };
        self.running.push(call);
        let outer = self.here.clone();
        let draft = self.begin(scope, Some(ScriptEvent::new(Run {})));
        let handed = hands.iter().map(|(name, _, ty)| (name.clone(), *ty));
        self.drafts[draft].handed = handed.collect();
        let kept = self.lower_from(part, ScriptEvent::new(Run {}), &read);
        self.here = outer;
        self.running.pop();
        let mut keeps = Vec::new();
        for (name, from) in kept {
            for local in self.locals_of(&name) {
                let site = self.site();
                let part = WrittenFrom::Part {
                    draft,
                    name: from.clone(),
                };
                self.draft().written.push(Written {
                    name: local.clone(),
                    for_good: false,
                    from: part,
                    site,
                });
                keeps.push((from.clone(), local));
            }
        }
        let next = self.out(NEXT);
        let index = self.put(
            DraftBody::Run {
                draft,
                hands: hands
                    .into_iter()
                    .map(|(name, value, _)| (name, value))
                    .collect(),
                keeps,
                next,
            },
            None,
        );
        Entry::Node(name_of(index))
    }

    /// The type of what `expr` gives, where that is known before everything kept is.
    pub fn type_known(&self, expr: &Expr) -> Option<ValueType> {
        self.type_of(expr, self.here.draft, &Types::default())
    }

    /// Whether an expression names whoever the flow is about.
    pub fn is_subject(&self, who: &Expr) -> bool {
        (Vocabulary::get().people_host().is_subject)(who)
    }

    /// Whether an expression names the owner, where that has a body of its own.
    pub fn is_owner(&self, who: &Expr) -> bool {
        (Vocabulary::get().people_host().is_owner)(who)
    }

    /// Whether the owner is a thing with a body of its own, which others are measured from.
    pub fn owner_has_body(&self) -> bool {
        self.stands == Stands::AsItself
    }

    pub fn formula(&mut self, formula: &Formula) -> Expr {
        match formula {
            Formula::Whole(number) => Expr::Int(*number),
            Formula::Number(number) => Expr::Num(*number),
            Formula::YesNo(yes) => Expr::Bool(*yes),
            Formula::Text(text) => Expr::Text(text.clone()),
            Formula::Word(word) => {
                let owners = Vocabulary::get().word_owners(word.name());
                let owner = self.behaving.row.kind;
                if !owners.is_empty() && !owners.contains(&owner) {
                    let of = owners.iter().map(|owner| owner.name());
                    return self.wrong(
                        "not for this owner",
                        format!(
                            "`{}` is a word of {} scripts, not of {}",
                            word.name(),
                            of.collect::<Vec<_>>().join(" and "),
                            owner.name()
                        ),
                    );
                }
                word.def().lower(self)
            }
        }
    }

    pub fn formula_if<F: Deref<Target = Formula>>(&mut self, formula: &Option<F>) -> Option<Expr> {
        formula.as_deref().map(|formula| self.formula(formula))
    }

    /// How many of something a step handles: one where it says nothing.
    pub fn how_many(&mut self, count: &Option<WholeFormula>) -> Expr {
        match count {
            None => Expr::Int(1),
            Some(count) => self.formula(count),
        }
    }

    /// Lowers with `lower` what the step holds at `field`, a pointer from it: what is wrong there is
    /// told there.
    pub fn in_field<R>(&mut self, field: &str, lower: impl FnOnce(&mut Self) -> R) -> R {
        self.within(
            |here| here.pointer = format!("{}/{field}", here.pointer),
            lower,
        )
    }

    /// Lowers with `lower` what is asked again while the flow stands still.
    pub fn asked_again<R>(&mut self, lower: impl FnOnce(&mut Self) -> R) -> R {
        self.within(|here| here.asked_again = true, lower)
    }

    /// Whether what is lowered is worked out once, as a flow comes to it.
    pub fn is_asked_once(&self) -> bool {
        self.here.node.is_some() && !self.here.asked_again
    }

    /// The owner itself, as what its script says of it reads it.
    pub fn itself(&mut self) -> Expr {
        let people = Vocabulary::get().people_host();
        match self.stands {
            Stands::AsSubject => (people.subject)(),
            Stands::AsItself => (people.owner)(),
            Stands::Nowhere => {
                let owner = self.behaving.row.kind.name();
                self.wrong("nobody here", format!("a {owner} has no body: say who"))
            }
        }
    }

    pub fn each(&mut self) -> Expr {
        if self.here.moving {
            Expr::Event {
                event: MOVED.to_owned(),
            }
        } else {
            self.wrong("nobody here", "`each` is known only inside a move")
        }
    }

    /// Lowers what is worked out for each of those a step moves.
    pub fn moving<R>(&mut self, lower: impl FnOnce(&mut Self) -> R) -> R {
        self.within(|here| here.moving = true, lower)
    }

    /// Lowers with `lower` what is judged apart from any script, on a happening that tells `told`.
    pub fn telling<R>(&mut self, told: Vec<HandedOn>, lower: impl FnOnce(&mut Self) -> R) -> R {
        self.within(
            |here| {
                here.told = told;
                here.node = None;
            },
            lower,
        )
    }

    /// Whom the step acts on, as an effect says it: nothing where that is whoever the flow is
    /// about.
    pub fn whom(&mut self, who: &Formula) -> Option<Expr> {
        let who = self.formula(who);
        self.unless_subject(who)
    }

    /// As `whom`, being the owner itself while `who` names nobody.
    pub fn whom_or_itself<F: Deref<Target = Formula>>(&mut self, who: &Option<F>) -> Option<Expr> {
        let who = self.someone_or_itself(who);
        self.unless_subject(who)
    }

    /// Whom the step acts on, always said: the owner itself while `who` names nobody.
    pub fn someone_or_itself<F: Deref<Target = Formula>>(&mut self, who: &Option<F>) -> Expr {
        match who {
            Some(who) => self.formula(who),
            None => self.itself_or("someone it is for"),
        }
    }

    /// Whom or where a step is by while it doesn't say, which is the owner itself: where that has
    /// no body the step still lacks `needed`.
    pub fn itself_or(&mut self, needed: &str) -> Expr {
        if self.stands == Stands::Nowhere {
            self.lacks(needed);
            return Expr::Bool(false);
        }
        self.itself()
    }

    fn unless_subject(&self, who: Expr) -> Option<Expr> {
        (!self.is_subject(&who)).then_some(who)
    }

    pub(super) fn about(&mut self, who: &Who, word: &dyn WordDef) -> Expr {
        let who = self.formula(who);
        self.within(|here| here.asked = Some(who), |cx| word.lower(cx))
    }

    /// Whom a word asks: the owner itself, unless it stands in an `about`.
    pub fn asked(&mut self) -> Expr {
        // What stands inside the word asks of whoever it names itself.
        match self.here.asked.take() {
            Some(asked) => asked,
            None => self.itself(),
        }
    }

    /// Whether the word stands in an `about`, for a word only some forms of which ask of someone.
    pub fn stands_in_about(&self) -> bool {
        self.here.asked.is_some()
    }

    /// Whom a word asks, as a query says it: nothing where that is whoever the flow is about.
    pub fn asked_of(&mut self) -> Option<Box<Expr>> {
        let asked = self.asked();
        self.unless_subject(asked).map(Box::new)
    }

    /// What the node reads as `name`.
    pub fn value(&mut self, name: &str) -> Expr {
        match self.read_as(name) {
            None => Expr::Bool(false),
            Some(ReadAs::Value(value)) => value,
            Some(ReadAs::Input(input)) => self.input(&input),
            Some(ReadAs::Said(words)) => {
                let words: Vec<String> = words
                    .iter()
                    .map(|(word, _)| format!("`{name} is {word}`"))
                    .collect();
                self.wrong(
                    "asked with a word",
                    format!("{name} is asked what it is: {}", words.join(", ")),
                )
            }
        }
    }

    /// Whether what the node reads as `name` is `word`.
    pub fn value_is(&mut self, name: &str, word: &str) -> Expr {
        let words = match self.read_as(name) {
            None => return Expr::Bool(false),
            Some(ReadAs::Said(words)) => words,
            Some(ReadAs::Value(_) | ReadAs::Input(_)) => {
                return self.wrong(
                    "asked with a word",
                    format!("{name} is a value of its own, asked nothing"),
                );
            }
        };
        match words.iter().find(|(known, _)| *known == word) {
            Some((_, is)) => is.clone(),
            None => {
                let known: Vec<&str> = words.iter().map(|(word, _)| *word).collect();
                self.wrong(
                    "asked with a word",
                    format!("{name} is never {word}, but {}", known.join(" or ")),
                )
            }
        }
    }

    /// Whether what the node reads as `name` was filled in, where it is an input.
    pub fn value_given(&mut self, name: &str) -> Option<Expr> {
        let Some(ReadAs::Input(input)) = self.read_as(name) else {
            return None;
        };
        Some(match self.given(&input) {
            None => Expr::Bool(false),
            Some(Given::Value { .. }) => {
                self.draft().inputs.insert(input.clone());
                Expr::Given { var: input }
            }
            Some(Given::Handed(_) | Given::Formula(_)) => Expr::Bool(true),
        })
    }

    /// What the input `formula` reads takes, when it reads nothing else.
    pub fn input_type(&mut self, formula: &Formula) -> Option<VariableType> {
        let Some(ReadAs::Input(input)) = self.read_as(formula.as_value()?) else {
            return None;
        };
        match self.scope().inputs.get(&input)? {
            Given::Value { variable, .. } => Some(variable.ty),
            Given::Formula(_) | Given::Handed(_) => None,
        }
    }

    /// The name of the input `formula` reads, where a step takes nothing a formula works out.
    pub fn input_named_by(&mut self, formula: &Formula, expected: &str) -> String {
        let read = formula.as_value().map(|name| self.read_as(name));
        let input = match read {
            Some(Some(ReadAs::Input(input))) => input,
            // What it reads is no value here, which is told already.
            Some(None) => return String::new(),
            Some(Some(ReadAs::Value(_) | ReadAs::Said(_))) | None => {
                self.fault("wrong type", expected);
                return String::new();
            }
        };
        match self.given(&input) {
            None => {}
            Some(Given::Value { .. }) => {
                self.draft().inputs.insert(input.clone());
            }
            Some(Given::Handed(_) | Given::Formula(_)) => {
                self.fault(
                    "wrong type",
                    format!("{input} is worked out as the game runs: {expected}"),
                );
            }
        }
        input
    }

    /// Where what is lowered is written.
    pub fn site(&self) -> ScriptSite {
        self.scope().site.with_pointer(self.here.pointer.clone())
    }
}

/// What an effect that moves several tells beside what happened: the one it moves.
const MOVED: &str = "moved";

/// What the arrows of a draft call a node of the script, until its entry is known.
const OF_SCRIPT: char = '#';

fn name_of(index: usize) -> NodeName {
    NodeName(format!("n{index}"))
}

fn index_of(name: &str) -> Option<usize> {
    name.strip_prefix('n')?.parse().ok()
}

fn arrow_to(name: &str) -> Arrow {
    let mut arrow = Arrow::default();
    arrow.point(Some(name));
    arrow
}

/// The local a part finds what was worked out for its input `name` in.
fn handed_name(name: &str) -> String {
    format!("_{name}")
}

fn nearest_note<'n>(wanted: &str, known: impl Iterator<Item = &'n str>) -> String {
    let known: Vec<String> = known.map(str::to_owned).collect();
    nearest(&known, wanted)
        .map(|near| format!(" · nearest {near:?}"))
        .unwrap_or_default()
}

/// The parts of a routine that a step may run.
fn parts(def: &RoutineDef) -> impl Iterator<Item = (&NodeKey, &Trigger)> {
    let triggers = def.script.iter().flat_map(Script::triggers);
    triggers.filter(|(_, trigger)| trigger.downcast_ref::<WhenRun>().is_some())
}

fn is_part(def: &RoutineDef, part: &NodeKey) -> bool {
    parts(def).any(|(key, _)| key == part)
}

/// How a script is walked.
impl<'a> Lowering<'a> {
    fn new(behaving: &'a Behaving<'a>, stands: Stands, camera: DialogueCamera) -> Lowering<'a> {
        Lowering {
            behaving,
            stands,
            camera,
            scopes: Vec::new(),
            drafts: Vec::new(),
            here: Here::of(0, behaving.site.pointer.clone()),
            running: Vec::new(),
            triggers: 0,
            nodes_left: MAX_NODES,
            faults: Vec::new(),
        }
    }

    fn own_scope(&mut self, behaviour: &'a Behaviour) -> usize {
        let behaving = self.behaving;
        let given = |(name, variable): (&String, &Variable)| {
            let given = Given::Value {
                variable: variable.clone(),
                value: None,
            };
            (name.clone(), given)
        };
        self.stand_in(Scope {
            id: StateScope::Own,
            site: behaving.site.clone(),
            label: behaving.label.clone(),
            identity: behaviour
                .heard_as
                .clone()
                .unwrap_or_else(|| behaving.identity.clone()),
            script: behaviour.script.as_ref(),
            asks: None,
            inputs: behaving.inputs.iter().map(given).collect(),
            outer: None,
        })
    }

    /// What a routine stands in where it is used with `with`, or nothing when that does not fill
    /// what it asks.
    fn routine_scope(
        &mut self,
        routine: RoutineId,
        def: &'a RoutineDef,
        with: &BTreeMap<String, Handed>,
        filling: Filling,
    ) -> Option<usize> {
        let faults = self.faults.len();
        let path = routine.path(self.behaving.content);
        for name in with.keys() {
            if !def.asks.contains_key(name) {
                let near = nearest_note(name, def.asks.keys().map(String::as_str));
                self.fault(
                    "unknown input",
                    format!("{path} asks for no {name:?}{near}"),
                );
            }
        }
        let mut inputs = BTreeMap::new();
        for (name, ask) in &def.asks {
            let Some(handed) = with.get(name).or(ask.default.as_ref()) else {
                if filling == Filling::Untold {
                    let given = Given::Value {
                        variable: ask.takes.variable(),
                        value: None,
                    };
                    inputs.insert(name.clone(), given);
                    continue;
                }
                self.within(
                    |here| here.pointer.push_str(&format!("/with/{}", escape(name))),
                    |cx| cx.lacks(format!("{name}, which its routine asks for")),
                );
                continue;
            };
            let given = self.filled(name, ask.takes, handed, filling);
            inputs.insert(name.clone(), given);
        }
        if self.faults.len() > faults {
            return None;
        }
        let outer = self.here.scope;
        Some(self.stand_in(Scope {
            id: StateScope::Routine(routine),
            site: ScriptSite::of_file(crate::core::content::fields_file(path)),
            label: path.to_owned(),
            identity: path.to_owned(),
            script: def.script.as_ref(),
            asks: Some(&def.asks),
            inputs,
            outer: Some(outer),
        }))
    }

    fn stand_in(&mut self, scope: Scope<'a>) -> usize {
        self.scopes.push(scope);
        let scope = self.scopes.len() - 1;
        let outer = std::mem::replace(
            &mut self.here,
            Here::of(scope, self.scopes[scope].site.pointer.clone()),
        );
        if let Some(script) = self.scopes[scope].script {
            self.check_script(script);
        }
        self.here = outer;
        scope
    }

    /// What the input `name` holds where it is filled with `handed`.
    fn filled(&mut self, name: &str, takes: Takes, handed: &Handed, filling: Filling) -> Given {
        let variable = takes.variable();
        let formula = match handed {
            Handed::Place(place) => {
                return Given::Value {
                    variable,
                    value: Some(VarValue::Place(place.clone())),
                };
            }
            Handed::Formula(formula) => formula,
        };
        let value = match formula {
            Formula::Whole(number) => VarValue::Integer(*number),
            Formula::Number(number) => VarValue::Float(*number),
            Formula::YesNo(yes) => VarValue::Boolean(*yes),
            Formula::Text(text) => VarValue::Str(text.clone()),
            Formula::Word(_) => return self.worked_out(name, variable, formula, filling),
        };
        Given::Value {
            variable,
            value: Some(value),
        }
    }

    /// What the input `name` holds where it is filled with something the game is asked.
    fn worked_out(
        &mut self,
        name: &str,
        variable: Variable,
        formula: &Formula,
        filling: Filling,
    ) -> Given {
        if let Some(read) = formula.as_value()
            && let Some(ReadAs::Input(passed)) = self.read_as(read)
            && let Some(Given::Value {
                value: Some(value), ..
            }) = self.given(&passed)
        {
            return Given::Value {
                variable,
                value: Some(value),
            };
        }
        let handed = match variable.ty {
            VariableType::GlobalPlayer => {
                let lowered = self.formula(formula);
                if !reads_kept(&lowered) {
                    return Given::Value {
                        variable,
                        value: Some(VarValue::Player(lowered)),
                    };
                }
                self.fault("wrong type", format!("{name} can't be someone a step kept"));
                return Given::Handed(ValueType::GlobalPlayer);
            }
            VariableType::Name | VariableType::Row | VariableType::Audio => {
                self.fault(
                    "wrong type",
                    format!("{name} is filled with the path of a thing"),
                );
                return Given::Handed(ValueType::Text);
            }
            ty => ty.value_type(),
        };
        match filling {
            Filling::Attached | Filling::Untold => Given::Formula(formula.clone()),
            Filling::Run => Given::Handed(handed),
        }
    }

    fn given(&mut self, name: &str) -> Option<Given> {
        let given = self.scope().inputs.get(name).cloned();
        if given.is_none() {
            let near = nearest_note(name, self.scope().inputs.keys().map(String::as_str));
            self.fault(
                "unknown input",
                format!("nothing is called {name} here{near}"),
            );
        }
        given
    }

    fn input(&mut self, name: &str) -> Expr {
        match self.given(name) {
            None => Expr::Bool(false),
            Some(Given::Value { .. }) => {
                self.draft().inputs.insert(name.to_owned());
                Expr::Var {
                    var: name.to_owned(),
                }
            }
            Some(Given::Handed(_)) => Expr::Local {
                local: handed_name(name),
            },
            Some(Given::Formula(formula)) => {
                let outer = self.scope().outer;
                self.within(
                    |here| {
                        here.scope = outer.unwrap_or(here.scope);
                        here.node = None;
                        here.told.clear();
                    },
                    |cx| cx.formula(&formula),
                )
            }
        }
    }

    fn pointer_of(&self, scope: usize, key: &NodeKey) -> String {
        let key = escape(key.as_str());
        format!("{}/script/nodes/{key}", self.scopes[scope].site.pointer)
    }

    fn lower_part(&mut self, scope: usize, rows: &'a [WhileRow]) -> Vec<usize> {
        let mut roots = Vec::new();
        if !rows.is_empty() {
            roots.push(self.lower_rows(scope, rows));
        }
        let is_routine = matches!(self.scopes[scope].id, StateScope::Routine(_));
        let triggers = self.scopes[scope].script.into_iter();
        for (key, trigger) in triggers.flat_map(Script::triggers) {
            // A part waits for whoever runs it.
            if is_routine && trigger.downcast_ref::<WhenRun>().is_some() {
                continue;
            }
            roots.extend(self.lower_trigger(scope, key, trigger));
        }
        roots
    }

    fn lower_rows(&mut self, scope: usize, rows: &[WhileRow]) -> usize {
        let draft = self.begin(scope, None);
        self.here.pointer += "/while_active";
        let base = self.here.pointer.clone();
        if Vocabulary::get()
            .spec(self.behaving.row.kind)
            .lasts_from
            .is_none()
        {
            self.fault("nothing lasts", "nothing here lasts");
        }
        for (index, row) in rows.iter().enumerate() {
            self.here.pointer = format!("{base}/{index}/{}", row.name());
            let effect = row.lower(self);
            let (identity, name) = match row.id().map(|id| id.split_once('#')) {
                None => (self.scope().identity.clone(), index.to_string()),
                Some(Some((identity, name))) => (identity.to_owned(), name.to_owned()),
                Some(None) => {
                    self.fault("invalid name", "whose row it is, a `#`, and its name there");
                    continue;
                }
            };
            let site = self.site();
            self.draft().rows.push(LoweredRow {
                effect,
                identity,
                name,
                site,
            });
        }
        draft
    }

    fn lower_trigger(&mut self, scope: usize, key: &NodeKey, trigger: &Trigger) -> Option<usize> {
        self.triggers += 1;
        self.nodes_left = MAX_NODES;
        let (owner, word) = (self.behaving.as_owner(), trigger.name());
        let event = trigger.event(&owner);
        let draft = self.begin(scope, event.clone().ok());
        self.here.pointer = format!("{}/{word}", self.pointer_of(scope, key));
        if !Vocabulary::get().trigger_is_for(word, &owner) {
            let owner = owner.kind.name();
            self.fault("no such trigger", format!("a {owner} has no {word}"));
            return None;
        }
        match event {
            Ok(event) => {
                self.lower_from(key, event, &BTreeSet::new());
                Some(draft)
            }
            Err(NoTrigger::Needs(value)) => {
                self.lacks(format!("{word} needs {value}"));
                None
            }
            Err(NoTrigger::Unmeant(field)) => {
                let owner = owner.kind.name();
                self.in_field(field, |cx| {
                    cx.fault(
                        "says nothing here",
                        format!("the {word} of a {owner} without {field}"),
                    );
                });
                None
            }
        }
    }

    /// Begins the nodes of a trigger, and stands at them.
    fn begin(&mut self, scope: usize, event: Option<ScriptEvent>) -> usize {
        self.drafts.push(Draft {
            scope,
            event,
            reached: BTreeSet::new(),
            nodes: Vec::new(),
            rows: Vec::new(),
            entries: BTreeMap::new(),
            waiting: VecDeque::new(),
            led_to: BTreeSet::new(),
            read: BTreeMap::new(),
            used: BTreeSet::new(),
            held: BTreeMap::new(),
            holds: BTreeMap::new(),
            written: Vec::new(),
            inputs: BTreeSet::new(),
            handed: BTreeMap::new(),
        });
        let draft = self.drafts.len() - 1;
        self.here = Here {
            draft,
            ..Here::of(scope, self.scopes[scope].site.pointer.clone())
        };
        draft
    }

    /// Lowers the trigger `key`, which answers `event`, and every node it leads to. Gives the local
    /// each of `kept`, a name nodes among them keep something under, is found in.
    fn lower_from(
        &mut self,
        key: &NodeKey,
        event: ScriptEvent,
        kept: &BTreeSet<String>,
    ) -> Vec<(String, String)> {
        let Some(script) = self.scope().script else {
            return Vec::new();
        };
        self.draft().reached = script.reached_from(key);
        // What a node hands on is written down as it is done, so who reads it is known first.
        for reader in self.draft().reached.clone() {
            for name in script.nodes[&reader].reads.keys() {
                self.at_node(&reader, |cx| cx.wired_as(name));
            }
        }
        let found = kept
            .iter()
            .filter_map(|name| {
                let from: Vec<(NodeKey, String)> = self
                    .sources(self.drafts[self.here.draft].reached.iter(), name)
                    .filter(|source| matches!(source.value.by, HandedBy::Kept))
                    .map(|source| (source.node, name.clone()))
                    .collect();
                (!from.is_empty()).then(|| (name.clone(), self.local_of(from)))
            })
            .collect();
        self.at_node(key, |cx| {
            let first = cx.out(NEXT);
            let NodeDoes::Trigger(trigger) = &script.nodes[key].does else {
                return;
            };
            let next = trigger.before(cx, first);
            let entry = cx.emit(Node::On { event, next });
            cx.draft().entries.insert(key.clone(), entry);
        });
        while self.nodes_left > 0
            && let Some(next) = self.draft().waiting.pop_front()
        {
            if let NodeDoes::Step(step) = &script.nodes[&next].does {
                let entry = self.at_node(&next, |cx| cx.lower_step(&next, step));
                self.draft().entries.insert(next, entry);
            }
        }
        self.settle();
        found
    }

    fn lower_step(&mut self, key: &NodeKey, step: &Step) -> Entry {
        let owner = self.behaving.as_owner();
        if !Vocabulary::get().step_is_for(step.name(), &owner) {
            self.fault(
                "not for this owner",
                format!("not for {} owners", owner.kind.name()),
            );
        }
        match step.spoken(self) {
            Some(spoken) => self.speak(key, spoken),
            None => step.lower(self),
        }
    }

    /// The node that says the line at `key`, those that follow it, and the answers they end in.
    fn speak(&mut self, key: &NodeKey, first: Spoken) -> Entry {
        let mut lines = Vec::new();
        let mut words = blake3::Hasher::new();
        let mut id = None;
        let mut passed = BTreeSet::new();
        let mut at = key.clone();
        let mut spoken = first;
        let (choices, next) = loop {
            passed.insert(at.clone());
            match spoken.line {
                Some(line) => {
                    lines.push(line);
                    words.update(spoken.words.as_bytes());
                    words.update(&[0]);
                }
                None if lines.is_empty() && !spoken.answers.is_empty() => {
                    self.lacks("a line before its answers");
                }
                None => {}
            }
            if id.is_none() {
                id = spoken.id;
            }
            if !spoken.answers.is_empty() {
                break (spoken.answers, Arrow::default());
            }
            let Some((follows, said)) = self.said_after(&at) else {
                let next = self.at_node(&at, |cx| cx.out(NEXT));
                break (Vec::new(), next);
            };
            if passed.contains(&follows) {
                self.fault(
                    "loop without a wait",
                    "these lines lead round to each other",
                );
                break (Vec::new(), Arrow::default());
            }
            (at, spoken) = (follows, said);
        };
        if lines.len() > MAX_LINES {
            self.fault(
                "out of range",
                format!("at most {MAX_LINES} lines in a row"),
            );
        }
        if choices.len() > MAX_CHOICES {
            self.fault("out of range", format!("at most {MAX_CHOICES} answers"));
        }
        if let Some(id) = &id
            && (id.starts_with('_') || !valid_node_name(id))
        {
            self.fault("invalid name", "letters, digits and underscores, not first");
        }
        let called = id.unwrap_or_else(|| words.finalize().to_hex()[..16].to_owned());
        let node = Node::Dialogue(DialogueNode {
            lines,
            choices,
            next,
        });
        let index = self.put(DraftBody::Node(node), Some(called));
        Entry::Node(name_of(index))
    }

    /// The node the one at `key` goes on to, with what it says, where it says anything in a talk.
    fn said_after(&mut self, key: &NodeKey) -> Option<(NodeKey, Spoken)> {
        let script = self.scope().script?;
        let next = script.nodes[key].to.get(NEXT)?;
        let NodeDoes::Step(step) = &script.nodes.get(next)?.does else {
            return None;
        };
        let spoken = self.at_node(next, |cx| step.spoken(cx))?;
        Some((next.clone(), spoken))
    }

    fn out_told(&mut self, dot: &str, reason: Option<UnableReason>) -> Arrow {
        let Some((key, node)) = self.node_here() else {
            return Arrow::default();
        };
        let Some(to) = node.to.get(dot) else {
            return Arrow::default();
        };
        let next = self.leads(to);
        let mut values = Vec::new();
        for value in self.handed_on(node) {
            let locals = self.locals_of(&value.name);
            if !value.is_by(Some(dot)) || locals.is_empty() {
                continue;
            }
            let to = match (&value.by, reason) {
                (HandedBy::Reason, Some(reason)) => Expr::Text(reason.word().to_owned()),
                (HandedBy::Noted(by), _) => self.at_node(&key, |cx| by(cx)),
                _ => match self.worked(&key, &value) {
                    Some(to) => to,
                    None => continue,
                },
            };
            values.extend(locals.into_iter().map(|local| Assignment {
                target: Target::Local(local),
                to: to.clone(),
            }));
        }
        if values.is_empty() {
            next
        } else {
            self.write(values, next).arrow()
        }
    }

    /// An arrow to the node `to` of the script, which is lowered in its turn.
    fn leads(&mut self, to: &NodeKey) -> Arrow {
        let step = self.scope().script.and_then(|script| script.nodes.get(to));
        // A wire to no step is told of by the script's own check.
        if !step.is_some_and(|node| matches!(node.does, NodeDoes::Step(_))) {
            return Arrow::default();
        }
        let draft = self.draft();
        if draft.led_to.insert(to.clone()) {
            draft.waiting.push_back(to.clone());
        }
        arrow_to(&format!("{OF_SCRIPT}{to}"))
    }

    fn put(&mut self, body: DraftBody, called: Option<String>) -> usize {
        if self.nodes_left == 1 {
            self.fault(
                "out of range",
                format!("a trigger leads to at most {MAX_NODES} nodes"),
            );
        }
        self.nodes_left = self.nodes_left.saturating_sub(1);
        let node = DraftNode {
            of: self.here.node.clone(),
            site: self.site(),
            called,
            body,
        };
        let draft = self.draft();
        draft.nodes.push(node);
        draft.nodes.len() - 1
    }

    /// Lowers with `lower` what the node at `key` says.
    fn at_node<R>(&mut self, key: &NodeKey, lower: impl FnOnce(&mut Self) -> R) -> R {
        let mut pointer = self.pointer_of(self.here.scope, key);
        let script = self.scope().script;
        if let Some(node) = script.and_then(|script| script.nodes.get(key)) {
            pointer = format!("{pointer}/{}", node.does.name());
        }
        self.within(
            |here| {
                here.node = Some(key.clone());
                here.pointer = pointer;
                here.asked = None;
                here.told.clear();
                here.asked_again = false;
            },
            lower,
        )
    }

    fn node_here(&self) -> Option<(NodeKey, &'a ScriptNode)> {
        let key = self.here.node.clone()?;
        let node = self.scope().script?.nodes.get(&key)?;
        Some((key, node))
    }

    fn within<R>(
        &mut self,
        stand: impl FnOnce(&mut Here),
        lower: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.here.clone();
        stand(&mut self.here);
        let lowered = lower(self);
        self.here = outer;
        lowered
    }

    fn draft(&mut self) -> &mut Draft {
        &mut self.drafts[self.here.draft]
    }

    fn scope(&self) -> &Scope<'a> {
        &self.scopes[self.here.scope]
    }
}

fn reads_kept(expr: &Expr) -> bool {
    let mut reads = false;
    expr.visit(&mut |expr| reads |= matches!(expr, Expr::Local { .. }));
    reads
}

/// What holds of a script whichever trigger begins it.
impl Lowering<'_> {
    fn check_script(&mut self, script: &Script) {
        let mut reached = BTreeSet::new();
        let mut answered = BTreeSet::new();
        for (key, trigger) in script.triggers() {
            reached.extend(script.reached_from(key));
            self.check_told_once(key, trigger);
            self.check_answered_once(key, trigger, &mut answered);
        }
        for (key, node) in &script.nodes {
            let pointer = self.pointer_of(self.here.scope, key);
            if !valid_node_name(key.as_str()) {
                self.fault_at(
                    pointer.clone(),
                    "invalid name",
                    "a node's key: letters, digits and underscores".to_owned(),
                );
            }
            self.check_wires(&pointer, script, node);
            self.check_reads(&pointer, script, node);
            if !reached.contains(key) {
                self.within(
                    |here| here.pointer = pointer,
                    |cx| cx.lacks("a wire that leads to it"),
                );
            }
        }
    }

    /// Refuses a trigger of a routine that hands on a value under the name of what the routine asks
    /// for, since every trigger hands on that too.
    fn check_told_once(&mut self, key: &NodeKey, trigger: &Trigger) {
        let Some(asks) = self.scope().asks else {
            return;
        };
        let told = trigger.hands_on(&self.behaving.as_owner()).into_iter();
        let told = told.map(|told| told.name).chain([SHARER.into()]);
        for told in told.filter(|told| asks.contains_key(&**told)) {
            self.fault_at(
                self.pointer_of(self.here.scope, key),
                "one name for two",
                format!(
                    "`{}` hands on {told}, which is also what the routine asks for: call that something else",
                    trigger.name(),
                ),
            );
        }
    }

    /// Refuses a trigger that answers what another of the script does, however each says it. Those
    /// that begin a part a step runs answer nothing that happens.
    fn check_answered_once(
        &mut self,
        key: &NodeKey,
        trigger: &Trigger,
        answered: &mut BTreeSet<String>,
    ) {
        let begins_a_part = trigger.downcast_ref::<WhenRun>().is_some();
        let Ok(event) = trigger.event(&self.behaving.as_owner()) else {
            return;
        };
        let Ok(event) = serde_json::to_string(&event) else {
            return;
        };
        if !begins_a_part && !answered.insert(event) {
            self.fault_at(
                self.pointer_of(self.here.scope, key),
                "answered twice",
                format!("{} stands twice with the same values", trigger.name()),
            );
        }
    }

    fn check_wires(&mut self, pointer: &str, script: &Script, node: &ScriptNode) {
        let word = node.does.name();
        let dots = node.dots(self.behaving.row.kind);
        for (dot, to) in &node.to {
            let pointer = format!("{pointer}/to/{}", escape(dot));
            if dots.contains(&dot.as_str()) {
                self.check_leads(pointer, script, to);
            } else {
                let said = match &dots[..] {
                    [] => format!("`{word}` has no way out of its own"),
                    dots => format!("`{word}` goes on by {}", listed(dots.iter().copied())),
                };
                self.fault_at(pointer, "no such way out", format!("{said}, not `{dot}`"));
            }
        }
        for way in node.ways() {
            if let Some(to) = way.to {
                let pointer = format!("{pointer}/{word}{}", way.to_pointer());
                self.check_leads(pointer, script, to);
            }
        }
    }

    fn check_leads(&mut self, pointer: String, script: &Script, to: &NodeKey) {
        match script.nodes.get(to) {
            None => {
                let near = nearest_note(to.as_str(), script.nodes.keys().map(NodeKey::as_str));
                self.fault_at(
                    pointer,
                    "unknown node",
                    format!("a node of the same script: {:?}{near}", to.as_str()),
                );
            }
            Some(node) if matches!(node.does, NodeDoes::Trigger(_)) => self.fault_at(
                pointer,
                "leads into a trigger",
                format!("{to} begins the script: a wire leads to a step"),
            ),
            Some(_) => {}
        }
    }

    fn check_reads(&mut self, pointer: &str, script: &Script, node: &ScriptNode) {
        for (name, from) in &node.reads {
            let pointer = format!("{pointer}/{READS}/{}", escape(name));
            if from.is_empty() {
                self.within(
                    |here| here.pointer.clone_from(&pointer),
                    |cx| cx.lacks(format!("a node that hands on {name}")),
                );
            }
            for (key, value) in from {
                let pointer = format!("{pointer}/{}", escape(key.as_str()));
                let Some(from) = script.nodes.get(key) else {
                    self.check_leads(pointer, script, key);
                    continue;
                };
                let handed = self.handed_on(from);
                if handed.iter().any(|handed| handed.name == *value) {
                    continue;
                }
                let named = handed.iter().map(|handed| &*handed.name);
                let said = match handed.len() {
                    0 => format!("{key} hands on nothing"),
                    _ => format!("{key} hands on {}", listed(named)),
                };
                self.fault_at(
                    pointer,
                    "hands on no such value",
                    format!("{said}, not `{value}`"),
                );
            }
        }
    }

    fn fault_at(&mut self, pointer: String, rule: &'static str, expected: String) {
        self.within(|here| here.pointer = pointer, |cx| cx.fault(rule, expected));
    }
}

fn listed<'n>(names: impl Iterator<Item = &'n str>) -> String {
    let names: Vec<String> = names.map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

/// How what one node hands on comes to another.
impl<'a> Lowering<'a> {
    /// What `node` hands on, with what the routine it stands in was filled with where it begins the
    /// routine's script.
    fn handed_on(&self, node: &ScriptNode) -> Vec<HandedOn> {
        node.hands_on(&self.behaving.as_owner(), self.scope().asks)
    }

    /// What something said where the lowering stands reads by `name`.
    fn read_as(&mut self, name: &str) -> Option<ReadAs> {
        if let Some(node) = self.here.node.clone() {
            self.draft().used.insert((node, name.to_owned()));
        }
        self.wired_as(name)
    }

    /// What `name` is where the lowering stands.
    fn wired_as(&mut self, name: &str) -> Option<ReadAs> {
        let Some((key, node)) = self.node_here() else {
            return self.told_as(name);
        };
        let Some(from) = node.reads.get(name) else {
            let near = nearest_note(name, node.reads.keys().map(String::as_str));
            self.fault(
                "nothing called",
                format!("no value is wired to this node as {name}{near}"),
            );
            return None;
        };
        let at = (key.clone(), name.to_owned());
        if let Some(known) = self.draft().read.get(&at) {
            return known.clone();
        }
        self.draft().read.insert(at.clone(), None);
        let script = self.scope().script?;
        let wires = from.len();
        let from: Vec<Source> = from
            .iter()
            .flat_map(|(key, value)| self.sources(std::iter::once(key), value))
            .collect();
        // A wire from no node, or of a value its node doesn't hand on, is told of by the script's own
        // check.
        if from.is_empty() || from.len() < wires {
            return None;
        }
        let pointer = format!(
            "{}/{READS}/{}",
            self.pointer_of(self.here.scope, &key),
            escape(name)
        );
        let read = self.within(
            |here| here.pointer = pointer,
            |cx| cx.reach_reader(script, &key, name, from),
        );
        self.draft().read.insert(at, read.clone());
        read
    }

    /// What is read by `name` apart from any node: what is told there, or an input.
    fn told_as(&mut self, name: &str) -> Option<ReadAs> {
        let told = self.here.told.iter().find(|told| told.name == name);
        if let Some(told) = told.cloned() {
            return match &told.by {
                HandedBy::Worked(by) | HandedBy::Noted(by) => Some(ReadAs::Value(by(self))),
                HandedBy::Flags(flags) => Some(said_by_flags(flags)),
                HandedBy::Input | HandedBy::Kept | HandedBy::ForGood | HandedBy::Reason => None,
            };
        }
        if self.scope().inputs.contains_key(name) {
            return Some(ReadAs::Input(name.to_owned()));
        }
        let told = self.here.told.iter().map(|told| told.name.to_string());
        let known: Vec<String> = told.chain(self.scope().inputs.keys().cloned()).collect();
        let near = nearest_note(name, known.iter().map(String::as_str));
        self.fault(
            "nothing called",
            format!("nothing is called {name} here{near}"),
        );
        None
    }

    /// Those of `nodes` that hand on a value they call `value`.
    fn sources<'s>(
        &'s self,
        nodes: impl Iterator<Item = &'s NodeKey> + 's,
        value: &'s str,
    ) -> impl Iterator<Item = Source> + 's {
        let script = self.scope().script;
        nodes.filter_map(move |key| {
            let node = script?.nodes.get(key)?;
            let handed = self.handed_on(node).into_iter();
            let value = handed.into_iter().find(|handed| handed.name == value)?;
            Some(Source {
                node: key.clone(),
                value,
            })
        })
    }

    /// How the node at `reader` reads as `name` what comes to it from `from`, where every way there
    /// from the trigger passes a node that hands it on.
    fn reach_reader(
        &mut self,
        script: &Script,
        reader: &NodeKey,
        name: &str,
        mut from: Vec<Source>,
    ) -> Option<ReadAs> {
        let wired = from.len();
        let for_good = from
            .iter()
            .filter(|source| source.value.is_for_good())
            .count();
        if for_good > 0 {
            let same = |source: &Source| source.value.name == from[0].value.name;
            if for_good < wired || !from.iter().all(same) {
                self.fault(
                    "two kinds of value",
                    format!("{name} is one value kept for good, or what a node hands on"),
                );
                return None;
            }
            return Some(ReadAs::Value(Expr::State {
                state: from[0].value.name.to_string(),
            }));
        }
        let reached = self.draft().reached.clone();
        from.retain(|source| reached.contains(&source.node));
        if let Some(way) = way_without(script, &reached, reader, &from) {
            let way: Vec<&str> = way.iter().map(|key| key.as_str()).collect();
            self.fault(
                "not handed on",
                format!(
                    "{name} comes from a node before this one, whichever way the script got here: \
                     nothing hands it on along {}",
                    way.join(" → ")
                ),
            );
            return None;
        }
        self.read_from(name, &from)
    }

    fn read_from(&mut self, name: &str, from: &[Source]) -> Option<ReadAs> {
        if let [
            Source {
                value:
                    HandedOn {
                        name,
                        by: HandedBy::Input,
                        ..
                    },
                ..
            },
        ] = from
        {
            return Some(ReadAs::Input(name.to_string()));
        }
        let flags: Vec<_> = from
            .iter()
            .filter_map(|source| match source.value.by {
                HandedBy::Flags(flags) => Some(flags),
                _ => None,
            })
            .collect();
        let reasons = from
            .iter()
            .filter(|source| matches!(source.value.by, HandedBy::Reason))
            .count();
        if let Some(first) = flags.first()
            && flags.len() == from.len()
            && flags.iter().all(|flags| flags == first)
        {
            return Some(said_by_flags(first));
        }
        if !flags.is_empty() || (reasons > 0 && reasons < from.len()) {
            self.fault(
                "two kinds of value",
                format!("{name} is one kind of value, whichever node hands it on"),
            );
            return None;
        }
        let mut worked = Vec::new();
        for source in from {
            worked.push(self.worked(&source.node, &source.value));
        }
        if let Some(Some(first)) = worked.first()
            && worked.iter().all(|other| {
                let is_first = |other: &Expr| written(other) == written(first);
                other.as_ref().is_some_and(is_first)
            })
        {
            return Some(ReadAs::Value(first.clone()));
        }
        let sources = from
            .iter()
            .map(|source| (source.node.clone(), source.value.name.to_string()));
        let local = self.local_of(sources.collect());
        let mut types = from.iter().map(|source| match source.value.kind {
            HandedKind::Value(ty) => Some(ty),
            _ => None,
        });
        if let Some(Some(ty)) = types.next()
            && types.all(|other| other == Some(ty))
        {
            self.draft().holds.insert(local.clone(), ty);
        }
        if reasons == 0 {
            return Some(ReadAs::Value(Expr::Local { local }));
        }
        let mut words: Vec<(&'static str, Expr)> = Vec::new();
        for source in from {
            let HandedKind::Said(said) = &source.value.kind else {
                continue;
            };
            for word in said {
                if words.iter().all(|(known, _)| known != word) {
                    let is = Expr::Equal {
                        a: Box::new(Expr::Local {
                            local: local.clone(),
                        }),
                        b: Box::new(Expr::Text((*word).to_owned())),
                    };
                    words.push((word, is));
                }
            }
        }
        Some(ReadAs::Said(words))
    }

    /// What `value`, which the node at `key` hands on, is worked out by wherever it is read.
    fn worked(&mut self, key: &NodeKey, value: &HandedOn) -> Option<Expr> {
        match &value.by {
            HandedBy::Worked(by) => Some(self.at_node(key, |cx| by(cx))),
            HandedBy::Input => Some(self.input(&value.name)),
            HandedBy::Noted(_)
            | HandedBy::Flags(_)
            | HandedBy::Kept
            | HandedBy::ForGood
            | HandedBy::Reason => None,
        }
    }

    /// The local that holds what the last done of `sources` handed on.
    fn local_of(&mut self, mut sources: Vec<(NodeKey, String)>) -> String {
        sources.sort();
        let draft = self.draft();
        if let Some(known) = draft.held.get(&sources) {
            return known.clone();
        }
        let called = sources.first().map_or("", |(_, name)| name.as_str());
        let taken = |name: &String| draft.held.values().any(|held| held == name);
        let mut name = called.to_owned();
        let mut nth = 1;
        while taken(&name) {
            nth += 1;
            name = format!("{called}_{nth}");
        }
        draft.held.insert(sources, name.clone());
        name
    }

    /// The locals that what the node hands on as `name` is written to.
    fn locals_of(&self, name: &str) -> Vec<String> {
        let Some(node) = &self.here.node else {
            return Vec::new();
        };
        let held = self.drafts[self.here.draft].held.iter();
        let of_node = |sources: &[(NodeKey, String)]| {
            sources
                .iter()
                .any(|(from, called)| from == node && called == name)
        };
        held.filter(|(sources, _)| of_node(sources))
            .map(|(_, local)| local.clone())
            .collect()
    }
}

fn written(expr: &Expr) -> Option<String> {
    serde_json::to_string(expr).ok()
}

fn said_by_flags(flags: &'static [(&'static str, &'static str)]) -> ReadAs {
    let told = flags.iter().map(|(word, field)| {
        let is = Expr::Event {
            event: (*field).to_owned(),
        };
        (*word, is)
    });
    ReadAs::Said(told.collect())
}

/// Every wire that leaves `node`: the dot it leaves by, which a way a field holds has none of, and
/// the node it leads to.
fn wires(node: &ScriptNode) -> Vec<(Option<&str>, &NodeKey)> {
    let dots = node.to.iter().map(|(dot, to)| (Some(dot.as_str()), to));
    let ways = node.ways().into_iter();
    dots.chain(ways.filter_map(|way| Some((None, way.to?))))
        .collect()
}

/// A way from the trigger of those `reached` to the node `reader` on which none of `from` hands
/// anything on, where there is one.
fn way_without(
    script: &Script,
    reached: &BTreeSet<NodeKey>,
    reader: &NodeKey,
    from: &[Source],
) -> Option<Vec<NodeKey>> {
    let begins = reached.iter().find(|key| {
        let node = script.nodes.get(*key);
        node.is_some_and(|node| matches!(node.does, NodeDoes::Trigger(_)))
    })?;
    let mut came_by: HashMap<&NodeKey, Option<&NodeKey>> = HashMap::from([(begins, None)]);
    let mut coming = VecDeque::from([begins]);
    while let Some(key) = coming.pop_front() {
        if key == reader {
            let mut way = vec![key.clone()];
            let mut at = key;
            while let Some(Some(before)) = came_by.get(at) {
                way.push((*before).clone());
                at = before;
            }
            way.reverse();
            return Some(way);
        }
        let hands = from.iter().find(|source| source.node == *key);
        for (dot, to) in script.nodes.get(key).map(wires).unwrap_or_default() {
            let handed_on = hands.is_some_and(|source| source.value.is_by(dot));
            if !handed_on && !came_by.contains_key(to) {
                came_by.insert(to, Some(key));
                coming.push_back(to);
            }
        }
    }
    None
}

/// How drafts become nodes that compile.
impl Lowering<'_> {
    /// Points every arrow of the draft at a node, now that every node it leads to is lowered.
    fn settle(&mut self) {
        for index in 0..self.draft().nodes.len() {
            let named: Vec<(usize, String)> = arrows(&mut self.draft().nodes[index].body)
                .into_iter()
                .enumerate()
                .filter_map(|(at, arrow)| Some((at, arrow.to()?.to_owned())))
                .collect();
            for (at, name) in named {
                let to = self.settled(index, name);
                let draft = self.draft();
                if let Some(arrow) = arrows(&mut draft.nodes[index].body).into_iter().nth(at) {
                    arrow.point(to.as_deref());
                }
            }
        }
    }

    /// The node an arrow to `name` comes to, through those that do nothing but lead on.
    fn settled(&mut self, index: usize, name: String) -> Option<String> {
        let mut passed = BTreeSet::new();
        let mut name = name;
        while let Some(key) = name.strip_prefix(OF_SCRIPT) {
            let key = NodeKey(key.to_owned());
            if !passed.insert(key.clone()) {
                let site = self.draft().nodes[index].site.clone();
                self.faults.push(StepFault {
                    rule: "loop without a wait",
                    site,
                    expected: "this goes round without a wait".to_owned(),
                    lacking: false,
                });
                return None;
            }
            name = match self.draft().entries.get(&key)? {
                Entry::Node(NodeName(name)) => name.clone(),
                Entry::Through(arrow) => arrow.to()?.to_owned(),
            };
        }
        Some(name)
    }

    fn finish(mut self, roots: Vec<usize>) -> Result<Vec<Arc<Lowered>>, Vec<StepFault>> {
        if !self.faults.is_empty() {
            return Err(self.faults);
        }
        let types = self.types();
        let mut built = HashMap::new();
        let lowered: Vec<Arc<Lowered>> = roots
            .into_iter()
            .map(|root| self.build(root, &types, &mut built))
            .collect();
        for of_trigger in &lowered {
            self.check_lines(of_trigger);
        }
        if self.faults.is_empty() {
            Ok(lowered)
        } else {
            Err(self.faults)
        }
    }

    /// The type of everything kept, worked out from what is written there, and from what that
    /// reads in turn.
    fn types(&mut self) -> Types {
        let mut types = Types::default();
        for (index, draft) in self.drafts.iter().enumerate() {
            for (name, ty) in &draft.handed {
                types.locals.insert((index, name.clone()), *ty);
            }
        }
        loop {
            let mut changed = false;
            for index in 0..self.drafts.len() {
                for at in 0..self.drafts[index].written.len() {
                    let draft = &self.drafts[index];
                    let written = &draft.written[at];
                    let found = match &written.from {
                        WrittenFrom::Expr(expr) => self.type_of(expr, index, &types),
                        WrittenFrom::Part { draft, name } => types.local(*draft, name),
                    };
                    let Some(found) = found else { continue };
                    let known = if written.for_good {
                        types
                            .state
                            .entry((self.scopes[draft.scope].id, written.name.clone()))
                            .or_insert(found)
                    } else {
                        types
                            .locals
                            .entry((index, written.name.clone()))
                            .or_insert(found)
                    };
                    if known.accepts(found) {
                        changed |= types.seen.insert((index, at));
                    } else if found.accepts(*known) {
                        *known = found;
                        changed = true;
                    } else if types.seen.insert((index, at)) {
                        self.faults.push(StepFault {
                            rule: "wrong type",
                            site: written.site.clone(),
                            expected: format!(
                                "{} is handed on as {} elsewhere, and as {} here",
                                written.name,
                                known.name(),
                                found.name()
                            ),
                            lacking: false,
                        });
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for (index, draft) in self.drafts.iter().enumerate() {
            for (at, written) in draft.written.iter().enumerate() {
                if types.seen.contains(&(index, at)) {
                    continue;
                }
                self.faults.push(StepFault {
                    rule: "nothing kept",
                    site: written.site.clone(),
                    expected: format!("nothing tells what {} is", written.name),
                    lacking: false,
                });
            }
        }
        types
    }

    /// The type of `expr` in the draft at `index`, as far as what it reads is known.
    fn type_of(&self, expr: &Expr, index: usize, types: &Types) -> Option<ValueType> {
        let draft = &self.drafts[index];
        let of_pair = |a: &Expr, b: &Expr| {
            let a = self.type_of(a, index, types);
            let b = self.type_of(b, index, types);
            match (a, b) {
                (Some(ValueType::Integer) | None, Some(ValueType::Integer))
                | (Some(ValueType::Integer), None) => Some(ValueType::Integer),
                (None, None) => None,
                _ => Some(ValueType::Float),
            }
        };
        match expr {
            Expr::Bool(_)
            | Expr::Given { .. }
            | Expr::All { .. }
            | Expr::Any { .. }
            | Expr::Not { .. }
            | Expr::Equal { .. }
            | Expr::NotEqual { .. }
            | Expr::Less { .. }
            | Expr::AtMost { .. }
            | Expr::More { .. }
            | Expr::AtLeast { .. } => Some(ValueType::Boolean),
            Expr::Int(_) | Expr::Round { .. } | Expr::Random { .. } => Some(ValueType::Integer),
            Expr::Num(_) | Expr::Divide { .. } => Some(ValueType::Float),
            Expr::Text(_) | Expr::Join { .. } => Some(ValueType::Text),
            Expr::Local { local } => {
                (types.local(index, local)).or_else(|| draft.holds.get(local).copied())
            }
            Expr::State { state } => types
                .state
                .get(&(self.scopes[draft.scope].id, state.clone()))
                .copied(),
            Expr::Event { event } => {
                let fields = draft.event.as_ref()?.fields();
                fields
                    .iter()
                    .find(|(name, _)| name == event)
                    .map(|(_, ty)| *ty)
                    .or((event == MOVED).then_some(ValueType::Actor))
            }
            Expr::Var { var } => match self.scopes[draft.scope].inputs.get(var) {
                Some(Given::Value { variable, .. }) => Some(variable.ty.value_type()),
                _ => None,
            },
            Expr::Query(query) => {
                Some(query.value_type(&Compiler::standalone(self.behaving.content)))
            }
            Expr::Add { a, b }
            | Expr::Subtract { a, b }
            | Expr::Multiply { a, b }
            | Expr::Min { a, b }
            | Expr::Max { a, b } => of_pair(a, b),
        }
    }

    fn build(
        &mut self,
        index: usize,
        types: &Types,
        built: &mut HashMap<usize, Arc<Lowered>>,
    ) -> Arc<Lowered> {
        if let Some(lowered) = built.get(&index) {
            return Arc::clone(lowered);
        }
        let nodes = std::mem::take(&mut self.drafts[index].nodes);
        let names = final_names(&nodes, &self.drafts[index].entries);
        let mut lowered = Lowered {
            label: String::new(),
            identity: String::new(),
            camera: self.camera,
            nodes: BTreeMap::new(),
            rows: std::mem::take(&mut self.drafts[index].rows),
            state: BTreeMap::new(),
            locals: types
                .locals
                .iter()
                .filter(|((draft, _), _)| *draft == index)
                .map(|((_, name), ty)| (name.clone(), *ty))
                .collect(),
            inputs: BTreeMap::new(),
            values: BTreeMap::new(),
            called: BTreeMap::new(),
            sites: BTreeMap::new(),
            scope: StateScope::Own,
            unread: self.unread(index),
        };
        for (at, mut node) in nodes.into_iter().enumerate() {
            for arrow in arrows(&mut node.body) {
                let to = arrow.to().and_then(index_of);
                arrow.point(to.map(|to| names[to].as_str()));
            }
            let site = node.site;
            let body = match node.body {
                DraftBody::Node(node) => node,
                DraftBody::Run {
                    draft,
                    hands,
                    keeps,
                    next,
                } => {
                    let callee = self.build(draft, types, built);
                    lowered.unread.extend(callee.unread.iter().cloned());
                    for (from, _) in &keeps {
                        if ends_without(&callee, from) {
                            self.faults.push(StepFault {
                                rule: "nothing kept",
                                site: site.clone(),
                                expected: format!("the part doesn't always keep {from}"),
                                lacking: false,
                            });
                        }
                    }
                    Node::RunPart(RunPart {
                        callee,
                        hands,
                        keeps,
                        next,
                    })
                }
            };
            if let Some(called) = node.called {
                lowered.called.insert(names[at].clone(), called);
            }
            lowered.sites.insert(names[at].clone(), site);
            lowered.nodes.insert(names[at].clone(), body);
        }
        let draft = &self.drafts[index];
        let scope = &self.scopes[draft.scope];
        lowered.label.clone_from(&scope.label);
        lowered.identity.clone_from(&scope.identity);
        lowered.scope = scope.id;
        for ((of, name), ty) in &types.state {
            if *of == scope.id {
                lowered.state.insert(name.clone(), *ty);
            }
        }
        for name in &draft.inputs {
            if let Some(Given::Value { variable, value }) = scope.inputs.get(name) {
                lowered.inputs.insert(name.clone(), variable.clone());
                if let Some(value) = value {
                    lowered.values.insert(name.clone(), value.clone());
                }
            }
        }
        let lowered = Arc::new(lowered);
        built.insert(index, Arc::clone(&lowered));
        lowered
    }

    /// The value wires of the draft at `index` that nothing its nodes say reads.
    fn unread(&self, index: usize) -> Vec<ScriptSite> {
        let draft = &self.drafts[index];
        let scope = &self.scopes[draft.scope];
        let mut unread = Vec::new();
        for key in draft.entries.keys() {
            let node = scope.script.and_then(|script| script.nodes.get(key));
            for name in node.iter().flat_map(|node| node.reads.keys()) {
                if !draft.used.contains(&(key.clone(), name.clone())) {
                    let pointer = self.pointer_of(draft.scope, key);
                    let pointer = format!("{pointer}/{READS}/{}", escape(name));
                    unread.push(scope.site.with_pointer(pointer));
                }
            }
        }
        unread
    }

    /// Refuses a line that another line takes the place of before anyone can have read it.
    fn check_lines(&mut self, of_trigger: &Lowered) {
        for (name, node) in &of_trigger.nodes {
            if let Node::Dialogue(dialogue) = node
                && let Some(next) = dialogue.next.to()
                && speaks(of_trigger, next)
            {
                self.faults.push(StepFault {
                    rule: "gone unread",
                    site: of_trigger.sites[name].clone(),
                    expected: "this line would be gone before anyone reads it: an answer or a \
                               pause after it"
                        .to_owned(),
                    lacking: false,
                });
            }
        }
    }
}

#[derive(Default)]
struct Types {
    locals: BTreeMap<(usize, String), ValueType>,
    state: HashMap<(StateScope, String), ValueType>,
    /// What was written with a type that is known, by its draft and its place there.
    seen: BTreeSet<(usize, usize)>,
}

impl Types {
    fn local(&self, draft: usize, name: &str) -> Option<ValueType> {
        self.locals.get(&(draft, name.to_owned())).copied()
    }
}

/// What the nodes are called for good: the one a node of the script is entered at by its key, and
/// each other that was made for it by its key and a number.
fn final_names(nodes: &[DraftNode], entries: &BTreeMap<NodeKey, Entry>) -> Vec<String> {
    let mut names = vec![String::new(); nodes.len()];
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for (key, entry) in entries {
        if let Entry::Node(NodeName(name)) = entry
            && let Some(index) = index_of(name)
        {
            names[index] = key.to_string();
        }
        taken.insert(key.as_str().to_ascii_lowercase());
    }
    for (index, node) in nodes.iter().enumerate() {
        if !names[index].is_empty() {
            continue;
        }
        let of = node.of.as_ref().map_or("node", NodeKey::as_str);
        let numbered = (2..).map(|nth| format!("{of}_{nth}"));
        let mut free = numbered.skip_while(|name| !taken.insert(name.to_ascii_lowercase()));
        names[index] = free.next().unwrap_or_default();
    }
    names
}

fn arrows(body: &mut DraftBody) -> Vec<&mut Arrow> {
    match body {
        DraftBody::Node(node) => node
            .exits_mut()
            .into_iter()
            .map(|(_, arrow)| arrow)
            .collect(),
        DraftBody::Run { next, .. } => vec![next],
    }
}

/// Whether a flow that goes on from `from` comes to a line before anything pauses it.
fn speaks(lowered: &Lowered, from: &str) -> bool {
    let mut passed = BTreeSet::new();
    let mut coming = vec![from];
    while let Some(name) = coming.pop() {
        if !passed.insert(name) {
            continue;
        }
        let Some(node) = lowered.nodes.get(name) else {
            continue;
        };
        if matches!(node, Node::Dialogue(_)) {
            return true;
        }
        if let Node::RunPart(run) = node
            && run
                .callee
                .nodes
                .iter()
                .any(|(name, node)| matches!(node, Node::On { .. }) && speaks(&run.callee, name))
        {
            return true;
        }
        if !node.pauses() {
            coming.extend(node.exits().into_iter().filter_map(|(_, to)| to.to()));
        }
    }
    false
}

/// Whether a flow can come to the end of the part `callee` with nothing written to the local
/// `name`.
fn ends_without(callee: &Lowered, name: &str) -> bool {
    let begins = callee.nodes.iter();
    let mut coming: Vec<&str> = begins
        .filter(|(_, node)| matches!(node, Node::On { .. }))
        .map(|(entry, _)| entry.as_str())
        .collect();
    let mut passed = BTreeSet::new();
    while let Some(at) = coming.pop() {
        if !passed.insert(at) {
            continue;
        }
        let writes = match &callee.nodes[at] {
            Node::Set { values, .. } => values
                .iter()
                .any(|value| value.target == Target::Local(name.to_owned())),
            Node::RunPart(run) => run.keeps.iter().any(|(_, to)| to == name),
            _ => false,
        };
        if writes {
            continue;
        }
        let node = &callee.nodes[at];
        for (index, (_, arrow)) in node.exits().into_iter().enumerate() {
            match arrow.to() {
                Some(to) => coming.push(to),
                // An effect that isn't done and leads nowhere for it ends whatever runs the part too.
                None if index > 0 && matches!(node, Node::Effect(_)) => {}
                None => return true,
            }
        }
    }
    false
}
