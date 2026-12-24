use engine::core::audio::playback::SfxDef;
use engine::core::content::{ContentFile, SchemaMark, parent_of};

use super::rows::{named_in_a_file, new_label};
use super::{Chosen, Dragged, PickSource, PickedKey, PickerCandidate, PickerNew};
use crate::forms::{FormAction, FormCx};
use crate::icons::{self, KindIcon};
use crate::names::title_of_file;
use crate::schema;
use crate::views::letters;

/// The sets of letters a voice may speak with, each the folder its clips lie in.
pub(super) struct LettersSource {
    path: String,
}

impl LettersSource {
    pub(super) fn at(path: &str) -> LettersSource {
        LettersSource {
            path: path.to_owned(),
        }
    }
}

impl PickSource for LettersSource {
    fn kind(&self) -> &str {
        "letters"
    }

    fn one(&self) -> String {
        "set of letters".to_owned()
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let sets = letters::sets(cx.project).into_iter();
        sets.map(|folder| PickerCandidate {
            name: title_of_file(&folder),
            folder: parent_of(&folder).to_owned(),
            note: None,
            blocked: None,
            pick: PickedKey::new(self.kind(), folder),
        })
        .collect()
    }

    fn news(&self, cx: &FormCx, typed: &str) -> Option<PickerNew> {
        let takes = |shape: &_, at: &_| SchemaMark::AssetFolder.is_on(schema::non_null(shape, at));
        named_in_a_file(cx, &self.path, takes).then(|| PickerNew {
            label: new_label("letters", typed),
            gives: Some(Chosen::New(FormAction::NewLetters {
                path: self.path.clone(),
                name: typed.to_owned(),
            })),
        })
    }

    fn accepts(&self, _cx: &FormCx, _dragged: &Dragged) -> Result<PickedKey, String> {
        Err("this takes a set of letters".to_owned())
    }

    fn named(&self, _cx: &FormCx, pick: &PickedKey) -> String {
        title_of_file(&pick.key)
    }

    fn icon(&self, _pick: &PickedKey) -> KindIcon {
        icons::of_table(SfxDef::TABLE)
    }

    fn opens(&self, pick: &PickedKey) -> Option<FormAction> {
        Some(FormAction::OpenLetters(pick.key.clone()))
    }
}
