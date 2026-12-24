use engine::core::content::Content;
use serde_json::{Value, json};
use testkit::path;

use crate::behaving::{content, each, load, refused, routine, try_load};
use crate::game::game;

fn talk(steps: &Value) -> Value {
    json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] })
}

/// A file that nests a list `deep` times inside another, written by hand as no tool would.
fn nested(deep: usize) -> String {
    let opens = r#"[{"if":{"holds":true,"then":"#.repeat(deep);
    let closes = "}}]".repeat(deep);
    format!(r#"{{"topics":{{"deep":{opens}[]{closes}}}}}"#)
}

fn loads(routine: &str) -> Result<Content, String> {
    try_load(game().file("deep.routine.json", routine.to_owned()))
}

#[test]
fn a_file_of_lists_deep_inside_lists_is_refused_as_it_is_read() {
    loads(&nested(15)).unwrap_or_else(|report| panic!("{report}"));
    for deep in [17, 40, 5_000] {
        let report = loads(&nested(deep))
            .err()
            .unwrap_or_else(|| panic!("{deep} deep is read"));
        assert!(report.contains("deep.routine.json"), "{report}");
    }
}

#[test]
fn an_unknown_word_deep_in_a_list_is_refused_where_it_stands_with_the_nearest() {
    for (wrong, right, line, column) in [
        (
            r#"{ "remembr": { "memory": "bribed.memory.json" } }"#,
            "remember",
            5,
            11,
        ),
        (
            r#"{ "wait": { "seconds": { "type": "leve" } } }"#,
            "level",
            5,
            34,
        ),
    ] {
        let file = format!(
            "{{\n  \"topics\": {{ \"deep\": [\n    {{ \"if\": {{ \"holds\": true, \"then\": [\n      {{ \"repeat\": {{ \"times\": 2, \"do\": [\n          {wrong}\n      ] }} }}\n    ] }} }}\n  ] }}\n}}"
        );
        let report = loads(&file).err().expect("refused");
        assert!(report.contains(right), "the nearest word is told: {report}");
        assert!(
            report.contains(&format!(":{line}:{column}")),
            "where it stands is told: {report}"
        );
    }
}

#[test]
fn what_would_go_round_without_a_pause_is_refused() {
    let content = load(rings());
    let jump = |topic: &str| json!({ "go_to": { "topic": topic } });
    let run = |routine: &str| json!({ "run": { "routine": routine, "topic": "again" } });
    let remember = json!({ "remember": { "memory": path("memories", "bribed") } });
    let topics = |steps: Value, topics: Value| {
        let mut behaviour = talk(&steps);
        behaviour["topics"] = topics;
        behaviour
    };
    let cases = [
        (
            "topics that lead to each other alone",
            topics(
                json!([jump("a")]),
                json!({ "a": [jump("b")], "b": [jump("a")] }),
            ),
        ),
        (
            "topics that do something and lead to each other",
            topics(
                json!([jump("a")]),
                json!({ "a": [remember, jump("b")], "b": [remember, jump("a")] }),
            ),
        ),
        (
            "a topic that runs itself",
            talk(&json!([run("self.routine.json")])),
        ),
        (
            "topics that run each other",
            talk(&json!([run("ping.routine.json")])),
        ),
        (
            "a repeat for good",
            talk(&json!([{ "repeat": { "do": [remember] } }])),
        ),
        (
            "a repeat while something holds",
            talk(&json!([{ "repeat": { "do": [remember], "while": true } }])),
        ),
        (
            "a pause only some passes come to",
            talk(&json!([{ "repeat": { "do": [
                { "if": { "holds": { "type": "is_npc" }, "then": [{ "wait": { "seconds": 1 } }] } },
                remember,
            ] } }])),
        ),
    ];
    each(cases, |(what, behaviour)| {
        assert!(!refused(&content, "npc", behaviour).is_empty(), "{what}");
    });
    let paced = talk(&json!([{ "repeat": { "do": [remember, { "wait": { "seconds": 0 } }] } }]));
    assert_eq!(refused(&content, "npc", paced), Vec::<String>::new());
}

#[test]
fn counts_inside_counts_are_counted_together_also_through_the_topics_they_run() {
    let remember = json!({ "remember": { "memory": path("memories", "bribed") } });
    let content = load(routine(
        rings(),
        "busy",
        &json!({ "topics": { "many": [{ "repeat": { "times": 1_000, "do": [remember] } }] } }),
    ));
    let run = json!({ "run": { "routine": "busy.routine.json", "topic": "many" } });
    let count = |times: u32, what: Value| json!([{ "repeat": { "times": times, "do": [what] } }]);

    let alone = talk(&count(2, run.clone()));
    assert_eq!(refused(&content, "npc", alone), Vec::<String>::new());
    let inline = talk(&count(
        1_000,
        json!({ "repeat": { "times": 1_000, "do": [remember] } }),
    ));
    assert!(
        !refused(&content, "npc", inline).is_empty(),
        "a million steps in one tick"
    );
    let through = talk(&count(1_000, run));
    assert!(
        !refused(&content, "npc", through).is_empty(),
        "a million steps through a topic"
    );
}

#[test]
fn a_heading_that_leads_to_too_many_nodes_is_refused() {
    let remember = json!({ "remember": { "memory": path("memories", "bribed") } });
    let steps = |count: usize| talk(&Value::from(vec![remember.clone(); count]));
    assert_eq!(
        refused(content(), "npc", steps(1_900)),
        Vec::<String>::new()
    );
    let faults = refused(content(), "npc", steps(2_100));
    assert!(faults[0].contains("2000"), "{faults:?}");
}

#[test]
fn a_list_that_can_not_be_done_as_it_reads_is_refused_naming_its_place() {
    let say = json!({ "say": { "text": "Hello." } });
    let kept = json!({ "type": "kept", "kept": "found" });
    let keep = json!({ "keep": { "name": "found", "value": 1 } });
    let topics = |steps: Value, topics: Value| {
        let mut behaviour = talk(&steps);
        behaviour["topics"] = topics;
        behaviour
    };
    let cases = [
        (
            "npc",
            talk(&json!([{ "go_to": { "topic": "gone" } }])),
            "/does/0/when_talked_to/do/0/go_to",
        ),
        (
            "npc",
            talk(&json!([{ "wait": { "seconds": kept } }])),
            "/does/0/when_talked_to/do/0/wait",
        ),
        (
            "npc",
            talk(&json!([
                { "if": { "holds": true, "then": [keep] } },
                { "wait": { "seconds": kept } },
            ])),
            "/does/0/when_talked_to/do/1/wait",
        ),
        (
            "npc",
            topics(
                json!([
                    { "if": { "holds": true, "then": [keep, { "go_to": { "topic": "rest" } }] } },
                    { "go_to": { "topic": "rest" } },
                ]),
                json!({ "rest": [{ "wait": { "seconds": kept } }] }),
            ),
            "/topics/rest/0/wait",
        ),
        (
            "npc",
            talk(&json!([{ "repeat": { "do": [{ "wait": { "seconds": 1 } }] } }, say])),
            "/does/0/when_talked_to/do/1/say",
        ),
        (
            "npc",
            talk(&json!([say, { "remember": { "memory": path("memories", "bribed") } }, say])),
            "/does/0/when_talked_to/do/0/say",
        ),
        (
            "npc",
            talk(&json!([{ "choose": [{ "label": "Hm." }] }])),
            "/does/0/when_talked_to/do",
        ),
        (
            "npc",
            talk(&json!([{ "if": { "holds": { "type": "why", "is": "refused" } } }])),
            "/does/0/when_talked_to/do/0/if",
        ),
        (
            "item",
            json!({ "does": [{ "when_talked_to": { "do": [say] } }] }),
            "/does/0/when_talked_to",
        ),
        (
            "item",
            json!({ "does": [{ "when_used": { "do": [{ "damage": { "type": "none", "amount": 1, "who": { "type": "them" } } }] } }] }),
            "/does/0/when_used/do/0/damage",
        ),
        (
            "shop",
            json!({ "while_active": [{ "conceal": {} }] }),
            "/while_active",
        ),
        (
            "npc",
            json!({ "does": [
                { "when_attacked": { "do": [{ "wait": { "seconds": 1 } }] } },
                { "when_attacked": { "do": [{ "wait": { "seconds": 2 } }] } },
            ] }),
            "/does/1",
        ),
        (
            "npc",
            talk(&json!([
                { "take": { "items": [] } },
                { "give": { "item": path("item", "map") } },
            ])),
            "/does/0/when_talked_to/do/0/take",
        ),
    ];
    each(cases, |(kind, behaviour, place)| {
        let faults = refused(content(), kind, behaviour.clone());
        let named = faults
            .first()
            .is_some_and(|fault| fault.contains(&format!(" at {place}")));
        assert!(named, "{behaviour} at {place}: {faults:?}");
    });
}

/// The test game with routines whose topics run themselves and each other.
fn rings() -> testkit::Game {
    let running = |other: &str| json!({ "topics": { "again": [{ "run": { "routine": other, "topic": "again" } }] } });
    let game = routine(game(), "self", &running("self.routine.json"));
    let game = routine(game, "ping", &running("pong.routine.json"));
    routine(game, "pong", &running("ping.routine.json"))
}
