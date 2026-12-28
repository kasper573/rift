//! What the loader reads of a content file beside its type's own fields: what saves name it by, and
//! the file it is based on. A file's identity is the path it was made at, which it keeps when
//! it moves, so what a player holds of it stays theirs under its new name. Content itself names a
//! file by where it is.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::files::fields_file;
use super::load::{ContentFolder, ParseError};
use super::mark::SchemaMark;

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
/// file made at its path again goes by it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileNames {
    /// Sorted bytewise.
    paths: Arc<Vec<String>>,
    /// The id of the file at each of `paths`.
    ids: Vec<u32>,
    places: Vec<IdPlace>,
    /// By id.
    identities: Arc<Vec<String>>,
    /// The id of every file, by its identity sorted bytewise.
    known: Vec<u32>,
    /// The id of every file, in the order a load of these alone gives them.
    turns: Vec<u32>,
    /// What each file based on another states it is based on, by its path.
    bases: Arc<BTreeMap<String, String>>,
    /// Where the row of each id is listed: nothing for a type whose things are files.
    listed: Arc<ListedRows>,
    /// Whether they are the rows of one list, in its order.
    in_one_list: bool,
}

/// Where the file of an id is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum IdPlace {
    /// Which of the paths it is at.
    At(u32),
    /// The path it was at before it was gone.
    Was(String),
}

/// A file by its path and its identity, and whether it is there.
#[derive(Clone)]
struct IdFile {
    path: String,
    identity: String,
    stands: bool,
}

/// Where rows are listed, found by either.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ListedRows {
    /// By id: nowhere for one that is gone.
    places: Vec<Option<RowPlace>>,
    /// The id at each place of the list each file keeps.
    ids: HashMap<String, HashMap<usize, u32>>,
}

impl ListedRows {
    fn at(places: impl IntoIterator<Item = Option<RowPlace>>) -> Arc<ListedRows> {
        let places: Vec<Option<RowPlace>> = places.into_iter().collect();
        let mut ids: HashMap<String, HashMap<usize, u32>> = HashMap::new();
        for (id, place) in (0..).zip(&places) {
            if let Some(RowPlace { file, index }) = place {
                let of_file = match ids.get_mut(file) {
                    Some(of_file) => of_file,
                    None => ids.entry(file.clone()).or_default(),
                };
                of_file.entry(*index).or_insert(id);
            }
        }
        Arc::new(ListedRows { places, ids })
    }

    fn place(&self, id: u32) -> Option<&RowPlace> {
        self.places.get(id as usize)?.as_ref()
    }
}

/// Where a row is listed: the file that keeps its list, and its place in that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPlace {
    pub file: String,
    pub index: usize,
}

impl FileNames {
    /// The files at `paths`, each made where it is.
    pub fn of_paths(paths: impl IntoIterator<Item = String>) -> FileNames {
        FileNames::new(paths.into_iter().map(|path| (path, Header::default())))
    }

    /// The files at each path, with the header each states.
    pub fn new(files: impl IntoIterator<Item = (String, Header)>) -> FileNames {
        let mut bases = BTreeMap::new();
        let mut files: Vec<(String, String)> = files
            .into_iter()
            .map(|(path, header)| {
                if let Some(base) = header.based_on {
                    bases.insert(path.clone(), base);
                }
                let identity = header.id.unwrap_or_else(|| path.clone());
                (path, identity)
            })
            .collect();
        files.sort_unstable();
        files.dedup_by(|later, first| later.0 == first.0);
        files.sort_by(|a, b| a.1.cmp(&b.1));
        let files = files.into_iter().map(|(path, identity)| IdFile {
            path,
            identity,
            stands: true,
        });
        FileNames::by_id(files.collect(), bases)
    }

    /// The rows of a list by the word of each, in the list's order, with the header each states.
    pub(super) fn in_order(rows: impl IntoIterator<Item = NamedInList>) -> FileNames {
        FileNames::of_rows(rows.into_iter().collect()).in_turn(true)
    }

    /// The rows of all the lists of a type, whose order means nothing across them: each goes by the
    /// id its identity gives it, as a file does, so no id changes as a row moves to another list.
    /// Of several that go by one word, the first is the one the word names.
    pub(super) fn among_lists(rows: impl IntoIterator<Item = NamedInList>) -> FileNames {
        let mut words = HashSet::new();
        let mut rows: Vec<NamedInList> = rows
            .into_iter()
            .filter(|row| words.insert(row.word.clone()))
            .collect();
        rows.sort_by(|a, b| (a.identity(), &a.word).cmp(&(b.identity(), &b.word)));
        FileNames::of_rows(rows)
    }

    fn of_rows(rows: Vec<NamedInList>) -> FileNames {
        let named = rows
            .iter()
            .map(|row| IdFile {
                path: row.word.clone(),
                identity: row.identity().to_owned(),
                stands: true,
            })
            .collect();
        FileNames {
            listed: ListedRows::at(rows.into_iter().map(|row| Some(row.place))),
            ..FileNames::by_id(named, BTreeMap::new())
        }
    }

    /// These, their turns those of the one list they are the rows of where they are.
    fn in_turn(mut self, in_one_list: bool) -> FileNames {
        self.in_one_list = in_one_list;
        if in_one_list {
            let listed = self.listed.clone();
            let place = |id: u32| listed.place(id).map(|place| place.index);
            self.turns.sort_by_key(|&id| place(id));
        }
        self
    }

    fn by_id(files: Vec<IdFile>, bases: BTreeMap<String, String>) -> FileNames {
        let there = files.iter().enumerate().filter(|(_, file)| file.stands);
        let mut at: Vec<(&str, u32)> = (there.clone())
            .map(|(id, file)| (file.path.as_str(), id as u32))
            .collect();
        at.sort();
        let mut known: Vec<(&str, u32)> = there
            .map(|(id, file)| (file.identity.as_str(), id as u32))
            .collect();
        known.sort();
        let known: Vec<u32> = known.into_iter().map(|(_, id)| id).collect();
        let ids: Vec<u32> = at.iter().map(|&(_, id)| id).collect();
        let paths = at.iter().map(|(path, _)| (*path).to_owned()).collect();
        let mut identities = Vec::with_capacity(files.len());
        let mut places = Vec::with_capacity(files.len());
        for file in files {
            identities.push(file.identity);
            places.push(IdPlace::Was(file.path));
        }
        for (place, &id) in ids.iter().enumerate() {
            places[id as usize] = IdPlace::At(place as u32);
        }
        FileNames {
            paths: Arc::new(paths),
            ids,
            places,
            identities: Arc::new(identities),
            turns: known.clone(),
            known,
            bases: Arc::new(bases),
            listed: Arc::default(),
            in_one_list: false,
        }
    }

    /// Whether every file goes by the same id in both, whatever each is based on.
    pub(super) fn same_ids(&self, other: &FileNames) -> bool {
        let identities = |files: &FileNames| {
            let ids = files.ids.iter();
            ids.map(|&id| files.identity(id).map(str::to_owned))
                .collect::<Vec<_>>()
        };
        self.paths == other.paths
            && self.ids == other.ids
            && (self.identities == other.identities || identities(self) == identities(other))
    }

    /// The path the file at `path` states it is based on.
    pub fn base_of(&self, path: &str) -> Option<&str> {
        self.bases.get(path).map(String::as_str)
    }

    /// The path of every file based on the one at `path`.
    pub fn based_on<'n>(&'n self, path: &'n str) -> impl Iterator<Item = &'n str> {
        self.bases
            .iter()
            .filter(move |(_, base)| *base == path)
            .map(|(file, _)| file.as_str())
    }

    /// How many ids there are, those of files that are gone among them.
    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// The id of every file, in the order a load of these files alone gives them.
    pub fn turns(&self) -> &[u32] {
        &self.turns
    }

    /// Every path, sorted bytewise.
    pub fn paths(&self) -> &Arc<Vec<String>> {
        &self.paths
    }

    /// Every identity, sorted bytewise.
    pub fn identities(&self) -> Vec<String> {
        let known = self.known.iter();
        known
            .map(|&id| self.identities[id as usize].clone())
            .collect()
    }

    /// The path of the file of `id`, or the one it was at where it is gone.
    pub fn path(&self, id: u32) -> Option<&str> {
        match self.places.get(id as usize)? {
            IdPlace::At(place) => Some(&self.paths[*place as usize]),
            IdPlace::Was(path) => Some(path),
        }
    }

    pub fn identity(&self, id: u32) -> Option<&str> {
        self.identities.get(id as usize).map(String::as_str)
    }

    /// Whether the file of `id` goes by all it went by among `was`.
    pub(super) fn names_alike(&self, was: &FileNames, id: u32) -> bool {
        self.path(id) == was.path(id)
            && self.identity(id) == was.identity(id)
            && self.listed_at(id) == was.listed_at(id)
    }

    /// Every id whose file goes by something else among `was`, or is there among one of the two alone.
    pub(super) fn ids_apart<'n>(&'n self, was: &'n FileNames) -> impl Iterator<Item = u32> + 'n {
        let ids = 0..self.len().max(was.len()) as u32;
        ids.filter(|&id| !self.names_alike(was, id) || self.stands(id) != was.stands(id))
    }

    /// Whether the file of `id` is there.
    fn stands(&self, id: u32) -> bool {
        matches!(self.places.get(id as usize), Some(IdPlace::At(_)))
    }

    /// Where the row of `id` is listed: nowhere for a file.
    pub fn listed_at(&self, id: u32) -> Option<&RowPlace> {
        self.listed.place(id)
    }

    /// The word of the row at `index` of the list `file` keeps.
    pub fn row_listed(&self, file: &str, index: usize) -> Option<&str> {
        self.path(*self.listed.ids.get(file)?.get(&index)?)
    }

    pub fn id_at(&self, path: &str) -> Option<u32> {
        found(&self.paths, path).map(|place| self.ids[place])
    }

    pub fn id_known_as(&self, identity: &str) -> Option<u32> {
        let at = self.first_known_as(identity);
        let id = *self.known.get(at)?;
        (self.identity(id) == Some(identity)).then_some(id)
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
        let mut files = self.by_ids();
        let mut bases = (*self.bases).clone();
        for (path, header) in made {
            match &header.based_on {
                Some(base) => bases.insert(path.clone(), base.clone()),
                None => bases.remove(path),
            };
            let file = IdFile {
                path: path.clone(),
                identity: header.id.clone().unwrap_or_else(|| path.clone()),
                stands: true,
            };
            let was = || {
                files
                    .iter()
                    .position(|file| !file.stands && file.path == *path)
            };
            match self.id_at(path).map(|id| id as usize).or_else(was) {
                Some(id) => files[id] = file,
                None => files.push(file),
            }
        }
        FileNames::by_id(files, bases)
    }

    /// These files but for those at `gone`: every other id stands for what it stood for.
    pub(super) fn without(&self, gone: &HashSet<&str>) -> FileNames {
        let mut files = self.by_ids();
        let mut bases = (*self.bases).clone();
        let mut listed = self.listed.places.clone();
        for path in gone {
            bases.remove(*path);
            let Some(id) = self.id_at(path) else {
                continue;
            };
            files[id as usize].stands = false;
            if let Some(place) = listed.get_mut(id as usize) {
                *place = None;
            }
        }
        let files = FileNames {
            listed: ListedRows::at(listed),
            ..FileNames::by_id(files, bases)
        };
        files.in_turn(self.in_one_list)
    }

    fn by_ids(&self) -> Vec<IdFile> {
        let ids = 0..self.len() as u32;
        let file = |id| {
            Some(IdFile {
                path: self.path(id)?.to_owned(),
                identity: self.identity(id)?.to_owned(),
                stands: self.stands(id),
            })
        };
        ids.filter_map(file).collect()
    }

    /// These files with those that `takes` holds for as `now` has them: every id stands for what it
    /// stood for, and what `now` doesn't have stands still. One that never was among these goes by
    /// the id `now` has for it where `now` goes on from these ids, and by the next id where it
    /// doesn't.
    pub(super) fn following(&self, now: &FileNames, takes: impl Fn(&str) -> bool) -> FileNames {
        let mut files = self.by_ids();
        let goes_on = (0..self.len() as u32).all(|id| self.path(id) == now.path(id));
        let known: HashSet<String> = if goes_on {
            HashSet::new()
        } else {
            files.iter().map(|file| file.path.clone()).collect()
        };
        let more = now.by_ids().into_iter();
        let more = more.skip(if goes_on { files.len() } else { 0 });
        let more = more.filter(|file| goes_on || (file.stands && !known.contains(&file.path)));
        files.extend(more.map(|file| IdFile {
            stands: false,
            ..file
        }));
        let mut bases = (*self.bases).clone();
        for file in &mut files {
            if now.id_at(&file.path).is_none() || !takes(&file.path) {
                continue;
            }
            let header = now.header_at(&file.path);
            file.identity = header.id.unwrap_or_else(|| file.path.clone());
            file.stands = true;
            match header.based_on {
                Some(base) => bases.insert(file.path.clone(), base),
                None => bases.remove(&file.path),
            };
        }
        let listed = |file: &IdFile| now.listed_at(now.id_at(&file.path)?).cloned();
        let listed = if now.listed.places.is_empty() {
            Arc::default()
        } else {
            ListedRows::at(files.iter().map(listed))
        };
        let files = FileNames {
            listed,
            ..FileNames::by_id(files, bases)
        };
        files.in_turn(now.in_one_list)
    }

    /// These files, each going by the id `known` has for it, and the rest by those after.
    pub(super) fn numbered_as(self: &Arc<Self>, known: &FileNames) -> Arc<FileNames> {
        if known.goes_on_in(self) {
            return self.clone();
        }
        let files = known.following(self, |_| true);
        let gone = known.paths.iter().map(String::as_str);
        let gone: HashSet<&str> = gone.filter(|path| self.id_at(path).is_none()).collect();
        Arc::new(if gone.is_empty() {
            files
        } else {
            files.without(&gone)
        })
    }

    /// Whether `other` has each of these by the id it has here, and any more after them.
    pub(super) fn goes_on_in(&self, other: &FileNames) -> bool {
        let alike = |id| {
            other.stands(id)
                && self.path(id) == other.path(id)
                && self.identity(id) == other.identity(id)
        };
        (0..self.len() as u32).all(alike)
    }

    /// The path of every file that goes by the identity of another.
    pub(super) fn clashing(&self) -> Vec<&str> {
        self.paths
            .iter()
            .map(String::as_str)
            .filter(|path| !self.sharing(path).is_empty())
            .collect()
    }

    /// The path of every other file whose identity is that of the file at `path`.
    pub fn sharing(&self, path: &str) -> Vec<&str> {
        let Some(identity) = self.identity_at(path) else {
            return Vec::new();
        };
        self.known[self.first_known_as(identity)..]
            .iter()
            .take_while(|&&id| self.identity(id) == Some(identity))
            .filter_map(|&id| self.path(id))
            .filter(|other| *other != path)
            .collect()
    }

    /// Where among `known` those that go by `identity` begin.
    fn first_known_as(&self, identity: &str) -> usize {
        self.known
            .partition_point(|&id| self.identities[id as usize].as_str() < identity)
    }

    /// The identity of a file made anew at `path`: its path, or that numbered `#2`, `#3` and so
    /// on, the first that no other file goes by.
    pub fn free_identity(&self, path: &str) -> String {
        let others: Vec<&str> = self
            .places
            .iter()
            .zip(self.identities.iter())
            .filter(|(place, _)| {
                matches!(place, IdPlace::At(place) if self.paths[*place as usize] != path)
            })
            .map(|(_, identity)| identity.as_str())
            .collect();
        std::iter::once(path.to_owned())
            .chain((2..).map(|n| format!("{path}#{n}")))
            .find(|identity| !others.contains(&identity.as_str()))
            .expect("a free identity")
    }

    fn stated(&self) -> impl Iterator<Item = (String, Header)> + '_ {
        self.paths.iter().zip(&self.ids).map(|(path, &id)| {
            let header = Header {
                id: Some(self.identities[id as usize].clone()),
                based_on: self.bases.get(path).cloned(),
            };
            (path.clone(), header)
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
    fn identity(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.word)
    }
}

fn found(sorted: &[String], name: &str) -> Option<usize> {
    sorted
        .binary_search_by(|candidate| candidate.as_bytes().cmp(name.as_bytes()))
        .ok()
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
