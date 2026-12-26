//! What a thing does, as its file says it: rows that hold for as long as it lasts, headings with
//! lists of steps under them, and lists other steps go to.

use std::any::Any;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::value::SeqAccessDeserializer;
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::formula::Formula;
use super::kinds::registered_row;
use super::lower::{After, FallsOn, Heading, Lowering, Them};
use super::routine::{Handed, RoutineDef, RoutineId};
use super::{Assignment, DialogueLine, RunnerKind, ScriptEffect, ScriptEvent};
use crate::core::content::Content;

/// How deep lists of steps may stand inside lists.
pub const MAX_LISTS_DEEP: usize = 16;

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Behaviour {
    /// What undoes itself as the state it lasts for ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub while_active: Vec<WhileRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub does: Vec<Trigger>,
    /// Lists that `go_to` jumps to and `run` does.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub topics: BTreeMap<String, Steps>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routines: Vec<RoutineUse>,
    /// What saves call whoever says its lines, where that is not its owner's own identity.
    pub heard_as: Option<String>,
}

impl Behaviour {
    pub fn is_empty(&self) -> bool {
        self.while_active.is_empty()
            && self.does.is_empty()
            && self.topics.is_empty()
            && self.routines.is_empty()
    }

    /// Every step under its headings and in its topics, with those of the lists inside them.
    pub fn visit<'s>(&'s self, see: &mut impl FnMut(&'s Step)) {
        for heading in &self.does {
            heading.steps().visit(see);
        }
        for steps in self.topics.values() {
            steps.visit(see);
        }
    }
}

/// Whether a heading of the kind `T` stands among `does` or among those of the routines in
/// `routines`: told from the files alone, so what a thing is by what it answers holds while its
/// steps are still being compiled.
pub fn has_heading<T: TriggerDef>(
    content: &Content,
    does: &[Trigger],
    routines: &[RoutineUse],
) -> bool {
    let is = |heading: &Trigger| heading.downcast_ref::<T>().is_some();
    let read = content.table::<RoutineDef>();
    does.iter().any(is)
        || routines
            .iter()
            .filter_map(|used| read.get(used.routine))
            .any(|routine| routine.does.iter().any(is))
}

/// Whether every routine of `routines` was read: until then nothing is known of what a thing that
/// uses them answers.
pub fn routines_read(content: &Content, routines: &[RoutineUse]) -> bool {
    let read = content.table::<RoutineDef>();
    routines.iter().all(|used| read.get(used.routine).is_some())
}

/// Declares a kind of thing that says what it does: its own fields, then those of a behaviour,
/// which stand in its file beside them. They are fields of the struct itself, since a file's
/// errors are placed by the path serde reads them at.
macro_rules! behaving {
    (
        $(#[$on:meta])*
        pub struct $kind:ident {
            $($(#[$field_on:meta])* $shown:vis $field:ident: $ty:ty,)*
        }
    ) => {
        $(#[$on])*
        pub struct $kind {
            $($(#[$field_on])* $shown $field: $ty,)*
            /// What undoes itself as the state it lasts for ends.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub while_active: Vec<$crate::core::script::WhileRow>,
            /// What it does, each heading with its steps.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub does: Vec<$crate::core::script::Trigger>,
            /// Lists of steps by name, for a step to jump to, or to do and come back from.
            #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
            #[schemars(transform = $crate::core::content::laid_as_value)]
            pub topics: std::collections::BTreeMap<String, $crate::core::script::Steps>,
            /// Shared behaviour it also has.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub routines: Vec<$crate::core::script::RoutineUse>,
            /// What saves call whoever says its lines, where that is not its own identity.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[schemars(transform = $crate::core::content::SchemaMark::Blank.with("its own identity"))]
            pub heard_as: Option<String>,
        }

        impl $kind {
            /// What it does, as its file says it.
            pub fn behaviour(&self) -> $crate::core::script::Behaviour {
                $crate::core::script::Behaviour {
                    while_active: self.while_active.clone(),
                    does: self.does.clone(),
                    topics: self.topics.clone(),
                    routines: self.routines.clone(),
                    heard_as: self.heard_as.clone(),
                }
            }
        }
    };
}

pub(crate) use behaving;

/// Shared behaviour an owner also has, with what it fills in of what the routine asks for.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineUse {
    /// The routine it has.
    pub routine: RoutineId,
    /// What it fills in, each under the name the routine asks for it by.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub with: BTreeMap<String, Handed>,
}

/// The name of a list among the `topics` of the same thing.
#[derive(
    JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Topic(pub String);

/// One thing a list does, as the mechanic it is about declares it.
pub trait StepDef: dyn_clone::DynClone + Any + Send + Sync {
    /// The kinds of owner the step is for; every kind when it names none.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized,
    {
        &[]
    }

    /// Whom the step falls on while it names nobody: nobody, where it is about no one.
    fn falls_on() -> Option<FallsOn>
    where
        Self: Sized,
    {
        None
    }

    /// The entry of the step's nodes, given where the flow goes after it.
    fn lower(&self, cx: &mut Lowering, after: After) -> After;

    /// The lists inside it, in the order a page shows them.
    fn lists(&self) -> Vec<&Steps> {
        Vec::new()
    }

    /// The line it speaks, when it is one: lines that follow each other are left as one.
    fn line(&self, _cx: &mut Lowering) -> Option<SpokenLine<'_>> {
        None
    }

    /// What it writes down, when that is all it does: what is kept in a row is written at once.
    fn assignment(&self, _cx: &mut Lowering) -> Option<Assignment> {
        None
    }

    /// The names it keeps, which what stands after it may read.
    fn keeps(&self) -> Vec<KeptName<'_>> {
        Vec::new()
    }

    /// Whether what stands after it in its list is never reached.
    fn never_goes_on(&self) -> bool {
        false
    }
}

dyn_clone::clone_trait_object!(StepDef);

/// A line of a talk, with what is done when its listener walks away at it.
pub struct SpokenLine<'s> {
    pub line: DialogueLine,
    pub left: Option<&'s Steps>,
    /// What saves call the line, where its words are not to tell.
    pub id: Option<&'s str>,
    /// What the line says, for a name of its own where it has no id.
    pub words: String,
}

#[derive(Clone, Copy, Debug)]
pub struct KeptName<'s> {
    pub name: &'s str,
    /// Whether the owner remembers it between its headings.
    pub for_good: bool,
    /// What is kept, where the step itself says: a topic that is run says it in its own steps.
    pub value: Option<&'s Formula>,
}

/// A heading: what happens for its steps to run, as the mechanic that tells of it declares it.
pub trait TriggerDef: dyn_clone::DynClone + Any + Send + Sync {
    fn steps(&self) -> &Steps;

    /// The event the heading answers for its owner.
    fn event(&self, heading: &Heading) -> Result<ScriptEvent, NoHeading>;

    /// Who *them* is in its steps.
    fn them(&self, _owner: RunnerKind) -> Them {
        Them::Nobody
    }

    /// The field of its owner its steps stand in, where that is not a row of what it does.
    fn field(&self) -> Option<&'static str> {
        None
    }

    /// What goes before the first step.
    fn before(&self, _cx: &mut Lowering, steps: After) -> After {
        steps
    }
}

dyn_clone::clone_trait_object!(TriggerDef);

/// Why a heading answers nothing for its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoHeading {
    /// An owner of its kind has no such heading.
    NotHere,
    /// The owner has it, and it lacks a value there.
    Needs(&'static str),
}

/// What an owner holds for as long as its state lasts, as the mechanic it is about declares it.
pub trait RowDef: dyn_clone::DynClone + Any + Send + Sync {
    /// The kinds of owner the row is for; every kind something lasts on when it names none.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized,
    {
        &[]
    }

    fn lower(&self, cx: &mut Lowering) -> ScriptEffect;

    /// What saves call the row, where its place is not to tell.
    fn id(&self) -> Option<&str> {
        None
    }
}

dyn_clone::clone_trait_object!(RowDef);

registered_row! {
    /// A step of any registered kind.
    Step of StepDef, kinds steps, called "a step"
}

registered_row! {
    /// A heading of any registered kind, with its steps.
    Trigger of TriggerDef, kinds triggers, called "a heading"
}

registered_row! {
    /// A row of any registered kind that holds for as long as its owner's state lasts.
    WhileRow of RowDef, kinds rows, called "a row"
}

/// A list of steps, done from top to bottom.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(transparent)]
pub struct Steps(pub Vec<Step>);

impl Deref for Steps {
    type Target = [Step];

    fn deref(&self) -> &[Step] {
        &self.0
    }
}

impl Steps {
    /// Every step of the list and of the lists inside it.
    pub fn visit<'s>(&'s self, see: &mut impl FnMut(&'s Step)) {
        for step in self.iter() {
            see(step);
            for list in step.lists() {
                list.visit(see);
            }
        }
    }
}

impl JsonSchema for Steps {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Steps")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Vec::<Step>::json_schema(generator)
    }
}

impl<'de> Deserialize<'de> for Steps {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Steps, D::Error> {
        let Some(_deeper) = Deeper::enter() else {
            return Err(de::Error::custom(format!(
                "lists of steps stand at most {MAX_LISTS_DEEP} deep in each other"
            )));
        };
        Vec::deserialize(deserializer).map(Steps)
    }
}

thread_local! {
    /// How many lists stand around what is being read: serde hands a list nothing of what it
    /// stands in.
    static LISTS_AROUND: Cell<usize> = const { Cell::new(0) };
}

struct Deeper;

impl Deeper {
    fn enter() -> Option<Deeper> {
        LISTS_AROUND.with(|around| {
            let deeper = around.get() + 1;
            (deeper <= MAX_LISTS_DEEP).then(|| {
                around.set(deeper);
                Deeper
            })
        })
    }
}

impl Drop for Deeper {
    fn drop(&mut self) {
        LISTS_AROUND.with(|around| around.set(around.get() - 1));
    }
}

/// What is done when a step fails.
#[derive(Clone, Debug)]
pub enum Else {
    /// The list goes on as if the step had not failed.
    GoOn,
    /// These steps, and then the list stops.
    Steps(Steps),
}

const GO_ON: &str = "go_on";

impl Else {
    pub fn lists(of: &Option<Else>) -> Vec<&Steps> {
        match of {
            Some(Else::Steps(steps)) => vec![steps],
            _ => Vec::new(),
        }
    }
}

impl Serialize for Else {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Else::GoOn => serializer.serialize_str(GO_ON),
            Else::Steps(steps) => steps.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Else {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Else, D::Error> {
        struct ElseVisitor;

        impl<'de> Visitor<'de> for ElseVisitor {
            type Value = Else;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of steps or `{GO_ON}`")
            }

            fn visit_str<E: de::Error>(self, word: &str) -> Result<Else, E> {
                if word == GO_ON {
                    Ok(Else::GoOn)
                } else {
                    Err(E::unknown_variant(word, &[GO_ON]))
                }
            }

            fn visit_seq<A: SeqAccess<'de>>(self, steps: A) -> Result<Else, A::Error> {
                Steps::deserialize(SeqAccessDeserializer::new(steps)).map(Else::Steps)
            }
        }

        deserializer.deserialize_any(ElseVisitor)
    }
}

impl JsonSchema for Else {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Else")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let steps = generator.subschema_for::<Steps>();
        schemars::json_schema!({ "oneOf": [{ "type": "string", "const": GO_ON }, steps] })
    }
}

/// Declares steps that do one effect and can't fail: what each holds, whom it falls on while it
/// names nobody, and the effect made of it.
macro_rules! plain_steps {
    ($($step:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        $(falls on $falls:ident)?
        $(only for [$($owner:path),+])?
        => |$held:ident, $cx:ident| $effect:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $step {
            $($(#[$on])* pub $field: $ty,)*
        }

        impl crate::core::script::StepDef for $step {
            $(fn falls_on() -> Option<crate::core::script::FallsOn> {
                Some(crate::core::script::FallsOn::$falls)
            })?

            $(fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            })?

            fn lower(
                &self,
                $cx: &mut crate::core::script::Lowering,
                after: crate::core::script::After,
            ) -> crate::core::script::After {
                let $held = self;
                let effect = $effect;
                $cx.effect(effect, &after)
            }
        }
    )*};
}

/// Declares steps that do one effect, whose failures their `else` answers: what each holds, whom
/// it falls on while it names nobody, the outputs its effect fails by with why, and the effect
/// made of it.
macro_rules! failing_steps {
    ($($step:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        $(falls on $falls:ident)?
        $(only for [$($owner:path),+])?
        fails [$(($output:expr, $why:expr)),+]
        => |$held:ident, $cx:ident| $effect:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $step {
            $($(#[$on])* pub $field: $ty,)*
            pub r#else: Option<crate::core::script::Else>,
        }

        impl crate::core::script::StepDef for $step {
            $(fn falls_on() -> Option<crate::core::script::FallsOn> {
                Some(crate::core::script::FallsOn::$falls)
            })?

            $(fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            })?

            fn lower(
                &self,
                $cx: &mut crate::core::script::Lowering,
                after: crate::core::script::After,
            ) -> crate::core::script::After {
                let $held = self;
                let effect = $effect;
                $cx.failing(effect, &after, &self.r#else, &[$(($output, $why)),+])
            }

            fn lists(&self) -> Vec<&crate::core::script::Steps> {
                crate::core::script::Else::lists(&self.r#else)
            }
        }
    )*};
}

/// Declares headings: what each holds beside its steps, the event it answers, and who *them* is.
macro_rules! headings {
    ($($heading:ident { $($(#[$on:meta])* $field:ident: $ty:ty),* $(,)? }
        them |$owner:ident| $them:expr;
        answers |$held:ident, $at:ident| $event:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $heading {
            $($(#[$on])* pub $field: $ty,)*
            pub r#do: crate::core::script::Steps,
        }

        impl crate::core::script::TriggerDef for $heading {
            fn steps(&self) -> &crate::core::script::Steps {
                &self.r#do
            }

            fn event(
                &self,
                $at: &crate::core::script::Heading,
            ) -> Result<crate::core::script::ScriptEvent, crate::core::script::NoHeading> {
                let $held = self;
                $event
            }

            fn them(&self, $owner: crate::core::script::RunnerKind) -> crate::core::script::Them {
                $them
            }
        }
    )*};
}

pub(crate) use {failing_steps, headings, plain_steps};
