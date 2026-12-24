//! Naming a thing on its page: a new one, whose file is made once it has a name, and one that is
//! there already.

use std::sync::Arc;

use engine::core::content::{parent_of, table_of};
use engine::systems::registry;
use serde_json::Value;
use ui::egui::{self, Id, Ui};
use ui::input::InputField;
use ui::{face, input, theme};

use crate::app::Editor;
use crate::findings;
use crate::forms::LaidFields;
use crate::keymap::EditorKey;
use crate::lists;
use crate::make;
use crate::moves::fixed_place;
use crate::project::{ContentEdit, Project};
use crate::row_form;
use crate::rows;
use crate::shown::{self, ShownNaming};
use crate::tabs::{EditorPage, page_in_front};

/// The name being typed on the page in front.
pub struct Naming {
    named: Named,
    pub name: String,
    /// The path typed for a new thing, in the place of the one its name gives.
    typed_path: Option<String>,
    /// Why what is typed can't be, once it was tried.
    pub problem: Option<String>,
    /// A new thing as it will be made, worked out as it is begun.
    unmade: Option<Unmade>,
    reached: bool,
}

/// A thing as it will be once it is made with its name alone.
struct Unmade {
    path: String,
    fields: Value,
    laid: Arc<LaidFields>,
    /// What it will lack.
    needs: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Named {
    New { table: String },
    There { path: String, called: String },
}

/// Opens the page of a new thing of `table`, with the caret in its empty name.
pub fn begin_new(editor: &mut Editor, table: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let unmade = Unmade::of(project, table);
    drop_unmade(editor);
    if let Some(list) = lists::list_of_kind(table)
        && !list.is_fixed()
    {
        lists::show_list(editor, list);
    }
    let new = Named::New {
        table: table.to_owned(),
    };
    editor.naming = Some(Naming {
        unmade,
        ..Naming::of(new, String::new())
    });
    editor.open_page(EditorPage::New {
        table: table.to_owned(),
    });
}

/// Puts the name of the thing at `path` up for typing on its page, which opens for a content file.
pub fn begin(editor: &mut Editor, path: &str) {
    let table = table_of(path);
    let takes_name = table.is_some_and(|table| registry().name_field(table).is_some());
    if let Some(reason) = fixed_place(path).filter(|_| !takes_name) {
        {
            let named = editor.name_of(path);
            editor.warn(format!("{named} stays: {reason}"));
        }
        return;
    }
    let shown = page_in_front(editor).and_then(|page| page.file());
    if shown.as_deref() != Some(path) {
        match table {
            Some(table) => editor.open_row(table, path),
            None => return,
        }
    }
    let name = editor.name_of(path);
    editor.naming = Some(Naming::of(
        Named::There {
            path: path.to_owned(),
            called: name.clone(),
        },
        name,
    ));
}

/// Makes what is being named, or renames it, saying in its place why it can't be.
pub fn settle(editor: &mut Editor) {
    let Some(mut naming) = editor.naming.take() else {
        return;
    };
    let name = naming.name.trim().to_owned();
    if name.is_empty() {
        editor.naming = Some(naming);
        return;
    }
    let settled = match &naming.named {
        Named::New { table } => {
            let made = rows::new_file(editor, table, &name, naming.typed_path.as_deref());
            made.map(|path| {
                let page = EditorPage::for_row(table, &path);
                editor.rename_pages(|shown| {
                    matches!(shown, EditorPage::New { .. }).then(|| page.clone())
                });
                editor.arrive();
                lists::reveal(editor, &path);
            })
        }
        // Its file may be called otherwise than its name says, and stays so.
        Named::There { called, .. } if *called == name => Ok(()),
        Named::There { path, .. } => rows::rename(editor, path, &name).map(|_| ()),
    };
    if let Err(problem) = settled {
        naming.problem = Some(problem);
        naming.reached = false;
        editor.naming = Some(naming);
    }
}

/// Leaves the name as it was, and a new thing unmade, without a trace.
pub fn cancel(editor: &mut Editor) {
    if matches!(
        editor.naming.take(),
        Some(Naming {
            named: Named::New { .. },
            ..
        })
    ) {
        drop_unmade(editor);
    }
}

fn drop_unmade(editor: &mut Editor) {
    editor.close_pages(|page| matches!(page, EditorPage::New { .. }));
}

/// Whether the header of `page` holds the name being typed.
pub(crate) fn is_on(editor: &Editor, page: &EditorPage) -> bool {
    let naming = editor.naming.as_ref();
    naming.is_some_and(|naming| match (&naming.named, page) {
        (Named::New { table }, EditorPage::New { table: shown }) => table == shown,
        (Named::There { path, .. }, page) => page.file().as_deref() == Some(path),
        _ => false,
    })
}

impl Naming {
    fn of(named: Named, name: String) -> Naming {
        Naming {
            named,
            name,
            typed_path: None,
            problem: None,
            unmade: None,
            reached: false,
        }
    }

    /// The path a new thing gets as it is named now.
    fn path(&self, project: &Project) -> Option<String> {
        let Named::New { table } = &self.named else {
            return None;
        };
        let typed = self.typed_path.clone();
        typed.or_else(|| rows::place_for(project, table, &self.name))
    }
}

const NAME_WIDTH: f32 = 300.0;
const PATH_WIDTH: f32 = 460.0;

/// The boxes of the name being typed, in the header of its page: the name, and for a new thing the
/// path its file gets, which can be typed over.
pub(crate) fn boxes(editor: &mut Editor, ui: &mut Ui) {
    let (Some(naming), Some(project)) = (&mut editor.naming, &editor.project) else {
        return;
    };
    let id = Id::new(("name typed", ui.id()));
    let new = matches!(naming.named, Named::New { .. });
    let before = naming.name.clone();
    let name = InputField::new(&mut naming.name)
        .id(id)
        .hint("Its name")
        .width(NAME_WIDTH.min(ui.available_width()))
        .show(ui);
    name.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "The thing's name")
    });
    if naming.name != before {
        naming.problem = None;
    }
    let mut told = ShownNaming {
        name: naming.name.clone(),
        path: None,
        problem: naming.problem.clone(),
        rect: name.rect,
        path_rect: None,
    };
    let mut fields = vec![name.clone()];
    if new {
        let mut path = naming.path(project).unwrap_or_default();
        let field = InputField::new(&mut path)
            .hint("Its file is named after it")
            .width(PATH_WIDTH.min(ui.available_width()))
            .show(ui);
        field.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Where its file goes")
        });
        if field.changed() {
            naming.typed_path = Some(path.clone()).filter(|path| !path.trim().is_empty());
            naming.problem = None;
        }
        told.path = Some(path);
        told.path_rect = Some(field.rect);
        fields.push(field);
    }
    shown::naming(ui.ctx(), told);
    if !naming.reached {
        naming.reached = true;
        name.request_focus();
        input::select_all(ui.ctx(), id, &naming.name);
        return;
    }
    let left = fields.iter().any(egui::Response::lost_focus);
    let still = fields.iter().any(egui::Response::has_focus);
    let (confirm, cancelled) =
        ui.input(|i| (EditorKey::Confirm.pressed(i), EditorKey::Cancel.pressed(i)));
    if left && confirm {
        settle(editor);
        if let Some(naming) = &mut editor.naming {
            naming.reached = false;
        }
    } else if left && cancelled {
        cancel(editor);
    } else if left && !still && !new {
        settle(editor);
        if editor
            .naming
            .as_ref()
            .is_some_and(|naming| naming.problem.is_some())
        {
            cancel(editor);
        }
    }
}

/// What stands under the boxes: why the name can't be, or what a new thing is as yet.
pub(crate) fn beneath(editor: &Editor, ui: &mut Ui) {
    let Some(naming) = &editor.naming else {
        return;
    };
    if let Some(problem) = &naming.problem {
        ui.add(egui::Label::new(theme::warn(problem)).truncate());
        return;
    }
    if let Named::New { table } = &naming.named {
        let one = lists::list_of_kind(table).map_or(table.as_str(), |list| list.one);
        ui.label(face::small_faint(one));
        ui.label(face::small_faint("· used by nothing yet"));
        if let Some(path) = naming.path(editor.project.as_ref().expect("a project")) {
            let folder = parent_of(&path);
            let known = |project: &Project| project.files.index().folders.contains(folder);
            if !folder.is_empty() && !editor.project.as_ref().is_some_and(known) {
                ui.label(face::small_faint(format!("· makes the group {folder}")));
            }
        }
    }
}

/// The page of a new thing: what it will start with, to be changed once it has a name.
pub(crate) fn unmade(editor: &mut Editor, ui: &mut Ui, table: &str) {
    let unmade = editor
        .naming
        .as_ref()
        .and_then(|naming| naming.unmade.as_ref());
    let Some((path, fields, laid)) =
        unmade.map(|new| (new.path.clone(), new.fields.clone(), new.laid.clone()))
    else {
        return;
    };
    row_form::show_unmade(editor, ui, (table, &path), fields, laid);
}

impl Unmade {
    fn of(project: &Project, table: &str) -> Option<Unmade> {
        let name = rows::unnamed(table);
        let path = rows::place_for(project, table, &name)?;
        let mut edit = ContentEdit::new(String::new());
        make::content_file(&mut edit, project, table, &path, &name).ok()?;
        let laid = project.reader_after(&edit).laid(&path)?;
        Some(Unmade {
            needs: findings::needs_of_new(project, &path, &laid.gaps),
            fields: laid.fields.clone(),
            laid: Arc::new(LaidFields::laid(project, &path, laid)),
            path,
        })
    }
}

/// What the new thing being named will lack, as the line under its header says it.
pub(crate) fn needs(editor: &Editor) -> Option<String> {
    editor.naming.as_ref()?.unmade.as_ref()?.needs.clone()
}
