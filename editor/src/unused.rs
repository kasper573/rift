use std::collections::{BTreeMap, BTreeSet, VecDeque};

use engine::systems::messages::MESSAGES_FILE;
use engine::systems::registry;

use crate::project::ProjectFiles;
use crate::project::files::content_holding;
use crate::usages::ContentUsages;

/// What nothing the game uses reaches. The game uses the content its settings and its rules name,
/// its messages, every file of a type picked from as a whole, and whatever those name, at any depth.
/// Every other content file and media file is unused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnusedContent {
    rows: BTreeMap<String, UnusedRow>,
    assets: BTreeSet<String>,
}

/// Why a content file is unused: nothing names it, or only files that are unused themselves do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnusedRow {
    Unnamed,
    NamedByUnused(Vec<String>),
}

impl UnusedContent {
    pub fn find(files: &ProjectFiles, usages: &ContentUsages) -> UnusedContent {
        let registry = registry();
        let mut names: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut named_by: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut roots: Vec<&str> = Vec::new();
        let mut used_assets: BTreeSet<&str> = BTreeSet::new();
        for (row, uses) in usages.content() {
            // A text that names a thing leads nobody to it.
            let outright = uses
                .references()
                .filter(|(_, named)| named.in_text.is_none());
            let files: BTreeSet<&str> = outright.map(|(file, _)| file).collect();
            for file in files {
                match content_holding(file) {
                    Some(reader) => {
                        names.entry(reader).or_default().insert(row);
                        named_by.entry(row).or_default().insert(reader);
                    }
                    None => roots.push(row),
                }
            }
        }
        let mut asset_readers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (path, uses) in usages.media() {
            for file in uses.files() {
                match content_holding(file) {
                    Some(reader) => asset_readers.entry(reader).or_default().push(path),
                    None => {
                        used_assets.insert(path);
                    }
                }
            }
        }
        let index = files.index();
        let every_row: Vec<(&str, &str)> = index
            .content
            .iter()
            .flat_map(|(table, paths)| {
                paths
                    .iter()
                    .map(move |path| (table.as_str(), path.as_str()))
            })
            .collect();
        roots.extend(
            every_row
                .iter()
                .filter(|(table, path)| registry.picked_from_table(table) || *path == MESSAGES_FILE)
                .map(|(_, path)| *path),
        );
        let mut used: BTreeSet<&str> = BTreeSet::new();
        let mut pending: VecDeque<&str> = roots.into();
        while let Some(row) = pending.pop_front() {
            if !used.insert(row) {
                continue;
            }
            used_assets.extend(asset_readers.get(row).into_iter().flatten());
            pending.extend(names.get(row).into_iter().flatten());
        }
        let rows = every_row
            .into_iter()
            .filter(|(_, row)| !used.contains(row))
            .map(|(_, row)| {
                let why = match named_by.get(row) {
                    Some(readers) if !readers.is_empty() => {
                        UnusedRow::NamedByUnused(readers.iter().map(|r| (*r).to_owned()).collect())
                    }
                    _ => UnusedRow::Unnamed,
                };
                (row.to_owned(), why)
            })
            .collect();
        let assets = index
            .media
            .iter()
            .filter(|path| !named_within(path, &used_assets))
            .cloned()
            .collect();
        UnusedContent { rows, assets }
    }

    pub fn row(&self, path: &str) -> Option<&UnusedRow> {
        self.rows.get(path)
    }

    pub fn rows(&self) -> impl Iterator<Item = (&String, &UnusedRow)> {
        self.rows.iter()
    }

    /// Whether the media file at `path` is unused.
    pub(crate) fn has_asset(&self, path: &str) -> bool {
        self.assets.contains(path)
    }

    pub fn assets(&self) -> impl Iterator<Item = &str> {
        self.assets.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.assets.is_empty()
    }
}

/// Whether the file at `path` is named, itself or through a folder holding it.
fn named_within(path: &str, named: &BTreeSet<&str>) -> bool {
    let mut at = path;
    loop {
        if named.contains(at) {
            return true;
        }
        match at.rsplit_once('/') {
            Some((folder, _)) => at = folder,
            None => return false,
        }
    }
}
