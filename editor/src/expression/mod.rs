//! An expression as one typed line: `damage(me) * power`. The line is read into the tree a file
//! holds and written back from it, a word that asks of someone naming them in brackets, and what
//! can stand at its caret is offered as it is typed.

mod comes;
mod offers;
mod parse;
mod read;
mod words;
mod work;
mod write;

use std::ops::Range;

use engine::core::audio::playback::SfxDef;
use engine::core::content::ContentFile;
use engine::core::script::{ComesTo, RunnerKind, Takes, ValueType, VariableType};
use serde_json::Value;

pub use self::comes::Comes;
pub use self::offers::{Offer, kind_of, offers};
pub use self::words::words_typed;
pub(crate) use self::work::{as_share, in_percent, number_value, result_typed};
pub use self::work::{word_of, worked_out};

/// What a line is typed among.
pub struct Names<'a> {
    /// What files name the things of a kind by: the paths of its files, or the words of its rows.
    pub things: &'a dyn Fn(&str) -> Vec<String>,
    /// The type of the value a thing of a kind holds, by the kind and what files name it by: a
    /// memory's.
    pub holds: &'a dyn Fn(&str, &str) -> Option<ValueType>,
    /// What is kept where the line stands, when that is known: any name passes while not.
    pub kept: Option<Vec<KeptHere>>,
    /// What is typed or filled in for whatever the line belongs to.
    pub inputs: Vec<InputName>,
    /// The game's times of day.
    pub times: Vec<String>,
    pub known: Known,
    /// Whether it is a condition of the sky, which is the same for everyone.
    pub of_the_sky: bool,
    /// What whatever holds the line takes: anything, where it doesn't say.
    pub takes: Option<ComesTo>,
}

impl<'a> Names<'a> {
    /// A line of which nothing is known but the `things` of the game.
    pub fn among(things: &'a dyn Fn(&str) -> Vec<String>) -> Names<'a> {
        Names {
            things,
            holds: &|_, _| None,
            kept: None,
            inputs: Vec::new(),
            times: Vec::new(),
            known: Known::BOTH,
            of_the_sky: false,
            takes: None,
        }
    }
}

/// Who and what is known where a line stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    /// Whether whoever does it has a body to act on.
    pub me: bool,
    /// Whether what happens there is about someone.
    pub them: bool,
    /// Whether it is about several at once, rather than one, where that is known.
    pub several: Option<bool>,
    /// What does it, where that is known.
    pub owner: Option<RunnerKind>,
    /// What is told of what happens, by name, where that is known.
    pub told: Option<&'static [(&'static str, ValueType)]>,
}

impl Known {
    pub const BOTH: Known = Known {
        me: true,
        them: true,
        several: None,
        owner: None,
        told: None,
    };

    pub fn nobody(self) -> bool {
        !self.me && !self.them
    }
}

/// A value kept where a line stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptHere {
    pub name: String,
    pub comes: Comes,
}

/// An input of a command or a routine, as its steps read it.
#[derive(Clone, Debug)]
pub struct InputName {
    pub name: String,
    pub takes: Takes,
}

impl InputName {
    /// Whether it is filled with a thing of `table`, and so stands wherever a step takes one.
    pub fn names_one_of(&self, table: &str) -> bool {
        match self.takes.ty() {
            VariableType::Audio => table == SfxDef::TABLE,
            _ => self.takes.table() == Some(table),
        }
    }
}

/// Why a line doesn't read, and the stretch of it that is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrong {
    pub at: Range<usize>,
    pub said: String,
    /// What could stand there instead.
    pub nearest: Option<String>,
}

/// The tree `line` is, as a file holds it.
pub fn read(line: &str, names: &Names) -> Result<Value, Wrong> {
    let typed = parse::parse(line)?;
    let reading = read::Reading {
        names,
        words: words::Words::get(),
    };
    reading.value(&typed, names.takes.as_ref())
}

/// The type of the number or the yes or no `value` is, where it is one of those.
pub(crate) fn kind_of_value(value: &Value) -> Option<ValueType> {
    match value {
        Value::Bool(_) => Some(ValueType::Boolean),
        Value::Number(_) => Some(ValueType::Number),
        _ => None,
    }
}

/// The tree that reads the input `name` and nothing else.
pub(crate) fn input_named(name: &str) -> Value {
    let words = words::Words::get();
    words.named(words::INPUT, name).unwrap_or_default()
}

/// The line `tree` is typed as, where every word of it is one the line knows.
pub fn typed(tree: &Value, names: &Names) -> Option<String> {
    let mut line = String::new();
    let writing = write::Writing {
        names,
        words: words::Words::get(),
    };
    writing.write(tree, words::LOOSEST, &mut line)?;
    Some(line)
}
