use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::{ContentFile, table_of};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::registry;

use crate::app::Editor;
use crate::forms::name_of_thing;
use crate::lists::list_of_kind;
use crate::project::Project;
use crate::project::files::content_of;
use crate::rows::shown_name;
use crate::rules;
use crate::tabs::{file_title, shown_path};
use ui::words;

/// The names players read, by the path of the file that carries each, as the game last loaded:
/// gathered again only once it has loaded anew.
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
            let kinds = registry.file_types();
            let whole = kinds
                .iter()
                .filter_map(|kind| registry.shown_names(content, kind.table))
                .flatten();
            // A thing that lacks a value may be missing from what loaded, though it has a name.
            let lacking = project.gaps.iter().filter_map(|gap| {
                let (table, path) = content_of(&gap.file)?;
                let name = registry.shown_name(table, &*project.laid_json(path)?)?;
                Some((path.to_owned(), name))
            });
            let mut by_path = whole
                .chain(lacking)
                .filter(|(_, name)| !name.trim().is_empty())
                .collect();
            tell_testers_apart(&mut by_path);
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
/// carries none: the game as its files state it, or the names gathered when it last loaded.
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

/// What the thing that `file` is a file of is called; a file that is no thing's by its own name.
pub(crate) fn owner_called(names: &impl Naming, file: &str) -> String {
    match content_of(file) {
        Some((_, path)) => names.called(path),
        None => shown_path(file).to_owned(),
    }
}

impl Editor {
    /// What the thing at `path` is called on screen: the name players read, as its file states it
    /// now or did when the game last loaded, or its file's for a kind that carries none.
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

    /// The names of the open game's things by path, as it last loaded.
    pub(crate) fn shown_names(&mut self) -> Arc<HashMap<String, String>> {
        let project = self.project.as_ref();
        project
            .map(|project| self.names.of(project))
            .unwrap_or_default()
    }
}

/// Adds what its file is called to the name of each test character that shares it: one person is
/// often set up in several ways.
fn tell_testers_apart(names: &mut HashMap<String, String>) {
    let is_tester = |path: &str| table_of(path) == Some(TestCharacterDef::TABLE);
    let mut called: HashMap<String, usize> = HashMap::new();
    for (_, name) in names.iter().filter(|(path, _)| is_tester(path)) {
        *called.entry(name.clone()).or_default() += 1;
    }
    for (path, name) in names.iter_mut().filter(|(path, _)| is_tester(path)) {
        let file = title_of_file(path);
        if called[name] > 1 && file != *name {
            *name = format!("{name} · {}", file.to_lowercase());
        }
    }
}

/// A file's name as a title: a content file's in words, without the kind that ends it.
pub fn title_of_file(path: &str) -> String {
    if let Some(table) = registry().default_of(path) {
        let one = list_of_kind(table).map_or(table, |list| list.one);
        return words::capitalised(&format!("{one} default"));
    }
    let title = file_title(path);
    let stem = table_of(path).and_then(|table| title.strip_suffix(table)?.strip_suffix('.'));
    stem.map_or_else(|| title.to_owned(), in_words)
}

pub(crate) fn in_words(name: &str) -> String {
    words::capitalised(&name.replace('_', " "))
}
