//! What is taken in from the content an earlier load of the same folder made, so that only the files
//! that differ are read again, and what rests on them.

use std::any::Any;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use imbl::{OrdMap, OrdSet, ordmap, ordset};

use super::bundle::StoodRow;
use super::called::ThingNames;
use super::files::{FileShape, Listing, RULES_FILE, SETTINGS_FILE, default_file, fields_file};
use super::id::{ContentScope, with_content};
use super::identity::{Header, read_header};
use super::load::{
    ContentFolder, ContentRegistry, FileKey, Judged, SettingsLoader, TableLoader, contents_of,
    settings_key,
};
use super::named::{RowNames, RowsRead};
use super::rows::{ListedNames, row_lists};
use super::table::Content;

/// The content an earlier load of a folder made, beside what differs in the folder since.
#[derive(Clone)]
pub(super) struct TakenIn {
    earlier: Content,
    /// Every file that came, went or holds other bytes than it did, and each bundle that a part came
    /// to or went from.
    changed: OrdSet<String>,
    /// Those of them that are read into each thing, its own or ones it is laid over.
    apart: OrdMap<String, OrdSet<String>>,
    /// The files that came or went.
    moved: OrdSet<String>,
}

/// A row as an earlier load read it, and what it names.
pub(super) type KeptRow = (Arc<dyn Any + Send + Sync>, Arc<RowNames>);

impl TakenIn {
    /// What `earlier` tells of the folder as it was made of.
    pub fn unchanged(earlier: Content) -> TakenIn {
        TakenIn {
            earlier,
            changed: OrdSet::new(),
            apart: OrdMap::new(),
            moved: OrdSet::new(),
        }
    }

    /// What `earlier` tells of the folder that holds `listing` now, where the bytes of the files at
    /// `differing` are others than it was made of. None where no load made it.
    pub fn of(
        earlier: &Content,
        listing: &Listing,
        differing: BTreeSet<String>,
    ) -> Option<TakenIn> {
        let was = &earlier.try_built::<RowsRead>()?.listing;
        let mut changed = differing;
        let tables: BTreeSet<&str> = [was, listing]
            .iter()
            .flat_map(|listing| listing.content.keys().copied())
            .collect();
        for table in tables {
            let [was, now] = [was, listing].map(|listing| listing.content.get(table));
            changed.extend(come_or_gone(was, now));
        }
        let defaults = was.defaults.symmetric_difference(&listing.defaults);
        changed.extend(defaults.map(|table| default_file(table)));
        let lone = [
            (SETTINGS_FILE, was.settings != listing.settings),
            (RULES_FILE, was.rules != listing.rules),
        ];
        changed.extend(
            lone.iter()
                .filter(|(_, moved)| *moved)
                .map(|(file, _)| (*file).to_owned()),
        );
        for differs in was.parts.diff(&listing.parts) {
            let (ordmap::DiffItem::Add(bundle, _)
            | ordmap::DiffItem::Remove(bundle, _)
            | ordmap::DiffItem::Update {
                new: (bundle, _), ..
            }) = differs;
            changed.insert(bundle.to_string());
        }
        Some(TakenIn {
            changed: changed.into_iter().collect(),
            moved: come_or_gone(Some(&was.media), Some(&listing.media))
                .into_iter()
                .collect(),
            ..TakenIn::unchanged(earlier.clone())
        })
    }

    /// This once the files read into each thing `apart` changed too, and those `moved` came or went.
    pub fn with_changed<'f>(
        &self,
        apart: impl IntoIterator<Item = (String, &'f String)>,
        moved: OrdSet<String>,
    ) -> TakenIn {
        let mut taken = self.clone();
        for (thing, file) in apart {
            taken.changed.insert(file.clone());
            taken.apart.entry(thing).or_default().insert(file.clone());
        }
        taken.moved = taken.moved.union(moved);
        taken
    }

    /// The content that was made.
    pub fn earlier(&self) -> &Content {
        &self.earlier
    }

    /// The things that `file` was read into.
    pub fn read_from(&self, registry: &ContentRegistry, file: &str) -> Vec<String> {
        let read = self.earlier.try_built::<RowsRead>();
        read.map_or_else(Vec::new, |read| {
            contents_of(registry, &read.listing, &read.scope, file)
        })
    }

    /// How the row at `path` stood, with the files read into it that changed since, or that read
    /// otherwise among the files of `scope`. None for one of a list that is any of that.
    pub fn stood(
        &self,
        scope: &ContentScope,
        loader: &dyn TableLoader,
        path: &str,
    ) -> Option<StoodRow<'static>> {
        let read = self.earlier.try_built::<RowsRead>()?;
        let file = (loader.name(), path.to_owned());
        // How a row that a list keeps reads rests on all that the list names.
        let (read_with, apart) = match loader.shape() {
            FileShape::Row => (file, self.apart.get(RULES_FILE)),
            FileShape::RowOf(_) => {
                let keeper = read.names_of(&file)?.keeper(loader.shape())?.clone();
                let apart = self.apart.get(&keeper.1);
                (keeper, apart)
            }
            _ => (file, self.apart.get(path)),
        };
        let names = read.names_of(&read_with)?;
        let scopes = (&read.scope, scope);
        let mut changed = files_otherwise(&read_with, &names, scopes, &self.moved);
        changed.extend(apart.into_iter().flatten().cloned());
        if loader.shape().is_row() && !changed.is_empty() {
            return None;
        }
        Some(StoodRow {
            row: self.earlier.read_row(loader.row_type(), path)?,
            names,
            changed: Cow::Owned(changed),
        })
    }

    /// What the row of `file` names, where all of it is what it was among the files of `scope`.
    fn names(&self, scope: &ContentScope, file: &FileKey) -> Option<Arc<RowNames>> {
        let read = self.earlier.try_built::<RowsRead>()?;
        let names = read.names_of(file)?;
        let otherwise = files_otherwise(file, &names, (&read.scope, scope), &self.moved);
        otherwise.is_empty().then_some(names)
    }

    fn read(&self) -> &RowsRead {
        self.earlier.built::<RowsRead>()
    }

    /// What the content file at `path` in `folder` states beside its type's own fields.
    pub fn header(&self, folder: &dyn ContentFolder, path: &str) -> Header {
        let stands = !self.changed.contains(&fields_file(path));
        let known = || self.read().scope.header_at(path);
        let known = stands.then(known).flatten();
        known.unwrap_or_else(|| read_header(folder, path))
    }

    /// What the lists of `folder`, which holds `listing`, name their rows.
    pub fn listed(
        &self,
        registry: &ContentRegistry,
        folder: &dyn ContentFolder,
        listing: &Listing,
    ) -> ListedNames {
        let changed: Vec<String> = self.changed.iter().cloned().collect();
        let known = ListedNames::in_scope(registry, &self.read().scope);
        known.with(ListedNames::read_again(
            registry,
            (None, folder),
            listing,
            &changed,
        ))
    }

    /// What the things of `folder` are called, as they were where their files stand.
    pub fn called(&self, folder: &Arc<dyn ContentFolder>) -> Option<ThingNames> {
        let changed: Vec<String> = self.changed.iter().cloned().collect();
        ContentScope::of(&self.earlier).names_in(folder.clone(), &changed)
    }

    /// `scope`, one of the folder, sharing all with the earlier one that goes by the same in both.
    pub fn sharing(&self, scope: ContentScope) -> ContentScope {
        scope.sharing(&self.read().scope)
    }

    /// The rows that a load of `listing` in `scope` may take in.
    pub fn rows<'t>(
        &self,
        registry: &ContentRegistry,
        listing: &Listing,
        scope: &'t ContentScope,
    ) -> KeptRows<'t> {
        let changed = self.changed.iter();
        let apart = changed.flat_map(|file| {
            let things = contents_of(registry, listing, scope, file).into_iter();
            things.map(move |thing| (thing, file))
        });
        KeptRows {
            before: self.with_changed(apart, OrdSet::new()),
            scope,
        }
    }
}

/// The files of the thing `file`, which names `names`, that read otherwise among the files of `now`
/// than among those of `was`, where those at `moved` came or went since: that of its fields too where
/// what it is laid over goes by something else.
pub(super) fn files_otherwise(
    file: &FileKey,
    names: &RowNames,
    (was, now): (&ContentScope, &ContentScope),
    moved: &OrdSet<String>,
) -> BTreeSet<String> {
    let mut otherwise = names.files_otherwise(&file.1, (was, now), moved);
    let based_on = now.base_of(file);
    if based_on.is_some_and(|base| !was.goes_alike(now, &base)) {
        otherwise.insert(fields_file(&file.1));
    }
    otherwise
}

/// Whether `row`, the one of `file`, reads as it did, as [`files_otherwise`] tells, where a file of
/// another type keeps it in a list: what such a row names is told of its list whole, so it is read by itself.
pub(super) fn of_a_list_reads_alike(
    loader: &dyn TableLoader,
    file: &FileKey,
    row: &dyn Any,
    (was, now): (&ContentScope, &ContentScope),
    moved: &OrdSet<String>,
) -> bool {
    let FileShape::RowOf(_) = loader.shape() else {
        return true;
    };
    let named = loader.named_by(row, was);
    named.is_some_and(|named| files_otherwise(file, &named, (was, now), moved).is_empty())
}

/// The rows a load takes in as they are: those whose own files, and those they are laid over, hold
/// what the earlier load read, and that read as they did.
pub(super) struct KeptRows<'t> {
    before: TakenIn,
    scope: &'t ContentScope,
}

impl KeptRows<'_> {
    /// The content that holds the rows.
    pub fn earlier(&self) -> &Content {
        &self.before.earlier
    }

    /// The row at `path`, where it stands.
    pub fn row(&self, loader: &dyn TableLoader, path: &str) -> Option<KeptRow> {
        let StoodRow {
            row,
            names,
            changed,
        } = self.before.stood(self.scope, loader, path)?;
        (changed.is_empty() && self.names_well(&names)).then_some((row, names))
    }

    /// Whether the earlier load told all that reading a row of `loader` anew does, where that holds it to
    /// the `thorough` checks of its parts or doesn't.
    pub fn told_all(&self, loader: &dyn TableLoader, thorough: bool) -> bool {
        !thorough || loader.parts().is_empty() || self.before.earlier.has_built::<Judged>()
    }

    /// How the thing at `path`, a file of which changed, stood: none where reading the others anew
    /// tells something of them.
    pub fn stood(&self, loader: &dyn TableLoader, path: &str) -> Option<StoodRow<'static>> {
        let stood = self.before.stood(self.scope, loader, path)?;
        (stood.names.told.is_empty() && self.names_well(&stood.names)).then_some(stood)
    }

    /// Every row the rules list, each with the name of its type and its word, where all of them stand.
    pub fn rules(&self, registry: &ContentRegistry) -> Option<Vec<(FileKey, KeptRow)>> {
        if self.before.changed.contains(RULES_FILE) {
            return None;
        }
        let listed = row_lists(registry).flat_map(|loader| {
            let words = self.scope.files_of_type(loader.row_type());
            let words = words.into_iter().flat_map(|words| words.paths().iter());
            words.map(move |word| {
                let row = self.row(loader, word)?;
                Some(((loader.name(), word.clone()), row))
            })
        });
        listed.collect()
    }

    /// The row of a list that `file` is, as it stood, where `row`, read of it now, holds the same.
    pub fn alike(
        &self,
        loader: &dyn TableLoader,
        file: &FileKey,
        row: &dyn Any,
        names: Option<&RowNames>,
    ) -> Option<Arc<dyn Any + Send + Sync>> {
        let was = self.names(file)?;
        if names.is_some_and(|names| !names.alike(&was)) {
            return None;
        }
        let stood = self.before.earlier.read_row(loader.row_type(), &file.1)?;
        let known = &self.before.read().scope;
        let scopes = (known, self.scope);
        if !of_a_list_reads_alike(loader, file, stood.as_ref(), scopes, &self.before.moved) {
            return None;
        }
        let written = |row: &dyn Any| loader.to_json(row).ok();
        let (alike, _) = with_content(self.scope.clone(), || {
            let now = written(row);
            now.is_some() && now == written(stood.as_ref())
        });
        alike.then_some(stood)
    }

    /// The content that holds the settings as their file has them, and what they name, where they
    /// stand.
    pub fn settings(&self) -> Option<(&Content, Arc<RowNames>)> {
        if self.before.apart.contains_key(SETTINGS_FILE) {
            return None;
        }
        Some((&self.before.earlier, self.names(&settings_key())?))
    }

    /// The content that holds the settings as `settings` do, read of their file now with `names`.
    pub fn settings_alike(
        &self,
        loader: &dyn SettingsLoader,
        settings: &dyn Any,
        names: &RowNames,
    ) -> Option<&Content> {
        let was = self.names(&settings_key())?;
        let earlier = &self.before.earlier;
        let (alike, _) = with_content(self.scope.clone(), || {
            let now = loader.to_json(settings).ok();
            now.is_some() && now == loader.earlier(earlier)
        });
        (alike && names.alike(&was)).then_some(earlier)
    }

    /// What the row of `file` names, where all of it is what it was.
    fn names(&self, file: &FileKey) -> Option<Arc<RowNames>> {
        let names = self.before.names(self.scope, file)?;
        self.names_well(&names).then_some(names)
    }

    /// Whether every text of a row that names `names` tells of what is there: a load tells of any other
    /// again.
    fn names_well(&self, names: &RowNames) -> bool {
        let mut things = names.texts().map(|(thing, _)| thing);
        things.all(|thing| self.scope.called(thing).1.is_none())
    }
}

/// Each path that one of `was` and `now` alone holds.
fn come_or_gone(was: Option<&OrdSet<Arc<str>>>, now: Option<&OrdSet<Arc<str>>>) -> Vec<String> {
    let none = OrdSet::new();
    let (was, now) = (was.unwrap_or(&none), now.unwrap_or(&none));
    let differing = was.diff(now).map(|differs| match differs {
        ordset::DiffItem::Add(path) | ordset::DiffItem::Remove(path) => path.to_string(),
    });
    differing.collect()
}
