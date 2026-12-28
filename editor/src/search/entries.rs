//! What one file of the game holds that a search finds: the words players read of it, and the rows
//! that name something.

use std::collections::HashMap;

use engine::core::content::id::LeafKind;
use engine::core::content::locate::escape;
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    FolderReader, Reference, SETTINGS_FILE, SchemaMark, Worded, fields_file, row_pointer, table_of,
    with_content,
};
use engine::core::script::{Script, written_nodes};
use engine::field;
use engine::systems::area::group::CHILDREN;
use engine::systems::area::scene::{SceneNode, read_nodes, walk};
use engine::systems::dialogue::text::ScriptText;
use engine::systems::registry;
use serde_json::{Map, Value};
use ui::words;

use super::matching::folded;
use crate::does;
use crate::project::files::FolderIndex;
use crate::project::{FileStamp, ProjectFiles, scene_file};
use crate::rules;
use crate::schema::{self, SchemaKind, SchemaShapes};

/// A file whose words and rows are found, and the thing it is or is a part of.
#[derive(Clone, Debug)]
pub(super) struct SearchedFile {
    pub file: String,
    pub thing: String,
}

/// Every file of the game searched: its settings, and every content file with its scene, but the
/// default files, which are no things.
pub(super) fn searched_files(files: &ProjectFiles, index: &FolderIndex) -> Vec<SearchedFile> {
    let settings = SearchedFile {
        file: SETTINGS_FILE.to_owned(),
        thing: SETTINGS_FILE.to_owned(),
    };
    let content = index.content.values().flatten().flat_map(|thing| {
        let own = fields_file(thing);
        let scene = Some(scene_file(thing)).filter(|scene| *scene != own);
        std::iter::once(own).chain(scene).map(|file| SearchedFile {
            file,
            thing: thing.clone(),
        })
    });
    std::iter::once(settings)
        .chain(content)
        .filter(|searched| files.contains(&searched.file))
        .collect()
}

pub(super) struct FileEntries {
    pub file: String,
    /// Where in the file the thing is: a row of the rules, or the file as a whole.
    pub at: String,
    pub thing: String,
    /// The versions of the files these were read from.
    from: Vec<(String, Option<FileStamp>)>,
    /// The name the file states for the thing it is.
    pub name: Option<String>,
    pub texts: Vec<HeldText>,
    pub rows: Vec<HeldRow>,
    /// Whether the file is a scene, whose rows stand in the world rather than in a list.
    pub scene: bool,
}

/// Words a player reads, and the field they stand in.
pub(super) struct HeldText {
    pub pointer: String,
    pub field: String,
    pub under: Option<String>,
    pub text: String,
    pub folded: String,
}

/// A row of a list or a field that names something.
pub(super) struct HeldRow {
    pub pointer: String,
    /// What the row does or is.
    pub verb: String,
    /// What it does it under: the row whose list it stands in.
    pub under: Option<String>,
    pub holds: Vec<Held>,
    /// How many rows of the file say the same, this one the first of them.
    pub alike: usize,
}

#[derive(PartialEq)]
pub(super) enum Held {
    /// A content file or a row of a list, by its path.
    Thing(String),
    /// A picture, a sound or another media file, by its path.
    Media(String),
    Named {
        name: String,
        folded: String,
    },
    Number(String),
}

impl FileEntries {
    pub fn read(
        reader: &FolderReader,
        files: &ProjectFiles,
        shapes: &SchemaShapes,
        searched: &SearchedFile,
    ) -> FileEntries {
        let SearchedFile { file, thing } = searched;
        let scene = *file == scene_file(thing);
        let mut entries = FileEntries {
            file: file.clone(),
            at: String::new(),
            thing: thing.clone(),
            from: Vec::new(),
            name: None,
            texts: Vec::new(),
            rows: Vec::new(),
            scene,
        };
        entries.from = vec![(file.clone(), files.stamp_of(file))];
        let json = if scene {
            files.json_read_once(file)
        } else {
            files.json(file)
        };
        let (Some(text), Some(json)) = (files.text(file), json) else {
            return entries;
        };
        let references = registry().references(reader, file, &text);
        entries.from.extend(names_from(reader, files, &text));
        if scene {
            let mut reading = Reading::new(reader, &shapes.scene_module, &references);
            reading.scene(&json);
            entries.texts = reading.texts;
            entries.rows = alike_once(reading.rows);
            return entries;
        }
        let table = table_of(thing);
        let shape = table.map_or(&shapes.settings, |table| shapes.shape_of(table));
        let mut reading = Reading::new(reader, shape, &references);
        if let Value::Object(fields) = &*json {
            // The rows it lists are found by themselves.
            let rows = table.and_then(rules::kept_in);
            let own = fields
                .iter()
                .filter(|(name, _)| rows != Some(name.as_str()));
            reading.fields("", own);
        }
        entries.name = table
            .and_then(|table| registry().shown_name(reader.scope(), table, &json))
            .filter(|name| !name.trim().is_empty());
        entries.take(reading);
        entries
    }

    /// Every row of the lists `file` keeps, the rules or a file of a type whose files keep some,
    /// each a thing of its own.
    pub fn read_listed(
        reader: &FolderReader,
        files: &ProjectFiles,
        shapes: &SchemaShapes,
        file: &str,
    ) -> Vec<FileEntries> {
        let (Some(text), Some(json)) = (files.text(file), files.json(file)) else {
            return Vec::new();
        };
        let stamp = files.stamp_of(file);
        let references = registry().references(reader, file, &text);
        let mut from = vec![(file.to_owned(), stamp)];
        from.extend(names_from(reader, files, &text));
        let mut read = Vec::new();
        for ty in registry().file_types() {
            let named = reader.scope().files_named(ty.table);
            let Some(named) = named.filter(|_| rules::lists(ty.table)) else {
                continue;
            };
            for index in 0.. {
                let at = row_pointer(ty.table, index);
                let Some(row) = json.pointer(&at) else {
                    break;
                };
                let Some(word) = named.row_listed(file, index) else {
                    continue;
                };
                let shape = shapes.shape_of(ty.table);
                let mut reading = Reading::new(reader, shape, &references);
                // A row is found by what its type states, never by the word or the identity its
                // list keeps it under, which no designer reads.
                if let Ok(worded) =
                    serde_json::from_value::<Worded<Map<String, Value>>>(row.clone())
                {
                    reading.fields(&at, &worded.own);
                }
                let mut entries = FileEntries {
                    file: file.to_owned(),
                    at,
                    thing: rules::path_of(ty.table, word),
                    from: from.clone(),
                    name: registry()
                        .shown_name(reader.scope(), ty.table, row)
                        .filter(|name| !name.trim().is_empty()),
                    texts: Vec::new(),
                    rows: Vec::new(),
                    scene: false,
                };
                entries.take(reading);
                read.push(entries);
            }
        }
        read
    }

    /// Takes what `reading` found, but for the name the thing itself is found by.
    fn take(&mut self, reading: Reading) {
        let (at, name) = (&self.at, &self.name);
        let is_name = |held: &HeldText| {
            let own = held
                .pointer
                .rsplit_once('/')
                .is_some_and(|(of, _)| of == at);
            own && Some(&held.text) == name.as_ref()
        };
        self.texts = reading.texts;
        self.texts.retain(|held| !is_name(held));
        self.rows = reading.rows;
    }

    /// Whether these are of the files as `files` holds them.
    pub fn stand(&self, files: &ProjectFiles) -> bool {
        self.from
            .iter()
            .all(|(file, stamp)| files.stamp_of(file) == *stamp)
    }
}

/// Every file read for the names of the things `text`, a file as it is written, names, and its
/// version.
fn names_from(
    reader: &FolderReader,
    files: &ProjectFiles,
    text: &str,
) -> Vec<(String, Option<FileStamp>)> {
    let from = reader.scope().names_read_from(text);
    let stamped = from.into_iter().map(|file| {
        let stamp = files.stamp_of(&file);
        (file, stamp)
    });
    stamped.collect()
}

/// `rows` with those that say the same told once.
fn alike_once(rows: Vec<HeldRow>) -> Vec<HeldRow> {
    let mut told: Vec<HeldRow> = Vec::new();
    let mut first: HashMap<String, Vec<usize>> = HashMap::new();
    for row in rows {
        let of_verb = first.entry(row.verb.clone()).or_default();
        match of_verb.iter().find(|&&at| told[at].holds == row.holds) {
            Some(&at) => told[at].alike += 1,
            None => {
                of_verb.push(told.len());
                told.push(row);
            }
        }
    }
    told
}

struct Reading<'a> {
    reader: &'a FolderReader,
    root: &'a Value,
    references: HashMap<(&'a str, bool), Vec<&'a Reference>>,
    texts: Vec<HeldText>,
    rows: Vec<HeldRow>,
}

/// A value on the way through a file: its schema, where it is, what the field that holds it is
/// called, and whether every text within is words a player reads.
#[derive(Clone)]
struct At<'a> {
    schema: &'a Value,
    pointer: String,
    label: String,
    read: bool,
}

/// The row being read, which every value within it that is no list of its own belongs to.
struct Row {
    held: HeldRow,
    /// Whether the kind of the value it holds is what it does, as of an entry of a list.
    does: bool,
}

impl Row {
    /// What a list within the row stands under: what the row itself stands under, or the row.
    fn heading(&self) -> String {
        let under = self.held.under.as_ref();
        under.unwrap_or(&self.held.verb).clone()
    }
}

impl<'a> Reading<'a> {
    fn new(reader: &'a FolderReader, root: &'a Value, named: &'a [Reference]) -> Reading<'a> {
        let mut references: HashMap<(&str, bool), Vec<&Reference>> = HashMap::new();
        for reference in named {
            references
                .entry((&reference.pointer, reference.key))
                .or_default()
                .push(reference);
        }
        Reading {
            reader,
            root,
            references,
            texts: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Reads the fields of what is at `pointer`, a thing of its own.
    fn fields<'v>(
        &mut self,
        pointer: &str,
        fields: impl IntoIterator<Item = (&'v String, &'v Value)>,
    ) {
        for (name, value) in fields {
            let field = schema::property(self.root, name);
            if SchemaMark::Identity.is_on(field) || SchemaMark::Word.is_on(field) {
                continue;
            }
            let at = self.within(field, pointer, name, false);
            self.row(at, value, None, false);
        }
    }

    /// Reads what stands in the scene `json` keeps: an area's scene, or the file of a saved group.
    fn scene(&mut self, json: &Value) {
        let scope = self.reader.scope().clone();
        let (kept, within) = match json.pointer(CHILDREN) {
            Some(children) => (children, CHILDREN),
            None => (json, ""),
        };
        let (nodes, _) = with_content(scope, || read_nodes(kept));
        let Ok(nodes) = nodes else {
            return;
        };
        let mut modules = Vec::new();
        walk(&nodes, &mut |pointer, node, _| {
            if matches!(node, SceneNode::Module(_)) {
                modules.push(format!("{within}{pointer}"));
            }
        });
        for pointer in modules {
            if let Some(module) = json.pointer(&pointer) {
                let at = At {
                    schema: self.root,
                    pointer,
                    label: String::new(),
                    read: false,
                };
                self.row(at, module, None, true);
            }
        }
    }

    /// The field `name` of what is at `pointer`.
    fn within(&self, schema: &'a Value, pointer: &str, name: &str, read: bool) -> At<'a> {
        At {
            schema,
            pointer: format!("{pointer}/{}", escape(name)),
            label: schema::label(name, schema),
            read: read || self.is_read(schema),
        }
    }

    fn is_read(&self, schema: &Value) -> bool {
        SchemaMark::Words.is_on(schema) || schema::is_words(schema::non_null(self.root, schema))
    }

    /// Reads `value` as a row of its own, or as the rows it lists. A row `does` what the kind of
    /// its value says where it is an entry of a list.
    fn row(&mut self, at: At<'a>, value: &Value, under: Option<&str>, does: bool) {
        if self.is_list(at.schema, value) {
            self.list(at, value, under);
            return;
        }
        let mut row = Row {
            held: HeldRow {
                pointer: at.pointer.clone(),
                verb: at.label.clone(),
                under: under.map(str::to_owned),
                holds: Vec::new(),
                alike: 1,
            },
            does,
        };
        self.value(at, value, &mut row);
        self.close(row);
    }

    fn close(&mut self, row: Row) {
        let names = |held: &Held| !matches!(held, Held::Number(_));
        if row.held.holds.iter().any(names) {
            self.rows.push(row.held);
        }
    }

    fn is_list(&self, schema: &Value, value: &Value) -> bool {
        match value {
            Value::Array(_) => true,
            Value::Object(_) => {
                let inner = schema::non_null(self.root, schema);
                matches!(schema::kind(self.root, inner), SchemaKind::Map(_))
            }
            _ => false,
        }
    }

    fn list(&mut self, at: At<'a>, value: &Value, under: Option<&str>) {
        let inner = schema::non_null(self.root, at.schema);
        let one = words::singular(&at.label);
        match (value, schema::kind(self.root, inner)) {
            (Value::Array(items), kind) => {
                let of_each = match kind {
                    SchemaKind::Array(items) => schema::resolve(self.root, items),
                    _ => &Value::Null,
                };
                for (index, item) in items.iter().enumerate() {
                    let entry = At {
                        schema: of_each,
                        pointer: format!("{}/{index}", at.pointer),
                        label: one.clone(),
                        read: at.read || self.is_read(of_each),
                    };
                    self.row(entry, item, under, true);
                }
            }
            (Value::Object(entries), SchemaKind::Map(values)) => {
                for (key, item) in entries {
                    let entry = At {
                        label: one.clone(),
                        ..self.within(values, &at.pointer, key, at.read)
                    };
                    self.entry(entry, key, item, under);
                }
            }
            _ => {}
        }
    }

    fn entry(&mut self, at: At<'a>, key: &str, value: &Value, under: Option<&str>) {
        let named = self.named_at(&at.pointer, true);
        let tagged = tag_of(schema::settle(self.root, at.schema, value), value).is_some();
        let mut row = Row {
            held: HeldRow {
                pointer: at.pointer.clone(),
                verb: at.label.clone(),
                under: under.map(str::to_owned),
                holds: named,
                alike: 1,
            },
            does: true,
        };
        if row.held.holds.is_empty() && !tagged {
            row.held.holds.push(Held::named(&schema::title(key)));
        }
        if self.is_list(at.schema, value) {
            let label = schema::title(key);
            self.close(row);
            self.list(At { label, ..at }, value, under);
            return;
        }
        // A text is told by the entry it is, as a message of a catalog.
        let at = match value {
            Value::String(_) => At {
                label: schema::title(key),
                ..at
            },
            _ => at,
        };
        self.value(at, value, &mut row);
        self.close(row);
    }

    fn value(&mut self, at: At<'a>, value: &Value, row: &mut Row) {
        match value {
            Value::Null | Value::Bool(_) => {}
            Value::Number(number) => {
                let field = schema::non_null(self.root, at.schema);
                let number = number.as_f64().unwrap_or_default();
                let told = schema::number_shorthand(self.root, at.schema, number).or_else(|| {
                    let unit = SchemaMark::Unit.text_on(field)?;
                    Some(format!("{} {unit}", words::figure(number)))
                });
                row.held.holds.extend(told.map(Held::Number));
            }
            Value::String(text) => self.text(at, text, row),
            Value::Array(_) => self.list(at, value, Some(&row.heading())),
            Value::Object(_) if self.is_list(at.schema, value) => {
                self.list(at, value, Some(&row.heading()));
            }
            Value::Object(_) if does::is_script(self.root, at.schema) => self.script(at, value),
            Value::Object(fields) => {
                let settled = self.settled(at.schema, value);
                if let Some((word, body)) = schema::keyed_row(self.root, at.schema, value) {
                    if row.does && row.held.pointer == at.pointer {
                        row.held.verb = schema::title(word);
                    }
                    let body_at = self.within(body, &at.pointer, word, at.read);
                    if let Some(said) = fields.get(word) {
                        self.value(body_at, said, row);
                    }
                    return;
                }
                let flattened = schema::flattened_variants(self.root, settled);
                let taken = schema::variant_of(&flattened, value).map(|taken| taken.tag.clone());
                let variant = flattened
                    .into_iter()
                    .find(|variant| Some(&variant.tag) == taken.as_ref());
                let tag = variant
                    .as_ref()
                    .map(|variant| (variant.field.clone(), variant.tag.clone()))
                    .or_else(|| tag_of(settled, value))
                    .or_else(|| {
                        // A field called as tags are is a field where its shape states it.
                        let stated = !schema::property(settled, TAG).is_null();
                        Some((TAG.to_owned(), TypeTag::of_json(value).filter(|_| !stated)?))
                    });
                if let Some((_, tag)) = &tag {
                    if row.does && row.held.pointer == at.pointer {
                        row.held.verb = schema::title(tag);
                    } else if fields.len() == 1 {
                        // What it holds says more of a value than its kind, where it holds any.
                        row.held.holds.push(Held::named(&schema::title(tag)));
                    }
                }
                for (name, child) in fields {
                    if tag.as_ref().is_some_and(|(field, _)| field == name) {
                        continue;
                    }
                    let own = schema::property(settled, name);
                    let field = match &variant {
                        Some(variant) if own.is_null() => schema::property(variant.schema, name),
                        _ => own,
                    };
                    if SchemaMark::Wire.is_on(field) {
                        continue;
                    }
                    let child_at = self.within(field, &at.pointer, name, at.read);
                    self.value(child_at, child, row);
                }
            }
        }
    }

    /// Reads the nodes of `script`, each a row under what begins it.
    fn script(&mut self, at: At<'a>, script: &Value) {
        let kinds = does::kinds_in(self.root, at.schema);
        for (key, node) in written_nodes(script) {
            let Some(shape) = does::shape_of(self.root, kinds, node.word) else {
                continue;
            };
            let nodes = field!(Script, nodes);
            let pointer = format!("{}{nodes}/{}", at.pointer, escape(key));
            let begun = does::wiring::begun_by(script, key);
            let begun = begun.first().filter(|_| !node.is_trigger());
            let mut row = Row {
                held: HeldRow {
                    pointer: pointer.clone(),
                    verb: schema::title(node.word),
                    under: begun.map(|trigger| schema::title(trigger)),
                    holds: node.name().map(Held::named).into_iter().collect(),
                    alike: 1,
                },
                does: false,
            };
            let body_at = self.within(shape, &pointer, node.word, at.read);
            self.value(body_at, node.body, &mut row);
            self.close(row);
        }
    }

    fn text(&mut self, at: At<'a>, text: &str, row: &mut Row) {
        let named = self.named_at(&at.pointer, false);
        if !named.is_empty() {
            row.held.holds.extend(named);
            return;
        }
        if at.read {
            let text = &self.reader.scope().read_text(text);
            let under = row.held.under.clone();
            // A text written with tags is found by its words alone, as its player reads it.
            let words = ScriptText::try_from(text.as_str());
            let words = words.map_or_else(|_| text.to_owned(), |said| said.words());
            self.words(&at, words, under);
            return;
        }
        let schema = schema::non_null(self.root, at.schema);
        let unnamed = [SchemaMark::Asset, SchemaMark::Color, SchemaMark::Identity];
        if text.is_empty() || schema::marker(schema).is_some_and(|mark| unnamed.contains(&mark)) {
            return;
        }
        row.held.holds.push(Held::named(&schema::title(text)));
    }

    fn words(&mut self, at: &At, text: String, under: Option<String>) {
        if !text.trim().is_empty() {
            self.texts.push(HeldText {
                pointer: at.pointer.clone(),
                field: at.label.clone(),
                under,
                folded: folded(&text),
                text,
            });
        }
    }

    fn named_at(&self, pointer: &str, key: bool) -> Vec<Held> {
        let named = self.references.get(&(pointer, key));
        named
            .into_iter()
            .flatten()
            .filter(|reference| reference.in_text.is_none())
            .map(|reference| match reference.kind {
                LeafKind::Row(table) if rules::lists(table) => {
                    Held::Thing(rules::path_of(table, &reference.value))
                }
                LeafKind::Row(_) | LeafKind::Unknown => Held::Thing(reference.value.clone()),
                LeafKind::Asset | LeafKind::Folder => Held::Media(reference.value.clone()),
            })
            .collect()
    }

    /// The schema of `value` among those `schema` leaves open: a file states only what differs
    /// from what it is laid over, so an object may lack what its own schema needs.
    fn settled(&self, schema: &'a Value, value: &Value) -> &'a Value {
        let settled = schema::settle(self.root, schema, value);
        match schema::kind(self.root, settled) {
            SchemaKind::Choice(alternatives) => alternatives
                .into_iter()
                .find(|alternative| {
                    let kind = schema::kind(self.root, alternative);
                    matches!(kind, SchemaKind::Object | SchemaKind::Map(_))
                })
                .map_or(settled, |alternative| {
                    schema::resolve(self.root, alternative)
                }),
            _ => settled,
        }
    }
}

impl Held {
    fn named(name: &str) -> Held {
        Held::Named {
            name: name.to_owned(),
            folded: folded(name),
        }
    }
}

/// The field that says what kind a value is where its schema leaves it open.
const TAG: &str = "type";

/// The field that says what kind `value` is of those `schema` describes, and the kind.
fn tag_of(schema: &Value, value: &Value) -> Option<(String, String)> {
    let (field, tag) = schema::tag_of(schema)?;
    value.get(&field).is_some().then_some((field, tag))
}
