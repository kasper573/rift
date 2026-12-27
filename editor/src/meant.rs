//! What reaches a thing by the kind it is of and names it nowhere: whatever takes off, or keeps off,
//! every status of a sort reaches each status of that sort.

use std::collections::HashMap;

use engine::core::content::Content;
use engine::core::work::OffFrame;
use engine::systems::status::effects::{Cleanses, Wards};
use engine::systems::status::{StatusEffectDef, StatusFilter};
use ui::words;

use crate::landing::PagePlace;
use crate::reaches::{Doer, who_does};

/// One thing that reaches another by its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KindReach {
    /// Where what reaches it is written.
    pub place: PagePlace,
    /// The kind it reaches, in words: *any debuff*.
    pub kind: String,
}

/// What reaches each thing by its kind, by its path.
#[derive(Default)]
pub(crate) struct KindReaches(HashMap<String, Vec<KindReach>>);

impl KindReaches {
    pub fn of(content: &Content, _: &OffFrame) -> KindReaches {
        let mut filters: Vec<(Doer, StatusFilter)> = Vec::new();
        let taken = who_does(content, |Cleanses(filter): &Cleanses| Some(filter.clone()));
        let kept = who_does(content, |Wards(filter): &Wards| Some(filter.clone()));
        for (_, doer, filter) in taken.into_iter().chain(kept) {
            if filter.effect.is_none() {
                filters.push((doer, filter));
            }
        }
        let mut reached: HashMap<String, Vec<KindReach>> = HashMap::new();
        for status in content.table::<StatusEffectDef>().ids() {
            for (doer, filter) in &filters {
                if !filter.passes(content, status) {
                    continue;
                }
                let reach = KindReach {
                    place: doer.place.clone(),
                    kind: meant(content, filter),
                };
                let reaches = reached.entry(status.path(content).to_owned()).or_default();
                if !reaches.contains(&reach) {
                    reaches.push(reach);
                }
            }
        }
        KindReaches(reached)
    }

    pub fn at(&self, path: &str) -> &[KindReach] {
        self.0.get(path).map_or(&[], Vec::as_slice)
    }
}

/// The statuses `filter` means, in words.
fn meant(content: &Content, filter: &StatusFilter) -> String {
    let sort = filter
        .category
        .map(|category| <&str>::from(category).to_lowercase());
    let types: Vec<String> = (filter.types.iter())
        .map(|kind| kind.get(content).name.to_lowercase())
        .collect();
    let types = words::join_or(&types);
    match (types.is_empty(), sort) {
        (true, None) => "any status".to_owned(),
        (true, Some(sort)) => format!("any {sort}"),
        (false, None) => format!("any {types} status"),
        (false, Some(sort)) => format!("any {types} {sort}"),
    }
}
