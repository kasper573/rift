//! Actors as the client draws them: each stands its body, the skins of what it wears
//! over its rig, played through an animation graph of its own that holds the clips it plays,
//! resolving the clip of what it does in the stance its hands show as the server did; it turns the short way round to face where it
//! faces, sounds its clip's cues as they pass, and hangs from each hand the prop of what the hand
//! shows.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bevy::animation::graph::{AnimationNodeIndex, AnimationNodeType};
use bevy::animation::{AnimationTargetId, RepeatAnimation};
use bevy::prelude::*;

use super::appearance::{BodySize, look};
use super::held::{self, HandsAtWork, Held, ToolInHand, Wielded};
use super::layering::{self, HandHold, Layering};
use super::look_change::LookTrial;
use super::model::Resolved;
use super::rigging::BodyRig;
use super::skeleton::{Cue, Hand, KeptTo, LocalOffset, LocalTurn};
use super::skeleton::{EquipmentSlot, GestureName, MoveName};
use super::stance::{self, HandIndex, StanceId};
use super::{Action, Actor, ActorModel, Aloft, Appearance, BodyId, Hurt, Motion, Playing, Pose};
use crate::core::audio::playback::{PlaySfx, SfxId, SfxPlace};
use crate::core::content::Content;
use crate::core::interpolate::{Interpolate, InterpolatePlugin};
use crate::core::math::Rng;
use crate::core::render::sample::FrameWork;
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::world::body::{self, Body, RigReady};
use crate::core::render::world::layers::Layered;
use crate::core::render::world::plumb::Plumb;
use crate::core::render::world::rig_clip;
use crate::core::render::world::shine::HeldPiece;
use crate::core::render::{Animator, Loops, NextTurn, Previous, RenderOrigin, facing_rotation};
use crate::core::text::Typewriter;
use crate::core::time::{self, UnixMillis};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, MetersPerSec, PlaybackRate, Radians, Seconds};
use crate::core::vfx::render::{SiteExtent, VfxHand};
use crate::core::vfx::standing::StandingVfx;
use crate::systems::area::scenery::ShowsProp;
use crate::systems::area::{self, Area, PropId};
use crate::systems::equipment::{self, Equipment};
use crate::systems::item::{Grip, ItemId, PropAxis, PropHold, Wear};
use crate::systems::mount::{self, Riding};
use crate::systems::movement::RenderPosition;
use crate::systems::movement::displace::Displacement;
use crate::systems::screen;
use crate::systems::visibility;

pub struct ActorRenderPlugin;

impl Plugin for ActorRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_plugins(InterpolatePlugin::<RenderActor>::default())
            .add_observer(adopt_character)
            .add_systems(
                Update,
                (hover, dress, pose, hang)
                    .chain()
                    .in_set(WorldViewSystems)
                    .run_if(screen::shows_scene),
            );
    }
}

/// The facing and animation to render an actor with. The server recomputes these alongside its
/// movement every tick, so they ride the same replication cadence as `RenderPosition`: the legs go
/// idle, and the heading turns, as the on-screen motion stops or changes course — not the snapshot
/// earlier they would if read live, which reads as the actor sliding or drifting. Discrete values,
/// so they switch as their segment starts rather than blending. The client's own character, walked
/// ahead of the snapshots, takes them from its own walk.
#[derive(Component, Clone, Copy, PartialEq)]
pub struct RenderActor {
    pub facing: Radians,
    pub action: Action,
}

impl Interpolate for RenderActor {
    type Source = Actor;

    fn sample(actor: &Actor) -> RenderActor {
        RenderActor {
            facing: actor.facing,
            action: actor.action,
        }
    }
}

/// What every body of one rig plays: the rig's clips made for it, by their place there, and for a
/// clip kept to a part of the body, which joints that is. The joints are split into sets no part
/// cuts, each a bit of a mask, those of no part the last of them.
pub struct RigPlays {
    clips: Vec<Handle<AnimationClip>>,
    joints: Vec<(u32, AnimationTargetId)>,
    /// The bits of the joints in each part, by its place among the rig's.
    parts: Vec<u64>,
    every: u64,
}

impl RigPlays {
    fn of(rig: &BodyRig, clips: Vec<Handle<AnimationClip>>) -> RigPlays {
        let parts_of = |joint: usize| -> Vec<usize> {
            let kept = rig.kept.iter().enumerate();
            kept.filter(|(_, part)| part.contains(&joint))
                .map(|(at, _)| at)
                .collect()
        };
        let mut sets: Vec<Vec<usize>> = rig.tree.joints().map(parts_of).collect();
        sets.sort_by(|a, b| b.cmp(a));
        sets.dedup();
        if sets.last().is_none_or(|last| !last.is_empty()) {
            sets.push(Vec::new());
        }
        let set_of = |joint: usize| {
            let parts = parts_of(joint);
            sets.iter().position(|set| *set == parts).unwrap_or(0) as u32
        };
        let bits = |holds: &dyn Fn(&Vec<usize>) -> bool| {
            let held = sets.iter().enumerate().filter(|(_, set)| holds(set));
            held.fold(0u64, |bits, (bit, _)| bits | 1 << bit)
        };
        RigPlays {
            joints: rig
                .tree
                .joints()
                .map(|joint| {
                    let target = AnimationTargetId::from_iter(rig.tree.path(joint));
                    (set_of(joint), target)
                })
                .collect(),
            parts: (0..rig.kept.len())
                .map(|part| bits(&|set| set.contains(&part)))
                .collect(),
            every: bits(&|_| true),
            clips,
        }
    }

    /// The clip at `played` as a body plays it: whole, or kept to a part or kept off it.
    fn part(&self, played: usize, kept: Option<(KeptTo, bool)>) -> Option<Part> {
        let masked = match kept {
            None => 0,
            Some((part, only)) => {
                let own = *self.parts.get(part.0)?;
                if only { self.every & !own } else { own }
            }
        };
        (played < self.clips.len()).then_some(Part { played, masked })
    }

    /// A graph for one body to play the clips through, playing none yet.
    fn graph(&self) -> AnimationGraph {
        let mut graph = AnimationGraph::new();
        for (set, joint) in &self.joints {
            graph.add_target_to_mask_group(*joint, *set);
        }
        graph
    }
}

/// What a node of a body's graph plays: the clip at `played` among its rig's, on every
/// joint but those of the sets `masked` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    played: usize,
    masked: u64,
}

/// Every clip made for a rig so far, each made once from its file's keyframes: by the rig, which
/// the entry holds so no other is made where it was, and the clip's place among its clips.
#[derive(Resource, Default)]
struct RigClips(HashMap<usize, MadeClips>);

/// The clips made for one rig, by their place among its clips, and what its bodies play, gathered
/// when the first of them dresses.
struct MadeClips {
    rig: Arc<BodyRig>,
    clips: HashMap<usize, Handle<AnimationClip>>,
    plays: Option<Arc<RigPlays>>,
}

/// The clip at `played` among `rig`'s, made for it the first time it is asked for: its own
/// keyframes on the joints they name, or those made on another rig played through its pairs.
pub fn rig_clip(world: &mut World, rig: &Arc<BodyRig>, played: usize) -> Handle<AnimationClip> {
    let key = Arc::as_ptr(rig) as usize;
    let mut clips = world.get_resource_or_init::<RigClips>();
    clips
        .0
        .retain(|_, made| Arc::strong_count(&made.rig) > 1 || Arc::ptr_eq(&made.rig, rig));
    if let Some(handle) = clips.0.get(&key).and_then(|made| made.clips.get(&played)) {
        return handle.clone();
    }
    let clip = &rig.clips[played];
    let pairs = clip.source.map(|source| rig.joint_pairs(source));
    let handle = rig_clip::rig_clip(
        world,
        rig.tree.clone(),
        clip.file.as_str(),
        clip.animation,
        rig_clip::maker(rig.tree.clone(), pairs),
    );
    world
        .resource_mut::<RigClips>()
        .0
        .entry(key)
        .or_insert_with(|| MadeClips {
            rig: rig.clone(),
            clips: HashMap::new(),
            plays: None,
        })
        .clips
        .insert(played, handle.clone());
    handle
}

/// The body an actor wears: the appearance and worn items it was dressed in, what its rig
/// plays, the graph it plays through and what each of the graph's nodes plays or last played,
/// what plays and how far each clip has faded in, and the props its hands hold. The graph is the
/// body's own and holds a node only for each clip fading in or out on it: every joint blends
/// every clip of its graph every frame, playing or not, so one graph of all a rig's clips
/// would cost each of its bodies all of them.
#[derive(Component)]
pub struct Puppet {
    dressed: Dressed,
    clips: Arc<RigPlays>,
    graph: Handle<AnimationGraph>,
    slots: Vec<(AnimationNodeIndex, Part)>,
    playing: Option<Play>,
    blend: Seconds,
    tracks: Vec<Track>,
    turn: Turn,
    /// What each hand holds, the prop drawn of it, and the mount's body it lies on while the
    /// body's mount carries it.
    held: BTreeMap<HandIndex, (Hung, Entity, Option<Entity>)>,
}

/// What a body was last dressed as: its appearance, and the items worn in its slots.
#[derive(Clone, PartialEq)]
struct Dressed {
    appearance: Appearance,
    worn: BTreeMap<EquipmentSlot, ItemId>,
}

/// What hangs from a hand: an item the body holds, or the tool of the work its hands are at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hung {
    Item(ItemId),
    Tool(ToolInHand),
}

impl Hung {
    pub fn item(self) -> Option<ItemId> {
        match self {
            Hung::Item(item) => Some(item),
            Hung::Tool(_) => None,
        }
    }

    /// Whether a mount carries it while its holder rides: what its holder holds in a hand, never a
    /// tool its holder works with, which stays in the hand that works.
    fn rides_on_mount(self, content: &Content) -> bool {
        match self {
            Hung::Item(item) => matches!(item.get(content).wear(content), Some(Wear::Held { .. })),
            Hung::Tool(_) => false,
        }
    }

    /// The prop that hangs, and how it sits in the hand: none for an item no hand holds.
    fn look(self, content: &Content) -> Option<(PropId, Grip)> {
        match self {
            Hung::Item(item) => {
                let def = item.get(content);
                let (_, grip) = def.wear(content).and_then(Wear::grasp)?;
                Some((def.look(content)?, *grip))
            }
            Hung::Tool(tool) => Some((tool.prop, tool.grip)),
        }
    }

    /// How the hand it hangs from carries it: none in its closed fist.
    fn hold(self, content: &Content) -> Option<PropHold> {
        self.look(content).and_then(|(_, grip)| grip.hold)
    }
}

/// The move a body makes over and over where it sits, in place of standing and walking. A
/// client's own, kept by whatever draws the body carried.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct Seated(pub MoveName);

/// What plays, from when: an attack struck again restarts the same clip.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Play {
    motion: Motion,
    pose: Pose,
    stance: Option<u32>,
    started: Option<UnixMillis>,
    struck: Option<u32>,
    said: Option<Entity>,
    pick: usize,
    /// Whether the body makes its seat's move.
    seated: bool,
}

impl Play {
    /// Whether `next` plays what this does, on another turn of its clips.
    fn takes_turns_with(&self, next: &Play) -> bool {
        self.pick != next.pick
            && *next
                == Play {
                    pick: next.pick,
                    ..self.clone()
                }
    }
}

/// The blows a body has seen land, and when it began to flinch at the newest. A blow that landed
/// before the body came into view is never flinched at.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct Flinch {
    blows: u32,
    since: Option<Seconds>,
}

/// A line a body says, on the line being typed: the body talks while the line types, and makes the
/// gesture the line is said with from when it began, when it plays something for one.
#[derive(Component, Clone, Debug)]
pub struct Said {
    pub by: Entity,
    pub gesture: Option<GestureName>,
    pub since: Seconds,
}

/// A node playing on the rig, its weight easing toward its target.
#[derive(Clone, Copy, Debug)]
struct Track {
    node: AnimationNodeIndex,
    weight: f32,
    target: f32,
}

#[derive(Clone, Copy, Debug)]
struct Turn {
    from: Radians,
    to: Radians,
    started: Seconds,
    lasts: Seconds,
}

impl Turn {
    fn shown(&self, now: Seconds) -> Radians {
        let t = ((now - self.started).0 / self.lasts.0.max(f32::EPSILON)).clamp(0.0, 1.0);
        let apart = (self.to.0 - self.from.0).rem_euclid(std::f32::consts::TAU);
        let short = if apart > std::f32::consts::PI {
            apart - std::f32::consts::TAU
        } else {
            apart
        };
        Radians(self.from.0 + short * t)
    }
}

impl Puppet {
    /// Which of `motion`'s cell's clips the body shows, while it shows that motion.
    pub fn pick_of(&self, motion: &Motion) -> usize {
        self.playing
            .as_ref()
            .filter(|play| play.motion == *motion)
            .map_or(0, |play| play.pick)
    }

    /// What the body shows playing.
    pub fn shown(&self) -> Option<&Motion> {
        self.playing.as_ref().map(|play| &play.motion)
    }

    /// What each hand holds in it, and the prop drawn of it: none of what a mount carries.
    pub fn held(&self) -> impl Iterator<Item = (HandIndex, Hung, Entity)> + '_ {
        self.held
            .iter()
            .filter(|(_, (.., laid))| laid.is_none())
            .map(|(&hand, &(hung, prop, _))| (hand, hung, prop))
    }

    /// Whether a mount carries anything the body holds.
    pub fn lays_gear(&self) -> bool {
        self.held.values().any(|(.., laid)| laid.is_some())
    }
}

/// Stands a body on every actor of the shown area that lacks one, or has another's: its look
/// over its rig, played through its rig's graph. A body whose appearance or
/// worn items change keeps its rig and swaps its skins for those of its new look.
pub fn dress(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let now = time::uptime(world);
    let changed: Vec<(Entity, Dressed, Radians, bool)> = world
        .query::<(
            Entity,
            &Actor,
            &Appearance,
            Option<&Equipment>,
            Option<&Puppet>,
            Option<&LookTrial>,
        )>()
        .iter(world)
        .filter_map(|(entity, actor, appearance, equipment, puppet, trial)| {
            let appearance = trial.map_or(appearance, |trial| &trial.appearance);
            let equipment = equipment.filter(|_| !trial.is_some_and(|trial| trial.bare));
            let worn = || equipment.into_iter().flat_map(equipment::worn_slots);
            let same_model =
                puppet.is_some_and(|puppet| puppet.dressed.appearance.body == appearance.body);
            let same_look = puppet.is_some_and(|puppet| {
                puppet.dressed.appearance == *appearance && puppet.dressed.worn.iter().eq(worn())
            });
            (!same_look).then(|| {
                let dressed = Dressed {
                    appearance: appearance.clone(),
                    worn: worn().map(|(slot, item)| (slot.clone(), *item)).collect(),
                };
                (entity, dressed, actor.facing, !same_model)
            })
        })
        .collect();
    for (entity, dressed, facing, fresh) in changed {
        let actor_model = ActorModel::get(&content, dressed.appearance.body);
        let files = actor_model.dressed(&look(&content, &dressed.appearance, &dressed.worn));
        if !fresh {
            body::reskin(world, entity, &files.skins);
            if let Some(mut puppet) = world.get_mut::<Puppet>(entity) {
                puppet.dressed = dressed;
            }
            continue;
        }
        let clips = rig_plays(world, actor_model.rig());
        let graph = world
            .resource_mut::<Assets<AnimationGraph>>()
            .add(clips.graph());
        let hitbox = actor_model.hitbox();
        let held: Vec<Entity> = world
            .get::<Puppet>(entity)
            .map(|puppet| puppet.held.values().map(|(_, prop, _)| *prop).collect())
            .unwrap_or_default();
        for prop in held {
            if let Ok(prop) = world.get_entity_mut(prop) {
                prop.despawn();
            }
        }
        world.entity_mut(entity).insert((
            Transform::default(),
            Visibility::default(),
            SiteExtent {
                footprint: Vec2::splat(hitbox.radius.0 as f32 * 2.0),
                height: hitbox.height.0 as f32,
            },
            StandingVfx::playing(actor_model.def().effects.clone()),
            Puppet {
                dressed,
                clips,
                graph,
                slots: Vec::new(),
                playing: None,
                blend: Seconds(0.0),
                tracks: Vec::new(),
                turn: Turn {
                    from: facing,
                    to: facing,
                    started: now,
                    lasts: Seconds(0.0),
                },
                held: BTreeMap::new(),
            },
        ));
        body::dress(world, entity, &files);
    }
}

/// What the bodies on `rig` play, gathered the first time one of them dresses.
fn rig_plays(world: &mut World, rig: &Arc<BodyRig>) -> Arc<RigPlays> {
    let key = Arc::as_ptr(rig) as usize;
    let made = world.get_resource_or_init::<RigClips>();
    if let Some(plays) = made.0.get(&key).and_then(|made| made.plays.clone()) {
        return plays;
    }
    let clips = (0..rig.clips.len()).map(|played| rig_clip(world, rig, played));
    let plays = Arc::new(RigPlays::of(rig, clips.collect()));
    if let Some(made) = world.resource_mut::<RigClips>().0.get_mut(&key) {
        made.plays = Some(plays.clone());
    }
    plays
}

/// The nodes of `entity`'s graph that play `parts`, in their order, while `tracks` play on it:
/// for each part the node that holds it, else one no track plays on, given the part, else a new
/// one. The animation is told of a graph it changed at once, rather than a frame on as it hears
/// of a changed asset by itself, so the frame that starts a clip plays it.
fn nodes_for(
    world: &mut World,
    entity: Entity,
    parts: &[Part],
    tracks: &[Track],
) -> Vec<AnimationNodeIndex> {
    let Some(puppet) = world.get::<Puppet>(entity) else {
        return Vec::new();
    };
    let (clips, graph) = (puppet.clips.clone(), puppet.graph.clone());
    let mut slots = puppet.slots.clone();
    let mut nodes = Vec::with_capacity(parts.len());
    let mut changed = false;
    for part in parts {
        if let Some((node, _)) = slots.iter().find(|(_, held)| held == part) {
            nodes.push(*node);
            continue;
        }
        let Some(clip) = clips.clips.get(part.played).cloned() else {
            continue;
        };
        let mut graphs = world.resource_mut::<Assets<AnimationGraph>>();
        let Some(mut graph) = graphs.get_mut(&graph) else {
            continue;
        };
        let idle = slots.iter_mut().find(|(node, _)| {
            !nodes.contains(node) && !tracks.iter().any(|track| track.node == *node)
        });
        let node = match idle {
            Some((node, held)) => {
                if let Some(playing) = graph.get_mut(*node) {
                    playing.node_type = AnimationNodeType::Clip(clip);
                    playing.mask = part.masked;
                }
                *held = *part;
                *node
            }
            None => {
                let root = graph.root;
                let node = graph.add_clip_with_mask(clip, part.masked, 1.0, root);
                slots.push((node, *part));
                node
            }
        };
        changed = true;
        nodes.push(node);
    }
    if changed {
        world.write_message(AssetEvent::Modified { id: graph.id() });
        if let Some(mut puppet) = world.get_mut::<Puppet>(entity) {
            puppet.slots = slots;
        }
    }
    nodes
}

/// A body's rig, once it stands, plays through its graph, and its layers take
/// its joints.
pub fn adopt_character(
    ready: On<RigReady>,
    content: Res<Content>,
    mut puppets: Query<(&mut Puppet, &Body)>,
    mut commands: Commands,
) {
    let Ok((mut puppet, body)) = puppets.get_mut(ready.entity) else {
        return;
    };
    let Some(player) = body.player() else {
        return;
    };
    commands
        .entity(player)
        .insert(AnimationGraphHandle(puppet.graph.clone()));
    puppet.playing = None;
    puppet.tracks.clear();
    let model = ActorModel::get(&content, puppet.dressed.appearance.body);
    match layering::layered(model, body.joints()) {
        Some(layers) => commands.entity(ready.entity).insert(layers),
        None => commands
            .entity(ready.entity)
            .remove::<(Layered, Layering)>(),
    };
}

/// A body kept off the ground by itself, rather than by what it rides or a move.
#[derive(Component)]
pub(crate) struct Hovering;

/// Shows every body that hovers as high as it keeps, and sunk to the ground once it is dead. One a
/// mount or a leap carries is as high as that has it.
pub fn hover(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let delta = Seconds(world.resource::<Time>().delta_secs());
    type OnItsOwn = (Without<Riding>, Without<Displacement>);
    let shown: Vec<(Entity, BodyId, RenderPosition, bool, Option<Aloft>)> = world
        .query_filtered::<(
            Entity,
            &Appearance,
            &RenderPosition,
            &RenderActor,
            Option<&Aloft>,
        ), OnItsOwn>()
        .iter(world)
        .map(|(entity, looks, at, shown, aloft)| {
            let dead = shown.action == Action::Dead;
            (entity, looks.body, *at, dead, aloft.copied())
        })
        .collect();
    for (entity, body, at, dead, aloft) in shown {
        let Some(hover) = body.get(&content).hovers else {
            continue;
        };
        let below = super::ground_under(world, entity).map_or(Meters(0.0), |ground| {
            let (stood, surface) = (ground.height_on(at.0, at.1), ground.surface_at(at.0));
            Meters(stood.0.max(surface.0))
        });
        let from = aloft.map_or(below + hover.height, |aloft| aloft.0);
        let feet = if dead {
            hover.sunk(from, below, delta)
        } else {
            hover.risen(from, below, delta)
        };
        world.entity_mut(entity).insert((Aloft(feet), Hovering));
    }
}

/// What a body was last posed from, and whether it stood still once posed: nothing about it eased
/// or played on with time. A body still in a pose whose inputs hold is not posed again.
#[derive(Component)]
struct Posed {
    inputs: PoseInputs,
    still: bool,
}

/// On a client, the motion it shows an actor play, and the moment it shows it until.
#[derive(Component, Clone, PartialEq)]
struct ShownPlaying {
    playing: Playing,
    until: UnixMillis,
}

/// The move a body going up or down a climb that is climbed makes over and over, as a rider
/// makes their seat's, and the way it faces there: up along the climb, whichever way it goes.
fn climbing(
    world: &World,
    content: &Content,
    actor: Entity,
    at: RenderPosition,
) -> Option<(MoveName, Radians)> {
    let climb = area::of_in(content, world, actor)?.climbed_at(at.stands())?;
    let cue = &climb.climbed()?.cue;
    Some((
        cue.clone(),
        Radians::of(climb.line.top.at - climb.line.foot.at),
    ))
}

/// The motion an actor is shown playing at the moment the client is showing: the one the server
/// told of once its start is shown, and until then, or once the server has taken it away, the
/// one shown before, up to its own end, the start of the next or the moment the server took it
/// away, whichever is first.
fn shown_playing(world: &mut World, actor: Entity, told: Option<&Playing>) -> Option<Playing> {
    let (Some(shown_now), Some(server_now)) = (time::shown_now(world), time::server_now(world))
    else {
        return told.cloned();
    };
    let was = world.get::<ShownPlaying>(actor).cloned();
    let held = match (told, was.clone()) {
        (Some(told), _) if told.started <= shown_now => Some(ShownPlaying {
            playing: told.clone(),
            until: told.ends,
        }),
        (Some(told), Some(held)) => Some(ShownPlaying {
            until: held.until.min(told.started),
            ..held
        }),
        (None, Some(held)) => Some(ShownPlaying {
            until: held.until.min(server_now),
            ..held
        }),
        (_, None) => None,
    }
    .filter(|held| shown_now < held.until);
    if held != was {
        let mut actor = world.entity_mut(actor);
        match held.clone() {
            Some(held) => actor.insert(held),
            None => actor.remove::<ShownPlaying>(),
        };
    }
    held.map(|held| held.playing)
}

/// Everything a body's pose is made of that can change from one frame to the next.
#[derive(Clone, PartialEq)]
struct PoseInputs {
    shown: RenderActor,
    at: RenderPosition,
    model: BodyId,
    size: BodySize,
    pose: Pose,
    attack_rate: PlaybackRate,
    speed: MetersPerSec,
    playing: Option<Playing>,
    blows: u32,
    saying: Option<Saying>,
    stance: Option<StanceId>,
    ground: Meters,
    holding: Vec<HandHold>,
    seated: Option<Seated>,
}

/// An actor as `pose` reads it before posing it.
type ShownActor = (
    Entity,
    RenderActor,
    RenderPosition,
    Actor,
    BodyId,
    BodySize,
    Option<Playing>,
);

/// Places every rig where its actor shows, turned the way it faces, playing the clip its stance
/// resolves for what it does, and sounds the cues its clip crosses.
pub fn pose(world: &mut World) {
    for sound in posed(world) {
        world.write_message(sound);
    }
}

pub(super) fn posed(world: &mut World) -> Vec<PlaySfx> {
    let origin = *world.resource::<RenderOrigin>();
    let content = world.resource::<Content>().clone();
    let now = time::uptime(world);
    let delta = Seconds(world.resource::<Time>().delta_secs());
    let shown: Vec<ShownActor> = world
        .query::<(
            Entity,
            &RenderActor,
            &RenderPosition,
            &Actor,
            &Appearance,
            Option<&Playing>,
        )>()
        .iter(world)
        .map(|(entity, shown, at, actor, appearance, playing)| {
            (
                entity,
                *shown,
                *at,
                actor.clone(),
                appearance.body,
                appearance.size,
                playing.cloned(),
            )
        })
        .collect();
    let saying = saying(world);
    let mut sounds = Vec::new();
    for (entity, shown, at, actor, model_id, size, playing) in shown {
        let model = ActorModel::get(&content, model_id);
        let easing = *model.easing();
        let stance = held::stance_of(world, entity);
        let ground = super::foot_height(world, entity, at.0);
        let climbing = climbing(world, &content, entity, at);
        let shown = match &climbing {
            Some((_, facing)) => RenderActor {
                facing: *facing,
                ..shown
            },
            None => shown,
        };
        let seated = world
            .get::<Seated>(entity)
            .cloned()
            .or_else(|| climbing.map(|(cue, _)| Seated(cue)));
        let playing = shown_playing(world, entity, playing.as_ref());
        let given = playing
            .as_ref()
            .filter(|playing| playing.motion.shows_on(shown.action));
        let blows = world.get::<Hurt>(entity).map_or(0, |hurt| hurt.0);
        let holding: Vec<HandHold> = world.get::<Puppet>(entity).map_or_else(Vec::new, |puppet| {
            puppet
                .held()
                .map(|(hand, hung, _)| (hand, hung.hold(&content)))
                .collect()
        });
        // Clips play in the stance the server plays them in, which the gear a mount carries keeps;
        // the poses a stance holds things in are drawn only by hands that hold them in the picture.
        let posed_stance = stance.filter(|_| {
            world
                .get::<Puppet>(entity)
                .is_none_or(|puppet| !puppet.lays_gear())
        });
        let inputs = PoseInputs {
            shown,
            at,
            model: model_id,
            size,
            pose: actor.pose,
            attack_rate: actor.attack_rate,
            speed: actor.speed,
            playing: playing.clone(),
            blows,
            saying: saying.get(&entity).cloned(),
            stance,
            ground,
            holding: holding.clone(),
            seated: seated.clone(),
        };
        if world
            .get::<Posed>(entity)
            .is_some_and(|posed| posed.still && posed.inputs == inputs)
        {
            continue;
        }
        if let Some(mut work) = world.get_resource_mut::<FrameWork>() {
            work.posed += 1;
        }
        let flinched = flinched(world, entity, blows, now);
        let flinch = Motion::Action(Action::Hurt);
        let flinch_pick = blows as usize % model.cell(stance, &flinch, actor.pose).clips.len();
        let flinching = given.is_none()
            && matches!(shown.action, Action::Idle | Action::Talk)
            && model.names(stance, Action::Hurt)
            && flinched.is_some_and(|since| {
                now - since
                    < model
                        .resolve(stance, &flinch, actor.pose, flinch_pick)
                        .length
            });
        let speech = saying.get(&entity);
        let gesture = speech
            .and_then(|speech| speech.gesture.as_ref())
            .filter(|_| given.is_none() && !flinching)
            .filter(|_| matches!(shown.action, Action::Idle | Action::Talk))
            .and_then(|(line, gesture, since)| {
                let gesture = Motion::Gesture(gesture.clone());
                let pick = line.index_u32() as usize
                    % model.cell(stance, &gesture, actor.pose).clips.len();
                let length = model.resolve(stance, &gesture, actor.pose, pick).length;
                (model.plays(stance, &gesture) && now - *since < length)
                    .then_some((*line, gesture, pick))
            });
        let talks = speech.is_some_and(|speech| speech.talking);
        let sits = seated
            .map(|seated| Motion::Move(seated.0))
            .filter(|sits| shown.action != Action::Dead && model.plays(stance, sits));
        let (motion, sitting) = match (given, &gesture, sits) {
            _ if flinching => (flinch, false),
            (Some(playing), ..) => (playing.motion.clone(), false),
            (None, Some((_, gesture, _)), _) => (gesture.clone(), false),
            (None, None, Some(sits)) => (sits, true),
            (None, None, None) if shown.action == Action::Talk && !talks => {
                (Motion::Action(Action::Idle), false)
            }
            // An attack shows only as the motion that makes it. Between word of one and its
            // shown start, a body that began an attack of its own would begin twice.
            (None, None, None) if shown.action == Action::Attack => {
                (Motion::Action(Action::Idle), false)
            }
            (None, None, None) => (Motion::Action(shown.action), false),
        };
        // A seat's move is made for as long as the body sits and a held one until its end, where
        // any other move is made once.
        let held = given.is_some_and(|playing| playing.repeats && playing.motion == motion);
        let once = motion.once() && !sitting && !held;
        let rate_of = |resolved: &Resolved| {
            if sitting {
                PlaybackRate(1.0)
            } else {
                model.rate(&motion, resolved, actor.attack_rate, actor.speed)
            }
        };
        let mut play = Play {
            motion: motion.clone(),
            pose: actor.pose,
            stance: stance.map(|stance| stance.raw()),
            started: given.map(|playing| playing.started),
            struck: flinching.then_some(blows),
            said: gesture.as_ref().map(|(line, ..)| *line),
            pick: 0,
            seated: sitting,
        };
        let state = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            play.hash(&mut hasher);
            hasher.finish()
        };
        let cell = model.cell(stance, &motion, actor.pose);
        let played_once = |pick| {
            let resolved = model.resolve(stance, &motion, actor.pose, pick);
            resolved.length / rate_of(&resolved)
        };
        let anywhere = |pick| {
            !model.in_step()
                && model
                    .resolve(stance, &motion, actor.pose, pick)
                    .cues
                    .is_empty()
        };
        let mut next = |last, rng: &mut Rng| cell.turn_after(last, rng);
        let looping_turns = !once && cell.clips.len() > 1;
        let loops = (!once).then_some(Loops {
            length: &played_once,
            anywhere: &anywhere,
            turns: looping_turns.then_some(&mut next as &mut NextTurn),
        });
        let playhead = Animator::advance(world, entity, state, now, loops);
        play.pick = match (given, &gesture) {
            _ if flinching => flinch_pick,
            (Some(playing), _) => playing.pick,
            (None, Some((_, _, pick))) => *pick,
            (None, None) => playhead.turn,
        };
        let resolved = model.resolve(stance, &motion, actor.pose, play.pick);
        let rate = rate_of(&resolved);
        let (repeat, begins) = if once {
            (RepeatAnimation::Never, Seconds(0.0))
        } else if cell.transits(play.pick) {
            (RepeatAnimation::Never, playhead.elapsed * rate.0)
        } else {
            let into = (playhead.elapsed.0 * rate.0).rem_euclid(resolved.length.0.max(1e-3));
            (RepeatAnimation::Forever, Seconds(into))
        };
        let stepped = {
            let prev = match playhead.previous {
                Previous::Continued(played) => Some(played),
                Previous::Unseen | Previous::Restarted => None,
            };
            let crossed = ActorModel::cues(&resolved, &motion, prev, playhead.elapsed, rate);
            let landing = given
                .filter(|playing| playing.motion == motion)
                .and_then(|playing| playing.sound);
            let ground = area::of(world, entity).filter(|_| !visibility::spectral(world, entity));
            let (sfx, stepped) = cue_sounds(&crossed, landing, ground, at.stands());
            sounds.extend(sfx);
            stepped
        };
        if let Ok((mut layered, layering)) = world
            .query::<(&mut Layered, &Layering)>()
            .get_mut(world, entity)
        {
            layering::drive(
                &mut layered,
                layering,
                shown.action,
                actor.pose,
                posed_stance,
                &holding,
                stepped,
            );
        }
        let resting = resolved
            .only
            .map(|_| model.resolve(stance, &Motion::Action(Action::Idle), actor.pose, 0));
        let Some(mut puppet) = world.get_mut::<Puppet>(entity) else {
            continue;
        };
        // A body that has played nothing yet has never been seen: it stands as it should at once,
        // where easing would show it turning, and rising from its rig's rest, as it appears.
        let fresh = puppet.playing.is_none();
        if puppet.turn.to != shown.facing {
            puppet.turn = Turn {
                from: if fresh {
                    shown.facing
                } else {
                    puppet.turn.shown(now)
                },
                to: shown.facing,
                started: now,
                lasts: easing.turn,
            };
        }
        let facing = puppet.turn.shown(now);
        let parts: Vec<Part> = {
            let clips = &puppet.clips;
            match (resolved.only, resting) {
                (Some(part), Some(resting)) => [
                    clips.part(resting.played, Some((part, false))),
                    clips.part(resolved.played, Some((part, true))),
                ]
                .into_iter()
                .flatten()
                .collect(),
                _ => clips.part(resolved.played, None).into_iter().collect(),
            }
        };
        let restart = puppet.playing.as_ref() != Some(&play);
        if restart {
            puppet.blend = match puppet.playing.as_ref() {
                None => Seconds(0.0),
                // Getting on a seat or off it puts the body there at once, so it takes or leaves
                // the seat's move at once too.
                Some(last) if last.seated != play.seated => Seconds(0.0),
                Some(last) if last.takes_turns_with(&play) => {
                    if cell.transits(last.pick) || cell.transits(play.pick) {
                        easing.crossfade
                    } else {
                        easing.shift
                    }
                }
                Some(last) if last.motion.rests() && play.motion.rests() => easing.rest,
                _ => easing.crossfade,
            };
            puppet.playing = Some(play);
        }
        let blend = puppet.blend;
        let player = world.get::<Body>(entity).and_then(Body::player);
        let scale = model.drawn_scale(size);
        if let Some(mut transform) = world.get_mut::<Transform>(entity) {
            transform.set_if_neq(Transform {
                translation: origin.world_point(at.0, ground),
                rotation: facing_rotation(facing),
                scale: Vec3::splat(scale),
            });
        }
        let Some(player) = player else {
            continue;
        };
        let Some(mut tracks) = world
            .get_mut::<Puppet>(entity)
            .map(|mut puppet| std::mem::take(&mut puppet.tracks))
        else {
            continue;
        };
        let wanted: Vec<AnimationNodeIndex> = if restart {
            nodes_for(world, entity, &parts, &tracks)
        } else {
            world.get::<Puppet>(entity).map_or_else(Vec::new, |puppet| {
                let held = |part| puppet.slots.iter().find(|(_, held)| held == part);
                parts
                    .iter()
                    .filter_map(held)
                    .map(|(node, _)| *node)
                    .collect()
            })
        };
        if let Some(mut animation) = world.get_mut::<AnimationPlayer>(player) {
            if restart {
                for track in &mut tracks {
                    track.target = 0.0;
                }
                for &node in &wanted {
                    let fresh = !tracks.iter().any(|track| track.node == node);
                    let active = animation.start(node);
                    active
                        .set_repeat(repeat)
                        .set_speed(rate.0)
                        .seek_to(begins.0);
                    if fresh {
                        active.set_weight(0.0);
                        tracks.push(Track {
                            node,
                            weight: 0.0,
                            target: 1.0,
                        });
                    }
                }
                for track in &mut tracks {
                    if wanted.contains(&track.node) {
                        track.target = 1.0;
                    }
                }
            }
            for track in &mut tracks {
                let step = if blend.0 > 0.0 {
                    delta.0 / blend.0
                } else {
                    1.0
                };
                track.weight = if track.target > track.weight {
                    (track.weight + step).min(track.target)
                } else {
                    (track.weight - step).max(track.target)
                };
                if let Some(active) = animation.animation_mut(track.node) {
                    active.set_weight(easing.curve.at(track.weight));
                    if wanted.contains(&track.node) {
                        active.set_speed(rate.0);
                    }
                }
            }
            for track in tracks
                .iter()
                .filter(|track| track.weight <= 0.0 && track.target <= 0.0)
            {
                animation.stop(track.node);
            }
            tracks.retain(|track| track.weight > 0.0 || track.target > 0.0);
        }
        let settled = tracks.iter().all(|track| track.weight == track.target);
        let Some(mut puppet) = world.get_mut::<Puppet>(entity) else {
            continue;
        };
        puppet.tracks = tracks;
        let turned = now - puppet.turn.started >= puppet.turn.lasts;
        let still = settled
            && turned
            && !restart
            && !flinching
            && gesture.is_none()
            && !looping_turns
            && resolved.cues.is_empty();
        world.entity_mut(entity).insert(Posed { inputs, still });
    }
    sounds
}

/// What each body says: whether a line it says still types, and the newest line it said with a
/// gesture, by the line, and when it began.
#[derive(Clone, PartialEq)]
struct Saying {
    talking: bool,
    gesture: Option<(Entity, GestureName, Seconds)>,
}

fn saying(world: &mut World) -> HashMap<Entity, Saying> {
    let mut saying: HashMap<Entity, Saying> = HashMap::new();
    for (line, said, typewriter) in world.query::<(Entity, &Said, &Typewriter)>().iter(world) {
        let body = saying.entry(said.by).or_insert(Saying {
            talking: false,
            gesture: None,
        });
        body.talking |= !typewriter.is_finished();
        if let Some(gesture) = &said.gesture
            && body
                .gesture
                .as_ref()
                .is_none_or(|(_, _, since)| *since < said.since)
        {
            body.gesture = Some((line, gesture.clone(), said.since));
        }
    }
    saying
}

/// When the body began to flinch at the newest blow it has seen land, keeping count of the blows.
fn flinched(world: &mut World, entity: Entity, blows: u32, now: Seconds) -> Option<Seconds> {
    let seen = world.get::<Flinch>(entity).copied();
    let flinch = match seen {
        Some(seen) if seen.blows == blows => return seen.since,
        Some(_) => Flinch {
            blows,
            since: Some(now),
        },
        None => Flinch { blows, since: None },
    };
    world.entity_mut(entity).insert(flinch);
    flinch.since
}

/// What a body standing at `at` on `ground` sounds for the cues of its clip it just `crossed`: each
/// cue's own sound, or `landing` at its apex and nothing else where what it plays lands with a
/// sound of its own, and the footstep of the ground under it when one puts a foot down, which it
/// also says.
pub fn cue_sounds(
    crossed: &[&Cue],
    landing: Option<SfxId>,
    ground: Option<&Area>,
    at: StoreyPos,
) -> (Vec<PlaySfx>, bool) {
    let stepped = crossed.iter().any(|cue| cue.step);
    let footstep = ground
        .filter(|_| stepped)
        .and_then(|ground| ground.at_hand().footstep_at(at));
    let sounds = crossed
        .iter()
        .filter_map(|cue| match &landing {
            Some(landing) => cue.apex.then_some(landing),
            None => cue.sound.as_ref(),
        })
        .copied()
        .chain(footstep)
        .map(|id| PlaySfx {
            id,
            place: SfxPlace::World(at.pos),
        })
        .collect();
    (sounds, stepped)
}

/// Hangs from each hand of a dressed rig the prop of what it shows, moved by the hand's and the
/// prop's grip, and takes it down the frame the hand empties. A two-hander hangs from the first or
/// the last hand it takes, as its stance holds it. Hands at work show their tool alone, from the
/// first of them, and so does a body a script put a prop in the hand of. An item a rider holds hangs from the mount's hand that carries it instead, while
/// a tool at work stays in the rider's hand, being used.
pub fn hang(world: &mut World) {
    let content = world.resource::<Content>().clone();
    type Dressed<'a> = (
        Entity,
        &'a Appearance,
        &'a Body,
        Option<&'a Held>,
        Option<&'a HandsAtWork>,
        Option<&'a Wielded>,
    );
    let dressed: Vec<(Entity, BodyId, BTreeMap<HandIndex, Hung>)> = world
        .query::<Dressed>()
        .iter(world)
        .filter(|(_, _, body, ..)| body.player().is_some())
        .map(|(entity, appearance, _, held, at_work, wielded)| {
            let model = ActorModel::get(&content, appearance.body);
            let tool = match (wielded, at_work) {
                (Some(wielded), _) => Some(Some(wielded.tool)),
                (None, Some(at_work)) => Some(at_work.tool),
                (None, None) => None,
            };
            let shown = match tool {
                Some(tool) => tool
                    .filter(|_| !model.hands().is_empty())
                    .map(|tool| (HandIndex(0), Hung::Tool(tool)))
                    .into_iter()
                    .collect(),
                None => held
                    .map(|held| hung(&content, model, &held.hands))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(hand, item)| (hand, Hung::Item(item)))
                    .collect(),
            };
            (entity, appearance.body, shown)
        })
        .collect();
    for (entity, model, wanted) in dressed {
        let model = ActorModel::get(&content, model);
        let places = mount::render::gear_places(world, entity);
        let laid_in = |hand: HandIndex, hung: Hung| {
            if !hung.rides_on_mount(&content) {
                return None;
            }
            let places = places.as_ref()?;
            let at = *places.hands.get(hand.index())?;
            Some((places.steed, ActorModel::get(&content, places.look), at))
        };
        let dealing = world.get::<Body>(entity).and_then(|body| {
            let hand = model.hands().first()?;
            Some(VfxHand(body.joint(&hand.joint.0)?))
        });
        if let Some(hand) = dealing
            && world.get::<VfxHand>(entity) != Some(&hand)
        {
            world.entity_mut(entity).insert(hand);
        }
        let (Some(puppet), Some(body)) = (world.get::<Puppet>(entity), world.get::<Body>(entity))
        else {
            continue;
        };
        let gone: Vec<(HandIndex, Entity)> = puppet
            .held
            .iter()
            .filter(|(hand, (hung, _, laid))| {
                wanted.get(hand) != Some(hung)
                    || *laid != laid_in(**hand, *hung).map(|(steed, ..)| steed)
            })
            .map(|(&hand, &(_, prop, _))| (hand, prop))
            .collect();
        let new: Vec<Hanging> = wanted
            .iter()
            .filter(|(hand, hung)| {
                let laid = laid_in(**hand, **hung).map(|(steed, ..)| steed);
                puppet.held.get(hand).map(|(held, _, on)| (held, *on)) != Some((hung, laid))
            })
            .filter_map(|(&hand, &hung)| match laid_in(hand, hung) {
                Some((steed, look, at)) => {
                    let mount_hand = &look.hands()[at];
                    let joint = world.get::<Body>(steed)?.joint(&mount_hand.joint.0)?;
                    Some(Hanging {
                        hand,
                        hung,
                        joint,
                        holder: look,
                        held_by: mount_hand,
                        laid: Some(steed),
                    })
                }
                None => {
                    let held_by = &model.hands()[hand.index()];
                    let joint = body.joint(&held_by.joint.0)?;
                    Some(Hanging {
                        hand,
                        hung,
                        joint,
                        holder: model,
                        held_by,
                        laid: None,
                    })
                }
            })
            .collect();
        for (hand, prop) in gone {
            if let Ok(prop) = world.get_entity_mut(prop) {
                prop.despawn();
            }
            if let Some(mut puppet) = world.get_mut::<Puppet>(entity) {
                puppet.held.remove(&hand);
            }
        }
        for Hanging {
            hand,
            hung,
            joint,
            holder,
            held_by,
            laid,
        } in new
        {
            let Some((look, grip)) = hung.look(&content) else {
                continue;
            };
            let placed = held_at(holder, held_by, &grip);
            let plumb = plumb_from(holder, held_by, &grip);
            let prop = world
                .spawn((
                    HeldPiece(entity),
                    ShowsProp(look),
                    placed,
                    Visibility::default(),
                    ChildOf(joint),
                ))
                .id();
            if let Some(plumb) = plumb {
                world.entity_mut(prop).insert(plumb);
            }
            if let Some(mut puppet) = world.get_mut::<Puppet>(entity) {
                puppet.held.insert(hand, (hung, prop, laid));
            }
        }
    }
}

/// A prop about to hang for a body's `hand`: what it shows, the joint it hangs from, held there as
/// `held_by` of `holder` holds it, on the mount's body `laid` when the body's mount carries it.
struct Hanging<'a> {
    hand: HandIndex,
    hung: Hung,
    joint: Entity,
    holder: &'a ActorModel,
    held_by: &'a Hand,
    laid: Option<Entity>,
}

/// The hand each item `shown` hangs its prop from on `model`: once per item, from the first or the
/// last hand it takes as its stance holds it, and only from hands the body has.
pub fn hung(
    content: &Content,
    model: &ActorModel,
    shown: &BTreeMap<HandIndex, ItemId>,
) -> BTreeMap<HandIndex, ItemId> {
    shown
        .iter()
        .filter(|&(&hand, &item)| {
            hand.index() < model.hands().len() && hangs_from(content, shown, hand, item)
        })
        .map(|(&hand, &item)| (hand, item))
        .collect()
}

/// Whether `item`'s prop hangs from `hand` among the hands that show it: an item spans as many
/// hands in a row as its stance takes, so the same item in hands beside each other is one item
/// held in both, or two of it held one apiece; it hangs from the first hand of its span, or the
/// last when its stance holds it there.
fn hangs_from(
    content: &Content,
    shown: &BTreeMap<HandIndex, ItemId>,
    hand: HandIndex,
    item: ItemId,
) -> bool {
    let Some(stance) = stance::of_item(content, item) else {
        return true;
    };
    let held_in = stance.get(content).held_in;
    let span = held_in.hands();
    let mut before = 0;
    while hand.0 > before && shown.get(&HandIndex(hand.0 - before - 1)) == Some(&item) {
        before += 1;
    }
    let at = before % span;
    at == if held_in.hangs_last() { span - 1 } else { 0 }
}

/// Where a prop held by `grip` sits under the joint of `hand` on `model`: moved and turned as the
/// hand and the grip say, and as big as it lies on the ground. A mirrored hand holds it as the
/// mirror image of the way the hands grips are fitted to hold it, mirrored again across the axis
/// it is its own mirror image across, which leaves it turned over, never inside out.
pub fn held_at(model: &ActorModel, hand: &Hand, grip: &Grip) -> Transform {
    let mut held = grip_frame(hand) * placed(&grip.offset, &grip.turn);
    if hand.mirrored {
        held *= Mat4::from_scale(match grip.symmetry {
            PropAxis::X => Vec3::new(-1.0, 1.0, 1.0),
            PropAxis::Y => Vec3::new(1.0, -1.0, 1.0),
            PropAxis::Z => Vec3::new(1.0, 1.0, -1.0),
        });
    }
    unscaled(model, hand) * Transform::from_matrix(held)
}

/// The frame a grip's move and turn are told in on `model`, in the frame of `hand`'s joint.
pub fn gripping_frame(model: &ActorModel, hand: &Hand) -> Mat4 {
    unscaled(model, hand).to_matrix() * grip_frame(hand)
}

/// What undoes how much the rig scales the hand's joint.
fn unscaled(model: &ActorModel, hand: &Hand) -> Transform {
    Transform::from_scale(Vec3::splat(1.0 / rest_scale(model, hand)))
}

/// How a prop held by `grip` hangs under the joint of `hand` on `model` when it hangs plumb: from
/// where the hand grips, as `held_at` lays it there.
pub fn plumb_from(model: &ActorModel, hand: &Hand, grip: &Grip) -> Option<Plumb> {
    matches!(grip.hold, Some(PropHold::Hangs(_))).then(|| Plumb {
        rigid: held_at(model, hand, grip),
        pivot: grip_frame(hand).w_axis.truncate() / rest_scale(model, hand),
    })
}

/// The grip frame of `hand` in its joint's frame, its +Z out of the back of the hand whether or
/// not the hand is mirrored.
pub fn grip_frame(hand: &Hand) -> Mat4 {
    let frame = placed(&hand.offset, &hand.turn);
    if hand.mirrored {
        frame * Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0))
    } else {
        frame
    }
}

/// A move and turn in a joint's frame: the turn's degrees about x, y and z in that order.
fn placed(offset: &LocalOffset, turn: &LocalTurn) -> Mat4 {
    let [x, y, z] = turn.array().map(f32::to_radians);
    Mat4::from_rotation_translation(
        Quat::from_euler(EulerRot::XYZ, x, y, z),
        Vec3::from(offset.array()),
    )
}

/// How much the rig scales the hand's joint at rest, which a prop held there undoes so it keeps the
/// size it has lying on the ground.
fn rest_scale(model: &ActorModel, hand: &Hand) -> f32 {
    let tree = &model.rig().tree;
    let Some(joint) = tree.named(&hand.joint.0) else {
        return 1.0;
    };
    let mut scale = 1.0;
    let mut at = Some(joint);
    while let Some(node) = at {
        scale *= tree.nodes[node].rest.scale.x;
        at = tree.nodes[node].parent;
    }
    if scale > 0.0 { scale } else { 1.0 }
}
