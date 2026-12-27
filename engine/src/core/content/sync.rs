use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::tasks::block_on;
use bevy::tasks::futures_lite::future;
use bevy_ecs::prelude::Resource;
use futures_timer::Delay;
use futures_util::future::BoxFuture;
use futures_util::{StreamExt, stream};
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
use crate::core::timeline;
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
    /// The top page of the content's index, which leads to every file it holds.
    pub index: FileHash,
}

impl Manifest {
    /// Whether both name the same content, whatever build serves it.
    pub fn same_content(&self, other: &Manifest) -> bool {
        self.index == other.index
    }
}

/// A page of a content's index: the files of a run of paths, in their order, or the pages of a
/// run of pages under it, in theirs. Where a page ends depends only on what it holds, never on
/// where it starts, so a change to one file changes the pages above that file alone, however
/// much the content holds: a client that already holds the rest downloads only those.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum IndexPage {
    Files(Vec<IndexedFile>),
    Pages(Vec<FileHash>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexedFile {
    pub path: String,
    pub held: FileHash,
    /// Whether a client fetches the file as it is first read rather than with the rest.
    pub streamed: bool,
}

impl IndexedFile {
    /// Whether the file is one of the content's rows, which a client reads before any media.
    pub fn is_row(&self) -> bool {
        AssetKind::of(&self.path).is_none()
    }
}

/// Whether `content`, loaded out of `folder`, is the content `manifest` names, so that whoever
/// holds it names every file by the id the manifest's server does.
pub fn is_content_of(
    manifest: &Manifest,
    registry: &ContentRegistry,
    content: &Content,
    _folder: &dyn ContentFolder,
) -> io::Result<bool> {
    let (index, _) = index_pages(indexed(registry, content))?;
    Ok(manifest.index == index)
}

/// The content a server serves: its index's pages, held in memory, and its files, read from its
/// folder as they are asked for. A file that no longer holds what the index says, changed on disk
/// since, is served as missing.
pub struct ServedContent {
    pub manifest: Manifest,
    pages: Pages,
    paths: HashMap<String, String>,
    folder: Arc<dyn ContentFolder>,
}

impl ServedContent {
    pub fn new(
        registry: &ContentRegistry,
        content: &Content,
        folder: Arc<dyn ContentFolder>,
        build: &str,
        name: &str,
    ) -> io::Result<ServedContent> {
        let files = indexed(registry, content);
        let paths = files
            .iter()
            .map(|file| (file.held.hash.clone(), file.path.clone()))
            .collect();
        let (index, pages) = index_pages(files)?;
        let manifest = Manifest {
            build: build.to_owned(),
            content_version: content.built::<super::ContentVersion>().0.clone(),
            name: name.to_owned(),
            index,
        };
        Ok(ServedContent {
            manifest,
            pages,
            paths,
            folder,
        })
    }

    /// The hash of every page of its index.
    pub fn pages(&self) -> impl Iterator<Item = &str> {
        self.pages.keys().map(String::as_str)
    }

    /// The path of the file it serves under `hash`.
    pub fn path(&self, hash: &str) -> Option<&str> {
        self.paths.get(hash).map(String::as_str)
    }

    pub fn file(&self, hash: &str) -> Option<Arc<[u8]>> {
        if let Some(page) = self.pages.get(hash) {
            return Some(page.clone());
        }
        let bytes = self.folder.read(self.paths.get(hash)?).ok()?;
        (FileHash::of(&bytes).hash == hash).then(|| Arc::from(bytes))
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
    /// Every file of the content, by path, as its index holds them.
    pub files: Vec<IndexedFile>,
    pub rows: Vec<(String, Arc<[u8]>)>,
    pub assets: SyncedAssets,
    pub memory_only: bool,
}

/// The synced assets as they are read: from the store, by the hash the index files each under,
/// held in memory those the store couldn't keep, and fetched from the server as they are first
/// read those the store lacks or holds spoilt, the streamed ones among them; or read from a
/// content folder as it stands.
#[derive(Clone, Default)]
pub struct SyncedAssets {
    hashes: Arc<HashMap<String, String>>,
    copies: Arc<AssetCopies>,
    held: Arc<HashMap<String, Arc<[u8]>>>,
    reader: Option<ContentStore>,
    source: Option<Arc<dyn ContentSource>>,
    folder: Option<Arc<dyn ContentFolder>>,
}

impl SyncedAssets {
    /// Assets read from `folder` as it stands, each as it is asked for.
    pub fn read_from(folder: Arc<dyn ContentFolder>, copies: Arc<AssetCopies>) -> SyncedAssets {
        SyncedAssets {
            folder: Some(folder),
            copies,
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
        self.copies.first_of(path, self.folder.as_deref())
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.hashes
            .keys()
            .chain(self.held.keys())
            .map(String::as_str)
    }

    /// The bytes of the asset at `path`: none where there is no such asset. One the store lacks
    /// or holds spoilt is fetched now and kept.
    pub async fn read(&self, path: &str) -> Option<Arc<[u8]>> {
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
        let source = self.source.as_ref()?;
        let bytes = source.get(&format!("{FILES}{hash}")).await.ok()?;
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
                .files
                .iter()
                .map(|file| (file.path.clone(), file.held.clone()))
                .collect(),
        }
    }

    pub fn changed_assets(&self, before: &SyncedContent) -> Vec<String> {
        let old: HashMap<&str, &str> = before
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.held.hash.as_str()))
            .collect();
        self.files
            .iter()
            .filter(|file| !file.is_row())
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
            .or_else(|| block_on(self.assets.read(file)))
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

/// Each file whose bytes another holds too, and the first of them by path, which all of them
/// are read as.
#[derive(Default)]
pub struct AssetCopies(HashMap<String, AssetCopy>);

struct AssetCopy {
    first: String,
    /// The versions of the copy and of the first when a folder held them alike: it holds them
    /// alike only while both stay as they were.
    found: Option<[FileVersion; 2]>,
}

impl AssetCopies {
    /// The copies among synced `files`, by their hashes: what a sync holds never changes.
    pub fn among<'a>(
        files: impl IntoIterator<Item = (&'a String, &'a FileHash)> + Clone,
    ) -> AssetCopies {
        AssetCopies(
            copies_by_hash(files)
                .map(|(copy, first)| {
                    let first = first.to_owned();
                    (copy.to_owned(), AssetCopy { first, found: None })
                })
                .collect(),
        )
    }

    /// The copies among the files of `folder`, by `hashes`, which a load of it found: each is a
    /// copy while it and its first are the versions they were then.
    pub fn in_folder(folder: &dyn ContentFolder, hashes: &FileHashes) -> AssetCopies {
        AssetCopies(
            copies_by_hash(&hashes.0)
                .filter_map(|(copy, first)| {
                    let found = [folder.version(copy)?, folder.version(first)?];
                    let first = first.to_owned();
                    let found = Some(found);
                    Some((copy.to_owned(), AssetCopy { first, found }))
                })
                .collect(),
        )
    }

    /// The first file holding the bytes `path` holds, as `folder` holds them now where they were
    /// found in one.
    fn first_of(&self, path: &str, folder: Option<&dyn ContentFolder>) -> Option<&str> {
        let copy = self.0.get(path)?;
        let alike = copy.found.as_ref().is_none_or(|[found, first]| {
            folder.is_some_and(|folder| {
                folder.version(path).as_ref() == Some(found)
                    && folder.version(&copy.first).as_ref() == Some(first)
            })
        });
        alike.then_some(copy.first.as_str())
    }
}

/// Each of `files` whose hash another holds too, with the first of them by path.
fn copies_by_hash<'a>(
    files: impl IntoIterator<Item = (&'a String, &'a FileHash)> + Clone,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let mut first: HashMap<&str, &str> = HashMap::new();
    for (path, held) in files.clone() {
        let kept = first.entry(held.hash.as_str()).or_insert(path);
        if path.as_str() < *kept {
            *kept = path;
        }
    }
    files.into_iter().filter_map(move |(path, held)| {
        let first = first[held.hash.as_str()];
        (first != path).then_some((path.as_str(), first))
    })
}

pub fn well_formed_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Every file of `content`, by path, as its index holds it.
fn indexed(registry: &ContentRegistry, content: &Content) -> Vec<IndexedFile> {
    let mut files: Vec<IndexedFile> = content
        .built::<FileHashes>()
        .0
        .iter()
        .map(|(path, stamp)| IndexedFile {
            path: path.clone(),
            held: stamp.clone(),
            streamed: registry.is_streamed(path),
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// The index of `files` as pages: the top page, and every page by its hash.
fn index_pages(files: Vec<IndexedFile>) -> io::Result<(FileHash, Pages)> {
    let mut pages = HashMap::new();
    let mut keep = |page: IndexPage| -> io::Result<FileHash> {
        let bytes = serde_json::to_vec(&page)?;
        let hash = FileHash::of(&bytes);
        pages.insert(hash.hash.clone(), Arc::from(bytes));
        Ok(hash)
    };
    let mut level = runs(&files, |file| file.path.as_bytes())
        .into_iter()
        .map(|run| keep(IndexPage::Files(run.to_vec())))
        .collect::<io::Result<Vec<FileHash>>>()?;
    if level.is_empty() {
        level.push(keep(IndexPage::Files(Vec::new()))?);
    }
    while level.len() > 1 {
        level = runs(&level, |page| page.hash.as_bytes())
            .into_iter()
            .map(|run| keep(IndexPage::Pages(run.to_vec())))
            .collect::<io::Result<Vec<FileHash>>>()?;
    }
    let top = level.pop().expect("an index has a page");
    Ok((top, pages))
}

/// The runs `items` are split in: each ends after an item whose key hashes to one of a share of
/// [`PAGE_ENDS`] of all hashes, or once it holds [`LONGEST_PAGE`].
fn runs<T>(items: &[T], key: impl Fn(&T) -> &[u8]) -> Vec<&[T]> {
    let mut runs = Vec::new();
    let mut first = 0;
    for (at, item) in items.iter().enumerate() {
        let ends = blake3::hash(key(item)).as_bytes()[0] < PAGE_ENDS;
        if ends || at + 1 - first >= LONGEST_PAGE {
            runs.push(&items[first..=at]);
            first = at + 1;
        }
    }
    if first < items.len() {
        runs.push(&items[first..]);
    }
    runs
}

/// The pages of an index, by their hashes.
type Pages = HashMap<String, Arc<[u8]>>;

/// How many of the 256 first bytes of a key's hash end a page: one key in 64.
const PAGE_ENDS: u8 = 4;
/// The most a page holds, so no run of keys that happen not to end one makes it long.
const LONGEST_PAGE: usize = 512;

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
        let began = Instant::now();
        let manifest = self.fetch_with_retries(MANIFEST, None).await?;
        timeline::since("sync: manifest", began);
        let manifest: Manifest = serde_json::from_slice(&manifest)
            .map_err(|error| Attempt::Failed(format!("the manifest did not parse: {error}")))?;
        self.status
            .update(|progress| progress.name = Some(manifest.name.clone()));
        if manifest.build != build {
            return Err(Attempt::OtherBuild(manifest.build));
        }
        let began = Instant::now();
        let stored: HashSet<String> = self.store.list().into_iter().collect();
        let (files, pages) = self.index(&manifest.index, &stored).await?;
        timeline::since(format!("sync: index of {} files", files.len()), began);
        let updating = !stored.is_empty();

        let mut missing: Vec<IndexedFile> = files
            .iter()
            .filter(|file| !file.streamed && !stored.contains(&file.held.hash))
            .cloned()
            .collect();
        missing.sort_by_key(|file| !file.is_row());
        self.status.update(|progress| {
            progress.phase = SyncPhase::Downloading { updating };
            progress.files_in_index = files.len();
            progress.rows_changed = updating && missing.first().is_some_and(IndexedFile::is_row);
            progress.fetched = SyncTally::of(&missing);
        });
        let mut held: HashMap<String, Arc<[u8]>> = HashMap::new();
        let rows_missing = missing.iter().filter(|file| file.is_row()).count();
        let assets_missing = missing.split_off(rows_missing);
        let began = Instant::now();
        for (path, bytes, kept) in self.download(missing).await? {
            if !kept {
                held.insert(path, bytes);
            }
        }
        timeline::since(format!("sync: {rows_missing} rows downloaded"), began);
        let began = Instant::now();
        let rows = self.rows(&files, &mut held).await?;
        timeline::since(format!("sync: {} rows read", rows.len()), began);
        self.status.rows_arrived(Arc::new(MemoryFolder {
            name: format!("the rows of {}", manifest.name),
            files: rows.iter().cloned().collect(),
        }));
        self.status
            .update(|progress| progress.phase = SyncPhase::Downloading { updating });
        let (began, assets) = (Instant::now(), assets_missing.len());
        for (path, bytes, kept) in self.download(assets_missing).await? {
            if !kept {
                held.insert(path, bytes);
            }
        }
        timeline::since(format!("sync: {assets} assets downloaded"), began);

        let keep: HashSet<&str> = files
            .iter()
            .map(|file| file.held.hash.as_str())
            .chain(pages.iter().map(String::as_str))
            .collect();
        for hash in &stored {
            if !keep.contains(hash.as_str()) {
                self.store.remove(hash);
            }
        }
        self.status
            .update(|progress| progress.phase = SyncPhase::Done);
        let hashes = files
            .iter()
            .filter(|file| !file.is_row() && !held.contains_key(&file.path))
            .map(|file| (file.path.clone(), file.held.hash.clone()))
            .collect();
        held.retain(|path, _| AssetKind::of(path).is_some());
        let copies = AssetCopies::among(files.iter().map(|file| (&file.path, &file.held)));
        Ok(SyncedContent {
            manifest,
            files,
            rows,
            assets: SyncedAssets {
                hashes: Arc::new(hashes),
                copies: Arc::new(copies),
                held: Arc::new(held),
                reader: Some(self.store.clone()),
                source: Some(self.source.clone()),
                folder: None,
            },
            memory_only: self.memory_only(),
        })
    }

    /// Every file the index whose top page is `top` holds, in path order, and the hash of every
    /// page of it: each page read from the store where it holds it, else fetched.
    async fn index(
        &self,
        top: &FileHash,
        stored: &HashSet<String>,
    ) -> Result<(Vec<IndexedFile>, Vec<String>), Attempt> {
        let (mut files, mut pages) = (Vec::new(), Vec::new());
        let mut level = vec![top.hash.clone()];
        while !level.is_empty() {
            pages.extend(level.iter().cloned());
            let read: Vec<Arc<[u8]>> = stream::iter(level.iter().cloned())
                .map(|hash| async move { self.obtain(&hash, stored).await })
                .buffered(self.policy.at_once)
                .collect::<Vec<_>>()
                .await
                .into_iter()
                .collect::<Result<_, _>>()?;
            let mut below = Vec::new();
            for bytes in read {
                match serde_json::from_slice(&bytes).map_err(|error| {
                    Attempt::Failed(format!("a page of the index did not parse: {error}"))
                })? {
                    IndexPage::Files(run) => files.extend(run),
                    IndexPage::Pages(run) => below.extend(run.into_iter().map(|page| page.hash)),
                }
            }
            level = below;
        }
        Ok((files, pages))
    }

    /// Fetches each of `files`, all at once as the policy lets it: each one's path, its bytes,
    /// and whether the store kept them.
    async fn download(
        &self,
        files: Vec<IndexedFile>,
    ) -> Result<Vec<(String, Arc<[u8]>, bool)>, Attempt> {
        stream::iter(files)
            .map(|file| async move {
                let (bytes, kept) = self.fetch_file(&file.held.hash).await?;
                self.status
                    .update(|progress| progress.fetched.advance(file.held.size));
                Ok((file.path, bytes, kept)) as Fetched
            })
            .buffer_unordered(self.policy.at_once)
            .collect::<Vec<Fetched>>()
            .await
            .into_iter()
            .collect()
    }

    /// The rows among `files`, each from `held` where it was fetched and not kept, else read from
    /// the store and fetched again where the store spoilt it.
    async fn rows(
        &self,
        files: &[IndexedFile],
        held: &mut HashMap<String, Arc<[u8]>>,
    ) -> Result<Vec<(String, Arc<[u8]>)>, Attempt> {
        let row_files: Vec<&IndexedFile> = files.iter().filter(|file| file.is_row()).collect();
        self.status.update(|progress| {
            progress.phase = SyncPhase::Reading;
            progress.read = SyncTally::of(&row_files.iter().copied().cloned().collect::<Vec<_>>());
        });
        let mut rows = Vec::with_capacity(row_files.len());
        for file in row_files {
            let bytes = match held.remove(&file.path) {
                Some(bytes) => bytes,
                None => match self.read_verified(&file.held.hash) {
                    Some(bytes) => bytes,
                    None => self.fetch_file(&file.held.hash).await?.0,
                },
            };
            self.status
                .update(|progress| progress.read.advance(file.held.size));
            rows.push((file.path.clone(), bytes));
        }
        Ok(rows)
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
