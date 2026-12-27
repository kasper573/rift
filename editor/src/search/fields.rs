//! Every field a designer can fill: those of the game's settings, and those of each kind of thing,
//! by the labels their pages show.

use std::sync::OnceLock;

use engine::core::content::locate::escape;
use engine::core::content::{
    ContentFile, RULES_FILE, SETTINGS_FILE, SchemaMark, default_file, row_pointer,
};
use engine::systems::messages::Messages;
use serde_json::Value;

use super::matching::folded;
use crate::app::Editor;
use crate::does;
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
            within: vec![
                EditorSection::Game.title().to_owned(),
                "Settings".to_owned(),
            ],
        };
        settings.fields(&shapes.settings, &[], &mut found);
        for list in lists::LISTS {
            for &table in list.kinds() {
                of_kind(shapes, list, table, &mut found);
                if let Some(rows) = rules::kept_in(table) {
                    of_kind(shapes, list, rows, &mut found);
                }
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
        _ if rules::TABLES.contains(&table) => {
            within.extend(["Rules".to_owned(), rules::title(table)])
        }
        _ => within.push(list.title.to_owned()),
    }
    let kind = Gathering {
        root: shape,
        table: Some(table),
        within,
    };
    kind.fields(shape, &[], found);
}

struct Gathering<'a> {
    root: &'a Value,
    table: Option<&'static str>,
    within: Vec<String>,
}

impl Gathering<'_> {
    fn fields(&self, schema: &Value, path: &[String], found: &mut Vec<FieldEntry>) {
        let tag = schema::tag_of(schema).map(|(field, _)| field);
        for (name, field) in schema::properties(schema) {
            let headed = [
                SchemaMark::Identity,
                SchemaMark::Base,
                SchemaMark::Word,
                SchemaMark::Wire,
            ]
            .iter()
            .any(|mark| mark.is_on(field));
            let unshown = path.is_empty() && name == UNSHOWN;
            if headed || unshown || Some(name) == tag.as_ref() {
                continue;
            }
            let label = schema::label(name, field);
            let within = self.within.join(" › ");
            let path = [path, std::slice::from_ref(name)].concat();
            found.push(FieldEntry {
                field: SearchedField {
                    table: self.table,
                    path: path.clone(),
                },
                folded: folded(&label),
                label: label.clone(),
                within_folded: folded(&within),
                within,
            });
            let inner = schema::non_null(self.root, field);
            let whole = schema::marker(inner).is_none()
                && !does::is_script(self.root, inner)
                && matches!(schema::kind(self.root, inner), SchemaKind::Object);
            if whole && path.len() < DEEPEST {
                let deeper = Gathering {
                    within: [self.within.as_slice(), &[label]].concat(),
                    ..*self
                };
                deeper.fields(inner, &path, found);
            }
        }
    }
}

/// What the settings state that their page shows no field for.
const UNSHOWN: &str = "content_version";

impl SearchedField {
    /// Where the field is filled for every thing of its kind: the settings, the catalog of what
    /// the game says, the first row of the kind's list in the rules or of any of its lists, or the
    /// kind's default file. None for a kind that has no such file.
    pub(crate) fn place(&self, project: &Project) -> Option<PagePlace> {
        let file = match self.table {
            None => SETTINGS_FILE.to_owned(),
            Some(Messages::TABLE) => project.files.paths_of(Messages::TABLE).into_iter().next()?,
            Some(table) if rules::kept_by(table).is_some() => {
                let first = project.names_of(table).into_iter().next()?;
                let row = rules::place(project, table, &first)?;
                return Some(PagePlace {
                    pointer: format!("{}{}", row.pointer, self.pointer()),
                    ..row
                });
            }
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
        let pointer = self.pointer();
        Some(PagePlace { file, pointer })
    }

    /// Where the field is within the thing that holds it.
    fn pointer(&self) -> String {
        let names = self.path.iter().map(|name| format!("/{}", escape(name)));
        names.collect()
    }

    /// The column of the kind's table that shows the field.
    pub(crate) fn column(&self) -> String {
        self.path.join(".")
    }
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
