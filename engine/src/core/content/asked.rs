use std::any::{Any, TypeId};
use std::sync::{Arc, Mutex};

use super::table::Content;

/// Something of a content that was asked for: one row, what one file goes by, or, where it was asked
/// for as a whole, a table or a value built into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentAsk {
    Row(TypeId, u32),
    Name(TypeId, u32),
    Table(TypeId),
    Built(TypeId),
}

/// What was asked of the content it was handed out with.
#[derive(Default)]
pub struct ContentRecord(Mutex<Vec<ContentAsk>>);

impl ContentRecord {
    pub(super) fn note(&self, ask: ContentAsk) {
        let mut asks = self.0.lock().expect("a record");
        if asks.last() != Some(&ask) {
            asks.push(ask);
        }
    }

    /// What was asked since it was last taken, each once and in order.
    pub fn take(&self) -> Vec<ContentAsk> {
        let mut asks = std::mem::take(&mut *self.0.lock().expect("a record"));
        asks.sort_unstable();
        asks.dedup();
        asks
    }
}

impl Content {
    /// Whether `ask` gives the very same of this content as it gave of `was`.
    pub fn answers_alike(&self, was: &Content, ask: ContentAsk) -> bool {
        match ask {
            _ if self.is(was) => true,
            ContentAsk::Row(table, id) => {
                let row = |content: &Content| content.any_table(table)?.row_of(id);
                same(row(self), row(was))
            }
            ContentAsk::Name(table, id) => match (self.any_table(table), was.any_table(table)) {
                (Some(now), Some(was)) => now.files().names_alike(was.files(), id),
                (now, was) => now.is_none() && was.is_none(),
            },
            ContentAsk::Table(table) => match (self.any_table(table), was.any_table(table)) {
                (Some(now), Some(was)) => std::ptr::addr_eq(now, was),
                (now, was) => now.is_none() && was.is_none(),
            },
            ContentAsk::Built(built) => same(self.any_built(built), was.any_built(built)),
        }
    }
}

fn same(now: Option<Arc<dyn Any + Send + Sync>>, was: Option<Arc<dyn Any + Send + Sync>>) -> bool {
    match (now, was) {
        (Some(now), Some(was)) => std::ptr::addr_eq(Arc::as_ptr(&now), Arc::as_ptr(&was)),
        (now, was) => now.is_none() && was.is_none(),
    }
}
