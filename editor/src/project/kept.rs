//! The last version of each model the editor saw finished, kept on this computer beside what the
//! editor remembers of its user: what a model another program saves is compared with, and repaired
//! from.

use std::io;
use std::path::{Path, PathBuf};

use engine::core::content::{gltf, parent_of};
use walkdir::WalkDir;

use super::files::ProjectFiles;

#[derive(Clone, Debug)]
pub struct KeptModels {
    root: PathBuf,
}

impl KeptModels {
    pub fn at(root: PathBuf) -> KeptModels {
        KeptModels { root }
    }

    /// The version kept of the model at `path`.
    pub fn of(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(path)).ok()
    }

    pub(super) fn keep(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        if self.of(path).is_some_and(|kept| kept == bytes) {
            return Ok(());
        }
        let file = self.root.join(path);
        std::fs::create_dir_all(self.root.join(parent_of(path)))?;
        let written = file.with_extension("tmp");
        std::fs::write(&written, bytes)?;
        std::fs::rename(&written, &file)
    }

    /// Keeps every finished model of `files` that something is, and lets go of those that left
    /// them: answers the models another program saved since they were kept.
    pub(super) fn look_over(&self, files: &ProjectFiles) -> Vec<String> {
        self.drop_gone(files);
        let models = files.paths().filter(|path| is_kept(path));
        let mut saved_since = Vec::new();
        for path in models {
            let Some(bytes) = files.get(path) else {
                continue;
            };
            if gltf::is_signed(&bytes) {
                // A copy that can't be kept only means that the next change to the model is asked
                // about, as on a computer that never saw it.
                let _ = self.keep(path, &bytes);
            } else if self.of(path).is_some() {
                saved_since.push(path.clone());
            }
        }
        saved_since
    }

    fn drop_gone(&self, files: &ProjectFiles) {
        let kept = WalkDir::new(&self.root).into_iter().filter_map(Result::ok);
        for file in kept.filter(|entry| entry.file_type().is_file()) {
            if path_in(&self.root, file.path()).is_none_or(|path| !files.contains(&path)) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// Whether `path` is the model of a thing, as a prop's is.
pub(crate) fn is_kept(path: &str) -> bool {
    path.ends_with(".glb") && super::files::content_holding(path).is_some()
}

fn path_in(root: &Path, file: &Path) -> Option<String> {
    let parts = file.strip_prefix(root).ok()?.iter();
    let parts: Option<Vec<&str>> = parts.map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}
