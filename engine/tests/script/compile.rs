use engine::core::content::{ContentFile, ContentId};
use engine::core::math::Pos;
use engine::core::script::EventKind;
use engine::core::script::{Expr, MayDo, Reach, ReachDef};
use engine::systems::area::AreaDef;
use engine::systems::area::Place;
use engine::systems::area::Warps;
use engine::systems::interact::Interacted;
use engine::systems::item::ItemDef;
use engine::systems::item::effects::{Gives, PaysItems, Takes};
use engine::systems::memory::MemoryDef;
use engine::systems::memory::Remembers;
use engine::systems::notification::notice::Notifies;
use engine::systems::quest::QuestDef;
use engine::systems::quest::{Completes, Decides};
use engine::systems::shop::OpensShop;
use engine::systems::shop::ShopDef;
use serde_json::{Value, json};
use testkit::{Declared, chain, path, told};

use crate::behaving::{compiled, content, refused};
use crate::game::{gulls, parse, sails};

#[test]
fn may_do_lists_exactly_what_steps_reach_deciding_a_path_and_both_ways_of_an_if() {
    let gold = id::<ItemDef>("gold");
    let pass = id::<ItemDef>("pass");
    let bribed = id::<MemoryDef>("bribed");
    let honesty_box = id::<ShopDef>("box");
    let place = Place::ground(id::<AreaDef>("forest"), Pos::new(3.0, 18.0));

    let player = told("player");
    let toll = json!({ "script": { "nodes": {
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "ask" } },
        "ask": { "dialogue": { "text": "Pay or go.", "by": "narrator", "answers": [
            { "label": "Pay.", "to": "take" },
            { "label": "Go.", "to": "wait" },
        ] } },
        "take": {
            "take": { "items": [{ "item": path("item", "gold"), "count": 5 }], "who": player },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": { "next": "give" },
        },
        "give": {
            "give": { "item": path("item", "pass"), "who": player },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": { "next": "send" },
        },
        "send": {
            "send_to": { "to": { "area": path("area", "forest"), "x": 3.0, "y": 18.0 }, "who": player },
            "reads": { "player": { "when_talked_to": "player" } },
        },
        "wait": { "wait": { "seconds": 1 }, "to": { "next": "remember" } },
        "remember": {
            "remember": { "memory": path("memories", "bribed"), "who": player },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": { "next": "open" },
        },
        "open": {
            "open_shop": { "shop": path("shop", "box"), "who": player },
            "reads": { "player": { "when_talked_to": "player" } },
        },
    } } });
    let procedures = compiled(content(), "npc", toll).expect("compiles");
    let may_do = &procedures[0].may_do;

    assert_eq!(may_do.answers, vec![EventKind::of::<Interacted>()]);
    assert_eq!(may_do.dialogue.len(), 1);
    assert!(may_do.calls.is_empty());
    assert!(may_do.waits);
    assert_eq!(may_do.reaches.len(), 6, "{:?}", may_do.reaches);
    assert!(reaches(may_do, Takes(gold)));
    assert!(reaches(may_do, Gives(pass)));
    assert!(reaches(may_do, Warps(place)));
    assert!(reaches(may_do, Remembers(bribed)));
    assert!(reaches(may_do, OpensShop(honesty_box)));
    assert!(reaches(may_do, PaysItems));

    {
        let decides = talked_to(json!([
            { "decide": { "quest": path("quest", "plea"), "path": "Keep them", "who": player } },
        ]));
        let procedures = compiled(content(), "npc", decides).expect("compiles");
        let reaches = &procedures[0].may_do.reaches;

        assert!(
            reaches_in(reaches, Decides(id::<QuestDef>("plea"))),
            "{reaches:?}"
        );
        assert!(
            !reaches_in(reaches, Completes(id::<QuestDef>("plea"))),
            "{reaches:?}"
        );
    }
    {
        let notify = |notice: Value| {
            json!({
                "notify": { "notice": notice, "who": told("visitor") },
                "reads": { "visitor": { "when_entered": "visitor" } },
            })
        };
        let either = json!({ "script": { "nodes": {
            "when_entered": { "when_entered": {}, "to": { "next": "if" } },
            "if": {
                "if": { "holds": { "type": "not", "of": true } },
                "to": { "yes": "gulls", "no": "sails" },
            },
            "gulls": notify(gulls()),
            "sails": notify(sails()),
        } } });
        let procedures = compiled(content(), "area", either).expect("compiles");

        let reaches = &procedures[0].may_do.reaches;
        for notice in [gulls(), sails()] {
            let words = notice["text"].as_str().expect("words");
            let notifies = Notifies(words.to_owned());
            assert!(reaches_in(reaches, notifies), "{reaches:?}");
        }
    }
}

#[test]
fn every_expression_shape_serializes_back_to_the_json_it_was_read_from() {
    let shapes = json!([
        true,
        3,
        2.5,
        "text",
        { "var": "aggro" },
        { "type": "local", "local": "target" },
        { "type": "state", "state": "count" },
        { "type": "event", "event": "started" },
        { "type": "all", "of": [true, { "type": "not", "of": false }] },
        { "type": "any", "of": [false] },
        { "type": "join", "of": ["a", "b"] },
        { "type": "round", "of": 2.5 },
        { "type": "not_equal", "a": { "var": "aggro" }, "b": 4 },
        { "type": "at_least", "a": { "var": "aggro" }, "b": 4 },
        { "type": "divide", "a": 9, "b": 3 }
    ]);
    for shape in shapes.as_array().expect("a list") {
        let expr: Expr = parse(shape.clone());
        assert_eq!(serde_json::to_value(&expr).expect("json"), *shape);
    }
}

#[test]
fn steps_that_name_what_is_not_there_are_refused_naming_why() {
    let no_such_task = json!({ "quest": path("quest", "x_marks"), "task": "no_such_task" });
    let mut asked = no_such_task.clone();
    asked["type"] = json!("task_done");
    let mut finishes = no_such_task.clone();
    finishes["who"] = told("player");
    for (what, steps) in [
        ("a step", json!([{ "finish_task": finishes }])),
        (
            "a word",
            json!([{ "keep": { "name": "found", "value": asked } }]),
        ),
    ] {
        let refused = refused(content(), "npc", talked_to(steps));
        assert!(
            refused.iter().any(|why| why.contains("unknown task")),
            "{what} naming a task its quest lacks: {refused:?}"
        );
    }

    let counted = |trigger: &str| {
        let steps = json!([{ "keep": { "name": "found", "value": told("how_many") } }]);
        json!({ "script": chain(json!({ trigger: {} }), steps) })
    };
    assert_eq!(
        refused(content(), "shop", counted("when_traded")),
        Vec::<String>::new(),
        "a trade tells how many"
    );
    let refused = refused(content(), "object", counted("when_started"));
    assert!(
        refused
            .iter()
            .any(|why| why.contains("hands on nothing, not `how_many`")),
        "nothing is counted as a thing starts: {refused:?}"
    );
}

fn talked_to(steps: Value) -> Value {
    json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), steps) })
}

fn id<Row: ContentFile>(key: &str) -> ContentId<Row> {
    content()
        .declared::<Row>(key)
        .expect("a row of the test game")
}

fn reaches<R: ReachDef + PartialEq>(may_do: &MayDo, reach: R) -> bool {
    reaches_in(&may_do.reaches, reach)
}

fn reaches_in<R: ReachDef + PartialEq>(held: &[Reach], reach: R) -> bool {
    held.iter()
        .filter_map(Reach::downcast_ref::<R>)
        .any(|held| *held == reach)
}
