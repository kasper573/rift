//! What the steps of a load build of the rows content holds, told piece by piece.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt::Debug;

use super::files::{FileShape, SETTINGS};
use super::id::{ContentScope, with_content};
use super::load::ContentRegistry;
use super::table::Content;

/// What a step builds into content with [`Loading::built`](super::Loading::built). Content that
/// follows its files holds the same as what a load of those files would, and the pieces tell
/// whether it does.
pub trait BuiltOfRows: Any + Send + Sync {
    /// Whether it may still hold pieces of what nothing asks for any more, which do no harm.
    const KEEPS_MORE: bool = false;

    /// Each piece of it by what it is of, told so that two that differ in anything their readers
    /// see are told otherwise. It is called in the scope of `content`, which it is built into, so
    /// what holds an id tells the path it stands for.
    fn pieces(&self, content: &Content) -> BTreeMap<String, String>;
}

/// The pieces of one thing built into content, and whether it may hold more than it has to.
#[derive(Clone, Debug, PartialEq)]
pub struct ToldPieces {
    pub keeps_more: bool,
    pub pieces: BTreeMap<String, String>,
}

impl Content {
    /// All this content holds of a game of `registry`: every row by the name of its type, the
    /// settings, and what is built of them by what it is called.
    pub fn told(&self, registry: &ContentRegistry) -> BTreeMap<&'static str, ToldPieces> {
        let mut told = self.built_of_rows();
        let (rows, _) = with_content(ContentScope::of(self), || {
            let types = registry.row_loaders().iter();
            let mut rows: BTreeMap<&'static str, BTreeMap<String, String>> = types
                .map(|loader| {
                    let table = self.table_named(loader.name());
                    let read = table.map_or_else(Vec::new, |table| table.read_rows());
                    let in_order = loader.shape() == FileShape::Row;
                    let told = read.into_iter().enumerate().map(|(place, read)| {
                        let place = in_order.then_some(place);
                        let fields = loader.to_json(read.row.as_ref()).ok();
                        (read.path, format!("{place:?} {fields:?}"))
                    });
                    (loader.name(), told.collect())
                })
                .collect();
            let settings = registry.settings_loader();
            let settings = settings.and_then(|loader| loader.earlier(self));
            let settings = settings.map(|settings| (String::new(), format!("{settings:?}")));
            rows.insert(SETTINGS, settings.into_iter().collect());
            rows
        });
        told.extend(rows.into_iter().map(|(table, pieces)| {
            let keeps_more = false;
            (table, ToldPieces { keeps_more, pieces })
        }));
        told
    }
}

/// Each of `held`, a value by what it is of, as [`BuiltOfRows::pieces`] tells pieces.
pub fn pieces_of<K: Debug, V: Debug>(
    held: impl IntoIterator<Item = (K, V)>,
) -> BTreeMap<String, String> {
    let held = held.into_iter();
    held.map(|(of, value)| (format!("{of:?}"), format!("{value:?}")))
        .collect()
}
