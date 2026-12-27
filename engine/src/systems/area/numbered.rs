use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::RowCheck;

/// Files by the numbers a map of an area's ground names them by. A number once given is never
/// another's, so what the map holds keeps meaning what it did; numbers may be missing.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Numbered<Id>(pub BTreeMap<u8, Id>);

impl<Id> Default for Numbered<Id> {
    fn default() -> Numbered<Id> {
        Numbered(BTreeMap::new())
    }
}

/// The highest number a map can name: the one after it is how a map leaves a stretch unsaid.
const LAST: u8 = u8::MAX - 1;

impl<Id: Copy + PartialEq> Numbered<Id> {
    /// `ids`, numbered from 0 in their order.
    pub fn of(ids: impl IntoIterator<Item = Id>) -> Numbered<Id> {
        Numbered((0..=LAST).zip(ids).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, number: u8) -> Option<Id> {
        self.0.get(&number).copied()
    }

    /// Whether `other` lists something at every number this does.
    pub(super) fn numbers_among(&self, other: &Numbered<Id>) -> bool {
        self.0.keys().all(|number| other.0.contains_key(number))
    }

    /// The lowest number `id` goes by.
    pub fn number_of(&self, id: Id) -> Option<u8> {
        (self.0.iter()).find_map(|(number, listed)| (*listed == id).then_some(*number))
    }

    /// The number `id` goes by, which is the lowest free one from now on where it had none: none
    /// where every number is taken.
    pub fn number(&mut self, id: Id) -> Option<u8> {
        if let Some(number) = self.number_of(id) {
            return Some(number);
        }
        let free = (0..=LAST).find(|number| !self.0.contains_key(number))?;
        self.0.insert(free, id);
        Some(free)
    }

    /// Refuses a number no map can name, at `pointer`.
    pub(super) fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if self.0.contains_key(&u8::MAX) {
            cx.error(
                format!("{pointer}/{}", u8::MAX),
                "number out of range",
                u8::MAX,
                format!("numbers 0 to {LAST}"),
            );
        }
    }

    /// Every file at the place of its number, the first of them at each number that is missing.
    pub fn in_order(&self) -> Vec<Id> {
        let Some((last, _)) = self.0.last_key_value() else {
            return Vec::new();
        };
        let Some(first) = self.0.values().next().copied() else {
            return Vec::new();
        };
        (0..=*last)
            .map(|number| self.get(number).unwrap_or(first))
            .collect()
    }
}
