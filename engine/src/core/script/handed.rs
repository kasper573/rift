//! What the nodes of a script hand on to those after them.

use std::borrow::Cow;
use std::rc::Rc;

use super::formula::{Formula, UnableReason};
use super::lower::Lowering;
use super::steps::Failure;
use super::{Expr, IF_UNABLE, ValueType, Variable, Vocabulary};

/// What the nodes of a kind hand on, told before one of them is written.
#[derive(Clone)]
pub enum Hands {
    /// Every node of the kind does, where it has the dot it is handed on by.
    Always(HandedOn),
    /// A node does or not by what its fields say.
    Sometimes(HandedOn),
    /// Values only the fields of a node tell the names and the kinds of.
    ByFields,
}

/// What every trigger of a routine calls the thing that shares it, whose kind the routine can't
/// know.
pub const SHARER: &str = "sharer";

/// A value a node hands on, by the name it calls it.
#[derive(Clone)]
pub struct HandedOn {
    pub name: Cow<'static, str>,
    pub kind: HandedKind,
    /// What it is, where its name and its kind don't say it all.
    pub means: &'static str,
    /// The one dot it is handed on by, where it is not by every one.
    pub on: Option<&'static str>,
    pub(super) by: HandedBy,
}

/// How a value handed on is read, as a word's [`Gives`](super::Gives) tells of a word.
#[derive(Clone)]
pub enum HandedKind {
    /// By its name, as a value of the type.
    Value(ValueType),
    /// By asking whether it is one of these words.
    Said(Vec<&'static str>),
    /// As what was filled in for an input.
    Input(Variable),
    /// By its name, as whatever the formula gives: none where the node lacks one yet.
    Kept(Option<Formula>),
}

#[derive(Clone)]
pub(super) enum HandedBy {
    /// It can be worked out wherever it is read.
    Worked(Rc<dyn Fn(&mut Lowering) -> Expr>),
    /// It is worked out as the flow leaves the node, and is what it was then wherever it is read.
    Noted(Rc<dyn Fn(&mut Lowering) -> Expr>),
    /// Each word is one of the yes-or-no values its event tells.
    Flags(&'static [(&'static str, &'static str)]),
    Input,
    /// The step writes it down as it is done.
    Kept,
    /// The owner keeps it under its name, whatever its script came by.
    ForGood,
    Reason,
}

impl HandedOn {
    fn new(name: impl Into<Cow<'static, str>>, kind: HandedKind, by: HandedBy) -> HandedOn {
        HandedOn {
            name: name.into(),
            kind,
            means: "",
            on: None,
            by,
        }
    }

    /// What `by` works out, wherever it is read.
    pub fn worked(
        name: &'static str,
        ty: ValueType,
        by: impl Fn(&mut Lowering) -> Expr + 'static,
    ) -> HandedOn {
        HandedOn::new(name, HandedKind::Value(ty), HandedBy::Worked(Rc::new(by)))
    }

    /// What `by` works out as the flow leaves the node, whatever comes of it later.
    pub fn noted(
        name: &'static str,
        ty: ValueType,
        by: impl Fn(&mut Lowering) -> Expr + 'static,
    ) -> HandedOn {
        HandedOn::new(name, HandedKind::Value(ty), HandedBy::Noted(Rc::new(by)))
    }

    /// The thing that shares the routine a script is of.
    pub fn sharer() -> HandedOn {
        HandedOn::worked(SHARER, ValueType::Actor, |cx| cx.itself())
    }

    /// Whoever the script runs about.
    pub fn subject(name: &'static str) -> HandedOn {
        HandedOn::worked(name, ValueType::Actor, |_| {
            (Vocabulary::get().people_host().subject)()
        })
    }

    /// What the event tells in its field `field`.
    pub fn told(name: &'static str, field: &'static str, ty: ValueType) -> HandedOn {
        HandedOn::worked(name, ty, move |_| Expr::Event {
            event: field.to_owned(),
        })
    }

    /// What the event tells in yes-or-no fields, each under the word that asks for it.
    pub fn said(name: &'static str, words: &'static [(&'static str, &'static str)]) -> HandedOn {
        let asked = words.iter().map(|(word, _)| *word).collect();
        HandedOn::new(name, HandedKind::Said(asked), HandedBy::Flags(words))
    }

    /// What was filled in for the input `name`.
    pub fn input(name: String, takes: Variable) -> HandedOn {
        HandedOn::new(name, HandedKind::Input(takes), HandedBy::Input)
    }

    /// What a step keeps under `name`: for good, where it is there whether or not the step was
    /// done.
    pub fn kept(name: String, value: Option<Formula>, for_good: bool) -> HandedOn {
        let by = if for_good {
            HandedBy::ForGood
        } else {
            HandedBy::Kept
        };
        HandedOn::new(name, HandedKind::Kept(value), by)
    }

    /// Why a step that fails as `failures` was unable to do what it says.
    pub fn reason(failures: &'static [Failure]) -> HandedOn {
        let words = failures.iter().map(|(_, reason)| reason.word()).collect();
        let reason = HandedOn::new("reason", HandedKind::Said(words), HandedBy::Reason);
        let means = "Why the step it comes from was unable";
        HandedOn { means, ..reason }.on(IF_UNABLE)
    }

    /// As what every node of a kind hands on.
    pub fn always(self) -> Hands {
        Hands::Always(self)
    }

    /// As what some nodes of a kind hand on.
    pub fn sometimes(self) -> Hands {
        Hands::Sometimes(self)
    }

    /// Only by the dot `dot`.
    pub fn on(mut self, dot: &'static str) -> HandedOn {
        self.on = Some(dot);
        self
    }

    pub(super) fn is_by(&self, dot: Option<&str>) -> bool {
        self.on.is_none_or(|on| dot == Some(on))
    }

    /// Whether it is there whichever way the script came.
    pub fn is_for_good(&self) -> bool {
        matches!(self.by, HandedBy::ForGood)
    }
}

impl UnableReason {
    pub fn word(self) -> &'static str {
        self.into()
    }
}
