use std::any::{Any, TypeId, type_name};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use super::ContentFile;
use super::id::ContentScope;
use super::media::GltfInfos;
use super::table::{AnyTable, Content};
use super::text::ThingRef;

/// Something told of a row: whoever asks for it alone rests on that, whatever else of the row is
/// otherwise.
pub trait RowFact: PartialEq + 'static {
    type Row: ContentFile;

    fn of(row: &Self::Row) -> Self;
}

/// Something told of a game by several of its rows, or by what was built of them: whoever asks for it
/// alone rests on that, whatever else of those is otherwise. It is worked out once for each content.
pub trait GameFact: Clone + PartialEq + Send + Sync + 'static {
    fn of(content: &Content) -> Self;
}

/// A [`RowFact`] that was asked of the row at an id, or of every row, or a [`GameFact`].
#[derive(Clone)]
pub struct FactAsk {
    fact: TypeId,
    name: &'static str,
    id: Option<u32>,
    rests_on: AskSource,
    alike: fn(&Content, &Content, Option<u32>) -> bool,
}

impl FactAsk {
    pub(super) fn of<F: RowFact>(id: Option<u32>) -> FactAsk {
        FactAsk {
            fact: TypeId::of::<F>(),
            name: type_name::<F>(),
            id,
            rests_on: match id {
                Some(id) => AskSource::Row(TypeId::of::<F::Row>(), id),
                None => AskSource::Table(TypeId::of::<F::Row>()),
            },
            alike: |now, was, id| now.facts_at::<F>(id) == was.facts_at::<F>(id),
        }
    }

    pub(super) fn of_game<F: GameFact>() -> FactAsk {
        FactAsk {
            fact: TypeId::of::<F>(),
            name: type_name::<F>(),
            id: None,
            rests_on: AskSource::Game,
            alike: |now, was, _| now.game_fact::<F>() == was.game_fact::<F>(),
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
    /// Every path the files of a type are at.
    Paths(TypeId),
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

impl ContentAsk {
    pub fn source(&self) -> AskSource {
        match self {
            ContentAsk::Row(table, id) => AskSource::Row(*table, *id),
            ContentAsk::Fact(fact) => fact.rests_on.clone(),
            ContentAsk::Name(table, id) => AskSource::Name(*table, *id),
            ContentAsk::At(table, path) => AskSource::At(*table, path.clone()),
            ContentAsk::Paths(table) => AskSource::Paths(*table),
            ContentAsk::Table(table) => AskSource::Table(*table),
            ContentAsk::Built(built) | ContentAsk::IsBuilt(built) => AskSource::Built(*built),
            ContentAsk::Model(path) => AskSource::Model(path.clone()),
            ContentAsk::Called(_) | ContentAsk::Names => AskSource::Names,
        }
    }
}

/// What an ask rests on: it is answered otherwise only where this is otherwise.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AskSource {
    Row(TypeId, u32),
    Table(TypeId),
    Name(TypeId, u32),
    At(TypeId, Arc<str>),
    Paths(TypeId),
    Built(TypeId),
    Model(Arc<str>),
    Names,
    /// Any of the content.
    Game,
}

/// What of a content is otherwise than it was.
pub struct ContentChange<'a> {
    now: &'a Content,
    was: &'a Content,
    sources: BTreeSet<AskSource>,
}

impl<'a> ContentChange<'a> {
    pub fn between(now: &'a Content, was: &'a Content) -> ContentChange<'a> {
        let mut sources = BTreeSet::new();
        if !now.is(was) {
            sources.insert(AskSource::Game);
            for (row_type, table) in now.tables() {
                sources.extend(table_apart(row_type, table, was.any_table(row_type)));
            }
            let gone = was.tables();
            for (row_type, table) in gone.filter(|(of, _)| now.any_table(*of).is_none()) {
                sources.extend(table_apart(row_type, table, None));
            }
            sources.extend(now.built_apart(was).map(AskSource::Built));
            sources.extend(models_apart(now, was).into_iter().map(AskSource::Model));
            if !ContentScope::unrecorded(now).knows_alike(&ContentScope::unrecorded(was)) {
                sources.insert(AskSource::Names);
            }
        }
        ContentChange { now, was, sources }
    }

    /// Everything that is otherwise.
    pub fn sources(&self) -> impl Iterator<Item = &AskSource> {
        self.sources.iter()
    }

    pub fn answers_otherwise(&self, ask: &ContentAsk) -> bool {
        self.sources.contains(&ask.source()) && !self.now.answers_alike(self.was, ask)
    }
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
    fn answers_alike(&self, was: &Content, ask: &ContentAsk) -> bool {
        let scopes = || {
            (
                ContentScope::unrecorded(self),
                ContentScope::unrecorded(was),
            )
        };
        match *ask {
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
            ContentAsk::Paths(table) => match (self.any_table(table), was.any_table(table)) {
                (Some(now), Some(was)) => now.files().paths() == was.files().paths(),
                (now, was) => now.is_none() && was.is_none(),
            },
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

/// What rests on the table of `row_type` that is otherwise in `table` than in `was`: all of it where
/// there `was` none.
fn table_apart(
    row_type: TypeId,
    table: &dyn AnyTable,
    was: Option<&dyn AnyTable>,
) -> Vec<AskSource> {
    if was.is_some_and(|was| std::ptr::addr_eq(table, was)) {
        return Vec::new();
    }
    let rows = table.rows_apart(was).into_iter();
    let mut apart = vec![AskSource::Table(row_type)];
    apart.extend(rows.map(|id| AskSource::Row(row_type, id)));
    let none = Arc::default();
    let (files, was) = (table.files(), was.map_or(&none, AnyTable::files));
    if Arc::ptr_eq(files, was) {
        return apart;
    }
    apart.push(AskSource::Paths(row_type));
    for id in files.ids_apart(was) {
        apart.push(AskSource::Name(row_type, id));
        let paths = [files.path(id), was.path(id)].into_iter().flatten();
        apart.extend(paths.map(|path| AskSource::At(row_type, path.into())));
    }
    apart
}

/// The path of every model the loader learnt something else of.
fn models_apart(now: &Content, was: &Content) -> Vec<Arc<str>> {
    let models = |content: &Content| content.any_built(TypeId::of::<GltfInfos>());
    if same(models(now), models(was)) {
        return Vec::new();
    }
    let model = |content: &Content, path: &str| {
        let models = content.at_hand::<GltfInfos>()?;
        models.0.get(path).map(Arc::as_ptr)
    };
    let known = [now, was].into_iter();
    let known = known.filter_map(|content| content.at_hand::<GltfInfos>());
    let paths = known.flat_map(|models| models.0.keys());
    let apart = paths.filter(|path| model(now, path) != model(was, path));
    apart.map(|path| path.as_str().into()).collect()
}

fn same(now: Option<Arc<dyn Any + Send + Sync>>, was: Option<Arc<dyn Any + Send + Sync>>) -> bool {
    match (now, was) {
        (Some(now), Some(was)) => std::ptr::addr_eq(Arc::as_ptr(&now), Arc::as_ptr(&was)),
        (now, was) => now.is_none() && was.is_none(),
    }
}
