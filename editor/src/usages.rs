use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::core::content::id::LeafKind;
use engine::core::content::locate::unescape;
use engine::core::content::media;
use engine::core::content::{
    AssetKind, FolderReader, Reference, ThingRef, references_in, with_references,
};
use engine::systems::registry;
use rayon::prelude::*;
use serde_json::Value;

use crate::project::{FileBytes, FileStamp, ProjectFiles};
use crate::rules;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentUsage {
    pub file: String,
    pub pointer: String,
    pub key: bool,
    pub known: bool,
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

#[derive(Default)]
pub struct ContentUsages {
    content: HashMap<String, Vec<ContentUsage>>,
    media: HashMap<String, Vec<ContentUsage>>,
    by_file: HashMap<String, Arc<[Reference]>>,
    /// The version of each file its references were read from, among the paths of
    /// `paths_revision`.
    read_from: HashMap<String, FileStamp>,
    /// What each file of JSON held as its references were read from it, which the disk may not hold
    /// for long.
    held: HashMap<String, FileBytes>,
    paths_revision: u64,
    /// What names what, as these usages read it: the same between two built from files that
    /// name the same files and media among the same paths, however often they name them.
    naming: u64,
}

static NAMINGS: AtomicU64 = AtomicU64::new(0);

struct ReadFile {
    file: String,
    stamp: FileStamp,
    /// What a file of JSON held; none for a model, as only JSON is put back from here, and all the
    /// models of a game together are large.
    held: Option<FileBytes>,
    references: Arc<[Reference]>,
    /// Whether it names what it named when it was last read.
    alike: bool,
}

impl ContentUsages {
    /// Where `files` name content and media, read anew only from the files `last` didn't read as
    /// they stand: a file names among the folder's paths, so once a path comes or goes every file
    /// is read anew.
    pub fn build(
        reader: &FolderReader,
        files: &ProjectFiles,
        last: Option<&ContentUsages>,
    ) -> ContentUsages {
        let registry = registry();
        let among_same_paths = last.filter(|last| last.paths_revision == files.paths_revision());
        let naming: Vec<&String> = files
            .paths()
            .filter(|path| registry.names_content(path) || is_model(path))
            .collect();
        let parsed: Vec<ReadFile> = naming
            .par_iter()
            .filter_map(|path| {
                let stamp = files.stamp_of(path)?;
                let before = among_same_paths.and_then(|last| last.by_file.get(*path));
                let unchanged = last.filter(|last| last.read_from.get(*path) == Some(&stamp));
                let held = unchanged.and_then(|last| last.held.get(*path)).cloned();
                let (references, held, alike) = match before.filter(|_| unchanged.is_some()) {
                    Some(references) => (references.clone(), held, true),
                    None => {
                        let bytes = held.or_else(|| files.get(path))?;
                        let (read, held): (Arc<[Reference]>, _) = if is_model(path) {
                            (pictures_of(path, &bytes, files).into(), None)
                        } else {
                            let text = std::str::from_utf8(&bytes).ok()?;
                            let read = registry.references(reader, path, text).into();
                            (read, Some(bytes))
                        };
                        let alike = before.is_some_and(|before| named(before) == named(&read));
                        (read, held, alike)
                    }
                };
                Some(ReadFile {
                    file: (*path).clone(),
                    stamp,
                    held,
                    references,
                    alike,
                })
            })
            .collect();
        let naming = match among_same_paths {
            Some(last) if parsed.iter().all(|read| read.alike) => last.naming,
            _ => NAMINGS.fetch_add(1, Ordering::Relaxed) + 1,
        };
        let mut usages = ContentUsages {
            paths_revision: files.paths_revision(),
            naming,
            ..ContentUsages::default()
        };
        for ReadFile {
            file,
            stamp,
            held,
            references,
            ..
        } in parsed
        {
            if let Some(held) = held {
                usages.held.insert(file.clone(), held);
            }
            for reference in references.iter() {
                let row_of = match reference.kind {
                    LeafKind::Row(table) if rules::lists(table) => Some(table),
                    _ => None,
                };
                let usage = ContentUsage {
                    file: file.clone(),
                    pointer: reference.pointer.clone(),
                    key: reference.key,
                    known: reference.known,
                    row_of,
                    in_text: reference.in_text.clone(),
                };
                let named = match reference.kind {
                    LeafKind::Row(_) | LeafKind::Unknown => &mut usages.content,
                    LeafKind::Asset | LeafKind::Folder => &mut usages.media,
                };
                // A word may be a row of several tables, so a row goes by its place among them.
                let path = match row_of {
                    Some(table) => rules::path_of(table, &reference.value),
                    None => reference.value.clone(),
                };
                named.entry(path).or_default().push(usage);
            }
            usages.read_from.insert(file.clone(), stamp);
            usages.by_file.insert(file, references);
        }
        usages
    }

    /// What `file`, one of JSON, held when these usages were read.
    pub(crate) fn held_in(&self, file: &str) -> Option<&FileBytes> {
        self.held.get(file)
    }

    /// Whether these usages name the same files and media from the same files as `other`.
    pub fn name_as(&self, other: &ContentUsages) -> bool {
        self.naming == other.naming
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
        self.content.get(path).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn of_media(&self, path: &str) -> &[ContentUsage] {
        self.media.get(path).map_or(&[], Vec::as_slice)
    }
}

/// Whether the file at `path` is a model, which names its pictures inside it.
pub(crate) fn is_model(path: &str) -> bool {
    AssetKind::of(path) == Some(AssetKind::Model)
}

fn pictures_of(model: &str, bytes: &[u8], files: &ProjectFiles) -> Vec<Reference> {
    let images = media::images_named(model, bytes).into_iter();
    images
        .map(|(index, picture)| Reference {
            kind: LeafKind::Asset,
            known: files.contains(&picture),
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
