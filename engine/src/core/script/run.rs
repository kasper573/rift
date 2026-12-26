use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bevy_ecs::entity_disabling::Disabled;
use bevy_ecs::prelude::*;
use bevy_platform::collections::HashMap;
use bevy_platform::collections::hash_map::Entry;
use bevy_time::Time;
use rayon::prelude::*;
use slotmap::{SlotMap, new_key_type};
use smallvec::{SmallVec, smallvec};

use super::compile::{EffectStep, Procedure, Slot, StateKey, Step, StepIndex};
use super::dialogue::{ChoiceOffer, DialogueView};
use super::may_do::MayDo;
use super::value::Value;
use super::vocabulary::Vocabulary;
use super::{EventKind, RunnerKind, ScriptEvent};
use crate::core::math::Rng;
use crate::core::par;
use crate::core::tick::Planner;
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::Seconds;

/// Flows that keep waking one another stop for the tick here, so they cannot hold the server.
const MAX_ROUNDS_PER_TICK: u32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Entity(RunnerKind, Entity),
    Row(RunnerKind, u32),
}

impl Owner {
    pub fn kind(self) -> RunnerKind {
        match self {
            Owner::Entity(kind, _) | Owner::Row(kind, _) => kind,
        }
    }

    pub fn entity(self) -> Option<Entity> {
        match self {
            Owner::Entity(_, entity) => Some(entity),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlowKey {
    pub owner: Owner,
    pub flow: FlowId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FlowId(u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pause {
    Wait { until: Duration },
    NextTick { tick: u64 },
    Step { tick: u64 },
    Dialogue,
    Effect { keeps_box: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Output(&'static str),
    /// An output, with what the effect hands on as it is taken.
    Told(&'static str, Value),
    Pick(usize),
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxEnding {
    Ended,
    Left,
    Gone,
}

pub type Locals = SmallVec<[Value; 2]>;

#[derive(Clone)]
pub struct FlowCx {
    pub owner: Option<Entity>,
    pub subject: Option<Entity>,
    pub locals: Locals,
    pub state: Vec<Value>,
    pub event: Vec<Value>,
    /// What the answer the flow last went on by told.
    pub told: Option<Value>,
    /// The kind of event the flow answers, through whatever scripts it has called since.
    pub answers: Option<EventKind>,
    /// How long before the tick it runs on the flow's own moment was. A flow goes on from the end
    /// of the wait it sat out, or from the moment of what it waited for, and both fall between
    /// two ticks. An effect that takes time and is over within the tick moves it on.
    pub late: Seconds,
    /// The flow's own dice, forked from the world's when it started, so its rolls read nothing but
    /// the flow. A reading of the world outside a flow has none to roll.
    pub(super) dice: RefCell<Rng>,
}

impl FlowCx {
    /// A reading of the world with nobody as its subject.
    pub fn nobody() -> FlowCx {
        FlowCx {
            owner: None,
            subject: None,
            locals: Locals::new(),
            state: Vec::new(),
            event: Vec::new(),
            told: None,
            answers: None,
            late: Seconds(0.0),
            dice: RefCell::new(Rng::new(0)),
        }
    }

    pub fn standalone(subject: Entity) -> FlowCx {
        FlowCx {
            subject: Some(subject),
            ..FlowCx::nobody()
        }
    }

    /// A reading of the world for the thing `owner`, on nothing that happened.
    pub fn owned(owner: Entity) -> FlowCx {
        FlowCx {
            owner: Some(owner),
            ..FlowCx::nobody()
        }
    }

    /// A reading of the world for `subject` on something that happened, with the fields `event`
    /// tells of it: what a test held apart from any flow is judged in.
    pub fn happening(subject: Entity, event: Vec<Value>) -> FlowCx {
        FlowCx {
            event,
            ..FlowCx::standalone(subject)
        }
    }

    /// The moment the flow acts at, by the world's clock. What a flow shows is stamped with it,
    /// so the steps of one flow are seen as far apart as its script sets them, whichever ticks
    /// ran them.
    pub fn moment(&self, world: &World) -> UnixMillis {
        world.resource::<WallClock>().now.before(self.late)
    }

    pub fn event_field(&self, index: usize) -> Value {
        self.event[index].clone()
    }
}

/// Answers a flow with what it waited for, which came at `moment` by the world's clock: the flow
/// goes on from that moment, not from the tick that noticed it.
pub fn answer_at(world: &mut World, key: FlowKey, answer: Answer, moment: UnixMillis) {
    let late = world.resource::<WallClock>().now.since(moment);
    let at = world
        .resource::<Time>()
        .elapsed()
        .saturating_sub(Duration::from_secs_f32(late.0));
    world.resource_mut::<Instances>().ops.push_back(Op::Answer {
        key,
        answer,
        at: Some(at),
    });
}

type Accept = Box<dyn Fn(&ScriptEvent) -> bool + Send + Sync>;

enum Op {
    Spawn {
        owner: Owner,
        procedures: Vec<Arc<Procedure>>,
    },
    Remove {
        owner: Owner,
    },
    Raise {
        owner: Owner,
        kind: EventKind,
        subject: Option<Entity>,
        event: Vec<Value>,
        accept: Accept,
    },
    Answer {
        key: FlowKey,
        answer: Answer,
        at: Option<Duration>,
    },
    BoxClosed {
        key: FlowKey,
    },
    End {
        owner: Owner,
        kind: EventKind,
        subject: Entity,
    },
    Cut {
        owner: Owner,
        subject: Entity,
        output: &'static str,
    },
}

#[derive(Resource)]
pub struct Instances {
    instances: HashMap<Owner, Instance>,
    answering: HashMap<EventKind, Vec<Owner>>,
    ops: VecDeque<Op>,
    queue: VecDeque<Queued>,
    flows: SlotMap<FlowSlot, Option<Box<Flow>>>,
    by_id: HashMap<FlowId, FlowSlot>,
    next_flow: FlowId,
    tick: u64,
}

new_key_type! {
    struct FlowSlot;
}

impl Default for Instances {
    fn default() -> Self {
        Instances {
            instances: HashMap::new(),
            answering: HashMap::new(),
            ops: VecDeque::new(),
            queue: VecDeque::new(),
            flows: SlotMap::with_key(),
            by_id: HashMap::new(),
            next_flow: FlowId(1),
            tick: 0,
        }
    }
}

enum Queued {
    Start {
        owner: Owner,
        cause: Cause,
        event: Vec<Value>,
    },
    Resume {
        key: FlowKey,
        answer: Answer,
        /// The moment the answer came by the tick's clock, when it came between two ticks.
        at: Option<Duration>,
    },
}

struct Instance {
    procedures: Vec<Arc<Procedure>>,
    may_do: MayDo,
    state: OwnerState,
    under_way: HashMap<Cause, UnderWay>,
}

/// What tells an owner's flows apart: the event each answers, and who it is about. An owner has
/// at most one flow for each, so that however often an event is raised, what it keeps going is
/// bounded by the events its owner answers and the people they are about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Cause {
    procedure: usize,
    entry: StepIndex,
    subject: Option<Entity>,
}

enum UnderWay {
    Queued,
    Live(FlowSlot),
}

impl Instance {
    fn live(&self) -> impl Iterator<Item = FlowSlot> {
        self.under_way
            .values()
            .filter_map(|under_way| match under_way {
                UnderWay::Live(slot) => Some(*slot),
                UnderWay::Queued => None,
            })
    }
}

/// What an owner remembers between the flows of its procedures.
type OwnerState = HashMap<StateKey, Vec<Value>>;

struct Flow {
    owner: Owner,
    id: FlowId,
    cause: Cause,
    event: Vec<Value>,
    told: Option<Value>,
    answers: Option<EventKind>,
    frames: SmallVec<[Frame; 1]>,
    pause: Option<Pause>,
    box_open: bool,
    /// Picked to run in the batch under way.
    running: bool,
    dice: Rng,
    /// How long before the tick it runs on the flow's own moment was.
    late: Duration,
}

struct Frame {
    procedure: Arc<Procedure>,
    node: Option<StepIndex>,
    locals: Locals,
    /// The repeats it is in a round of, each with the rounds left after that.
    rounds: Vec<(StepIndex, u32)>,
    /// The locals that become the caller's as the frame is left.
    keeps: Vec<(usize, usize)>,
    return_to: Option<StepIndex>,
}

impl Frame {
    /// Holds it to be in a round of the repeat at `node` with `left` after that, or in none.
    fn count(&mut self, node: StepIndex, left: Option<u32>) {
        self.rounds.retain(|(repeat, _)| *repeat != node);
        self.rounds.extend(left.map(|left| (node, left)));
    }

    /// Goes on to `node`, out of every repeat whose round doesn't go by it.
    fn go_to(&mut self, node: Option<StepIndex>) {
        self.node = node;
        let Some(node) = node else {
            return;
        };
        let procedure = &self.procedure;
        self.rounds
            .retain(|(repeat, _)| match procedure.step(*repeat) {
                Step::Repeat { round, .. } => *repeat == node || round.binary_search(&node).is_ok(),
                _ => false,
            });
    }
}

impl Instances {
    pub fn spawn_owner(&mut self, owner: Owner, procedures: Vec<Arc<Procedure>>) {
        self.ops.push_back(Op::Spawn { owner, procedures });
    }

    pub fn remove_owner(&mut self, owner: Owner) {
        self.ops.push_back(Op::Remove { owner });
    }

    pub fn raise(
        &mut self,
        owner: Owner,
        kind: EventKind,
        subject: Option<Entity>,
        event: Vec<Value>,
        accept: impl Fn(&ScriptEvent) -> bool + Send + Sync + 'static,
    ) {
        self.ops.push_back(Op::Raise {
            owner,
            kind,
            subject,
            event,
            accept: Box::new(accept),
        });
    }

    pub fn answer(&mut self, key: FlowKey, answer: Answer) {
        self.ops.push_back(Op::Answer {
            key,
            answer,
            at: None,
        });
    }

    pub fn box_closed(&mut self, key: FlowKey) {
        self.ops.push_back(Op::BoxClosed { key });
    }

    /// Ends what `owner` has under way about `subject` since an event of `kind`, waiting or about to
    /// start, where it is.
    pub fn end(&mut self, owner: Owner, kind: EventKind, subject: Entity) {
        self.ops.push_back(Op::End {
            owner,
            kind,
            subject,
        });
    }

    /// Cuts short what `owner` has under way about `subject`: a flow waiting on an effect goes on
    /// along that effect's `output` where it has one, and every other flow, waiting or about to
    /// start, ends where it is.
    pub fn cut(&mut self, owner: Owner, subject: Entity, output: &'static str) {
        self.ops.push_back(Op::Cut {
            owner,
            subject,
            output,
        });
    }

    /// Every owner of a kind with something under way about `subject`: a flow live, or one
    /// about to start.
    pub fn owners_about(&self, kind: RunnerKind, subject: Entity) -> Vec<Owner> {
        let live = self
            .flows
            .values()
            .flatten()
            .filter(|flow| flow.cause.subject == Some(subject))
            .map(|flow| flow.owner);
        let raised = self.ops.iter().filter_map(|op| match op {
            Op::Raise {
                owner,
                subject: about,
                ..
            } if *about == Some(subject) => Some(*owner),
            _ => None,
        });
        let queued = self.queue.iter().filter_map(|queued| match queued {
            Queued::Start { owner, cause, .. } if cause.subject == Some(subject) => Some(*owner),
            _ => None,
        });
        let mut owners: Vec<Owner> = live
            .chain(raised)
            .chain(queued)
            .filter(|owner| owner.kind() == kind)
            .collect();
        owners.sort_unstable_by_key(|owner| match owner {
            Owner::Row(_, row) => (0, u64::from(*row)),
            Owner::Entity(_, entity) => (1, entity.to_bits()),
        });
        owners.dedup();
        owners
    }

    pub fn may_do(&self, owner: Owner) -> Option<&MayDo> {
        self.instances.get(&owner).map(|instance| &instance.may_do)
    }

    pub fn owners_answering(&self, kind: EventKind) -> &[Owner] {
        self.answering.get(&kind).map_or(&[], Vec::as_slice)
    }

    pub fn answers(&self, owner: Owner, kind: EventKind) -> bool {
        self.instances
            .get(&owner)
            .is_some_and(|instance| instance.may_do.answers(kind))
    }

    pub fn entries(&self, owner: Owner, kind: EventKind) -> impl Iterator<Item = &ScriptEvent> {
        self.instances
            .get(&owner)
            .into_iter()
            .flat_map(|instance| instance.procedures.iter())
            .flat_map(move |procedure| {
                procedure
                    .entries
                    .iter()
                    .filter(move |(_, event)| event.kind() == kind)
                    .map(|(_, event)| event)
            })
    }

    pub fn next_dialogue(
        &self,
        world: &World,
        owner: Owner,
        kind: EventKind,
        subject: Entity,
    ) -> Vec<(String, String)> {
        let Some(instance) = self.instances.get(&owner) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for procedure in &instance.procedures {
            for (entry, _) in procedure.entry(kind) {
                let cx = fresh_cx(instance, procedure, owner.entity(), Some(subject));
                peek_dialogues(world, instance, procedure, entry, cx, &mut found);
            }
        }
        found
    }

    /// Whether the flow `key` names has not yet run to its end.
    pub fn runs(&self, key: FlowKey) -> bool {
        self.by_id.contains_key(&key.flow)
    }

    pub fn pause_of(&self, key: FlowKey) -> Option<Pause> {
        self.flow(key).and_then(|flow| flow.pause)
    }

    pub fn live_flows(&self, owner: Owner) -> usize {
        self.instances
            .get(&owner)
            .map_or(0, |instance| instance.live().count())
    }

    fn state(&self, owner: Owner) -> Option<&OwnerState> {
        self.instances.get(&owner).map(|instance| &instance.state)
    }

    fn flow(&self, key: FlowKey) -> Option<&Flow> {
        let slot = *self.by_id.get(&key.flow)?;
        self.flows.get(slot)?.as_deref()
    }

    fn flow_mut(&mut self, key: FlowKey) -> Option<&mut Flow> {
        let slot = *self.by_id.get(&key.flow)?;
        self.flows.get_mut(slot)?.as_deref_mut()
    }

    fn set_state(&mut self, owner: Owner, kept_by: StateKey, state: Vec<Value>) {
        if let Some(instance) = self.instances.get_mut(&owner)
            && instance.state.get(&kept_by) != Some(&state)
        {
            instance.state.insert(kept_by, state);
        }
    }

    fn start_flow(&mut self, owner: Owner, cause: Cause, event: Vec<Value>, dice: Rng) -> bool {
        let Some(instance) = self.instances.get_mut(&owner) else {
            return false;
        };
        let id = self.next_flow;
        self.next_flow = FlowId(id.0 + 1);
        let entry = cause.entry;
        let root = instance.procedures[cause.procedure].clone();
        let locals = fresh_locals(&root);
        let event = padded(event, &root, entry);
        let answers = root
            .entries
            .iter()
            .find(|(node, _)| *node == entry)
            .map(|(_, event)| event.kind());
        let flow = Flow {
            owner,
            id,
            cause,
            event,
            told: None,
            answers,
            frames: smallvec![Frame {
                procedure: root,
                node: Some(entry),
                locals,
                rounds: Vec::new(),
                keeps: Vec::new(),
                return_to: None,
            }],
            pause: None,
            box_open: false,
            running: true,
            dice,
            late: Duration::ZERO,
        };
        let slot = self.flows.insert(Some(Box::new(flow)));
        self.by_id.insert(id, slot);
        instance.under_way.insert(cause, UnderWay::Live(slot));
        true
    }

    fn drop_flow(&mut self, key: FlowKey) {
        let Some(slot) = self.by_id.remove(&key.flow) else {
            return;
        };
        let flow = self.flows.remove(slot).flatten();
        if let Some(flow) = flow
            && let Some(instance) = self.instances.get_mut(&key.owner)
        {
            instance.under_way.remove(&flow.cause);
        }
    }

    /// The live flows of `owner` that `meant` picks, the first started first.
    fn live_of(&self, owner: Owner, meant: impl Fn(&Flow) -> bool) -> Vec<FlowId> {
        let mut found: Vec<FlowId> = self
            .instances
            .get(&owner)
            .into_iter()
            .flat_map(Instance::live)
            .filter_map(|slot| self.flows.get(slot)?.as_deref())
            .filter(|flow| meant(flow))
            .map(|flow| flow.id)
            .collect();
        found.sort_unstable();
        found
    }

    /// Takes back the flows of `owner` about to start that `meant` picks.
    fn unqueue(&mut self, owner: Owner, meant: impl Fn(&Cause) -> bool) {
        self.queue.retain(|queued| match queued {
            Queued::Start {
                owner: starts,
                cause,
                ..
            } => !(*starts == owner && meant(cause)),
            Queued::Resume { .. } => true,
        });
        if let Some(instance) = self.instances.get_mut(&owner) {
            instance
                .under_way
                .retain(|cause, under_way| matches!(under_way, UnderWay::Live(_)) || !meant(cause));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceState {
    Open,
    Locked,
    Gone,
}

pub fn choice_state(world: &mut World, key: FlowKey, choice: usize) -> ChoiceState {
    match choice_open(&*world, key, choice) {
        Some(true) => ChoiceState::Open,
        Some(false) => ChoiceState::Locked,
        None => ChoiceState::Gone,
    }
}

fn choice_open(world: &World, key: FlowKey, choice: usize) -> Option<bool> {
    let instances = world.resource::<Instances>();
    let flow = instances.flow(key)?;
    if flow.pause != Some(Pause::Dialogue) {
        return None;
    }
    let top = flow.frames.last()?;
    let Step::Dialogue { requires, .. } = top.procedure.step(top.node?) else {
        return None;
    };
    let cx = cx_clone(key, flow, instances.state(key.owner));
    requires.get(choice).map(|requires| {
        requires
            .as_ref()
            .is_none_or(|requires| requires(world, &cx).truthy())
    })
}

/// Runs the flows due each tick: every one that wakes reads ahead on every core, through the
/// steps that only read the world as the tick found it; then each finishes in turn, by flow, its
/// steps that write the world applied and read on from; then whatever those writes start or
/// resume runs on, round by round, until nothing is left to run.
pub struct FlowRunner {
    flows: SlotMap<FlowSlot, Option<Box<Flow>>>,
    reads: Vec<Read>,
    clock: Option<TickClock>,
    last: Duration,
    steering: Steering,
}

impl Default for FlowRunner {
    fn default() -> FlowRunner {
        FlowRunner {
            flows: SlotMap::with_key(),
            reads: Vec::new(),
            clock: None,
            last: Duration::ZERO,
            steering: Steering::default(),
        }
    }
}

impl Planner for FlowRunner {
    fn prepare(&mut self, world: &mut World) {
        self.clock = None;
        let Some(mut instances) = world.get_resource_mut::<Instances>() else {
            return;
        };
        instances.tick += 1;
        let tick = instances.tick;
        self.flows = std::mem::take(&mut instances.flows);
        let now = world.resource::<Time>().elapsed();
        self.clock = Some(TickClock {
            tick,
            now,
            last: self.last,
        });
        self.last = now;
        self.steering = Steering::of(world);
    }

    fn plan(&mut self, world: &World) {
        self.reads.clear();
        let Some(clock) = self.clock else {
            return;
        };
        wake_due(world, &mut self.flows, clock);
        let owners = &world.resource::<Instances>().instances;
        self.reads = read_batch(world, owners, &mut self.flows, clock, self.steering);
    }

    fn apply(&mut self, world: &mut World) {
        let Some(clock) = self.clock.take() else {
            return;
        };
        std::mem::swap(
            &mut world.resource_mut::<Instances>().flows,
            &mut self.flows,
        );
        finish_reads(world, std::mem::take(&mut self.reads), clock, self.steering);
        let mut rounds = 0;
        loop {
            apply_ops(world);
            if !pick_queued(world) {
                break;
            }
            run_batch(world, clock);
            rounds += 1;
            if rounds > MAX_ROUNDS_PER_TICK {
                bevy::log::warn!("flows kept waking one another; stopped for this tick");
                break;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct TickClock {
    tick: u64,
    now: Duration,
    /// When the tick before this one ran.
    last: Duration,
}

/// Readies every flow whose wait is over: at the step after its wait, or back at the step it
/// stepped to. A disabled owner is asleep: its flows wait, due, until it wakes. An owner that
/// has left the world runs no more of them: they wait for its instance to be closed.
fn wake_due(world: &World, flows: &mut SlotMap<FlowSlot, Option<Box<Flow>>>, clock: TickClock) {
    for flow in flows.values_mut().flatten() {
        let due = match flow.pause {
            Some(Pause::Wait { until }) => until <= clock.now,
            Some(Pause::NextTick { tick }) | Some(Pause::Step { tick }) => tick <= clock.tick,
            _ => false,
        };
        if !due {
            continue;
        }
        let asleep_or_gone = flow.owner.entity().is_some_and(|owner| {
            world
                .get_entity(owner)
                .map_or(true, |owner| owner.contains::<Disabled>())
        });
        if asleep_or_gone {
            continue;
        }
        let Some(top) = flow.frames.last_mut() else {
            continue;
        };
        let Some(node) = top.node else {
            continue;
        };
        match (top.procedure.step(node), flow.pause) {
            (Step::Wait { next, .. }, Some(Pause::Wait { .. } | Pause::NextTick { .. })) => {
                let next = *next;
                top.go_to(next);
            }
            (_, Some(Pause::Step { .. })) => {}
            _ => continue,
        }
        // A wait that an owner slept through ended long ago; the flow goes on no earlier than
        // the tick before, when it would have woken.
        flow.late = match flow.pause {
            Some(Pause::Wait { until }) => clock.now.saturating_sub(until.max(clock.last)),
            _ => Duration::ZERO,
        };
        flow.pause = None;
        flow.running = true;
    }
}

/// Readies every flow queued to run: the ones starting, and the ones resumed by the answer they
/// waited for. Tells whether any is.
fn pick_queued(world: &mut World) -> bool {
    let mut any = false;
    while let Some(queued) = world.resource_mut::<Instances>().queue.pop_front() {
        match queued {
            Queued::Start {
                owner,
                cause,
                event,
            } => {
                let dice = world.resource_mut::<Rng>().fork();
                any |= world
                    .resource_mut::<Instances>()
                    .start_flow(owner, cause, event, dice);
            }
            Queued::Resume { key, answer, at } => any |= resume(world, key, answer, at),
        }
    }
    any
}

/// Runs the flows picked: first every one reads ahead on every core, through the steps that
/// only read the world; then each finishes in turn, by flow, its steps that write the world
/// applied and read on from. What a flow reads before its first write is the world as the
/// batch found it.
fn run_batch(world: &mut World, clock: TickClock) {
    let steering = Steering::of(world);
    let mut flows = std::mem::take(&mut world.resource_mut::<Instances>().flows);
    let reads = read_batch(
        world,
        &world.resource::<Instances>().instances,
        &mut flows,
        clock,
        steering,
    );
    world.resource_mut::<Instances>().flows = flows;
    finish_reads(world, reads, clock, steering);
}

/// Every running flow read ahead on every core, through the steps that only read the world.
fn read_batch(
    world: &World,
    owners: &HashMap<Owner, Instance>,
    flows: &mut SlotMap<FlowSlot, Option<Box<Flow>>>,
    clock: TickClock,
    steering: Steering,
) -> Vec<Read> {
    let running: Vec<(FlowSlot, &mut Flow)> = flows
        .iter_mut()
        .filter_map(|(slot, flow)| Some((slot, &mut **flow.as_mut()?)))
        .filter(|(_, flow)| flow.running)
        .collect();
    let read = |(slot, flow): (FlowSlot, &mut Flow)| {
        let key = FlowKey {
            owner: flow.owner,
            flow: flow.id,
        };
        let mut trace = Vec::new();
        let stopped = read_ahead(world, owners, key, flow, clock, steering, &mut trace);
        Read {
            slot,
            key,
            stopped,
            trace,
        }
    };
    let mut reads: Vec<Read> = if par::few(running.len()) {
        running.into_iter().map(read).collect()
    } else {
        let grain = par::grain(world, running.len());
        running
            .into_par_iter()
            .with_min_len(grain)
            .map(read)
            .collect()
    };
    reads.sort_unstable_by_key(|read| read.key.flow);
    reads
}

/// Finishes every flow read ahead, in turn, by flow.
fn finish_reads(world: &mut World, reads: Vec<Read>, clock: TickClock, steering: Steering) {
    for read in reads {
        if steering.tracing
            && let Some(mut traced) = world.get_resource_mut::<FlowTrace>()
        {
            traced.steps.extend(read.trace);
        }
        finish(world, read.slot, read.key, read.stopped, clock, steering);
    }
}

/// How far a flow read ahead.
struct Read {
    slot: FlowSlot,
    key: FlowKey,
    stopped: Stopped,
    trace: Vec<TraceStep>,
}

/// Where a flow's reading ahead stopped.
#[derive(Clone, Copy)]
enum Stopped {
    /// At a step that writes the world: a roll of the dice, a dialogue shown, an effect, a
    /// state set.
    Write,
    /// Paused at its node, `Flow::pause` saying for what, and the flow's dialogue box left
    /// open or to close for its subject.
    Paused {
        close: Option<Entity>,
    },
    Ended,
}

/// How the tools steer a run, as of its start.
#[derive(Clone, Copy, Default)]
struct Steering {
    step: bool,
    tracing: bool,
}

impl Steering {
    fn of(world: &World) -> Steering {
        Steering {
            step: world
                .get_resource::<FlowSteering>()
                .is_some_and(|steering| steering.step),
            tracing: world.contains_resource::<FlowTrace>(),
        }
    }
}

/// Runs the flow on from its node through every step that only reads the world, until it
/// pauses, ends, or stands at a step that writes.
fn read_ahead(
    world: &World,
    owners: &HashMap<Owner, Instance>,
    key: FlowKey,
    flow: &mut Flow,
    clock: TickClock,
    steering: Steering,
    trace: &mut Vec<TraceStep>,
) -> Stopped {
    let state = owners.get(&key.owner).map(|instance| &instance.state);
    let mut cx: Option<FlowCx> = None;
    loop {
        if flow
            .frames
            .last()
            .expect("a flow holds a frame while it runs")
            .node
            .is_none()
        {
            if let Some(cx) = cx.take() {
                cx_back(flow, cx);
            }
            if !leave_frame(flow) {
                return Stopped::Ended;
            }
            continue;
        }
        let cx_now = cx.get_or_insert_with(|| cx_of(key, flow, state));
        let top = flow.frames.last().expect("the frame the context came from");
        let node = top.node.expect("checked above");
        let procedure: &Procedure = &top.procedure;
        let mut counted = None;
        let outcome = match procedure.step(node) {
            Step::Dialogue { .. } => None,
            Step::Random { weights, outputs } => {
                let steered = world
                    .get_resource::<FlowSteering>()
                    .and_then(|steering| steering.random.get(procedure.name(node)))
                    .copied()
                    .filter(|picked| *picked < outputs.len());
                let picked =
                    steered.unwrap_or_else(|| roll(&mut cx_now.dice.borrow_mut(), weights));
                Some(StepOutcome::Next(outputs[picked]))
            }
            Step::Effect {
                look: Some(look),
                outputs,
                ..
            } => look(world, key, cx_now).map(|answer| match answer {
                EffectStep::Done => done(outputs),
                EffectStep::Output(name) => answered_known(outputs, name),
                EffectStep::Pause => unreachable!("an effect that has nothing to do goes on"),
            }),
            Step::Effect { look: None, .. } => None,
            Step::Set { values, .. }
                if values
                    .iter()
                    .any(|(slot, _)| matches!(slot, Slot::State(_))) =>
            {
                None
            }
            Step::On { next } | Step::Held { next } => Some(StepOutcome::Next(*next)),
            Step::If { test, yes, no } => {
                Some(StepOutcome::Next(if test(world, cx_now).truthy() {
                    *yes
                } else {
                    *no
                }))
            }
            Step::Repeat {
                times,
                at_most,
                each,
                then,
                ..
            } => {
                let known = top.rounds.iter().find(|(repeat, _)| *repeat == node);
                let left = match known {
                    Some((_, left)) => *left,
                    None => times(world, cx_now).as_int().clamp(0, i64::from(*at_most)) as u32,
                };
                counted = Some(left.checked_sub(1));
                Some(StepOutcome::Next(if left == 0 { *then } else { *each }))
            }
            Step::Wait {
                seconds, at_most, ..
            } => {
                let seconds = seconds(world, cx_now).as_num().min(f64::from(at_most.0));
                Some(StepOutcome::Pause(if seconds <= 0.0 {
                    Pause::NextTick {
                        tick: clock.tick + 1,
                    }
                } else {
                    Pause::Wait {
                        until: clock.now.saturating_sub(flow.late)
                            + Duration::from_secs_f64(seconds),
                    }
                }))
            }
            Step::Set { values, next } => {
                for (slot, to) in values {
                    let value = to(world, cx_now);
                    match slot {
                        Slot::Local(index) => cx_now.locals[*index] = value,
                        Slot::State(_) => {}
                    }
                }
                Some(StepOutcome::Next(*next))
            }
            Step::RunPart {
                callee,
                entry,
                hands,
                keeps,
                next,
            } => {
                let mut locals = fresh_locals(callee);
                for (slot, value) in hands {
                    locals[*slot] = value(world, cx_now);
                }
                Some(StepOutcome::Run(Box::new(Frame {
                    procedure: callee.clone(),
                    node: Some(*entry),
                    locals,
                    rounds: Vec::new(),
                    keeps: keeps.clone(),
                    return_to: *next,
                })))
            }
            Step::Settled { .. } => Some(StepOutcome::Return),
        };
        let Some(outcome) = outcome else {
            if let Some(cx) = cx.take() {
                cx_back(flow, cx);
            }
            return Stopped::Write;
        };
        if steering.tracing {
            trace.push(TraceStep {
                key,
                procedure: procedure.label.clone(),
                node: procedure.name(node).to_owned(),
            });
        }
        let frame = flow.frames.last_mut().expect("the frame read");
        if let Some(left) = counted {
            frame.count(node, left);
        }
        match outcome {
            StepOutcome::Next(next) => {
                frame.go_to(next);
                if steering.step && next.is_some() {
                    if let Some(cx) = cx.take() {
                        cx_back(flow, cx);
                    }
                    return pause_at(
                        flow,
                        Pause::Step {
                            tick: clock.tick + 1,
                        },
                    );
                }
            }
            StepOutcome::Pause(pause) => {
                if let Some(cx) = cx.take() {
                    cx_back(flow, cx);
                }
                return pause_at(flow, pause);
            }
            StepOutcome::Run(part) => {
                if let Some(cx) = cx.take() {
                    cx_back(flow, cx);
                }
                flow.frames.push(*part);
            }
            StepOutcome::Stop => {
                if let Some(cx) = cx.take() {
                    cx_back(flow, cx);
                }
                return Stopped::Ended;
            }
            StepOutcome::Return => {
                if let Some(cx) = cx.take() {
                    cx_back(flow, cx);
                }
                let done = flow.frames.pop().expect("the frame read");
                let Some(caller) = flow.frames.last_mut() else {
                    return Stopped::Ended;
                };
                caller.go_to(done.return_to);
            }
        }
    }
}

/// Which of the outputs the dice pick, each as likely as its weight.
fn roll(dice: &mut Rng, weights: &[u32]) -> usize {
    let total: u32 = weights.iter().sum();
    let rolled = dice.rand_range(0..total);
    let mut seen = 0;
    for (index, weight) in weights.iter().enumerate() {
        seen += weight;
        if rolled < seen {
            return index;
        }
    }
    weights.len() - 1
}

/// Where a flow goes on from an effect that is done.
fn done(outputs: &[(&'static str, Option<StepIndex>)]) -> StepOutcome {
    StepOutcome::Next(outputs.first().and_then(|(_, to)| *to))
}

/// Where a flow goes on that an effect answers by its output `name`, where it has one. An answer
/// other than its first, which is the effect done, ends the whole flow where it leads nowhere, and
/// not only the part it stands in: what comes after the part counts on the effect being done.
fn answered(outputs: &[(&'static str, Option<StepIndex>)], name: &str) -> Option<StepOutcome> {
    let index = outputs.iter().position(|(output, _)| *output == name)?;
    Some(match outputs[index].1 {
        None if index > 0 => StepOutcome::Stop,
        to => StepOutcome::Next(to),
    })
}

fn answered_known(outputs: &[(&'static str, Option<StepIndex>)], name: &str) -> StepOutcome {
    answered(outputs, name)
        .unwrap_or_else(|| panic!("an effect answered {name:?}, not one of its outputs"))
}

/// Leaves the frame that ran out of nodes, back to its caller. Tells whether the flow goes on.
fn leave_frame(flow: &mut Flow) -> bool {
    let done = flow.frames.pop().expect("the frame left");
    match flow.frames.last_mut() {
        Some(caller) => {
            for (from, to) in done.keeps {
                let (_, ty) = caller.procedure.locals[to];
                caller.locals[to] = done.locals[from].clone().widened(ty);
            }
            caller.go_to(done.return_to);
            true
        }
        None => false,
    }
}

fn fresh_locals(procedure: &Procedure) -> Locals {
    procedure.locals.iter().map(|(_, ty)| ty.zero()).collect()
}

/// Pauses the flow at its node, telling what for, and closes its dialogue box unless the pause
/// keeps it open.
fn pause_at(flow: &mut Flow, pause: Pause) -> Stopped {
    flow.pause = Some(pause);
    flow.running = false;
    let keeps = matches!(pause, Pause::Dialogue | Pause::Effect { keeps_box: true });
    let close = if flow.box_open && !keeps {
        flow.box_open = false;
        flow.cause.subject
    } else {
        None
    };
    Stopped::Paused { close }
}

/// Finishes a flow's run, from where it read ahead to.
fn finish(
    world: &mut World,
    slot: FlowSlot,
    key: FlowKey,
    stopped: Stopped,
    clock: TickClock,
    steering: Steering,
) {
    let mut stopped = stopped;
    loop {
        match stopped {
            Stopped::Ended => return end_flow(world, key),
            Stopped::Paused { close } => {
                if let Some(subject) = close {
                    (Vocabulary::get().dialogue_host().close)(
                        world,
                        key,
                        subject,
                        BoxEnding::Ended,
                    );
                }
                return;
            }
            Stopped::Write => stopped = write_on(world, slot, key, clock, steering),
        }
    }
}

/// Runs the flow on from the step that writes it stands at, reading ahead between writes, until
/// it pauses or ends. The flow is taken out of its slot while its steps write the world, as a
/// step may reach into the instances.
fn write_on(
    world: &mut World,
    slot: FlowSlot,
    key: FlowKey,
    clock: TickClock,
    steering: Steering,
) -> Stopped {
    let mut flow = world
        .resource_mut::<Instances>()
        .flows
        .get_mut(slot)
        .and_then(Option::take)
        .expect("a flow read ahead stands in its slot");
    let stopped = loop {
        if let Some(pause) = write_step(world, key, &mut flow, clock, steering) {
            break pause_at(&mut flow, pause);
        }
        let mut trace = Vec::new();
        let instances = world.resource::<Instances>();
        let stopped = read_ahead(
            world,
            &instances.instances,
            key,
            &mut flow,
            clock,
            steering,
            &mut trace,
        );
        if steering.tracing
            && let Some(mut traced) = world.get_resource_mut::<FlowTrace>()
        {
            traced.steps.extend(trace);
        }
        if !matches!(stopped, Stopped::Write) {
            break stopped;
        }
    };
    if let Some(kept) = world.resource_mut::<Instances>().flows.get_mut(slot) {
        *kept = Some(flow);
    }
    stopped
}

/// Runs the step the flow stands at, which writes the world: the flow goes on from it, or
/// pauses at it for what this says.
fn write_step(
    world: &mut World,
    key: FlowKey,
    flow: &mut Flow,
    clock: TickClock,
    steering: Steering,
) -> Option<Pause> {
    let kept_by = {
        let procedure = &flow
            .frames
            .last()
            .expect("a flow holds a frame while it runs")
            .procedure;
        (!procedure.state.is_empty()).then_some(procedure.kept_by)
    };
    let held = kept_by.and_then(|_| world.resource::<Instances>().state(key.owner));
    let mut cx = cx_of(key, flow, held);
    let top = flow.frames.last().expect("the frame the context came from");
    let node = top.node.expect("a step that writes is a node");
    let procedure: &Procedure = &top.procedure;
    if steering.tracing
        && let Some(mut trace) = world.get_resource_mut::<FlowTrace>()
    {
        trace.steps.push(TraceStep {
            key,
            procedure: procedure.label.clone(),
            node: procedure.name(node).to_owned(),
        });
    }
    let mut box_opened = false;
    let outcome: StepOutcome = match procedure.step(node) {
        Step::Set { values, next } => {
            for (slot, to) in values {
                let value = to(world, &cx);
                match slot {
                    Slot::Local(index) => cx.locals[*index] = value,
                    Slot::State(index) => cx.state[*index] = value,
                }
            }
            StepOutcome::Next(*next)
        }
        Step::Dialogue {
            node: dialogue,
            values,
            labels,
            requires,
            choices,
            next,
            ..
        } => match cx.subject {
            None => StepOutcome::Next(None),
            Some(subject) => {
                let mut offers = Vec::new();
                for (index, (choice, label)) in dialogue.choices.iter().zip(labels).enumerate() {
                    let met = match &requires[index] {
                        Some(requires) => requires(world, &cx).truthy(),
                        None => true,
                    };
                    if !met && !choice.reveal.iter().any(|kind| kind.shows_while_locked()) {
                        continue;
                    }
                    let mut leads = Vec::new();
                    let mut to = choices[index];
                    while let Some(at) = to {
                        let Step::Effect {
                            def,
                            outputs,
                            pauses,
                            ..
                        } = procedure.step(at)
                        else {
                            break;
                        };
                        leads.push(def);
                        to = if *pauses {
                            None
                        } else {
                            outputs.first().and_then(|(_, to)| *to)
                        };
                    }
                    offers.push(ChoiceOffer {
                        index,
                        label: &choice.label,
                        label_values: label.iter().map(|eval| eval(world, &cx)).collect(),
                        locked: !met,
                        requires: choice.requires.as_ref(),
                        reveal: choice.reveal.as_slice(),
                        warn: choice.warn.as_deref(),
                        leads,
                    });
                }
                let lines = dialogue
                    .lines
                    .iter()
                    .zip(values)
                    .map(|(line, evals)| {
                        (line, evals.iter().map(|eval| eval(world, &cx)).collect())
                    })
                    .collect();
                (Vocabulary::get().dialogue_host().show)(
                    world,
                    key,
                    subject,
                    DialogueView {
                        script: &procedure.identity,
                        camera: procedure.camera,
                        node: procedure.saved_name(node),
                        lines,
                        choices: offers,
                    },
                );
                box_opened = true;
                if dialogue.choices.is_empty() && next.is_some() {
                    StepOutcome::Next(*next)
                } else {
                    StepOutcome::Pause(Pause::Dialogue)
                }
            }
        },
        Step::Effect {
            call,
            outputs,
            keeps_box,
            ..
        } => match call(world, key, &mut cx) {
            EffectStep::Done => done(outputs),
            EffectStep::Output(name) => answered_known(outputs, name),
            EffectStep::Pause => {
                // An effect that pauses in the box may be the first to show it, as an item's
                // quest offer is, and the box it shows closes with the flow as a line's does.
                box_opened |= *keeps_box;
                StepOutcome::Pause(Pause::Effect {
                    keeps_box: *keeps_box,
                })
            }
        },
        _ => unreachable!("reading ahead stops only at a step that writes"),
    };
    let state = cx_back(flow, cx);
    if box_opened {
        flow.box_open = true;
    }
    if let Some(kept_by) = kept_by {
        world
            .resource_mut::<Instances>()
            .set_state(key.owner, kept_by, state);
    }
    match outcome {
        StepOutcome::Next(next) => {
            let frame = flow.frames.last_mut().expect("the frame written");
            frame.go_to(next);
            (steering.step && next.is_some()).then_some(Pause::Step {
                tick: clock.tick + 1,
            })
        }
        StepOutcome::Pause(pause) => Some(pause),
        StepOutcome::Stop => {
            stop(flow);
            None
        }
        StepOutcome::Run(_) | StepOutcome::Return => {
            unreachable!("a step that writes neither runs a part nor ends one")
        }
    }
}

/// Leaves the flow nothing more to do, neither in the part it is in nor in what runs that.
fn stop(flow: &mut Flow) {
    flow.frames.truncate(1);
    if let Some(first) = flow.frames.first_mut() {
        first.node = None;
    }
}

/// The context the flow's top frame runs in: its locals and event taken out of the flow, and a
/// copy of its procedure's state from `state`.
fn cx_of(key: FlowKey, flow: &mut Flow, state: Option<&OwnerState>) -> FlowCx {
    let frame = flow
        .frames
        .last_mut()
        .expect("a flow holds a frame while it runs");
    FlowCx {
        owner: key.owner.entity(),
        subject: flow.cause.subject,
        locals: std::mem::take(&mut frame.locals),
        state: state_of(&frame.procedure, state),
        event: std::mem::take(&mut flow.event),
        told: flow.told.clone(),
        answers: flow.answers,
        late: Seconds(flow.late.as_secs_f32()),
        dice: RefCell::new(flow.dice.clone()),
    }
}

/// Gives the locals and event back to the flow's top frame, where `cx_of` took them from, and
/// the flow's moment and its dice as its steps left them; the state is the caller's to keep.
fn cx_back(flow: &mut Flow, cx: FlowCx) -> Vec<Value> {
    let frame = flow
        .frames
        .last_mut()
        .expect("a flow holds a frame while it runs");
    frame.locals = cx.locals;
    flow.event = cx.event;
    flow.late = Duration::from_secs_f32(cx.late.0.max(0.0));
    flow.dice = cx.dice.into_inner();
    cx.state
}

/// A copy of the context the flow's top frame runs in.
fn cx_clone(key: FlowKey, flow: &Flow, state: Option<&OwnerState>) -> FlowCx {
    let frame = flow
        .frames
        .last()
        .expect("a flow holds a frame while it runs");
    FlowCx {
        owner: key.owner.entity(),
        subject: flow.cause.subject,
        locals: frame.locals.clone(),
        state: state_of(&frame.procedure, state),
        event: flow.event.clone(),
        told: flow.told.clone(),
        answers: flow.answers,
        late: Seconds(flow.late.as_secs_f32()),
        dice: RefCell::new(flow.dice.clone()),
    }
}

/// The procedure's state as the owner holds it, or zeroed when it holds none of this shape.
fn state_of(procedure: &Procedure, state: Option<&OwnerState>) -> Vec<Value> {
    if procedure.state.is_empty() {
        return Vec::new();
    }
    state
        .and_then(|state| state.get(&procedure.kept_by))
        .filter(|held| held.len() == procedure.state.len())
        .cloned()
        .unwrap_or_else(|| procedure.state.iter().map(|(_, ty)| ty.zero()).collect())
}

fn apply_ops(world: &mut World) {
    while let Some(op) = world.resource_mut::<Instances>().ops.pop_front() {
        match op {
            Op::Spawn { owner, procedures } => {
                close_instance(world, owner);
                let may_do = MayDo::owned(procedures.iter().map(|procedure| &procedure.may_do));
                let mut instances = world.resource_mut::<Instances>();
                for kind in &may_do.answers {
                    let owners = instances.answering.entry(*kind).or_default();
                    if !owners.contains(&owner) {
                        owners.push(owner);
                    }
                }
                instances.instances.insert(
                    owner,
                    Instance {
                        procedures,
                        may_do,
                        state: OwnerState::new(),
                        under_way: HashMap::new(),
                    },
                );
            }
            Op::Remove { owner } => close_instance(world, owner),
            Op::Raise {
                owner,
                kind,
                subject,
                event,
                accept,
            } => {
                let mut instances = world.resource_mut::<Instances>();
                let Instances {
                    instances, queue, ..
                } = &mut *instances;
                let Some(Instance {
                    procedures,
                    under_way,
                    ..
                }) = instances.get_mut(&owner)
                else {
                    continue;
                };
                for (index, procedure) in procedures.iter().enumerate() {
                    for (entry, def) in procedure.entry(kind) {
                        if !accept(def) || !procedure.starts_flow(entry) {
                            continue;
                        }
                        let cause = Cause {
                            procedure: index,
                            entry,
                            subject,
                        };
                        if let Entry::Vacant(idle) = under_way.entry(cause) {
                            idle.insert(UnderWay::Queued);
                            queue.push_back(Queued::Start {
                                owner,
                                cause,
                                event: event.clone(),
                            });
                        }
                    }
                }
            }
            Op::Answer { key, answer, at } => {
                world
                    .resource_mut::<Instances>()
                    .queue
                    .push_back(Queued::Resume { key, answer, at });
            }
            Op::BoxClosed { key } => {
                if let Some(flow) = world.resource_mut::<Instances>().flow_mut(key) {
                    flow.box_open = false;
                }
            }
            Op::End {
                owner,
                kind,
                subject,
            } => end(world, owner, kind, subject),
            Op::Cut {
                owner,
                subject,
                output,
            } => cut(world, owner, subject, output),
        }
    }
}

fn close_instance(world: &mut World, owner: Owner) {
    let removed = {
        let mut instances = world.resource_mut::<Instances>();
        instances
            .queue
            .retain(|queued| queued_owner(queued) != owner);
        let removed = instances.instances.remove(&owner);
        if let Some(instance) = &removed {
            for kind in &instance.may_do.answers {
                if let Some(owners) = instances.answering.get_mut(kind) {
                    owners.retain(|known| *known != owner);
                }
            }
        }
        removed
    };
    let closing: Vec<(FlowKey, Entity)> = removed.map_or_else(Vec::new, |instance| {
        let mut instances = world.resource_mut::<Instances>();
        let mut ended: Vec<Box<Flow>> = instance
            .live()
            .filter_map(|slot| instances.flows.remove(slot).flatten())
            .collect();
        ended.sort_unstable_by_key(|flow| flow.id);
        let mut closing = Vec::new();
        for flow in ended {
            instances.by_id.remove(&flow.id);
            if flow.box_open
                && let Some(subject) = flow.cause.subject
            {
                let key = FlowKey {
                    owner,
                    flow: flow.id,
                };
                closing.push((key, subject));
            }
        }
        closing
    });
    for (key, subject) in closing {
        (Vocabulary::get().dialogue_host().close)(world, key, subject, BoxEnding::Gone);
    }
}

fn queued_owner(queued: &Queued) -> Owner {
    match queued {
        Queued::Start { owner, .. } => *owner,
        Queued::Resume { key, .. } => key.owner,
    }
}

/// Resumes a paused flow in its slot with the answer it waited for, and tells whether it goes
/// on: an answer that isn't the one it waits for leaves it as it is.
fn resume(world: &mut World, key: FlowKey, answer: Answer, at: Option<Duration>) -> bool {
    let (answer, told) = match answer {
        Answer::Told(output, told) => (Answer::Output(output), Some(told)),
        answer => (answer, None),
    };
    let now = world.resource::<Time>().elapsed();
    let instances = world.resource::<Instances>();
    let Some(flow) = instances.flow(key) else {
        return false;
    };
    let Some(pause) = flow.pause else {
        return false;
    };
    let Some(top) = flow.frames.last() else {
        return false;
    };
    let Some(node) = top.node else {
        return false;
    };
    let procedure = Arc::clone(&top.procedure);
    if matches!(
        (procedure.step(node), pause, &answer),
        (Step::Dialogue { .. }, Pause::Dialogue, Answer::Left)
    ) {
        walk_away(world, key);
        return false;
    }
    let next = match (procedure.step(node), pause, &answer) {
        (
            Step::Wait { next, .. },
            Pause::Wait { .. } | Pause::NextTick { .. },
            Answer::Output(_),
        ) => Some(StepOutcome::Next(*next)),
        (
            Step::Dialogue {
                requires, choices, ..
            },
            Pause::Dialogue,
            Answer::Pick(choice),
        ) => match choices.get(*choice).copied() {
            Some(to) => match requires.get(*choice) {
                Some(Some(requires)) => {
                    let cx = cx_clone(key, flow, instances.state(key.owner));
                    let met = requires(world, &cx).truthy();
                    met.then_some(StepOutcome::Next(to))
                }
                _ => Some(StepOutcome::Next(to)),
            },
            None => None,
        },
        (Step::Effect { outputs, .. }, Pause::Effect { .. }, Answer::Output(name)) => {
            answered(outputs, name)
        }
        (_, Pause::Step { .. }, Answer::Output(_)) => Some(StepOutcome::Next(Some(node))),
        _ => None,
    };
    let Some(next) = next else {
        return false;
    };
    let mut instances = world.resource_mut::<Instances>();
    let flow = instances.flow_mut(key).expect("the flow resumed");
    match next {
        StepOutcome::Next(next) => {
            let frame = flow.frames.last_mut().expect("the frame resumed");
            frame.go_to(next);
        }
        _ => stop(flow),
    }
    flow.told = told;
    flow.pause = None;
    flow.running = true;
    flow.late = at.map_or(Duration::ZERO, |at| now.saturating_sub(at));
    true
}

/// Ends the flow whose talk its subject left, which closed its box.
fn walk_away(world: &mut World, key: FlowKey) {
    if let Some(flow) = world.resource_mut::<Instances>().flow_mut(key) {
        flow.box_open = false;
    }
    end_flow(world, key);
}

/// Every node a flow stepped through while this resource was in the world, for tools that watch a
/// script run.
#[derive(Resource, Default)]
pub struct FlowTrace {
    pub steps: Vec<TraceStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceStep {
    pub key: FlowKey,
    pub procedure: String,
    pub node: String,
}

/// How a tool steers a run while this resource is in the world: the output each named random node
/// takes instead of rolling, and whether every node pauses until the next tick so a run can be
/// stepped.
#[derive(Resource, Default)]
pub struct FlowSteering {
    pub random: HashMap<String, usize>,
    pub step: bool,
}

/// A raiser may hand fewer values than the entry's event declares; the rest read as zero.
fn padded(mut event: Vec<Value>, root: &Procedure, entry: StepIndex) -> Vec<Value> {
    let fields = root
        .entries
        .iter()
        .find(|(at, _)| *at == entry)
        .map_or(&[][..], |(_, raised)| raised.fields());
    for (_, ty) in fields.iter().skip(event.len()) {
        event.push(ty.zero());
    }
    event
}

enum StepOutcome {
    Next(Option<StepIndex>),
    Pause(Pause),
    Run(Box<Frame>),
    Return,
    /// The flow ends, whatever runs the part it is in.
    Stop,
}

/// Ends what an event of `kind` set going, as [`Instances::end`] has it.
fn end(world: &mut World, owner: Owner, kind: EventKind, subject: Entity) {
    let mut instances = world.resource_mut::<Instances>();
    let Some(instance) = instances.instances.get(&owner) else {
        return;
    };
    let entries: Vec<(usize, StepIndex)> = instance
        .procedures
        .iter()
        .enumerate()
        .flat_map(|(index, procedure)| {
            let entries = procedure.entry(kind).into_iter();
            entries.map(move |(entry, _)| (index, entry))
        })
        .collect();
    let meant = |cause: &Cause| {
        cause.subject == Some(subject) && entries.contains(&(cause.procedure, cause.entry))
    };
    instances.unqueue(owner, meant);
    for flow in instances.live_of(owner, |flow| meant(&flow.cause)) {
        end_flow(world, FlowKey { owner, flow });
    }
}

/// Cuts short what `owner` has under way about `subject`, as [`Instances::cut`] has it.
fn cut(world: &mut World, owner: Owner, subject: Entity, output: &'static str) {
    let mut instances = world.resource_mut::<Instances>();
    let about = |cause: &Cause| cause.subject == Some(subject);
    instances.unqueue(owner, about);
    let mut ended = Vec::new();
    let mut resumed = Vec::new();
    for id in instances.live_of(owner, |flow| about(&flow.cause)) {
        let key = FlowKey { owner, flow: id };
        let Some(flow) = instances.flow(key) else {
            continue;
        };
        let waits_on_effect = matches!(flow.pause, Some(Pause::Effect { .. }));
        let wired = flow
            .frames
            .last()
            .and_then(|top| Some((top, top.node?)))
            .is_some_and(|(top, node)| match top.procedure.step(node) {
                Step::Effect { outputs, .. } => outputs.iter().any(|(name, _)| *name == output),
                _ => false,
            });
        if waits_on_effect && wired {
            resumed.push(key);
        } else {
            ended.push(key);
        }
    }
    for key in resumed {
        instances.queue.push_back(Queued::Resume {
            key,
            answer: Answer::Output(output),
            at: None,
        });
    }
    for key in ended {
        end_flow(world, key);
    }
}

/// Drops a flow that ran to its end, closing its dialogue box if it left one open.
fn end_flow(world: &mut World, key: FlowKey) {
    let close = {
        let mut instances = world.resource_mut::<Instances>();
        let close = instances
            .flow(key)
            .filter(|flow| flow.box_open)
            .and_then(|flow| flow.cause.subject);
        instances.drop_flow(key);
        close
    };
    if let Some(subject) = close {
        (Vocabulary::get().dialogue_host().close)(world, key, subject, BoxEnding::Ended);
    }
}

fn peek_dialogues(
    world: &World,
    instance: &Instance,
    procedure: &Procedure,
    entry: StepIndex,
    cx: FlowCx,
    found: &mut Vec<(String, String)>,
) {
    let mut todo = vec![(entry, cx)];
    let mut visited = HashSet::new();
    while let Some((node, mut cx)) = todo.pop() {
        if !visited.insert(node) {
            continue;
        }
        match procedure.step(node) {
            Step::Dialogue { .. } => found.push((
                procedure.identity.clone(),
                procedure.saved_name(node).to_owned(),
            )),
            Step::If { test, yes, no } => {
                let next = if test(world, &cx).truthy() { *yes } else { *no };
                todo.extend(next.map(|next| (next, cx)));
            }
            Step::Set { values, next } => {
                for (slot, to) in values {
                    let value = to(world, &cx);
                    match slot {
                        Slot::Local(index) => cx.locals[*index] = value,
                        Slot::State(index) => cx.state[*index] = value,
                    }
                }
                todo.extend(next.map(|next| (next, cx)));
            }
            Step::RunPart {
                callee,
                entry,
                next,
                ..
            } => {
                let callee_cx = fresh_cx(instance, callee, cx.owner, cx.subject);
                peek_dialogues(world, instance, callee, *entry, callee_cx, found);
                todo.extend(next.map(|next| (next, cx)));
            }
            _ => todo.extend(
                procedure
                    .successors(node)
                    .into_iter()
                    .map(|next| (next, cx.clone())),
            ),
        }
    }
}

fn fresh_cx(
    instance: &Instance,
    procedure: &Procedure,
    owner: Option<Entity>,
    subject: Option<Entity>,
) -> FlowCx {
    FlowCx {
        owner,
        subject,
        locals: fresh_locals(procedure),
        state: instance
            .state
            .get(&procedure.kept_by)
            .cloned()
            .unwrap_or_else(|| procedure.state.iter().map(|(_, ty)| ty.zero()).collect()),
        ..FlowCx::nobody()
    }
}
