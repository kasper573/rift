//! What the nodes of a script may be, as the mechanic each is about declares it: the triggers that
//! begin it, the steps they lead to, and the rows that hold for as long as a state lasts.

use std::any::Any;
use std::collections::BTreeMap;

use super::behaviour::{DiagramPos, NodeKey};
use super::formula::UnableReason;
use super::handed::{HandedOn, Hands};
use super::kinds::{SaysAlike, registered_kind, registered_row};
use super::lower::{Entry, Facts, Lowering};
use super::vocabulary::Vocabulary;
use super::written::Stated;
use super::{Arrow, Choice, DialogueLine, NEXT, RunnerKind, ScriptEffect, ScriptEvent, Variable};
use crate::core::content::Content;

/// The thing whose script it is, as its nodes come to know it.
pub struct ScriptOwner<'o> {
    pub content: &'o Content,
    pub kind: RunnerKind,
    pub facts: &'o Facts,
    /// What it is told each time its script begins, as a command is what was typed after it.
    pub inputs: &'o BTreeMap<String, Variable>,
}

/// A way the nodes of a kind lead on by, told before one of them is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    /// Every node of the kind has it.
    Always(&'static str),
    /// A node has it or not by what its fields say.
    Sometimes(&'static str),
    /// One for each thing of a list it holds, which says itself where it leads: the pointer of the
    /// list from the node's body.
    Each(&'static str),
}

impl Dot {
    /// The only way most steps go on by.
    pub const ON: &'static [Dot] = &[Dot::Always(NEXT)];
    /// The ways a step goes on by that may be unable to do what it says.
    pub const ON_OR_UNABLE: &'static [Dot] = &[Dot::Always(NEXT), Dot::Always(super::IF_UNABLE)];
}

/// One thing a script does, or a way it goes.
///
/// What a thing does with its own body, as it turns or uses a skill, needs nobody named: the thing
/// whose script it is does it unless the step says who. What is done to someone, as they are given
/// an item or are hurt, always says to whom.
pub trait StepDef: dyn_clone::DynClone + SaysAlike + Any + Send + Sync {
    /// The kinds of owner the step is for; every kind when it names none.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized,
    {
        &[]
    }

    /// The dots its nodes lead on by, the one they take when all goes well first.
    fn dots() -> &'static [Dot]
    where
        Self: Sized,
    {
        Dot::ON
    }

    /// What its nodes hand on in a script of `owner`.
    fn hands(_owner: &ScriptOwner) -> Vec<Hands>
    where
        Self: Sized,
    {
        Vec::new()
    }

    /// What a node that the game can't read yet hands on, by what of it is `stated`: what every
    /// node of its kind does, where its fields tell of no more.
    fn hands_so_far(_stated: &Stated, owner: &ScriptOwner) -> Vec<HandedOn>
    where
        Self: Sized,
    {
        always(Self::hands(owner))
    }

    /// Whether the node has the dot `dot`, one of those its kind has sometimes.
    fn has_dot(&self, _dot: &str, _owner: RunnerKind) -> bool {
        true
    }

    /// The ways its own fields lead on by, as each answer of a line does.
    fn ways(&self) -> Vec<HeldWay<'_>> {
        Vec::new()
    }

    /// What the node hands on that only its fields tell the names of.
    fn hands_by_fields(&self, _owner: &ScriptOwner) -> Vec<HandedOn> {
        Vec::new()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry;

    /// What it says in a talk, when it says anything there: lines that lead to each other are shown
    /// as one.
    fn spoken(&self, _cx: &mut Lowering) -> Option<Spoken> {
        None
    }
}

dyn_clone::clone_trait_object!(StepDef);

/// A way that leads on from a field of a node.
pub struct HeldWay<'s> {
    /// Where what leads on by it stands in what the node says.
    pub pointer: String,
    pub to: Option<&'s NodeKey>,
    /// The bends of its wire, which stay with what leads on by it wherever that is moved.
    pub bends: &'s [DiagramPos],
}

impl HeldWay<'_> {
    /// Where the way says where it leads, in what the node says.
    pub fn to_pointer(&self) -> String {
        format!("{}/{TO}", self.pointer)
    }
}

/// The field each thing a node lists says in where it leads.
pub(super) const TO: &str = "to";

/// What a node says in a talk: a line, the answers to it, or both.
pub struct Spoken {
    pub line: Option<DialogueLine>,
    pub answers: Vec<Choice>,
    /// What saves call the line, where its words are not to tell.
    pub id: Option<String>,
    /// What the line says, for a name of its own where it has no id.
    pub words: String,
}

/// What happens for a script to begin, as the mechanic that tells of it declares it.
pub trait TriggerDef: dyn_clone::DynClone + SaysAlike + Any + Send + Sync {
    /// The kinds of owner that have the trigger: none where it only begins a part of a routine.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized;

    /// Whether `owner`, of a kind that has the trigger, has it too, where not all of the kind do.
    fn is_of(_owner: &ScriptOwner) -> bool
    where
        Self: Sized,
    {
        true
    }

    /// What its nodes hand on in a script of `owner`.
    fn hands(_owner: &ScriptOwner) -> Vec<Hands>
    where
        Self: Sized,
    {
        Vec::new()
    }

    /// What a node that the game can't read yet hands on, by what of it is `stated`: what every
    /// node of its kind does, where its fields tell of no more.
    fn hands_so_far(_stated: &Stated, owner: &ScriptOwner) -> Vec<HandedOn>
    where
        Self: Sized,
    {
        always(Self::hands(owner))
    }

    /// The event the trigger answers for its owner, which has it.
    fn event(&self, owner: &ScriptOwner) -> Result<ScriptEvent, NoTrigger>;

    /// Whether the node hands on `name`, one of the values its kind hands on sometimes.
    fn hands_it(&self, _name: &str) -> bool {
        true
    }

    /// What goes before the first step.
    fn before(&self, _cx: &mut Lowering, first: Arrow) -> Arrow {
        first
    }
}

dyn_clone::clone_trait_object!(TriggerDef);

/// Why a trigger answers nothing for its owner, which has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoTrigger {
    /// It lacks a value there.
    Needs(&'static str),
    /// It says something in the field that means nothing there.
    Unmeant(&'static str),
}

/// What an owner holds for as long as its state lasts, as the mechanic it is about declares it.
pub trait RowDef: dyn_clone::DynClone + SaysAlike + Any + Send + Sync {
    /// The kinds of owner the row is for; every kind something lasts on when it names none.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized,
    {
        &[]
    }

    fn lower(&self, cx: &mut Lowering) -> ScriptEffect;

    /// What the formula of its field `field` is told beside what it asks its owner.
    fn tells(&self, _field: &str) -> Vec<HandedOn> {
        Vec::new()
    }

    /// What saves call the row, where its place is not to tell.
    fn id(&self) -> Option<&str> {
        None
    }
}

dyn_clone::clone_trait_object!(RowDef);

registered_kind! {
    /// A step of any registered kind.
    Step of StepDef, kinds steps
}

registered_kind! {
    /// A trigger of any registered kind.
    Trigger of TriggerDef, kinds triggers
}

registered_row! {
    /// A row of any registered kind that holds for as long as its owner's state lasts.
    WhileRow of RowDef, kinds rows, called "a row"
}

impl Step {
    /// The dots the node leads on by where its script is of an `owner`, the one it takes when all
    /// goes well first.
    pub fn dots(&self, owner: RunnerKind) -> Vec<&'static str> {
        let dots = Vocabulary::get().step_dots(self.name()).iter();
        dots.filter_map(|dot| match *dot {
            Dot::Always(dot) => Some(dot),
            Dot::Sometimes(dot) => self.has_dot(dot, owner).then_some(dot),
            Dot::Each(_) => None,
        })
        .collect()
    }

    /// What the node hands on in a script of `owner`.
    pub fn hands_on(&self, owner: &ScriptOwner) -> Vec<HandedOn> {
        let dots = self.dots(owner.kind);
        let hands = Vocabulary::get().step_hands(self.name(), owner).into_iter();
        let handed = hands.flat_map(|hands| match hands {
            Hands::Always(handed) | Hands::Sometimes(handed) => vec![handed],
            Hands::ByFields => self.hands_by_fields(owner),
        });
        handed
            .filter(|handed| handed.on.is_none_or(|dot| dots.contains(&dot)))
            .collect()
    }
}

impl Trigger {
    /// What the node hands on in a script of `owner`.
    pub fn hands_on(&self, owner: &ScriptOwner) -> Vec<HandedOn> {
        let hands = Vocabulary::get().trigger_hands(self.name(), owner);
        hands
            .into_iter()
            .filter_map(|hands| match hands {
                Hands::Always(handed) => Some(handed),
                Hands::Sometimes(handed) => self.hands_it(&handed.name).then_some(handed),
                Hands::ByFields => None,
            })
            .collect()
    }
}

fn always(hands: Vec<Hands>) -> Vec<HandedOn> {
    let always = hands.into_iter().filter_map(|hands| match hands {
        Hands::Always(handed) => Some(handed),
        Hands::Sometimes(_) | Hands::ByFields => None,
    });
    always.collect()
}

/// How an effect fails: the output it takes then, and the reason it is told by.
pub type Failure = (&'static str, UnableReason);

/// Declares steps that do one effect and can't fail: what each holds, and the effect made of it.
macro_rules! plain_steps {
    ($($step:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        $(only for [$($owner:path),+])?
        => |$held:ident, $cx:ident| $effect:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $step {
            $($(#[$on])* pub $field: $ty,)*
        }

        impl crate::core::script::StepDef for $step {
            $(fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            })?

            fn lower(
                &self,
                $cx: &mut crate::core::script::Lowering,
            ) -> crate::core::script::Entry {
                let $held = self;
                let effect = $effect;
                $cx.effect(effect)
            }
        }
    )*};
}

/// Declares steps that do one effect, which may be unable to: what each holds, the outputs its
/// effect fails by with the reason, and the effect made of it.
macro_rules! failing_steps {
    ($($step:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        $(only for [$($owner:path),+])?
        fails [$(($output:expr, $reason:expr)),+]
        => |$held:ident, $cx:ident| $effect:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $step {
            $($(#[$on])* pub $field: $ty,)*
        }

        impl $step {
            const FAILS: &'static [crate::core::script::Failure] = &[$(($output, $reason)),+];
        }

        impl crate::core::script::StepDef for $step {
            $(fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            })?

            fn dots() -> &'static [crate::core::script::Dot] {
                crate::core::script::Dot::ON_OR_UNABLE
            }

            fn hands(
                _owner: &crate::core::script::ScriptOwner,
            ) -> Vec<crate::core::script::Hands> {
                vec![crate::core::script::HandedOn::reason(Self::FAILS).always()]
            }

            fn lower(
                &self,
                $cx: &mut crate::core::script::Lowering,
            ) -> crate::core::script::Entry {
                let $held = self;
                let effect = $effect;
                $cx.failing(effect, Self::FAILS)
            }
        }
    )*};
}

/// Declares triggers: what each holds, the kinds of owner that have it, the event it answers there,
/// what it hands on, and what goes before the first step.
macro_rules! triggers {
    ($($trigger:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        of $owners:expr,
        answers |$held:ident, $at:ident| $event:expr
        $(, hands on |$owner:ident| $handed:expr)?;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $trigger {
            $($(#[$on])* pub $field: $ty,)*
        }

        impl crate::core::script::TriggerDef for $trigger {
            fn owners() -> &'static [crate::core::script::RunnerKind] {
                $owners
            }

            $(fn hands(
                $owner: &crate::core::script::ScriptOwner,
            ) -> Vec<crate::core::script::Hands> {
                $handed
            })?

            fn event(
                &self,
                $at: &crate::core::script::ScriptOwner,
            ) -> Result<crate::core::script::ScriptEvent, crate::core::script::NoTrigger> {
                let $held = self;
                $event
            }
        }
    )*};
}

pub(crate) use {failing_steps, plain_steps, triggers};
