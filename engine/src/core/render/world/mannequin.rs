//! A body standing in one clip that loops, or held at one moment of it: how a model turns on a
//! turntable and is scrubbed through the clips made for its rig. It wears nothing of the game's
//! mechanics; the actors the game plays are puppets.

use bevy::animation::RepeatAnimation;
use bevy::animation::graph::AnimationNodeIndex;
use bevy::animation::transition::AnimationTransitions;
use bevy::prelude::*;

use super::body::{Body, RigReady};
use crate::core::units::Seconds;

/// The clip a body stands in, and the moment of it the body is held at when it is not left to loop.
#[derive(Component, Clone, Debug)]
pub struct Mannequin {
    graph: Handle<AnimationGraph>,
    node: AnimationNodeIndex,
    hold: Option<Seconds>,
    clip: Handle<AnimationClip>,
    rests: bool,
}

impl Mannequin {
    pub fn clip(&self) -> &Handle<AnimationClip> {
        &self.clip
    }

    /// Lets the body stand as it is, its clip posing it no more, or play on: for a body seen from
    /// too far off to tell.
    pub fn rest(&mut self, rests: bool) {
        self.rests = rests;
    }

    pub fn rests(&self) -> bool {
        self.rests
    }

    /// Holds the body at `at` into its clip, or lets it loop again with `None`.
    pub fn hold(&mut self, at: Option<Seconds>) {
        self.hold = at;
    }
}

/// A mannequin playing `clip` on a loop, to spawn on a body.
pub fn mannequin(world: &mut World, clip: Handle<AnimationClip>) -> Mannequin {
    let mut graph = AnimationGraph::new();
    let node = graph.add_clip(clip.clone(), 1.0, graph.root);
    let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
    // Heard of by the animations at once, not the frame after, so the body stands in its clip as
    // soon as it plays it.
    world.write_message(AssetEvent::Modified { id: graph.id() });
    Mannequin {
        graph,
        node,
        hold: None,
        clip,
        rests: false,
    }
}

/// A mannequin's rig, once it stands, starts its clip.
pub(super) fn start(
    ready: On<RigReady>,
    mannequins: Query<(&Mannequin, &Body)>,
    mut commands: Commands,
) {
    let Ok((mannequin, body)) = mannequins.get(ready.entity) else {
        return;
    };
    let Some(player) = body.player() else {
        return;
    };
    let mut animation = AnimationPlayer::default();
    let mut transitions = AnimationTransitions::new();
    transitions
        .play(&mut animation, mannequin.node, std::time::Duration::ZERO)
        .set_repeat(RepeatAnimation::Forever);
    commands.entity(player).insert((
        animation,
        AnimationGraphHandle(mannequin.graph.clone()),
        transitions,
    ));
}

/// Every held mannequin stands at its moment; one let go loops on. One at rest is paused, and once
/// it was posed so it plays no graph, for a paused clip is worked out every frame like any other.
pub(super) fn hold(
    mannequins: Query<(&Mannequin, &Body)>,
    mut players: Query<(&mut AnimationPlayer, Has<AnimationGraphHandle>)>,
    mut commands: Commands,
) {
    for (mannequin, body) in &mannequins {
        let Some(player) = body.player() else {
            continue;
        };
        let Ok((mut animation, plays)) = players.get_mut(player) else {
            continue;
        };
        // A held one is paused before it was posed at its moment, so its pause doesn't tell that.
        let rests = mannequin.rests && mannequin.hold.is_none();
        if rests && !plays {
            continue;
        }
        if !plays {
            (commands.entity(player)).insert(AnimationGraphHandle(mannequin.graph.clone()));
        }
        let Some(active) = animation.animation_mut(mannequin.node) else {
            continue;
        };
        if rests {
            if active.is_paused() {
                commands.entity(player).remove::<AnimationGraphHandle>();
            }
            active.pause();
            continue;
        }
        match mannequin.hold {
            Some(at) => {
                active.seek_to(at.0).pause();
            }
            None => {
                active.resume();
            }
        }
    }
}
