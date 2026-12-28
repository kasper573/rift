//! What the loader reads of a content file beside its type's own fields: what saves name it by, and
//! the file it is based on. A file's identity is the path it was made at, which it keeps when
//! it moves, so what a player holds of it stays theirs under its new name. Content itself names a
//! file by where it is.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use imbl::ordmap::DiffItem;
use imbl::{OrdMap, OrdSet};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::files::{RULES_FILE, fields_file};
use super::load::{ContentFolder, ParseError};
use super::mark::SchemaMark;
use super::rule_lists::{RuleRow, RuleRows};

/// What a content file states beside its type's own fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub id: Option<String>,
    /// The path of the file it holds only what differs from.
    pub based_on: Option<String>,
}

/// Which parts of a header the files of a type may state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Heads {
    pub id: bool,
    pub based_on: bool,
}

impl Heads {
    pub fn any(self) -> bool {
        self.id || self.based_on
    }
}

/// The keys of a header, as a file states them.
pub(super) const ID: &str = "id";
pub const BASED_ON: &str = "based_on";

/// The files of one type: the path of each, and its identity. A load gives each file its place among
/// the identities, sorted bytewise, as its id, so no id changes as a file moves and keeps its
/// identity. A type kept as rows of lists has its rows for files: the path of each is its word, and
/// the id a load gives one the rules list is its place in their list. Files that follow others keep
/// the ids those had, and the id of one that is gone tells what it stood for: nothing lists it, and a
/// file made at its path again goes by it. Files that follow others share all that stays with them, so
/// a file that comes or goes costs the same however many there are.
#[derive(Clone, Debug, Default)]
pub struct FileNames {
    by_id: OrdMap<u32, IdFile>,
    /// The id of every file that is there, by its path.
    at: OrdMap<Arc<str>, u32>,
    /// Every file that is there by its identity, with its id.
    known: OrdSet<(Arc<str>, u32)>,
    /// Every identity that more than one file goes by.
    shared: OrdSet<Arc<str>>,
    /// Every file that is gone by the path it was at, with its id.
    gone: OrdSet<(Arc<str>, u32)>,
    /// The id of the row at each place of the list each file keeps.
    rows: OrdMap<String, OrdMap<usize, u32>>,
    /// What each file based on another states it is based on, by its path.
    bases: OrdMap<Arc<str>, Arc<str>>,
    /// Every file based on another after the path of that one.
    kin: OrdSet<(Arc<str>, Arc<str>)>,
    /// Whether they are the rows of one list, in its order.
    in_one_list: bool,
    /// Whether they are the rows of several lists, and some go by the word of one before them.
    hides_rows: bool,
    /// Every path, once something asks for them all.
    paths: OnceLock<Arc<Vec<String>>>,
    /// Every id in the order a load gives them, once something asks for them all.
    turns: OnceLock<Vec<u32>>,
}

/// A file by its path and its identity, whether it is there, and where it is listed as a row.
#[derive(Clone, Debug, PartialEq, Eq)]
struct IdFile {
    /// The one it was at, where it is gone.
    path: Arc<str>,
    identity: Arc<str>,
    stands: bool,
    listed: Option<RowPlace>,
}

impl IdFile {
    fn new(path: &str, identity: Option<&str>) -> IdFile {
        let path: Arc<str> = path.into();
        IdFile {
            identity: identity.map_or_else(|| path.clone(), Arc::from),
            path,
            stands: true,
            listed: None,
        }
    }

    fn gone(&self) -> IdFile {
        IdFile {
            stands: false,
            listed: None,
            ..self.clone()
        }
    }
}

impl From<NamedInList> for IdFile {
    fn from(row: NamedInList) -> IdFile {
        IdFile {
            listed: Some(row.place),
            ..IdFile::new(&row.word, row.id.as_deref())
        }
    }
}

/// Where a row is listed: the file that keeps its list, and its place in that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPlace {
    pub file: String,
    pub index: usize,
}

impl PartialEq for FileNames {
    fn eq(&self, other: &FileNames) -> bool {
        self.in_one_list == other.in_one_list
            && self.by_id.diff(&other.by_id).next().is_none()
            && self.bases.diff(&other.bases).next().is_none()
    }
}

impl Eq for FileNames {}

impl FileNames {
    /// The files at `paths`, each made where it is.
    pub fn of_paths(paths: impl IntoIterator<Item = String>) -> FileNames {
        FileNames::new(paths.into_iter().map(|path| (path, Header::default())))
    }

    /// The files at each path, with the header each states.
    pub fn new(files: impl IntoIterator<Item = (String, Header)>) -> FileNames {
        let mut bases = Vec::new();
        let mut files: Vec<(String, String)> = files
            .into_iter()
            .map(|(path, header)| {
                if let Some(base) = header.based_on {
                    bases.push((path.clone(), base));
                }
                let identity = header.id.unwrap_or_else(|| path.clone());
                (path, identity)
            })
            .collect();
        files.sort_unstable();
        files.dedup_by(|later, first| later.0 == first.0);
        files.sort_by(|a, b| a.1.cmp(&b.1));
        let files = files.iter();
        let files = files.map(|(path, identity)| IdFile::new(path, Some(identity)));
        let mut names = FileNames::by_id(files);
        for (path, base) in bases {
            names.base(&path, Some(&base));
        }
        names
    }

    /// The rows of a list of the rules by the word of each, in the list's order: none where there is
    /// no list.
    pub(super) fn in_order(rows: Option<&RuleRows>) -> FileNames {
        let rows = rows.into_iter().flat_map(|rows| rows.iter()).enumerate();
        FileNames {
            in_one_list: true,
            ..FileNames::of_rows(rows.map(NamedInList::of_rules).collect())
        }
    }

    /// These rows of the list `were` of the rules once it lists `now`, each going by the id it has:
    /// only what changed is named anew. None where several rows go by one word or one identity, as
    /// which of them it names rests on all before it.
    pub(super) fn relisted(
        self: &Arc<Self>,
        were: &RuleRows,
        now: &RuleRows,
    ) -> Option<Arc<FileNames>> {
        if !self.names_each(were) {
            return None;
        }
        let (first, last) = were.stand_around(now);
        let placed_as_before = if were.len() == now.len() { last } else { 0 };
        let changed = first..now.len() - placed_as_before;
        let gone = first..were.len() - placed_as_before;
        if changed.is_empty() && gone.is_empty() {
            return Some(self.clone());
        }
        let mut names = (**self).clone();
        let places = self.rows.get(RULES_FILE);
        for (_, id) in places
            .into_iter()
            .flat_map(|places| places.range(gone.clone()))
        {
            names.put(*id, self.by_id.get(id)?.gone());
        }
        let rows = now.iter().enumerate();
        for row in rows.take(changed.end).skip(changed.start) {
            let row = NamedInList::of_rules(row);
            if names.id_at(&row.word).is_some() {
                return None;
            }
            let id = names.id_was_at(&row.word);
            names.put(id.unwrap_or(names.len() as u32), row.into());
        }
        names.names_each(now).then(|| Arc::new(names))
    }

    /// Whether these are `rows` of the rules, each of a word and an identity of its own.
    pub(super) fn names_each(&self, rows: &RuleRows) -> bool {
        self.at.len() == rows.len() && self.shared.is_empty()
    }

    /// The rows of all the lists of a type, whose order means nothing across them: each goes by the
    /// id its identity gives it, as a file does, so no id changes as a row moves to another list.
    /// Of several that go by one word, the first is the one the word names.
    pub(super) fn among_lists(rows: impl IntoIterator<Item = NamedInList>) -> FileNames {
        let mut words = HashSet::new();
        let mut hides_rows = false;
        let mut rows: Vec<NamedInList> = rows
            .into_iter()
            .filter(|row| {
                let is_first = words.insert(row.word.clone());
                hides_rows |= !is_first;
                is_first
            })
            .collect();
        NamedInList::sort(&mut rows);
        FileNames {
            hides_rows,
            ..FileNames::of_rows(rows)
        }
    }

    /// These rows of all the lists of a type with `relisted` in place of those the lists each keeps
    /// held, each going by the id it has: none where several go by one word, as which of them it
    /// names rests on every list.
    pub(super) fn relisting(&self, relisted: Vec<(&str, Vec<NamedInList>)>) -> Option<FileNames> {
        if self.hides_rows {
            return None;
        }
        let mut names = self.clone();
        for (file, _) in &relisted {
            let held = self.rows.get(*file).into_iter().flat_map(OrdMap::values);
            for (id, row) in held.filter_map(|id| Some((*id, self.by_id.get(id)?))) {
                names.put(id, row.gone());
            }
        }
        let mut rows: Vec<NamedInList> = relisted.into_iter().flat_map(|(_, rows)| rows).collect();
        NamedInList::sort(&mut rows);
        for row in rows {
            if names.id_at(&row.word).is_some() {
                return None;
            }
            let id = names.id_was_at(&row.word);
            names.put(id.unwrap_or(names.len() as u32), row.into());
        }
        Some(names)
    }

    fn of_rows(rows: Vec<NamedInList>) -> FileNames {
        FileNames::by_id(rows.into_iter().map(IdFile::from))
    }

    fn by_id(files: impl IntoIterator<Item = IdFile>) -> FileNames {
        let mut names = FileNames::default();
        for (id, file) in (0..).zip(files) {
            names.put(id, file);
        }
        names
    }

    /// Has `file` go by `id` in place of what did.
    fn put(&mut self, id: u32, file: IdFile) {
        self.paths = OnceLock::new();
        self.turns = OnceLock::new();
        if let Some(was) = self.by_id.get(&id).cloned() {
            if let Some(place) = &was.listed
                && let Some(rows) = self.rows.get_mut(&place.file)
                && rows.get(&place.index) == Some(&id)
            {
                rows.remove(&place.index);
            }
            if was.stands {
                self.known.remove(&(was.identity.clone(), id));
                self.follow_shared(&was.identity);
                if self.at.get(&was.path) == Some(&id) {
                    self.at.remove(&was.path);
                }
            } else {
                self.gone.remove(&(was.path, id));
            }
        }
        if file.stands {
            self.known.insert((file.identity.clone(), id));
            self.follow_shared(&file.identity);
            // Of several rows of one word, the first is the one it names.
            self.at.entry(file.path.clone()).or_insert(id);
        } else {
            self.gone.insert((file.path.clone(), id));
        }
        if let Some(place) = &file.listed {
            let rows = self.rows.entry(place.file.clone()).or_default();
            rows.entry(place.index).or_insert(id);
        }
        self.by_id.insert(id, file);
    }

    /// Has `identity` among those shared while more than one file goes by it.
    fn follow_shared(&mut self, identity: &Arc<str>) {
        if self.all_known_as(identity).nth(1).is_some() {
            self.shared.insert(identity.clone());
        } else {
            self.shared.remove(identity);
        }
    }

    /// Has the file at `path` based on the one at `base`, or on none.
    fn base(&mut self, path: &str, base: Option<&str>) {
        let path: Arc<str> = path.into();
        let was = match base {
            Some(base) => self.bases.insert(path.clone(), base.into()),
            None => self.bases.remove(&path),
        };
        if let Some(was) = was {
            self.kin.remove(&(was, path.clone()));
        }
        if let Some(base) = base {
            self.kin.insert((base.into(), path));
        }
    }

    /// Whether every file goes by the same id in both, whatever each is based on.
    pub(super) fn same_ids(&self, other: &FileNames) -> bool {
        self.at.diff(&other.at).next().is_none() && self.known.diff(&other.known).next().is_none()
    }

    /// Whether the files of both are at the same paths, whatever ids those go by.
    pub(super) fn same_paths(&self, other: &FileNames) -> bool {
        let mut apart = self.at.diff(&other.at);
        apart.all(|apart| matches!(apart, DiffItem::Update { .. }))
    }

    /// The path of every file that goes by another id among `other`, or isn't there.
    pub(super) fn numbered_apart<'n>(
        &'n self,
        other: &'n FileNames,
    ) -> impl Iterator<Item = &'n str> {
        let apart = self.at.diff(&other.at);
        apart.filter_map(|apart| match apart {
            DiffItem::Add(..) => None,
            DiffItem::Remove(path, _) => Some(&**path),
            DiffItem::Update { old: (path, _), .. } => Some(&**path),
        })
    }

    /// The path the file at `path` states it is based on.
    pub fn base_of(&self, path: &str) -> Option<&str> {
        self.bases.get(path).map(|base| &**base)
    }

    /// The path of every file based on the one at `path`.
    pub fn based_on<'n>(&'n self, path: &'n str) -> impl Iterator<Item = &'n str> {
        let kin = self.kin.range((Arc::from(path), Arc::from(""))..);
        kin.take_while(move |(base, _)| **base == *path)
            .map(|(_, file)| &**file)
    }

    /// How many ids there are, those of files that are gone among them.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// The id of every file, in the order a load of these files alone gives them.
    pub fn turns(&self) -> &[u32] {
        self.turns.get_or_init(|| {
            let mut turns: Vec<u32> = self.known.iter().map(|(_, id)| *id).collect();
            if self.in_one_list {
                turns.sort_by_key(|&id| self.listed_at(id).map(|place| place.index));
            }
            turns
        })
    }

    /// Every path, sorted bytewise.
    pub fn paths(&self) -> &Arc<Vec<String>> {
        self.paths.get_or_init(|| {
            let standing = self.by_id.values().filter(|file| file.stands);
            let mut paths: Vec<String> = standing.map(|file| file.path.to_string()).collect();
            paths.sort_unstable();
            Arc::new(paths)
        })
    }

    /// Every identity, sorted bytewise.
    pub fn identities(&self) -> Vec<String> {
        let known = self.known.iter();
        known.map(|(identity, _)| identity.to_string()).collect()
    }

    /// The path of the file of `id`, or the one it was at where it is gone.
    pub fn path(&self, id: u32) -> Option<&str> {
        self.by_id.get(&id).map(|file| &*file.path)
    }

    pub fn identity(&self, id: u32) -> Option<&str> {
        self.by_id.get(&id).map(|file| &*file.identity)
    }

    /// Whether the file of `id` goes by all it went by among `was`.
    pub(super) fn names_alike(&self, was: &FileNames, id: u32) -> bool {
        self.path(id) == was.path(id)
            && self.identity(id) == was.identity(id)
            && self.listed_at(id) == was.listed_at(id)
    }

    /// Every id whose file goes by something else among `was`, or is there among one of the two alone.
    pub(super) fn ids_apart<'n>(&'n self, was: &'n FileNames) -> impl Iterator<Item = u32> + 'n {
        let apart = self.by_id.diff(&was.by_id);
        apart.map(|apart| match apart {
            DiffItem::Add(id, _) | DiffItem::Remove(id, _) => *id,
            DiffItem::Update { old: (id, _), .. } => *id,
        })
    }

    /// Where the row of `id` is listed: nowhere for a file.
    pub fn listed_at(&self, id: u32) -> Option<&RowPlace> {
        self.by_id.get(&id)?.listed.as_ref()
    }

    /// The word of the row at `index` of the list `file` keeps.
    pub fn row_listed(&self, file: &str, index: usize) -> Option<&str> {
        self.path(*self.rows.get(file)?.get(&index)?)
    }

    pub fn id_at(&self, path: &str) -> Option<u32> {
        self.at.get(path).copied()
    }

    pub fn id_known_as(&self, identity: &str) -> Option<u32> {
        self.all_known_as(identity).next()
    }

    /// The identity of the file at `path`.
    pub fn identity_at(&self, path: &str) -> Option<&str> {
        self.identity(self.id_at(path)?)
    }

    /// What the file at `path` states, its identity left out where that is its path.
    pub(super) fn header_at(&self, path: &str) -> Header {
        let identity = self.identity_at(path);
        Header {
            id: identity.and_then(|identity| stated(path, identity)),
            based_on: self.base_of(path).map(str::to_owned),
        }
    }

    /// These files and one made at `path`, where none of them is.
    pub(super) fn with(&self, path: &str) -> FileNames {
        FileNames::new(self.stated().chain([(path.to_owned(), Header::default())]))
    }

    /// These files, each going by the id it has, and those of `made` that never were among them
    /// after them, each file of `made` stating the header beside it.
    pub(super) fn followed_by(&self, made: &[(String, Header)]) -> FileNames {
        let mut names = self.clone();
        for (path, header) in made {
            names.base(path, header.based_on.as_deref());
            let id = names.id_at(path).or_else(|| names.id_was_at(path));
            let id = id.unwrap_or(names.len() as u32);
            names.put(id, IdFile::new(path, header.id.as_deref()));
        }
        names
    }

    /// These files but for those at `gone`: every other id stands for what it stood for.
    pub(super) fn without(&self, gone: &HashSet<&str>) -> FileNames {
        let mut names = self.clone();
        for path in gone {
            names.base(path, None);
            let id = names.id_at(path);
            let Some((id, file)) = id.and_then(|id| Some((id, names.by_id.get(&id)?.clone())))
            else {
                continue;
            };
            names.put(id, file.gone());
        }
        names
    }

    /// The id of the file that was at `path` and is gone.
    fn id_was_at(&self, path: &str) -> Option<u32> {
        let mut gone = self.gone.range((Arc::from(path), 0)..);
        let (was_at, id) = gone.next()?;
        (**was_at == *path).then_some(*id)
    }

    /// These files with those that `takes` holds for as `now` has them: every id stands for what it
    /// stood for, and what `now` doesn't have stands still. One that never was among these goes by
    /// the id `now` has for it where `now` goes on from these ids, and by the next id where it
    /// doesn't.
    pub(super) fn following(&self, now: &FileNames, takes: impl Fn(&str) -> bool) -> FileNames {
        let mut files: Vec<IdFile> = self.by_id.values().cloned().collect();
        let goes_on = (0..self.len() as u32).all(|id| self.path(id) == now.path(id));
        let known: HashSet<Arc<str>> = if goes_on {
            HashSet::new()
        } else {
            files.iter().map(|file| file.path.clone()).collect()
        };
        let more = now.by_id.values();
        let more = more.skip(if goes_on { files.len() } else { 0 });
        let more = more.filter(|file| goes_on || (file.stands && !known.contains(&file.path)));
        files.extend(more.map(|file| IdFile {
            stands: false,
            ..file.clone()
        }));
        let mut based = Vec::new();
        for file in &mut files {
            let there = now.id_at(&file.path).and_then(|id| now.by_id.get(&id));
            file.listed = there.and_then(|there| there.listed.clone());
            let Some(there) = there.filter(|_| takes(&file.path)) else {
                continue;
            };
            file.identity = there.identity.clone();
            file.stands = true;
            based.push((file.path.clone(), now.base_of(&file.path)));
        }
        let mut names = FileNames {
            bases: self.bases.clone(),
            kin: self.kin.clone(),
            in_one_list: now.in_one_list,
            ..FileNames::by_id(files)
        };
        for (path, base) in based {
            names.base(&path, base);
        }
        names
    }

    /// These files, each going by the id `known` has for it, and the rest by those after.
    pub(super) fn numbered_as(self: &Arc<Self>, known: &FileNames) -> Arc<FileNames> {
        if self.numbers_as(known) {
            return self.clone();
        }
        let files = known.following(self, |_| true);
        let gone = known.at.keys().map(|path| &**path);
        let gone: HashSet<&str> = gone.filter(|path| self.id_at(path).is_none()).collect();
        Arc::new(if gone.is_empty() {
            files
        } else {
            files.without(&gone)
        })
    }

    /// Whether each of `known` goes by the id it has there, here or gone, and the rest by those after.
    fn numbers_as(&self, known: &FileNames) -> bool {
        known.by_id.diff(&self.by_id).all(|apart| match apart {
            DiffItem::Add(_, file) => {
                known.id_at(&file.path).is_none() && known.id_was_at(&file.path).is_none()
            }
            DiffItem::Update {
                old: (_, was),
                new: (_, now),
            } => was.path == now.path,
            DiffItem::Remove(..) => false,
        })
    }

    /// The path of every file that goes by the identity of another.
    pub(super) fn clashing(&self) -> Vec<&str> {
        let shared = self.shared.iter();
        let mut clashing: Vec<&str> = shared
            .flat_map(|identity| self.all_known_as(identity))
            .filter_map(|id| self.path(id))
            .filter(|path| !self.sharing(path).is_empty())
            .collect();
        clashing.sort_unstable();
        clashing.dedup();
        clashing
    }

    /// The path of every other file whose identity is that of the file at `path`.
    pub fn sharing(&self, path: &str) -> Vec<&str> {
        let Some(identity) = self.identity_at(path) else {
            return Vec::new();
        };
        self.all_known_as(identity)
            .filter_map(|id| self.path(id))
            .filter(|other| *other != path)
            .collect()
    }

    /// The id of every file that goes by `identity`.
    fn all_known_as<'n>(&'n self, identity: &'n str) -> impl Iterator<Item = u32> + 'n {
        let known = self.known.range((Arc::from(identity), 0)..);
        known
            .take_while(move |(known, _)| **known == *identity)
            .map(|(_, id)| *id)
    }

    /// The identity of a file made anew at `path`: its path, or that numbered `#2`, `#3` and so
    /// on, the first that no other file goes by.
    pub fn free_identity(&self, path: &str) -> String {
        let is_free = |identity: &String| {
            let mut others = self.all_known_as(identity).filter_map(|id| self.path(id));
            others.all(|other| other == path)
        };
        std::iter::once(path.to_owned())
            .chain((2..).map(|n| format!("{path}#{n}")))
            .find(is_free)
            .expect("a free identity")
    }

    fn stated(&self) -> impl Iterator<Item = (String, Header)> + '_ {
        self.at.iter().map(|(path, id)| {
            let header = Header {
                id: self.identity(*id).map(str::to_owned),
                based_on: self.base_of(path).map(str::to_owned),
            };
            (path.to_string(), header)
        })
    }
}

/// A row as its list names it.
pub(super) struct NamedInList {
    pub word: String,
    /// Its identity, where that is not its word.
    pub id: Option<String>,
    pub place: RowPlace,
}

impl NamedInList {
    fn of_rules((index, row): (usize, &Arc<RuleRow>)) -> NamedInList {
        NamedInList {
            word: row.word().to_owned(),
            id: row.id().map(str::to_owned),
            place: RowPlace {
                file: RULES_FILE.to_owned(),
                index,
            },
        }
    }

    fn identity(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.word)
    }

    /// Puts `rows` in the order a load gives them ids in.
    fn sort(rows: &mut [NamedInList]) {
        rows.sort_by(|a, b| (a.identity(), &a.word).cmp(&(b.identity(), &b.word)));
    }
}

/// A content file's fields as they are kept: its type's own, the file of the type it holds only
/// what differs from, and the identity of a file whose type saves name, where that is not the path
/// it is at.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Filed<Own> {
    #[schemars(transform = SchemaMark::Base.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    based_on: Option<String>,
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(flatten)]
    pub own: Own,
}

impl<Own> Filed<Own> {
    /// The fields `own` of the content file at `path`, which goes by `identity`, based on the file
    /// at `based_on`.
    pub(super) fn of(path: &str, identity: &str, based_on: Option<String>, own: Own) -> Filed<Own> {
        Filed {
            based_on,
            id: stated(path, identity),
            own,
        }
    }

    /// The fields `own` of a file that states `header`.
    pub(super) fn headed(header: Header, own: Own) -> Filed<Own> {
        Filed {
            based_on: header.based_on,
            id: header.id,
            own,
        }
    }

    /// Fields that state no header.
    pub(super) fn unstated(own: Own) -> Filed<Own> {
        Filed {
            based_on: None,
            id: None,
            own,
        }
    }

    /// `own` as the fields of the same file.
    pub fn with_own<T>(self, own: T) -> Filed<T> {
        Filed {
            based_on: self.based_on,
            id: self.id,
            own,
        }
    }

    /// What the file states beside its type's own fields.
    pub fn header(&self) -> Header {
        Header {
            id: self.id.clone(),
            based_on: self.based_on.clone(),
        }
    }

    /// The same fields of a file based on the one at `path`, or on none.
    pub fn based_on(self, path: Option<String>) -> Filed<Own> {
        Filed {
            based_on: path,
            ..self
        }
    }
}

/// `value`, the fields of a file whose type may state `heads`, parted into its header and its
/// type's own fields: all its type's own where it is no object.
pub(super) fn apart(value: Value, heads: Heads) -> Result<Filed<Value>, ParseError> {
    let heads_stated = value.as_object().is_some_and(|fields| {
        heads.any() && (fields.contains_key(ID) || fields.contains_key(BASED_ON))
    });
    if !heads_stated {
        return Ok(Filed::unstated(value));
    }
    let mut filed: Filed<Map<String, Value>> = serde_path_to_error::deserialize(&value)?;
    let mut own = std::mem::take(&mut filed.own);
    // A key the type's files can't state is left among its own fields, which refuse it.
    if !heads.id
        && let Some(id) = filed.id.take()
    {
        own.insert(ID.to_owned(), Value::String(id));
    }
    if !heads.based_on
        && let Some(base) = filed.based_on.take()
    {
        own.insert(BASED_ON.to_owned(), Value::String(base));
    }
    Ok(filed.with_own(Value::Object(own)))
}

/// `fields`, the bytes of the fields file of the content at `path`, stating that it goes by
/// `identity`, and nothing else in them changed: none when they are no JSON object.
pub fn identified(fields: &[u8], path: &str, identity: &str) -> Option<Vec<u8>> {
    let mut filed: Filed<Map<String, Value>> = serde_json::from_slice(fields).ok()?;
    if filed.id == stated(path, identity) {
        return Some(fields.to_vec());
    }
    filed.id = stated(path, identity);
    let mut bytes = serde_json::to_vec_pretty(&filed).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

/// What the file at `path` states of going by `identity`: nothing, where that is its path.
fn stated(path: &str, identity: &str) -> Option<String> {
    (identity != path).then(|| identity.to_owned())
}

/// What the content file at `path` states beside its type's own fields. One that doesn't read
/// states nothing: reading it as its type tells what is wrong with it.
pub(super) fn read_header(folder: &dyn ContentFolder, path: &str) -> Header {
    let Ok(bytes) = folder.read(&fields_file(path)) else {
        return Header::default();
    };
    // A name stated twice is the last one, as the file's fields are read.
    let read = serde_json::from_slice(&bytes)
        .or_else(|_| HeaderRow::deserialize(serde_json::from_slice::<Value>(&bytes)?));
    read.map_or_else(
        |_| Header::default(),
        |row| Header {
            id: row.id,
            based_on: row.based_on,
        },
    )
}

/// Only the header of a fields file, all else it holds read past.
#[derive(Deserialize)]
struct HeaderRow {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    based_on: Option<String>,
}
