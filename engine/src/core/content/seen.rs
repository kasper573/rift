use std::collections::{BTreeSet, HashSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::files::RULES_FILE;
use super::load::{BundlePartLists, ContentFolder, FileHash, FileVersion, FolderEntry};
use super::report::LoadError;
use super::rule_lists::RuleLists;

/// A folder as a load reads it, noting each file that went once the load had seen it there: what is
/// made without one is of no state the folder was ever in.
pub(super) struct SeenFolder {
    folder: Arc<dyn ContentFolder>,
    seen: Mutex<HashSet<String>>,
    gone: Mutex<BTreeSet<String>>,
}

impl SeenFolder {
    pub fn of(folder: Arc<dyn ContentFolder>) -> SeenFolder {
        SeenFolder {
            folder,
            seen: Mutex::default(),
            gone: Mutex::default(),
        }
    }

    /// What there is to tell of the files that went.
    pub fn gone(&self) -> Vec<LoadError> {
        let gone = held(&self.gone);
        gone.iter().map(|file| LoadError::gone(file)).collect()
    }
}

impl ContentFolder for SeenFolder {
    fn name(&self) -> String {
        self.folder.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        let entries = self.folder.entries(dir);
        let files = entries.iter().filter(|entry| !entry.dir);
        held(&self.seen).extend(files.map(|entry| match dir {
            "" => entry.name.clone(),
            dir => format!("{dir}/{}", entry.name),
        }));
        entries
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        let read = self.folder.read(file);
        match &read {
            Ok(_) => {
                held(&self.seen).insert(file.to_owned());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if held(&self.seen).contains(file) || self.folder.holds(file) {
                    held(&self.gone).insert(file.to_owned());
                }
            }
            Err(_) => {}
        }
        read
    }

    fn rules(&self) -> Arc<RuleLists> {
        if self.folder.holds(RULES_FILE) {
            held(&self.seen).insert(RULES_FILE.to_owned());
            return self.folder.rules();
        }
        Arc::new(RuleLists::read(self.read(RULES_FILE)))
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        self.folder.checked(file)
    }

    fn hash_at_hand(&self, file: &str) -> Option<FileHash> {
        self.folder.hash_at_hand(file)
    }

    fn stood_in(&self) -> Vec<String> {
        self.folder.stood_in()
    }

    fn changed_since_checked(&self) -> Option<Vec<String>> {
        self.folder.changed_since_checked()
    }

    fn vouch_for(&self, files: &[(String, FileHash)]) {
        self.folder.vouch_for(files);
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        self.folder.checked_parts(bundle, parts)
    }

    fn vouch_for_parts(&self, bundles: &BundlePartLists) {
        self.folder.vouch_for_parts(bundles);
    }

    fn paths_version(&self) -> Option<u64> {
        self.folder.paths_version()
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.folder.version(file)
    }

    fn holds(&self, file: &str) -> bool {
        self.folder.holds(file)
    }

    fn held_in_memory(&self, file: &str) -> bool {
        self.folder.held_in_memory(file)
    }
}

fn held<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}
