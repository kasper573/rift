use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;

/// A number at each rank of a skill, or each level of a class: in a file one number, the same at all
/// of them, or a list with one for each. It is always the whole number, never what a rank adds.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::Steps.with(true))]
#[serde(untagged)]
pub enum PerRank<T> {
    #[schemars(title = "The same for all")]
    Same(T),
    #[schemars(title = "One for each")]
    Each(Vec<T>),
}

impl<T: Copy> PerRank<T> {
    /// The number at the rank `rank`, the first being 1. Past the last it stays what it was there,
    /// and before the first there is none.
    pub fn at(&self, rank: usize) -> Option<T> {
        let place = rank.checked_sub(1)?;
        match self {
            PerRank::Same(all) => Some(*all),
            PerRank::Each(each) => each.get(place).or(each.last()).copied(),
        }
    }

    pub fn numbers(&self) -> &[T] {
        match self {
            PerRank::Same(all) => std::slice::from_ref(all),
            PerRank::Each(each) => each,
        }
    }

    /// How many ranks it tells apart, where it does.
    pub fn told_apart(&self) -> Option<usize> {
        match self {
            PerRank::Same(_) => None,
            PerRank::Each(each) => Some(each.len()),
        }
    }

    pub fn map<U>(&self, to: impl Fn(T) -> U) -> PerRank<U> {
        match self {
            PerRank::Same(all) => PerRank::Same(to(*all)),
            PerRank::Each(each) => PerRank::Each(each.iter().map(|one| to(*one)).collect()),
        }
    }
}

impl<T> From<T> for PerRank<T> {
    fn from(all: T) -> PerRank<T> {
        PerRank::Same(all)
    }
}
