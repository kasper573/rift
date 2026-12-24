use engine::core::content::{AssetKind, SchemaMark, parent_of};

use super::rows::named_in_a_file;
use super::{Chosen, Dragged, PickSource, PickedKey, PickerCandidate, PickerNew};
use crate::forms::{FormAction, FormCx};
use crate::icons::{self, KindIcon};
use crate::names::title_of_file;
use crate::schema;

/// Media files of one kind, wherever they sit outside a bundle.
pub struct AssetSource {
    kind: AssetKind,
    path: String,
}

impl AssetSource {
    pub fn of(kind: AssetKind, path: &str) -> AssetSource {
        AssetSource {
            kind,
            path: path.to_owned(),
        }
    }
}

impl PickSource for AssetSource {
    fn kind(&self) -> &str {
        self.kind.into()
    }

    fn one(&self) -> String {
        match self.kind {
            AssetKind::Image => "picture",
            AssetKind::Audio => "sound file",
            AssetKind::Model => "model file",
        }
        .to_owned()
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let index = cx.files.index();
        let media = index.media.iter();
        media
            .filter(|path| AssetKind::of(path) == Some(self.kind))
            .map(|path| PickerCandidate {
                pick: PickedKey::new(self.kind(), path),
                name: title_of_file(path),
                folder: parent_of(path).to_owned(),
                note: None,
                blocked: None,
            })
            .collect()
    }

    fn news(&self, cx: &FormCx, _typed: &str) -> Option<PickerNew> {
        let kind = self.kind();
        let takes = |shape: &_, at: &_| {
            SchemaMark::Asset.text_on(schema::non_null(shape, at)) == Some(kind)
        };
        named_in_a_file(cx, &self.path, takes).then(|| PickerNew {
            label: "Take one from a file…".to_owned(),
            gives: Some(Chosen::New(FormAction::TakeFile {
                kind: self.kind,
                path: self.path.clone(),
            })),
        })
    }

    fn accepts(&self, _cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String> {
        let takes = format!("this takes a {}", self.one());
        let Dragged::Asset(path) = dragged else {
            return Err(format!("{takes}, not a thing of the game"));
        };
        if AssetKind::of(path) != Some(self.kind) {
            return Err(format!("{takes}, not {}", title_of_file(path)));
        }
        Ok(PickedKey::new(self.kind(), path.as_str()))
    }

    fn named(&self, _cx: &FormCx, pick: &PickedKey) -> String {
        title_of_file(&pick.key)
    }

    fn icon(&self, pick: &PickedKey) -> KindIcon {
        icons::of_media(&pick.key)
    }
}
