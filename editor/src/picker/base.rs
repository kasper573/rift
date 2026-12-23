use engine::core::content::{ContentFile, parent_of};
use engine::systems::actor::ModelDef;

use super::rows::{called, new_label};
use super::{Dragged, PickSource, PickedKey, PickerCandidate, PickerNew};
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
    fn blocked(&self, cx: &FormCx, path: &str) -> Option<String> {
        let reader = cx.project.reader();
        let base = reader.scope().files_named(self.table)?.base_of(path);
        if let Some(base) = base {
            let base = name_of_thing(cx.project, base);
            return Some(format!("is based on {base}, so nothing can be based on it"));
        }
        if self.table != ModelDef::TABLE {
            return None;
        }
        let moves_on = |path: &str| Some(cx.project.read::<ModelDef>(path).ok()?.skeleton);
        let (own, other) = (moves_on(self.key)?, moves_on(path)?);
        (own != other).then(|| "is a body of another skeleton".to_owned())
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
            .filter(|path| path != self.key)
            .map(|path| PickerCandidate {
                name: name_of_thing(cx.project, &path),
                folder: parent_of(&path).to_owned(),
                blocked: self.blocked(cx, &path),
                pick: PickedKey::new(self.table, path),
            })
            .collect()
    }

    fn news(&self, cx: &FormCx, typed: &str) -> Option<PickerNew> {
        (!cx.shapes.is_closed(self.table)).then(|| PickerNew {
            label: new_label(&self.one(), typed),
            action: FormAction::NewBase {
                name: called(self.table, typed),
            },
        })
    }

    fn accepts(&self, cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String> {
        match dragged {
            Dragged::Row { table, key } if table == self.table && key != self.key => {
                match self.blocked(cx, key) {
                    Some(reason) => Err(format!("{} {reason}", name_of_thing(cx.project, key))),
                    None => Ok(PickedKey::new(self.table, key.as_str())),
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
