//! What a program works out from the game's content and keeps on its own disk to read again, as a
//! graphics driver keeps the shaders it compiled: never part of the game, which ships only what its
//! designers authored. Each entry is named by the hash of everything it was worked out from, so
//! content that changed is simply worked out anew, and the folder is held under a size, the
//! entries read longest ago let go first. A program that installs no folder works everything out
//! again whenever it needs it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use bevy::log::warn;

use crate::core::units::Bytes;

/// The folder this program keeps what it derives in, and the most it may hold.
pub struct DerivedStore {
    folder: PathBuf,
    most: Bytes,
    held: AtomicU64,
}

/// What an entry was worked out from, hashed, with the build that worked it out: the same inputs
/// name the same entry, whoever works it out, and another build, which may work them out otherwise,
/// names its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DerivedKey(String);

/// Names the store this program keeps what it derives in: the folder at `folder`, held under `most`.
/// The first program-wide store installed stands.
pub fn install(folder: PathBuf, most: Bytes) {
    if let Err(problem) = std::fs::create_dir_all(&folder) {
        warn!(
            "{}: what the game derives is kept in memory alone: {problem}",
            folder.display()
        );
        return;
    }
    let held = folder_size(&folder);
    let _ = STORE.set(DerivedStore {
        folder,
        most,
        held: AtomicU64::new(held),
    });
}

/// The store this program keeps what it derives in, where it installed one.
pub fn store() -> Option<&'static DerivedStore> {
    STORE.get()
}

impl DerivedKey {
    /// The key of what `kind` works out from `inputs`, each told apart from the next.
    pub fn of<'a>(kind: &str, inputs: impl IntoIterator<Item = &'a [u8]>) -> DerivedKey {
        let mut hasher = blake3::Hasher::new();
        hasher.update(crate::core::content::version::build().as_bytes());
        hasher.update(kind.as_bytes());
        for input in inputs {
            hasher.update(&(input.len() as u64).to_le_bytes());
            hasher.update(input);
        }
        DerivedKey(hasher.finalize().to_hex().to_string())
    }
}

impl DerivedStore {
    /// What was kept under `key`, where it was, noted as read just now.
    pub fn read(&self, key: &DerivedKey) -> Option<Vec<u8>> {
        let path = self.path_of(key);
        let bytes = std::fs::read(&path).ok()?;
        if let Ok(file) = std::fs::File::options().append(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(bytes)
    }

    /// Keeps `bytes` under `key`, letting go of the entries read longest ago once the folder holds
    /// more than it may.
    pub fn write(&self, key: &DerivedKey, bytes: &[u8]) {
        let path = self.path_of(key);
        let partial = path.with_extension(PARTIAL);
        // Only the entry's own folder is made: a store whose folder has gone keeps nothing more.
        let written = path
            .parent()
            .map_or(Ok(()), |folder| match std::fs::create_dir(folder) {
                Err(problem) if problem.kind() != std::io::ErrorKind::AlreadyExists => Err(problem),
                _ => Ok(()),
            })
            .and_then(|()| {
                std::fs::File::create(&partial)?.write_all(bytes)?;
                std::fs::rename(&partial, &path)
            });
        match written {
            Ok(()) => {
                let held = self.held.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                if held + bytes.len() as u64 > self.most.0 {
                    self.trim();
                }
            }
            Err(problem) => warn!("{}: not kept: {problem}", path.display()),
        }
    }

    fn path_of(&self, key: &DerivedKey) -> PathBuf {
        self.folder.join(&key.0[..2]).join(&key.0[2..])
    }

    /// Lets go of the entries read longest ago until the folder holds no more than nine tenths of
    /// what it may.
    fn trim(&self) {
        let mut entries: Vec<(SystemTime, u64, PathBuf)> = entries(&self.folder)
            .filter_map(|path| {
                let metadata = std::fs::metadata(&path).ok()?;
                Some((metadata.modified().ok()?, metadata.len(), path))
            })
            .collect();
        entries.sort_by_key(|(read, ..)| *read);
        let mut held: u64 = entries.iter().map(|(_, size, _)| size).sum();
        let keep = self.most.0 / 10 * 9;
        for (_, size, path) in entries {
            if held <= keep {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                held -= size;
            }
        }
        self.held.store(held, Ordering::Relaxed);
    }
}

static STORE: OnceLock<DerivedStore> = OnceLock::new();

/// The extension of an entry still being written.
const PARTIAL: &str = "partial";

/// Every entry of the store at `folder`: the files of its folders, one folder to the first two
/// letters of a key.
fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|first| {
            std::fs::read_dir(first.path())
                .into_iter()
                .flatten()
                .flatten()
        })
        .map(|entry| entry.path())
}

fn folder_size(folder: &Path) -> u64 {
    entries(folder)
        .filter_map(|path| std::fs::metadata(path).ok())
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.len())
        .sum()
}
