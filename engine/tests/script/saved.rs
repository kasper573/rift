use engine::core::content::{ContentScope, with_content};
use engine::systems::stat::{BoostBy, StatBoost, StatKind};
use engine::systems::status::traits::{HeldBoost, HeldWard};
use engine::systems::status::{ConditionId, StatusFilter, Trait};
use serde::Serialize;
use serde_json::json;
use testkit::path;

use crate::behaving::content;
use crate::game::parse_in;

fn written(value: &impl Serialize) -> String {
    let (written, _) = with_content(ContentScope::of(content()), || serde_json::to_string(value));
    written.expect("a trait is written")
}

#[test]
fn a_boost_and_a_ward_that_always_hold_are_saved_without_a_word_of_a_test() {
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
        for (held, alone) in [
            (&boosted, format!(r#"{{"boost":{}}}"#, written(&boost))),
            (&warded, format!(r#"{{"ward":{}}}"#, written(&statuses))),
        ] {
            assert_eq!(written(held) == alone, when.is_none(), "{alone}");
            let read: Trait = parse_in(
                content(),
                serde_json::from_str(&written(held)).expect("json"),
            );
            assert_eq!(&read, held);
        }
    }
}
