pub mod behaviour;
pub mod bind;
pub mod comes_to;
pub mod compile;
pub mod condition;
pub mod dialogue;
mod effect;
mod event;
pub mod expr;
pub mod formula;
pub mod handed;
mod kinds;
pub mod lasting;
pub mod lower;
pub mod may_do;
pub mod node;
mod order;
mod query;
mod reach;
mod rounds;
pub mod routine;
pub mod run;
mod runner;
pub mod says;
pub mod steps;
pub mod value;
pub mod vocabulary;
mod words;
mod written;

pub use behaviour::{
    Behaviour, DiagramPos, NodeDoes, NodeKey, NodeLayout, RoutineUse, Script, ScriptNode,
    ValueWires, has_trigger, routines_read,
};
pub use bind::{
    BehavingRow, Bind, Binder, BoundBehaviour, CompiledBehaviour, Conditions, LoweredNode,
    LoweredOwners, ScriptSite, error_at_step, fault_problem, owner_label, owner_name, owner_site,
    saved_label, spawn_world_owners,
};
pub use comes_to::{
    ComesTo, Gives, GroundFormula, InputsTaken, MovedFacingFormula, MovedToFormula, NumberFormula,
    PlaceInput, SpotFormula, ThingInput, Who, WhoAll, WhoAllAnywhere, WhoAnywhere,
    WhoAnywhereOrPlaceInput, WhoOrInput, WhoOrPlaceInput, WhoOrSpot, WholeFormula, YesNoFormula,
};
pub use compile::{
    Answered, Compiler, EffectCall, EffectLook, EffectStep, Eval, LaidKey, OwnerRow, Procedure,
    Reached, RowValue, Scripts, StepIndex, compile_lowered,
};
pub use dialogue::{
    Choice, ChoiceOffer, ChoiceReveal, DialogueCamera, DialogueNode, DialogueView,
    check_reveals_unique,
};
pub use effect::{EffectDef, ScriptEffect};
pub use event::{EventDef, EventKind, Run, ScriptEvent};
pub use expr::{Expr, ExprKind};
pub use formula::{Formula, Mixed, Named, UnableReason, WordDef, read_mixed};
pub use handed::{HandedKind, HandedOn, Hands, SHARER};
pub use kinds::Opened;
pub use lower::{
    Behaving, Entry, Facts, Lowered, Lowering, Stands, StepFault, lower_behaviour, lower_condition,
    lower_formula,
};
pub use may_do::MayDo;
pub use node::{Assignment, Exit, Node, RunPart, Target};
pub use order::{CHANCE_WAYS, IfStep, NO, YES};
pub use query::{QueryDef, ScriptQuery};
pub use reach::{Reach, ReachDef};
pub use routine::{Ask, Handed, RoutineDef, RoutineId, Takes};
pub use run::{
    Answer, BoxEnding, ChoiceState, FlowCx, FlowKey, FlowSteering, FlowTrace, Instances, Locals,
    Owner, Pause, TraceStep, answer_at,
};
pub use runner::{RunnerKind, RunnerSpec};
pub use says::{Counted, Says, StepGroup, WordForm, WordSays, binds};
pub use steps::{
    Dot, Failure, HeldWay, NoTrigger, RowDef, ScriptOwner, Spoken, Step, StepDef, Trigger,
    TriggerDef, WhileRow,
};
pub use value::{GlobalPlayerId, PutForward, Value, ValueType};
pub use vocabulary::{DialogueHost, PeopleHost, PlayerHost, Vocabulary};
pub use words::{ChoiceLabel, DialogueLine, PlaceDef, PlaceValue, WordsDef};
pub use written::{Stated, WrittenNode, dot_at, drop_stray_layout, read_at, written_nodes};

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::IntoStaticStr;

/// The output an effect takes when nothing else is said, and the dot a node goes on by.
pub const NEXT: &str = "next";
/// The dot a node goes on by when it was unable to do what it says.
pub const IF_UNABLE: &str = "if_unable";
/// The output an effect takes when it would not do what it was asked.
pub const REFUSED: &str = "refused";
/// The output an effect takes once what it was asked is done.
pub const DONE: &str = "done";
/// The output an effect takes when its subject accepts what it offered.
pub const ACCEPTED: &str = "accepted";
/// The output an effect takes when its subject declines what it offered.
pub const DECLINED: &str = "declined";
/// The output an effect takes when the window it opened is closed.
pub const CLOSED: &str = "closed";

#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct Arrow(Option<String>);

impl Arrow {
    pub fn to(&self) -> Option<&str> {
        self.0.as_deref()
    }

    pub fn is_none(&self) -> bool {
        self.0.is_none()
    }

    /// Points the arrow at the node named `to`, or at nothing.
    pub fn point(&mut self, to: Option<&str>) {
        self.0 = to.map(str::to_owned);
    }
}

/// Whether `name` may name a node of a script: letters, digits and underscores, at least one.
pub fn valid_node_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Hash, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum VariableType {
    Integer,
    Number,
    Boolean,
    Text,
    Name,
    Place,
    Row,
    Audio,
    Condition,
    /// A player in the script's own world: the one named, or the actor an expression finds.
    LocalPlayer,
    /// A player wherever on the server they play: the one named, or the one whose character an
    /// expression finds.
    GlobalPlayer,
}

impl VariableType {
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// The type of what a formula that reads such an input gives.
    pub fn value_type(self) -> ValueType {
        match self {
            VariableType::Integer => ValueType::Integer,
            VariableType::Number => ValueType::Number,
            VariableType::Boolean | VariableType::Condition => ValueType::Boolean,
            VariableType::Place => ValueType::Point,
            VariableType::LocalPlayer => ValueType::Actor,
            VariableType::GlobalPlayer => ValueType::GlobalPlayer,
            VariableType::Text | VariableType::Name | VariableType::Row | VariableType::Audio => {
                ValueType::Text
            }
        }
    }
}

#[derive(Clone)]
pub struct Variable {
    /// What kind of value fills the blank.
    pub ty: VariableType,
    /// Which kind of file it picks from, when it names a file.
    pub table: Option<String>,
    /// What it holds when a placement says nothing.
    pub default: Option<VarValue>,
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum VarValue {
    Integer(i64),
    Number(f64),
    Boolean(bool),
    Str(String),
    Place(PlaceValue),
    Condition(Expr),
}

impl VarValue {
    pub fn kind(&self) -> &'static str {
        match self {
            VarValue::Integer(_) => "an integer",
            VarValue::Number(_) => "a number",
            VarValue::Boolean(_) => "a boolean",
            VarValue::Str(_) => "a string",
            VarValue::Place(_) => "a place",
            VarValue::Condition(_) => "a condition",
        }
    }
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Fill<T> {
    Var { var: String },
    Const(T),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFault {
    pub rule: &'static str,
    pub expected: String,
}

impl ScriptFault {
    pub fn new(rule: &'static str, expected: impl fmt::Display) -> ScriptFault {
        ScriptFault {
            rule,
            expected: expected.to_string(),
        }
    }
}

impl fmt::Display for ScriptFault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.rule, self.expected)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub rule: &'static str,
    pub owner: String,
    pub node: Option<String>,
    /// Where it is written, when that is narrower than its node.
    pub site: Option<Box<ScriptSite>>,
    pub expected: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.owner, self.rule)?;
        if let Some(node) = &self.node {
            write!(f, " at {node}")?;
        }
        write!(f, ": {}", self.expected)
    }
}
