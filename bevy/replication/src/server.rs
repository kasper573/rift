use std::ops::Range;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use bevy_app::{App, Plugin, PostUpdate, PreUpdate};
use bevy_ecs::archetype::Archetype;
use bevy_ecs::change_detection::Tick;
use bevy_ecs::component::ComponentId;
use bevy_ecs::prelude::*;
use rayon::prelude::*;

use crate::protocol::{Kinds, Protocol};
use crate::wire::{
    Change, ClientFrame, EntityChangesOut, Part, ServerFrameOut, WireEntity, write_patch,
};

/// Replicates what the protocol declares of every `Replicated` entity to each `ClientLink`, as
/// far as the interest lets each see, and reads what clients send.
#[derive(Default)]
pub struct ServerReplicationPlugin {
    /// Who runs the sends.
    pub sending: Sending,
    /// How much a send tells each client, or everything it sees when none.
    pub bound: Option<SendBound>,
}

/// How much one send tells a client, however many entities it sees: every change of the
/// `nearest` of them, and of the rest at most `in_turn` that have something to tell, each send
/// going on from where the last left off, so every entity is told in its turn and a crowd costs
/// each client a fixed amount.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendBound {
    /// How many of the nearest entities a client sees are told every change, every send.
    pub nearest: usize,
    /// How many of the rest are told what they have to tell, each send.
    pub in_turn: usize,
}

/// Who runs the sends.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Sending {
    /// The plugin, every update, in `ServerSystems::Send`.
    #[default]
    EveryUpdate,
    /// The host, through a `Sender` of its own, wherever its schedule sends.
    ByHost,
}

impl Plugin for ServerReplicationPlugin {
    fn build(&self, app: &mut App) {
        app.world_mut().register_component::<Replicated>();
        app.init_resource::<Protocol>()
            .init_resource::<ReplicationInterest>()
            .init_resource::<LastSend>()
            .init_resource::<LastSent>()
            .add_systems(PreUpdate, receive.in_set(ServerSystems::Receive))
            .add_systems(PostUpdate, queue_messages);
        if let Some(bound) = self.bound {
            app.insert_resource(bound);
        }
        if self.sending == Sending::EveryUpdate {
            app.add_systems(
                PostUpdate,
                send.in_set(ServerSystems::Send).after(queue_messages),
            );
        }
    }
}

/// What the server holds in place while it decodes what one client sent, for the fields of its
/// messages to be read against: what it makes is held until that client's frames are read.
#[derive(Resource)]
pub struct ClientDecodeScope(pub Box<DecodeScopeMaker>);

/// What makes the scope a client's frames are decoded in, held while they are.
pub type DecodeScopeMaker = dyn Fn(&World) -> Box<dyn std::any::Any> + Send + Sync;

/// Where the server reads what clients sent, and where it sends: an app that sends less often than
/// every update gives `Send` a run condition; messages written in between wait for the next send.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerSystems {
    /// Reads what every `ClientLink` received, in `PreUpdate`.
    Receive,
    /// Hands every `ClientLink` its frame, in `PostUpdate`.
    Send,
}

/// An entity the server replicates to whichever clients see it.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Replicated;

/// A client connected to the server, carrying the bytes of its stream both ways: the app's
/// transport hands it what arrives and sends what it has to send, reliably and in order.
/// Despawning it ends what the server holds of the client.
///
/// A link's first send tells the client that whatever it holds is void, so one connection may
/// move between worlds: the world it leaves despawns its link and hands it over, and the world
/// it joins spawns the link handed over, which starts the client afresh.
#[derive(Component, Default)]
pub struct ClientLink {
    epoch: u32,
    started: bool,
    received: Vec<Vec<u8>>,
    outgoing: Vec<Vec<u8>>,
    /// Every entity the client holds, in entity order.
    known: Vec<Known>,
    /// The last entity a bounded send told the client of in its turn.
    turn: Option<Entity>,
    messages: Vec<(u16, Vec<u8>)>,
    misbehaved: bool,
    inflow: Inflow,
}

/// How much a client may send the server, as a steady rate and a burst above it, of messages and
/// of bytes alike. A client sending more is marked as misbehaving, as no client of this build
/// does: what the game asks of each message stays bounded however a client floods it.
#[derive(Resource, Clone, Copy, Debug)]
pub struct ClientAllowance {
    /// How many messages a client may send each second, steadily.
    pub messages_per_second: f32,
    /// How many bytes a client may send each second, steadily.
    pub bytes_per_second: f32,
    /// How many seconds' worth of the rate a client may send at once.
    pub burst_seconds: f32,
}

/// What a client has sent lately, draining at its allowance's rate as real time passes, so a
/// server that stalls holds a client's backlog against nobody.
#[derive(Default, Clone, Copy)]
struct Inflow {
    messages: f32,
    bytes: f32,
    at: Option<Instant>,
}

impl Inflow {
    /// Counts what arrived, and whether it is more than `allowance` lets the client send.
    fn exceeds(&mut self, allowance: &ClientAllowance, messages: usize, bytes: usize) -> bool {
        let now = Instant::now();
        let passed = self
            .at
            .map_or(0.0, |at| now.duration_since(at).as_secs_f32());
        self.at = Some(now);
        self.messages =
            (self.messages - passed * allowance.messages_per_second).max(0.0) + messages as f32;
        self.bytes = (self.bytes - passed * allowance.bytes_per_second).max(0.0) + bytes as f32;
        self.messages > allowance.messages_per_second * allowance.burst_seconds
            || self.bytes > allowance.bytes_per_second * allowance.burst_seconds
    }
}

impl ClientLink {
    /// Takes bytes the client sent, as the transport delivered them.
    pub fn receive(&mut self, bytes: Vec<u8>) {
        self.received.push(bytes);
    }

    /// What the transport is to send the client, each piece delivered as one.
    pub fn take_outgoing(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.outgoing)
    }

    /// The link that carries this one's client on in another world. What the client sent this
    /// one but the next receives is dropped, as it names this world's entities.
    pub fn hand_over(self) -> ClientLink {
        ClientLink {
            epoch: self.epoch + 1,
            outgoing: self.outgoing,
            inflow: self.inflow,
            ..ClientLink::default()
        }
    }

    /// Whether the client sent anything that isn't of the protocol, which no client of this
    /// build does.
    pub fn misbehaved(&self) -> bool {
        self.misbehaved
    }
}

/// Decides what each client sees. Every send asks it once per client, for all clients at once
/// on every core.
pub trait Interest: Send + Sync + 'static {
    /// Readies what the asking needs, once before each send.
    fn prepare(&mut self, world: &mut World) {
        let _ = world;
    }

    /// Adds every replicated entity `client` sees to `seen`, in any order.
    fn seen_by(&self, world: &World, client: Entity, seen: &mut Vec<Sighting>);

    /// Whether `client` is told the private components of `entity`, which it sees.
    fn owns(&self, world: &World, client: Entity, entity: Entity) -> bool;
}

/// A replicated entity a client sees, and how far from the client it stands, by whatever measure
/// the interest keeps to for everything that client sees: a bounded send tells the nearest every
/// change.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    /// The entity seen.
    pub entity: Entity,
    /// How far from the client it stands.
    pub far: f32,
}

impl Sighting {
    /// An entity seen as near as anything can be, told every change.
    pub fn near(entity: Entity) -> Sighting {
        Sighting { entity, far: 0.0 }
    }
}

/// The interest the server replicates by.
#[derive(Resource)]
pub struct ReplicationInterest(pub Box<dyn Interest>);

impl Default for ReplicationInterest {
    fn default() -> ReplicationInterest {
        ReplicationInterest(Box::new(InterestInAll::default()))
    }
}

/// Every client sees every replicated entity and owns none.
#[derive(Default)]
pub struct InterestInAll {
    replicated: Vec<Entity>,
}

impl Interest for InterestInAll {
    fn prepare(&mut self, world: &mut World) {
        self.replicated = world
            .query_filtered::<Entity, With<Replicated>>()
            .iter(world)
            .collect();
    }

    fn seen_by(&self, _: &World, _: Entity, seen: &mut Vec<Sighting>) {
        seen.extend(self.replicated.iter().copied().map(Sighting::near));
    }

    fn owns(&self, _: &World, _: Entity, _: Entity) -> bool {
        false
    }
}

/// The change tick of the last send, so the next tells what changed since.
#[derive(Resource)]
pub(crate) struct LastSend(Tick);

impl FromWorld for LastSend {
    fn from_world(world: &mut World) -> LastSend {
        LastSend(world.change_tick())
    }
}

/// The bytes every replicated entity some client sees last went out as, each under its entity's
/// index, and the indices that hold any: a send goes through those and what its clients see,
/// however many entities the world holds.
#[derive(Resource, Default)]
struct LastSent {
    bytes: Vec<Option<Sent>>,
    held: Vec<u32>,
}

/// The bytes an entity last went out as, kind by kind: what every client holding that kind of it
/// holds, as each was told every change since.
struct Sent {
    entity: Entity,
    kinds: Vec<(u16, Vec<u8>)>,
}

fn receive(world: &mut World, links: &mut QueryState<(Entity, &mut ClientLink)>) {
    let allowance = world.get_resource::<ClientAllowance>().copied();
    let arrived: Vec<(Entity, u32, Vec<Vec<u8>>)> = links
        .iter_mut(world)
        .filter(|(_, link)| !link.received.is_empty())
        .map(|(client, mut link)| (client, link.epoch, std::mem::take(&mut link.received)))
        .collect();
    if arrived.is_empty() {
        return;
    }
    world.resource_scope(|world, protocol: Mut<Protocol>| {
        let _held = world
            .get_resource::<ClientDecodeScope>()
            .map(|scope| (scope.0)(world));
        for (client, epoch, bytes) in arrived {
            let frames: Option<Vec<ClientFrame>> = bytes
                .iter()
                .map(|bytes| postcard::from_bytes::<ClientFrame>(bytes).ok())
                .collect();
            let fair = frames.as_ref().is_some_and(|frames| {
                let messages = frames.iter().map(|frame| frame.messages.len()).sum();
                let sent = bytes.iter().map(Vec::len).sum();
                allowance.is_none_or(|allowance| {
                    world
                        .get_mut::<ClientLink>(client)
                        .is_some_and(|mut link| !link.inflow.exceeds(&allowance, messages, sent))
                })
            });
            let read = fair
                && frames
                    .iter()
                    .flatten()
                    .filter(|frame| frame.epoch == epoch)
                    .flat_map(|frame| &frame.messages)
                    .all(|part| {
                        protocol
                            .client_messages
                            .get(part.kind as usize)
                            .is_some_and(|rule| (rule.receive)(world, client, part.bytes).is_ok())
                    });
            if !read && let Some(mut link) = world.get_mut::<ClientLink>(client) {
                link.misbehaved = true;
            }
        }
    });
}

fn queue_messages(world: &mut World) {
    let sends: Vec<_> = world
        .resource::<Protocol>()
        .server_messages
        .iter()
        .map(|rule| rule.send)
        .collect();
    let mut sent = Vec::new();
    for (kind, send) in sends.into_iter().enumerate() {
        send(world, &mut sent);
        let kind = u16::try_from(kind).expect("at most u16::MAX server message kinds");
        for (client, bytes) in sent.drain(..) {
            if let Some(mut link) = world.get_mut::<ClientLink>(client) {
                link.messages.push((kind, bytes));
            }
        }
    }
}

/// How finely a pass over many clients or entities is cut into jobs: a few per core, so no core
/// idles behind one slow job and none is spent handing jobs out.
const JOBS_PER_THREAD: usize = 2;

fn grain(len: usize) -> usize {
    len.div_ceil(JOBS_PER_THREAD * rayon::current_num_threads())
        .max(1)
}

fn send(world: &mut World, mut sender: Local<Sender>) {
    sender.prepare(world);
    sender.plan(world);
    sender.apply(world);
}

/// A send in three steps, for a host that plans it beside work of its own: `prepare` takes from
/// the world what the send holds of its clients, `plan` works out every client's frame from the
/// world as it stands, all clients at once on every core (what each sees, what it must be told
/// of each, and the frame of it; what each seen entity is there as, what changed of it, and its
/// bytes, worked out once by whichever client reaches it first), and `apply` hands the frames to
/// the links. Run in turn, the three are one send; a plan or an apply without a prepare before
/// it does nothing.
#[derive(Default)]
pub struct Sender {
    links: Option<QueryState<(Entity, &'static mut ClientLink)>>,
    ticks: Option<(Tick, Tick)>,
    clients: Vec<Held>,
    last_sent: LastSent,
    subjects: Vec<OnceLock<Option<Subject>>>,
    /// The indices of the subjects this send's clients reached.
    reached: Mutex<Vec<u32>>,
    frames: Vec<Option<Vec<u8>>>,
    /// The kinds an entity of each archetype has, by the archetype's index; none for an
    /// archetype that isn't replicated. Archetypes are never removed, so each is worked out once.
    archetype_kinds: Vec<Option<Kinds>>,
}

impl Sender {
    /// Takes from the world what the send holds of its clients, and readies the interest.
    pub fn prepare(&mut self, world: &mut World) {
        let this_run = world.change_tick();
        let last_run = std::mem::replace(&mut world.resource_mut::<LastSend>().0, this_run);
        world.resource_scope(|world, mut interest: Mut<ReplicationInterest>| {
            interest.0.prepare(world);
        });
        self.last_sent = std::mem::take(&mut *world.resource_mut::<LastSent>());
        let links = self.links.get_or_insert_with(|| world.query());
        self.clients = links
            .iter_mut(world)
            .map(|(client, mut link)| Held {
                client,
                fresh: (!std::mem::replace(&mut link.started, true)).then_some(link.epoch),
                known: std::mem::take(&mut link.known),
                turn: link.turn,
                messages: std::mem::take(&mut link.messages),
            })
            .collect();
        self.ticks = Some((last_run, this_run));
    }

    /// Works out every client's frame from the world as it stands, on every core.
    pub fn plan(&mut self, world: &World) {
        let Some((last_run, this_run)) = self.ticks else {
            return;
        };
        let protocol = world.resource::<Protocol>();
        let interest = &*world.resource::<ReplicationInterest>().0;
        let bound = world.get_resource::<SendBound>().copied();
        let replicated = world
            .component_id::<Replicated>()
            .expect("the plugin registers Replicated");
        let known = self.archetype_kinds.len();
        self.archetype_kinds.extend(
            world
                .archetypes()
                .iter()
                .skip(known)
                .map(|archetype| archetype_kinds(archetype, protocol, replicated)),
        );
        let archetype_kinds = &self.archetype_kinds;
        let private = protocol
            .components
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.private)
            .fold(0, |mask, (kind, _)| mask | bit(kind));

        let indices = world.entities().len() as usize;
        self.last_sent.bytes.resize_with(indices, || None);
        self.subjects.resize_with(indices, OnceLock::new);
        let last_sent = &self.last_sent.bytes;
        let subjects = &self.subjects;
        let reached = &self.reached;
        let subject = |entity: Entity| -> Option<&Subject> {
            let index = entity.index_u32();
            subjects[index as usize]
                .get_or_init(|| {
                    reached
                        .lock()
                        .expect("nothing panics while it lists a subject")
                        .push(index);
                    let summary =
                        summarize(world, protocol, archetype_kinds, entity, last_run, this_run)?;
                    Some(Subject {
                        entity,
                        summary,
                        kinds: (0..summary.present.count_ones())
                            .map(|_| OnceLock::new())
                            .collect(),
                    })
                })
                .as_ref()
        };

        let clients = &mut self.clients;
        let client_count = clients.len();
        let client_grain = grain(client_count);
        self.frames = clients
            .par_iter_mut()
            .enumerate()
            .with_min_len(client_grain)
            .map_init(Scratch::default, |scratch, (place, held)| {
                let Scratch {
                    sightings,
                    seen,
                    waiting,
                    unheld,
                    known,
                    left,
                    changes,
                    entities,
                } = scratch;
                sightings.clear();
                interest.seen_by(world, held.client, sightings);
                nearest_marked(sightings, bound, seen);
                // The clients of a crowd see the same entities. Going through them in one order,
                // each would wait at every entity for whichever client reached it first to work
                // it out, so each starts at a place of its own.
                let first = place * seen.len() / client_count;
                for &(entity, near) in seen[first..].iter().chain(&seen[..first]) {
                    if near && let Some(subject) = subject(entity) {
                        for kind in kinds_of(subject.summary.changed) {
                            subject.serialization(world, protocol, last_sent, kind);
                        }
                    }
                }
                let telling = Telling {
                    world,
                    protocol,
                    last_sent,
                };
                waiting.clear();
                unheld.clear();
                known.clear();
                left.clear();
                changes.clear();
                entities.clear();
                let mut held_before = held.known.iter().peekable();
                for &(entity, near) in seen.iter() {
                    while let Some(before) = held_before.peek()
                        && before.entity < entity
                    {
                        left.push(WireEntity::from(before.entity));
                        held_before.next();
                    }
                    let holds = held_before
                        .next_if(|before| before.entity == entity)
                        .copied();
                    let Some(subject) = subject(entity) else {
                        left.extend(holds.map(|_| WireEntity::from(entity)));
                        continue;
                    };
                    let mut want = subject.summary.present;
                    if want & private != 0 && !interest.owns(world, held.client, entity) {
                        want &= !private;
                    }
                    let told = match holds {
                        None => Told {
                            arrives: true,
                            whole: want,
                            updated: 0,
                            removed: 0,
                        },
                        // Told at the last send, it holds what that send's patches go over.
                        Some(holds) if holds.told == last_run => Told {
                            arrives: false,
                            whole: want & !holds.kinds,
                            updated: want & holds.kinds & subject.summary.changed,
                            removed: holds.kinds & !want,
                        },
                        Some(holds) => {
                            let late = changed_since(
                                world,
                                protocol,
                                entity,
                                want & holds.kinds,
                                holds.told,
                                this_run,
                            );
                            Told {
                                arrives: false,
                                whole: want & (!holds.kinds | late),
                                updated: 0,
                                removed: holds.kinds & !want,
                            }
                        }
                    };
                    let now_held = Known {
                        entity,
                        kinds: want,
                        told: this_run,
                    };
                    if !told.has_news() {
                        known.push(now_held);
                    } else if near {
                        known.push(now_held);
                        telling.tell(subject, &told, changes, entities);
                    } else {
                        if holds.is_none() {
                            unheld.push(known.len());
                        }
                        waiting.push(Waiting {
                            at: known.len(),
                            subject,
                            want,
                            told,
                        });
                        known.push(holds.unwrap_or(now_held));
                    }
                }
                left.extend(held_before.map(|before| WireEntity::from(before.entity)));
                if let Some(bound) = bound
                    && !waiting.is_empty()
                {
                    let from = held.turn.map_or(0, |after| {
                        waiting.partition_point(|waits| waits.subject.entity <= after)
                    });
                    let turns = (from..waiting.len()).chain(0..from).take(bound.in_turn);
                    for at in turns {
                        let waits = &waiting[at];
                        known[waits.at] = Known {
                            entity: waits.subject.entity,
                            kinds: waits.want,
                            told: this_run,
                        };
                        if let Ok(unseen) = unheld.binary_search(&waits.at) {
                            unheld.remove(unseen);
                        }
                        telling.tell(waits.subject, &waits.told, changes, entities);
                        held.turn = Some(waits.subject.entity);
                    }
                }
                held.known.clear();
                let mut at = 0;
                let mut unheld = unheld.iter().peekable();
                held.known.extend(known.iter().copied().filter(|_| {
                    let keep = unheld.next_if_eq(&&at).is_none();
                    at += 1;
                    keep
                }));
                let entities: Vec<EntityChangesOut> = entities
                    .iter()
                    .map(|(entity, range)| EntityChangesOut {
                        entity: WireEntity::from(*entity),
                        changes: &changes[range.clone()],
                    })
                    .collect();
                let messages: Vec<Part> = held
                    .messages
                    .iter()
                    .map(|(kind, bytes)| Part {
                        kind: *kind,
                        bytes: bytes.as_slice(),
                    })
                    .collect();
                let frame = ServerFrameOut {
                    fresh: held.fresh,
                    left,
                    entities: &entities,
                    messages: &messages,
                };
                (!frame.is_empty())
                    .then(|| postcard::to_allocvec(&frame).expect("a server frame serializes"))
            })
            .collect();

        let mut reached = std::mem::take(
            self.reached
                .get_mut()
                .expect("nothing panics while it lists a subject"),
        );
        reached.sort_unstable();
        let LastSent { bytes, held } = &mut self.last_sent;
        for index in held.drain(..) {
            if reached.binary_search(&index).is_err() {
                bytes[index as usize] = None;
            }
        }
        for &index in &reached {
            let last_sent = &mut bytes[index as usize];
            let Some(subject) = self.subjects[index as usize].take().flatten() else {
                *last_sent = None;
                continue;
            };
            let last = last_sent
                .take()
                .filter(|sent| sent.entity == subject.entity)
                .map(|sent| sent.kinds)
                .unwrap_or_default();
            let mut last = last.into_iter().peekable();
            let mut kinds = Vec::with_capacity(subject.kinds.len());
            for (kind, serialization) in kinds_of(subject.summary.present).zip(subject.kinds) {
                let bytes = match serialization.into_inner() {
                    Some(serialization) => Some(serialization.whole),
                    None => {
                        while last.peek().is_some_and(|(sent, _)| *sent < kind) {
                            last.next();
                        }
                        last.next_if(|(sent, _)| *sent == kind)
                            .map(|(_, bytes)| bytes)
                    }
                };
                if let Some(bytes) = bytes {
                    kinds.push((kind, bytes));
                }
            }
            if !kinds.is_empty() {
                held.push(index);
                *last_sent = Some(Sent {
                    entity: subject.entity,
                    kinds,
                });
            }
        }
        reached.clear();
        self.reached = Mutex::new(reached);
    }

    /// Hands the planned frames to the links.
    pub fn apply(&mut self, world: &mut World) {
        if self.ticks.take().is_none() {
            return;
        }
        *world.resource_mut::<LastSent>() = std::mem::take(&mut self.last_sent);
        for (held, frame) in self.clients.drain(..).zip(self.frames.drain(..)) {
            let Some(mut link) = world.get_mut::<ClientLink>(held.client) else {
                continue;
            };
            link.known = held.known;
            link.turn = held.turn;
            link.outgoing.extend(frame);
        }
    }
}

/// What a job of the send keeps from one client's frame to the next, so a frame allocates
/// nothing but its bytes.
#[derive(Default)]
struct Scratch<'a> {
    sightings: Vec<Sighting>,
    /// What the client sees, in entity order, each with whether it is among the nearest.
    seen: Vec<(Entity, bool)>,
    /// The entities past the nearest with something to tell, in entity order.
    waiting: Vec<Waiting<'a>>,
    /// Where among `known` an entity coming into sight waits, which the client holds only once
    /// its turn comes.
    unheld: Vec<usize>,
    known: Vec<Known>,
    left: Vec<WireEntity>,
    changes: Vec<Change<'a>>,
    entities: Vec<(Entity, Range<usize>)>,
}

/// An entity a client holds: the kinds it holds of it, and the send it was last told of it at.
#[derive(Clone, Copy)]
struct Known {
    entity: Entity,
    kinds: Kinds,
    told: Tick,
}

/// An entity past the nearest a client sees, with something to tell it, waiting for its turn:
/// where its entry stands among what the client holds, and what it would be told.
struct Waiting<'a> {
    at: usize,
    subject: &'a Subject,
    want: Kinds,
    told: Told,
}

/// What a client's frame is told from.
struct Telling<'a> {
    world: &'a World,
    protocol: &'a Protocol,
    last_sent: &'a [Option<Sent>],
}

impl<'a> Telling<'a> {
    /// Adds to a client's frame what `told` says to tell it of `subject`.
    fn tell(
        &self,
        subject: &'a Subject,
        told: &Told,
        changes: &mut Vec<Change<'a>>,
        entities: &mut Vec<(Entity, Range<usize>)>,
    ) {
        let start = changes.len();
        changes.extend(subject.changes(self.world, self.protocol, self.last_sent, told));
        changes.extend(kinds_of(told.removed).map(|kind| Change::whole(kind, &[])));
        if told.arrives || changes.len() > start {
            entities.push((subject.entity, start..changes.len()));
        }
    }
}

/// Lists in `seen` the entities of `sightings` in entity order, each once, marking the `nearest`
/// of the bound, or every one when there is none.
fn nearest_marked(
    sightings: &mut [Sighting],
    bound: Option<SendBound>,
    seen: &mut Vec<(Entity, bool)>,
) {
    let nearest = bound.map_or(sightings.len(), |bound| bound.nearest.min(sightings.len()));
    if nearest < sightings.len() {
        sightings.select_nth_unstable_by(nearest, |a, b| a.far.total_cmp(&b.far));
    }
    seen.clear();
    seen.extend(
        sightings
            .iter()
            .enumerate()
            .map(|(rank, sighting)| (sighting.entity, rank < nearest)),
    );
    seen.sort_unstable();
    seen.dedup_by(|later, earlier| {
        let same = later.0 == earlier.0;
        if same {
            earlier.1 |= later.1;
        }
        same
    });
}

/// The kinds of `kinds` of `entity` that changed since the send at `since`.
fn changed_since(
    world: &World,
    protocol: &Protocol,
    entity: Entity,
    kinds: Kinds,
    since: Tick,
    this_run: Tick,
) -> Kinds {
    let Ok(entity) = world.get_entity(entity) else {
        return 0;
    };
    kinds_of(kinds)
        .filter(|&kind| {
            let rule = &protocol.components[kind as usize];
            !rule.once
                && entity
                    .get_change_ticks_by_id(rule.id)
                    .is_some_and(|ticks| ticks.is_changed(since, this_run))
        })
        .fold(0, |changed, kind| changed | bit(kind as usize))
}

/// What a send holds of a client while it works out what to tell it.
struct Held {
    client: Entity,
    fresh: Option<u32>,
    known: Vec<Known>,
    turn: Option<Entity>,
    messages: Vec<(u16, Vec<u8>)>,
}

/// An entity some client sees this send, as every client that sees it is told of it: each of
/// its kinds serialized once, by whichever client first needs it.
struct Subject {
    entity: Entity,
    summary: Summary,
    /// One per present kind, in kind order.
    kinds: Vec<OnceLock<Serialization>>,
}

impl Subject {
    /// What to tell a client of the entity, each kind serialized as the first client needing it
    /// asks, over the bytes `last_sent` holds of it.
    fn changes<'a>(
        &'a self,
        world: &'a World,
        protocol: &'a Protocol,
        last_sent: &'a [Option<Sent>],
        told: &Told,
    ) -> impl Iterator<Item = Change<'a>> {
        let (whole, updated) = (told.whole, told.updated);
        kinds_of(whole | updated).filter_map(move |kind| {
            let serialization = self.serialization(world, protocol, last_sent, kind);
            if whole & bit(kind as usize) != 0 {
                return Some(Change::whole(kind, &serialization.whole));
            }
            match &serialization.update {
                Update::Unchanged => None,
                Update::Whole => Some(Change::whole(kind, &serialization.whole)),
                Update::Patch(patch) => Some(Change::patch(kind, patch)),
            }
        })
    }

    fn serialization(
        &self,
        world: &World,
        protocol: &Protocol,
        last_sent: &[Option<Sent>],
        kind: u16,
    ) -> &Serialization {
        let rank = (self.summary.present & (bit(kind as usize) - 1)).count_ones() as usize;
        self.kinds[rank].get_or_init(|| {
            let last = last_sent[self.entity.index_u32() as usize]
                .as_ref()
                .filter(|sent| sent.entity == self.entity)
                .and_then(|sent| sent.kinds.iter().find(|(sent, _)| *sent == kind))
                .map(|(_, bytes)| bytes.as_slice());
            serialize(world, protocol, self.entity, kind, last)
        })
    }
}

#[derive(Clone, Copy)]
struct Summary {
    /// The kinds the entity has, of those whose rules let them go out now.
    present: Kinds,
    /// The kinds among them that changed since the last send.
    changed: Kinds,
}

/// What to tell a client of one entity: whether it comes into the client's sight; the kinds the
/// client doesn't hold, told whole; those it holds that changed; and those it holds but may no
/// longer.
struct Told {
    arrives: bool,
    whole: Kinds,
    updated: Kinds,
    removed: Kinds,
}

impl Told {
    fn has_news(&self) -> bool {
        self.arrives || self.whole | self.updated | self.removed != 0
    }
}

/// One component of an entity as it goes out this send: whole, and as an update for the clients
/// that hold it.
struct Serialization {
    whole: Vec<u8>,
    update: Update,
}

/// What a client holding a kind is told of its change: nothing when its bytes came out as they
/// were, else the smaller of a patch over them and the whole.
enum Update {
    Unchanged,
    Whole,
    Patch(Vec<u8>),
}

fn summarize(
    world: &World,
    protocol: &Protocol,
    archetype_kinds: &[Option<Kinds>],
    entity: Entity,
    last_run: Tick,
    this_run: Tick,
) -> Option<Summary> {
    let entity = world.get_entity(entity).ok()?;
    let present = (*archetype_kinds.get(entity.archetype().id().index())?)?;
    let changed = kinds_of(present)
        .filter(|&kind| {
            let rule = &protocol.components[kind as usize];
            !rule.once
                && entity
                    .get_change_ticks_by_id(rule.id)
                    .is_some_and(|ticks| ticks.is_changed(last_run, this_run))
        })
        .fold(0, |changed, kind| changed | bit(kind as usize));
    Some(Summary { present, changed })
}

/// The kinds every entity of `archetype` has, of those whose rules let them go out, if it is
/// replicated.
fn archetype_kinds(
    archetype: &Archetype,
    protocol: &Protocol,
    replicated: ComponentId,
) -> Option<Kinds> {
    archetype.contains(replicated).then(|| {
        protocol
            .components
            .iter()
            .enumerate()
            .filter(|(_, rule)| {
                archetype.contains(rule.id)
                    && rule
                        .requires
                        .is_none_or(|requires| archetype.contains(requires))
            })
            .fold(0, |present, (kind, _)| present | bit(kind))
    })
}

/// Serializes the `kind` of `entity`, whole and as an update over the bytes it last went out as.
fn serialize(
    world: &World,
    protocol: &Protocol,
    entity: Entity,
    kind: u16,
    last: Option<&[u8]>,
) -> Serialization {
    let mut whole = Vec::new();
    (protocol.components[kind as usize].serialize)(world.entity(entity), &mut whole);
    let update = match last {
        Some(last) if last == whole => Update::Unchanged,
        Some(last) if last.len() == whole.len() => {
            let mut patch = Vec::new();
            write_patch(last, &whole, &mut patch);
            if patch.len() < whole.len() {
                Update::Patch(patch)
            } else {
                Update::Whole
            }
        }
        _ => Update::Whole,
    };
    Serialization { whole, update }
}

fn bit(kind: usize) -> Kinds {
    1 << kind
}

fn kinds_of(mut kinds: Kinds) -> impl Iterator<Item = u16> {
    std::iter::from_fn(move || {
        (kinds != 0).then(|| {
            let kind = kinds.trailing_zeros() as u16;
            kinds &= kinds - 1;
            kind
        })
    })
}
