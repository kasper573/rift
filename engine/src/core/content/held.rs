//! The rows read of a folder already, for what reads the folder as it stands by now: a file that
//! changed is read again, and nothing that lies beside it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use imbl::{OrdMap, OrdSet};

use super::bundle::StoodRow;
use super::files::{FileShape, RULES_FILE, table_of};
use super::load::{FileKey, LoadedFrom, TableLoader, WholeRow};
use super::named::RowNames;
use super::reader::FolderReader;
use super::rows::lists_rows;
use super::table::{Content, ContentFile, ReadRow};
use super::taken::{TakenIn, files_otherwise};

/// Rows read of a folder's files, each with the files of its thing that changed since. A row that
/// reads otherwise though none of its files changed is none of them.
#[derive(Clone, Default)]
pub struct HeldRows {
    rows: OrdMap<FileKey, HeldRow>,
    /// Every row of the folder as it stood when it was loaded.
    loaded: Option<TakenIn>,
}

#[derive(Clone)]
struct HeldRow {
    whole: WholeRow,
    changed: OrdSet<String>,
}

impl HeldRows {
    /// These with `rows`, each as `reader`'s folder holds its files.
    pub fn with(
        &self,
        reader: &FolderReader,
        rows: impl IntoIterator<Item = WholeRow>,
    ) -> HeldRows {
        let mut held = self.clone();
        for whole in rows {
            let mut loaders = reader.registry.row_loaders().iter();
            let loader = loaders.find(|loader| loader.row_type() == whole.read.row_type);
            if let Some(loader) = loader {
                let file = (loader.name(), whole.read.path.clone());
                let changed = OrdSet::new();
                held.rows.insert(file, HeldRow { whole, changed });
            }
        }
        held
    }

    /// These over every row of `content`, loaded from a folder that `reader`'s is but for the files
    /// at `changed`.
    pub fn over(&self, reader: &FolderReader, content: Content, changed: &[String]) -> HeldRows {
        let held = TakenIn::unchanged(content);
        let was = held.earlier().try_built::<LoadedFrom>();
        let moved = changed.iter().filter(|file| {
            was.is_none_or(|was| was.0.holds(file.as_str()) != reader.folder.holds(file.as_str()))
        });
        let moved = moved.cloned().collect();
        let read = changed.iter().flat_map(|file| {
            let things = reader.read_from(file).into_iter();
            let laid = held.read_from(reader.registry, file);
            things.chain(laid).map(move |thing| (thing, file))
        });
        let loaded = held.with_changed(read, moved);
        HeldRows {
            rows: self.rows.clone(),
            loaded: Some(loaded),
        }
    }

    /// These with the rows of the things at `paths` being those of the content last held over all,
    /// where that holds them as the folder of `reader` does.
    pub fn as_loaded(&self, reader: &FolderReader, paths: &[&str]) -> HeldRows {
        let mut held = self.clone();
        for path in paths {
            let loader = table_of(path).and_then(|table| reader.registry.loader_named(table));
            let Some((loader, loaded)) = loader.zip(self.loaded.as_ref()) else {
                continue;
            };
            let row = held_in(loaded, reader, loader, path);
            if row.is_some_and(|row| row.changed.is_empty()) {
                held.rows.remove(&(loader.name(), (*path).to_owned()));
            }
        }
        held
    }

    /// These, held for `now`, with `whole`: a row read of the folder of `was`, some of its files
    /// read as `now` has them, and those at `changed` as `was` does though they differ.
    pub fn with_edited(
        &self,
        (was, now): (&FolderReader, &FolderReader),
        whole: WholeRow,
        changed: &[String],
    ) -> HeldRows {
        let edited = HeldRows::default().with(was, [whole]);
        let edited = edited.following(was, now, changed).rows;
        HeldRows {
            rows: edited.union(self.rows.clone()),
            loaded: self.loaded.clone(),
        }
    }

    /// The row of type `Row` at `path` as the folder of `reader` holds its files still, found at once
    /// from here on.
    pub fn at_hand<Row: ContentFile>(
        &mut self,
        reader: &FolderReader,
        path: &str,
    ) -> Option<WholeRow> {
        let loader = reader.registry.loader_of::<Row>()?;
        let whole = self.whole(reader, loader, path)?;
        let file = (loader.name(), path.to_owned());
        if !self.rows.contains_key(&file) {
            let changed = OrdSet::new();
            let whole = whole.clone();
            self.rows.insert(file, HeldRow { whole, changed });
        }
        Some(whole)
    }

    /// The row of the content file at `path` as the folder of `reader` holds its files still.
    pub fn read(&self, reader: &FolderReader, path: &str) -> Option<WholeRow> {
        self.whole(reader, reader.registry.loader_named(table_of(path)?)?, path)
    }

    /// What the content file at `path` named as it was read last.
    pub fn names(&self, reader: &FolderReader, path: &str) -> Option<Arc<RowNames>> {
        let loader = reader.registry.loader_named(table_of(path)?)?;
        Some(self.held(reader, loader, path)?.whole.names)
    }

    /// These, held of the folder `was` reads, for `now`, whose folder is that one but for the files
    /// at `changed`.
    pub(super) fn following(
        &self,
        was: &FolderReader,
        now: &FolderReader,
        changed: &[String],
    ) -> HeldRows {
        if changed.is_empty() || (self.rows.is_empty() && self.loaded.is_none()) {
            return self.clone();
        }
        let moved: OrdSet<String> = (changed.iter())
            .filter(|file| was.folder.holds(file.as_str()) != now.folder.holds(file.as_str()))
            .cloned()
            .collect();
        let things = |file: &String| {
            let either = [was, now].map(|reader| reader.read_from(file));
            either.into_iter().flatten().collect::<BTreeSet<String>>()
        };
        let read: Vec<(String, &String)> = (changed.iter())
            .flat_map(|file| things(file).into_iter().map(move |thing| (thing, file)))
            .collect();
        let mut rows = self.rows.clone();
        let scopes = (was.scope(), now.scope());
        let stand = scopes.0.same_ids(scopes.1)
            && scopes.1.known_otherwise(scopes.0).is_empty()
            && now.calls_alike(scopes.0, changed);
        let mut otherwise: Vec<(FileKey, BTreeSet<String>)> = Vec::new();
        if !stand || !moved.is_empty() {
            let read_as = rows.iter().map(|(file, held)| {
                let files = files_otherwise(file, &held.whole.names, scopes, &moved);
                (file.clone(), files)
            });
            otherwise.extend(read_as.filter(|(_, files)| !files.is_empty()));
        }
        let lists: BTreeSet<&str> = (read.iter())
            .filter(|(thing, _)| lists_rows(now.registry, thing))
            .map(|(thing, _)| thing.as_str())
            .collect();
        if !lists.is_empty() {
            let listed = rows
                .keys()
                .filter(|file| match now.registry.shape_of(file.0) {
                    Some(FileShape::Row) => lists.contains(RULES_FILE),
                    Some(FileShape::RowOf(_)) => true,
                    _ => false,
                });
            let listed: Vec<FileKey> = listed.cloned().collect();
            for file in listed {
                rows.remove(&file);
            }
        }
        for (thing, file) in &read {
            let loader = table_of(thing).and_then(|table| now.registry.loader_named(table));
            let held = loader.and_then(|loader| rows.get_mut(&(loader.name(), thing.clone())));
            if let Some(held) = held {
                held.changed.insert((*file).clone());
            }
        }
        let read = read.iter().map(|(thing, file)| (thing.clone(), *file));
        let loaded = (self.loaded.as_ref()).map(|loaded| loaded.with_changed(read, moved));
        for (file, files) in otherwise {
            let Some(held) = rows.get_mut(&file) else {
                continue;
            };
            held.changed.extend(files);
            let loader = now.registry.loader_named(file.0);
            let as_loaded = loader.zip(loaded.as_ref());
            let as_loaded =
                as_loaded.and_then(|(loader, loaded)| held_in(loaded, now, loader, &file.1));
            // What was loaded may read as it did again once a name is given back, which a file marked
            // here never does.
            let no_less = as_loaded.is_some_and(|loaded| loaded.changed.is_subset(&held.changed));
            let listed = now.registry.shape_of(file.0).is_some_and(FileShape::is_row);
            if no_less || listed {
                rows.remove(&file);
            }
        }
        HeldRows { rows, loaded }
    }

    /// The row of the content at `path` as its files hold it still, in the folder of `reader`.
    pub(super) fn whole(
        &self,
        reader: &FolderReader,
        loader: &dyn TableLoader,
        path: &str,
    ) -> Option<WholeRow> {
        let held = self.held(reader, loader, path)?;
        held.changed.is_empty().then_some(held.whole)
    }

    /// The row of the content at `path` as some of its files hold it still, in the folder of
    /// `reader`.
    pub(super) fn stood(
        &self,
        reader: &FolderReader,
        loader: &dyn TableLoader,
        path: &str,
    ) -> Option<StoodRow<'static>> {
        let HeldRow { whole, changed } = self.held(reader, loader, path)?;
        Some(StoodRow {
            row: whole.read.row,
            names: whole.names,
            changed: Cow::Owned(changed.into_iter().collect()),
        })
    }

    fn held(&self, reader: &FolderReader, loader: &dyn TableLoader, path: &str) -> Option<HeldRow> {
        let file = (loader.name(), path.to_owned());
        let held = self.rows.get(&file).cloned();
        held.or_else(|| held_in(self.loaded.as_ref()?, reader, loader, path))
    }
}

/// The row at `path` as `loaded` holds it, where that is read of its files as the folder of `reader`
/// had them and not of what stood in for them.
fn held_in(
    loaded: &TakenIn,
    reader: &FolderReader,
    loader: &dyn TableLoader,
    path: &str,
) -> Option<HeldRow> {
    if loaded.earlier().stood_in().contains(path) {
        return None;
    }
    let StoodRow {
        row,
        names,
        changed,
    } = loaded.stood(reader.scope(), loader, path)?;
    let read = ReadRow {
        path: path.to_owned(),
        row_type: loader.row_type(),
        row,
    };
    Some(HeldRow {
        whole: WholeRow { read, names },
        changed: changed.iter().cloned().collect(),
    })
}
