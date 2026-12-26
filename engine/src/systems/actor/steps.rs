//! What a thing does with bodies: how they move, stand, look and hold things.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::Pose;
use super::appearance::SetAppearance;
use super::held::{SetHeld, Wield};
use super::look_change::OpenLookChange;
use super::look_def::LookDef;
use super::playing::{Animate, INTERRUPTED, Motion, SetPose, SetStance, Wait};
use super::query::{Distance, IsNpc, Present, Subject, Target, Walking};
use super::skeleton::{GestureName, LookOptionKey, MoveName};
use super::stance::StanceId;
use crate::core::content::SchemaMark;
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::steps::{failing_steps, plain_steps};
use crate::core::script::{
    After, Arrow, CLOSED, Else, Expr, FallsOn, Lowering, RunnerKind, StepDef, Steps, Vocabulary,
    Who, WhoAll, WhoOrInput, Why,
};
use crate::core::units::PlaybackRate;
use crate::systems::actor::Action;
use crate::systems::area::prop::PropId;
use crate::systems::item::{Grip, ItemId};
use crate::systems::npc::NPC_RUNNER;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<AnimateStep>("animate")
        .step::<PoseStep>("pose")
        .step::<HoldPropStep>("hold_prop")
        .step::<StanceStep>("stance")
        .step::<ChangeLookStep>("change_look")
        .step::<OpenLookChangeStep>("open_look_change")
        .word::<PresentWord>("present")
        .word::<DistanceWord>("distance")
        .word::<MyTargetWord>("my_target")
        .word::<IsNpcWord>("is_npc")
        .word::<WalkingWord>("walking");
}

/// What a step that plays a move waits for.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MoveWait {
    Apex,
    End,
    None,
}

const ATTACK: &str = "attack";

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimateStep {
    #[schemars(transform = SchemaMark::Lacked.with("a move or a gesture"))]
    pub r#move: Option<MoveName>,
    pub gesture: Option<GestureName>,
    pub rate: Option<PlaybackRate>,
    pub at_rest: Option<bool>,
    pub wait: Option<MoveWait>,
    pub who: Option<WhoAll>,
    pub r#else: Option<Else>,
}

impl StepDef for AnimateStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Me)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let motion = match (&self.r#move, &self.gesture) {
            (Some(name), None) if name.0 == ATTACK => Motion::Action(Action::Attack),
            (Some(name), None) => Motion::Move(name.clone()),
            (None, Some(gesture)) => Motion::Gesture(gesture.clone()),
            _ => {
                cx.fault("one of two", "a move or a gesture");
                return after;
            }
        };
        let effect = Animate {
            who: cx.who(&self.who),
            motion,
            at_rest: self.at_rest.unwrap_or(false),
            sfx: None,
            rate: self.rate,
            wait: match self.wait.unwrap_or(MoveWait::Apex) {
                MoveWait::Apex => Some(Wait::Apex),
                MoveWait::End => Some(Wait::End),
                MoveWait::None => None,
            },
            next: Arrow::default(),
            interrupted: Arrow::default(),
        };
        cx.failing(effect, &after, &self.r#else, CUT_SHORT)
    }

    fn lists(&self) -> Vec<&Steps> {
        Else::lists(&self.r#else)
    }
}

const CUT_SHORT: &[(&str, Why)] = &[(INTERRUPTED, Why::CalledAway)];

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoseStep {
    pub pose: Pose,
    pub ends: Option<bool>,
    pub wait: Option<bool>,
    pub r#else: Option<Else>,
}

impl StepDef for PoseStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Me)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let ends = self.ends.unwrap_or(false);
        let wait = self.wait.unwrap_or(false);
        if cx.owner().kind == NPC_RUNNER && !ends {
            if self.r#else.is_some() {
                cx.fault("never fails", "taking a pose is never cut short");
            }
            let effect = SetPose {
                pose: self.pose,
                wait,
                next: Arrow::default(),
            };
            return cx.effect(effect, &after);
        }
        let effect = Animate {
            who: cx.who(&None::<Who>),
            motion: if ends {
                Motion::End(self.pose)
            } else {
                Motion::Begin(self.pose)
            },
            at_rest: false,
            sfx: None,
            rate: None,
            wait: wait.then_some(Wait::End),
            next: Arrow::default(),
            interrupted: Arrow::default(),
        };
        cx.failing(effect, &after, &self.r#else, CUT_SHORT)
    }

    fn lists(&self) -> Vec<&Steps> {
        Else::lists(&self.r#else)
    }
}

plain_steps! {
    HoldPropStep { prop: PropId, grip: Option<Grip>, who: Option<Who> } falls on Me => |step, cx| Wield {
        who: cx.who(&step.who),
        prop: step.prop,
        grip: step.grip.unwrap_or_default(),
        next: Arrow::default(),
    };
    StanceStep { stance: Option<StanceId>, who: Option<Who> } falls on Me => |step, cx| SetStance {
        who: cx.who(&step.who),
        stance: step.stance,
        next: Arrow::default(),
    };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeLookStep {
    pub look: Option<LookDef>,
    pub holds: Option<Vec<ItemId>>,
}

impl StepDef for ChangeLookStep {
    fn owners() -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        if self.look.is_none() && self.holds.is_none() {
            cx.fault("one of two", "a look, or what it holds");
        }
        let after = match &self.holds {
            Some(items) => cx.effect(
                SetHeld {
                    items: items.clone(),
                    next: Arrow::default(),
                },
                &after,
            ),
            None => after,
        };
        match &self.look {
            Some(look) => cx.effect(
                SetAppearance {
                    look: look.clone(),
                    next: Arrow::default(),
                },
                &after,
            ),
            None => after,
        }
    }
}

failing_steps! {
    OpenLookChangeStep {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        offers: Vec<LookOptionKey>,
        first: Option<LookOptionKey>,
        who: Option<Who>,
    } falls on Them fails [(CLOSED, Why::Declined)] => |step, cx| OpenLookChange {
        who: cx.who(&step.who),
        opens: step.offers.clone(),
        first: step.first.clone(),
        changed: Arrow::default(),
        closed: Arrow::default(),
    };
}

asking_words! {
    IsNpcWord {} gives Boolean => |_word, cx, of| Expr::query(IsNpc { actor: said(of) });
    WalkingWord {} gives Boolean => |_word, cx, of| Expr::query(Walking { actor: said(of) });
}

plain_words! {
    PresentWord { value: Box<WhoOrInput> } gives Boolean => |word, cx| match word.value.as_input() {
        Some(input) => cx.input_given(input),
        None => Expr::query(Present { actor: Box::new(cx.formula(&word.value)) }),
    };
    DistanceWord { to: Box<Who> } gives Number => |word, cx| Expr::query(Distance {
        actor: Box::new(cx.formula(&word.to)),
        from: if cx.owner_has_body() { None } else { Some(Box::new(cx.me())) },
    });
    MyTargetWord {} gives Actor => |_word, _cx| Expr::query(Target {});
}

/// Whom a word asks, for a query that always names them.
pub fn said(of: Option<Box<Expr>>) -> Box<Expr> {
    of.unwrap_or_else(|| Box::new(Expr::query(Subject {})))
}
