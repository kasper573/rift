use std::sync::{Arc, OnceLock};

use jsonc_parser::ast::Value;
use jsonc_parser::common::Ranged;
use jsonc_parser::{CollectOptions, ParseOptions, parse_to_ast};

use super::report::ErrorPlace;
use super::rule_lists::RuleLists;

/// Where each value and key of a JSON file sits, by JSON pointer. A file is only indexed once a
/// place in it is asked for, which only a problem in it does.
pub struct JsonIndex {
    text: IndexedText,
    values: OnceLock<Vec<IndexedValue>>,
    strings: OnceLock<Vec<IndexedValue>>,
}

enum IndexedText {
    Read(String),
    /// That of the rules, which place what is in them by themselves.
    Rules(Arc<RuleLists>, OnceLock<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedValue {
    pub pointer: String,
    pub line: usize,
    pub column: usize,
    pub string: Option<String>,
    pub key: bool,
}

impl IndexedValue {
    /// Where in its file it is, as a problem with it is placed.
    pub(super) fn place(&self) -> ErrorPlace {
        ErrorPlace::Json {
            line: self.line,
            column: self.column,
            pointer: self.pointer.clone(),
        }
    }
}

impl JsonIndex {
    pub fn of(text: &str) -> JsonIndex {
        JsonIndex::of_text(IndexedText::Read(text.to_owned()))
    }

    pub(super) fn of_rules(rules: Arc<RuleLists>) -> JsonIndex {
        JsonIndex::of_text(IndexedText::Rules(rules, OnceLock::new()))
    }

    fn of_text(text: IndexedText) -> JsonIndex {
        JsonIndex {
            text,
            values: OnceLock::new(),
            strings: OnceLock::new(),
        }
    }

    /// `text` with its strings indexed at once, for a caller that asks where all of them are
    /// anyway.
    pub fn indexed(text: &str) -> JsonIndex {
        let index = JsonIndex::of(text);
        index.strings();
        index
    }

    pub fn position(&self, pointer: &str) -> Option<(usize, usize)> {
        if let IndexedText::Rules(rules, _) = &self.text {
            return rules.position(pointer);
        }
        let mut wanted = pointer.to_owned();
        loop {
            if let Some(value) = self
                .values()
                .iter()
                .find(|value| !value.key && value.pointer == wanted)
            {
                return Some((value.line, value.column));
            }
            let cut = wanted.rfind('/')?;
            wanted.truncate(cut);
        }
    }

    /// Every string value.
    pub fn strings(&self) -> &[IndexedValue] {
        self.strings.get_or_init(|| {
            let mut strings = Vec::new();
            if let Some(value) = self.ast() {
                visit_strings(
                    &mut strings,
                    &value,
                    &mut String::new(),
                    &Lines::of(self.text()),
                );
            }
            strings
        })
    }

    /// Every key.
    pub(super) fn keys(&self) -> impl Iterator<Item = &IndexedValue> {
        self.values().iter().filter(|value| value.key)
    }

    /// The first key an object states again after an earlier one of its name.
    pub(super) fn repeated(&self) -> Option<&IndexedValue> {
        let mut seen = std::collections::HashSet::new();
        self.keys().find(|key| !seen.insert(&key.pointer))
    }

    // Text that isn't JSON indexes nothing: its parse error carries a place of its own.
    fn values(&self) -> &[IndexedValue] {
        self.values.get_or_init(|| {
            let mut values = Vec::new();
            if let Some(value) = self.ast() {
                visit(&mut values, &value, String::new(), &Lines::of(self.text()));
            }
            values
        })
    }

    fn text(&self) -> &str {
        match &self.text {
            IndexedText::Read(text) => text,
            IndexedText::Rules(rules, text) => {
                text.get_or_init(|| String::from_utf8(rules.to_bytes()).unwrap_or_default())
            }
        }
    }

    fn ast(&self) -> Option<Value<'_>> {
        let parsed = parse_to_ast(self.text(), &CollectOptions::default(), &strict_json());
        parsed.ok().and_then(|parsed| parsed.value)
    }
}

/// Only the places of strings, with the pointer built in place: a file's other values are most of
/// it, and a reference is only ever a string.
fn visit_strings(
    strings: &mut Vec<IndexedValue>,
    value: &Value,
    pointer: &mut String,
    lines: &Lines,
) {
    let at = pointer.len();
    match value {
        Value::StringLit(literal) => {
            let (line, column) = lines.place(value.start());
            strings.push(IndexedValue {
                pointer: pointer.clone(),
                line,
                column,
                string: Some(literal.value.to_string()),
                key: false,
            });
        }
        Value::Object(object) => {
            for property in &object.properties {
                pointer.push('/');
                pointer.push_str(&escape(property.name.as_str()));
                visit_strings(strings, &property.value, pointer, lines);
                pointer.truncate(at);
            }
        }
        Value::Array(array) => {
            for (index, element) in array.elements.iter().enumerate() {
                pointer.push('/');
                pointer.push_str(&index.to_string());
                visit_strings(strings, element, pointer, lines);
                pointer.truncate(at);
            }
        }
        _ => {}
    }
}

fn visit(values: &mut Vec<IndexedValue>, value: &Value, pointer: String, lines: &Lines) {
    let (line, column) = lines.place(value.start());
    let string = match value {
        Value::StringLit(literal) => Some(literal.value.to_string()),
        _ => None,
    };
    values.push(IndexedValue {
        pointer: pointer.clone(),
        line,
        column,
        string,
        key: false,
    });
    match value {
        Value::Object(object) => {
            for property in &object.properties {
                let name = property.name.as_str();
                let inner = format!("{pointer}/{}", escape(name));
                let (line, column) = lines.place(property.name.start());
                values.push(IndexedValue {
                    pointer: inner.clone(),
                    line,
                    column,
                    string: Some(name.to_owned()),
                    key: true,
                });
                visit(values, &property.value, inner, lines);
            }
        }
        Value::Array(array) => {
            for (index, element) in array.elements.iter().enumerate() {
                visit(values, element, format!("{pointer}/{index}"), lines);
            }
        }
        _ => {}
    }
}

pub fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

pub fn unescape(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

fn strict_json() -> ParseOptions {
    ParseOptions {
        allow_comments: false,
        allow_loose_object_property_names: false,
        allow_trailing_commas: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn of(text: &'a str) -> Lines<'a> {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        Lines { text, starts }
    }

    fn place(&self, offset: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|&start| start <= offset);
        let column = self.text[self.starts[line - 1]..offset].chars().count() + 1;
        (line, column)
    }
}
