//! What saves name content by. A file's identity is the path it was made at, which it keeps when
//! it moves, so what a player holds of it stays theirs under its new name. Content itself names a
//! file by where it is.

use std::collections::HashMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::files::fields_file;
use super::load::{ContentFolder, ParseError};
use super::mark::SchemaMark;

/// The files of one type: the path of each, and its identity. A file's id is its place among the
/// identities, sorted bytewise, so no id changes as a file moves and keeps its identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileNames {
    /// Sorted bytewise.
    paths: Arc<Vec<String>>,
    /// The id of the file at each of `paths`.
    ids: Vec<u32>,
    /// Which of `paths` each id's file is at.
    places: Vec<u32>,
    /// By id.
    identities: Arc<Vec<String>>,
}

impl FileNames {
    /// The files at `paths`, each made where it is.
    pub fn of_paths(paths: impl IntoIterator<Item = String>) -> FileNames {
        FileNames::new(paths.into_iter().map(|path| (path, None)))
    }

    /// The files at each path, with the identity each states.
    pub fn new(files: impl IntoIterator<Item = (String, Option<String>)>) -> FileNames {
        let mut files: Vec<(String, String)> = files
            .into_iter()
            .map(|(path, id)| {
                let identity = id.unwrap_or_else(|| path.clone());
                (path, identity)
            })
            .collect();
        files.sort_unstable();
        files.dedup_by(|later, first| later.0 == first.0);
        let mut places: Vec<u32> = (0..files.len() as u32).collect();
        places.sort_by(|&a, &b| files[a as usize].1.cmp(&files[b as usize].1));
        let mut ids = vec![0; files.len()];
        for (id, &place) in places.iter().enumerate() {
            ids[place as usize] = id as u32;
        }
        let identities = places
            .iter()
            .map(|&place| files[place as usize].1.clone())
            .collect();
        FileNames {
            paths: Arc::new(files.into_iter().map(|(path, _)| path).collect()),
            ids,
            places,
            identities: Arc::new(identities),
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Every path, sorted bytewise.
    pub fn paths(&self) -> &Arc<Vec<String>> {
        &self.paths
    }

    /// Every identity, by id: sorted bytewise.
    pub fn identities(&self) -> &Arc<Vec<String>> {
        &self.identities
    }

    pub fn path(&self, id: u32) -> Option<&str> {
        let place = *self.places.get(id as usize)?;
        Some(&self.paths[place as usize])
    }

    pub fn identity(&self, id: u32) -> Option<&str> {
        self.identities.get(id as usize).map(String::as_str)
    }

    pub fn id_at(&self, path: &str) -> Option<u32> {
        found(&self.paths, path).map(|place| self.ids[place])
    }

    pub fn id_known_as(&self, identity: &str) -> Option<u32> {
        found(&self.identities, identity).map(|id| id as u32)
    }

    /// The identity of the file at `path`.
    pub fn identity_at(&self, path: &str) -> Option<&str> {
        self.identity(self.id_at(path)?)
    }

    /// These files and one made at `path`, where none of them is.
    pub(super) fn with(&self, path: &str) -> FileNames {
        FileNames::new(self.stated().chain([(path.to_owned(), None)]))
    }

    /// These files, each of `files` among them stating the identity beside it in place of its own.
    pub(super) fn restating(&self, files: &[(String, Option<String>)]) -> FileNames {
        let files: HashMap<&String, &Option<String>> =
            files.iter().map(|(path, id)| (path, id)).collect();
        FileNames::new(self.stated().map(|(path, identity)| {
            let id = match files.get(&path) {
                Some(id) => (*id).clone(),
                None => identity,
            };
            (path, id)
        }))
    }

    /// The path of every file that goes by the identity of another.
    pub(super) fn clashing(&self) -> Vec<&str> {
        self.paths
            .iter()
            .map(String::as_str)
            .filter(|path| {
                let id = self.id_at(path).expect("a path of its own");
                let same = |other: Option<u32>| {
                    other.is_some_and(|other| self.identity(other) == self.identity(id))
                };
                same(id.checked_sub(1)) || same(id.checked_add(1))
            })
            .collect()
    }

    /// The path of every other file whose identity is that of the file at `path`.
    pub fn sharing(&self, path: &str) -> Vec<&str> {
        let Some(identity) = self.identity_at(path) else {
            return Vec::new();
        };
        let first = self
            .identities
            .partition_point(|known| known.as_str() < identity);
        (first as u32..)
            .take_while(|&id| self.identity(id) == Some(identity))
            .filter_map(|id| self.path(id))
            .filter(|other| *other != path)
            .collect()
    }

    /// The identity of a file made anew at `path`: its path, or that numbered `#2`, `#3` and so
    /// on, the first that no other file goes by.
    pub fn free_identity(&self, path: &str) -> String {
        let others: Vec<&str> = self
            .places
            .iter()
            .zip(self.identities.iter())
            .filter(|&(&place, _)| self.paths[place as usize] != path)
            .map(|(_, identity)| identity.as_str())
            .collect();
        std::iter::once(path.to_owned())
            .chain((2..).map(|n| format!("{path}#{n}")))
            .find(|identity| others.binary_search(&identity.as_str()).is_err())
            .expect("a free identity")
    }

    fn stated(&self) -> impl Iterator<Item = (String, Option<String>)> + '_ {
        self.paths.iter().zip(&self.ids).map(|(path, &id)| {
            let identity = self.identities[id as usize].clone();
            (path.clone(), Some(identity))
        })
    }
}

fn found(sorted: &[String], name: &str) -> Option<usize> {
    sorted
        .binary_search_by(|candidate| candidate.as_bytes().cmp(name.as_bytes()))
        .ok()
}

/// A content file's fields as they are kept: its type's own, and the identity of a file whose
/// type saves name, where that is not the path it is at.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Filed<Own> {
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(flatten)]
    pub own: Own,
}

impl<Own> Filed<Own> {
    /// The fields `own` of the content file at `path`, which goes by `identity`.
    pub(super) fn of(path: &str, identity: &str, own: Own) -> Filed<Own> {
        Filed {
            id: stated(path, identity),
            own,
        }
    }

    /// Fields that state no identity.
    pub(super) fn unstated(own: Own) -> Filed<Own> {
        Filed { id: None, own }
    }

    /// `own` as the fields of the same file.
    pub fn with_own<T>(self, own: T) -> Filed<T> {
        Filed { id: self.id, own }
    }
}

/// `value`, the fields of a file whose type saves name, parted into the identity it states and its
/// type's own fields: none where it states none, and so is all its type's own.
pub(super) fn apart(value: &Value) -> Result<Option<Filed<Value>>, ParseError> {
    if !value.is_object() {
        return Ok(None);
    }
    let header: Header = serde_path_to_error::deserialize(value)?;
    if header.id.is_none() {
        return Ok(None);
    }
    let mut filed: Filed<Map<String, Value>> = serde_path_to_error::deserialize(value)?;
    let own = Value::Object(std::mem::take(&mut filed.own));
    Ok(Some(filed.with_own(own)))
}

/// `fields`, the bytes of the fields file of the content at `path`, stating that it goes by
/// `identity`, and nothing else in them changed: none when they are no JSON object.
pub fn identified(fields: &[u8], path: &str, identity: &str) -> Option<Vec<u8>> {
    let filed: Filed<Map<String, Value>> = serde_json::from_slice(fields).ok()?;
    if filed.id == stated(path, identity) {
        return Some(fields.to_vec());
    }
    let mut bytes = serde_json::to_vec_pretty(&Filed::of(path, identity, filed.own)).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

/// What the file at `path` states of going by `identity`: nothing, where that is its path.
fn stated(path: &str, identity: &str) -> Option<String> {
    (identity != path).then(|| identity.to_owned())
}

/// The identity the content file at `path` states. One that doesn't read states none: reading it as
/// its type tells what is wrong with it.
pub(super) fn read_identity(folder: &dyn ContentFolder, path: &str) -> Option<String> {
    let bytes = folder.read(&fields_file(path)).ok()?;
    // A name stated twice is the last one, as the file's fields are read.
    let header: Header = serde_json::from_slice(&bytes)
        .or_else(|_| Header::deserialize(serde_json::from_slice::<Value>(&bytes)?))
        .ok()?;
    header.id.flatten()
}

/// Only the identity of a fields file, all else it holds read past.
#[derive(Deserialize)]
struct Header {
    #[serde(default, deserialize_with = "present")]
    id: Option<Option<String>>,
}

/// Tells a field that is `null` from one left out.
fn present<'de, D: Deserializer<'de>>(field: D) -> Result<Option<Option<String>>, D::Error> {
    Deserialize::deserialize(field).map(Some)
}
