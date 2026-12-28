use std::any::{Any, TypeId, type_name};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use super::ContentFile;
use super::id::ContentScope;
use super::media::GltfInfos;
use super::table::Content;
use super::text::ThingRef;

/// Something told of a row: whoever asks for it alone rests on that, whatever else of the row is
/// otherwise.
pub trait RowFact: PartialEq + 'static {
    type Row: ContentFile;

    fn of(row: &Self::Row) -> Self;
}

/// Something told of a game by several of its rows, or by what was built of them: whoever asks for it
/// alone rests on that, whatever else of those is otherwise.
pub trait GameFact: PartialEq + 'static {
    fn of(content: &Content) -> Self;
}

/// A [`RowFact`] that was asked of the row at an id, or of every row, or a [`GameFact`].
#[derive(Clone)]
pub struct FactAsk {
    fact: TypeId,
    name: &'static str,
    id: Option<u32>,
    alike: fn(&Content, &Content, Option<u32>) -> bool,
}

impl FactAsk {
    pub(super) fn of<F: RowFact>(id: Option<u32>) -> FactAsk {
        FactAsk {
            fact: TypeId::of::<F>(),
            name: type_name::<F>(),
            id,
            alike: |now, was, id| now.facts_at::<F>(id) == was.facts_at::<F>(id),
        }
    }

    pub(super) fn of_game<F: GameFact>() -> FactAsk {
        FactAsk {
            fact: TypeId::of::<F>(),
            name: type_name::<F>(),
            id: None,
            alike: |now, was, _| F::of(&now.unrecorded()) == F::of(&was.unrecorded()),
        }
    }

    fn asked(&self) -> (TypeId, Option<u32>) {
        (self.fact, self.id)
    }
}

impl fmt::Debug for FactAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.id {
            Some(id) => write!(f, "{} of {id}", self.name),
            None => write!(f, "every {}", self.name),
        }
    }
}

impl PartialEq for FactAsk {
    fn eq(&self, other: &FactAsk) -> bool {
        self.asked() == other.asked()
    }
}

impl Eq for FactAsk {}

impl PartialOrd for FactAsk {
    fn partial_cmp(&self, other: &FactAsk) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FactAsk {
    fn cmp(&self, other: &FactAsk) -> Ordering {
        self.asked().cmp(&other.asked())
    }
}

impl Hash for FactAsk {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.asked().hash(state);
    }
}

/// Something of a content that was asked for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentAsk {
    Row(TypeId, u32),
    Fact(FactAsk),
    /// What the file of an id goes by.
    Name(TypeId, u32),
    /// The file of a type at a path.
    At(TypeId, Arc<str>),
    /// What players read where a text names a thing.
    Called(Arc<ThingRef>),
    /// Any row of a table, or all.
    Table(TypeId),
    /// Any of what was built into the content as a type.
    Built(TypeId),
    /// Whether anything was.
    IsBuilt(TypeId),
    /// What the loader learnt of the model at a path.
    Model(Arc<str>),
    /// Any file, or what any is called.
    Names,
}

/// What was asked of the content it was handed out with.
#[derive(Debug, Default)]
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
    pub fn answers_alike(&self, was: &Content, ask: &ContentAsk) -> bool {
        let scopes = || {
            (
                ContentScope::unrecorded(self),
                ContentScope::unrecorded(was),
            )
        };
        match *ask {
            _ if self.is(was) => true,
            ContentAsk::Row(table, id) => {
                let row = |content: &Content| content.any_table(table)?.row_of(id);
                same(row(self), row(was))
            }
            ContentAsk::Fact(ref fact) => (fact.alike)(self, was, fact.id),
            ContentAsk::Name(table, id) => match (self.any_table(table), was.any_table(table)) {
                (Some(now), Some(was)) => now.files().names_alike(was.files(), id),
                (now, was) => now.is_none() && was.is_none(),
            },
            ContentAsk::At(table, ref path) => {
                let (now, was) = scopes();
                now.finds_alike(&was, table, path)
            }
            ContentAsk::Called(ref thing) => {
                let (now, was) = scopes();
                now.reads_alike(&was, thing)
            }
            ContentAsk::Table(table) => match (self.any_table(table), was.any_table(table)) {
                (Some(now), Some(was)) => std::ptr::addr_eq(now, was),
                (now, was) => now.is_none() && was.is_none(),
            },
            ContentAsk::Built(built) => same(self.any_built(built), was.any_built(built)),
            ContentAsk::IsBuilt(built) => {
                self.any_built(built).is_some() == was.any_built(built).is_some()
            }
            ContentAsk::Model(ref path) => {
                let model = |content: &Content| {
                    let models = content.at_hand::<GltfInfos>()?;
                    models.0.get(&**path).map(Arc::as_ptr)
                };
                model(self) == model(was)
            }
            ContentAsk::Names => {
                let (now, was) = scopes();
                now.knows_alike(&was)
            }
        }
    }
}

fn same(now: Option<Arc<dyn Any + Send + Sync>>, was: Option<Arc<dyn Any + Send + Sync>>) -> bool {
    match (now, was) {
        (Some(now), Some(was)) => std::ptr::addr_eq(Arc::as_ptr(&now), Arc::as_ptr(&was)),
        (now, was) => now.is_none() && was.is_none(),
    }
}
