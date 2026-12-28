//! An expression as one typed line: `damage(user) * power`. The line is read into the tree a file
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
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::ContentFile;
use engine::core::script::{
    ComesTo, HandedKind, HandedOn, RunnerKind, SHARER, Stands, ValueType, Variable, VariableType,
    Vocabulary,
};
use serde_json::Value;

pub use self::comes::Comes;
pub use self::offers::{Offer, kind_of, offers};
pub(crate) use self::work::{as_share, in_percent, number_value, result_typed};
pub use self::work::{word_of, worked_out};

/// What files name the things of a kind by, shared by all who ask.
pub type ThingKeys = Arc<Vec<String>>;

/// What a line is typed among.
pub struct Names<'a> {
    /// What files name the things of a kind by: the paths of its files, or the words of its rows.
    pub things: &'a dyn Fn(&str) -> ThingKeys,
    /// The type of the value a thing of a kind holds, by the kind and what files name it by: a
    /// memory's.
    pub holds: &'a dyn Fn(&str, &str) -> Option<ValueType>,
    /// The values that are read by a name where the line stands, when those are known: any name
    /// passes while not.
    pub values: Option<Vec<ValueHere>>,
    /// The game's times of day.
    pub times: Vec<String>,
    /// What the line belongs to, where that is known.
    pub owner: Option<RunnerKind>,
    pub itself: Itself,
    /// Whether it is a condition of the sky, which is the same for everyone.
    pub of_the_sky: bool,
    /// What whatever holds the line takes: anything, where it doesn't say.
    pub takes: Option<ComesTo>,
}

impl<'a> Names<'a> {
    /// A line of which nothing is known but the `things` of the game.
    pub fn among(things: &'a dyn Fn(&str) -> ThingKeys) -> Names<'a> {
        Names {
            things,
            holds: &|_, _| None,
            values: None,
            times: Vec::new(),
            owner: None,
            itself: Itself::of(None),
            of_the_sky: false,
            takes: None,
        }
    }
}

/// How the one a line belongs to is named in the brackets of a word that asks something of them.
/// The file names nobody there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Itself {
    /// By this word.
    Named(&'static str),
    /// Not at all, there being nobody else it could be asked of.
    Unsaid,
    /// There is nobody to ask: every such word says of whom.
    Nobody,
}

impl Itself {
    /// How the one a script of an `owner` belongs to is named in it: a routine's, where nothing
    /// tells of what kind that is.
    pub fn of(owner: Option<RunnerKind>) -> Itself {
        let Some(owner) = owner else {
            return Itself::Named(SHARER);
        };
        let vocabulary = Vocabulary::get();
        match vocabulary.owner_word(owner) {
            Some(word) => Itself::Named(word),
            None if vocabulary.spec(owner).stands == Stands::Nowhere => Itself::Nobody,
            None => Itself::Unsaid,
        }
    }

    /// The word it goes by.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Itself::Named(word) => Some(word),
            Itself::Unsaid | Itself::Nobody => None,
        }
    }

    /// The tree of the word it goes by.
    pub(crate) fn tree(self) -> Option<Value> {
        self.word().map(|word| words::Words::get().tree(word, []))
    }
}

/// A value that is read by a name where a line stands.
#[derive(Clone)]
pub struct ValueHere {
    pub name: String,
    pub is: ValueIs,
    /// What it is, where its name and what it comes to don't say it all.
    pub means: &'static str,
}

#[derive(Clone)]
pub enum ValueIs {
    Of(Comes),
    /// Asked whether it is one of these words.
    Said(Vec<String>),
    /// What is typed or filled in for whatever the line belongs to.
    Input(Variable),
}

impl ValueHere {
    /// What `handed` is where it is read, unless it is only told by the formula it was kept by.
    pub(crate) fn of(handed: HandedOn) -> Option<ValueHere> {
        let is = match handed.kind {
            HandedKind::Value(ty) => ValueIs::Of(Comes::to(ty)),
            HandedKind::Said(words) => {
                ValueIs::Said(words.into_iter().map(str::to_owned).collect())
            }
            HandedKind::Input(takes) => ValueIs::Input(takes),
            HandedKind::Kept(_) => return None,
        };
        Some(ValueHere {
            name: handed.name.into_owned(),
            is,
            means: handed.means,
        })
    }

    /// Whether it names a thing of `table`, and so stands wherever a step takes one.
    pub fn names_one_of(&self, table: &str) -> bool {
        let ValueIs::Input(input) = &self.is else {
            return false;
        };
        match input.ty {
            VariableType::Audio => table == SfxDef::TABLE,
            _ => input.table.as_deref() == Some(table),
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

/// The tree that reads the value `name` and nothing else.
pub(crate) fn value_named(name: &str) -> Value {
    words::Words::get().named(name).unwrap_or_default()
}

/// Whether a value may go by `name` in the lines of an `owner`'s script: one that reads as a name,
/// and that no word of theirs goes by.
pub(crate) fn may_name_a_value(name: &str, owner: Option<RunnerKind>) -> bool {
    let things = |_: &str| Arc::default();
    let reads = |values: Vec<ValueHere>| {
        let names = Names {
            values: Some(values),
            owner,
            itself: Itself::of(owner),
            ..Names::among(&things)
        };
        read(name, &names)
    };
    let value = ValueHere {
        name: name.to_owned(),
        is: ValueIs::Of(Comes::Anything),
        means: "",
    };
    !parse::JOINING.contains(&name)
        && reads(vec![value]) == Ok(value_named(name))
        && reads(Vec::new()).is_err()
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
