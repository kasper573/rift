use std::any::TypeId;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Bound::{Included, Unbounded};
use std::sync::Arc;

use bevy_platform::collections::HashMap;
use bevy_platform::hash::NoOpHash;
use imbl::OrdSet;
use rayon::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use super::SchemaMark;
use super::asked::{ContentAsk, ContentRecord, RowFact};
use super::asset::AssetKind;
use super::called::{NamedKind, ThingNames};
use super::files::{FileShape, RULES_FILE, bundle_of, fields_file, name_of, parent_of, table_of};
use super::identity::{FileNames, Header};
use super::load::{ContentFolder, FileKey};
use super::report::ContentProblem;
use super::rows::{ListedNames, row_pointer};
use super::saved::MissingFile;
use super::table::{Content, ContentFile};
use super::text::{ThingRef, references_in, with_references, written_in_scope};

/// In content the path of a content file from the game folder, in saves the file's identity, and in
/// memory and on the wire the number its type's files give it. A game loaded to be played numbers
/// them in the order of their identities, sorted bytewise, so all who load the same files number
/// them alike. Content whose files change under it keeps the number of each for as long as it is
/// worked on, and gives a file that comes the next one after the last. So an id says nothing of
/// where its file lies among the others, and is valid only within the `Content` it was resolved
/// against.
pub struct ContentId<Row>(u32, PhantomData<fn() -> Row>);

impl<Row> ContentId<Row> {
    pub const fn new(index: u32) -> ContentId<Row> {
        ContentId(index, PhantomData)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn raw(self) -> u32 {
        self.0
    }
}

impl<Row: ContentFile> ContentId<Row> {
    pub fn get(self, content: &Content) -> &Row {
        content.table_for(self).row(self)
    }

    /// What `F` tells of its row, for whoever needs no more of it.
    pub fn fact<F: RowFact<Row = Row>>(self, content: &Content) -> F {
        content.fact_of(self)
    }

    /// Its row where the content holds one.
    pub fn try_get(self, content: &Content) -> Option<&Row> {
        content.table_for(self).get(self)
    }

    pub fn path(self, content: &Content) -> &str {
        content.table_naming(self).path(self)
    }

    /// What saves name the file by, whatever path it has moved to since it was made.
    pub fn identity(self, content: &Content) -> &str {
        content.table_naming(self).identity(self)
    }

    /// The file that holds the fields of the file the id stands for, and where in it they are.
    pub fn kept_at(self, content: &Content) -> (String, String) {
        match content.table_naming(self).listed_at(self) {
            Some(place) => (place.file.clone(), row_pointer(Row::TABLE, place.index)),
            None => (fields_file(self.path(content)), String::new()),
        }
    }

    /// The type and the path of the file the id stands for.
    pub(super) fn file_in(self, content: &Content) -> FileKey {
        (Row::TABLE, self.path(content).to_owned())
    }

    /// The type and the path of what a load reads whole or not at all where the file the id stands
    /// for is: the file itself, or for a row of one of the lists of its type, the file that keeps
    /// that list.
    pub(super) fn read_with(self, content: &Content) -> FileKey {
        match (Row::SHAPE, content.table_naming(self).listed_at(self)) {
            (FileShape::RowOf(lists), Some(place)) => (lists, place.file.clone()),
            _ => (Row::TABLE, self.path(content).to_owned()),
        }
    }

    /// The name the file goes by: its file name before the first dot.
    pub fn name(self, content: &Content) -> &str {
        name_of(self.path(content))
    }
}

impl<Row: ContentFile> ContentId<Row> {
    /// The name its file was made by, before the first dot, in the scope the call is made in: what
    /// something held under the file goes by where nothing names it otherwise.
    pub fn made_as(self) -> Option<String> {
        in_scope(|scope| {
            let path = scope.path_of(self)?;
            Some(name_of(scope.identity_at(path).unwrap_or(path)).to_owned())
        })?
    }
}

impl<Row> Clone for ContentId<Row> {
    fn clone(&self) -> ContentId<Row> {
        *self
    }
}

impl<Row> Copy for ContentId<Row> {}

impl<Row> PartialEq for ContentId<Row> {
    fn eq(&self, other: &ContentId<Row>) -> bool {
        self.0 == other.0
    }
}

impl<Row> Eq for ContentId<Row> {}

impl<Row> PartialOrd for ContentId<Row> {
    fn partial_cmp(&self, other: &ContentId<Row>) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<Row> Ord for ContentId<Row> {
    fn cmp(&self, other: &ContentId<Row>) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl<Row> Hash for ContentId<Row> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<Row: ContentFile> fmt::Debug for ContentId<Row> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match SCOPE.with(|scope| {
            scope
                .borrow()
                .as_ref()
                .and_then(|scope| scope.name::<Row>(self.0))
        }) {
            Some(path) => f.write_str(&path),
            None => write!(f, "{}#{}", Row::TABLE, self.0),
        }
    }
}

impl<Row: ContentFile> JsonSchema for ContentId<Row> {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ContentPath")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = String::json_schema(generator);
        SchemaMark::Table.set(&mut schema, Row::TABLE);
        schema
    }

    fn inline_schema() -> bool {
        true
    }
}

impl<Row: ContentFile> Serialize for ContentId<Row> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !serializer.is_human_readable() {
            return serializer.serialize_u32(self.0);
        }
        let path = SCOPE.with(|scope| {
            scope
                .borrow()
                .as_ref()
                .and_then(|scope| scope.name::<Row>(self.0))
        });
        match path {
            Some(path) => serializer.serialize_str(&path),
            None => Err(serde::ser::Error::custom(format!(
                "a {} id is written as a name only inside a scope that names its type",
                Row::TABLE
            ))),
        }
    }
}

impl<'de, Row: ContentFile> Deserialize<'de> for ContentId<Row> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ContentId<Row>, D::Error> {
        if !deserializer.is_human_readable() {
            let id = ContentId::new(u32::deserialize(deserializer)?);
            if in_scope(|scope| scope.holds(id)) == Some(false) {
                return Err(de::Error::custom(format!(
                    "no {} has the id {}",
                    Row::TABLE,
                    id.index()
                )));
            }
            return Ok(id);
        }
        let path = String::deserialize(deserializer)?;
        SCOPE.with(|scope| {
            let mut scope = scope.borrow_mut();
            let Some(scope) = scope.as_mut() else {
                return Err(de::Error::custom(format!(
                    "the name of a {} is read only inside with_content",
                    Row::TABLE
                )));
            };
            Ok(scope.resolve::<Row>(path))
        })
    }
}

/// A reference to a file of one of several types, told apart by the kind its name ends in: an enum
/// with a variant for each, the first of them what a name of no kind among them is read as.
#[macro_export]
macro_rules! named_by_kind {
    (
        $(#[$doc:meta])*
        pub enum $name:ident { $first:ident($first_row:ty), $($other:ident($other_row:ty)),+ $(,)? }
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
        #[serde(untagged)]
        pub enum $name {
            $first($crate::core::content::ContentId<$first_row>),
            $($other($crate::core::content::ContentId<$other_row>)),+
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$name, D::Error> {
                use $crate::core::content::{ContentFile, table_of};
                let path = String::deserialize(deserializer)?;
                let table = table_of(&path).map(str::to_owned);
                let path = serde::de::value::StringDeserializer::<D::Error>::new(path);
                $(if table.as_deref() == Some(<$other_row>::TABLE) {
                    return serde::Deserialize::deserialize(path).map($name::$other);
                })+
                serde::Deserialize::deserialize(path).map($name::$first)
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                std::borrow::Cow::Borrowed(stringify!($name))
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({ "anyOf": [
                    generator.subschema_for::<$crate::core::content::ContentId<$first_row>>(),
                    $(generator.subschema_for::<$crate::core::content::ContentId<$other_row>>()),+
                ] })
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub kind: LeafKind,
    pub value: String,
    pub problem: Option<LeafProblem>,
    /// For one a text holds among its words, how it stands there.
    pub in_text: Option<LeafInText>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeafInText {
    pub thing: ThingRef,
    /// What players read in its place.
    pub read: String,
}

impl Leaf {
    /// What is wrong with the leaf, as a content problem, when anything is.
    pub fn reported(&self) -> Option<ContentProblem> {
        if let Some(in_text) = &self.in_text
            && let Some(problem) = in_text.reported(self.problem.as_ref()?)
        {
            return Some(problem);
        }
        let (rule, expected, nearest) = match (&self.kind, self.problem.as_ref()?) {
            (LeafKind::Row(table), LeafProblem::Unknown { among }) => {
                return Some(ContentProblem::unknown_row(
                    table,
                    &self.value,
                    among
                        .as_ref()
                        .and_then(|among| among.nearest(&self.value))
                        .as_deref(),
                ));
            }
            (LeafKind::Asset, LeafProblem::Unknown { among }) => (
                super::MISSING_FILE,
                "the path of a media file from the game folder".to_owned(),
                among.as_ref().and_then(|among| among.nearest(&self.value)),
            ),
            (LeafKind::Asset, LeafProblem::InBundle { bundle }) => (
                "part of a bundle",
                format!("a media file outside every bundle: {bundle} keeps its parts to itself"),
                None,
            ),
            (LeafKind::Folder, LeafProblem::Unknown { among }) => (
                super::MISSING_FILE,
                "a folder with clips in it, by its path from the game folder".to_owned(),
                among.as_ref().and_then(|among| among.nearest(&self.value)),
            ),
            (LeafKind::Row(_) | LeafKind::Folder, LeafProblem::InBundle { .. })
            | (LeafKind::Unknown, _)
            | (
                _,
                LeafProblem::NoName
                | LeafProblem::NoPlace
                | LeafProblem::NoForm { .. }
                | LeafProblem::InItself,
            ) => return None,
            (_, LeafProblem::Unsafe) => (
                "unsafe path",
                "a path from the game folder: forward slashes, never absolute or through .."
                    .to_owned(),
                None,
            ),
        };
        let problem = ContentProblem::new(rule, format!("{:?}", self.value), expected)
            .near(nearest.map(|near| format!("{near:?}")));
        Some(match (&self.kind, &self.problem) {
            // No folder is there until something is in it.
            (LeafKind::Folder, Some(LeafProblem::Unknown { .. })) => problem.short(),
            _ => problem,
        })
    }
}

impl LeafInText {
    /// What is wrong with the reference where only one in a text can be wrong.
    fn reported(&self, problem: &LeafProblem) -> Option<ContentProblem> {
        let refused =
            |found: String, expected: &str| Some(ContentProblem::new(IN_TEXT, found, expected));
        let path = &self.thing.path;
        match problem {
            LeafProblem::NoName => refused(
                format!("{path:?}"),
                "the path of a thing with a name players read, such as an item, a quest or an area",
            ),
            LeafProblem::NoPlace => refused(
                format!("{:?}", self.thing.place.as_deref().unwrap_or_default()),
                "a place in it with a name players read",
            ),
            LeafProblem::NoForm { forms } if forms.is_empty() => refused(
                format!("{:?}", self.thing.form.as_deref().unwrap_or_default()),
                "no form: the thing states only its name",
            ),
            LeafProblem::NoForm { forms } => refused(
                format!("{:?}", self.thing.form.as_deref().unwrap_or_default()),
                &format!("a form the thing states of its name: {}", forms.join(", ")),
            ),
            LeafProblem::InItself => refused(
                format!("{path:?}"),
                "another thing: this one's name is made of the very text that names it",
            ),
            LeafProblem::Unknown { among: None } => refused(
                format!("{path:?}"),
                "the path of a content file, such as town/smith.npc.json, or of a row of the rules, \
                 such as rules.json/damage_types/fire",
            ),
            LeafProblem::Unknown { among: Some(among) } => {
                let (table, word) = self.thing.of_rules()?;
                let nearest = among.nearest(word);
                let nearest = nearest.map(|word| ThingRef::to_row(table, &word).path);
                let expected =
                    format!("a row there is among the {table} of the rules, by its word");
                refused(format!("{path:?}"), &expected)
                    .map(|problem| problem.near(nearest.map(|near| format!("{near:?}"))))
            }
            LeafProblem::InBundle { .. } | LeafProblem::Unsafe => None,
        }
    }
}

/// The rule a reference in a text breaks.
const IN_TEXT: &str = "reference in a text";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafKind {
    Row(&'static str),
    /// What a text names that is of no type of the game's.
    Unknown,
    Asset,
    /// A folder of media files.
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeafProblem {
    Unknown {
        among: Option<Among>,
    },
    /// A part of `bundle`, which nothing outside it names.
    InBundle {
        bundle: String,
    },
    Unsafe,
    /// Players read no name of what a text names.
    NoName,
    /// The thing a text names has no such place that players read the name of.
    NoPlace,
    /// The thing a text names states no such form of its name, but `forms`.
    NoForm {
        forms: Vec<String>,
    },
    /// A name that holds a reference which leads back to it.
    InItself,
}

/// The paths a path was looked for among and not found, so the nearest of them can be suggested
/// once the problem is reported: most unknown paths are met while a value is tried as one shape
/// of several and are never reported, and finding the nearest compares the path with every one.
#[derive(Clone)]
pub enum Among {
    /// Those of the files of one type, or of folders.
    Named(Arc<Vec<String>>),
    Media(OrdSet<Arc<str>>),
}

impl Among {
    fn nearest(&self, path: &str) -> Option<String> {
        match self {
            Among::Named(paths) => nearest_path(paths, path),
            Among::Media(paths) => {
                let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
                nearest_path(&paths, path)
            }
        }
    }
}

impl PartialEq for Among {
    fn eq(&self, other: &Among) -> bool {
        match (self, other) {
            (Among::Named(paths), Among::Named(others)) => Arc::ptr_eq(paths, others),
            (Among::Media(paths), Among::Media(others)) => paths.ptr_eq(others),
            _ => false,
        }
    }
}

impl Eq for Among {}

impl std::fmt::Debug for Among {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let paths = match self {
            Among::Named(paths) => paths.len(),
            Among::Media(paths) => paths.len(),
        };
        write!(f, "Among({paths} paths)")
    }
}

/// The files of one type a scope resolves names among.
#[derive(Clone)]
pub(super) struct ScopeTable {
    pub name: &'static str,
    pub shape: FileShape,
    pub files: Arc<FileNames>,
}

pub(super) type ScopeTables = HashMap<TypeId, ScopeTable, NoOpHash>;

/// What a scope names a content file by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NamedBy {
    Path,
    Identity,
}

/// Resolves the names of content files while reading and collects every reference it met, so one
/// parse reports every dangling reference instead of stopping at the first.
#[derive(Clone)]
pub struct ContentScope {
    tables: Arc<ScopeTables>,
    named_by: NamedBy,
    media: Option<OrdSet<Arc<str>>>,
    bundles: Arc<[&'static str]>,
    renames: Option<Arc<BTreeMap<String, String>>>,
    /// What the things are called, where the scope knows: without, a text naming one reads as the
    /// name of its file.
    names: Option<Arc<ThingNames>>,
    sets_aside: bool,
    leaves: Vec<Leaf>,
    /// Each word met that means something only for what the rest of the game says of it, by its kind.
    words: BTreeSet<(&'static str, String)>,
    /// What is asked of a content that records it, where the scope is of one.
    record: Option<Arc<ContentRecord>>,
}

impl ContentScope {
    pub fn new() -> ContentScope {
        ContentScope::naming(Arc::new(HashMap::default()), NamedBy::Path)
    }

    /// The scope content is read and written in, naming each file by its path.
    pub fn of(content: &Content) -> ContentScope {
        ContentScope {
            record: content.record().cloned(),
            ..ContentScope::unrecorded(content)
        }
    }

    pub(super) fn unrecorded(content: &Content) -> ContentScope {
        ContentScope {
            names: content.at_hand::<NamesRead>().map(|read| read.0.clone()),
            ..ContentScope::naming(content.scope_tables(), NamedBy::Path)
        }
    }

    /// The scope saves are read and written in, naming each file by its identity: only files of
    /// the types saves name, so a save naming any other names nothing.
    pub fn saves(content: &Content) -> ContentScope {
        ContentScope {
            record: content.record().cloned(),
            ..ContentScope::naming(content.saved_tables(), NamedBy::Identity)
        }
    }

    fn naming(tables: Arc<ScopeTables>, named_by: NamedBy) -> ContentScope {
        ContentScope {
            tables,
            named_by,
            media: None,
            bundles: Arc::new([]),
            renames: None,
            names: None,
            sets_aside: false,
            leaves: Vec::new(),
            words: BTreeSet::new(),
            record: None,
        }
    }

    fn note(&self, ask: impl FnOnce() -> ContentAsk) {
        if let Some(record) = &self.record {
            record.note(ask());
        }
    }

    /// Notes that the file of the type `row_type` at `path` was asked for and `found` or not: what is
    /// told of one that isn't there is told by those that are.
    fn note_at(&self, row_type: TypeId, path: &str, found: Option<u32>) {
        self.note(|| ContentAsk::At(row_type, path.into()));
        if found.is_none() {
            self.note(|| ContentAsk::Paths(row_type));
        }
    }

    /// Whether what the two know of every file and its name is the very same.
    pub(super) fn knows_alike(&self, other: &ContentScope) -> bool {
        let same_names = match (&self.names, &other.names) {
            (Some(names), Some(others)) => Arc::ptr_eq(names, others),
            (names, others) => names.is_none() && others.is_none(),
        };
        let same_files = |(row_type, table): (&TypeId, &ScopeTable)| {
            let files = other.files_of_type(*row_type);
            files.is_some_and(|files| Arc::ptr_eq(files, &table.files))
        };
        same_names && self.tables.len() == other.tables.len() && self.tables.iter().all(same_files)
    }

    /// Whether `path` names the same file of the type `row_type` in both, or none in either.
    pub(super) fn finds_alike(&self, other: &ContentScope, row_type: TypeId, path: &str) -> bool {
        let found = |scope: &ContentScope| scope.files_of_type(row_type)?.id_at(path);
        found(self) == found(other)
    }

    /// Whether a text naming `thing` reads the same in both, with nothing wrong with it in either.
    pub(super) fn reads_alike(&self, other: &ContentScope, thing: &ThingRef) -> bool {
        let read = self.called(thing);
        read.1.is_none() && read == other.called(thing)
    }

    /// This scope for reading what was saved under files that may since have gone: an entry of
    /// a saved list that names a missing file is set aside, where it is a dangling reference in
    /// any other scope.
    pub fn setting_aside(mut self) -> ContentScope {
        self.sets_aside = true;
        self
    }

    /// Whether the scope's game has the file `id` stands for.
    pub fn holds<Row: ContentFile>(&self, id: ContentId<Row>) -> bool {
        self.note(|| ContentAsk::Name(TypeId::of::<Row>(), id.raw()));
        self.files_of::<Row>()
            .is_some_and(|files| files.path(id.raw()).is_some())
    }

    /// The files this scope resolves content among, with no media checked against them.
    pub fn paths_only(&self) -> ContentScope {
        ContentScope {
            record: self.record.clone(),
            ..ContentScope::naming(self.tables.clone(), self.named_by)
        }
    }

    /// Whether every id stands for the same file in this scope as in `other`.
    pub fn same_ids(&self, other: &ContentScope) -> bool {
        self.note(|| ContentAsk::Names);
        Arc::ptr_eq(&self.tables, &other.tables)
            || (self.tables.len() == other.tables.len()
                && self.tables.iter().all(|(row_type, table)| {
                    other.tables.get(row_type).is_some_and(|other| {
                        Arc::ptr_eq(&table.files, &other.files)
                            || table.files.same_ids(&other.files)
                    })
                }))
    }

    /// Whether both hold the same content files, whatever ids those go by.
    pub(super) fn same_paths(&self, other: &ContentScope) -> bool {
        Arc::ptr_eq(&self.tables, &other.tables)
            || (self.tables.len() == other.tables.len()
                && self.tables.iter().all(|(row_type, table)| {
                    let other = other.files_of_type(*row_type);
                    other.is_some_and(|other| table.files.same_paths(other))
                }))
    }

    /// Every content file here that goes by another id in `other`, or isn't there, by its type's
    /// name and its path: a value that names none of them reads the same in both.
    pub fn numbered_apart(&self, other: &ContentScope) -> HashSet<FileKey> {
        self.note(|| ContentAsk::Names);
        let mut apart = HashSet::new();
        for (row_type, table) in self.tables.iter() {
            let files = other.files_of_type(*row_type);
            if files.is_some_and(|files| Arc::ptr_eq(files, &table.files)) {
                continue;
            }
            let nothing = FileNames::default();
            let files = files.map_or(&nothing, |files| &**files);
            let paths = table.files.numbered_apart(files);
            apart.extend(paths.map(|path| (table.name, path.to_owned())));
        }
        apart
    }

    /// Whether the content file `file` goes by the same id here and in `other`, and by the same identity.
    pub(super) fn goes_alike(&self, other: &ContentScope, (table, path): &FileKey) -> bool {
        let [files, others] = [self, other].map(|scope| scope.files_named(table));
        if let (Some(files), Some(others)) = (files, others)
            && Arc::ptr_eq(files, others)
        {
            return true;
        }
        let [known, others] = [files, others].map(|files| {
            let files = files?;
            Some((files.id_at(path)?, files.identity_at(path)?))
        });
        known == others
    }

    pub(super) fn insert_table(&mut self, row_type: TypeId, table: ScopeTable) {
        Arc::make_mut(&mut self.tables).insert(row_type, table);
    }

    /// This scope with the rows of each list `named` tells of named as it tells, each by the id it has.
    pub(super) fn listing_rows(&self, named: &ListedNames) -> ContentScope {
        let mut scope = self.clone();
        for table in Arc::make_mut(&mut scope.tables).values_mut() {
            if let Some(files) = named.of(table.name) {
                table.files = files.numbered_as(&table.files);
            }
        }
        scope
    }

    /// The names of the files of the type `row_type`.
    pub(super) fn files_of_type(&self, row_type: TypeId) -> Option<&Arc<FileNames>> {
        self.tables.get(&row_type).map(|table| &table.files)
    }

    /// The names of the files of the type named `table`.
    pub fn files_named(&self, table: &str) -> Option<&Arc<FileNames>> {
        self.note(|| ContentAsk::Names);
        self.tables
            .values()
            .find(|known| known.name == table)
            .map(|known| &known.files)
    }

    /// What saves name the content file at `path` by.
    pub fn identity_at(&self, path: &str) -> Option<&str> {
        self.files_named(table_of(path)?)?.identity_at(path)
    }

    /// What the content file at `path` states beside its type's own fields.
    pub(super) fn header_at(&self, path: &str) -> Option<Header> {
        let files = self.files_named(table_of(path)?)?;
        Some(files.header_at(path))
    }

    /// The content files of both that saves know here by something else than in `was`.
    pub(super) fn known_otherwise(&self, was: &ContentScope) -> HashSet<FileKey> {
        let mut otherwise = HashSet::new();
        for (row_type, table) in &*self.tables {
            let was = was.files_of_type(*row_type);
            let Some(was) = was.filter(|was| !Arc::ptr_eq(was, &table.files)) else {
                continue;
            };
            let known_otherwise = |path: &&String| {
                let was = was.identity_at(path);
                was.is_some() && was != table.files.identity_at(path)
            };
            let paths = table.files.paths().iter().filter(known_otherwise);
            otherwise.extend(paths.map(|path| (table.name, path.clone())));
        }
        otherwise
    }

    /// This scope with the content files at `things` as `now` has them, and every row of a list where
    /// it is to take in the `lists`: every id stands for what it stood for, and what `now` doesn't
    /// have stands still.
    pub(super) fn following(
        &self,
        now: &ContentScope,
        things: &BTreeSet<String>,
        lists: bool,
    ) -> ContentScope {
        let mut scope = self.clone();
        for (row_type, table) in Arc::make_mut(&mut scope.tables) {
            let Some(files) = now.files_of_type(*row_type) else {
                continue;
            };
            let known = &table.files;
            if table.shape.is_row() {
                if lists && !Arc::ptr_eq(known, files) {
                    table.files = Arc::new(known.following(files, |_| true));
                }
                continue;
            }
            let states =
                |files: &FileNames, path: &str| files.id_at(path).map(|_| files.header_at(path));
            let restated = things.iter().any(|path| {
                let now = states(files, path).filter(|_| table_of(path) == Some(table.name));
                now.is_some() && now != states(known, path)
            });
            if restated {
                table.files = Arc::new(known.following(files, |path| things.contains(path)));
            }
        }
        scope
    }

    /// This scope, sharing with `was` the names of every type whose files go by the same in both.
    pub(super) fn sharing(mut self, was: &ContentScope) -> ContentScope {
        for (row_type, table) in Arc::make_mut(&mut self.tables) {
            let was = was.files_of_type(*row_type);
            if let Some(was) = was.filter(|was| **was == table.files) {
                table.files = was.clone();
            }
        }
        self
    }

    /// This scope, each content file going by the id `known` has for it, and the rest by those
    /// after.
    pub(super) fn numbered_as(&self, known: &ContentScope) -> ContentScope {
        let mut scope = self.clone();
        for (row_type, table) in Arc::make_mut(&mut scope.tables) {
            if let Some(known) = known.files_of_type(*row_type) {
                table.files = table.files.numbered_as(known);
            }
        }
        scope
    }

    /// This scope with the files at `made` too, each with the header beside it, which one it has
    /// already states from here on: every id stands for what it stood for.
    pub(super) fn followed_by(&self, made: &[(String, Header)]) -> ContentScope {
        let mut scope = self.clone();
        for table in Arc::make_mut(&mut scope.tables).values_mut() {
            let of_type: Vec<(String, Header)> = (made.iter())
                .filter(|(path, _)| table_of(path) == Some(table.name))
                .cloned()
                .collect();
            if !of_type.is_empty() {
                table.files = Arc::new(table.files.followed_by(&of_type));
            }
        }
        scope
    }

    /// This scope without the content files `gone`, each by its type's name and its path: every id of
    /// another stands for what it stood for.
    pub(super) fn without(&self, gone: &HashSet<FileKey>) -> ContentScope {
        let mut scope = self.clone();
        for table in Arc::make_mut(&mut scope.tables).values_mut() {
            let of_type = gone.iter().filter(|(name, _)| *name == table.name);
            let of_type: HashSet<&str> = of_type.map(|(_, path)| path.as_str()).collect();
            if !of_type.is_empty() {
                table.files = Arc::new(table.files.without(&of_type));
            }
        }
        scope
    }

    /// Every content file of this scope that `other` doesn't have, by its type's name and its path.
    pub(super) fn gone_from(&self, other: &ContentScope) -> HashSet<FileKey> {
        let mut gone = HashSet::new();
        for (row_type, table) in self.tables.iter() {
            let Some(files) = other.files_of_type(*row_type) else {
                continue;
            };
            let paths = table.files.paths().iter();
            let lost = paths.filter(|path| files.id_at(path).is_none());
            gone.extend(lost.map(|path| (table.name, path.clone())));
        }
        gone
    }

    /// This scope with its references resolved among the content files of `other`.
    pub(super) fn among(&self, other: &ContentScope) -> ContentScope {
        ContentScope {
            tables: other.tables.clone(),
            ..self.clone()
        }
    }

    /// This scope with every path `renames` names as a key written as its value: the files and
    /// media that move, each still read where it was, so a file naming them is written naming
    /// where they go.
    pub fn renaming(&self, renames: &BTreeMap<String, String>) -> ContentScope {
        let mut scope = self.clone();
        for from in renames.keys() {
            let table = table_of(from);
            let files = Arc::make_mut(&mut scope.tables)
                .values_mut()
                .find(|known| Some(known.name) == table)
                .map(|known| &mut known.files);
            if let Some(files) = files {
                if files.id_at(from).is_none() {
                    *files = Arc::new(files.with(from));
                }
            } else if let Some(media) = &mut scope.media {
                media.insert(from.as_str().into());
            }
        }
        scope.renames = Some(Arc::new(renames.clone()));
        scope
    }

    /// This scope with its things called what `names` has them called.
    pub(super) fn calling(mut self, names: ThingNames) -> ContentScope {
        self.names = Some(Arc::new(names));
        self
    }

    /// This scope with its things called what the files of `folder` state, which are the ones they
    /// were called by but for those at `changed`.
    pub(super) fn calling_as_in(
        &self,
        folder: Arc<dyn ContentFolder>,
        changed: &[String],
    ) -> ContentScope {
        ContentScope {
            names: self.names_in(folder, changed).map(Arc::new),
            ..self.clone()
        }
    }

    /// What the things of `folder` are called, whose files are those this scope's were called by but
    /// for the ones at `changed`.
    pub(super) fn names_in(
        &self,
        folder: Arc<dyn ContentFolder>,
        changed: &[String],
    ) -> Option<ThingNames> {
        let names = self.names.as_ref()?;
        Some(names.of_folder(folder, changed))
    }

    /// The content file that the one of `file` is based on.
    pub(super) fn base_of(&self, (table, path): &FileKey) -> Option<FileKey> {
        let mut tables = self.tables.values();
        let files = &tables.find(|known| known.name == *table)?.files;
        Some((table, files.base_of(path)?.to_owned()))
    }

    /// What the content read in this scope keeps of what its things are called.
    pub(super) fn names_read(&self) -> Option<NamesRead> {
        self.names.clone().map(NamesRead)
    }

    /// Whether every one of `things`, content files by their paths, is called the same in `other`
    /// as in this scope. The rules never are, as any row of theirs may be called otherwise.
    pub(super) fn calls_alike<'p>(
        &self,
        other: &ContentScope,
        mut things: impl Iterator<Item = &'p String>,
    ) -> bool {
        let (Some(names), Some(others)) = (&self.names, &other.names) else {
            return self.names.is_none() && other.names.is_none();
        };
        things.all(|path| {
            if path == RULES_FILE {
                return false;
            }
            let kind = table_of(path).and_then(|table| names.kind(table));
            kind.is_none_or(|kind| names.alike(others, kind, path))
        })
    }

    /// `text`, as a file has it, as players read it: each thing it names by the thing's own name.
    pub fn read_text(&self, text: &str) -> String {
        with_references(text, |thing| Some(self.read_as(thing)))
    }

    /// What players read where a text holds `thing`.
    pub(super) fn read_as(&self, thing: &ThingRef) -> String {
        // A place reads as it is named whether or not its area holds it, which only reading the
        // area's whole scene tells.
        let place = thing.place.clone();
        place.unwrap_or_else(|| self.called(thing).0)
    }

    /// What players read where a text holds `thing`, and what is wrong with naming it.
    pub(super) fn called(&self, thing: &ThingRef) -> (String, Option<LeafProblem>) {
        self.note(|| ContentAsk::Called(Arc::new(thing.clone())));
        self.called_within(thing, &mut Vec::new())
    }

    fn called_within(
        &self,
        thing: &ThingRef,
        within: &mut Vec<ThingRef>,
    ) -> (String, Option<LeafProblem>) {
        let by_file = || match &thing.place {
            Some(place) => place.clone(),
            None => name_of(&thing.path).to_owned(),
        };
        let known = thing.known_as().and_then(|(table, known_as)| {
            let table = self.tables.values().find(|known| known.name == table)?;
            Some((table, known_as))
        });
        let Some((table, known_as)) = known else {
            return (by_file(), Some(LeafProblem::Unknown { among: None }));
        };
        if table.files.id_at(known_as).is_none() {
            let among = Some(Among::Named(table.files.paths().clone()));
            return (by_file(), Some(LeafProblem::Unknown { among }));
        }
        let Some(names) = &self.names else {
            return (by_file(), None);
        };
        let Some(kind) = names.kind(table.name) else {
            return (by_file(), Some(LeafProblem::NoName));
        };
        if let Some(place) = &thing.place {
            let held = names.places_in(kind, self.stands_at(known_as));
            let problem = (!held.contains(place)).then_some(LeafProblem::NoPlace);
            return (by_file(), problem);
        }
        let (name, problem) = match &thing.form {
            Some(form) => {
                let forms = self.forms_of(names, kind, table, known_as);
                match forms.get(form) {
                    Some(form) => (Some(form.clone()), None),
                    None => {
                        let forms = forms.into_keys().collect();
                        let name = self.stated_name(names, kind, table, known_as);
                        (name, Some(LeafProblem::NoForm { forms }))
                    }
                }
            }
            None => (self.stated_name(names, kind, table, known_as), None),
        };
        let Some(name) = name else {
            // One of a type whose every thing has a name lacks it, which is told of that thing.
            let nameless = !kind.holder.is_empty();
            return (
                by_file(),
                problem.or(nameless.then_some(LeafProblem::NoName)),
            );
        };
        if within.contains(thing) {
            return (by_file(), Some(LeafProblem::InItself));
        }
        within.push(thing.clone());
        let looped = Cell::new(false);
        let deeper = RefCell::new(within);
        let read = with_references(&name, |inner| {
            let (read, problem) = self.called_within(inner, &mut deeper.borrow_mut());
            looped.set(looped.get() || problem == Some(LeafProblem::InItself));
            Some(read)
        });
        deeper.into_inner().pop();
        let problem = problem.or(looped.get().then_some(LeafProblem::InItself));
        (read, problem)
    }

    /// Everything a text can name, each of its forms and places by itself, with what players read.
    pub fn nameable(&self) -> Vec<(ThingRef, String)> {
        self.note(|| ContentAsk::Names);
        let Some(names) = &self.names else {
            return Vec::new();
        };
        let kinds = self.tables.values();
        let kinds = kinds.filter_map(|table| Some((table, names.kind(table.name)?)));
        let known = kinds.flat_map(|(table, kind)| {
            let paths = table.files.paths().iter();
            paths.map(move |path| (table, kind, path.as_str()))
        });
        let known: Vec<(&ScopeTable, NamedKind, &str)> = known.collect();
        let named = known.par_iter().flat_map_iter(|&(table, kind, known_as)| {
            let whole = match table.shape {
                FileShape::Row => ThingRef::to_row(table.name, known_as),
                _ => ThingRef::to(known_as),
            };
            let of = |form: Option<String>, place: Option<String>| ThingRef {
                form,
                place,
                ..whole.clone()
            };
            let mut all = Vec::new();
            if self.stated_name(names, kind, table, known_as).is_some() {
                all.push(whole.clone());
            }
            let forms = self.forms_of(names, kind, table, known_as).into_keys();
            all.extend(forms.map(|form| of(Some(form), None)));
            let places = names.places_in(kind, known_as);
            all.extend(places.iter().map(|place| of(None, Some(place.clone()))));
            all.into_iter().map(|thing| {
                let read = self.called(&thing).0;
                (thing, read)
            })
        });
        named.collect()
    }

    /// Every file read for the names `text`, a file as it is written, holds references to, those
    /// the names themselves hold among them.
    pub fn names_read_from(&self, text: &str) -> BTreeSet<String> {
        self.note(|| ContentAsk::Names);
        let mut from = BTreeSet::new();
        let mut met = BTreeSet::new();
        let things = references_in(text).into_iter().map(|(_, thing)| thing);
        let mut things: Vec<ThingRef> = things.collect();
        while let Some(thing) = things.pop() {
            let Some((table, known_as)) = thing.known_as() else {
                continue;
            };
            let Some(table) = self.tables.values().find(|known| known.name == table) else {
                continue;
            };
            let paths: Vec<&str> = match table.shape {
                FileShape::Row => vec![RULES_FILE],
                _ => with_bases(&table.files, known_as).collect(),
            };
            from.extend(paths.into_iter().map(fields_file));
            let kind = self.names.as_ref().and_then(|names| {
                let kind = names.kind(table.name)?;
                Some((names, kind))
            });
            if let Some((names, kind)) = kind {
                let stated = self.stated_name(names, kind, table, known_as);
                let forms = self.forms_of(names, kind, table, known_as);
                for words in stated.iter().chain(forms.values()) {
                    let named = references_in(words).into_iter().map(|(_, thing)| thing);
                    things.extend(named.filter(|thing| met.insert(thing.clone())));
                }
            }
        }
        from
    }

    /// The name the thing `known_as` in `table` states, or the one it is based on does.
    fn stated_name(
        &self,
        names: &ThingNames,
        kind: NamedKind,
        table: &ScopeTable,
        known_as: &str,
    ) -> Option<String> {
        if table.shape == FileShape::Row {
            return names.of_row(kind, table.name, known_as).name;
        }
        let mut from = with_bases(&table.files, known_as);
        from.find_map(|path| names.of_file(kind, self.stands_at(path)).name.clone())
    }

    /// The forms the thing `known_as` in `table` states of its name, over those of the one it is
    /// based on while it goes by that one's name.
    fn forms_of(
        &self,
        names: &ThingNames,
        kind: NamedKind,
        table: &ScopeTable,
        known_as: &str,
    ) -> BTreeMap<String, String> {
        if table.shape == FileShape::Row {
            return names.of_row(kind, table.name, known_as).forms;
        }
        let mut forms = BTreeMap::new();
        for path in with_bases(&table.files, known_as) {
            let called = names.of_file(kind, self.stands_at(path));
            for (word, form) in &called.forms {
                forms.entry(word.clone()).or_insert_with(|| form.clone());
            }
        }
        forms
    }

    /// Where the file at `path` is now: one that moves is named where it was while what names it is
    /// written anew, and may be read where it went.
    fn stands_at<'p>(&'p self, path: &'p str) -> &'p str {
        let moved = self.renames.as_ref().and_then(|renames| renames.get(path));
        let read = |path: &str| (self.names.as_ref()).is_some_and(|names| names.holds(path));
        moved
            .filter(|to| !read(path) && read(to))
            .map_or(path, String::as_str)
    }

    /// Meets the reference `thing` a text holds: what players read in its place.
    fn thing(&mut self, thing: &ThingRef) -> String {
        let (read, problem) = self.called(thing);
        let known = thing.known_as();
        let table = known.and_then(|(table, _)| {
            let mut tables = self.tables.values();
            tables
                .find(|known| known.name == table)
                .map(|known| known.name)
        });
        self.leaves.push(Leaf {
            kind: table.map_or(LeafKind::Unknown, LeafKind::Row),
            value: known
                .map_or(&*thing.path, |(_, known_as)| known_as)
                .to_owned(),
            problem,
            in_text: Some(LeafInText {
                thing: thing.clone(),
                read: read.clone(),
            }),
        });
        read
    }

    /// Checks every media path read from here on against `files`.
    pub fn media(&mut self, files: OrdSet<Arc<str>>) {
        self.media = Some(files);
    }

    /// Reads a media path inside a folder named as a bundle of one of `tables` as a part of it.
    pub fn bundles(&mut self, tables: Vec<&'static str>) {
        self.bundles = tables.into();
    }

    pub fn leaves(&self) -> &[Leaf] {
        &self.leaves
    }

    pub(super) fn words(&self) -> &BTreeSet<(&'static str, String)> {
        &self.words
    }

    /// Reads `path` as a folder of media, and with it every file of `kind` right in it, which it
    /// gives.
    pub fn folder(&mut self, path: &str, kind: AssetKind) -> Vec<String> {
        let files = self.media.clone();
        let held: Vec<String> = files
            .iter()
            .flat_map(|files| files.range::<_, str>((Included(path), Unbounded)))
            .take_while(|file| file.starts_with(path))
            .filter(|file| parent_of(file) == path && AssetKind::of(file) == Some(kind))
            .map(|file| file.to_string())
            .collect();
        let problem = if unsafe_path(path) {
            Some(LeafProblem::Unsafe)
        } else {
            files.filter(|_| held.is_empty()).map(|files| {
                let mut folders: Vec<String> = files
                    .iter()
                    .map(|file| parent_of(file).to_owned())
                    .collect();
                folders.dedup();
                LeafProblem::Unknown {
                    among: Some(Among::Named(Arc::new(folders))),
                }
            })
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Folder,
            value: path.to_owned(),
            problem,
            in_text: None,
        });
        for file in &held {
            self.asset(file);
        }
        held
    }

    pub fn asset(&mut self, path: &str) {
        let problem = if unsafe_path(path) {
            Some(LeafProblem::Unsafe)
        } else if let Some((bundle, _)) = bundle_of(path, &self.bundles) {
            Some(LeafProblem::InBundle {
                bundle: bundle.to_owned(),
            })
        } else {
            match &self.media {
                Some(files) if !files.contains(path) => Some(LeafProblem::Unknown {
                    among: Some(Among::Media(files.clone())),
                }),
                _ => None,
            }
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Asset,
            value: path.to_owned(),
            problem,
            in_text: None,
        });
    }

    /// Names the content file or the media `text` is the path of, if its ending says it is one.
    fn string(&mut self, text: &str) {
        let Some(table) = table_of(text) else {
            return;
        };
        if let Some((row_type, name, files)) = self
            .tables
            .iter()
            .find(|(_, known)| known.name == table && !known.shape.is_row())
            .map(|(row_type, known)| (*row_type, known.name, known.files.clone()))
        {
            let found = files.id_at(text);
            self.note_at(row_type, text, found);
            let problem = (found.is_none()).then(|| LeafProblem::Unknown {
                among: Some(Among::Named(files.paths().clone())),
            });
            self.leaves.push(Leaf {
                kind: LeafKind::Row(name),
                value: text.to_owned(),
                problem,
                in_text: None,
            });
        } else if AssetKind::of(text).is_some() {
            self.asset(text);
        }
    }

    /// The path of the file `id` stands for in this scope.
    pub fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        self.note(|| ContentAsk::Name(TypeId::of::<Row>(), id.raw()));
        self.files_of::<Row>()?.path(id.raw())
    }

    /// The id of the file at `path` in this scope, when a file of the type is there.
    pub fn id_of<Row: ContentFile>(&self, path: &str) -> Option<ContentId<Row>> {
        let found = self.files_of::<Row>()?.id_at(path);
        self.note_at(TypeId::of::<Row>(), path, found);
        found.map(ContentId::new)
    }

    /// Every path of a file of the type named `table`, sorted bytewise.
    pub fn paths_named(&self, table: &str) -> &[String] {
        self.files_named(table)
            .map_or(&[][..], |files| files.paths().as_slice())
    }

    /// Every path of a file of the type, sorted bytewise.
    pub fn paths_of<Row: ContentFile>(&self) -> &[String] {
        self.note(|| ContentAsk::Names);
        self.files_of::<Row>()
            .map_or(&[][..], |files| files.paths().as_slice())
    }

    fn files_of<Row: ContentFile>(&self) -> Option<&Arc<FileNames>> {
        self.files_of_type(TypeId::of::<Row>())
    }

    /// What `id` is written as in this scope.
    fn name<Row: ContentFile>(&self, id: u32) -> Option<String> {
        self.note(|| ContentAsk::Name(TypeId::of::<Row>(), id));
        let files = self.files_of::<Row>()?;
        match self.named_by {
            NamedBy::Path => files.path(id).map(|path| self.written(path)),
            NamedBy::Identity => files.identity(id).map(str::to_owned),
        }
    }

    pub(super) fn written(&self, path: &str) -> String {
        self.renames
            .as_ref()
            .and_then(|renames| renames.get(path))
            .map_or_else(|| path.to_owned(), Clone::clone)
    }

    fn resolve<Row: ContentFile>(&mut self, name: String) -> ContentId<Row> {
        let files = self.files_of::<Row>();
        let found = files.and_then(|files| match self.named_by {
            NamedBy::Path => files.id_at(&name),
            NamedBy::Identity => files.id_known_as(&name),
        });
        match self.named_by {
            NamedBy::Path => self.note_at(TypeId::of::<Row>(), &name, found),
            NamedBy::Identity => self.note(|| ContentAsk::Names),
        }
        let (id, problem) = match found {
            Some(id) => (ContentId::new(id), None),
            None => (
                ContentId::new(u32::MAX),
                Some(LeafProblem::Unknown {
                    among: files.map(|files| {
                        Among::Named(match self.named_by {
                            NamedBy::Path => files.paths().clone(),
                            NamedBy::Identity => Arc::new(files.identities()),
                        })
                    }),
                }),
            ),
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Row(Row::TABLE),
            value: name,
            problem,
            in_text: None,
        });
        id
    }
}

impl Default for ContentScope {
    fn default() -> ContentScope {
        ContentScope::new()
    }
}

/// Built into content the loader made: what its things are called.
pub(super) struct NamesRead(Arc<ThingNames>);

/// `path` and the path of each file it is based on in turn.
fn with_bases<'n>(files: &'n FileNames, path: &'n str) -> impl Iterator<Item = &'n str> {
    let mut met = Vec::new();
    std::iter::successors(Some(path), move |path| {
        met.push(*path);
        files.base_of(path).filter(|base| !met.contains(base))
    })
}

thread_local! {
    static SCOPE: RefCell<Option<ContentScope>> = const { RefCell::new(None) };
}

/// What `id` is written as in the scope being read or written in, for a rule that tells of a thing
/// by its id alone: the id itself outside of one.
pub fn written_id<Row: ContentFile>(id: ContentId<Row>) -> String {
    SCOPE.with(|scope| {
        let named = scope
            .borrow()
            .as_ref()
            .and_then(|scope| scope.name::<Row>(id.0));
        named.unwrap_or_else(|| id.0.to_string())
    })
}

/// Meets the reference `thing` of a text in the scope being read in: what players read in its place,
/// the name of its file outside of one.
pub(crate) fn name_in_scope(thing: &ThingRef) -> String {
    // What the thing is called may be read from files in a scope of their own.
    let Some(mut scope) = SCOPE.with(|slot| slot.take()) else {
        return ContentScope::new().called(thing).0;
    };
    let read = scope.thing(thing);
    SCOPE.with(|slot| slot.replace(Some(scope)));
    read
}

/// `path` as the scope being written in names it: where it goes when the scope renames it.
pub fn written_path(path: &str) -> String {
    SCOPE.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .map_or_else(|| path.to_owned(), |scope| scope.written(path))
    })
}

fn unsafe_path(path: &str) -> bool {
    path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|part| part == ".." || part.is_empty())
        || path.chars().nth(1) == Some(':')
}

/// Names the folder of media at `path` in the scope being read in, which gives the files of `kind`
/// in it: none where no scope knows the game's media.
pub fn scope_folder(path: &str, kind: AssetKind) -> Vec<String> {
    SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        scope
            .as_mut()
            .map_or(Vec::new(), |scope| scope.folder(path, kind))
    })
}

/// Names whatever of the game `text` is the path of or holds a reference to, in the scope being read
/// in: a string whose field isn't known yet to name a file or to be words.
pub(super) fn scope_string(text: &str) {
    for (_, thing) in references_in(text) {
        name_in_scope(&thing);
    }
    SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            scope.string(text);
        }
    });
}

/// `text` as the scope being written in names what it is the path of or holds a reference to.
pub(super) fn written_string(text: &str) -> String {
    if table_of(text).is_some() {
        written_path(text)
    } else {
        written_in_scope(text)
    }
}

pub fn scope_asset(path: &str) {
    SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            scope.asset(path);
        }
    });
}

/// Whether the scope being read in sets aside the saved entries that name missing files.
pub(super) fn sets_aside() -> bool {
    SCOPE.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .is_some_and(|scope| scope.sets_aside)
    })
}

/// How many references the scope being read in has met so far.
pub(super) fn references_met() -> usize {
    SCOPE.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .map_or(0, |scope| scope.leaves.len())
    })
}

/// The files the references met since `met` of them had been name and the game lacks. When
/// there are any, those references are forgotten, so the scope reports none of them.
pub(super) fn forget_missing_since(met: usize) -> Vec<MissingFile> {
    SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let Some(scope) = scope.as_mut() else {
            return Vec::new();
        };
        let missing: Vec<MissingFile> = scope.leaves[met..]
            .iter()
            .filter(|leaf| leaf.problem.is_some())
            .filter_map(|leaf| match leaf.kind {
                LeafKind::Row(table) => Some(MissingFile {
                    table,
                    path: leaf.value.clone(),
                }),
                LeafKind::Unknown | LeafKind::Asset | LeafKind::Folder => None,
            })
            .collect();
        if !missing.is_empty() {
            scope.leaves.truncate(met);
        }
        missing
    })
}

/// Reads in `scope` until what it gives is dropped: `with_content` for a reading that isn't one
/// closure, such as what another crate decodes.
pub fn enter_content(scope: ContentScope) -> EnteredContent {
    EnteredContent(SCOPE.with(|slot| slot.replace(Some(scope))))
}

/// The scope read in before `enter_content`, put back when this is dropped.
pub struct EnteredContent(Option<ContentScope>);

impl Drop for EnteredContent {
    fn drop(&mut self) {
        let previous = self.0.take();
        SCOPE.with(|slot| slot.replace(previous));
    }
}

pub fn with_content<T>(scope: ContentScope, f: impl FnOnce() -> T) -> (T, ContentScope) {
    let previous = SCOPE.with(|slot| slot.replace(Some(scope)));
    let result = f();
    let scope = SCOPE.with(|slot| slot.replace(previous));
    (result, scope.expect("the scope installed above"))
}

/// `value` with every id it holds moved from the paths of `from` to those of `to`: the same files,
/// named by the ids they have there. Fails when a file it names isn't among `to`'s.
pub fn rescoped<T: Serialize + serde::de::DeserializeOwned>(
    value: &T,
    from: &ContentScope,
    to: &ContentScope,
) -> Result<T, String> {
    let (json, _) = with_content(from.clone(), || serde_json::to_value(value));
    let json = json.map_err(|error| error.to_string())?;
    let (read, scope) = with_content(to.clone(), || serde_json::from_value::<T>(json));
    let read = read.map_err(|error| error.to_string())?;
    match scope.leaves().iter().find_map(Leaf::reported) {
        Some(problem) => Err(problem.to_string()),
        None => Ok(read),
    }
}

/// What `f` makes of the scope being read in, when there is one.
pub fn in_scope<T>(f: impl FnOnce(&ContentScope) -> T) -> Option<T> {
    SCOPE.with(|slot| slot.borrow().as_ref().map(f))
}

/// Reads a word of `kind`, which means something only for what the rest of the game says of it: what
/// is built of the row it is read in rests on that, as [`super::ContentRegistry::words`] tells it.
pub fn read_word<'de, D: serde::Deserializer<'de>>(
    kind: &'static str,
    from: D,
) -> Result<String, D::Error> {
    let word = <String as serde::Deserialize>::deserialize(from)?;
    SCOPE.with(|slot| {
        if let Some(scope) = slot.borrow_mut().as_mut() {
            scope.words.insert((kind, word.clone()));
        }
    });
    Ok(word)
}

/// How many references the scope being read in has met so far.
pub(super) fn leaves_met() -> usize {
    SCOPE.with(|slot| slot.borrow().as_ref().map_or(0, |scope| scope.leaves.len()))
}

/// Forgets the references the scope being read in met after its first `count`, as when what met
/// them is read again.
pub(super) fn forget_leaves_after(count: usize) {
    SCOPE.with(|slot| {
        if let Some(scope) = slot.borrow_mut().as_mut() {
            scope.leaves.truncate(count);
        }
    });
}

/// The path among `candidates` that `path` most likely meant: the one file of the same file name,
/// as after a move made outside the editor, or the one file of the same name, as when only a name
/// is written, or else the nearest by spelling.
pub fn nearest_path(candidates: &[String], path: &str) -> Option<String> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let only = |same: &dyn Fn(&str) -> bool| {
        let mut found = candidates.iter().filter(|candidate| same(candidate));
        match (found.next(), found.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        }
    };
    only(&|candidate| candidate.rsplit('/').next() == Some(file))
        .or_else(|| only(&|candidate| name_of(candidate) == name_of(path)))
        .or_else(|| nearest(candidates, path))
}

pub fn nearest<'a>(candidates: impl IntoIterator<Item = &'a String>, key: &str) -> Option<String> {
    let allowed = if key.len() > 12 { 3 } else { 2 };
    let mut best: Option<(usize, &String)> = None;
    for candidate in candidates {
        let distance = edit_distance(candidate, key);
        if distance <= allowed && best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate.clone())
}

fn edit_distance(a: &str, b: &str) -> usize {
    strsim::osa_distance(&a.to_lowercase(), &b.to_lowercase())
}
