use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::tasks::block_on;
use bevy::tasks::futures_lite::future;
use bevy_ecs::prelude::Resource;
use futures_timer::Delay;
use futures_util::future::BoxFuture;
use futures_util::{StreamExt, stream};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::asset::AssetKind;
use super::load::{
    ContentFolder, ContentRegistry, FileHash, FileHashes, FileVersion, FolderEntry, MemoryFolder,
    entries_in,
};
use super::store::ContentStore;
use super::table::Content;
use crate::core::math::Rng;
use crate::core::os::FetchFailure;
use crate::core::time::Backoff;
use crate::core::units::Seconds;

/// Where the server serves its content's manifest.
pub const MANIFEST: &str = "/content/manifest";

/// Where the server serves a content file by its hash.
pub const FILES: &str = "/content/files/";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub build: String,
    pub content_version: String,
    pub name: String,
    pub rows: FileHash,
    pub index: FileHash,
}

impl Manifest {
    /// Whether both name the same content, whatever build serves it.
    pub fn same_content(&self, other: &Manifest) -> bool {
        self.rows == other.rows && self.index == other.index
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileIndex {
    pub files: Vec<IndexedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexedFile {
    pub path: String,
    pub held: FileHash,
    /// Whether a client fetches the file as it is first read rather than with the rest.
    pub streamed: bool,
}

/// Whether `content`, loaded out of `folder`, is the content `manifest` names, so that whoever
/// holds it names every file by the id the manifest's server does.
pub fn is_content_of(
    manifest: &Manifest,
    registry: &ContentRegistry,
    content: &Content,
    folder: &dyn ContentFolder,
) -> io::Result<bool> {
    let (bundle, index) = rows_and_index(registry, content, folder)?;
    let index = serde_json::to_vec(&index)?;
    Ok(manifest.rows == FileHash::of(&bundle) && manifest.index == FileHash::of(&index))
}

pub struct ServedContent {
    pub manifest: Manifest,
    files: HashMap<String, Arc<[u8]>>,
}

impl ServedContent {
    pub fn new(
        registry: &ContentRegistry,
        content: &Content,
        folder: &dyn ContentFolder,
        build: &str,
        name: &str,
    ) -> io::Result<ServedContent> {
        let (bundle, index) = rows_and_index(registry, content, folder)?;
        let mut files: HashMap<String, Arc<[u8]>> = HashMap::new();
        for file in &index.files {
            files.insert(file.held.hash.clone(), Arc::from(folder.read(&file.path)?));
        }
        let index = serde_json::to_vec(&index)?;
        let manifest = Manifest {
            build: build.to_owned(),
            content_version: content.built::<super::ContentVersion>().0.clone(),
            name: name.to_owned(),
            rows: FileHash::of(&bundle),
            index: FileHash::of(&index),
        };
        files.insert(manifest.rows.hash.clone(), Arc::from(bundle));
        files.insert(manifest.index.hash.clone(), Arc::from(index));
        Ok(ServedContent { manifest, files })
    }

    pub fn file(&self, hash: &str) -> Option<Arc<[u8]>> {
        self.files.get(hash).cloned()
    }
}

pub trait ContentSource: Send + Sync {
    fn get(&self, path: &str) -> BoxFuture<'static, Result<Vec<u8>, FetchFailure>>;
}

#[derive(Clone, Copy, Debug)]
pub struct SyncPolicy {
    pub timeout: Duration,
    pub tries: u32,
    pub backoff: Backoff,
    pub at_once: usize,
    pub restarts: u32,
}

impl Default for SyncPolicy {
    fn default() -> SyncPolicy {
        SyncPolicy {
            timeout: Duration::from_secs(30),
            tries: 5,
            backoff: Backoff {
                first: Seconds(0.5),
                longest: Seconds(8.0),
            },
            at_once: 16,
            restarts: 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SyncProgress {
    pub name: Option<String>,
    pub phase: SyncPhase,
    pub read: SyncTally,
    pub fetched: SyncTally,
    pub files_in_index: usize,
    pub rows_changed: bool,
    pub retrying: usize,
    pub memory_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SyncTally {
    pub bytes: u64,
    pub bytes_total: u64,
    pub files: usize,
    pub files_total: usize,
}

impl SyncTally {
    fn of(files: &[IndexedFile]) -> SyncTally {
        SyncTally {
            bytes: 0,
            bytes_total: files.iter().map(|file| file.held.size).sum(),
            files: 0,
            files_total: files.len(),
        }
    }

    fn advance(&mut self, size: u64) {
        self.files += 1;
        self.bytes += size;
    }
}

/// Where a sync stands. `Building` is not the sync's own: whoever loads the synced content reports
/// that through the same status, so one card tells the whole way to the game.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum SyncPhase {
    #[default]
    Checking,
    Reading,
    Downloading {
        updating: bool,
    },
    Done,
    Building,
}

#[derive(Clone, Default)]
pub struct SyncStatus {
    progress: Arc<Mutex<SyncProgress>>,
    rows: Arc<Mutex<Option<Arc<MemoryFolder>>>>,
}

impl SyncStatus {
    pub fn latest(&self) -> SyncProgress {
        self.progress.lock().expect("sync status lock").clone()
    }

    pub fn update(&self, change: impl FnOnce(&mut SyncProgress)) {
        change(&mut self.progress.lock().expect("sync status lock"));
    }

    /// The content's rows, every file of it but its media, as soon as they have arrived: enough
    /// to read what needs no media while the media still downloads.
    pub fn rows(&self) -> Option<Arc<MemoryFolder>> {
        self.rows.lock().expect("sync status lock").clone()
    }

    fn rows_arrived(&self, rows: Arc<MemoryFolder>) {
        *self.rows.lock().expect("sync status lock") = Some(rows);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    OtherBuild { server: String },
    Failed(String),
}

#[derive(Resource)]
pub struct SyncedContent {
    pub manifest: Manifest,
    pub index: FileIndex,
    pub rows: Vec<(String, Arc<[u8]>)>,
    pub assets: SyncedAssets,
    pub memory_only: bool,
}

/// The synced assets as they are read: from the store, by the hash the index files each under,
/// held in memory those the store couldn't keep, and fetched from the server as they are first
/// read those the server streams; or read from a content folder as it stands.
#[derive(Clone, Default)]
pub struct SyncedAssets {
    hashes: Arc<HashMap<String, String>>,
    /// Each asset whose bytes another asset holds too, and the one of them all that holding them
    /// is read as.
    copies: Arc<HashMap<String, String>>,
    held: Arc<HashMap<String, Arc<[u8]>>>,
    reader: Option<ContentStore>,
    streamed: Arc<HashSet<String>>,
    source: Option<Arc<dyn ContentSource>>,
    folder: Option<Arc<dyn ContentFolder>>,
}

impl SyncedAssets {
    /// Assets read from `folder` as it stands, each as it is asked for.
    pub fn read_from(folder: Arc<dyn ContentFolder>) -> SyncedAssets {
        SyncedAssets {
            folder: Some(folder),
            ..SyncedAssets::default()
        }
    }

    pub fn len(&self) -> usize {
        self.hashes.len() + self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The asset that holds the same bytes as the one at `path` and that every asset holding them
    /// is read as: the first by path. None where `path` is that one, or no other holds its bytes.
    pub fn copy_of(&self, path: &str) -> Option<&str> {
        self.copies.get(path).map(String::as_str)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.hashes
            .keys()
            .chain(self.held.keys())
            .map(String::as_str)
    }

    /// The bytes of the asset at `path`: none where there is no such asset, or the store has lost
    /// or spoilt it since the sync. A streamed asset the store lacks is fetched now and kept.
    pub fn read(&self, path: &str) -> Option<Arc<[u8]>> {
        if let Some(bytes) = self.held.get(path) {
            return Some(bytes.clone());
        }
        if let Some(folder) = &self.folder {
            return folder.read(path).ok().map(Arc::from);
        }
        let hash = self.hashes.get(path)?;
        let stored = self
            .reader
            .as_ref()
            .and_then(|store| store.read(hash))
            .filter(|bytes| FileHash::of(bytes).hash == *hash);
        if let Some(bytes) = stored {
            return Some(Arc::from(bytes));
        }
        if !self.streamed.contains(path) {
            return None;
        }
        let source = self.source.as_ref()?;
        let bytes = block_on(source.get(&format!("{FILES}{hash}"))).ok()?;
        if FileHash::of(&bytes).hash != *hash {
            return None;
        }
        if let Some(store) = &self.reader {
            store.write(hash, &bytes).ok();
        }
        Some(Arc::from(bytes))
    }
}

impl SyncedContent {
    pub fn folder(&self) -> SyncedFolder {
        SyncedFolder {
            name: format!("the synced content of {}", self.manifest.name),
            paths: self
                .rows
                .iter()
                .map(|(path, _)| path.clone())
                .chain(self.assets.paths().map(str::to_owned))
                .collect(),
            rows: self.rows.iter().cloned().collect(),
            assets: self.assets.clone(),
            checked: self
                .index
                .files
                .iter()
                .map(|file| (file.path.clone(), file.held.clone()))
                .collect(),
        }
    }

    pub fn changed_assets(&self, before: &SyncedContent) -> Vec<String> {
        let old: HashMap<&str, &str> = before
            .index
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.held.hash.as_str()))
            .collect();
        self.index
            .files
            .iter()
            .filter(|file| old.get(file.path.as_str()) != Some(&file.held.hash.as_str()))
            .map(|file| file.path.clone())
            .collect()
    }
}

/// The synced content as a folder. Its media files are the ones this build's loader checked where
/// they were served, as the index the server built says, and every one matched its hash on
/// arrival.
pub struct SyncedFolder {
    name: String,
    paths: BTreeSet<String>,
    rows: BTreeMap<String, Arc<[u8]>>,
    assets: SyncedAssets,
    checked: HashMap<String, FileHash>,
}

impl ContentFolder for SyncedFolder {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        entries_in(dir, |from| {
            self.paths
                .range::<str, _>((Bound::Included(from), Bound::Unbounded))
                .next()
                .cloned()
        })
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.rows
            .get(file)
            .cloned()
            .or_else(|| self.assets.read(file))
            .map(|bytes| bytes.to_vec())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("missing {file}")))
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        self.checked.get(file).cloned()
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.checked
            .get(file)
            .map(|hash| FileVersion(hash.hash.clone()))
            .or_else(|| {
                self.rows
                    .get(file)
                    .map(|bytes| FileVersion::of_bytes(bytes))
            })
    }
}

pub async fn sync(
    source: Arc<dyn ContentSource>,
    store: &ContentStore,
    build: &str,
    policy: SyncPolicy,
    status: SyncStatus,
) -> Result<SyncedContent, SyncError> {
    let run = Run {
        source,
        store,
        policy,
        status,
        rng: Mutex::new(Rng::from_entropy()),
    };
    let mut restarts = 0;
    loop {
        match run.attempt(build).await {
            Ok(synced) => return Ok(synced),
            Err(Attempt::Restart) if restarts < policy.restarts => restarts += 1,
            Err(Attempt::Restart) => {
                return Err(SyncError::Failed(
                    "the content kept changing while it downloaded".to_owned(),
                ));
            }
            Err(Attempt::OtherBuild(server)) => return Err(SyncError::OtherBuild { server }),
            Err(Attempt::Failed(reason)) => return Err(SyncError::Failed(reason)),
        }
    }
}

pub fn well_formed_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Each of `files` whose bytes another holds too, and the first of them by path, which all of
/// them are read as.
fn copies_of(files: &[IndexedFile]) -> HashMap<String, String> {
    let mut first: HashMap<&str, &str> = HashMap::new();
    for file in files {
        let held = first.entry(file.held.hash.as_str()).or_insert(&file.path);
        if file.path.as_str() < *held {
            *held = &file.path;
        }
    }
    files
        .iter()
        .filter_map(|file| {
            let first = first[file.held.hash.as_str()];
            (first != file.path).then(|| (file.path.clone(), first.to_owned()))
        })
        .collect()
}

fn unpack_rows(bundle: &[u8]) -> io::Result<Vec<(String, Vec<u8>)>> {
    use std::io::Read;
    let decoder = flate2::read::GzDecoder::new(bundle);
    let mut archive = tar::Archive::new(decoder);
    let mut files = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        files.push((path, bytes));
    }
    Ok(files)
}

/// The rows of `content` as one bundle, and the index of its other files.
fn rows_and_index(
    registry: &ContentRegistry,
    content: &Content,
    folder: &dyn ContentFolder,
) -> io::Result<(Vec<u8>, FileIndex)> {
    let mut index = FileIndex { files: Vec::new() };
    let mut rows: Vec<(String, Vec<u8>)> = Vec::new();
    for (path, stamp) in &content.built::<FileHashes>().0 {
        if AssetKind::of(path).is_some() {
            index.files.push(IndexedFile {
                path: path.clone(),
                held: stamp.clone(),
                streamed: registry.is_streamed(path),
            });
        } else {
            rows.push((path.clone(), folder.read(path)?));
        }
    }
    Ok((rows_bundle(&rows)?, index))
}

fn rows_bundle(rows: &[(String, Vec<u8>)]) -> io::Result<Vec<u8>> {
    let mut archive = tar::Builder::new(Vec::new());
    for (path, bytes) in rows {
        let mut header = tar::Header::new_ustar();
        header.set_path(path)?;
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        archive.append(&header, bytes.as_slice())?;
    }
    let tar = archive.into_inner()?;
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(255)
        .write(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar)?;
    encoder.finish()
}

struct Run<'a> {
    source: Arc<dyn ContentSource>,
    store: &'a ContentStore,
    policy: SyncPolicy,
    status: SyncStatus,
    rng: Mutex<Rng>,
}

enum Attempt {
    Restart,
    OtherBuild(String),
    Failed(String),
}

type Fetched = Result<(String, Arc<[u8]>, bool), Attempt>;

impl Run<'_> {
    async fn attempt(&self, build: &str) -> Result<SyncedContent, Attempt> {
        self.status.update(|progress| {
            *progress = SyncProgress {
                memory_only: progress.memory_only,
                ..SyncProgress::default()
            }
        });
        let manifest = self.fetch_with_retries(MANIFEST, None).await?;
        let manifest: Manifest = serde_json::from_slice(&manifest)
            .map_err(|error| Attempt::Failed(format!("the manifest did not parse: {error}")))?;
        self.status
            .update(|progress| progress.name = Some(manifest.name.clone()));
        if manifest.build != build {
            return Err(Attempt::OtherBuild(manifest.build));
        }
        let stored: HashSet<String> = self.store.list().into_iter().collect();
        let (index, bundle) = future::try_zip(
            self.obtain(&manifest.index.hash, &stored),
            self.obtain(&manifest.rows.hash, &stored),
        )
        .await?;
        let index: FileIndex = serde_json::from_slice(&index)
            .map_err(|error| Attempt::Failed(format!("the file index did not parse: {error}")))?;
        let rows: Vec<(String, Arc<[u8]>)> = unpack_rows(&bundle)
            .map_err(|error| Attempt::Failed(format!("the rows bundle did not unpack: {error}")))?
            .into_iter()
            .map(|(path, bytes)| (path, Arc::from(bytes)))
            .collect();
        self.status.rows_arrived(Arc::new(MemoryFolder {
            name: format!("the rows of {}", manifest.name),
            files: rows.iter().cloned().collect(),
        }));

        let (kept, mut missing): (Vec<IndexedFile>, Vec<IndexedFile>) = index
            .files
            .iter()
            .filter(|file| !file.streamed || stored.contains(&file.held.hash))
            .cloned()
            .partition(|file| stored.contains(&file.held.hash));
        self.status.update(|progress| {
            progress.phase = SyncPhase::Reading;
            progress.files_in_index = index.files.len();
            progress.read = SyncTally::of(&kept);
        });
        let mut held: HashMap<String, Arc<[u8]>> = HashMap::new();
        let spoilt: Vec<IndexedFile> = kept
            .into_par_iter()
            .filter(|file| {
                let intact = self.read_verified(&file.held.hash).is_some();
                if intact {
                    self.status
                        .update(|progress| progress.read.advance(file.held.size));
                }
                !intact && !file.streamed
            })
            .collect();
        missing.extend(spoilt);

        self.status.update(|progress| {
            progress.phase = SyncPhase::Downloading {
                updating: !stored.is_empty(),
            };
            progress.rows_changed = !stored.is_empty() && !stored.contains(&manifest.rows.hash);
            progress.fetched = SyncTally::of(&missing);
        });
        let mut downloads = stream::iter(missing)
            .map(|file| async move {
                let (bytes, kept) = self.fetch_file(&file.held.hash).await?;
                self.status
                    .update(|progress| progress.fetched.advance(file.held.size));
                Ok((file.path, bytes, kept)) as Fetched
            })
            .buffer_unordered(self.policy.at_once);
        while let Some(fetched) = downloads.next().await {
            let (path, bytes, kept) = fetched?;
            if !kept {
                held.insert(path, bytes);
            }
        }
        drop(downloads);

        let keep: HashSet<&str> = index
            .files
            .iter()
            .map(|file| file.held.hash.as_str())
            .chain([manifest.index.hash.as_str(), manifest.rows.hash.as_str()])
            .collect();
        for hash in &stored {
            if !keep.contains(hash.as_str()) {
                self.store.remove(hash);
            }
        }
        self.status
            .update(|progress| progress.phase = SyncPhase::Done);
        let hashes = index
            .files
            .iter()
            .filter(|file| !held.contains_key(&file.path))
            .map(|file| (file.path.clone(), file.held.hash.clone()))
            .collect();
        let streamed = index
            .files
            .iter()
            .filter(|file| file.streamed)
            .map(|file| file.path.clone())
            .collect();
        let copies = copies_of(&index.files);
        Ok(SyncedContent {
            manifest,
            index,
            rows,
            assets: SyncedAssets {
                hashes: Arc::new(hashes),
                copies: Arc::new(copies),
                held: Arc::new(held),
                reader: Some(self.store.clone()),
                streamed: Arc::new(streamed),
                source: Some(self.source.clone()),
                folder: None,
            },
            memory_only: self.memory_only(),
        })
    }

    fn memory_only(&self) -> bool {
        self.status.latest().memory_only
    }

    async fn obtain(&self, hash: &str, stored: &HashSet<String>) -> Result<Arc<[u8]>, Attempt> {
        if stored.contains(hash)
            && let Some(bytes) = self.read_verified(hash)
        {
            return Ok(bytes);
        }
        self.fetch_file(hash).await.map(|(bytes, _)| bytes)
    }

    fn read_verified(&self, hash: &str) -> Option<Arc<[u8]>> {
        self.store
            .read(hash)
            .filter(|bytes| FileHash::of(bytes).hash == hash)
            .map(Arc::from)
    }

    async fn fetch_file(&self, hash: &str) -> Result<(Arc<[u8]>, bool), Attempt> {
        let bytes: Arc<[u8]> = Arc::from(
            self.fetch_with_retries(&format!("{FILES}{hash}"), Some(hash))
                .await?,
        );
        let kept = !self.memory_only() && self.store.write(hash, &bytes).is_ok();
        if !kept {
            self.status.update(|progress| progress.memory_only = true);
        }
        Ok((bytes, kept))
    }

    async fn fetch_with_retries(
        &self,
        path: &str,
        expected_hash: Option<&str>,
    ) -> Result<Vec<u8>, Attempt> {
        let mut failures = 0;
        loop {
            let timeout = async {
                Delay::new(self.policy.timeout).await;
                Err(FetchFailure::Transport("timed out".to_owned()))
            };
            let failed = match future::or(self.source.get(path), timeout).await {
                Ok(bytes) => match expected_hash {
                    Some(hash) if FileHash::of(&bytes).hash != *hash => {
                        "a corrupt file arrived".to_owned()
                    }
                    _ => return Ok(bytes),
                },
                Err(FetchFailure::Status { status: 404, .. }) if expected_hash.is_some() => {
                    return Err(Attempt::Restart);
                }
                Err(failure) => failure.to_string(),
            };
            failures += 1;
            if failures >= self.policy.tries {
                return Err(Attempt::Failed(format!("{path}: {failed}")));
            }
            self.status.update(|progress| progress.retrying += 1);
            let wait = self.policy.backoff.after(
                failures,
                &mut self
                    .rng
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            Delay::new(wait.into()).await;
            self.status.update(|progress| progress.retrying -= 1);
        }
    }
}
