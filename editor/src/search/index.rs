//! What the whole game holds that a search finds, read off the frame and kept up as its files
//! change.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use engine::core::content::{ContentFile, FolderReader, RULES_FILE, table_of};
use engine::core::script::ScriptDef;
use engine::core::work::{WorkKind, WorkStep};
use rayon::prelude::*;
use ui::words;

use super::entries::{FileEntries, Held, searched_files};
use super::matching::{Found, find, folded};
use crate::app::Editor;
use crate::landing::PagePlace;
use crate::names::title_of_file;
use crate::project::{self, Project, ProjectFiles};
use crate::rules;
use crate::schema::SchemaShapes;

static READING: WorkKind = WorkKind::new("Reading what a search finds", WorkStep::Loading);

/// The scripts that run one another a script's owner is looked for through, at most.
const SCRIPTS_THROUGH: usize = 8;

/// What a search finds in the files of a game, as they stood at one moment.
pub(super) struct GameIndex {
    files: ProjectFiles,
    /// By the file each was read from, or the row of the rules.
    entries: BTreeMap<String, Arc<FileEntries>>,
    names: HashMap<String, ShownName>,
    /// The one thing that names each script only one names.
    owners: HashMap<String, String>,
    /// What each thing that is based on another is based on.
    bases: HashMap<String, String>,
    took: Duration,
}

/// What a thing is called on screen, and as it is searched.
#[derive(Clone)]
pub(super) struct ShownName {
    pub name: String,
    pub folded: String,
    /// The name of its file, and its whole path, as they are searched.
    pub file: String,
    pub path: String,
}

impl ShownName {
    pub fn of(path: &str, name: String) -> ShownName {
        ShownName {
            folded: folded(&name),
            file: folded(&title_of_file(path)),
            path: folded(path),
            name,
        }
    }

    /// Where `word` stands in what the thing is called, by its name before its file's.
    pub fn holds(&self, word: &str) -> Option<Found> {
        find(&self.folded, word).or_else(|| find(&self.file, word))
    }
}

impl GameIndex {
    /// What `files` hold, read anew only from the files that changed since `last`.
    fn of(
        files: &ProjectFiles,
        reader: &FolderReader,
        shapes: &SchemaShapes,
        last: Option<&GameIndex>,
    ) -> GameIndex {
        let since = Instant::now();
        let index = files.index();
        let mut entries: BTreeMap<String, Arc<FileEntries>> = searched_files(files, &index)
            .into_par_iter()
            .map(|searched| {
                let before = last.and_then(|last| last.entries.get(&searched.file));
                let entries = match before.filter(|before| before.stand(files)) {
                    Some(before) => before.clone(),
                    None => Arc::new(FileEntries::read(reader, files, shapes, &searched)),
                };
                (searched.file, entries)
            })
            .collect();
        entries.extend(rules_of(files, reader, shapes, last));
        let bases = bases_of(files, reader);
        let names = names_of(files, &bases, &entries);
        let owners = owners_of(&entries);
        GameIndex {
            files: files.clone(),
            entries,
            names,
            owners,
            bases,
            took: since.elapsed(),
        }
    }

    fn told(&self) -> String {
        let count = |of: fn(&FileEntries) -> usize| {
            words::thousands(self.entries.values().map(|entries| of(entries)).sum())
        };
        let files: HashSet<&str> = self
            .entries
            .values()
            .map(|held| held.file.as_str())
            .collect();
        format!(
            "Read what a search finds in {} ms: {} texts and {} rows and steps in {} files",
            self.took.as_millis(),
            count(|entries| entries.texts.len()),
            count(|entries| entries.rows.iter().map(|row| row.alike).sum()),
            words::thousands(files.len()),
        )
    }

    /// What each file that still stands in `files` as it was read holds: what is said of a file
    /// is never of the file as it was.
    pub fn standing<'a>(
        &'a self,
        files: &'a ProjectFiles,
    ) -> impl Iterator<Item = (&'a str, &'a FileEntries)> {
        self.entries
            .values()
            .filter(|entries| entries.stand(files))
            .map(|entries| (entries.file.as_str(), &**entries))
    }

    /// The things whose files changed since they were read, and those based on them, whose names may
    /// be others now.
    pub fn outrun(&self, files: &ProjectFiles) -> HashSet<&str> {
        let changed: HashSet<&str> = self
            .entries
            .values()
            .filter(|entries| !entries.stand(files))
            .map(|entries| entries.thing.as_str())
            .collect();
        let of_changed = self
            .bases
            .iter()
            .filter(|(_, base)| changed.contains(base.as_str()))
            .map(|(thing, _)| thing.as_str());
        let of_changed: Vec<&str> = of_changed.collect();
        changed.into_iter().chain(of_changed).collect()
    }

    /// The rows of the rules, each by its path.
    pub fn listed(&self) -> impl Iterator<Item = &str> {
        let paths = self.entries.keys().map(String::as_str);
        paths.filter(|path| rules::row_of(path).is_some())
    }

    /// Where the rules list the row that goes by `path`.
    pub fn place_in_rules(&self, path: &str) -> Option<PagePlace> {
        let entries = self.entries.get(path)?;
        Some(PagePlace {
            file: entries.file.clone(),
            pointer: entries.at.clone(),
        })
    }

    /// What everything in the game is called, content and media by its path.
    pub fn names(&self) -> &HashMap<String, ShownName> {
        &self.names
    }

    pub fn name_of(&self, path: &str) -> String {
        let named = self.names.get(path).map(|shown| shown.name.clone());
        named.unwrap_or_else(|| title_of_file(path))
    }

    /// Whose the steps of `thing` are: a script's, of the one thing that runs it.
    pub fn owner_of<'a>(&'a self, thing: &'a str) -> &'a str {
        let mut owner = thing;
        for _ in 0..SCRIPTS_THROUGH {
            match self.owners.get(owner) {
                Some(further) => owner = further,
                None => break,
            }
        }
        owner
    }

    pub fn is_of(&self, files: &ProjectFiles) -> bool {
        self.files.revision() == files.revision()
    }
}

fn rules_of(
    files: &ProjectFiles,
    reader: &FolderReader,
    shapes: &SchemaShapes,
    last: Option<&GameIndex>,
) -> Vec<(String, Arc<FileEntries>)> {
    let before = last.into_iter().flat_map(|last| last.entries.values());
    let before: Vec<&Arc<FileEntries>> = before.filter(|held| held.file == RULES_FILE).collect();
    let rows = match before.first() {
        Some(row) if row.stand(files) => before.into_iter().cloned().collect(),
        _ => {
            let read = FileEntries::read_rules(reader, files, shapes);
            read.into_iter().map(Arc::new).collect::<Vec<_>>()
        }
    };
    rows.into_iter()
        .map(|row| (row.thing.clone(), row))
        .collect()
}

fn bases_of(files: &ProjectFiles, reader: &FolderReader) -> HashMap<String, String> {
    let index = files.index();
    let things = index.content.values().flatten();
    things
        .filter_map(|thing| {
            let named = reader.scope().files_named(table_of(thing)?)?;
            Some((thing.clone(), named.base_of(thing)?.to_owned()))
        })
        .collect()
}

fn names_of(
    files: &ProjectFiles,
    bases: &HashMap<String, String>,
    entries: &BTreeMap<String, Arc<FileEntries>>,
) -> HashMap<String, ShownName> {
    let stated: HashMap<&str, &str> = entries
        .values()
        .filter_map(|entries| Some((entries.thing.as_str(), entries.name.as_deref()?)))
        .collect();
    let name_of = |thing: &str| {
        let base = || stated.get(bases.get(thing)?.as_str()).copied();
        let name = stated.get(thing).copied().or_else(base);
        name.map_or_else(|| title_of_file(thing), str::to_owned)
    };
    let index = files.index();
    let content = index.content.values().flatten();
    content
        .chain(&index.media)
        .chain(&index.notes)
        .chain(entries.keys().filter(|path| rules::row_of(path).is_some()))
        .map(|path| (path.clone(), ShownName::of(path, name_of(path))))
        .collect()
}

fn owners_of(entries: &BTreeMap<String, Arc<FileEntries>>) -> HashMap<String, String> {
    let mut owners: HashMap<&str, Option<&str>> = HashMap::new();
    for entries in entries.values() {
        let held = entries.rows.iter().flat_map(|row| &row.holds);
        let scripts = held.filter_map(|held| match held {
            Held::Thing(path) if table_of(path) == Some(ScriptDef::TABLE) => Some(path),
            _ => None,
        });
        for script in scripts.filter(|script| **script != entries.thing) {
            owners
                .entry(script)
                .and_modify(|owner| *owner = owner.filter(|owner| *owner == entries.thing))
                .or_insert(Some(&entries.thing));
        }
    }
    owners
        .into_iter()
        .filter_map(|(script, owner)| Some((script.to_owned(), owner?.to_owned())))
        .collect()
}

/// The index of the open game, and the one being read to take its place.
#[derive(Default)]
pub(super) struct KeptIndex {
    now: Option<Arc<GameIndex>>,
    reading: Option<Arc<Mutex<Option<GameIndex>>>>,
}

impl KeptIndex {
    pub fn get(&self) -> Option<&Arc<GameIndex>> {
        self.now.as_ref()
    }

    /// Whether the files of `project` are all in the index as they stand.
    pub fn is_whole(&self, project: &Project) -> bool {
        let now = self.now.as_ref();
        now.is_some_and(|index| index.is_of(&project.files))
    }

    fn take_read(&mut self) {
        let read = self.reading.as_ref().and_then(|reading| {
            reading
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        if let Some(index) = read {
            self.reading = None;
            self.put(index);
        }
    }

    fn put(&mut self, index: GameIndex) {
        if let Some(last) = self.now.replace(Arc::new(index)) {
            project::drop_in_background(last);
        }
    }
}

/// Takes in what was read since the last frame, and sets the files that changed since reading,
/// off the frame.
pub(super) fn keep_up(editor: &mut Editor) {
    let Editor {
        project: Some(project),
        search,
        shapes,
        output,
        ..
    } = editor
    else {
        return;
    };
    let kept = &mut search.index;
    let first = kept.now.is_none();
    kept.take_read();
    if let (true, Some(now)) = (first, &kept.now) {
        output.say("editor", now.told());
    }
    if kept.reading.is_some() || kept.is_whole(project) {
        return;
    }
    let slot = Arc::new(Mutex::new(None));
    kept.reading = Some(slot.clone());
    let (files, reader) = (project.files.clone(), project.reader());
    let (shapes, last) = (*shapes, kept.now.clone());
    project
        .work
        .spawn_on(project::background(), &READING, move || {
            let read = GameIndex::of(&files, &reader, shapes, last.as_deref());
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        });
}

/// Reads what changed since the index was read on this very frame, in place of any reading under
/// way.
pub(super) fn read_now(editor: &mut Editor) {
    let Editor {
        project: Some(project),
        search,
        shapes,
        ..
    } = editor
    else {
        return;
    };
    let kept = &mut search.index;
    kept.reading = None;
    if !kept.is_whole(project) {
        let last = kept.now.clone();
        let reader = project.reader();
        kept.put(GameIndex::of(
            &project.files,
            &reader,
            shapes,
            last.as_deref(),
        ));
    }
}
