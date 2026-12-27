use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use engine::core::content::{ContentFile, SETTINGS_FILE, parent_of, table_of};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::registry;

use crate::app::Editor;
use crate::forms::name_of_thing;
use crate::lists::{self, list_of_kind};
use crate::moves::file_name;
use crate::project::Project;
use crate::project::files::{FolderIndex, content_of};
use crate::rows::shown_name;
use crate::rules;
use ui::words;

/// The names players read, by the path of the file that carries each, as the game in hand holds
/// them: gathered again only once it holds others.
#[derive(Default)]
pub struct ShownNames {
    generation: Option<u64>,
    by_path: Arc<HashMap<String, String>>,
}

impl ShownNames {
    pub fn of(&mut self, project: &Project) -> Arc<HashMap<String, String>> {
        if self.generation != Some(project.generation)
            && let Some(content) = &project.content
        {
            let registry = registry();
            let reader = project.reader();
            let kinds = registry.file_types();
            let whole = kinds
                .iter()
                .filter_map(|kind| registry.shown_names(content, kind.table))
                .flatten();
            // A thing that lacks a value may be missing from what loaded, though it has a name.
            let lacking = project.gaps.iter().filter_map(|gap| {
                let (table, path) = content_of(&gap.file)?;
                let name =
                    registry.shown_name(reader.scope(), table, &*project.laid_json(path)?)?;
                Some((path.to_owned(), name))
            });
            let mut by_path = whole
                .chain(lacking)
                .filter(|(_, name)| !name.trim().is_empty())
                .collect();
            tell_testers_apart(&project.files.index(), &mut by_path);
            self.by_path = Arc::new(by_path);
            self.generation = Some(project.generation);
        }
        self.by_path.clone()
    }

    pub fn forget(&mut self) {
        *self = ShownNames::default();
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
        let before = |editor: &mut Editor| editor.shown_names().get(path).cloned();
        named
            .or_else(|| before(self))
            .unwrap_or_else(|| title_of_file(path))
    }

    /// The names of the open game's things by path, as the game in hand holds them.
    pub(crate) fn shown_names(&mut self) -> Arc<HashMap<String, String>> {
        let project = self.project.as_ref();
        project
            .map(|project| self.names.of(project))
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
    for mut alike in alike.into_values().filter(|alike| alike.len() > 1) {
        alike.sort_by_key(|at| things[*at].0);
        let group = |at: &usize| {
            let (path, folder) = (things[*at].0, parent_of(things[*at].0));
            let list = lists::list_of(index, path).filter(|_| !folder.is_empty())?;
            Some(lists::group_name(index, list, folder))
        };
        let groups: Vec<Option<String>> = alike.iter().map(group).collect();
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
