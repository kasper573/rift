use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use engine::core::content::{
    AnyTable, Content, ContentFile, ContentId, FolderReader, HeldRows, ReadRow, ReadSoFar,
    RowNames, SETTINGS_FILE, Unreadable, WholeRow,
};
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::{self, GameSettings};
use serde_json::Value;

use super::files::ProjectFiles;
use super::scene_files::{self, SceneChange};
use crate::pools::drop_in_background;
use crate::usages::ContentUsages;

/// The project's files read as the types the game reads them as, each read only when asked for and
/// again only once its files change or what it names reads otherwise: everything the editor knows of
/// a file's fields comes from its type, so a field the game no longer has is one the editor can no
/// longer name.
#[derive(Default)]
pub(super) struct TypedFiles {
    at: Mutex<Option<Typed>>,
}

struct Typed {
    /// The files the reader reads.
    files: ProjectFiles,
    /// What reads them, holding none of `held`: whoever keeps it keeps no game of before alive.
    reader: Arc<FolderReader>,
    held: HeldRows,
    /// The rows of scenes changed since what they name was told.
    untold: HashMap<String, UntoldScene>,
    /// The fields of things as they are laid, by path.
    laid: HashMap<String, Option<Arc<Value>>>,
    /// Reads that found no whole row, and what they made of it.
    unfinished: HashMap<(TypeId, String), Read>,
    settings: Option<Read>,
    /// Reads under way in the background, each until it is taken in as read.
    reading: HashMap<(TypeId, String), Reading>,
}

/// A bundle's row as the changes to its scene left it, and what it named before them.
struct UntoldScene {
    row: ReadRow,
    before: Option<Arc<RowNames>>,
    changes: Vec<Arc<SceneChange>>,
}

static READING: WorkKind = WorkKind::new("Reading files", WorkStep::Loading);

/// A row being read, there once it was.
type Reading = Arc<OnceLock<Result<WholeRow, Unreadable>>>;

type Read = Result<Arc<dyn Any + Send + Sync>, Arc<Unreadable>>;

impl TypedFiles {
    pub(super) fn reader(&self, files: &ProjectFiles) -> Arc<FolderReader> {
        self.with(files, |typed| typed.reader.clone())
    }

    /// What reads `files`, taking what they hold still from the rows read of them already.
    pub(super) fn holding_reader(&self, files: &ProjectFiles) -> FolderReader {
        self.with(files, |typed| typed.reader.holding(typed.held.clone()))
    }

    pub(super) fn read<Row: ContentFile>(
        &self,
        files: &ProjectFiles,
        path: &str,
    ) -> Result<Arc<Row>, Arc<Unreadable>> {
        let read = self.with(files, |typed| {
            if let Some(read) = typed.read_already::<Row>(path) {
                return read;
            }
            let read = typed.reader.holding(typed.held.clone());
            typed.take_in::<Row>(path, read.read_named::<Row>(path))
        });
        read.map(|row| row.downcast::<Row>().expect("read as its own type"))
    }

    /// The file at `path`, which lacks a value, without the least in it that holds what lacks.
    pub(super) fn read_so_far<Row: ContentFile>(
        &self,
        files: &ProjectFiles,
        path: &str,
    ) -> Option<Arc<ReadSoFar<Row>>> {
        let read = self.with(files, |typed| {
            let key = (TypeId::of::<ReadSoFar<Row>>(), path.to_owned());
            let reader = &typed.reader;
            let read = typed.unfinished.entry(key).or_insert_with(|| {
                let read = reader.read_so_far::<Row>(path).ok_or_else(Vec::new);
                kept_read(read)
            });
            read.clone()
        });
        let row = read.ok()?.downcast::<ReadSoFar<Row>>();
        Some(row.expect("read as its own type"))
    }

    /// The file at `path` as the game reads it once it has been read: the first ask reads it in
    /// the background, so a large file never holds up a frame, and the asks after it find it read.
    pub(super) fn read_soon<Row: ContentFile>(
        &self,
        work: &Work,
        files: &ProjectFiles,
        path: &str,
    ) -> Option<Result<Arc<Row>, Arc<Unreadable>>> {
        let read = self.with(files, |typed| {
            if let Some(read) = typed.read_already::<Row>(path) {
                return Some(read);
            }
            let key = (TypeId::of::<Row>(), path.to_owned());
            if let Some(reading) = typed.reading.get(&key) {
                let read = reading.get()?.clone();
                typed.reading.remove(&key);
                return Some(typed.take_in::<Row>(path, read));
            }
            let slot = Arc::new(OnceLock::new());
            let reader = typed.reader.holding(typed.held.clone());
            let (path, filled) = (path.to_owned(), slot.clone());
            let reading = work.spawn(&READING, async move {
                let _ = filled.set(reader.read_named::<Row>(&path));
            });
            reading.detach();
            typed.reading.insert(key, slot);
            None
        })?;
        Some(read.map(|row| row.downcast::<Row>().expect("read as its own type")))
    }

    pub(super) fn settings(
        &self,
        files: &ProjectFiles,
    ) -> Result<Arc<GameSettings>, Arc<Unreadable>> {
        let read = self.with(files, |typed| {
            let reader = &typed.reader;
            let read = (typed.settings)
                .get_or_insert_with(|| kept_read(reader.settings::<GameSettings>()));
            read.clone()
        });
        read.map(|read| read.downcast().expect("read as the settings"))
    }

    /// The fields of the content file at `path`, or of the settings, laid over what is under them,
    /// where they lay.
    pub(super) fn laid_json(&self, files: &ProjectFiles, path: &str) -> Option<Arc<Value>> {
        self.with(files, |typed| {
            if let Some(laid) = typed.laid.get(path) {
                return laid.clone();
            }
            let laid = typed.reader.laid_json(path).map(Arc::new);
            typed.laid.insert(path.to_owned(), laid.clone());
            laid
        })
    }

    /// Takes `content`, which holds the game of the files `of` whole, as what the reads of `files`
    /// are taken from where those stand as they did.
    pub(super) fn loaded(&self, files: &ProjectFiles, of: &ProjectFiles, content: Content) {
        let replaced = self.with(files, |typed| {
            let changed = files.changed_since(of);
            let held = typed.held.over(&typed.reader, content, &changed);
            std::mem::replace(&mut typed.held, held)
        });
        drop_in_background(replaced);
    }

    /// Has the reads of `files` that were made of `scenes` be those the content in hand holds, where
    /// it holds them: what a view reads of its scene is then what its picture is of.
    pub(super) fn pictured<'s>(&self, files: &ProjectFiles, scenes: impl Iterator<Item = &'s str>) {
        let replaced = self.with(files, |typed| {
            let scenes: Vec<&str> = scenes.collect();
            let held = typed.held.as_loaded(&typed.reader, &scenes);
            let untold = scenes.iter().filter_map(|scene| {
                let loaded = held.read(&typed.reader, scene)?;
                let untold = typed.untold.remove(&loaded.read.path)?;
                Some(untold)
            });
            let untold: Vec<UntoldScene> = untold.collect();
            (std::mem::replace(&mut typed.held, held), untold)
        });
        drop_in_background(replaced);
    }

    /// Keeps `rows`, each as `files` hold its files, as the reads of those.
    pub(super) fn keep(&self, files: &ProjectFiles, rows: impl IntoIterator<Item = WholeRow>) {
        self.with(files, |typed| {
            let rows: Vec<WholeRow> = rows.into_iter().collect();
            for row in &rows {
                typed.untold.remove(&row.read.path);
            }
            typed.held = typed.held.with(&typed.reader, rows);
        })
    }

    /// Keeps the row each of `changes`, done to a scene, left its bundle as, as `files` hold it.
    pub(super) fn keep_scenes(&self, files: &ProjectFiles, changes: &[Arc<SceneChange>]) {
        self.with(files, |typed| {
            for change in changes {
                let bundle = &change.bundle;
                if typed.held.read(&typed.reader, bundle).is_some() {
                    continue;
                }
                let row = scene_files::scene_read(change);
                if let Some(scene) = typed.untold.get_mut(bundle) {
                    scene.row = row;
                    scene.changes.push(change.clone());
                    continue;
                }
                let scene = UntoldScene {
                    row,
                    before: typed.held.names(&typed.reader, bundle),
                    changes: vec![change.clone()],
                };
                typed.untold.insert(bundle.clone(), scene);
            }
        })
    }

    /// Has what each scene changed since names told by `named`, what names what in `files`.
    pub(super) fn tell_scenes(&self, files: &ProjectFiles, named: impl Fn() -> Arc<ContentUsages>) {
        let untold = self.with(files, |typed| {
            let told = |(_, scene): (&String, &UntoldScene)| scene.before.is_some();
            typed.untold.iter().any(told)
        });
        if !untold {
            return;
        }
        let named = named();
        self.with(files, |typed| {
            let told = typed.untold.values().filter_map(|scene| {
                let mut names = scene.before.clone()?;
                for change in &scene.changes {
                    names = Arc::new(scene_files::scene_names(&names, change, &named)?);
                }
                let read = scene.row.clone();
                Some(WholeRow { read, names })
            });
            let told: Vec<WholeRow> = told.collect();
            for row in &told {
                typed.untold.remove(&row.read.path);
            }
            typed.held = typed.held.with(&typed.reader, told);
        })
    }

    /// The rows of those of `things`, content files by their paths, that were read already as
    /// `files` hold them, and are known by what they name.
    pub(super) fn held(&self, files: &ProjectFiles, things: &BTreeSet<String>) -> Vec<WholeRow> {
        self.with(files, |typed| {
            let told = things
                .iter()
                .filter(|path| !typed.untold.contains_key(*path));
            let held = told.filter_map(|path| typed.held.read(&typed.reader, path));
            held.collect()
        })
    }

    /// Has `reader`, which reads `files` on from what [`TypedFiles::holding_reader`] gave, read them
    /// from now on.
    pub(super) fn read_by(&self, files: &ProjectFiles, reader: Arc<FolderReader>) {
        self.with_reader(files, Some(reader), |_| ());
    }

    fn with<R>(&self, files: &ProjectFiles, f: impl FnOnce(&mut Typed) -> R) -> R {
        self.with_reader(files, None, f)
    }

    fn with_reader<R>(
        &self,
        files: &ProjectFiles,
        reader: Option<Arc<FolderReader>>,
        f: impl FnOnce(&mut Typed) -> R,
    ) -> R {
        let mut at = self
            .at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let typed = match at.take() {
            Some(typed) if typed.files.revision() == files.revision() => at.insert(typed),
            Some(last) => at.insert(last.following(files, reader)),
            None => {
                let new = || FolderReader::new(systems::registry(), Arc::new(files.clone()));
                at.insert(Typed {
                    files: files.clone(),
                    reader: reader.unwrap_or_else(|| Arc::new(new())),
                    held: HeldRows::default(),
                    untold: HashMap::new(),
                    laid: HashMap::new(),
                    unfinished: HashMap::new(),
                    settings: None,
                    reading: HashMap::new(),
                })
            }
        };
        f(typed)
    }
}

impl Typed {
    /// These for `files`, read by `reader` where that is given.
    fn following(mut self, files: &ProjectFiles, reader: Option<Arc<FolderReader>>) -> Typed {
        let changed = files.changed_since(&self.files);
        let reader = reader.unwrap_or_else(|| {
            let last = self.reader.holding(self.held.clone());
            Arc::new(super::read_on((&last, &self.files), files))
        });
        let things: HashSet<String> = (changed.iter())
            .flat_map(|file| [&self.reader, &reader].map(|reader| reader.read_from(file)))
            .flatten()
            .collect();
        // What came or went, or is called otherwise, may be what a read without a row waits for.
        let reads_alike = !(changed.iter())
            .any(|file| files.contains(file) != self.files.contains(file))
            && reader.calls_alike(self.reader.scope(), &changed);
        let stands = |path: &str| reads_alike && !things.contains(path);
        self.untold.retain(|path, _| stands(path));
        let laid = self.laid.extract_if(|path, _| things.contains(path));
        let laid: Vec<_> = laid.collect();
        let unfinished = self.unfinished.extract_if(|(_, path), _| !stands(path));
        let unfinished: Vec<_> = unfinished.collect();
        let settings = self.settings.take();
        let (settings, stale) = if stands(SETTINGS_FILE) {
            (settings, None)
        } else {
            (None, settings)
        };
        let held = reader.held().clone();
        let last = std::mem::take(&mut self.held);
        drop_in_background((last, laid, unfinished, stale));
        Typed {
            files: files.clone(),
            reader: Arc::new(reader.holding(HeldRows::default())),
            held,
            settings,
            reading: HashMap::new(),
            ..self
        }
    }

    /// The content at `path` where it was read already.
    fn read_already<Row: ContentFile>(&mut self, path: &str) -> Option<Read> {
        let row_type = TypeId::of::<Row>();
        let scene = self.untold.get(path);
        if let Some(scene) = scene.filter(|scene| scene.row.row_type == row_type) {
            return Some(Ok(scene.row.row.clone()));
        }
        if let Some(whole) = self.held.at_hand::<Row>(&self.reader, path) {
            return Some(Ok(whole.read.row));
        }
        let unread = self.unfinished.get(&(row_type, path.to_owned()));
        unread.cloned()
    }

    fn take_in<Row: ContentFile>(
        &mut self,
        path: &str,
        read: Result<WholeRow, Unreadable>,
    ) -> Read {
        match read {
            Ok(whole) => {
                let row = whole.read.row.clone();
                self.held = self.held.with(&self.reader, [whole]);
                Ok(row)
            }
            Err(errors) => {
                let read: Read = Err(Arc::new(errors));
                let key = (TypeId::of::<Row>(), path.to_owned());
                self.unfinished.insert(key, read.clone());
                read
            }
        }
    }
}

/// Where the ids a value holds lead, by the paths of the scope they were read in: the files as they
/// stand now for what the editor reads of them, the content loaded last for what it built. An id
/// means a file only among the paths it was read against.
pub trait IdPaths {
    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str>;
}

impl IdPaths for FolderReader {
    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        FolderReader::path_of(self, id)
    }
}

impl<Ids: IdPaths> IdPaths for Arc<Ids> {
    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        (**self).path_of(id)
    }
}

impl IdPaths for Content {
    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        self.table::<Row>().files().path(id.raw())
    }
}

fn kept_read<T: Any + Send + Sync>(read: Result<T, Unreadable>) -> Read {
    match read {
        Ok(row) => Ok(Arc::new(row)),
        Err(errors) => Err(Arc::new(errors)),
    }
}
