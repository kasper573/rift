use engine::core::content::parent_of;

use super::rows::{called, misfit, new_label};
use super::{Chosen, Dragged, PickSource, PickedKey, PickerCandidate, PickerNew};
use crate::forms::{FormAction, FormCx, name_of_thing};
use crate::icons::{self, KindIcon};
use crate::lists;

/// What the thing at `key`, a file of `table`, can be based on: another of its kind that is based
/// on nothing itself.
pub(crate) struct BaseSource<'a> {
    pub table: &'a str,
    pub key: &'a str,
}

impl BaseSource<'_> {
    fn fits(&self, cx: &FormCx, path: &str) -> bool {
        let reader = cx.project.reader();
        let named = reader.scope().files_named(self.table);
        named.is_none_or(|files| files.base_of(path).is_none())
    }
}

impl PickSource for BaseSource<'_> {
    fn kind(&self) -> &str {
        self.table
    }

    fn one(&self) -> String {
        lists::one_of_kind(self.table)
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let others = cx.files.paths_of(self.table).into_iter();
        others
            .filter(|path| path != self.key && self.fits(cx, path))
            .map(|path| PickerCandidate {
                name: name_of_thing(cx.project, &path),
                folder: parent_of(&path).to_owned(),
                note: None,
                pick: PickedKey::new(self.table, path),
            })
            .collect()
    }

    fn news(&self, _: &FormCx, typed: &str) -> Option<PickerNew> {
        Some(PickerNew {
            label: new_label(&self.one(), typed),
            gives: Some(Chosen::New(FormAction::NewBase {
                name: called(self.table, typed),
            })),
        })
    }

    fn accepts(&self, cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String> {
        match dragged {
            Dragged::Row { table, key } if table == self.table && key != self.key => {
                if self.fits(cx, key) {
                    Ok(PickedKey::new(self.table, key.as_str()))
                } else {
                    Err(misfit(&name_of_thing(cx.project, key)))
                }
            }
            _ => Err(format!("this takes another {}", self.one())),
        }
    }

    fn named(&self, cx: &FormCx, pick: &PickedKey) -> String {
        name_of_thing(cx.project, &pick.key)
    }

    fn icon(&self, _pick: &PickedKey) -> KindIcon {
        icons::of_table(self.table)
    }
}
