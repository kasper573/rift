//! A model that comes back from the program it is edited in: compared with the version kept of it,
//! given back what its export lost, and each difference kept as it was or taken as it came, as
//! whoever edits it says.

use std::collections::HashMap;
use std::path::Path;

use engine::core::content::gltf;
use engine::systems::area::prop::{Footprint, PropDef};
use ui::egui::{Rect, Ui};

use super::model::Model;
use super::repair::{self, ModelPart, PartChoice, RepairedModel};
use super::taking::taken_in;
use crate::app::Editor;
use crate::landing::ComesInSight;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, FileBytes, ProjectFiles, files, saved_label};
use crate::views::prop::{self, doubt};

/// The models other programs saved since the game was opened.
#[derive(Default)]
pub struct ReturnedModels {
    models: HashMap<String, ReturnedModel>,
    refused: HashMap<String, RefusedModel>,
    /// The model whose list was opened again last, brought in sight.
    opened: Option<(String, ComesInSight)>,
}

/// A model another program saved, beside the version it was before.
pub struct ReturnedModel {
    pub repaired: RepairedModel,
    /// Whether the list of what changed is put away.
    pub put_away: bool,
    /// The hash of the file as it was last written of what came back.
    written: String,
}

/// A model another program saved that can't be taken in.
struct RefusedModel {
    came: String,
    reason: String,
}

impl ReturnedModels {
    /// What came back as the model at `path`, while that is what the game has.
    pub fn of(&self, files: &ProjectFiles, path: &str) -> Option<&ReturnedModel> {
        let returned = self.models.get(path)?;
        (files.hash_of(path).as_ref() == Some(&returned.written)).then_some(returned)
    }

    /// Why the model at `path` as another program saved it can't be taken in.
    pub fn refusal(&self, files: &ProjectFiles, path: &str) -> Option<&str> {
        let refused = self.refused.get(path)?;
        (files.hash_of(path).as_ref() == Some(&refused.came)).then_some(&refused.reason)
    }

    /// The path of every model known to have come back.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        let known = self.models.keys().chain(self.refused.keys());
        known.map(String::as_str)
    }

    pub(crate) fn put_away(&mut self, path: &str) {
        if let Some(returned) = self.models.get_mut(path) {
            returned.put_away = true;
        }
    }

    /// Opens the lists of the models at `paths` that were put away, the first of them in sight.
    pub(crate) fn open_again(&mut self, paths: &[String]) {
        for path in paths {
            if let Some(returned) = self.models.get_mut(path) {
                returned.put_away = false;
            }
        }
        let first = paths.first().cloned();
        self.opened = first.map(|path| (path, ComesInSight::default()));
    }

    /// Tells that the list of the model at `path` was drawn in `rect`.
    pub(crate) fn drawn(&mut self, ui: &Ui, path: &str, rect: Rect) {
        if let Some((opened, sight)) = &mut self.opened
            && opened == path
        {
            sight.drawn(ui, rect);
        }
    }
}

/// Which step of the history what is written of a returned model belongs to.
enum WrittenIn {
    /// The step that took it in, while that is the last one.
    ItsStep,
    /// One of its own.
    NewStep,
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
        take_back_or_tell(editor, path, (&was, &came), WrittenIn::ItsStep);
    }
}

/// Takes back `came`, what another program made of the model at `path` as it was lent to it.
///
/// Whether it was taken: a copy that wasn't is left where it was saved.
pub(crate) fn lent_came_back(editor: &mut Editor, path: &str, came: &[u8]) -> bool {
    let was = (editor.project.as_ref()).and_then(|project| project.files.get(path));
    was.is_some_and(|was| take_back_or_tell(editor, path, (&was, came), WrittenIn::NewStep))
}

/// Puts `came` in place of the model at `path`, repaired from that and with each difference a
/// choice.
pub fn replaced(editor: &mut Editor, path: &str, came: &[u8]) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let was = project.files.get(path).ok_or("the model is gone")?;
    take_back(editor, path, (&was, came), WrittenIn::NewStep)
}

/// Compares the model at `path` with `old`, an earlier file of it, and repairs it from that.
pub fn compare_with(editor: &mut Editor, path: &str, old: &Path) -> Result<(), String> {
    let was = std::fs::read(old).map_err(|error| format!("{}: {error}", old.display()))?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let came = project.files.get(path).ok_or("the model is gone")?;
    take_back(editor, path, (&was, &came), WrittenIn::NewStep)
}

/// Marks the model at `path` as finished, exactly as it stands.
pub fn take_as_it_is(editor: &mut Editor, path: &str) -> Result<(), String> {
    let name = named(editor, path);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let bytes = project.files.get(path).ok_or("the model is gone")?;
    gltf::inspect(&bytes)?;
    let signed = gltf::sign(&bytes).ok_or("it isn't a glTF binary")?;
    let written = files::hash(&signed);
    let doubted = doubt::outlined(editor, path)
        .filter(|(prop, outline)| doubt::is_open(editor, prop, outline) == Some(true));
    if let Some((prop, outline)) = doubted {
        doubt::ask(editor, &prop, written, &outline);
    }
    let mut edit = ContentEdit::new(format!("Take {name}'s model as it is"));
    edit.write(path, FileBytes::from(signed));
    editor.try_apply(edit)
}

/// Puts back the version kept of the model at `path`.
pub fn put_back(editor: &mut Editor, path: &str) -> Result<(), String> {
    let name = named(editor, path);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let kept = project.kept_models.as_ref();
    let good = kept.and_then(|kept| kept.of(path));
    let good = good.ok_or("no earlier version of it is kept")?;
    let mut edit = ContentEdit::new(format!("Put back {name}'s model"));
    edit.write(path, FileBytes::from(good));
    editor.try_apply(edit)
}

/// Makes `choice` of `part` of the model at `path`.
pub fn choose(
    editor: &mut Editor,
    path: &str,
    part: &ModelPart,
    choice: PartChoice,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let known = &mut editor.views.returned;
    known
        .of(&project.files, path)
        .ok_or("what changed is no longer known")?;
    if let Some(returned) = known.models.get_mut(path) {
        returned.repaired.choose(part, choice);
    }
    write_back(editor, path, WrittenIn::ItsStep)
}

fn take_back_or_tell(
    editor: &mut Editor,
    path: &str,
    both: (&[u8], &[u8]),
    step: WrittenIn,
) -> bool {
    let taken = take_back(editor, path, both, step);
    if let Err(reason) = &taken {
        let reason = reason.clone();
        let name = named(editor, path);
        editor.warn(format!("{name}'s model: {reason}"));
        let came = files::hash(both.1);
        let refused = RefusedModel { came, reason };
        (editor.views.returned.refused).insert(path.to_owned(), refused);
    }
    taken.is_ok()
}

fn take_back(
    editor: &mut Editor,
    path: &str,
    (was, came): (&[u8], &[u8]),
    step: WrittenIn,
) -> Result<(), String> {
    let returned = ReturnedModel {
        repaired: repair::repaired(was, came)?,
        put_away: false,
        written: String::new(),
    };
    let put_back = !returned.repaired.kept.is_empty();
    let known = &mut editor.views.returned;
    let before = known.models.insert(path.to_owned(), returned);
    if let Err(reason) = write_back(editor, path, step) {
        let known = &mut editor.views.returned.models;
        match before {
            Some(before) => known.insert(path.to_owned(), before),
            None => known.remove(path),
        };
        return Err(reason);
    }
    let name = named(editor, path);
    editor.tell(if put_back {
        format!("{name} came back from another program · what its export lost was put back")
    } else {
        format!("{name} came back from another program")
    });
    Ok(())
}

/// Writes the model at `path` as its choices make it. An outline fitted to the model as it was
/// follows it.
fn write_back(editor: &mut Editor, path: &str, step: WrittenIn) -> Result<(), String> {
    let tall = prop::walker(editor);
    let returned = editor.views.returned.models.get(path);
    let returned = returned.ok_or("what changed is no longer known")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let taken = taken_in(&project.files, path, returned.repaired.model())?;
    let label = saved_label(path);
    let mut edit = match step {
        WrittenIn::ItsStep => ContentEdit::new(label.clone()).amending(&label),
        WrittenIn::NewStep => ContentEdit::new(label),
    };
    let key = content_holding(path).unwrap_or(path);
    let mut doubted = None;
    if let (Some(tall), Ok(row)) = (tall, project.read::<PropDef>(key)) {
        let fitted = |bytes: &[u8]| Footprint::fitted(&gltf::triangles(bytes).ok()?, tall);
        let now = project.files.get(path).and_then(|now| fitted(&now));
        let was = fitted(&Model::write(returned.repaired.was().clone()));
        let follows = [&was, &now].contains(&&Some(row.footprint.clone()));
        let fits = fitted(&taken.glb);
        // What was said of the outline holds for as long as the choices leave the shape alone.
        let said = doubt::is_open(editor, key, &row.footprint) == Some(false) && fits == now;
        if follows && let Some(footprint) = fits {
            let mut prop = (*row).clone();
            prop.footprint = footprint;
            edit.write_content(project, key, &prop)?;
        } else if fits != was && !said {
            doubted = Some(row.footprint.clone());
        }
    }
    let written = files::hash(&taken.glb);
    taken.write(&mut edit, path);
    if let Some(outline) = doubted {
        doubt::ask(editor, key, written.clone(), &outline);
    }
    editor.try_apply(edit)?;
    if let Some(returned) = editor.views.returned.models.get_mut(path) {
        returned.written = written;
    }
    Ok(())
}

/// What the model at `path` is called where it is told of: the thing it is the model of, or the
/// file itself.
fn named(editor: &mut Editor, model: &str) -> String {
    editor.name_of(content_holding(model).unwrap_or(model))
}
