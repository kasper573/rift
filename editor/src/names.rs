use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::table_of;
use engine::systems::registry;

use crate::app::Editor;
use crate::project::Project;
use crate::project::files::content_of;
use crate::tabs::file_title;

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
            self.by_path = Arc::new(
                whole
                    .chain(lacking)
                    .filter(|(_, name)| !name.trim().is_empty())
                    .collect(),
            );
            self.generation = Some(project.generation);
        }
        self.by_path.clone()
    }

    pub fn forget(&mut self) {
        *self = ShownNames::default();
    }
}

impl Editor {
    /// What the thing at `path` is called on screen: the name players read, or its file's for a
    /// kind that carries none.
    pub fn name_of(&mut self, path: &str) -> String {
        let named = self
            .project
            .as_ref()
            .and_then(|project| self.names.of(project).get(path).cloned());
        named.unwrap_or_else(|| title_of_file(path))
    }
}

/// A file's name as a title: a content file's without the kind that ends it.
pub fn title_of_file(path: &str) -> String {
    let title = file_title(path);
    table_of(path)
        .and_then(|table| title.strip_suffix(table)?.strip_suffix('.'))
        .unwrap_or(title)
        .to_owned()
}
