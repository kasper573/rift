//! Editing a model of the game in the 3D program of its user, and taking back what was saved there.

use std::path::PathBuf;

use super::model::Model;
use super::{programs, returning};
use crate::app::Editor;
use crate::project::ProjectFiles;
use crate::project::lent::LentModels;
use crate::project::save::lies_outside;
use crate::user::UserFolder;

/// Opens the model at `path` in the 3D program of its user, or shows where it lies when none opens.
pub fn edit(editor: &mut Editor, path: &str) {
    let of = path.to_owned();
    open(editor, path, move |editor, opened| {
        if let Err(reason) = opened {
            editor.warn(format!("{reason} · the model's folder is open instead"));
            show_file(editor, &of);
        }
    });
}

/// Opens the folder the model at `path` lies in.
pub fn show_file(editor: &Editor, path: &str) {
    if let Some(project) = &editor.project
        && let Some(folder) = project.root.join(path).parent()
    {
        // Whatever shows folders on this computer says itself why it can't.
        let _ = opener::open(folder);
    }
}

/// Starts the 3D program with the model at `path` open, once the disk holds everything done to the
/// game, and tells `then` what it is called, or why none started.
pub fn open(
    editor: &mut Editor,
    path: &str,
    then: impl FnOnce(&mut Editor, Result<String, String>) + Send + 'static,
) {
    let path = path.to_owned();
    editor.when_written(OPENING, move |editor| match ToOpen::of(editor, path) {
        Ok(model) => editor.run_busy(OPENING, move |_, _| model.opened(), then),
        Err(reason) => then(editor, Err(reason)),
    });
}

const OPENING: &str = "Opening the model";

/// A model on its way to the 3D program, and what it takes to get it there.
struct ToOpen {
    path: String,
    root: PathBuf,
    files: ProjectFiles,
    /// Where copies of the game's models are lent.
    lent: Option<PathBuf>,
    user: UserFolder,
    picked: Option<PathBuf>,
}

impl ToOpen {
    fn of(editor: &Editor, path: String) -> Result<ToOpen, String> {
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        if let Some(refusal) = project.unwritten() {
            return Err(format!("{}: {}", refusal.file, refusal.reason));
        }
        Ok(ToOpen {
            path,
            root: project.root.clone(),
            files: project.files.clone(),
            lent: (project.lent_models.as_ref()).map(|lent| lent.root().to_path_buf()),
            user: editor.user.clone(),
            picked: editor.settings.programs.model.clone(),
        })
    }

    fn opened(self) -> Result<String, String> {
        let bytes = self.files.get(&self.path).ok_or("The model is gone")?;
        if lies_outside(&self.root, &self.path) {
            return Err("The model lies outside the game's folder".to_owned());
        }
        let shapeless = Model::read(&bytes).ok().filter(Model::shows_nothing);
        let file = match shapeless.zip(self.lent) {
            Some((mut model, lent)) => {
                model.add_stand_in();
                LentModels::lend(&lent, &self.path, &model.write())
                    .map_err(|error| format!("{}: {error}", lent.display()))?
            }
            None => self.root.join(&self.path),
        };
        programs::open(&self.user, self.picked.as_deref(), &file)
    }
}

/// Takes back every lent model another program saved.
pub fn take_lent(editor: &mut Editor) {
    let lent = editor
        .project
        .as_mut()
        .and_then(|project| project.lent_models.as_mut());
    let Some(saved) = lent.map(|lent| lent.saved_since()) else {
        return;
    };
    for (path, came) in saved {
        if !returning::lent_came_back(editor, &path, &came) {
            continue;
        }
        let lent = (editor.project.as_ref()).and_then(|project| project.lent_models.as_ref());
        if let Some(lent) = lent {
            lent.forget(&path);
        }
    }
}
