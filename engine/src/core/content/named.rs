//! What each content file names, and through that which of them rest on which.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use imbl::{OrdMap, OrdSet};

use super::built::BuiltOfRows;
use super::files::{FileShape, Listing, fields_file, parent_of, table_of};
use super::id::{ContentScope, Leaf, LeafInText, LeafKind};
use super::layers::Placed;
use super::load::FileKey;
use super::report::LoadError;
use super::table::Content;
use super::text::ThingRef;

/// What a content file's row names, and which file states what of it.
#[derive(Clone, Default)]
pub struct RowNames {
    /// What its fields name.
    own: NamesRead,
    /// What each file its bundle reads as JSON names, by the file's path.
    parts: BTreeMap<String, NamesRead>,
    pub(super) placed: Option<Placed>,
    /// What reading the row told of it without refusing it.
    pub(super) told: Vec<LoadError>,
}

/// What one file names, each once: kept so that what follows an edit of the file shares all the edit
/// left as it was.
#[derive(Clone, Default, PartialEq)]
struct NamesRead {
    /// The media files it names, as far as there are such files.
    media: OrdSet<String>,
    /// The content files it names, as far as there are such files.
    files: OrdSet<FileKey>,
    /// Every thing its texts name, with what players read in its place.
    texts: OrdMap<ThingRef, String>,
    /// Each media file it names that isn't there, and each folder whose files it takes: a file that
    /// comes there is one it names.
    awaited: OrdSet<String>,
    /// The words it reads that mean something only for what the rest of the game says of them, by
    /// their kind.
    words: OrdSet<FileKey>,
}

impl RowNames {
    /// What a row whose fields were read in `scope` names.
    pub(super) fn of(scope: &ContentScope) -> RowNames {
        RowNames {
            own: NamesRead::of(scope),
            ..RowNames::default()
        }
    }

    /// What a row that lacks some value names, `leaves` being what the rest of it was read with.
    pub(super) fn of_incomplete(leaves: &[Leaf]) -> RowNames {
        RowNames {
            own: NamesRead::of_leaves(leaves),
            ..RowNames::default()
        }
    }

    /// What a row the file `list` keeps rests on: the file, whose own names are the row's.
    pub(super) fn kept_in(list: &FileKey) -> RowNames {
        RowNames {
            own: NamesRead {
                files: OrdSet::unit(list.clone()),
                ..NamesRead::default()
            },
            ..RowNames::default()
        }
    }

    /// The file that keeps the row, where rows of `shape` are kept by the files of another type: how
    /// the row reads rests on what all of that names.
    pub(super) fn keeper(&self, shape: FileShape) -> Option<&FileKey> {
        let FileShape::RowOf(lists) = shape else {
            return None;
        };
        self.files().find(|(table, _)| *table == lists)
    }

    /// Takes in what the fields of the row name.
    pub(super) fn take_own(&mut self, own: RowNames) {
        self.own = own.own;
    }

    /// Takes in what `parts`, read with the row's bundle, name.
    pub(super) fn take_parts(&mut self, parts: RowNames) {
        self.parts = parts.parts;
    }

    /// Takes in what `file`, a part of the row's bundle read in `scope`, names.
    pub(super) fn take_part(&mut self, file: String, scope: &ContentScope) {
        self.parts.insert(file, NamesRead::of(scope));
    }

    /// Takes in what `file`, a part of the row's bundle, names as `before` tells, where it does.
    pub(super) fn take_part_of(&mut self, before: &RowNames, file: &str) -> bool {
        let named = before.parts.get(file).cloned();
        named.is_some_and(|named| {
            self.parts.insert(file.to_owned(), named);
            true
        })
    }

    /// These, once `file`, a part of the row's bundle, was edited: what was read in the scope `left`
    /// went and what was read in `put` came. What went is named on where `names` says that the part
    /// still names it outright, or `tells` that a text of it still tells of it.
    pub fn with_part(
        &self,
        file: &str,
        (left, put): (&ContentScope, &ContentScope),
        names: impl Fn(LeafKind, &str) -> bool,
        tells: impl Fn(&ThingRef) -> bool,
    ) -> RowNames {
        let mut edited = self.clone();
        let part = edited.parts.entry(file.to_owned()).or_default();
        let left = NamesRead::of(left);
        for named in left.files {
            if !names(LeafKind::Row(named.0), &named.1) {
                part.files.remove(&named);
            }
        }
        for file in left.media.union(left.awaited) {
            if !names(LeafKind::Asset, &file) && !names(LeafKind::Folder, &file) {
                part.media.remove(&file);
                part.awaited.remove(&file);
            }
        }
        for (thing, _) in left.texts {
            if !tells(&thing) {
                part.texts.remove(&thing);
            }
        }
        part.take_in(NamesRead::of(put));
        edited
    }

    /// The content files it names, as far as there are such files.
    pub(super) fn files(&self) -> impl Iterator<Item = &FileKey> {
        self.read().flat_map(|read| &read.files)
    }

    /// Everything it rests on that a row can tell otherwise: the content files it names, and the words
    /// it reads.
    fn rests_on(&self) -> impl Iterator<Item = &FileKey> {
        self.read()
            .flat_map(|read| read.files.iter().chain(&read.words))
    }

    /// The media files it names, as far as there are such files.
    pub(super) fn media(&self) -> impl Iterator<Item = &String> {
        self.read().flat_map(|read| &read.media)
    }

    /// Every thing its texts name, with what players read in its place.
    pub(super) fn texts(&self) -> impl Iterator<Item = (&ThingRef, &String)> {
        self.read().flat_map(|read| &read.texts)
    }

    /// Each media file it names that isn't there, and each folder whose files it takes.
    fn awaited(&self) -> impl Iterator<Item = &String> {
        self.read().flat_map(|read| &read.awaited)
    }

    fn read(&self) -> impl Iterator<Item = &NamesRead> {
        std::iter::once(&self.own).chain(self.parts.values())
    }

    /// Whether a row that names these reads otherwise in `scope`, one of a folder where the files
    /// at `moved` came or went since.
    pub(super) fn reads_otherwise(&self, scope: &ContentScope, moved: &OrdSet<String>) -> bool {
        self.read().any(|read| read.reads_otherwise(scope, moved))
    }

    /// The files of the thing at `path` that read otherwise among the files of `now` than they did
    /// among those of `was`, where those at `moved` came or went since: a reference no longer names
    /// what it named by the same id, or a text reads as something else.
    pub(super) fn files_otherwise(
        &self,
        path: &str,
        (was, now): (&ContentScope, &ContentScope),
        moved: &OrdSet<String>,
    ) -> BTreeSet<String> {
        let otherwise = |read: &NamesRead| {
            read.files.iter().any(|file| !was.goes_alike(now, file))
                || read.media.iter().any(|file| moved.contains(file))
                || read.reads_otherwise(now, moved)
        };
        let own = otherwise(&self.own).then(|| fields_file(path));
        let parts = self.parts.iter().filter(|(_, read)| otherwise(read));
        let parts = parts.map(|(file, _)| file.clone());
        own.into_iter().chain(parts).collect()
    }

    /// Whether `other` names all that these do, read alike, and nothing more.
    pub(super) fn alike(&self, other: &RowNames) -> bool {
        self.own == other.own && self.parts == other.parts
    }
}

impl NamesRead {
    fn of(scope: &ContentScope) -> NamesRead {
        NamesRead {
            words: scope.words().iter().cloned().collect(),
            ..NamesRead::of_leaves(scope.leaves())
        }
    }

    fn of_leaves(leaves: &[Leaf]) -> NamesRead {
        let mut names = NamesRead::default();
        for leaf in leaves {
            if let Some(LeafInText { thing, read }) = leaf.in_text.clone() {
                names.texts.insert(thing, read);
            }
            let there = leaf.problem.is_none();
            match leaf.kind {
                LeafKind::Row(table) if there && leaf.in_text.is_none() => {
                    names.files.insert((table, leaf.value.clone()));
                }
                LeafKind::Asset if there => {
                    names.media.insert(leaf.value.clone());
                }
                LeafKind::Asset | LeafKind::Folder => {
                    names.awaited.insert(leaf.value.clone());
                }
                LeafKind::Row(_) | LeafKind::Unknown => {}
            }
        }
        names
    }

    fn reads_otherwise(&self, scope: &ContentScope, moved: &OrdSet<String>) -> bool {
        let mut texts = self.texts.iter();
        texts.any(|(thing, read)| scope.read_as(thing) != *read) || self.waits_for(moved)
    }

    /// Whether a file that came to or went from one of the paths `moved` is one these await.
    fn waits_for(&self, moved: &OrdSet<String>) -> bool {
        let waits = |awaited: &String| {
            moved.contains(awaited) || moved.iter().any(|file| parent_of(file) == awaited)
        };
        !moved.is_empty() && self.awaited.iter().any(waits)
    }

    fn take_in(&mut self, read: NamesRead) {
        self.media.extend(read.media);
        self.files.extend(read.files);
        self.texts.extend(read.texts);
        self.awaited.extend(read.awaited);
        self.words.extend(read.words);
    }
}

impl Content {
    /// What the row of the content file at `path` names, as it was read into this.
    pub fn row_names(&self, path: &str) -> Option<Arc<RowNames>> {
        let table = self.table_named(table_of(path)?)?.name();
        let file = (table, path.to_owned());
        self.try_built::<RowsRead>()?.names_of(&file)
    }
}

/// Built into content: the listing and the scope its rows were read in, and what each row names.
pub(super) struct RowsRead {
    pub listing: Arc<Listing>,
    pub scope: ContentScope,
    /// What each row named as a load read it.
    loaded: Arc<NamedByRows>,
    /// What each row read again since names: none for one that is gone.
    since: HashMap<FileKey, Option<Arc<RowNames>>>,
}

impl BuiltOfRows for RowsRead {
    const KEEPS_MORE: bool = true;

    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        let mut pieces = BTreeMap::new();
        for ((_, path), names) in self.rows() {
            let files = names.rests_on().map(|(_, named)| named);
            let named = files.chain(names.media()).chain(names.awaited());
            pieces.extend(named.map(|named| (format!("{path} names {named}"), String::new())));
            pieces.extend(names.texts().map(|(thing, read)| {
                let named = format!("{path} tells of {thing:?}");
                (named, read.clone())
            }));
        }
        pieces
    }
}

/// What each content file names, and what names each file.
struct NamedByRows {
    named: HashMap<FileKey, Arc<RowNames>>,
    naming: OnceLock<Naming>,
}

/// The content files that name each content file or read each word, and that name each media file.
#[derive(Default)]
struct Naming {
    files: HashMap<FileKey, Vec<FileKey>>,
    media: HashMap<String, Vec<FileKey>>,
}

impl RowsRead {
    pub fn loaded(
        listing: Arc<Listing>,
        scope: ContentScope,
        named: HashMap<FileKey, Arc<RowNames>>,
    ) -> RowsRead {
        RowsRead {
            listing,
            scope,
            loaded: Arc::new(NamedByRows {
                named,
                naming: OnceLock::new(),
            }),
            since: HashMap::new(),
        }
    }

    /// These without those of `gone`, among the files of `scope`.
    pub fn without(mut self, gone: &HashSet<FileKey>, scope: ContentScope) -> RowsRead {
        self.since
            .extend(gone.iter().map(|file| (file.clone(), None)));
        RowsRead { scope, ..self }
    }

    /// These with the rows of `named` read again since, in `scope`.
    pub fn followed(
        &self,
        listing: Arc<Listing>,
        scope: ContentScope,
        named: HashMap<FileKey, Arc<RowNames>>,
    ) -> RowsRead {
        let mut since = self.since.clone();
        since.extend(named.into_iter().map(|(file, names)| (file, Some(names))));
        RowsRead {
            listing,
            scope,
            loaded: self.loaded.clone(),
            since,
        }
    }

    /// Every row that reads otherwise in `scope`, one of a folder where the files at `moved` came or
    /// went, than it was read: for what is there, for how a text reads, or for what saves know
    /// something it names by, which a thing goes by where it states nothing of its own.
    pub fn reading_otherwise(
        &self,
        scope: &ContentScope,
        moved: &OrdSet<String>,
    ) -> HashSet<FileKey> {
        let known_otherwise = scope.known_otherwise(&self.scope);
        let named_by = |names: &RowNames| {
            !known_otherwise.is_empty() && names.files().any(|file| known_otherwise.contains(file))
        };
        let rows = self.rows();
        let otherwise =
            rows.filter(|(_, names)| names.reads_otherwise(scope, moved) || named_by(names));
        otherwise.map(|(file, _)| file.clone()).collect()
    }

    /// The content files each row names.
    pub fn names(&self) -> impl Iterator<Item = (&FileKey, &RowNames)> {
        self.rows()
    }

    /// What the row of `file` names.
    pub fn names_of(&self, file: &FileKey) -> Option<Arc<RowNames>> {
        match self.since.get(file) {
            Some(names) => names.clone(),
            None => self.loaded.named.get(file).cloned(),
        }
    }

    /// Those of `files` that no row names but one of those itself, down to the last.
    pub fn unnamed(&self, mut files: HashSet<FileKey>) -> HashSet<FileKey> {
        let since = self.naming_since();
        loop {
            let named: Vec<FileKey> = (files.iter())
                .filter(|file| self.naming(file, &since).any(|by| !files.contains(by)))
                .cloned()
                .collect();
            if named.is_empty() {
                return files;
            }
            files.retain(|file| !named.contains(file));
        }
    }

    /// Every content file that is one of `read`, or names one of them or a media file of `media`,
    /// down to the last, but by way of a row of the table `past`. Of a file of one of the types
    /// `lists` that was read again, which of the rows it keeps differ is told by `read` itself.
    pub fn resting_on(
        &self,
        read: &HashSet<FileKey>,
        media: &HashSet<&str>,
        lists: &HashSet<&str>,
        past: Option<&str>,
    ) -> HashSet<FileKey> {
        let mut found = read.clone();
        for file in media {
            let naming = self.loaded.naming().media.get(*file);
            let naming = naming.into_iter().flatten();
            found.extend(naming.filter(|by| !self.since.contains_key(*by)).cloned());
        }
        for (file, names) in &self.since {
            let mut named = names.iter().flat_map(|names| names.media());
            if named.any(|file| media.contains(file.as_str())) {
                found.insert(file.clone());
            }
        }
        let since = self.naming_since();
        let told_apart = |file: &FileKey| lists.contains(file.0) && read.contains(file);
        let mut next: Vec<FileKey> = found
            .iter()
            .filter(|file| !told_apart(file))
            .cloned()
            .collect();
        let mut reached: HashSet<FileKey> = next.iter().cloned().collect();
        while let Some(file) = next.pop() {
            if past == Some(file.0) {
                continue;
            }
            for by in self.naming(&file, &since) {
                if reached.insert(by.clone()) {
                    next.push(by.clone());
                }
            }
        }
        found.extend(reached);
        found
    }

    /// Every row, and what it names.
    fn rows(&self) -> impl Iterator<Item = (&FileKey, &RowNames)> {
        let loaded = self.loaded.named.iter();
        let loaded = loaded.filter(|(file, _)| !self.since.contains_key(*file));
        let loaded = loaded.map(|(file, names)| (file, &**names));
        let since = self.since.iter();
        loaded.chain(since.filter_map(|(file, names)| Some((file, &**names.as_ref()?))))
    }

    /// The rows read again since that name each content file.
    fn naming_since(&self) -> HashMap<&FileKey, Vec<&FileKey>> {
        let mut naming: HashMap<&FileKey, Vec<&FileKey>> = HashMap::new();
        for (file, names) in &self.since {
            for named in names.iter().flat_map(|names| names.rests_on()) {
                naming.entry(named).or_default().push(file);
            }
        }
        naming
    }

    /// The rows that name `file`, where `since` are those read again that name each.
    fn naming<'r>(
        &'r self,
        file: &FileKey,
        since: &HashMap<&FileKey, Vec<&'r FileKey>>,
    ) -> impl Iterator<Item = &'r FileKey> {
        let loaded = self.loaded.naming().files.get(file);
        let loaded = loaded.into_iter().flatten();
        let loaded = loaded.filter(|by| !self.since.contains_key(*by));
        let since: Vec<&FileKey> = since.get(file).cloned().unwrap_or_default();
        loaded.chain(since)
    }
}

impl NamedByRows {
    fn naming(&self) -> &Naming {
        self.naming.get_or_init(|| {
            let mut naming = Naming::default();
            for (file, names) in &self.named {
                for named in names.rests_on() {
                    let of = naming.files.entry(named.clone()).or_default();
                    of.push(file.clone());
                }
                for named in names.media() {
                    let of = naming.media.entry(named.clone()).or_default();
                    of.push(file.clone());
                }
            }
            naming
        })
    }
}
