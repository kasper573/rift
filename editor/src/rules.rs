//! The rows of the game's rules as things of the game: the path each goes by among them, the words
//! for its kind, and where it is listed.

use engine::core::content::{FileShape, RULES_FILE, row_pointer};
use engine::systems::registry;

use crate::landing::PagePlace;
use crate::project::Project;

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
