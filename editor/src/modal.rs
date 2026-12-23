use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::deletion::Deletion;
use crate::views::area::{ResizeDialog, SaveForReuseDialog};
use crate::views::script::{LinkNodeDialog, RenameNodeDialog, ScriptRow};

/// The words of the button that backs out of a dialog.
pub const CANCEL: &str = "Cancel";

pub enum ModalDialog {
    NewGame(NewGameDialog),
    Confirm(ConfirmDialog),
    Resize(ResizeDialog),
    SaveForReuse(SaveForReuseDialog),
    PickRow(PickRowDialog),
    RenameNode(RenameNodeDialog),
    LinkNode(LinkNodeDialog),
    Import(crate::import::ImportDialog),
}

pub struct PickRowDialog {
    pub title: String,
    pub table: String,
    pub search: String,
    pub picked: Option<String>,
    pub options: Vec<String>,
    pub then: PickRowThen,
}

pub enum PickRowThen {
    ReplaceGroup {
        area: String,
        node: String,
    },
    /// Moves the files into the group picked, or into a new one of the name typed.
    MoveInto {
        paths: Vec<String>,
        /// The folder a new group of a typed name is made in.
        above: String,
    },
    /// Has what named the things deleted name the one picked.
    UseInstead(Deletion),
    /// Has `thing` name the file picked instead of `missing`.
    PointTo {
        thing: String,
        missing: String,
    },
    /// Moves rows of a scene graph into the folder picked, by its labels.
    MoveNodes {
        bundle: String,
        ids: Vec<String>,
        folders: Vec<(String, String)>,
    },
}

impl PickRowThen {
    /// The file the picked row is written into, when it is one.
    pub(crate) fn editing(&self) -> Option<&str> {
        match self {
            PickRowThen::ReplaceGroup { area, .. } => Some(area),
            _ => None,
        }
    }
}

/// The box that asks a new game's name.
pub struct NewGameDialog {
    /// The game it starts as a copy of: the starter when none.
    pub copies: Option<PathBuf>,
    pub name: String,
    pub folder: PathBuf,
    /// Whether the folder was typed or picked, so that it no longer follows the name.
    pub folder_chosen: bool,
    pub error: Option<String>,
}

impl NewGameDialog {
    /// A new game called `name`, made from the starter in `folder`.
    pub fn starting(name: &str, folder: &Path) -> NewGameDialog {
        NewGameDialog {
            copies: None,
            name: name.to_owned(),
            folder: folder.to_owned(),
            folder_chosen: true,
            error: None,
        }
    }
}

pub struct ConfirmDialog {
    pub title: String,
    pub body: String,
    pub label: String,
    pub compare: Option<TextComparison>,
    pub action: ConfirmAction,
}

pub struct TextComparison {
    pub left_title: String,
    pub left: String,
    pub right_title: String,
    pub right: String,
}

pub enum ConfirmAction {
    ReplaceModule {
        table: String,
        key: String,
        index: usize,
        module: Value,
    },
    DeleteScriptNodes {
        script: ScriptRow,
        names: Vec<String>,
    },
}

impl ConfirmAction {
    pub(crate) fn destroys(&self) -> bool {
        match self {
            ConfirmAction::ReplaceModule { .. } => false,
            ConfirmAction::DeleteScriptNodes { .. } => true,
        }
    }
}

/// What closing the game goes on to.
pub enum CloseThen {
    Quit,
    Close,
    Open(PathBuf),
}
