//! Loading a game that is still being made. A thing that lacks a value has no row, and one new
//! creature without a look must not empty the area it stands in: such a thing is read as it last
//! was when whole, or else without the least in it that holds what lacks, as the line of a list,
//! or where nothing less than the whole of it lacks, the game is read without it and without
//! whatever names it, but for a text, which says its name in words.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::Arc;

use serde_json::{Map, Value};

use super::based::Laid;
use super::files::{
    FileShape, RULES_FILE, SETTINGS, SETTINGS_FILE, default_file, fields_file, fields_text,
    with_fields, without_extension,
};
use super::id::{ContentScope, with_content};
use super::identity::{Filed, read_header};
use super::load::{
    ContentFolder, ContentRegistry, FileHash, FileKey, FileVersion, FolderEntry, KeptFrom,
    LoadPurpose, Stance, TableLoader, WithoutLines, load_folder, within,
};
use super::reader::FolderReader;
use super::report::{ContentProblem, LoadError, LoadReport, MISSING_FILE, Weight};
use super::rows::{row_at, row_pointer, rules_with, words_in};
use super::rule_lists::RuleLists;
use super::table::Content;
use super::text::{ThingRef, with_references};
use crate::core::work::OffFrame;

/// Loads the game in `folder` for whoever makes it, as [`super::load_again`] does for whoever plays
/// it: what the game still lacks doesn't keep it from loading, and [`Content::gaps`] tells it. What
/// a type's default file lacks is read as `spare`, another default file of the type, states it.
/// Whether the game loads, and all that is told of it, hangs on its files alone, never on what it was
/// `before`: whoever opens it next finds it so.
pub fn load_making(
    registry: &'static ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    before: MadeBefore,
    spare: SpareDefault,
    off: &OffFrame,
) -> Result<Content, LoadReport> {
    let making = Making {
        registry,
        outcome,
        purpose,
        before,
        spare,
        faults: Faults::Refuse,
        off,
    };
    making.load(folder)
}

/// What whoever makes a game holds of it from before its files changed.
#[derive(Clone, Default)]
pub struct MadeBefore {
    /// What an earlier load of the same folder made, whose rows are taken in where they still hold
    /// alike.
    pub loaded: Option<Content>,
    /// The game as it stood last: what a thing that lacks a value since is read as it was in, and
    /// what was worked out since the earlier load is taken in from.
    pub held: Option<Content>,
    /// What the files that are there go by for as long as the game is worked on.
    pub ids: Option<ContentScope>,
}

/// Loads the game in `folder` as far as it reads, where [`load_making`] refuses it: without each
/// thing something is wrong with, and without whatever names one, so its maker can open it and
/// mend them. Refused still where what is wrong is no thing of the game's, as where its settings
/// don't read.
pub fn load_around(
    registry: &'static ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    outcome: &str,
    purpose: LoadPurpose,
    spare: SpareDefault,
    off: &OffFrame,
) -> Result<Content, LoadReport> {
    let making = Making {
        registry,
        outcome,
        purpose,
        before: MadeBefore::default(),
        spare,
        faults: Faults::Around,
        off,
    };
    making.load(folder)
}

/// How a load for whoever makes a game takes what is wrong with a thing of it, beyond what the
/// thing lacks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Faults {
    /// The game doesn't load.
    Refuse,
    /// The game is read without the thing.
    Around,
}

struct Making<'t> {
    registry: &'static ContentRegistry,
    outcome: &'t str,
    purpose: LoadPurpose,
    before: MadeBefore,
    spare: SpareDefault,
    faults: Faults,
    off: &'t OffFrame,
}

impl Making<'_> {
    fn load(&self, folder: Arc<dyn ContentFolder>) -> Result<Content, LoadReport> {
        let around = self.faults == Faults::Around;
        let read = |folder, stance| {
            load_folder(
                self.registry,
                folder,
                self.outcome,
                (self.purpose, stance),
                &self.before,
                self.off,
            )
        };
        let load = |folder| read(folder, Stance::StoodIn);
        let mut first = match read(folder.clone(), Stance::Making) {
            Ok(content) => return Ok(content),
            Err(kept) if !around && (kept.gapped.is_empty() || !kept.report.errors.is_empty()) => {
                return Err(told_with(kept.report, &kept.gaps, &[]));
            }
            Err(kept) => kept,
        };
        let mut gaps = first.gaps.clone();
        let lacking = gaps
            .iter()
            .filter_map(|gap| self.registry.default_of(&gap.file));
        let lacking: BTreeSet<&str> = lacking.collect();
        let mut reader = FolderReader::new(self.registry, folder.clone());
        let whole = whole_defaults(&reader, lacking, self.spare);
        if !whole.is_empty() {
            let defaults: Vec<String> = whole.keys().cloned().collect();
            let completed: Arc<dyn ContentFolder> =
                Arc::new(PatchedFolder::over(folder.clone(), whole));
            match load(completed.clone()) {
                Ok(content) => {
                    let content = still_lacking(&content, &gaps, |_| false);
                    return Ok(content.standing_in(defaults.into_iter().collect()));
                }
                // The spare may name what only the game it is from has: then nothing is taken
                // from it.
                Err(kept)
                    if kept
                        .report
                        .errors
                        .iter()
                        .any(|error| defaults.contains(&error.file)) => {}
                Err(kept)
                    if around || (kept.report.errors.is_empty() && !kept.gapped.is_empty()) =>
                {
                    reader = reader.reading(completed, &defaults);
                    add_gaps(&mut gaps, &kept.gaps, |gap| defaults.contains(&gap.file));
                    first = kept;
                }
                Err(_) => {}
            }
        }
        // What the game was before says nothing of what opening it finds: it only has more of it to
        // look at meanwhile.
        let afresh = self.stand_in((reader.again(), None), &first, gaps.clone(), &load)?;
        let Some(held) = self.before.held.clone() else {
            return Ok(afresh);
        };
        let held = self.stand_in((reader, Some(held)), &first, gaps, &load);
        Ok(held.map_or_else(|_| afresh.clone(), |held| held.of_files_held_as(&afresh)))
    }

    /// The game `reader` reads, which `first` kept from loading for its `gaps`, with something else
    /// in the place of what lacks a value: a thing as it last was in `held`, or less of it or none.
    fn stand_in(
        &self,
        (reader, held): (FolderReader, Option<Content>),
        first: &KeptFrom,
        mut gaps: Vec<LoadError>,
        load: &impl Fn(Arc<dyn ContentFolder>) -> Result<Content, Box<KeptFrom>>,
    ) -> Result<Content, LoadReport> {
        let around = self.faults == Faults::Around;
        let naming = naming_each(each_named(&first.names));
        let mut standing = StandingIn::new(reader, held, naming);
        standing.around = around;
        let mut last: Option<Box<KeptFrom>> = None;
        loop {
            let kept = last.as_deref().unwrap_or(first);
            let faulty = standing.answer(&kept.gapped, &kept.report.errors);
            standing.stand_in(faulty, &kept.gaps);
            if around {
                standing.settings_without(kept);
            }
            // Each turn stands in for a file more or takes more out of one, so what the game holds
            // bounds the turns.
            if !standing.settle() {
                // A file nothing stands in for is there, and lacks only what is told of it.
                let mut report = kept.report.clone();
                report.errors.retain(|error| !standing.stands_in_for(error));
                return Err(told_with(report, &kept.gaps, &gaps));
            }
            match load(Arc::new(standing.folder.clone())) {
                Ok(content) => {
                    let stood_in = |error: &LoadError| standing.stands_in_for(error);
                    let content = still_lacking(&content, &gaps, stood_in);
                    return Ok(content.standing_in(standing.things()));
                }
                Err(kept) => {
                    add_gaps(&mut gaps, &kept.gaps, |gap| standing.stands_in_for(gap));
                    last = Some(kept);
                }
            }
        }
    }
}

/// `content`, read with something else in place of what lacks `gaps`, as that of a game that lacks
/// them and what only the whole of it told: all but what is told of what `stands_in`.
fn still_lacking(
    content: &Content,
    gaps: &[LoadError],
    stands_in: impl Fn(&LoadError) -> bool,
) -> Content {
    let mut lacking = gaps.to_vec();
    add_gaps(&mut lacking, content.gaps(), stands_in);
    lacking.sort_by_key(place_of);
    content.with_gaps(lacking)
}

/// Adds to `gaps` those of `told`, the gaps of a later load, it doesn't have yet, but for what is
/// told of what `stands_in`.
fn add_gaps(gaps: &mut Vec<LoadError>, told: &[LoadError], stands_in: impl Fn(&LoadError) -> bool) {
    let known: HashSet<(String, String)> = gaps.iter().map(place_of).collect();
    let more = told.iter();
    let more = more.filter(|gap| !stands_in(gap) && !known.contains(&place_of(gap)));
    gaps.extend(more.cloned());
}

fn place_of(gap: &LoadError) -> (String, String) {
    (gap.file.clone(), gap.at.pointer().to_owned())
}

/// The bytes of another default file of a type, where there is one.
pub type SpareDefault = fn(&str) -> Option<&'static [u8]>;

/// The default files of those of the types `lacking` that lack a value there, with what each lacks
/// as `spare` states it.
pub(super) fn whole_defaults(
    reader: &FolderReader,
    lacking: BTreeSet<&str>,
    spare: SpareDefault,
) -> BTreeMap<String, Arc<[u8]>> {
    let whole = lacking.into_iter().filter_map(|table| {
        let whole = reader.completed_default(table, spare(table)?)?;
        Some((default_file(table), Arc::from(whole)))
    });
    whole.collect()
}

/// The files that name each file, where `names` tells of a file and one it names.
pub(super) fn naming_each<'n>(
    names: impl IntoIterator<Item = (&'n FileKey, &'n FileKey)>,
) -> HashMap<FileKey, Vec<FileKey>> {
    let mut named_by: HashMap<FileKey, Vec<FileKey>> = HashMap::new();
    for (file, named) in names {
        let by = named_by.entry(named.clone()).or_default();
        by.push(file.clone());
    }
    named_by
}

/// Each file `names` tells of with each it names.
pub(super) fn each_named(
    names: &HashMap<FileKey, Vec<FileKey>>,
) -> impl Iterator<Item = (&FileKey, &FileKey)> {
    (names.iter()).flat_map(|(file, named)| named.iter().map(move |named| (file, named)))
}

/// `report`, of a game nothing could stand in for, with all the game lacks: its `gaps` where any are
/// told, and otherwise those `found` with what is wrong.
fn told_with(mut report: LoadReport, found: &[LoadError], gaps: &[LoadError]) -> LoadReport {
    let lacking = if gaps.is_empty() { found } else { gaps };
    report.errors.extend(lacking.iter().cloned());
    report
}

/// A game's folder with something else in place of the files that lack a value.
pub(super) struct StandingIn {
    registry: &'static ContentRegistry,
    folder: PatchedFolder,
    /// What reads the folder as nothing stands in it.
    stated: FolderReader,
    /// What reads the folder as it was before `unread` tells of it.
    reader: FolderReader,
    /// The files other bytes stand in for since, or that were left out.
    unread: Vec<String>,
    /// The rows taken out of the rules, and those that went with the file of their list.
    rows_out: HashSet<FileKey>,
    /// The game a thing is read as it last was in.
    held: Option<Content>,
    /// The files that name each file.
    named_by: HashMap<FileKey, Vec<FileKey>>,
    /// The files read as they last were when whole.
    kept: HashSet<FileKey>,
    /// The files read without what names a file left out.
    pruned: HashSet<FileKey>,
    /// Every file read as anything but what its folder holds.
    touched: HashSet<FileKey>,
    /// What changed since [`StandingIn::settle`] last ran.
    changed: bool,
    /// The files that name a file left out, still to be read without it.
    naming: BTreeSet<FileKey>,
    /// Whether the game is read without a thing something is wrong with, as it is without one
    /// that lacks a value.
    around: bool,
}

impl StandingIn {
    /// The folder `stated` reads, `named_by` telling the files that name each of its files.
    pub fn new(
        stated: FolderReader,
        held: Option<Content>,
        named_by: HashMap<FileKey, Vec<FileKey>>,
    ) -> StandingIn {
        StandingIn {
            registry: stated.registry,
            folder: PatchedFolder {
                under: stated.folder.clone(),
                left_out: HashSet::new(),
                patched: BTreeMap::new(),
            },
            reader: stated.again(),
            stated,
            unread: Vec::new(),
            rows_out: HashSet::new(),
            held,
            named_by,
            kept: HashSet::new(),
            pruned: HashSet::new(),
            touched: HashSet::new(),
            changed: false,
            naming: BTreeSet::new(),
            around: false,
        }
    }

    /// What reads the folder as it stands.
    pub fn reader(&mut self) -> &FolderReader {
        let changed = std::mem::take(&mut self.unread);
        if !changed.is_empty() {
            self.reader = self.reader.reading(Arc::new(self.folder.clone()), &changed);
        }
        &self.reader
    }

    /// Every thing the game is read without, or read as anything but what its files hold, by its
    /// path: the rules for a row of theirs.
    pub fn things(&self) -> BTreeSet<String> {
        let touched = self.touched.iter().chain(&self.rows_out);
        let touched = touched.filter_map(|file| self.registry.thing_of(file));
        touched
            .map(str::to_owned)
            .chain(self.folder.left_out.iter().cloned())
            .collect()
    }

    /// Every file that other bytes stand in for.
    pub fn rewritten(&self) -> impl Iterator<Item = &String> {
        self.folder.patched.keys()
    }

    /// Whether the game is read without the file of the thing at `path`.
    pub fn is_left_out(&self, path: &str) -> bool {
        self.folder.left_out.contains(path)
    }

    /// The content file or the row of the rules that `error` is in.
    fn thing_of(&self, error: &LoadError) -> Option<FileKey> {
        if error.file == RULES_FILE {
            return row_at(self.registry, &self.folder, error.at.pointer());
        }
        let file = error.file.as_str();
        let path = self.registry.bundle_of(file).map_or(file, |(path, _)| path);
        let table = super::files::table_of(path)?;
        let loader = self.registry.loader_named(table)?;
        Some((loader.name(), path.to_owned()))
    }

    /// Whether `error` is told of what stands in for a file.
    fn stands_in_for(&self, error: &LoadError) -> bool {
        self.thing_of(error)
            .is_some_and(|file| self.touched.contains(&file))
    }

    /// Has each of the things `files` read as it last was when whole, or without what in it lacks
    /// a value, or the game read without it. `told` is what the load found any of them to lack.
    pub fn stand_in(&mut self, mut files: Vec<FileKey>, told: &[LoadError]) {
        files.retain(|file| !self.is_out(file));
        let files = self.named_first(files);
        self.pin_followers(&files);
        for file in files {
            if !self.as_it_last_was(&file) {
                if file.0 == SETTINGS {
                    continue;
                }
                if !self.without_what_lacks(&file, told) {
                    self.leave_out(&file);
                }
            }
            self.changed = true;
            self.touched.insert(file);
        }
    }

    /// `files`, each after those of them it names, since what stands in for a file hangs on what
    /// stands where it names something. No order answers that for files that name each other, and
    /// theirs only has to be the same every time, for the same game to load alike.
    fn named_first(&self, files: Vec<FileKey>) -> Vec<FileKey> {
        let mut names: BTreeMap<&FileKey, usize> = files.iter().map(|file| (file, 0)).collect();
        let naming = |file: &FileKey| self.named_by.get(file).into_iter().flatten();
        for named in &files {
            for file in naming(named).filter(|file| *file != named) {
                if let Some(names) = names.get_mut(file) {
                    *names += 1;
                }
            }
        }
        let mut next: BTreeSet<(usize, &FileKey)> =
            names.iter().map(|(file, names)| (*names, *file)).collect();
        let mut ordered = Vec::with_capacity(files.len());
        while let Some((_, named)) = next.pop_first() {
            names.remove(named);
            ordered.push(named.clone());
            for file in naming(named) {
                if let Some((file, left)) = names.get_key_value(file).map(|(f, n)| (*f, *n)) {
                    next.remove(&(left, file));
                    next.insert((left - 1, file));
                    names.insert(file, left - 1);
                }
            }
        }
        ordered
    }

    /// Has `file` read as it was when the game last loaded, where it was whole then and still
    /// reads so among the files as they stand: what it named may be gone since.
    fn as_it_last_was(&mut self, file: &FileKey) -> bool {
        if self.kept.contains(file) {
            return false;
        }
        let Some(own) = self.held_fields(file) else {
            return false;
        };
        let listed = self.is_listed(file);
        let part = match file.0 {
            SETTINGS => SETTINGS_FILE.to_owned(),
            _ if listed => RULES_FILE.to_owned(),
            _ => fields_file(&file.1),
        };
        let before = self.folder.patched.get(&part).cloned();
        if listed {
            self.relist(file, Some(own));
        } else {
            self.restate(file, own);
        }
        let loader = self.registry.loader_named(file.0);
        let reads = loader.is_none_or(|loader| self.errors_of(loader, &file.1).is_empty());
        if reads {
            self.kept.insert(file.clone());
        } else {
            self.put_back(part, before);
        }
        reads
    }

    /// Has the game read without `file`, and marks what names it to be read without that.
    fn leave_out(&mut self, file: &FileKey) {
        if self.is_listed(file) {
            self.relist(file, None);
            self.rows_out.insert(file.clone());
        } else {
            self.unread.extend(self.stated.listing().files_of(&file.1));
            self.folder.left_out.insert(file.1.clone());
        }
        let naming = self.named_by.get(file).into_iter().flatten();
        let naming: Vec<FileKey> = naming
            .filter(|naming| !self.is_row_of(naming, file))
            .cloned()
            .collect();
        self.naming.extend(naming);
        self.rows_gone(file, |_, _| false);
    }

    /// Whether `row` is a row of the list the file `list` keeps.
    fn is_row_of(&self, row: &FileKey, list: &FileKey) -> bool {
        self.registry.shape_of(row.0) == Some(FileShape::RowOf(list.0))
    }

    /// Marks what names a row of the list the file `list` keeps to be read without that, for each
    /// row that `stays`, asked by its type and its word, denies.
    fn rows_gone(&mut self, list: &FileKey, stays: impl Fn(&str, &str) -> bool) {
        let rows = self.named_by.get(list).into_iter().flatten();
        let gone: Vec<FileKey> = rows
            .filter(|row| self.is_row_of(row, list) && !stays(row.0, &row.1))
            .filter(|row| !self.rows_out.contains(*row))
            .cloned()
            .collect();
        for row in gone {
            let naming = self.named_by.get(&row).into_iter().flatten().cloned();
            self.naming.extend(naming);
            self.rows_out.insert(row);
        }
    }

    fn is_listed(&self, file: &FileKey) -> bool {
        self.registry.shape_of(file.0) == Some(FileShape::Row)
    }

    fn is_out(&self, file: &FileKey) -> bool {
        self.rows_out.contains(file) || self.folder.left_out.contains(&file.1)
    }

    /// Has the rules read with `own` as the fields of the row `file`, or without the row.
    fn relist(&mut self, file: &FileKey, own: Option<Value>) {
        if let Some(rules) = rules_with(self.registry, &self.folder, file, own) {
            self.patch(RULES_FILE, &rules);
        }
    }

    /// Has the file `file` read with `own` as its fields.
    fn restate(&mut self, (table, path): &FileKey, own: Value) {
        if *table == SETTINGS {
            self.patch(SETTINGS_FILE, &own);
            return;
        }
        let identity = read_header(self.folder.under.as_ref(), path).id;
        let identity = identity.unwrap_or_else(|| path.clone());
        let filed = Filed::of(path, &identity, None, own);
        let own = serde_json::to_value(&filed).unwrap_or_default();
        self.patch(&fields_file(path), &own);
    }

    /// Has each thing based on one of `files` read as it is laid now, whatever stands in for that.
    fn pin_followers(&mut self, files: &[FileKey]) {
        for (table, path) in files {
            let reader = self.reader();
            let Some(names) = reader.scope().files_named(table) else {
                continue;
            };
            let alone = |follower: &str| Some((follower.to_owned(), reader.alone(follower)?));
            let followers: Vec<(String, Vec<u8>)> =
                names.based_on(path).filter_map(alone).collect();
            for (follower, bytes) in followers {
                self.put(fields_file(&follower), bytes.into());
                self.touched.insert((table, follower));
            }
        }
    }

    /// The fields of `file` as the game held last has it.
    fn held_fields(&self, (table, path): &FileKey) -> Option<Value> {
        let held = self.held.as_ref()?;
        let (row, _) = with_content(ContentScope::of(held), || {
            if *table == SETTINGS {
                return self.registry.settings_loader()?.earlier(held);
            }
            let loader = self.registry.loader_named(table)?;
            let row = held.read_row(loader.row_type(), path)?;
            loader.to_json(row.as_ref()).ok()
        });
        let row = row?;
        // What the type leaves out of its row is a statement over a default file that has it.
        let default = self.folder.read(&default_file(table)).ok();
        let default = default.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        Some(match (row, default) {
            (Value::Object(row), Some(Value::Object(default))) => {
                let lays = self.registry.lays(table)?;
                let lower = Laid {
                    value: default,
                    ..Laid::default()
                };
                Value::Object(lays.own_after(&Map::new(), &lower, None, &row))
            }
            (row, _) => row,
        })
    }

    /// Reads every file that names one left out without what names it, or leaves it out too, and
    /// tells whether anything changed since this last ran.
    pub fn settle(&mut self) -> bool {
        while !self.naming.is_empty() {
            let mut naming = std::mem::take(&mut self.naming);
            naming.retain(|file| !self.is_out(file) && !self.prune(file));
            self.stand_in(naming.into_iter().collect(), &[]);
        }
        std::mem::take(&mut self.changed)
    }

    /// Has the files read without what names one left out read without what `errors` find wrong with
    /// the rest of them too: a list that lost its last can break a rule of its type by being empty.
    /// Gives those of them nothing less than the whole of answers for, the `gapped`, whatever
    /// else is wrong with what stands in for a file, and each file as its folder holds it that
    /// something is wrong with, where the game is read around those.
    pub fn answer(&mut self, gapped: &HashSet<FileKey>, errors: &[LoadError]) -> Vec<FileKey> {
        let mut faulty = gapped.clone();
        let mut wrong: BTreeMap<(FileKey, &str), BTreeSet<String>> = BTreeMap::new();
        for error in errors {
            let Some(file) = self.thing_of(error) else {
                continue;
            };
            if faulty.contains(&file) || self.say_in_words(&file, error) {
                continue;
            }
            if !self.touched.contains(&file) {
                if self.around {
                    faulty.insert(file);
                }
                continue;
            }
            match self
                .json(&error.file)
                .filter(|_| self.pruned.contains(&file))
            {
                Some(value) => {
                    let part = wrong.entry((file, &error.file)).or_default();
                    part.insert(least_there(&value, error.at.pointer()).to_owned());
                }
                None => {
                    faulty.insert(file);
                }
            }
        }
        for ((file, part), cuts) in wrong {
            let loader = self.registry.loader_named(file.0);
            if !loader.is_some_and(|loader| self.take_out(loader, &file, part, cuts, &[])) {
                faulty.insert(file);
            }
        }
        faulty.into_iter().collect()
    }

    /// Has the text of `file` that `error` is in say each thing left out by the words players read
    /// for it, where `error` is that it names one.
    fn say_in_words(&mut self, file: &FileKey, error: &LoadError) -> bool {
        if !self.names_left_out(error) {
            return false;
        }
        let Some(mut value) = self.json(&error.file) else {
            return false;
        };
        let Some(Value::String(text)) = value.pointer_mut(error.at.pointer()) else {
            return false;
        };
        let said = with_references(text, |thing| {
            let words = || self.stated.scope().read_text(&thing.written());
            self.leaves_out(thing).then(words)
        });
        if said == *text {
            return false;
        }
        *text = said;
        self.patch(&error.file, &value);
        self.touched.insert(file.clone());
        self.changed = true;
        true
    }

    fn leaves_out(&self, thing: &ThingRef) -> bool {
        let row = |(table, word): &FileKey| thing.of_rules() == Some((*table, word.as_str()));
        self.folder.left_out.contains(&thing.path) || self.rows_out.iter().any(row)
    }

    /// Has the game's settings read without what `kept` tells is wrong with them or lacking in
    /// them, each time the least of them that is there, so that what the starter's settings state
    /// stands in for it. Settings that don't read at all are left: nothing else states which
    /// version of the shapes the game's files are in.
    fn settings_without(&mut self, kept: &KeptFrom) {
        let Some(whole) = self.json(SETTINGS_FILE) else {
            return;
        };
        let told = kept.report.errors.iter().chain(&kept.gaps);
        let cuts: BTreeSet<&str> = told
            .filter(|error| error.file == SETTINGS_FILE)
            .map(|error| least_there(&whole, error.at.pointer()))
            .filter(|cut| !cut.is_empty())
            .collect();
        if cuts.is_empty() {
            return;
        }
        let without = WithoutLines::of(&whole, cuts);
        self.patch(SETTINGS_FILE, &without.value);
        self.touched.insert((SETTINGS, SETTINGS_FILE.to_owned()));
        self.changed = true;
    }

    /// Takes out of `file` whatever names a file left out: the least that leaves a file its type
    /// reads, though what lies alike in it goes alike. Fails where there is nothing less than the
    /// whole of it.
    fn prune(&mut self, file: &FileKey) -> bool {
        self.take_out_each(file, Self::names_left_out).is_some()
    }

    /// Takes out of `file` what in it lacks a value, as [`StandingIn::prune`] takes out what names
    /// a file left out: a quest stays, less the goal that lost its creature, and whatever names
    /// the quest stays as it is. Fails where nothing less than the whole of it lacks, or nothing
    /// in it does.
    fn without_what_lacks(&mut self, file: &FileKey, told: &[LoadError]) -> bool {
        let lacks = |_: &StandingIn, error: &LoadError| error.problem.weight == Weight::Gap;
        match self.take_out_each(file, lacks) {
            Some(0) => self.without_what_is_told(file, told),
            taken => taken.is_some(),
        }
    }

    /// Takes out of `file` what `told`, the gaps of a load, has it lack that it doesn't show by
    /// itself: what only the game around it tells, as a step of what it does that is unfinished.
    fn without_what_is_told(&mut self, file: &FileKey, told: &[LoadError]) -> bool {
        let Some(loader) = self.registry.loader_named(file.0) else {
            return false;
        };
        let of_file = |gap: &&LoadError| self.thing_of(gap).as_ref() == Some(file);
        let own: Vec<&LoadError> = told.iter().filter(of_file).collect();
        let Some(part) = own.first().map(|gap| gap.file.clone()) else {
            return false;
        };
        let there = own.iter().filter(|gap| gap.file == part);
        let cuts = there.map(|gap| gap.at.pointer().to_owned()).collect();
        let errors = self.errors_of(loader, &file.1);
        let taken = self.take_out(loader, file, &part, cuts, &errors);
        if taken {
            self.pruned.insert(file.clone());
        }
        taken
    }

    /// Takes out of `file` whatever its errors that are `wanted` are at, each time the least that
    /// leaves a file its type reads, until none of them is left: how many times it took, or
    /// nothing where there is nothing less than the whole of the file.
    fn take_out_each(
        &mut self,
        file: &FileKey,
        wanted: impl Fn(&StandingIn, &LoadError) -> bool,
    ) -> Option<usize> {
        let loader = self.registry.loader_named(file.0)?;
        let mut taken = 0;
        loop {
            let errors = self.errors_of(loader, &file.1);
            let found: Vec<&LoadError> =
                errors.iter().filter(|error| wanted(self, error)).collect();
            let Some(first) = found.first() else {
                return Some(taken);
            };
            let part = first.file.clone();
            let there = found.iter().filter(|error| error.file == part);
            let cuts = there.map(|error| error.at.pointer().to_owned()).collect();
            if !self.take_out(loader, file, &part, cuts, &errors) {
                return None;
            }
            self.pruned.insert(file.clone());
            taken += 1;
        }
    }

    /// Has `part`, a file of the thing `file`, read without what is at `cuts`, or the least around
    /// each that brings nothing new among the `errors` it has by itself and leaves fewer of them,
    /// or less of the file where it has none.
    fn take_out(
        &mut self,
        loader: &dyn TableLoader,
        file: &FileKey,
        part: &str,
        mut cuts: BTreeSet<String>,
        errors: &[LoadError],
    ) -> bool {
        let Some(whole) = self.json(part) else {
            return false;
        };
        let before = self.folder.patched.get(part).cloned();
        let whole_thing = self.place_of(file).map_or(0, |at| at.len());
        while cuts.iter().all(|cut| cut.len() > whole_thing) {
            let without = WithoutLines::of(&whole, cuts.iter().map(String::as_str));
            self.patch(part, &without.value);
            let left = self.errors_of(loader, &file.1);
            let brought: Vec<&LoadError> = left
                .iter()
                .filter(|left| !errors.iter().any(|error| error.problem == left.problem))
                .collect();
            let less = if errors.is_empty() {
                without.value != whole
            } else {
                left.len() < errors.len()
            };
            if brought.is_empty() && less {
                self.touched.insert(file.clone());
                self.changed = true;
                let folder = self.folder.clone();
                self.rows_gone(file, |table, word| {
                    words_in(&folder, part, table).contains(word)
                });
                return true;
            }
            let at: Vec<String> = brought
                .iter()
                .filter(|error| error.file == part)
                .map(|error| without.was_at(error.at.pointer()))
                .collect();
            let missed: BTreeSet<Vec<&str>> = cuts
                .iter()
                .filter(|cut| at.iter().any(|at| within(cut, at)))
                .map(|cut| likeness(cut))
                .collect();
            cuts = cuts
                .iter()
                .map(|cut| {
                    let stays = !missed.is_empty() && !missed.contains(&likeness(cut));
                    let up = cut.rfind('/').filter(|_| !stays);
                    cut[..up.unwrap_or(if stays { cut.len() } else { 0 })].to_owned()
                })
                .collect();
        }
        self.put_back(part.to_owned(), before);
        false
    }

    /// Where the rules list the row `file`: nowhere for a file of its own.
    fn place_of(&self, file: &FileKey) -> Option<String> {
        let row = self.is_listed(file).then_some(file)?;
        let rules = self.folder.rules();
        Some(row_pointer(row.0, rules.rows(row.0)?.index_of(&row.1)?))
    }

    fn names_left_out(&self, error: &LoadError) -> bool {
        let names_row = |(table, word): &FileKey| {
            let unknown = ContentProblem::unknown_row(table, word, None);
            (&unknown.found, &unknown.expected) == (&error.problem.found, &error.problem.expected)
        };
        let names_file = |path: &String| error.problem.found == format!("{path:?}");
        error.problem.rule == MISSING_FILE
            && (self.folder.left_out.iter().any(names_file) || self.rows_out.iter().any(names_row))
    }

    /// What is wrong with the thing at `path` by itself, among the files as they stand now.
    fn errors_of(&mut self, loader: &dyn TableLoader, path: &str) -> Vec<LoadError> {
        let place = self.place_of(&(loader.name(), path.to_owned()));
        let reader = self.reader();
        if loader.shape() == FileShape::Row {
            let mut errors = reader.rules().errors();
            errors.retain(|error| {
                let at = error.at.pointer();
                place.as_ref().is_some_and(|place| within(at, place))
            });
            return errors;
        }
        let mut errors = reader.parse_in(loader, path, reader.scope()).errors;
        errors.retain(|error| !matches!(error.problem.weight, Weight::Flaw | Weight::Short));
        errors
    }

    fn json(&self, file: &str) -> Option<Value> {
        let text = String::from_utf8(self.folder.read(file).ok()?).ok()?;
        serde_json::from_str(&fields_text(file, &text)).ok()
    }

    fn patch(&mut self, file: &str, value: &Value) {
        let fields = serde_json::to_vec(value).unwrap_or_default();
        let held = self.folder.read(file).unwrap_or_default();
        let held = String::from_utf8_lossy(&held);
        let bytes = with_fields(file, &held, &fields).unwrap_or(fields);
        self.put(file.to_owned(), bytes.into());
    }

    fn put(&mut self, file: String, bytes: Arc<[u8]>) {
        self.unread.push(file.clone());
        self.folder.patched.insert(file, bytes);
    }

    /// Has `file` hold what other bytes stood in for it `before`, or its own where none did.
    fn put_back(&mut self, file: String, before: Option<Arc<[u8]>>) {
        match before {
            Some(bytes) => self.put(file, bytes),
            None => {
                self.folder.patched.remove(&file);
                self.unread.push(file);
            }
        }
    }
}

/// The pointer to the least `value` holds round what `pointer` leads to.
pub(super) fn least_there<'p>(value: &Value, pointer: &'p str) -> &'p str {
    let mut at = pointer;
    while value.pointer(at).is_none() {
        at = at.rsplit_once('/').map_or("", |(holder, _)| holder);
    }
    at
}

/// Where in a file `pointer` leads, whichever line of a list it goes through.
fn likeness(pointer: &str) -> Vec<&str> {
    let steps = pointer.split('/');
    steps
        .map(|step| match step.parse::<usize>() {
            Ok(_) => "",
            Err(_) => step,
        })
        .collect()
}

/// A folder without some of its content, and with other bytes in some of its files.
#[derive(Clone)]
pub(super) struct PatchedFolder {
    under: Arc<dyn ContentFolder>,
    left_out: HashSet<String>,
    patched: BTreeMap<String, Arc<[u8]>>,
}

impl PatchedFolder {
    pub fn over(
        under: Arc<dyn ContentFolder>,
        patched: BTreeMap<String, Arc<[u8]>>,
    ) -> PatchedFolder {
        PatchedFolder {
            under,
            left_out: HashSet::new(),
            patched,
        }
    }

    /// Whether the file or folder at `path` is, or is part of, a thing left out.
    fn leaves_out(&self, path: &str) -> bool {
        let folders = path.match_indices('/').map(|(end, _)| &path[..end]);
        let mut things = folders.chain([path]).chain(without_extension(path));
        !self.left_out.is_empty() && things.any(|thing| self.left_out.contains(thing))
    }
}

/// What reads the folder `reader` does, with each of `things` as it stood when `content` was made
/// of `was`, that folder before.
pub(super) fn standing_as(
    reader: &FolderReader,
    things: &BTreeSet<String>,
    (content, was): (&Content, &dyn ContentFolder),
) -> FolderReader {
    let (folder, listing) = (&reader.folder, reader.listing());
    let known = ContentScope::of(content);
    let is_out = |thing: &&String| {
        let files = super::files::table_of(thing).and_then(|table| known.files_named(table));
        let is_default = reader.registry.default_of(thing).is_some();
        !is_default && files.is_some_and(|files| files.id_at(thing).is_none())
    };
    let (out, stand): (Vec<&String>, Vec<&String>) = things.iter().partition(is_out);
    let files = stand.into_iter().flat_map(|thing| listing.files_of(thing));
    let otherwise = files.filter(|file| was.version(file) != folder.version(file));
    let patched = otherwise.filter_map(|file| Some((file.clone(), was.read(&file).ok()?.into())));
    let folder = PatchedFolder {
        left_out: out.into_iter().cloned().collect(),
        ..PatchedFolder::over(folder.clone(), patched.collect())
    };
    let left_out = folder
        .left_out
        .iter()
        .flat_map(|thing| listing.files_of(thing));
    let otherwise: Vec<String> = left_out.chain(folder.patched.keys().cloned()).collect();
    if otherwise.is_empty() {
        reader.again()
    } else {
        reader.reading(Arc::new(folder), &otherwise)
    }
}

impl ContentFolder for PatchedFolder {
    fn name(&self) -> String {
        self.under.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        let mut entries = self.under.entries(dir);
        entries.retain(|entry| {
            let path = match dir {
                "" => entry.name.clone(),
                dir => format!("{dir}/{}", entry.name),
            };
            !self.leaves_out(&path)
        });
        entries
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        match self.patched.get(file) {
            Some(bytes) => Ok(bytes.to_vec()),
            None => self.under.read(file),
        }
    }

    fn rules(&self) -> Arc<RuleLists> {
        if self.patched.contains_key(RULES_FILE) {
            Arc::new(RuleLists::read(self.read(RULES_FILE)))
        } else {
            self.under.rules()
        }
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        if self.patched.contains_key(file) {
            return None;
        }
        self.under.checked(file)
    }

    fn hash_at_hand(&self, file: &str) -> Option<FileHash> {
        if self.patched.contains_key(file) {
            return None;
        }
        self.under.hash_at_hand(file)
    }

    fn stood_in(&self) -> Vec<String> {
        let mut stood_in = self.under.stood_in();
        stood_in.extend(self.patched.keys().cloned());
        stood_in
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        self.under.checked_parts(bundle, parts)
    }

    fn changed_since_checked(&self) -> Option<Vec<String>> {
        let mut changed = self.under.changed_since_checked()?;
        changed.extend(self.patched.keys().cloned());
        Some(changed)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        match self.patched.get(file) {
            _ if self.leaves_out(file) => None,
            Some(bytes) => Some(FileVersion::of_bytes(bytes)),
            None => self.under.version(file),
        }
    }

    fn held_in_memory(&self, file: &str) -> bool {
        self.patched.contains_key(file) || self.under.held_in_memory(file)
    }
}
