//! A text something says: words with the styles, pauses and caps their tags give, and the values
//! filled in as it is said.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use formatjs_icu_messageformat_parser::ArgumentKind;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use strum::{IntoStaticStr, VariantArray};

use crate::core::content::text::written_in_scope;
use crate::core::content::{RowCheck, SchemaMark, ThingRef};
use crate::core::script::{Expr, Lowering, Value, WordsDef};
use crate::core::text::LineText;
use crate::systems::messages::tags::{self, TextRun};
use crate::systems::messages::{ArgumentKindOf, Phrase, Rich, Text};

/// Words something says. Every `{name}` in them stands for a value said as text: as a file writes
/// them, what is kept or given under that name where they are said, and once the step that says
/// them is lowered, the value that name was lowered to.
#[derive(Clone, PartialEq)]
pub struct ScriptText {
    text: Phrase,
    values: BTreeMap<String, Expr>,
}

impl ScriptText {
    /// `text` said with `values`, refused where a value is one the text never says.
    pub fn new(text: Phrase, values: BTreeMap<String, Expr>) -> Result<ScriptText, String> {
        for (name, uses) in text.arguments() {
            let read_as_text = uses.iter().all(|used| Text::USES.contains(used));
            if !read_as_text || uses.contains(&ArgumentKind::Number) {
                return Err(format!("{{{name}}} is filled in as words alone"));
            }
        }
        let used = text.arguments();
        if let Some(unused) = values
            .keys()
            .find(|name| !used.iter().any(|(used, _)| used == *name))
        {
            return Err(format!("the text never says its value {unused}"));
        }
        Ok(ScriptText { text, values })
    }

    /// The words `runs` read as, said with those of `values` they name.
    pub fn of_runs(
        runs: &[TextRun],
        mut values: BTreeMap<String, Expr>,
    ) -> Result<ScriptText, String> {
        let text = Phrase::unfinished(tags::written(runs))?;
        let used = text.arguments();
        values.retain(|name, _| used.iter().any(|(used, _)| used == name));
        ScriptText::new(text, values)
    }

    /// `words` said as they are, whatever they hold.
    pub fn plain(words: impl Into<String>) -> ScriptText {
        ScriptText::of_runs(&[TextRun::words(words)], BTreeMap::new())
            .expect("words alone are written so that they read as themselves")
    }

    /// The runs the words are written in.
    pub fn runs(&self) -> Vec<TextRun> {
        tags::runs(self.text.source()).expect("a text is read only when its runs are")
    }

    /// What players read where the words name `thing`.
    pub fn called(&self, thing: &ThingRef) -> &str {
        self.text.called(thing).unwrap_or_default()
    }

    /// The words as they are written, tags and all.
    pub fn source(&self) -> &str {
        self.text.source()
    }

    /// Every value the words were lowered with, by its name.
    pub fn named(&self) -> &BTreeMap<String, Expr> {
        &self.values
    }

    /// The words as a step says them: each value they name is one the node saying them reads.
    pub fn lowered(&self, cx: &mut Lowering) -> ScriptText {
        let values = (self.text.arguments().into_iter())
            .map(|(name, _)| {
                let value = self.values.get(&name).cloned();
                let value = value.unwrap_or_else(|| cx.value(&name));
                (name, value)
            })
            .collect();
        ScriptText {
            text: self.text.clone(),
            values,
        }
    }

    /// The name of a value the words say that nothing was lowered for: words said where nothing
    /// is kept or given name none.
    pub fn unfilled(&self) -> Option<String> {
        let mut names = self.text.arguments().into_iter().map(|(name, _)| name);
        names.find(|name| !self.values.contains_key(name))
    }

    /// Whether nothing is written yet: no word, whatever tags stand there.
    pub fn is_blank(&self) -> bool {
        self.words().trim().is_empty()
    }

    /// The words alone, as someone who sees no style reads them.
    pub fn words(&self) -> String {
        self.runs()
            .iter()
            .map(|run| match run {
                TextRun::Words { text, .. } => text.clone(),
                TextRun::Key(action) => <&'static str>::from(*action).to_owned(),
                TextRun::Thing { thing, .. } => self.called(thing).to_owned(),
                TextRun::Filled { source, .. } => source.clone(),
            })
            .collect()
    }

    /// What is said, each value as `values` has it in the order [`WordsDef::values`] lists them.
    pub fn said(&self, values: &[Value]) -> LineText {
        let mut values = values.iter();
        let arguments = self.values.keys().map(|name| {
            let value = values.next().map(Value::as_text).unwrap_or_default();
            (name.clone(), Rich::from(Text::from(value)))
        });
        self.text.line(arguments.collect())
    }

    /// How many words the text has, whatever is filled in counting as one.
    pub fn word_count(&self) -> usize {
        self.runs()
            .iter()
            .map(|run| match run {
                TextRun::Words { text, .. } => text.split_whitespace().count(),
                TextRun::Key(_) | TextRun::Thing { .. } | TextRun::Filled { .. } => 1,
            })
            .sum()
    }

    /// Refuses, at `pointer`, a pause in words that show whole rather than typed out.
    pub fn check_unspoken(&self, pointer: &str, cx: &mut RowCheck) {
        self.text.check_unspoken(pointer, cx);
    }
}

/// What words said somewhere can wear or hold, where not every style and pause: marked on the field
/// that holds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum LineTakes {
    /// Every style and no pause, as the words show whole.
    Styles,
    /// One motion round all of them, and no pause.
    OneMotion,
    /// Neither a style nor a pause.
    NoStyle,
}

impl LineTakes {
    /// What `field` is marked with.
    pub fn of(field: &serde_json::Value) -> Option<LineTakes> {
        let marked = SchemaMark::LineTakes.text_on(field)?;
        let mut all = LineTakes::VARIANTS.iter().copied();
        all.find(|takes| <&'static str>::from(*takes) == marked)
    }

    /// Marks a field with it, as a derive's `transform`.
    pub fn marked(self) -> impl FnMut(&mut Schema) {
        SchemaMark::LineTakes.with(<&'static str>::from(self))
    }
}

impl TryFrom<&str> for ScriptText {
    type Error = String;

    fn try_from(source: &str) -> Result<ScriptText, String> {
        ScriptText::new(Phrase::unfinished(source.to_owned())?, BTreeMap::new())
    }
}

impl WordsDef for ScriptText {
    fn values(&self) -> Vec<&Expr> {
        self.values.values().collect()
    }
}

/// A text with values, as files write it. One without is written as its words alone.
#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "words with values")]
struct FilledText {
    /// The words, with `{name}` where the value of that name stands.
    #[schemars(schema_with = "words_schema")]
    text: String,
    /// The values the words name.
    values: BTreeMap<String, Expr>,
}

impl Serialize for ScriptText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.values.is_empty() {
            return self.text.serialize(serializer);
        }
        FilledText {
            text: written_in_scope(self.source()),
            values: self.values.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ScriptText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ScriptText, D::Error> {
        deserializer.deserialize_any(TextVisitor)
    }
}

struct TextVisitor;

impl<'de> Visitor<'de> for TextVisitor {
    type Value = ScriptText;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "words, or words with values")
    }

    fn visit_str<E: serde::de::Error>(self, source: &str) -> Result<ScriptText, E> {
        ScriptText::try_from(source).map_err(E::custom)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<ScriptText, A::Error> {
        let row = FilledText::deserialize(MapAccessDeserializer::new(map))?;
        Phrase::unfinished(row.text)
            .and_then(|text| ScriptText::new(text, row.values))
            .map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for ScriptText {
    fn schema_name() -> Cow<'static, str> {
        "ScriptText".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut words = words_schema(generator);
        words.insert("title".to_owned(), "words alone".into());
        let filled = FilledText::json_schema(generator);
        let mut schema = schemars::json_schema!({ "anyOf": [words, filled] });
        SchemaMark::Line.set(&mut schema, true);
        schema
    }
}

fn words_schema(_: &mut SchemaGenerator) -> Schema {
    let mut schema = schemars::json_schema!({ "type": "string" });
    SchemaMark::Words.set(&mut schema, true);
    SchemaMark::Refers.set(&mut schema, true);
    schema
}
