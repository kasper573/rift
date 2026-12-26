//! What can be done to one thing of the game, on its row in a list and on its page alike.

use engine::core::content::{ContentFile, table_of};
use engine::systems::area::prop::PropDef;
use engine::systems::registry;
use ui::egui::{self, Ui};
use ui::menu;

use crate::app::Editor;
use crate::deletion;
use crate::import;
use crate::keymap::EditorKey;
use crate::lists;
use crate::moves::fixed_place;
use crate::naming;
use crate::project::files::FolderIndex;
use crate::rows;
use crate::tabs::{EditorPage, page_in_front};
use crate::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingAction {
    Open,
    OpenApart,
    ShowInList,
    Rename,
    Duplicate,
    MoveTo,
    BaseOn,
    ReplaceWith,
    OnlyTheModel,
    CopyJson,
    Delete,
}

/// Where a thing's menu opens, which decides whether it leads to the page or to the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOn {
    List,
    /// On its page, which takes the keys of what is done to it where it is `keyed`: a page with
    /// parts of its own to mark keeps them for those.
    Page {
        keyed: bool,
    },
}

/// What the menu of the file at a path offers: everything its kind of file can do, saying of what
/// one the engine finds at its place can't rather than leaving it out.
pub struct ThingMenu {
    content: bool,
    media: bool,
    /// Whether it is a prop, whose model may stand without it.
    prop: bool,
    based: bool,
    fixed: Option<&'static str>,
}

impl ThingMenu {
    pub fn of(index: &FolderIndex, path: &str) -> ThingMenu {
        ThingMenu {
            content: index.is_content(path),
            media: index.media.contains(path),
            prop: table_of(path) == Some(PropDef::TABLE),
            based: index.is_content(path)
                && table_of(path).is_some_and(|table| registry().based(table)),
            fixed: fixed_place(path),
        }
    }

    pub fn show(&self, ui: &mut Ui, on: MenuOn) -> Option<ThingAction> {
        use ThingAction::*;
        let going: &[ThingAction] = match on {
            MenuOn::List => &[Open, OpenApart],
            MenuOn::Page { .. } => &[OpenApart, ShowInList],
        };
        let mut picked = None;
        for (index, group) in [
            going,
            &[Rename, Duplicate, MoveTo, BaseOn],
            &[ReplaceWith, OnlyTheModel, CopyJson],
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
                    OnlyTheModel => self.prop,
                    BaseOn => self.based,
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
        let refusal = self.fixed.filter(|_| action.moves_the_file());
        let works = match on {
            MenuOn::List => true,
            MenuOn::Page { keyed } => keyed && ThingAction::ON_PAGE.contains(&action),
        };
        let button = match action.key().filter(|_| works) {
            Some(key) => widgets::shortcut_button(action.label(), key),
            None => egui::Button::new(action.label()),
        };
        let response = ui.add_enabled(refusal.is_none(), button);
        menu::refused(response, refusal).clicked()
    }
}

impl ThingAction {
    /// What the keys do to the thing whose page is in front.
    pub(crate) const ON_PAGE: [ThingAction; 3] = [
        ThingAction::Rename,
        ThingAction::Duplicate,
        ThingAction::Delete,
    ];

    fn label(self) -> &'static str {
        match self {
            ThingAction::Open => "Open",
            ThingAction::OpenApart => "Open in a new tab",
            ThingAction::ShowInList => "Show in its list",
            ThingAction::Rename => "Rename",
            ThingAction::Duplicate => "Duplicate",
            ThingAction::MoveTo => "Move to a group…",
            ThingAction::BaseOn => "Base it on…",
            ThingAction::ReplaceWith => "Replace with…",
            ThingAction::OnlyTheModel => "Keep only its model",
            ThingAction::CopyJson => "Copy as JSON",
            ThingAction::Delete => "Delete",
        }
    }

    pub(crate) fn key(self) -> Option<EditorKey> {
        match self {
            ThingAction::Open => Some(EditorKey::Confirm),
            ThingAction::OpenApart => Some(EditorKey::OpenInNewTab),
            ThingAction::Rename => Some(EditorKey::Rename),
            ThingAction::Duplicate => Some(EditorKey::Duplicate),
            ThingAction::Delete => Some(EditorKey::Delete),
            _ => None,
        }
    }

    /// Whether the action moves, renames or removes the file, which one the engine finds at its
    /// place refuses.
    fn moves_the_file(self) -> bool {
        matches!(
            self,
            ThingAction::Rename
                | ThingAction::MoveTo
                | ThingAction::OnlyTheModel
                | ThingAction::Delete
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
        ThingAction::Rename if of_a_thing(editor, path) || is_letters_page(editor, path) => {
            naming::begin(editor, path);
        }
        ThingAction::Rename => match fixed_place(path) {
            Some(reason) => {
                let named = editor.name_of(path);
                editor.warn(format!("{named} stays: {reason}"));
            }
            None => lists::begin_rename(editor, path),
        },
        ThingAction::Duplicate => {
            if let Err(error) = duplicate(editor, path) {
                editor.warn(error);
            }
        }
        ThingAction::MoveTo => lists::move_to_dialog(editor, vec![path.to_owned()]),
        ThingAction::BaseOn => {
            if let Some(table) = table_of(path) {
                editor.open_row(table, path);
                editor.form.base_asked = true;
            }
        }
        ThingAction::ReplaceWith => {
            let picked = rfd::FileDialog::new()
                .set_title(format!("Replace {} with…", editor.name_of(path)))
                .pick_file();
            if let Some(source) = picked
                && let Err(error) = rows::replace_media(editor, path, &source)
            {
                editor.warn(error);
            }
        }
        ThingAction::OnlyTheModel => {
            if let Err(error) = import::only_the_model(editor, path) {
                editor.warn(error);
            }
        }
        ThingAction::CopyJson => {
            let text = editor
                .fields_json(path)
                .and_then(|fields| serde_json::to_string_pretty(&fields).ok());
            if let Some(text) = text {
                editor.copied = Some(text);
            }
        }
        ThingAction::Delete => deletion::delete(editor, vec![path.to_owned()]),
    }
}

fn duplicate(editor: &mut Editor, path: &str) -> Result<(), String> {
    let copy = rows::duplicate(editor, path)?;
    lists::show_moved(editor, std::slice::from_ref(&copy));
    if of_a_thing(editor, &copy) {
        naming::begin(editor, &copy);
    }
    Ok(())
}

/// Whether the page in front is of the set of letters at `path`, which goes by a name there too.
fn is_letters_page(editor: &Editor, path: &str) -> bool {
    matches!(page_in_front(editor), Some(EditorPage::Letters { folder }) if folder == path)
}

/// Whether `path` is a content file, which goes by a name on its page.
fn of_a_thing(editor: &Editor, path: &str) -> bool {
    let project = editor.project.as_ref();
    project.is_some_and(|project| project.files.index().is_content(path))
}
