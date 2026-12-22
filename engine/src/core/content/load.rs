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

use rayon::prelude::*;
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::asset::AssetKind;
use super::bundle::{Bundle, PartSpec, Parts};
use super::check::RowCheck;
use super::files::{
    CONFIG_FILE, FileShape, FileType, Listing, SETTINGS_FILE, bundle_of, fields_file, fixture_dir,
    table_of,
};
use super::fixture::{Fixture, FixtureIds, FixtureLock};
use super::fresh::Nearby;
use super::id::{
    ContentId, ContentScope, Leaf, LeafKind, ScopeTable, in_scope, nearest, with_content,
};
use super::identity::{FileNames, Filed, apart, read_identity};
use super::locate::{IndexedValue, JsonIndex, escape};
use super::mark::SchemaMark;
use super::reader::FolderReader;
use super::report::{ContentProblem, ErrorPlace, LoadError, LoadReport, VERSION_RULE, article};
use super::serial::TypeTag;
use super::table::{
    Content, ContentBuilder, ContentFile, MODULES, ModuleRule, ModuleSet, NamedContent, ReadRow,
    Table,
};
use super::version::ContentVersion;
use crate::core::timeline;

// The steps a load runs its hooks at, in order. From `Files` on, a step sees only the files that
// loaded whole along with every file they name, down to the last: a file that didn't, and every
// file naming it directly or through others, is set aside, its own problems reported already and
// what rests on it not judged until it loads. So a reference read from any row a step sees leads
// to a whole row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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

/// A step of a load.
type Hook = Box<dyn Fn(&mut Loading) + Send + Sync>;
type FixtureCheck = Box<dyn Fn(&mut Loading, bool) + Send + Sync>;
struct FixtureEntry {
    table: &'static str,
    whole_table: bool,
    paths: Vec<(String, Vec<FixtureLock>)>,
    check: FixtureCheck,
    fresh: FreshFixture,
}

/// The fresh file of the fixture at a path, when one of the entry's fixtures is there.
type FreshFixture = Box<dyn Fn(&str, &Nearby) -> Option<Result<AnyRow, String>> + Send + Sync>;

type AnyRow = Box<dyn Any + Send + Sync>;

pub type FolderWriter = Box<dyn Fn(&Content, &mut FileWriter) -> io::Result<()> + Send + Sync>;

#[derive(Default)]
pub struct ContentRegistry {
    rows: Vec<Box<dyn TableLoader>>,
    fixtures: Vec<FixtureEntry>,
    fixtures_required: bool,
    /// Each hook with the step it runs at and the name of its type, which tells whose it is.
    hooks: Vec<(LoadStep, &'static str, Hook)>,
    settings: Option<Box<dyn SettingsLoader>>,
    writers: Vec<FolderWriter>,
    module_sets: Vec<ModuleSetOf>,
    named: Vec<(&'static str, ShownNameOf, ShownNamesOf)>,
    list_kinds: Vec<ListKind>,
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
}

#[derive(Clone, Serialize)]
pub struct TableShape {
    pub table: String,
    /// Whether each file is a bundle of its config and parts.
    pub bundle: bool,
    /// The parts a bundle keeps beside its config, each as its name in the bundle.
    pub parts: Vec<String>,
    pub shape: serde_json::Value,
    /// The shape of each part a bundle holds as JSON, by its name in the bundle.
    pub part_shapes: BTreeMap<String, serde_json::Value>,
    /// The path of every fixture of the type.
    pub fixtures: Vec<String>,
    /// What each fixture's file keeps as the engine reads it, by path.
    pub locks: BTreeMap<String, Vec<FixtureLock>>,
    /// Whether the type holds its fixtures and nothing else.
    pub closed: bool,
}

impl TableShape {
    /// The shape of the fields that are the type's own: all but the identity a file saves name may
    /// state.
    pub fn own_shape(&self) -> serde_json::Value {
        match Schema::try_from(self.shape.clone()) {
            Ok(shape) => without_identity(shape).to_value(),
            Err(_) => self.shape.clone(),
        }
    }
}

fn without_identity(mut shape: Schema) -> Schema {
    let properties = shape
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut);
    if let Some(properties) = properties {
        properties.retain(|_, property| !SchemaMark::Identity.is_on(property));
    }
    shape
}

/// What the entries of a JSON list field are called in shape errors: a list of `field` whose
/// entry names an unknown variant reports `rule`, and asks for `expected` in its place.
#[derive(Clone, Copy, Debug)]
pub(super) struct ListKind {
    field: &'static str,
    rule: &'static str,
    expected: &'static str,
}

/// The name a player reads a file of one type by, from its fields as JSON.
type ShownNameOf = fn(&serde_json::Value) -> Option<String>;

/// Every loaded file of one type by its path and the name a player reads it by.
type ShownNamesOf = fn(&Content) -> Vec<(String, String)>;

/// A type of file holding modules, as a tool that edits its files as JSON reaches them: each
/// function runs in the scope the JSON's references are read in.
struct ModuleSetOf {
    table: &'static str,
    rule: fn(&serde_json::Value) -> Option<ModuleRule>,
    read: fn(&serde_json::Value) -> Result<Vec<serde_json::Value>, String>,
    write: fn(&serde_json::Value, &[serde_json::Value]) -> Result<serde_json::Value, String>,
}

impl ModuleSetOf {
    fn of<Row: ModuleSet>() -> ModuleSetOf {
        ModuleSetOf {
            table: Row::TABLE,
            rule: |json| {
                let (parsed, _) = with_content(ContentScope::new(), || {
                    serde_json::from_value::<Row::Module>(json.clone())
                });
                parsed.ok().map(|module| Row::rule(&module))
            },
            read: |json| {
                let filed = parse_row::<Row>(json).map_err(|error| error.to_string())?;
                filed
                    .own
                    .modules()
                    .iter()
                    .map(|module| super::serial::json_of(module).map_err(|e| e.to_string()))
                    .collect()
            },
            write: |json, modules| {
                let mut filed = parse_row::<Row>(json).map_err(|error| error.to_string())?;
                *filed.own.modules_mut() = modules
                    .iter()
                    .enumerate()
                    .map(|(index, module)| {
                        parse_value::<Row::Module>(module).map_err(|error| {
                            format!("at /{MODULES}/{index}{}: {}", error.pointer, error.inner)
                        })
                    })
                    .collect::<Result<_, _>>()?;
                super::serial::json_of(&filed).map_err(|error| error.to_string())
            },
        }
    }
}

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
        self.rows.push(Box::new(RowLoader::<Row> {
            parts: None,
            marker: PhantomData,
        }));
        self
    }

    pub fn bundle<Row: Bundle>(&mut self) -> &mut ContentRegistry {
        assert_eq!(
            Row::SHAPE,
            FileShape::Bundle,
            "{} isn't a bundle type",
            Row::TABLE
        );
        self.version.take();
        self.rows.push(Box::new(RowLoader::<Row> {
            parts: Some(BundleParts {
                specs: Row::PARTS,
                written: Row::WRITTEN,
                streamed: Row::STREAMED,
                read: Row::read_parts,
                write: Row::write_parts,
                shapes: Row::part_shapes,
            }),
            marker: PhantomData,
        }));
        self
    }

    pub fn modules<Row: ModuleSet>(&mut self) -> &mut ContentRegistry {
        self.version.take();
        self.module_sets.push(ModuleSetOf::of::<Row>());
        self.hook(LoadStep::Rows, module_rules::<Row>)
    }

    /// Marks the files of `Row` as carrying a name, the one `NamedContent` shows.
    pub fn named<Row: NamedContent>(&mut self) -> &mut ContentRegistry {
        self.named.push((
            Row::TABLE,
            |json| {
                let (parsed, _) = with_content(ContentScope::new(), || parse_row::<Row>(json).ok());
                parsed.map(|filed| filed.own.shown_name().to_owned())
            },
            |content| {
                content
                    .table::<Row>()
                    .iter()
                    .map(|(id, row)| (id.path(content).to_owned(), row.shown_name().to_owned()))
                    .collect()
            },
        ));
        self
    }

    /// The fields of `row`, a file of `table` as JSON, that are its type's own: all but the
    /// identity a file saves name may state.
    pub fn own_fields<'r>(
        &self,
        table: &str,
        row: &'r serde_json::Value,
    ) -> Cow<'r, serde_json::Value> {
        let filed = self.saved(table).then(|| apart(row).ok().flatten());
        match filed.flatten() {
            Some(filed) => Cow::Owned(filed.own),
            None => Cow::Borrowed(row),
        }
    }

    /// The name `row`, a file of `table` as JSON, shows, when its type carries one and it reads.
    pub fn shown_name(&self, table: &str, row: &serde_json::Value) -> Option<String> {
        let (_, name, _) = self.named.iter().find(|(named, ..)| *named == table)?;
        name(row)
    }

    /// Every file of `table` in `content` by its path and the name it shows, when its type
    /// carries one.
    pub fn shown_names(&self, content: &Content, table: &str) -> Option<Vec<(String, String)>> {
        let (.., names) = self.named.iter().find(|(named, ..)| *named == table)?;
        Some(names(content))
    }

    pub fn module_rule(&self, table: &str, json: &serde_json::Value) -> Option<ModuleRule> {
        self.module_set(table).and_then(|set| (set.rule)(json))
    }

    /// Whether the files of `table` hold modules.
    pub fn holds_modules(&self, table: &str) -> bool {
        self.module_set(table).is_some()
    }

    /// The modules of `row`, a file of `table` as JSON, each as its type writes it, read in the
    /// scope the caller runs in.
    pub(super) fn modules_of_json(
        &self,
        table: &str,
        row: &serde_json::Value,
    ) -> Result<Vec<serde_json::Value>, String> {
        let set = self.module_set(table).ok_or_else(|| no_modules(table))?;
        (set.read)(row)
    }

    /// `row`, a file of `table` as JSON, holding `modules` in place of its own, read and written
    /// as their types in the scope the caller runs in.
    pub(super) fn with_modules_json(
        &self,
        table: &str,
        row: &serde_json::Value,
        modules: &[serde_json::Value],
    ) -> Result<serde_json::Value, String> {
        let set = self.module_set(table).ok_or_else(|| no_modules(table))?;
        (set.write)(row, modules)
    }

    fn module_set(&self, table: &str) -> Option<&ModuleSetOf> {
        self.module_sets.iter().find(|set| set.table == table)
    }

    /// Whether a row of `table` holding `modules` may take `module` as well: not when it holds
    /// at most one of that kind and has one already.
    pub fn takes_module(
        &self,
        table: &str,
        modules: &[serde_json::Value],
        module: &serde_json::Value,
    ) -> bool {
        let tag = TypeTag::of_json(module);
        let held = modules.iter().any(|known| TypeTag::of_json(known) == tag);
        !held || self.module_rule(table, module) != Some(ModuleRule::AtMostOne)
    }

    pub fn list_kind(
        &mut self,
        field: &'static str,
        rule: &'static str,
        expected: &'static str,
    ) -> &mut ContentRegistry {
        self.version.take();
        self.list_kinds.push(ListKind {
            field,
            rule,
            expected,
        });
        self
    }

    pub fn json_part(&mut self, part: JsonPart) -> &mut ContentRegistry {
        self.json_parts.push(part);
        self
    }

    pub fn fixture<F: Fixture>(&mut self) -> &mut ContentRegistry {
        self.version.take();
        self.fixtures.push(FixtureEntry {
            table: F::Row::TABLE,
            whole_table: F::WHOLE_TABLE,
            paths: F::VARIANTS
                .iter()
                .map(|fixture| (fixture.path(), fixture.locks()))
                .collect(),
            check: Box::new(check_fixture::<F>),
            fresh: Box::new(|path, near| {
                let fixture = F::VARIANTS.iter().find(|fixture| fixture.path() == path)?;
                Some(fixture.fresh(near).map(|row| Box::new(row) as AnyRow))
            }),
        });
        self
    }

    /// The fresh file of the content at `path`: the fixture's when a fixture belongs there, else
    /// its type's.
    pub(super) fn fresh_row(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        near: &Nearby,
    ) -> Result<AnyRow, String> {
        self.fixtures
            .iter()
            .find_map(|fixture| (fixture.fresh)(path, near))
            .unwrap_or_else(|| loader.fresh_row(near))
    }

    /// Holds a game to every fixture: without this, a game's fixtures are found wherever it has
    /// them, and the ones it lacks are no error.
    pub fn require_fixtures(&mut self) -> &mut ContentRegistry {
        self.fixtures_required = true;
        self
    }

    pub fn settings<G: SettingsFile>(&mut self) -> &mut ContentRegistry {
        self.version.take();
        self.settings = Some(Box::new(SettingsOf::<G>(PhantomData)));
        self
    }

    pub fn hook<F>(&mut self, step: LoadStep, hook: F) -> &mut ContentRegistry
    where
        F: Fn(&mut Loading) + Send + Sync + 'static,
    {
        self.hooks
            .push((step, std::any::type_name::<F>(), Box::new(hook)));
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
        let Some(table) = table_of(bundle) else {
            return false;
        };
        self.rows
            .iter()
            .filter(|row| row.name() == table)
            .flat_map(|row| row.written_parts())
            .any(|spec| spec.matches(part))
    }

    pub fn shape_of(&self, table: &str) -> Option<FileShape> {
        self.rows
            .iter()
            .find(|row| row.name() == table)
            .map(|row| row.shape())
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

    /// Whether code names the content file at `path` through a fixture, which keeps it where the
    /// engine looks.
    pub fn is_fixture(&self, path: &str) -> bool {
        self.fixtures
            .iter()
            .any(|fixture| fixture.paths.iter().any(|(fixed, _)| fixed == path))
    }

    /// The path of every fixture, so the editor knows what stays where it is.
    pub fn fixture_paths(&self) -> impl Iterator<Item = &str> {
        self.fixtures
            .iter()
            .flat_map(|fixture| fixture.paths.iter().map(|(path, _)| path.as_str()))
    }

    /// Whether the type's files are its fixtures and nothing else, so the game adds none.
    pub fn closed(&self, table: &str) -> bool {
        self.fixtures
            .iter()
            .any(|fixture| fixture.table == table && fixture.whole_table)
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
            .map(|row| {
                let fixtures = || {
                    self.fixtures
                        .iter()
                        .filter(|fixture| fixture.table == row.name())
                        .flat_map(|fixture| fixture.paths.iter())
                };
                TableShape {
                    table: row.name().to_owned(),
                    bundle: row.shape() == FileShape::Bundle,
                    parts: row.parts().iter().map(PartSpec::describe).collect(),
                    shape: row.schema(settings),
                    part_shapes: row.part_shapes(settings),
                    fixtures: fixtures().map(|(path, _)| path.clone()).collect(),
                    locks: fixtures()
                        .filter(|(_, locks)| !locks.is_empty())
                        .map(|(path, locks)| (path.clone(), locks.clone()))
                        .collect(),
                    closed: self
                        .fixtures
                        .iter()
                        .any(|fixture| fixture.table == row.name() && fixture.whole_table),
                }
            })
            .collect();
        ContentShapes {
            tables,
            settings: self.settings.as_ref().map(|loader| loader.shape(settings)),
        }
    }

    /// Whether `file` is one the registry reads references from: the game's settings, a content
    /// file's fields, or a part of a bundle that names content.
    pub fn names_content(&self, file: &str) -> bool {
        file == SETTINGS_FILE
            || self.loader_of_fields(file).is_some()
            || self.json_part_of(file).is_some()
    }

    fn json_part_of<'f>(&self, file: &'f str) -> Option<(&JsonPart, &'f str)> {
        let (bundle, part) = self.bundle_of(file)?;
        let table = table_of(bundle)?;
        self.json_parts
            .iter()
            .find(|json| json.table == table && json.name == part)
            .map(|json| (json, bundle))
    }

    /// The loader of the type whose fields `file` holds: a content file, or a bundle's config.
    fn loader_of_fields(&self, file: &str) -> Option<&dyn TableLoader> {
        let path = match self.bundle_of(file) {
            Some((bundle, CONFIG_FILE)) => bundle,
            Some(_) => return None,
            None if file.ends_with(".json") => file,
            None => return None,
        };
        let table = table_of(path)?;
        self.rows
            .iter()
            .find(|row| row.name() == table)
            .map(Box::as_ref)
    }

    /// Every reference `text`, the file at `file` among the files of `reader`, holds, and where.
    pub fn references(&self, reader: &FolderReader, file: &str, text: &str) -> Vec<Reference> {
        let json_part = self.json_part_of(file);
        let parse: &dyn Fn(&serde_json::Value) -> ParseResult = if file == SETTINGS_FILE {
            let Some(loader) = self.settings.as_deref() else {
                return Vec::new();
            };
            &|value| loader.parse_value(value)
        } else if let Some((part, bundle)) = json_part {
            &move |value| (part.read)(reader, bundle, value).map(|()| Box::new(()) as _)
        } else {
            let Some(loader) = self.loader_of_fields(file) else {
                return Vec::new();
            };
            &|value| loader.parse_value(value)
        };
        let unread = reader.scope().paths_only();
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
        let probe = |pointers: &[&str]| reads_references(&unread, &value, pointers, parse);
        placed(scope.leaves(), &index, |_| true, probe)
            .into_iter()
            .filter_map(|(leaf, found)| {
                let found = found?;
                Some(Reference {
                    kind: leaf.kind,
                    value: leaf.value.clone(),
                    known: leaf.problem.is_none(),
                    pointer: found.pointer.clone(),
                    key: found.key,
                    line: found.line,
                    column: found.column,
                })
            })
            .collect()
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
    pub known: bool,
    pub pointer: String,
    pub key: bool,
    pub line: usize,
    pub column: usize,
}

pub trait ContentFolder: Send + Sync {
    fn name(&self) -> String;
    fn entries(&self, dir: &str) -> Vec<FolderEntry>;
    fn read(&self, file: &str) -> io::Result<Vec<u8>>;

    /// The hash of `file` when the folder holds it as this build's loader already checked it
    /// elsewhere, in a folder that loaded whole, so a load takes its hash and its media as they
    /// are rather than working them out again, and leaves out the thorough checks that rest only
    /// on files vouched for.
    fn checked(&self, _file: &str) -> Option<FileHash> {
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
    build: &str,
    outcome: &str,
    purpose: LoadPurpose,
) -> Result<Content, LoadReport> {
    load_again(registry, folder, build, outcome, purpose, None)
}

/// Loads the game in `folder` as [`load`] does, where `earlier` is the content an earlier load of
/// the same folder made: what it worked out that still holds alike is taken in rather than
/// worked out again.
pub fn load_again(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    build: &str,
    outcome: &str,
    purpose: LoadPurpose,
    earlier: Option<Content>,
) -> Result<Content, LoadReport> {
    let version = registry.version();
    let paths = folder.paths_version();
    let (listing, errors) = timeline::time("load: list files", || {
        match earlier
            .as_ref()
            .and_then(|earlier| earlier.try_built::<ListedPaths>())
            .filter(|listed| paths.is_some_and(|paths| paths == listed.paths))
        {
            Some(listed) => (listed.listing.clone(), listed.errors.clone()),
            None => {
                let (listing, errors) =
                    super::files::list_files(folder.as_ref(), &registry.file_types());
                (Arc::new(listing), errors)
            }
        }
    });
    let unvouched = timeline::time("load: vouching", || match purpose {
        LoadPurpose::Check => Unvouched::of(folder.as_ref(), &listing),
        LoadPurpose::Play => Unvouched::all(&listing),
    });
    let mut loading = Loading {
        folder: folder.clone(),
        listing,
        unvouched,
        builder: ContentBuilder::default(),
        snapshot: None,
        errors,
        flaws: Vec::new(),
        warnings: Vec::new(),
        indexes: HashMap::new(),
        failed: HashSet::new(),
        broken: HashSet::new(),
        names: HashMap::new(),
        settings_names: Vec::new(),
        settings_broken: false,
        media: Vec::new(),
        hashed: Vec::new(),
        kept: HashMap::new(),
        purpose,
        earlier,
    };
    if let Some(paths) = paths {
        loading.builder.built(ListedPaths {
            paths,
            listing: loading.listing.clone(),
            errors: loading.errors.clone(),
        });
    }
    timeline::time("load: parse rows", || loading.parse(registry, None));
    timeline::time("load: check rows", || loading.check_rows(registry));
    loading.check_version(registry, &version);
    loading.run_step(registry, LoadStep::Rows);
    loading.set_aside(registry);
    timeline::time("load: hash files", || loading.hash_files());
    loading.run_step(registry, LoadStep::Files);
    loading.run_step(registry, LoadStep::Expand);
    loading.run_step(registry, LoadStep::Assemble);
    loading.run_step(registry, LoadStep::Across);
    loading.check_fixtures(registry);
    if loading.has_settings(registry) {
        loading.run_step(registry, LoadStep::Settings);
    }
    if loading.failed.is_empty() {
        loading.run_step(registry, LoadStep::Whole);
    }
    loading.built(version.clone());
    if loading.errors.is_empty() {
        loading.run_step(registry, LoadStep::Compile);
    }
    if loading.errors.is_empty() {
        let mut warnings = std::mem::take(&mut loading.warnings);
        warnings.sort_by(|a, b| (&a.file, &a.problem.found).cmp(&(&b.file, &b.problem.found)));
        loading.built(LoadWarnings(warnings));
        let flaws = std::mem::take(&mut loading.flaws);
        // A load that found flaws vouches for nothing, so the next finds them again.
        let passed = purpose == LoadPurpose::Check && flaws.is_empty();
        loading.built(LoadFlaws((!flaws.is_empty()).then(|| {
            LoadReport::new(folder.name(), build, version.0, outcome, flaws)
        })));
        if passed {
            loading.built(PassedThorough);
        }
        let content = loading.content();
        if passed {
            folder.vouch_for(&loading.hashed);
            folder.vouch_for_parts(content.built::<BundlePartLists>());
        }
        Ok(content)
    } else {
        loading.errors.append(&mut loading.flaws);
        Err(LoadReport::new(
            folder.name(),
            build,
            version.0,
            outcome,
            loading.errors,
        ))
    }
}

/// What is wrong with a game that loaded, in the world its files make: its flaws, which it is
/// held to as to any rule, though it loads with them so its designer can mend them there.
pub struct LoadFlaws(pub Option<LoadReport>);

/// What a game that loaded costs or leaves unseen, by the file each is about: the loader's warnings,
/// the designer's to accept.
pub struct LoadWarnings(pub Vec<LoadError>);

/// Built into content a thorough load made: every rule held when it loaded, so a load of the
/// same folder after it need only hold to them what differs.
struct PassedThorough;

impl Content {
    /// The flaws the game loaded with.
    pub fn flaws(&self) -> &[LoadError] {
        self.try_built::<LoadFlaws>()
            .and_then(|flaws| flaws.0.as_ref())
            .map_or(&[], |report| &report.errors)
    }

    /// The content as a game is held to it: refused for the flaws it loaded with.
    pub fn held(self) -> Result<Content, LoadReport> {
        match self
            .try_built::<LoadFlaws>()
            .and_then(|flaws| flaws.0.clone())
        {
            Some(report) => Err(report),
            None => Ok(self),
        }
    }

    /// This content as one a thorough load made, for content loaded to play that a thorough load
    /// of the very files it was loaded from has passed since.
    pub fn passed_thorough(&self) -> Content {
        self.with_built(PassedThorough)
    }
}

pub(super) fn check_files(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    (listing, scope): (Arc<Listing>, &ContentScope),
    listing_errors: &[LoadError],
    files: &[String],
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
        .filter_map(|file| content_of(&listing, file))
        .collect();
    let parts: Vec<String> = files
        .iter()
        .filter(|file| AssetKind::of(file).is_some())
        .filter(|file| listing.bundle_holding(file).is_some())
        .cloned()
        .collect();
    let mut loading = Loading {
        unvouched: Unvouched::only(files),
        folder,
        listing,
        builder: ContentBuilder::default(),
        snapshot: None,
        errors: listing_errors
            .iter()
            .filter(|error| touches(&error.file))
            .cloned()
            .collect(),
        flaws: Vec::new(),
        warnings: Vec::new(),
        indexes: HashMap::new(),
        failed: HashSet::new(),
        broken: HashSet::new(),
        names: HashMap::new(),
        settings_names: Vec::new(),
        settings_broken: false,
        media: Vec::new(),
        hashed: Vec::new(),
        kept: HashMap::new(),
        purpose: LoadPurpose::Check,
        earlier: None,
    };
    loading.parse_in(registry, Some(&contents), scope);
    let misread: HashSet<String> = loading
        .failed
        .iter()
        .map(|(_, path)| path.clone())
        .collect();
    loading.check_rows(registry);
    let named = loading.media.clone();
    for file in parts.into_iter().chain(named) {
        if let Ok(bytes) = loading.read(&file)
            && let Some(problem) = super::media::problem_of(&file, &bytes)
        {
            loading.file_error(file, ErrorPlace::WholeFile, problem);
        }
    }
    loading.snapshot = None;
    let read = loading
        .builder
        .read_rows()
        .into_iter()
        .filter(|read| !misread.contains(&read.path))
        .collect();
    CheckedFiles {
        errors: loading.errors,
        read,
    }
}

/// What checking files finds: every problem they have on their own, and every content file among
/// them that read whole, as `FolderReader::read` reads it.
pub struct CheckedFiles {
    pub errors: Vec<LoadError>,
    pub read: Vec<ReadRow>,
}

/// The content `file` is, or is a part of, when the listing holds it: a content file, a bundle or
/// the settings.
fn content_of(listing: &Listing, file: &str) -> Option<String> {
    if file == SETTINGS_FILE {
        return Some(file.to_owned());
    }
    let held = listing.bundle_holding(file).unwrap_or(file);
    listing
        .content
        .values()
        .any(|paths| {
            paths
                .binary_search_by(|path| path.as_bytes().cmp(held.as_bytes()))
                .is_ok()
        })
        .then(|| held.to_owned())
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
    warnings: Vec<LoadError>,
    indexes: HashMap<String, Arc<JsonIndex>>,
    failed: HashSet<FileKey>,
    /// Every content file that didn't load whole: it, or a JSON part of it, didn't parse, or names a
    /// content file that isn't there. A media file's problems leave the row whole.
    broken: HashSet<FileKey>,
    /// The content files each content file names, as far as there are such files.
    names: HashMap<FileKey, Vec<FileKey>>,
    /// The content files the game's settings name, and whether the settings loaded whole.
    settings_names: Vec<FileKey>,
    settings_broken: bool,
    /// Every media file outside the bundles that content names, sorted.
    media: Vec<String>,
    /// The files the folder didn't vouch for, hashed by this load.
    hashed: Vec<(String, FileHash)>,
    /// The paths of the rows taken in as the earlier load read them, by their type's name.
    kept: HashMap<&'static str, HashSet<String>>,
    purpose: LoadPurpose,
    earlier: Option<Content>,
}

/// A content file, by the name of its type and its path.
pub(super) type FileKey = (&'static str, String);

impl Loading {
    /// The content an earlier load of the same folder made, where this one loads it again: what a
    /// step may take in rather than work out again, where it holds alike.
    pub fn earlier(&self) -> Option<&Content> {
        self.earlier.as_ref()
    }

    /// The content an earlier thorough load of the same folder made, every rule held: what this
    /// load may hold to the rules only where it differs.
    pub fn passed_earlier(&self) -> Option<&Content> {
        self.earlier
            .as_ref()
            .filter(|earlier| earlier.has_built::<PassedThorough>())
    }

    /// Whether the row of `id` is the very row the earlier thorough load read, taken in as it was:
    /// every file it was read from is as it was then, and every reference in it names what it
    /// named, by the same id.
    pub fn kept<Row: ContentFile>(&self, content: &Content, id: ContentId<Row>) -> bool {
        self.kept
            .get(Row::TABLE)
            .is_some_and(|kept| kept.contains(id.path(content)))
    }

    /// Whether the load runs the checks that build what play builds only once it needs it, such
    /// as where every area walks.
    pub fn thorough(&self) -> bool {
        self.purpose == LoadPurpose::Check
    }

    /// Whether the load holds the row at `path` of `table` to the thorough checks that rest only
    /// on the row's own files and on files outside `table`: a thorough load does, unless the
    /// folder vouches for every one of those files, which then pass as they did.
    pub fn rechecks(&self, table: &str, path: &str) -> bool {
        self.thorough() && self.unvouched.reach(&self.listing, table, path)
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

    pub fn built<T: Any + Send + Sync>(&mut self, value: T) {
        self.snapshot = None;
        self.builder.built(value);
    }

    pub fn error(&mut self, error: LoadError) {
        if error.problem.flaw {
            self.flaws.push(error);
        } else {
            self.errors.push(error);
        }
    }

    pub fn file_error(&mut self, file: impl Into<String>, at: ErrorPlace, problem: ContentProblem) {
        self.error(LoadError {
            file: file.into(),
            at,
            problem,
        });
    }

    pub fn json_error(&mut self, file: impl Into<String>, pointer: &str, problem: ContentProblem) {
        let file = file.into();
        let at = self.place(&file, pointer);
        self.file_error(file, at, problem);
    }

    /// Something the game loads with but should know it pays for, at `pointer` in `file`.
    pub fn json_warning(
        &mut self,
        file: impl Into<String>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let file = file.into();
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
        let file = self.row_file(id);
        self.json_warning(file, pointer, problem);
    }

    /// A problem at `pointer` in the file holding the fields of `id`.
    pub fn row_error<Row: ContentFile>(
        &mut self,
        id: ContentId<Row>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let file = self.row_file(id);
        self.json_error(file, pointer, problem);
    }

    /// A problem at `pointer` in the JSON part `part` of the bundle `id`.
    pub fn part_error<Row: ContentFile>(
        &mut self,
        id: ContentId<Row>,
        part: &str,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let file = format!("{}/{part}", id.path(&self.content()));
        self.json_error(file, pointer, problem);
    }

    pub fn row_errors<Row: ContentFile>(&mut self, id: ContentId<Row>, check: RowCheck) {
        for error in check.into_errors() {
            self.row_error(id, &error.pointer, error.problem);
        }
    }

    /// The file holding the fields of `id`: the file itself, or its bundle's config.
    fn row_file<Row: ContentFile>(&mut self, id: ContentId<Row>) -> String {
        fields_file(id.path(&self.content()))
    }

    pub fn fail<Row: ContentFile>(&mut self, id: ContentId<Row>) {
        let path = id.path(&self.content()).to_owned();
        self.failed.insert((Row::TABLE, path));
    }

    pub fn rows<'c, Row: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        content
            .table::<Row>()
            .iter()
            .filter(|(id, _)| {
                !self
                    .failed
                    .contains(&(Row::TABLE, id.path(content).to_owned()))
            })
            .collect()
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

    /// Every media file outside the bundles that content names, by its path from the game folder:
    /// the only ones the game reads.
    pub fn media(&self) -> &[String] {
        &self.media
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
                    .map(move |part| format!("{bundle}/{part}"))
            })
            .collect();
        parts.sort_unstable();
        parts
    }

    pub fn place(&mut self, file: &str, pointer: &str) -> ErrorPlace {
        match self.index(file).and_then(|index| index.position(pointer)) {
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
        let index = Arc::new(JsonIndex::of(&text));
        self.indexes.insert(file.to_owned(), index.clone());
        Some(index)
    }

    /// Parses every content file, or only the content in `only` and the settings when it holds
    /// them.
    fn parse(&mut self, registry: &ContentRegistry, only: Option<&HashSet<String>>) {
        let folder = self.folder.clone();
        let identities = self.each(saved_files(registry, &self.listing), |path| {
            let id = read_identity(folder.as_ref(), &path);
            (path, id)
        });
        let scope = listing_scope(registry, &self.listing, identities);
        self.parse_in(registry, only, &scope);
    }

    /// [`Loading::parse`] in `scope`, the scope the listing gives, worked out already.
    fn parse_in(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
    ) {
        self.builder.built(self.listing.files());

        let jobs: Vec<(usize, String)> = registry
            .row_loaders()
            .iter()
            .enumerate()
            .flat_map(|(index, loader)| {
                self.listing
                    .paths_of(loader.name())
                    .into_iter()
                    .filter(|path| only.is_none_or(|only| only.contains(path)))
                    .map(move |path| (index, path))
            })
            .collect();
        let jobs: Vec<(usize, String, bool)> = jobs
            .into_iter()
            .map(|(index, path)| {
                let thorough = self.rechecks(registry.row_loaders()[index].name(), &path);
                (index, path, thorough)
            })
            .collect();
        let root = self.folder.clone();
        let listing = self.listing.clone();
        let kept = KeptRows::of(self, scope);
        let read: Vec<(usize, String, FileRead)> = self.each(jobs, |(index, path, thorough)| {
            let loader = registry.row_loaders()[index].as_ref();
            let read = match kept.as_ref().and_then(|kept| kept.row(loader, &path)) {
                Some((row, named)) => FileRead::Kept(row, named.clone()),
                None => FileRead::Parsed(parse_file(
                    registry, loader, &root, &listing, scope, thorough, &path,
                )),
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
                FileRead::Kept(row, read_named) => {
                    self.kept.entry(file.0).or_default().insert(path.clone());
                    media.extend(read_named.media.iter().cloned());
                    self.names.insert(file.clone(), read_named.files.clone());
                    named.insert(file, read_named);
                    rows[loader].push((path, LoadedRow::Kept(row)));
                }
                FileRead::Parsed(parsed) => {
                    media.extend(parsed.media.iter().cloned());
                    if let Some(index) = parsed.index {
                        self.indexes.insert(fields_file(&path), index);
                    }
                    self.indexes.extend(parsed.parts);
                    if !parsed.errors.is_empty() {
                        self.failed.insert(file.clone());
                    }
                    if !parsed.whole {
                        self.broken.insert(file.clone());
                    }
                    let read_named = RowNamed {
                        media: parsed.media,
                        files: parsed.names,
                    };
                    self.names.insert(file.clone(), read_named.files.clone());
                    named.insert(file, read_named);
                    self.errors.extend(parsed.errors);
                    if let Some(row) = parsed.row {
                        rows[loader].push((path, LoadedRow::Parsed(row)));
                    }
                }
            }
        }
        for (loader, rows) in registry.row_loaders().iter().zip(rows) {
            let files = scope
                .files_of_type(loader.row_type())
                .cloned()
                .unwrap_or_default();
            loader.finish(files, rows, &mut self.builder);
        }
        self.check_identities(registry, only, scope);
        if only.is_none() {
            self.builder.built(RowsRead {
                listing: self.listing.clone(),
                scope: scope.paths_only(),
                named,
            });
        }
        self.snapshot = None;

        if only.is_some_and(|only| !only.contains(SETTINGS_FILE)) {
            self.media = media.into_iter().collect();
            return;
        }
        let settings = parse_settings(registry, root.as_ref(), scope);
        media.extend(settings.media);
        self.media = media.into_iter().collect();
        self.settings_broken = !settings.whole;
        self.settings_names = settings.names;
        self.errors.extend(settings.errors);
        if let Some(index) = settings.index {
            self.indexes.insert(SETTINGS_FILE.to_owned(), index);
        }
        match settings.row {
            Some(settings) => {
                if let Some(loader) = registry.settings_loader() {
                    loader.store(settings, &mut self.builder);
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

    /// No two files of a type go by one identity: a save naming it would name either.
    fn check_identities(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
    ) {
        for loader in registry.row_loaders() {
            let Some(files) = scope.files_of_type(loader.row_type()) else {
                continue;
            };
            let clashing = files.clashing().into_iter();
            for path in clashing.filter(|path| only.is_none_or(|only| only.contains(*path))) {
                let identity = files.identity_at(path).unwrap_or(path);
                let problem = ContentProblem::new(
                    "identity",
                    format!("{identity:?} is also {}", files.sharing(path).join(", ")),
                    "one thing with it",
                );
                if identity == path {
                    self.file_error(fields_file(path), ErrorPlace::WholeFile, problem);
                } else {
                    self.json_error(fields_file(path), "/id", problem);
                }
            }
        }
    }

    fn check_rows(&mut self, registry: &ContentRegistry) {
        let content = self.content();
        let mut errors: Vec<(&'static str, String, RowCheck)> = Vec::new();
        for loader in registry.row_loaders() {
            loader.check_rows(&content, &mut errors);
        }
        for (table, path, check) in errors {
            let file = fields_file(&path);
            self.failed.insert((table, path));
            for error in check.into_errors() {
                self.json_error(file.clone(), &error.pointer, error.problem);
            }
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

    fn hash_files(&mut self) {
        let thorough = self.thorough();
        let mut files: Vec<(String, bool)> = content_files(&self.listing)
            .into_iter()
            .map(|file| (file, false))
            .collect();
        files.extend(self.media.iter().map(|file| (file.clone(), thorough)));
        let root = self.folder.clone();
        let vouched = &self.unvouched.vouched;
        let hashed: Vec<(String, io::Result<(FileHash, bool)>)> =
            self.each(files, |(file, ask)| {
                // The folder was asked of the content files as the load began; media is known only
                // once the rows that name it are read.
                let checked = vouched
                    .get(&file)
                    .cloned()
                    .or_else(|| ask.then(|| root.checked(&file)).flatten());
                let hashed = match checked {
                    Some(checked) => Ok((checked, true)),
                    None => root.read(&file).map(|bytes| (FileHash::of(&bytes), false)),
                };
                (file, hashed)
            });
        let mut hashes = BTreeMap::new();
        for (file, hashed) in hashed {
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
        self.built(FileHashes(hashes));
        self.built(BundlePartLists::of(&self.listing));
    }

    fn has_settings(&mut self, registry: &ContentRegistry) -> bool {
        registry
            .settings_loader()
            .is_some_and(|loader| loader.built(&self.content()))
    }

    /// Runs the hooks of `step`, each noted on the program's timeline by the step and its name.
    fn run_step(&mut self, registry: &ContentRegistry, step: LoadStep) {
        for (_, name, hook) in registry.hooks.iter().filter(|(at, ..)| *at == step) {
            let began = Instant::now();
            hook(self);
            let lasted = began.elapsed();
            if lasted >= NOTED_HOOK {
                timeline::note(format!("load: {step:?}: {name}"), began, lasted);
            }
        }
    }

    fn check_fixtures(&mut self, registry: &ContentRegistry) {
        for fixture in &registry.fixtures {
            (fixture.check)(self, registry.fixtures_required);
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
        if found != version {
            self.json_error(
                SETTINGS_FILE,
                "/content_version",
                ContentProblem::new(
                    VERSION_RULE,
                    format!("{:?}", found.0),
                    format!("{:?}", version.0),
                ),
            );
        }
    }
}

/// What a file held, as every file of a game is told apart: the hex of its BLAKE3 hash, and its
/// size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

pub struct FileHashes(pub BTreeMap<String, FileHash>);

/// What each bundle of a folder holds, by a hash of the names of its parts.
pub struct BundlePartLists(pub BTreeMap<String, FileHash>);

impl BundlePartLists {
    fn of(listing: &Listing) -> BundlePartLists {
        BundlePartLists(
            listing
                .parts
                .iter()
                .map(|(bundle, parts)| (bundle.clone(), parts_hash(parts)))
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

    /// The content files of `listing` that `folder` doesn't vouch for, the folder asked of each
    /// file in turn on this thread: what a reader works out lazily, behind a lock the workers of
    /// a parallel load may be waiting on, where work handed to those workers would never run.
    pub(super) fn of_in_turn(folder: &dyn ContentFolder, listing: &Listing) -> Unvouched {
        Unvouched::partitioned(
            content_files(listing)
                .into_iter()
                .map(|file| (folder.checked(&file), file))
                .collect(),
        )
        .with_bundles(folder, listing)
    }

    /// These, and every bundle of `listing` whose parts `folder` doesn't vouch for: one a part
    /// came to or went from since.
    fn with_bundles(mut self, folder: &dyn ContentFolder, listing: &Listing) -> Unvouched {
        self.files.extend(
            listing
                .parts
                .iter()
                .filter(|(bundle, parts)| !folder.checked_parts(bundle, &parts_hash(parts)))
                .map(|(bundle, _)| bundle.clone()),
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

    /// Whether any of them is a file of the row at `path` of `table`, or lies outside `table`.
    pub(super) fn reach(&self, listing: &Listing, table: &str, path: &str) -> bool {
        let rows = listing.content.get(table).map_or(&[][..], Vec::as_slice);
        self.files.iter().any(|file| {
            let row = listing.bundle_holding(file).unwrap_or(file);
            row == path
                || rows
                    .binary_search_by(|listed| listed.as_str().cmp(row))
                    .is_err()
        })
    }
}

/// The settings and every file of every content file the listing holds.
fn content_files(listing: &Listing) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    if listing.settings {
        files.push(SETTINGS_FILE.to_owned());
    }
    for paths in listing.content.values() {
        for path in paths {
            match listing.parts.get(path) {
                Some(parts) => files.extend(parts.iter().map(|part| format!("{path}/{part}"))),
                None => files.push(path.clone()),
            }
        }
    }
    files
}

pub(super) struct ParsedFile {
    pub(super) row: Option<Box<dyn Any + Send + Sync>>,
    index: Option<Arc<JsonIndex>>,
    parts: Vec<(String, Arc<JsonIndex>)>,
    pub(super) errors: Vec<LoadError>,
    /// Every media file the file names, as far as it names files there are.
    media: Vec<String>,
    /// Every content file the file names, as far as it names files there are.
    names: Vec<FileKey>,
    /// Whether the file loaded whole, as `Loading::broken` says.
    whole: bool,
}

/// A content file's row, as a load reads it.
pub(super) enum LoadedRow {
    Parsed(Box<dyn Any + Send + Sync>),
    /// The very row an earlier load read, shared with the content it made.
    Kept(Arc<dyn Any + Send + Sync>),
}

/// What a load does with a content file: parse it, or keep the row an earlier load read of it.
enum FileRead {
    Parsed(ParsedFile),
    Kept(Arc<dyn Any + Send + Sync>, RowNamed),
}

/// The files a content file's row names, as far as there are such files.
#[derive(Clone)]
struct RowNamed {
    media: Vec<String>,
    files: Vec<FileKey>,
}

/// The listing of a folder whose paths the folder tells apart, kept for the next load of the
/// same paths.
struct ListedPaths {
    paths: u64,
    listing: Arc<Listing>,
    errors: Vec<LoadError>,
}

/// Built into content a load made: the listing and the scope it read its rows in, and what each
/// row named.
struct RowsRead {
    listing: Arc<Listing>,
    scope: ContentScope,
    named: HashMap<FileKey, RowNamed>,
}

/// The rows a load takes in from the content an earlier thorough load made, every rule held:
/// those of every file the folder vouches for, read among the same files by the same ids, so
/// every reference in them still names what it named.
struct KeptRows {
    earlier: Content,
    /// Every row with a file the folder doesn't vouch for.
    unvouched: HashSet<String>,
}

impl KeptRows {
    fn of(loading: &Loading, scope: &ContentScope) -> Option<KeptRows> {
        let earlier = loading.passed_earlier()?;
        let read = earlier.try_built::<RowsRead>()?;
        let alike = read.scope.same_ids(scope) && read.listing.media == loading.listing.media;
        alike.then(|| KeptRows {
            earlier: earlier.clone(),
            unvouched: loading
                .unvouched
                .files
                .iter()
                .map(|file| {
                    loading
                        .listing
                        .bundle_holding(file)
                        .unwrap_or(file)
                        .to_owned()
                })
                .collect(),
        })
    }

    fn row(
        &self,
        loader: &dyn TableLoader,
        path: &str,
    ) -> Option<(Arc<dyn Any + Send + Sync>, &RowNamed)> {
        if self.unvouched.contains(path) {
            return None;
        }
        let named = self
            .earlier
            .built::<RowsRead>()
            .named
            .get(&(loader.name(), path.to_owned()))?;
        Some((self.earlier.read_row(loader.row_type(), path)?, named))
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

/// A file read and parsed as JSON, before any type reads it.
struct ReadFile {
    file: String,
    value: Option<serde_json::Value>,
    index: Option<Arc<JsonIndex>>,
    errors: Vec<LoadError>,
}

/// The scope of every content and media path `listing` holds, which the files it lists are read
/// in, each going by the identity `identities` gives for it, or by its path.
pub(super) fn listing_scope(
    registry: &ContentRegistry,
    listing: &Listing,
    identities: Vec<(String, Option<String>)>,
) -> ContentScope {
    let mut stated: HashMap<String, Option<String>> = identities.into_iter().collect();
    let mut scope = ContentScope::new();
    for loader in registry.row_loaders() {
        let files = listing.paths_of(loader.name()).into_iter().map(|path| {
            let id = stated.remove(&path).flatten();
            (path, id)
        });
        let table = ScopeTable {
            name: loader.name(),
            files: Arc::new(FileNames::new(files)),
        };
        scope.insert_table(loader.row_type(), table);
    }
    scope.media(listing.media.clone());
    scope.bundles(registry.bundle_tables());
    scope
}

/// Every content file `listing` holds of a type saves name: those that may state an identity.
pub(super) fn saved_files(registry: &ContentRegistry, listing: &Listing) -> Vec<String> {
    registry
        .row_loaders()
        .iter()
        .filter(|loader| loader.saved())
        .flat_map(|loader| listing.paths_of(loader.name()))
        .collect()
}

/// The content file at `path` read and parsed by `loader`, with the parts of its bundle.
pub(super) fn parse_file(
    registry: &ContentRegistry,
    loader: &dyn TableLoader,
    root: &Arc<dyn ContentFolder>,
    listing: &Listing,
    scope: &ContentScope,
    thorough: bool,
    path: &str,
) -> ParsedFile {
    let file = read_file(root.as_ref(), &fields_file(path));
    let mut parsed = parse_read(file, scope, &registry.list_kinds, &|value| {
        loader.parse_value(value)
    });
    if let Some(row) = parsed.row.as_mut() {
        let parts = listing.parts.get(path).map_or(&[][..], Vec::as_slice);
        let mut reader = Parts::new(path, parts, root, scope, thorough);
        loader.read_parts(row.as_mut(), &mut reader);
        let read = reader.finish();
        parsed.errors.extend(read.errors);
        parsed.parts.extend(read.indexes);
        parsed.media.extend(read.media);
        parsed.names.extend(read.names);
        parsed.whole &= read.whole;
    }
    parsed
}

/// The game's settings read and parsed by the registry's settings type.
pub(super) fn parse_settings(
    registry: &ContentRegistry,
    root: &dyn ContentFolder,
    scope: &ContentScope,
) -> ParsedFile {
    parse_read(
        read_file(root, SETTINGS_FILE),
        scope,
        &registry.list_kinds,
        &|value| {
            registry
                .settings_loader()
                .map(|loader| loader.parse_value(value))
                .unwrap_or_else(|| Ok(Box::new(())))
        },
    )
}

fn read_file(root: &dyn ContentFolder, file: &str) -> ReadFile {
    let mut read = ReadFile {
        file: file.to_owned(),
        value: None,
        index: None,
        errors: Vec::new(),
    };
    let text = match root.read(file) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                read.errors.push(whole_file(
                    file,
                    "unreadable file",
                    "not UTF-8",
                    "a UTF-8 JSON file",
                ));
                return read;
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return read,
        Err(error) => {
            read.errors.push(whole_file(
                file,
                "unreadable file",
                error,
                "a readable file",
            ));
            return read;
        }
    };
    let index = Arc::new(JsonIndex::of(&text));
    match parse_json(&text) {
        Ok(value) => read.value = Some(value),
        Err(error) => read.errors.push(shape_error(file, &error, &index, &[])),
    }
    read.index = Some(index);
    read
}

fn parse_read(
    read: ReadFile,
    scope: &ContentScope,
    list_kinds: &[ListKind],
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
) -> ParsedFile {
    let mut parsed = ParsedFile {
        row: None,
        index: read.index,
        parts: Vec::new(),
        errors: read.errors,
        media: Vec::new(),
        names: Vec::new(),
        whole: false,
    };
    let (Some(value), Some(index)) = (read.value, parsed.index.clone()) else {
        return parsed;
    };
    let (result, read_scope) = with_content(scope.clone(), || parse(&value));
    match result {
        Ok(row) => {
            parsed.row = Some(row);
            parsed.media = named_media(read_scope.leaves());
            parsed.names = named_files(read_scope.leaves());
            parsed.whole = !names_missing_files(read_scope.leaves());
            let probe = |pointers: &[&str]| reads_references(scope, &value, pointers, parse);
            parsed.errors.extend(reference_errors(
                &read.file,
                read_scope.leaves(),
                &index,
                probe,
            ));
        }
        Err(error) => parsed
            .errors
            .push(shape_error(&read.file, &error, &index, list_kinds)),
    }
    parsed
}

/// Whether `leaves` name a content file that isn't there.
pub(super) fn names_missing_files(leaves: &[Leaf]) -> bool {
    leaves
        .iter()
        .any(|leaf| matches!(leaf.kind, LeafKind::Row(_)) && leaf.problem.is_some())
}

/// Every content file `leaves` name that is there.
pub(super) fn named_files(leaves: &[Leaf]) -> Vec<FileKey> {
    leaves
        .iter()
        .filter_map(|leaf| match leaf.kind {
            LeafKind::Row(table) if leaf.problem.is_none() => Some((table, leaf.value.clone())),
            _ => None,
        })
        .collect()
}

/// Every media file `leaves` name that is there.
pub(super) fn named_media(leaves: &[Leaf]) -> Vec<String> {
    leaves
        .iter()
        .filter(|leaf| leaf.kind == LeafKind::Asset && leaf.problem.is_none())
        .map(|leaf| leaf.value.clone())
        .collect()
}

fn whole_file(
    file: &str,
    rule: &'static str,
    found: impl Display,
    expected: impl Display,
) -> LoadError {
    LoadError {
        file: file.to_owned(),
        at: ErrorPlace::WholeFile,
        problem: ContentProblem::new(rule, found, expected),
    }
}

pub fn reference_errors(
    file: &str,
    leaves: &[Leaf],
    index: &JsonIndex,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<LoadError> {
    placed(leaves, index, |leaf| leaf.problem.is_some(), probe)
        .into_iter()
        .filter_map(|(leaf, found)| {
            Some(LoadError {
                file: file.to_owned(),
                at: found.map_or(ErrorPlace::WholeFile, |value| ErrorPlace::Json {
                    line: value.line,
                    column: value.column,
                    pointer: value.pointer.clone(),
                }),
                problem: leaf.reported()?,
            })
        })
        .collect()
}

/// Where each leaf is written: an occurrence of its value. The parse may meet the leaves in another
/// order than the file has them (flattened fields are read in declaration order), so leaves are
/// matched to occurrences per value. When a value is written in more places than it is read as a
/// reference (a script node named like a quest), `probe` tells which of those places are
/// references, all in one go. Only the leaves `needed` picks are placed.
fn placed<'a>(
    leaves: &'a [Leaf],
    index: &'a JsonIndex,
    needed: impl Fn(&Leaf) -> bool,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<(&'a Leaf, Option<&'a IndexedValue>)> {
    if !leaves.iter().any(&needed) {
        return leaves.iter().map(|leaf| (leaf, None)).collect();
    }
    let mut occurrences: HashMap<&'a str, Vec<&'a IndexedValue>> = HashMap::new();
    for value in index.strings() {
        if let Some(string) = value.string.as_deref() {
            occurrences.entry(string).or_default().push(value);
        }
    }
    let mut by_value: HashMap<&'a str, Vec<usize>> = HashMap::new();
    for (at, leaf) in leaves.iter().enumerate() {
        by_value.entry(leaf.value.as_str()).or_default().push(at);
    }
    let groups: Vec<(Vec<usize>, Vec<&'a IndexedValue>)> = by_value
        .into_iter()
        .filter(|(_, read)| read.iter().any(|&at| needed(&leaves[at])))
        .map(|(value, read)| (read, occurrences.remove(value).unwrap_or_default()))
        .collect();
    let ambiguous: Vec<&str> = groups
        .iter()
        .filter(|(read, written)| written.len() > read.len())
        .flat_map(|(_, written)| written.iter().map(|place| place.pointer.as_str()))
        .collect();
    let references = if ambiguous.is_empty() {
        HashSet::new()
    } else {
        probe(&ambiguous)
    };
    let mut found: Vec<Option<&'a IndexedValue>> = vec![None; leaves.len()];
    for (read, written) in groups {
        let places = if written.len() > read.len() {
            let probed: Vec<&IndexedValue> = written
                .iter()
                .copied()
                .filter(|place| references.contains(&place.pointer))
                .collect();
            if probed.is_empty() { written } else { probed }
        } else {
            written
        };
        for (at, place) in read.into_iter().zip(places) {
            found[at] = Some(place);
        }
    }
    leaves.iter().zip(found).collect()
}

/// Which of `pointers` in `value` the parse reads as a reference: each place is given a marker of
/// its own and the whole is parsed once, a place whose marker the parse refuses put back as it was
/// and the rest parsed again.
fn reads_references(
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
            *slot = serde_json::Value::String(marker.clone());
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

/// Whether `pointer` is `node` or lies inside it.
fn within(pointer: &str, node: &str) -> bool {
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

pub(super) fn shape_error(
    file: &str,
    error: &ParseError,
    index: &JsonIndex,
    list_kinds: &[ListKind],
) -> LoadError {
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
                "invalid json",
                message,
                "one JSON object: no comments, no trailing commas",
            ),
        };
    }
    let (line, column) = index
        .position(&pointer)
        .unwrap_or((inner.line().max(1), inner.column().max(1)));
    let at = ErrorPlace::Json {
        line,
        column,
        pointer: pointer.clone(),
    };
    LoadError {
        file: file.to_owned(),
        at,
        problem: classify_shape(&message, &pointer, list_kinds),
    }
}

/// What is wrong with a value that didn't parse as its type.
pub fn shape_problem(error: &ParseError) -> ContentProblem {
    classify_shape(&message_of(&error.inner), &error.pointer, &[])
}

fn message_of(error: &serde_json::Error) -> String {
    let message = error.to_string();
    message
        .split(" at line ")
        .next()
        .unwrap_or(&message)
        .to_owned()
}

fn classify_shape(message: &str, pointer: &str, list_kinds: &[ListKind]) -> ContentProblem {
    if let Some(rest) = message.strip_prefix("missing field `") {
        let field = rest.trim_end_matches('`');
        return ContentProblem::new(
            "missing field",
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
        let list = pointer
            .rsplit('/')
            .nth(1)
            .and_then(|parent| list_kinds.iter().find(|kind| kind.field == parent));
        return ContentProblem::new(
            list.map_or("unknown variant", |kind| kind.rule),
            format!("{variant:?}"),
            expected_options(list.map_or("a variant", |kind| kind.expected), &options),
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

pub(super) trait TableLoader: Send + Sync {
    fn name(&self) -> &'static str;
    fn row_type(&self) -> TypeId;
    fn shape(&self) -> FileShape;
    fn parts(&self) -> &'static [PartSpec];
    fn written_parts(&self) -> &'static [PartSpec];
    fn streamed_parts(&self) -> &'static [PartSpec];
    fn part_shapes(&self, settings: &SchemaSettings) -> BTreeMap<String, serde_json::Value>;
    fn schema(&self, settings: &SchemaSettings) -> serde_json::Value;
    fn picked_from_table(&self) -> bool;
    fn saved(&self) -> bool;
    fn parse_value(&self, value: &serde_json::Value) -> ParseResult;
    fn read_parts(&self, row: &mut (dyn Any + Send + Sync), parts: &mut Parts);
    fn finish(
        &self,
        files: Arc<FileNames>,
        rows: Vec<(String, LoadedRow)>,
        builder: &mut ContentBuilder,
    );
    fn check_rows(&self, content: &Content, errors: &mut Vec<(&'static str, String, RowCheck)>);
    fn write_rows(&self, content: &Content, writer: &mut FileWriter) -> io::Result<()>;
    fn write_row(&self, row: &dyn Any, path: &str, writer: &mut FileWriter) -> io::Result<()>;
    fn fresh_row(&self, near: &Nearby) -> Result<AnyRow, String>;
}

/// The schema settings every shape is worked out in, shared with the tools that work out shapes
/// of their own, so theirs read as the registry's do.
pub fn shape_settings() -> SchemaSettings {
    SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true)
}

fn shape_of<T: JsonSchema>(settings: &SchemaSettings) -> serde_json::Value {
    settings
        .clone()
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// Writes the fields of `row`, the content file at `path`, into the file that keeps them, stating
/// the identity it goes by in the scope written in, where that is not the path it is written for.
pub(super) fn write_fields<Row: Serialize>(
    row: &Row,
    path: &str,
    writer: &mut FileWriter,
) -> io::Result<()> {
    let filed = in_scope(|scope| {
        let identity = scope.identity_at(path)?;
        Some(Filed::of(&scope.written(path), identity, row))
    })
    .flatten()
    .unwrap_or(Filed::unstated(row));
    writer.json(&fields_file(path), &filed)
}

struct RowLoader<Row> {
    parts: Option<BundleParts<Row>>,
    marker: PhantomData<fn() -> Row>,
}

struct BundleParts<Row> {
    specs: &'static [PartSpec],
    written: &'static [PartSpec],
    streamed: &'static [PartSpec],
    read: fn(&mut Row, &mut Parts),
    write: fn(&Row, &str, &mut FileWriter) -> io::Result<()>,
    shapes: fn(&SchemaSettings) -> BTreeMap<&'static str, serde_json::Value>,
}

impl<Row: ContentFile> TableLoader for RowLoader<Row> {
    fn name(&self) -> &'static str {
        Row::TABLE
    }

    fn row_type(&self) -> TypeId {
        TypeId::of::<Row>()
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
        if Row::SAVED {
            shape_of::<Filed<Row>>(settings)
        } else {
            shape_of::<Row>(settings)
        }
    }

    fn picked_from_table(&self) -> bool {
        Row::PICKED_FROM_TABLE
    }

    fn saved(&self) -> bool {
        Row::SAVED
    }

    fn parse_value(&self, value: &serde_json::Value) -> ParseResult {
        parse_row::<Row>(value).map(|Filed { own: row, .. }| {
            row.read_held();
            Box::new(row) as Box<dyn Any + Send + Sync>
        })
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

    fn check_rows(&self, content: &Content, errors: &mut Vec<(&'static str, String, RowCheck)>) {
        for (id, row) in content.table::<Row>().iter() {
            let mut check = RowCheck::default();
            row.check(&mut check);
            if !check.is_empty() {
                errors.push((Row::TABLE, id.path(content).to_owned(), check));
            }
        }
    }

    fn write_rows(&self, content: &Content, writer: &mut FileWriter) -> io::Result<()> {
        for (id, row) in content.table::<Row>().iter() {
            self.write_row(row, id.path(content), writer)?;
        }
        Ok(())
    }

    fn write_row(&self, row: &dyn Any, path: &str, writer: &mut FileWriter) -> io::Result<()> {
        let row = row
            .downcast_ref::<Row>()
            .expect("a file written by its own loader");
        write_fields(row, path, writer)?;
        if let Some(bundle) = &self.parts {
            (bundle.write)(row, path, writer)?;
        }
        Ok(())
    }

    fn fresh_row(&self, near: &Nearby) -> Result<AnyRow, String> {
        Ok(Box::new(Row::fresh(near)?))
    }
}

fn no_modules(table: &str) -> String {
    format!("{} {table} files hold no modules", article(table))
}

/// `value`, the fields of a file of the type, as its row beside the identity it states.
pub(super) fn parse_row<Row: ContentFile>(
    value: &serde_json::Value,
) -> Result<Filed<Row>, ParseError> {
    let filed = if Row::SAVED { apart(value)? } else { None };
    match filed {
        Some(filed) => {
            let row = parse_value(&filed.own)?;
            Ok(filed.with_own(row))
        }
        None => Ok(Filed::unstated(parse_value(value)?)),
    }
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

pub(super) trait SettingsLoader: Send + Sync {
    fn parse_value(&self, value: &serde_json::Value) -> ParseResult;
    fn shape(&self, settings: &SchemaSettings) -> serde_json::Value;
    fn store(&self, settings: Box<dyn Any + Send + Sync>, builder: &mut ContentBuilder);
    fn set_aside(&self, builder: &mut ContentBuilder);
    fn built(&self, content: &Content) -> bool;
    fn version<'a>(&self, content: &'a Content) -> Option<&'a ContentVersion>;
    fn write(&self, content: &Content, writer: &mut FileWriter) -> io::Result<()>;
    fn write_value(&self, settings: &dyn Any, writer: &mut FileWriter) -> io::Result<()>;
}

struct SettingsOf<G>(PhantomData<fn() -> G>);

impl<G: SettingsFile> SettingsLoader for SettingsOf<G> {
    fn shape(&self, settings: &SchemaSettings) -> serde_json::Value {
        shape_of::<G>(settings)
    }

    fn parse_value(&self, value: &serde_json::Value) -> ParseResult {
        parse_value::<G>(value).map(|settings| Box::new(settings) as Box<dyn Any + Send + Sync>)
    }

    fn store(&self, settings: Box<dyn Any + Send + Sync>, builder: &mut ContentBuilder) {
        let settings = *settings
            .downcast::<G>()
            .expect("settings parsed by their own loader");
        builder.built(settings);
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

    fn write(&self, content: &Content, writer: &mut FileWriter) -> io::Result<()> {
        if self.built(content) {
            self.write_value(content.built::<G>(), writer)?;
        }
        Ok(())
    }

    fn write_value(&self, settings: &dyn Any, writer: &mut FileWriter) -> io::Result<()> {
        let settings = settings
            .downcast_ref::<G>()
            .expect("settings written by their own loader");
        writer.json(SETTINGS_FILE, settings)
    }
}

fn module_rules<Row: ModuleSet>(loading: &mut Loading) {
    let content = loading.content();
    let mut errors: Vec<(ContentId<Row>, usize, String)> = Vec::new();
    with_content(ContentScope::of(&content), || {
        for (id, row) in content.table::<Row>().iter() {
            let mut seen = Vec::new();
            for (index, module) in row.modules().iter().enumerate() {
                if Row::rule(module) != ModuleRule::AtMostOne {
                    continue;
                }
                let kind = std::mem::discriminant(module);
                if seen.contains(&kind) {
                    errors.push((id, index, TypeTag::of(module).unwrap_or_default()));
                } else {
                    seen.push(kind);
                }
            }
        }
    });
    for (id, index, tag) in errors {
        loading.row_error(
            id,
            &format!("/{MODULES}/{index}"),
            ContentProblem::new(
                "too many",
                format!("a second {tag} module"),
                format!(
                    "at most one {tag} module on {} {} row",
                    article(Row::TABLE),
                    Row::TABLE
                ),
            ),
        );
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
        let temp = path.with_extension(format!(
            "{}.tmp",
            path.extension().and_then(|e| e.to_str()).unwrap_or("")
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

/// Writes every file of the game `content` is that `writer` wants, as the editor writes them.
pub fn write_into(
    registry: &ContentRegistry,
    content: &Content,
    writer: &mut FileWriter,
) -> io::Result<()> {
    with_content(ContentScope::of(content), || {
        if let Some(settings) = registry.settings_loader() {
            settings.write(content, writer)?;
        }
        for loader in registry.row_loaders() {
            loader.write_rows(content, writer)?;
        }
        for folder in registry.folder_writers() {
            folder(content, writer)?;
        }
        Ok(())
    })
    .0
}

/// Every fixture of `F` is at its path, keeping what the engine reads from it, and a type whose
/// files are all fixtures holds no other file.
fn check_fixture<F: Fixture>(loading: &mut Loading, required: bool) {
    let content = loading.content();
    let table = F::Row::TABLE;
    let mut ids = HashMap::new();
    for fixture in F::VARIANTS {
        let path = fixture.path();
        let Some(id) = content.table::<F::Row>().id_of(&path) else {
            if !required {
                continue;
            }
            loading.file_error(
                path.clone(),
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "missing fixture",
                    format!("no {table} {} at {path}", fixture.name()),
                    format!("the {table} the engine requires at {path}"),
                ),
            );
            continue;
        };
        ids.insert(fixture.name(), id);
        if !required {
            continue;
        }
        let Some(Ok(row)) = content.table::<F::Row>().get(id).map(serde_json::to_value) else {
            continue;
        };
        let mut check = RowCheck::default();
        for lock in fixture.locks() {
            lock.check(&row, &mut check);
        }
        loading.row_errors(id, check);
    }
    loading.built(FixtureIds::<F>(ids));
    if !required || !F::WHOLE_TABLE {
        return;
    }
    let fixed: Vec<String> = F::VARIANTS.iter().map(|fixture| fixture.path()).collect();
    for (id, _) in content.table::<F::Row>().iter() {
        let path = id.path(&content);
        if !fixed.iter().any(|fixed| fixed == path) {
            loading.file_error(
                path,
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "file the engine never reads",
                    path,
                    format!(
                        "only the {table} fixtures the engine requires, under {}/",
                        fixture_dir(F::FOLDER)
                    ),
                ),
            );
        }
    }
}
