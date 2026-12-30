//! What the page of a kind knows of its fields besides what their types say of them.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};
use ui::egui::{Rect, Ui, Vec2};

use crate::project::Project;

use super::standing::{Standing, worded};
use super::{FieldOf, FormChange, FormCx};

/// Draws a field its kind has a part of its own for, within the values of the thing.
pub(crate) type DrawsField = fn(&mut Ui, &mut FormCx, &mut Map<String, Value>) -> FormChange;

/// How the entries of a field are told that are each under the thing its key names.
#[derive(Clone, Copy)]
pub(crate) struct EntryTerms {
    /// What an entry added under the thing of that key holds.
    pub fresh: fn(&FormCx, &str) -> Value,
    /// Draws the entry under that key, at that place.
    pub draws: fn(&mut Ui, &mut FormCx, &str, &mut Value, &str) -> FormChange,
}

/// Draws what is floated beside a part of the page in the room it has there.
pub(crate) type DrawsFloated = dyn Fn(&mut Ui, &FormCx, Rect) + Send + Sync;

/// What shows a part of the page as the game will, floated at the right under the part's title.
pub(crate) struct Floated {
    pub size: Vec2,
    pub draw: Box<DrawsFloated>,
}

/// Fields of a kind that belong together by what they mean, under a heading of the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PageCategory {
    pub title: &'static str,
    /// The fields in it, in their order.
    pub fields: &'static [&'static str],
}

impl PageCategory {
    /// One whose parts are drawn by whoever begins it.
    pub const fn titled(title: &'static str) -> PageCategory {
        PageCategory { title, fields: &[] }
    }
}

/// How the page of a kind shows the fields of a thing as it stands.
#[derive(Default)]
pub(crate) struct PageTerms {
    /// What the fields are sorted under, in the order of the page. One in none stands in the last.
    pub categories: &'static [PageCategory],
    pub hidden: HashSet<&'static str>,
    /// The fields drawn by a part of the kind's own, which may show others of those hidden.
    pub drawn: Vec<(&'static str, DrawsField)>,
    /// Whether every field stands on the page, a part there may be none of behind a switch, and
    /// nothing is offered to add.
    pub whole: bool,
    /// The values within groups that stand elsewhere on the page than their group, by pointer.
    pub apart: HashSet<String>,
    /// Why a part can't be switched off now, by its pointer.
    pub kept_on: HashMap<&'static str, String>,
    /// What a part begins as once it is brought on, by its pointer: nothing of its own where that
    /// isn't told.
    pub begins: HashMap<String, Value>,
    /// What follows in the thing from whatever is changed on its page.
    pub settles: Option<fn(&Project, &mut Value)>,
    /// What stands at the right of the title of a field's card, which may change the whole thing.
    pub tools: Vec<(&'static str, DrawsField)>,
    /// What stands at the head of a field's card, over what it holds, which may change the whole
    /// thing.
    pub heads: Vec<(&'static str, DrawsField)>,
    /// What floats beside the fields of a part, by the part's pointer.
    pub floated: HashMap<String, Floated>,
    pub entries: Vec<(&'static str, EntryTerms)>,
    /// What a field is called for the thing as it stands, where its type calls it something else.
    pub called: HashMap<&'static str, &'static str>,
    /// What stands under the box of a field in place of what it is for.
    pub said: HashMap<&'static str, String>,
    /// The fields that can't be added now.
    pub barred: HashSet<&'static str>,
    /// Why a field of what stands within the thing can't be there now, by its pointer.
    pub barred_within: HashMap<String, String>,
    /// What a field takes from another thing while the thing states none, and whose it is.
    pub lent: HashMap<&'static str, LentValue>,
    /// Fields that stand among what can be added while only the default states them.
    pub tucked: &'static [&'static str],
    /// Fields brought onto the page as they stand, the thing stating none of its own until one is
    /// changed: what the game takes no empty one of, or what would be written as it already is.
    pub begin_empty: &'static [&'static str],
    /// Parts that stand on the page with nothing in them, as what the page shows with them is
    /// stated.
    pub stand: Vec<&'static str>,
    /// What the line says once a row of a list is put before others.
    pub reordered: HashMap<&'static str, &'static str>,
    /// The lists whose rows each name a thing in the first of two fields or hold a word in the
    /// second, and never neither: a row is asked which before it lands.
    pub either: HashMap<&'static str, (&'static str, &'static str)>,
    /// Fields offered though the thing has them from elsewhere.
    pub offered: Vec<OfferedField>,
}

/// A field the thing takes from what lies under it that it can be given one of its own of.
pub(crate) struct OfferedField {
    pub name: &'static str,
    pub fresh: Value,
    /// What else changes as it is given it.
    pub with: Vec<(&'static str, Value)>,
}

pub(crate) struct LentValue {
    pub value: Value,
    pub from: String,
}

impl PageTerms {
    pub fn draws(&self, field: &str) -> Option<DrawsField> {
        let found = self.drawn.iter().find(|(name, _)| *name == field);
        found.map(|(_, draws)| *draws)
    }

    /// How the page tells the entries at `path`, where it does so its own way.
    pub(super) fn entries_at(&self, path: &str) -> Option<EntryTerms> {
        let found = (self.entries.iter()).find(|(name, _)| path.strip_prefix('/') == Some(name));
        found.map(|(_, terms)| *terms)
    }

    /// The category the field stands in, and its place among all fields of the page.
    pub(crate) fn category(&self, field: &str) -> Option<(PageCategory, usize)> {
        let mut before = 0;
        for category in self.categories {
            if let Some(place) = category.fields.iter().position(|name| *name == field) {
                return Some((*category, before + place));
            }
            before += category.fields.len();
        }
        self.categories.last().map(|last| (*last, before))
    }

    /// How the field stands where another thing lends it a value.
    pub(super) fn standing(&self, cx: &FormCx, field: FieldOf, stands: Standing) -> Standing {
        let Some(lent) = self.lent.get(field.name) else {
            return stands;
        };
        match stands {
            Standing::Empty | Standing::Needed => Standing::Inherited {
                from: format!("from {}", lent.from),
                off: false,
            },
            Standing::Set { .. } => Standing::Changed {
                back: match worded(cx, field.schema, &lent.value) {
                    Some(was) => format!("{was}, from {}", lent.from),
                    None => format!("as {} has it", lent.from),
                },
            },
            stands => stands,
        }
    }
}
