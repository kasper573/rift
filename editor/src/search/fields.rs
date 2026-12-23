//! Every field a designer can fill: those of the game's settings, and those of each kind of thing,
//! by the labels their pages show.

use std::sync::OnceLock;

use engine::core::content::locate::escape;
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    ContentFile, MODULES, RULES_FILE, SETTINGS_FILE, SchemaMark, default_file, row_pointer,
};
use engine::systems::messages::Messages;
use serde_json::Value;

use super::matching::folded;
use crate::app::Editor;
use crate::landing::PagePlace;
use crate::lists::{self, EditorList, EditorSection};
use crate::project::Project;
use crate::rules;
use crate::schema::{self, SchemaKind, SchemaShapes};
use crate::tabs::EditorPage;
use crate::views::spreadsheet;

/// A field, by where it is in the files of its kind.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchedField {
    /// The kind whose field it is: none for the game's settings.
    pub table: Option<&'static str>,
    /// The type of module that holds it, where one does.
    pub module: Option<String>,
    /// The names of the fields that lead to it, its own the last.
    pub path: Vec<String>,
}

pub(super) struct FieldEntry {
    pub field: SearchedField,
    pub label: String,
    pub folded: String,
    /// The pages and the fields it is found within.
    pub within: String,
    pub within_folded: String,
}

/// How deep fields nest that are found one by one.
const DEEPEST: usize = 5;

/// Every field of this build's kinds and settings, which change only with the build.
pub(super) fn every_field(shapes: &'static SchemaShapes) -> &'static [FieldEntry] {
    static FIELDS: OnceLock<Vec<FieldEntry>> = OnceLock::new();
    FIELDS.get_or_init(|| {
        let mut found = Vec::new();
        let settings = Gathering {
            root: &shapes.settings,
            table: None,
            module: None,
            within: vec![
                EditorSection::Game.title().to_owned(),
                "Settings".to_owned(),
            ],
        };
        settings.fields(&shapes.settings, &[], &mut found);
        for list in lists::LISTS {
            for &table in list.kinds() {
                of_kind(shapes, list, table, &mut found);
            }
        }
        found
    })
}

fn of_kind(
    shapes: &'static SchemaShapes,
    list: &EditorList,
    table: &'static str,
    found: &mut Vec<FieldEntry>,
) {
    let shape = shapes.shape_of(table);
    let mut within = vec![list.section.title().to_owned()];
    match table {
        Messages::TABLE => within.push("Text".to_owned()),
        _ if rules::lists(table) => within.extend(["Rules".to_owned(), schema::title(table)]),
        _ => within.push(list.title.to_owned()),
    }
    let kind = Gathering {
        root: shape,
        table: Some(table),
        module: None,
        within,
    };
    kind.fields(shape, &[], found);
    for variant in shapes.module_variants(table) {
        let mut within = kind.within.clone();
        within.push(schema::title(&variant.tag));
        let module = Gathering {
            module: Some(&variant.tag),
            within,
            ..kind
        };
        module.fields(variant.schema, &[], found);
    }
}

struct Gathering<'a> {
    root: &'a Value,
    table: Option<&'static str>,
    module: Option<&'a str>,
    within: Vec<String>,
}

impl Gathering<'_> {
    fn fields(&self, schema: &Value, path: &[String], found: &mut Vec<FieldEntry>) {
        let tag = schema::tag_of(schema).map(|(field, _)| field);
        for (name, field) in schema::properties(schema) {
            let headed = [SchemaMark::Identity, SchemaMark::Base, SchemaMark::Word]
                .iter()
                .any(|mark| mark.is_on(field));
            let unshown = path.is_empty() && UNSHOWN.contains(&name.as_str());
            if headed || unshown || Some(name) == tag.as_ref() {
                continue;
            }
            let path = [path, std::slice::from_ref(name)].concat();
            let label = schema::title(name);
            let mut within = self.within.clone();
            within.extend(
                path[..path.len() - 1]
                    .iter()
                    .map(|name| schema::title(name)),
            );
            let within = within.join(" › ");
            found.push(FieldEntry {
                field: SearchedField {
                    table: self.table,
                    module: self.module.map(str::to_owned),
                    path: path.clone(),
                },
                folded: folded(&label),
                label,
                within_folded: folded(&within),
                within,
            });
            let inner = schema::non_null(self.root, field);
            let whole = schema::marker(inner).is_none()
                && matches!(schema::kind(self.root, inner), SchemaKind::Object);
            if whole && path.len() < DEEPEST {
                self.fields(inner, &path, found);
            }
        }
    }
}

/// What a file states that its page shows no field for.
const UNSHOWN: &[&str] = &[MODULES, "content_version"];

impl SearchedField {
    /// Where the field is filled for every thing of its kind: the settings, the catalog of what
    /// the game says, the first row of the kind's list in the rules, or the kind's default file. None for a kind that has no such file.
    pub(crate) fn place(&self, project: &Project) -> Option<PagePlace> {
        let file = match self.table {
            None => SETTINGS_FILE.to_owned(),
            Some(Messages::TABLE) => project.files.paths_of(Messages::TABLE).into_iter().next()?,
            Some(table) if rules::lists(table) => {
                return Some(PagePlace {
                    file: RULES_FILE.to_owned(),
                    pointer: format!("{}{}", row_pointer(table, 0), self.pointer()),
                });
            }
            Some(table) => default_file(table),
        };
        if !project.files.contains(&file) {
            return None;
        }
        let path = self.pointer();
        let pointer = match &self.module {
            None => path,
            Some(tag) => module_of(project, self.table?, &file, tag)
                .map_or(format!("/{MODULES}"), |at| format!("/{MODULES}/{at}{path}")),
        };
        Some(PagePlace { file, pointer })
    }

    /// Where the field is within the thing that holds it.
    fn pointer(&self) -> String {
        let names = self.path.iter().map(|name| format!("/{}", escape(name)));
        names.collect()
    }

    /// The column of the kind's table that shows the field.
    pub(crate) fn column(&self) -> String {
        let path = self.path.join(".");
        match &self.module {
            Some(tag) => format!("{tag}.{path}"),
            None => path,
        }
    }
}

/// Where the default file at `file` lists its module of the type `tag`, when it does.
fn module_of(project: &Project, table: &str, file: &str, tag: &str) -> Option<usize> {
    let fields = project.laid_json(file)?;
    let modules = project.reader().modules_in(table, &fields).ok()?;
    modules
        .iter()
        .position(|module| TypeTag::of_json(module).as_deref() == Some(tag))
}

/// Opens the page at `field`: where it is filled for all of its kind, or else its column in the
/// kind's table.
pub(crate) fn open(editor: &mut Editor, field: &SearchedField, apart: bool) {
    let Some(project) = &editor.project else {
        return;
    };
    match (field.place(project), field.table) {
        (Some(place), _) => editor.open_at(&place, apart),
        (None, Some(table)) => {
            let page = EditorPage::Spreadsheet {
                table: table.to_owned(),
            };
            if apart {
                editor.open_page_apart(page);
            } else {
                editor.open_page(page);
            }
            spreadsheet::select_cell(editor, table, None, field.column());
        }
        (None, None) => {}
    }
}
