//! Tiles of a ground worked out over what its files say of them: what lies on the ground levels
//! it, cuts into it or lays liquid on it, and the ground as played is its files with that worked
//! in. A worked tile is worked out when it is first read, and kept in the derived store under what
//! it was worked out from, so nothing worked out is ever written to the files.

use std::io;
use std::sync::Arc;

use super::TileKey;
use super::grid::GroundGrid;
use super::tile::Tile;
use super::values::Value;
use crate::core::content::{ContentProblem, FileVersion, StoredPart};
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

/// What says a tile of a ground.
#[derive(Clone)]
pub(super) enum TileSource<T: Value> {
    /// A file of the ground's bundle.
    File(StoredPart),
    Worked(Arc<WorkedTile<T>>),
}

/// A tile worked out when it is read.
pub(super) struct WorkedTile<T: Value> {
    pub(super) ground: Arc<WorkedGround<T>>,
    pub(super) key: TileKey,
    /// What it is told apart by from the ground's files and from every tile worked out otherwise.
    pub(super) path: String,
    /// What it is worked out from, where that can be told: without, it is worked out each time it
    /// is read.
    pub(super) from: Option<WorkedFrom>,
}

/// A ground as its files have it, and what works tiles out over what they say.
pub(super) struct WorkedGround<T: Value> {
    pub(super) files: GroundGrid<T>,
    pub(super) worker: Arc<dyn TileWorker<T>>,
}

impl<T: Value> TileSource<T> {
    pub(super) fn path(&self) -> &str {
        match self {
            TileSource::File(part) => part.path(),
            TileSource::Worked(tile) => &tile.path,
        }
    }

    pub(super) fn version(&self) -> Option<FileVersion> {
        match self {
            TileSource::File(part) => part.version(),
            TileSource::Worked(tile) => tile.from.map(|from| FileVersion(from.hex())),
        }
    }

    /// Whether its version tells it apart only while what the program holds in memory stays as
    /// it is.
    pub(super) fn held_in_memory(&self) -> bool {
        match self {
            TileSource::File(part) => part.held_in_memory(),
            TileSource::Worked(tile) => tile.from.is_some_and(|from| from.kept().is_none()),
        }
    }

    pub(super) fn tile(&self) -> Result<Tile<T>, ContentProblem> {
        match self {
            TileSource::File(part) => Tile::decode(&part.read().map_err(unreadable)?),
            TileSource::Worked(tile) => tile.read(),
        }
    }

    /// The tile as a PNG, as its file holds it where it has one.
    pub(super) fn png(&self) -> Result<Vec<u8>, ContentProblem> {
        match self {
            TileSource::File(part) => part.read().map_err(unreadable),
            TileSource::Worked(tile) => Ok(tile.read()?.kept_png()),
        }
    }
}

impl<T: Value> WorkedTile<T> {
    fn read(&self) -> Result<Tile<T>, ContentProblem> {
        let kept = self.from.as_ref().and_then(WorkedFrom::kept).map(|from| {
            DerivedKey::of(
                "worked ground tile",
                [std::any::type_name::<T>().as_bytes(), from.as_slice()],
            )
        });
        let kept = derived::store().zip(kept);
        if let Some((store, key)) = &kept
            && let Some(bytes) = store.read(key)
            && let Ok(tile) = Tile::decode(&bytes)
        {
            return Ok(tile);
        }
        let WorkedGround { files, worker } = &*self.ground;
        let tile = Tile::of(worker.work_out(self.key, files.said_of(self.key)?));
        if let Some((store, key)) = kept {
            let tile = tile.clone();
            store.write_behind(key, move || tile.kept_png());
        }
        Ok(tile)
    }
}

fn unreadable(error: io::Error) -> ContentProblem {
    ContentProblem::new("unreadable file", error.to_string(), "a readable file")
}
