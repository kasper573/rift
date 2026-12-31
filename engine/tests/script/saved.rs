use engine::core::content::{ContentScope, with_content};
use engine::systems::stat::{BoostBy, StatBoost, StatKind};
use engine::systems::status::traits::{HeldBoost, HeldWard};
use engine::systems::status::{ConditionId, StatusFilter, Trait};
use serde::Serialize;
use serde_json::{Value, json};
use testkit::path;

use crate::behaving::content;
use crate::game::parse_in;

fn written(value: &impl Serialize) -> Value {
    let (written, _) = with_content(ContentScope::of(content()), || serde_json::to_value(value));
    written.expect("a trait is written")
}

#[test]
fn a_boost_and_a_ward_are_saved_with_what_they_hold_under() {
    let boost = StatBoost {
        stat: StatKind::Armor,
        by: BoostBy::Points(5.0),
    };
    let statuses: StatusFilter = parse_in(
        content(),
        json!({ "effect": path("status_effect", "guarded"), "category": "buff" }),
    );
    let test = Some(ConditionId(7));
    for when in [None, test] {
        let boosted = Trait::Boost(HeldBoost { boost, when });
        let warded = Trait::Ward(HeldWard {
            statuses: statuses.clone(),
            when,
        });
        for held in [boosted, warded] {
            let read: Trait = parse_in(content(), written(&held));
            assert_eq!(read, held);
        }
    }
}
