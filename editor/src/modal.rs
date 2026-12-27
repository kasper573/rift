use std::path::{Path, PathBuf};

use crate::deletion::Deletion;
use crate::views::area::SaveForReuseDialog;

/// The words of the button that backs out of a dialog.
pub const CANCEL: &str = "Cancel";

pub enum ModalDialog {
    NewGame(NewGameDialog),
    SaveForReuse(SaveForReuseDialog),
    PickRow(PickRowDialog),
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
    /// Moves the files into the group picked, or into a new one of the name typed.
    MoveInto {
        paths: Vec<String>,
        /// The folder a new group of a typed name is made in.
        above: String,
    },
    /// Moves rows into the list picked, or into a new one of the name typed.
    MoveToList(Vec<String>),
    /// Has what named the things deleted name the one picked.
    UseInstead(Deletion),
    /// Has `thing` name the file picked instead of `missing`.
    PointTo { thing: String, missing: String },
    /// Moves rows of a scene graph into the folder picked, by its labels.
    MoveNodes {
        bundle: String,
        ids: Vec<String>,
        folders: Vec<(String, String)>,
    },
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

/// What closing the game goes on to.
pub enum CloseThen {
    Quit,
    Close,
    Open(PathBuf),
}
