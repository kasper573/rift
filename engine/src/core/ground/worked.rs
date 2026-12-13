//! Tiles of a ground worked out over what its files say of them: what lies on the ground levels
//! it, cuts into it or lays liquid on it, and the ground as played is its files with that worked
//! in. A worked tile is read as a file's is, when the tile is first read, and kept in the derived
//! store under what it was worked out from, so nothing worked out is ever written to the files.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use super::TileKey;
use super::grid::GroundGrid;
use super::tile::Tile;
use super::values::Value;
use crate::core::content::{ContentFolder, FileVersion, FolderEntry};
use crate::core::derived::{self, DerivedKey};

/// What works out tiles of a ground over what its files say.
pub trait TileWorker<T: Value>: Send + Sync {
    /// What the tile at `key` says, given what its file says of it: `said`, a value every
    /// spacing of the tile's level across and down, one more each way for a ground of samples,
    /// each the ground's unsaid value where the file leaves it to the level above. A value left
    /// unsaid is still made from the level above.
    fn work_out(&self, key: TileKey, said: Vec<T>) -> Vec<T>;
}

/// What tells what a tile is worked out from apart from anything else it could be worked out
/// from: the same only while the worker would work out the same values. What is told from edits
/// held in memory is told alike only while they are, so only what is told from files alone is
/// kept for another program to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkedFrom {
    hash: [u8; 32],
    kept: bool,
}

impl WorkedFrom {
    /// What `hasher` was told, of files alone while `kept`.
    pub(super) fn told(hasher: &blake3::Hasher, kept: bool) -> WorkedFrom {
        WorkedFrom {
            hash: *hasher.finalize().as_bytes(),
            kept,
        }
    }

    /// Tells `hasher` what this tells, and answers whether it is of files alone.
    pub(super) fn tell(&self, hasher: &mut blake3::Hasher) -> bool {
        hasher.update(&self.hash);
        self.kept
    }

    /// What tells it apart in every program: none while edits held in memory are among it.
    pub(super) fn kept(&self) -> Option<&[u8; 32]> {
        self.kept.then_some(&self.hash)
    }

    pub(super) fn hex(&self) -> String {
        blake3::Hash::from_bytes(self.hash).to_hex().to_string()
    }
}

/// The worked tiles of a ground as a folder of files, each worked out when it is read.
pub(super) struct WorkedTiles<T: Value> {
    /// The ground as its files have it.
    pub(super) files: GroundGrid<T>,
    pub(super) worker: Arc<dyn TileWorker<T>>,
    /// Each tile by the path it is read at, with what it is worked out from where that can be
    /// told: a tile without is worked out each time it is read.
    pub(super) tiles: BTreeMap<String, (TileKey, Option<WorkedFrom>)>,
}

impl<T: Value> ContentFolder for WorkedTiles<T> {
    fn name(&self) -> String {
        "worked ground".to_owned()
    }

    fn entries(&self, _dir: &str) -> Vec<FolderEntry> {
        Vec::new()
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        let (key, from) = self
            .tiles
            .get(file)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such worked tile"))?;
        let kept = from.as_ref().and_then(WorkedFrom::kept).map(|from| {
            DerivedKey::of(
                "worked ground tile",
                [std::any::type_name::<T>().as_bytes(), from.as_slice()],
            )
        });
        let store = derived::store();
        if let (Some(store), Some(kept)) = (store, &kept)
            && let Some(bytes) = store.read(kept)
        {
            return Ok(bytes);
        }
        let said = self
            .files
            .said_of(*key)
            .map_err(|problem| io::Error::new(io::ErrorKind::InvalidData, problem.to_string()))?;
        let png = Tile::of(self.worker.work_out(*key, said)).kept_png();
        if let (Some(store), Some(kept)) = (store, &kept) {
            store.write(kept, &png);
        }
        Ok(png)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        let (_, from) = self.tiles.get(file)?;
        from.map(|from| FileVersion(from.hex()))
    }

    fn held_in_memory(&self, file: &str) -> bool {
        self.tiles
            .get(file)
            .is_some_and(|(_, from)| from.is_some_and(|from| from.kept().is_none()))
    }
}
