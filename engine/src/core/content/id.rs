use std::any::TypeId;
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::Arc;

use bevy_platform::collections::HashMap;
use bevy_platform::hash::NoOpHash;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use super::SchemaMark;
use super::asset::AssetKind;
use super::files::{FileShape, RULES_FILE, bundle_of, fields_file, name_of, parent_of, table_of};
use super::identity::{FileNames, Header};
use super::report::ContentProblem;
use super::rows::{ListedNames, row_pointer};
use super::saved::MissingFile;
use super::table::{Content, ContentFile};

/// In content the path of a content file from the game folder, in saves the file's identity, and in
/// memory and on the wire its index among its type's identities sorted bytewise, so an id is valid
/// only within the `Content` it was resolved against.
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
        content.table::<Row>().row(self)
    }

    pub fn path(self, content: &Content) -> &str {
        content.table::<Row>().path(self)
    }

    /// What saves name the file by, whatever path it has moved to since it was made.
    pub fn identity(self, content: &Content) -> &str {
        content.table::<Row>().identity(self)
    }

    /// The file that holds the fields of the file the id stands for, and where in it they are.
    pub fn kept_at(self, content: &Content) -> (String, String) {
        match Row::SHAPE {
            FileShape::Row => (RULES_FILE.to_owned(), row_pointer(Row::TABLE, self.index())),
            _ => (fields_file(self.path(content)), String::new()),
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
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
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
}

impl Leaf {
    /// What is wrong with the leaf, as a content problem, when anything is.
    pub fn reported(&self) -> Option<ContentProblem> {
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
            (LeafKind::Row(_) | LeafKind::Folder, LeafProblem::InBundle { .. }) => return None,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafKind {
    Row(&'static str),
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
}

/// The paths a path was looked for among and not found, so the nearest of them can be suggested
/// once the problem is reported: most unknown paths are met while a value is tried as one shape
/// of several and are never reported, and finding the nearest compares the path with every one.
#[derive(Clone)]
pub struct Among(Arc<Vec<String>>);

impl Among {
    fn nearest(&self, path: &str) -> Option<String> {
        nearest_path(&self.0, path)
    }
}

impl PartialEq for Among {
    fn eq(&self, other: &Among) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Among {}

impl std::fmt::Debug for Among {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Among({} paths)", self.0.len())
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
    media: Option<Arc<Vec<String>>>,
    bundles: Arc<[&'static str]>,
    renames: Option<Arc<BTreeMap<String, String>>>,
    sets_aside: bool,
    leaves: Vec<Leaf>,
}

impl ContentScope {
    pub fn new() -> ContentScope {
        ContentScope::naming(Arc::new(HashMap::default()), NamedBy::Path)
    }

    /// The scope content is read and written in, naming each file by its path.
    pub fn of(content: &Content) -> ContentScope {
        ContentScope::naming(content.scope_tables(), NamedBy::Path)
    }

    /// The scope saves are read and written in, naming each file by its identity: only files of
    /// the types saves name, so a save naming any other names nothing.
    pub fn saves(content: &Content) -> ContentScope {
        ContentScope::naming(content.saved_tables(), NamedBy::Identity)
    }

    fn naming(tables: Arc<ScopeTables>, named_by: NamedBy) -> ContentScope {
        ContentScope {
            tables,
            named_by,
            media: None,
            bundles: Arc::new([]),
            renames: None,
            sets_aside: false,
            leaves: Vec::new(),
        }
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
        self.files_of::<Row>()
            .is_some_and(|files| id.index() < files.len())
    }

    /// The files this scope resolves content among, with no media checked against them.
    pub fn paths_only(&self) -> ContentScope {
        ContentScope::naming(self.tables.clone(), self.named_by)
    }

    /// Whether every id stands for the same file in this scope as in `other`.
    pub fn same_ids(&self, other: &ContentScope) -> bool {
        Arc::ptr_eq(&self.tables, &other.tables)
            || (self.tables.len() == other.tables.len()
                && self.tables.iter().all(|(row_type, table)| {
                    other.tables.get(row_type).is_some_and(|other| {
                        Arc::ptr_eq(&table.files, &other.files)
                            || table.files.same_ids(&other.files)
                    })
                }))
    }

    pub(super) fn insert_table(&mut self, row_type: TypeId, table: ScopeTable) {
        Arc::make_mut(&mut self.tables).insert(row_type, table);
    }

    /// This scope with the rows of every list of the rules named as `named` tells.
    pub(super) fn listing_rows(&self, named: &ListedNames) -> ContentScope {
        let mut scope = self.clone();
        for table in Arc::make_mut(&mut scope.tables).values_mut() {
            if table.shape == FileShape::Row {
                table.files = named.of(table.name);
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

    /// This scope with the files at `made` too, each with the header beside it: every id stands
    /// for what it stood for.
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

    /// This scope with its references resolved among the content files of `other`.
    pub(super) fn among(&self, other: &ContentScope) -> ContentScope {
        ContentScope {
            tables: other.tables.clone(),
            ..self.clone()
        }
    }

    /// The type of content the file at `path` is, where this scope has it.
    pub(super) fn table_holding(&self, path: &str) -> Option<&'static str> {
        let table = table_of(path)?;
        let known = self.tables.values().find(|known| known.name == table)?;
        known.files.id_at(path).map(|_| known.name)
    }

    /// This scope, each content file of `files` in it with the header beside it.
    pub(super) fn restating(&self, files: &[(String, Header)]) -> ContentScope {
        let mut scope = self.clone();
        for table in Arc::make_mut(&mut scope.tables).values_mut() {
            if files
                .iter()
                .any(|(path, _)| table_of(path) == Some(table.name))
            {
                table.files = Arc::new(table.files.restating(files));
            }
        }
        scope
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
            } else if let Some(media) = scope.media.as_mut().map(Arc::make_mut)
                && let Err(at) = media.binary_search(from)
            {
                media.insert(at, from.clone());
            }
        }
        scope.renames = Some(Arc::new(renames.clone()));
        scope
    }

    /// Checks every media path read from here on against `files`.
    pub fn media(&mut self, mut files: Vec<String>) {
        files.sort_unstable();
        self.media = Some(Arc::new(files));
    }

    /// Reads a media path inside a folder named as a bundle of one of `tables` as a part of it.
    pub fn bundles(&mut self, tables: Vec<&'static str>) {
        self.bundles = tables.into();
    }

    pub fn leaves(&self) -> &[Leaf] {
        &self.leaves
    }

    /// Reads `path` as a folder of media, and with it every file of `kind` right in it, which it
    /// gives.
    pub fn folder(&mut self, path: &str, kind: AssetKind) -> Vec<String> {
        let files = self.media.clone();
        let held: Vec<String> = files
            .iter()
            .flat_map(|files| files.iter())
            .filter(|file| parent_of(file) == path && AssetKind::of(file) == Some(kind))
            .cloned()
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
                    among: Some(Among(Arc::new(folders))),
                }
            })
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Folder,
            value: path.to_owned(),
            problem,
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
                Some(files) if files.binary_search_by(|f| f.as_str().cmp(path)).is_err() => {
                    Some(LeafProblem::Unknown {
                        among: Some(Among(files.clone())),
                    })
                }
                _ => None,
            }
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Asset,
            value: path.to_owned(),
            problem,
        });
    }

    /// Names the content file or the media `text` is the path of, if its ending says it is one.
    fn string(&mut self, text: &str) {
        let Some(table) = table_of(text) else {
            return;
        };
        if let Some((name, files)) = self
            .tables
            .values()
            .find(|known| known.name == table && known.shape != FileShape::Row)
            .map(|known| (known.name, known.files.clone()))
        {
            let problem = (files.id_at(text).is_none()).then(|| LeafProblem::Unknown {
                among: Some(Among(files.paths().clone())),
            });
            self.leaves.push(Leaf {
                kind: LeafKind::Row(name),
                value: text.to_owned(),
                problem,
            });
        } else if AssetKind::of(text).is_some() {
            self.asset(text);
        }
    }

    /// The path of the file `id` stands for in this scope.
    pub fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        self.files_of::<Row>()?.path(id.raw())
    }

    /// The id of the file at `path` in this scope, when a file of the type is there.
    pub fn id_of<Row: ContentFile>(&self, path: &str) -> Option<ContentId<Row>> {
        self.files_of::<Row>()?.id_at(path).map(ContentId::new)
    }

    /// Every path of a file of the type named `table`, sorted bytewise.
    pub fn paths_named(&self, table: &str) -> &[String] {
        self.files_named(table)
            .map_or(&[][..], |files| files.paths().as_slice())
    }

    /// Every path of a file of the type, sorted bytewise.
    pub fn paths_of<Row: ContentFile>(&self) -> &[String] {
        self.files_of::<Row>()
            .map_or(&[][..], |files| files.paths().as_slice())
    }

    fn files_of<Row: ContentFile>(&self) -> Option<&Arc<FileNames>> {
        self.files_of_type(TypeId::of::<Row>())
    }

    /// What `id` is written as in this scope.
    fn name<Row: ContentFile>(&self, id: u32) -> Option<String> {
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
        let (id, problem) = match found {
            Some(id) => (ContentId::new(id), None),
            None => (
                ContentId::new(u32::MAX),
                Some(LeafProblem::Unknown {
                    among: files.map(|files| {
                        Among(match self.named_by {
                            NamedBy::Path => files.paths().clone(),
                            NamedBy::Identity => files.identities().clone(),
                        })
                    }),
                }),
            ),
        };
        self.leaves.push(Leaf {
            kind: LeafKind::Row(Row::TABLE),
            value: name,
            problem,
        });
        id
    }
}

impl Default for ContentScope {
    fn default() -> ContentScope {
        ContentScope::new()
    }
}

thread_local! {
    static SCOPE: RefCell<Option<ContentScope>> = const { RefCell::new(None) };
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

/// Names whatever of the game `text` is the path of, in the scope being read in: a string whose
/// field isn't known yet to name a file.
pub(super) fn scope_string(text: &str) {
    SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            scope.string(text);
        }
    });
}

/// `text` as the scope being written in names it, where it is the path of a file.
pub(super) fn written_string(text: &str) -> String {
    if table_of(text).is_some() {
        written_path(text)
    } else {
        text.to_owned()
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
                LeafKind::Asset | LeafKind::Folder => None,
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

/// Runs `f` in a copy of the scope being read in, and keeps the references it met that `keep`
/// lets through, as if the scope had met them itself.
pub fn read_aside<T>(f: impl FnOnce() -> T, keep: impl Fn(&Leaf) -> bool) -> T {
    let Some(mut aside) = SCOPE.with(|slot| slot.borrow().clone()) else {
        return f();
    };
    aside.leaves.clear();
    let (result, aside) = with_content(aside, f);
    SCOPE.with(|slot| {
        if let Some(scope) = slot.borrow_mut().as_mut() {
            scope
                .leaves
                .extend(aside.leaves.into_iter().filter(|leaf| keep(leaf)));
        }
    });
    result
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
