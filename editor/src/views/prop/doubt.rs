//! Outlines that may no longer fit: a prop's outline is kept as it was while its model changed, and
//! whoever works on the prop says what it is to be.

use std::collections::BTreeMap;

use engine::core::content::files::without_extension;
use engine::systems::area::prop::{Footprint, PropDef};
use serde::{Deserialize, Serialize};

use super::model_file;
use crate::app::Editor;
use crate::project::ProjectFiles;
use crate::views::returned;

/// The outlines kept as they were while their prop's model changed: of each prop, the one it had
/// by the hash of each model it was kept under, so a step undone finds its question again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeptOutlines(BTreeMap<String, BTreeMap<String, Footprint>>);

impl KeptOutlines {
    fn keep(&mut self, files: &ProjectFiles, prop: &str, model: String, outline: Footprint) {
        self.0.retain(|prop, _| files.contains(&model_file(prop)));
        let kept = self.0.entry(prop.to_owned()).or_default();
        kept.insert(model, outline);
    }

    /// Has what is kept of each prop go where `moved` says its file went.
    pub(crate) fn follow(&mut self, moved: &impl Fn(&str) -> Option<String>) {
        let kept = std::mem::take(&mut self.0).into_iter();
        let to = |prop: String| moved(&prop).unwrap_or(prop);
        self.0 = kept.map(|(prop, kept)| (to(prop), kept)).collect();
    }
}

/// Whether `outline`, that of the prop at `key`, was fitted or drawn for another model than the one
/// it has and nobody said since what it is to be: none for a model it was never asked of.
pub(crate) fn is_open(editor: &Editor, key: &str, outline: &Footprint) -> Option<bool> {
    match kept_under(editor, key)? {
        (_, Some(kept)) => Some(kept == outline),
        (_, None) => returned::is_unsigned(editor, &model_file(key)).then_some(true),
    }
}

/// The hash of the model the prop at `key` has, and the outline kept under it.
fn kept_under<'e>(editor: &'e Editor, key: &str) -> Option<(String, Option<&'e Footprint>)> {
    let hash = editor.project.as_ref()?.files.hash_of(&model_file(key))?;
    let kept = editor
        .remembered()
        .and_then(|game| game.outlines.0.get(key));
    let kept = kept.and_then(|kept| kept.get(&hash));
    Some((hash, kept))
}

/// Has the page of the prop at `key` ask whether `outline` fits the model whose hash is `model`,
/// until it has another.
pub(crate) fn ask(editor: &mut Editor, key: &str, model: String, outline: &Footprint) {
    let Some(project) = editor.project.as_ref().filter(|_| !outline.is_none()) else {
        return;
    };
    let files = project.files.clone();
    let outline = outline.clone();
    editor.remember(|game| game.outlines.keep(&files, key, model, outline));
}

/// Whether the page of the prop at `key` asks if `outline` fits the model it has. That of a model
/// nobody took in yet asks from when it is first shown.
pub(super) fn asks(editor: &mut Editor, key: &str, outline: &Footprint) -> bool {
    if outline.is_none() || is_open(editor, key, outline) != Some(true) {
        return false;
    }
    if let Some((hash, None)) = kept_under(editor, key) {
        ask(editor, key, hash, outline);
    }
    true
}

/// The prop whose own model lies at `path`, and the outline it has.
pub(crate) fn outlined(editor: &Editor, path: &str) -> Option<(String, Footprint)> {
    let key = without_extension(path)?;
    let row = editor.read::<PropDef>(key)?.ok()?;
    Some((key.to_owned(), row.footprint.clone()))
}
