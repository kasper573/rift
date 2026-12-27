use std::any::{Any, TypeId};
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
use super::based::{Laid, Layer, Lays};
use super::bundle::{Bundle, PartSpec, Parts};
use super::called::{NamedKind, PlacesOf, ThingNames};
use super::check::RowCheck;
use super::files::{
    FileShape, FileType, Listing, RULES_FILE, SETTINGS, SETTINGS_FILE, bundle_of, default_file,
    default_named, fields_file, fields_text, keeps, name_of, part_file, table_of, with_fields,
    without_extension,
};
use super::id::{
    ContentId, ContentScope, Leaf, LeafInText, LeafKind, ScopeTable, enter_content, in_scope,
    nearest, with_content,
};
use super::identity::{BASED_ON, FileNames, Filed, Header, Heads, ID, apart, read_header};
use super::layers::{LayerFile, Layers, Placed, Under};
use super::locate::{IndexedValue, JsonIndex, escape, unescape};
use super::mark::SchemaMark;
use super::needed::{Lack, default_heads, default_lacks, default_states};
use super::reader::FolderReader;
use super::report::{
    ContentProblem, ErrorPlace, INVALID_JSON, LoadError, LoadReport, SAME_IDENTITY, VERSION_RULE,
    Weight, article,
};
use super::rows::{
    ListedNames, WORD, Worded, no_word, read_references, read_rules, row_pointer, rules_json,
    rules_shape, word_twice,
};
use super::stated_once::TWICE;
use super::table::{
    Content, ContentBuilder, ContentFile, ListedRow, NamedContent, ReadRow, RowList, Table,
};
use super::text::{ThingRef, references_in};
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

pub type FolderWriter = Box<dyn Fn(&Content, &mut FileWriter) -> io::Result<()> + Send + Sync>;

#[derive(Default)]
pub struct ContentRegistry {
    rows: Vec<Box<dyn TableLoader>>,
    /// Each hook with the step it runs at and the name of its type, which tells whose it is.
    hooks: Vec<(LoadStep, &'static str, Hook)>,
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
            let written = index.strings().iter().map(|string| ((), string)).collect();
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
            references.extend(stated.map(|string| {
                Reference {
                    kind: LeafKind::Row(laying.name()),
                    value: base.clone(),
                    known: unread
                        .files_named(laying.name())
                        .is_some_and(|files| files.id_at(base).is_some()),
                    pointer: string.pointer.clone(),
                    key: string.key,
                    in_text: None,
                    line: string.line,
                    column: string.column,
                }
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
            known: leaf.problem.is_none(),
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
    let told = Told { build, outcome };
    load_folder(registry, folder, told, purpose, earlier, Stance::Held).map_err(|kept| kept.report)
}

/// What a load's report says of who made it and what became of the game.
#[derive(Clone, Copy)]
pub(super) struct Told<'t> {
    pub build: &'t str,
    pub outcome: &'t str,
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
    told: Told,
    purpose: LoadPurpose,
    earlier: Option<Content>,
    stance: Stance,
) -> Result<Content, Box<KeptFrom>> {
    std::thread::scope(|beside| {
        // Hashing every shape takes a while and needs nothing of the folder, whose rows are held
        // to the version only once they are read.
        beside.spawn(|| registry.version());
        load_rows(registry, folder, told, purpose, earlier, stance)
    })
}

fn load_rows(
    registry: &ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    Told { build, outcome }: Told,
    purpose: LoadPurpose,
    earlier: Option<Content>,
    stance: Stance,
) -> Result<Content, Box<KeptFrom>> {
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
        folder: folder.clone(),
        listing,
        unvouched,
        builder: ContentBuilder::default(),
        snapshot: None,
        errors,
        flaws: Vec::new(),
        gaps: Vec::new(),
        gapped: HashSet::new(),
        unfinished: HashSet::new(),
        layered: HashMap::new(),
        warnings: Vec::new(),
        indexes: HashMap::new(),
        failed: HashSet::new(),
        broken: HashSet::new(),
        names: HashMap::new(),
        settings_names: Vec::new(),
        settings_broken: false,
        media: Vec::new(),
        hashed: Vec::new(),
        hashed_early: HashMap::new(),
        kept: HashMap::new(),
        purpose,
        stance,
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
    if !loading.gapped.is_empty() {
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    timeline::time("load: check rows", || loading.check_rows(registry));
    let version = registry.version();
    loading.check_version(registry, &version);
    loading.run_step(registry, LoadStep::Rows);
    if !loading.gapped.is_empty() {
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    loading.set_aside(registry);
    timeline::time("load: hash files", || loading.hash_files());
    loading.run_step(registry, LoadStep::Files);
    loading.run_step(registry, LoadStep::Expand);
    loading.run_step(registry, LoadStep::Assemble);
    loading.run_step(registry, LoadStep::Across);
    if loading.has_settings(registry) {
        loading.run_step(registry, LoadStep::Settings);
    }
    if loading.failed.is_empty() {
        loading.run_step(registry, LoadStep::Whole);
    }
    if !loading.unfinished.is_empty() {
        loading.gapped = std::mem::take(&mut loading.unfinished);
        let errors = std::mem::take(&mut loading.errors);
        return Err(kept_from(loading, distinct(errors)));
    }
    loading.built(version.clone());
    loading.built(LoadedFrom(folder.clone()));
    if loading.errors.is_empty() {
        loading.run_step(registry, LoadStep::Compile);
    }
    if loading.errors.is_empty() {
        let mut warnings = std::mem::take(&mut loading.warnings);
        warnings.sort_by(|a, b| (&a.file, &a.problem.found).cmp(&(&b.file, &b.problem.found)));
        loading.built(LoadWarnings(warnings));
        let flaws = std::mem::take(&mut loading.flaws);
        // A load that found flaws vouches for nothing, so the next finds them again.
        let flaws = distinct(flaws);
        let passed = purpose == LoadPurpose::Check && flaws.is_empty() && loading.gaps.is_empty();
        loading.built(LoadFlaws((!flaws.is_empty()).then(|| {
            LoadReport::new(folder.name(), build, version.0.clone(), outcome, flaws)
        })));
        if passed {
            loading.built(PassedThorough);
        }
        let mut gaps = distinct(std::mem::take(&mut loading.gaps));
        gaps.sort_by(|a, b| (&a.file, a.at.pointer()).cmp(&(&b.file, b.at.pointer())));
        loading.built(LoadGaps(gaps));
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

/// Every value a game loaded to be worked on still lacks, each of which keeps it from being played.
pub(super) struct LoadGaps(pub Vec<LoadError>);

/// Built into content read with something else in the place of what a thing of the game lacks or
/// has wrong.
struct StandsIn;

/// Built into content the loader made: the folder it was loaded from, which tells what each file
/// states of its own.
struct LoadedFrom(Arc<dyn ContentFolder>);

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

    /// Every value the game still lacks before it can be played, where it was loaded to be worked
    /// on.
    pub fn gaps(&self) -> &[LoadError] {
        self.try_built::<LoadGaps>().map_or(&[], |gaps| &gaps.0)
    }

    /// This content as that of a game that still lacks `gaps`, read with something else in place
    /// of what lacks them.
    pub(super) fn with_gaps(&self, gaps: Vec<LoadError>) -> Content {
        self.with_built(LoadGaps(gaps)).with_built(StandsIn)
    }

    /// Whether the game was read with something else in the place of what a thing of it lacks or
    /// has wrong: what this content holds is then not all what the game's files state.
    pub fn stands_in(&self) -> bool {
        self.has_built::<StandsIn>()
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
        .flat_map(|file| contents_of(registry, &listing, scope, file))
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
        gaps: Vec::new(),
        gapped: HashSet::new(),
        unfinished: HashSet::new(),
        layered: HashMap::new(),
        warnings: Vec::new(),
        indexes: HashMap::new(),
        failed: HashSet::new(),
        broken: HashSet::new(),
        names: HashMap::new(),
        settings_names: Vec::new(),
        settings_broken: false,
        media: Vec::new(),
        hashed: Vec::new(),
        hashed_early: HashMap::new(),
        kept: HashMap::new(),
        purpose: LoadPurpose::Check,
        stance: Stance::Held,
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
        errors: distinct(loading.errors),
        read,
    }
}

/// What checking files finds: every problem they have on their own, and every content file among
/// them that read whole, as `FolderReader::read` reads it.
pub struct CheckedFiles {
    pub errors: Vec<LoadError>,
    pub read: Vec<ReadRow>,
}

/// The content `file` is, or is a part of, when the listing holds it, and all that is laid over it:
/// a content file, a bundle, the settings or the rules.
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
        let mut over = listing.paths_of(table);
        over.push(match table {
            SETTINGS => SETTINGS_FILE.to_owned(),
            _ => file.to_owned(),
        });
        return over;
    }
    let held = listing.bundle_holding(file).unwrap_or(file);
    let listed = listing.content.values().any(|paths| {
        paths
            .binary_search_by(|path| path.as_bytes().cmp(held.as_bytes()))
            .is_ok()
    });
    if !listed {
        return Vec::new();
    }
    let mut contents = vec![held.to_owned()];
    if (fields_file(held) == file || without_extension(file) == Some(held))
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
    /// Every media file outside the bundles that a content file, a default file, the rules or the
    /// settings name, sorted. A load refuses each of them it doesn't find, whether or not a thing
    /// of the game takes it, so whoever is sent the game is sent them all.
    media: Vec<String>,
    /// The files the folder didn't vouch for, hashed by this load.
    hashed: Vec<(String, FileHash)>,
    /// The hash of each file hashed as the rows were read, until every file is.
    hashed_early: HashMap<String, FileHash>,
    /// The paths of the rows taken in as the earlier load read them, by their type's name.
    kept: HashMap<&'static str, HashSet<String>>,
    purpose: LoadPurpose,
    stance: Stance,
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
        let (table, path) = id.read_with(content);
        (self.kept.get(table)).is_some_and(|kept| kept.contains(&path))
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

    pub fn built<T: Any + Send + Sync>(&mut self, value: T) {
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
        self.error(LoadError {
            file: file.into(),
            at,
            problem,
        });
    }

    pub fn json_error(&mut self, file: impl Into<String>, pointer: &str, problem: ContentProblem) {
        let file = self.stating(file.into(), pointer);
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

    /// The content file `file` is, or is a part of.
    fn thing_of(&self, file: &str) -> Option<FileKey> {
        let path = self.listing.bundle_holding(file).unwrap_or(file);
        let holds = |paths: &Vec<String>| {
            let found = paths.binary_search_by(|held| held.as_bytes().cmp(path.as_bytes()));
            found.is_ok()
        };
        let (table, _) = self
            .listing
            .content
            .iter()
            .find(|(_, paths)| holds(paths))?;
        Some((*table, path.to_owned()))
    }

    /// Something the game loads with but should know it pays for, at `pointer` in `file`.
    pub fn json_warning(
        &mut self,
        file: impl Into<String>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let file = self.stating(file.into(), pointer);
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
        let (file, at) = id.kept_at(&self.content());
        self.json_warning(file, &format!("{at}{pointer}"), problem);
    }

    /// A problem at `pointer` in the file holding the fields of `id`.
    pub fn row_error<Row: ContentFile>(
        &mut self,
        id: ContentId<Row>,
        pointer: &str,
        problem: ContentProblem,
    ) {
        let (file, at) = id.kept_at(&self.content());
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

    /// Whether another file of the game, its rules or its settings name `id`.
    pub fn is_named<Row: ContentFile>(&self, content: &Content, id: ContentId<Row>) -> bool {
        let path = id.path(content);
        let is_it = |(table, named): &FileKey| *table == Row::TABLE && named == path;
        let mut files = self.names.iter().filter(|(file, _)| !is_it(file));
        files.any(|(_, names)| names.iter().any(is_it)) || self.settings_names.iter().any(is_it)
    }

    pub fn rows<'c, Row: ContentFile>(
        &self,
        content: &'c Content,
    ) -> Vec<(ContentId<Row>, &'c Row)> {
        content
            .table::<Row>()
            .iter()
            .filter(|(id, _)| !self.failed.contains(&id.read_with(content)))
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
        let index = Arc::new(JsonIndex::of(&fields_text(file, &text)));
        self.indexes.insert(file.to_owned(), index.clone());
        Some(index)
    }

    /// Parses every content file, or only the content in `only` and the settings when it holds
    /// them.
    fn parse(&mut self, registry: &ContentRegistry, only: Option<&HashSet<String>>) {
        let folder = self.folder.clone();
        let headers = self.each(headed_files(registry, &self.listing), |path| {
            let header = read_header(folder.as_ref(), &path);
            (path, header)
        });
        let named = ListedNames::read(registry, folder.as_ref(), &self.listing);
        let scope = listing_scope(registry, &self.folder, &self.listing, headers, &named);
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
        if let Some(names) = scope.names_read() {
            self.builder.built(names);
        }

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
        let listing = self.listing.clone();
        let kept = KeptRows::of(self, registry, scope);
        let under = Under::of(
            root.as_ref(),
            &listing,
            scope,
            jobs.iter()
                .map(|(index, path, _)| (registry.row_loaders()[*index].as_ref(), path.as_str())),
        );
        let read: Vec<(usize, String, FileRead)> = self.each(jobs, |(index, path, thorough)| {
            let loader = registry.row_loaders()[index].as_ref();
            let read = match kept
                .as_ref()
                .and_then(|kept| kept.row(loader, &path, scope))
            {
                Some((row, named)) => FileRead::Kept(row, named.clone()),
                None => {
                    let reads = Reads {
                        registry,
                        root: &root,
                        listing: &listing,
                        scope,
                        under: &under,
                    };
                    FileRead::Parsed(reads.file(loader, thorough, &path))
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
                FileRead::Kept(row, read_named) => {
                    self.kept.entry(file.0).or_default().insert(path.clone());
                    media.extend(read_named.media.iter().cloned());
                    self.names.insert(file.clone(), read_named.files.clone());
                    if let Some(placed) = &read_named.placed {
                        self.layered.insert(fields_file(&path), placed.clone());
                    }
                    named.insert(file, read_named);
                    rows[loader].push((path, LoadedRow::Kept(row)));
                }
                FileRead::Parsed(parsed) => {
                    media.extend(parsed.media.iter().cloned());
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
                    if let Some(placed) = &parsed.placed {
                        self.layered.insert(fields_file(&path), placed.clone());
                    }
                    let read_named = RowNamed {
                        media: parsed.media,
                        files: parsed.names,
                        read: parsed.read,
                        placed: parsed.placed,
                    };
                    self.names.insert(file.clone(), read_named.files.clone());
                    named.insert(file, read_named);
                    for error in parsed.errors {
                        self.error(error);
                    }
                    if let Some(row) = parsed.row {
                        rows[loader].push((path, LoadedRow::Parsed(row)));
                    }
                }
            }
        }
        if only.is_none_or(|only| only.contains(RULES_FILE)) {
            let rules = read_rules(registry, root.as_ref(), scope);
            for error in rules.errors {
                self.error(error);
            }
            if let Some(index) = rules.index {
                self.indexes.insert(RULES_FILE.to_owned(), index);
            }
            for listed in rules.rows {
                if listed.faulty {
                    self.failed.insert(listed.file.clone());
                }
                if listed.gapped && self.making() {
                    self.gapped.insert(listed.file.clone());
                }
                if !listed.whole {
                    self.broken.insert(listed.file.clone());
                }
                media.extend(listed.media);
                let loader = registry
                    .row_loaders()
                    .iter()
                    .position(|loader| loader.name() == listed.file.0);
                if let (Some(loader), Some(row)) = (loader, listed.row) {
                    rows[loader].push((listed.file.1.clone(), LoadedRow::Parsed(row)));
                }
                self.names.insert(listed.file, listed.names);
            }
        }
        self.take_listed(registry, only, scope, &mut rows);
        for (loader, rows) in registry.row_loaders().iter().zip(rows) {
            let files = scope
                .files_of_type(loader.row_type())
                .cloned()
                .unwrap_or_default();
            loader.finish(files, rows, &mut self.builder);
        }
        self.check_identities(registry, only, scope);
        media.extend(self.check_defaults(registry, only, scope));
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
        if settings.gapped && self.making() {
            self.gapped.insert((SETTINGS, SETTINGS_FILE.to_owned()));
        }
        if let Some(index) = settings.index {
            self.indexes.insert(SETTINGS_FILE.to_owned(), index);
        }
        if let Some(placed) = settings.placed {
            self.layered.insert(SETTINGS_FILE.to_owned(), placed);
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

    /// Takes the rows of every list read among `rows`, what each type's files were read as, for the
    /// type they are of, each by its word. A row is read with the file of its list or not at all.
    fn take_listed(
        &mut self,
        registry: &ContentRegistry,
        only: Option<&HashSet<String>>,
        scope: &ContentScope,
        rows: &mut [Vec<(String, LoadedRow)>],
    ) {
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
                        held.push((word, LoadedRow::Parsed(row)));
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
                self.names.insert(row, vec![(lists, place.file.clone())]);
            }
            rows[at] = held;
        }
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
                    _ => (listing.content.get(table)).is_some_and(|paths| !paths.is_empty()),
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

    fn check_rows(&mut self, registry: &ContentRegistry) {
        let content = self.content();
        let mut errors: Vec<RowErrors> = Vec::new();
        for loader in registry.row_loaders() {
            loader.check_rows(&content, &mut errors);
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
            for error in errors {
                if error.problem.weight == Weight::Gap && self.making() {
                    self.gapped.insert(row.clone());
                }
                let pointer = format!("{at}{}", error.pointer);
                self.json_error(file.clone(), &pointer, error.problem);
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
        let (mut hashes, named) = self.hashes_of(files);
        // What a model misses, the check of it tells.
        let pictures: Vec<String> = named
            .into_iter()
            .filter(|file| !hashes.contains_key(file) && self.folder.version(file).is_some())
            .collect();
        self.media.extend(pictures.iter().cloned());
        let pictures = pictures.into_iter().map(|file| (file, thorough)).collect();
        hashes.extend(self.hashes_of(pictures).0);
        self.built(FileHashes(hashes));
        self.built(BundlePartLists::of(&self.listing));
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
            let hashed = match (checked, early.get(&file)) {
                (Some(checked), _) => Ok((checked, true)),
                (None, Some(early)) => Ok((early.clone(), false)),
                (None, None) => root.read(&file).map(|bytes| {
                    let hash = FileHash::of(&bytes);
                    read = Some(bytes);
                    (hash, false)
                }),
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

    /// Whether any of them is a file of the row at `path` of `table`, or of `base`, the one it is
    /// based on, or lies outside `table`.
    pub(super) fn reach(
        &self,
        listing: &Listing,
        table: &str,
        path: &str,
        base: Option<&str>,
    ) -> bool {
        let rows = listing.content.get(table).map_or(&[][..], Vec::as_slice);
        self.files.iter().any(|file| {
            let row = listing.bundle_holding(file).unwrap_or(file);
            row == path
                || Some(row) == base
                || rows
                    .binary_search_by(|listed| listed.as_str().cmp(row))
                    .is_err()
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
            match listing.parts.get(path) {
                Some(parts) => files.extend(parts.iter().map(|part| part_file(path, part))),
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
    hashes: Vec<(String, FileHash)>,
    pub(super) errors: Vec<LoadError>,
    /// Every media file the file names, as far as it names files there are.
    pub(super) media: Vec<String>,
    /// Every content file the file names, as far as it names files there are.
    pub(super) names: Vec<FileKey>,
    /// Every thing its texts name, with what players read in its place.
    read: Vec<LeafInText>,
    /// Whether the file loaded whole, as `Loading::broken` says.
    pub(super) whole: bool,
    /// Whether it lacks a value, its own, its base's or its default file's to state.
    pub(super) gapped: bool,
    /// Which file states what of it, where it is laid over others.
    placed: Option<Placed>,
}

/// A content file's row, as a load reads it.
pub(super) enum LoadedRow {
    Parsed(ParsedRow),
    /// The very row an earlier load read, shared with the content it made.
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

/// What a load does with a content file: parse it, or keep the row an earlier load read of it.
enum FileRead {
    Parsed(ParsedFile),
    Kept(Arc<dyn Any + Send + Sync>, RowNamed),
}

/// A file as a load hashes it.
struct HashedFile {
    file: String,
    /// Its hash, and whether the folder vouched for it.
    hashed: io::Result<(FileHash, bool)>,
    /// Every picture it draws with, where it is a model.
    pictures: Vec<String>,
}

/// The files a content file's row names, as far as there are such files.
#[derive(Clone)]
struct RowNamed {
    media: Vec<String>,
    files: Vec<FileKey>,
    /// Every thing the row's texts name, with what players read in its place.
    read: Vec<LeafInText>,
    placed: Option<Placed>,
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
/// every reference in them still names what it named, and each text reads as it read.
struct KeptRows {
    earlier: Content,
    /// Every row with a file the folder doesn't vouch for.
    unvouched: HashSet<String>,
}

impl KeptRows {
    fn of(loading: &Loading, registry: &ContentRegistry, scope: &ContentScope) -> Option<KeptRows> {
        let earlier = loading.passed_earlier()?;
        let read = earlier.try_built::<RowsRead>()?;
        let alike = read.scope.same_ids(scope) && read.listing.media == loading.listing.media;
        alike.then(|| KeptRows {
            earlier: earlier.clone(),
            unvouched: loading
                .unvouched
                .files
                .iter()
                .flat_map(|file| contents_of(registry, &loading.listing, scope, file))
                .collect(),
        })
    }

    fn row(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        scope: &ContentScope,
    ) -> Option<(Arc<dyn Any + Send + Sync>, &RowNamed)> {
        if self.unvouched.contains(path) {
            return None;
        }
        let named = self
            .earlier
            .built::<RowsRead>()
            .named
            .get(&(loader.name(), path.to_owned()))?;
        let reads_alike = (named.read.iter())
            .all(|in_text| scope.called(&in_text.thing) == (in_text.read.clone(), None));
        if !reads_alike {
            return None;
        }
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
        let files = listing.paths_of(loader.name()).into_iter().map(|path| {
            let header = stated.remove(&path).unwrap_or_default();
            (path, header)
        });
        let table = ScopeTable {
            name: loader.name(),
            shape: loader.shape(),
            files: match loader.shape() {
                shape if shape.is_row() => named.of(loader.name()),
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
    /// The content file at `path` read, laid and parsed by `loader`, with the parts of its bundle.
    pub fn file(&self, loader: &dyn TableLoader, thorough: bool, path: &str) -> ParsedFile {
        let own = LayerFile::read(self.root.as_ref(), &fields_file(path), loader.heads());
        let own = Arc::new(own);
        let layers = match self.under.lay(loader, self.scope, path, own.clone()) {
            Ok(layers) => layers,
            Err(error) => {
                let mut parsed = ParsedFile::unread(&own);
                parsed.errors.extend(error.map(|error| *error));
                return parsed;
            }
        };
        let name = self
            .registry
            .called(self.scope, loader.name(), path, &layers.value);
        let mut parsed = parse_laid(&layers, loader, &name, self.scope);
        if let Some(row) = parsed.row.as_mut() {
            let parts = self.listing.parts.get(path).map_or(&[][..], Vec::as_slice);
            let mut reader = Parts::new(path, parts, self.root, self.scope, thorough);
            if let Some(base) = &layers.own.header.based_on {
                let parts = self.listing.parts.get(base).map_or(&[][..], Vec::as_slice);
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
            parsed.media.extend(read.media);
            parsed.names.extend(read.names);
            parsed.read.extend(read.read);
            parsed.whole &= read.whole;
        }
        parsed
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
            media: Vec::new(),
            names: Vec::new(),
            read: Vec::new(),
            whole: false,
            gapped: false,
            placed: None,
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
fn parse_laid(
    layers: &Layers,
    laying: &dyn Laying,
    name: &str,
    scope: &ContentScope,
) -> ParsedFile {
    let mut parsed = ParsedFile::unread(&layers.own);
    parsed.placed = layers.placed();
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
        let read = read_incomplete(layers, &pieces, scope, &parse);
        parsed.media = read.media;
        parsed.names = read.names;
        parsed.errors.extend(read.errors);
        return parsed;
    }
    let Some((result, read_scope)) = read else {
        return parsed;
    };
    match result {
        Ok(row) => {
            parsed.row = Some(row);
            parsed.media = named_media(read_scope.leaves());
            parsed.names = named_files(read_scope.leaves());
            parsed.read = named_in_texts(read_scope.leaves());
            parsed.whole = !names_missing_files(read_scope.leaves());
            let probe =
                |pointers: &[&str]| reads_references(scope, &layers.value, pointers, &parse);
            let leaves = placed(
                read_scope.leaves(),
                layers.strings(),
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
struct IncompleteRead {
    errors: Vec<LoadError>,
    media: Vec<String>,
    names: Vec<FileKey>,
}

/// Everything wrong with fields besides what they lack, which the schema tells: a type reads every
/// key of an object before it says one is missing, so each of `pieces` is read as far as it goes.
fn read_incomplete(
    layers: &Layers,
    pieces: &[WithoutLines],
    scope: &ContentScope,
    parse: &dyn Fn(&serde_json::Value) -> ParseResult,
) -> IncompleteRead {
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
    IncompleteRead {
        errors,
        media: named_media(&leaves),
        names: named_files(&leaves),
    }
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
        let written = there(layers.strings());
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
        let incomplete = read_incomplete(&layers, &pieces, scope, &parse);
        errors.extend(incomplete.errors);
        media = incomplete.media;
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

/// Every thing the texts read with `leaves` name, with what players read in its place.
pub(super) fn named_in_texts(leaves: &[Leaf]) -> Vec<LeafInText> {
    leaves
        .iter()
        .filter_map(|leaf| leaf.in_text.clone())
        .collect()
}

/// Every content file `leaves` name that is there, but for those only a text names.
pub(super) fn named_files(leaves: &[Leaf]) -> Vec<FileKey> {
    leaves
        .iter()
        .filter(|leaf| is_id(leaf))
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

pub fn reference_errors(
    file: &str,
    leaves: &[Leaf],
    index: &JsonIndex,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<LoadError> {
    let written = index.strings().iter().map(|string| ((), string)).collect();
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
/// references, all in one go. Only the leaves `needed` picks are placed. `written` is every string
/// the leaves may be written as, each beside what tells its file. What no string is left for is a
/// key of a map, among `keys`.
fn placed<'a, 'i, In: Copy>(
    leaves: &'a [Leaf],
    written: Written<'i, In>,
    keys: impl FnOnce() -> Written<'i, In>,
    needed: impl Fn(&Leaf) -> bool,
    probe: impl Fn(&[&str]) -> HashSet<String>,
) -> Vec<(&'a Leaf, Option<(In, &'i IndexedValue)>)> {
    if !leaves.iter().any(&needed) {
        return leaves.iter().map(|leaf| (leaf, None)).collect();
    }
    let in_texts = leaves.iter().any(|leaf| leaf.in_text.is_some());
    let mut occurrences: HashMap<WrittenAs<'_>, Written<'i, In>> = HashMap::new();
    for (within, value) in written {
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
    fn row_alone(&self) -> bool;
    fn saved(&self) -> bool;
    fn ordered(&self) -> bool;
    fn read_parts(&self, row: &mut (dyn Any + Send + Sync), parts: &mut Parts);
    fn finish(
        &self,
        files: Arc<FileNames>,
        rows: Vec<(String, LoadedRow)>,
        builder: &mut ContentBuilder,
    );
    fn check_rows(&self, content: &Content, errors: &mut Vec<RowErrors>);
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

    fn row_alone(&self) -> bool {
        Row::ROW_ALONE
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

    fn check_rows(&self, content: &Content, errors: &mut Vec<RowErrors>) {
        // A rule tells of the things a row names as its file writes them.
        let _scope = enter_content(ContentScope::of(content));
        for (id, row) in content.table::<Row>().iter() {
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

pub(super) trait SettingsLoader: Laying {
    fn shape(&self, settings: &SchemaSettings) -> serde_json::Value;
    fn store(&self, settings: Box<dyn Any + Send + Sync>, builder: &mut ContentBuilder);
    fn set_aside(&self, builder: &mut ContentBuilder);
    fn built(&self, content: &Content) -> bool;
    fn version<'a>(&self, content: &'a Content) -> Option<&'a ContentVersion>;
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
            .filter(|table| folder.version(&default_file(table)).is_some())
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
