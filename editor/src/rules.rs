//! The rows of the game's rules as things of the game: the path each goes by among them, the words
//! for its kind, and where it is listed.

use engine::core::content::{ContentFile, FileShape, RULES_FILE, Worded, row_pointer, word_for};
use engine::systems::registry;
use serde_json::{Map, Value};

use crate::landing::PagePlace;
use crate::names::in_words;
use crate::project::{ContentEdit, Project};

pub(crate) fn lists(table: &str) -> bool {
    registry().shape_of(table) == Some(FileShape::Row)
}

/// The path a row is a thing by: a word may be a row of several tables.
pub(crate) fn path_of(table: &str, word: &str) -> String {
    format!("{RULES_FILE}/{table}/{word}")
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
