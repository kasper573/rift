//! The types whose content is too small for a file of its own: each keeps its rows as a list of the
//! game's rules, one file at the game's root, or as the lists that the files of another type keep,
//! as many as the game likes. A row goes by its word, which files name it by whichever list it is in
//! and which never changes, and saves name it by its identity, as they do a file.

use std::any::Any;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::Arc;

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::files::{FileShape, Listing, RULES_FILE, table_of};
use super::id::{ContentScope, nearest, with_content};
use super::identity::{FileNames, Heads, ID, NamedInList, RowPlace};
use super::layers::LayerFile;
use super::load::{
    ContentFolder, ContentRegistry, FileKey, ParseError, TableLoader, parse_listed, shape_problem,
};
use super::locate::JsonIndex;
use super::mark::SchemaMark;
use super::named::RowNames;
use super::report::{ContentProblem, ErrorPlace, LoadError};
use super::table::Content;

/// The key a row states its word under.
pub(super) const WORD: &str = "word";

/// A row as its list keeps it: its word, its type's own fields, and its identity, where that is not
/// its word.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Worded<Own> {
    /// The word every file names it by.
    #[schemars(transform = SchemaMark::Word.with(true))]
    pub word: String,
    #[serde(flatten)]
    pub own: Own,
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// The names of the rows of lists, by the type each holds.
#[derive(Default)]
pub(super) struct ListedNames(HashMap<&'static str, Arc<FileNames>>);

impl ListedNames {
    /// What the rules in `folder`, and the files among `listing` that keep lists, name their rows.
    /// A list that doesn't read names none: reading it as its type tells what is wrong with it.
    pub fn read(
        registry: &ContentRegistry,
        folder: &dyn ContentFolder,
        listing: &Listing,
    ) -> ListedNames {
        let ListedNames(mut named) = ListedNames::of_rules(registry, folder);
        for loader in registry.row_loaders() {
            if let FileShape::RowOf(lists) = loader.shape() {
                let names = in_files(loader.as_ref(), lists, folder, listing);
                named.insert(loader.name(), names);
            }
        }
        ListedNames(named)
    }

    /// What those of the lists name their rows that a file of `changed` keeps, or kept: each row by
    /// the id it has in `was`, where that is given.
    pub fn read_again(
        registry: &ContentRegistry,
        (was, folder): (Option<&ContentScope>, &dyn ContentFolder),
        listing: &Listing,
        changed: &[String],
    ) -> ListedNames {
        let mut named = if changed.iter().any(|file| file == RULES_FILE) {
            ListedNames::of_rules(registry, folder).0
        } else {
            HashMap::new()
        };
        let lists: BTreeSet<&str> = changed.iter().filter_map(|file| table_of(file)).collect();
        named.extend(lists.into_iter().filter_map(|lists| {
            let loader = listed_by(registry, lists)?;
            let relisted = changed.iter().filter(|file| table_of(file) == Some(lists));
            let relisted = relisted.map(|file| {
                let held = if listing.holds(lists, file) {
                    lists_in(folder, file)
                } else {
                    Map::new()
                };
                (file.as_str(), rows_in(&held, loader.name(), file))
            });
            let names = was
                .and_then(|was| was.files_of_type(loader.row_type()))
                .and_then(|was| was.relisting(relisted.collect()))
                .map_or_else(|| in_files(loader, lists, folder, listing), Arc::new);
            Some((loader.name(), names))
        }));
        ListedNames(named)
    }

    /// What the rules in `folder` name their rows.
    pub fn of_rules(registry: &ContentRegistry, folder: &dyn ContentFolder) -> ListedNames {
        let lists = lists_in(folder, RULES_FILE);
        let named = row_lists(registry).map(|loader| {
            let rows = rows_in(&lists, loader.name(), RULES_FILE);
            (loader.name(), Arc::new(FileNames::in_order(rows)))
        });
        ListedNames(named.collect())
    }

    /// What every list of the game that `scope` is of names its rows.
    pub fn in_scope(registry: &ContentRegistry, scope: &ContentScope) -> ListedNames {
        let loaders = registry.row_loaders().iter();
        let listed = loaders.filter(|loader| loader.shape().is_row());
        let named = listed.filter_map(|loader| {
            Some((
                loader.name(),
                scope.files_of_type(loader.row_type())?.clone(),
            ))
        });
        ListedNames(named.collect())
    }

    /// These, with what `other` tells of in place of what they do.
    pub fn with(mut self, other: ListedNames) -> ListedNames {
        self.0.extend(other.0);
        self
    }

    pub fn of(&self, table: &str) -> Option<&Arc<FileNames>> {
        self.0.get(table)
    }
}

/// What the files of the type `lists` among `listing` name the rows `loader` reads.
fn in_files(
    loader: &dyn TableLoader,
    lists: &str,
    folder: &dyn ContentFolder,
    listing: &Listing,
) -> Arc<FileNames> {
    let rows = (listing.paths_of(lists))
        .flat_map(|file| rows_in(&lists_in(folder, file), loader.name(), file));
    Arc::new(FileNames::among_lists(rows))
}

/// Whether `file` lists rows: the rules, or a file of a type that keeps a list of another's.
pub(super) fn lists_rows(registry: &ContentRegistry, file: &str) -> bool {
    file == RULES_FILE || table_of(file).is_some_and(|list| listed_by(registry, list).is_some())
}

/// The loader of the type whose rows the files of the type `list` keep, where they keep any.
pub(super) fn listed_by<'r>(
    registry: &'r ContentRegistry,
    list: &str,
) -> Option<&'r dyn TableLoader> {
    let mut loaders = registry.row_loaders().iter().map(Box::as_ref);
    loaders.find(|loader| matches!(loader.shape(), FileShape::RowOf(lists) if lists == list))
}

fn lists_in(folder: &dyn ContentFolder, file: &str) -> Map<String, Value> {
    let read = folder.read(file).ok();
    read.and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The rows of the list of `table` among `lists`, what `file` holds, as it names them.
fn rows_in(lists: &Map<String, Value>, table: &str, file: &str) -> Vec<NamedInList> {
    let rows = lists.get(table).and_then(Value::as_array);
    let rows = rows.into_iter().flatten().enumerate();
    rows.map(|(index, row)| {
        let named = NamedRow::deserialize(row).unwrap_or_default();
        NamedInList {
            word: named.word,
            id: named.id,
            place: RowPlace {
                file: file.to_owned(),
                index,
            },
        }
    })
    .collect()
}

/// The words of the rows of the list of `table` that `file` in `folder` keeps.
pub(super) fn words_in(folder: &dyn ContentFolder, file: &str, table: &str) -> HashSet<String> {
    let rows = rows_in(&lists_in(folder, file), table, file);
    rows.into_iter().map(|row| row.word).collect()
}

/// Only what a row goes by, all else it holds read past.
#[derive(Default, Deserialize)]
pub(super) struct NamedRow {
    #[serde(default)]
    pub word: String,
    #[serde(default)]
    id: Option<String>,
}

/// Where the row at `index` of the list of `table` is in the file that keeps the list.
pub fn row_pointer(table: &str, index: usize) -> String {
    format!("/{table}/{index}")
}

/// The loaders of the types whose rows the rules list, in the order the rules list them.
pub(super) fn row_lists(registry: &ContentRegistry) -> impl Iterator<Item = &dyn TableLoader> {
    registry
        .row_loaders()
        .iter()
        .map(Box::as_ref)
        .filter(|loader| loader.shape() == FileShape::Row)
}

/// The rules as they were read.
#[derive(Default)]
pub(super) struct ReadRules {
    pub index: Option<Arc<JsonIndex>>,
    pub errors: Vec<LoadError>,
    pub rows: Vec<ReadListed>,
}

/// One row of the rules as it was read.
pub(super) struct ReadListed {
    pub file: FileKey,
    pub row: Option<Arc<dyn Any + Send + Sync>>,
    pub named: RowNames,
    /// Whether it read whole, naming only what is there.
    pub whole: bool,
    /// Whether it lacks a value.
    pub gapped: bool,
    pub faulty: bool,
}

/// Every row of the rules in `folder`, read by its type in `scope`.
pub(super) fn read_rules(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    scope: &ContentScope,
) -> ReadRules {
    let layer = LayerFile::read(folder, RULES_FILE, Heads::default());
    let mut read = ReadRules {
        index: layer.index.clone(),
        errors: layer.errors,
        rows: Vec::new(),
    };
    let (Some(rules), Some(index)) = (layer.own, layer.index) else {
        return read;
    };
    let Some(lists) = rules.as_object() else {
        let problem = ContentProblem::new("wrong type", "no object", "the game's tables by name");
        read.errors.push(error_at(&index, "", problem));
        return read;
    };
    let known: Vec<String> = row_lists(registry)
        .map(|loader| loader.name().to_owned())
        .collect();
    for table in lists.keys().filter(|table| !known.contains(table)) {
        let problem = ContentProblem::new(
            "unknown table",
            format!("{table:?}"),
            format!("one of {}", known.join(", ")),
        )
        .near(nearest(&known, table).map(|near| format!("{near:?}")));
        read.errors
            .push(error_at(&index, &format!("/{table}"), problem));
    }
    for loader in row_lists(registry) {
        let Some(list) = lists.get(loader.name()) else {
            continue;
        };
        let Some(rows) = list.as_array() else {
            let at = format!("/{}", loader.name());
            let problem = ContentProblem::new("wrong type", "no list", "a list of rows");
            read.errors.push(error_at(&index, &at, problem));
            continue;
        };
        let mut words = BTreeSet::new();
        let mut identities = BTreeSet::new();
        for (at, row) in rows.iter().enumerate() {
            let pointer = row_pointer(loader.name(), at);
            let (listed, mut errors) = read_row(registry, loader, row, &pointer, &index, scope);
            let named = NamedRow::deserialize(row).unwrap_or_default();
            let identity = named.id.as_ref().unwrap_or(&named.word);
            if !identities.insert(identity.clone()) && named.id.is_some() {
                let problem = ContentProblem::new(
                    "identity",
                    format!("{identity:?} twice"),
                    "one row with it",
                );
                errors.push(error_at(&index, &format!("{pointer}/{ID}"), problem));
            }
            if !words.insert(named.word.clone()) {
                let problem = word_twice(&named.word);
                errors.push(error_at(&index, &format!("{pointer}/{WORD}"), problem));
            }
            let mut listed = ReadListed {
                faulty: !errors.is_empty(),
                ..listed
            };
            listed.named.told.clone_from(&errors);
            read.rows.push(listed);
            read.errors.extend(errors);
        }
    }
    read
}

fn read_row(
    registry: &ContentRegistry,
    loader: &dyn TableLoader,
    row: &Value,
    pointer: &str,
    index: &JsonIndex,
    scope: &ContentScope,
) -> (ReadListed, Vec<LoadError>) {
    let mut read = ReadListed {
        file: (loader.name(), String::new()),
        row: None,
        named: RowNames::default(),
        whole: false,
        gapped: false,
        faulty: false,
    };
    let shape = |error: &ParseError| {
        let at = format!("{pointer}{}", error.pointer);
        error_at(index, &at, shape_problem(error))
    };
    let worded = match worded(loader, row) {
        Ok(worded) => worded,
        Err(error) => return (read, vec![shape(&error)]),
    };
    read.file.1.clone_from(&worded.word);
    let mut errors: Vec<LoadError> = Vec::new();
    if let Some(problem) = no_word(&worded.word) {
        errors.push(error_at(index, &format!("{pointer}/{WORD}"), problem));
    }
    let own = Value::Object(worded.own);
    let name = registry.called(scope, loader.name(), &worded.word, &own);
    let parsed = parse_listed(loader, &name, &own, scope);
    errors.extend(parsed.errors.into_iter().map(|error| {
        let at = format!("{pointer}{}", error.at.pointer());
        error_at(index, &at, error.problem)
    }));
    read.row = parsed.row.map(Arc::from);
    read.named = parsed.names;
    read.named.placed = None;
    read.whole = parsed.whole;
    read.gapped = parsed.gapped;
    (read, errors)
}

/// `row` parted into what it goes by and its type's own fields.
fn worded(loader: &dyn TableLoader, row: &Value) -> Result<Worded<Map<String, Value>>, ParseError> {
    let mut worded: Worded<Map<String, Value>> = serde_path_to_error::deserialize(row)?;
    // A key the rows of the type can't state is left among its own fields, which refuse it.
    if !loader.heads().id
        && let Some(id) = worded.id.take()
    {
        worded.own.insert(ID.to_owned(), Value::String(id));
    }
    Ok(worded)
}

/// The row of the rules in `folder` that what is at `pointer` is in.
pub(super) fn row_at(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    pointer: &str,
) -> Option<FileKey> {
    let mut steps = pointer.split('/').skip(1);
    let loader = registry.loader_named(steps.next()?)?;
    let at = steps.next()?.parse().ok()?;
    let named = ListedNames::of_rules(registry, folder);
    let names = named.of(loader.name())?;
    Some((loader.name(), names.path(at)?.to_owned()))
}

/// The rules in `folder` with `own` as the fields of the row `file`, or without the row: nothing
/// where they list none.
pub(super) fn rules_with(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    (table, word): &FileKey,
    own: Option<Value>,
) -> Option<Value> {
    let mut rules: Value = serde_json::from_slice(&folder.read(RULES_FILE).ok()?).ok()?;
    let named = ListedNames::of_rules(registry, folder);
    let names = named.of(table)?;
    let id = names.id_at(word)?;
    let rows = rules.pointer_mut(&format!("/{table}"))?.as_array_mut()?;
    match own {
        Some(own) => {
            let identity = names.identity(id).filter(|identity| identity != word);
            let row = Worded {
                word: word.clone(),
                own,
                id: identity.map(str::to_owned),
            };
            rows[id as usize] = serde_json::to_value(row).ok()?;
        }
        None => {
            rows.remove(id as usize);
        }
    }
    Some(rules)
}

/// Reads every row of `rules`, the rules as JSON, for the references each makes.
pub(super) fn read_references(
    registry: &ContentRegistry,
    rules: &Value,
) -> Result<Box<dyn Any + Send + Sync>, ParseError> {
    for loader in row_lists(registry) {
        let rows = rules.get(loader.name()).and_then(Value::as_array);
        for (at, row) in rows.into_iter().flatten().enumerate() {
            let within = |error: ParseError| ParseError {
                pointer: format!("{}{}", row_pointer(loader.name(), at), error.pointer),
                inner: error.inner,
            };
            let own = worded(loader, row).map_err(within)?.own;
            loader.parse_own(&Value::Object(own)).map_err(within)?;
        }
    }
    Ok(Box::new(()))
}

/// The rules `content` holds as their file keeps them, written in the scope this is called in.
pub(super) fn rules_json(
    registry: &ContentRegistry,
    content: &Content,
) -> io::Result<Map<String, Value>> {
    let mut rules = Map::new();
    for loader in row_lists(registry) {
        let rows = loader.listed(content)?;
        if !rows.is_empty() {
            rules.insert(loader.name().to_owned(), Value::Array(rows));
        }
    }
    Ok(rules)
}

/// The rules in `folder` as [`rules_json`] keeps them, a row that doesn't read whole left as it is:
/// nothing where they are no rules at all.
pub(super) fn arranged_rules(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    scope: &ContentScope,
) -> Option<Map<String, Value>> {
    let mut lists: Map<String, Value> =
        serde_json::from_slice(&folder.read(RULES_FILE).ok()?).ok()?;
    let mut rules = Map::new();
    for loader in row_lists(registry) {
        let Some(mut list) = lists.remove(loader.name()) else {
            continue;
        };
        for row in list.as_array_mut().into_iter().flatten() {
            if let Some(arranged) = arranged_row(loader, row, scope) {
                *row = arranged;
            }
        }
        if list.as_array().is_none_or(|rows| !rows.is_empty()) {
            rules.insert(loader.name().to_owned(), list);
        }
    }
    rules.extend(lists);
    Some(rules)
}

fn arranged_row(loader: &dyn TableLoader, row: &Value, scope: &ContentScope) -> Option<Value> {
    let Worded { word, own, id } = worded(loader, row).ok()?;
    let own = Value::Object(own);
    let parsed = parse_listed(loader, &word, &own, scope);
    if parsed.gapped || !parsed.errors.is_empty() {
        return None;
    }
    let (own, _) = with_content(scope.clone(), || loader.to_json(parsed.row?.as_ref()).ok());
    let own = own?;
    serde_json::to_value(Worded { word, own, id }).ok()
}

/// The shape of the whole file of rules: every list, each by its type.
pub(super) fn rules_shape(registry: &ContentRegistry, settings: &SchemaSettings) -> Schema {
    let lists: Map<String, Value> = row_lists(registry)
        .map(|loader| {
            let row = loader.schema(settings);
            let list = json_schema!({
                "type": "array",
                "description": row.get("description"),
                "items": row,
                "default": [],
            });
            (loader.name().to_owned(), list.to_value())
        })
        .collect();
    json_schema!({
        "type": "object",
        "properties": lists,
        "additionalProperties": false,
    })
}

/// The word a row called `name` is given among `taken`: its name in lower case with its spaces as
/// `_` and anything else left out, numbered where another row goes by it.
pub fn word_for(name: &str, taken: &[String]) -> String {
    let mut word: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .filter(|&c| word_char(c))
        .take(WORD_LENGTH - 4)
        .collect();
    if word.is_empty() {
        word = "row".to_owned();
    }
    std::iter::once(word.clone())
        .chain((2..).map(|n| format!("{word}_{n}")))
        .find(|word| !taken.contains(word))
        .expect("a free word")
}

const WORD_LENGTH: usize = 64;

/// What is wrong with a row going by `word`, where nothing may.
pub(super) fn no_word(word: &str) -> Option<ContentProblem> {
    (!is_word(word)).then(|| {
        ContentProblem::new(
            "not a word",
            format!("{word:?}"),
            "1 to 64 of a to z, 0 to 9, _ and -",
        )
    })
}

/// What is wrong with a row going by `word`, which another of its type goes by.
pub(super) fn word_twice(word: &str) -> ContentProblem {
    ContentProblem::new(
        "word twice",
        format!("{word:?}"),
        "a word no other row of the table goes by",
    )
}

fn is_word(word: &str) -> bool {
    (1..=WORD_LENGTH).contains(&word.len()) && word.chars().all(|c| word_char(c) || c == '-')
}

fn word_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
}

fn error_at(index: &JsonIndex, pointer: &str, problem: ContentProblem) -> LoadError {
    let at = index
        .position(pointer)
        .map_or(ErrorPlace::WholeFile, |(line, column)| ErrorPlace::Json {
            line,
            column,
            pointer: pointer.to_owned(),
        });
    LoadError {
        file: RULES_FILE.to_owned(),
        at,
        problem,
    }
}
