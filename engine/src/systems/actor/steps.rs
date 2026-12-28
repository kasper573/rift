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
use crate::core::script::steps::plain_steps;
use crate::core::script::{
    Arrow, CLOSED, Dot, Entry, Expr, Failure, HandedOn, Hands, IF_UNABLE, Lowering, NEXT,
    RunnerKind, Says, ScriptOwner, StepDef, StepGroup, UnableReason, Vocabulary, Who, WhoAll,
    WhoOrInput, WordForm, WordSays,
};
use crate::core::units::PlaybackRate;
use crate::systems::actor::Action;
use crate::systems::area::prop::PropId;
use crate::systems::item::{Grip, ItemId};
use crate::systems::npc::NPC_RUNNER;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<AnimateStep>(
            "animate",
            StepGroup::Body,
            Says::new(
                "Animate",
                "Plays a move or a gesture of the body.",
                "*animate {who|@}* <{move}><{gesture}><, at speed {rate}><?at_rest , only at rest>, {wait|apex}",
            ).words(&[("wait", "apex", "go on when it lands"), ("wait", "end", "go on when it ends"), ("wait", "none", "go on at once")]),
        )
        .step::<PoseStep>(
            "pose",
            StepGroup::Body,
            Says::new(
                "Pose",
                "Sits, sleeps or rests, or ends the pose.",
                "*pose* {pose}<?ends , ending it><?wait , waiting for it>",
            ),
        )
        .step::<HoldPropStep>(
            "hold_prop",
            StepGroup::Body,
            Says::new(
                "Hold a prop",
                "Puts a prop in the hand.",
                "*hold prop* {prop}<, in the hand of {who}>",
            ),
        )
        .step::<StanceStep>(
            "stance",
            StepGroup::Body,
            Says::new(
                "Stance",
                "Has someone stand and move in a stance, or end the stance an earlier step gave.",
                "*stance* of *{who|@}*<: {stance}><~stance : back to the usual one>",
            ),
        )
        .step::<ChangeLookStep>(
            "change_look",
            StepGroup::Body,
            Says::new(
                "Change look",
                "Gives the creature another look, or other things in its hands.",
                "*change look*<, to {look}><, holding {holds}>",
            ),
        )
        .step::<OpenLookChangeStep>(
            "open_look_change",
            StepGroup::Open,
            Says::new(
                "Open a look change",
                "Lets someone change how they look.",
                "*open a look change* for *{who}*",
            ),
        )
        .word::<PresentWord>(
            "present",
            WordSays::new(WordForm::call(&["value"]), "Whether there is one"),
        )
        .word::<DistanceWord>(
            "distance",
            WordSays::new(WordForm::call(&["to"]), "Metres from its owner"),
        )
        .word::<MyTargetWord>(
            "my_target",
            WordSays::new(WordForm::Bare, "Whom the creature is fighting"),
        )
        .word::<IsNpcWord>(
            "is_npc",
            WordSays::new(WordForm::call(&[]), "Whether someone is a creature"),
        )
        .word::<WalkingWord>(
            "walking",
            WordSays::new(WordForm::call(&[]), "Whether someone walks"),
        );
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
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimateStep {
    #[schemars(transform = SchemaMark::Lacked.with("a move or a gesture"))]
    pub r#move: Option<MoveName>,
    pub gesture: Option<GestureName>,
    #[schemars(transform = SchemaMark::Blank.with("the attack speed"))]
    pub rate: Option<PlaybackRate>,
    #[schemars(extend("default" = false))]
    pub at_rest: Option<bool>,
    #[schemars(extend("default" = MoveWait::Apex))]
    pub wait: Option<MoveWait>,
    #[schemars(transform = SchemaMark::Blank.with("default"))]
    pub who: Option<WhoAll>,
}

impl StepDef for AnimateStep {
    fn dots() -> &'static [Dot] {
        Dot::ON_OR_UNABLE
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(CUT_SHORT).always()]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let motion = match (&self.r#move, &self.gesture) {
            (Some(name), None) if name.0 == ATTACK => Motion::Action(Action::Attack),
            (Some(name), None) => Motion::Move(name.clone()),
            (None, Some(gesture)) => Motion::Gesture(gesture.clone()),
            _ => {
                cx.fault("one of two", "a move or a gesture");
                return Entry::Through(Arrow::default());
            }
        };
        let effect = Animate {
            who: cx.whom_or_itself(&self.who),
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
        cx.failing(effect, CUT_SHORT)
    }
}

const CUT_SHORT: &[Failure] = &[(INTERRUPTED, UnableReason::Interruption)];

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoseStep {
    pub pose: Pose,
    #[schemars(extend("default" = false))]
    pub ends: Option<bool>,
    #[schemars(extend("default" = false))]
    pub wait: Option<bool>,
}

impl PoseStep {
    /// Whether it sets the pose of a creature, which nothing cuts short.
    fn is_set(&self, owner: RunnerKind) -> bool {
        owner == NPC_RUNNER && !self.ends.unwrap_or(false)
    }
}

impl StepDef for PoseStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(NEXT), Dot::Sometimes(IF_UNABLE)]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(CUT_SHORT).always()]
    }

    fn has_dot(&self, _dot: &str, owner: RunnerKind) -> bool {
        !self.is_set(owner)
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let wait = self.wait.unwrap_or(false);
        if self.is_set(cx.owner().kind) {
            return cx.effect(SetPose {
                pose: self.pose,
                wait,
                next: Arrow::default(),
            });
        }
        let effect = Animate {
            who: cx.whom_or_itself(&None::<Who>),
            motion: if self.ends.unwrap_or(false) {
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
        cx.failing(effect, CUT_SHORT)
    }
}

plain_steps! {
    HoldPropStep {
        prop: PropId,
        grip: Option<Grip>,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<Who>,
    } => |step, cx| Wield {
        who: cx.whom_or_itself(&step.who),
        prop: step.prop,
        grip: step.grip.unwrap_or_default(),
        next: Arrow::default(),
    };
    StanceStep {
        #[schemars(transform = SchemaMark::Blank.with("the usual one"))]
        stance: Option<StanceId>,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<Who>,
    } => |step, cx| SetStance {
        who: cx.whom_or_itself(&step.who),
        stance: step.stance,
        next: Arrow::default(),
    };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeLookStep {
    pub look: Option<LookDef>,
    pub holds: Option<Vec<ItemId>>,
}

impl StepDef for ChangeLookStep {
    fn owners() -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        if self.look.is_none() && self.holds.is_none() {
            cx.fault("one of two", "a look, or what it holds");
        }
        let mut entry = Entry::Through(cx.out(NEXT));
        if let Some(items) = &self.holds {
            let held = SetHeld {
                items: items.clone(),
                next: Arrow::default(),
            };
            entry = cx.effect_to(held, entry.arrow());
        }
        if let Some(look) = &self.look {
            let worn = SetAppearance {
                look: look.clone(),
                next: Arrow::default(),
            };
            entry = cx.effect_to(worn, entry.arrow());
        }
        entry
    }
}

/// The dot of a look that was changed.
const CHANGED: &str = "changed";

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenLookChangeStep {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<LookOptionKey>,
    pub first: Option<LookOptionKey>,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: Who,
}

impl StepDef for OpenLookChangeStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(CHANGED), Dot::Always(CLOSED)]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let effect = OpenLookChange {
            who: cx.whom(&self.who),
            opens: self.offers.clone(),
            first: self.first.clone(),
            changed: Arrow::default(),
            closed: Arrow::default(),
        };
        let changed = cx.out(CHANGED);
        let closed = cx.out(CLOSED);
        cx.answering(effect, changed, vec![(CLOSED, closed)])
    }
}

asking_words! {
    IsNpcWord {} gives Boolean => |_word, cx, of| Expr::query(IsNpc { actor: said(of) });
    WalkingWord {} gives Boolean => |_word, cx, of| Expr::query(Walking { actor: said(of) });
}

plain_words! {
    PresentWord { value: Box<WhoOrInput> } gives Boolean => |word, cx| {
        let given = word.value.as_value().and_then(|name| cx.value_given(name));
        match given {
            Some(given) => given,
            None => Expr::query(Present { actor: Box::new(cx.formula(&word.value)) }),
        }
    };
    DistanceWord { to: Box<Who> } gives Number => |word, cx| Expr::query(Distance {
        actor: Box::new(cx.formula(&word.to)),
        from: if cx.owner_has_body() { None } else { Some(Box::new(cx.itself())) },
    });
    MyTargetWord {} gives Actor => |_word, _cx| Expr::query(Target {});
}

/// Whom a word asks, for a query that always names them.
pub fn said(of: Option<Box<Expr>>) -> Box<Expr> {
    of.unwrap_or_else(|| Box::new(Expr::query(Subject {})))
}
