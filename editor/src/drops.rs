//! Files dragged over the window from another program, and what letting go of them does.

use std::path::PathBuf;

use ui::egui::Context;

use crate::app::Editor;
use crate::import;
use crate::lists;
use crate::tabs::{EditorPage, file_title, page_in_front};
use crate::views::letters;

/// What files dropped now are taken as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDrop {
    /// The model of the prop whose page is in front.
    Model { prop: String },
    /// The clips of the letters the creature in front speaks with.
    Letters { creature: String },
    /// Files of the game, in the folder of what the open list holds.
    Import { folder: String },
}

impl FileDrop {
    pub fn on(editor: &Editor) -> FileDrop {
        match page_in_front(editor) {
            Some(EditorPage::Prop { key }) => FileDrop::Model { prop: key },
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
            Some(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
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
    match FileDrop::on(editor) {
        FileDrop::Model { .. } => editor.views.prop.drops = dropped,
        FileDrop::Letters { creature } => letters::take(editor, &creature, &dropped),
        FileDrop::Import { folder } => import::begin(editor, folder, dropped),
    }
}
