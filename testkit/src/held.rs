//! What a content holds: whether two of one game hold the same, and one with all of it standing.

use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::{Content, ContentFile, ModelRef};
use engine::core::work::wait_for;
use engine::systems::actor::BodyDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{self, AreaDef, AreaId};
use engine::systems::registry;

/// What `other` holds otherwise than `loaded`, value by value, but what it keeps beyond what a load
/// makes.
pub fn held_otherwise(loaded: &Content, other: &Content) -> Vec<String> {
    let other = &all_standing(other);
    let mut differs = drawn_otherwise(loaded, other, |prop: &PropDef| prop.model.as_ref());
    differs.extend(drawn_otherwise(loaded, other, |body: &BodyDef| {
        body.model.drawn()
    }));
    let [loaded, other] = [loaded, other].map(|content| content.told(registry()));
    let names: BTreeSet<&&str> = loaded.keys().chain(other.keys()).collect();
    for name in names {
        let [loaded, other] = [&loaded, &other].map(|told| told.get(name));
        let keeps_more = loaded.is_some_and(|loaded| loaded.keeps_more);
        let [loaded, other] = [loaded, other].map(|told| told.map(|told| &told.pieces));
        let pieces = [loaded, other]
            .into_iter()
            .flatten()
            .flat_map(BTreeMap::keys);
        for piece in pieces.collect::<BTreeSet<_>>() {
            let [loaded, other] = [loaded, other].map(|told| told?.get(piece));
            if loaded == other || (keeps_more && loaded.is_none()) {
                continue;
            }
            differs.push(format!(
                "{name}, {piece}: a load holds {}, this {}",
                part_apart(loaded, other),
                part_apart(other, loaded),
            ));
        }
    }
    differs
}

/// Every thing that something `content` holds names and it doesn't hold: whatever draws or plays the
/// one comes to nothing at the other.
pub fn named_in_vain(content: &Content) -> Vec<String> {
    let tables = registry().table_names();
    let tables: Vec<_> = tables
        .iter()
        .filter_map(|name| content.table_named(name))
        .collect();
    let is_held = |named: &str| {
        let mut of_name = tables
            .iter()
            .filter(|table| table.raw_of(named).is_some())
            .peekable();
        of_name.peek().is_none() || of_name.any(|table| table.read_row(named).is_some())
    };
    let told = content.told(registry());
    let names = told.values().flat_map(|told| told.pieces.keys());
    let named = names.filter(|said| {
        said.split_once(" names ")
            .is_some_and(|(_, named)| !is_held(named))
    });
    named.cloned().collect()
}

/// What `told` says about where it first says otherwise than `other`.
fn part_apart(told: Option<&String>, other: Option<&String>) -> String {
    let Some(told) = told else {
        return "nothing".to_owned();
    };
    let both = told.chars().zip(other.map_or("", String::as_str).chars());
    let alike = both.take_while(|(a, b)| a == b).count();
    let about = told.chars().skip(alike.saturating_sub(40)).take(120);
    format!("`{}`", about.collect::<String>())
}

/// The things of a type that `other` has drawn as another model than `loaded` does, by `model`: it is
/// a part of the thing, which none of its fields states.
fn drawn_otherwise<Row: ContentFile>(
    loaded: &Content,
    other: &Content,
    model: impl Fn(&Row) -> Option<&ModelRef>,
) -> Vec<String> {
    let differs = loaded.ids::<Row>().filter_map(|id| {
        let path = id.path(loaded);
        let drawn = model(id.get(loaded));
        let here = model(other.by_path::<Row>(path)?.get(other));
        (drawn != here).then(|| format!("{path}: a load draws it as {drawn:?}, this as {here:?}"))
    });
    differs.collect()
}

/// `content` with every area of it standing as it says.
pub fn all_standing(content: &Content) -> Content {
    let areas: Vec<AreaId> = content.ids::<AreaDef>().collect();
    wait_for(|off| area::standing_again(content, &areas, off))
}
