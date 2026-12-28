use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::core::content::{
    FilesystemFolder, FolderReader, SETTINGS_FILE, default_file, is_hidden,
};
use engine::systems::{GameSettings, registry};
use include_dir::{Dir, include_dir};
use walkdir::WalkDir;

use crate::busy::Progress;

static TEMPLATES: Dir = include_dir!("$CARGO_MANIFEST_DIR/templates");

/// The game every new one starts as.
fn starter() -> &'static Dir<'static> {
    TEMPLATES
        .get_dir("new_game")
        .expect("the starter is built into the editor")
}

/// What the starter's default file for `table` holds.
pub(crate) fn starters_default(table: &str) -> Option<&'static [u8]> {
    let path = starter().path().join(default_file(table));
    TEMPLATES.get_file(path).map(|file| file.contents())
}

/// A new game named `name` at `folder`, made from the starter, each file written counted to
/// `progress`.
pub fn new_game(name: &str, folder: &Path, progress: &Progress) -> Result<(), String> {
    let dir = starter();
    stage(folder, name, |staging| {
        let files = all_files(dir);
        progress.doing("Writing files", Some(files.len()));
        for file in files {
            progress.one_more();
            let relative = file
                .path()
                .strip_prefix(dir.path())
                .map_err(|e| e.to_string())?;
            let target = staging.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(&target, file.contents()).map_err(|error| error.to_string())?;
        }
        Ok(())
    })
}

/// A new game named `name` at `folder`, a copy of the game at `source`, each file copied counted to
/// `progress`.
pub fn new_game_from(
    source: &Path,
    name: &str,
    folder: &Path,
    progress: &Progress,
) -> Result<(), String> {
    if !source.join(SETTINGS_FILE).is_file() {
        return Err(format!("No {SETTINGS_FILE} in {}", source.display()));
    }
    progress.doing("Copying files", None);
    stage(folder, name, |staging| copy_dir(source, staging, progress))
}

fn stage(
    folder: &Path,
    name: &str,
    fill: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    ensure_empty(folder)?;
    let staging = staging_dir(folder);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    let result = fill(&staging)
        .and_then(|()| write_name(&staging, name))
        .and_then(|()| move_into_place(&staging, folder));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

fn ensure_empty(folder: &Path) -> Result<(), String> {
    if folder.exists() {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        let mut entries = std::fs::read_dir(folder).map_err(|error| error.to_string())?;
        if entries.next().is_some() {
            return Err(format!("{} is not empty", folder.display()));
        }
    }
    Ok(())
}

fn staging_dir(folder: &Path) -> PathBuf {
    let name = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "game".to_owned());
    folder
        .parent()
        .unwrap_or(folder)
        .join(format!(".{name}.new-game"))
}

fn move_into_place(staging: &Path, folder: &Path) -> Result<(), String> {
    if folder.exists() {
        std::fs::remove_dir(folder).map_err(|error| error.to_string())?;
    }
    std::fs::rename(staging, folder).map_err(|error| error.to_string())
}

fn write_name(folder: &Path, name: &str) -> Result<(), String> {
    let reader = FolderReader::new(registry(), Arc::new(FilesystemFolder(folder.to_owned())));
    let mut settings =
        reader
            .settings::<GameSettings>()
            .map_err(|errors| match errors.first() {
                Some(error) => format!("{SETTINGS_FILE} does not read: {}", error.problem),
                None => format!("{SETTINGS_FILE} does not read"),
            })?;
    settings.name = name.into();
    let written = reader
        .write_settings(&settings)
        .map_err(|error| error.to_string())?;
    for (file, bytes) in written {
        std::fs::write(folder.join(file), bytes).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path, progress: &Progress) -> Result<(), String> {
    let entries = WalkDir::new(from).into_iter().filter_entry(|entry| {
        entry
            .file_name()
            .to_str()
            .is_none_or(|name| !is_hidden(name))
    });
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let target = to.join(
            entry
                .path()
                .strip_prefix(from)
                .expect("a walked entry lies under its root"),
        );
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(target).map_err(|error| error.to_string())?;
        } else {
            std::fs::copy(entry.path(), target).map_err(|error| error.to_string())?;
            progress.one_more();
        }
    }
    Ok(())
}

fn all_files<'a>(dir: &'a Dir<'a>) -> Vec<&'a include_dir::File<'a>> {
    let mut files: Vec<&include_dir::File> = dir.files().collect();
    for sub in dir.dirs() {
        files.extend(all_files(sub));
    }
    files
}
