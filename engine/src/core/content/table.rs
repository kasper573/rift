use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bevy_ecs::prelude::Resource;
use bevy_platform::collections::HashMap;
use bevy_platform::hash::NoOpHash;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::asked::{ContentAsk, ContentRecord, FactAsk, GameFact, RowFact};
use super::based::Laid;
use super::built::{BuiltOfRows, ToldPieces};
use super::check::RowCheck;
use super::files::FileShape;
use super::id::{ContentId, ContentScope, ScopeTable, ScopeTables, with_content};
use super::identity::{FileNames, Header, RowPlace};
use super::load::{FileKey, ParseError, parse_value};
use crate::core::work;

/// A type of content file: what its files hold, named `<name>.<TABLE>.json`, or kept as bundles
/// `<name>.<TABLE>/` when the type implements `Bundle`, or as the rows of the list `<TABLE>` of the
/// game's rules or of each file of a [`RowList`].
pub trait ContentFile: DeserializeOwned + Serialize + JsonSchema + Send + Sync + 'static {
    const TABLE: &'static str;
    /// What one of them is called, where `TABLE` is a word for many: what a player is told is gone.
    const ONE: &'static str = Self::TABLE;
    /// `FileShape::Bundle` exactly when the type implements `Bundle`, `FileShape::Row` for a type the
    /// game's rules list, and `FileShape::RowOf` for the rows of a [`RowList`].
    const SHAPE: FileShape = FileShape::Json;
    /// Whether every file is in use by being there, offered to pick from rather than named by
    /// another file.
    const PICKED_FROM_TABLE: bool = false;
    /// Whether what players keep names files of this type. Only such a file has an identity
    /// apart from its path, and only such a file can a save name at all.
    const SAVED: bool = false;
    /// Whether the order the rules list its rows in is part of what they say, as a rank is.
    const ORDERED: bool = false;
    /// Whether a file may be based on another of this type, stating only what differs.
    const BASED: bool = false;
    /// Whether the type has a default file, which states what every file of it starts from.
    const DEFAULTED: bool = false;

    fn check(&self, _cx: &mut RowCheck) {}

    /// Lays what its type lays its own way: `laid` as the general laying leaves it, over
    /// `default`, the fields of the type's default file.
    fn lay_lines(_default: &Map<String, Value>, _laid: &mut Laid) {}

    /// Takes out of `own`, what a file that states `stated` now is about to state, what
    /// [`ContentFile::lay_lines`] lays there from `default` by itself.
    fn unlay_lines(
        _default: &Map<String, Value>,
        _stated: &Map<String, Value>,
        _own: &mut Map<String, Value>,
    ) {
    }

    /// Tells in `under`, what lies under a thing laid as `laid`, what [`ContentFile::lay_lines`]
    /// lays under each line of its lists from `default`: the pointer of every line something does.
    fn lines_under(
        _default: &Map<String, Value>,
        _laid: &Map<String, Value>,
        _under: &mut Laid,
    ) -> Vec<String> {
        Vec::new()
    }

    /// What `base`, the fields of the file another is based on, states for that other, whose own
    /// fields are `own`: nothing where it states just what it states for itself.
    fn lent(_base: &Map<String, Value>, _own: &Map<String, Value>) -> Option<Map<String, Value>> {
        None
    }

    /// Reads `value`, the type's own fields of a file.
    fn parse(value: &Value) -> Result<Self, ParseError> {
        parse_value(value)
    }

    /// Reads, in the scope the file was just parsed in, what it holds as plain JSON for another
    /// file to read later, so the files named there count as this file's references.
    fn read_held(&self) {}
}

/// A type each file of which keeps a list of the rows of another, under the name of that one's table.
/// The game holds the rows of all of them as one table, so what names a row says nothing of its list.
pub trait RowList: ContentFile {
    type Row: ListedRow;

    fn rows(&self) -> &[Self::Row];
}

/// A row of the lists of a [`RowList`], which states what it goes by among its own fields, marked as
/// [`Worded`](super::Worded) marks them.
pub trait ListedRow: ContentFile + Clone {
    fn word(&self) -> &str;
}

/// A type of content file that carries a name: the one a player reads it by, or for content no
/// player sees, the one a designer knows it by.
pub trait NamedContent: ContentFile {
    /// The field that holds the name.
    const NAME: &'static str = "name";
    /// Whether players read the name, so that a text may name one.
    const READ: bool = true;

    fn shown_name(&self) -> &str;
}

/// Where a description of content finds the names of the files it names.
pub trait ContentNames {
    fn name_of<Row: NamedContent>(&self, id: ContentId<Row>) -> String;
}

impl ContentNames for Content {
    fn name_of<Row: NamedContent>(&self, id: ContentId<Row>) -> String {
        id.get(self).shown_name().to_owned()
    }
}

/// The names of every file of one type, and by id the files that parsed. A file that failed to load
/// keeps its id, so references to it still resolve while the loader collects errors.
pub struct Table<Row> {
    files: Arc<FileNames>,
    rows: Vec<Option<Arc<Row>>>,
}

impl<Row: ContentFile> Table<Row> {
    pub fn new(rows: Vec<(String, Row)>) -> Table<Row> {
        let paths = rows.iter().map(|(path, _)| path.clone());
        let mut table = Table::of_files(Arc::new(FileNames::of_paths(paths)));
        for (path, row) in rows {
            table.insert(&path, row);
        }
        table
    }

    pub fn of_files(files: Arc<FileNames>) -> Table<Row> {
        let rows = (0..files.len()).map(|_| None).collect();
        Table { files, rows }
    }

    pub fn insert(&mut self, path: &str, row: Row) {
        self.keep(path, Arc::new(row));
    }

    /// Holds `row` as the row of the file at `path`, shared with whatever else holds it.
    pub fn keep(&mut self, path: &str, row: Arc<Row>) {
        let id = self
            .id_of(path)
            .unwrap_or_else(|| panic!("{} has no file {path:?}", Row::TABLE));
        self.rows[id.index()] = Some(row);
    }

    /// The id of every file, in the order its list has them, or in that of their identities.
    pub fn ids(&self) -> impl ExactSizeIterator<Item = ContentId<Row>> + Clone + '_ {
        self.files.turns().iter().copied().map(ContentId::new)
    }

    /// What `of` tells of each id, by id: nothing for one whose file is gone.
    pub fn by_id<T: Default>(&self, of: impl Fn(ContentId<Row>) -> T) -> Vec<T> {
        let mut by_id: Vec<T> = (0..self.len()).map(|_| T::default()).collect();
        for id in self.ids() {
            by_id[id.index()] = of(id);
        }
        by_id
    }

    /// Every row, by the id of its file, in the order of [`Table::ids`].
    pub fn iter(&self) -> impl Iterator<Item = (ContentId<Row>, &Row)> {
        self.ids().filter_map(|id| Some((id, self.get(id)?)))
    }

    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.iter().map(|(_, row)| row)
    }

    /// Every path, sorted bytewise.
    pub fn paths(&self) -> &[String] {
        self.files.paths()
    }

    /// How many ids there are, those of files that are gone among them.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, id: ContentId<Row>) -> &Row {
        self.get(id)
            .unwrap_or_else(|| panic!("{} failed to load", self.path(id)))
    }

    pub fn get(&self, id: ContentId<Row>) -> Option<&Row> {
        self.rows.get(id.index()).and_then(Option::as_deref)
    }

    /// The row of `id`, for whoever keeps it and nothing else of the content.
    pub fn shared(&self, id: ContentId<Row>) -> Option<&Arc<Row>> {
        self.rows.get(id.index())?.as_ref()
    }

    /// Whether the two hold the names of their files between them, as contents do that no file came
    /// to or went from between the one and the other.
    pub fn shares_names(&self, other: &Table<Row>) -> bool {
        Arc::ptr_eq(&self.files, &other.files)
    }

    pub fn path(&self, id: ContentId<Row>) -> &str {
        self.files
            .path(id.raw())
            .unwrap_or_else(|| panic!("{} has no id {}", Row::TABLE, id.raw()))
    }

    /// What saves name the file by.
    pub fn identity(&self, id: ContentId<Row>) -> &str {
        self.files
            .identity(id.raw())
            .unwrap_or_else(|| panic!("{} has no id {}", Row::TABLE, id.raw()))
    }

    pub fn id_of(&self, path: &str) -> Option<ContentId<Row>> {
        self.files.id_at(path).map(ContentId::new)
    }

    /// Where the row of `id` is listed: nowhere for a file.
    pub fn listed_at(&self, id: ContentId<Row>) -> Option<&RowPlace> {
        self.files.listed_at(id.raw())
    }

    /// The file the file of `id` is based on.
    pub fn based_on(&self, id: ContentId<Row>) -> Option<ContentId<Row>> {
        self.id_of(self.files.base_of(self.path(id))?)
    }
}

pub trait AnyTable: Any + Send + Sync {
    fn name(&self) -> &'static str;
    fn shape(&self) -> FileShape;
    /// Whether saves name files of the type.
    fn saved(&self) -> bool;
    fn files(&self) -> &Arc<FileNames>;
    /// Every path, sorted bytewise.
    fn paths(&self) -> &[String];
    /// The raw id of the file at `path`, for code that names a table only by its name.
    fn raw_of(&self, path: &str) -> Option<u32>;
    fn as_any(&self) -> &dyn Any;
    /// Every row the table holds, by its path and with its type, shared with the table.
    fn read_rows(&self) -> Vec<ReadRow>;
    /// The row of the file at `path`, shared with the table: none where the table holds none.
    fn read_row(&self, path: &str) -> Option<Arc<dyn Any + Send + Sync>>;
    /// The row of `id`, shared with the table: none where the table holds none.
    fn row_of(&self, id: u32) -> Option<Arc<dyn Any + Send + Sync>>;
    /// Every id whose row is another in `was`, or is held by one of the two alone: every row where there
    /// `was` no table.
    fn rows_apart(&self, was: Option<&dyn AnyTable>) -> Vec<u32>;
    /// The table holding no row at any of `paths`, every path kept so references still resolve.
    fn without(&self, paths: &HashSet<&str>) -> Arc<dyn AnyTable>;
    /// The table of `files`, which are this one's but for those that are gone and any more after
    /// them, holding each of `rows` in place of the row its file had, every one of them of the
    /// table's type.
    fn with(&self, files: Arc<FileNames>, rows: Vec<ReadRow>) -> Arc<dyn AnyTable>;
}

/// A content file read whole, as `FolderReader::read` reads it: its path, its type and its row.
#[derive(Clone)]
pub struct ReadRow {
    pub path: String,
    pub row_type: TypeId,
    pub row: Arc<dyn Any + Send + Sync>,
}

impl<Row: ContentFile> AnyTable for Table<Row> {
    fn name(&self) -> &'static str {
        Row::TABLE
    }

    fn shape(&self) -> FileShape {
        Row::SHAPE
    }

    fn saved(&self) -> bool {
        Row::SAVED
    }

    fn files(&self) -> &Arc<FileNames> {
        &self.files
    }

    fn paths(&self) -> &[String] {
        self.files.paths()
    }

    fn raw_of(&self, path: &str) -> Option<u32> {
        self.id_of(path).map(ContentId::raw)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn read_rows(&self) -> Vec<ReadRow> {
        self.ids()
            .filter_map(|id| {
                let row = self.rows[id.index()].clone()?;
                Some(ReadRow {
                    path: self.path(id).to_owned(),
                    row_type: TypeId::of::<Row>(),
                    row,
                })
            })
            .collect()
    }

    fn read_row(&self, path: &str) -> Option<Arc<dyn Any + Send + Sync>> {
        self.row_of(self.id_of(path)?.raw())
    }

    fn row_of(&self, id: u32) -> Option<Arc<dyn Any + Send + Sync>> {
        let row = self.rows.get(id as usize)?.clone()?;
        Some(row)
    }

    fn rows_apart(&self, was: Option<&dyn AnyTable>) -> Vec<u32> {
        let was = was.and_then(|was| was.as_any().downcast_ref::<Table<Row>>());
        let was = was.map_or(&[][..], |was| &was.rows);
        let row = |rows: &[Option<Arc<Row>>], id: usize| rows.get(id)?.as_ref().map(Arc::as_ptr);
        let ids = 0..self.rows.len().max(was.len());
        let apart = ids.filter(|&id| row(&self.rows, id) != row(was, id));
        apart.map(|id| id as u32).collect()
    }

    fn without(&self, paths: &HashSet<&str>) -> Arc<dyn AnyTable> {
        let mut rows = self.rows.clone();
        for id in paths.iter().filter_map(|path| self.id_of(path)) {
            rows[id.index()] = None;
        }
        Arc::new(Table::<Row> {
            files: self.files.clone(),
            rows,
        })
    }

    fn with(&self, files: Arc<FileNames>, read: Vec<ReadRow>) -> Arc<dyn AnyTable> {
        let mut rows = self.rows.clone();
        rows.resize(files.len(), None);
        let mut table = Table::<Row> { files, rows };
        for ReadRow { path, row, .. } in read {
            let row = row.downcast::<Row>();
            table.keep(&path, row.expect("a file read as its own type"));
        }
        Arc::new(table)
    }
}

type Tables = HashMap<TypeId, Arc<dyn AnyTable>, NoOpHash>;
type Built = HashMap<TypeId, BuiltValue, NoOpHash>;
type Facts = HashMap<TypeId, Arc<dyn Any + Send + Sync>, NoOpHash>;

/// A value built into content.
#[derive(Clone)]
struct BuiltValue {
    value: Arc<dyn Any + Send + Sync>,
    /// What it is called and how its pieces are told, where it is built of rows.
    told: Option<(&'static str, PiecesOf)>,
}

type PiecesOf = fn(&(dyn Any + Send + Sync), &Content) -> ToldPieces;

impl BuiltValue {
    fn untold<T: Any + Send + Sync>(value: T) -> BuiltValue {
        BuiltValue {
            value: Arc::new(value),
            told: None,
        }
    }
}

struct Loaded {
    tables: Tables,
    built: Built,
    /// Every table's names, gathered once for every scope that resolves against this content.
    scope: OnceLock<Arc<ScopeTables>>,
    /// Those of the tables saves name.
    saved: OnceLock<Arc<ScopeTables>>,
    /// What each [`GameFact`] that was asked for tells of this content.
    facts: Mutex<Facts>,
}

/// Whoever holds content last may hold it on a frame, which freeing a whole game would hold up.
impl Drop for Loaded {
    fn drop(&mut self) {
        let held = (
            std::mem::take(&mut self.tables),
            std::mem::take(&mut self.built),
            std::mem::take(&mut self.facts),
        );
        work::drop_off_thread(held);
    }
}

/// Every table of one content folder plus what the loader built from them (areas, models, compiled
/// scripts).
#[derive(Resource, Clone)]
pub struct Content(Arc<Loaded>, Option<Arc<ContentRecord>>);

impl Content {
    /// Whether this is the very content `other` is, loaded once and shared.
    pub fn is(&self, other: &Content) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// This content, and what is asked of it from now on by whoever is handed it.
    pub fn recorded(&self) -> (Content, Arc<ContentRecord>) {
        let record = Arc::new(ContentRecord::default());
        (Content(self.0.clone(), Some(record.clone())), record)
    }

    pub(super) fn record(&self) -> Option<&Arc<ContentRecord>> {
        self.1.as_ref()
    }

    pub(super) fn note(&self, ask: impl FnOnce() -> ContentAsk) {
        if let Some(record) = &self.1 {
            record.note(ask());
        }
    }

    pub fn table<Row: ContentFile>(&self) -> &Table<Row> {
        self.note(|| ContentAsk::Table(TypeId::of::<Row>()));
        self.rows()
    }

    /// The table a row is asked of, noted as asked for that row alone.
    pub(super) fn table_for<Row: ContentFile>(&self, id: ContentId<Row>) -> &Table<Row> {
        self.note(|| ContentAsk::Row(TypeId::of::<Row>(), id.raw()));
        self.rows()
    }

    /// What `F` tells of the row of `id`, noted as asked for that alone.
    pub(super) fn fact_of<F: RowFact>(&self, id: ContentId<F::Row>) -> F {
        self.note(|| ContentAsk::Fact(FactAsk::of::<F>(Some(id.raw()))));
        F::of(self.rows().row(id))
    }

    /// What `F` tells of each row, for whoever needs no more of any.
    pub fn facts<F: RowFact>(&self) -> Vec<F> {
        self.note(|| ContentAsk::Fact(FactAsk::of::<F>(None)));
        self.facts_at(None)
    }

    /// What `F` tells of the game, noted as asked for that alone, whatever it goes over to tell it.
    pub fn fact<F: GameFact>(&self) -> F {
        self.note(|| ContentAsk::Fact(FactAsk::of_game::<F>()));
        F::clone(&self.game_fact())
    }

    /// What `F` tells of the game, noted by nobody.
    pub(super) fn game_fact<F: GameFact>(&self) -> Arc<F> {
        let facts = || self.0.facts.lock().unwrap_or_else(PoisonError::into_inner);
        let known = facts().get(&TypeId::of::<F>()).cloned();
        let fact = known.unwrap_or_else(|| {
            // Working one out may ask for another.
            let fact = Arc::new(F::of(&self.unrecorded()));
            facts().entry(TypeId::of::<F>()).or_insert(fact).clone()
        });
        fact.downcast().expect("a fact is kept under its own type")
    }

    /// This content, with nothing noted of what is asked of it.
    pub(super) fn unrecorded(&self) -> Content {
        Content(self.0.clone(), None)
    }

    /// What `F` tells of the row that has the id, or of each, noted by nobody.
    pub(super) fn facts_at<F: RowFact>(&self, id: Option<u32>) -> Vec<F> {
        let rows = self.rows::<F::Row>();
        match id {
            Some(id) => rows
                .get(ContentId::new(id))
                .map(F::of)
                .into_iter()
                .collect(),
            None => rows.rows().map(F::of).collect(),
        }
    }

    /// The table that tells what the file of `id` goes by, noted as asked for that alone.
    pub(super) fn table_naming<Row: ContentFile>(&self, id: ContentId<Row>) -> &Table<Row> {
        self.note(|| ContentAsk::Name(TypeId::of::<Row>(), id.raw()));
        self.rows()
    }

    fn rows<Row: ContentFile>(&self) -> &Table<Row> {
        self.0
            .tables
            .get(&TypeId::of::<Row>())
            .unwrap_or_else(|| panic!("table {} was never registered", Row::TABLE))
            .as_any()
            .downcast_ref()
            .expect("a table is stored under its row type")
    }

    pub fn ids<Row: ContentFile>(
        &self,
    ) -> impl ExactSizeIterator<Item = ContentId<Row>> + Clone + use<Row> {
        let ids: Vec<ContentId<Row>> = self.table::<Row>().ids().collect();
        ids.into_iter()
    }

    pub fn by_path<Row: ContentFile>(&self, path: &str) -> Option<ContentId<Row>> {
        self.table::<Row>().id_of(path)
    }

    /// This content with `value` built into it too, all else shared with it.
    pub(crate) fn with_built<T: Any + Send + Sync>(&self, value: T) -> Content {
        let mut built = self.0.built.clone();
        let was = built.get(&TypeId::of::<T>());
        let value = BuiltValue {
            told: was.and_then(|was| was.told),
            ..BuiltValue::untold(value)
        };
        built.insert(TypeId::of::<T>(), value);
        self.holding(built)
    }

    /// This content but for what was built into it as `T`, for whoever is kept in a `T` itself and
    /// keeps the content it was made of.
    pub fn without_built<T: Any + Send + Sync>(&self) -> Content {
        let mut built = self.0.built.clone();
        built.remove(&TypeId::of::<T>());
        self.holding(built)
    }

    fn holding(&self, built: Built) -> Content {
        let loaded = Loaded {
            tables: self.0.tables.clone(),
            built,
            scope: self.0.scope.clone(),
            saved: self.0.saved.clone(),
            facts: Mutex::default(),
        };
        Content(Arc::new(loaded), None)
    }

    /// This content holding `row` too, as that of a file at `path`, where it has none: every id
    /// stands for what it stood for.
    pub fn with_row<Row: ContentFile>(&self, path: &str, row: Row) -> (Content, ContentId<Row>) {
        let scope = ContentScope::of(self).followed_by(&[(path.to_owned(), Header::default())]);
        let row = ReadRow {
            path: path.to_owned(),
            row_type: TypeId::of::<Row>(),
            row: Arc::new(row),
        };
        let mut builder = ContentBuilder::upon(self);
        builder.replace_rows(&scope, vec![row]);
        let made = builder.build();
        let id = made.by_path(path).expect("a row just laid at its path");
        (made, id)
    }

    /// What was built into this content as `T`, if it was: a build that failed leaves none.
    pub fn try_built<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.note(|| ContentAsk::Built(TypeId::of::<T>()));
        self.at_hand()
    }

    /// [`Content::try_built`] for whoever notes itself what of it was asked for.
    pub(super) fn at_hand<T: Any + Send + Sync>(&self) -> Option<&T> {
        let built = self.0.built.get(&TypeId::of::<T>())?;
        built.value.downcast_ref()
    }

    /// Every type whose table here isn't the very one `was` has, and every file whose row isn't the
    /// very one it had there.
    pub(super) fn rows_otherwise(
        &self,
        was: &Content,
    ) -> (HashSet<&'static str>, HashSet<FileKey>) {
        let mut tables = HashSet::new();
        let mut files = HashSet::new();
        for (row_type, table) in &self.0.tables {
            let stood = was.0.tables.get(row_type);
            if stood.is_some_and(|stood| Arc::ptr_eq(stood, table)) {
                continue;
            }
            tables.insert(table.name());
            let apart = table.rows_apart(stood.map(|stood| &**stood)).into_iter();
            let there = apart.filter_map(|id| {
                let path = table.files().path(id)?;
                (table.raw_of(path) == Some(id)).then(|| (table.name(), path.to_owned()))
            });
            files.extend(there);
        }
        (tables, files)
    }

    /// The pieces of everything built of the rows of this content, by what it is called.
    pub(super) fn built_of_rows(&self) -> BTreeMap<&'static str, ToldPieces> {
        let built = self.0.built.values();
        let told = built.filter_map(|built| Some((built.told?, &built.value)));
        let scope = ContentScope::of(self);
        let pieces = |((name, told), value): ((&'static str, PiecesOf), &Arc<_>)| {
            let (pieces, _) = with_content(scope.clone(), || told(&**value, self));
            (name, pieces)
        };
        told.map(pieces).collect()
    }

    pub fn built<T: Any + Send + Sync>(&self) -> &T {
        self.try_built().unwrap_or_else(|| never_built::<T>())
    }

    /// What was built into this content as `T`, for whoever keeps it and nothing else of the content.
    pub fn shared_built<T: Any + Send + Sync>(&self) -> Arc<T> {
        self.note(|| ContentAsk::Built(TypeId::of::<T>()));
        let built = self.0.built.get(&TypeId::of::<T>());
        let shared = built.and_then(|built| built.value.clone().downcast().ok());
        shared.unwrap_or_else(|| never_built::<T>())
    }

    pub fn has_built<T: Any + Send + Sync>(&self) -> bool {
        self.note(|| ContentAsk::IsBuilt(TypeId::of::<T>()));
        self.0.built.contains_key(&TypeId::of::<T>())
    }

    /// The row of type `row_type` of the file at `path`, shared with this content: none where
    /// no table of that type holds one.
    pub fn read_row(&self, row_type: TypeId, path: &str) -> Option<Arc<dyn Any + Send + Sync>> {
        self.note(|| ContentAsk::Table(row_type));
        self.0.tables.get(&row_type)?.read_row(path)
    }

    pub(super) fn any_table(&self, row_type: TypeId) -> Option<&dyn AnyTable> {
        self.0.tables.get(&row_type).map(AsRef::as_ref)
    }

    pub(super) fn any_built(&self, built: TypeId) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(self.0.built.get(&built)?.value.clone())
    }

    /// The type of each value that is another in `was`, or was built into one of the two alone.
    pub(super) fn built_apart<'c>(&'c self, was: &'c Content) -> impl Iterator<Item = TypeId> + 'c {
        let value = |content: &Content, of: &TypeId| {
            let built = content.0.built.get(of)?;
            Some(Arc::as_ptr(&built.value).cast::<()>())
        };
        let built = self.0.built.keys().chain(was.0.built.keys());
        built
            .filter(move |of| value(self, of) != value(was, of))
            .copied()
    }

    pub fn table_named(&self, name: &str) -> Option<&dyn AnyTable> {
        let mut tables = self.0.tables.iter();
        let (&row_type, table) = tables.find(|(_, table)| table.name() == name)?;
        self.note(|| ContentAsk::Table(row_type));
        Some(table.as_ref())
    }

    pub(super) fn scope_tables(&self) -> Arc<ScopeTables> {
        self.0
            .scope
            .get_or_init(|| self.names_where(|_| true))
            .clone()
    }

    pub(super) fn saved_tables(&self) -> Arc<ScopeTables> {
        self.0
            .saved
            .get_or_init(|| self.names_where(AnyTable::saved))
            .clone()
    }

    fn names_where(&self, keep: impl Fn(&dyn AnyTable) -> bool) -> Arc<ScopeTables> {
        Arc::new(
            self.tables()
                .filter(|(_, table)| keep(*table))
                .map(|(row_type, table)| {
                    let named = ScopeTable {
                        name: table.name(),
                        shape: table.shape(),
                        files: table.files().clone(),
                    };
                    (row_type, named)
                })
                .collect(),
        )
    }

    pub(super) fn tables(&self) -> impl Iterator<Item = (TypeId, &dyn AnyTable)> {
        self.0
            .tables
            .iter()
            .map(|(id, table)| (*id, table.as_ref()))
    }
}

#[derive(Default)]
pub struct ContentBuilder {
    tables: Tables,
    built: Built,
}

impl ContentBuilder {
    /// Builds on all that `content` holds.
    pub(super) fn upon(content: &Content) -> ContentBuilder {
        ContentBuilder {
            tables: content.0.tables.clone(),
            built: content.0.built.clone(),
        }
    }

    /// Holds the files of `scope`: those the tables have, by the same ids, but for any that are gone,
    /// and any more after them, each of `rows` in place of the row its file had.
    pub(super) fn replace_rows(&mut self, scope: &ContentScope, rows: Vec<ReadRow>) {
        let mut by_type: HashMap<TypeId, Vec<ReadRow>> = HashMap::default();
        for row in rows {
            by_type.entry(row.row_type).or_default().push(row);
        }
        for (row_type, table) in &mut self.tables {
            let rows = by_type.remove(row_type).unwrap_or_default();
            let Some(files) = scope.files_of_type(*row_type) else {
                continue;
            };
            if !rows.is_empty() || !Arc::ptr_eq(files, table.files()) {
                *table = table.with(files.clone(), rows);
            }
        }
    }

    pub fn insert_table<Row: ContentFile>(&mut self, table: Table<Row>) -> &mut ContentBuilder {
        self.tables.insert(TypeId::of::<Row>(), Arc::new(table));
        self
    }

    pub fn built<T: Any + Send + Sync>(&mut self, value: T) {
        self.built
            .insert(TypeId::of::<T>(), BuiltValue::untold(value));
    }

    /// Has the content hold every table of `earlier` that holds all the one in its place does.
    pub(super) fn keep_tables(&mut self, earlier: &Content) {
        for (row_type, table) in &mut self.tables {
            let was = earlier.0.tables.get(row_type);
            let stands = |was: &&Arc<dyn AnyTable>| {
                Arc::ptr_eq(table.files(), was.files())
                    && table.rows_apart(Some(&***was)).is_empty()
            };
            if let Some(was) = was.filter(stands) {
                *table = was.clone();
            }
        }
    }

    /// Has the content hold the very `T` that `earlier` does, where it holds one.
    pub(super) fn keep_built<T: Any + Send + Sync>(&mut self, earlier: &Content) {
        let built = earlier.0.built.get(&TypeId::of::<T>()).cloned();
        self.built
            .extend(built.map(|built| (TypeId::of::<T>(), built)));
    }

    /// Builds `value`, which is built of the rows the content holds.
    pub(super) fn built_of_rows<T: BuiltOfRows>(&mut self, value: T) {
        let told: PiecesOf = |value, content| {
            let value = value.downcast_ref::<T>();
            ToldPieces {
                keeps_more: T::KEEPS_MORE,
                pieces: value.map_or_else(BTreeMap::new, |value| value.pieces(content)),
            }
        };
        let value = BuiltValue {
            value: Arc::new(value),
            told: Some((std::any::type_name::<T>(), told)),
        };
        self.built.insert(TypeId::of::<T>(), value);
    }

    /// Leaves out the row of every file of `files`, each by its type's name and its path.
    pub fn set_aside(&mut self, files: &HashSet<(&'static str, String)>) {
        for table in self.tables.values_mut() {
            let paths: HashSet<&str> = files
                .iter()
                .filter(|(name, _)| *name == table.name())
                .map(|(_, path)| path.as_str())
                .collect();
            if !paths.is_empty() {
                *table = table.without(&paths);
            }
        }
    }

    /// Leaves out what was built as `T`.
    pub fn set_aside_built<T: Any + Send + Sync>(&mut self) {
        self.built.remove(&TypeId::of::<T>());
    }

    /// Every row of every table, as `AnyTable::read_rows` gives them.
    pub fn read_rows(&self) -> Vec<ReadRow> {
        self.tables
            .values()
            .flat_map(|table| table.read_rows())
            .collect()
    }

    pub fn build(&self) -> Content {
        let loaded = Loaded {
            tables: self.tables.clone(),
            built: self.built.clone(),
            scope: OnceLock::new(),
            saved: OnceLock::new(),
            facts: Mutex::default(),
        };
        Content(Arc::new(loaded), None)
    }
}

fn never_built<T>() -> ! {
    panic!(
        "{} was never built into this content",
        std::any::type_name::<T>()
    )
}
