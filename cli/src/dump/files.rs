use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use engine::core::content::files::with_fields;
use engine::core::content::{FileHash, FileShape, shape_of, without_extension};
use rayon::prelude::*;
use walkdir::{DirEntry, WalkDir};

/// The bytes of every file under the game folder `game` but those `defined` says a definition
/// tells of, by its path in it. A definition tells only the fields of a file of code, so the code
/// apart from them is told here. Hidden files and folders are left out, as they are no part of a
/// game.
pub fn of(
    game: &Path,
    defined: impl Fn(&str) -> bool + Sync,
) -> io::Result<BTreeMap<String, FileHash>> {
    under(game)?
        .into_par_iter()
        .filter(|(path, _)| holds_code(path) || !defined(path))
        .map(|(path, file)| {
            let bytes = fs::read(file)
                .map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))?;
            let told = FileHash::of(&apart_from_fields(&path, &bytes));
            Ok((path, told))
        })
        .collect()
}

/// Every file under the game folder `game` that is a part of a game, by its path in it, and where it
/// lies.
pub fn under(game: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let entries = WalkDir::new(game)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !hidden(entry))
        .collect::<Result<Vec<DirEntry>, _>>()?;
    let files = entries
        .into_iter()
        .filter(|entry| entry.file_type().is_file());
    Ok(files
        .map(|entry| (path_in(game, entry.path()), entry.into_path()))
        .collect())
}

fn holds_code(file: &str) -> bool {
    let shape = without_extension(file).and_then(shape_of);
    matches!(shape, Some(FileShape::Source(_)))
}

/// What `file` holds beside its definition's fields.
fn apart_from_fields<'b>(file: &str, bytes: &'b [u8]) -> Cow<'b, [u8]> {
    let code = holds_code(file)
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten();
    code.and_then(|code| with_fields(file, code, b"{}"))
        .map_or(Cow::Borrowed(bytes), Cow::Owned)
}

fn hidden(entry: &DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

fn path_in(game: &Path, file: &Path) -> String {
    let file = file.strip_prefix(game).unwrap_or(file);
    file.to_string_lossy().replace('\\', "/")
}
