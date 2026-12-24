//! The rows of the game's rules as things of the game: the path each goes by among them, the words
//! for its kind, and where it is listed.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

use engine::core::card::CardStyleRow;
use engine::core::content::locate::unescape;
use engine::core::content::{
    ContentFile, FileShape, RULES_FILE, Worded, row_pointer, table_of, word_for,
};
use engine::field;
use engine::systems::actor::{LookRow, StanceRow};
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::emote::EmoteRow;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::rarity::ItemRarityDef;
use engine::systems::item::sounds::ItemSoundsDef;
use engine::systems::memory::MemoryDef;
use engine::systems::registry;
use engine::systems::resource::work::WorkDef;
use engine::systems::skill::SkillTypeDef;
use engine::systems::status::StatusTypeDef;
use serde_json::{Map, Value};

use crate::app::Editor;
use crate::forms;
use crate::landing::PagePlace;
use crate::names::in_words;
use crate::project::{ContentEdit, Project};
use crate::rows::free_name;
use crate::schema::{self, SchemaShapes};
use crate::usages::ContentUsage;

pub(crate) fn lists(table: &str) -> bool {
    registry().shape_of(table) == Some(FileShape::Row)
}

/// The path a row is a thing by: a word may be a row of several tables.
pub(crate) fn path_of(table: &str, word: &str) -> String {
    format!("{RULES_FILE}/{table}/{word}")
}

/// The path the table `table` is kept by among the pages last open.
pub(crate) fn table_path(table: &str) -> String {
    format!("{RULES_FILE}/{table}")
}

/// The table kept by `path`.
pub(crate) fn table_at(path: &str) -> Option<&'static str> {
    let named = path.strip_prefix(RULES_FILE)?.strip_prefix('/')?;
    TABLES.into_iter().find(|table| *table == named)
}

/// The table and the word of the row at `path`: none for a file.
pub(crate) fn row_of(path: &str) -> Option<(&str, &str)> {
    let row = path.strip_prefix(RULES_FILE)?.strip_prefix('/')?;
    row.split_once('/')
}

/// The word for one row of `table`.
pub(crate) fn one(table: &str) -> String {
    registry().one_of(table).replace('_', " ")
}

/// What the row of `table` that goes by `word` is called: the name players read, or its word.
pub(crate) fn name_of(project: &Project, table: &str, word: &str) -> String {
    let named = place(project, table, word).and_then(|place| {
        let rules = project.files.json(RULES_FILE)?;
        registry().shown_name(table, rules.pointer(&place.pointer)?)
    });
    named
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| in_words(word))
}

/// What the row of `table` that goes by `word` is called among the others: its name, and where
/// another reads alike, the first of what it states that tells the two apart.
pub(crate) fn name_among(project: &Project, table: &str, word: &str) -> String {
    let name = name_of(project, table, word);
    let reader = project.reader();
    let words = reader.scope().paths_named(table).iter();
    let alike: Vec<&String> = words
        .filter(|other| *other != word && name_of(project, table, other) == name)
        .collect();
    if alike.is_empty() {
        return name;
    }
    let row = |word: &str| -> Option<Value> {
        let place = place(project, table, word)?;
        project
            .files
            .json(RULES_FILE)?
            .pointer(&place.pointer)
            .cloned()
    };
    let others: Vec<Value> = alike.into_iter().filter_map(|word| row(word)).collect();
    let root = project.shapes.shape_of(table);
    let own = row(word);
    let told = own.as_ref().and_then(|own| {
        let fields = schema::properties(root).into_iter();
        let mut telling = fields.filter_map(|(field, shape)| {
            let value = own
                .get(field)
                .filter(|_| registry().name_field(table) != Some(field))?;
            let apart = others.iter().all(|other| other.get(field) != Some(value));
            apart.then(|| forms::worded_in(project, root, shape, value))?
        });
        telling.next()
    });
    format!("{name} · {}", told.unwrap_or_else(|| word.to_owned()))
}

/// Writes into `edit` a new row of `table` called `name`, which holds nothing more. Gives its word.
pub(crate) fn new_row(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    name: &str,
) -> Option<String> {
    let taken = project.reader().scope().paths_named(table).to_vec();
    let word = word_for(name.trim(), &taken);
    let mut own = Map::new();
    if let Some(field) = registry().name_field(table) {
        own.insert(field.to_owned(), Value::String(name.trim().to_owned()));
    }
    let row = Worded {
        word: word.clone(),
        own,
        id: None,
    };
    push(edit, project, table, serde_json::to_value(row).ok()?)?;
    Some(word)
}

/// Writes into `edit` the new row `own`, its ids among the files as they stand now, which goes by a
/// word made of `name`. Gives the word.
pub(crate) fn new_row_of<Row: ContentFile>(
    edit: &mut ContentEdit,
    project: &Project,
    name: &str,
    own: Row,
) -> Result<String, String> {
    let reader = project.reader();
    let word = word_for(name.trim(), reader.scope().paths_named(Row::TABLE));
    let row = reader.to_json(&Worded {
        word: word.clone(),
        own,
        id: None,
    })?;
    push(edit, project, Row::TABLE, row).ok_or("the rules don't read")?;
    Ok(word)
}

fn push(edit: &mut ContentEdit, project: &Project, table: &str, row: Value) -> Option<()> {
    edit.update_json(&project.files, RULES_FILE, |rules| {
        let lists = rules.as_object_mut()?;
        let list = lists
            .entry(table)
            .or_insert_with(|| Value::Array(Vec::new()));
        list.as_array_mut()?.push(row);
        Some(())
    })
}

/// The row of `Row` that goes by `word`, as the rules hold it now.
pub(crate) fn read<Row: ContentFile>(project: &Project, word: &str) -> Option<Worded<Row>> {
    let place = place(project, Row::TABLE, word)?;
    project.value_at(&place.file, &place.pointer)
}

/// Where the rules list the row of `table` that goes by `word`: nowhere for a type whose things
/// are files.
pub(crate) fn place(project: &Project, table: &str, word: &str) -> Option<PagePlace> {
    if !lists(table) {
        return None;
    }
    let row = project.reader().scope().files_named(table)?.id_at(word)?;
    Some(PagePlace {
        file: RULES_FILE.to_owned(),
        pointer: row_pointer(table, row as usize),
    })
}

/// The path of the row what is at `pointer` of the rules belongs to, and where in the row it is.
pub(crate) fn split<'p>(project: &Project, pointer: &'p str) -> Option<(String, &'p str)> {
    let (table, rest) = pointer.strip_prefix('/')?.split_once('/')?;
    let (row, within) = match rest.find('/') {
        Some(end) => rest.split_at(end),
        None => (rest, ""),
    };
    let reader = project.reader();
    let word = reader.scope().files_named(table)?.path(row.parse().ok()?)?;
    Some((path_of(table, word), within))
}

/// Whether what is at `pointer` of the rules is a row.
pub(crate) fn is_row(pointer: &str) -> bool {
    pointer.matches('/').count() == 2
}

/// The field of a row its picture is stated in.
pub(crate) const PICTURE: &str = "icon";

/// Whether the rows of `table` have a picture beside their name.
pub(crate) fn pictured(table: &str) -> bool {
    let shape = SchemaShapes::load().shape_of(table);
    !schema::property(shape, PICTURE).is_null()
}

/// The picture `row` of `table` states.
pub(crate) fn picture_in<'r>(table: &str, row: &'r Value) -> Option<&'r str> {
    if !pictured(table) {
        return None;
    }
    row.get(PICTURE)?.as_str()
}

/// Every table of the rules, in the order a designer meets them.
pub(crate) const TABLES: [&str; 12] = [
    ItemRarityDef::TABLE,
    EquipmentCategoryDef::TABLE,
    ItemSoundsDef::TABLE,
    WorkDef::TABLE,
    DamageTypeDef::TABLE,
    SkillTypeDef::TABLE,
    StatusTypeDef::TABLE,
    MemoryDef::TABLE,
    StanceRow::TABLE,
    EmoteRow::TABLE,
    LookRow::TABLE,
    CardStyleRow::TABLE,
];

/// What the table `table` is called where a designer picks it.
pub(crate) fn title(table: &str) -> String {
    match table {
        StatusTypeDef::TABLE => "Status kinds".to_owned(),
        ItemSoundsDef::TABLE => "Sounds".to_owned(),
        _ => schema::title(table),
    }
}

/// What the rows of `table` are, in a few words.
pub(crate) fn about(table: &str) -> &'static str {
    match table {
        ItemRarityDef::TABLE => "how rare an item is",
        EquipmentCategoryDef::TABLE => "what sort of item it is",
        ItemSoundsDef::TABLE => "how handling an item sounds",
        WorkDef::TABLE => "ways to gather and to craft",
        DamageTypeDef::TABLE => "what a blow does harm with",
        SkillTypeDef::TABLE => "sorts of skill",
        StatusTypeDef::TABLE => "sorts of state, good or bad",
        MemoryDef::TABLE => "what a character can remember",
        StanceRow::TABLE => "ways to hold things",
        EmoteRow::TABLE => "gestures players can make",
        LookRow::TABLE => "looks several can share",
        CardStyleRow::TABLE => "ways a card is drawn",
        _ => "",
    }
}

/// Adds a row called `name` at the end of `table`. Gives its path.
pub(crate) fn add(editor: &mut Editor, table: &str, name: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    unused(project, table, name, None)?;
    let mut edit = ContentEdit::new(format!("New {} {name}", one(table)));
    let word = new_row(&mut edit, project, table, name).ok_or("the rules don't read")?;
    editor.try_apply(edit)?;
    Ok(path_of(table, &word))
}

/// Why no other row of `table` may be called `name`: one is already.
fn unused(project: &Project, table: &str, name: &str, but: Option<&str>) -> Result<(), String> {
    let reader = project.reader();
    let called = name.to_lowercase();
    let mut words = reader.scope().paths_named(table).iter();
    let taken = words.any(|word| {
        but != Some(word.as_str()) && name_of(project, table, word).to_lowercase() == called
    });
    if taken {
        return Err(format!("There is a {} called {name} already", one(table)));
    }
    Ok(())
}

/// Calls the row at `path` `name`. Where players read its name its word stays, by which files and
/// saves know it; where its word is all it has, everything that names it follows.
pub(crate) fn rename(editor: &mut Editor, path: &str, name: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let (table, word) = row_of(path).ok_or("it is no row of the rules")?;
    unused(project, table, name, Some(word))?;
    let old = name_of(project, table, word);
    let mut edit = ContentEdit::new(format!("Rename {old} to {name}"));
    if let Some(field) = registry().name_field(table) {
        with_row(&mut edit, project, table, word, |row| {
            row.insert(field.to_owned(), Value::String(name.to_owned()));
        })?;
        editor.try_apply(edit)?;
        editor.tell_undoable(format!("{old} is now called {name}"));
        return Ok(());
    }
    let others: Vec<String> = project
        .reader()
        .scope()
        .paths_named(table)
        .iter()
        .filter(|known| *known != word)
        .cloned()
        .collect();
    let to = word_for(name, &others);
    let places = repoint(&mut edit, project, path, &to)?;
    let saved = registry().saved(table);
    let (word, table) = (word.to_owned(), table.to_owned());
    with_row(&mut edit, project, &table, &word, |row| {
        row.insert(word_key().to_owned(), Value::String(to.clone()));
        if saved && !row.contains_key(id_key()) {
            row.insert(id_key().to_owned(), Value::String(word.clone()));
        }
    })?;
    editor.try_apply(edit)?;
    let places = match places {
        0 => String::new(),
        1 => ", also in the one place that names it".to_owned(),
        places => format!(", also in the {places} places that name it"),
    };
    editor.tell_undoable(format!("{old} is now called {name}{places}"));
    Ok(())
}

/// Has everything that names the row at `path` name the one of its table that goes by `to`. Gives
/// how many places that touched.
pub(crate) fn repoint(
    edit: &mut ContentEdit,
    project: &Project,
    path: &str,
    to: &str,
) -> Result<usize, String> {
    let mut by_file: BTreeMap<&str, Vec<&ContentUsage>> = BTreeMap::new();
    for usage in project.places_naming(path) {
        by_file.entry(&usage.file).or_default().push(usage);
    }
    for (file, usages) in &mut by_file {
        // A key renamed moves all it holds, so what lies deepest is rewritten first.
        usages.sort_by_key(|usage| Reverse(usage.pointer.matches('/').count()));
        let written = edit.update_json(&project.files, file, |json| {
            for usage in usages.iter() {
                if usage.named_in(json).as_deref() != Some(path) {
                    return None;
                }
                name_there(json, usage, to)?;
            }
            Some(())
        });
        written.ok_or("a file that names it changed; try again once the game has loaded")?;
    }
    Ok(by_file.values().map(Vec::len).sum())
}

fn name_there(json: &mut Value, usage: &ContentUsage, to: &str) -> Option<()> {
    if !usage.key {
        *json.pointer_mut(&usage.pointer)? = Value::String(to.to_owned());
        return Some(());
    }
    let (map, key) = usage.pointer.rsplit_once('/')?;
    let key = unescape(key);
    let held = json.pointer_mut(map)?.as_object_mut()?;
    *held = std::mem::take(held)
        .into_iter()
        .map(|(name, value)| (if name == key { to.to_owned() } else { name }, value))
        .collect();
    Some(())
}

/// Writes `fields` as what the row that goes by `word` states, its word staying as it is.
pub(crate) fn write<Row: ContentFile>(editor: &mut Editor, word: &str, fields: &Row) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let name = name_of(project, Row::TABLE, word);
    let mut edit = ContentEdit::new(format!("Edit {name}"));
    if state(&mut edit, project, word, fields).is_ok() {
        editor.apply(edit);
    }
}

/// Writes into `edit` that the row that goes by `word` states `fields`, its word staying as it is.
pub(crate) fn state<Row: ContentFile>(
    edit: &mut ContentEdit,
    project: &Project,
    word: &str,
    fields: &Row,
) -> Result<(), String> {
    let Value::Object(told) = project.reader().to_json(fields)? else {
        return Err("the rules don't read".to_owned());
    };
    with_row(edit, project, Row::TABLE, word, |row| {
        row.retain(|key, _| key == word_key() || key == id_key());
        row.extend(told);
    })
}

/// Takes the row at `path` out of its table.
pub(crate) fn remove(edit: &mut ContentEdit, project: &Project, path: &str) -> Option<()> {
    let (table, word) = row_of(path)?;
    edit.update_json(&project.files, RULES_FILE, |rules| {
        let list = rules.get_mut(table)?.as_array_mut()?;
        let at = list.iter().position(|row| goes_by(row, word))?;
        list.remove(at);
        Some(())
    })
}

/// Takes the row at `from` of `table` to the place `to`.
pub(crate) fn reorder(editor: &mut Editor, table: &str, from: usize, to: usize) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let mut edit = ContentEdit::new(format!("Reorder the {}", title(table).to_lowercase()));
    let moved = edit.update_json(&project.files, RULES_FILE, |rules| {
        let list = rules.get_mut(table)?.as_array_mut()?;
        if from.max(to) >= list.len() {
            return None;
        }
        let row = list.remove(from);
        list.insert(to, row);
        Some(())
    });
    if moved.is_some() {
        editor.apply(edit);
    }
}

/// Copies the rows at `paths`, each right after the one it is a copy of. Gives the copies' paths.
pub(crate) fn duplicate(editor: &mut Editor, paths: &[String]) -> Result<Vec<String>, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut edit = ContentEdit::new(format!(
        "Duplicate {}",
        ui::words::counted(paths.len(), "row")
    ));
    let mut made = Vec::new();
    for path in paths {
        let (table, word) = row_of(path).ok_or("it is no row of the rules")?;
        let known = project.reader().scope().paths_named(table).to_vec();
        let mut taken: HashSet<String> = known
            .iter()
            .map(|word| name_of(project, table, word))
            .collect();
        let name = free_name(&name_of(project, table, word), &taken);
        taken.insert(name.clone());
        let mut words = known;
        words.extend(
            made.iter()
                .filter_map(|path: &String| Some(row_of(path)?.1.to_owned())),
        );
        let copy = word_for(&name, &words);
        let copied = edit.update_json(&project.files, RULES_FILE, |rules| {
            let list = rules.get_mut(table)?.as_array_mut()?;
            let at = list.iter().position(|row| goes_by(row, word))?;
            let mut row = list[at].clone();
            let fields = row.as_object_mut()?;
            fields.insert(word_key().to_owned(), Value::String(copy.clone()));
            fields.shift_remove(id_key());
            if let Some(field) = registry().name_field(table) {
                fields.insert(field.to_owned(), Value::String(name.clone()));
            }
            list.insert(at + 1, row);
            Some(())
        });
        copied.ok_or("the rules don't read")?;
        made.push(path_of(table, &copy));
    }
    editor.try_apply(edit)?;
    Ok(made)
}

fn word_key() -> &'static str {
    &field!(Worded<Map<String, Value>>, word)[1..]
}

fn id_key() -> &'static str {
    &field!(Worded<Map<String, Value>>, id)[1..]
}

fn goes_by(row: &Value, word: &str) -> bool {
    row.get(word_key()).and_then(Value::as_str) == Some(word)
}

fn with_row(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    word: &str,
    change: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), String> {
    let changed = edit.update_json(&project.files, RULES_FILE, |rules| {
        let list = rules.get_mut(table)?.as_array_mut()?;
        let row = list.iter_mut().find(|row| goes_by(row, word))?;
        change(row.as_object_mut()?);
        Some(())
    });
    changed.ok_or_else(|| "the rules don't read".to_owned())
}

/// The row at `path` with what it is: *Category Sword*.
pub(crate) fn said(project: &Project, path: &str) -> String {
    let Some((table, word)) = row_of(path) else {
        return path.to_owned();
    };
    let one = ui::words::capitalised(&one(table));
    format!("{one} {}", name_of(project, table, word))
}

/// The table of what is at `path`, a file or a row of the rules.
pub(crate) fn table_of_thing(path: &str) -> Option<&str> {
    match row_of(path) {
        Some((table, _)) => Some(table),
        None => table_of(path),
    }
}
