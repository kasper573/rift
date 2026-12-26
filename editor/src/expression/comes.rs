//! What trees come to, as far as their words, the names on them and where they stand tell: by what
//! the engine says each word gives and each field takes.

use engine::core::script::{ComesTo, Gives, InputsTaken, ValueType, VariableType, Vocabulary};
use serde_json::{Map, Value};
use ui::words::join_or;

use super::read::one;
use super::words::{EACH, Form, INPUT, ME, THEM, Words};
use super::{InputName, Names};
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
        InputsTaken::Places => said.push("an input filled with a place".to_owned()),
        InputsTaken::Things => said.push("an input filled with a thing".to_owned()),
        InputsTaken::Any => said.push("an input".to_owned()),
    }
    join_or(&said)
}

impl Names<'_> {
    /// What `tree` comes to where it stands.
    pub fn comes(&self, tree: &Value) -> Comes {
        match tree {
            Value::Bool(_) => Comes::to(ValueType::Boolean),
            Value::Number(number) if number.is_f64() => Comes::to(ValueType::Number),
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
            Gives::Them => self.them_comes(),
            Gives::Asked => match shape.form {
                Form::About { value, .. } => self.comes(held.get(value)?),
                _ => return None,
            },
            Gives::Named => match shape.form {
                Form::Named { field } => self.named_comes(word, held.get(field)?.as_str()?),
                _ => return None,
            },
            Gives::ByWord(_) => match shape.form {
                Form::Own { field } => Comes::To(self.own(word, held.get(field)?.as_str()?)),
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
                    Form::Sign { a, b, .. } => (a, b),
                    Form::Call { takes: [a, b], .. } => (*a, *b),
                    _ => return None,
                };
                let whole = Comes::to(ValueType::Integer);
                match (self.comes(held.get(a)?), self.comes(held.get(b)?)) {
                    (a, b) if a == whole && b == whole => whole,
                    (Comes::Anything, _) | (_, Comes::Anything) => {
                        Comes::To(vec![ValueType::Integer, ValueType::Number])
                    }
                    _ => Comes::to(ValueType::Number),
                }
            }
        })
    }

    fn named_comes(&self, word: &str, name: &str) -> Comes {
        if word == INPUT {
            let input = self.inputs.iter().find(|input| input.name == name);
            return input.map_or(Comes::Anything, InputName::comes);
        }
        let mut kept = self.kept.iter().flatten();
        let kept = kept.find(|kept| kept.name == name);
        kept.map_or(Comes::Anything, |kept| kept.comes.clone())
    }

    /// Whether a value is known to be kept as `name`.
    pub(super) fn keeps(&self, name: &str) -> bool {
        self.kept.iter().flatten().any(|kept| kept.name == name)
    }

    /// Whoever *them* is: one or several, or either where nothing tells.
    pub(super) fn them_comes(&self) -> Comes {
        match self.known.several {
            Some(true) => Comes::to(ValueType::Actors),
            Some(false) => Comes::to(ValueType::Actor),
            None => Comes::To(vec![ValueType::Actor, ValueType::Actors]),
        }
    }

    /// What the number `name`, which `word` reads of the thing's own, may come to: nothing where
    /// the thing has no such number.
    pub(super) fn own(&self, word: &str, name: &str) -> Vec<ValueType> {
        let vocabulary = Vocabulary::get();
        let Gives::ByWord(gives) = vocabulary.gives(word) else {
            return Vec::new();
        };
        let owners = match &self.known.owner {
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
        let input = self.input_read(tree);
        input.is_some_and(|input| input.is_taken(wanted.inputs))
    }

    /// The input `tree` reads, where it is that and nothing else.
    fn input_read(&self, tree: &Value) -> Option<&InputName> {
        let words = Words::get();
        let Form::Named { field } = words.shape(INPUT)?.form else {
            return None;
        };
        let held = tree.as_object()?;
        let is_input = held.get(&words.tag)?.as_str() == Some(INPUT);
        let name = held.get(field).filter(|_| is_input)?.as_str()?;
        self.inputs.iter().find(|input| input.name == name)
    }

    /// Why `word` can't be read where the line stands, where it can't.
    pub(super) fn keeps_out(&self, word: &str) -> Option<String> {
        let vocabulary = Vocabulary::get();
        // What the sky is asked of someone is asked of *me* alone, which says nothing of who.
        if self.of_the_sky && word != ME && !vocabulary.is_shared(word) {
            return Some(
                "The sky is the same for everyone: ask about the hour, a time of day or the weather"
                    .to_owned(),
            );
        }
        let missing = match word {
            ME if !self.known.me => Some("Nobody is known to do it here"),
            THEM if !self.known.them => Some("Nobody else is known here"),
            EACH if self.takes.as_ref().is_some_and(|takes| !takes.each) => {
                Some("Nobody is being moved here")
            }
            _ => None,
        };
        if missing.is_some() {
            return missing.map(str::to_owned);
        }
        let owners = vocabulary.word_owners(word);
        let owner = self.known.owner.filter(|_| !owners.is_empty());
        if owner.is_some_and(|owner| !owners.contains(&owner)) {
            let owners: Vec<String> = owners.iter().map(|owner| one(owner.name())).collect();
            return Some(format!("Only {} has it", join_or(&owners)));
        }
        let told_as = vocabulary.told_as(word);
        let told = self.known.told.filter(|_| !told_as.is_empty())?;
        let tells = told.iter().any(|(name, _)| told_as.contains(name));
        (!tells).then(|| "Nothing that happens here tells it".to_owned())
    }
}

impl InputName {
    pub(super) fn comes(&self) -> Comes {
        Comes::to(self.takes.ty().value_type())
    }

    /// Whether it is one of those `taken` beside the inputs filled with a value that fits.
    pub(super) fn is_taken(&self, taken: InputsTaken) -> bool {
        match taken {
            InputsTaken::NoMore => false,
            InputsTaken::Any => true,
            InputsTaken::Places => self.takes.ty() == VariableType::Place,
            InputsTaken::Things => {
                self.takes.table().is_some() || self.takes.ty() == VariableType::Audio
            }
        }
    }
}

impl Words {
    /// The kind of thing the field `field` of `word` names, where it names one.
    fn table(&self, word: &str, field: &str) -> Option<String> {
        let shape = schema::non_null(self.root, self.field(word, field));
        schema::table_of(shape).map(str::to_owned)
    }
}
