use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::ops::Bound;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::core::content::id::LeafKind;
use engine::core::content::locate::unescape;
use engine::core::content::media;
use engine::core::content::{
    AssetKind, FolderReader, Reference, ThingRef, references_in, with_references,
};
use engine::systems::registry;
use imbl::{OrdMap, OrdSet};
use rayon::prelude::*;
use serde_json::Value;

mod names;

use names::{FileNames, NamedPlace, PlaceInFile};

use crate::project::scene_files::{SceneChange, scene_file};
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
    by_file: OrdMap<String, FileNames>,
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

/// Where each path is named.
type Places = OrdMap<String, NamingFiles>;

/// Where each file that names a path does.
type NamingFiles = OrdMap<String, OrdSet<PlaceInFile>>;

/// A path something names, and whether it is one of media.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Named {
    media: bool,
    path: String,
}

impl Named {
    /// What `reference` names, by what it goes by among the usages.
    fn by(reference: &Reference) -> Named {
        Named::of(reference.kind, &reference.value)
    }

    fn of(kind: LeafKind, value: &str) -> Named {
        // A word may be a row of several tables, so a row goes by its place among them.
        let path = match row_among(kind) {
            Some(table) => rules::path_of(table, value),
            None => value.to_owned(),
        };
        Named {
            media: matches!(kind, LeafKind::Asset | LeafKind::Folder),
            path,
        }
    }
}

/// Where a path is named, in the order of the files that do.
#[derive(Clone, Copy)]
pub struct PathUses<'u> {
    usages: &'u ContentUsages,
    files: Option<&'u NamingFiles>,
}

impl<'u> PathUses<'u> {
    pub fn len(self) -> usize {
        self.places_by_file().map(|(_, places)| places.len()).sum()
    }

    pub fn is_empty(self) -> bool {
        self.files.is_none_or(OrdMap::is_empty)
    }

    /// The files that name it, each once.
    pub fn files(self) -> impl Iterator<Item = &'u str> {
        self.places_by_file().map(|(file, _)| file.as_str())
    }

    /// What names it, with the file that holds it, as it was read there. Where in the file that is,
    /// [`PathUses::iter`] tells.
    pub fn references(self) -> impl Iterator<Item = (&'u str, &'u Reference)> {
        self.found()
            .map(|(file, _, _, reference)| (file.as_str(), reference))
    }

    pub fn iter(self) -> impl Iterator<Item = ContentUsage> + use<'u> {
        self.found()
            .map(|(file, names, part, reference)| ContentUsage {
                file: file.clone(),
                pointer: names.pointer(part, reference),
                key: reference.key,
                row_of: row_of(reference),
                in_text: reference.in_text.clone(),
            })
    }

    fn found(
        self,
    ) -> impl Iterator<Item = (&'u String, &'u FileNames, usize, &'u Reference)> + use<'u> {
        self.places_by_file().flat_map(move |(file, places)| {
            let names = self.usages.by_file.get(file).into_iter();
            names.flat_map(move |names| {
                places.iter().filter_map(move |place| {
                    let (part, reference) = names.at(place)?;
                    Some((file, names, part, reference))
                })
            })
        })
    }

    fn places_by_file(self) -> impl Iterator<Item = (&'u String, &'u OrdSet<PlaceInFile>)> {
        self.files.into_iter().flatten()
    }
}

static NAMINGS: AtomicU64 = AtomicU64::new(0);

struct ReadFile {
    stamp: FileStamp,
    /// What a file of JSON held; none for a model, as only JSON is put back from here, and all the
    /// models of a game together are large.
    held: Option<FileBytes>,
    names: FileNames,
}

impl ReadFile {
    /// What the file at `path` names, read of `bytes`, all it holds as the version `stamp`.
    fn of(
        reader: &FolderReader,
        path: &str,
        (stamp, bytes): (FileStamp, FileBytes),
    ) -> Option<ReadFile> {
        let (references, held) = if is_model(path) {
            (pictures_of(path, &bytes), None)
        } else {
            let text = std::str::from_utf8(&bytes).ok()?;
            (registry().references(reader, path, text), Some(bytes))
        };
        Some(ReadFile {
            stamp,
            held,
            names: FileNames::of(path, references),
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
        let nothing = ContentUsages::default();
        let last = last.unwrap_or(&nothing);
        let naming: Vec<&String> = files.paths().filter(|path| names_any(path)).collect();
        let read = naming.into_par_iter().filter_map(|file| {
            let stamp = files.stamp_of(file)?;
            if last.read_from.get(file) == Some(&stamp) {
                return None;
            }
            let read = ReadFile::of(reader, file, (stamp, files.get(file)?));
            Some((file, read))
        });
        let mut read: Vec<(&String, Option<ReadFile>)> = read.collect();
        let gone = last.read_from.keys();
        let gone = gone.filter(|file| files.stamp_of(file).is_none());
        read.extend(gone.map(|file| (file, None)));
        last.with(files, read)
    }

    /// These usages with what `files` hold at `changed` read in place of what stood there: none
    /// where that names all it did where it did.
    pub fn following<'f>(
        &self,
        reader: &FolderReader,
        files: &ProjectFiles,
        changed: impl Iterator<Item = &'f String>,
    ) -> Option<ContentUsages> {
        let read = |file: &str| {
            let stamp = files.stamp_of(file)?;
            ReadFile::of(reader, file, (stamp, files.get(file)?))
        };
        let changed = changed.filter(|file| names_any(file));
        let read = changed.map(|file| (file, read(file)));
        let differs = |(file, read): &(&String, Option<ReadFile>)| {
            let was = self
                .by_file
                .get(*file)
                .into_iter()
                .flat_map(FileNames::iter);
            let is = read.iter().flat_map(|read| read.names.iter());
            !was.eq(is)
        };
        let read: Vec<(&String, Option<ReadFile>)> = read.filter(differs).collect();
        if read.is_empty() {
            return None;
        }
        Some(self.with(files, read))
    }

    /// These usages, now of `files`, with each file as it is `read` in place of what it was read to.
    fn with(&self, files: &ProjectFiles, read: Vec<(&String, Option<ReadFile>)>) -> ContentUsages {
        let mut usages = ContentUsages {
            paths_revision: files.paths_revision(),
            ..self.clone()
        };
        for (file, read) in read {
            usages.put(file, read);
        }
        usages
    }

    /// These usages once `change` was done to its scene, which left its file as the version `stamp`,
    /// read among the files of `reader`: none where these don't hold the scene as it was before that.
    /// The lines are those of the scene as it was last written.
    pub(crate) fn after_scene(
        &self,
        reader: &FolderReader,
        change: &SceneChange,
        stamp: Option<FileStamp>,
    ) -> Option<ContentUsages> {
        let file = scene_file(&change.bundle);
        let mut names = match self.by_file.get(&file) {
            Some(names) => names.clone(),
            None => FileNames::of(&file, Vec::new()),
        };
        let (went, came) = names.change(reader, change)?;
        let mut usages = self.clone();
        usages.replace_places(&file, went, came);
        usages.held.remove(&file);
        match stamp {
            Some(stamp) => usages.read_from.insert(file.clone(), stamp),
            None => usages.read_from.remove(&file),
        };
        usages.by_file.insert(file, names);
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
            let read = read.map(|(names, stamp)| ReadFile {
                stamp: *stamp,
                held: other.held.get(file).cloned(),
                names: names.clone(),
            });
            usages.put(file, read);
        }
        usages
    }

    /// Holds `read` as what `file` names in place of what it named before, or that it names
    /// nothing.
    fn put(&mut self, file: &str, read: Option<ReadFile>) {
        self.read_from.remove(file);
        self.held.remove(file);
        let went = self.by_file.remove(file);
        let went = went.iter().flat_map(FileNames::places).collect();
        let came = read.iter().flat_map(|read| read.names.places()).collect();
        self.replace_places(file, went, came);
        if let Some(read) = read {
            if let Some(held) = read.held {
                self.held.insert(file.to_owned(), held);
            }
            self.read_from.insert(file.to_owned(), read.stamp);
            self.by_file.insert(file.to_owned(), read.names);
        }
    }

    /// Has `file` name what it does at the places that `came` in place of those that `went`.
    fn replace_places(&mut self, file: &str, went: Vec<NamedPlace>, came: Vec<NamedPlace>) {
        let went: BTreeSet<NamedPlace> = went.into_iter().collect();
        let came: BTreeSet<NamedPlace> = came.into_iter().collect();
        let mut names_otherwise = false;
        // What came first, so what is named before and after is named all along.
        for (named, place) in came.difference(&went) {
            let files = self.places_mut(named.media).entry(named.path.clone());
            let places = files.or_default().entry(file.to_owned()).or_default();
            names_otherwise |= places.is_empty();
            places.insert(*place);
        }
        for (named, place) in went.difference(&came) {
            let all = self.places_mut(named.media);
            let Some(files) = all.get_mut(&named.path) else {
                continue;
            };
            let Some(places) = files.get_mut(file) else {
                continue;
            };
            places.remove(place);
            if places.is_empty() {
                files.remove(file);
                names_otherwise = true;
            }
            if files.is_empty() {
                all.remove(&named.path);
            }
        }
        if names_otherwise {
            self.naming = new_naming();
        }
    }

    fn places_mut(&mut self, media: bool) -> &mut Places {
        if media {
            &mut self.media
        } else {
            &mut self.content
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

    /// What `file` names, each at its pointer in the file, in the order it does.
    pub(crate) fn of_file(&self, file: &str) -> impl Iterator<Item = (String, &Reference)> {
        let names = self.by_file.get(file).into_iter();
        names.flat_map(FileNames::iter)
    }

    /// Whether `file` names `value`, of `kind`, outright rather than in a text.
    pub(crate) fn names(&self, file: &str, kind: LeafKind, value: &str) -> bool {
        self.in_file(file, &Named::of(kind, value))
            .any(|now| now.kind == kind && now.in_text.is_none())
    }

    /// Whether a text of `file` tells of `thing`.
    pub(crate) fn tells_of(&self, file: &str, thing: &ThingRef) -> bool {
        let named = Named {
            media: false,
            path: thing.path.clone(),
        };
        self.in_file(file, &named)
            .any(|now| now.in_text.as_ref() == Some(thing))
    }

    /// Where `file` names `value`, of `kind`, a pointer in it for each place.
    pub(crate) fn pointers_in(
        &self,
        file: &str,
        kind: LeafKind,
        value: &str,
    ) -> impl Iterator<Item = String> {
        let names = self.by_file.get(file);
        let places = self.places_in(file, &Named::of(kind, value));
        (places.into_iter().flatten()).filter_map(move |place| {
            let (part, reference) = names?.at(place)?;
            let pointer = names?.pointer(part, reference);
            (reference.kind == kind).then_some(pointer)
        })
    }

    /// Every place in `file` that names `named`.
    fn in_file(&self, file: &str, named: &Named) -> impl Iterator<Item = &Reference> {
        let names = self.by_file.get(file);
        let places = self.places_in(file, named);
        (places.into_iter().flatten()).filter_map(move |place| Some(names?.at(place)?.1))
    }

    fn places_in<'u>(&'u self, file: &str, named: &Named) -> Option<&'u OrdSet<PlaceInFile>> {
        let all = if named.media {
            &self.media
        } else {
            &self.content
        };
        all.get(&named.path)?.get(file)
    }

    /// Every content file named anywhere, by its path, with where it is named.
    pub fn content(&self) -> impl Iterator<Item = (&str, PathUses<'_>)> {
        let content = self.content.iter();
        content.map(|(path, files)| (path.as_str(), self.uses(Some(files))))
    }

    /// Every media path named anywhere, a file's or a folder's, with where it is named.
    pub fn media(&self) -> impl Iterator<Item = (&str, PathUses<'_>)> {
        let media = self.media.iter();
        media.map(|(path, files)| (path.as_str(), self.uses(Some(files))))
    }

    /// Every path named anywhere that begins with `prefix`, content's before media's, with where it is
    /// named.
    pub(crate) fn of_all_under<'u>(
        &'u self,
        prefix: &'u str,
    ) -> impl Iterator<Item = (&'u str, PathUses<'u>)> {
        [&self.content, &self.media]
            .into_iter()
            .flat_map(move |places| {
                let from = places.range::<_, str>((Bound::Included(prefix), Bound::Unbounded));
                from.take_while(move |(path, _)| path.starts_with(prefix))
                    .map(|(path, files)| (path.as_str(), self.uses(Some(files))))
            })
    }

    pub(crate) fn of_content(&self, path: &str) -> PathUses<'_> {
        self.uses(self.content.get(path))
    }

    pub(crate) fn of_media(&self, path: &str) -> PathUses<'_> {
        self.uses(self.media.get(path))
    }

    fn uses<'u>(&'u self, files: Option<&'u NamingFiles>) -> PathUses<'u> {
        PathUses {
            usages: self,
            files,
        }
    }

    /// Every place that names the thing or the file at `path` from outside it, of `files`.
    pub(crate) fn outside_of<'u, 'p>(
        &'u self,
        path: &'p str,
        files: &'p ProjectFiles,
    ) -> impl Iterator<Item = ContentUsage> + use<'u, 'p> {
        let named = self
            .of_content(path)
            .iter()
            .chain(self.of_media(path).iter());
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
    row_among(reference.kind)
}

fn row_among(kind: LeafKind) -> Option<&'static str> {
    match kind {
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
