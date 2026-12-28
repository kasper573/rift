//! The types whose content is too small for a file of its own: each keeps its rows as a list of the
//! game's rules, one file at the game's root, or as the lists that the files of another type keep,
//! as many as the game likes. A row goes by its word, which files name it by whichever list it is in
//! and which never changes, and saves name it by its identity, as they do a file.

use std::any::Any;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::Arc;

use imbl::{OrdSet, Vector};
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::files::{FileShape, Listing, RULES_FILE, table_of};
use super::id::{ContentScope, nearest, with_content};
use super::identity::{FileNames, ID, NamedInList, RowPlace};
use super::load::{
    ContentFolder, ContentRegistry, FileKey, ParseError, TableLoader, parse_listed, shape_problem,
};
use super::locate::JsonIndex;
use super::mark::SchemaMark;
use super::named::RowNames;
use super::report::{ContentProblem, LoadError};
use super::rule_lists::{RuleLists, RuleRow, RuleRows};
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
    /// the id it has in the scope of `was`, where that and the folder it is of are given.
    pub fn read_again(
        registry: &ContentRegistry,
        (was, folder): (
            Option<(&ContentScope, &dyn ContentFolder)>,
            &dyn ContentFolder,
        ),
        listing: &Listing,
        changed: &[String],
    ) -> ListedNames {
        let mut named = if changed.iter().any(|file| file == RULES_FILE) {
            ListedNames::of_rules_again(registry, was, folder).0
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
                .and_then(|(was, _)| was.files_of_type(loader.row_type()))
                .and_then(|was| was.relisting(relisted.collect()))
                .map_or_else(|| in_files(loader, lists, folder, listing), Arc::new);
            Some((loader.name(), names))
        }));
        ListedNames(named)
    }

    /// What the rules in `folder` name their rows.
    pub fn of_rules(registry: &ContentRegistry, folder: &dyn ContentFolder) -> ListedNames {
        let rules = folder.rules();
        let named = row_lists(registry).map(|loader| {
            let names = FileNames::in_order(rules.rows(loader.name()));
            (loader.name(), Arc::new(names))
        });
        ListedNames(named.collect())
    }

    /// What the rules in `folder` name their rows, those that `was` names alike shared with it.
    fn of_rules_again(
        registry: &ContentRegistry,
        was: Option<(&ContentScope, &dyn ContentFolder)>,
        folder: &dyn ContentFolder,
    ) -> ListedNames {
        let Some((scope, before)) = was else {
            return ListedNames::of_rules(registry, folder);
        };
        let (before, rules) = (before.rules(), folder.rules());
        let none = RuleRows::default();
        let named = row_lists(registry).map(|loader| {
            let [were, now] =
                [&before, &rules].map(|rules| rules.rows(loader.name()).unwrap_or(&none));
            let names = scope
                .files_of_type(loader.row_type())
                .and_then(|names| names.relisted(were, now))
                .unwrap_or_else(|| Arc::new(FileNames::in_order(Some(now))));
            (loader.name(), names)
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
struct NamedRow {
    #[serde(default)]
    word: String,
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
pub(super) struct ReadRules {
    lists: Arc<RuleLists>,
    scope: ContentScope,
    /// What is wrong with their file beside its rows.
    errors: Vec<LoadError>,
    tables: Vec<ReadRows>,
}

struct ReadRows {
    table: &'static str,
    rows: Vector<Arc<ReadListed>>,
    /// The places of those read for these rules, all others as they were in rules before them.
    anew: BTreeSet<usize>,
}

/// One row of the rules as it was read.
pub(super) struct ReadListed {
    pub file: FileKey,
    pub row: Option<Arc<dyn Any + Send + Sync>>,
    pub named: Arc<RowNames>,
    /// Whether it read whole, naming only what is there.
    pub whole: bool,
    /// Whether it lacks a value.
    pub gapped: bool,
    pub errors: Vec<LoadError>,
    /// Whether nothing is wrong with it, by itself or by the rules of its type.
    sound: bool,
}

/// The rules of a folder as they were read, for what reads another that holds the same files but for
/// some: those at `moved` came or went since.
#[derive(Clone)]
pub(super) struct RulesBefore {
    pub read: Arc<ReadRules>,
    pub moved: OrdSet<String>,
}

impl ReadRules {
    pub fn index(&self) -> Option<Arc<JsonIndex>> {
        self.lists.index()
    }

    /// Every row.
    pub fn rows(&self) -> impl Iterator<Item = &Arc<ReadListed>> {
        self.tables.iter().flat_map(|read| &read.rows)
    }

    /// The rows that something may be told of which the rules before these were not told: all of
    /// them where there were none before.
    pub fn rows_anew(&self) -> impl Iterator<Item = &Arc<ReadListed>> {
        let tables = self.tables.iter();
        tables.flat_map(|read| read.anew.iter().filter_map(move |&at| read.rows.get(at)))
    }

    pub fn row(&self, table: &str, word: &str) -> Option<&Arc<ReadListed>> {
        let mut tables = self.tables.iter();
        let read = tables.find(|read| read.table == table)?;
        let at = self.lists.rows(table)?.index_of(word)?;
        read.rows.get(at)
    }

    pub fn errors(&self) -> Vec<LoadError> {
        let of_rows = self.tables.iter().flat_map(|read| &read.rows);
        let of_rows = of_rows.flat_map(|row| &row.errors);
        self.errors.iter().chain(of_rows).cloned().collect()
    }

    fn rows_of(&self, table: &str) -> Option<(&RuleRows, &Vector<Arc<ReadListed>>)> {
        let mut tables = self.tables.iter();
        let read = tables.find(|read| read.table == table)?;
        Some((self.lists.rows(table)?, &read.rows))
    }
}

impl ReadListed {
    pub fn is_faulty(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// The rules in `folder`, each row read by its type in `scope`: one that stands as it was `before`,
/// with nothing wrong with it and all it names as it was, is taken from there.
pub(super) fn read_rules(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    scope: &ContentScope,
    before: Option<&RulesBefore>,
) -> ReadRules {
    let lists = folder.rules();
    let mut read = ReadRules {
        errors: lists.errors().to_vec(),
        scope: scope.clone(),
        tables: Vec::new(),
        lists: lists.clone(),
    };
    if !lists.reads() || !lists.errors().is_empty() {
        return read;
    }
    let known: Vec<String> = row_lists(registry)
        .map(|loader| loader.name().to_owned())
        .collect();
    for table in lists
        .tables()
        .filter(|table| !known.iter().any(|known| known == table))
    {
        let problem = ContentProblem::new(
            "unknown table",
            format!("{table:?}"),
            format!("one of {}", known.join(", ")),
        )
        .near(nearest(&known, table).map(|near| format!("{near:?}")));
        read.errors.push(lists.error(&format!("/{table}"), problem));
    }
    for loader in row_lists(registry) {
        let table = loader.name();
        let Some(rows) = lists.rows(table) else {
            if lists.holds_no_list_of(table) {
                let problem = ContentProblem::new("wrong type", "no list", "a list of rows");
                read.errors.push(lists.error(&format!("/{table}"), problem));
            }
            continue;
        };
        let names = scope.files_of_type(loader.row_type());
        let named_apart = names.is_some_and(|names| names.names_each(rows));
        let before = before.filter(|_| named_apart);
        let before = before.and_then(|before| Some((before, before.read.rows_of(table)?)));
        let read_one = |at: usize, row: &Arc<RuleRow>| {
            read_row(
                registry,
                loader,
                row,
                (&*lists, &row_pointer(table, at)),
                scope,
            )
        };
        let read_rows = match before {
            Some((before, (were, known))) => {
                let stands = |row: &ReadListed| {
                    let scopes = (&before.read.scope, scope);
                    let otherwise = || {
                        row.named
                            .files_otherwise(&row.file.1, scopes, &before.moved)
                    };
                    row.sound && otherwise().is_empty()
                };
                rows_again((were, known), rows, stands, read_one)
            }
            None => {
                let read = rows.iter().enumerate().map(|(at, row)| read_one(at, row));
                let read = if named_apart {
                    read.map(Arc::new).collect()
                } else {
                    told_twice(&lists, table, rows, read)
                };
                (read, (0..rows.len()).collect())
            }
        };
        let (rows, anew) = read_rows;
        read.tables.push(ReadRows { table, rows, anew });
    }
    read
}

/// The row of `table` that goes by `word`, read of the rules in `folder` by itself: none where
/// anything is wrong with it.
pub(super) fn read_rule(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    scope: &ContentScope,
    (table, word): (&str, &str),
) -> Option<Arc<dyn Any + Send + Sync>> {
    let loader = registry.loader_named(table)?;
    let lists = folder.rules();
    let rows = lists.rows(table).filter(|_| lists.errors().is_empty())?;
    let at = rows.index_of(word)?;
    let read = read_row(
        registry,
        loader,
        rows.get(at)?,
        (&*lists, &row_pointer(table, at)),
        scope,
    );
    read.row.filter(|_| read.errors.is_empty())
}

/// About how much text reading the rules in `folder` reads, those that stand as they were `before`
/// left out.
pub(super) fn rules_to_read(folder: &dyn ContentFolder, before: Option<&RulesBefore>) -> usize {
    let lists = folder.rules();
    let of_table = |table: &str| -> usize {
        let Some(rows) = lists.rows(table) else {
            return 0;
        };
        let known = before.and_then(|before| before.read.rows_of(table));
        let (first, last) = known.map_or((0, 0), |(were, _)| were.stand_around(rows));
        let changed = rows.iter().take(rows.len() - last).skip(first);
        let changed: usize = changed.map(|row| row.size()).sum();
        let unsound = known.map_or(0, |(were, read)| {
            let read = were.iter().zip(read).filter(|(_, read)| !read.sound);
            read.map(|(row, _)| row.size()).sum()
        });
        changed + unsound
    };
    lists.tables().map(of_table).sum()
}

/// `rows` as they are read where `known` are those `were` read as: each that isn't among those, or
/// doesn't stand, read by `read_one`. Beside them the places of the ones it read.
fn rows_again(
    (were, known): (&RuleRows, &Vector<Arc<ReadListed>>),
    rows: &RuleRows,
    stands: impl Fn(&ReadListed) -> bool,
    read_one: impl Fn(usize, &Arc<RuleRow>) -> ReadListed,
) -> (Vector<Arc<ReadListed>>, BTreeSet<usize>) {
    let (first, last) = were.stand_around(rows);
    let changed = first..rows.len() - last;
    let mut read = known.clone();
    for _ in first..were.len() - last {
        read.remove(first);
    }
    for at in changed.clone() {
        if let Some(row) = rows.get(at) {
            read.insert(at, Arc::new(read_one(at, row)));
        }
    }
    let mut anew: BTreeSet<usize> = changed.clone().collect();
    let fallen = read.iter().enumerate();
    let fallen = fallen.filter(|(at, row)| !changed.contains(at) && !stands(row));
    anew.extend(fallen.map(|(at, _)| at).collect::<Vec<usize>>());
    for &at in anew.iter().filter(|at| !changed.contains(at)) {
        if let Some(row) = rows.get(at) {
            read.set(at, Arc::new(read_one(at, row)));
        }
    }
    (read, anew)
}

/// `read`, the `rows` of `table` as they were read, with what is wrong with those that go by the word
/// or the identity of one before them.
fn told_twice(
    lists: &RuleLists,
    table: &str,
    rows: &RuleRows,
    read: impl Iterator<Item = ReadListed>,
) -> Vector<Arc<ReadListed>> {
    let mut words = HashSet::new();
    let mut identities = HashSet::new();
    let read = rows.iter().zip(read).enumerate();
    let read = read.map(|(at, (row, mut read))| {
        let pointer = row_pointer(table, at);
        let mut errors = Vec::new();
        let identity = row.id().unwrap_or(row.word());
        if !identities.insert(identity) && row.id().is_some() {
            let problem =
                ContentProblem::new("identity", format!("{identity:?} twice"), "one row with it");
            errors.push(lists.error(&format!("{pointer}/{ID}"), problem));
        }
        if !words.insert(row.word()) {
            errors.push(lists.error(&format!("{pointer}/{WORD}"), word_twice(row.word())));
        }
        if !errors.is_empty() {
            read.errors.extend(errors);
            let mut named = (*read.named).clone();
            named.told.clone_from(&read.errors);
            read.named = Arc::new(named);
            read.sound = false;
        }
        Arc::new(read)
    });
    read.collect()
}

fn read_row(
    registry: &ContentRegistry,
    loader: &dyn TableLoader,
    row: &RuleRow,
    (lists, pointer): (&RuleLists, &str),
    scope: &ContentScope,
) -> ReadListed {
    let mut read = ReadListed {
        file: (loader.name(), String::new()),
        row: None,
        named: Arc::default(),
        whole: false,
        gapped: false,
        errors: Vec::new(),
        sound: false,
    };
    let worded = match worded(loader, row.fields()) {
        Ok(worded) => worded,
        Err(error) => {
            let at = format!("{pointer}{}", error.pointer);
            read.errors.push(lists.error(&at, shape_problem(&error)));
            let mut named = RowNames::default();
            named.told.clone_from(&read.errors);
            read.named = Arc::new(named);
            return read;
        }
    };
    read.file.1.clone_from(&worded.word);
    if let Some(problem) = no_word(&worded.word) {
        let at = format!("{pointer}/{WORD}");
        read.errors.push(lists.error(&at, problem));
    }
    let own = Value::Object(worded.own);
    let name = registry.called(scope, loader.name(), &worded.word, &own);
    let parsed = parse_listed(loader, &name, &own, scope);
    read.errors.extend(parsed.errors.into_iter().map(|error| {
        let at = format!("{pointer}{}", error.at.pointer());
        lists.error(&at, error.problem)
    }));
    read.row = parsed.row.map(Arc::from);
    let keeps_rules = |row: &Arc<dyn Any + Send + Sync>| {
        let (breaks, _) = with_content(scope.clone(), || loader.breaks_a_rule(row.as_ref()));
        !breaks
    };
    read.sound = read.errors.is_empty() && read.row.as_ref().is_some_and(keeps_rules);
    let mut named = parsed.names;
    named.placed = None;
    named.told.clone_from(&read.errors);
    read.named = Arc::new(named);
    read.whole = parsed.whole;
    read.gapped = parsed.gapped;
    read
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
    let rules = folder.rules();
    let row = rules.rows(loader.name())?.get(at)?;
    Some((loader.name(), row.word().to_owned()))
}

/// The rules in `folder` with `own` as the fields of the row `file`, or without the row: nothing
/// where they list none.
pub(super) fn rules_with(
    registry: &ContentRegistry,
    folder: &dyn ContentFolder,
    (table, word): &FileKey,
    own: Option<Value>,
) -> Option<Value> {
    registry.loader_named(table)?;
    let mut rules = (*folder.rules()).clone();
    rules.change(table, |rows| {
        let at = rows.index_of(word)?;
        let Some(own) = own else {
            return rows.remove(at).map(drop);
        };
        let id = rows.get(at)?.id().filter(|id| *id != word.as_str());
        let row = Worded {
            word: word.clone(),
            own,
            id: id.map(str::to_owned),
        };
        rows.replace(at, RuleRow::new(serde_json::to_value(row).ok()?))
    })?;
    Some(rules.to_json())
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
) -> Option<RuleLists> {
    let rules = folder.rules();
    if !rules.reads() {
        return None;
    }
    let tables = row_lists(registry).map(|loader| loader.name());
    Some(
        rules.arranged(tables, |table, row| match registry.loader_named(table) {
            Some(loader) => row.arranged(|row| arranged_row(loader, row, scope)),
            None => row.clone(),
        }),
    )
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
