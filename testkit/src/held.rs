//! Whether two contents of one game hold the same.

use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::Content;
use engine::systems::registry;

/// What `other` holds otherwise than `loaded`, value by value, but what it keeps beyond what a load
/// makes.
pub fn held_otherwise(loaded: &Content, other: &Content) -> Vec<String> {
    let [loaded, other] = [loaded, other].map(|content| content.told(registry()));
    let mut differs = Vec::new();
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
