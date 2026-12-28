use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Cursor};
use std::ops::{Bound, Deref};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

use engine::core::content::{
    BundlePartLists, ContentFolder, FileHash, FileHashes, FileVersion, FolderEntry, RULES_FILE,
    RuleLists, SETTINGS_FILE, entries_in, is_hidden, table_of,
};
use engine::core::content::{files, media};
use engine::core::par;
use engine::core::work::{Work, WorkStep};
use engine::systems::registry;
use imbl::ordmap::DiffItem;
use imbl::{OrdMap, OrdSet};
use quick_cache::sync::Cache;
use quick_cache::{Options, OptionsBuilder, Weighter};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::pools::PooledWork;

pub use super::index::FolderIndex;

/// The bytes of a file: given, or made when something first reads them, on whatever thread that
/// is. A copy costs nothing.
#[derive(Clone)]
pub struct FileBytes(Arc<HeldBytes>);

struct HeldBytes {
    bytes: OnceLock<Arc<[u8]>>,
    make: Option<Box<dyn Fn() -> Arc<[u8]> + Send + Sync>>,
    /// The game's rules by row, where these are their file's and something wrote or read them so.
    rules: OnceLock<Arc<RuleLists>>,
}

impl FileBytes {
    /// Those `make` makes once something reads them.
    pub fn later(make: impl Fn() -> Arc<[u8]> + Send + Sync + 'static) -> FileBytes {
        FileBytes(Arc::new(HeldBytes {
            bytes: OnceLock::new(),
            make: Some(Box::new(make)),
            rules: OnceLock::new(),
        }))
    }

    /// Those of the file of `rules`, laid out once something reads them.
    pub(crate) fn of_rules(rules: Arc<RuleLists>) -> FileBytes {
        let stated = rules.clone();
        FileBytes(Arc::new(HeldBytes {
            bytes: OnceLock::new(),
            make: Some(Box::new(move || Arc::from(stated.to_bytes()))),
            rules: OnceLock::from(rules),
        }))
    }

    /// The rules by row, these being the bytes of their file.
    pub(crate) fn rules(&self) -> &Arc<RuleLists> {
        let read = || Arc::new(RuleLists::read(Ok(self.to_vec())));
        self.0.rules.get_or_init(read)
    }

    /// Those in memory: none while nothing has read them yet.
    pub(crate) fn made(&self) -> Option<&Arc<[u8]>> {
        self.0.bytes.get()
    }

    pub fn shared(&self) -> &Arc<[u8]> {
        let HeldBytes { bytes, make, .. } = &*self.0;
        bytes.get_or_init(|| make.as_ref().map_or_else(|| Arc::from([]), |make| make()))
    }
}

impl Deref for FileBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.shared()
    }
}

impl PartialEq for FileBytes {
    fn eq(&self, other: &FileBytes) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self[..] == other[..]
    }
}

impl AsRef<[u8]> for FileBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl<Bytes: Into<Arc<[u8]>>> From<Bytes> for FileBytes {
    fn from(bytes: Bytes) -> FileBytes {
        FileBytes(Arc::new(HeldBytes {
            bytes: OnceLock::from(bytes.into()),
            make: None,
            rules: OnceLock::new(),
        }))
    }
}

impl fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let bytes = self.made().map(|bytes| bytes.len());
        f.debug_tuple("FileBytes").field(&bytes).finish()
    }
}

/// The game folder's files as the editor works on them: the folder on disk, read only as each file
/// is asked for, under the edits not yet written there. A copy costs nothing and a change costs what it
/// touches, however many files the game holds.
#[derive(Clone)]
pub struct ProjectFiles {
    root: Arc<PathBuf>,
    entries: OrdMap<String, Entry>,
    disk: OrdMap<String, OnDisk>,
    /// Every path whose entry may differ from what is on disk.
    changed: OrdSet<String>,
    /// What the entry at a path holds the same as when it stands on disk as the editor last saw
    /// it, for the paths edited since: an entry the same as it differs from disk in nothing.
    saved_as: OrdMap<String, FileStamp>,
    /// The version of each scene file whose bytes are the editor's own writing of its scene.
    own_scenes: OrdMap<String, FileStamp>,
    index: Arc<FolderIndex>,
    cache: Arc<DiskCache>,
    revision: u64,
    paths_revision: u64,
    /// The files the last load to find nothing wrong was of: what the folder vouches for to the loader
    /// while a file is as it was there, and a bundle holds what it held.
    vouched: Option<Arc<JudgedFiles>>,
    /// The files the last load that held them to every rule was of, whatever it found.
    judged: Option<Arc<JudgedFiles>>,
}

/// The files of a copy a load held to every rule, with their hashes, and the parts its bundles held.
pub(crate) struct JudgedFiles {
    entries: OrdMap<String, Entry>,
    hashes: OrdMap<String, FileHash>,
    parts: BundlePartLists,
    /// Whether nothing was found wrong with them.
    whole: bool,
}

impl JudgedFiles {
    /// The files of `loaded`, a copy that loaded with `hashes`, its bundles holding `parts`.
    pub(crate) fn of(
        loaded: &ProjectFiles,
        (hashes, parts): (FileHashes, &BundlePartLists),
        whole: bool,
    ) -> JudgedFiles {
        JudgedFiles {
            entries: loaded.entries.clone(),
            whole,
            hashes: hashes.0,
            parts: BundlePartLists(parts.0.clone()),
        }
    }

    /// The hash of the file at `path`, where `entry` is what stood there.
    fn hash(&self, path: &str, entry: &Entry) -> Option<&FileHash> {
        (self.entries.get(path) == Some(entry)).then(|| self.hashes.get(path))?
    }
}

/// Which version of a file an entry holds: two entries with the same stamp hold the same bytes, so
/// what is worked out from a file keeps while its stamp stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FileStamp(u64);

/// What each file of a thing holds: the same for a thing whose files hold again what they did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesHeld(pub(super) Vec<(String, Option<FileStamp>)>);

impl fmt::Display for FileStamp {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:x}", self.0)
    }
}

/// What stands on disk at a path, as the editor last listed, read or wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OnDisk {
    File(DiskFile),
    /// A folder kept while nothing is in it.
    Folder,
}

/// A file on disk, by what tells a change to it apart without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiskFile {
    len: u64,
    modified: Option<SystemTime>,
    /// The hash of what it holds, where it was written anew and its length and time stayed: alone
    /// they would tell it as what it was.
    anew: Option<blake3::Hash>,
}

impl DiskFile {
    /// The file's version, as [`FileVersion::on_disk`] tells it where that tells it apart.
    fn version(&self) -> FileVersion {
        if let Some(held) = self.anew {
            return FileVersion(held.to_hex().to_string());
        }
        let changed = self
            .modified
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        FileVersion(format!("{}@{changed}", self.len))
    }

    pub(crate) fn of(metadata: &std::fs::Metadata) -> DiskFile {
        DiskFile {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            anew: None,
        }
    }
}

impl OnDisk {
    /// What stands at `path` on disk now, none when nothing does or it can't be told.
    pub fn at(path: &Path) -> Option<OnDisk> {
        let metadata = std::fs::metadata(path).ok()?;
        if metadata.is_dir() {
            empty_folder(path)
                .unwrap_or(false)
                .then_some(OnDisk::Folder)
        } else {
            Some(OnDisk::File(DiskFile::of(&metadata)))
        }
    }

    /// Whether this looks as `other` does without reading either.
    fn looks_as(&self, other: &OnDisk) -> bool {
        match (self, other) {
            (OnDisk::File(one), OnDisk::File(other)) => {
                (one.len, one.modified) == (other.len, other.modified)
            }
            _ => self == other,
        }
    }

    /// This, a file that holds `bytes` though it looks as it did when it held others.
    pub(crate) fn written_anew(self, bytes: &[u8]) -> OnDisk {
        match self {
            OnDisk::File(file) => OnDisk::File(DiskFile {
                anew: Some(blake3::hash(bytes)),
                ..file
            }),
            OnDisk::Folder => OnDisk::Folder,
        }
    }
}

/// How large a file is once decoded.
pub(crate) enum DecodedSize {
    Known(usize),
    /// Its bytes are still to be made.
    NotMade,
}

#[derive(Clone)]
enum Entry {
    /// The file as it stands on disk, read only when asked for.
    OnDisk {
        stamp: FileStamp,
        file: DiskFile,
    },
    Edited(Arc<Edited>),
    /// A folder kept while nothing is in it.
    Folder,
}

/// Bytes an edit put at a path.
struct Edited {
    stamp: FileStamp,
    /// The entry it holds the same as: itself, or one it was made to be like again.
    same_as: FileStamp,
    bytes: FileBytes,
    hash: OnceLock<String>,
    json: OnceLock<Option<Arc<serde_json::Value>>>,
}

/// The hash of a file as it stood, worked out once it is asked for: the file is held until then,
/// and only its hash from then on.
#[derive(Clone)]
pub struct LaterHash(Arc<Mutex<HashSource>>);

enum HashSource {
    Entry(Arc<Edited>),
    Known(Option<String>),
}

impl LaterHash {
    fn of(source: HashSource) -> LaterHash {
        LaterHash(Arc::new(Mutex::new(source)))
    }

    pub(crate) fn known(hash: Option<String>) -> LaterHash {
        LaterHash::of(HashSource::Known(hash))
    }

    /// The hash, none for a file that isn't there.
    pub(crate) fn get(&self) -> Option<String> {
        let mut source = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let hash = match &*source {
            HashSource::Entry(edited) => Some(edited.hash().to_owned()),
            HashSource::Known(hash) => return hash.clone(),
        };
        *source = HashSource::Known(hash.clone());
        hash
    }
}

/// A file or kept folder the editor wrote, or took away: the version of it that was, and how it
/// stands on disk after.
pub(crate) struct Written {
    pub path: String,
    pub stamp: Option<FileStamp>,
    pub same_as: Option<FileStamp>,
    pub now: Option<OnDisk>,
}

impl Edited {
    fn hash(&self) -> &str {
        self.hash.get_or_init(|| hash(&self.bytes))
    }
}

/// No files, of no folder: what a value made for no game reads.
impl Default for ProjectFiles {
    fn default() -> ProjectFiles {
        ProjectFiles::empty(Path::new(""))
    }
}

impl ProjectFiles {
    /// The files of the game folder at `root` as they stand on disk, listed but not read; each
    /// file listed so far is counted to `progress`.
    pub fn open(root: &Path, progress: &(dyn Fn(usize) + Sync)) -> io::Result<ProjectFiles> {
        let listed = list(root, progress)?;
        let mut files = ProjectFiles::empty(root);
        let mut index = FolderIndex::default();
        for (path, _) in &listed {
            index.add(path);
        }
        files.index = Arc::new(index);
        files.disk = listed.iter().cloned().collect();
        files.entries = listed
            .into_iter()
            .map(|(path, on_disk)| (path, Entry::from_disk(on_disk)))
            .collect();
        Ok(files)
    }

    fn empty(root: &Path) -> ProjectFiles {
        ProjectFiles {
            root: Arc::new(root.to_path_buf()),
            entries: OrdMap::new(),
            disk: OrdMap::new(),
            changed: OrdSet::new(),
            saved_as: OrdMap::new(),
            own_scenes: OrdMap::new(),
            index: Arc::default(),
            cache: Arc::new(DiskCache::new()),
            revision: next_revision(),
            paths_revision: next_revision(),
            vouched: None,
            judged: None,
        }
    }

    /// The bytes of the file or kept folder at `path`, as the files stand now.
    pub fn get(&self, path: &str) -> Option<FileBytes> {
        match self.entries.get(path)? {
            Entry::Edited(edited) => Some(edited.bytes.clone()),
            Entry::Folder => Some(FileBytes::from([])),
            Entry::OnDisk { stamp, .. } => {
                let at_hand = self.cache.at_hand().get(stamp).cloned().flatten();
                at_hand.or_else(|| self.read_disk(path))
            }
        }
    }

    /// How many bytes the file at `path` takes once decoded as a check reads it, told without
    /// reading the file whole.
    pub(crate) fn decoded_size(&self, path: &str) -> DecodedSize {
        DecodedSize::Known(match self.entries.get(path) {
            Some(Entry::Edited(edited)) => {
                let Some(bytes) = edited.bytes.made() else {
                    return DecodedSize::NotMade;
                };
                media::decoded_size(path, bytes.len(), || Some(Cursor::new(&**bytes)))
            }
            Some(Entry::OnDisk { file, .. }) => {
                let size = usize::try_from(file.len).unwrap_or(usize::MAX);
                let held = || Some(BufReader::new(File::open(self.root.join(path)).ok()?));
                media::decoded_size(path, size, held)
            }
            Some(Entry::Folder) | None => 0,
        })
    }

    /// The entry the file at `path` holds the same as: two files the same as one entry hold the
    /// same, though the bytes they are written in may differ.
    pub fn same_as(&self, path: &str) -> Option<FileStamp> {
        match self.entries.get(path)? {
            Entry::Edited(edited) => Some(edited.same_as),
            Entry::OnDisk { stamp, .. } => Some(self.saved_as.get(path).copied().unwrap_or(*stamp)),
            Entry::Folder => None,
        }
    }

    /// Which version of the file at `path` the files hold.
    pub fn stamp_of(&self, path: &str) -> Option<FileStamp> {
        self.entries.get(path).map(Entry::stamp)
    }

    /// The hash of the bytes of the file at `path`, as the loader hashes them: read and hashed the
    /// first time it is asked for, then kept.
    pub fn hash_of(&self, path: &str) -> Option<String> {
        match self.entries.get(path)? {
            Entry::Edited(edited) => Some(edited.hash().to_owned()),
            Entry::Folder => Some(hash(&[])),
            Entry::OnDisk { file, .. } => self.disk_file_hash(path, *file),
        }
    }

    pub fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    pub fn insert(&mut self, path: String, bytes: FileBytes) {
        self.restore(path, bytes, None);
    }

    /// Puts `bytes` back at `path`, the same as the entry `same_as` when they are what it held.
    pub(crate) fn restore(&mut self, path: String, bytes: FileBytes, same_as: Option<FileStamp>) {
        let stamp = FileStamp(next_revision());
        let entry = if is_folder(&path) {
            Entry::Folder
        } else {
            Entry::Edited(Arc::new(Edited {
                stamp,
                same_as: same_as.unwrap_or(stamp),
                bytes,
                hash: OnceLock::new(),
                json: OnceLock::new(),
            }))
        };
        self.put(path, Some(entry));
    }

    /// Puts at `path` a scene file holding `bytes`, the editor's own writing of its scene, the
    /// same as the entry `same_as` when it is one made again; answers what it is the same as.
    pub(crate) fn project(
        &mut self,
        path: String,
        same_as: Option<FileStamp>,
        bytes: FileBytes,
    ) -> FileStamp {
        let stamp = FileStamp(next_revision());
        let same_as = same_as.unwrap_or(stamp);
        let entry = Entry::Edited(Arc::new(Edited {
            stamp,
            same_as,
            bytes,
            hash: OnceLock::new(),
            json: OnceLock::new(),
        }));
        self.own_scenes.insert(path.clone(), stamp);
        self.put(path, Some(entry));
        same_as
    }

    /// Whether the bytes of the scene file at `path` are the editor's own writing of its scene, so
    /// that writing the scene again makes them again.
    pub(crate) fn writes_alike(&self, path: &str) -> bool {
        let written = self.own_scenes.get(path);
        written.is_some() && written.copied() == self.stamp_of(path)
    }

    /// Has the file at `path` be the one `other` holds there, or none where it holds none.
    pub(crate) fn hold_as(&mut self, path: &str, other: &ProjectFiles) {
        self.put(path.to_owned(), other.entries.get(path).cloned());
        if let Some(written) = other.own_scenes.get(path) {
            self.own_scenes.insert(path.to_owned(), *written);
        }
    }

    /// Every file and kept folder that holds something else than in `other`.
    pub(crate) fn apart_from(&self, other: &ProjectFiles) -> BTreeSet<String> {
        let mut changed: BTreeSet<String> = self.changed_since(other).into_iter().collect();
        changed.retain(|path| self.hash_of(path) != other.hash_of(path));
        changed
    }

    /// The hash of the file at `path` as it stands, worked out when it is first asked for, on
    /// whatever thread asks.
    pub(crate) fn later_hash(&self, path: &str) -> LaterHash {
        LaterHash::of(match self.entries.get(path) {
            Some(Entry::Edited(edited)) => HashSource::Entry(edited.clone()),
            _ => HashSource::Known(self.hash_of(path)),
        })
    }

    pub fn remove(&mut self, path: &str) {
        self.put(path.to_owned(), None);
    }

    fn put(&mut self, path: String, entry: Option<Entry>) {
        self.revision = next_revision();
        self.changed.insert(path.clone());
        let was = match entry {
            Some(entry) => self.entries.insert(path.clone(), entry),
            None => self.entries.remove(&path),
        };
        if let Some(Entry::OnDisk { stamp, file }) = &was
            && self.disk.get(&path) == Some(&OnDisk::File(*file))
            && !self.saved_as.contains_key(&path)
        {
            self.saved_as.insert(path.clone(), *stamp);
        }
        if was.is_some() != self.entries.contains_key(&path) {
            let index = Arc::make_mut(&mut self.index);
            if self.entries.contains_key(&path) {
                index.add(&path);
            } else {
                index.remove(&path);
            }
            self.paths_revision = next_revision();
        }
    }

    /// Has `judged` at hand for the loader wherever these files hold them still, and vouches for them
    /// where nothing was wrong with them. Gives what they take the place of.
    pub(crate) fn judged(&mut self, judged: Arc<JudgedFiles>) -> [Option<Arc<JudgedFiles>>; 2] {
        let vouched = judged.whole.then(|| self.vouched.replace(judged.clone()));
        [vouched.flatten(), self.judged.replace(judged)]
    }

    /// Which change the files are at: files at the same revision hold the same, whichever copy
    /// they are, so what is worked out from them keeps while it stays.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// These, taken up again after what came of them was given up: a change of its own, later than
    /// any before.
    pub(crate) fn put_back(&self) -> ProjectFiles {
        ProjectFiles {
            revision: next_revision(),
            ..self.clone()
        }
    }

    /// Which change the files are at, told apart from an earlier one.
    pub fn step(&self) -> FilesStep {
        FilesStep(self.revision)
    }

    /// Which paths the files are at: files at the same paths revision hold the same paths,
    /// whatever bytes they hold, so what is worked out from the paths alone keeps while it stays.
    pub(crate) fn paths_revision(&self) -> u64 {
        self.paths_revision
    }

    pub fn index(&self) -> Arc<FolderIndex> {
        self.index.clone()
    }

    pub fn paths_of(&self, table: &str) -> Vec<String> {
        self.index.paths_of(table).map(str::to_owned).collect()
    }

    /// Every file's path, leaving out the folders kept as entries.
    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.entries.keys().filter(|path| !is_folder(path))
    }

    /// Every file and every kept folder, as saving and history see them.
    pub fn entries(&self) -> impl Iterator<Item = &String> {
        self.entries.keys()
    }

    pub fn text(&self, path: &str) -> Option<String> {
        String::from_utf8(self.get(path)?.to_vec()).ok()
    }

    /// The fields the file at `path` states as JSON: none stated for the file beside a media file
    /// that goes without one.
    pub fn json(&self, path: &str) -> Option<Arc<serde_json::Value>> {
        let Some(entry) = self.entries.get(path) else {
            let states_nothing = files::may_be_left_out(path)
                && content_holding(path).is_some_and(|thing| self.index.is_content(thing));
            return states_nothing.then(|| Arc::new(serde_json::Value::Object(Default::default())));
        };
        match entry {
            Entry::Edited(edited) if path == RULES_FILE => {
                let rules = edited.bytes.rules();
                let json = || rules.reads().then(|| Arc::new(rules.to_json()));
                edited.json.get_or_init(json).clone()
            }
            Entry::Edited(edited) => edited
                .json
                .get_or_init(|| parse_json(path, &edited.bytes))
                .clone(),
            Entry::Folder => None,
            Entry::OnDisk { .. } => {
                self.cache
                    .json
                    .get_or_insert_with(&self.stamp_of(path)?, || {
                        let bytes = self.read_disk(path).ok_or(())?;
                        Ok::<_, ()>(ParsedJson(bytes.len(), parse_json(path, &bytes)))
                    })
                    .ok()?
                    .1
            }
        }
    }

    /// Whether the JSON of the file at `path` is at hand, so asking for it parses nothing: the
    /// first ask for a file not yet parsed parses it in the background, so a large file never
    /// holds up a frame.
    pub fn json_at_hand(&self, work: &Work, path: &str) -> bool {
        let stamp = match self.entries.get(path) {
            Some(Entry::Edited(edited)) if edited.json.get().is_none() => edited.stamp,
            Some(Entry::OnDisk { stamp, .. }) if !self.cache.json.contains_key(stamp) => *stamp,
            _ => return true,
        };
        let parsing = &self.cache.parsing;
        if parsing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(stamp)
        {
            let (files, path) = (self.clone(), path.to_owned());
            PARSING.spawn(work, move |_| {
                files.json(&path);
                files
                    .cache
                    .parsing
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&stamp);
            });
        }
        false
    }

    /// Has the files at `paths`, and no others, in memory once they are read in the background, so an
    /// edit that keeps what one of them held reads it from there.
    pub(crate) fn keep_at_hand(&self, work: &Work, paths: impl Iterator<Item = String>) {
        let on_disk = paths.filter_map(|path| match self.entries.get(&path)? {
            Entry::OnDisk { stamp, .. } => Some((*stamp, path)),
            _ => None,
        });
        let on_disk: HashMap<FileStamp, String> = on_disk.collect();
        let mut held = self.cache.at_hand();
        held.retain(|stamp, _| on_disk.contains_key(stamp));
        for (stamp, path) in on_disk {
            if held.contains_key(&stamp) {
                continue;
            }
            held.insert(stamp, None);
            let files = self.clone();
            READING_AHEAD.spawn(work, move |_| {
                let bytes = files.read_disk(&path);
                if let Some(held) = files.cache.at_hand().get_mut(&stamp) {
                    *held = bytes;
                }
            });
        }
    }

    /// The JSON of the file at `path`, for one that reads a file once in every version of it: what is
    /// parsed for it is its own, since a version an edit has replaced is held for as long as the
    /// edit can be taken back, and all that is kept with it.
    pub fn json_read_once(&self, path: &str) -> Option<Arc<serde_json::Value>> {
        match self.entries.get(path) {
            Some(Entry::Edited(edited)) if edited.json.get().is_none() => {
                parse_json(path, &edited.bytes)
            }
            Some(Entry::OnDisk { stamp, .. }) if !self.cache.json.contains_key(stamp) => {
                parse_json(path, &self.read_disk(path)?)
            }
            _ => self.json(path),
        }
    }

    pub fn json_owned(&self, path: &str) -> Option<serde_json::Value> {
        self.json(path).map(|value| (*value).clone())
    }

    pub fn with(&self, changes: &[FileChange]) -> ProjectFiles {
        let mut files = self.clone();
        for change in changes {
            match &change.bytes {
                Some(bytes) => files.restore(change.file.clone(), bytes.clone(), change.same_as),
                None => files.remove(&change.file),
            }
        }
        files
    }

    /// Every file that makes up what is at `path`: a file itself, a bundle's every part, or the
    /// files beside each other of a thing whose path leaves their extension out.
    pub fn files_of(&self, path: &str) -> Vec<String> {
        if self.entries.contains_key(path) {
            return vec![path.to_owned()];
        }
        self.paths_under(&parts_under(path)).cloned().collect()
    }

    /// Whether `file` is one of [`ProjectFiles::files_of`] what is at `path`.
    pub fn is_file_of(&self, path: &str, file: &str) -> bool {
        if self.entries.contains_key(path) {
            return file == path;
        }
        file.starts_with(&parts_under(path)) && self.entries.contains_key(file)
    }

    pub(crate) fn paths_under(&self, prefix: &str) -> impl Iterator<Item = &String> {
        self.entries
            .range::<_, str>((Bound::Included(prefix), Bound::Unbounded))
            .map(|(path, _)| path)
            .take_while(move |path| path.starts_with(prefix))
    }

    /// Every file and kept folder whose bytes may differ from those `before` holds: an edit, or a
    /// file taken from disk. It costs what changed, however many files are alike.
    pub fn changed_since(&self, before: &ProjectFiles) -> Vec<String> {
        changed_among(&before.entries, &self.entries)
    }

    /// Whether the file or kept folder at `path` differs from what is on disk.
    pub fn differs_from_disk(&self, path: &str) -> bool {
        match (self.entries.get(path), self.disk.get(path)) {
            (None, None) | (Some(Entry::Folder), Some(OnDisk::Folder)) => false,
            (Some(Entry::OnDisk { file, .. }), Some(OnDisk::File(disk))) => file != disk,
            (Some(Entry::Edited(edited)), Some(OnDisk::File(_)))
                if self.saved_as.get(path) == Some(&edited.same_as) =>
            {
                false
            }
            (Some(Entry::Edited(edited)), Some(OnDisk::File(_)))
                if edited.bytes.made().is_none() =>
            {
                true
            }
            (Some(Entry::Edited(edited)), Some(OnDisk::File(disk))) => {
                self.disk_file_hash(path, *disk).as_deref() != Some(edited.hash())
            }
            _ => true,
        }
    }

    /// What the editor last saw on disk at `path`.
    pub(crate) fn on_disk(&self, path: &str) -> Option<OnDisk> {
        self.disk.get(path).copied()
    }

    /// Whether what stands on disk at `path` looks otherwise as `now` than the editor last saw it.
    pub(crate) fn looks_otherwise(&self, path: &str, now: Option<OnDisk>) -> bool {
        match (self.disk.get(path), now) {
            (Some(was), Some(now)) => !now.looks_as(was),
            (was, now) => was.is_some() || now.is_some(),
        }
    }

    /// Every path the disk held under `prefix`, as the editor last saw it.
    pub(crate) fn on_disk_under<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a String> {
        self.disk
            .range::<_, str>((Bound::Included(prefix), Bound::Unbounded))
            .map(|(path, _)| path)
            .take_while(move |path| path.starts_with(prefix))
    }

    /// Every path whose entry may differ from disk: what writing goes through.
    pub(crate) fn changed(&self) -> impl Iterator<Item = &String> {
        self.changed.iter()
    }

    /// Takes in that the entry at `path` now stands on disk as `now`, written there: its bytes
    /// are read from disk again, and its JSON is kept as parsed.
    pub(crate) fn saved(&mut self, path: &str, now: Option<OnDisk>) {
        self.changed.remove(path);
        match (self.same_as(path), now) {
            (Some(same_as), Some(OnDisk::File(_))) => {
                self.saved_as.insert(path.to_owned(), same_as)
            }
            _ => self.saved_as.remove(path),
        };
        match now {
            Some(now) => self.disk.insert(path.to_owned(), now),
            None => self.disk.remove(path),
        };
        if let (Some(Entry::Edited(edited)), Some(OnDisk::File(file))) =
            (self.entries.get(path), now)
        {
            let edited = edited.clone();
            if let Some(json) = edited.json.get() {
                let parsed = ParsedJson(edited.bytes.len(), json.clone());
                self.cache.json.insert(edited.stamp, parsed);
            }
            self.cache
                .hashes
                .insert((path.to_owned(), file), edited.hash().to_owned());
            self.entries.insert(
                path.to_owned(),
                Entry::OnDisk {
                    stamp: edited.stamp,
                    file,
                },
            );
        }
    }

    /// Takes in what stands on disk at `path` now in place of the entry there.
    pub(crate) fn take_from_disk(&mut self, path: &str, now: Option<OnDisk>) {
        let entry = now.map(Entry::from_disk);
        self.put(path.to_owned(), entry);
        self.saved_as.remove(path);
        self.saved(path, now);
    }

    /// Takes in what was written at `wrote`'s path: the entry there stands on disk now, unless an
    /// edit has changed it since, which stands over what was written.
    pub(crate) fn written(&mut self, wrote: &Written) {
        if self.stamp_of(&wrote.path) == wrote.stamp {
            self.saved(&wrote.path, wrote.now);
            return;
        }
        self.changed.insert(wrote.path.clone());
        match (wrote.same_as, wrote.now) {
            (Some(same_as), Some(OnDisk::File(_))) => {
                self.saved_as.insert(wrote.path.clone(), same_as)
            }
            _ => self.saved_as.remove(&wrote.path),
        };
        match wrote.now {
            Some(now) => self.disk.insert(wrote.path.clone(), now),
            None => self.disk.remove(&wrote.path),
        };
    }

    /// Takes in that the file at `path` stands on disk as `now`, holding what it held before.
    pub(crate) fn touched_on_disk(&mut self, path: &str, now: DiskFile) {
        if let Some(OnDisk::File(was)) = self.disk.insert(path.to_owned(), OnDisk::File(now))
            && let Some(hash) = self.known_hash(path, was)
        {
            self.cache.hashes.insert((path.to_owned(), now), hash);
        }
        if let Some(Entry::OnDisk { stamp, .. }) = self.entries.get(path) {
            let stamp = *stamp;
            let entry = Entry::OnDisk { stamp, file: now };
            self.entries.insert(path.to_owned(), entry);
        }
    }

    /// The hash of what the file at `path` held when it stood on disk as `file`, where the editor
    /// ever worked it out.
    pub(crate) fn known_hash(&self, path: &str, file: DiskFile) -> Option<String> {
        if let Some(held) = file.anew {
            return Some(held.to_hex().to_string());
        }
        self.cache.hashes.get(&(path.to_owned(), file)).or_else(|| {
            let entry = self.entries.get(path)?;
            let hash = self.judged.as_ref()?.hash(path, entry)?;
            match entry {
                Entry::OnDisk { file: at, .. } if *at == file => Some(hash.hash.clone()),
                _ => None,
            }
        })
    }

    /// The file at `path` as it stands on disk: read from the system's own cache of files, which
    /// holds what is read often without the process keeping a copy.
    fn read_disk(&self, path: &str) -> Option<FileBytes> {
        std::fs::read(self.root.join(path))
            .ok()
            .map(FileBytes::from)
    }

    /// The hash of the file at `path` as it stood on disk as `file`: none where it was never worked
    /// out and the file has changed since.
    fn disk_file_hash(&self, path: &str, file: DiskFile) -> Option<String> {
        self.cache
            .hashes
            .get_or_insert_with(&(path.to_owned(), file), || {
                let at = self.root.join(path);
                let read = std::fs::read(&at).map_err(|_| ())?;
                // Looked at once read, so what another program wrote meanwhile is never taken for
                // what stood there.
                let now = OnDisk::at(&at);
                let same = now.is_some_and(|now| now.looks_as(&OnDisk::File(file)));
                same.then(|| hash(&read)).ok_or(())
            })
            .ok()
    }
}

impl ContentFolder for ProjectFiles {
    fn name(&self) -> String {
        self.root.display().to_string()
    }

    fn paths_version(&self) -> Option<u64> {
        Some(self.paths_revision)
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        entries_in(dir, |from| {
            self.entries
                .range::<_, str>((Bound::Included(from), Bound::Unbounded))
                .find(|(path, _)| !is_folder(path))
                .map(|(path, _)| path.clone())
        })
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.get(file)
            .filter(|_| !is_folder(file))
            .map(|bytes| bytes.to_vec())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("missing {file}")))
    }

    fn rules(&self) -> Arc<RuleLists> {
        let stamp = match self.entries.get(RULES_FILE) {
            Some(Entry::Edited(edited)) => return edited.bytes.rules().clone(),
            Some(Entry::OnDisk { stamp, .. }) => *stamp,
            Some(Entry::Folder) | None => FileStamp::default(),
        };
        let mut held = (self.cache.rules.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some((_, rules)) = held.as_ref().filter(|(of, _)| *of == stamp) {
            return rules.clone();
        }
        let rules = Arc::new(RuleLists::read(self.read(RULES_FILE)));
        *held = Some((stamp, rules.clone()));
        rules
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        let entry = self.entries.get(file)?;
        self.vouched.as_ref()?.hash(file, entry).cloned()
    }

    fn hash_at_hand(&self, file: &str) -> Option<FileHash> {
        let entry = self.entries.get(file)?;
        self.judged.as_ref()?.hash(file, entry).cloned()
    }

    fn changed_since_checked(&self) -> Option<Vec<String>> {
        let vouched = self.vouched.as_ref()?;
        Some(changed_among(&vouched.entries, &self.entries))
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        self.vouched
            .as_ref()
            .and_then(|vouched| vouched.parts.0.get(bundle))
            .is_some_and(|held| held == parts)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        match self.entries.get(file)? {
            Entry::Edited(edited) => Some(FileVersion(edited.hash().to_owned())),
            Entry::Folder => None,
            Entry::OnDisk { file: on_disk, .. } => Some(on_disk.version()),
        }
    }

    fn holds(&self, file: &str) -> bool {
        (self.entries.get(file)).is_some_and(|entry| !matches!(entry, Entry::Folder))
    }
}

/// Every path whose entry differs between `were` and `now`.
fn changed_among(were: &OrdMap<String, Entry>, now: &OrdMap<String, Entry>) -> Vec<String> {
    let changed = were.diff(now).map(|change| match change {
        DiffItem::Add(path, _) | DiffItem::Remove(path, _) => path.clone(),
        DiffItem::Update { new: (path, _), .. } => path.clone(),
    });
    changed.collect()
}

/// Entries alike hold the same bytes; entries unalike may still hold the same.
impl PartialEq for Entry {
    fn eq(&self, other: &Entry) -> bool {
        self.stamp() == other.stamp()
    }
}

impl Entry {
    fn stamp(&self) -> FileStamp {
        match self {
            Entry::OnDisk { stamp, .. } => *stamp,
            Entry::Edited(edited) => edited.stamp,
            Entry::Folder => FileStamp(0),
        }
    }

    fn from_disk(on_disk: OnDisk) -> Entry {
        match on_disk {
            OnDisk::File(file) => Entry::OnDisk {
                stamp: FileStamp(next_revision()),
                file,
            },
            OnDisk::Folder => Entry::Folder,
        }
    }
}

/// What the files read from disk and work out from it, kept within a budget and shared by every
/// copy of the files: a stamp names the same bytes in all of them.
struct DiskCache {
    json: Cache<FileStamp, ParsedJson, ByteWeight>,
    /// The hash of each file read from disk, by its path and how it stood there.
    hashes: Cache<(String, DiskFile), String>,
    /// The files whose JSON is being parsed in the background.
    parsing: Mutex<HashSet<FileStamp>>,
    /// The rules as they were last read from disk, by row.
    rules: Mutex<Option<(FileStamp, Arc<RuleLists>)>>,
    /// The files kept in memory, each none until it is read.
    at_hand: Mutex<HashMap<FileStamp, Option<FileBytes>>>,
}

impl DiskCache {
    fn new() -> DiskCache {
        DiskCache {
            json: Cache::with_options(
                weighed(),
                ByteWeight,
                Default::default(),
                Default::default(),
            ),
            hashes: Cache::new(ENTRIES_CACHED),
            parsing: Mutex::default(),
            rules: Mutex::default(),
            at_hand: Mutex::default(),
        }
    }

    fn at_hand(&self) -> MutexGuard<'_, HashMap<FileStamp, Option<FileBytes>>> {
        self.at_hand.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How much JSON parsed from files read from disk the files keep at most, by the size of its text.
const BYTES_CACHED: u64 = 512 << 20;
static READING_AHEAD: PooledWork =
    PooledWork::awaited("Reading the scenes in sight", WorkStep::Loading);
static PARSING: PooledWork = PooledWork::awaited("Parsing files", WorkStep::Loading);
const ENTRIES_CACHED: usize = 1 << 16;

/// How a cache weighed by bytes holds up to [`BYTES_CACHED`] of them. A cache admits nothing
/// heavier than one shard's share of its weight, so it keeps to few shards, each big enough for a
/// whole scene of a big area.
fn weighed() -> Options {
    OptionsBuilder::new()
        .estimated_items_capacity(ENTRIES_CACHED)
        .weight_capacity(BYTES_CACHED)
        .shards(WEIGHED_SHARDS)
        .build()
        .expect("the options set every capacity")
}

const WEIGHED_SHARDS: usize = 4;

/// A file's JSON, with the size of the text it was parsed from.
#[derive(Clone)]
struct ParsedJson(usize, Option<Arc<serde_json::Value>>);

#[derive(Clone)]
struct ByteWeight;

impl Weighter<FileStamp, ParsedJson> for ByteWeight {
    fn weight(&self, _: &FileStamp, parsed: &ParsedJson) -> u64 {
        parsed.0 as u64 + 1
    }
}

fn parse_json(file: &str, bytes: &[u8]) -> Option<Arc<serde_json::Value>> {
    fields_in(file, bytes).map(Arc::new)
}

/// Which change the files of a project are at, the later the greater: what is made of the files at a
/// step holds every change up to it, one that takes another back among them.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FilesStep(u64);

/// A revision no files or hashes have had before, so no two different states share one.
fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The bundle `file` is a part of, and its path inside the bundle, when it is one.
pub fn bundle_of(file: &str) -> Option<(&str, &str)> {
    static BUNDLES: LazyLock<Vec<&'static str>> = LazyLock::new(|| registry().bundle_tables());
    files::bundle_of(file, &BUNDLES)
}

/// The fields `bytes`, what `file` holds, states as JSON.
pub(crate) fn fields_in(file: &str, bytes: &[u8]) -> Option<serde_json::Value> {
    if file.ends_with(".json") {
        return serde_json::from_slice(bytes).ok();
    }
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|_| holds_fields(file))?;
    serde_json::from_str(&files::fields_text(file, text)).ok()
}

/// Whether `file` is the one a content file's own fields are in.
pub(crate) fn holds_fields(file: &str) -> bool {
    content_holding(file).is_some_and(|thing| files::fields_file(thing) == file)
}

/// The path of the content file that `file` is, or is a part of; `None` for the settings, and for
/// a default file, which is no content of its own.
pub(crate) fn content_holding(file: &str) -> Option<&str> {
    match bundle_of(file) {
        Some((bundle, _)) => Some(bundle),
        None => (file != SETTINGS_FILE
            && file != RULES_FILE
            && json_table(file)
            && registry().default_of(file).is_none())
        .then_some(file),
    }
}

/// Whether `file` is named as a file of a table the game keeps in a JSON file.
fn json_table(file: &str) -> bool {
    static TABLES: LazyLock<Vec<&'static str>> = LazyLock::new(|| registry().table_names());
    file.ends_with(".json") && table_of(file).is_some_and(|table| TABLES.contains(&table))
}

/// The type and path of the content file that `file` is, or is a part of.
pub fn content_of(file: &str) -> Option<(&str, &str)> {
    let path = content_holding(file)?;
    Some((table_of(path)?, path))
}

/// Whether `path`, an entry of the files, is a folder kept as one: a path ending in a slash.
pub fn is_folder(path: &str) -> bool {
    path.ends_with('/')
}

/// What the path of every file begins with that makes up the thing at `path`, which is no file.
fn parts_under(path: &str) -> String {
    match files::shape_of(path) {
        Some(shape) if shape.leaves_extension_out() => format!("{path}."),
        _ => folder_entry(path),
    }
}

/// Every path that what is at may be made up of `file`, as [`ProjectFiles::files_of`] tells it.
pub(super) fn held_by(file: &str) -> impl Iterator<Item = &str> {
    let within = file.match_indices(['.', '/']).map(|(end, _)| &file[..end]);
    within.chain([file])
}

/// The entry that keeps `folder` while nothing is in it.
pub(crate) fn folder_entry(folder: &str) -> String {
    format!("{folder}/")
}

pub fn hash(bytes: &[u8]) -> String {
    FileHash::of(bytes).hash
}

pub fn json_bytes(value: &serde_json::Value) -> FileBytes {
    let mut bytes = serde_json::to_vec_pretty(value).expect("json");
    bytes.push(b'\n');
    FileBytes::from(bytes)
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub file: String,
    pub bytes: Option<FileBytes>,
    /// The entry those bytes are what it held, none where they are new.
    pub same_as: Option<FileStamp>,
}

impl FileChange {
    pub fn new(file: String, bytes: Option<FileBytes>) -> FileChange {
        FileChange {
            file,
            bytes,
            same_as: None,
        }
    }

    /// The change that has `file` hold again what `files` hold there.
    pub(crate) fn back_to(files: &ProjectFiles, file: &str) -> FileChange {
        FileChange {
            file: file.to_owned(),
            bytes: files.get(file),
            same_as: files.same_as(file),
        }
    }
}

impl PartialEq for FileChange {
    fn eq(&self, other: &FileChange) -> bool {
        self.file == other.file
            && match (&self.bytes, &other.bytes) {
                (Some(a), Some(b)) => a[..] == b[..],
                (None, None) => true,
                _ => false,
            }
    }
}

/// Every file under `root` that makes up its content, and every folder there that holds nothing,
/// as its entry, each with how it stands on disk, sorted: listed across threads without reading
/// a file, each file counted to `progress` as it is.
pub(crate) fn list(
    root: &Path,
    progress: &(dyn Fn(usize) + Sync),
) -> io::Result<Vec<(String, OnDisk)>> {
    // On threads of its own: on the pool of whoever lists, the walk waits for a worker other
    // than the one listing, and gives the folder up when the pool has none to spare.
    let walk = jwalk::WalkDir::new(root)
        .parallelism(jwalk::Parallelism::RayonNewPool(par::workers_beside_view()))
        .follow_links(true)
        .skip_hidden(false)
        .process_read_dir(|depth, _, _, children| {
            // The root comes through as the only child of no folder: its own name may be hidden.
            if depth.is_none() {
                return;
            }
            children.retain(|child| {
                child.as_ref().map_or(true, |child| {
                    child
                        .file_name()
                        .to_str()
                        .is_none_or(|name| !is_hidden(name))
                })
            });
        });
    let mut found: Vec<(String, bool)> = Vec::new();
    for entry in walk {
        let entry = entry.map_err(io::Error::other)?;
        if entry.depth() == 0 {
            continue;
        }
        let path = entry.path();
        let file = folder_file(root, &path).expect("a walked file lies under its root");
        found.push((file, entry.file_type().is_dir()));
    }
    found.sort_unstable();
    let listed = AtomicUsize::new(0);
    let mut out: Vec<(String, OnDisk)> = found
        .par_iter()
        .filter_map(|(file, dir)| {
            if *dir {
                let entry = folder_entry(file);
                // Not always the next listed: a name may go on from the folder's with a character
                // that sorts before the one parting a folder from what it holds.
                let inside = found.partition_point(|(other, _)| *other < entry);
                let holds = found
                    .get(inside)
                    .is_some_and(|(first, _)| first.starts_with(&entry));
                return (!holds).then_some(Ok((entry, OnDisk::Folder)));
            }
            let metadata = std::fs::metadata(root.join(file));
            progress(listed.fetch_add(1, Ordering::Relaxed) + 1);
            Some(metadata.map(|metadata| (file.clone(), OnDisk::File(DiskFile::of(&metadata)))))
        })
        .collect::<io::Result<_>>()?;
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub(crate) fn empty_folder(path: &Path) -> io::Result<bool> {
    Ok(std::fs::read_dir(path)?
        .filter_map(Result::ok)
        .all(|entry| entry.file_name().to_str().is_some_and(is_hidden)))
}

/// The folder-relative, slash-separated name of a file under `root`.
pub(crate) fn folder_file(root: &Path, path: &Path) -> Option<String> {
    let parts: Vec<_> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    Some(parts.join("/"))
}
