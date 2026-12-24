//! The last version of each model the editor saw finished, kept on this computer beside what the
//! editor remembers of its user: what a model another program saves is compared with, and repaired
//! from.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use engine::core::content::{gltf, parent_of};
use walkdir::WalkDir;

use super::files::{ProjectFiles, content_holding};
use crate::usages::{ContentUsages, is_model};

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
        // Any program of the user can write there, and only a finished model repairs another.
        let kept = std::fs::read(self.root.join(path)).ok()?;
        gltf::is_signed(&kept).then_some(kept)
    }

    /// Keeps the finished models among those `usages` finds used of `files`: each of `written`, and
    /// each that no version is kept of yet. One written unfinished is as it was before the step that
    /// finished it, which was undone: what that step made of it is no version it ever was.
    pub(super) fn keep_used(
        &self,
        files: &ProjectFiles,
        usages: &ContentUsages,
        written: &BTreeSet<&str>,
    ) {
        for path in used(files, usages) {
            let written = written.contains(path.as_str());
            if (written || !self.root.join(path).is_file())
                && !self.keep_finished(files, path)
                && written
            {
                let _ = std::fs::remove_file(self.root.join(path));
            }
        }
    }

    /// The models a version is kept of.
    pub(super) fn paths(&self) -> BTreeSet<String> {
        let files = files_under(&self.root);
        files
            .filter_map(|file| path_in(&self.root, &file))
            .collect()
    }

    /// Keeps every finished model of `files` that is used, and lets go of those that left them and
    /// that no step can bring back, whose files are `named`: answers the models of `known`, those a
    /// version was kept of when `files` were read, that another program saved since.
    pub(super) fn look_over(
        &self,
        files: &ProjectFiles,
        usages: &ContentUsages,
        named: &BTreeSet<String>,
        known: &BTreeSet<String>,
    ) -> Vec<String> {
        self.drop_gone(files, named);
        let mut saved_since = Vec::new();
        for path in used(files, usages) {
            if !self.keep_finished(files, path) && known.contains(path) && self.of(path).is_some() {
                saved_since.push(path.clone());
            }
        }
        saved_since
    }

    /// Keeps the model at `path` where it is finished; whether it is.
    fn keep_finished(&self, files: &ProjectFiles, path: &str) -> bool {
        let Some(bytes) = files.get(path) else {
            return true;
        };
        let finished = gltf::is_signed(&bytes);
        if finished {
            // A copy that can't be kept only means that the next change to the model is asked
            // about, as on a computer that never saw it.
            let _ = self.keep(path, &bytes);
        }
        finished
    }

    fn keep(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        if self.of(path).is_some_and(|kept| kept == bytes) {
            return Ok(());
        }
        let file = self.root.join(path);
        std::fs::create_dir_all(self.root.join(parent_of(path)))?;
        let written = file.with_extension("tmp");
        std::fs::write(&written, bytes)?;
        std::fs::rename(&written, &file)
    }

    fn drop_gone(&self, files: &ProjectFiles, named: &BTreeSet<String>) {
        for file in files_under(&self.root) {
            let stands = path_in(&self.root, &file)
                .is_some_and(|path| files.contains(&path) || named.contains(&path));
            if !stands {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Whether the model at `path` is used: it is a thing's own, or a thing names it.
pub(crate) fn is_used(usages: &ContentUsages, path: &str) -> bool {
    is_model(path) && (content_holding(path).is_some() || !usages.of_media(path).is_empty())
}

/// How many bytes the files under `folder` hold.
pub(crate) fn size_of(folder: &Path) -> u64 {
    let sizes = files_under(folder).filter_map(|file| std::fs::metadata(file).ok());
    sizes.map(|held| held.len()).sum()
}

pub(super) fn files_under(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let walked = WalkDir::new(folder).into_iter().filter_map(Result::ok);
    let files = walked.filter(|entry| entry.file_type().is_file());
    files.map(|entry| entry.into_path())
}

pub(super) fn path_in(root: &Path, file: &Path) -> Option<String> {
    let parts = file.strip_prefix(root).ok()?.iter();
    let parts: Option<Vec<&str>> = parts.map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}

fn used<'f>(
    files: &'f ProjectFiles,
    usages: &'f ContentUsages,
) -> impl Iterator<Item = &'f String> {
    files.paths().filter(|path| is_used(usages, path))
}
