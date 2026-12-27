use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::core::content::id::LeafKind;
use engine::core::content::locate::unescape;
use engine::core::content::media;
use engine::core::content::{
    AssetKind, FolderReader, Reference, ThingRef, references_in, with_references,
};
use engine::systems::registry;
use imbl::OrdMap;
use rayon::prelude::*;
use serde_json::Value;

use crate::project::{FileBytes, FileStamp, ProjectFiles};
use crate::rules;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentUsage {
    pub file: String,
    pub pointer: String,
    pub key: bool,
    /// The table the row it names is of, for one that names a row.
    pub row_of: Option<&'static str>,
    /// For one a text holds among its words, how it is written there.
    pub in_text: Option<ThingRef>,
}

impl ContentUsage {
    /// The path its file names here as `file` holds it now, which differs from the path it was
    /// found naming once the file changed since.
    pub(crate) fn named_in(&self, file: &Value) -> Option<String> {
        if let Some(thing) = &self.in_text {
            let text = file.pointer(&self.pointer)?.as_str()?;
            let mut held = references_in(text).into_iter();
            return held
                .any(|(_, held)| held == *thing)
                .then(|| thing.path.clone());
        }
        let named = self.written_in(file)?;
        Some(match self.row_of {
            Some(table) => rules::path_of(table, &named),
            None => named,
        })
    }

    fn written_in(&self, file: &Value) -> Option<String> {
        if !self.key {
            return file.pointer(&self.pointer)?.as_str().map(str::to_owned);
        }
        let (map, key) = self.pointer.rsplit_once('/')?;
        let key = unescape(key);
        file.pointer(map)?
            .as_object()?
            .contains_key(&key)
            .then_some(key)
    }

    /// Has `file` name what is at the path `to` here, where it names what is at `from`.
    pub(crate) fn point_to(&self, file: &mut Value, (from, to): (&str, &str)) -> Option<()> {
        if self.in_text.is_some() {
            return self.rewrite_in_text(file, |thing| thing.renamed(from, to));
        }
        let to = match rules::row_of(to).filter(|_| self.row_of.is_some()) {
            Some((_, word)) => word,
            None => to,
        };
        if !self.key {
            *file.pointer_mut(&self.pointer)? = Value::String(to.to_owned());
            return Some(());
        }
        let (map, key) = self.pointer.rsplit_once('/')?;
        let key = unescape(key);
        let held = file.pointer_mut(map)?.as_object_mut()?;
        *held = std::mem::take(held)
            .into_iter()
            .map(|(name, value)| (if name == key { to.to_owned() } else { name }, value))
            .collect();
        Some(())
    }

    /// Has the text at the usage's place hold what `to` makes of each reference to what the usage
    /// names.
    pub(crate) fn rewrite_in_text(
        &self,
        file: &mut Value,
        to: impl Fn(&ThingRef) -> Option<String>,
    ) -> Option<()> {
        let path = &self.in_text.as_ref()?.path;
        let text = file.pointer_mut(&self.pointer)?;
        let now = with_references(text.as_str()?, |thing| {
            (thing.path == *path).then(|| to(thing)).flatten()
        });
        *text = Value::String(now);
        Some(())
    }
}

#[derive(Clone, Default)]
pub struct ContentUsages {
    content: Places,
    media: Places,
    by_file: OrdMap<String, Arc<[Reference]>>,
    /// The version of each file its references were read from.
    read_from: OrdMap<String, FileStamp>,
    /// What each file of JSON held as its references were read from it, which the disk may not hold
    /// for long.
    held: OrdMap<String, FileBytes>,
    /// The version of the folder's paths these were read among.
    paths_revision: u64,
    /// What names what, as these usages read it: the same between two built from files that
    /// name the same files and media, however often they name them.
    naming: u64,
}

/// Where each path is named, in the order of the files that do.
type Places = OrdMap<String, Arc<Vec<ContentUsage>>>;

/// A path something names, and whether it is one of media.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Named {
    media: bool,
    path: String,
}

impl Named {
    /// What `reference` names, by what it goes by among the usages.
    fn by(reference: &Reference) -> Named {
        // A word may be a row of several tables, so a row goes by its place among them.
        let path = match row_of(reference) {
            Some(table) => rules::path_of(table, &reference.value),
            None => reference.value.clone(),
        };
        Named {
            media: matches!(reference.kind, LeafKind::Asset | LeafKind::Folder),
            path,
        }
    }
}

static NAMINGS: AtomicU64 = AtomicU64::new(0);

struct ReadFile {
    file: String,
    stamp: FileStamp,
    /// What a file of JSON held; none for a model, as only JSON is put back from here, and all the
    /// models of a game together are large.
    held: Option<FileBytes>,
    references: Arc<[Reference]>,
}

impl ReadFile {
    /// What the file at `path` names, read of `bytes`, all it holds as the version `stamp`.
    fn of(
        reader: &FolderReader,
        path: &str,
        (stamp, bytes): (FileStamp, FileBytes),
    ) -> Option<ReadFile> {
        let (references, held): (Arc<[Reference]>, _) = if is_model(path) {
            (pictures_of(path, &bytes).into(), None)
        } else {
            let text = std::str::from_utf8(&bytes).ok()?;
            let read = registry().references(reader, path, text).into();
            (read, Some(bytes))
        };
        Some(ReadFile {
            file: path.to_owned(),
            stamp,
            held,
            references,
        })
    }
}

impl ContentUsages {
    /// Where `files` name content and media, read anew only from the files `last` didn't read as
    /// they stand.
    pub fn build(
        reader: &FolderReader,
        files: &ProjectFiles,
        last: Option<&ContentUsages>,
    ) -> ContentUsages {
        let naming: Vec<&String> = files.paths().filter(|path| names_any(path)).collect();
        let parsed: Vec<ReadFile> = naming
            .par_iter()
            .filter_map(|path| {
                let stamp = files.stamp_of(path)?;
                let unchanged = last.filter(|last| last.read_from.get(*path) == Some(&stamp));
                let held = unchanged.and_then(|last| last.held.get(*path)).cloned();
                match unchanged.and_then(|last| last.by_file.get(*path)) {
                    Some(references) => Some(ReadFile {
                        file: (*path).clone(),
                        stamp,
                        held,
                        references: references.clone(),
                    }),
                    None => {
                        let bytes = held.or_else(|| files.get(path))?;
                        ReadFile::of(reader, path, (stamp, bytes))
                    }
                }
            })
            .collect();
        let alike = |last: &&ContentUsages| {
            last.by_file.len() == parsed.len() && parsed.iter().all(|read| last.names_alike(read))
        };
        let naming = last.filter(alike).map(|last| last.naming);
        let mut usages = ContentUsages {
            paths_revision: files.paths_revision(),
            naming: naming.unwrap_or_else(new_naming),
            ..ContentUsages::default()
        };
        for read in parsed {
            let file = read.file.clone();
            usages.put(&file, Some(read));
        }
        usages
    }

    /// These usages with what `files` hold at `changed` read in place of what stood there: none
    /// where that names all it did where it did. What `told` tells a file names isn't read from it: an
    /// area's scene is yet to be written until something asks for its bytes.
    pub fn following(
        &self,
        reader: &FolderReader,
        files: &ProjectFiles,
        changed: &[String],
        told: impl Fn(&str) -> Option<Arc<[Reference]>>,
    ) -> Option<ContentUsages> {
        let read = |file: &str| {
            let stamp = files.stamp_of(file)?;
            match told(file) {
                Some(references) => Some(ReadFile {
                    file: file.to_owned(),
                    stamp,
                    held: None,
                    references,
                }),
                None => ReadFile::of(reader, file, (stamp, files.get(file)?)),
            }
        };
        let changed = changed.iter().filter(|file| names_any(file));
        let read = changed.map(|file| (file, read(file)));
        let differs = |(file, read): &(&String, Option<ReadFile>)| {
            let names = read.as_ref().map_or(&[][..], |read| &*read.references);
            self.of_file(file) != names
        };
        let read: Vec<(&String, Option<ReadFile>)> = read.filter(differs).collect();
        if read.is_empty() {
            return None;
        }
        let mut usages = ContentUsages {
            paths_revision: files.paths_revision(),
            ..self.clone()
        };
        for (file, read) in read {
            if !read.as_ref().is_some_and(|read| self.names_alike(read)) {
                usages.naming = new_naming();
            }
            usages.put(file, read);
        }
        Some(usages)
    }

    /// These usages with what `other` read of each of `files` in place of what these did.
    pub(crate) fn with_those_of(
        &self,
        files: &BTreeSet<String>,
        other: &ContentUsages,
    ) -> ContentUsages {
        let mut usages = self.clone();
        for file in files {
            let read = other.by_file.get(file).zip(other.read_from.get(file));
            let read = read.map(|(references, stamp)| ReadFile {
                file: file.clone(),
                stamp: *stamp,
                held: other.held.get(file).cloned(),
                references: references.clone(),
            });
            usages.put(file, read);
        }
        usages
    }

    /// Whether `read` names what its file did when these were read.
    fn names_alike(&self, read: &ReadFile) -> bool {
        let before = self.by_file.get(&read.file);
        before.is_some_and(|before| named(before) == named(&read.references))
    }

    /// Holds `read` as what `file` names in place of what it named before, or that it names
    /// nothing.
    fn put(&mut self, file: &str, read: Option<ReadFile>) {
        self.read_from.remove(file);
        self.held.remove(file);
        let mut named: BTreeMap<Named, Vec<ContentUsage>> = BTreeMap::new();
        let before = self.by_file.remove(file);
        for reference in before.iter().flat_map(|references| references.iter()) {
            named.entry(Named::by(reference)).or_default();
        }
        if let Some(read) = read {
            for reference in read.references.iter() {
                let usage = ContentUsage {
                    file: file.to_owned(),
                    pointer: reference.pointer.clone(),
                    key: reference.key,
                    row_of: row_of(reference),
                    in_text: reference.in_text.clone(),
                };
                named.entry(Named::by(reference)).or_default().push(usage);
            }
            if let Some(held) = read.held {
                self.held.insert(file.to_owned(), held);
            }
            self.read_from.insert(file.to_owned(), read.stamp);
            self.by_file.insert(file.to_owned(), read.references);
        }
        for (Named { media, path }, usages) in named {
            let named = if media {
                &mut self.media
            } else {
                &mut self.content
            };
            let places = named.entry(path.clone()).or_default();
            let from = places.partition_point(|place| *place.file < *file);
            let to = places.partition_point(|place| *place.file <= *file);
            if places[from..to] == usages[..] {
                continue;
            }
            let places = Arc::make_mut(places);
            places.splice(from..to, usages);
            if places.is_empty() {
                named.remove(&path);
            }
        }
    }

    /// What `file`, one of JSON, held when these usages were read.
    pub(crate) fn held_in(&self, file: &str) -> Option<&FileBytes> {
        self.held.get(file)
    }

    /// Whether these usages name the same files and media from the same files as `other`, in a
    /// folder of the same paths.
    pub fn name_as(&self, other: &ContentUsages) -> bool {
        self.naming == other.naming && self.paths_revision == other.paths_revision
    }

    /// What `file` names, in the order it does.
    pub(crate) fn of_file(&self, file: &str) -> &[Reference] {
        self.by_file
            .get(file)
            .map_or(&[], |references| &**references)
    }

    /// Every content file named anywhere, by its path, with where it is named.
    pub fn content(&self) -> impl Iterator<Item = (&str, &[ContentUsage])> {
        self.content
            .iter()
            .map(|(path, usages)| (path.as_str(), usages.as_slice()))
    }

    /// Every media path named anywhere, a file's or a folder's, with where it is named.
    pub fn media(&self) -> impl Iterator<Item = (&str, &[ContentUsage])> {
        self.media
            .iter()
            .map(|(path, usages)| (path.as_str(), usages.as_slice()))
    }

    pub(crate) fn of_content(&self, path: &str) -> &[ContentUsage] {
        self.content
            .get(path)
            .map_or(&[], |places| places.as_slice())
    }

    pub(crate) fn of_media(&self, path: &str) -> &[ContentUsage] {
        self.media.get(path).map_or(&[], |places| places.as_slice())
    }

    /// Every place that names the thing or the file at `path` from outside it, of `files`.
    pub(crate) fn outside_of<'u, 'p>(
        &'u self,
        path: &'p str,
        files: &'p ProjectFiles,
    ) -> impl Iterator<Item = &'u ContentUsage> {
        let named = self.of_content(path).iter().chain(self.of_media(path));
        named.filter(move |usage| !files.is_file_of(path, &usage.file))
    }
}

/// Puts what lies deepest first, for each to be named otherwise in turn: a key renamed moves all it
/// holds.
pub(crate) fn deepest_first(usages: &mut [&ContentUsage]) {
    usages.sort_by_key(|usage| Reverse(usage.pointer.matches('/').count()));
}

fn new_naming() -> u64 {
    NAMINGS.fetch_add(1, Ordering::Relaxed) + 1
}

/// Whether the file at `path` may name content or media.
fn names_any(path: &str) -> bool {
    registry().names_content(path) || is_model(path)
}

/// The table the row `reference` names is of, where it names one.
fn row_of(reference: &Reference) -> Option<&'static str> {
    match reference.kind {
        LeafKind::Row(table) if rules::lists(table) => Some(table),
        _ => None,
    }
}

/// Whether the file at `path` is a model, which names its pictures inside it.
pub(crate) fn is_model(path: &str) -> bool {
    AssetKind::of(path) == Some(AssetKind::Model)
}

fn pictures_of(model: &str, bytes: &[u8]) -> Vec<Reference> {
    let images = media::images_named(model, bytes).into_iter();
    images
        .map(|(index, picture)| Reference {
            kind: LeafKind::Asset,
            value: picture,
            pointer: format!("/images/{index}/uri"),
            key: false,
            in_text: None,
            line: 0,
            column: 0,
        })
        .collect()
}

/// What `references` name: each file or media path, once however often.
fn named(references: &[Reference]) -> BTreeSet<(bool, &str)> {
    references
        .iter()
        .map(|reference| {
            (
                matches!(reference.kind, LeafKind::Asset),
                reference.value.as_str(),
            )
        })
        .collect()
}
