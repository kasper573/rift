//! Files dragged over the window from another program, and what letting go of them does.

use std::path::{Path, PathBuf};

use engine::core::content::{ContentFile, table_of};
use engine::systems::actor::BodyDef;
use engine::systems::class::ClassDef;
use engine::systems::npc::NpcDef;
use ui::egui::{self, Context};
use ui::{face, sheet, theme};

use crate::app::Editor;
use crate::import::{self, sheet::SheetPlace};
use crate::lists;
use crate::rows::shown_name;
use crate::tabs::{EditorPage, file_title, page_in_front};
use crate::views::letters;

/// What files dropped now are taken as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDrop {
    /// The model of the prop whose page is in front.
    Model { prop: String },
    /// What the body whose page is in front is made of: its model, its clips, its clothes.
    Body { body: String },
    /// The body of the creature or the class whose page is in front.
    BodyOf { creature: String },
    /// The clips of the letters the creature in front speaks with.
    Letters { creature: String },
    /// Files of the game, in the folder of what the open list holds.
    Import { folder: String },
}

impl FileDrop {
    /// What the files called `names` are taken as.
    pub fn on(editor: &Editor, names: &[String]) -> FileDrop {
        let models = |name: &String| {
            let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
            matches!(ext.as_deref(), Some("glb" | "fbx"))
        };
        let models = !names.is_empty() && names.iter().all(models);
        match page_in_front(editor) {
            Some(EditorPage::Prop { key }) => FileDrop::Model { prop: key },
            Some(EditorPage::Body { key }) => FileDrop::Body { body: key },
            Some(EditorPage::Row { table, key })
                if models && [NpcDef::TABLE, ClassDef::TABLE].contains(&table.as_str()) =>
            {
                FileDrop::BodyOf { creature: key }
            }
            Some(EditorPage::Row { key, .. }) if letters::spoken_by(editor, &key).is_some() => {
                FileDrop::Letters { creature: key }
            }
            _ => FileDrop::Import {
                folder: lists::current_folder(editor),
            },
        }
    }

    pub fn said(&self, editor: &Editor) -> String {
        match self {
            FileDrop::Model { .. } => "becomes the model of this thing".to_owned(),
            FileDrop::Body { body } => {
                format!("comes into {}", named(editor, BodyDef::TABLE, body))
            }
            FileDrop::BodyOf { creature } => {
                let table = table_of(creature).unwrap_or_default();
                format!("becomes the body of {}", named(editor, table, creature))
            }
            FileDrop::Letters { creature } => {
                format!("fills the letters of {}", file_title(creature))
            }
            FileDrop::Import { folder } => {
                format!("comes into {}", lists::group_in_open_list(editor, folder))
            }
        }
    }
}

/// The names of the files dragged over the window, while any are.
pub fn dragged(ctx: &Context) -> Option<Vec<String>> {
    let names: Vec<String> = ctx.input(|input| {
        let over = input.raw.hovered_files.iter();
        over.map(|file| match &file.path {
            Some(path) => name_of(path),
            None => file.mime.clone(),
        })
        .collect()
    });
    (!names.is_empty()).then_some(names)
}

/// Takes the files let go of over the window this pass.
pub(crate) fn take(editor: &mut Editor, ctx: &Context) {
    let dropped: Vec<PathBuf> = ctx.input(|input| {
        let files = input.raw.dropped_files.iter();
        files.map(|file| file.path().to_path_buf()).collect()
    });
    if dropped.is_empty() {
        return;
    }
    let names: Vec<String> = dropped.iter().map(|path| name_of(path)).collect();
    match FileDrop::on(editor, &names) {
        FileDrop::Model { .. } => editor.views.prop.drops = dropped,
        FileDrop::Letters { creature } => letters::take(editor, &creature, &dropped),
        FileDrop::Body { body } => {
            let view = editor.views.body.views.view(&body);
            let group = view.group.clone();
            import::begin(editor, SheetPlace::Body { body, group }, dropped);
        }
        FileDrop::BodyOf { creature } => {
            import::begin(editor, SheetPlace::Wearer(creature), dropped);
        }
        FileDrop::Import { folder } => {
            import::begin(editor, SheetPlace::Folder(folder), dropped);
        }
    }
}

/// Says over the window what letting go of the files dragged over it does.
pub(crate) fn show(editor: &mut Editor, ctx: &Context) {
    let Some(names) = dragged(ctx) else {
        return;
    };
    let what = match names.as_slice() {
        [one] => one.clone(),
        many => format!("{} files", many.len()),
    };
    let said = format!("{what} {}", FileDrop::on(editor, &names).said(editor));
    egui::Area::new(egui::Id::new("dragged files"))
        .order(egui::Order::Tooltip)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, BELOW_THE_BAR))
        .interactable(false)
        .show(ctx, |ui| {
            sheet::note(ui, egui::Margin::symmetric(14, 8), |ui| {
                ui.add(egui::Label::new(theme::strong(&said)).extend());
                ui.label(face::small_faint("Let go to bring it in"));
            });
        });
}

/// What the thing of `table` at `key` is called.
fn named(editor: &Editor, table: &str, key: &str) -> String {
    let project = editor.project.as_ref();
    let shown = project.and_then(|project| shown_name(project, table, key));
    shown.unwrap_or_else(|| file_title(key).to_owned())
}

const BELOW_THE_BAR: f32 = 56.0;

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}
