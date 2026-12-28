use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use engine::core::content::files::without_extension;
use engine::core::content::{
    AnyTable, Content, ContentFile, ContentId, ContentScope, FolderReader, RULES_FILE, ReadRow,
    ReadSoFar, RowNames, SETTINGS, SETTINGS_FILE, Unreadable, WholeRow, default_file, fields_file,
    table_of,
};
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::{self, GameSettings};
use serde_json::Value;

use super::files::{FileStamp, ProjectFiles, content_holding};
use crate::pools::drop_in_background;

/// The project's files read as the types the game reads them as, each read only when asked for and
/// again only once its files change or the folder's paths do: everything the editor knows of a
/// file's fields comes from its type, so a field the game no longer has is one the editor can no
/// longer name.
#[derive(Default)]
pub(super) struct TypedFiles {
    at: Mutex<Option<Typed>>,
}

struct Typed {
    /// The files the reader reads.
    files: ProjectFiles,
    reader: Arc<FolderReader>,
    read: HashMap<(TypeId, String), Kept>,
    /// Reads under way in the background, each until it is taken in as read.
    reading: HashMap<(TypeId, String), Arc<OnceLock<Read>>>,
    loaded: Option<LoadedRows>,
}

/// The content in hand, and the files it holds the game of: a file asked for whose files stand as
/// they did then is read from it rather than from the file. Taken whole, it costs nothing however
/// large the game.
struct LoadedRows {
    files: ProjectFiles,
    content: Content,
    /// Whether the ids its rows hold are those the reader reads files with.
    same_ids: bool,
    /// The files that call things otherwise since.
    renaming: HashSet<String>,
}

impl LoadedRows {
    fn read_by(
        (reader, now): (&FolderReader, &ProjectFiles),
        files: ProjectFiles,
        content: Content,
    ) -> LoadedRows {
        let scope = ContentScope::of(&content);
        LoadedRows {
            same_ids: scope.same_ids(reader.scope()),
            renaming: renaming(&scope, reader, now.changed_since(&files)),
            files,
            content,
        }
    }
}

static READING: WorkKind = WorkKind::new("Reading files", WorkStep::Loading);

type Read = Result<Arc<dyn Any + Send + Sync>, Arc<Unreadable>>;

/// A file a read depends on, and its version: none where there was no such file.
type ReadFile = (String, Option<FileStamp>);

/// A read, and the version of every file it was read from.
struct Kept {
    read: Read,
    from: Vec<ReadFile>,
    /// What the row read names, where what read it told.
    names: Option<Arc<RowNames>>,
}

impl Kept {
    fn holds(&self, files: &ProjectFiles) -> bool {
        self.from
            .iter()
            .all(|(file, stamp)| files.stamp_of(file) == *stamp)
    }
}

impl TypedFiles {
    pub(super) fn reader(&self, files: &ProjectFiles) -> Arc<FolderReader> {
        self.with(files, |typed| typed.reader.clone())
    }

    pub(super) fn read<Row: ContentFile>(
        &self,
        files: &ProjectFiles,
        path: &str,
    ) -> Result<Arc<Row>, Arc<Unreadable>> {
        self.read_as(files, path, |reader| reader.read::<Row>(path))
    }

    /// The file at `path`, which lacks a value, without the least in it that holds what lacks.
    pub(super) fn read_so_far<Row: ContentFile>(
        &self,
        files: &ProjectFiles,
        path: &str,
    ) -> Option<Arc<ReadSoFar<Row>>> {
        self.read_as(files, path, |reader| {
            reader.read_so_far::<Row>(path).ok_or_else(Vec::new)
        })
        .ok()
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
            let key = (TypeId::of::<Row>(), path.to_owned());
            if let Some(kept) = typed.read.get(&key) {
                return Some(kept.read.clone());
            }
            if let Some(reading) = typed.reading.get(&key) {
                let read = reading.get()?.clone();
                typed.reading.remove(&key);
                typed.read.insert(
                    key,
                    Kept {
                        read: read.clone(),
                        from: stamps_of(&typed.reader, files, path),
                        names: None,
                    },
                );
                return Some(read);
            }
            if let Some(kept) = typed.read_loaded(files, key.0, path) {
                let read = kept.read.clone();
                typed.read.insert(key, kept);
                return Some(read);
            }
            let slot = Arc::new(OnceLock::new());
            let (reader, path, filled) = (typed.reader.clone(), path.to_owned(), slot.clone());
            let reading = work.spawn(&READING, async move {
                let _ = filled.set(kept_read(reader.read::<Row>(&path)));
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
        self.read_as(files, SETTINGS_FILE, FolderReader::settings::<GameSettings>)
    }

    /// The fields of the content file at `path`, or of the settings, laid over what is under them,
    /// where they lay.
    pub(super) fn laid_json(&self, files: &ProjectFiles, path: &str) -> Option<Arc<Value>> {
        self.read_as(files, path, |reader| {
            reader.laid_json(path).ok_or_else(Vec::new)
        })
        .ok()
    }

    fn read_as<T: Any + Send + Sync>(
        &self,
        files: &ProjectFiles,
        path: &str,
        read: impl FnOnce(&FolderReader) -> Result<T, Unreadable>,
    ) -> Result<Arc<T>, Arc<Unreadable>> {
        self.with(files, |typed| {
            let key = (TypeId::of::<T>(), path.to_owned());
            if !typed.read.contains_key(&key) {
                let kept = typed
                    .read_loaded(files, key.0, path)
                    .unwrap_or_else(|| Kept {
                        read: kept_read(read(&typed.reader)),
                        from: stamps_of(&typed.reader, files, path),
                        names: None,
                    });
                typed.read.insert(key.clone(), kept);
            }
            typed.read[&key]
                .read
                .clone()
                .map(|row| row.downcast::<T>().expect("read as its own type"))
        })
    }

    /// Takes `content`, which holds the game of the files `of` whole, as what the reads of `files`
    /// are taken from where those stand as they did.
    pub(super) fn loaded(&self, files: &ProjectFiles, of: &ProjectFiles, content: Content) {
        let replaced = self.with(files, |typed| {
            let loaded = LoadedRows::read_by((&typed.reader, files), of.clone(), content);
            typed.loaded.replace(loaded)
        });
        drop_in_background(replaced);
    }

    /// Has the reads of `files` that were made of `scenes` be those the content in hand holds, where
    /// it holds them: what a view reads of its scene is then what its picture is of.
    pub(super) fn pictured<'s>(&self, files: &ProjectFiles, scenes: impl Iterator<Item = &'s str>) {
        let replaced = self.with(files, |typed| {
            let reads = scenes.filter_map(|path| {
                let key = (typed.reader.row_type(path)?, path.to_owned());
                let names = typed.read.get(&key)?.names.clone();
                let kept = typed.read_loaded(files, key.0, path)?;
                typed.read.insert(key, Kept { names, ..kept })
            });
            reads.collect::<Vec<_>>()
        });
        drop_in_background(replaced);
    }

    /// Keeps `rows`, each as `files` hold its files, as the reads of those, with what it names
    /// where that is known.
    pub(super) fn keep(
        &self,
        files: &ProjectFiles,
        rows: impl IntoIterator<Item = (ReadRow, Option<Arc<RowNames>>)>,
    ) {
        self.with(files, |typed| {
            for (row, names) in rows {
                let from = stamps_of(&typed.reader, files, &row.path);
                typed.read.entry((row.row_type, row.path)).or_insert(Kept {
                    read: Ok(row.row),
                    from,
                    names,
                });
            }
        })
    }

    /// The rows of those of `things`, content files by their paths, that were read already as
    /// `files` hold them, and are known by what they name.
    pub(super) fn held(&self, files: &ProjectFiles, things: &BTreeSet<String>) -> Vec<WholeRow> {
        self.with(files, |typed| {
            let held = things.iter().filter_map(|path| {
                let row_type = typed.reader.row_type(path)?;
                let kept = typed.read.get(&(row_type, path.clone()))?;
                Some(WholeRow {
                    names: kept.names.clone()?,
                    read: ReadRow {
                        path: path.clone(),
                        row_type,
                        row: kept.read.clone().ok()?,
                    },
                })
            });
            held.collect()
        })
    }

    /// Has `reader`, which reads `files`, read them from now on.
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
            mut last => {
                let (reader, mut read) = match last.as_mut() {
                    Some(last) => {
                        let changed = files.changed_since(&last.files);
                        let reader = reader.unwrap_or_else(|| {
                            Arc::new(super::read_on((&last.reader, &last.files), files))
                        });
                        // What a read makes of a file of media hangs on whether it is there.
                        let media_moved = changed.iter().any(|path| {
                            content_holding(path).is_none()
                                && files.contains(path) != last.files.contains(path)
                        });
                        let same_ids = reader.scope().same_ids(last.reader.scope());
                        let mut read = if same_ids && !media_moved {
                            std::mem::take(&mut last.read)
                        } else {
                            HashMap::new()
                        };
                        // A thing read before parts came or went read none of those it gained.
                        read.retain(|(_, path), _| {
                            !changed.iter().any(|file| {
                                without_extension(file) == Some(path.as_str())
                                    || file
                                        .strip_prefix(path.as_str())
                                        .is_some_and(|rest| rest.starts_with('/'))
                            })
                        });
                        (reader, read)
                    }
                    None => {
                        let folder = Arc::new(files.clone());
                        let reader = reader.unwrap_or_else(|| {
                            Arc::new(FolderReader::new(systems::registry(), folder))
                        });
                        (reader, HashMap::new())
                    }
                };
                let renaming = last.as_ref().map_or_else(HashSet::new, |last| {
                    let changed = files.changed_since(&last.files);
                    renaming(last.reader.scope(), &reader, changed)
                });
                let stale: Vec<Kept> = read
                    .extract_if(|(_, path), kept| {
                        !kept.holds(files) || names_any(&reader, files, path, &renaming)
                    })
                    .map(|(_, kept)| kept)
                    .collect();
                let loaded = last
                    .as_mut()
                    .and_then(|last| last.loaded.take())
                    .map(|loaded| {
                        LoadedRows::read_by((&reader, files), loaded.files, loaded.content)
                    });
                drop_in_background((last, stale));
                at.insert(Typed {
                    files: files.clone(),
                    reader,
                    read,
                    reading: HashMap::new(),
                    loaded,
                })
            }
        };
        f(typed)
    }
}

impl Typed {
    /// The read of the file at `path` as `row_type`, taken from the content loaded last where
    /// it holds one and its files stand as they did then.
    fn read_loaded(&self, files: &ProjectFiles, row_type: TypeId, path: &str) -> Option<Kept> {
        let loaded = self.loaded.as_ref().filter(|loaded| loaded.same_ids)?;
        let row = loaded.content.read_row(row_type, path)?;
        let from = stamps_of(&self.reader, files, path);
        let holds = stamps_of(&self.reader, &loaded.files, path) == from
            && !names_any(&self.reader, files, path, &loaded.renaming);
        holds.then_some(Kept {
            read: Ok(row),
            from,
            names: None,
        })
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

/// `changed`, the files that differ since `was` was the scope of the project's paths, where any of
/// them calls a thing otherwise than it did then: none where every text reads as it read.
fn renaming(was: &ContentScope, reader: &FolderReader, changed: Vec<String>) -> HashSet<String> {
    if changed.is_empty() || reader.calls_alike(was, &changed) {
        return HashSet::new();
    }
    changed.into_iter().collect()
}

/// Whether a text of the content at `path` names a thing one of `files_renaming` says the name of.
fn names_any(
    reader: &FolderReader,
    files: &ProjectFiles,
    path: &str,
    files_renaming: &HashSet<String>,
) -> bool {
    !files_renaming.is_empty()
        && files_read(reader, files, path)
            .into_iter()
            .filter(|file| systems::registry().names_content(file))
            .any(|file| {
                let bytes = files.get(&file);
                let text = bytes
                    .as_ref()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok());
                text.is_some_and(|text| {
                    let named = reader.scope().names_read_from(text);
                    named.iter().any(|file| files_renaming.contains(file))
                })
            })
}

/// The version of every file the content at `path` is read from.
fn stamps_of(reader: &FolderReader, files: &ProjectFiles, path: &str) -> Vec<ReadFile> {
    files_read(reader, files, path)
        .into_iter()
        .map(|file| {
            let stamp = files.stamp_of(&file);
            (file, stamp)
        })
        .collect()
}

/// Every file the content at `path` is read from, those it is laid over among them: the rules, for
/// the word of a row they list.
fn files_read(reader: &FolderReader, files: &ProjectFiles, path: &str) -> Vec<String> {
    let table = match path {
        SETTINGS_FILE => Some(SETTINGS),
        path => table_of(path),
    };
    let base = table
        .and_then(|table| reader.scope().files_named(table))
        .and_then(|names| names.base_of(path));
    let mut from = files.files_of(path);
    from.extend(base.map(fields_file));
    from.extend(table.map(default_file));
    from.extend(table.is_none().then(|| RULES_FILE.to_owned()));
    from
}
