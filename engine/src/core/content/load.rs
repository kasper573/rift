use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Display;
use std::io;
use std::marker::PhantomData;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use imbl::ordmap::DiffItem;
use imbl::{OrdMap, OrdSet};
use rayon::prelude::*;
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::asset::AssetKind;
use super::based::{Laid, Layer, Lays};
use super::built::{BuiltOfRows, pieces_of};
use super::bundle::{Bundle, PartSpec, Parts, StoodRow};
use super::called::{NamedKind, PlacesOf, ThingNames};
use super::check::{RowCheck, RowError};
use super::files::{
    FileShape, FileType, Listing, RULES_FILE, SETTINGS, SETTINGS_FILE, bundle_of, default_file,
    default_named, fields_file, fields_text, keeps, name_of, part_file, table_of, with_fields,
    without_extension,
};
use super::id::{
    ContentId, ContentScope, Leaf, LeafKind, ScopeTable, enter_content, in_scope, nearest,
    with_content,
};
use super::identity::{BASED_ON, FileNames, Filed, Header, Heads, ID, apart, read_header};
use super::layers::{LayerFile, Layers, Placed, Under};
use super::locate::{IndexedValue, JsonIndex, escape, unescape};
use super::making::{
    self, MadeBefore, PatchedFolder, SpareDefault, StandingIn, each_named, naming_each,
};
use super::mark::SchemaMark;
use super::media::GltfInfos;
use super::named::{RowNames, RowsRead};
use super::needed::{Lack, default_heads, default_lacks, default_states};
use super::reader::FolderReader;
use super::report::{
    ContentProblem, ErrorPlace, INVALID_JSON, LoadError, LoadReport, SAME_IDENTITY, VERSION_RULE,
    Weight, article,
};
use super::rows::{
    ListedNames, ReadListed, ReadRules, WORD, Worded, listed_by, lists_rows, no_word,
    read_references, read_rules, row_pointer, rules_json, rules_shape, word_twice,
};
use super::rule_lists::RuleLists;
use super::seen::SeenFolder;
use super::stated_once::TWICE;
use super::table::{
    Content, ContentBuilder, ContentFile, ListedRow, NamedContent, ReadRow, RowList, Table,
};
use super::taken::{KeptRow, KeptRows, TakenIn, files_otherwise, of_a_list_reads_alike};
use super::text::{ThingRef, references_in};
use super::version::ContentVersion;
use crate::core::timeline;
use crate::core::work::OffFrame;

// The steps a load runs its hooks at, in order. From `Files` on, a step sees only the files that
// loaded whole along with every file they name, down to the last: a file that didn't, and every
// file naming it directly or through others, is set aside, its own problems reported already and
// what rests on it not judged until it loads. So a reference read from any row a step sees leads
// to a whole row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LoadStep {
    // Every row parsed and checked on its own, reading no other file.
    Rows,
    // Every file read and hashed.
    Files,
    // Rows that stand for others, such as templates, expanded.
    Expand,
    // What's put together from expanded rows.
    Assemble,
    // Checks across tables.
    Across,
    // Checks of the game's settings, once they parsed.
    Settings,
    // Checks of the game as a whole, such as whether anything reaches a file, only once no file
    // failed or was set aside: any of those might have been what reaches it.
    Whole,
    // Only once everything else loaded without an error.
    Compile,
}

/// The shortest a hook must run to be noted on the program's timeline.
const NOTED_HOOK: Duration = Duration::from_millis(1);

/// What a load runs at a step, or content that follows its files.
struct Hook {
    step: LoadStep,
    name: &'static str,
    does: HookDoes,
    run: RunHook,
}

type RunHook = Box<dyn Fn(&mut Loading, &OffFrame) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HookDoes {
    Judge,
    Build,
}

impl Hook {
    fn of<F: LoadHook<T>, T: 'static>(step: LoadStep, does: HookDoes, run: F) -> Hook {
        Hook {
            step,
            name: std::any::type_name::<F>(),
            does,
            run: Box::new(move |loading, off| run.run(loading, off)),
        }
    }
}

/// What a load runs at a step, by what it `Takes`: the load, and beside it, where what it works
/// out is too heavy for any frame, the [`OffFrame`] every load is given.
pub trait LoadHook<Takes>: Send + Sync + 'static {
    fn run(&self, loading: &mut Loading, off: &OffFrame);
}

impl<F: Fn(&mut Loading) + Send + Sync + 'static> LoadHook<fn(&mut Loading)> for F {
    fn run(&self, loading: &mut Loading, _: &OffFrame) {
        self(loading);
    }
}

impl<F> LoadHook<fn(&mut Loading, &OffFrame)> for F
where
    F: Fn(&mut Loading, &OffFrame) + Send + Sync + 'static,
{
    fn run(&self, loading: &mut Loading, off: &OffFrame) {
        self(loading, off);
    }
}

type WordsOtherwise = Box<dyn Fn(&Content, &Content) -> Vec<FileKey> + Send + Sync>;

/// Whether something reads otherwise in the content beside than it did in the other.
type ReadsOtherwise = Box<dyn Fn(&Content, &Content) -> bool + Send + Sync>;

pub type FolderWriter = Box<dyn Fn(&Content, &mut FileWriter) -> io::Result<()> + Send + Sync>;

#[derive(Default)]
pub struct ContentRegistry {
    rows: Vec<Box<dyn TableLoader>>,
    /// Each hook with the step it runs at and the name of its type, which tells whose it is.
    hooks: Vec<Hook>,
    /// Those that run as content follows its files, in place of every hook of a load, in the order
    /// of their steps.
    followers: Vec<Hook>,
    /// What the rows of a type rest on beside what they name, by the type's name.
    resting: Vec<(&'static str, ReadsOtherwise)>,
    /// The words of each kind of which the rows and settings of two contents tell otherwise.
    words: Vec<WordsOtherwise>,
    settings: Option<Box<dyn SettingsLoader>>,
    writers: Vec<FolderWriter>,
    named: Vec<(&'static str, &'static str, ShownNamesOf)>,
    /// How a text names the things of each type players read the name of.
    read: Arc<HashMap<&'static str, NamedKind>>,
    json_parts: Vec<JsonPart>,
    // Working out every shape takes a while, and a registry is read far more often than it
    // changes.
    shapes: OnceLock<ContentShapes>,
    version: OnceLock<ContentVersion>,
}

/// The shape of every table and of the game's settings, for tools that edit content.
#[derive(Clone, Serialize)]
pub struct ContentShapes {
    pub tables: Vec<TableShape>,
    pub settings: Option<serde_json::Value>,
    /// The shape of the file listing every row of the types too small for files of their own.
    pub rules: serde_json::Value,
}

#[derive(Clone, Serialize)]
pub struct TableShape {
    pub table: String,
    /// Whether each file is a bundle of its config and parts.
    pub bundle: bool,
    /// Whether the type has no files: each is a row of its list in the game's rules.
    pub listed: bool,
    /// The parts a bundle keeps beside its config, each as its name in the bundle.
    pub parts: Vec<String>,
    pub shape: serde_json::Value,
    /// The shape of each part a bundle holds as JSON, by its name in the bundle.
    pub part_shapes: BTreeMap<String, serde_json::Value>,
    /// Whether a file of the type may be based on another.
    pub based: bool,
    /// The path of the type's default file, where it has one.
    pub default: Option<String>,
}

impl TableShape {
    /// The shape of the fields that are the type's own: all but those of the header the loader
    /// reads in every file.
    pub fn own_shape(&self) -> serde_json::Value {
        match Schema::try_from(self.shape.clone()) {
            Ok(shape) => {
                let heads = [SchemaMark::Identity, SchemaMark::Base, SchemaMark::Word];
                without(shape, &heads).to_value()
            }
            Err(_) => self.shape.clone(),
        }
    }
}

/// `shape` without the properties that carry any of `marks`.
fn without(mut shape: Schema, marks: &[SchemaMark]) -> Schema {
    let properties = shape
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut);
    if let Some(properties) = properties {
        properties.retain(|_, property| !marks.iter().any(|mark| mark.is_on(property)));
    }
    shape
}

/// `shape` told of as `other` is.
fn described_as(mut shape: Schema, other: &Schema) -> Schema {
    if let Some(about) = other.get("description") {
        shape.insert("description".to_owned(), about.clone());
    }
    shape
}

/// `shape` whose base is picked among the files of `table`.
fn based_on_its_kind(mut shape: Schema, table: &str) -> Schema {
    let properties = shape
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut);
    for property in properties.into_iter().flat_map(|all| all.values_mut()) {
        if SchemaMark::Base.is_on(property) {
            SchemaMark::Table.put(property, table);
        }
    }
    shape
}

/// Every loaded file of one type by its path and the name a player reads it by.
type ShownNamesOf = fn(&Content) -> Vec<(String, String)>;

/// A JSON part of a type's bundles that names content, read the way the bundle's type reads it, so
/// its references are found where the editor looks for them.
pub struct JsonPart {
    pub table: &'static str,
    pub name: &'static str,
    /// Reads `value`, the part of the bundle at the given path, in the scope it is called in, as
    /// the bundle the files of `reader` hold reads it.
    pub read: fn(&FolderReader, &str, &serde_json::Value) -> Result<(), ParseError>,
}

impl ContentRegistry {
    pub fn file<Row: ContentFile>(&mut self) -> &mut ContentRegistry {
        assert_eq!(
            Row::SHAPE,
            FileShape::Json,
            "{} is a bundle type",
            Row::TABLE
        );
        self.version.take();
        keeps(Row::TABLE, Row::SHAPE);
        self.rows.push(Box::new(RowLoader::<Row> {
            parts: None,
            rows: None,
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self
    }

    /// A type each file of which keeps a list of the rows of another, and that other type.
    pub fn list<List: RowList>(&mut self) -> &mut ContentRegistry {
        let table = List::Row::TABLE;
        assert!(
            List::SHAPE == FileShape::Json && List::Row::SHAPE == FileShape::RowOf(List::TABLE),
            "{table} isn't listed by the files of {}",
            List::TABLE
        );
        self.version.take();
        keeps(List::TABLE, List::SHAPE);
        keeps(table, List::Row::SHAPE);
        self.rows.push(Box::new(RowLoader::<List> {
            parts: None,
            rows: Some(|list| {
                let rows = list.rows().iter();
                rows.map(|row| (row.word().to_owned(), Box::new(row.clone()) as ParsedRow))
                    .collect()
            }),
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self.rows.push(Box::new(RowLoader::<List::Row> {
            parts: None,
            rows: None,
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self
    }

    /// A type whose files are the rows of the list named as its table in the game's rules.
    pub fn row<Row: ContentFile>(&mut self) -> &mut ContentRegistry {
        assert_eq!(
            Row::SHAPE,
            FileShape::Row,
            "{} isn't listed in the rules",
            Row::TABLE
        );
        self.version.take();
        keeps(Row::TABLE, Row::SHAPE);
        self.rows.push(Box::new(RowLoader::<Row> {
            parts: None,
            rows: None,
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self
    }

    /// A type whose things are more than their fields: a folder of parts, a media file or code.
    pub fn bundle<Row: Bundle>(&mut self) -> &mut ContentRegistry {
        assert!(
            Row::SHAPE == FileShape::Bundle || Row::SHAPE.leaves_extension_out(),
            "{} isn't a bundle type",
            Row::TABLE
        );
        self.version.take();
        keeps(Row::TABLE, Row::SHAPE);
        self.rows.push(Box::new(RowLoader::<Row> {
            parts: Some(BundleParts {
                specs: Row::PARTS,
                written: Row::WRITTEN,
                streamed: Row::STREAMED,
                read: Row::read_parts,
                write: Row::write_parts,
                shapes: Row::part_shapes,
                code: Row::code,
            }),
            rows: None,
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self
    }

    /// Marks the files of `Row` as carrying a name, the one `NamedContent` shows.
    pub fn named<Row: NamedContent>(&mut self) -> &mut ContentRegistry {
        self.named.push((Row::TABLE, Row::NAME, |content| {
            content
                .table::<Row>()
                .iter()
                .map(|(id, row)| (id.path(content).to_owned(), row.shown_name().to_owned()))
                .collect()
        }));
        if Row::READ {
            let kind = NamedKind {
                holder: "",
                field: Row::NAME,
                places: None,
            };
            Arc::make_mut(&mut self.read).insert(Row::TABLE, kind);
        }
        self
    }

    /// Has a text name the places in the things of `Row` too, which `held` lists.
    pub fn places<Row: NamedContent>(&mut self, held: PlacesOf) -> &mut ContentRegistry {
        let kinds = Arc::make_mut(&mut self.read);
        let kind = kinds.get_mut(Row::TABLE);
        kind.expect("a type whose name players read").places = Some(held);
        self
    }

    /// Has a text name the things of `Row`, for a type that keeps the name players read of one, and
    /// the forms of it, not among its own fields but at `holder`.
    pub fn called_at<Row: ContentFile>(&mut self, holder: &'static str) -> &mut ContentRegistry {
        let kind = NamedKind {
            holder,
            field: "name",
            places: None,
        };
        Arc::make_mut(&mut self.read).insert(Row::TABLE, kind);
        self
    }

    /// `row`, the fields of a file of `table` as JSON, without the header the loader reads in every
    /// file.
    pub fn own_fields(&self, table: &str, row: serde_json::Value) -> serde_json::Value {
        let heads = self.loader_named(table).map(Laying::heads);
        match heads.map(|heads| apart(row.clone(), heads)) {
            Some(Ok(filed)) => filed.own,
            _ => row,
        }
    }

    /// The field files of `table` hold the name they show in.
    pub fn name_field(&self, table: &str) -> Option<&'static str> {
        let (_, name, _) = self.named.iter().find(|(named, ..)| *named == table)?;
        Some(name)
    }

    /// The name `row`, a file of `table` as JSON, shows among the things `scope` knows, when its
    /// type carries one and it has it.
    pub fn shown_name(
        &self,
        scope: &ContentScope,
        table: &str,
        row: &serde_json::Value,
    ) -> Option<String> {
        let name = row.get(self.name_field(table)?)?;
        name.as_str().map(|name| scope.read_text(name))
    }

    /// What the content file at `path` of `table` is called, from its fields as JSON: the name it
    /// shows, or that of its file.
    pub(super) fn called(
        &self,
        scope: &ContentScope,
        table: &str,
        path: &str,
        row: &serde_json::Value,
    ) -> String {
        self.shown_name(scope, table, row)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| name_of(path).to_owned())
    }

    /// Every file of `table` in `content` by its path and the name it shows, when its type
    /// carries one.
    pub fn shown_names(&self, content: &Content, table: &str) -> Option<Vec<(String, String)>> {
        let (.., names) = self.named.iter().find(|(named, ..)| *named == table)?;
        Some(names(content))
    }

    pub fn json_part(&mut self, part: JsonPart) -> &mut ContentRegistry {
        self.json_parts.push(part);
        self
    }

    pub fn settings<G: SettingsFile>(&mut self) -> &mut ContentRegistry {
        self.version.take();
        self.settings = Some(Box::new(SettingsOf::<G> {
            lays: OnceLock::new(),
            marker: PhantomData,
        }));
        self
    }

    /// Has `judge` hold every folder that loads to its rules at `step`: it says what is wrong and
    /// builds nothing.
    pub fn judges<F: LoadHook<T>, T: 'static>(
        &mut self,
        step: LoadStep,
        judge: F,
    ) -> &mut ContentRegistry {
        self.hooks.push(Hook::of(step, HookDoes::Judge, judge));
        self
    }

    /// Has `build` build what the content's rows come to at `step`, as a folder loads and again as
    /// content follows its files ([`FolderReader::following`]), where [`Loading::any_differ`] and
    /// [`Loading::rows`] tell which rows it has to be built of again.
    pub fn builds<F: LoadHook<T> + Clone, T: 'static>(
        &mut self,
        step: LoadStep,
        build: F,
    ) -> &mut ContentRegistry {
        self.builds_apart(step, build.clone(), build)
    }

    /// [`ContentRegistry::builds`], where a load, which judges what it builds of, goes about it
    /// otherwise than content that `follows` its files.
    pub fn builds_apart<L, F, T: 'static, U: 'static>(
        &mut self,
        step: LoadStep,
        loads: L,
        follows: F,
    ) -> &mut ContentRegistry
    where
        L: LoadHook<T>,
        F: LoadHook<U>,
    {
        self.hooks.push(Hook::of(step, HookDoes::Build, loads));
        let after = self.followers.partition_point(|hook| hook.step <= step);
        let follower = Hook::of(step, HookDoes::Build, follows);
        self.followers.insert(after, follower);
        self
    }

    /// Has what is built of every row of the type `Row` rest on what `read` reads of the content's
    /// rows and settings too, which the rows don't name: where that is otherwise, content that
    /// follows its files builds of all of them again.
    pub fn rests_on<Row: ContentFile, T: PartialEq + 'static>(
        &mut self,
        read: fn(&Content) -> T,
    ) -> &mut ContentRegistry {
        let otherwise = move |was: &Content, now: &Content| read(was) != read(now);
        self.resting.push((Row::TABLE, Box::new(otherwise)));
        self
    }

    /// Has what is built of every row that reads a word of `kind`, as [`read_word`] has it, rest on
    /// what `told` tells of that word, which it reads of the content's rows and settings.
    ///
    /// [`read_word`]: super::read_word
    pub fn words<T: PartialEq + 'static>(
        &mut self,
        kind: &'static str,
        told: fn(&Content) -> BTreeMap<String, T>,
    ) -> &mut ContentRegistry {
        self.words.push(Box::new(move |was, now| {
            let (was, now) = (told(was), told(now));
            let words: BTreeSet<&String> = was.keys().chain(now.keys()).collect();
            let otherwise = words
                .into_iter()
                .filter(|word| was.get(*word) != now.get(*word));
            otherwise.map(|word| (kind, word.clone())).collect()
        }));
        self
    }

    pub fn writer(
        &mut self,
        writer: impl Fn(&Content, &mut FileWriter) -> io::Result<()> + Send + Sync + 'static,
    ) -> &mut ContentRegistry {
        self.writers.push(Box::new(writer));
        self
    }

    /// The table of every type kept as a bundle.
    pub fn bundle_tables(&self) -> Vec<&'static str> {
        super::files::bundle_tables(&self.file_types())
    }

    /// The bundle `file` sits in, and its path inside the bundle, when it is a part of one.
    pub fn bundle_of<'f>(&self, file: &'f str) -> Option<(&'f str, &'f str)> {
        bundle_of(file, &self.bundle_tables())
    }

    /// Whether `file` is a part its bundle's type reads only as play comes to it.
    pub fn is_streamed(&self, file: &str) -> bool {
        let Some((bundle, part)) = self.bundle_of(file) else {
            return false;
        };
        table_of(bundle)
            .and_then(|table| self.loader_named(table))
            .is_some_and(|loader| {
                loader
                    .streamed_parts()
                    .iter()
                    .any(|spec| spec.matches(part))
            })
    }

    pub fn table_names(&self) -> Vec<&'static str> {
        self.rows.iter().map(|row| row.name()).collect()
    }

    /// Every type the folder may hold, as the walk of a folder sorts its files.
    pub fn file_types(&self) -> Vec<FileType> {
        self.rows
            .iter()
            .map(|row| FileType {
                table: row.name(),
                shape: row.shape(),
                parts: row.parts(),
                defaulted: row.defaulted(),
            })
            .collect()
    }

    /// Whether `file` is one the writer writes: the JSON of settings and content, the CSV of
    /// grids, or a bundle part its type writes back. Every other file is kept as it is.
    pub fn writes(&self, file: &str) -> bool {
        if file.ends_with(".json") || file.ends_with(".csv") {
            return true;
        }
        let Some((bundle, part)) = self.bundle_of(file) else {
            return false;
        };
        if fields_file(bundle) == file {
            return true;
        }
        let Some(table) = table_of(bundle) else {
            return false;
        };
        self.rows
            .iter()
            .filter(|row| row.name() == table)
            .flat_map(|row| row.written_parts())
            .any(|spec| spec.matches(part))
    }

    /// What one thing of `table` is called, as `ContentFile::ONE` declares.
    pub fn one_of<'t>(&self, table: &'t str) -> &'t str {
        match self.loader_named(table) {
            Some(loader) => loader.one(),
            None => table,
        }
    }

    pub fn shape_of(&self, table: &str) -> Option<FileShape> {
        self.rows
            .iter()
            .find(|row| row.name() == table)
            .map(|row| row.shape())
    }

    /// The types whose files keep lists of the rows of another.
    fn list_tables(&self) -> HashSet<&'static str> {
        let shapes = self.rows.iter().map(|loader| loader.shape());
        let lists = shapes.filter_map(|shape| match shape {
            FileShape::RowOf(lists) => Some(lists),
            _ => None,
        });
        lists.collect()
    }

    /// Whether every file of the type is in use by being there, as
    /// `ContentFile::PICKED_FROM_TABLE` declares.
    pub fn picked_from_table(&self, table: &str) -> bool {
        self.rows
            .iter()
            .any(|row| row.name() == table && row.picked_from_table())
    }

    /// Whether saves name files of the type, as `ContentFile::SAVED` declares.
    pub fn saved(&self, table: &str) -> bool {
        self.loader_named(table).is_some_and(TableLoader::saved)
    }

    /// Whether the order of the type's rows means something, as `ContentFile::ORDERED` declares.
    pub fn ordered(&self, table: &str) -> bool {
        self.loader_named(table).is_some_and(TableLoader::ordered)
    }

    /// Whether a file of the type may be based on another, as `ContentFile::BASED` declares.
    pub fn based(&self, table: &str) -> bool {
        self.loader_named(table)
            .is_some_and(|loader| loader.heads().based_on)
    }

    /// Every type that has a default file, the game's settings among them.
    pub fn defaulted(&self) -> Vec<&'static str> {
        let settings = self.settings.iter().map(|_| SETTINGS);
        self.rows
            .iter()
            .filter(|row| row.defaulted())
            .map(|row| row.name())
            .chain(settings)
            .collect()
    }

    /// The type whose default file is at `path`.
    pub fn default_of(&self, path: &str) -> Option<&'static str> {
        let named = default_named(path)?;
        let defaulted = self.rows.iter().filter(|row| row.defaulted());
        let tables = defaulted.map(|row| row.name()).chain([SETTINGS]);
        tables.into_iter().find(|table| *table == named)
    }

    /// The path of what a load reads whole or not at all where the thing `file` is: its own, or the
    /// rules' for a row of theirs. None for a row of a list that is a file of its own, which that
    /// file's path tells of.
    pub(super) fn thing_of<'f>(&self, (table, path): &'f FileKey) -> Option<&'f str> {
        match self.shape_of(table) {
            Some(FileShape::Row) => Some(RULES_FILE),
            Some(FileShape::RowOf(_)) => None,
            _ => Some(path),
        }
    }

    /// How the fields of a type's files are laid over one another, those of the game's settings
    /// among them.
    pub fn lays(&self, table: &str) -> Option<&Lays> {
        self.laying(table).map(Laying::lays)
    }

    /// Every object a file of a type laid over others holds whose type doesn't say how it is laid,
    /// as its place and its type's name.
    pub fn lays_unsaid(&self) -> Vec<String> {
        let rows = self.rows.iter().map(|row| row.as_ref() as &dyn Laying);
        let settings = self.settings.iter().map(|row| row.as_ref() as &dyn Laying);
        rows.chain(settings)
            .filter(|laying| laying.laid())
            .flat_map(|laying| {
                let unsaid = &laying.lays().unsaid;
                unsaid
                    .iter()
                    .map(|(at, name)| format!("{} {at}: {name}", laying.name()))
            })
            .collect()
    }

    pub(super) fn laying(&self, table: &str) -> Option<&dyn Laying> {
        if table == SETTINGS {
            return self
                .settings
                .as_deref()
                .map(|settings| settings as &dyn Laying);
        }
        self.loader_named(table).map(|loader| loader as &dyn Laying)
    }

    pub fn version(&self) -> ContentVersion {
        self.version
            .get_or_init(|| super::version::compute(self))
            .clone()
    }

    /// The shape of every table and of the game's settings, as JSON Schema 2020-12 with every
    /// subschema written out where it is used.
    pub fn shapes(&self) -> &ContentShapes {
        self.shapes
            .get_or_init(|| self.shapes_in(&shape_settings()))
    }

    pub(super) fn shapes_in(&self, settings: &SchemaSettings) -> ContentShapes {
        let tables = self
            .rows
            .iter()
            .map(|row| TableShape {
                table: row.name().to_owned(),
                bundle: row.shape() == FileShape::Bundle,
                listed: row.shape().is_row(),
                parts: row.parts().iter().map(PartSpec::describe).collect(),
                shape: row.schema(settings),
                part_shapes: row.part_shapes(settings),
                based: row.heads().based_on,
                default: row.defaulted().then(|| default_file(row.name())),
            })
            .collect();
        ContentShapes {
            tables,
            settings: self.settings.as_ref().map(|loader| loader.shape(settings)),
            rules: rules_shape(self, settings).to_value(),
        }
    }

    /// Whether `file` is one the registry reads references from: the game's settings or its rules, a
    /// default file, a content file's fields, or a part of a bundle that names content.
    pub fn names_content(&self, file: &str) -> bool {
        file == SETTINGS_FILE
            || file == RULES_FILE
            || self.default_of(file).is_some()
            || self.loader_of_fields(file).is_some()
            || self.json_part_of(file).is_some()
    }

    /// Whether the bundles of the type named `table` have a part that names content.
    pub(super) fn names_in_parts(&self, table: &str) -> bool {
        self.json_parts.iter().any(|part| part.table == table)
    }

    fn json_part_of<'f>(&self, file: &'f str) -> Option<(&JsonPart, &'f str)> {
        let (bundle, part) = self.bundle_of(file)?;
        let table = table_of(bundle)?;
        self.json_parts
            .iter()
            .find(|json| json.table == table && json.name == part)
            .map(|json| (json, bundle))
    }

    /// The path of the content file whose fields `file` holds: itself, or the bundle it is the
    /// config of.
    pub fn row_of_fields<'f>(&self, file: &'f str) -> Option<&'f str> {
        match self.bundle_of(file) {
            Some((bundle, _)) => (fields_file(bundle) == file).then_some(bundle),
            None => file.ends_with(".json").then_some(file),
        }
    }

    /// The loader of the type whose fields `file` holds: a content file, or a bundle's config.
    fn loader_of_fields(&self, file: &str) -> Option<&dyn TableLoader> {
        let table = table_of(self.row_of_fields(file)?)?;
        self.rows
            .iter()
            .find(|row| row.name() == table)
            .map(Box::as_ref)
    }

    /// Every reference `text`, the file at `file` among the files of `reader`, states, and where.
    pub fn references(&self, reader: &FolderReader, file: &str, text: &str) -> Vec<Reference> {
        let unread = reader.scope().paths_only();
        let whole: Option<ReadsWhole<'_>> = if file == RULES_FILE {
            Some(Box::new(|value| read_references(self, value)))
        } else {
            self.json_part_of(file).map(|(part, bundle)| {
                let parse = move |value: &serde_json::Value| -> ParseResult {
                    (part.read)(reader, bundle, value)?;
                    Ok(Box::new(()))
                };
                Box::new(parse) as Box<dyn Fn(&serde_json::Value) -> ParseResult + '_>
            })
        };
        if let Some(parse) = whole {
            let mut index = None;
            let parsed = rayon::in_place_scope(|scope| {
                scope.spawn(|_| index = Some(JsonIndex::indexed(text)));
                let value = parse_json::<serde_json::Value>(text).ok()?;
                let (_, read) = with_content(unread.clone(), || parse(&value));
                Some((value, read))
            });
            let (Some((value, scope)), Some(index)) = (parsed, index) else {
                return Vec::new();
            };
            let probe =
                |pointers: &[&str]| reads_references(&unread, &value, pointers, parse.as_ref());
            let written = || index.strings().iter().map(|string| ((), string)).collect();
            let keys = || index.keys().map(|key| ((), key)).collect();
            return placed(scope.leaves(), written, keys, |_| true, probe)
                .into_iter()
                .filter_map(|(leaf, found)| Some(Reference::of(leaf, found?.1)))
                .collect();
        }
        let Some((layers, pieces, laying)) = self.laid_text(reader, file, text) else {
            return Vec::new();
        };
        let mut references = Vec::new();
        if let Some(base) = &layers.own.header.based_on {
            let stated = layers.own.index.iter().flat_map(|index| index.strings());
            let stated = stated.filter(|string| string.pointer == BASE_POINTER);
            references.extend(stated.map(|string| Reference {
                kind: LeafKind::Row(laying.name()),
                value: base.clone(),
                pointer: string.pointer.clone(),
                key: string.key,
                in_text: None,
                line: string.line,
                column: string.column,
            }));
        }
        read_pieces(
            &layers,
            &pieces,
            &unread,
            &|value| laying.parse_own(value),
            |leaf, found| {
                if let (_, Some((Layer::Own, string))) = (leaf, found) {
                    references.push(Reference::of(leaf, string));
                }
            },
        );
        references
    }

    /// `text`, a file of fields among the files of `reader`, laid over what it is laid over there,
    /// in the pieces it can be typed in.
    fn laid_text<'r>(
        &'r self,
        reader: &FolderReader,
        file: &str,
        text: &str,
    ) -> Option<(Layers, Vec<WithoutLines>, &'r dyn Laying)> {
        if let Some(table) = self.default_of(file) {
            let laying = self.laying(table)?;
            let own = LayerFile::of_text(file, text, Heads::default());
            let layers = Layers::of(laying, None, None, Arc::new(own));
            let pieces = pieces(&layers.value, laying, &default_lines(laying, &layers.value));
            return Some((layers, pieces, laying));
        }
        let (layers, laying) = if file == SETTINGS_FILE {
            let laying = self.laying(SETTINGS)?;
            let own = LayerFile::of_text(file, text, laying.heads());
            let default = reader.default_layer(laying);
            (Layers::of(laying, default, None, Arc::new(own)), laying)
        } else {
            let loader = self.loader_of_fields(file)?;
            let own = Arc::new(LayerFile::of_text(file, text, loader.heads()));
            let laid = reader.layers(loader, self.row_of_fields(file)?, own.clone());
            // One based on nothing the folder holds still names what its own file does.
            let layers =
                laid.unwrap_or_else(|| Layers::of(loader, reader.default_layer(loader), None, own));
            (layers, loader as &dyn Laying)
        };
        let lines = layers.lacks_in_lines(laying);
        let whole = lines.is_empty() && !layers.lacks(laying).1;
        let pieces = if whole {
            vec![WithoutLines::whole(layers.value.clone())]
        } else {
            pieces(&layers.value, laying, &lines)
        };
        Some((layers, pieces, laying))
    }

    pub(super) fn settings_loader(&self) -> Option<&dyn SettingsLoader> {
        self.settings.as_deref()
    }

    pub(super) fn loader_named(&self, table: &str) -> Option<&dyn TableLoader> {
        self.rows
            .iter()
            .find(|loader| loader.name() == table)
            .map(Box::as_ref)
    }

    pub(super) fn loader_of<Row: ContentFile>(&self) -> Option<&dyn TableLoader> {
        self.rows
            .iter()
            .find(|loader| loader.row_type() == TypeId::of::<Row>())
            .map(Box::as_ref)
    }

    /// The files of the rows `read_again`, and of every row that rests on something else that reads
    /// otherwise in `now` than it did in `was`, with every word of which `now` tells otherwise.
    fn resting_too(
        &self,
        (was, now): (&Content, &Content),
        mut read_again: HashSet<FileKey>,
    ) -> HashSet<FileKey> {
        let resting = self.resting.iter();
        for (table, _) in resting.filter(|(_, otherwise)| otherwise(was, now)) {
            let files = now.table_named(table).map(|files| files.paths());
            let files = files.into_iter().flatten();
            read_again.extend(files.map(|path| (*table, path.clone())));
        }
        for otherwise in &self.words {
            read_again.extend(otherwise(was, now));
        }
        read_again
    }

    pub(super) fn row_loaders(&self) -> &[Box<dyn TableLoader>] {
        &self.rows
    }

    pub(super) fn folder_writers(&self) -> &[FolderWriter] {
        &self.writers
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub kind: LeafKind,
    pub value: String,
    pub pointer: String,
    pub key: bool,
    /// For one a text holds among its words, how it is written there.
    pub in_text: Option<ThingRef>,
    pub line: usize,
    pub column: usize,
}

impl Reference {
    fn of(leaf: &Leaf, found: &IndexedValue) -> Reference {
        Reference {
            kind: leaf.kind,
            value: leaf.value.clone(),
            pointer: found.pointer.clone(),
            key: found.key,
            in_text: leaf.in_text.as_ref().map(|in_text| in_text.thing.clone()),
            line: found.line,
            column: found.column,
        }
    }
}

pub trait ContentFolder: Send + Sync {
    fn name(&self) -> String;
    fn entries(&self, dir: &str) -> Vec<FolderEntry>;
    fn read(&self, file: &str) -> io::Result<Vec<u8>>;

    /// The game's rules held by row: a folder that keeps them so shares the rows of all it is a
    /// change of.
    fn rules(&self) -> Arc<RuleLists> {
        Arc::new(RuleLists::read(self.read(RULES_FILE)))
    }

    /// The hash of `file` when the folder holds it as this build's loader already checked it
    /// elsewhere, in a folder that loaded whole, so a load takes its hash and its media as they
    /// are rather than working them out again, and leaves out the thorough checks that rest only
    /// on files vouched for.
    fn checked(&self, _file: &str) -> Option<FileHash> {
        None
    }

    /// The hash of `file`, where the folder has it at hand for the file as it stands. It says nothing
    /// of whether the file is sound.
    fn hash_at_hand(&self, file: &str) -> Option<FileHash> {
        self.checked(file)
    }

    /// The files the folder holds other bytes for than those they are kept with, standing in for what
    /// they lack.
    fn stood_in(&self) -> Vec<String> {
        Vec::new()
    }

    /// Every file that came, went or changed since the folder loaded whole as this build's loader
    /// checked it, which vouches for all it held but these. None where only asking the folder of
    /// each file tells.
    fn changed_since_checked(&self) -> Option<Vec<String>> {
        None
    }

    /// Notes that this build's loader checked each of `files`, of the hash beside it, in this
    /// folder as it loaded whole: a folder that keeps such notes vouches for each file until it
    /// changes.
    fn vouch_for(&self, _files: &[(String, FileHash)]) {}

    /// Whether the folder vouches for the bundle at `bundle` holding the parts `parts` hashes
    /// the names of, as it held them in a folder that loaded whole: a part that came or went
    /// changes what the bundle's row holds, though the folder vouches for every part left.
    fn checked_parts(&self, _bundle: &str, _parts: &FileHash) -> bool {
        false
    }

    /// Notes that this build's loader checked each bundle of `bundles` holding the parts hashed
    /// beside it, in this folder as it loaded whole.
    fn vouch_for_parts(&self, _bundles: &BundlePartLists) {}

    /// What tells the paths the folder holds from every other set of paths, whatever the files
    /// hold: the same for two folders only where they hold the same paths. None where the folder
    /// can't tell without listing them.
    fn paths_version(&self) -> Option<u64> {
        None
    }

    /// What tells this version of `file` from every other without reading it: its hash where the
    /// folder knows it, else its size and the time it last changed. None where there is no such
    /// file.
    fn version(&self, file: &str) -> Option<FileVersion>;

    /// Whether there is such a file: what a folder that has to work out a file's version answers
    /// without it.
    fn holds(&self, file: &str) -> bool {
        self.version(file).is_some()
    }

    /// Whether the version of `file` tells it apart only while what the program holds in memory
    /// stays as it is, so nothing worked out from it is kept for another program to read.
    fn held_in_memory(&self, _file: &str) -> bool {
        false
    }
}

/// What tells one version of a file from every other, as its folder tells it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileVersion(pub String);

impl FileVersion {
    /// The version of a file on disk, by its size and the time it last changed.
    pub fn on_disk(metadata: &std::fs::Metadata) -> FileVersion {
        let changed = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        FileVersion(format!("{}@{changed}", metadata.len()))
    }

    /// The version of a file by the hash of its bytes.
    pub fn of_bytes(bytes: &[u8]) -> FileVersion {
        FileVersion(FileHash::of(bytes).hash)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub dir: bool,
}

pub struct FilesystemFolder(pub PathBuf);

impl ContentFolder for FilesystemFolder {
    fn name(&self) -> String {
        self.0.display().to_string()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        let Ok(read) = std::fs::read_dir(self.0.join(dir)) else {
            return Vec::new();
        };
        read.filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_owned();
                let kind = entry.file_type().ok()?;
                let dir = if kind.is_symlink() {
                    std::fs::metadata(entry.path()).ok()?.is_dir()
                } else {
                    kind.is_dir()
                };
                Some(FolderEntry { name, dir })
            })
            .collect()
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.0.join(file))
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        let metadata = std::fs::metadata(self.0.join(file)).ok()?;
        metadata.is_file().then(|| FileVersion::on_disk(&metadata))
    }

    /// Vouched for where the program's derived store notes this build checked the file as it is
    /// on disk now, or holding what it holds now, however often it was written since.
    fn checked(&self, file: &str) -> Option<FileHash> {
        let store = crate::core::derived::store()?;
        let version = self.version(file)?;
        let noted = store
            .read(&self.vouched_key(file, &version))
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        if noted.is_some() {
            return noted;
        }
        let hash = FileHash::of(&self.read(file).ok()?);
        let held = store.read(&self.held_key(file, &hash))?;
        store.write(&self.vouched_key(file, &version), &held);
        Some(hash)
    }

    fn vouch_for(&self, files: &[(String, FileHash)]) {
        let Some(store) = crate::core::derived::store() else {
            return;
        };
        for (file, hash) in files {
            if let (Some(version), Ok(bytes)) = (self.version(file), serde_json::to_vec(hash)) {
                store.write(&self.vouched_key(file, &version), &bytes);
                store.write(&self.held_key(file, hash), &bytes);
            }
        }
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        crate::core::derived::store()
            .is_some_and(|store| store.read(&self.parts_key(bundle, parts)).is_some())
    }

    fn vouch_for_parts(&self, bundles: &BundlePartLists) {
        let Some(store) = crate::core::derived::store() else {
            return;
        };
        for (bundle, parts) in &bundles.0 {
            store.write(&self.parts_key(bundle, parts), parts.hash.as_bytes());
        }
    }
}

impl FilesystemFolder {
    /// What names the note that this build checked `file`, as it is at `version`.
    fn vouched_key(&self, file: &str, version: &FileVersion) -> crate::core::derived::DerivedKey {
        crate::core::derived::DerivedKey::of(
            "checked file",
            [
                super::version::build().as_bytes(),
                self.0.as_os_str().as_encoded_bytes(),
                file.as_bytes(),
                version.0.as_bytes(),
            ],
        )
    }

    /// What names the note that this build checked the bundle at `bundle` holding the parts
    /// `parts` hashes the names of.
    fn parts_key(&self, bundle: &str, parts: &FileHash) -> crate::core::derived::DerivedKey {
        crate::core::derived::DerivedKey::of(
            "checked bundle holding",
            [
                super::version::build().as_bytes(),
                self.0.as_os_str().as_encoded_bytes(),
                bundle.as_bytes(),
                parts.hash.as_bytes(),
            ],
        )
    }

    /// What names the note that this build checked `file` holding what hashes to `hash`.
    fn held_key(&self, file: &str, hash: &FileHash) -> crate::core::derived::DerivedKey {
        crate::core::derived::DerivedKey::of(
            "checked file holding",
            [
                super::version::build().as_bytes(),
                self.0.as_os_str().as_encoded_bytes(),
                file.as_bytes(),
                hash.hash.as_bytes(),
            ],
        )
    }
}

#[derive(Clone)]
pub struct MemoryFolder {
    pub name: String,
    pub files: BTreeMap<String, Arc<[u8]>>,
}

impl ContentFolder for MemoryFolder {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        entries_in(dir, |from| {
            self.files
                .range::<str, _>((Bound::Included(from), Bound::Unbounded))
                .next()
                .map(|(path, _)| path.clone())
        })
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.files
            .get(file)
            .map(|bytes| bytes.to_vec())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("missing {file}")))
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.files
            .get(file)
            .map(|bytes| FileVersion::of_bytes(bytes))
    }
}

/// The entries of `dir` among sorted paths, `next_path` giving the first path at or after one:
/// it seeks from entry to entry, so a folder costs what it holds directly rather than what the
/// whole folder holds.
pub fn entries_in(dir: &str, next_path: impl Fn(&str) -> Option<String>) -> Vec<FolderEntry> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut entries = Vec::new();
    let mut from = prefix.clone();
    while let Some(path) = next_path(&from) {
        let Some(rest) = path.strip_prefix(&prefix) else {
            break;
        };
        match rest.split_once('/') {
            Some((name, _)) => {
                entries.push(FolderEntry {
                    name: name.to_owned(),
                    dir: true,
                });
                // Past every path inside it: '0' is the character after '/'.
                from = format!("{prefix}{name}0");
            }
            None => {
                entries.push(FolderEntry {
                    name: rest.to_owned(),
                    dir: false,
                });
                from = format!("{path}\0");
            }
        }
    }
    entries
}

/// The type a game's settings file reads as.
pub trait SettingsFile: DeserializeOwned + Serialize + JsonSchema + Send + Sync + 'static {
    fn content_version(&self) -> &ContentVersion;
    /// The rules the settings are held to on their own, reading no other file.
    fn check(&self, check: &mut RowCheck);
}

/// What a game is loaded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadPurpose {
    /// To play it, trusting it was checked: the checks that would build what play builds only
    /// once it needs it are left out.
    Play,
    /// To hold it to every rule, however much the checks build.
    Check,
}

pub fn load(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    off: &OffFrame,
) -> Result<Content, LoadReport> {
    load_again(registry, folder, outcome, purpose, None, off)
}

/// Loads the game in `folder` as [`load`] does, where `earlier` is the content an earlier load of
/// the same folder made: what it worked out that still holds alike is taken in rather than
/// worked out again.
pub fn load_again(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    earlier: Option<Content>,
    off: &OffFrame,
) -> Result<Content, LoadReport> {
    let before = MadeBefore {
        loaded: earlier,
        ..MadeBefore::default()
    };
    load_folder(
        registry,
        folder,
        outcome,
        (purpose, Stance::Held),
        &before,
        off,
    )
    .map_err(|kept| kept.report)
}

/// How a load takes a game that isn't finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stance {
    /// As anyone who plays it: whatever it lacks stops it.
    Held,
    /// As whoever makes it: what it lacks is told apart from what is wrong with it.
    Making,
    /// As whoever makes it, with something else read in the place of what lacks a value: whether
    /// a player comes to each thing isn't asked of it, since what leads to one may be what was
    /// left out.
    StoodIn,
}

/// What kept a game from loading.
pub(super) struct KeptFrom {
    pub report: LoadReport,
    /// Every value the game still lacks, for whoever makes it.
    pub gaps: Vec<LoadError>,
    /// Every file that lacks one, itself or through its base or its default file.
    pub gapped: HashSet<FileKey>,
    /// The content files each content file names.
    pub names: HashMap<FileKey, Vec<FileKey>>,
}

pub(super) fn load_folder(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    held_to: (LoadPurpose, Stance),
    before: &MadeBefore,
    off: &OffFrame,
) -> Result<Content, Box<KeptFrom>> {
    std::thread::scope(|beside| {
        // Hashing every shape takes a while and needs nothing of the folder, whose rows are held
        // to the version only once they are read.
        beside.spawn(|| registry.version());
        load_rows(registry, folder, outcome, held_to, before, off)
    })
}

fn load_rows(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    (purpose, stance): (LoadPurpose, Stance),
    before: &MadeBefore,
    off: &OffFrame,
) -> Result<Content, Box<KeptFrom>> {
    let build = super::version::build();
    let seen = Arc::new(SeenFolder::of(folder.clone()));
    let paths = folder.paths_version();
    let (listing, errors) = timeline::time("load: list files", || {
        match (before.loaded.as_ref())
            .and_then(|earlier| earlier.try_built::<ListedPaths>())
            .filter(|listed| paths.is_some_and(|paths| paths == listed.paths))
        {
            Some(listed) => (listed.listing.clone(), listed.errors.clone()),
            None => {
                let (listing, errors) =
                    super::files::list_files(seen.as_ref(), &registry.file_types());
                (Arc::new(listing), errors)
            }
        }
    });
    let unvouched = timeline::time("load: vouching", || match purpose {
        LoadPurpose::Check => Unvouched::of(folder.as_ref(), &listing),
        LoadPurpose::Play => Unvouched::all(&listing),
    });
    let kept_from = |loading: Loading, errors: Vec<LoadError>| {
        let version = registry.version().0;
        Box::new(KeptFrom {
            report: LoadReport::new(folder.name(), build, version, outcome, errors),
            gaps: distinct(loading.gaps),
            gapped: loading.gapped,
            names: loading.names,
        })
    };
    let mut loading = Loading {
        errors,
        earlier: before.loaded.clone(),
        ..Loading::of(seen.clone(), listing, unvouched, (purpose, stance))
    };
    if let Some(paths) = paths {
        loading.builder.built(ListedPaths {
            paths,
            listing: loading.listing.clone(),
            errors: loading.errors.clone(),
        });
    }
    timeline::time("load: parse rows", || {
        loading.parse(registry, before.ids.as_ref())
    });
    // What is held against the rest from here on would tell of what went as if it had never been.
    let gone = seen.gone();
    if !gone.is_empty() {
        return Err(kept_from(loading, gone));
    }
    if !loading.gapped.is_empty() {
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    timeline::time("load: check rows", || {
        let only = loading.rows_to_check();
        loading.check_rows(registry, only.as_ref());
    });
    loading.check_settings(registry);
    let version = registry.version();
    loading.check_version(registry, &version);
    loading.run_step(registry, LoadStep::Rows, off);
    if !loading.gapped.is_empty() {
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    loading.set_aside(registry);
    timeline::time("load: hash files", || loading.hash_files());
    timeline::time("load: tell what differs", || {
        loading.tell_differing(registry)
    });
    loading.run_step(registry, LoadStep::Files, off);
    loading.run_step(registry, LoadStep::Expand, off);
    loading.run_step(registry, LoadStep::Assemble, off);
    loading.run_step(registry, LoadStep::Across, off);
    if loading.has_settings(registry) {
        loading.run_step(registry, LoadStep::Settings, off);
    }
    if loading.failed.is_empty() {
        loading.run_step(registry, LoadStep::Whole, off);
    }
    if !loading.unfinished.is_empty() {
        loading.gapped = std::mem::take(&mut loading.unfinished);
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    let gone = seen.gone();
    if !gone.is_empty() {
        return Err(kept_from(loading, gone));
    }
    loading.found(version.clone());
    loading.found(LoadedFrom(folder.clone()));
    if loading.errors.is_empty() {
        loading.run_step(registry, LoadStep::Compile, off);
    }
    let told = loading.told();
    loading.found(told);
    if loading.errors.is_empty() {
        let mut warnings = std::mem::take(&mut loading.warnings);
        warnings.sort_by(|a, b| (&a.file, &a.problem.found).cmp(&(&b.file, &b.problem.found)));
        loading.found(LoadWarnings(warnings));
        let flaws = std::mem::take(&mut loading.flaws);
        // A load that found flaws vouches for nothing, so the next finds them again.
        let flaws = distinct(flaws);
        let passed = purpose == LoadPurpose::Check && flaws.is_empty() && loading.gaps.is_empty();
        loading.found(LoadFlaws((!flaws.is_empty()).then(|| {
            LoadReport::new(folder.name(), build, version.0.clone(), outcome, flaws)
        })));
        if purpose == LoadPurpose::Check {
            loading.found(Judged { passed });
        }
        let mut gaps = distinct(std::mem::take(&mut loading.gaps));
        gaps.sort_by(|a, b| (&a.file, a.at.pointer()).cmp(&(&b.file, b.at.pointer())));
        loading.found(LoadGaps(gaps));
        let placed_in = std::mem::take(&mut loading.placed_in);
        loading.found(PlacedIn(placed_in));
        let content = loading.content();
        if passed {
            folder.vouch_for(&loading.hashed);
            folder.vouch_for_parts(content.built::<BundlePartLists>());
        }
        Ok(content)
    } else {
        let mut errors = std::mem::take(&mut loading.errors);
        errors.append(&mut loading.flaws);
        Err(kept_from(loading, distinct(errors)))
    }
}

/// `errors`, each once: what is wrong with a base or a default file is found again in every thing
/// laid over it.
fn distinct(errors: Vec<LoadError>) -> Vec<LoadError> {
    let mut seen = HashSet::new();
    errors
        .into_iter()
        .filter(|error| seen.insert((error.to_string(), error.at.pointer().to_owned())))
        .collect()
}

/// What is wrong with a game that loaded, in the world its files make: its flaws, which it is
/// held to as to any rule, though it loads with them so its designer can mend them there.
pub struct LoadFlaws(pub Option<LoadReport>);

/// Built into content: every thing something was told of as it loaded, wherever that is stated: a file
/// it is laid over may state it.
#[derive(Default)]
struct ToldOf {
    /// By the step it was told at: none for what was told as the files were read.
    at: HashMap<Option<LoadStep>, HashSet<FileKey>>,
    /// The things no step after saw, for what was told of them.
    failed: HashSet<FileKey>,
}

impl ToldOf {
    fn take(&mut self, other: &ToldOf, stands: impl Fn(&FileKey) -> bool) {
        for (step, things) in &other.at {
            let stand = things.iter().filter(|thing| stands(thing)).cloned();
            self.at.entry(*step).or_default().extend(stand);
        }
        let failed = other.failed.iter().filter(|thing| stands(thing));
        self.failed.extend(failed.cloned());
    }
}

/// Every value a game loaded to be worked on still lacks, each of which keeps it from being played.
pub(super) struct LoadGaps(pub Vec<LoadError>);

/// Built into content: the things it holds as something else than their files do.
struct StandsIn(BTreeSet<String>);

/// Built into content the loader made: the folder it was loaded from, which tells what each file
/// states of its own.
pub(super) struct LoadedFrom(pub Arc<dyn ContentFolder>);

/// What a game that loaded costs or leaves unseen, by the file each is about: the loader's warnings,
/// the designer's to accept.
pub struct LoadWarnings(pub Vec<LoadError>);

/// The files something was told at a place of as the content loaded, for a load after it to find the
/// places in those that stand.
struct PlacedIn(HashMap<String, Arc<JsonIndex>>);

/// Built into content a thorough load made, which held every row to the thorough checks of its parts.
pub(super) struct Judged {
    /// Whether every rule held when it loaded, so a load of the same folder after it need only hold to
    /// them what differs.
    passed: bool,
}

/// Built into content that holds a thing as it last was: the game as its files alone hold it.
struct AsFilesHold(Content);

impl Content {
    /// The game as its files alone hold it, of which all that is told of it is told: this content,
    /// but where that holds a thing as it last was, for what the thing lacks since.
    pub fn as_files_hold(&self) -> &Content {
        self.try_built::<AsFilesHold>()
            .map_or(self, |AsFilesHold(content)| content)
    }

    /// This content as one of the files that alone hold the game as `afresh` does.
    pub(super) fn of_files_held_as(&self, afresh: &Content) -> Content {
        self.with_built(AsFilesHold(afresh.clone()))
    }

    /// The hash of each file the content was loaded of, but for those something stood in for.
    pub fn hashes_held(&self) -> FileHashes {
        let mut hashes = self.built::<FileHashes>().0.clone();
        let of = self.try_built::<LoadedFrom>();
        for file in of.map_or_else(Vec::new, |of| of.0.stood_in()) {
            hashes.remove(&file);
        }
        FileHashes(hashes)
    }

    /// The flaws the game loaded with.
    pub fn flaws(&self) -> &[LoadError] {
        self.as_files_hold()
            .try_built::<LoadFlaws>()
            .and_then(|flaws| flaws.0.as_ref())
            .map_or(&[], |report| &report.errors)
    }

    /// Every value the game still lacks before it can be played, where it was loaded to be worked
    /// on.
    pub fn gaps(&self) -> &[LoadError] {
        self.as_files_hold()
            .try_built::<LoadGaps>()
            .map_or(&[], |gaps| &gaps.0)
    }

    /// This content as that of a game that still lacks `gaps`.
    pub(super) fn with_gaps(&self, gaps: Vec<LoadError>) -> Content {
        self.with_built(LoadGaps(gaps))
    }

    /// This content as one that something else is read in for `things` of, by their paths.
    pub(super) fn standing_in(&self, things: BTreeSet<String>) -> Content {
        self.with_built(StandsIn(things))
    }

    /// The things, by their paths, that the game was read with something else in the place of, for
    /// what they lack or have wrong, or without.
    pub fn stood_in(&self) -> &BTreeSet<String> {
        static NONE: BTreeSet<String> = BTreeSet::new();
        self.try_built::<StandsIn>()
            .map_or(&NONE, |StandsIn(things)| things)
    }

    /// Whether something else was read in the place of any thing: what this content holds is then
    /// not all what the game's files state.
    pub fn stands_in(&self) -> bool {
        !self.stood_in().is_empty()
    }

    /// The content as a game is held to it: refused for the flaws it loaded with.
    pub fn held(self) -> Result<Content, LoadReport> {
        match self
            .as_files_hold()
            .try_built::<LoadFlaws>()
            .and_then(|flaws| flaws.0.clone())
        {
            Some(report) => Err(report),
            None => Ok(self),
        }
    }
}

/// The row of a content file that was read before, where what its files hold still may be taken from
/// it.
type StoodBy<'s> = dyn Fn(&dyn TableLoader, &str) -> Option<StoodRow<'s>> + Sync + 's;

pub(super) fn check_files(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    (listing, scope): (Arc<Listing>, &ContentScope),
    listing_errors: &[LoadError],
    files: &[String],
    stood: &StoodBy,
    rules: impl FnOnce() -> Arc<ReadRules>,
) -> CheckedFiles {
    let touches = |file: &str| {
        files.iter().any(|touched| {
            touched == file
                || file.starts_with(&format!("{touched}/"))
                || touched.starts_with(&format!("{file}/"))
        })
    };
    let contents: HashSet<String> = files
        .iter()
        .flat_map(|file| contents_of(registry, &listing, scope, file))
        .collect();
    let parts: Vec<String> = files
        .iter()
        .filter(|file| AssetKind::of(file).is_some())
        .filter(|file| listing.bundle_holding(file).is_some())
        .cloned()
        .collect();
    let purpose = (LoadPurpose::Check, Stance::Held);
    let mut loading = Loading {
        errors: listing_errors
            .iter()
            .filter(|error| touches(&error.file))
            .cloned()
            .collect(),
        rules: contents.contains(RULES_FILE).then(rules),
        ..Loading::of(folder, listing, Unvouched::only(files), purpose)
    };
    loading.parse_in(registry, Some(&contents), scope, None, stood);
    let misread: HashSet<String> = loading
        .failed
        .iter()
        .map(|(_, path)| path.clone())
        .collect();
    loading.check_rows(registry, None);
    let known = loading.errors.len();
    loading.check_settings(registry);
    // What the settings read whole without, a load tells.
    let of_settings = loading.errors.split_off(known).into_iter();
    let refused = of_settings.filter(|error| !error.problem.weight.is_lacking());
    loading.errors.extend(refused);
    let named = loading.media.clone();
    for file in parts.into_iter().chain(named) {
        if let Ok(bytes) = loading.read(&file)
            && let Some(problem) = super::media::problem_of(&file, &bytes)
        {
            loading.file_error(file, ErrorPlace::WholeFile, problem);
        }
    }
    loading.snapshot = None;
    let rows = loading.builder.read_rows().into_iter();
    let read = rows
        .filter(|read| !misread.contains(&read.path))
        .filter_map(|read| {
            let mut loaders = registry.row_loaders().iter();
            let loader = loaders.find(|loader| loader.row_type() == read.row_type)?;
            let names = loading.named.remove(&(loader.name(), read.path.clone()))?;
            Some(WholeRow { read, names })
        })
        .collect();
    CheckedFiles {
        errors: distinct(loading.errors),
        read,
    }
}

/// What checking files finds: every problem they have on their own, and every content file among
/// them that read whole, as `FolderReader::read` reads it.
pub struct CheckedFiles {
    pub errors: Vec<LoadError>,
    pub read: Vec<WholeRow>,
}

/// `content`, made of the folder `reader` reads as it stood before its files at `changed` did,
/// brought to how it holds them, as [`FolderReader::following`] says.
pub(super) fn follow_files(
    reader: &FolderReader,
    content: &Content,
    changed: &[String],
    read: Vec<WholeRow>,
    spare: SpareDefault,
    off: &OffFrame,
) -> Followed {
    let registry = reader.registry;
    let of_files = |files: &mut dyn Iterator<Item = &String>| -> BTreeSet<String> {
        files
            .flat_map(|file| reader.read_from(file))
            .filter(|path| registry.default_of(path).is_none())
            .collect()
    };
    let mut things = of_files(&mut changed.iter());
    let was = content.try_built::<LoadedFrom>();
    let is_there = |folder: &dyn ContentFolder, file: &String| folder.holds(file);
    let moved = changed.iter().filter(|file| {
        was.is_none_or(|was| is_there(&*was.0, file) != is_there(&*reader.folder, file))
    });
    let moved: OrdSet<String> = moved.cloned().collect();
    // What stands in for a thing answers for the thing's own files and for which others there are.
    let stood_in = content.stood_in();
    let paths_differ =
        || !moved.is_empty() || changed.iter().any(|file| lists_rows(registry, file));
    let mut changed: BTreeSet<String> = changed.iter().cloned().collect();
    if !stood_in.is_empty() && (!things.is_disjoint(stood_in) || paths_differ()) {
        things.extend(of_files(&mut stood_in.iter()));
        let files = stood_in.iter();
        changed.extend(files.flat_map(|thing| reader.listing().files_of(thing)));
    }
    let as_before = stood_in.iter().filter(|&thing| {
        let read_again = things.contains(thing) || changed.contains(thing);
        !read_again && !reader.read_from(thing).is_empty()
    });
    let mut standing_in: BTreeSet<String> = as_before.cloned().collect();
    let mut following = Following {
        reader: was.map_or_else(
            || reader.again(),
            |was| making::standing_as(reader, &standing_in, (content, was.0.as_ref())),
        ),
        content,
        known: ContentScope::of(content),
        otherwise: HashSet::new(),
        read: read
            .into_iter()
            .map(|row| (row.read.path.clone(), row))
            .collect(),
        changed,
        moved,
    };
    let mut left = BTreeSet::new();
    let mut completed = false;
    let mut standing: Option<StandingIn> = None;
    loop {
        // Each turn leaves a thing as it stood, or stands in for one more or for more of one, so
        // what changed bounds the turns.
        things.extend(following.read_otherwise());
        let left_out = |thing: &String| {
            let standing = standing.as_ref();
            standing.is_some_and(|standing: &StandingIn| standing.is_left_out(thing))
        };
        things.retain(|thing| !left.contains(thing) && !left_out(thing));
        let unfit = match following.taking_in(&things, off) {
            Ok(content) => {
                standing_in.extend(standing.iter().flat_map(StandingIn::things));
                standing_in.extend(left.intersection(stood_in).cloned());
                let content = if content.stood_in() == &standing_in {
                    content
                } else {
                    content.standing_in(standing_in)
                };
                return Followed { content, left };
            }
            Err(unfit) => unfit,
        };
        if !unfit.gapped.is_empty() && !std::mem::replace(&mut completed, true) {
            let whole = following.whole_defaults(&unfit.gapped, spare);
            if !whole.is_empty() {
                standing_in.extend(whole.keys().cloned());
                following.read_over(whole);
                continue;
            }
        }
        let mut wrong = unfit.things(registry);
        if standing.is_some() || !unfit.gapped.is_empty() {
            let standing = standing.get_or_insert_with(|| following.standing_in(&unfit));
            let faulty = standing.answer(&unfit.gapped, &unfit.errors);
            standing.stand_in(faulty, &unfit.gaps);
            if standing.settle() {
                let stood_in = standing.things();
                wrong.retain(|thing| !stood_in.contains(thing));
                following.read_as_stands(standing);
                things.extend(stood_in);
            }
        }
        things.retain(|thing| !wrong.contains(thing));
        left.extend(wrong);
    }
}

/// What content that follows its files is brought to.
struct Following<'f> {
    /// What reads the files, with something else in the place of those that lack a value.
    reader: FolderReader,
    content: &'f Content,
    known: ContentScope,
    /// The rows that read otherwise though their own files are as they were.
    otherwise: HashSet<FileKey>,
    /// The rows read of the files already, as long as `reader` has nothing else in the place of any.
    read: HashMap<String, WholeRow>,
    changed: BTreeSet<String>,
    /// The files that came or went.
    moved: OrdSet<String>,
}

/// Why things can't be taken in as their files hold them.
#[derive(Default)]
struct Unfit {
    /// Those that lack a value.
    gapped: HashSet<FileKey>,
    gaps: Vec<LoadError>,
    /// Those something else is wrong with, by their paths.
    wrong: BTreeSet<String>,
    errors: Vec<LoadError>,
    /// The content files that each thing read names, as far as that is known.
    names: HashMap<FileKey, Vec<FileKey>>,
}

impl Unfit {
    /// Counts `file` in for what is wrong with it: what lacks a value beside is wrong all the same.
    fn add(&mut self, registry: &ContentRegistry, file: &FileKey, errors: Vec<LoadError>) {
        if self.refuses(errors) {
            self.wrong
                .extend(registry.thing_of(file).map(str::to_owned));
        } else {
            self.gapped.insert(file.clone());
        }
    }

    /// Takes in what `errors` tell, saying whether any of them is more than a value lacking.
    fn refuses(&mut self, errors: Vec<LoadError>) -> bool {
        let mut refused = false;
        for error in errors {
            match error.problem.weight {
                Weight::Gap => self.gaps.push(error),
                Weight::Refused => {
                    refused = true;
                    self.errors.push(error);
                }
                Weight::Short | Weight::Flaw => {}
            }
        }
        refused
    }

    /// The paths of all of them.
    fn things(&self, registry: &ContentRegistry) -> BTreeSet<String> {
        let gapped = self
            .gapped
            .iter()
            .filter_map(|file| registry.thing_of(file));
        let gapped = gapped.map(str::to_owned);
        self.wrong.iter().cloned().chain(gapped).collect()
    }

    /// Nothing, where all that was read, which names what `read` tells, is fit.
    fn or_fit(self, read: &RowsRead) -> Result<(), Box<Unfit>> {
        self.or_fit_naming(read.names())
    }

    /// Nothing, where all that was read, which names what `named` tells, is fit.
    fn or_fit_naming<'n>(
        self,
        named: impl Iterator<Item = (&'n FileKey, &'n RowNames)>,
    ) -> Result<(), Box<Unfit>> {
        if self.gapped.is_empty() && self.wrong.is_empty() {
            return Ok(());
        }
        Err(self.beside(named))
    }

    /// This, beside all else that was read, which names what `named` tells.
    fn beside<'n>(
        mut self,
        named: impl Iterator<Item = (&'n FileKey, &'n RowNames)>,
    ) -> Box<Unfit> {
        let names = named.map(|(file, names)| (file.clone(), names.files().cloned().collect()));
        self.names.extend(names);
        Box::new(self)
    }
}

impl Following<'_> {
    /// Finds the rows that read otherwise as the reader has the files though their own are as they
    /// were: the things those are.
    fn read_otherwise(&mut self) -> Vec<String> {
        let (registry, scope) = (self.reader.registry, self.reader.scope());
        let was = self.content.try_built::<RowsRead>();
        let was = was.filter(|_| !self.reads_all_alike());
        self.otherwise = was.map_or_else(HashSet::new, |was| {
            was.reading_otherwise(scope, &self.moved)
        });
        let rows = self.otherwise.iter();
        let laid = rows.filter(|(table, _)| registry.shape_of(table) != Some(FileShape::Row));
        laid.map(|(_, path)| path.clone()).collect()
    }

    /// Whether nothing a row reads beside its own files is otherwise by now: which files are there, and
    /// what players and saves call the things they hold.
    fn reads_all_alike(&self) -> bool {
        let scope = self.reader.scope();
        let stood_in =
            !self.content.stood_in().is_empty() || !self.reader.folder.stood_in().is_empty();
        let changed: Vec<String> = self.changed.iter().cloned().collect();
        !stood_in
            && self.moved.is_empty()
            && self.known.same_paths(scope)
            && scope.known_otherwise(&self.known).is_empty()
            && self.reader.calls_alike(&self.known, &changed)
    }

    /// The content with `things` as their files hold them, whose files are among those that
    /// changed; or why some of them can't be taken in.
    fn taking_in(&self, things: &BTreeSet<String>, off: &OffFrame) -> Result<Content, Box<Unfit>> {
        let (registry, scope) = (self.reader.registry, self.reader.scope());
        let folder = &self.reader.folder;
        let Some(was) = self.content.try_built::<RowsRead>() else {
            return Err(Box::new(Unfit {
                wrong: things.clone(),
                ..Unfit::default()
            }));
        };
        let rules = things.contains(RULES_FILE);
        let lists = things.iter().any(|thing| lists_rows(registry, thing));
        let standing = self.known.following(scope, things, lists);
        let among = scope.among(&standing);
        let mut taken = self.rows(things, &standing, &among)?;
        if rules {
            taken.take_rules(registry, folder.as_ref(), &among)?;
        } else {
            taken.take_listed(registry, folder.as_ref(), &among, &self.otherwise);
        }
        self.leave_alike(&mut taken, was, &among);
        let listing = self.reader.listing();
        let purpose = (LoadPurpose::Play, Stance::Making);
        let mut loading = Loading {
            builder: ContentBuilder::upon(self.content),
            earlier: Some(self.content.clone()),
            ..Loading::of(
                folder.clone(),
                listing.clone(),
                Unvouched::only(&[]),
                purpose,
            )
        };
        let mut settings_read = false;
        // The settings name the rows of the rules as any file does.
        if rules || things.contains(SETTINGS_FILE) {
            let read = parse_settings(registry, folder.as_ref(), &among);
            let (true, Some(row), Some(loader)) =
                (read.errors.is_empty(), read.row, registry.settings_loader())
            else {
                let mut unfit = Unfit::default();
                (unfit.names).insert(settings_key(), read.names.files().cloned().collect());
                if unfit.refuses(read.errors) || !read.gapped {
                    let either = [SETTINGS_FILE, RULES_FILE].map(str::to_owned);
                    unfit.wrong = things.intersection(&either.into()).cloned().collect();
                } else {
                    unfit.gapped.insert(settings_key());
                }
                return Err(unfit.beside(taken.names()));
            };
            let (alike, _) = with_content(among.clone(), || {
                let written = loader.to_json(row.as_ref()).ok();
                written.is_some() && written == loader.earlier(self.content)
            });
            let as_before = alike && !self.otherwise.contains(&settings_key());
            if !as_before {
                taken.take_named(settings_key(), Arc::new(read.names));
                loader.store(row, &mut loading.builder);
                settings_read = true;
            }
        }
        let read_again: HashSet<FileKey> = taken.named.keys().cloned().collect();
        let placed = taken.named.iter();
        loading.layered = placed
            .filter_map(|((_, path), named)| Some((fields_file(path), named.placed.clone()?)))
            .collect();
        let named = std::mem::take(&mut taken.named);
        let rows_read = was.followed(listing.clone(), standing.paths_only(), named);
        // One still named stands until a load refuses what names it.
        let gone = rows_read.unnamed(self.known.gone_from(scope));
        let stands = if gone.is_empty() {
            standing.clone()
        } else {
            standing.without(&gone)
        };
        let rows_read = rows_read.without(&gone, stands.paths_only());
        loading
            .builder
            .replace_rows(&stands, std::mem::take(&mut taken.rows));
        let of_things = |file: &&String| {
            let held = listing.bundle_holding(file).unwrap_or(file);
            let laid_under = || {
                let laid = self.reader.read_from(file).into_iter();
                let mut laid = laid.filter(|thing| registry.default_of(thing).is_none());
                registry.default_of(file).is_some() && laid.all(|thing| things.contains(&thing))
            };
            things.contains(held) || AssetKind::of(held).is_some() || laid_under()
        };
        let changed: Vec<&String> = self.changed.iter().filter(of_things).collect();
        loading.check_rows(registry, Some(&ids_among(&standing, &read_again)));
        if settings_read {
            loading.check_settings(registry);
        }
        self.told_by(&mut loading, things).or_fit(&rows_read)?;
        let media: HashSet<&str> = changed.iter().map(|file| file.as_str()).collect();
        let media = drawn_with(self.content, media);
        let lists = registry.list_tables();
        let read_again = registry.resting_too((self.content, &loading.content()), read_again);
        let mut touched = rows_read.resting_on(&read_again, &media, &lists, None);
        touched.extend(gone);
        loading.following = Some(Differing {
            touched: ids_among(&standing, &touched),
            read_again,
            media: media.into_iter().map(str::to_owned).collect(),
            lists,
        });
        if !self.moved.is_empty() {
            loading.builder.built_of_rows(BundlePartLists::of(listing));
        }
        loading.builder.built(LoadedFrom(folder.clone()));
        loading.builder.built_of_rows(rows_read);
        if let Some(names) = scope.names_read() {
            loading.builder.built(names);
        }
        loading.builder.set_aside_built::<ListedPaths>();
        loading.builder.set_aside_built::<Judged>();
        loading.builder.set_aside_built::<AsFilesHold>();
        loading.snapshot = None;
        let defaults = changed.iter().filter_map(|file| registry.default_of(file));
        for laying in defaults.filter_map(|table| registry.laying(table)) {
            let read = check_default(laying, folder.as_ref(), scope);
            taken.media.extend(read.media);
        }
        loading.media = taken.media.into_iter().collect();
        loading.hash_changed(self.content, &changed, |file| {
            // What a type hands over read is written only once something asks for its bytes.
            let part_of = registry.json_part_of(file);
            part_of.is_some_and(|(_, bundle)| self.read.contains_key(bundle))
        });
        for hook in &registry.followers {
            loading.run_hook("follow", hook, off);
        }
        let mut told = loading.told();
        let stands = |file: &FileKey| {
            registry
                .thing_of(file)
                .is_none_or(|thing| !things.contains(thing))
        };
        if let Some(before) = self.content.try_built::<ToldOf>() {
            told.take(before, stands);
        }
        loading.found(told);
        let content = loading.content();
        let unfit = self.told_by(&mut loading, things);
        unfit.or_fit(content.built::<RowsRead>())?;
        Ok(content)
    }

    /// Leaves out of `taken` each row of a list that holds and names what it `was` read to, all that
    /// its list was read for: `among` are the files it was read among.
    fn leave_alike(&self, taken: &mut RowsTaken, was: &RowsRead, among: &ContentScope) {
        let registry = self.reader.registry;
        taken.rows.retain(|read| {
            let mut loaders = registry.row_loaders().iter();
            let loader = loaders.find(|loader| loader.row_type() == read.row_type);
            let Some(loader) = loader.filter(|loader| loader.shape().is_row()) else {
                return true;
            };
            let file = (loader.name(), read.path.clone());
            let Some(stood) = self.content.read_row(read.row_type, &read.path) else {
                return true;
            };
            let written = |row: &dyn Any| loader.to_json(row).ok();
            let (alike, _) = with_content(among.clone(), || {
                let now = written(read.row.as_ref());
                now.is_some() && now == written(stood.as_ref())
            });
            let (names, named) = (was.names_of(&file), taken.named.get(&file));
            let reads_otherwise = self.otherwise.contains(&file)
                || !of_a_list_reads_alike(
                    loader.as_ref(),
                    &file,
                    stood.as_ref(),
                    (&self.known, self.reader.scope()),
                    &self.moved,
                );
            let names_alike = (names.as_ref().zip(named)).is_some_and(|(was, now)| {
                was.files().eq(now.files()) && was.media().eq(now.media())
            });
            let leaves = alike && names_alike && !reads_otherwise;
            if leaves {
                taken.named.remove(&file);
            }
            !leaves
        });
    }

    /// Why some of `things` can't stand as they were taken in, as far as `loading` has told by now.
    /// What is wrong with any other, whose files are as they were, its load told already.
    fn told_by(&self, loading: &mut Loading, things: &BTreeSet<String>) -> Unfit {
        let registry = self.reader.registry;
        let taken = |thing: Option<&str>| thing.is_some_and(|thing| things.contains(thing));
        let told = |errors: Vec<LoadError>| {
            let listing = self.reader.listing();
            let held = |error: &LoadError| {
                taken(Some(
                    listing.bundle_holding(&error.file).unwrap_or(&error.file),
                ))
            };
            errors.into_iter().filter(held).collect::<Vec<_>>()
        };
        let errors = std::mem::take(&mut loading.errors);
        // What a type's default file states breaks a rule in whatever is laid over it.
        let of_defaults: HashSet<&str> = (errors.iter())
            .map(|error| error.file.as_str())
            .filter(|file| registry.default_of(file).is_some())
            .collect();
        let laid_over = of_defaults
            .into_iter()
            .flat_map(|file| self.reader.read_from(file))
            .filter(|thing| things.contains(thing));
        let laid_over: BTreeSet<String> = laid_over.collect();
        let errors = told(errors);
        let gapped = std::mem::take(&mut loading.gapped).into_iter();
        let gapped = gapped.chain(std::mem::take(&mut loading.unfinished));
        let listing = self.reader.listing();
        let wrong = errors.iter().map(|error| {
            let held = listing.bundle_holding(&error.file);
            held.unwrap_or(&error.file).to_owned()
        });
        Unfit {
            wrong: wrong.chain(laid_over).collect(),
            gapped: gapped
                .filter(|file| taken(registry.thing_of(file)))
                .collect(),
            errors,
            gaps: told(std::mem::take(&mut loading.gaps)),
            names: HashMap::new(),
        }
    }

    /// The default file of each type of the things `gapped` that lacks a value there, with what it
    /// lacks as `spare` states it.
    fn whole_defaults(
        &self,
        gapped: &HashSet<FileKey>,
        spare: SpareDefault,
    ) -> BTreeMap<String, Arc<[u8]>> {
        let lacks = |table: &&str| {
            let laying = self.reader.registry.laying(table);
            let told = laying.filter(|laying| laying.defaulted()).map(|laying| {
                check_default(laying, self.reader.folder.as_ref(), self.reader.scope()).errors
            });
            told.is_some_and(|errors| {
                let mut weights = errors.iter().map(|error| error.problem.weight);
                weights.any(|weight| weight == Weight::Gap)
            })
        };
        let tables: BTreeSet<&str> = gapped.iter().map(|(table, _)| *table).collect();
        making::whole_defaults(
            &self.reader,
            tables.into_iter().filter(lacks).collect(),
            spare,
        )
    }

    /// Has each of `files` read as the bytes beside it.
    fn read_over(&mut self, files: BTreeMap<String, Arc<[u8]>>) {
        let over: Vec<String> = files.keys().cloned().collect();
        let folder = Arc::new(PatchedFolder::over(self.reader.folder.clone(), files));
        self.reader = self.reader.reading(folder, &over);
        self.read.clear();
        self.changed.extend(over);
    }

    /// What stands in for the things that are `unfit`, for want of a value.
    fn standing_in(&self, unfit: &Unfit) -> StandingIn {
        let was = self.content.try_built::<RowsRead>();
        let names = was.into_iter().flat_map(RowsRead::names);
        let stand = names.filter(|(file, _)| !unfit.names.contains_key(*file));
        let stand = stand.flat_map(|(file, names)| names.files().map(move |named| (file, named)));
        let naming = naming_each(stand.chain(each_named(&unfit.names)));
        StandingIn::new(self.reader.again(), Some(self.content.clone()), naming)
    }

    /// Has the files read as `standing` has them.
    fn read_as_stands(&mut self, standing: &mut StandingIn) {
        self.reader = standing.reader().again();
        self.read.clear();
        self.changed.extend(standing.rewritten().cloned());
    }

    /// The rows of the content files among `things`, read `among` the files of `standing`, and
    /// those they list; or why some of them don't read whole.
    fn rows(
        &self,
        things: &BTreeSet<String>,
        standing: &ContentScope,
        among: &ContentScope,
    ) -> Result<RowsTaken, Box<Unfit>> {
        let registry = self.reader.registry;
        let files: Vec<(&dyn TableLoader, &str)> = things
            .iter()
            .filter_map(|path| Some((registry.loader_named(table_of(path)?)?, path.as_str())))
            .collect();
        let same_ids = self.reader.scope().same_ids(standing);
        let folder = &self.reader.folder;
        let listing = self.reader.listing();
        let under = Under::of(folder.as_ref(), listing, among, files.iter().copied());
        let reads = Reads {
            registry,
            root: folder,
            listing,
            scope: among,
            under: &under,
        };
        let read: Vec<(FileKey, Result<WholeRow, Box<ParsedFile>>)> = files
            .into_par_iter()
            .map(|(loader, path)| {
                let row = match self.read.get(path).filter(|_| same_ids) {
                    Some(row) => Ok(row.clone()),
                    None => {
                        let stood = self.stood(loader, path);
                        read_whole(loader, path, reads.file(loader, false, path, stood))
                    }
                };
                ((loader.name(), path.to_owned()), row)
            })
            .collect();
        let mut taken = RowsTaken::default();
        let mut unfit = Unfit::default();
        for (file, read) in read {
            let WholeRow { read: row, names } = match read {
                Ok(row) => row,
                Err(parsed) => {
                    let names = parsed.names.files().cloned().collect();
                    unfit.names.insert(file.clone(), names);
                    unfit.add(registry, &file, parsed.errors);
                    continue;
                }
            };
            let Some(listed) = self.listed_in(&file, &row) else {
                unfit.wrong.insert(file.1);
                continue;
            };
            for (listed, row) in listed {
                taken.rows.push(row);
                taken.take_named(listed, Arc::new(RowNames::kept_in(&file)));
            }
            taken.rows.push(row);
            taken.take_named(file, names);
        }
        unfit.or_fit_naming(taken.names())?;
        Ok(taken)
    }

    /// How the thing at `path` stands in the content, where that is as its files had it, with those that
    /// changed or read otherwise by now.
    fn stood(&self, loader: &dyn TableLoader, path: &str) -> Option<StoodRow<'_>> {
        let file = (loader.name(), path.to_owned());
        if self.content.stood_in().contains(path) {
            return None;
        }
        let read = self.content.try_built::<RowsRead>()?;
        let names = read.names_of(&file)?;
        let mut changed = Cow::Borrowed(&self.changed);
        if self.otherwise.contains(&file) {
            let scopes = (&read.scope, self.reader.scope());
            let otherwise = files_otherwise(&file, &names, scopes, &self.moved);
            changed.to_mut().extend(otherwise);
        }
        Some(StoodRow {
            row: self.content.read_row(loader.row_type(), path)?,
            names,
            changed,
        })
    }

    /// The rows that the list `file`, read as `row`, keeps: nothing where one of them goes by no
    /// word, or by one another goes by.
    fn listed_in(&self, file: &FileKey, row: &ReadRow) -> Option<Vec<(FileKey, ReadRow)>> {
        let registry = self.reader.registry;
        let Some(loader) = listed_by(registry, file.0) else {
            return Some(Vec::new());
        };
        let list = registry.loader_named(file.0)?;
        let names = self.reader.scope().files_of_type(loader.row_type())?;
        let rows = list.rows_of(row.row.as_ref()).into_iter().enumerate();
        rows.map(|(index, (word, row))| {
            let named = names.row_listed(&file.1, index) == Some(&word);
            (named && no_word(&word).is_none()).then(|| {
                let row = ReadRow {
                    path: word.clone(),
                    row_type: loader.row_type(),
                    row: Arc::from(row),
                };
                ((loader.name(), word), row)
            })
        })
        .collect()
    }
}

/// A content file's row read whole, with what it names.
#[derive(Clone)]
pub struct WholeRow {
    pub read: ReadRow,
    pub names: Arc<RowNames>,
}

/// The rows content that follows its files takes in, what each names, and every media file they do.
#[derive(Default)]
struct RowsTaken {
    rows: Vec<ReadRow>,
    named: HashMap<FileKey, Arc<RowNames>>,
    media: BTreeSet<String>,
}

impl RowsTaken {
    /// Takes in every row the rules list, unless something is wrong with any of them.
    fn take_rules(
        &mut self,
        registry: &ContentRegistry,
        folder: &dyn ContentFolder,
        scope: &ContentScope,
    ) -> Result<(), Box<Unfit>> {
        let read = read_rules(registry, folder, scope, None);
        let errors = read.errors();
        if !errors.is_empty() {
            let mut unfit = Unfit::default();
            for listed in read.rows() {
                let names = listed.named.files().cloned().collect();
                unfit.names.insert(listed.file.clone(), names);
            }
            if unfit.refuses(errors) {
                unfit.wrong.insert(RULES_FILE.to_owned());
            } else {
                let gapped = read.rows().filter(|listed| listed.gapped);
                unfit.gapped = gapped.map(|listed| listed.file.clone()).collect();
            }
            return unfit.or_fit_naming(self.names());
        }
        for listed in read.rows() {
            self.take_row(registry, listed);
        }
        Ok(())
    }

    /// Takes in those of `rows` the rules list whole.
    fn take_listed(
        &mut self,
        registry: &ContentRegistry,
        folder: &dyn ContentFolder,
        scope: &ContentScope,
        rows: &HashSet<FileKey>,
    ) {
        let listed = |(table, _): &FileKey| registry.shape_of(table) == Some(FileShape::Row);
        if !rows.iter().any(listed) {
            return;
        }
        for listed in read_rules(registry, folder, scope, None).rows() {
            if rows.contains(&listed.file) && !listed.is_faulty() {
                self.take_row(registry, listed);
            }
        }
    }

    fn take_row(&mut self, registry: &ContentRegistry, listed: &ReadListed) {
        let row = listed.row.clone();
        let (Some(loader), Some(row)) = (registry.loader_named(listed.file.0), row) else {
            return;
        };
        self.rows.push(ReadRow {
            path: listed.file.1.clone(),
            row_type: loader.row_type(),
            row,
        });
        self.take_named(listed.file.clone(), listed.named.clone());
    }

    fn take_named(&mut self, file: FileKey, named: Arc<RowNames>) {
        self.media.extend(named.media().cloned());
        self.named.insert(file, named);
    }

    /// The content files each row names.
    fn names(&self) -> impl Iterator<Item = (&FileKey, &RowNames)> {
        self.named.iter().map(|(file, names)| (file, &**names))
    }
}

/// `media` and the models `content` holds that draw with any of it.
fn drawn_with<'c>(content: &'c Content, mut media: HashSet<&'c str>) -> HashSet<&'c str> {
    let models = content.try_built::<GltfInfos>();
    let models = models.into_iter().flat_map(|models| &models.0);
    let drawn = models.filter(|(path, info)| {
        super::media::drawn_with(path, info).any(|picture| media.contains(picture.as_str()))
    });
    let drawn: Vec<&str> = drawn.map(|(path, _)| path.as_str()).collect();
    media.extend(drawn);
    media
}

/// The row at `path` as `parsed` read it, and what it names; or what was read of one that doesn't
/// read whole.
fn read_whole(
    loader: &dyn TableLoader,
    path: &str,
    mut parsed: ParsedFile,
) -> Result<WholeRow, Box<ParsedFile>> {
    let does = |error: &LoadError| matches!(error.problem.weight, Weight::Flaw | Weight::Short);
    if !parsed.whole || !parsed.errors.iter().all(does) {
        return Err(Box::new(parsed));
    }
    let Some(row) = parsed.row.take() else {
        return Err(Box::new(parsed));
    };
    Ok(WholeRow {
        read: ReadRow {
            path: path.to_owned(),
            row_type: loader.row_type(),
            row: Arc::from(row),
        },
        names: Arc::new(parsed.names),
    })
}

/// The ids of rows, by their type's name.
type RowIds = HashMap<&'static str, HashSet<u32>>;

/// The ids `files` go by in `scope`, by their type's name.
fn ids_among(scope: &ContentScope, files: &HashSet<FileKey>) -> RowIds {
    let mut ids = RowIds::new();
    for (table, path) in files {
        let id = scope.files_named(table).and_then(|files| files.id_at(path));
        ids.entry(table).or_default().extend(id);
    }
    ids
}

/// Content brought to its files, as [`FolderReader::following`] gives it.
pub struct Followed {
    pub content: Content,
    /// The things that stand as they did for what is wrong with them as their files hold them.
    pub left: BTreeSet<String>,
}

/// The content `file` is, or is a part of, when the listing holds it, and all that is laid over it:
/// a content file, a bundle, the settings or the rules. A bundle whose parts came or went goes by its
/// own path.
pub(super) fn contents_of(
    registry: &ContentRegistry,
    listing: &Listing,
    scope: &ContentScope,
    file: &str,
) -> Vec<String> {
    if file == SETTINGS_FILE || file == RULES_FILE {
        return vec![file.to_owned()];
    }
    if let Some(table) = registry.default_of(file) {
        let itself = match table {
            SETTINGS => SETTINGS_FILE,
            _ => file,
        };
        let over = listing.paths_of(table).chain([itself]);
        return over.map(str::to_owned).collect();
    }
    let held = listing.bundle_holding(file).unwrap_or(file);
    if !table_of(held).is_some_and(|table| listing.holds(table, held)) {
        return Vec::new();
    }
    let mut contents = vec![held.to_owned()];
    if (file == held || fields_file(held) == file || without_extension(file) == Some(held))
        && let Some(files) = table_of(held).and_then(|table| scope.files_named(table))
    {
        contents.extend(files.based_on(held).map(str::to_owned));
    }
    contents
}

pub struct Loading {
    folder: Arc<dyn ContentFolder>,
    listing: Arc<Listing>,
    unvouched: Unvouched,
    builder: ContentBuilder,
    snapshot: Option<Content>,
    errors: Vec<LoadError>,
    /// What is wrong that the game loads with.
    flaws: Vec<LoadError>,
    /// What a game being made still lacks.
    gaps: Vec<LoadError>,
    gapped: HashSet<FileKey>,
    /// The things something written in which is unfinished, as only the game around them tells.
    unfinished: HashSet<FileKey>,
    /// Which file states what of each content file laid over others, by the file of its fields.
    layered: HashMap<String, Placed>,
    warnings: Vec<LoadError>,
    /// The things something was told of, by the step that told it.
    told_of: HashMap<Option<LoadStep>, HashSet<FileKey>>,
    indexes: HashMap<String, Arc<JsonIndex>>,
    /// The rules as they were read of the folder already, where whoever checks it holds them so:
    /// only the rows read anew are left to check.
    rules: Option<Arc<ReadRules>>,
    /// Those of the files something was told at a place of.
    placed_in: HashMap<String, Arc<JsonIndex>>,
    failed: HashSet<FileKey>,
    /// Every content file that didn't load whole: it, or a JSON part of it, didn't parse, or names a
    /// content file that isn't there. A media file's problems leave the row whole.
    broken: HashSet<FileKey>,
    /// Every row that breaks a rule it is held to on its own.
    unruly: HashSet<FileKey>,
    /// The content files each content file names, as far as there are such files.
    names: HashMap<FileKey, Vec<FileKey>>,
    /// What each row names, where only some files are read.
    named: HashMap<FileKey, Arc<RowNames>>,
    /// The content files the game's settings name, and whether the settings loaded whole.
    settings_names: Vec<FileKey>,
    settings_broken: bool,
    /// Every media file outside the bundles that a content file, a default file, the rules or the
    /// settings name, sorted. A load refuses each of them it doesn't find, whether or not a thing
    /// of the game takes it, so whoever is sent the game is sent them all.
    media: Vec<String>,
    /// The files the folder didn't vouch for, hashed by this load.
    hashed: Vec<(String, FileHash)>,
    /// The hash of each file hashed as the rows were read, until every file is.
    hashed_early: HashMap<String, FileHash>,
    purpose: LoadPurpose,
    stance: Stance,
    earlier: Option<Content>,
    /// What differs from the earlier content, where this is content following its files.
    following: Option<Differing>,
    /// What differs from the earlier content's rows, or in anything they rest on, where a load can
    /// tell.
    differing: Option<Apart>,
    /// The step running, and what it does.
    running: Option<(LoadStep, HookDoes)>,
}

/// A content file, by the name of its type and its path.
pub(super) type FileKey = (&'static str, String);

pub(super) fn settings_key() -> FileKey {
    (SETTINGS, SETTINGS_FILE.to_owned())
}

impl Loading {
    fn of(
        folder: Arc<dyn ContentFolder>,
        listing: Arc<Listing>,
        unvouched: Unvouched,
        (purpose, stance): (LoadPurpose, Stance),
    ) -> Loading {
        Loading {
            folder,
            listing,
            unvouched,
            builder: ContentBuilder::default(),
            snapshot: None,
            errors: Vec::new(),
            flaws: Vec::new(),
            gaps: Vec::new(),
            gapped: HashSet::new(),
            unfinished: HashSet::new(),
            layered: HashMap::new(),
            warnings: Vec::new(),
            told_of: HashMap::new(),
            indexes: HashMap::new(),
            rules: None,
            placed_in: HashMap::new(),
            failed: HashSet::new(),
            broken: HashSet::new(),
            unruly: HashSet::new(),
            names: HashMap::new(),
            named: HashMap::new(),
            settings_names: Vec::new(),
            settings_broken: false,
            media: Vec::new(),
            hashed: Vec::new(),
            hashed_early: HashMap::new(),
            purpose,
            stance,
            earlier: None,
            following: None,
            differing: None,
            running: None,
        }
    }

    /// The content an earlier load of the same folder made, where this one loads it again: what a
    /// step may take in rather than work out again, where it holds alike.
    pub fn earlier(&self) -> Option<&Content> {
        self.earlier.as_ref()
    }

    /// The content an earlier thorough load of the same folder made, every rule held: what this
    /// load may hold to the rules only where it differs.
    pub fn passed_earlier(&self) -> Option<&Content> {
        self.earlier.as_ref().filter(|earlier| {
            earlier
                .try_built::<Judged>()
                .is_some_and(|judged| judged.passed)
        })
    }

    /// The content an earlier load of the same folder made, where that held each file on its own to all
    /// that this load holds it to.
    pub fn read_earlier(&self) -> Option<&Content> {
        (self.earlier.as_ref()).filter(|earlier| !self.thorough() || earlier.has_built::<Judged>())
    }

    /// The content as it stood, where this is content following its files.
    pub fn followed(&self) -> Option<&Content> {
        self.earlier.as_ref().filter(|_| self.following.is_some())
    }

    /// Whether the thing of `id` or the one it is based on states the value at `pointer`, rather
    /// than its type's default file alone.
    pub fn says<Row: ContentFile>(&self, content: &Content, id: ContentId<Row>, at: &str) -> bool {
        let placed = self.layered.get(&fields_file(id.path(content)));
        placed.is_none_or(|placed| !placed.by_default(at))
    }

    /// Whether the load runs the checks that build what play builds only once it needs it, such
    /// as where every area walks.
    pub fn thorough(&self) -> bool {
        self.purpose == LoadPurpose::Check
    }

    /// Whether the game is loaded to be worked on, so what it still lacks is told apart from
    /// what is wrong with it.
    pub fn making(&self) -> bool {
        self.stance != Stance::Held
    }

    /// Whether the game is read as its files stand, with nothing else in the place of a part of
    /// it: only then can it be told what no player comes to.
    pub fn read_whole(&self) -> bool {
        self.stance != Stance::StoodIn
    }

    /// Whether the load holds the row at `path` of `table` to the thorough checks that rest only
    /// on the row's own files and on files outside `table`: a thorough load does, unless the
    /// folder vouches for every one of those files, which then pass as they did.
    pub fn rechecks(&self, table: &str, path: &str) -> bool {
        let placed = self.layered.get(&fields_file(path));
        let base = placed.and_then(Placed::based_on);
        self.thorough() && self.unvouched.reach(&self.listing, table, path, base)
    }

    /// `work` on every item, across the threads.
    pub fn each<T, R>(&self, items: Vec<T>, work: impl Fn(T) -> R + Send + Sync) -> Vec<R>
    where
        T: Send,
        R: Send,
    {
        items.into_par_iter().map(work).collect()
    }

    pub fn content(&mut self) -> Content {
        self.snapshot
            .get_or_insert_with(|| self.builder.build())
            .clone()
    }

    /// Builds `value` into the content, in a step that builds: content that follows its files takes
    /// the same steps, so it holds nothing that only a load works out.
    pub fn built<T: BuiltOfRows>(&mut self, value: T) {
        assert!(
            self.running.is_none_or(|(_, does)| does != HookDoes::Judge),
            "{} is built by a step that only judges, which content following its files leaves out",
            std::any::type_name::<T>()
        );
        self.snapshot = None;
        self.builder.built_of_rows(value);
    }

    /// Has the content hold the very `T` the earlier one does, where [`Loading::any_differ`] tells that
    /// nothing it is built of differs.
    pub fn keep_built<T: BuiltOfRows>(&mut self) {
        if let Some(earlier) = &self.earlier {
            self.snapshot = None;
            self.builder.keep_built::<T>(earlier);
        }
    }

    /// Has the content hold no `T`, where there is nothing to build one of.
    pub fn built_none<T: BuiltOfRows>(&mut self) {
        self.snapshot = None;
        self.builder.set_aside_built::<T>();
    }

    /// Keeps `value` with the content as what judging it found out, which nothing is drawn from:
    /// content that follows its files holds what the last load found.
    pub fn found<T: Any + Send + Sync>(&mut self, value: T) {
        self.snapshot = None;
        self.builder.built(value);
    }

    pub fn error(&mut self, error: LoadError) {
        match error.problem.weight {
            Weight::Flaw => self.flaws.push(error),
            weight if weight.is_lacking() && self.making() => self.gaps.push(error),
            Weight::Gap | Weight::Short | Weight::Refused => self.errors.push(error),
        }
    }

    /// Whether what `problem` is told of can't do as it is.
    fn fails(&self, problem: &ContentProblem) -> bool {
        !(problem.weight == Weight::Short && self.making())
    }

    pub fn file_error(&mut self, file: impl Into<String>, at: ErrorPlace, problem: ContentProblem) {
        let file = file.into();
        self.tells_of(self.thing_of(&file));
        self.error(LoadError { file, at, problem });
    }

    pub fn json_error(&mut self, file: impl Into<String>, pointer: &str, problem: ContentProblem) {
        let file = file.into();
        self.tells_of(self.thing_of(&file));
        let file = self.stating(file, pointer);
        let at = self.place(&file, pointer);
        self.file_error(file, at, problem);
    }

    /// What is wrong at `pointer` in `file`, as only the game around its thing tells: where that is
    /// a value still to be stated, a game being made is read with something standing in for the
    /// thing.
    pub fn thing_error(&mut self, file: impl Into<String>, pointer: &str, problem: ContentProblem) {
        let file = file.into();
        if problem.weight == Weight::Gap
            && self.making()
            && let Some(thing) = self.thing_of(&file)
        {
            self.unfinished.insert(thing);
        }
        self.json_error(file, pointer, problem);
    }

    /// Has the next load tell again of `rows`, by their types' names and their ids, what this one tells
    /// of them where it is written in another file.
    pub fn told_of_rows(&mut self, rows: impl IntoIterator<Item = (&'static str, u32)>) {
        let content = self.content();
        self.tells_of(rows.into_iter().filter_map(|(table, row)| {
            let path = content.table_named(table)?.files().path(row)?;
            Some((table, path.to_owned()))
        }));
    }

    fn tells_of(&mut self, things: impl IntoIterator<Item = FileKey>) {
        let step = self.running.map(|(step, _)| step);
        self.told_of.entry(step).or_default().extend(things);
    }

    /// What this load told of so far, handed over.
    fn told(&mut self) -> ToldOf {
        ToldOf {
            at: std::mem::take(&mut self.told_of),
            failed: self.failed.clone(),
        }
    }

    /// The content file `file` is, or is a part of.
    fn thing_of(&self, file: &str) -> Option<FileKey> {
        let held = self.listing.bundle_holding(file);
        let path = held.or_else(|| without_extension(file)).unwrap_or(file);
        let (table, paths) = self.listing.content.get_key_value(table_of(path)?)?;
        paths.contains(path).then(|| (*table, path.to_owned()))
    }

    /// Something the game loads with but should know it pays for, at `pointer` in `file`.
    pub fn json_warning(
        &mut self,
        file: impl Into<String>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let file = file.into();
        self.tells_of(self.thing_of(&file));
        let file = self.stating(file, pointer);
        let at = self.place(&file, pointer);
        self.warnings.push(LoadError { file, at, problem });
    }

    /// A warning at `pointer` in the file holding the fields of `id`.
    pub fn row_warning<Row: ContentFile>(
        &mut self,
        id: ContentId<Row>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let content = self.content();
        let (file, at) = id.kept_at(&content);
        self.tells_of([id.file_in(&content)]);
        self.json_warning(file, &format!("{at}{pointer}"), problem);
    }

    /// A problem at `pointer` in the file holding the fields of `id`.
    pub fn row_error<Row: ContentFile>(
        &mut self,
        id: ContentId<Row>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let content = self.content();
        let (file, at) = id.kept_at(&content);
        self.tells_of([id.file_in(&content)]);
        self.json_error(file, &format!("{at}{pointer}"), problem);
    }

    pub fn row_errors<Row: ContentFile>(&mut self, id: ContentId<Row>, check: RowCheck) {
        for error in check.into_errors() {
            if error.problem.weight == Weight::Gap && self.making() {
                let read = id.read_with(&self.content());
                self.gapped.insert(read);
            }
            self.row_error(id, &error.pointer, error.problem);
        }
    }

    pub fn fail<Row: ContentFile>(&mut self, id: ContentId<Row>) {
        let read = id.read_with(&self.content());
        self.failed.insert(read);
    }

    /// Whether something `id` names, down to the last but by way of a row of `Past`, breaks a rule it
    /// is held to on its own. Nothing tells then that making what `id` lays comes to an end: a row
    /// of windows no distance apart has none.
    pub fn lays_unruly<Row: ContentFile, Past: ContentFile>(
        &self,
        content: &Content,
        id: ContentId<Row>,
    ) -> bool {
        if self.unruly.is_empty() {
            return false;
        }
        let laid = id.read_with(content);
        let mut met = HashSet::from([&laid]);
        let mut next = vec![&laid];
        while let Some(file) = next.pop() {
            if self.unruly.contains(file) {
                return true;
            }
            let named = self.names.get(file).into_iter().flatten();
            next.extend(named.filter(|named| named.0 != Past::TABLE && met.insert(named)));
        }
        false
    }

    /// Whether another file of the game, its rules or its settings name `id`.
    pub fn is_named<Row: ContentFile>(&self, content: &Content, id: ContentId<Row>) -> bool {
        let path = id.path(content);
        let is_it = |(table, named): &FileKey| *table == Row::TABLE && named == path;
        let mut files = self.names.iter().filter(|(file, _)| !is_it(file));
        files.any(|(_, names)| names.iter().any(is_it)) || self.settings_names.iter().any(is_it)
    }

    /// Whether anything of the type `Row` is to be worked out: whether any row of it, or
    /// anything one names down to the last, may differ from what the earlier content holds, as far
    /// as a load can tell. Where none does, [`Loading::keep_built`] keeps what was built of them.
    pub fn any_differ<Row: ContentFile>(&self) -> bool {
        match (&self.following, &self.differing) {
            (Some(following), _) => following.any(Row::TABLE),
            (None, Some(differing)) => differing.tables.contains(Row::TABLE),
            (None, None) => true,
        }
    }

    /// The content whose like of every row but those of [`Loading::over`] stands with all that was
    /// built of it: the one followed, or the one an earlier load made, where that held it to all this
    /// one does. None where everything is to be built.
    pub fn beside(&self) -> Option<&Content> {
        match self.following {
            Some(_) => self.earlier.as_ref(),
            None => self.read_earlier().filter(|_| self.differing.is_some()),
        }
    }

    /// Every row, by its type's name and its id, whose like in the content of [`Loading::beside`] no
    /// longer stands: it is to be worked out again, or it is gone. None where there is no such content.
    pub fn over(&self) -> Option<impl Iterator<Item = (&'static str, u32)>> {
        let rows = self.rows_apart()?.into_iter().flatten().flatten();
        Some(rows.flat_map(|(table, rows)| rows.iter().map(|row| (*table, *row))))
    }

    /// The rows that differ, and those the earlier load told something of at the step that runs, which
    /// it tells again.
    fn rows_apart(&self) -> Option<[Option<&RowIds>; 2]> {
        self.beside()?;
        if let Some(following) = &self.following {
            return Some([Some(&following.touched), None]);
        }
        let differing = self.differing.as_ref()?;
        let step = self.running.map(|(step, _)| step);
        let told = differing.told.get(&step).unwrap_or(&differing.failed);
        Some([Some(&differing.rows), Some(told)])
    }

    /// Whether what was built of the row `id` of `table` before no longer stands: it is to be
    /// worked out again, or it is gone.
    pub fn is_over(&self, table: &str, id: u32) -> bool {
        let differing = self.following.as_ref();
        differing.is_none_or(|differing| differing.touches(table, id))
    }

    /// Every row of the type that hasn't failed.
    pub fn standing<'c, Row: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        let table = content.table::<Row>();
        let failed = |id: ContentId<Row>| self.failed.contains(&id.read_with(content));
        table.iter().filter(|(id, _)| !failed(*id)).collect()
    }

    /// Every row of the type that hasn't failed and is to be worked out: each of them in a load,
    /// and those that may differ, themselves or in what they name down to the last, where this is
    /// content following its files.
    pub fn rows<'c, Row: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        let mut rows = self.standing(content);
        if let Some(differing) = &self.following {
            rows.retain(|(id, _)| differing.touches(Row::TABLE, id.raw()));
        }
        rows
    }

    /// Every row of the type that hasn't failed and is to be built: those of [`Loading::over`], or each
    /// of them where nothing stands beside. For a step that takes what was built of the rest from
    /// [`Loading::beside`], and tells nothing of them that no load told.
    pub fn rows_to_build<'c, Row: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        let Some(apart) = self.rows_apart() else {
            return self.standing(content);
        };
        let apart = apart.into_iter().flatten();
        let apart: Vec<&HashSet<u32>> = apart.filter_map(|rows| rows.get(Row::TABLE)).collect();
        if apart.is_empty() {
            return Vec::new();
        }
        let mut rows = self.standing(content);
        rows.retain(|(id, _)| apart.iter().any(|apart| apart.contains(&id.raw())));
        rows
    }

    /// As [`Loading::rows`], without the rows that differ only in what a row of `Past` they name
    /// holds: for what is worked out of no more of that one than which it is.
    pub fn rows_past<'c, Row: ContentFile, Past: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        let mut rows = self.rows(content);
        if let Some(differing) = &self.following {
            let media = differing.media.iter().map(String::as_str).collect();
            let rows_read = content.built::<RowsRead>();
            let (read, lists) = (&differing.read_again, &differing.lists);
            let touched = rows_read.resting_on(read, &media, lists, Some(Past::TABLE));
            let touched = ids_among(&ContentScope::of(content), &touched);
            let touched = touched.get(Row::TABLE);
            rows.retain(|(id, _)| touched.is_some_and(|touched| touched.contains(&id.raw())));
        }
        rows
    }

    pub fn folder(&self) -> Arc<dyn ContentFolder> {
        self.folder.clone()
    }

    pub fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.folder.read(file)
    }

    pub fn read_text(&self, file: &str) -> io::Result<String> {
        let bytes = self.read(file)?;
        String::from_utf8(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"))
    }

    /// Every media file outside the bundles that the game's files name, its default files among
    /// them, by its path from the game folder: the only ones the game reads.
    pub fn media(&self) -> &[String] {
        &self.media
    }

    /// Every file of the game folder, sorted by what its name says it is.
    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    /// Something to look at in `file`, which the game loads with.
    pub fn file_warning(&mut self, file: impl Into<String>, problem: ContentProblem) {
        self.warnings.push(LoadError {
            file: file.into(),
            at: ErrorPlace::WholeFile,
            problem,
        });
    }

    /// Every media file kept as a part of a bundle, by its path from the game folder.
    pub fn media_parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = self
            .listing
            .parts
            .iter()
            .flat_map(|(bundle, parts)| {
                parts
                    .iter()
                    .filter(|part| AssetKind::of(part).is_some())
                    .map(move |part| part_file(bundle, part))
            })
            .collect();
        parts.sort_unstable();
        parts
    }

    /// The file that states the value at `pointer` of the fields `file` holds: the file itself, or
    /// one of those it is laid over.
    fn stating(&self, file: String, pointer: &str) -> String {
        let layered = self.layered.get(&file);
        match layered.and_then(|placed| placed.file(pointer)) {
            Some(lower) => lower.to_owned(),
            None => file,
        }
    }

    pub fn place(&mut self, file: &str, pointer: &str) -> ErrorPlace {
        let index = self.index(file);
        if let Some(index) = &index {
            self.placed_in.insert(file.to_owned(), index.clone());
        }
        match index.and_then(|index| index.position(pointer)) {
            Some((line, column)) => ErrorPlace::Json {
                line,
                column,
                pointer: pointer.to_owned(),
            },
            None => ErrorPlace::WholeFile,
        }
    }

    fn index(&mut self, file: &str) -> Option<Arc<JsonIndex>> {
        if let Some(index) = self.indexes.get(file) {
            return Some(index.clone());
        }
        let text = self.read_text(file).ok()?;
        let index = Arc::new(JsonIndex::of(&fields_text(file, &text)));
        self.indexes.insert(file.to_owned(), index.clone());
        Some(index)
    }

    /// Parses every content file, each going by the id it has in `ids` where it is there.
    fn parse(&mut self, registry: &ContentRegistry, ids: Option<&ContentScope>) {
        let folder = self.folder.clone();
        let before = self.taken_in();
        let headers = self.each(headed_files(registry, &self.listing), |path| {
            let header = match &before {
                Some(before) => before.header(folder.as_ref(), &path),
                None => read_header(folder.as_ref(), &path),
            };
            (path, header)
        });
        let named = match &before {
            Some(before) => before.listed(registry, folder.as_ref(), &self.listing),
            None => ListedNames::read(registry, folder.as_ref(), &self.listing),
        };
        let mut scope = listing_scope(registry, &self.folder, &self.listing, headers, &named);
        if let Some(called) = before.as_ref().and_then(|before| before.called(&folder)) {
            scope = scope.calling(called);
        }
        let scope = ids.map_or_else(|| scope.clone(), |ids| scope.numbered_as(ids));
        let scope = match &before {
            Some(before) => before.sharing(scope),
            None => scope,
        };
        let listing = self.listing.clone();
        let kept = before
            .as_ref()
            .map(|before| before.rows(registry, &listing, &scope));
        let kept = kept.as_ref();
        self.parse_in(registry, None, &scope, kept, &|loader, path| {
            kept?.stood(loader, path)
        });
    }

    /// What the earlier content tells of the folder, each file told apart by its bytes.
    fn taken_in(&mut self) -> Option<TakenIn> {
        let earlier = self.earlier.clone()?;
        let hashes = &earlier.try_built::<FileHashes>()?.0;
        let folder = &self.folder;
        let unvouched = self.unvouched.files.iter();
        let unvouched = unvouched.filter(|file| !self.listing.parts.contains_key(file.as_str()));
        let read: Vec<(&String, Option<FileHash>)> = unvouched
            .collect::<Vec<_>>()
            .into_par_iter()
            .map(|file| {
                let read = || folder.read(file).ok().map(|bytes| FileHash::of(&bytes));
                (file, folder.hash_at_hand(file).or_else(read))
            })
            .collect();
        let vouched = self.unvouched.vouched.iter();
        let hashed = vouched.map(|(file, hash)| (file, Some(hash)));
        let hashed = hashed.chain(read.iter().map(|(file, hash)| (*file, hash.as_ref())));
        let (stand, differing): (Vec<_>, Vec<_>) =
            hashed.partition(|(file, hash)| hash.is_some() && hashes.get(*file) == *hash);
        if let Some(PlacedIn(placed)) = earlier.try_built::<PlacedIn>() {
            let stand = stand
                .iter()
                .filter_map(|(file, _)| placed.get_key_value(*file));
            self.indexes = stand
                .map(|(file, index)| (file.clone(), index.clone()))
                .collect();
        }
        let gone = hashes.keys().filter(|file| !folder.holds(file));
        let differing = differing.into_iter().map(|(file, _)| file).chain(gone);
        let differing = differing.cloned().collect();
        let before = TakenIn::of(&earlier, &self.listing, differing);
        let read = read.into_iter();
        self.hashed_early = read
            .filter_map(|(file, hash)| Some((file.clone(), hash?)))
            .collect();
        before
    }

    /// Parses every content file in `scope`, or only the content in `only` and the settings when it
    /// holds them, each taking what its files hold still from the row `stood` has of it.
    fn parse_in(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
        kept: Option<&KeptRows>,
        stood: &StoodBy,
    ) {
        if let Some(names) = scope.names_read() {
            self.builder.built(names);
        }

        let listing = self.listing.clone();
        let asked: Option<BTreeSet<&String>> = only.map(|only| only.iter().collect());
        let jobs: Vec<(usize, String)> = registry
            .row_loaders()
            .iter()
            .enumerate()
            .flat_map(|(index, loader)| {
                let paths: Vec<String> = match &asked {
                    None => listing.paths_of(loader.name()).map(str::to_owned).collect(),
                    Some(only) => {
                        let of_type = only
                            .iter()
                            .filter(|path| listing.holds(loader.name(), path));
                        of_type.map(|path| (*path).clone()).collect()
                    }
                };
                paths.into_iter().map(move |path| (index, path))
            })
            .collect();
        let jobs: Vec<(usize, String, bool)> = jobs
            .into_iter()
            .map(|(index, path)| {
                let loader = &registry.row_loaders()[index];
                let base = scope
                    .files_of_type(loader.row_type())
                    .and_then(|files| files.base_of(&path));
                let thorough = self.thorough()
                    && self
                        .unvouched
                        .reach(&self.listing, loader.name(), &path, base);
                (index, path, thorough)
            })
            .collect();
        let root = self.folder.clone();
        let stand: Vec<Option<KeptRow>> = jobs
            .par_iter()
            .map(|(index, path, _)| {
                let loader = registry.row_loaders()[*index].as_ref();
                kept?.row(loader, path)
            })
            .collect();
        let told_all = |loader: &dyn TableLoader, thorough: bool| {
            kept.is_some_and(|kept| kept.told_all(loader, thorough))
        };
        let anew = jobs
            .iter()
            .zip(&stand)
            .filter(|((index, _, thorough), stands)| {
                let loader = registry.row_loaders()[*index].as_ref();
                stands.is_none() || !told_all(loader, *thorough)
            });
        let under = Under::of(
            root.as_ref(),
            &listing,
            scope,
            anew.map(|((index, path, _), _)| {
                (registry.row_loaders()[*index].as_ref(), path.as_str())
            }),
        );
        let reads = Reads {
            registry,
            root: &root,
            listing: &listing,
            scope,
            under: &under,
        };
        let jobs = jobs.into_iter().zip(stand).collect();
        let read: Vec<(usize, String, FileRead)> =
            self.each(jobs, |((index, path, thorough), stands)| {
                let loader = registry.row_loaders()[index].as_ref();
                let read = match stands {
                    Some(row) if told_all(loader, thorough) => FileRead::Kept(row),
                    stands => {
                        let stood = stood(loader, &path);
                        let parsed = reads.file(loader, thorough, &path, stood);
                        FileRead::Parsed(Box::new(parsed), stands.map(|(row, _)| row))
                    }
                };
                (index, path, read)
            });

        let mut rows: Vec<Vec<(String, LoadedRow)>> =
            registry.row_loaders().iter().map(|_| Vec::new()).collect();
        let mut media: BTreeSet<String> = BTreeSet::new();
        let mut named = HashMap::new();
        for (loader, path, read) in read {
            let file = (registry.row_loaders()[loader].name(), path.clone());
            match read {
                FileRead::Kept((row, read_named)) => {
                    media.extend(read_named.media().cloned());
                    if let Some(placed) = &read_named.placed {
                        self.layered.insert(fields_file(&path), placed.clone());
                    }
                    self.take_names(&file, &read_named);
                    named.insert(file, read_named);
                    rows[loader].push((path, LoadedRow::Kept(row)));
                }
                FileRead::Parsed(parsed, stands) => {
                    let parsed = *parsed;
                    media.extend(parsed.names.media().cloned());
                    if let Some(index) = parsed.index {
                        self.indexes.insert(fields_file(&path), index);
                    }
                    self.indexes.extend(parsed.parts);
                    self.hashed_early.extend(parsed.hashes);
                    if parsed.errors.iter().any(|error| self.fails(&error.problem)) {
                        self.failed.insert(file.clone());
                    }
                    if !parsed.whole {
                        self.broken.insert(file.clone());
                    }
                    if parsed.gapped && self.making() {
                        self.gapped.insert(file.clone());
                    }
                    if let Some(placed) = &parsed.names.placed {
                        self.layered.insert(fields_file(&path), placed.clone());
                    }
                    let names = parsed.names.files().cloned().collect();
                    self.names.insert(file.clone(), names);
                    named.insert(file, Arc::new(parsed.names));
                    for error in parsed.errors {
                        self.error(error);
                    }
                    if let Some(row) = parsed.row {
                        let row = stands.map_or_else(|| LoadedRow::Parsed(row), LoadedRow::Kept);
                        rows[loader].push((path, row));
                    }
                }
            }
        }
        if only.is_none_or(|only| only.contains(RULES_FILE)) {
            let stand = kept.and_then(|kept| kept.rules(registry));
            let known = self.rules.take().filter(|_| stand.is_none());
            let read = || Arc::new(read_rules(registry, root.as_ref(), scope, None));
            let whole = (stand.is_none() && known.is_none()).then(read);
            let at = |table: &str| {
                let mut loaders = registry.row_loaders().iter();
                loaders.position(|loader| loader.name() == table)
            };
            for (file, (row, names)) in stand.into_iter().flatten() {
                media.extend(names.media().cloned());
                self.take_names(&file, &names);
                if let Some(at) = at(file.0) {
                    rows[at].push((file.1.clone(), LoadedRow::Kept(row)));
                }
                named.insert(file, names);
            }
            let rules = known.as_ref().or(whole.as_ref());
            for error in rules.into_iter().flat_map(|rules| rules.errors()) {
                self.error(error);
            }
            if let Some(index) = rules.and_then(|rules| rules.index()) {
                self.indexes.insert(RULES_FILE.to_owned(), index);
            }
            let anew = known.iter().flat_map(|rules| rules.rows_anew());
            for listed in anew.chain(whole.iter().flat_map(|rules| rules.rows())) {
                if listed.is_faulty() {
                    self.failed.insert(listed.file.clone());
                }
                if listed.gapped && self.making() {
                    self.gapped.insert(listed.file.clone());
                }
                if !listed.whole {
                    self.broken.insert(listed.file.clone());
                }
                media.extend(listed.named.media().cloned());
                if let (Some(at), Some(row)) = (at(listed.file.0), listed.row.clone()) {
                    let loader = registry.row_loaders()[at].as_ref();
                    let row =
                        LoadedRow::of_list(loader, &listed.file, row, Some(&*listed.named), kept);
                    rows[at].push((listed.file.1.clone(), row));
                }
                let names = listed.named.files().cloned().collect();
                self.names.insert(listed.file.clone(), names);
                named.insert(listed.file.clone(), listed.named.clone());
            }
        }
        named.extend(self.take_listed(registry, only, scope, kept, &mut rows));
        for (loader, rows) in registry.row_loaders().iter().zip(rows) {
            let files = scope
                .files_of_type(loader.row_type())
                .cloned()
                .unwrap_or_default();
            loader.finish(files, rows, &mut self.builder);
        }
        if let Some(kept) = kept {
            self.builder.keep_tables(kept.earlier());
        }
        self.check_identities(registry, only, scope);
        media.extend(self.check_defaults(registry, only, scope));
        self.snapshot = None;

        if only.is_some_and(|only| !only.contains(SETTINGS_FILE)) {
            self.media = media.into_iter().collect();
            self.named = named;
            return;
        }
        if let Some((earlier, names)) = kept.and_then(KeptRows::settings)
            && let Some(loader) = registry.settings_loader()
        {
            loader.keep(earlier, &mut self.builder);
            media.extend(names.media().cloned());
            self.media = media.into_iter().collect();
            self.settings_names = names.files().cloned().collect();
            if let Some(placed) = &names.placed {
                self.layered
                    .insert(SETTINGS_FILE.to_owned(), placed.clone());
            }
            named.insert(settings_key(), names);
            let rows_read = RowsRead::loaded(self.listing.clone(), scope.paths_only(), named);
            self.builder.built_of_rows(rows_read);
            self.snapshot = None;
            return;
        }
        let settings = parse_settings(registry, root.as_ref(), scope);
        if only.is_none() {
            named.insert(settings_key(), Arc::new(settings.names.clone()));
            let rows_read = RowsRead::loaded(self.listing.clone(), scope.paths_only(), named);
            self.builder.built_of_rows(rows_read);
        } else {
            self.named = named;
        }
        media.extend(settings.names.media().cloned());
        self.media = media.into_iter().collect();
        self.settings_broken = !settings.whole;
        self.settings_names = settings.names.files().cloned().collect();
        let alike = settings.row.as_ref().and_then(|row| {
            let loader = registry.settings_loader()?;
            kept?.settings_alike(loader, row.as_ref(), &settings.names)
        });
        self.errors.extend(settings.errors);
        if settings.gapped && self.making() {
            self.gapped.insert(settings_key());
        }
        if let Some(index) = settings.index {
            self.indexes.insert(SETTINGS_FILE.to_owned(), index);
        }
        if let Some(placed) = settings.names.placed {
            self.layered.insert(SETTINGS_FILE.to_owned(), placed);
        }
        match settings.row {
            Some(settings) => {
                if let Some(loader) = registry.settings_loader() {
                    match alike {
                        Some(earlier) => loader.keep(earlier, &mut self.builder),
                        None => loader.store(settings, &mut self.builder),
                    }
                }
            }
            None if !self.listing.settings => self.file_error(
                SETTINGS_FILE,
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "missing file",
                    "no such file",
                    format!("the game's settings at {SETTINGS_FILE}"),
                ),
            ),
            None => {}
        }
        self.snapshot = None;
    }

    /// Takes in what the row of `file` names, which stands as it was read before, and all that reading
    /// it told.
    fn take_names(&mut self, file: &FileKey, names: &RowNames) {
        if names.told.iter().any(|error| self.fails(&error.problem)) {
            self.failed.insert(file.clone());
        }
        for error in &names.told {
            self.error(error.clone());
        }
        let files = names.files().cloned().collect();
        self.names.insert(file.clone(), files);
    }

    /// Takes the rows of every list read among `rows`, what each type's files were read as, for the
    /// type they are of, each by its word, and gives what each rests on. A row is read with the file
    /// of its list or not at all.
    fn take_listed(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
        kept: Option<&KeptRows>,
        rows: &mut [Vec<(String, LoadedRow)>],
    ) -> HashMap<FileKey, Arc<RowNames>> {
        let mut resting = HashMap::new();
        for (at, loader) in registry.row_loaders().iter().enumerate() {
            let FileShape::RowOf(lists) = loader.shape() else {
                continue;
            };
            let table = loader.name();
            let Some(names) = scope.files_of_type(loader.row_type()) else {
                continue;
            };
            let mut loaders = registry.row_loaders().iter().enumerate();
            let Some((keeps, list)) = loaders.find(|(_, loader)| loader.name() == lists) else {
                continue;
            };
            let mut held: Vec<(String, LoadedRow)> = Vec::new();
            let mut wrong = Vec::new();
            for (file, read) in &rows[keeps] {
                for (index, (word, row)) in list.rows_of(read.row()).into_iter().enumerate() {
                    let first = names.row_listed(file, index).is_some();
                    let twice = (!first).then(|| word_twice(&word));
                    if let Some(problem) = no_word(&word).or(twice) {
                        let pointer = format!("{}/{WORD}", row_pointer(table, index));
                        wrong.push((file.clone(), pointer, problem));
                    }
                    if first {
                        let file = (table, word);
                        let row =
                            LoadedRow::of_list(loader.as_ref(), &file, Arc::from(row), None, kept);
                        held.push((file.1, row));
                    }
                }
            }
            for (file, pointer, problem) in wrong {
                self.failed.insert((lists, file.clone()));
                self.json_error(file, &pointer, problem);
            }
            let read: HashSet<&str> = held.iter().map(|(word, _)| word.as_str()).collect();
            for id in 0..names.len() as u32 {
                let (Some(word), Some(place)) = (names.path(id), names.listed_at(id)) else {
                    continue;
                };
                if only.is_some_and(|only| !only.contains(&place.file)) {
                    continue;
                }
                let row = (table, word.to_owned());
                if !read.contains(word) {
                    self.broken.insert(row.clone());
                }
                let names = RowNames::kept_in(&(lists, place.file.clone()));
                self.take_names(&row, &names);
                resting.insert(row, Arc::new(names));
            }
            rows[at] = held;
        }
        resting
    }

    /// No two files of a type go by one identity: a save naming it would name either.
    fn check_identities(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
    ) {
        let loaders = registry.row_loaders().iter();
        for loader in loaders.filter(|loader| loader.shape() != FileShape::Row) {
            let Some(files) = scope.files_of_type(loader.row_type()) else {
                continue;
            };
            for path in files.clashing() {
                let place = files.id_at(path).and_then(|id| files.listed_at(id));
                let held = place.map_or(path, |place| place.file.as_str());
                if only.is_some_and(|only| !only.contains(held)) {
                    continue;
                }
                let identity = files.identity_at(path).unwrap_or(path);
                let problem = ContentProblem::new(
                    SAME_IDENTITY,
                    format!("{identity:?} is also {}", files.sharing(path).join(", ")),
                    "one thing with it",
                );
                if let Some(place) = place {
                    let stated = if identity == path { WORD } else { ID };
                    let row = row_pointer(loader.name(), place.index);
                    self.json_error(held, &format!("{row}/{stated}"), problem);
                } else if identity == path {
                    self.file_error(fields_file(path), ErrorPlace::WholeFile, problem);
                } else {
                    self.json_error(fields_file(path), &format!("/{ID}"), problem);
                }
            }
        }
    }

    /// Every default file states what every thing of its type starts from, and nothing only a thing
    /// can say. Gives every media file they name.
    fn check_defaults(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
    ) -> BTreeSet<String> {
        let listing = &self.listing;
        let defaults: Vec<(String, &dyn Laying)> = registry
            .defaulted()
            .into_iter()
            .filter_map(|table| {
                let file = default_file(table);
                let there = listing.defaults.contains(table);
                let used = match table {
                    SETTINGS => listing.settings,
                    _ => listing.paths_of(table).next().is_some(),
                };
                let asked = (there || used) && only.is_none_or(|only| only.contains(&file));
                if !asked {
                    return None;
                }
                Some((file, registry.laying(table)?))
            })
            .collect();
        let folder = self.folder.clone();
        let read = self.each(defaults, |(file, laying)| {
            (file, check_default(laying, folder.as_ref(), scope))
        });
        let mut media = BTreeSet::new();
        for (file, read) in read {
            media.extend(read.media);
            if let Some(index) = read.index {
                self.indexes.insert(file, index);
            }
            for error in read.errors {
                self.error(error);
            }
        }
        media
    }

    /// The rows that the rules of their own type may tell something of: each that isn't the very one the
    /// earlier content has, and each something was told of there. None where that can't be told.
    fn rows_to_check(&mut self) -> Option<RowIds> {
        let content = self.content();
        let earlier = self.earlier.as_ref()?;
        let (_, mut files) = content.rows_otherwise(earlier);
        let told = earlier.try_built::<ToldOf>()?;
        files.extend(told.at.get(&None).into_iter().flatten().cloned());
        Some(ids_among(&ContentScope::of(&content), &files))
    }

    /// Holds every row to the rules of its own type, or only those of `only`, by their type's name
    /// and their ids.
    fn check_rows(&mut self, registry: &ContentRegistry, only: Option<&RowIds>) {
        let content = self.content();
        let mut errors: Vec<RowErrors> = Vec::new();
        for loader in registry.row_loaders() {
            let only = only.map(|only| only.get(loader.name()));
            match only {
                Some(None) => {}
                Some(only) => loader.check_rows(&content, only, &mut errors),
                None => loader.check_rows(&content, None, &mut errors),
            }
        }
        for RowErrors {
            row,
            file,
            at,
            check,
        } in errors
        {
            let errors = check.into_errors();
            if errors.iter().any(|error| self.fails(&error.problem)) {
                self.failed.insert(row.clone());
            }
            let refused = |error: &RowError| error.problem.weight == Weight::Refused;
            if errors.iter().any(refused) {
                self.unruly.insert(row.clone());
            }
            self.tells_of((!errors.is_empty()).then(|| row.clone()));
            for error in errors {
                if error.problem.weight == Weight::Gap && self.making() {
                    self.gapped.insert(row.clone());
                }
                let pointer = format!("{at}{}", error.pointer);
                self.json_error(file.clone(), &pointer, error.problem);
            }
        }
    }

    /// Holds the game's settings to the rules they have on their own: those that break one are as
    /// settings that didn't load whole.
    fn check_settings(&mut self, registry: &ContentRegistry) {
        let Some(loader) = registry.settings_loader() else {
            return;
        };
        let errors = loader.check(&self.content()).into_errors();
        let refused = |error: &RowError| error.problem.weight == Weight::Refused;
        self.settings_broken |= errors.iter().any(refused);
        for error in errors {
            self.json_error(SETTINGS_FILE, &error.pointer, error.problem);
        }
    }

    /// Sets aside every file that didn't load whole and every file naming one, directly or through
    /// others, and the game's settings when they didn't load whole or name such a file: the steps
    /// after see none of them, as `LoadStep` says.
    fn set_aside(&mut self, registry: &ContentRegistry) {
        let mut named_by: HashMap<&FileKey, Vec<&FileKey>> = HashMap::new();
        for (file, names) in &self.names {
            for named in names {
                named_by.entry(named).or_default().push(file);
            }
        }
        let mut aside: HashSet<FileKey> = self.broken.clone();
        let mut next: Vec<FileKey> = aside.iter().cloned().collect();
        while let Some(file) = next.pop() {
            for naming in named_by.get(&file).into_iter().flatten() {
                if aside.insert((*naming).clone()) {
                    next.push((*naming).clone());
                }
            }
        }
        if (self.settings_broken
            || self
                .settings_names
                .iter()
                .any(|named| aside.contains(named)))
            && let Some(loader) = registry.settings_loader()
        {
            loader.set_aside(&mut self.builder);
        }
        self.builder.set_aside(&aside);
        self.failed.extend(aside);
        self.snapshot = None;
    }

    /// Tells what differs from the earlier content. What something was told of is among it, for this load
    /// to tell it again.
    fn tell_differing(&mut self, registry: &ContentRegistry) {
        let content = self.content();
        let Some(earlier) = self.earlier.as_ref() else {
            return;
        };
        let [was, now] = [earlier, &content].map(|content| content.built::<FileHashes>());
        let media = (now.differing_from(was)).filter(|file| AssetKind::of(file).is_some());
        let media = media.map(String::as_str).collect();
        let media = drawn_with(earlier, media);
        let (mut tables, mut read_again) = content.rows_otherwise(earlier);
        let [was, now] = [earlier, &content].map(ContentScope::of);
        let numbered = was.numbered_apart(&now);
        read_again.extend(numbered.iter().cloned());
        let read_again = registry.resting_too((earlier, &content), read_again);
        let rows = content.built::<RowsRead>();
        let apart = rows.resting_on(&read_again, &media, &registry.list_tables(), None);
        tables.extend(apart.iter().map(|(table, _)| *table));
        let nothing = ToldOf::default();
        let earlier_told = earlier.try_built::<ToldOf>().unwrap_or(&nothing);
        let told = earlier_told.at.iter().map(|(step, things)| {
            tables.extend(things.iter().map(|(table, _)| *table));
            let things = things.union(&earlier_told.failed).cloned().collect();
            (*step, ids_among(&now, &things))
        });
        let told = told.collect();
        let failed = ids_among(&now, &earlier_told.failed);
        let mut rows = ids_among(&now, &apart);
        for (table, ids) in ids_among(&was, &numbered) {
            rows.entry(table).or_default().extend(ids);
        }
        self.differing = Some(Apart {
            tables,
            rows,
            told,
            failed,
        });
    }

    fn hash_files(&mut self) {
        let thorough = self.thorough();
        let mut files: Vec<(String, bool)> = content_files(&self.listing)
            .into_iter()
            .map(|file| (file, false))
            .collect();
        files.extend(self.media.iter().map(|file| (file.clone(), thorough)));
        let (mut hashes, named) = self.hashes_of(files);
        // What a model misses, the check of it tells.
        let pictures: Vec<String> = named
            .into_iter()
            .filter(|file| !hashes.contains_key(file) && self.folder.holds(file))
            .collect();
        self.media.extend(pictures.iter().cloned());
        let pictures = pictures.into_iter().map(|file| (file, thorough)).collect();
        hashes.extend(self.hashes_of(pictures).0);
        let hashes = self.shared_hashes(hashes);
        self.built(FileHashes(hashes));
        self.built(BundlePartLists::of(&self.listing));
    }

    /// `hashes`, sharing with those of the earlier content all that are the same: so what differs
    /// between the two is found by looking at that alone.
    fn shared_hashes(&self, hashes: BTreeMap<String, FileHash>) -> OrdMap<String, FileHash> {
        let earlier = self.earlier.as_ref();
        let Some(was) = earlier.and_then(|earlier| earlier.try_built::<FileHashes>()) else {
            return hashes.into_iter().collect();
        };
        let mut shared = was.0.clone();
        for file in was.0.keys().filter(|file| !hashes.contains_key(*file)) {
            shared.remove(file);
        }
        for (file, hash) in hashes {
            if shared.get(&file) != Some(&hash) {
                shared.insert(file, hash);
            }
        }
        shared
    }

    /// Hashes the files at `changed` and every media file a row read again names that `content` has
    /// no hash of, all else hashed as it was there, but for those `unwritten` tells of.
    fn hash_changed(
        &mut self,
        content: &Content,
        changed: &[&String],
        unwritten: impl Fn(&str) -> bool,
    ) {
        let mut hashes = content.built::<FileHashes>().0.clone();
        let mut asked: BTreeSet<String> = BTreeSet::new();
        for &file in changed {
            // What still names a file that is gone reads it again once it is back.
            if !self.folder.holds(file) {
                continue;
            }
            let known = hashes.remove(file).is_some();
            let of_a_thing = self.listing.bundle_holding(file).is_some();
            let read = known || of_a_thing || AssetKind::of(file).is_none();
            if read && !unwritten(file) {
                asked.insert(file.clone());
            }
        }
        let named = self.media.iter().filter(|file| !hashes.contains_key(*file));
        asked.extend(named.cloned());
        let asked = asked.into_iter().map(|file| (file, false)).collect();
        let (hashed, pictures) = self.hashes_of(asked);
        let pictures: Vec<(String, bool)> = pictures
            .into_iter()
            .filter(|file| !hashed.contains_key(file) && !hashes.contains_key(file))
            .filter(|file| self.folder.holds(file))
            .map(|file| (file, false))
            .collect();
        hashes.extend(hashed);
        self.media
            .extend(pictures.iter().map(|(file, _)| file.clone()));
        hashes.extend(self.hashes_of(pictures).0);
        let changed = changed.iter().filter(|file| hashes.contains_key(**file));
        self.media.extend(changed.map(|file| (*file).clone()));
        self.built(FileHashes(hashes));
    }

    /// The hash of each of `files`, asking the folder whether it is known to be whole of those
    /// marked, and every picture the models among them draw with.
    fn hashes_of(
        &mut self,
        files: Vec<(String, bool)>,
    ) -> (BTreeMap<String, FileHash>, BTreeSet<String>) {
        let root = self.folder.clone();
        let early = std::mem::take(&mut self.hashed_early);
        let vouched = &self.unvouched.vouched;
        let hashed: Vec<HashedFile> = self.each(files, |(file, ask)| {
            // The folder was asked of the content files as the load began; media is known only
            // once the rows that name it are read.
            let checked = vouched
                .get(&file)
                .cloned()
                .or_else(|| ask.then(|| root.checked(&file)).flatten());
            let mut read = None;
            let known = || {
                early
                    .get(&file)
                    .cloned()
                    .or_else(|| root.hash_at_hand(&file))
            };
            let hashed = if let Some(checked) = checked {
                Ok((checked, true))
            } else if let Some(known) = known() {
                Ok((known, false))
            } else {
                root.read(&file).map(|bytes| {
                    let hash = FileHash::of(&bytes);
                    read = Some(bytes);
                    (hash, false)
                })
            };
            let pictures = match &hashed {
                Ok((hash, _)) if AssetKind::of(&file) == Some(AssetKind::Model) => {
                    let bytes = || read.map_or_else(|| root.read(&file), Ok);
                    super::media::pictures_of(&file, &hash.hash, bytes)
                }
                _ => Vec::new(),
            };
            HashedFile {
                file,
                hashed,
                pictures,
            }
        });
        let mut hashes = BTreeMap::new();
        let mut named = BTreeSet::new();
        for HashedFile {
            file,
            hashed,
            pictures,
        } in hashed
        {
            named.extend(pictures);
            match hashed {
                Ok((hashed, vouched)) => {
                    if !vouched {
                        self.hashed.push((file.clone(), hashed.clone()));
                    }
                    hashes.insert(file, hashed);
                }
                Err(error) => self.file_error(
                    file,
                    ErrorPlace::WholeFile,
                    ContentProblem::new("unreadable file", error, "a readable file"),
                ),
            }
        }
        (hashes, named)
    }

    fn has_settings(&mut self, registry: &ContentRegistry) -> bool {
        registry
            .settings_loader()
            .is_some_and(|loader| loader.built(&self.content()))
    }

    /// Runs the hooks of `step`, each noted on the program's timeline by the step and its name.
    fn run_step(&mut self, registry: &ContentRegistry, step: LoadStep, off: &OffFrame) {
        for hook in registry.hooks.iter().filter(|hook| hook.step == step) {
            self.run_hook("load", hook, off);
        }
    }

    fn run_hook(&mut self, doing: &str, hook: &Hook, off: &OffFrame) {
        let began = Instant::now();
        self.running = Some((hook.step, hook.does));
        (hook.run)(self, off);
        self.running = None;
        let lasted = began.elapsed();
        let Hook { step, name, .. } = hook;
        if lasted >= NOTED_HOOK {
            timeline::note(format!("{doing}: {step:?}: {name}"), began, lasted);
        }
    }

    fn check_version(&mut self, registry: &ContentRegistry, version: &ContentVersion) {
        let Some(loader) = registry.settings_loader() else {
            return;
        };
        let content = self.content();
        let Some(found) = loader.version(&content) else {
            return;
        };
        // One the starter's settings state is refused there, and says nothing of this game.
        let own = self.stating(SETTINGS_FILE.to_owned(), VERSION_POINTER) == SETTINGS_FILE;
        if own && found != version {
            self.json_error(
                SETTINGS_FILE,
                VERSION_POINTER,
                ContentProblem::new(
                    VERSION_RULE,
                    format!("{:?}", found.0),
                    format!("{:?}", version.0),
                ),
            );
        }
    }
}

/// Where the settings state the version of the shapes the game's files are in.
const VERSION_POINTER: &str = "/content_version";

/// Where a file states what it is based on.
const BASE_POINTER: &str = "/based_on";

/// What a file held, as every file of a game is told apart: the hex of its BLAKE3 hash, and its
/// size.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileHash {
    pub hash: String,
    pub size: u64,
}

impl FileHash {
    pub fn of(bytes: &[u8]) -> FileHash {
        FileHash {
            hash: blake3::hash(bytes).to_hex().to_string(),
            size: bytes.len() as u64,
        }
    }
}

pub struct FileHashes(pub OrdMap<String, FileHash>);

impl FileHashes {
    /// Every file that these hold otherwise than `was` does, or that only one of the two holds.
    pub fn differing_from<'h>(&'h self, was: &'h FileHashes) -> impl Iterator<Item = &'h String> {
        was.0.diff(&self.0).map(|differs| match differs {
            DiffItem::Add(file, _) | DiffItem::Remove(file, _) => file,
            DiffItem::Update { new: (file, _), .. } => file,
        })
    }
}

impl BuiltOfRows for FileHashes {
    const KEEPS_MORE: bool = true;

    /// None is told of what stands in for a file: its row tells what it reads as, and what it is
    /// written as is no file's. Nor of a part read as JSON, which its row tells whole: one handed
    /// over read is hashed only once something asks for what it is written as.
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let stood_in = |file: &str| {
            let mut things = content.stood_in().iter();
            things.any(|thing| {
                let part = file.strip_prefix(thing.as_str());
                part.is_some_and(|part| part.is_empty() || part.starts_with(['.', '/']))
            })
        };
        let told_by_row = |file: &str| {
            let mut folders = file.match_indices('/').map(|(at, _)| &file[..at]);
            let bundle = folders.find(|folder| table_of(folder).is_some());
            bundle.is_some_and(|bundle| file != fields_file(bundle) && file.ends_with(".json"))
        };
        let hashes = self.0.iter();
        pieces_of(hashes.filter(|(file, _)| !stood_in(file) && !told_by_row(file)))
    }
}

/// What each bundle of a folder holds, by a hash of the names of its parts.
pub struct BundlePartLists(pub BTreeMap<String, FileHash>);

impl BuiltOfRows for BundlePartLists {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(&self.0)
    }
}

impl BundlePartLists {
    fn of(listing: &Listing) -> BundlePartLists {
        BundlePartLists(
            listing
                .parts
                .iter()
                .map(|(bundle, parts)| (bundle.to_string(), parts_hash(parts)))
                .collect(),
        )
    }
}

/// The hash of the names of a bundle's `parts`, in whatever order they are listed.
fn parts_hash(parts: &[String]) -> FileHash {
    let mut names: Vec<&str> = parts.iter().map(String::as_str).collect();
    names.sort_unstable();
    FileHash::of(names.join("\n").as_bytes())
}

/// The content files of a folder it doesn't vouch for ([`ContentFolder::checked`]), and the hash
/// of each it does.
pub(super) struct Unvouched {
    files: Vec<String>,
    vouched: HashMap<String, FileHash>,
}

impl Unvouched {
    /// The content files of `listing` that `folder` doesn't vouch for, the folder asked of each
    /// file on many cores at once.
    pub(super) fn of(folder: &dyn ContentFolder, listing: &Listing) -> Unvouched {
        Unvouched::partitioned(
            content_files(listing)
                .into_par_iter()
                .map(|file| (folder.checked(&file), file))
                .collect(),
        )
        .with_bundles(folder, listing)
    }

    /// The content files of `listing` that `folder` doesn't vouch for, those it says changed or, where
    /// it can't say, the folder asked of each in turn on this thread: what a reader works out lazily,
    /// behind a lock the workers of a parallel load may be waiting on, where work handed to those
    /// workers would never run.
    pub(super) fn of_in_turn(folder: &dyn ContentFolder, listing: &Listing) -> Unvouched {
        let Some(changed) = folder.changed_since_checked() else {
            let files = content_files(listing).into_iter();
            let checked = files.map(|file| (folder.checked(&file), file));
            return Unvouched::partitioned(checked.collect()).with_bundles(folder, listing);
        };
        let held: BTreeSet<&str> = (changed.iter())
            .filter_map(|file| listing.bundle_holding(file))
            .collect();
        let regrouped = held.into_iter().filter(|bundle| {
            let parts = parts_hash(listing.parts_of(bundle));
            !folder.checked_parts(bundle, &parts)
        });
        let regrouped: Vec<String> = regrouped.map(str::to_owned).collect();
        let stating = changed.into_iter().filter(|file| listing.states(file));
        Unvouched {
            files: stating.chain(regrouped).collect(),
            vouched: HashMap::new(),
        }
    }

    /// These, and every bundle of `listing` whose parts `folder` doesn't vouch for: one a part
    /// came to or went from since.
    fn with_bundles(mut self, folder: &dyn ContentFolder, listing: &Listing) -> Unvouched {
        self.files.extend(
            listing
                .parts
                .iter()
                .filter(|(bundle, parts)| !folder.checked_parts(bundle, &parts_hash(parts)))
                .map(|(bundle, _)| bundle.to_string()),
        );
        self
    }

    fn partitioned(checked: Vec<(Option<FileHash>, String)>) -> Unvouched {
        let (vouched, files): (Vec<_>, Vec<_>) = checked
            .into_iter()
            .partition(|(checked, _)| checked.is_some());
        Unvouched {
            files: files.into_iter().map(|(_, file)| file).collect(),
            vouched: vouched
                .into_iter()
                .filter_map(|(checked, file)| Some((file, checked?)))
                .collect(),
        }
    }

    /// `files` alone, as a check of them holds every one of them to the thorough checks however
    /// the folder vouches for them, and none of the rest, which it doesn't read.
    pub(super) fn only(files: &[String]) -> Unvouched {
        Unvouched {
            files: files.to_vec(),
            vouched: HashMap::new(),
        }
    }

    /// Every content file of `listing`, as a load that holds none to the thorough checks takes
    /// them, never asking the folder which it vouches for.
    pub(super) fn all(listing: &Listing) -> Unvouched {
        Unvouched {
            files: content_files(listing),
            vouched: HashMap::new(),
        }
    }

    /// Whether any of them is a file of the row at `path` of `table`, or of `base`, the one it is
    /// based on, or lies outside `table`.
    pub(super) fn reach(
        &self,
        listing: &Listing,
        table: &str,
        path: &str,
        base: Option<&str>,
    ) -> bool {
        self.files.iter().any(|file| {
            let row = listing.bundle_holding(file).unwrap_or(file);
            row == path || Some(row) == base || !listing.holds(table, row)
        })
    }
}

/// The settings, the rules and every file of every content file the listing holds.
fn content_files(listing: &Listing) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    if listing.settings {
        files.push(SETTINGS_FILE.to_owned());
    }
    if listing.rules {
        files.push(RULES_FILE.to_owned());
    }
    files.extend(listing.defaults.iter().map(|table| default_file(table)));
    for paths in listing.content.values() {
        for path in paths {
            files.extend(listing.files_of(path));
        }
    }
    files
}

pub(super) struct ParsedFile {
    pub(super) row: Option<Box<dyn Any + Send + Sync>>,
    index: Option<Arc<JsonIndex>>,
    parts: Vec<(String, Arc<JsonIndex>)>,
    hashes: Vec<(String, FileHash)>,
    pub(super) errors: Vec<LoadError>,
    pub(super) names: RowNames,
    /// Whether the file loaded whole, as `Loading::broken` says.
    pub(super) whole: bool,
    /// Whether it lacks a value, its own, its base's or its default file's to state.
    pub(super) gapped: bool,
}

/// A content file's row, as a load reads it.
pub(super) enum LoadedRow {
    Parsed(ParsedRow),
    /// One shared with what holds it beside the content that is made.
    Kept(Arc<dyn Any + Send + Sync>),
}

/// A row just read as its type.
pub(super) type ParsedRow = Box<dyn Any + Send + Sync>;

/// The rows of a list, each by its word.
pub(super) type WordedRows = Vec<(String, ParsedRow)>;

impl LoadedRow {
    fn row(&self) -> &dyn Any {
        match self {
            LoadedRow::Parsed(row) => row.as_ref(),
            LoadedRow::Kept(row) => row.as_ref(),
        }
    }
}

impl LoadedRow {
    /// `row`, read with `names` of the row of a list that `file` is: the one that stood, where that
    /// holds the same.
    fn of_list(
        loader: &dyn TableLoader,
        file: &FileKey,
        row: Arc<dyn Any + Send + Sync>,
        names: Option<&RowNames>,
        kept: Option<&KeptRows>,
    ) -> LoadedRow {
        let alike = kept.and_then(|kept| kept.alike(loader, file, row.as_ref(), names));
        LoadedRow::Kept(alike.unwrap_or(row))
    }
}

/// What a load does with a content file: parse it, or keep the row an earlier load read of it.
enum FileRead {
    /// With the row an earlier load read of the same, where it did, for that to stand in its place.
    Parsed(Box<ParsedFile>, Option<Arc<dyn Any + Send + Sync>>),
    Kept(KeptRow),
}

/// A file as a load hashes it.
struct HashedFile {
    file: String,
    /// Its hash, and whether the folder vouched for it.
    hashed: io::Result<(FileHash, bool)>,
    /// Every picture it draws with, where it is a model.
    pictures: Vec<String>,
}

/// The listing of a folder whose paths the folder tells apart, kept for the next load of the
/// same paths.
struct ListedPaths {
    paths: u64,
    listing: Arc<Listing>,
    errors: Vec<LoadError>,
}

/// What a load tells to be otherwise than in the content an earlier one made.
struct Apart {
    tables: HashSet<&'static str>,
    /// The rows of both, by their type's name and the id each goes by in its own.
    rows: RowIds,
    /// The rows the earlier load told something of, by the step that told it, and with each those that
    /// failed there.
    told: HashMap<Option<LoadStep>, RowIds>,
    failed: RowIds,
}

/// What differs from the content that stood before, where content follows its files.
struct Differing {
    /// The rows to work out again and those that are gone, by their type's name and their id.
    touched: RowIds,
    /// The files of the rows read again, and the media files that differ.
    read_again: HashSet<FileKey>,
    media: HashSet<String>,
    /// The types whose files keep lists of rows.
    lists: HashSet<&'static str>,
}

impl Differing {
    fn any(&self, table: &str) -> bool {
        self.touched.contains_key(table)
    }

    fn touches(&self, table: &str, id: u32) -> bool {
        let touched = self.touched.get(table);
        touched.is_some_and(|touched| touched.contains(&id))
    }
}

pub struct ParseError {
    pub pointer: String,
    pub inner: serde_json::Error,
}

impl Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "at {}: {}", self.pointer, self.inner)
    }
}

impl From<serde_path_to_error::Error<serde_json::Error>> for ParseError {
    fn from(error: serde_path_to_error::Error<serde_json::Error>) -> ParseError {
        ParseError {
            pointer: pointer_of(error.path()),
            inner: error.into_inner(),
        }
    }
}
type ParseResult = Result<Box<dyn Any + Send + Sync>, ParseError>;

type ReadsWhole<'a> = Box<dyn Fn(&serde_json::Value) -> ParseResult + 'a>;

/// The scope of every content and media path `listing` holds, which the files it lists are read
/// in, each with the header `headers` gives for it, and of the rows of the lists by the names
/// `named` gives them.
pub(super) fn listing_scope(
    registry: &ContentRegistry,
    folder: &Arc<dyn ContentFolder>,
    listing: &Listing,
    headers: Vec<(String, Header)>,
    named: &ListedNames,
) -> ContentScope {
    let mut stated: HashMap<String, Header> = headers.into_iter().collect();
    let mut scope = ContentScope::new();
    for loader in registry.row_loaders() {
        let files = listing.paths_of(loader.name()).map(|path| {
            let header = stated.remove(path).unwrap_or_default();
            (path.to_owned(), header)
        });
        let table = ScopeTable {
            name: loader.name(),
            shape: loader.shape(),
            files: match loader.shape() {
                shape if shape.is_row() => named.of(loader.name()).cloned().unwrap_or_default(),
                _ => Arc::new(FileNames::new(files)),
            },
        };
        scope.insert_table(loader.row_type(), table);
    }
    scope.media(listing.media.clone());
    scope.bundles(registry.bundle_tables());
    scope.calling(ThingNames::new(folder.clone(), registry.read.clone()))
}

/// Every content file `listing` holds that may state a header.
pub(super) fn headed_files(registry: &ContentRegistry, listing: &Listing) -> Vec<String> {
    registry
        .row_loaders()
        .iter()
        .filter(|loader| loader.heads().any())
        .flat_map(|loader| listing.paths_of(loader.name()))
        .map(str::to_owned)
        .collect()
}

/// What content files are read with: the folder, what it holds and what lies under each file.
#[derive(Clone, Copy)]
pub(super) struct Reads<'r> {
    pub registry: &'r ContentRegistry,
    pub root: &'r Arc<dyn ContentFolder>,
    pub listing: &'r Listing,
    pub scope: &'r ContentScope,
    pub under: &'r Under,
}

impl Reads<'_> {
    /// The content file at `path` read, laid and parsed by `loader`, with the parts of its bundle,
    /// which content holds as `stood`.
    pub fn file(
        &self,
        loader: &dyn TableLoader,
        thorough: bool,
        path: &str,
        stood: Option<StoodRow>,
    ) -> ParsedFile {
        let (mut parsed, layers) = self.fields_laid(loader, path);
        if let Some((row, layers)) = parsed.row.as_mut().zip(layers) {
            let parts = self.listing.parts_of(path);
            let reader = Parts::new(path, parts, self.root, self.scope, thorough);
            let mut reader = reader.once_stood(stood);
            if let Some(base) = &layers.own.header.based_on {
                let parts = self.listing.parts_of(base);
                reader = reader.based_on(base, parts);
            }
            loader.read_parts(row.as_mut(), &mut reader);
            let read = reader.finish();
            let gapped = |error: &LoadError| error.problem.weight == Weight::Gap;
            if read.errors.iter().any(gapped) {
                parsed.gapped = true;
                parsed.row = None;
            }
            parsed.errors.extend(read.errors);
            parsed.parts.extend(read.indexes);
            parsed.hashes.extend(read.hashes);
            parsed.names.take_parts(read.names);
            parsed.whole &= read.whole;
        }
        parsed.names.told.clone_from(&parsed.errors);
        parsed
    }

    /// The fields of the content file at `path` read, laid and parsed by `loader`, without the parts of
    /// its bundle.
    pub fn fields(&self, loader: &dyn TableLoader, path: &str) -> ParsedFile {
        self.fields_laid(loader, path).0
    }

    fn fields_laid(&self, loader: &dyn TableLoader, path: &str) -> (ParsedFile, Option<Layers>) {
        let own = LayerFile::read(self.root.as_ref(), &fields_file(path), loader.heads());
        let own = Arc::new(own);
        let layers = match self.under.lay(loader, self.scope, path, own.clone()) {
            Ok(layers) => layers,
            Err(error) => {
                let mut parsed = ParsedFile::unread(&own);
                parsed.errors.extend(error.map(|error| *error));
                return (parsed, None);
            }
        };
        let name = self
            .registry
            .called(self.scope, loader.name(), path, &layers.value);
        let parsed = parse_laid(&layers, loader, &name, self.scope);
        (parsed, Some(layers))
    }
}

impl ParsedFile {
    /// A file no type read, for what `file` tells.
    fn unread(file: &LayerFile) -> ParsedFile {
        ParsedFile {
            row: None,
            index: file.index.clone(),
            parts: Vec::new(),
            hashes: Vec::new(),
            errors: file.errors.clone(),
            names: RowNames::default(),
            whole: false,
            gapped: false,
        }
    }
}

/// The fields `own` of a row of the rules, called `name`, read as their type: where each problem is
/// told from the row on.
pub(super) fn parse_listed(
    loader: &dyn TableLoader,
    name: &str,
    own: &serde_json::Value,
    scope: &ContentScope,
) -> ParsedFile {
    let own = LayerFile::of_text(RULES_FILE, &own.to_string(), Heads::default());
    let layers = Layers::of(loader, None, None, Arc::new(own));
    parse_laid(&layers, loader, name, scope)
}

/// The game's settings read, laid over the starter's and parsed by the registry's settings type.
pub(super) fn parse_settings(
    registry: &ContentRegistry,
    root: &dyn ContentFolder,
    scope: &ContentScope,
) -> ParsedFile {
    let heads = Heads::default();
    let own = Arc::new(LayerFile::read(root, SETTINGS_FILE, heads));
    let Some(loader) = registry.settings_loader() else {
        return ParsedFile::unread(&own);
    };
    if own.own.is_none() {
        return ParsedFile::unread(&own);
    }
    let default = LayerFile::read(root, &default_file(SETTINGS), heads);
    let layers = Layers::of(loader, Some(Arc::new(default)), None, own);
    parse_laid(&layers, loader, "The game", scope)
}

/// The fields of a thing called `name`, laid as `layers`, read as their type: no row where it lacks
/// a value, all else it holds held to its type all the same.
pub(super) fn parse_laid(
    layers: &Layers,
    laying: &dyn Laying,
    name: &str,
    scope: &ContentScope,
) -> ParsedFile {
    let mut parsed = ParsedFile::unread(&layers.own);
    parsed.names.placed = layers.placed();
    if layers.own.own.is_none() {
        return parsed;
    }
    let parse = |value: &serde_json::Value| laying.parse_own(value);
    let (mut lacks, lacking) = layers.lacks(laying);
    let read = (!lacking).then(|| with_content(scope.clone(), || parse(&layers.value)));
    // What a line lacks keeps its type from reading it, so a thing that reads lacks nothing there.
    if !matches!(read, Some((Ok(_), _))) {
        lacks.extend(layers.lacks_in_lines(laying));
    }
    if lacking || !lacks.is_empty() {
        parsed.gapped = true;
        for lack in layers.own_lacks(&lacks) {
            if let Some(problem) = lack.problem(name, laying.heads().based_on) {
                let (file, at) = layers.place(&lack.pointer);
                parsed.errors.push(LoadError {
                    file: file.to_owned(),
                    at,
                    problem,
                });
            }
        }
        let pieces = pieces(&layers.value, laying, &lacks);
        let (names, errors) = read_incomplete(layers, &pieces, scope, &parse);
        parsed.names.take_own(names);
        parsed.errors.extend(errors);
        return parsed;
    }
    let Some((result, read_scope)) = read else {
        return parsed;
    };
    match result {
        Ok(row) => {
            parsed.row = Some(row);
            parsed.names.take_own(RowNames::of(&read_scope));
            parsed.whole = !names_missing_files(read_scope.leaves());
            let probe =
                |pointers: &[&str]| reads_references(scope, &layers.value, pointers, &parse);
            let leaves = placed(
                read_scope.leaves(),
                || layers.strings(),
                || layers.keys(),
                |leaf| leaf.problem.is_some(),
                probe,
            );
            let errors = leaves
                .into_iter()
                .filter_map(|(leaf, found)| layered_error(layers, leaf, found));
            parsed.errors.extend(errors);
        }
        Err(error) => parsed.errors.push(laid_error(layers, &error)),
    }
    parsed
}

/// What is wrong with `leaf`, at the file of `layers` that states it.
fn layered_error(
    layers: &Layers,
    leaf: &Leaf,
    found: Option<(Layer, &IndexedValue)>,
) -> Option<LoadError> {
    let layer = found.map_or(Layer::Own, |(layer, _)| layer);
    Some(LoadError {
        file: layers.placed_in(layer).to_owned(),
        at: found.map_or(ErrorPlace::WholeFile, |(_, value)| value.place()),
        problem: leaf.reported()?,
    })
}

/// What keeps the laid value from being read as its type, at the file that states it.
fn laid_error(layers: &Layers, error: &ParseError) -> LoadError {
    let (file, at) = layers.place(&error.pointer);
    LoadError {
        file: file.to_owned(),
        at,
        problem: shape_problem(error),
    }
}

/// `value`, fields that lack what `lacks` tells, in the pieces their type can be asked to read: all
/// but the lines that lack a value, and each of those with the rest, for what it holds beside.
fn pieces(value: &serde_json::Value, laying: &dyn Laying, lacks: &[Lack]) -> Vec<WithoutLines> {
    let lines: BTreeSet<&str> = lacks
        .iter()
        .filter_map(|lack| lack.line.as_deref())
        .collect();
    let without = WithoutLines::of(value, lines.iter().copied());
    let typable = match without.value.as_object() {
        Some(fields) => laying
            .lays()
            .typable(fields)
            .into_iter()
            .map(serde_json::Value::Object)
            .collect(),
        None => vec![without.value.clone()],
    };
    let mut pieces: Vec<WithoutLines> = typable
        .into_iter()
        .map(|value| WithoutLines {
            value,
            lines: without.lines.clone(),
            stops: false,
        })
        .collect();
    pieces.extend(lines.iter().map(|line| {
        let others = lines.iter().filter(|other| !within(line, other));
        WithoutLines {
            stops: true,
            ..WithoutLines::of(value, others.copied())
        }
    }));
    pieces
}

/// The fields of a thing without some lines of its lists, which knows where each value it still
/// holds was.
pub(super) struct WithoutLines {
    pub value: serde_json::Value,
    /// Every line taken out, by the pointer it had, the outermost alone where one held another.
    lines: Vec<String>,
    /// Whether it still holds a line that lacks a value, which its type goes no further than.
    stops: bool,
}

impl WithoutLines {
    fn whole(value: serde_json::Value) -> WithoutLines {
        WithoutLines {
            value,
            lines: Vec::new(),
            stops: false,
        }
    }

    pub fn of<'p>(
        value: &serde_json::Value,
        lines: impl IntoIterator<Item = &'p str>,
    ) -> WithoutLines {
        let mut taken: Vec<String> = Vec::new();
        for line in lines {
            if !taken.iter().any(|known| within(line, known)) {
                taken.retain(|known| !within(known, line));
                taken.push(line.to_owned());
            }
        }
        let mut whole = WithoutLines::whole(value.clone());
        for line in taken {
            if let Some(at) = whole.now_at(&line) {
                take(&mut whole.value, &at);
                whole.lines.push(line);
            }
        }
        whole
    }

    /// Where what was at `pointer` is now.
    fn now_at(&self, pointer: &str) -> Option<String> {
        if self.lines.iter().any(|line| within(pointer, line)) {
            return None;
        }
        let parts = pointer.split('/').skip(1);
        let mut was = String::new();
        let mut now = String::new();
        for part in parts {
            let before = self.before(&was, |line| part.parse().is_ok_and(|at: usize| line < at));
            was = format!("{was}/{part}");
            now = match part.parse::<usize>() {
                Ok(at) if before > 0 => format!("{now}/{}", at - before),
                _ => format!("{now}/{part}"),
            };
        }
        Some(now)
    }

    /// Where what is at `pointer` was.
    pub fn was_at(&self, pointer: &str) -> String {
        let mut was = String::new();
        for part in pointer.split('/').skip(1) {
            let at = part.parse::<usize>().ok().map(|now| {
                let mut at = now;
                while now + self.before(&was, |line| line <= at) > at {
                    at += 1;
                }
                at
            });
            was = match at {
                Some(at) => format!("{was}/{at}"),
                None => format!("{was}/{part}"),
            };
        }
        was
    }

    /// How many lines taken out of the list that was at `list` `counts` counts.
    fn before(&self, list: &str, counts: impl Fn(usize) -> bool) -> usize {
        self.lines
            .iter()
            .filter_map(|line| line.rsplit_once('/'))
            .filter(|(parent, at)| *parent == list && at.parse().is_ok_and(&counts))
            .count()
    }
}

/// Takes the value at `pointer` out of the object or the list that holds it.
fn take(value: &mut serde_json::Value, pointer: &str) -> bool {
    let Some((parent, key)) = pointer.rsplit_once('/') else {
        return false;
    };
    match value.pointer_mut(parent) {
        Some(serde_json::Value::Object(fields)) => fields.shift_remove(&unescape(key)).is_some(),
        Some(serde_json::Value::Array(items)) => match key.parse::<usize>() {
            Ok(at) if at < items.len() => {
                items.remove(at);
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// What reading fields that lack some value finds.
/// Everything wrong with fields besides what they lack, which the schema tells: a type reads every
/// key of an object before it says one is missing, so each of `pieces` is read as far as it goes.
fn read_incomplete(
    layers: &Layers,
    pieces: &[WithoutLines],
    scope: &ContentScope,
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
) -> (RowNames, Vec<LoadError>) {
    let mut errors = Vec::new();
    let mut leaves: Vec<Leaf> = Vec::new();
    let failed = read_pieces(layers, pieces, scope, parse, |leaf, found| {
        errors.extend(layered_error(layers, leaf, found));
        leaves.push(leaf.clone());
    });
    errors.extend(
        failed
            .iter()
            .map(|error| laid_error(layers, error))
            .filter(|error| error.problem.rule != MISSING_FIELD),
    );
    (RowNames::of_incomplete(&leaves), errors)
}

/// Reads each of `pieces`, telling `met` each reference once with where it is stated, and gives
/// what kept each from being read whole.
fn read_pieces<'l>(
    layers: &'l Layers,
    pieces: &[WithoutLines],
    scope: &ContentScope,
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
    mut met: impl FnMut(&Leaf, Option<(Layer, &'l IndexedValue)>),
) -> Vec<ParseError> {
    let mut failed = Vec::new();
    let mut told: HashSet<(Layer, &'l str, bool, Option<ThingRef>)> = HashSet::new();
    for (at, piece) in pieces.iter().enumerate() {
        let (result, read) = with_content(scope.clone(), || parse(&piece.value));
        let failure = result.err().filter(|_| !piece.stops);
        failed.extend(failure.map(|error| ParseError {
            pointer: piece.was_at(&error.pointer),
            ..error
        }));
        let now_at = |pointer: &str| {
            let now = piece.now_at(pointer)?;
            piece.value.pointer(&now).is_some().then_some(now)
        };
        let there = |stated: Vec<(Layer, &'l IndexedValue)>| {
            let stated = stated.into_iter();
            let there = stated.filter(|(_, value)| now_at(&value.pointer).is_some());
            there.collect::<Vec<_>>()
        };
        let probe = |pointers: &[&str]| {
            let now: Vec<String> = pointers.iter().filter_map(|at| now_at(at)).collect();
            let now: Vec<&str> = now.iter().map(String::as_str).collect();
            met_references(scope, piece, &now, parse)
                .iter()
                .map(|met| piece.was_at(met))
                .collect()
        };
        let written = || there(layers.strings());
        let keys = || there(layers.keys());
        for (leaf, found) in placed(read.leaves(), written, keys, |_| true, probe) {
            let new = match found {
                Some((layer, string)) => {
                    let named = leaf.in_text.as_ref().map(|in_text| in_text.thing.clone());
                    told.insert((layer, &string.pointer, string.key, named))
                }
                None => at == 0,
            };
            if new {
                met(leaf, found);
            }
        }
    }
    failed
}

/// What a default file states, held to what a default file may: each problem it has as one.
fn check_default(
    laying: &dyn Laying,
    root: &dyn ContentFolder,
    scope: &ContentScope,
) -> DefaultRead {
    let file = default_file(laying.name());
    let mut read = LayerFile::read(root, &file, Heads::default());
    let mut errors = std::mem::take(&mut read.errors);
    let index = read.index.clone();
    let mut media = Vec::new();
    if let Some(fields) = read.own.as_mut().and_then(serde_json::Value::as_object_mut) {
        for (key, _) in [(ID, laying.heads().id), (BASED_ON, laying.heads().based_on)]
            .into_iter()
            .filter(|(_, may)| *may)
        {
            if fields.shift_remove(key).is_some() {
                errors.push(LoadError {
                    file: file.clone(),
                    at: index_place(index.as_deref(), &format!("/{key}")),
                    problem: default_heads(key),
                });
            }
        }
    }
    let there = read.index.is_some();
    if there && read.fields().is_none() && errors.is_empty() {
        let layers = Layers::of(laying, None, None, Arc::new(read));
        let (result, _) = with_content(scope.clone(), || laying.parse_own(&layers.value));
        errors.extend(result.err().map(|error| laid_error(&layers, &error)));
        return DefaultRead {
            index,
            errors,
            media,
        };
    }
    if there && read.fields().is_none() {
        return DefaultRead {
            index,
            errors,
            media,
        };
    }
    let fields = read.fields().cloned().unwrap_or_default();
    let faults = laying.lays().faults(&fields);
    let kind = laying.name();
    let of_essential = faults
        .essential
        .iter()
        .map(|pointer| (pointer, default_states(kind, pointer)));
    let of_lacking = faults
        .lacking
        .iter()
        .map(|pointer| (pointer, default_lacks(&file, pointer)));
    errors.extend(
        of_essential
            .chain(of_lacking)
            .map(|(pointer, problem)| LoadError {
                file: file.clone(),
                at: index_place(index.as_deref(), pointer),
                problem,
            }),
    );
    if there {
        let layers = Layers::of(laying, None, None, Arc::new(read));
        let pieces = pieces(&layers.value, laying, &default_lines(laying, &layers.value));
        let parse = |value: &serde_json::Value| laying.parse_own(value);
        let (names, wrong) = read_incomplete(&layers, &pieces, scope, &parse);
        errors.extend(wrong);
        media = names.media().cloned().collect();
    }
    DefaultRead {
        index,
        errors,
        media,
    }
}

/// The lines of a default file's lists that lack what only a thing's own line can state, which one
/// that others are laid over may.
fn default_lines(laying: &dyn Laying, fields: &serde_json::Value) -> Vec<Lack> {
    let Some(fields) = fields.as_object() else {
        return Vec::new();
    };
    let mut lines = laying.lays().lacks_in_lines(fields);
    lines.retain(|lack| lack.essential);
    lines
}

struct DefaultRead {
    index: Option<Arc<JsonIndex>>,
    errors: Vec<LoadError>,
    /// Every media file it names, as far as it names files there are.
    media: Vec<String>,
}

fn index_place(index: Option<&JsonIndex>, pointer: &str) -> ErrorPlace {
    let position = index.and_then(|index| index.position(pointer));
    position.map_or(ErrorPlace::WholeFile, |(line, column)| ErrorPlace::Json {
        line,
        column,
        pointer: pointer.to_owned(),
    })
}

/// Whether `leaves` name a content file that isn't there.
pub(super) fn names_missing_files(leaves: &[Leaf]) -> bool {
    leaves
        .iter()
        .any(|leaf| is_id(leaf) && leaf.problem.is_some())
}

/// Whether `leaf` is an id of what reads it, which a thing named in a text is not: the text is whole
/// words, whatever becomes of the thing.
fn is_id(leaf: &Leaf) -> bool {
    matches!(leaf.kind, LeafKind::Row(_)) && leaf.in_text.is_none()
}

pub fn reference_errors(
    file: &str,
    leaves: &[Leaf],
    index: &JsonIndex,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<LoadError> {
    let written = || index.strings().iter().map(|string| ((), string)).collect();
    let keys = || index.keys().map(|key| ((), key)).collect();
    placed(leaves, written, keys, |leaf| leaf.problem.is_some(), probe)
        .into_iter()
        .filter_map(|(leaf, found)| {
            Some(LoadError {
                file: file.to_owned(),
                at: found.map_or(ErrorPlace::WholeFile, |((), value)| value.place()),
                problem: leaf.reported()?,
            })
        })
        .collect()
}

/// Strings a file or several hold, each beside what tells its file.
type Written<'i, In> = Vec<(In, &'i IndexedValue)>;

/// How a leaf is written: as the whole of a string, or among the words of a text.
#[derive(PartialEq, Eq, Hash)]
enum WrittenAs<'w> {
    Whole(&'w str),
    InText(ThingRef),
}

impl<'w> WrittenAs<'w> {
    fn of(leaf: &'w Leaf) -> WrittenAs<'w> {
        match &leaf.in_text {
            Some(in_text) => WrittenAs::InText(in_text.thing.clone()),
            None => WrittenAs::Whole(&leaf.value),
        }
    }
}

/// Where each leaf is written: an occurrence of its value. The parse may meet the leaves in another
/// order than the file has them (flattened fields are read in declaration order), so leaves are
/// matched to occurrences per value. When a value is written in more places than it is read as a
/// reference (a script node named like a quest), `probe` tells which of those places are
/// references, all in one go. Only the leaves `needed` picks are placed. `written` gives every string
/// the leaves may be written as, each beside what tells its file, asked for only where one is: telling
/// where all of a file's strings stand costs more than reading it. What no string is left for is a
/// key of a map, among `keys`.
fn placed<'a, 'i, In: Copy>(
    leaves: &'a [Leaf],
    written: impl FnOnce() -> Written<'i, In>,
    keys: impl FnOnce() -> Written<'i, In>,
    needed: impl Fn(&Leaf) -> bool,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<(&'a Leaf, Option<(In, &'i IndexedValue)>)> {
    if !leaves.iter().any(&needed) {
        return leaves.iter().map(|leaf| (leaf, None)).collect();
    }
    let in_texts = leaves.iter().any(|leaf| leaf.in_text.is_some());
    let mut occurrences: HashMap<WrittenAs<'_>, Written<'i, In>> = HashMap::new();
    for (within, value) in written() {
        let Some(string) = value.string.as_deref() else {
            continue;
        };
        if in_texts {
            for (_, thing) in references_in(string) {
                let named = occurrences.entry(WrittenAs::InText(thing)).or_default();
                named.push((within, value));
            }
        }
        let whole = occurrences.entry(WrittenAs::Whole(string)).or_default();
        whole.push((within, value));
    }
    let mut by_value: HashMap<WrittenAs<'_>, Vec<usize>> = HashMap::new();
    for (at, leaf) in leaves.iter().enumerate() {
        by_value.entry(WrittenAs::of(leaf)).or_default().push(at);
    }
    let groups: Vec<(Vec<usize>, Written<'i, In>)> = by_value
        .into_iter()
        .filter(|(_, read)| read.iter().any(|&at| needed(&leaves[at])))
        .map(|(value, read)| (read, occurrences.remove(&value).unwrap_or_default()))
        .collect();
    let ambiguous: Vec<&str> = groups
        .iter()
        .filter(|(read, written)| written.len() > read.len())
        .flat_map(|(_, written)| written.iter().map(|(_, place)| place.pointer.as_str()))
        .collect();
    let references = if ambiguous.is_empty() {
        HashSet::new()
    } else {
        probe(&ambiguous)
    };
    let mut found: Vec<Option<(In, &'i IndexedValue)>> = vec![None; leaves.len()];
    for (read, written) in groups {
        let places = if written.len() > read.len() {
            let probed: Vec<(In, &IndexedValue)> = written
                .iter()
                .copied()
                .filter(|(_, place)| references.contains(&place.pointer))
                .collect();
            if probed.is_empty() { written } else { probed }
        } else {
            written
        };
        for (at, place) in read.into_iter().zip(places) {
            found[at] = Some(place);
        }
    }
    let unplaced = |at: &usize| {
        let leaf = &leaves[*at];
        found[*at].is_none() && leaf.in_text.is_none() && needed(leaf)
    };
    let unplaced: Vec<usize> = (0..leaves.len()).filter(unplaced).collect();
    if !unplaced.is_empty() {
        let mut named: HashMap<&str, Written<'i, In>> = HashMap::new();
        for (within, key) in keys().into_iter().rev() {
            if let Some(name) = key.string.as_deref() {
                named.entry(name).or_default().push((within, key));
            }
        }
        for at in unplaced {
            found[at] = named.get_mut(&*leaves[at].value).and_then(Vec::pop);
        }
    }
    leaves.iter().zip(found).collect()
}

/// Which of `pointers` in `value` the parse reads as a reference: each place is given a marker of
/// its own and the whole is parsed once, a place whose marker the parse refuses put back as it was
/// and the rest parsed again.
pub(super) fn reads_references(
    scope: &ContentScope,
    value: &serde_json::Value,
    pointers: &[&str],
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
) -> HashSet<String> {
    let mut probed = value.clone();
    let mut markers: HashMap<String, &str> = HashMap::new();
    for (index, pointer) in pointers.iter().enumerate() {
        if let Some(slot) = probed.pointer_mut(pointer) {
            let marker = format!("\u{1}probe{index}");
            let names = slot
                .as_str()
                .is_some_and(|text| !references_in(text).is_empty());
            *slot = serde_json::Value::String(if names {
                ThingRef::to(&*marker).written()
            } else {
                marker.clone()
            });
            markers.insert(marker, pointer);
        }
    }
    loop {
        let (result, read) = with_content(scope.clone(), || parse(&probed));
        let Err(error) = result else {
            return read
                .leaves()
                .iter()
                .filter_map(|leaf| markers.get(&leaf.value))
                .map(|pointer| (*pointer).to_owned())
                .collect();
        };
        let refused: Vec<String> = markers
            .iter()
            .filter(|(_, pointer)| within(pointer, &error.pointer))
            .map(|(marker, _)| marker.clone())
            .collect();
        if refused.is_empty() {
            return HashSet::new();
        }
        for marker in refused {
            let pointer = markers.remove(&marker).expect("a refused marker");
            if let (Some(slot), Some(original)) =
                (probed.pointer_mut(pointer), value.pointer(pointer))
            {
                *slot = original.clone();
            }
        }
    }
}

/// [`reads_references`] of a value its type never reads whole, for want of some of it: those of
/// `pointers` the type meets as a reference before it stops.
fn met_references(
    scope: &ContentScope,
    piece: &WithoutLines,
    pointers: &[&str],
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
) -> HashSet<String> {
    let stops =
        |error: &ParseError| piece.stops || message_of(&error.inner).starts_with(MISSING_FIELD);
    reads_references(
        scope,
        &piece.value,
        pointers,
        &|probed| match parse(probed) {
            Err(error) if stops(&error) => Ok(Box::new(())),
            read => read,
        },
    )
}

/// Whether `pointer` is `node` or lies inside it.
pub(super) fn within(pointer: &str, node: &str) -> bool {
    pointer
        .strip_prefix(node)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn pointer_of(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    let mut pointer = String::new();
    for segment in path.iter() {
        match segment {
            Segment::Seq { index } => {
                pointer.push('/');
                pointer.push_str(&index.to_string());
            }
            Segment::Map { key } => {
                pointer.push('/');
                pointer.push_str(&escape(key));
            }
            Segment::Enum { .. } | Segment::Unknown => {}
        }
    }
    pointer
}

pub(super) fn shape_error(file: &str, error: &ParseError, index: &JsonIndex) -> LoadError {
    use serde_json::error::Category;
    let inner = &error.inner;
    let pointer = error.pointer.clone();
    let message = message_of(inner);
    if matches!(
        inner.classify(),
        Category::Syntax | Category::Eof | Category::Io
    ) {
        return LoadError {
            file: file.to_owned(),
            at: ErrorPlace::Json {
                line: inner.line().max(1),
                column: inner.column().max(1),
                pointer: pointer.clone(),
            },
            problem: ContentProblem::new(
                INVALID_JSON,
                message,
                "one JSON object: no comments, no trailing commas",
            ),
        };
    }
    let again = index
        .repeated()
        .filter(|_| message.ends_with(TWICE))
        .map(IndexedValue::place);
    let at = again.unwrap_or_else(|| {
        let (line, column) = index
            .position(&pointer)
            .unwrap_or((inner.line().max(1), inner.column().max(1)));
        ErrorPlace::Json {
            line,
            column,
            pointer: pointer.clone(),
        }
    });
    LoadError {
        file: file.to_owned(),
        at,
        problem: classify_shape(&message),
    }
}

/// What is wrong with a value that didn't parse as its type.
pub fn shape_problem(error: &ParseError) -> ContentProblem {
    classify_shape(&message_of(&error.inner))
}

/// The rule a value breaks that lacks a field its type needs, as a type words it too.
const MISSING_FIELD: &str = "missing field";

fn message_of(error: &serde_json::Error) -> String {
    let message = error.to_string();
    message
        .split(" at line ")
        .next()
        .unwrap_or(&message)
        .to_owned()
}

fn classify_shape(message: &str) -> ContentProblem {
    if let Some(name) = message.strip_suffix(TWICE) {
        return ContentProblem::new("stated twice", name, "each name once");
    }
    if let Some(rest) = message.strip_prefix("missing field `") {
        let field = rest.trim_end_matches('`');
        return ContentProblem::new(
            MISSING_FIELD,
            format!("no field {field}"),
            format!("{} {field} field", article(field)),
        );
    }
    if let Some(rest) = message.strip_prefix("duplicate field `") {
        let field = rest.trim_end_matches('`');
        return ContentProblem::new(
            "duplicate field",
            format!("{field} twice"),
            format!("{field} once"),
        );
    }
    if let Some(rest) = message.strip_prefix("unknown field `") {
        let (field, options) = split_options(rest);
        let nearest = nearest(&options, field);
        return ContentProblem::new(
            "unknown field",
            format!("{field:?}"),
            expected_options("a field", &options),
        )
        .near(nearest.map(|f| format!("{f:?}")));
    }
    if let Some(rest) = message.strip_prefix("unknown variant `") {
        let (variant, options) = split_options(rest);
        let nearest = nearest(&options, variant);
        return ContentProblem::new(
            "unknown variant",
            format!("{variant:?}"),
            expected_options("a variant", &options),
        )
        .near(nearest.map(|v| format!("{v:?}")));
    }
    if let Some(rest) = message
        .strip_prefix("invalid type: ")
        .or_else(|| message.strip_prefix("invalid value: "))
        .or_else(|| message.strip_prefix("invalid length "))
    {
        let (found, expected) = rest
            .split_once(", expected ")
            .unwrap_or((rest, "another value"));
        return ContentProblem::new("wrong type", found, expected);
    }
    if let Some(rest) = message.strip_prefix("data did not match any variant of untagged enum ") {
        return ContentProblem::new(
            "wrong type",
            "a value of another shape",
            format!("a {rest} value"),
        );
    }
    ContentProblem::new("wrong type", message, "a value of the field's type")
}

fn split_options(rest: &str) -> (&str, Vec<String>) {
    let (name, tail) = rest.split_once('`').unwrap_or((rest, ""));
    let options = tail
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect();
    (name, options)
}

fn expected_options(what: &str, options: &[String]) -> String {
    if options.is_empty() {
        format!("{what} the type has")
    } else if options.len() <= 12 {
        format!("one of {}", options.join(", "))
    } else {
        format!("{what} the type has ({} of them)", options.len())
    }
}

/// How the fields of a type of file are read, whatever the file is: a content file, a default file
/// or the game's settings.
pub(super) trait Laying: Send + Sync {
    fn name(&self) -> &'static str;
    /// What a file states beside the type's own fields.
    fn heads(&self) -> Heads;
    fn defaulted(&self) -> bool;
    fn lays(&self) -> &Lays;
    /// `value`, the type's own fields of a file, read as the type.
    fn parse_own(&self, value: &serde_json::Value) -> ParseResult;
    /// What a file based on another takes of it, as [`ContentFile::lent`] tells.
    fn lent(
        &self,
        _base: &serde_json::Map<String, serde_json::Value>,
        _own: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        None
    }

    /// The files of a thing laid over one another, the lowest first, with what its type lays its
    /// own way.
    fn lay(&self, layers: Vec<(Layer, &serde_json::Map<String, serde_json::Value>)>) -> Laid {
        self.lays().lay(layers)
    }

    /// Takes out of `own`, what a file that states `stated` now is about to state, what
    /// [`Laying::lay`] lays there from the fields of the type's default file by itself.
    fn unlay(
        &self,
        _default: &serde_json::Map<String, serde_json::Value>,
        _stated: &serde_json::Map<String, serde_json::Value>,
        _own: &mut serde_json::Map<String, serde_json::Value>,
    ) {
    }

    /// Tells in `under` what [`Laying::lay`] lays under each line of the lists of `laid`, as
    /// [`ContentFile::lines_under`] tells.
    fn lines_under(
        &self,
        _default: &serde_json::Map<String, serde_json::Value>,
        _laid: &serde_json::Map<String, serde_json::Value>,
        _under: &mut Laid,
    ) -> Vec<String> {
        Vec::new()
    }

    /// Whether anything can lie under a file.
    fn laid(&self) -> bool {
        self.heads().based_on || self.defaulted()
    }
}

pub(super) trait TableLoader: Laying {
    fn row_type(&self) -> TypeId;
    fn one(&self) -> &'static str;
    fn shape(&self) -> FileShape;
    fn parts(&self) -> &'static [PartSpec];
    fn written_parts(&self) -> &'static [PartSpec];
    fn streamed_parts(&self) -> &'static [PartSpec];
    fn part_shapes(&self, settings: &SchemaSettings) -> BTreeMap<String, serde_json::Value>;
    fn schema(&self, settings: &SchemaSettings) -> serde_json::Value;
    fn picked_from_table(&self) -> bool;
    fn saved(&self) -> bool;
    fn ordered(&self) -> bool;
    fn read_parts(&self, row: &mut (dyn Any + Send + Sync), parts: &mut Parts);
    fn finish(
        &self,
        files: Arc<FileNames>,
        rows: Vec<(String, LoadedRow)>,
        builder: &mut ContentBuilder,
    );
    /// What is wrong with each row by itself, or with those of the ids `only`.
    fn check_rows(
        &self,
        content: &Content,
        only: Option<&HashSet<u32>>,
        errors: &mut Vec<RowErrors>,
    );
    /// Whether `row` breaks a rule of its type, asked in the scope it was read in.
    fn breaks_a_rule(&self, row: &dyn Any) -> bool;
    /// The rows of the list `row` keeps, each by its word: none for a type that keeps none.
    fn rows_of(&self, row: &dyn Any) -> WordedRows;
    /// Every row the rules list of the type, as their list keeps it: none for any other type.
    fn listed(&self, content: &Content) -> io::Result<Vec<serde_json::Value>>;
    fn write_rows(
        &self,
        content: &Content,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()>;
    fn write_row(
        &self,
        row: &dyn Any,
        path: &str,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()>;
    /// The fields of `row` alone, as [`TableLoader::write_row`] writes them.
    fn write_fields(
        &self,
        row: &dyn Any,
        path: &str,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()>;
    /// The fields of `row` as JSON, written in the scope this is called in.
    fn to_json(&self, row: &dyn Any) -> serde_json::Result<serde_json::Value>;
    /// What the fields of `row`, read in `scope`, name by themselves: none where they don't read again.
    fn named_by(&self, row: &dyn Any, scope: &ContentScope) -> Option<RowNames>;
}

/// What is wrong with one content file on its own.
pub(super) struct RowErrors {
    row: FileKey,
    file: String,
    /// Where in `file` its fields are.
    at: String,
    check: RowCheck,
}

/// What each content file written states of its own.
pub(super) enum States<'s> {
    /// All of it, in a file laid over nothing.
    Whole,
    /// What it states now and what changed, as `Stated` of the file at a path tells: all of it
    /// where there is none.
    Own(&'s dyn Fn(&dyn Laying, &str) -> Option<Stated>),
}

/// What a content file states before it is written again.
pub(super) struct Stated {
    pub header: Header,
    pub own: serde_json::Map<String, serde_json::Value>,
    pub lower: Laid,
    /// The default file it is laid over.
    pub default: Option<Arc<LayerFile>>,
    /// How it was laid, as its type writes it, where what is written may differ from that.
    pub before: Option<serde_json::Map<String, serde_json::Value>>,
    /// Whether what is written is what the file was read as.
    pub unchanged: bool,
}

impl Stated {
    /// What `layers` state, for a file about to be written with what it was read as.
    pub fn of(layers: &Layers, laying: &dyn Laying) -> Option<Stated> {
        Some(Stated {
            header: layers.own.header.clone(),
            own: layers.own.fields()?.clone(),
            lower: layers.lower(laying),
            default: layers.default.clone(),
            before: None,
            unchanged: true,
        })
    }

    /// `after`, the fields of the file as its type writes them, without what goes on being stated
    /// under it.
    fn own_of(&self, laying: &dyn Laying, after: serde_json::Value) -> serde_json::Value {
        let serde_json::Value::Object(after) = after else {
            return after;
        };
        let before = if self.unchanged {
            Some(&after)
        } else {
            self.before.as_ref()
        };
        let lays = laying.lays();
        let mut own = lays.own_after(&self.own, &self.lower, before, &after);
        if let Some(default) = self.default.as_ref().and_then(|default| default.fields()) {
            laying.unlay(default, &self.own, &mut own);
        }
        serde_json::Value::Object(own)
    }
}

/// The schema settings every shape is worked out in, shared with the tools that work out shapes
/// of their own, so theirs read as the registry's do.
pub fn shape_settings() -> SchemaSettings {
    SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true)
}

/// The schema of `T` with every subschema written out where it is used.
pub(super) fn type_schema<T: JsonSchema>() -> Schema {
    settings_schema::<T>(&shape_settings())
}

fn shape_of<T: JsonSchema>(settings: &SchemaSettings) -> serde_json::Value {
    settings_schema::<T>(settings).to_value()
}

fn settings_schema<T: JsonSchema>(settings: &SchemaSettings) -> Schema {
    settings
        .clone()
        .into_generator()
        .into_root_schema_for::<T>()
}

/// Writes the fields of `row`, the content file at `path`, into the file that keeps them, stating
/// the identity it goes by in the scope written in, where that is not the path it is written for.
fn write_fields<Row: ContentFile>(
    laying: &dyn Laying,
    (row, code): (&Row, Option<&str>),
    path: &str,
    states: &States,
    writer: &mut FileWriter,
) -> io::Result<()> {
    let file = fields_file(path);
    if !writer.wants(&file) {
        return Ok(());
    }
    let stated = match states {
        States::Own(stated) if laying.laid() => stated(laying, path),
        _ => None,
    };
    let headed = |based_on: Option<String>| {
        in_scope(|scope| {
            let identity = scope.identity_at(path)?;
            let based_on = based_on.map(|base| scope.written(&base));
            Some(Filed::of(&scope.written(path), identity, based_on, ()))
        })
        .flatten()
        .unwrap_or(Filed::unstated(()))
    };
    let filed = match stated {
        Some(stated) => {
            let own = stated.own_of(laying, super::serial::json_of(row)?);
            headed(stated.header.based_on).with_own(own)
        }
        None => headed(None).with_own(super::serial::json_of(row)?),
    };
    let mut fields = serde_json::to_vec_pretty(&filed)?;
    fields.push(b'\n');
    match with_fields(&file, code.unwrap_or_default(), &fields) {
        Some(bytes) => writer.file(&file, &bytes),
        None => Ok(()),
    }
}

struct RowLoader<Row> {
    parts: Option<BundleParts<Row>>,
    /// The rows of the list a file of the type keeps, each by its word.
    rows: Option<fn(&Row) -> WordedRows>,
    lays: OnceLock<Lays>,
    marker: PhantomData<fn() -> Row>,
}

struct BundleParts<Row> {
    specs: &'static [PartSpec],
    written: &'static [PartSpec],
    streamed: &'static [PartSpec],
    read: fn(&mut Row, &mut Parts),
    write: fn(&Row, &str, &mut FileWriter) -> io::Result<()>,
    shapes: fn(&SchemaSettings) -> BTreeMap<&'static str, serde_json::Value>,
    code: fn(&Row) -> Option<&str>,
}

impl<Row: ContentFile> Laying for RowLoader<Row> {
    fn name(&self) -> &'static str {
        Row::TABLE
    }

    fn lay(&self, layers: Vec<(Layer, &serde_json::Map<String, serde_json::Value>)>) -> Laid {
        let default = layers.iter().find(|(layer, _)| *layer == Layer::Default);
        let default = default.map(|(_, fields)| *fields);
        let mut laid = self.lays().lay(layers);
        if let Some(default) = default {
            Row::lay_lines(default, &mut laid);
        }
        laid
    }

    fn unlay(
        &self,
        default: &serde_json::Map<String, serde_json::Value>,
        stated: &serde_json::Map<String, serde_json::Value>,
        own: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        Row::unlay_lines(default, stated, own);
    }

    fn lines_under(
        &self,
        default: &serde_json::Map<String, serde_json::Value>,
        laid: &serde_json::Map<String, serde_json::Value>,
        under: &mut Laid,
    ) -> Vec<String> {
        Row::lines_under(default, laid, under)
    }

    fn heads(&self) -> Heads {
        // A row of a list states what it goes by among its own fields.
        if matches!(Row::SHAPE, FileShape::RowOf(_)) {
            return Heads::default();
        }
        Heads {
            id: Row::SAVED,
            based_on: Row::BASED,
        }
    }

    fn defaulted(&self) -> bool {
        Row::DEFAULTED
    }

    fn lays(&self) -> &Lays {
        self.lays
            .get_or_init(|| Lays::of(settings_schema::<Row>(&SchemaSettings::draft2020_12())))
    }

    fn lent(
        &self,
        base: &serde_json::Map<String, serde_json::Value>,
        own: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        Row::lent(base, own)
    }

    fn parse_own(&self, value: &serde_json::Value) -> ParseResult {
        Row::parse(value).map(|row| {
            row.read_held();
            Box::new(row) as Box<dyn Any + Send + Sync>
        })
    }
}

impl<Row: ContentFile> TableLoader for RowLoader<Row> {
    fn row_type(&self) -> TypeId {
        TypeId::of::<Row>()
    }

    fn one(&self) -> &'static str {
        Row::ONE
    }

    fn shape(&self) -> FileShape {
        Row::SHAPE
    }

    fn parts(&self) -> &'static [PartSpec] {
        self.parts.as_ref().map_or(&[], |parts| parts.specs)
    }

    fn written_parts(&self) -> &'static [PartSpec] {
        self.parts.as_ref().map_or(&[], |parts| parts.written)
    }

    fn streamed_parts(&self) -> &'static [PartSpec] {
        self.parts.as_ref().map_or(&[], |parts| parts.streamed)
    }

    fn part_shapes(&self, settings: &SchemaSettings) -> BTreeMap<String, serde_json::Value> {
        self.parts.as_ref().map_or_else(BTreeMap::new, |parts| {
            (parts.shapes)(settings)
                .into_iter()
                .map(|(name, shape)| (name.to_owned(), shape))
                .collect()
        })
    }

    fn schema(&self, settings: &SchemaSettings) -> serde_json::Value {
        let heads = self.heads();
        if Row::SHAPE == FileShape::Row {
            let shape = settings_schema::<Worded<Row>>(settings);
            let shape = described_as(shape, &settings_schema::<Row>(settings));
            let unstated: &[SchemaMark] = if heads.id {
                &[]
            } else {
                &[SchemaMark::Identity]
            };
            return without(shape, unstated).to_value();
        }
        if !heads.any() {
            return shape_of::<Row>(settings);
        }
        let unstated: Vec<SchemaMark> = [
            (SchemaMark::Identity, heads.id),
            (SchemaMark::Base, heads.based_on),
        ]
        .into_iter()
        .filter(|(_, stated)| !stated)
        .map(|(mark, _)| mark)
        .collect();
        let shape = without(settings_schema::<Filed<Row>>(settings), &unstated);
        based_on_its_kind(shape, Row::TABLE).to_value()
    }

    fn picked_from_table(&self) -> bool {
        Row::PICKED_FROM_TABLE
    }

    fn saved(&self) -> bool {
        Row::SAVED
    }

    fn ordered(&self) -> bool {
        Row::ORDERED
    }

    fn read_parts(&self, row: &mut (dyn Any + Send + Sync), parts: &mut Parts) {
        if let Some(bundle) = &self.parts {
            let row = row
                .downcast_mut::<Row>()
                .expect("a file parsed by its own loader");
            (bundle.read)(row, parts);
        }
    }

    fn finish(
        &self,
        files: Arc<FileNames>,
        rows: Vec<(String, LoadedRow)>,
        builder: &mut ContentBuilder,
    ) {
        let mut table = Table::<Row>::of_files(files);
        for (path, row) in rows {
            let row = match row {
                LoadedRow::Parsed(row) => Arc::new(
                    *row.downcast::<Row>()
                        .expect("a file parsed by its own loader"),
                ),
                LoadedRow::Kept(row) => row
                    .downcast::<Row>()
                    .unwrap_or_else(|_| panic!("a row its own loader read")),
            };
            table.keep(&path, row);
        }
        builder.insert_table(table);
    }

    fn breaks_a_rule(&self, row: &dyn Any) -> bool {
        let mut check = RowCheck::default();
        own_row::<Row>(row).check(&mut check);
        !check.is_empty()
    }

    fn rows_of(&self, row: &dyn Any) -> WordedRows {
        self.rows
            .map_or_else(Vec::new, |rows| rows(own_row::<Row>(row)))
    }

    fn listed(&self, content: &Content) -> io::Result<Vec<serde_json::Value>> {
        if Row::SHAPE != FileShape::Row {
            return Ok(Vec::new());
        }
        let table = content.table::<Row>();
        table
            .iter()
            .map(|(id, own)| {
                let (word, identity) = (table.path(id), table.identity(id));
                Ok(super::serial::json_of(&Worded {
                    word: word.to_owned(),
                    own,
                    id: (identity != word).then(|| identity.to_owned()),
                })?)
            })
            .collect()
    }

    fn check_rows(
        &self,
        content: &Content,
        only: Option<&HashSet<u32>>,
        errors: &mut Vec<RowErrors>,
    ) {
        // A rule tells of the things a row names as its file writes them.
        let _scope = enter_content(ContentScope::of(content));
        let asked = |id: ContentId<Row>| only.is_none_or(|only| only.contains(&id.raw()));
        let rows = content.table::<Row>().iter();
        for (id, row) in rows.filter(|(id, _)| asked(*id)) {
            let mut check = RowCheck::default();
            row.check(&mut check);
            if !check.is_empty() {
                let (file, at) = id.kept_at(content);
                errors.push(RowErrors {
                    row: id.read_with(content),
                    file,
                    at,
                    check,
                });
            }
        }
    }

    fn write_rows(
        &self,
        content: &Content,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()> {
        if Row::SHAPE.is_row() {
            return Ok(());
        }
        for (id, row) in content.table::<Row>().iter() {
            self.write_row(row, id.path(content), states, writer)?;
        }
        Ok(())
    }

    fn write_row(
        &self,
        row: &dyn Any,
        path: &str,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()> {
        self.write_fields(row, path, states, writer)?;
        if let Some(bundle) = &self.parts {
            (bundle.write)(own_row(row), path, writer)?;
        }
        Ok(())
    }

    fn write_fields(
        &self,
        row: &dyn Any,
        path: &str,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()> {
        let row: &Row = own_row(row);
        let code = self.parts.as_ref().and_then(|parts| (parts.code)(row));
        write_fields(self, (row, code), path, states, writer)
    }

    fn to_json(&self, row: &dyn Any) -> serde_json::Result<serde_json::Value> {
        super::serial::json_of(own_row::<Row>(row))
    }

    fn named_by(&self, row: &dyn Any, scope: &ContentScope) -> Option<RowNames> {
        let (fields, _) = with_content(scope.clone(), || self.to_json(row).ok());
        let (read, scope) = with_content(scope.clone(), || parse_value::<Row>(&fields?).ok());
        read.map(|_| RowNames::of(&scope))
    }
}

fn own_row<Row: 'static>(row: &dyn Any) -> &Row {
    row.downcast_ref::<Row>()
        .expect("a file handled by its own loader")
}

// Tracking the path of every value read makes each read about half as slow again, so a read is
// tracked only when made again to find where it failed.
pub fn parse_value<T: DeserializeOwned>(value: &serde_json::Value) -> Result<T, ParseError> {
    let met = super::id::leaves_met();
    T::deserialize(value).or_else(|_| {
        super::id::forget_leaves_after(met);
        Ok(serde_path_to_error::deserialize(value)?)
    })
}

pub fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, ParseError> {
    let met = super::id::leaves_met();
    serde_json::from_str(text).or_else(|_| {
        super::id::forget_leaves_after(met);
        let mut deserializer = serde_json::Deserializer::from_str(text);
        let value: T = serde_path_to_error::deserialize(&mut deserializer)?;
        deserializer.end().map_err(|inner| ParseError {
            pointer: String::new(),
            inner,
        })?;
        Ok(value)
    })
}

/// What `read` makes of what is read, where it makes anything: otherwise the references it met are
/// forgotten, for whatever reads the same after it to meet them.
pub fn attempt<T>(read: impl FnOnce() -> Option<T>) -> Option<T> {
    let met = super::id::leaves_met();
    let made = read();
    if made.is_none() {
        super::id::forget_leaves_after(met);
    }
    made
}

pub(super) trait SettingsLoader: Laying {
    fn shape(&self, settings: &SchemaSettings) -> serde_json::Value;
    fn store(&self, settings: Box<dyn Any + Send + Sync>, builder: &mut ContentBuilder);
    /// Has the content built hold the very settings that `earlier` does.
    fn keep(&self, earlier: &Content, builder: &mut ContentBuilder);
    fn set_aside(&self, builder: &mut ContentBuilder);
    fn built(&self, content: &Content) -> bool;
    fn version<'a>(&self, content: &'a Content) -> Option<&'a ContentVersion>;
    /// What is wrong with the settings `content` holds on their own.
    fn check(&self, content: &Content) -> RowCheck;
    fn write(&self, content: &Content, states: &States, writer: &mut FileWriter) -> io::Result<()>;
    fn write_value(
        &self,
        settings: &dyn Any,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()>;
    fn to_json(&self, settings: &dyn Any) -> serde_json::Result<serde_json::Value>;
    /// The settings `content` holds, as JSON.
    fn earlier(&self, content: &Content) -> Option<serde_json::Value>;
}

struct SettingsOf<G> {
    lays: OnceLock<Lays>,
    marker: PhantomData<fn() -> G>,
}

impl<G: SettingsFile> Laying for SettingsOf<G> {
    fn name(&self) -> &'static str {
        SETTINGS
    }

    fn heads(&self) -> Heads {
        Heads::default()
    }

    fn defaulted(&self) -> bool {
        true
    }

    fn lays(&self) -> &Lays {
        self.lays
            .get_or_init(|| Lays::of(settings_schema::<G>(&SchemaSettings::draft2020_12())))
    }

    fn parse_own(&self, value: &serde_json::Value) -> ParseResult {
        parse_value::<G>(value).map(|settings| Box::new(settings) as Box<dyn Any + Send + Sync>)
    }
}

impl<G: SettingsFile> SettingsLoader for SettingsOf<G> {
    fn shape(&self, settings: &SchemaSettings) -> serde_json::Value {
        shape_of::<G>(settings)
    }

    fn store(&self, settings: Box<dyn Any + Send + Sync>, builder: &mut ContentBuilder) {
        let settings = *settings
            .downcast::<G>()
            .expect("settings parsed by their own loader");
        builder.built(settings);
    }

    fn keep(&self, earlier: &Content, builder: &mut ContentBuilder) {
        builder.keep_built::<G>(earlier);
    }

    fn set_aside(&self, builder: &mut ContentBuilder) {
        builder.set_aside_built::<G>();
    }

    fn built(&self, content: &Content) -> bool {
        content.has_built::<G>()
    }

    fn version<'a>(&self, content: &'a Content) -> Option<&'a ContentVersion> {
        self.built(content)
            .then(|| content.built::<G>().content_version())
    }

    fn check(&self, content: &Content) -> RowCheck {
        let mut check = RowCheck::default();
        if let Some(settings) = content.try_built::<G>() {
            with_content(ContentScope::of(content), || settings.check(&mut check));
        }
        check
    }

    fn write(&self, content: &Content, states: &States, writer: &mut FileWriter) -> io::Result<()> {
        if self.built(content) {
            self.write_value(content.built::<G>(), states, writer)?;
        }
        Ok(())
    }

    fn write_value(
        &self,
        settings: &dyn Any,
        states: &States,
        writer: &mut FileWriter,
    ) -> io::Result<()> {
        let settings = own_row::<G>(settings);
        let stated = match states {
            States::Own(stated) => stated(self, SETTINGS_FILE),
            States::Whole => None,
        };
        match stated {
            Some(stated) => {
                let own = stated.own_of(self, super::serial::json_of(settings)?);
                writer.json(SETTINGS_FILE, &own)
            }
            None => writer.json(SETTINGS_FILE, settings),
        }
    }

    fn to_json(&self, settings: &dyn Any) -> serde_json::Result<serde_json::Value> {
        super::serial::json_of(own_row::<G>(settings))
    }

    fn earlier(&self, content: &Content) -> Option<serde_json::Value> {
        let settings = content.try_built::<G>()?;
        super::serial::json_of(settings).ok()
    }
}

pub struct FileWriter {
    into: WrittenInto,
    written: Vec<String>,
    kept: usize,
    wanted: Option<WantedFiles>,
}

/// Which files a writer writes, by their path from the game folder.
type WantedFiles = Box<dyn Fn(&str) -> bool + Send + Sync>;

enum WrittenInto {
    Folder(PathBuf),
    Memory(BTreeMap<String, Vec<u8>>),
}

impl FileWriter {
    pub fn new(root: &Path) -> FileWriter {
        FileWriter {
            into: WrittenInto::Folder(root.to_path_buf()),
            written: Vec::new(),
            kept: 0,
            wanted: None,
        }
    }

    /// A writer that keeps what it writes, for [`FileWriter::into_files`].
    pub fn in_memory() -> FileWriter {
        FileWriter {
            into: WrittenInto::Memory(BTreeMap::new()),
            written: Vec::new(),
            kept: 0,
            wanted: None,
        }
    }

    /// The writer writing only the files `wanted` takes, passing over the rest.
    pub fn only(self, wanted: impl Fn(&str) -> bool + Send + Sync + 'static) -> FileWriter {
        FileWriter {
            wanted: Some(Box::new(wanted)),
            ..self
        }
    }

    /// Whether the writer writes `file`, so what would go into a file it passes over need not be
    /// made.
    pub fn wants(&self, file: &str) -> bool {
        self.wanted.as_ref().is_none_or(|wanted| wanted(file))
    }

    /// Every file written in memory, by its path from the game folder.
    pub fn into_files(self) -> BTreeMap<String, Vec<u8>> {
        match self.into {
            WrittenInto::Memory(files) => files,
            WrittenInto::Folder(_) => BTreeMap::new(),
        }
    }

    pub fn json<T: Serialize>(&mut self, file: &str, value: &T) -> io::Result<()> {
        if !self.wants(file) {
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        self.file(file, &bytes)
    }

    /// A file shared with another folder through a symlink is written where the link points, so the
    /// one copy changes rather than the link turning into a copy of its own.
    pub fn file(&mut self, file: &str, bytes: &[u8]) -> io::Result<()> {
        if !self.wants(file) {
            return Ok(());
        }
        let root = match &mut self.into {
            WrittenInto::Folder(root) => root,
            WrittenInto::Memory(files) => {
                files.insert(file.to_owned(), bytes.to_vec());
                self.written.push(file.to_owned());
                return Ok(());
            }
        };
        let linked = root.join(file);
        let path = std::fs::canonicalize(&linked).unwrap_or(linked);
        if std::fs::read(&path).is_ok_and(|current| current == bytes) {
            self.kept += 1;
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Hidden, so the game never takes a file being written for one of its own.
        let temp = path.with_file_name(format!(
            ".{}.tmp",
            path.file_name().unwrap_or_default().display()
        ));
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, &path)?;
        self.written.push(file.to_owned());
        Ok(())
    }

    pub fn written(&self) -> &[String] {
        &self.written
    }

    pub fn kept(&self) -> usize {
        self.kept
    }
}

pub fn write(registry: &ContentRegistry, content: Content, root: &Path) -> io::Result<FileWriter> {
    let mut writer = FileWriter::new(root);
    write_into(registry, &content, &mut writer)?;
    Ok(writer)
}

/// Writes every file of the game `content` is that `writer` wants, as the editor writes them: each
/// states what it stated when the content was loaded.
pub fn write_into(
    registry: &ContentRegistry,
    content: &Content,
    writer: &mut FileWriter,
) -> io::Result<()> {
    let Some(LoadedFrom(folder)) = content.try_built::<LoadedFrom>() else {
        return write_states(registry, content, &States::Whole, writer);
    };
    let scope = ContentScope::of(content);
    let listing = Listing {
        defaults: registry
            .defaulted()
            .into_iter()
            .filter(|table| folder.holds(&default_file(table)))
            .collect(),
        ..Listing::default()
    };
    let under = Under::of(
        folder.as_ref(),
        &listing,
        &scope,
        registry.row_loaders().iter().flat_map(|loader| {
            let paths = scope.paths_named(loader.name());
            paths.iter().map(|path| (loader.as_ref(), path.as_str()))
        }),
    );
    let stated = |laying: &dyn Laying, path: &str| {
        let own = LayerFile::read(folder.as_ref(), &fields_file(path), laying.heads());
        let layers = match registry.loader_named(laying.name()) {
            Some(loader) => under.lay(loader, &scope, path, Arc::new(own)).ok()?,
            None => {
                let default = default_file(laying.name());
                let default = LayerFile::read(folder.as_ref(), &default, Heads::default());
                Layers::of(laying, Some(Arc::new(default)), None, Arc::new(own))
            }
        };
        Stated::of(&layers, laying)
    };
    write_states(registry, content, &States::Own(&stated), writer)?;
    for table in &listing.defaults {
        let file = default_file(table);
        if writer.wants(&file) {
            let fields: serde_json::Value = serde_json::from_slice(&folder.read(&file)?)?;
            writer.json(&file, &fields)?;
        }
    }
    Ok(())
}

/// Writes every file of the game `content` is that `writer` wants, each content file and the
/// settings stating all they are read as, whichever file states it in the game's folder.
pub fn write_laid(
    registry: &ContentRegistry,
    content: &Content,
    writer: &mut FileWriter,
) -> io::Result<()> {
    write_states(registry, content, &States::Whole, writer)
}

fn write_states(
    registry: &ContentRegistry,
    content: &Content,
    states: &States,
    writer: &mut FileWriter,
) -> io::Result<()> {
    with_content(ContentScope::of(content), || {
        if let Some(settings) = registry.settings_loader() {
            settings.write(content, states, writer)?;
        }
        let rules = rules_json(registry, content)?;
        if !rules.is_empty() {
            writer.json(RULES_FILE, &rules)?;
        }
        for loader in registry.row_loaders() {
            loader.write_rows(content, states, writer)?;
        }
        for folder in registry.folder_writers() {
            folder(content, writer)?;
        }
        Ok(())
    })
    .0
}
