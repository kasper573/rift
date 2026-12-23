//! What a stage has a body do: an action, a resting pose or a way into or out of one, or anything
//! else the body plays by name.

use engine::systems::actor::body::{ENGINE_PLAYS, RESTING_PLAYS};
use engine::systems::actor::model::name_of_pose;
use engine::systems::actor::skeleton::{MoveName, PlayName};
use engine::systems::actor::stance::StanceId;
use engine::systems::actor::{Action, ActorModel, Motion, Pose};
use strum::VariantArray;

#[derive(Clone, Debug, PartialEq)]
pub struct PlayedMotion {
    pub motion: Motion,
    pub pose: Pose,
}

impl Default for PlayedMotion {
    fn default() -> PlayedMotion {
        PlayedMotion::of(Motion::Action(Action::Idle))
    }
}

impl PlayedMotion {
    pub fn of(motion: Motion) -> PlayedMotion {
        PlayedMotion {
            motion,
            pose: Pose::Idle,
        }
    }

    /// What a body plays under `name`.
    pub fn named(name: &PlayName) -> PlayedMotion {
        let action = Action::VARIANTS
            .iter()
            .find(|action| action.as_ref() == name.as_str());
        let pose = Pose::VARIANTS
            .iter()
            .find(|pose| **pose != Pose::Idle && name_of_pose(**pose) == name.as_str());
        match (action, pose) {
            (Some(action), _) => PlayedMotion::of(Motion::Action(*action)),
            (None, Some(pose)) => PlayedMotion {
                motion: Motion::Action(Action::Idle),
                pose: *pose,
            },
            (None, None) => PlayedMotion::of(Motion::Move(MoveName::new(name.as_str()))),
        }
    }

    /// Everything `model` can be shown doing in `stance`: every action, then every pose it holds
    /// with its ways in and out, then its moves and gestures.
    pub fn every(model: &ActorModel, stance: Option<StanceId>) -> Vec<PlayedMotion> {
        let actions = Action::VARIANTS.iter();
        let mut every: Vec<PlayedMotion> = actions
            .map(|action| PlayedMotion::of(Motion::Action(*action)))
            .collect();
        for &pose in Pose::VARIANTS.iter().filter(|pose| **pose != Pose::Idle) {
            if model.plays(stance, &Motion::Begin(pose)) {
                every.push(PlayedMotion::of(Motion::Begin(pose)));
            }
            if model.holds(stance, pose) {
                every.push(PlayedMotion {
                    motion: Motion::Action(Action::Idle),
                    pose,
                });
            }
            if model.plays(stance, &Motion::End(pose)) {
                every.push(PlayedMotion::of(Motion::End(pose)));
            }
        }
        let asked = model.play_names().into_iter();
        let asked = asked.filter(|name| {
            !ENGINE_PLAYS.contains(&name.as_str()) && !RESTING_PLAYS.contains(&name.as_str())
        });
        every.extend(asked.map(PlayedMotion::named));
        every
    }

    pub fn label(&self) -> String {
        match (&self.motion, self.pose) {
            (Motion::Action(Action::Idle), pose) if pose != Pose::Idle => pose.as_ref().to_owned(),
            (Motion::Action(action), _) => action.as_ref().to_owned(),
            (Motion::Move(name), _) => name.to_string(),
            (Motion::Gesture(name), _) => name.to_string(),
            (Motion::Begin(pose), _) => format!("going into {}", pose.as_ref()),
            (Motion::End(pose), _) => format!("coming out of {}", pose.as_ref()),
        }
    }
}
