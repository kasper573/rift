//! How what a thing does becomes the nodes flows run over: each heading with every topic it leads
//! to as nodes of its own, walked from the last step to the first.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use super::bind::ScriptSite;
use super::compile::OwnerRow;
use super::dialogue::{Choice, DialogueNode, MAX_CHOICES, MAX_LINES};
use super::formula::{Formula, Who, Why, WordDef};
use super::node::{
    Assignment, EndOf, MAX_CALL_DEPTH, MAX_NODES, MAX_TRIGGERS, Node, RunTopic, Target,
};
use super::routine::{Handed, RoutineDef, RoutineId, Takes};
use super::steps::{Behaviour, Else, NoHeading, SpokenLine, Step, Steps, Trigger};
use super::vocabulary::Vocabulary;
use super::{
    Arrow, Compiler, DialogueCamera, EffectDef, Expr, Run, RunnerKind, ScriptEffect, ScriptEvent,
    ValueType, VarValue, Variable, VariableType, valid_node_name,
};
use crate::core::content::id::nearest;
use crate::core::content::locate::escape;
use crate::core::content::{Content, NEEDED};

/// Who *me* is to the behaviour of an owner of some kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Me {
    /// Whoever the flow is about, as who wears an item is.
    Subject,
    /// The owner itself, which has a body.
    Owner,
    Nobody,
}

/// Who *them* is under a heading.
#[derive(Clone)]
pub enum Them {
    Nobody,
    /// Whoever the flow is about.
    Subject,
    Someone(Expr),
}

/// What a feature knows of an owner that the lowering of its steps needs, by type.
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

/// The owner a heading stands on.
pub struct Heading<'h> {
    pub owner: RunnerKind,
    pub facts: &'h Facts,
}

/// Where falling off a list goes.
#[derive(Clone)]
pub enum After {
    Node(NodeName),
    /// The end of the frame's list: no arrow.
    End,
    /// The end of everything, from where an end of the list alone would go round again or back to
    /// whoever ran it.
    Stop,
    /// The answers of a `choose`, waiting for the line before them.
    Answers(Vec<Choice>),
    /// The entry of a list that is not lowered yet.
    Open(OpenList),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeName(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpenList(usize);

const OPEN: char = '#';

/// Whom a step falls on when it doesn't say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallsOn {
    Me,
    /// Whoever the heading is about, and *me* where it is about nobody.
    Them,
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

/// The nodes of one heading, or the rows an owner holds, ready to compile.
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
    /// What saves call the lines that can't be named after their nodes.
    pub called: BTreeMap<String, String>,
    /// The step each node comes from.
    pub sites: BTreeMap<String, ScriptSite>,
    pub scope: StateScope,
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

/// Lowers what `behaving` does: its rows, then its headings in order, then those of each routine
/// it uses.
pub fn lower_behaviour<'a>(
    behaving: &'a Behaving<'a>,
    behaviour: &'a Behaviour,
) -> Result<Vec<Arc<Lowered>>, Vec<StepFault>> {
    let spec = Vocabulary::get().spec(behaving.row.kind);
    let mut cx = Lowering::new(behaving, spec.me, spec.camera);
    let own = cx.own_scope(behaviour);
    cx.refuse_twice(&behaviour.does);
    let mut roots = cx.lower_part(own, &behaviour.while_active, &behaviour.does);
    for (index, used) in behaviour.routines.iter().enumerate() {
        let def = used.routine.get(behaving.content);
        cx.here.scope = own;
        cx.here.pointer = format!("{}/routines/{index}", behaving.site.pointer);
        let Some(scope) = cx.routine_scope(used.routine, def, &used.with, Filling::Attached) else {
            continue;
        };
        roots.extend(cx.lower_part(scope, &def.while_active, &def.does));
    }
    let headings = cx.headings;
    if headings > MAX_TRIGGERS {
        cx.here.scope = own;
        cx.here.pointer = behaving.site.pointer.clone();
        cx.fault(
            "too many headings",
            format!("at most {MAX_TRIGGERS} headings: this has {headings}"),
        );
    }
    cx.finish(roots)
}

/// Lowers a formula that stands by itself in the file of `behaving`, at `pointer`: one judged
/// apart from any list, where *me* is `me` and *them*, when anyone is, whoever it is asked about.
pub fn lower_formula<'a>(
    behaving: &'a Behaving<'a>,
    pointer: &str,
    formula: &Formula,
    me: Me,
    them: Them,
) -> Result<Expr, Vec<StepFault>> {
    static NOTHING_DONE: Behaviour = Behaviour {
        while_active: Vec::new(),
        does: Vec::new(),
        topics: BTreeMap::new(),
        routines: Vec::new(),
        heard_as: None,
    };
    let mut cx = Lowering::new(behaving, me, DialogueCamera::default());
    let scope = cx.own_scope(&NOTHING_DONE);
    cx.begin(scope, None, false);
    cx.here.pointer = format!("{}{pointer}", behaving.site.pointer);
    cx.here.them = match them {
        Them::Nobody => None,
        Them::Subject => Some((Vocabulary::get().people_host().subject)()),
        Them::Someone(who) => Some(who),
    };
    let lowered = cx.formula(formula);
    if cx.faults.is_empty() {
        Ok(lowered)
    } else {
        Err(cx.faults)
    }
}

/// Lowers a formula a file states where no thing does anything: a condition of a game of `content`
/// that is asked of whoever it is about, who is its *me*, and knows nobody else.
pub fn lower_condition(content: &Content, formula: &Formula) -> Result<Expr, Vec<StepFault>> {
    let asked = Behaving {
        content,
        row: OwnerRow {
            kind: RunnerKind::ANY,
            row: 0,
            object: None,
        },
        site: ScriptSite {
            file: String::new(),
            pointer: String::new(),
        },
        label: String::new(),
        identity: String::new(),
        inputs: BTreeMap::new(),
        facts: Facts::default(),
    };
    lower_formula(&asked, "", formula, Me::Subject, Them::Nobody)
}

pub struct Lowering<'a> {
    behaving: &'a Behaving<'a>,
    me: Me,
    camera: DialogueCamera,
    scopes: Vec<Scope<'a>>,
    drafts: Vec<Draft>,
    here: Here,
    /// The lists that were pointed at before they were lowered, each with its entry once it is
    /// known.
    open: Vec<Option<After>>,
    running: Vec<(RoutineId, String)>,
    headings: usize,
    nodes_left: usize,
    why_read: usize,
    faults: Vec<StepFault>,
}

/// What a piece of behaviour stands in: its topics, its inputs and what it keeps for good.
struct Scope<'a> {
    id: StateScope,
    file: String,
    pointer: String,
    label: String,
    identity: String,
    topics: &'a BTreeMap<String, Steps>,
    inputs: BTreeMap<String, Given>,
    for_good: BTreeSet<String>,
    outer: Option<usize>,
}

/// What an input holds, as steps come to read it.
#[derive(Clone)]
enum Given {
    /// One value, known as the owner's behaviour is compiled.
    Value {
        variable: Variable,
        value: Option<VarValue>,
    },
    /// What whoever attached the routine wrote, worked out where it is read.
    Formula(Formula),
    /// What was worked out as the topic was run.
    Handed(ValueType),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filling {
    Attached,
    Run,
}

/// Where the lowering stands.
#[derive(Clone)]
struct Here {
    draft: usize,
    scope: usize,
    them: Option<Expr>,
    /// Orders nodes by where their steps stand.
    path: Vec<u32>,
    pointer: String,
    visible: BTreeSet<String>,
    topic: Option<usize>,
    in_run: bool,
    in_times: bool,
    /// Whether a jump out of a count led here, which must not end in the count.
    jumped: bool,
    failing: bool,
    why: Option<WhyNow>,
    asked: Option<Expr>,
    /// Whom the step being lowered falls on while it names nobody.
    falls_on: Option<FallsOn>,
    moving: bool,
    /// What the happening tells that a test is judged on apart from any flow.
    told: Option<&'static [(&'static str, ValueType)]>,
}

#[derive(Clone)]
struct WhyNow {
    is: Why,
    of: Vec<Why>,
}

/// The nodes of one heading or one topic that is run, named by their numbers until they all are
/// there.
struct Draft {
    scope: usize,
    event: Option<ScriptEvent>,
    nodes: Vec<DraftNode>,
    rows: Vec<LoweredRow>,
    /// The nodes made for a step before, by what they are: a list lowered for two failures shares
    /// what comes out alike.
    alike: HashMap<(Vec<u32>, String), usize>,
    ends: HashMap<EndOf, usize>,
    kept: Vec<Written>,
    topics: Vec<LedTo>,
    waiting: VecDeque<usize>,
    jumps: Vec<Jump>,
    read_in_topics: Vec<(usize, String, ScriptSite)>,
    inputs: BTreeSet<String>,
    handed: BTreeMap<String, ValueType>,
}

struct DraftNode {
    path: Vec<u32>,
    site: ScriptSite,
    called: Option<String>,
    body: DraftBody,
}

enum DraftBody {
    Node(Node),
    Run {
        draft: usize,
        hands: Vec<(String, Expr)>,
        keeps: Vec<String>,
        next: Arrow,
    },
}

/// A topic some step leads to.
struct LedTo {
    topic: String,
    stops: bool,
    entry: OpenList,
}

struct Jump {
    to: usize,
    from: Option<usize>,
    visible: BTreeSet<String>,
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
    Topic { draft: usize },
}

/// The parts of the lowering that steps, headings, rows and words use.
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
        let site = self.site();
        self.faults.push(StepFault {
            rule,
            site,
            expected: expected.into(),
            lacking: false,
        });
    }

    /// Notes that what is written here still lacks `needed`: it is no mistake, only unfinished.
    pub fn lacks(&mut self, needed: impl Into<String>) {
        let site = self.site();
        self.faults.push(StepFault {
            rule: NEEDED,
            site,
            expected: needed.into(),
            lacking: true,
        });
    }

    /// Notes that what is written here can't be, and stands in for what it would have given.
    pub fn wrong(&mut self, rule: &'static str, expected: impl Into<String>) -> Expr {
        self.fault(rule, expected);
        Expr::Bool(false)
    }

    /// Lowers a list inside the step, which the step writes at `key`, the `nth` of its lists.
    pub fn list(&mut self, key: &str, nth: u32, steps: &Steps, after: After) -> After {
        self.within(
            |here| {
                here.path.push(nth);
                here.pointer.push('/');
                here.pointer.push_str(key);
            },
            |cx| cx.lower_steps(steps, after),
        )
    }

    /// A node that does `effect` and goes on to `after`.
    pub fn effect(&mut self, effect: impl EffectDef, after: &After) -> After {
        let mut effect = ScriptEffect::new(effect);
        let next = self.arrow(after);
        if let Some((_, first)) = effect.outputs_mut().into_iter().next() {
            *first = next;
        }
        self.emit(Node::Effect(effect))
    }

    /// A node that does `effect` and goes on to `after`, and where it fails does `otherwise`. Each
    /// failure is one of the effect's outputs, with why the list is told it failed.
    ///
    /// A failure that nothing answers stays unwired: an effect tells the player why only then.
    pub fn failing(
        &mut self,
        effect: impl EffectDef,
        after: &After,
        otherwise: &Option<Else>,
        failures: &[(&'static str, Why)],
    ) -> After {
        self.failing_apart(effect, after, after, otherwise, failures)
    }

    /// As `failing`, where what comes of the effect goes on to `came_off`, and what may go on
    /// without it to `after`.
    pub fn failing_apart(
        &mut self,
        effect: impl EffectDef,
        came_off: &After,
        after: &After,
        otherwise: &Option<Else>,
        failures: &[(&'static str, Why)],
    ) -> After {
        let answers: Vec<(&'static str, Arrow)> = match otherwise {
            None => Vec::new(),
            Some(Else::GoOn) => {
                let on = self.arrow_told(after);
                let answer = |(output, _): &(&'static str, Why)| (*output, on.clone());
                failures.iter().map(answer).collect()
            }
            Some(Else::Steps(steps)) => {
                let stop = self.stop();
                self.answer_each(steps, failures, &stop)
                    .into_iter()
                    .filter(|(_, entry)| !matches!(entry, After::End | After::Stop))
                    .map(|(output, entry)| (output, self.arrow(&entry)))
                    .collect()
            }
        };
        self.answering(effect, came_off, answers)
    }

    /// The entry of `steps` for each of `outcomes`, which an `if why is …` in them tells apart.
    pub fn answer_each(
        &mut self,
        steps: &Steps,
        outcomes: &[(&'static str, Why)],
        after: &After,
    ) -> Vec<(&'static str, After)> {
        let of: Vec<Why> = outcomes.iter().map(|(_, why)| *why).collect();
        let mut entries: Vec<(&'static str, After)> = Vec::new();
        let read_before = self.why_read;
        for (output, why) in outcomes {
            let alike = self.why_read == read_before;
            let entry = match entries.first() {
                Some((_, first)) if alike => first.clone(),
                _ => self.within(
                    |here| {
                        here.failing = matches!(after, After::Stop);
                        here.why = Some(WhyNow {
                            is: *why,
                            of: of.clone(),
                        });
                    },
                    |cx| cx.list("else", 1, steps, after.clone()),
                ),
            };
            entries.push((output, entry));
        }
        entries
    }

    /// A node that does `effect`, goes on to `after`, and takes each of `answers` from the output
    /// it names.
    pub fn answering(
        &mut self,
        effect: impl EffectDef,
        after: &After,
        answers: Vec<(&'static str, Arrow)>,
    ) -> After {
        let mut effect = ScriptEffect::new(effect);
        let next = self.arrow(after);
        for (index, (output, arrow)) in effect.outputs_mut().into_iter().enumerate() {
            if index == 0 {
                *arrow = next.clone();
            } else if let Some((_, to)) = answers.iter().find(|(named, _)| *named == output) {
                *arrow = to.clone();
            }
        }
        self.emit(Node::Effect(effect))
    }

    /// Where a list goes that must end everything.
    pub fn stop(&self) -> After {
        if self.here.in_times || self.here.jumped || self.here.in_run {
            After::Stop
        } else {
            After::End
        }
    }

    /// An arrow to `after`: none where the list ends there.
    pub fn arrow(&mut self, after: &After) -> Arrow {
        let to = match after {
            After::Node(NodeName(name)) => Some(name.clone()),
            After::Open(OpenList(open)) => Some(format!("{OPEN}{open}")),
            After::End => None,
            After::Stop => Some(self.end(EndOf::Flow)),
            After::Answers(_) => {
                self.fault("answers without a line", "an answer needs a line before it");
                None
            }
        };
        let mut arrow = Arrow::default();
        arrow.point(to.as_deref());
        arrow
    }

    /// An arrow to `after` that is there also where the list ends.
    pub fn arrow_told(&mut self, after: &After) -> Arrow {
        if matches!(after, After::End) {
            let mut arrow = Arrow::default();
            let end = self.end(EndOf::List);
            arrow.point(Some(&end));
            arrow
        } else {
            self.arrow(after)
        }
    }

    pub fn emit(&mut self, node: Node) -> After {
        let alike = serde_json::to_string(&node)
            .ok()
            .map(|written| (self.here.path.clone(), written));
        if let Some(alike) = &alike
            && let Some(made) = self.draft().alike.get(alike)
        {
            return After::Node(name_of(*made));
        }
        let index = self.put(DraftBody::Node(node), None);
        if let Some(alike) = alike {
            self.draft().alike.insert(alike, index);
        }
        After::Node(name_of(index))
    }

    /// The nodes that write `values` in order.
    pub fn write(&mut self, values: Vec<Assignment>, after: &After) -> After {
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
            self.draft().kept.push(Written {
                name: name.clone(),
                for_good,
                from: WrittenFrom::Expr(value.to.clone()),
                site: site.clone(),
            });
        }
        let next = self.arrow(after);
        self.emit(Node::Set { values, next })
    }

    /// The answers `offered`, waiting for the line before them.
    pub fn answers(&mut self, offered: Vec<Choice>) -> After {
        if offered.is_empty() || offered.len() > MAX_CHOICES {
            self.fault("out of range", format!("from 1 to {MAX_CHOICES} answers"));
        }
        After::Answers(offered)
    }

    /// The entry of a list that is lowered later, as one that goes round is pointed at from
    /// inside it.
    pub fn open(&mut self) -> OpenList {
        self.open.push(None);
        OpenList(self.open.len() - 1)
    }

    pub fn close(&mut self, open: OpenList, entry: After) {
        let entry = match entry {
            After::Stop => {
                let end = self.end(EndOf::Flow);
                After::Node(NodeName(end))
            }
            entry => entry,
        };
        self.open[open.0] = Some(entry);
    }

    pub fn go_to(&mut self, topic: &str) -> After {
        let topics = self.scope().topics;
        if !topics.contains_key(topic) {
            let near = nearest_note(topic, topics.keys());
            self.fault(
                "unknown topic",
                format!("a topic of the same thing: {topic:?}{near}"),
            );
            return After::End;
        }
        let stops =
            self.here.in_times || self.here.jumped || (self.here.in_run && self.here.failing);
        let known = self
            .draft()
            .topics
            .iter()
            .position(|led| led.topic == topic && led.stops == stops);
        let to = known.unwrap_or_else(|| {
            let entry = self.open();
            let draft = self.draft();
            draft.topics.push(LedTo {
                topic: topic.to_owned(),
                stops,
                entry,
            });
            let index = draft.topics.len() - 1;
            draft.waiting.push_back(index);
            index
        });
        let jump = Jump {
            to,
            from: self.here.topic,
            visible: self.here.visible.clone(),
        };
        let draft = self.draft();
        draft.jumps.push(jump);
        After::Open(draft.topics[to].entry)
    }

    /// Does `topic` of `routine` as part of the list, and goes on after it with the names in
    /// `keeps` as the topic left them.
    pub fn run_topic(
        &mut self,
        routine: RoutineId,
        topic: &str,
        with: &BTreeMap<String, Handed>,
        keeps: &[String],
        after: &After,
    ) -> After {
        let content = self.behaving.content;
        let def = routine.get(content);
        let Some(steps) = def.topics.get(topic) else {
            let near = nearest_note(topic, def.topics.keys());
            let (who, routine) = (self.scope().label.clone(), routine.path(content));
            self.fault(
                "unknown topic",
                format!(
                    "{who} runs the topic {topic:?} of {routine}{near}. \
                     Have that step run another, or take it out."
                ),
            );
            return After::End;
        };
        let call = (routine, topic.to_owned());
        if self.running.contains(&call) {
            self.fault(
                "runs itself",
                format!("{topic:?} of {} runs itself", routine.path(content)),
            );
            return After::End;
        }
        if self.running.len() + 1 > MAX_CALL_DEPTH {
            self.fault(
                "runs itself",
                format!("topics run at most {MAX_CALL_DEPTH} deep in each other"),
            );
            return After::End;
        }
        let Some(scope) = self.routine_scope(routine, def, with, Filling::Run) else {
            return After::End;
        };
        let mut hands = Vec::new();
        for (name, handed) in with {
            if let Some(&Given::Handed(ty)) = self.scopes[scope].inputs.get(name)
                && let Handed::Formula(formula) = handed
            {
                hands.push((handed_name(name), self.formula(formula), ty));
            }
        }
        self.running.push(call);
        let raised = self.draft().event.clone();
        let outer = self.here.clone();
        let draft = self.begin(scope, raised, true);
        self.here.them = outer.them.clone();
        self.here.moving = outer.moving;
        self.here.pointer = format!("/topics/{topic}");
        self.here.path = vec![0];
        let handed = hands.iter().map(|(name, _, ty)| (name.clone(), *ty));
        self.drafts[draft].handed = handed.collect();
        if steps.is_empty() {
            self.lacks("a step of the topic");
        }
        let entry = self.lower_steps(steps, After::End);
        self.finish_draft(ScriptEvent::new(Run {}), entry);
        self.here = outer;
        self.running.pop();
        for name in keeps {
            let site = self.site();
            self.draft().kept.push(Written {
                name: name.clone(),
                for_good: false,
                from: WrittenFrom::Topic { draft },
                site,
            });
        }
        let next = self.arrow(after);
        let index = self.put(
            DraftBody::Run {
                draft,
                hands: hands
                    .into_iter()
                    .map(|(name, value, _)| (name, value))
                    .collect(),
                keeps: keeps.to_vec(),
                next,
            },
            None,
        );
        After::Node(name_of(index))
    }

    /// The list a count goes round, whose end goes back to the count.
    pub fn counted(&mut self, steps: &Steps) -> After {
        self.within(
            |here| here.in_times = true,
            |cx| cx.list("do", 0, steps, After::End),
        )
    }

    /// Lowers with `lower` what may read the names the list `steps` keeps, once it was done.
    pub fn after_list<R>(&mut self, steps: &Steps, lower: impl FnOnce(&mut Self) -> R) -> R {
        let kept = kept_here(steps);
        self.within(|here| here.visible.extend(kept), lower)
    }

    /// The type of what `expr` gives, where that is known before everything kept is.
    pub fn type_known(&self, expr: &Expr) -> Option<ValueType> {
        self.type_of(expr, self.here.draft, &Types::default())
    }

    /// Whether an expression names whoever the flow is about.
    pub fn is_subject(&self, who: &Expr) -> bool {
        (Vocabulary::get().people_host().is_subject)(who)
    }

    pub fn is_owner(&self, who: &Expr) -> bool {
        (Vocabulary::get().people_host().is_owner)(who)
    }

    /// Whether *me* is a thing with a body of its own, which others are measured from.
    pub fn owner_has_body(&self) -> bool {
        self.me == Me::Owner
    }

    pub fn formula(&mut self, formula: &Formula) -> Expr {
        match formula {
            Formula::Whole(number) => Expr::Int(*number),
            Formula::Number(number) => Expr::Num(*number),
            Formula::YesNo(yes) => Expr::Bool(*yes),
            Formula::Text(text) => Expr::Text(text.clone()),
            Formula::Word(word) => word.def().lower(self),
        }
    }

    /// How many of something a step handles: one where it says nothing.
    pub fn how_many(&mut self, count: &Option<Formula>) -> Expr {
        match count {
            None => Expr::Int(1),
            Some(count) => self.formula(count),
        }
    }

    /// What the input `formula` reads takes, when it reads nothing else.
    pub fn input_type(&self, formula: &Formula) -> Option<VariableType> {
        match self.scope().inputs.get(formula.as_input()?)? {
            Given::Value { variable, .. } => Some(variable.ty),
            Given::Formula(_) | Given::Handed(_) => None,
        }
    }

    pub fn formula_if(&mut self, formula: &Option<Formula>) -> Option<Expr> {
        formula.as_ref().map(|formula| self.formula(formula))
    }

    /// `test`, and what it comes to where only why a step failed decides it.
    pub fn test(&mut self, test: &Formula) -> (Expr, Option<bool>) {
        let read_before = self.why_read;
        let test = self.formula(test);
        if self.why_read == read_before {
            return (test, None);
        }
        let test = folded(test);
        let settled = match test {
            Expr::Bool(settled) => Some(settled),
            _ => None,
        };
        (test, settled)
    }

    pub fn me(&mut self) -> Expr {
        let people = Vocabulary::get().people_host();
        match self.me {
            Me::Subject => (people.subject)(),
            Me::Owner => (people.owner)(),
            Me::Nobody => {
                let owner = self.behaving.row.kind.name();
                self.wrong("nobody here", format!("a {owner} has no body: say who"))
            }
        }
    }

    pub fn them(&mut self) -> Expr {
        match self.here.them.clone() {
            Some(them) => them,
            None => self.wrong("nobody here", "nobody else is known here"),
        }
    }

    pub fn each(&mut self) -> Expr {
        if self.here.moving {
            Expr::Event {
                event: MOVED.to_owned(),
            }
        } else {
            self.wrong("nobody here", "*each* is known only inside a move")
        }
    }

    /// Lowers what is worked out for each of those a step moves.
    pub fn moving<R>(&mut self, lower: impl FnOnce(&mut Self) -> R) -> R {
        self.within(|here| here.moving = true, lower)
    }

    /// Lowers with `lower` what is judged apart from any flow, on a happening that tells `fields`
    /// and has `them` as *them*.
    pub fn happening<R>(
        &mut self,
        fields: &'static [(&'static str, ValueType)],
        them: Expr,
        lower: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.within(
            |here| {
                here.them = Some(them);
                here.told = Some(fields);
            },
            lower,
        )
    }

    /// Whom the step acts on, as an effect says it: nothing where that is whoever the flow is
    /// about. While `who` names nobody, that is whom the step says it falls on.
    pub fn who(&mut self, who: &Option<Who>) -> Option<Expr> {
        let falls_on = self.falls_on();
        self.who_or(who, falls_on)
    }

    /// Whom the step acts on, always said.
    pub fn someone(&mut self, who: &Option<Who>) -> Expr {
        let falls_on = self.falls_on();
        self.someone_or(who, falls_on)
    }

    fn falls_on(&self) -> FallsOn {
        (self.here.falls_on).expect("a step that acts on someone says whom it falls on")
    }

    /// Whom something beside the step's own acts on or asks, as an effect says it, falling on
    /// `falls_on` while `who` names nobody.
    pub fn who_or(&mut self, who: &Option<Who>, falls_on: FallsOn) -> Option<Expr> {
        let who = self.someone_or(who, falls_on);
        (!self.is_subject(&who)).then_some(who)
    }

    /// Whom something beside the step's own acts on or asks, always said.
    pub fn someone_or(&mut self, who: &Option<Who>, falls_on: FallsOn) -> Expr {
        let who = who.as_ref().map(|who| &who.0);
        self.said_or(who, falls_on, "someone it is for")
    }

    /// Where the step does what it does, as an effect says it: nothing where that is by whoever
    /// the flow is about. While `at` says nowhere, that is by whom the step says it falls on.
    pub fn spot(&mut self, at: &Option<Formula>) -> Option<Expr> {
        let falls_on = self.falls_on();
        let spot = self.said_or(at.as_ref(), falls_on, "a spot");
        (!self.is_subject(&spot)).then_some(spot)
    }

    fn said_or(&mut self, said: Option<&Formula>, falls_on: FallsOn, needed: &str) -> Expr {
        match (said, falls_on) {
            (Some(said), _) => self.formula(said),
            (None, FallsOn::Them) if self.here.them.is_some() => self.them(),
            (None, _) => self.me_or(needed),
        }
    }

    /// Whom or where a step is by while it doesn't say, which is *me*: where that is nobody the
    /// step still lacks `needed`.
    pub fn me_or(&mut self, needed: &str) -> Expr {
        if self.me == Me::Nobody {
            self.lacks(needed);
            return Expr::Bool(false);
        }
        self.me()
    }

    pub(super) fn about(&mut self, who: &Who, word: &dyn WordDef) -> Expr {
        let who = self.formula(&who.0);
        self.within(|here| here.asked = Some(who), |cx| word.lower(cx))
    }

    /// Whom a word asks: *me*, unless it stands in an `about`.
    pub fn asked(&mut self) -> Expr {
        // What stands inside the word asks of whoever it names itself.
        match self.here.asked.take() {
            Some(asked) => asked,
            None => self.me(),
        }
    }

    /// Whether the word stands in an `about`, for a word only some forms of which ask of someone.
    pub fn stands_in_about(&self) -> bool {
        self.here.asked.is_some()
    }

    /// Whom a word asks, as a query says it: nothing where that is whoever the flow is about.
    pub fn asked_of(&mut self) -> Option<Box<Expr>> {
        let asked = self.asked();
        (!self.is_subject(&asked)).then(|| Box::new(asked))
    }

    /// The value `name` that what happened tells of, or `missing` where nothing of the sort did.
    pub fn told(&mut self, name: &str, missing: &'static str) -> Expr {
        if self.tells(name) {
            Expr::Event {
                event: name.to_owned(),
            }
        } else {
            self.wrong("unknown field", missing)
        }
    }

    /// Whether what happened tells of a value `name`.
    pub fn tells(&self, name: &str) -> bool {
        let event = self.drafts[self.here.draft].event.as_ref();
        self.here
            .told
            .or(event.map(|event| event.fields()))
            .is_some_and(|fields| fields.iter().any(|(told, _)| *told == name))
    }

    pub(super) fn why(&mut self, is: Why) -> Expr {
        self.why_read += 1;
        match self.here.why.clone() {
            None => self.wrong("nothing failed", "nothing failed here"),
            Some(now) if !now.of.contains(&is) => {
                let word: &'static str = is.into();
                self.wrong(
                    "nothing failed",
                    format!("the step above never fails as {word}"),
                )
            }
            Some(now) => Expr::Bool(now.is == is),
        }
    }

    pub fn kept(&mut self, name: &str) -> Expr {
        let local = || Expr::Local {
            local: name.to_owned(),
        };
        if self.here.visible.contains(name) {
            return local();
        }
        if self.scope().for_good.contains(name) {
            return Expr::State {
                state: name.to_owned(),
            };
        }
        if let Some(topic) = self.here.topic {
            let site = self.site();
            self.draft()
                .read_in_topics
                .push((topic, name.to_owned(), site));
            return local();
        }
        self.wrong("nothing kept", format!("Nothing is kept as {name} here."))
    }

    /// What a line says where it names `name`: a value kept here, or an input.
    pub fn named(&mut self, name: &str) -> Expr {
        let kept = self.here.visible.contains(name) || self.scope().for_good.contains(name);
        let input = self.scope().inputs.contains_key(name);
        match (kept, input) {
            (true, _) => self.kept(name),
            (false, true) => self.input(name),
            (false, false) if self.here.topic.is_some() => self.kept(name),
            (false, false) => self.wrong(
                "nothing called",
                format!("Nothing is kept as {name} here, and nothing is given by that name."),
            ),
        }
    }

    pub fn input(&mut self, name: &str) -> Expr {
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
                        here.visible.clear();
                        here.topic = None;
                    },
                    |cx| cx.formula(&formula),
                )
            }
        }
    }

    /// Whether the input `name` was given.
    pub fn input_given(&mut self, name: &str) -> Expr {
        match self.given(name) {
            None => Expr::Bool(false),
            Some(Given::Value { .. }) => {
                self.draft().inputs.insert(name.to_owned());
                Expr::Given {
                    var: name.to_owned(),
                }
            }
            Some(Given::Handed(_) | Given::Formula(_)) => Expr::Bool(true),
        }
    }

    /// The name of the input `formula` reads, where a step takes nothing a formula works out.
    pub fn input_named_by(&mut self, formula: &Formula, expected: &str) -> String {
        let Some(name) = formula.as_input() else {
            self.fault("wrong type", expected);
            return String::new();
        };
        match self.given(name) {
            None => {}
            Some(Given::Value { .. }) => {
                self.draft().inputs.insert(name.to_owned());
            }
            Some(Given::Handed(_) | Given::Formula(_)) => {
                self.fault(
                    "wrong type",
                    format!("{name} is worked out as the game runs: {expected}"),
                );
            }
        }
        name.to_owned()
    }

    /// Notes what words of a line read of the inputs and of what is kept.
    pub fn reads(&mut self, values: Vec<&Expr>) {
        for value in values {
            value.visit(&mut |read| match read {
                Expr::Var { var } | Expr::Given { var } => {
                    let read = self.input(var);
                    if !matches!(read, Expr::Var { .. } | Expr::Bool(false)) {
                        self.fault("wrong type", format!("{var} is no value a line can say"));
                    }
                }
                Expr::Local { local } | Expr::State { state: local } => {
                    self.kept(local);
                }
                _ => {}
            });
        }
    }
}

/// What an effect that moves several tells beside what happened: the one it moves.
const MOVED: &str = "moved";

fn name_of(index: usize) -> NodeName {
    NodeName(format!("n{index}"))
}

/// The local a topic finds what was worked out for its input `name` in.
fn handed_name(name: &str) -> String {
    format!("_{name}")
}

fn kept_here(steps: &[Step]) -> BTreeSet<String> {
    steps
        .iter()
        .flat_map(|step| {
            step.keeps()
                .into_iter()
                .filter(|kept| !kept.for_good)
                .map(|kept| kept.name.to_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn nearest_note<'n>(wanted: &str, known: impl Iterator<Item = &'n String>) -> String {
    let known: Vec<String> = known.cloned().collect();
    nearest(&known, wanted)
        .map(|near| format!(" · nearest {near:?}"))
        .unwrap_or_default()
}

/// `test` with what is known already worked out of it.
fn folded(test: Expr) -> Expr {
    match test {
        Expr::Not { of } => match folded(*of) {
            Expr::Bool(held) => Expr::Bool(!held),
            of => Expr::Not { of: Box::new(of) },
        },
        Expr::All { of } => folded_list(of, true, |of| Expr::All { of }),
        Expr::Any { of } => folded_list(of, false, |of| Expr::Any { of }),
        test => test,
    }
}

/// The parts of a list that are not settled: one that is settled as `passing` changes nothing, and
/// one that is not settles the list.
fn folded_list(of: Vec<Expr>, passing: bool, list: fn(Vec<Expr>) -> Expr) -> Expr {
    let mut left = Vec::new();
    for part in of {
        match folded(part) {
            Expr::Bool(held) if held == passing => {}
            Expr::Bool(held) => return Expr::Bool(held),
            part => left.push(part),
        }
    }
    match left.len() {
        0 => Expr::Bool(passing),
        1 => left.remove(0),
        _ => list(left),
    }
}

/// How lists, headings and topics are walked.
impl<'a> Lowering<'a> {
    fn new(behaving: &'a Behaving<'a>, me: Me, camera: DialogueCamera) -> Lowering<'a> {
        Lowering {
            behaving,
            me,
            camera,
            scopes: Vec::new(),
            drafts: Vec::new(),
            here: Here {
                draft: 0,
                scope: 0,
                them: None,
                path: Vec::new(),
                pointer: behaving.site.pointer.clone(),
                visible: BTreeSet::new(),
                topic: None,
                in_run: false,
                in_times: false,
                jumped: false,
                failing: false,
                why: None,
                asked: None,
                falls_on: None,
                moving: false,
                told: None,
            },
            open: Vec::new(),
            running: Vec::new(),
            headings: 0,
            nodes_left: MAX_NODES,
            why_read: 0,
            faults: Vec::new(),
        }
    }

    fn own_scope(&mut self, behaviour: &'a Behaviour) -> usize {
        let behaving = self.behaving;
        self.scopes.push(Scope {
            id: StateScope::Own,
            file: behaving.site.file.clone(),
            pointer: behaving.site.pointer.clone(),
            label: behaving.label.clone(),
            identity: behaviour
                .heard_as
                .clone()
                .unwrap_or_else(|| behaving.identity.clone()),
            topics: &behaviour.topics,
            inputs: behaving
                .inputs
                .iter()
                .map(|(name, variable)| {
                    let given = Given::Value {
                        variable: variable.clone(),
                        value: None,
                    };
                    (name.clone(), given)
                })
                .collect(),
            for_good: kept_for_good(&behaviour.does, &behaviour.topics),
            outer: None,
        });
        self.scopes.len() - 1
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
                let near = nearest_note(name, def.asks.keys());
                self.fault(
                    "unknown input",
                    format!("{path} asks for no {name:?}{near}"),
                );
            }
        }
        let mut inputs = BTreeMap::new();
        for (name, ask) in &def.asks {
            let Some(handed) = with.get(name).or(ask.default.as_ref()) else {
                let here = self.here.pointer.clone();
                self.here.pointer = format!("{here}/with/{}", escape(name));
                self.lacks(format!("{name}, which its routine asks for"));
                self.here.pointer = here;
                continue;
            };
            let given = self.filled(name, ask.takes, handed, filling);
            inputs.insert(name.clone(), given);
        }
        if self.faults.len() > faults {
            return None;
        }
        self.scopes.push(Scope {
            id: StateScope::Routine(routine),
            file: crate::core::content::fields_file(path),
            pointer: String::new(),
            label: path.to_owned(),
            identity: path.to_owned(),
            topics: &def.topics,
            inputs,
            for_good: kept_for_good(&def.does, &def.topics),
            outer: Some(self.here.scope),
        });
        Some(self.scopes.len() - 1)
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
            Formula::Number(number) => VarValue::Number(*number),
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
        if let Some(passed) = formula.as_input()
            && let Some(Given::Value {
                value: Some(value), ..
            }) = self.given(passed)
        {
            return Given::Value {
                variable,
                value: Some(value),
            };
        }
        let handed = match variable.ty {
            VariableType::Integer => ValueType::Integer,
            VariableType::Number => ValueType::Number,
            VariableType::Boolean => ValueType::Boolean,
            VariableType::Text => ValueType::Text,
            VariableType::Place => ValueType::Point,
            VariableType::LocalPlayer => ValueType::Actor,
            VariableType::Condition => ValueType::Boolean,
            VariableType::GlobalPlayer => {
                let lowered = self.formula(formula);
                if !reads_kept(&lowered) {
                    return Given::Value {
                        variable,
                        value: Some(VarValue::Condition(lowered)),
                    };
                }
                self.fault(
                    "wrong type",
                    format!("{name} can't be someone kept in a list"),
                );
                return Given::Handed(ValueType::GlobalPlayer);
            }
            VariableType::Name | VariableType::Row | VariableType::Audio => {
                self.fault(
                    "wrong type",
                    format!("{name} is filled with the path of a thing"),
                );
                return Given::Handed(ValueType::Text);
            }
        };
        match filling {
            Filling::Attached => Given::Formula(formula.clone()),
            Filling::Run => Given::Handed(handed),
        }
    }

    fn given(&mut self, name: &str) -> Option<Given> {
        let given = self.scope().inputs.get(name).cloned();
        if given.is_none() {
            let near = nearest_note(name, self.scope().inputs.keys());
            self.fault(
                "unknown input",
                format!("nothing is called {name} here{near}"),
            );
        }
        given
    }

    fn refuse_twice(&mut self, triggers: &[Trigger]) {
        let heading = Heading {
            owner: self.behaving.row.kind,
            facts: &self.behaving.facts,
        };
        let mut seen = BTreeSet::new();
        for (index, trigger) in triggers.iter().enumerate() {
            // A field of the owner stands once, and those that share an event tell theirs apart.
            if trigger.field().is_some() {
                continue;
            }
            let Ok(event) = trigger.event(&heading) else {
                continue;
            };
            let Ok(written) = serde_json::to_string(&event) else {
                continue;
            };
            if !seen.insert(written) {
                self.here.pointer = format!("{}/does/{index}", self.behaving.site.pointer);
                self.fault(
                    "answered twice",
                    format!("{} stands twice with the same values", trigger.name()),
                );
            }
        }
    }

    fn lower_part(
        &mut self,
        scope: usize,
        rows: &'a [super::steps::WhileRow],
        triggers: &'a [Trigger],
    ) -> Vec<usize> {
        let mut roots = Vec::new();
        if !rows.is_empty() {
            roots.push(self.lower_rows(scope, rows));
        }
        for (index, trigger) in triggers.iter().enumerate() {
            roots.extend(self.lower_trigger(scope, index, trigger));
        }
        roots
    }

    fn lower_rows(&mut self, scope: usize, rows: &[super::steps::WhileRow]) -> usize {
        let draft = self.begin(scope, None, false);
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

    fn lower_trigger(&mut self, scope: usize, index: usize, trigger: &Trigger) -> Option<usize> {
        self.headings += 1;
        self.nodes_left = MAX_NODES;
        let owner = self.behaving.row.kind;
        let heading = Heading {
            owner,
            facts: &self.behaving.facts,
        };
        let event = trigger.event(&heading);
        let draft = self.begin(scope, event.clone().ok(), false);
        self.here.path = vec![0];
        self.here.pointer.push_str(&match trigger.field() {
            Some(field) => format!("/{field}"),
            None => format!("/does/{index}/{}", trigger.name()),
        });
        let event = match event {
            Ok(event) => event,
            Err(NoHeading::NotHere) => {
                self.fault(
                    "no such heading",
                    format!("a {} has no {}", owner.name(), trigger.name()),
                );
                return None;
            }
            Err(NoHeading::Needs(value)) => {
                self.lacks(format!("{} needs {value}", trigger.name()));
                return None;
            }
        };
        self.here.them = match trigger.them(owner) {
            Them::Nobody => None,
            Them::Subject => Some((Vocabulary::get().people_host().subject)()),
            Them::Someone(who) => Some(who),
        };
        if trigger.field().is_none() {
            self.here.pointer += "/do";
        }
        let entry = self.lower_steps(trigger.steps(), After::End);
        let entry = trigger.before(self, entry);
        self.finish_draft(event, entry);
        Some(draft)
    }

    /// Begins the nodes of a heading or a topic, and stands at them.
    fn begin(&mut self, scope: usize, event: Option<ScriptEvent>, in_run: bool) -> usize {
        self.drafts.push(Draft {
            scope,
            event,
            nodes: Vec::new(),
            rows: Vec::new(),
            alike: HashMap::new(),
            ends: HashMap::new(),
            kept: Vec::new(),
            topics: Vec::new(),
            waiting: VecDeque::new(),
            jumps: Vec::new(),
            read_in_topics: Vec::new(),
            inputs: BTreeSet::new(),
            handed: BTreeMap::new(),
        });
        let draft = self.drafts.len() - 1;
        self.here = Here {
            draft,
            scope,
            them: None,
            path: Vec::new(),
            pointer: self.scopes[scope].pointer.clone(),
            visible: BTreeSet::new(),
            topic: None,
            in_run,
            in_times: false,
            jumped: false,
            failing: false,
            why: None,
            asked: None,
            falls_on: None,
            moving: false,
            told: None,
        };
        draft
    }

    /// Has `event` lead to `entry`, and lowers every topic something led to.
    fn finish_draft(&mut self, event: ScriptEvent, entry: After) {
        let next = self.arrow(&entry);
        self.within(
            |here| here.path.clear(),
            |cx| cx.put(DraftBody::Node(Node::On { event, next }), None),
        );
        while let Some(index) = self.draft().waiting.pop_front() {
            let led = &self.draft().topics[index];
            let (topic, stops, open) = (led.topic.clone(), led.stops, led.entry);
            let scope = self.scope();
            let pointer = format!("{}/topics/{topic}", scope.pointer);
            let topics = scope.topics;
            let nth = topics.keys().position(|known| *known == topic).unwrap_or(0) as u32;
            let steps = &topics[&topic];
            self.within(
                |here| {
                    here.path = vec![1, nth];
                    here.pointer = pointer;
                    here.visible.clear();
                    here.topic = Some(index);
                    here.in_times = false;
                    here.jumped = stops;
                    here.failing = false;
                    here.why = None;
                },
                |cx| {
                    if steps.is_empty() {
                        cx.lacks("a step of the topic");
                    }
                    let after = if stops { After::Stop } else { After::End };
                    let entry = cx.lower_steps(steps, after);
                    cx.close(open, entry);
                },
            );
        }
        self.settle_topics();
    }

    fn lower_steps(&mut self, steps: &[Step], after: After) -> After {
        let mut seen = self.here.visible.clone();
        let mut visible = Vec::with_capacity(steps.len());
        for step in steps {
            visible.push(seen.clone());
            seen.extend(kept_here(std::slice::from_ref(step)));
        }
        let owner = self.behaving.row.kind;
        for (index, step) in steps.iter().enumerate() {
            let owners = Vocabulary::get().step_owners(step.name());
            if !owners.is_empty() && !owners.contains(&owner) {
                self.at(steps, index, &visible, |cx| {
                    cx.fault(
                        "not for this owner",
                        format!("not for {} owners", owner.name()),
                    );
                });
            }
        }
        if let Some(last) = steps.iter().position(|step| step.never_goes_on())
            && last + 1 < steps.len()
        {
            self.at(steps, last + 1, &visible, |cx| {
                cx.fault("never reached", "nothing after this runs");
            });
        }
        let mut after = after;
        let mut end = steps.len();
        while end > 0 {
            if self.nodes_left == 0 {
                return After::End;
            }
            let mut first = end;
            let mut lines = VecDeque::new();
            while first > 0
                && let Some(line) = self.at(steps, first - 1, &visible, |cx| {
                    let line = steps[first - 1].line(cx)?;
                    cx.reads(line.line.values());
                    Some(line)
                })
            {
                lines.push_front(line);
                first -= 1;
            }
            if !lines.is_empty() {
                for index in first + 1..end {
                    if lines[index - first].left.is_some() {
                        self.at(steps, index, &visible, |cx| {
                            cx.fault(
                                "left as one",
                                "lines in a row are left as one: only the first says what is done \
                                 when they are",
                            );
                        });
                    }
                }
                after = self.at(steps, first, &visible, |cx| cx.speak(lines.into(), after));
                end = first;
                continue;
            }
            let mut values = VecDeque::new();
            while first > 0
                && let Some(value) = self.at(steps, first - 1, &visible, |cx| {
                    steps[first - 1].assignment(cx)
                })
            {
                values.push_front(value);
                first -= 1;
            }
            if !values.is_empty() {
                after = self.at(steps, first, &visible, |cx| cx.write(values.into(), &after));
                end = first;
                continue;
            }
            end -= 1;
            after = self.at(steps, end, &visible, |cx| steps[end].lower(cx, after));
        }
        after
    }

    /// Lowers with `lower` what stands at the step at `index`.
    fn at<R>(
        &mut self,
        steps: &[Step],
        index: usize,
        visible: &[BTreeSet<String>],
        lower: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.within(
            |here| {
                here.path.push(index as u32);
                here.pointer
                    .push_str(&format!("/{index}/{}", steps[index].name()));
                here.visible = visible[index].clone();
                here.falls_on = Vocabulary::get().falls_on(steps[index].name());
            },
            lower,
        )
    }

    fn speak(&mut self, lines: Vec<SpokenLine>, after: After) -> After {
        if lines.len() > MAX_LINES {
            self.fault(
                "out of range",
                format!("at most {MAX_LINES} lines in a row"),
            );
        }
        let id = lines.iter().find_map(|line| line.id);
        if let Some(id) = id
            && (id.starts_with('_') || !valid_node_name(id))
        {
            self.fault("invalid name", "letters, digits and underscores, not first");
        }
        let called = match id {
            Some(id) => id.to_owned(),
            None => {
                let mut words = blake3::Hasher::new();
                for line in &lines {
                    words.update(line.words.as_bytes());
                    words.update(&[0]);
                }
                words.finalize().to_hex()[..16].to_owned()
            }
        };
        let (choices, next) = match after {
            After::Answers(choices) => (choices, Arrow::default()),
            // A line with something after it goes on at once: where all that is left is to end,
            // leaving the line does.
            After::Stop => (Vec::new(), Arrow::default()),
            after => (Vec::new(), self.arrow(&after)),
        };
        let stop = self.stop();
        let left = match lines.first().and_then(|line| line.left) {
            Some(steps) => self.within(
                |here| {
                    here.failing = true;
                    here.why = None;
                },
                |cx| cx.list("else", 1, steps, stop),
            ),
            None => stop,
        };
        let left = self.arrow(&left);
        let node = Node::Dialogue(DialogueNode {
            lines: lines.into_iter().map(|line| line.line).collect(),
            choices,
            next,
            left,
        });
        let entry = self.emit(node);
        if let After::Node(NodeName(name)) = &entry
            && let Some(index) = index_of(name)
        {
            self.draft().nodes[index].called = Some(called);
        }
        entry
    }

    fn end(&mut self, of: EndOf) -> String {
        let made = self.draft().ends.get(&of).copied();
        let index = made.unwrap_or_else(|| {
            let index = self.within(
                |here| here.path = vec![u32::MAX],
                |cx| cx.put(DraftBody::Node(Node::End { of }), None),
            );
            self.draft().ends.insert(of, index);
            index
        });
        name_of(index).0
    }

    fn put(&mut self, body: DraftBody, called: Option<String>) -> usize {
        if self.nodes_left == 1 {
            self.fault(
                "out of range",
                format!("a heading leads to at most {MAX_NODES} nodes, its topics counted"),
            );
        }
        self.nodes_left = self.nodes_left.saturating_sub(1);
        let node = DraftNode {
            path: self.here.path.clone(),
            site: self.site(),
            called,
            body,
        };
        let draft = self.draft();
        draft.nodes.push(node);
        draft.nodes.len() - 1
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

    /// Where what is lowered is written.
    pub fn site(&self) -> ScriptSite {
        ScriptSite {
            file: self.scope().file.clone(),
            pointer: self.here.pointer.clone(),
        }
    }
}

fn index_of(name: &str) -> Option<usize> {
    name.strip_prefix('n')?.parse().ok()
}

fn reads_kept(expr: &Expr) -> bool {
    let mut reads = false;
    expr.visit(&mut |expr| reads |= matches!(expr, Expr::Local { .. }));
    reads
}

/// The names the steps under `triggers` and in `topics` keep for good.
fn kept_for_good(triggers: &[Trigger], topics: &BTreeMap<String, Steps>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for steps in triggers
        .iter()
        .map(|trigger| trigger.steps())
        .chain(topics.values())
    {
        steps.visit(&mut |step| {
            for kept in step.keeps() {
                if kept.for_good {
                    names.insert(kept.name.to_owned());
                }
            }
        });
    }
    names
}

/// How drafts become nodes that compile.
impl Lowering<'_> {
    /// Points every arrow of the draft at a node, now that every list it leads to is lowered, and
    /// checks what its topics read against what is kept where something leads to them.
    fn settle_topics(&mut self) {
        let mut answered = Vec::new();
        for index in 0..self.draft().nodes.len() {
            let DraftBody::Node(Node::Dialogue(dialogue)) = &self.draft().nodes[index].body else {
                continue;
            };
            if let Some(open) = dialogue.next.to().and_then(open_of)
                && let Some(After::Answers(choices)) = self.entry_of(open)
            {
                answered.push((index, choices));
            }
        }
        for (index, answers) in answered {
            if let DraftBody::Node(Node::Dialogue(dialogue)) = &mut self.draft().nodes[index].body {
                dialogue.next.point(None);
                dialogue.choices = answers;
            }
        }
        for index in 0..self.draft().nodes.len() {
            let arrows: Vec<(usize, OpenList)> = arrows(&mut self.draft().nodes[index].body)
                .into_iter()
                .enumerate()
                .filter_map(|(at, arrow)| Some((at, open_of(arrow.to()?)?)))
                .collect();
            for (at, open) in arrows {
                let to = self.settled(index, at, open);
                arrows_at(&mut self.draft().nodes[index].body, at, to.as_deref());
            }
        }
        self.settle_reads();
    }

    /// The node the `at`th arrow of a node leads to, where it leads to the list `open`.
    fn settled(&mut self, index: usize, at: usize, open: OpenList) -> Option<String> {
        let site = self.draft().nodes[index].site.clone();
        let refuse = |cx: &mut Self, rule, expected: &str| {
            cx.faults.push(StepFault {
                rule,
                site,
                expected: expected.to_owned(),
                lacking: false,
            });
            None
        };
        match self.entry_of(open) {
            Some(After::Node(NodeName(name))) => Some(name),
            Some(After::End) => {
                let other_way = at > 0
                    && matches!(
                        self.draft().nodes[index].body,
                        DraftBody::Node(Node::Effect(_))
                    );
                other_way.then(|| self.end(EndOf::List))
            }
            Some(After::Answers(_)) => refuse(
                self,
                "answers without a line",
                "an answer needs a line before it",
            ),
            Some(After::Stop | After::Open(_)) | None => refuse(
                self,
                "loop without a wait",
                "this goes round without a wait",
            ),
        }
    }

    /// The entry of a list, through those that do nothing but lead to it: nothing where they lead
    /// to each other alone.
    fn entry_of(&self, open: OpenList) -> Option<After> {
        let mut passed = BTreeSet::new();
        let mut open = open;
        while passed.insert(open.0) {
            match self.open[open.0].as_ref()? {
                After::Open(next) => open = *next,
                entry => return Some(entry.clone()),
            }
        }
        None
    }

    fn settle_reads(&mut self) {
        let draft = self.here.draft;
        let mut needs = std::mem::take(&mut self.drafts[draft].read_in_topics);
        let mut settled = BTreeSet::new();
        while let Some((topic, name, site)) = needs.pop() {
            if !settled.insert((topic, name.clone())) {
                continue;
            }
            let mut missing = false;
            for jump in &self.drafts[draft].jumps {
                if jump.to != topic || jump.visible.contains(&name) {
                    continue;
                }
                match jump.from {
                    Some(from) => needs.push((from, name.clone(), site.clone())),
                    None => missing = true,
                }
            }
            if missing {
                self.faults.push(StepFault {
                    rule: "nothing kept",
                    site,
                    expected: format!("something leads here with nothing kept as {name}"),
                    lacking: false,
                });
            }
        }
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
        for heading in &lowered {
            self.check_lines(heading);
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
                for at in 0..self.drafts[index].kept.len() {
                    let draft = &self.drafts[index];
                    let written = &draft.kept[at];
                    let found = match &written.from {
                        WrittenFrom::Expr(expr) => self.type_of(expr, index, &types),
                        WrittenFrom::Topic { draft } => types.local(*draft, &written.name),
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
                                "{} is kept as {} elsewhere, and as {} here",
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
            for (at, written) in draft.kept.iter().enumerate() {
                if types.seen.contains(&(index, at)) {
                    continue;
                }
                let expected = match written.from {
                    WrittenFrom::Expr(_) => format!("nothing tells what {} is", written.name),
                    WrittenFrom::Topic { .. } => format!("the topic keeps no {}", written.name),
                };
                self.faults.push(StepFault {
                    rule: "nothing kept",
                    site: written.site.clone(),
                    expected,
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
                _ => Some(ValueType::Number),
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
            Expr::Int(_) | Expr::Round { .. } => Some(ValueType::Integer),
            Expr::Num(_) | Expr::Divide { .. } => Some(ValueType::Number),
            Expr::Text(_) | Expr::Join { .. } => Some(ValueType::Text),
            Expr::Local { local } => types.local(index, local),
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
                Some(Given::Value { variable, .. }) => Some(match variable.ty {
                    VariableType::Integer => ValueType::Integer,
                    VariableType::Number => ValueType::Number,
                    VariableType::Boolean | VariableType::Condition => ValueType::Boolean,
                    VariableType::Place => ValueType::Point,
                    VariableType::LocalPlayer => ValueType::Actor,
                    VariableType::GlobalPlayer => ValueType::GlobalPlayer,
                    VariableType::Text
                    | VariableType::Name
                    | VariableType::Row
                    | VariableType::Audio => ValueType::Text,
                }),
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
        let names = final_names(&nodes);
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
                    for name in &keeps {
                        if ends_without(&callee, name) {
                            self.faults.push(StepFault {
                                rule: "nothing kept",
                                site: site.clone(),
                                expected: format!("the topic doesn't always keep {name}"),
                                lacking: false,
                            });
                        }
                    }
                    Node::RunTopic(RunTopic {
                        callee,
                        hands,
                        keeps,
                        next,
                    })
                }
            };
            if let Some(called) = node.called
                && called != names[at]
            {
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
        for name in &scope.for_good {
            if let Some(ty) = types.state.get(&(scope.id, name.clone())) {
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

    /// Refuses a line that another line takes the place of before anyone can have read it.
    fn check_lines(&mut self, heading: &Lowered) {
        for (name, node) in &heading.nodes {
            if let Node::Dialogue(dialogue) = node
                && let Some(next) = dialogue.next.to()
                && speaks(heading, next)
            {
                self.faults.push(StepFault {
                    rule: "gone unread",
                    site: heading.sites[name].clone(),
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

/// What the nodes are called for good: a line by what saves call it, where nothing else is, and
/// everything else by where its step stands.
fn final_names(nodes: &[DraftNode]) -> Vec<String> {
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    // A step's own nodes are made from the last to the first.
    order.sort_by(|a, b| nodes[*a].path.cmp(&nodes[*b].path).then(b.cmp(a)));
    let mut names = vec![String::new(); nodes.len()];
    let mut taken = BTreeSet::new();
    for (place, index) in order.into_iter().enumerate() {
        names[index] = match &nodes[index].called {
            Some(called) if taken.insert(called.to_ascii_lowercase()) => called.clone(),
            _ => format!("_{place:04}"),
        };
    }
    names
}

fn open_of(name: &str) -> Option<OpenList> {
    name.strip_prefix(OPEN)?.parse().ok().map(OpenList)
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

fn arrows_at(body: &mut DraftBody, at: usize, to: Option<&str>) {
    if let Some(arrow) = arrows(body).into_iter().nth(at) {
        arrow.point(to);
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
        if let Node::RunTopic(run) = node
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

/// Whether a flow can come to the end of the topic `callee` with nothing kept as `name`.
fn ends_without(callee: &Lowered, name: &str) -> bool {
    let mut passed = BTreeSet::new();
    let mut coming: Vec<(&str, bool)> = callee
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node, Node::On { .. }))
        .map(|(entry, _)| (entry.as_str(), false))
        .collect();
    while let Some((at, counted)) = coming.pop() {
        if !passed.insert((at, counted)) {
            continue;
        }
        let failures: &[&str] = match &callee.nodes[at] {
            Node::Set { values, .. }
                if values
                    .iter()
                    .any(|value| value.target == Target::Local(name.to_owned())) =>
            {
                continue;
            }
            Node::RunTopic(run) if run.keeps.iter().any(|kept| kept == name) => continue,
            Node::End { of } => {
                if *of == EndOf::List && !counted {
                    return true;
                }
                continue;
            }
            Node::Repeat { each, then, .. } => {
                coming.extend(each.to().map(|each| (each, true)));
                match then.to() {
                    Some(then) => coming.push((then, counted)),
                    None if !counted => return true,
                    None => {}
                }
                continue;
            }
            Node::Effect(effect) => effect.fails(),
            _ => &[],
        };
        for (exit, arrow) in callee.nodes[at].exits() {
            let fails = matches!(exit, super::Exit::Named(name) if failures.contains(&name) || name == "left");
            match arrow.to() {
                Some(to) => coming.push((to, counted)),
                None if !counted && !fails => return true,
                None => {}
            }
        }
    }
    false
}
