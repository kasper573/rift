//! Every word of an expression: how each is typed, as the engine says it, and what it holds.

use std::collections::HashMap;
use std::sync::LazyLock;

use engine::core::script::{ComesTo, Formula, Vocabulary, WordForm};
use serde_json::{Map, Value};

use crate::schema::{self, SchemaKind};

/// A word and the shape a file holds it in.
pub(super) struct Shape {
    pub(super) word: &'static str,
    pub(super) form: WordForm,
    pub(super) means: &'static str,
    held: &'static Value,
}

pub(super) const LOOSEST: u8 = 0;

pub(super) const EACH: &str = "each";
pub(super) const IS: &str = "is";
pub(super) const YES: &str = "yes";
pub(super) const NO: &str = "no";

/// The words by name, in the order the engine lists them.
pub(super) struct Words {
    pub(super) root: &'static Value,
    /// The shape of a formula itself, which a word that holds another refers to.
    pub(super) whole: &'static Value,
    /// The field every word says its name in.
    pub(super) tag: String,
    all: Vec<Shape>,
    by_name: HashMap<&'static str, usize>,
    tables: Vec<String>,
}

impl Words {
    pub(super) fn get() -> &'static Words {
        static WORDS: LazyLock<Words> = LazyLock::new(|| {
            let root = schema::of_type::<Formula>();
            let held = schema::tagged_variants(root, root);
            let tag = held
                .first()
                .map(|variant| variant.field.clone())
                .unwrap_or_default();
            let vocabulary = Vocabulary::get();
            let all: Vec<Shape> = vocabulary
                .word_names()
                .filter_map(|word| {
                    let variant = held.iter().find(|variant| variant.tag == word)?;
                    let says = vocabulary.word_says(word);
                    Some(Shape {
                        word,
                        form: says.form,
                        means: says.means,
                        held: variant.schema,
                    })
                })
                .collect();
            let mut tables = Vec::new();
            for shape in &all {
                named_in(root, shape.held, &mut tables);
            }
            let by_name = (all.iter().enumerate())
                .map(|(at, shape)| (shape.word, at))
                .collect();
            Words {
                root,
                whole: schema::resolve(root, root),
                tag,
                all,
                by_name,
                tables,
            }
        });
        &WORDS
    }

    pub(super) fn all(&self) -> &[Shape] {
        &self.all
    }

    pub(super) fn shape(&self, word: &str) -> Option<&Shape> {
        self.by_name.get(word).map(|at| &self.all[*at])
    }

    pub(super) fn field(&self, word: &str, field: &str) -> &'static Value {
        self.shape(word)
            .map_or(&Value::Null, |shape| schema::property(shape.held, field))
    }

    /// The word that asks another of someone, with the fields it names the one and the other in.
    pub(super) fn about(&self) -> Option<(&'static str, &'static str, &'static str)> {
        self.all.iter().find_map(|shape| match shape.form {
            WordForm::About { who, value } => Some((shape.word, who, value)),
            _ => None,
        })
    }

    /// The tree that reads the value a node goes by the name `name`, and nothing else.
    pub(super) fn named(&self, name: &str) -> Option<Value> {
        self.all.iter().find_map(|shape| match shape.form {
            WordForm::ValueName { value } => Some(self.tree(shape.word, [(value, name.into())])),
            _ => None,
        })
    }

    /// The tree that asks whether the value of the name `name` is said to be `said`.
    pub(super) fn said_to_be(&self, name: &str, said: &str) -> Option<Value> {
        self.all.iter().find_map(|shape| match shape.form {
            WordForm::ValueIs { value, is } => {
                Some(self.tree(shape.word, [(value, name.into()), (is, said.into())]))
            }
            _ => None,
        })
    }

    pub(super) fn tree<const N: usize>(&self, word: &str, fields: [(&str, Value); N]) -> Value {
        let mut held = Map::new();
        held.insert(self.tag.clone(), Value::from(word));
        for (field, value) in fields {
            held.insert(field.to_owned(), value);
        }
        Value::Object(held)
    }

    pub(super) fn needed(&self, word: &str, field: &str) -> bool {
        self.shape(word)
            .is_some_and(|shape| schema::required(shape.held).contains(&field))
    }

    /// Whether the field `field` of `word` holds fields of its own.
    pub(super) fn is_block(&self, word: &str, field: &str) -> bool {
        let held = schema::non_null(self.root, self.field(word, field));
        matches!(schema::kind(self.root, held), SchemaKind::Object)
            && !std::ptr::eq(held, self.whole)
    }

    /// The kinds of thing the words name, each once.
    pub(super) fn tables(&self) -> &[String] {
        &self.tables
    }

    /// Whether a value of the shape `shape` may be a formula beside what else it may be.
    pub(super) fn may_be_worked_out(&self, shape: &Value) -> bool {
        let mut among = schema::alternatives(shape).iter();
        among.any(|one| std::ptr::eq(schema::resolve(self.root, one), self.whole))
    }

    /// What the formula in the field `field` of `word` comes to: anything, where it doesn't say.
    pub(super) fn comes_to(&self, word: &str, field: &str) -> Option<ComesTo> {
        schema::comes_to(self.root, self.field(word, field))
    }

    /// The words a field of a word is one of.
    pub(super) fn said(&self, word: &str, field: &str) -> Vec<String> {
        match schema::kind(self.root, self.field(word, field)) {
            SchemaKind::Enum(said) => said,
            _ => Vec::new(),
        }
    }

    /// The shape typed by a word of one of its fields: one asked of someone, as a stat is, or a
    /// number of the thing's own.
    pub(super) fn by_field(&self, typed: &str, of_someone: bool) -> Option<(&Shape, &'static str)> {
        self.all.iter().find_map(|shape| {
            let field = match shape.form {
                WordForm::WordOfField { field } if of_someone => field,
                WordForm::OwnWordOfField { field } if !of_someone => field,
                _ => return None,
            };
            let said = self.said(shape.word, field);
            said.iter()
                .any(|said| said == typed)
                .then_some((shape, field))
        })
    }

    pub(super) fn every_typed(&self) -> Vec<String> {
        let mut typed = Vec::new();
        for shape in &self.all {
            match shape.form {
                WordForm::WordOfField { field } | WordForm::OwnWordOfField { field } => {
                    typed.extend(self.said(shape.word, field));
                }
                WordForm::Bare
                | WordForm::Call { .. }
                | WordForm::CallIs { .. }
                | WordForm::CallOfOne { .. }
                | WordForm::Before { .. }
                | WordForm::Joined { .. } => typed.push(shape.word.to_owned()),
                WordForm::Sign { .. }
                | WordForm::ValueName { .. }
                | WordForm::ValueIs { .. }
                | WordForm::About { .. } => {}
            }
        }
        typed
    }
}

impl Shape {
    /// How `held`, one of the words it can be said to be, is typed after its `is`.
    pub(super) fn said_as(&self, held: &str) -> String {
        let said = match self.form {
            WordForm::CallIs { said, .. } => said,
            _ => &[],
        };
        said.iter()
            .find(|(written, _)| *written == held)
            .map_or_else(|| spaced(held), |(_, said)| (*said).to_owned())
    }
}

/// A word a file holds as it is typed on a line.
pub(super) fn spaced(word: &str) -> String {
    word.replace('_', " ")
}

/// Adds the kinds of thing the fields of `held` name, those of the fields they hold among them.
fn named_in(root: &Value, held: &Value, into: &mut Vec<String>) {
    for (_, field) in schema::properties(held) {
        let shape = schema::non_null(root, field);
        let among = std::iter::once(shape).chain(schema::alternatives(shape));
        let tables = among.filter_map(|one| schema::table_of(schema::resolve(root, one)));
        for table in tables {
            if !into.iter().any(|known| known == table) {
                into.push(table.to_owned());
            }
        }
        if matches!(schema::kind(root, shape), SchemaKind::Object) {
            named_in(root, shape, into);
        }
    }
}

pub(super) fn asks_someone(word: &str) -> bool {
    Vocabulary::get().asks_someone(word)
}
