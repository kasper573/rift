//! The rows of lists as things of the game, those of the game's rules and those the files of
//! another type keep: the path each goes by among them, the words for its kind, and where it is
//! listed.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use engine::core::card::CardStyleRow;
use engine::core::content::locate::unescape;
use engine::core::content::{
    ContentFile, FileShape, FolderReader, RULES_FILE, Worded, row_pointer, table_of, word_for,
};
use engine::core::work::OffFrame;
use engine::field;
use engine::systems::actor::{LookRow, StanceRow};
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::emote::EmoteRow;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::rarity::ItemRarityDef;
use engine::systems::item::sounds::ItemSoundsDef;
use engine::systems::registry;
use engine::systems::resource::work::WorkDef;
use engine::systems::skill::SkillTypeDef;
use engine::systems::status::StatusTypeDef;
use serde_json::{Map, Value};

use crate::app::Editor;
use crate::forms;
use crate::landing::PagePlace;
use crate::make;
use crate::mentions;
use crate::moves;
use crate::names::{in_words, title_of_file};
use crate::project::{ContentEdit, Project, ProjectFiles};
use crate::rows::{free_name, numbered_as, place_for};
use crate::schema::{self, SchemaShapes};
use crate::usages::ContentUsage;

/// Whether the things of `table` are rows of lists.
pub(crate) fn lists(table: &str) -> bool {
    registry().shape_of(table).is_some_and(FileShape::is_row)
}

/// The type whose files keep the lists of the rows of `table`: none where the rules do.
pub(crate) fn kept_by(table: &str) -> Option<&'static str> {
    match registry().shape_of(table)? {
        FileShape::RowOf(lists) => Some(lists),
        _ => None,
    }
}

/// The type of the rows that each file of the type `lists` keeps a list of.
pub(crate) fn kept_in(lists: &str) -> Option<&'static str> {
    let mut types = registry().file_types().into_iter();
    let of_these = |table: &&'static str| kept_by(table) == Some(lists);
    types.find_map(|ty| Some(ty.table).filter(of_these))
}

/// The paths the rows of the list that `file` keeps are things by, in its order: none for a file
/// that keeps no list.
pub(crate) fn rows_of(project: &Project, file: &str) -> Vec<String> {
    let Some(table) = table_of(file).and_then(kept_in) else {
        return Vec::new();
    };
    let reader = project.reader();
    let Some(named) = reader.scope().files_named(table) else {
        return Vec::new();
    };
    let words = (0..).map_while(|index| named.row_listed(file, index));
    words.map(|word| path_of(table, word)).collect()
}

/// The file whose list the row at `path` is in.
pub(crate) fn list_of(project: &Project, path: &str) -> Option<String> {
    let (table, word) = row_of(path)?;
    Some(place(project, table, word)?.file)
}

/// Which list a new row goes into, of a type whose lists a designer makes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ListHome {
    /// The one that the file at this path keeps.
    Known(String),
    /// One made with the row, called this, as a box shows it.
    New(String),
}

/// Whether the game holds the thing at `path`, a content file or a row of a list.
pub(crate) fn is_there(project: &Project, path: &str) -> bool {
    match row_of(path) {
        Some((table, word)) => place(project, table, word).is_some(),
        None => project.files.index().is_content(path),
    }
}

/// The path a row is a thing by, whichever list it is in: a word may be a row of several tables.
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

/// The words of the rows of each table that go by each name, those whose names others have too.
#[derive(Default)]
pub(crate) struct RowsByName(HashMap<&'static str, HashMap<String, Vec<String>>>);

impl RowsByName {
    pub fn of(reader: &FolderReader, files: &ProjectFiles, _: &OffFrame) -> RowsByName {
        let tables = registry().file_types().into_iter().map(|ty| ty.table);
        let tables = tables.filter(|table| lists(table));
        let by_name = tables.map(|table| {
            let mut named: HashMap<String, Vec<String>> = HashMap::new();
            for word in reader.scope().paths_named(table) {
                let name = name_among_files(reader, files, table, word);
                named.entry(name).or_default().push(word.clone());
            }
            named.retain(|_, words| words.len() > 1);
            (table, named)
        });
        RowsByName(by_name.collect())
    }

    fn called(&self, table: &str, name: &str) -> &[String] {
        let named = self.0.get(table).and_then(|named| named.get(name));
        named.map_or(&[], Vec::as_slice)
    }
}

/// What the row of `table` that goes by `word` is called: the name players read, or its word.
pub(crate) fn name_of(project: &Project, table: &str, word: &str) -> String {
    name_among_files(&project.reader(), &project.files, table, word)
}

fn name_among_files(
    reader: &FolderReader,
    files: &ProjectFiles,
    table: &str,
    word: &str,
) -> String {
    let row = row_among(reader, files, table, word);
    let named = row.and_then(|row| registry().shown_name(reader.scope(), table, &row));
    named
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| in_words(word))
}

/// What the row of `table` that goes by `word` is called among the others: its name, and where
/// another reads alike, the list it is in or the first of what it states that tells the two apart.
pub(crate) fn name_among(project: &Project, table: &str, word: &str) -> String {
    let name = name_of(project, table, word);
    let overview = project.overview();
    let alike: Vec<&String> = (overview.rows.called(table, &name).iter())
        .filter(|other| *other != word && name_of(project, table, other) == name)
        .collect();
    if alike.is_empty() {
        return name;
    }
    let list = |word: &str| place(project, table, word).map(|place| place.file);
    if kept_by(table).is_some()
        && let Some(own) = list(word)
        && alike.iter().all(|other| list(other).as_ref() != Some(&own))
    {
        return format!("{name} · {}", forms::name_of_thing(project, &own));
    }
    let others = alike.into_iter();
    let others: Vec<Value> = others
        .filter_map(|word| row_in(project, table, word))
        .collect();
    let root = project.shapes.shape_of(table);
    let own = row_in(project, table, word);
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

/// The row of `table` that goes by `word`, as its list states it.
pub(crate) fn row_in(project: &Project, table: &str, word: &str) -> Option<Value> {
    row_among(&project.reader(), &project.files, table, word)
}

fn row_among(
    reader: &FolderReader,
    files: &ProjectFiles,
    table: &str,
    word: &str,
) -> Option<Value> {
    let place = place_among(reader, table, word)?;
    let list = files.json(&place.file)?;
    list.pointer(&place.pointer).cloned()
}

/// Writes into `edit` a new row of `table` called `name`, as a box shows it, which holds nothing
/// more, at the end of the list `home`, or of the rules' for a type they list. Gives its word.
pub(crate) fn new_row(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    name: &str,
    home: Option<&ListHome>,
) -> Result<String, String> {
    let taken = project.reader().scope().paths_named(table).to_vec();
    let written = mentions::written(project, name.trim(), "");
    let word = word_for(&project.reader().scope().read_text(&written), &taken);
    let mut own = Map::new();
    if let Some(field) = registry().name_field(table) {
        own.insert(field.to_owned(), Value::String(written));
    }
    let row = Worded {
        word: word.clone(),
        own,
        id: None,
    };
    let row = serde_json::to_value(row).map_err(|error| error.to_string())?;
    push(edit, project, table, row, home)?;
    Ok(word)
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
    push(edit, project, Row::TABLE, row, None)?;
    Ok(word)
}

fn push(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    row: Value,
    home: Option<&ListHome>,
) -> Result<(), String> {
    let file = match (kept_by(table), home) {
        (None, _) => RULES_FILE.to_owned(),
        (Some(_), Some(ListHome::Known(file))) => file.clone(),
        (Some(lists), Some(ListHome::New(name))) => {
            let file = place_for(project, lists, &mentions::read(project, name));
            make::content_file(edit, project, lists, &file, name)?;
            file
        }
        (Some(_), None) => return Err(format!("no list to keep the {} in", one(table))),
    };
    let added = edit.update_json(&project.files, &file, |lists| {
        let lists = lists.as_object_mut()?;
        let list = lists
            .entry(table)
            .or_insert_with(|| Value::Array(Vec::new()));
        list.as_array_mut()?.push(row);
        Some(())
    });
    added.ok_or_else(|| doesnt_read(&file))
}

/// Why a row of the list `file` keeps can't be written.
fn doesnt_read(file: &str) -> String {
    match file {
        RULES_FILE => "The rules don't read".to_owned(),
        file => format!("{} doesn't read", title_of_file(file)),
    }
}

/// Where the row of `table` that goes by `word` is listed: nowhere for a type whose things are
/// files.
pub(crate) fn place(project: &Project, table: &str, word: &str) -> Option<PagePlace> {
    place_among(&project.reader(), table, word)
}

fn place_among(reader: &FolderReader, table: &str, word: &str) -> Option<PagePlace> {
    let named = reader.scope().files_named(table)?;
    let listed = named.listed_at(named.id_at(word)?)?;
    Some(PagePlace {
        file: listed.file.clone(),
        pointer: row_pointer(table, listed.index),
    })
}

/// The path of the row that what is at `pointer` of `file` belongs to, and where in the row it is:
/// none for what is in no list of rows.
pub(crate) fn split<'p>(
    project: &Project,
    file: &str,
    pointer: &'p str,
) -> Option<(String, &'p str)> {
    split_among(&project.reader(), file, pointer)
}

/// [`split`], the rows being those `reader` lists.
pub(crate) fn split_among<'p>(
    reader: &FolderReader,
    file: &str,
    pointer: &'p str,
) -> Option<(String, &'p str)> {
    if !keeps_rows(file) {
        return None;
    }
    let (table, rest) = pointer.strip_prefix('/')?.split_once('/')?;
    let (row, within) = match rest.find('/') {
        Some(end) => rest.split_at(end),
        None => (rest, ""),
    };
    let named = reader.scope().files_named(table)?;
    let word = named.row_listed(file, row.parse().ok()?)?;
    Some((path_of(table, word), within))
}

/// Whether `file` keeps a list of rows: the rules, or a file of a type whose files do.
pub(crate) fn keeps_rows(file: &str) -> bool {
    file == RULES_FILE || table_of(file).and_then(kept_in).is_some()
}

/// Whether what is at `pointer` of a file that keeps rows is one of them.
pub(crate) fn is_row(pointer: &str) -> bool {
    let mut parts = pointer.split('/').skip(1);
    let listed = parts.next().is_some_and(lists);
    listed && parts.next().is_some() && parts.next().is_none()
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
pub(crate) const TABLES: [&str; 11] = [
    ItemRarityDef::TABLE,
    EquipmentCategoryDef::TABLE,
    ItemSoundsDef::TABLE,
    WorkDef::TABLE,
    DamageTypeDef::TABLE,
    SkillTypeDef::TABLE,
    StatusTypeDef::TABLE,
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

/// Adds a row called `name` at the end of `table`. Gives its path.
pub(crate) fn add(editor: &mut Editor, table: &str, name: &str) -> Result<String, String> {
    add_to(editor, table, name, None)
}

/// The same at the end of the list `home`, for a type whose lists a designer makes.
pub(crate) fn add_to(
    editor: &mut Editor,
    table: &str,
    name: &str,
    home: Option<&ListHome>,
) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let called = mentions::read(project, name);
    unused(project, table, &called, None, home)?;
    let mut edit = ContentEdit::new(format!("New {} {called}", one(table)));
    let word = new_row(&mut edit, project, table, name, home)?;
    editor.try_apply(edit)?;
    Ok(path_of(table, &word))
}

/// Why no other row of `table`, or of the list `home` where the type has several, may be called
/// `name`: one is already.
fn unused(
    project: &Project,
    table: &str,
    name: &str,
    but: Option<&str>,
    home: Option<&ListHome>,
) -> Result<(), String> {
    let called = name.to_lowercase();
    let beside = |word: &str| match home {
        Some(ListHome::Known(file)) => {
            place(project, table, word).is_some_and(|place| place.file == *file)
        }
        Some(ListHome::New(_)) => false,
        None => true,
    };
    let reader = project.reader();
    let mut words = reader.scope().paths_named(table).iter();
    let taken = words.any(|word| {
        but != Some(word.as_str())
            && name_of(project, table, word).to_lowercase() == called
            && beside(word)
    });
    if taken {
        return Err(format!("There is a {} called {name} already", one(table)));
    }
    Ok(())
}

/// Calls the row at `path` `name`, as a box shows it. Where it has a name its word stays, by which
/// files and saves know it; where its word is all it has, everything that names it follows.
pub(crate) fn rename(editor: &mut Editor, path: &str, name: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let (table, word) = row_of(path).ok_or("it is no row of a list")?;
    let home = kept_by(table).and_then(|_| list_of(project, path));
    let home = home.map(ListHome::Known);
    let held = mentions::written_name(project, path).unwrap_or_default();
    let written = mentions::written(project, name, &held);
    let name = &*project.reader().scope().read_text(&written);
    unused(project, table, name, Some(word), home.as_ref())?;
    let old = name_of(project, table, word);
    let mut edit = ContentEdit::new(format!("Rename {old} to {name}"));
    if let Some(field) = registry().name_field(table) {
        with_row(&mut edit, project, table, word, |row| {
            row.insert(field.to_owned(), Value::String(written));
        })?;
        return editor.try_apply(edit);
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
    repoint(&mut edit, project, path, &to)?;
    let saved = registry().saved(table);
    let (word, table) = (word.to_owned(), table.to_owned());
    with_row(&mut edit, project, &table, &word, |row| {
        row.insert(word_key().to_owned(), Value::String(to.clone()));
        if saved && !row.contains_key(id_key()) {
            row.insert(id_key().to_owned(), Value::String(word.clone()));
        }
    })?;
    editor.try_apply(edit)
}

/// Has everything that names the row at `path` name the one of its table that goes by `to`.
pub(crate) fn repoint(
    edit: &mut ContentEdit,
    project: &Project,
    path: &str,
    to: &str,
) -> Result<(), String> {
    let (table, _) = row_of(path).ok_or("it is no row of a list")?;
    let now = path_of(table, to);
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
                if usage.in_text.is_some() {
                    usage.rewrite_in_text(json, |thing| thing.renamed(path, &now))?;
                } else {
                    name_there(json, usage, to)?;
                }
            }
            Some(())
        });
        written.ok_or("a file that names it changed; try again once the game has loaded")?;
    }
    Ok(())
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

/// Takes the row at `path` out of its table.
pub(crate) fn remove(edit: &mut ContentEdit, project: &Project, path: &str) -> Option<()> {
    let (table, word) = row_of(path)?;
    let file = list_of(project, path)?;
    edit.update_json(&project.files, &file, |lists| {
        let list = lists.get_mut(table)?.as_array_mut()?;
        let at = list.iter().position(|row| goes_by(row, word))?;
        list.remove(at);
        Some(())
    })
}

/// Moves the rows at `paths` to the end of the list `home`, as one step: they go by what they went
/// by, so nothing that names one changes. A row that is in that list already stays where it is.
pub(crate) fn move_to(
    editor: &mut Editor,
    paths: &[String],
    home: &ListHome,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut moving = Vec::new();
    for path in paths {
        let (table, word) = row_of(path).ok_or("it is no row of a list")?;
        let known =
            matches!(home, ListHome::Known(file) if list_of(project, path).as_ref() == Some(file));
        if !known {
            moving.push((path, table, word));
        }
    }
    let Some((first, table, word)) = moving.first() else {
        return Ok(());
    };
    let into = match home {
        ListHome::Known(file) => forms::name_of_thing(project, file),
        ListHome::New(name) => name.clone(),
    };
    let label = match moving.len() {
        1 => format!("{} moved to {into}", name_of(project, table, word)),
        many => format!("{many} {} moved to {into}", ui::words::several(&one(table))),
    };
    let mut edit = ContentEdit::new(label);
    let made = match home {
        ListHome::Known(_) => home.clone(),
        ListHome::New(name) => {
            let lists = kept_by(table).ok_or_else(|| format!("{first} stays in the rules"))?;
            let file = place_for(project, lists, &mentions::read(project, name));
            make::content_file(&mut edit, project, lists, &file, name)?;
            ListHome::Known(file)
        }
    };
    for (path, table, word) in &moving {
        let row = row_in(project, table, word).ok_or("it is in no list")?;
        remove(&mut edit, project, path).ok_or("its list doesn't read")?;
        push(&mut edit, project, table, row, Some(&made))?;
    }
    editor.try_apply(edit)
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
        let (table, word) = row_of(path).ok_or("it is no row of a list")?;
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
        let read = name_of(project, table, word);
        let own = mentions::written_name(project, path).unwrap_or_default();
        let name = numbered_as(&own, moves::unnumbered(&read, '_'), &name, '_');
        let file = list_of(project, path).ok_or("it is in no list")?;
        let copied = edit.update_json(&project.files, &file, |lists| {
            let list = lists.get_mut(table)?.as_array_mut()?;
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
        copied.ok_or_else(|| doesnt_read(&file))?;
        made.push(path_of(table, &copy));
    }
    editor.try_apply(edit)?;
    Ok(made)
}

/// Has the rows of the list `file` keeps, a copy of another written in `edit`, go by words of their
/// own: each is a row more.
pub(crate) fn name_anew(edit: &mut ContentEdit, project: &Project, file: &str) {
    let Some(table) = table_of(file).and_then(kept_in) else {
        return;
    };
    let mut taken = project
        .reader_after(edit)
        .scope()
        .paths_named(table)
        .to_vec();
    edit.update_json(&project.files, file, |list| {
        for row in list.get_mut(table)?.as_array_mut()? {
            let fields = row.as_object_mut()?;
            let word = fields.get(word_key()).and_then(Value::as_str)?;
            let word = word_for(word, &taken);
            taken.push(word.clone());
            fields.insert(word_key().to_owned(), Value::String(word));
            fields.shift_remove(id_key());
        }
        Some(())
    });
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
    let place = place(project, table, word).ok_or("it is in no list")?;
    let changed = edit.update_json(&project.files, &place.file, |lists| {
        let list = lists.get_mut(table)?.as_array_mut()?;
        let row = list.iter_mut().find(|row| goes_by(row, word))?;
        change(row.as_object_mut()?);
        Some(())
    });
    changed.ok_or_else(|| doesnt_read(&place.file))
}

/// The row at `path` with what it is: *Category Sword*.
pub(crate) fn said(project: &Project, path: &str) -> String {
    let Some((table, word)) = row_of(path) else {
        return path.to_owned();
    };
    let one = ui::words::capitalised(&one(table));
    format!("{one} {}", name_of(project, table, word))
}

/// The table of what is at `path`, a file or a row of a list.
pub(crate) fn table_of_thing(path: &str) -> Option<&str> {
    match row_of(path) {
        Some((table, _)) => Some(table),
        None => table_of(path),
    }
}
