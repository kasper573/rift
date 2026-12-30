use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use engine::core::content::{ContentFile, SETTINGS_FILE, parent_of, table_of};
use engine::core::work::OffFrame;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::registry;

use crate::app::Editor;
use crate::forms::name_of_thing;
use crate::lists::{self, list_of_kind};
use crate::moves::file_name;
use crate::overview::{GameOverview, GameState};
use crate::project::Project;
use crate::project::files::{FolderIndex, ProjectFiles, content_of};
use crate::rows::shown_name;
use crate::rules;
use ui::words;

/// The names players read, by the path of the file that carries each, as `game` holds them, and the
/// things that could have one and don't.
pub(crate) fn shown_in(
    game: &GameState,
    _: &OffFrame,
) -> (HashMap<String, String>, HashSet<String>) {
    let Some(content) = &game.content else {
        return Default::default();
    };
    let (registry, reader) = (registry(), &game.reader);
    let kinds = registry.file_types();
    let whole = kinds
        .iter()
        .filter_map(|kind| registry.shown_names(content, kind.table))
        .flatten();
    // A thing that lacks a value may be missing from what loaded, though it has a name.
    let lacking = game.found.gaps.iter().filter_map(|gap| {
        let (table, path) = content_of(&gap.file)?;
        let name = registry.shown_name(reader.scope(), table, &reader.laid_json(path)?)?;
        Some((path.to_owned(), name))
    });
    let (nameless, named): (HashMap<String, String>, _) =
        (whole.chain(lacking)).partition(|(_, name)| name.trim().is_empty());
    let mut by_path = named;
    tell_testers_apart(&game.files.index(), &mut by_path);
    let nameless = nameless.into_keys();
    let nameless = nameless
        .filter(|path| !by_path.contains_key(path))
        .collect();
    (by_path, nameless)
}

/// The names the things of each type go by, in lower case, as the overview last told them.
#[derive(Default)]
pub(crate) struct NamesTaken {
    files: ProjectFiles,
    by_table: HashMap<&'static str, TableNames>,
}

#[derive(Default)]
struct TableNames {
    /// How many things go by each name.
    held: HashMap<String, usize>,
    /// The things no name is told of.
    untold: Vec<String>,
}

impl NamesTaken {
    pub fn of(
        (names, nameless): (&HashMap<String, String>, &HashSet<String>),
        files: &ProjectFiles,
        _: &OffFrame,
    ) -> NamesTaken {
        let kinds = registry().file_types().into_iter().map(|kind| kind.table);
        let kinds = kinds.filter(|table| registry().name_field(table).is_some());
        let index = files.index();
        let by_table = kinds.map(|table| {
            let mut taken = TableNames::default();
            // Test characters alike are told apart by more than their names.
            let as_told = table != TestCharacterDef::TABLE;
            for path in index.paths_of(table) {
                match names.get(path).filter(|_| as_told) {
                    Some(name) => *taken.held.entry(name.to_lowercase()).or_default() += 1,
                    None if nameless.contains(path) => {}
                    None => taken.untold.push(path.to_owned()),
                }
            }
            (table, taken)
        });
        NamesTaken {
            files: files.clone(),
            by_table: by_table.collect(),
        }
    }
}

/// The names the things of one type go by now, in lower case.
pub(crate) struct NamesNow {
    told: Arc<GameOverview>,
    table: String,
    /// How many fewer things go by each name than were told of.
    left: HashMap<String, usize>,
    since: HashSet<String>,
}

impl NamesNow {
    pub fn of(project: &Project, table: &str) -> NamesNow {
        let told = project.overview();
        let changed = project.files.changed_since(&told.taken.files);
        let changed = changed.iter().filter_map(|file| content_of(file));
        let changed: BTreeSet<&str> = changed
            .filter(|(of, _)| *of == table)
            .map(|(_, path)| path)
            .collect();
        let mut left: HashMap<String, usize> = HashMap::new();
        let as_told = table != TestCharacterDef::TABLE;
        for name in changed
            .iter()
            .filter(|_| as_told)
            .filter_map(|path| told.names.get(*path))
        {
            *left.entry(name.to_lowercase()).or_default() += 1;
        }
        let untold = told.taken.by_table.get(table);
        let untold = untold.into_iter().flat_map(|names| &names.untold);
        let read = changed.into_iter().chain(untold.map(String::as_str));
        let since = read
            .filter_map(|path| shown_name(project, table, path))
            .map(|name| name.to_lowercase())
            .collect();
        NamesNow {
            table: table.to_owned(),
            left,
            since,
            told,
        }
    }

    pub fn holds(&self, name: &str) -> bool {
        let taken = self.told.taken.by_table.get(self.table.as_str());
        let held = taken.and_then(|taken| taken.held.get(name)).copied();
        let left = self.left.get(name).copied();
        held.unwrap_or(0) > left.unwrap_or(0) || self.since.contains(name)
    }
}

/// What calls the thing at a path by the name players read, or by its file's for a kind that
/// carries none: the game as its files state it, or the names last gathered.
pub trait Naming {
    fn called(&self, path: &str) -> String;
}

impl Naming for HashMap<String, String> {
    fn called(&self, path: &str) -> String {
        (self.get(path).cloned()).unwrap_or_else(|| title_of_file(path))
    }
}

impl Naming for Project {
    fn called(&self, path: &str) -> String {
        name_of_thing(self, path)
    }
}

/// What the thing that `file` is a file of is called, or the file itself where it is no thing's.
pub(crate) fn owner_called(names: &impl Naming, file: &str) -> String {
    match content_of(file) {
        Some((_, path)) => names.called(path),
        None => title_of_file(file),
    }
}

/// What the thing at `path`, a file, a row of the rules or the settings, is called.
pub(crate) fn called(project: &Project, path: &str) -> String {
    match rules::row_of(path) {
        Some((table, word)) => rules::name_of(project, table, word),
        None if path == SETTINGS_FILE => "The game's settings".to_owned(),
        None if table_of(path).is_some() => name_of_thing(project, path),
        None => title_of_file(path),
    }
}

impl Editor {
    /// What the thing at `path` is called on screen: the name players read, as its file states it
    /// now or did when the names were last gathered, or its file's for a kind that carries none.
    pub fn name_of(&mut self, path: &str) -> String {
        let project = self.project.as_ref();
        if let Some((table, word)) = rules::row_of(path) {
            return project.map_or_else(
                || in_words(word),
                |project| rules::name_of(project, table, word),
            );
        }
        let named = project.and_then(|project| {
            let table = table_of(path).filter(|_| project.files.index().is_content(path))?;
            shown_name(project, table, path)
        });
        let before = |editor: &Editor| editor.shown_names().get(path).cloned();
        named
            .or_else(|| before(self))
            .unwrap_or_else(|| title_of_file(path))
    }

    /// The names of the open game's things by path, as they were last gathered.
    pub(crate) fn shown_names(&self) -> Arc<HashMap<String, String>> {
        let project = self.project.as_ref();
        project
            .map(|project| project.overview().names.clone())
            .unwrap_or_default()
    }
}

/// Tells the test characters that share a name apart: one person is often set up in several ways.
fn tell_testers_apart(index: &FolderIndex, names: &mut HashMap<String, String>) {
    let is_tester = |path: &str| table_of(path) == Some(TestCharacterDef::TABLE);
    let testers: Vec<(String, String)> = (names.iter())
        .filter(|(path, _)| is_tester(path))
        .map(|(path, name)| (path.clone(), name.clone()))
        .collect();
    let testers: Vec<(&str, &str)> = (testers.iter())
        .map(|(path, name)| (path.as_str(), name.as_str()))
        .collect();
    for ((path, name), told) in testers.iter().zip(told_apart(index, &testers)) {
        if let Some(told) = told {
            names.insert((*path).to_owned(), format!("{name} · {told}"));
        }
    }
}

/// What the file, bundle or folder at `path` is called where nothing in it says: its name in words,
/// without what says its kind.
pub fn title_of_file(path: &str) -> String {
    if let Some(table) = registry().default_of(path) {
        let one = list_of_kind(table).map_or(table, |list| list.one);
        return words::capitalised(&format!("{one} default"));
    }
    let file = file_name(path);
    let named = file.rsplit_once('.').map_or(file, |(named, _)| named);
    let named = match named.rsplit_once('.') {
        Some((own, kind)) if registry().shape_of(kind).is_some() => own,
        _ => named,
    };
    in_words(if named.is_empty() { file } else { named })
}

/// What tells each of `things`, a path with its name, from the others of its name: the group it
/// stands in, where no other of them is in it, and else its number among them. Nothing for one
/// whose name is its own.
pub(crate) fn told_apart(index: &FolderIndex, things: &[(&str, &str)]) -> Vec<Option<String>> {
    let mut alike: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (at, (_, name)) in things.iter().enumerate() {
        alike.entry(name.to_lowercase()).or_default().push(at);
    }
    let mut told = vec![None; things.len()];
    let mut titles: HashMap<&str, HashMap<String, String>> = HashMap::new();
    for mut alike in alike.into_values().filter(|alike| alike.len() > 1) {
        alike.sort_by_key(|at| things[*at].0);
        let mut group = |at: &usize| {
            let (path, folder) = (things[*at].0, parent_of(things[*at].0));
            let list = lists::list_of(index, path).filter(|_| !folder.is_empty())?;
            let titles = titles
                .entry(list.title)
                .or_insert_with(|| lists::group_names(index, list));
            titles.get(folder).cloned()
        };
        let groups: Vec<Option<String>> = alike.iter().map(&mut group).collect();
        for (nth, (at, group)) in alike.iter().zip(&groups).enumerate() {
            let number = groups[..=nth]
                .iter()
                .filter(|other| *other == group)
                .count();
            let shared = groups.iter().filter(|other| *other == group).count() > 1;
            told[*at] = Some(match group {
                Some(group) if !shared => group.clone(),
                Some(group) if groups.iter().any(|other| other.as_ref() != Some(group)) => {
                    format!("{group}, {number}")
                }
                _ => number.to_string(),
            });
        }
    }
    told
}

/// The name of a file, or a word files write, as a designer reads it.
pub(crate) fn in_words(name: &str) -> String {
    words::capitalised(&name.replace(['_', '-'], " "))
}
