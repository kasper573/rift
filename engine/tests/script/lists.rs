use bevy_ecs::prelude::*;
use engine::core::content::Content;
use engine::core::script::run::FlowRunner;
use engine::core::script::{Instances, Owner};
use engine::systems::combat;
use engine::systems::dialogue::{self, Conversation, ConversationRequest, Heard};
use engine::systems::held_ground;
use engine::systems::interact::{self, Interacted};
use engine::systems::npc::CameNear;
use engine::systems::quest::QuestDef;
use engine::systems::roster::ListRoster;
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::{actor, quest, stat};
use serde_json::{Value, json};
use testkit::{Sim, path};

use crate::behaving::{compiled, content, doer, each, raise};

/// A field with a player on it, where flows run.
fn field(content: Content) -> (Sim, Entity) {
    let mut sim = Sim::new(content);
    sim.serve("field")
        .accept::<ConversationRequest>()
        .add((dialogue::requests, actor::playing::progress))
        .plan((ListRoster::default(), FlowRunner::default()))
        .add((interact::interactions, dialogue::hold, dialogue::refresh))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    sim.run(0.2);
    (sim, player)
}

/// What a talk with a fighter that does `steps` comes to for a player who carries nothing.
fn talked(steps: &Value, topics: Value) -> (Sim, Entity, Owner) {
    let (mut sim, player) = field(content().clone());
    let behaviour = json!({
        "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }],
        "topics": topics,
    });
    let (_, owner) = doer(&mut sim, player, behaviour);
    raise::<Interacted>(&mut sim, owner, player);
    (sim, player, owner)
}

fn take(item: &str, count: u32) -> Value {
    json!({ "take": { "items": [{ "item": path("item", item), "count": count }] } })
}

fn give(item: &str) -> Value {
    json!({ "give": { "item": path("item", item) } })
}

fn remember(memory: &str) -> Value {
    json!({ "remember": { "memory": path("memories", memory) } })
}

fn say(text: &str) -> Value {
    json!({ "say": { "text": text } })
}

/// The payment a routine asks for, as part of a list.
fn run_pay() -> Value {
    json!({ "run": { "routine": "bank.routine.json", "topic": "pay", "with": { "fee": 5 } } })
}

#[test]
fn nothing_is_handed_over_once_the_payment_before_it_failed() {
    let cases = [
        ("at the top", json!([take("gold", 5), give("pass")])),
        (
            "inside a count",
            json!([{ "repeat": { "times": 3, "do": [take("gold", 5), give("pass")] } }]),
        ),
        (
            "after a count whose pass failed",
            json!([{ "repeat": { "times": 3, "do": [take("gold", 5)] } }, give("pass")]),
        ),
        (
            "after a topic that was run",
            json!([run_pay(), give("pass")]),
        ),
        (
            "after a topic that was run inside a count",
            json!([{ "repeat": { "times": 2, "do": [run_pay(), give("pass")] } }]),
        ),
        (
            "in a list inside another",
            json!([{ "if": { "holds": true, "then": [take("gold", 5)] } }, give("pass")]),
        ),
        (
            "past a jump out of a count",
            json!([{ "repeat": { "times": 3, "do": [{ "go_to": { "topic": "sale" } }] } }, give("pass")]),
        ),
    ];
    each(cases, |(place, steps)| {
        let (sim, player, _) = talked(&steps, json!({ "sale": [take("gold", 5), give("pass")] }));
        assert_eq!(sim.count(player, "pass"), 0, "{place}");
    });
}

#[test]
fn a_payment_that_is_made_brings_the_goods_each_time() {
    for (steps, passes) in [
        (json!([take("gold", 5), give("pass")]), 1),
        (
            json!([{ "repeat": { "times": 3, "do": [take("gold", 5), give("pass")] } }]),
            3,
        ),
        (json!([run_pay(), give("pass")]), 1),
        (
            json!([{ "repeat": { "times": 2, "do": [run_pay()] } }, give("pass")]),
            1,
        ),
    ] {
        let (mut sim, player) = field(content().clone());
        sim.give(player, "gold", 15);
        let behaviour = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
        let (_, owner) = doer(&mut sim, player, behaviour);
        raise::<Interacted>(&mut sim, owner, player);
        assert_eq!(sim.count(player, "pass"), passes, "{steps}");
    }
}

#[test]
fn a_payment_of_two_items_takes_neither_when_one_is_missing() {
    let (mut sim, player) = field(content().clone());
    sim.give(player, "gold", 5);
    let both = json!({ "take": { "items": [
        { "item": path("item", "gold"), "count": 5 },
        { "item": path("item", "pass") },
    ] } });
    let behaviour = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": [both, remember("bribed")] } }] });
    let (_, owner) = doer(&mut sim, player, behaviour);
    raise::<Interacted>(&mut sim, owner, player);

    assert_eq!(sim.count(player, "gold"), 5);
    assert!(!sim.remembers(player, "bribed"));
}

#[test]
fn a_failure_is_told_unless_it_is_answered_and_goes_on_only_where_it_says_so() {
    let failing = |otherwise: Value| {
        let mut step = take("gold", 5);
        if !otherwise.is_null() {
            step["take"]["else"] = otherwise;
        }
        json!([step, remember("sided")])
    };
    for (otherwise, told, goes_on, answered) in [
        (Value::Null, 1, false, false),
        (json!("go_on"), 0, true, false),
        (json!([remember("bribed")]), 0, false, true),
    ] {
        let (mut sim, player, _) = talked(&failing(otherwise.clone()), json!({}));
        assert_eq!(sim.errors(1).len(), told, "what is told with {otherwise}");
        assert_eq!(
            sim.remembers(player, "sided"),
            goes_on,
            "the rest with {otherwise}"
        );
        assert_eq!(
            sim.remembers(player, "bribed"),
            answered,
            "the answer with {otherwise}"
        );
    }
}

/// A line that answers a failure ends the talk, wherever the step that failed stands, and is on
/// show until the player leaves it.
#[test]
fn a_line_that_answers_a_failure_shows_until_it_is_left() {
    let mut pay = take("gold", 5);
    pay["take"]["else"] = json!([say("Come back with gold.")]);
    let pays = json!([pay, remember("sided")]);
    for (stands, steps, topics) in [
        ("at the top", pays.clone(), json!({})),
        (
            "in a topic",
            json!([{ "go_to": { "topic": "pay" } }]),
            json!({ "pay": pays }),
        ),
        (
            "in a pass",
            json!([{ "repeat": { "times": 2, "do": pays } }]),
            json!({}),
        ),
    ] {
        let (mut sim, player, _) = talked(&steps, topics);
        sim.run(0.5);
        let now = sim.conversation(1).map(|now| sim.lines(&now));
        assert_eq!(
            now,
            Some(vec!["Come back with gold.".to_owned()]),
            "{stands}"
        );
        sim.leave(1);
        sim.run(0.5);
        assert!(sim.conversation(1).is_none(), "{stands}: left, it is over");
        assert!(!sim.remembers(player, "sided"), "{stands}");
    }
}

#[test]
fn a_failed_step_at_the_end_of_a_pass_that_goes_on_begins_the_next_pass() {
    let mut last = take("gold", 5);
    last["take"]["else"] = json!("go_on");
    let steps =
        json!([{ "repeat": { "times": 3, "do": [give("pass"), last] } }, remember("sided")]);
    let (sim, player, _) = talked(&steps, json!({}));
    assert_eq!(sim.count(player, "pass"), 3);
    assert!(sim.remembers(player, "sided"));
}

#[test]
fn a_status_a_ward_keeps_off_does_what_it_says_otherwise_and_the_list_goes_on() {
    let steps = json!([
        { "apply": {
            "status": path("status_effect", "guarded"),
            "for": 5,
            "then": [remember("bribed")],
            "else": [remember("looted")],
        } },
        remember("sided"),
    ]);
    for warded in [false, true] {
        let (mut sim, player) = field(content().clone());
        let stoic = sim.id::<StatusEffectDef>("stoic");
        let guarded = sim.id::<StatusEffectDef>("guarded");
        if warded {
            status::apply(&mut sim.world, player, stoic, 1.0, None);
            sim.tick();
        }
        let behaviour = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
        let (_, owner) = doer(&mut sim, player, behaviour);
        raise::<Interacted>(&mut sim, owner, player);

        assert_eq!(status::has(&sim.world, player, guarded), !warded);
        assert_eq!(
            sim.remembers(player, "bribed"),
            !warded,
            "then, warded: {warded}"
        );
        assert_eq!(
            sim.remembers(player, "looted"),
            warded,
            "else, warded: {warded}"
        );
        assert!(
            sim.remembers(player, "sided"),
            "what follows, warded: {warded}"
        );
    }
}

#[test]
fn lines_in_a_row_are_read_together_and_known_again_by_their_id() {
    let line = |text: &str| json!({ "say": { "text": text, "id": "hello" } });
    let (mut sim, player) = field(content().clone());
    for (first, news) in [("Well met.", true), ("Good day to you.", false)] {
        let heard = sim
            .world
            .get::<Heard>(player)
            .is_some_and(|heard| heard.has("test.npc.json", "hello"));
        assert_eq!(heard, !news);
        let steps = json!([line(first), say("Mind the step.")]);
        let behaviour = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
        let (_, owner) = doer(&mut sim, player, behaviour);
        raise::<Interacted>(&mut sim, owner, player);
        let now = sim.conversation(1).expect("talking");
        assert_eq!(sim.lines(&now), [first, "Mind the step."]);
        sim.leave(1);
    }
    let heard: Vec<_> = sim
        .world
        .get::<Heard>(player)
        .expect("heard")
        .lines()
        .collect();
    assert_eq!(heard, [("test.npc.json", "hello")]);
}

#[test]
fn walking_away_at_any_of_the_lines_in_a_row_does_what_the_first_says_once() {
    let steps = json!([
        { "say": { "text": "Sit down.", "else": [give("pass")] } },
        say("Have a drink."),
        { "choose": [{ "label": "Thanks." }] },
    ]);
    let (mut sim, player, _) = talked(&steps, json!({}));
    assert!(sim.world.get::<Conversation>(player).is_some());
    sim.leave(1);
    sim.run(0.5);
    assert!(sim.world.get::<Conversation>(player).is_none());
    assert_eq!(sim.count(player, "pass"), 1);
}

#[test]
fn the_answers_of_a_line_go_on_with_what_stands_after_them() {
    let steps = json!([
        say("Care for a game?"),
        { "choose": [
            { "label": "Yes.", "do": [remember("bribed")] },
            { "label": "No." },
        ] },
        give("pass"),
    ]);
    for (answer, played) in [("Yes.", true), ("No.", false)] {
        let (mut sim, player, _) = talked(&steps, json!({}));
        sim.pick(1, answer);
        assert_eq!(sim.remembers(player, "bribed"), played);
        assert_eq!(sim.count(player, "pass"), 1);
    }
}

#[test]
fn why_a_step_failed_tells_a_refusal_from_a_no() {
    let steps = json!([
        { "offer_quest": { "quest": path("quest", "x_marks"), "else": [
            { "if": {
                "holds": { "type": "why", "is": "refused" },
                "then": [remember("looted")],
            } },
        ] } },
        remember("sided"),
    ]);
    for known in [false, true] {
        let (mut sim, player) = field(content().clone());
        let x_marks = sim.id::<QuestDef>("x_marks");
        if known {
            quest::accept(&mut sim.world, player, x_marks).expect("a quest to take");
        }
        let behaviour = json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
        let (_, owner) = doer(&mut sim, player, behaviour);
        raise::<Interacted>(&mut sim, owner, player);
        if !known {
            sim.leave(1);
        }
        sim.run(0.2);
        assert_eq!(sim.remembers(player, "looted"), known, "refused: {known}");
        assert!(!sim.remembers(player, "sided"));
    }
}

#[test]
fn a_value_kept_for_good_under_one_heading_is_read_under_another() {
    let visits = json!({ "type": "kept", "kept": "visits" });
    let behaviour = json!({ "does": [
        { "when_talked_to": { "reach": 2.0, "do": [
            { "keep": { "name": "visits", "value": { "type": "+", "a": visits, "b": 1 }, "for_good": true } },
        ] } },
        { "when_near": { "within": 3.0, "do": [
            { "if": { "holds": { "type": ">=", "a": visits, "b": 2 }, "then": [remember("sided")] } },
        ] } },
    ] });
    let (mut sim, player) = field(content().clone());
    let (_, owner) = doer(&mut sim, player, behaviour);
    for (visit, regular) in [(1, false), (2, true)] {
        raise::<Interacted>(&mut sim, owner, player);
        raise::<CameNear>(&mut sim, owner, player);
        assert_eq!(
            sim.remembers(player, "sided"),
            regular,
            "after visit {visit}"
        );
    }
}

#[test]
fn a_topic_that_is_run_hands_back_what_it_kept() {
    let steps = |keeps: Value| {
        json!([
            { "run": { "routine": "bank.routine.json", "topic": "pay", "with": { "fee": 5 }, "keeps": keeps } },
            { "if": { "holds": { "type": "kept", "kept": "paid" }, "then": [give("pass")] } },
        ])
    };
    let does =
        |steps: Value| json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] });
    let (mut sim, player) = field(content().clone());
    sim.give(player, "gold", 5);
    let (_, owner) = doer(&mut sim, player, does(steps(json!(["paid"]))));
    raise::<Interacted>(&mut sim, owner, player);
    assert_eq!(
        (sim.count(player, "pass"), sim.count(player, "gold")),
        (1, 0)
    );

    let refused = compiled(content(), "npc", does(steps(json!([]))))
        .map(|_| ())
        .expect_err("nothing was kept");
    assert!(refused[0].contains("paid"), "{refused:?}");
}

#[test]
fn a_wait_inside_a_topic_that_is_run_holds_up_the_list_that_runs_it() {
    let (mut sim, player, owner) = talked(
        &json!([
            { "run": { "routine": "bank.routine.json", "topic": "queue", "with": { "fee": 5 } } },
            remember("sided"),
        ]),
        json!({}),
    );
    assert_eq!(sim.world.resource::<Instances>().live_flows(owner), 1);
    assert!(!sim.remembers(player, "sided"));
    sim.run(1.2);
    assert!(sim.remembers(player, "sided"));
}
