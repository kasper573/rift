//! Copies of the game's files of clips, lent to the program they are edited in with a shape hung on
//! their joints, which it needs to open the joints as such. What it saves over a copy comes back
//! from there: the game's own file never holds that shape.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use engine::core::content::{gltf, parent_of};

use super::kept::{files_under, path_in};
use super::watch::FolderWatcher;

pub struct LentModels {
    root: PathBuf,
    watcher: FolderWatcher,
    /// Whether what was saved while nobody watched is still to be looked for.
    unseen: bool,
}

impl LentModels {
    /// The copies lent in the folder `root`, watched from here on: what a program saves over one is
    /// told once it has kept `quiet` that long.
    pub fn at(root: PathBuf, quiet: Duration) -> io::Result<LentModels> {
        std::fs::create_dir_all(&root)?;
        Ok(LentModels {
            watcher: FolderWatcher::on(&root, quiet),
            root,
            unseen: true,
        })
    }

    /// Lends `bytes`, signed, as the model at `path` in the folder `root` of the copies: where the
    /// copy lies.
    pub fn lend(root: &Path, path: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let file = root.join(path);
        std::fs::create_dir_all(root.join(parent_of(path)))?;
        let written = file.with_extension("tmp");
        std::fs::write(&written, bytes)?;
        std::fs::rename(&written, &file)?;
        Ok(file)
    }

    /// The copies another program saved since they were lent, by the path of the model they are of.
    pub fn saved_since(&mut self) -> Vec<(String, Vec<u8>)> {
        let changed = self.watcher.poll().is_some();
        if !changed && !std::mem::take(&mut self.unseen) {
            return Vec::new();
        }
        files_under(&self.root)
            .filter_map(|file| {
                let path = path_in(&self.root, &file).filter(|path| path.ends_with(".glb"))?;
                let bytes = std::fs::read(&file).ok()?;
                (!gltf::is_signed(&bytes)).then_some((path, bytes))
            })
            .collect()
    }

    /// Lets go of the copy of the model at `path`.
    pub fn forget(&self, path: &str) {
        let _ = std::fs::remove_file(self.root.join(path));
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}
