//! What trees come to, as far as their words, the names on them and where they stand tell: by what
//! the engine says each word gives and each field takes.

use engine::core::script::{
    ComesTo, Gives, InputsTaken, ValueType, Variable, VariableType, Vocabulary, WordForm,
};
use serde_json::{Map, Value};
use ui::words::join_or;

use super::read::one;
use super::words::{EACH, Words};
use super::{Names, ValueHere, ValueIs};
use crate::schema;

/// What a value may come to: one of some types, or anything while nothing tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Comes {
    Anything,
    To(Vec<ValueType>),
}

impl Comes {
    pub fn to(ty: ValueType) -> Comes {
        Comes::To(vec![ty])
    }

    /// Whether it may come to something `takes` does something with.
    pub fn fits(&self, takes: &[ValueType]) -> bool {
        match self {
            Comes::Anything => true,
            Comes::To(types) => {
                (takes.iter()).any(|wanted| types.iter().any(|given| wanted.accepts(*given)))
            }
        }
    }

    /// Whether it may come to a value `other` can be compared with.
    pub(super) fn compares_with(&self, other: &Comes) -> bool {
        match (self, other) {
            (Comes::To(one), Comes::To(another)) => self.fits(another) || other.fits(one),
            _ => true,
        }
    }

    pub(super) fn said(&self) -> String {
        match self {
            Comes::Anything => "anything".to_owned(),
            Comes::To(types) => types_said(types),
        }
    }

    /// Either of the two.
    pub fn or(self, other: Comes) -> Comes {
        match (self, other) {
            (Comes::To(mut types), Comes::To(more)) => {
                for ty in more {
                    if !types.contains(&ty) {
                        types.push(ty);
                    }
                }
                Comes::To(types)
            }
            _ => Comes::Anything,
        }
    }
}

fn types_said(types: &[ValueType]) -> String {
    let said: Vec<String> = types.iter().map(|ty| ty.said().to_owned()).collect();
    join_or(&said)
}

/// What a field that takes `wanted` takes, in words.
pub(super) fn takes_said(wanted: &ComesTo) -> String {
    let mut said: Vec<String> = wanted.types.iter().map(|ty| ty.said().to_owned()).collect();
    match wanted.inputs {
        InputsTaken::NoMore => {}
        InputsTaken::Places => said.push("a parameter filled with a place".to_owned()),
        InputsTaken::Things => said.push("a parameter filled with a thing".to_owned()),
        InputsTaken::Any => said.push("a parameter".to_owned()),
    }
    join_or(&said)
}

impl Names<'_> {
    /// What `tree` comes to where it stands.
    pub fn comes(&self, tree: &Value) -> Comes {
        match tree {
            Value::Bool(_) => Comes::to(ValueType::Boolean),
            Value::Number(number) if number.is_f64() => Comes::to(ValueType::Float),
            Value::Number(_) => Comes::to(ValueType::Integer),
            Value::String(_) => Comes::to(ValueType::Text),
            Value::Object(held) => self.word_comes(held).unwrap_or(Comes::Anything),
            Value::Null | Value::Array(_) => Comes::Anything,
        }
    }

    fn word_comes(&self, held: &Map<String, Value>) -> Option<Comes> {
        let words = Words::get();
        let word = held.get(&words.tag)?.as_str()?;
        let shape = words.shape(word)?;
        Some(match Vocabulary::get().gives(word) {
            Gives::Always(ty) => Comes::to(ty),
            Gives::Asked => match shape.form {
                WordForm::About { value, .. } => self.comes(held.get(value)?),
                _ => return None,
            },
            Gives::Wired => match shape.form {
                WordForm::ValueName { value } => {
                    let named = self.value(held.get(value)?.as_str()?);
                    named.map_or(Comes::Anything, ValueHere::comes)
                }
                _ => return None,
            },
            Gives::ByWord(_) => match shape.form {
                WordForm::OwnWordOfField { field } => {
                    Comes::To(self.own(word, held.get(field)?.as_str()?))
                }
                _ => return None,
            },
            Gives::Held(types) => {
                let fields = held.iter();
                let named = fields.filter_map(|(field, key)| {
                    let table = words.table(word, field)?;
                    (self.holds)(&table, key.as_str()?)
                });
                match named.last() {
                    Some(ty) => Comes::to(ty),
                    None => Comes::To(types.to_vec()),
                }
            }
            Gives::Worked => {
                let (a, b) = match shape.form {
                    WordForm::Sign { a, b, .. } => (a, b),
                    WordForm::Call { takes: [a, b], .. } => (*a, *b),
                    _ => return None,
                };
                let whole = Comes::to(ValueType::Integer);
                match (self.comes(held.get(a)?), self.comes(held.get(b)?)) {
                    (a, b) if a == whole && b == whole => whole,
                    (Comes::Anything, _) | (_, Comes::Anything) => {
                        Comes::To(vec![ValueType::Integer, ValueType::Float])
                    }
                    _ => Comes::to(ValueType::Float),
                }
            }
        })
    }

    /// The value read by the name `name`, where one is known to be.
    pub(super) fn value(&self, name: &str) -> Option<&ValueHere> {
        self.values
            .iter()
            .flatten()
            .find(|value| value.name == name)
    }

    /// What the number `name`, which `word` reads of the thing's own, may come to: nothing where
    /// the thing has no such number.
    pub(super) fn own(&self, word: &str, name: &str) -> Vec<ValueType> {
        let vocabulary = Vocabulary::get();
        let Gives::ByWord(gives) = vocabulary.gives(word) else {
            return Vec::new();
        };
        let owners = match &self.owner {
            Some(owner) => std::slice::from_ref(owner),
            None => vocabulary.word_owners(word),
        };
        let mut types = Vec::new();
        for ty in owners.iter().filter_map(|owner| gives(name, *owner)) {
            if !types.contains(&ty) {
                types.push(ty);
            }
        }
        types
    }

    /// Whether `tree`, which comes to `comes`, can stand where what is `wanted` can.
    pub(super) fn fits(&self, tree: &Value, comes: &Comes, wanted: &ComesTo) -> bool {
        if wanted.held_by.is_some() || comes.fits(&wanted.types) {
            return true;
        }
        let read = self.value_read(tree);
        read.is_some_and(|value| value.is_taken(wanted.inputs))
    }

    /// The value `tree` reads, where it is that and nothing else.
    fn value_read(&self, tree: &Value) -> Option<&ValueHere> {
        let words = Words::get();
        let held = tree.as_object()?;
        let shape = words.shape(held.get(&words.tag)?.as_str()?)?;
        let WordForm::ValueName { value } = shape.form else {
            return None;
        };
        self.value(held.get(value)?.as_str()?)
    }

    /// Why `word` can't be read where the line stands, where it can't.
    pub(super) fn keeps_out(&self, word: &str) -> Option<String> {
        let vocabulary = Vocabulary::get();
        if self.of_the_sky && !vocabulary.is_shared(word) {
            return Some(
                "The sky is the same for everyone: ask about the hour, a time of day or the weather"
                    .to_owned(),
            );
        }
        if word == EACH && self.takes.as_ref().is_some_and(|takes| !takes.each) {
            return Some("Nobody is being moved here".to_owned());
        }
        let owners = vocabulary.word_owners(word);
        let owner = self.owner.filter(|_| !owners.is_empty())?;
        if owners.contains(&owner) {
            return None;
        }
        let owners: Vec<String> = owners.iter().map(|owner| one(owner.name())).collect();
        Some(format!("Only {} has it", join_or(&owners)))
    }
}

impl ValueHere {
    /// The tree of the line that reads it where `takes` says what is taken: one asked whether it is
    /// one of some words asks for the first. None where nothing would take it there.
    pub fn taken_by(&self, takes: Option<&ComesTo>) -> Option<Value> {
        let fits = |comes: Comes| {
            takes.is_none_or(|takes| {
                let inputs = takes.inputs;
                takes.held_by.is_some() || comes.fits(&takes.types) || self.is_taken(inputs)
            })
        };
        let words = Words::get();
        match &self.is {
            ValueIs::Said(said) => {
                let first = said
                    .first()
                    .filter(|_| fits(Comes::to(ValueType::Boolean)))?;
                words.said_to_be(&self.name, first)
            }
            ValueIs::Of(_) | ValueIs::Input(_) => {
                fits(self.comes()).then(|| words.named(&self.name))?
            }
        }
    }

    /// Whether one name may read this from one node and `other` from another.
    pub fn is_read_as(&self, other: &ValueHere) -> bool {
        match (&self.is, &other.is) {
            (ValueIs::Said(one), ValueIs::Said(another)) => one == another,
            (ValueIs::Said(_), _) | (_, ValueIs::Said(_)) => false,
            _ => self.comes().compares_with(&other.comes()),
        }
    }

    pub(super) fn comes(&self) -> Comes {
        match &self.is {
            ValueIs::Of(comes) => comes.clone(),
            ValueIs::Said(_) => Comes::Anything,
            ValueIs::Input(input) => Comes::to(input.ty.value_type()),
        }
    }

    /// Whether it is an input and one of those `taken` beside those filled with a value that fits.
    pub(super) fn is_taken(&self, taken: InputsTaken) -> bool {
        let ValueIs::Input(input) = &self.is else {
            return false;
        };
        match taken {
            InputsTaken::NoMore => false,
            InputsTaken::Any => true,
            InputsTaken::Places => input.ty == VariableType::Place,
            InputsTaken::Things => names_a_thing(input),
        }
    }
}

fn names_a_thing(input: &Variable) -> bool {
    input.table.is_some() || input.ty == VariableType::Audio
}

impl Words {
    /// The kind of thing the field `field` of `word` names, where it names one.
    fn table(&self, word: &str, field: &str) -> Option<String> {
        let shape = schema::non_null(self.root, self.field(word, field));
        schema::table_of(shape).map(str::to_owned)
    }
}
