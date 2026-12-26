//! How a tree is typed as a line.

use engine::core::content::name_of;
use engine::core::script::WordForm;
use serde_json::{Map, Value};

use super::Names;
use super::words::{IS, LOOSEST, NO, Words, YES, asks_someone, spaced};
use crate::schema::{self, SchemaKind};

/// That it is the time of day `time`, as it is typed.
pub(super) fn during(time: &str) -> String {
    format!("during({})", name_typed(time))
}

/// Whether `name` can be typed as it is: a word with no space in it.
fn is_word(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && letters.all(|c| c.is_alphanumeric() || c == '_')
        && ![YES, NO, IS, "and", "or", "not"].contains(&name)
}

pub(super) fn name_typed(name: &str) -> String {
    if is_word(name) {
        name.to_owned()
    } else {
        format!("\"{name}\"")
    }
}

/// How the thing of `table` files name by `key` is typed: by its file's name where no other of
/// its kind goes by the same.
pub(super) fn thing_typed(names: &Names, table: &str, key: &str) -> String {
    let short = name_of(key);
    let keys = (names.things)(table);
    let alone = keys.iter().filter(|other| name_of(other) == short).count() <= 1;
    if alone && is_word(short) {
        short.to_owned()
    } else {
        format!("\"{key}\"")
    }
}

pub(super) struct Writing<'a> {
    pub names: &'a Names<'a>,
    pub words: &'static Words,
}

impl Writing<'_> {
    pub fn write(&self, tree: &Value, around: u8, line: &mut String) -> Option<()> {
        match tree {
            Value::Number(number) => line.push_str(&ui::words::figure(number.as_f64()?)),
            Value::Bool(held) => line.push_str(if *held { YES } else { NO }),
            Value::String(text) => line.push_str(&format!("\"{text}\"")),
            Value::Object(held) => {
                let word = held.get(&self.words.tag)?.as_str()?;
                self.write_word(word, held, None, around, line)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn write_word(
        &self,
        word: &str,
        held: &Map<String, Value>,
        who: Option<&Value>,
        around: u8,
        line: &mut String,
    ) -> Option<()> {
        let shape = self.words.shape(word)?;
        let text = |field: &str| held.get(field)?.as_str();
        match shape.form {
            WordForm::Bare => line.push_str(word),
            WordForm::ValueName { value: field } | WordForm::OwnWordOfField { field } => {
                line.push_str(text(field)?);
            }
            WordForm::ValueIs { value, is } => {
                line.push_str(&format!("{} {IS} {}", text(value)?, spaced(text(is)?)));
            }
            WordForm::WordOfField { field } => {
                line.push_str(text(field)?);
                line.push_str(&format!("({})", self.whom(who)?.unwrap_or_default()));
            }
            WordForm::About { who, value } => {
                let asked = held.get(value)?.as_object()?;
                let of = asked.get(&self.words.tag)?.as_str()?;
                self.write_word(of, asked, Some(held.get(who)?), around, line)?;
            }
            WordForm::Before { binds, of } => {
                let open = around > binds;
                line.push_str(if open { "(" } else { "" });
                line.push_str(&format!("{word} "));
                self.write(held.get(of)?, binds, line)?;
                line.push_str(if open { ")" } else { "" });
            }
            WordForm::Joined { binds, of } => {
                let open = around > binds;
                line.push_str(if open { "(" } else { "" });
                for (place, one) in held.get(of)?.as_array()?.iter().enumerate() {
                    if place > 0 {
                        line.push_str(&format!(" {word} "));
                    }
                    self.write(one, binds + 1, line)?;
                }
                line.push_str(if open { ")" } else { "" });
            }
            WordForm::Sign { binds, a, b } => {
                let open = around > binds;
                line.push_str(if open { "(" } else { "" });
                self.write(held.get(a)?, binds, line)?;
                line.push_str(&format!(" {word} "));
                self.write(held.get(b)?, binds + 1, line)?;
                line.push_str(if open { ")" } else { "" });
            }
            WordForm::CallOfOne { of, takes } => {
                let field = of.iter().find(|field| held.contains_key(**field))?;
                let first = held.get(*field)?;
                let mut said = Vec::new();
                if self.words.is_block(word, field) {
                    said.extend(self.whom(who)?);
                    said.extend(self.block_said(word, field, first)?);
                } else {
                    said.push(self.held(self.words.field(word, field), first)?);
                }
                said.extend(self.fields_said(word, (takes, &[]), held)?);
                line.push_str(&format!("{word}({})", said.join(", ")));
            }
            WordForm::Call { takes, keyed } => {
                self.write_call(word, held, (takes, keyed), who, line)?;
            }
            WordForm::CallIs { takes, is, .. } => {
                self.write_call(word, held, (takes, &[]), who, line)?;
                line.push_str(&format!(" {IS} {}", shape.said_as(text(is)?)));
            }
        }
        Some(())
    }

    /// Whom a word asks of, as its brackets say it: nothing where nobody has to be named. `who` is
    /// the one it names, where it is another than whoever the line belongs to.
    fn whom(&self, who: Option<&Value>) -> Option<Option<String>> {
        let Some(who) = who else {
            return Some(self.names.itself.word().map(str::to_owned));
        };
        let mut whom = String::new();
        self.write(who, LOOSEST, &mut whom)?;
        Some(Some(whom))
    }

    fn write_call(
        &self,
        word: &str,
        held: &Map<String, Value>,
        (takes, keyed): (&[&str], &[&str]),
        who: Option<&Value>,
        line: &mut String,
    ) -> Option<()> {
        line.push_str(word);
        let asks = asks_someone(word);
        let mut said: Vec<String> = Vec::new();
        if asks {
            said.extend(self.whom(who)?);
        }
        if let [only] = takes
            && let Some(block) = held.get(*only)
            && self.words.is_block(word, only)
        {
            said.extend(self.block_said(word, only, block)?);
        } else {
            said.extend(self.fields_said(word, (takes, keyed), held)?);
        }
        if !said.is_empty() {
            line.push_str(&format!("({})", said.join(", ")));
        }
        Some(())
    }

    /// The fields `word` takes in its brackets: those of `takes` by place, the `keyed` by name.
    fn fields_said(
        &self,
        word: &str,
        (takes, keyed): (&[&str], &[&str]),
        held: &Map<String, Value>,
    ) -> Option<Vec<String>> {
        let mut said = Vec::new();
        for field in takes {
            if let Some(value) = held.get(*field) {
                said.push(self.held(self.words.field(word, field), value)?);
            }
        }
        for field in keyed {
            if let Some(value) = held.get(*field) {
                let value = self.held(self.words.field(word, field), value)?;
                said.push(format!("{field} {value}"));
            }
        }
        Some(said)
    }

    /// The fields of a block as they stand in brackets: the first by place, the others by name.
    fn block_said(&self, word: &str, field: &str, block: &Value) -> Option<Vec<String>> {
        let shape = schema::non_null(self.words.root, self.words.field(word, field));
        let fields = schema::properties(shape);
        let mut all = Vec::new();
        for (place, (name, shape)) in fields.iter().enumerate() {
            let Some(value) = block.get(name.as_str()) else {
                continue;
            };
            let each: Vec<&Value> = match value {
                Value::Array(list) => list.iter().collect(),
                one => vec![one],
            };
            for one in each {
                let said = self.held(shape, one)?;
                all.push(if place == 0 {
                    said
                } else {
                    format!("{name} {said}")
                });
            }
        }
        Some(all)
    }

    /// How what a field of the shape `shape` holds is typed.
    fn held(&self, shape: &Value, value: &Value) -> Option<String> {
        let root = self.words.root;
        let shape = schema::non_null(root, shape);
        if std::ptr::eq(shape, self.words.whole) {
            let mut line = String::new();
            self.write(value, LOOSEST, &mut line)?;
            return Some(line);
        }
        if let (Some(table), Some(key)) = (schema::table_of(shape), value.as_str()) {
            return Some(thing_typed(self.names, table, key));
        }
        match (schema::kind(root, shape), value) {
            (SchemaKind::Array(items), Value::Array(list)) => {
                let said: Option<Vec<String>> =
                    list.iter().map(|one| self.held(items, one)).collect();
                Some(said?.join(" "))
            }
            (SchemaKind::Choice(among), Value::String(text)) => {
                let table = among
                    .iter()
                    .find_map(|one| schema::table_of(one))
                    .filter(|table| engine::core::content::table_of(text) == Some(*table));
                Some(match table {
                    Some(table) => thing_typed(self.names, table, text),
                    None => name_typed(text),
                })
            }
            (SchemaKind::Enum(_) | SchemaKind::Text, Value::String(text)) => Some(name_typed(text)),
            (_, Value::Bool(held)) => Some(if *held { YES } else { NO }.to_owned()),
            (_, Value::Number(number)) => Some(ui::words::figure(number.as_f64()?)),
            _ => {
                let mut line = String::new();
                self.write(value, LOOSEST, &mut line)?;
                Some(line)
            }
        }
    }
}
