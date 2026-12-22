//! What can be done to one thing of the game, on its row in a list and on its page alike.

use engine::core::content::{fields_file, parent_of, table_of};
use engine::systems::registry;
use ui::egui::{self, Ui};
use ui::menu;

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::lists;
use crate::moves::{fixed_place, uncopyable};
use crate::project::files::FolderIndex;
use crate::rows;
use crate::tabs::{EditorPage, shown_path};
use crate::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingAction {
    Open,
    OpenApart,
    ShowInList,
    Rename,
    Duplicate,
    MoveTo,
    ReplaceWith,
    ShowFile,
    CopyJson,
    Delete,
}

/// Where a thing's menu opens, which decides whether it leads to the page or to the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOn {
    List,
    Page,
}

/// What the menu of the file at a path offers: everything its kind of file can do, saying of what
/// a fixture can't rather than leaving it out.
pub struct ThingMenu {
    content: bool,
    media: bool,
    fixed: Option<&'static str>,
    uncopyable: Option<&'static str>,
}

impl ThingMenu {
    pub fn of(index: &FolderIndex, path: &str) -> ThingMenu {
        ThingMenu {
            content: index.is_content(path),
            media: index.media.contains(path),
            fixed: fixed_place(path),
            uncopyable: uncopyable(&fields_file(path)),
        }
    }

    pub fn show(&self, ui: &mut Ui, on: MenuOn) -> Option<ThingAction> {
        use ThingAction::*;
        let going: &[ThingAction] = match on {
            MenuOn::List => &[Open, OpenApart],
            MenuOn::Page => &[OpenApart, ShowInList],
        };
        let mut picked = None;
        for (index, group) in [
            going,
            &[Rename, Duplicate, MoveTo],
            &[ReplaceWith, ShowFile, CopyJson],
            &[Delete],
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 {
                ui.separator();
            }
            for &action in group {
                let there = match action {
                    ReplaceWith => self.media,
                    CopyJson => self.content,
                    _ => true,
                };
                if there && self.entry(ui, action, on) {
                    picked = Some(action);
                    ui.close();
                }
            }
        }
        picked
    }

    fn entry(&self, ui: &mut Ui, action: ThingAction, on: MenuOn) -> bool {
        let refusal = match action {
            ThingAction::Duplicate => self.uncopyable,
            _ => self.fixed.filter(|_| action.moves_the_file()),
        };
        // The keys of these act on what is marked in a list, not on the page.
        let button = match action.key().filter(|_| on == MenuOn::List) {
            Some(key) => widgets::shortcut_button(action.label(), key),
            None => egui::Button::new(action.label()),
        };
        let response = ui.add_enabled(refusal.is_none(), button);
        menu::refused(response, refusal).clicked()
    }
}

impl ThingAction {
    fn label(self) -> &'static str {
        match self {
            ThingAction::Open => "Open",
            ThingAction::OpenApart => "Open in a new tab",
            ThingAction::ShowInList => "Show in its list",
            ThingAction::Rename => "Rename",
            ThingAction::Duplicate => "Duplicate",
            ThingAction::MoveTo => "Move to a group…",
            ThingAction::ReplaceWith => "Replace with…",
            ThingAction::ShowFile => "Show file",
            ThingAction::CopyJson => "Copy as JSON",
            ThingAction::Delete => "Delete…",
        }
    }

    fn key(self) -> Option<EditorKey> {
        match self {
            ThingAction::Open => Some(EditorKey::Confirm),
            ThingAction::OpenApart => Some(EditorKey::OpenInNewTab),
            ThingAction::Rename => Some(EditorKey::Rename),
            ThingAction::Duplicate => Some(EditorKey::Duplicate),
            ThingAction::Delete => Some(EditorKey::Delete),
            _ => None,
        }
    }

    /// Whether the action moves, renames or removes the file, which a fixture refuses.
    fn moves_the_file(self) -> bool {
        matches!(
            self,
            ThingAction::Rename | ThingAction::MoveTo | ThingAction::Delete
        )
    }
}

pub fn act(editor: &mut Editor, path: &str, action: ThingAction) {
    match action {
        ThingAction::Open | ThingAction::OpenApart => {
            let page = editor
                .project
                .as_ref()
                .and_then(|project| EditorPage::of_file(&project.files, path));
            match page {
                Some(page) if action == ThingAction::OpenApart => editor.open_page_apart(page),
                Some(page) => editor.open_page(page),
                None => {}
            }
        }
        ThingAction::ShowInList => lists::reveal(editor, path),
        ThingAction::Rename => match fixed_place(path) {
            Some(reason) => editor.warn(format!("{} stays: {reason}", shown_path(path))),
            None => lists::begin_rename(editor, path),
        },
        ThingAction::Duplicate => {
            if let Err(error) = duplicate(editor, path) {
                editor.warn(error);
            }
        }
        ThingAction::MoveTo => lists::move_to_dialog(editor, vec![path.to_owned()]),
        ThingAction::ReplaceWith => {
            let picked = rfd::FileDialog::new()
                .set_title(format!("Replace {} with…", shown_path(path)))
                .pick_file();
            if let Some(source) = picked
                && let Err(error) = rows::replace_media(editor, path, &source)
            {
                editor.warn(error);
            }
        }
        ThingAction::ShowFile => {
            if let Some(project) = &editor.project {
                let _ = opener::open(project.root.join(parent_of(path)));
            }
        }
        ThingAction::CopyJson => {
            let text = editor
                .fields_json(path)
                .and_then(|fields| serde_json::to_string_pretty(&fields).ok());
            if let Some(text) = text {
                editor.copied = Some(text);
                editor.tell(format!("Copied {} as JSON", shown_path(path)));
            }
        }
        ThingAction::Delete => rows::delete_dialog(editor, vec![path.to_owned()]),
    }
}

fn duplicate(editor: &mut Editor, path: &str) -> Result<(), String> {
    if table_of(path).is_some_and(|table| registry().closed(table)) {
        return Err(uncopyable(&fields_file(path))
            .unwrap_or_default()
            .to_owned());
    }
    let copy = rows::duplicate(editor, path)?;
    lists::reveal(editor, &copy);
    Ok(())
}
