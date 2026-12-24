use std::collections::BTreeMap;

use serde_json::Value;

use super::{Chosen, Dragged, PickSource, PickedKey, PickerCandidate, PickerNew};
use crate::forms::FormCx;
use crate::icons::{self, KindIcon};

/// The headings the things of a kind are listed under, which are nothing but the words the things
/// themselves hold: one is there while a thing holds it.
pub(crate) struct HeadingSource {
    table: &'static str,
    /// Where a thing holds its heading.
    pointer: &'static str,
    kind: String,
}

impl HeadingSource {
    pub fn of(table: &'static str, pointer: &'static str) -> HeadingSource {
        HeadingSource {
            table,
            pointer,
            kind: format!("{table}{pointer}"),
        }
    }

    /// The headings in use, each with how many things are under it.
    fn in_use(&self, cx: &FormCx) -> BTreeMap<String, usize> {
        let mut used = BTreeMap::new();
        for path in cx.project.names_of(self.table) {
            let laid = cx.project.laid_json(&path);
            let held = laid.as_ref().and_then(|laid| laid.pointer(self.pointer));
            if let Some(heading) = held.and_then(Value::as_str).filter(|held| !held.is_empty()) {
                *used.entry(heading.to_owned()).or_default() += 1;
            }
        }
        used
    }

    fn pick(&self, heading: &str) -> PickedKey {
        PickedKey::new(self.table, heading)
    }
}

impl PickSource for HeadingSource {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn one(&self) -> String {
        "heading".to_owned()
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let used = self.in_use(cx).into_iter();
        used.map(|(heading, count)| PickerCandidate {
            pick: self.pick(&heading),
            name: heading,
            folder: "In use".to_owned(),
            note: Some(count.to_string()),
            blocked: None,
        })
        .collect()
    }

    fn news(&self, cx: &FormCx, typed: &str) -> Option<PickerNew> {
        if typed.is_empty() {
            return Some(PickerNew {
                label: "New heading: type it above".to_owned(),
                gives: None,
            });
        }
        let sought = typed.to_lowercase();
        let used = self.in_use(cx);
        let there = used.keys().any(|used| used.to_lowercase() == sought);
        (!there).then(|| PickerNew {
            label: format!("New heading “{typed}”"),
            gives: Some(Chosen::Pick(self.pick(typed))),
        })
    }

    fn accepts(&self, _: &FormCx, _: &Dragged) -> Result<PickedKey, String> {
        Err("this takes a heading".to_owned())
    }

    fn named(&self, _: &FormCx, pick: &PickedKey) -> String {
        pick.key.clone()
    }

    fn icon(&self, _: &PickedKey) -> KindIcon {
        icons::of_table(self.table)
    }
}
