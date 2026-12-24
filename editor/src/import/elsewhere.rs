//! Editing a model of the game in the 3D program of its user, and taking back what was saved there.

use super::model::Model;
use super::{programs, returning};
use crate::app::Editor;

/// Opens the model at `path` in the 3D program of its user, or shows where it lies when none opens.
pub fn edit(editor: &mut Editor, path: &str) {
    match opened(editor, path) {
        Ok(program) => editor.tell(format!(
            "Opening it in {program} · export it there and it is here"
        )),
        Err(reason) => {
            editor.warn(format!("{reason} · the model's folder is open instead"));
            show_file(editor, path);
        }
    }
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

/// Starts the 3D program with the model at `path` open: what it is called, or why none started.
pub fn opened(editor: &mut Editor, path: &str) -> Result<String, String> {
    let project = editor.project.as_mut().ok_or("no folder is open")?;
    if let Err(refusal) = project.write_out() {
        return Err(format!("{}: {}", refusal.file, refusal.reason));
    }
    let bytes = project.files.get(path).ok_or("The model is gone")?;
    if project.lies_outside(path) {
        return Err("The model lies outside the game's folder".to_owned());
    }
    let lent = Model::read(&bytes)
        .ok()
        .filter(Model::shows_nothing)
        .zip(project.lent_models.as_ref());
    let file = match lent {
        Some((mut model, lent)) => {
            model.add_stand_in();
            lent.lend(path, &model.write())
                .map_err(|error| format!("{}: {error}", lent.root().display()))?
        }
        None => project.root.join(path),
    };
    let picked = editor.settings.programs.model.clone();
    programs::open(&editor.user, picked.as_deref(), &file)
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
