//! What every thing of a kind starts from, edited as a page of its own: how many things take each
//! value, and how the starter's default file has it.

use std::collections::{HashMap, HashSet};

use engine::core::content::{DefaultUse, SETTINGS};
use engine::systems::registry;
use serde_json::Value;
use ui::words;

use super::FormCx;
use super::standing::{FieldOf, Standing, says_nothing, worded};
use crate::findings;
use crate::lists::one_of_kind;
use crate::project::Project;
use crate::schema;
use crate::templates;

pub(crate) struct StartsFrom {
    table: &'static str,
    /// What one thing of the kind is called.
    pub one: String,
    pub things: usize,
    uses: HashMap<String, DefaultUse>,
    groups: HashSet<String>,
    starters: Value,
}

impl StartsFrom {
    /// What things of the kind the default file at `path` is of start from: none for any other
    /// file, and for the game's settings, which are one of their kind.
    pub(crate) fn of(project: &Project, path: &str) -> Option<StartsFrom> {
        let table = registry()
            .default_of(path)
            .filter(|table| *table != SETTINGS)?;
        let laid = project.reader().laid(path)?;
        let groups: HashSet<String> = laid.groups.iter().cloned().collect();
        let pointers: Vec<String> = laid.values.into_iter().chain(laid.groups).collect();
        let uses = project.reader().default_uses(table, &pointers);
        let starters = templates::starters_default(table)
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        Some(StartsFrom {
            table,
            one: one_of_kind(table),
            things: project.files.index().paths_of(table).count(),
            uses: pointers.into_iter().zip(uses).collect(),
            groups,
            starters,
        })
    }

    /// How many things take the value at `pointer` from here, and how many say their own.
    pub(crate) fn use_of(&self, pointer: &str) -> Option<DefaultUse> {
        self.uses.get(pointer).copied()
    }

    /// The same in words.
    pub(crate) fn used(&self, pointer: &str) -> Option<String> {
        let uses = self.use_of(pointer)?;
        let own = match uses.own {
            0 => String::new(),
            1 => " · 1 says its own".to_owned(),
            own => format!(" · {} say their own", words::thousands(own)),
        };
        let of = words::thousands(self.things);
        Some(format!(
            "{} of {of} use it{own}",
            words::thousands(uses.taken)
        ))
    }

    /// What the starter's default file states at `pointer`.
    pub(crate) fn starters(&self, pointer: &str) -> Option<&Value> {
        let value = self.starters.pointer(pointer);
        value.filter(|value| !value.is_null())
    }

    pub(super) fn standing(
        &self,
        cx: &FormCx,
        field: FieldOf,
        value: Option<&Value>,
        path: &str,
    ) -> Standing {
        let off = field.may_go(cx.root);
        let held = value.filter(|value| !says_nothing(cx.root, field, value));
        let around = path.rsplit_once('/').map_or("", |(around, _)| around);
        if !(around.is_empty() || self.groups.contains(around)) {
            return match held {
                Some(_) => Standing::Set { off },
                None if field.may_lack(cx.root) => Standing::Empty,
                None => Standing::Needed,
            };
        }
        if field.essential(cx.root) || field.of_base(cx.root) {
            return Standing::EachItsOwn {
                said: format!("each {} says its own", self.one),
            };
        }
        let starters = self.starters(path);
        match (held, starters) {
            (None, _) if off => Standing::Empty,
            (None, starters) => Standing::Lacking {
                offered: starters.is_some(),
            },
            (Some(held), Some(starters)) if held != starters && !self.groups.contains(path) => {
                Standing::Changed {
                    back: match worded(cx, field.schema, starters) {
                        Some(was) => format!("{was}, from the starter's"),
                        None => "as the starter has it".to_owned(),
                    },
                }
            }
            // What the starter's states too is what the kind needs: it is changed, never taken
            // off. The cross stands on what was added besides, and says whom it reaches.
            (Some(_), None) if off => Standing::Added {
                off: format!(
                    "Take {} off every {}",
                    schema::title(field.name).to_lowercase(),
                    self.one
                ),
            },
            (Some(_), _) => Standing::Set { off: false },
        }
    }

    /// Why the value at `pointer` is needed, with what the starter says.
    pub(crate) fn lacks(&self, project: &Project, pointer: &str) -> String {
        let says = findings::starters_say(project, self.table, &[pointer]);
        format!("Needed since the new release{says}.")
    }
}
