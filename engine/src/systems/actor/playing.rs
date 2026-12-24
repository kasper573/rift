use crate::core::script::Reach;
use crate::core::script::ReachDef;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::held::{self, ScriptedStance};
use super::model::Declared;
use super::skeleton::{GestureName, MoveName, PlayName};
use super::stance::StanceId;
use super::{Action, Actor, ActorModel, Appearance, Pose};
use crate::core::audio::playback::SfxId;
use crate::core::content::SchemaMark;
use crate::core::content::{Content, serial};
use crate::core::math::Rng;
use crate::core::script::{self, EffectCall, Expr, FlowKey, RunnerKind};
use crate::core::script::{
    Answer, Arrow, Compiler, EffectDef, EffectStep, NEXT, Owner, ScriptFault,
};
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::{Millis, PlaybackRate, Radians};
use crate::systems::aim::{self as effects};
use crate::systems::notification::Audience;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::stat::{self, StatKind};
use crate::systems::{movement, notification};

/// What an actor was told to perform: an engine action, or a move by name, which its stance turns
/// into a clip on its body.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Action(Action),
    Move(MoveName),
    /// Taking a pose: sitting down, lying down.
    Begin(Pose),
    /// Leaving a pose for idling: standing up.
    End(Pose),
    /// A gesture by name, such as a wave: made only by a body that plays something for it.
    Gesture(GestureName),
}

impl Motion {
    /// The action the actor shows while the motion plays: a move is an attack, taking or leaving
    /// a pose or gesturing is idling.
    pub fn action(&self) -> Action {
        match self {
            Motion::Action(action) => *action,
            Motion::Move(_) => Action::Attack,
            Motion::Begin(_) | Motion::End(_) | Motion::Gesture(_) => Action::Idle,
        }
    }

    /// Whether the motion shows while the actor does `action`: a gesture is made standing, idle or
    /// talking, and any other motion while the actor does what it shows.
    pub fn shows_over(&self, action: Action) -> bool {
        match self {
            Motion::Gesture(_) => matches!(action, Action::Idle | Action::Talk),
            _ => self.action() == action,
        }
    }

    /// Whether a body shown doing `action` can show the motion: one covering ground shows none,
    /// and one lying dead only its fall. A client asks it of the action it shows a body at, which
    /// runs behind the motion it was told of.
    pub fn shows_on(&self, action: Action) -> bool {
        !action.moves() && (action != Action::Dead || self.action() == Action::Dead)
    }

    /// Whether the actor stands at rest while the motion plays: idling, talking, gesturing, and
    /// taking or leaving a pose.
    pub fn rests(&self) -> bool {
        matches!(self.action(), Action::Idle | Action::Talk)
    }

    /// Whether the motion is a hit, which plays at the actor's attack speed and lands at its apex.
    pub fn strikes(&self) -> bool {
        self.action() == Action::Attack
    }

    /// Whether the motion's clip plays through once and holds its last moment, rather than looping:
    /// a hit lands once, a body falls once, sits down once, waves once.
    pub fn once(&self) -> bool {
        matches!(self, Motion::Begin(_) | Motion::End(_) | Motion::Gesture(_))
            || matches!(self.action(), Action::Attack | Action::Dead | Action::Hurt)
    }
}

/// A motion an actor was told to play, which of its cell's clips plays, and the moments its
/// clip lands and ends it. Replicated, so every client animates the same stroke from the same start.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Playing {
    pub motion: Motion,
    pub pick: usize,
    pub started: UnixMillis,
    pub apex: UnixMillis,
    pub ends: UnixMillis,
    /// What its landing sounds, in place of every sound its clip's cues would make.
    pub sound: Option<SfxId>,
    /// Whether its clip is made over and over until `ends`, where any other is made once: a move
    /// held for a time its clip does not set, which lands nowhere.
    pub repeats: bool,
}

/// The motion an actor last played and which of its cell's clips played, which the next play
/// of the same motion takes its turn after.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct LastPlayed {
    pub motion: Motion,
    pub pick: usize,
}

/// When the actor's last played action ended, or began when nothing was played: the moment the
/// attack delay counts from.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct LastAction {
    pub at: UnixMillis,
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct Awaited {
    flow: FlowKey,
    wait: Wait,
    apex_answered: bool,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    Apex,
    End,
}

/// Plays an action, or a move the actor's stance turns into a clip, waiting for its apex or end
/// when asked. An actor on its way somewhere stops where it is to play it. Played on several,
/// each plays it, and the wait is for the first of them.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("actor"))]
pub struct Animate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(flatten)]
    pub motion: Motion,
    /// Played only by those standing at rest: one walking or in the middle of another motion goes
    /// on with that, as a bystander does who is given something to do.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub at_rest: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sfx: Option<SfxId>,
    /// How fast it plays. Left out, at the actor's attack speed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<PlaybackRate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<Wait>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    /// Taken when the action can't play or is cut short.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub interrupted: Arrow,
}

/// The output a script waiting on an action takes when the action is cut short.
pub const INTERRUPTED: &str = "interrupted";

impl EffectDef for Animate {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next, INTERRUPTED => interrupted);
    fn fails(&self) -> &'static [&'static str] {
        &[INTERRUPTED]
    }
    fn pauses(&self) -> bool {
        self.wait.is_some()
    }
    fn keeps_box(&self) -> bool {
        true
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all(cx, &self.who)?;
        let asked = match &self.motion {
            Motion::Move(name) => Some(PlayName::from(name)),
            Motion::Gesture(name) => Some(PlayName::from(name)),
            _ => None,
        };
        if let Some(name) = &asked
            && let Some(problem) = Declared::problem(cx.content, name)
        {
            return Err(ScriptFault::new(problem.rule, problem.told()));
        }
        if self.wait == Some(Wait::Apex)
            && let Motion::Move(name) = &self.motion
            && let Some(problem) = Declared::never_lands(cx.content, &name.into())
        {
            return Err(ScriptFault::new(problem.rule, problem.told()));
        }
        if self.rate.is_some_and(|rate| rate.0 <= 0.0) {
            return Err(ScriptFault::new(
                "out of range",
                "a motion plays at a rate above 0",
            ));
        }
        let (motion, sfx, rate, wait) = (self.motion.clone(), self.sfx, self.rate, self.wait);
        let at_rest = self.at_rest;
        Ok(Box::new(move |world, flow, cx| {
            let actors = effects::aimed_all(world, cx, &who);
            let started = cx.moment(world);
            let mut cut = actors.is_empty();
            let mut first = None;
            for actor in actors {
                let busy = movement::moving(world, actor) || playing(world, actor);
                if !plays(world, actor, &motion) || (at_rest && busy) {
                    continue;
                }
                let speed = rate.unwrap_or_else(|| attack_speed(world, actor));
                if play_from(world, actor, motion.clone(), None, speed, None, started).is_none() {
                    cut = true;
                    continue;
                }
                movement::halt(world, actor);
                if let Some(sfx) = sfx {
                    let all = Audience::Everyone;
                    notification::play_sound_at(world, Some(actor), cx.subject, sfx, all, started);
                }
                first.get_or_insert(actor);
            }
            let Some(actor) = first else {
                return if cut {
                    EffectStep::Output(INTERRUPTED)
                } else {
                    EffectStep::Done
                };
            };
            let Some(wait) = wait else {
                return EffectStep::Done;
            };
            world.entity_mut(actor).insert(Awaited {
                flow,
                wait,
                apex_answered: false,
            });
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Animates)]
    }
}

/// Starts a motion on an actor, facing `toward` when given, timed by the clip its stance resolves
/// it to on its body, at its attack speed. A new motion replaces one still playing, which then never
/// lands.
pub fn play(
    world: &mut World,
    actor: Entity,
    motion: Motion,
    toward: Option<Radians>,
) -> Option<Playing> {
    let speed = attack_speed(world, actor);
    play_at(world, actor, motion, toward, speed, None)
}

/// [`play`], at a speed of the caller's choosing in place of the actor's attack speed, landing
/// with `sound`, when given, in place of the sounds of its clip.
pub fn play_at(
    world: &mut World,
    actor: Entity,
    motion: Motion,
    toward: Option<Radians>,
    speed: PlaybackRate,
    sound: Option<SfxId>,
) -> Option<Playing> {
    let now = world.resource::<WallClock>().now;
    play_from(world, actor, motion, toward, speed, sound, now)
}

/// Has an actor make a move over and over until `until`, in place of once: a move held for a
/// time its clip does not set, as a cast's is. It lands nowhere.
pub fn hold(world: &mut World, actor: Entity, motion: Motion, until: UnixMillis) {
    let now = world.resource::<WallClock>().now;
    let Some(played) = play_from(world, actor, motion, None, PlaybackRate(1.0), None, now) else {
        return;
    };
    world.entity_mut(actor).insert(Playing {
        apex: until,
        ends: until,
        repeats: true,
        ..played
    });
}

/// [`play_at`], begun at `started`: the moment of the script that plays it, which may lie a
/// little before the tick that runs the script.
fn play_from(
    world: &mut World,
    actor: Entity,
    motion: Motion,
    toward: Option<Radians>,
    speed: PlaybackRate,
    sound: Option<SfxId>,
    started: UnixMillis,
) -> Option<Playing> {
    let content = world.resource::<Content>().clone();
    let stance = held::stance_of(world, actor);
    let model = ActorModel::get(&content, world.get::<Appearance>(actor)?.body);
    let last = world
        .get::<LastPlayed>(actor)
        .filter(|last| last.motion == motion)
        .map(|last| last.pick);
    let pick = model
        .cell(stance, &motion, Pose::Idle)
        .after(last, &mut world.resource_mut::<Rng>());
    let mut component = world.get_mut::<Actor>(actor)?;
    let facing = toward.unwrap_or(component.facing);
    super::set_facing(&mut component, facing, motion.action());
    component.attack_rate = speed;
    let timing = model.timing(stance, &motion, pick, speed);
    let playing = Playing {
        motion,
        pick,
        started,
        apex: started.after(timing.apex),
        ends: started.after(timing.duration),
        sound,
        repeats: false,
    };
    interrupt(world, actor);
    world.entity_mut(actor).insert((
        playing.clone(),
        LastPlayed {
            motion: playing.motion.clone(),
            pick,
        },
    ));
    Some(playing)
}

/// Puts an actor in a stance with nothing in its hands, or out of the one a script put it in.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("actor"))]
pub struct SetStance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    /// None takes the actor out of the stance a script put it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stance: Option<StanceId>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for SetStance {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim(cx, &self.who)?;
        let stance = self.stance;
        Ok(Box::new(move |world, _, cx| {
            for actor in effects::aimed_all(world, cx, &who) {
                let mut entity = world.entity_mut(actor);
                match stance {
                    Some(stance) => {
                        entity.insert(ScriptedStance(stance));
                    }
                    None => {
                        entity.remove::<ScriptedStance>();
                    }
                }
            }
            EffectStep::Done
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Animates)]
    }
}

/// Puts the npc in a pose, or back to idling, through the clip it plays on the way into the new
/// pose or out of the old one, waiting for that clip to play through when asked. A pose without such
/// a clip is taken or left at once.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("actor"))]
pub struct SetPose {
    pub pose: Pose,
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for SetPose {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn pauses(&self) -> bool {
        self.wait
    }
    fn compile<'c>(&'c self, _cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let (pose, wait) = (self.pose, self.wait);
        Ok(Box::new(move |world, flow, cx| {
            let Some(actor) = cx.owner else {
                return EffectStep::Done;
            };
            match pose_to(world, actor, pose) {
                Some(_) if wait => {
                    world.entity_mut(actor).insert(Awaited {
                        flow,
                        wait: Wait::End,
                        apex_answered: false,
                    });
                    EffectStep::Pause
                }
                _ => EffectStep::Done,
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Animates)]
    }
}

/// Puts an actor in `pose`, playing the clip that takes it, or else the one that leaves the pose
/// it was in, when it has one.
pub fn pose_to(world: &mut World, actor: Entity, pose: Pose) -> Option<Playing> {
    let content = world.resource::<Content>().clone();
    let stance = held::stance_of(world, actor);
    let model = ActorModel::get(&content, world.get::<Appearance>(actor)?.body);
    let mut component = world.get_mut::<Actor>(actor)?;
    let from = std::mem::replace(&mut component.pose, pose);
    if from == pose {
        return None;
    }
    let shift = [Motion::Begin(pose), Motion::End(from)]
        .into_iter()
        .find(|motion| model.plays(stance, motion))?;
    play(world, actor, shift, None)
}

/// Whether an actor's body has a clip for `motion` in its stance: one with none never gestures.
pub fn plays(world: &World, actor: Entity, motion: &Motion) -> bool {
    let content = world.resource::<Content>();
    world.get::<Appearance>(actor).is_some_and(|appearance| {
        ActorModel::get(content, appearance.body).plays(held::stance_of(world, actor), motion)
    })
}

pub fn playing(world: &World, actor: Entity) -> bool {
    world.get::<Playing>(actor).is_some()
}

pub fn progress(world: &mut World, playing: &mut QueryState<Entity, With<Playing>>) {
    let now = world.resource::<WallClock>().now;
    let actors: Vec<Entity> = playing.iter(world).collect();
    for actor in actors {
        let Some(played) = world.get::<Playing>(actor).cloned() else {
            continue;
        };
        if stat::is_dead(world, actor) || movement::moving(world, actor) {
            interrupt(world, actor);
            world.entity_mut(actor).insert(LastAction { at: now });
            continue;
        }
        if now >= played.apex
            && let Some(mut awaited) = world.get_mut::<Awaited>(actor)
            && awaited.wait == Wait::Apex
            && !awaited.apex_answered
        {
            awaited.apex_answered = true;
            let flow = awaited.flow;
            script::answer_at(world, flow, Answer::Output(NEXT), played.apex);
        }
        if now >= played.ends {
            world
                .entity_mut(actor)
                .remove::<Playing>()
                .insert(LastAction { at: played.ends });
            settle_awaited(world, actor, NEXT, played.ends);
        }
    }
}

/// Cuts short what an actor plays where that is `motion`, which then never lands. The actor is
/// left idle, whenever in the tick the cut is made: one still shown at the motion's action with
/// nothing to play would be seen to begin that action anew.
pub fn cut(world: &mut World, actor: Entity, motion: &Motion) {
    if world
        .get::<Playing>(actor)
        .is_some_and(|playing| playing.motion == *motion)
    {
        cut_short(world, actor);
    }
}

/// Cuts short whatever the actor plays, as [`cut`] does.
pub fn cut_short(world: &mut World, actor: Entity) {
    let Some(motion) = world
        .get::<Playing>(actor)
        .map(|playing| playing.motion.clone())
    else {
        return;
    };
    let now = world.resource::<WallClock>().now;
    interrupt(world, actor);
    world.entity_mut(actor).insert(LastAction { at: now });
    if let Some(mut shown) = world.get_mut::<Actor>(actor)
        && shown.action == motion.action()
    {
        super::set_action(&mut shown, Action::Idle);
    }
}

/// Cuts short what the actor plays for a script of `owner`'s that waits on it, or with no script
/// waiting on it: what another owner's script waits on plays on.
pub fn cut_for(world: &mut World, actor: Entity, owner: Owner) {
    let waited_by = world
        .get::<Awaited>(actor)
        .map(|awaited| awaited.flow.owner);
    if waited_by.is_none_or(|waits| waits == owner) {
        cut_short(world, actor);
    }
}

/// Whether the actor may begin another action: nothing playing, and the attack delay over.
pub fn ready(world: &World, actor: Entity) -> bool {
    if playing(world, actor) {
        return false;
    }
    let now = world.resource::<WallClock>().now;
    let delay = Millis(stat::effective(world, actor, StatKind::AttackDelay));
    world
        .get::<LastAction>(actor)
        .is_none_or(|last| now.since(last.at) >= delay.seconds())
}

fn interrupt(world: &mut World, actor: Entity) {
    world.entity_mut(actor).remove::<Playing>();
    let now = world.resource::<WallClock>().now;
    settle_awaited(world, actor, INTERRUPTED, now);
}

/// An action's end, at the moment `at`, answers the script still waiting on it: one that waited
/// for the end, or one that waited for an apex that never came.
fn settle_awaited(world: &mut World, actor: Entity, output: &'static str, at: UnixMillis) {
    if let Some(awaited) = world.entity_mut(actor).take::<Awaited>()
        && (awaited.wait == Wait::End || !awaited.apex_answered)
    {
        script::answer_at(world, awaited.flow, Answer::Output(output), at);
    }
}

fn attack_speed(world: &World, actor: Entity) -> PlaybackRate {
    PlaybackRate(stat::effective(world, actor, StatKind::AttackSpeed))
}

/// A script that may play an animation on an actor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animates;

impl ReachDef for Animates {}
