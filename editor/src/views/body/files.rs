//! The model files of a body: its own, those its clips lie in, and those of its pieces.

use std::collections::BTreeSet;

use engine::systems::actor::body::BodyDef;
use ui::egui::Ui;
use ui::{face, space, words};

use crate::app::Editor;
use crate::import::returning;
use crate::names::in_words;
use crate::views::returned::{self, ThingModel};

/// How many of its files no version is known of are asked about at once.
const ASKED_AT_ONCE: usize = 3;

/// Every model file of `body`: the one it is drawn from first, and each once.
pub(crate) fn models_of(body: &BodyDef) -> Vec<ThingModel> {
    let drawn = body
        .model
        .drawn()
        .map(|model| (model, "Its model".to_owned()));
    let rig = body
        .model
        .rig()
        .map(|model| (model, "Its joints".to_owned()));
    let clips = body.retarget.iter().flat_map(|from| &from.clips);
    let clips = clips.map(|model| (model, "Clips".to_owned()));
    let pieces = body.pieces().flat_map(|(group, piece, held)| {
        let is = format!(
            "{} · {piece}",
            words::capitalised(&in_words(group.as_str()))
        );
        held.files.iter().map(move |model| (model, is.clone()))
    });
    let mut seen = BTreeSet::new();
    (drawn.into_iter().chain(rig).chain(clips).chain(pieces))
        .filter(|(model, _)| seen.insert(model.as_str().to_owned()))
        .map(|(model, is)| ThingModel {
            path: model.as_str().to_owned(),
            is,
        })
        .collect()
}

/// What is to be looked at of the files of `body` after another program saved them.
pub(super) fn cards(editor: &mut Editor, ui: &mut Ui, body: &BodyDef) {
    let mut asked = 0;
    let mut waiting = 0;
    for model in models_of(body) {
        let files = editor.project.as_ref().map(|project| &project.files);
        let known = files.is_some_and(|files| {
            let returned = &editor.views.returned;
            returned.of(files, &model.path).is_some()
                || returned.refusal(files, &model.path).is_some()
        });
        if !known && returned::is_unsigned(editor, &model.path) {
            asked += 1;
            if asked > ASKED_AT_ONCE {
                waiting += 1;
                continue;
            }
        }
        returned::cards(editor, ui, &model.path, Some(body));
    }
    if waiting > 0 {
        ui.label(face::small_faint(format!(
            "{} more of its files {} saved by another program too",
            waiting,
            if waiting == 1 { "was" } else { "were" }
        )));
        space::group(ui);
    }
}

/// Gives the body of `model` the model in the file at `from` in its place, compared as one another
/// program saved.
pub fn replace(editor: &mut Editor, model: &str, from: &std::path::Path) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|error| format!("{}: {error}", from.display()))?;
    returning::replaced(editor, model, &bytes)
}
