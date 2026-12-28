//! Whatever way there is for one thing to rest on another, the content every view draws follows it:
//! from the frame a thing comes to rest on another so, and from the frame that other changes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::thread;

use bevy::math::Vec3;
use editor::app::Editor;
use editor::project::{self, ContentEdit, Project, ProjectFiles};
use editor::schema::{self, Nearby};
use engine::core::content::files::with_fields;
use engine::core::content::{
    AssetKind, Content, MemoryFolder, RULES_FILE, SETTINGS_FILE, SchemaMark, fields_file,
    fields_text, table_of,
};
use engine::core::math::Rng;
use engine::systems::registry;
use serde_json::{Map, Value, json};
use testkit::{
    box_glb, drawn_seed, held_otherwise, named_in_vain, one_of_each, path, plain_png, png, wav,
    wav_over_full,
};

use crate::support;

/// The shapes of the types tell what each field of a type can name: a thing of another type, a media
/// file, a thing in a text. Something of a game with a thing of every type comes to name each of
/// them there, or already does, and what it names is changed then. What the game neither states nor
/// takes when it is tried fails the test, by its name: so a type that comes to name something new
/// is followed here from the start, and asks for no more than a line of the game where nothing
/// simpler will do.
#[test]
fn whatever_a_thing_can_rest_on_is_followed_from_the_frame_it_does() {
    let files = one_of_each().folder();
    let shapes = FileShapes::of_build();
    let ways = shapes.ways(&files);
    let seed = drawn_seed();
    let next = AtomicUsize::new(0);
    let walked = || {
        let mut walk = Walk::new();
        while let Some((at, way)) = ways.iter().enumerate().nth(next.fetch_add(1, Relaxed)) {
            walk.takes(way, &shapes, &mut Rng::for_world(seed, at as u64));
        }
        walk.wrong
    };
    let wrong: Vec<String> = thread::scope(|scope| {
        let threads = thread::available_parallelism().map_or(1, NonZero::get);
        let walks: Vec<_> = (0..threads).map(|_| scope.spawn(walked)).collect();
        let walks = walks.into_iter();
        walks
            .flat_map(|walk| walk.join().expect("a walk ends"))
            .collect()
    });
    assert!(
        wrong.is_empty(),
        "{} of {}: {wrong:#?}",
        wrong.len(),
        ways.len()
    );
}

/// What a type's shape offers and its rules refuse wherever it is stated: what others are based on is
/// itself based on nothing.
const NEVER: [&str; 2] = [
    "rules.json : card_styles names card_styles",
    "rules.json : looks names looks",
];

/// How many places are tried to have something name another anew, where the game already has
/// something name such another there, and where it doesn't.
const TRIED: [usize; 2] = [4, 120];

struct Walk {
    editor: Editor,
    opened: Content,
    wrong: Vec<String>,
    _scratch: tempfile::TempDir,
}

/// Files made another, and what they hold then.
type Changes = Vec<(String, Vec<u8>)>;

impl Walk {
    fn new() -> Walk {
        let scratch = tempfile::tempdir().expect("scratch");
        let editor = support::open(one_of_each(), &scratch);
        let opened = held(&editor).clone();
        Walk {
            editor,
            opened,
            wrong: Vec::new(),
            _scratch: scratch,
        }
    }

    /// Has something of the game rest on another by `way`, changes that other, and takes both back.
    fn takes(&mut self, way: &Way, shapes: &FileShapes, rng: &mut Rng) {
        let mut refused = Vec::new();
        let tried = TRIED[usize::from(way.stated.is_empty())];
        let starts = way.starts.iter().take(tried).enumerate();
        let mut tries: Vec<_> = starts
            .flat_map(|(at, start)| {
                let made = start.made(&self.editor).into_iter().enumerate();
                made.map(move |(nth, (changes, on))| (at + nth, start.told(), changes, on))
            })
            .collect();
        tries.sort_by_key(|(later, ..)| *later);
        tries.truncate(tried);
        let anew = tries.into_iter().find_map(|(_, told, changes, on)| {
            let made = self.makes(&told, &changes);
            refused.extend(
                made.as_ref()
                    .err()
                    .map(|why| format!("{told}, {on}: {why}")),
            );
            made.is_ok().then_some((told, on))
        });
        let made = usize::from(anew.is_some());
        let taken = anew.or_else(|| way.stated.first().cloned());
        if taken.is_some() == NEVER.contains(&way.told.as_str()) {
            self.wrong.push(match &taken {
                Some((told, on)) => format!("{} is taken: {told}, {on}", way.told),
                None => format!("nothing takes {}: {refused:#?}", way.told),
            });
        }
        let Some((told, on)) = taken else {
            return;
        };
        let mut others = changes_of(&on, project(&self.editor), shapes);
        for at in (1..others.len()).rev() {
            others.swap(at, rng.rand_range(0..at as u32 + 1) as usize);
        }
        let told = format!("{told}, {on} changed");
        let mut refused = Vec::new();
        let changed = others.iter().any(|change| {
            let made = self.makes(&told, change);
            refused.extend(made.as_ref().err().cloned());
            made.is_ok()
        });
        if !changed {
            self.wrong
                .push(format!("{told}: nothing of it can be: {refused:#?}"));
        }
        for _ in 0..made + usize::from(changed) {
            self.editor.undo();
        }
        support::followed(&mut self.editor);
        let left = held_otherwise(&self.opened, held(&self.editor));
        let left = left
            .iter()
            .map(|what| format!("{told}, taken back: {what}"));
        self.wrong.extend(left);
    }

    /// Makes `changes`, where a load takes them, and holds the content in hand to what it makes of
    /// them; or why it doesn't.
    fn makes(&mut self, told: &str, changes: &[(String, Vec<u8>)]) -> Result<(), String> {
        let mut files = project(&self.editor).files.clone();
        let mut edit = ContentEdit::new("Change it");
        for (file, bytes) in changes {
            let bytes: Arc<[u8]> = bytes.clone().into();
            files.insert(file.clone(), bytes.clone().into());
            edit.write(file.clone(), bytes.into());
        }
        let load = loaded(&files)?;
        if !self.editor.apply(edit) {
            return Err(support::told(&self.editor));
        }
        support::followed(&mut self.editor);
        let vain = named_in_vain(held(&self.editor)).into_iter();
        self.wrong
            .extend(vain.map(|named| format!("{told}: {named}, which isn't there")));
        // What then stands in for what, the load has the last word on.
        if load.stands_in() {
            self.editor.undo();
            return Err("something stands in".to_owned());
        }
        let load = loaded(&project(&self.editor).files)?;
        let differs = held_otherwise(&load, held(&self.editor));
        let differs = differs.iter().map(|what| format!("{told}: {what}"));
        self.wrong.extend(differs);
        Ok(())
    }
}

fn loaded(files: &ProjectFiles) -> Result<Content, String> {
    let loaded = project::load(files, testkit::off()).map_err(|report| {
        let first = report.errors.first();
        first.map_or_else(String::new, |error| {
            format!("{}{}: {}", error.file, error.at.pointer(), error.problem)
        })
    });
    loaded.map(|(content, _)| content)
}

fn project(editor: &Editor) -> &Project {
    editor.project.as_ref().expect("a project")
}

fn held(editor: &Editor) -> &Content {
    project(editor).content.as_ref().expect("the game loads")
}

/// The files with something of `on`, a thing, a media file or a folder of them, made another, in
/// each of the ways there are: another value or another word for it, one it didn't state, or other
/// media.
fn changes_of(on: &str, project: &Project, shapes: &FileShapes) -> Vec<Changes> {
    let files = &project.files;
    let mut changes = Vec::new();
    for file in files.files_of(on) {
        let others = AssetKind::of(&file).map(|kind| media(kind, files));
        let others = others
            .into_iter()
            .flatten()
            .chain(repainted(&file, project));
        changes.extend(others.map(|bytes| vec![(file.clone(), bytes)]));
    }
    if table_of(on).is_some() {
        changes.extend(changes_in(&fields_file(on), files, shapes, |_| true));
    } else if changes.is_empty() {
        let listed = |row: &Value| row.get("word") == Some(&json!(on));
        let index = files.index();
        let lists = index.content.values().flatten();
        for file in lists.map(String::as_str).chain([RULES_FILE]) {
            changes.extend(changes_in(&fields_file(file), files, shapes, listed));
        }
    }
    changes
}

/// The picture `file` is in other colours, where it is one.
fn repainted(file: &str, project: &Project) -> Vec<Vec<u8>> {
    let picture = AssetKind::of(file) == Some(AssetKind::Image);
    let size = picture.then(|| project.reader().image_size(file)).flatten();
    let greys = size
        .map(|(wide, high)| [40, 90].map(|grey| plain_png(wide, high, [grey, grey, grey, 255])));
    greys.into_iter().flatten().collect()
}

/// `file` with each value within what `is_it` finds of it made another.
fn changes_in(
    file: &str,
    files: &ProjectFiles,
    shapes: &FileShapes,
    is_it: impl Fn(&Value) -> bool,
) -> Vec<Changes> {
    let Some(((text, fields), root)) = read(file, files).zip(shapes.of_file(file)) else {
        return Vec::new();
    };
    let mut its: Vec<String> = Vec::new();
    let mut others: Vec<(String, Value)> = Vec::new();
    places(
        (root, root),
        &fields,
        String::new(),
        &mut |shape, value, at, _| {
            if value.is_object() && is_it(value) {
                its.push(format!("{at}/"));
            }
            if its.iter().any(|it| format!("{at}/").starts_with(it)) {
                others.extend(others_than(value, (root, shape), at, files));
            }
        },
    );
    let mut seen = HashSet::new();
    let others = others.into_iter();
    let others = others.filter(|(at, other)| seen.insert(format!("{at} {other}")));
    let others = others.filter_map(|(at, other)| {
        let mut fields = fields.clone();
        if let Some(value) = fields.pointer_mut(&at) {
            *value = other;
        } else {
            let (holder, name) = at.rsplit_once('/')?;
            let name = name.replace("~1", "/").replace("~0", "~");
            let holder = fields.pointer_mut(holder)?.as_object_mut()?;
            holder.insert(name, other);
        }
        Some(vec![written(file, &text, &fields)?])
    });
    others.collect()
}

/// What `value`, of `shape` within `root`, could be in its place `at`, and what it could state
/// besides, each where it would stand.
fn others_than(
    value: &Value,
    (root, shape): (&Value, &Value),
    at: &str,
    files: &ProjectFiles,
) -> Vec<(String, Value)> {
    let others = match value {
        Value::Bool(is) => vec![json!(!is)],
        Value::Number(was) if was.is_f64() => {
            let was = was.as_f64().expect("a number");
            vec![json!(was * 0.5 + 0.125), json!(was + 1.0)]
        }
        Value::Number(was) => {
            let was = was.as_i64().expect("a whole number");
            vec![json!(was + 1), json!(was - 1)]
        }
        Value::String(was) if at.ends_with("/name") => vec![json!(format!("{was} so"))],
        Value::String(was) => {
            let words = schema::words_of(root, shape).into_iter();
            let things = schema::table_of(shape).map(|table| files.paths_of(table));
            let others = words.chain(things.into_iter().flatten());
            let others = others.filter(|other| other != was);
            others.map(Value::String).collect()
        }
        Value::Object(fields) => {
            let unsaid = schema::properties(shape).into_iter();
            let unsaid = unsaid.filter(|(name, _)| !fields.contains_key(*name));
            let added = unsaid.map(|(name, field)| {
                let field = schema::non_null(root, schema::resolve(root, field));
                let value = schema::template(root, field, Nearby::nowhere());
                (format!("{at}/{}", escaped(name)), said(value))
            });
            return added.collect();
        }
        _ => Vec::new(),
    };
    let others = others.into_iter();
    others.map(|other| (at.to_owned(), other)).collect()
}

/// `value`, made of nothing in particular, with something said wherever it says nothing.
fn said(value: Value) -> Value {
    match value {
        Value::Number(number) if number.as_f64() == Some(0.0) => json!(1),
        Value::String(text) if text.is_empty() => json!("one"),
        Value::Array(items) => items.into_iter().map(said).collect(),
        Value::Object(fields) => {
            let fields = fields.into_iter();
            fields.map(|(name, value)| (name, said(value))).collect()
        }
        other => other,
    }
}

/// Bytes of media of `kind`: of others there are, and of none there is.
fn media(kind: AssetKind, files: &ProjectFiles) -> Vec<Vec<u8>> {
    let new = match kind {
        AssetKind::Image => vec![
            png(8, 8),
            png(16, 16),
            png(32, 32),
            png(128, 128),
            plain_png(512, 512, [90; 4]),
        ],
        AssetKind::Audio => vec![wav(), wav_over_full()],
        AssetKind::Model => vec![box_glb(
            Vec3::new(0.5, 0.75, 1.5),
            "wood",
            [0.2, 0.4, 0.6, 1.0],
        )],
    };
    let index = files.index();
    let others = index.media.iter();
    let others = others.filter(|other| AssetKind::of(other) == Some(kind));
    new.into_iter()
        .chain(others.filter_map(|other| Some(files.get(other)?.to_vec())))
        .collect()
}

fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// What `file` holds and what it states.
fn read(file: &str, files: &ProjectFiles) -> Option<(String, Value)> {
    let text = files.text(file).unwrap_or_else(|| "{}".to_owned());
    let fields = serde_json::from_str(&fields_text(file, &text)).ok()?;
    Some((text, fields))
}

/// `file`, which holds `text`, as it states `fields`.
fn written(file: &str, text: &str, fields: &Value) -> Option<(String, Vec<u8>)> {
    let mut fields = serde_json::to_vec_pretty(fields).expect("json");
    fields.push(b'\n');
    Some((file.to_owned(), with_fields(file, text, &fields)?))
}

/// The shape of what each kind of file states, by the type of the thing it is of and which of its
/// files it is.
struct FileShapes(Vec<((String, String), Value)>);

/// What a field of a type can name, however deep in the field that is.
struct Way<'s> {
    told: String,
    /// Where the game has something name such a thing there, each with what it names.
    stated: Vec<(String, String)>,
    /// Where something of the game can come to name one there, the simplest first.
    starts: Vec<Start<'s>>,
}

/// A place in a file of the game that a way leads on from, to a value of the shape `named`.
struct Start<'s> {
    root: &'s Value,
    file: String,
    at: String,
    leads: Vec<Lead<'s>>,
    named: &'s Value,
}

/// What lies directly in the shape `of`, and how.
#[derive(Clone, Copy)]
struct Lead<'s> {
    of: &'s Value,
    by: By<'s>,
    to: &'s Value,
}

/// Where values are made for, and what is made of them.
type Blanks<'a> = (Nearby<'a>, fn(Value) -> Value);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum By<'s> {
    Field(&'s str),
    /// An entry of a map, whatever its key.
    Entry,
    /// The key of an entry of a map.
    Key,
    Item,
    /// One of the kinds a value may be of.
    Kind(usize),
}

impl FileShapes {
    fn of_build() -> FileShapes {
        let shapes = registry().shapes();
        let mut all = Vec::new();
        for table in shapes.tables.iter().filter(|table| !table.listed) {
            let own = (table.table.clone(), String::new());
            all.push((own, table.shape.clone()));
            for (part, shape) in &table.part_shapes {
                all.push(((table.table.clone(), part.clone()), shape.clone()));
            }
        }
        let of_game = [
            (SETTINGS_FILE, shapes.settings.clone()),
            (RULES_FILE, Some(shapes.rules.clone())),
        ];
        for (file, shape) in of_game {
            all.push(((file.to_owned(), String::new()), shape.expect("a shape")));
        }
        FileShapes(all)
    }

    fn of_file(&self, file: &str) -> Option<&Value> {
        let of = if [SETTINGS_FILE, RULES_FILE].contains(&file) {
            (file.to_owned(), String::new())
        } else {
            let ends = file.match_indices(['/', '.']).map(|(at, _)| &file[..at]);
            let of_it = |thing: &&str| {
                let is_part = file
                    .strip_prefix(*thing)
                    .is_some_and(|part| part.starts_with('/'));
                table_of(thing).is_some() && (is_part || fields_file(thing) == file)
            };
            let thing = ends.chain([file]).find(of_it)?;
            let part = if fields_file(thing) == file {
                ""
            } else {
                file.strip_prefix(thing)?.strip_prefix('/')?
            };
            (table_of(thing)?.to_owned(), part.to_owned())
        };
        self.0
            .iter()
            .find_map(|(known, shape)| (*known == of).then_some(shape))
    }

    /// Every way there is to name something, with what `game` offers for each. What shapes alike in
    /// all but their descriptions can name is one way, whichever type has them first; the texts of a
    /// type are one.
    fn ways(&self, game: &MemoryFolder) -> Vec<Way<'_>> {
        let mut alike = HashMap::new();
        for (_, root) in &self.0 {
            kinds(root, &mut alike);
        }
        let kind_of = |shape: &Value| alike[&std::ptr::from_ref(shape)];
        // The way each lead to something named is of, by the shape it leads from.
        let mut way_of: HashMap<(u64, By), String> = HashMap::new();
        let mut ways: BTreeMap<String, Way> = BTreeMap::new();
        for ((table, part), root) in &self.0 {
            let mut seen = HashSet::new();
            let mut next = VecDeque::from([(root, String::new())]);
            while let Some((shape, field)) = next.pop_front() {
                if !seen.insert(kind_of(shape)) {
                    continue;
                }
                for lead in leads_of(shape) {
                    let to = schema::resolve(root, lead.to);
                    let field = match lead.by {
                        By::Field(name) if field.is_empty() => name.to_owned(),
                        _ => field.clone(),
                    };
                    if let Some(named) = names(to) {
                        let told = match named.as_str() {
                            "a text" => format!("{table} {part}: {named}"),
                            _ => format!("{table} {part}: {field} names {named}"),
                        };
                        let of = way_of.entry((kind_of(shape), lead.by));
                        let told = of.or_insert(told).clone();
                        ways.entry(told.clone()).or_insert(Way {
                            told,
                            stated: Vec::new(),
                            starts: Vec::new(),
                        });
                    }
                    next.push_back((to, field));
                }
            }
        }
        // Every place of the game that holds a value of each kind, with the kind's shape in its root.
        type Places<'s> = (&'s Value, &'s Value, Vec<(String, String)>);
        let mut held_at: HashMap<u64, Places> = HashMap::new();
        for (file, bytes) in &game.files {
            let text = std::str::from_utf8(bytes).ok().zip(self.of_file(file));
            let Some((text, root)) = text else {
                continue;
            };
            let fields = serde_json::from_str(&fields_text(file, text)).expect("json");
            places(
                (root, root),
                &fields,
                String::new(),
                &mut |shape, value, at, from| {
                    let held = held_at.entry(kind_of(shape));
                    let held = held.or_insert((root, shape, Vec::new()));
                    held.2.push((file.clone(), at.to_owned()));
                    let way = from.and_then(|(from, by)| way_of.get(&(kind_of(from), by)));
                    let on = value.as_str().filter(|on| !on.is_empty()).map(thing_told);
                    if let (Some(way), Some(on)) = (way.and_then(|way| ways.get_mut(way)), on) {
                        way.stated
                            .extend(on.map(|on| (format!("{file} at `{at}`"), on)));
                    }
                },
            );
        }
        for (root, start, held_at) in held_at.values() {
            let mut seen = HashSet::new();
            let mut next = VecDeque::from([(*start, Vec::new())]);
            while let Some((shape, route)) = next.pop_front() {
                if !seen.insert(kind_of(shape)) {
                    continue;
                }
                for lead in leads_of(shape) {
                    let to = schema::resolve(root, lead.to);
                    let mut route: Vec<Lead> = route.clone();
                    route.push(Lead { to, ..lead });
                    let way = names(to).and_then(|_| way_of.get(&(kind_of(shape), lead.by)));
                    if let Some(way) = way.and_then(|way| ways.get_mut(way)) {
                        way.starts.extend(held_at.iter().map(|(file, at)| Start {
                            root,
                            file: file.clone(),
                            at: at.clone(),
                            leads: route.clone(),
                            named: to,
                        }));
                    }
                    next.push_back((to, route));
                }
            }
        }
        let mut ways: Vec<Way> = ways.into_values().collect();
        for way in &mut ways {
            way.starts
                .sort_by_cached_key(|start| (start.leads.len(), start.told()));
        }
        ways
    }
}

/// The thing or the media file that a value reading `named` names, or its text does.
fn thing_told(named: &str) -> Option<String> {
    match named.split_once("<ref>") {
        Some((_, rest)) => Some(rest.split_once("</ref>")?.0.to_owned()),
        None => (!named.contains(' ')).then(|| named.to_owned()),
    }
}

impl By<'_> {
    fn told(self) -> String {
        match self {
            By::Field(name) => name.to_owned(),
            By::Entry => "each".to_owned(),
            By::Key => "key".to_owned(),
            By::Item => "one".to_owned(),
            By::Kind(at) => format!("kind {at}"),
        }
    }
}

/// What a value of `shape` names of the game, where it names something.
fn names(shape: &Value) -> Option<String> {
    if SchemaMark::Refers.is_on(shape) {
        return Some("a text".to_owned());
    }
    let marks = [
        SchemaMark::Table,
        SchemaMark::Asset,
        SchemaMark::AssetFolder,
    ];
    let named = marks.iter().find_map(|mark| mark.text_on(shape));
    named.map(str::to_owned)
}

/// Notes what each shape in `shape` is but for how it is described.
fn kinds(shape: &Value, alike: &mut HashMap<*const Value, u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    match shape {
        Value::Object(fields) => {
            for (name, field) in fields {
                let kind = kinds(field, alike);
                if !["description", "title", "$defs", "$schema"].contains(&name.as_str()) {
                    (name, kind).hash(&mut hasher);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                kinds(item, alike).hash(&mut hasher);
            }
        }
        other => other.to_string().hash(&mut hasher),
    }
    let kind = hasher.finish();
    alike.insert(shape, kind);
    kind
}

/// What lies directly in the shape `of`.
fn leads_of(of: &Value) -> Vec<Lead<'_>> {
    let mut leads = Vec::new();
    let kinds = schema::alternatives(of).iter().enumerate();
    leads.extend(kinds.map(|(at, to)| Lead {
        of,
        by: By::Kind(at),
        to,
    }));
    let fields = schema::properties(of).into_iter();
    leads.extend(fields.map(|(name, to)| Lead {
        of,
        by: By::Field(name),
        to,
    }));
    let within = [
        (By::Item, "items"),
        (By::Entry, "additionalProperties"),
        (By::Key, "propertyNames"),
    ];
    for (by, key) in within {
        let to = of.get(key).filter(|to| to.is_object());
        leads.extend(to.map(|to| Lead { of, by, to }));
    }
    let patterns = of.get("patternProperties").and_then(Value::as_object);
    let patterns = patterns.into_iter().flat_map(Map::values);
    leads.extend(patterns.map(|to| Lead {
        of,
        by: By::Entry,
        to,
    }));
    leads
}

/// Calls `each` with every value in `value`, of `shape` within `root`: its shape, the value, where
/// it is, and the shape it lies in, with how.
fn places<'s>(
    (root, shape): (&'s Value, &'s Value),
    value: &Value,
    at: String,
    each: &mut impl FnMut(&'s Value, &Value, &str, Option<(&'s Value, By<'s>)>),
) {
    each(shape, value, &at, None);
    within((root, shape), value, &at, each);
}

/// As [`places`] does, but for `value` itself.
fn within<'s>(
    (root, shape): (&'s Value, &'s Value),
    value: &Value,
    at: &str,
    each: &mut impl FnMut(&'s Value, &Value, &str, Option<(&'s Value, By<'s>)>),
) {
    for lead in leads_of(shape) {
        let to = schema::resolve(root, lead.to);
        let mut held = |value: &Value, at: String| {
            each(to, value, &at, Some((shape, lead.by)));
            within((root, to), value, &at, each);
        };
        match (lead.by, value) {
            (By::Kind(_), value) if schema::fits(root, to, value) => held(value, at.to_owned()),
            (By::Field(name), Value::Object(fields)) => {
                if let Some(value) = fields.get(name) {
                    held(value, format!("{at}/{}", escaped(name)));
                }
            }
            (By::Entry | By::Key, Value::Object(fields)) => {
                let own = |name: &str| !schema::property(shape, name).is_null();
                for (name, value) in fields.iter().filter(|(name, _)| !own(name)) {
                    let at = format!("{at}/{}", escaped(name));
                    match lead.by {
                        By::Key => held(&json!(name), at),
                        _ => held(value, at),
                    }
                }
            }
            (By::Item, Value::Array(items)) => {
                for (index, value) in items.iter().enumerate() {
                    held(value, format!("{at}/{index}"));
                }
            }
            _ => {}
        }
    }
}

impl Start<'_> {
    fn told(&self) -> String {
        let leads: Vec<String> = self.leads.iter().map(|lead| lead.by.told()).collect();
        format!("{} at `{}`, {}", self.file, self.at, leads.join("/"))
    }

    /// The files changed so that what stands here names something there, in each way that may do:
    /// once for each thing there is to name, what else it takes to name it saying something where it
    /// could say nothing, and nothing where it can. Each comes with what is named.
    fn made(&self, editor: &Editor) -> Vec<(Changes, String)> {
        let project = project(editor);
        let nearby = Nearby::of(project, Some(&self.file));
        let says: [fn(Value) -> Value; 2] = [said, |value| value];
        let mut made = Vec::new();
        for (names, on, with) in nameable(self.named, &self.file, editor) {
            for says in says {
                let Some((text, fields)) = read(&self.file, &project.files) else {
                    continue;
                };
                let fields = self.names(fields, &names, (nearby, says));
                let file = fields.and_then(|fields| written(&self.file, &text, &fields));
                made.extend(file.map(|file| {
                    let with = with.iter().cloned();
                    (with.chain([file]).collect(), on.clone())
                }));
            }
        }
        made
    }

    /// `fields`, those of the file, once what stands here holds `names`.
    fn names(&self, mut fields: Value, names: &Value, made_of: Blanks) -> Option<Value> {
        let here = fields.pointer_mut(&self.at)?;
        let (lead, on_from) = self.leads.split_first()?;
        let under = || self.under(lead.to, on_from, names, made_of);
        match (lead.by, here) {
            (By::Field(name), Value::Object(fields)) => {
                fields.insert(name.to_owned(), under()?);
            }
            (By::Entry | By::Key, Value::Object(fields)) => {
                let entry = self.under(lead.of, &self.leads, names, made_of)?;
                fields.extend(entry.as_object()?.clone());
            }
            (By::Item, Value::Array(items)) => items.push(under()?),
            (By::Kind(_), here) => *here = under()?,
            _ => return None,
        }
        Some(fields)
    }

    /// The least value of `shape` that holds `names` where `leads` lead.
    fn under(
        &self,
        shape: &Value,
        leads: &[Lead],
        names: &Value,
        made_of: Blanks,
    ) -> Option<Value> {
        let Some((lead, on_from)) = leads.split_first() else {
            return Some(names.clone());
        };
        let under = self.under(lead.to, on_from, names, made_of)?;
        let (nearby, says) = made_of;
        let blank = |shape: &Value| says(schema::template(self.root, shape, nearby));
        let needed = || {
            let needed = schema::required(shape).into_iter();
            needed.map(|name| {
                let field = schema::property(shape, name);
                (name.to_owned(), blank(field))
            })
        };
        Some(match lead.by {
            By::Field(name) => {
                let mut fields: Map<String, Value> = needed().collect();
                fields.insert(name.to_owned(), under);
                Value::Object(fields)
            }
            By::Kind(_) => match under {
                Value::Object(own) => Value::Object(needed().chain(own).collect()),
                other => other,
            },
            By::Item => json!([under]),
            By::Entry if shape.get("patternProperties").is_some() => json!({ "1": under }),
            By::Entry => json!({ "one": under }),
            By::Key => {
                let mut held = leads_of(shape).into_iter();
                let held = held.find(|lead| lead.by == By::Entry)?;
                json!({ under.as_str()?: blank(schema::non_null(self.root, held.to)) })
            }
        })
    }
}

/// Everything a value of `shape` in `file` can name: the value, what it names, and the files that
/// come with it.
fn nameable(shape: &Value, file: &str, editor: &Editor) -> Vec<(Value, String, Changes)> {
    let project = project(editor);
    if SchemaMark::Refers.is_on(shape) {
        let wolf = path("npc", "wolf");
        return vec![(json!(format!("<ref>{wolf}</ref>")), wolf, Vec::new())];
    }
    if let Some(table) = schema::table_of(shape) {
        let things = held(editor).table_named(table).map(|table| table.paths());
        let others = things
            .into_iter()
            .flatten()
            .filter(|thing| !project.files.is_file_of(thing, file));
        let named = others.map(|thing| (json!(thing), thing.clone(), Vec::new()));
        let named: Vec<_> = named.collect();
        return if named.is_empty() {
            another(file, &project.files)
        } else {
            named
        };
    }
    if SchemaMark::AssetFolder.is_on(shape) {
        let index = project.files.index();
        let folders: BTreeSet<&str> = (index.media.iter())
            .filter(|file| AssetKind::of(file) == Some(AssetKind::Audio))
            .filter_map(|file| Some(file.rsplit_once('/')?.0))
            .collect();
        let named = folders.into_iter();
        return named
            .map(|folder| (json!(folder), folder.to_owned(), Vec::new()))
            .collect();
    }
    let kind = SchemaMark::Asset
        .text_on(shape)
        .and_then(|kind| kind.parse().ok());
    let Some(kind): Option<AssetKind> = kind else {
        return Vec::new();
    };
    let new = format!("new/one.{}", kind.extensions()[0]);
    let of_kind = media(kind, &project.files).into_iter();
    of_kind
        .map(|bytes| (json!(new), new.clone(), vec![(new.clone(), bytes)]))
        .collect()
}

/// The thing `file` is of under another name.
fn another(file: &str, files: &ProjectFiles) -> Vec<(Value, String, Changes)> {
    let Some((stem, rest)) = file.split_once('.') else {
        return Vec::new();
    };
    let renamed = |path: &str| format!("{stem}_other{}", &path[stem.len()..]);
    let thing = match rest.split_once('/') {
        Some((table, _)) => format!("{stem}.{table}"),
        None => file.to_owned(),
    };
    let copies = files.files_of(&thing).into_iter();
    let copies = copies.filter_map(|file| Some((renamed(&file), files.get(&file)?.to_vec())));
    vec![(json!(renamed(&thing)), renamed(&thing), copies.collect())]
}
