//! How a text of the game's files names a thing of the game: by a reference, which the loader holds
//! to a thing there is, and in whose place players read the thing's own name.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::files::{RULES_FILE, table_of};
pub(crate) use super::id::name_in_scope;
use super::id::written_path;
use super::mark::SchemaMark;

/// The tag a reference stands in: `<ref>town/smith.npc.json</ref>`.
pub const REF: &str = "ref";
const OPENS: &str = "<ref>";
const CLOSES: &str = "</ref>";

/// Words players read, in which a thing of the game is named by a [`ThingRef`]. It reads as what
/// players read, and is written as its file has it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GameText {
    read: Arc<str>,
    written: Arc<str>,
}

impl GameText {
    /// The words as players read them.
    pub fn as_str(&self) -> &str {
        &self.read
    }

    pub fn is_empty(&self) -> bool {
        self.read.is_empty()
    }

    /// The words as the file has them, references and all.
    pub fn written(&self) -> &str {
        &self.written
    }
}

/// A thing of the game as a text names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThingRef {
    /// The content file of the thing, or for a row of the rules `rules.json/<table>/<word>`.
    pub path: String,
    /// The name of a place in the thing, where the text names that.
    pub place: Option<String>,
    /// Which of the forms the thing states of its name stands in the text, for its name itself none.
    pub form: Option<String>,
}

impl ThingRef {
    /// The thing at `path`, by its name.
    pub fn to(path: impl Into<String>) -> ThingRef {
        ThingRef {
            path: path.into(),
            place: None,
            form: None,
        }
    }

    /// The row of `table` in the rules that goes by `word`, by its name.
    pub fn to_row(table: &str, word: &str) -> ThingRef {
        ThingRef::to(format!("{RULES_FILE}/{table}/{word}"))
    }

    /// What stands between the tags of a reference.
    pub fn read(inner: &str) -> Result<ThingRef, String> {
        let named = inner.trim();
        if named.is_empty() || named.contains(['<', '>', '{', '}']) {
            return Err(format!(
                "a reference holds the path of the thing it names, not {named:?}"
            ));
        }
        if let Some((path, place)) = place_in(named) {
            return Ok(ThingRef {
                place: Some(place.to_owned()),
                ..ThingRef::to(path)
            });
        }
        let form = named.rsplit_once(',');
        Ok(match form.map(|(path, form)| (path.trim(), form.trim())) {
            Some((path, form)) if is_form(form) => ThingRef {
                form: Some(form.to_owned()),
                ..ThingRef::to(path)
            },
            _ => ThingRef::to(named),
        })
    }

    /// The whole reference as a text holds it.
    pub fn written(&self) -> String {
        format!("{OPENS}{self}{CLOSES}")
    }

    /// The type of the thing and what its table knows it by: its path, or its word.
    pub fn known_as(&self) -> Option<(&str, &str)> {
        if self.path.starts_with(RULES_FILE) {
            return self.of_rules();
        }
        Some((table_of(&self.path)?, &self.path))
    }

    /// The table of the rules and the word of the row it names, for one that names a row.
    pub fn of_rules(&self) -> Option<(&str, &str)> {
        let row = self.path.strip_prefix(RULES_FILE)?.strip_prefix('/')?;
        row.split_once('/')
    }

    /// The whole reference with the thing at `to` in the place of the one at `path`, for a
    /// reference to that one.
    pub fn renamed(&self, path: &str, to: &str) -> Option<String> {
        (self.path == path).then(|| {
            let moved = ThingRef {
                path: to.to_owned(),
                ..self.clone()
            };
            moved.written()
        })
    }

    /// The same reference to the thing itself, by its name.
    pub fn whole(&self) -> ThingRef {
        ThingRef::to(self.path.clone())
    }
}

impl fmt::Display for ThingRef {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.path)?;
        if let Some(place) = &self.place {
            write!(f, "/{place}")?;
        }
        if let Some(form) = &self.form {
            write!(f, ", {form}")?;
        }
        Ok(())
    }
}

/// What a thing's name is in the other forms texts need it in, by a word of the game's own for each:
/// a sentence that names several of a thing, or a language that bends its names, takes the form
/// that fits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NameForms(pub BTreeMap<FormWord, GameText>);

impl NameForms {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl JsonSchema for NameForms {
    fn schema_name() -> Cow<'static, str> {
        "NameForms".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = BTreeMap::<String, GameText>::json_schema(generator);
        super::based::laid_as_group(&mut schema);
        schema
    }

    fn inline_schema() -> bool {
        true
    }
}

/// The word a form of a name goes by.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FormWord(String);

impl TryFrom<String> for FormWord {
    type Error = String;

    fn try_from(word: String) -> Result<FormWord, String> {
        if is_form(&word) {
            Ok(FormWord(word))
        } else {
            Err(format!(
                "{word:?} is no word for a form: lowercase letters, digits and _ alone"
            ))
        }
    }
}

impl From<FormWord> for String {
    fn from(word: FormWord) -> String {
        word.0
    }
}

/// Every reference `text` holds as it is written, and where.
pub fn references_in(text: &str) -> Vec<(Range<usize>, ThingRef)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(opens) = text[from..].find(OPENS).map(|at| from + at) {
        let inner = opens + OPENS.len();
        let Some(closes) = text[inner..].find(CLOSES).map(|at| inner + at) else {
            break;
        };
        from = closes + CLOSES.len();
        if let Ok(thing) = ThingRef::read(&text[inner..closes]) {
            found.push((opens..from, thing));
        }
    }
    found
}

/// `text` with each reference it holds become what `to` makes of it, where it makes anything.
pub fn with_references(text: &str, to: impl Fn(&ThingRef) -> Option<String>) -> String {
    let mut written = String::with_capacity(text.len());
    let mut from = 0;
    for (at, thing) in references_in(text) {
        if let Some(now) = to(&thing) {
            written.push_str(&text[from..at.start]);
            written.push_str(&now);
            from = at.end;
        }
    }
    written.push_str(&text[from..]);
    written
}

/// `text` naming each thing by where the scope being written in has it go.
pub(crate) fn written_in_scope(text: &str) -> String {
    with_references(text, |thing| {
        let path = written_path(&thing.path);
        (path != thing.path)
            .then(|| thing.renamed(&thing.path, &path))
            .flatten()
    })
}

/// `text` as players read it, its references met in the scope being read in.
fn read_in_scope(text: &str) -> Result<String, String> {
    let found = references_in(text);
    if found.len() != text.matches(OPENS).count() {
        return Err(format!(
            "invalid value: a reference that isn't whole, expected {OPENS}the path of a thing{CLOSES}"
        ));
    }
    Ok(with_references(text, |thing| Some(name_in_scope(thing))))
}

/// The path of a thing kept in a folder and what `named` has after it, where it names something in
/// the thing.
fn place_in(named: &str) -> Option<(&str, &str)> {
    if named.starts_with(RULES_FILE) {
        return None;
    }
    let mut cuts = named.match_indices('/').map(|(at, _)| at);
    let at = cuts.find(|&at| at > 0 && table_of(&named[..at]).is_some())?;
    let place = &named[at + 1..];
    (!place.is_empty()).then_some((&named[..at], place))
}

fn is_form(word: &str) -> bool {
    word.starts_with(|first: char| first.is_ascii_lowercase())
        && word
            .chars()
            .all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

impl TryFrom<String> for GameText {
    type Error = String;

    fn try_from(written: String) -> Result<GameText, String> {
        let written: Arc<str> = written.into();
        let read = if written.contains(OPENS) {
            read_in_scope(&written)?.into()
        } else {
            written.clone()
        };
        Ok(GameText { written, read })
    }
}

/// Words that name nothing, read as they are.
impl From<&str> for GameText {
    fn from(words: &str) -> GameText {
        let words: Arc<str> = words.into();
        GameText {
            written: words.clone(),
            read: words,
        }
    }
}

impl Default for GameText {
    fn default() -> GameText {
        GameText::from("")
    }
}

impl From<GameText> for String {
    fn from(text: GameText) -> String {
        text.read.to_string()
    }
}

impl From<&GameText> for String {
    fn from(text: &GameText) -> String {
        text.read.to_string()
    }
}

impl Deref for GameText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.read
    }
}

impl AsRef<str> for GameText {
    fn as_ref(&self) -> &str {
        &self.read
    }
}

impl PartialEq<str> for GameText {
    fn eq(&self, words: &str) -> bool {
        *self.read == *words
    }
}

impl PartialEq<String> for GameText {
    fn eq(&self, words: &String) -> bool {
        *self.read == **words
    }
}

impl PartialEq<&str> for GameText {
    fn eq(&self, words: &&str) -> bool {
        *self.read == **words
    }
}

impl fmt::Display for GameText {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(&self.read)
    }
}

impl fmt::Debug for GameText {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self.written)
    }
}

impl Serialize for GameText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&written_in_scope(&self.written))
    }
}

impl<'de> Deserialize<'de> for GameText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<GameText, D::Error> {
        GameText::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for GameText {
    fn schema_name() -> Cow<'static, str> {
        "GameText".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = String::json_schema(generator);
        SchemaMark::Words.set(&mut schema, true);
        SchemaMark::Refers.set(&mut schema, true);
        schema
    }

    fn inline_schema() -> bool {
        true
    }
}
