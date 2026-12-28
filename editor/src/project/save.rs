use std::collections::BTreeSet;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use engine::core::content::{FolderReader, parent_of};
use walkdir::WalkDir;

use super::files::{DiskFile, FileBytes, OnDisk, ProjectFiles, Written, folder_entry, is_folder};
use super::history::EditStep;
use super::journal::HistoryKeeper;
use super::kept::KeptModels;
use crate::usages::ContentUsages;

/// The files of the game folder at `root`, to be written where they differ from disk, and the
/// steps of the history to be kept once they are.
pub(super) struct Writing {
    pub root: PathBuf,
    pub files: ProjectFiles,
    pub history: Option<HistoryKept>,
    /// Where the versions of the models are kept, and what tells which are used.
    pub models: Option<(KeptModels, Arc<ContentUsages>)>,
}

/// The steps that stand as the files are written, for `keeper` to keep.
pub(super) struct HistoryKept {
    pub keeper: Arc<Mutex<HistoryKeeper>>,
    pub steps: Vec<Arc<EditStep>>,
    pub reader: Arc<FolderReader>,
    pub revision: u64,
}

/// What writing the files came to.
#[derive(Default)]
pub(super) struct WritingDone {
    pub written: Vec<Written>,
    /// The files another program changed since the editor last looked: nothing was written over
    /// them, nor beside them.
    pub moved_on: BTreeSet<String>,
    pub refused: Option<WriteRefusal>,
    /// Which change of the history the history file holds.
    pub kept: Option<u64>,
}

/// Why a file could not be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRefusal {
    pub file: String,
    pub reason: String,
}

impl Writing {
    /// Writes every file that differs from disk, then keeps the history once they are all there.
    pub fn run(self) -> WritingDone {
        let Writing {
            root,
            files,
            history,
            models,
        } = self;
        let mut done = WritingDone::default();
        let (changed, alike): (Vec<String>, Vec<String>) = files
            .changed()
            .cloned()
            .partition(|path| files.differs_from_disk(path));
        done.written = alike
            .into_iter()
            .map(|path| {
                let now = files.on_disk(&path);
                standing(&files, path, now)
            })
            .collect();
        done.moved_on = changed
            .iter()
            .filter(|path| files.looks_otherwise(path, OnDisk::at(&root.join(path))))
            .cloned()
            .collect();
        if !done.moved_on.is_empty() {
            return done;
        }
        if let Err(refused) = write_files(&root, &files, changed, &mut done.written) {
            done.refused = Some(refused);
            return done;
        }
        if let Some((models, usages)) = &models {
            let written = done.written.iter().map(|written| written.path.as_str());
            models.keep_used(&files, usages, &written.collect());
        }
        if let Some(history) = history {
            let mut keeper = history
                .keeper
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match keeper.keep(&history.steps, &files, &history.reader) {
                Ok(()) => done.kept = Some(history.revision),
                Err(refused) => done.refused = Some(refused),
            }
        }
        done
    }
}

fn write_files(
    root: &Path,
    files: &ProjectFiles,
    changed: Vec<String>,
    done: &mut Vec<Written>,
) -> Result<(), WriteRefusal> {
    let (writes, removals): (Vec<String>, Vec<String>) =
        changed.into_iter().partition(|path| files.contains(path));
    let (folders, writes): (Vec<String>, Vec<String>) =
        writes.into_iter().partition(|path| is_folder(path));
    for path in writes {
        let refused = |reason: String| WriteRefusal {
            file: path.clone(),
            reason,
        };
        if leads_outside(root, &path) {
            return Err(refused(LEADS_OUTSIDE.to_owned()));
        }
        let bytes = files.get(&path).expect("an entry of the files");
        // Worked out here, so that no frame hashes the file once it stands on disk.
        files.hash_of(&path);
        let file =
            write_whole(&root.join(&path), &bytes).map_err(|error| refused(error.to_string()))?;
        done.push(standing(files, path, Some(OnDisk::File(file))));
    }
    for path in removals {
        let refused = |reason: String| WriteRefusal {
            file: path.clone(),
            reason,
        };
        if leads_outside(root, &path) {
            return Err(refused(LEADS_OUTSIDE.to_owned()));
        }
        let removed = if is_folder(&path) {
            Ok(())
        } else {
            std::fs::remove_file(root.join(&path))
        };
        if let Err(error) = removed
            && error.kind() != ErrorKind::NotFound
        {
            return Err(refused(error.to_string()));
        }
        remove_emptied_folders(root, files, &path);
        done.push(standing(files, path, None));
    }
    // A kept folder stands as one only once what it held is gone.
    for path in folders {
        let refused = |reason: String| WriteRefusal {
            file: path.clone(),
            reason,
        };
        if leads_outside(root, &path) {
            return Err(refused(LEADS_OUTSIDE.to_owned()));
        }
        std::fs::create_dir_all(root.join(&path)).map_err(|error| refused(error.to_string()))?;
        let now = OnDisk::at(&root.join(&path));
        done.push(standing(files, path, now));
    }
    Ok(())
}

/// The entry of `files` at `path`, standing on disk as `now`.
fn standing(files: &ProjectFiles, path: String, now: Option<OnDisk>) -> Written {
    Written {
        stamp: files.stamp_of(&path),
        same_as: files.same_as(&path),
        path,
        now,
    }
}

const LEADS_OUTSIDE: &str = "it leads out of the game's folder";

/// Whether the file or kept folder at `path` of the game folder at `root` stands outside it, by
/// how it is named or through a link on the way there. A link in the file's own place is no way
/// out: writing puts a file where the link was.
pub(super) fn leads_outside(root: &Path, path: &str) -> bool {
    let named_inside = path
        .trim_end_matches('/')
        .split('/')
        .all(|part| !matches!(part, "" | "." | "..") && !part.contains('\\'))
        && Path::new(path).is_relative();
    if !named_inside {
        return true;
    }
    let Ok(root) = root.canonicalize() else {
        return true;
    };
    let within = root.join(path.trim_end_matches('/'));
    let above = if is_folder(path) {
        Some(within.as_path())
    } else {
        within.parent()
    };
    let standing = above
        .into_iter()
        .flat_map(Path::ancestors)
        .find(|folder| folder.symlink_metadata().is_ok());
    let real = standing.and_then(|folder| folder.canonicalize().ok());
    real.is_none_or(|real| !real.starts_with(&root))
}

/// Whether what stands at `path` of the game folder at `root` lies outside it, through a link in
/// its own place too: what another program saves there lands where the link leads.
pub(crate) fn lies_outside(root: &Path, path: &str) -> bool {
    if leads_outside(root, path) {
        return true;
    }
    let real = root.canonicalize().and_then(|root| {
        let file = root.join(path).canonicalize()?;
        Ok(file.starts_with(root))
    });
    !real.unwrap_or(false)
}

/// Removes the folders above `path` that the files no longer hold anything in, as the editor
/// shows them.
fn remove_emptied_folders(root: &Path, files: &ProjectFiles, path: &str) {
    let mut folder = match path.strip_suffix('/') {
        Some(folder) => folder,
        None => parent_of(path),
    };
    while !folder.is_empty() {
        let kept = files.paths_under(&folder_entry(folder)).next().is_some();
        if kept || std::fs::remove_dir(root.join(folder)).is_err() {
            return;
        }
        folder = parent_of(folder);
    }
}

pub(crate) fn clean_leftovers(root: &Path) {
    let leftovers = WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with('.') && name.ends_with(".tmp"))
        });
    for leftover in leftovers {
        let _ = std::fs::remove_file(leftover.path());
    }
}

/// Puts a file holding `bytes` at `path`, whole or not at all, in place of what is there: how it
/// then stands on disk.
pub(crate) fn write_whole(path: &Path, bytes: &FileBytes) -> std::io::Result<DiskFile> {
    let no_place = || std::io::Error::from(ErrorKind::InvalidInput);
    let parent = path.parent().ok_or_else(no_place)?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(no_place)?;
    let temp = parent.join(format!(".{name}.tmp"));
    let written = File::create(&temp).and_then(|mut out| {
        out.write_all(bytes)?;
        out.sync_all()?;
        // Told before the file is in its place, so whatever another program does to it from then
        // on shows as a change.
        out.metadata()
    });
    let placed = written.and_then(|metadata| {
        let mut last = None;
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            match std::fs::rename(&temp, path) {
                Ok(()) => return Ok(DiskFile::of(&metadata)),
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or_else(no_place))
    });
    if placed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    placed
}
