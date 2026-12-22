use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, io};

use engine::core::content::FileHash;
use rayon::prelude::*;
use walkdir::{DirEntry, WalkDir};

/// The bytes of every file under the game folder `game` but those `defined` says a definition
/// tells of, by its path in it. Hidden files and folders are left out, as they are no part of a
/// game.
pub fn of(
    game: &Path,
    defined: impl Fn(&str) -> bool + Sync,
) -> io::Result<BTreeMap<String, FileHash>> {
    let entries = WalkDir::new(game)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !hidden(entry))
        .collect::<Result<Vec<DirEntry>, _>>()?;
    entries
        .into_par_iter()
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| (path_in(game, entry.path()), entry))
        .filter(|(path, _)| !defined(path))
        .map(|(path, entry)| {
            let bytes = fs::read(entry.path())
                .map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))?;
            Ok((path, FileHash::of(&bytes)))
        })
        .collect()
}

fn hidden(entry: &DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

fn path_in(game: &Path, file: &Path) -> String {
    let file = file.strip_prefix(game).unwrap_or(file);
    file.to_string_lossy().replace('\\', "/")
}
