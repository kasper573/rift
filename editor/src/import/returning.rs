//! A model that comes back from the program it is edited in: compared with the version kept of it,
//! given back what its export lost, and each difference kept as it was or taken as it came, as
//! whoever edits it says.

use std::path::Path;

use engine::core::content::gltf;
use engine::systems::area::prop::{Footprint, PropDef};

use super::repair::{self, ModelPart, RepairedModel};
use super::taking::taken_in;
use crate::app::Editor;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, FileBytes, saved_label};
use crate::views::prop;

/// A model another program saved, beside the version it was before.
pub struct ReturnedModel {
    pub repaired: RepairedModel,
    /// Whether the list of what changed is put away.
    pub put_away: bool,
}

/// Takes back each of `models` another program saved, where a version of it is kept: repaired, and
/// signed as finished.
pub fn came_back(editor: &mut Editor, models: &[String]) {
    for path in models {
        let Some(project) = &editor.project else {
            return;
        };
        let kept = project.kept_models.as_ref();
        let both = kept
            .and_then(|kept| kept.of(path))
            .zip(project.files.get(path));
        let Some((was, came)) = both else {
            continue;
        };
        if gltf::is_signed(&came) {
            continue;
        }
        if let Err(reason) = take_back(editor, path, &was, &came) {
            let name = named(editor, path);
            editor.warn(format!("{name}'s model: {reason}"));
        }
    }
}

/// Compares the model at `path` with `old`, an earlier file of it, and repairs it from that.
pub fn compare_with(editor: &mut Editor, path: &str, old: &Path) -> Result<(), String> {
    let was = std::fs::read(old).map_err(|error| format!("{}: {error}", old.display()))?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let came = project.files.get(path).ok_or("the model is gone")?;
    take_back(editor, path, &was, &came)
}

/// Marks the model at `path` as finished, exactly as it stands.
pub fn take_as_it_is(editor: &mut Editor, path: &str) -> Result<(), String> {
    let name = named(editor, path);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let bytes = project.files.get(path).ok_or("the model is gone")?;
    let signed = gltf::sign(&bytes).ok_or("it isn't a glTF binary")?;
    let mut edit = ContentEdit::new(format!("Take {name}'s model as it is"));
    edit.write(path, FileBytes::from(signed));
    editor.try_apply(edit)
}

/// Keeps `part` of the model at `path` as it was, or takes it as it came.
pub fn choose(
    editor: &mut Editor,
    path: &str,
    part: &ModelPart,
    as_it_was: bool,
) -> Result<(), String> {
    let returned = editor.views.prop.returned.get_mut(path);
    let returned = returned.ok_or("what changed is no longer known")?;
    if as_it_was {
        returned.repaired.kept.insert(part.clone());
    } else {
        returned.repaired.kept.remove(part);
    }
    write_back(editor, path)
}

fn take_back(editor: &mut Editor, path: &str, was: &[u8], came: &[u8]) -> Result<(), String> {
    let returned = ReturnedModel {
        repaired: repair::repaired(was, came)?,
        put_away: false,
    };
    editor.views.prop.returned.insert(path.to_owned(), returned);
    write_back(editor, path)?;
    let returned = &editor.views.prop.returned[path];
    let put_back = returned.repaired.kept.len();
    let said = match put_back {
        0 => format!("{} came back from another program", named(editor, path)),
        _ => format!(
            "{} came back from another program · what its export lost was put back",
            named(editor, path)
        ),
    };
    editor.tell(said);
    Ok(())
}

/// Writes the model at `path` as its choices make it, in the step that took it in while that is
/// the last one. An outline fitted to the model as it was follows it.
fn write_back(editor: &mut Editor, path: &str) -> Result<(), String> {
    let tall = prop::walker(editor);
    let returned = editor.views.prop.returned.get(path);
    let returned = returned.ok_or("what changed is no longer known")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let model = returned.repaired.model();
    let taken = taken_in(&project.files, path, model)?;
    let label = saved_label(path);
    let mut edit = ContentEdit::new(label.clone()).amending(&label);
    let key = content_holding(path).unwrap_or(path);
    if let (Some(tall), Ok(row)) = (tall, project.read::<PropDef>(key)) {
        let fitted = |bytes: &[u8]| Footprint::fitted(&gltf::triangles(bytes).ok()?, tall);
        let now = project.files.get(path).and_then(|now| fitted(&now));
        let was = fitted(&returned.repaired.was().clone().write());
        let follows = [was, now].contains(&Some(row.footprint.clone()));
        if follows && let Some(footprint) = fitted(&taken.glb) {
            let mut prop = (*row).clone();
            prop.footprint = footprint;
            edit.write_content(project, key, &prop)?;
        }
    }
    taken.write(&mut edit, path);
    editor.try_apply(edit)
}

fn named(editor: &mut Editor, model: &str) -> String {
    editor.name_of(content_holding(model).unwrap_or(model))
}
