use engine::core::content::Content;
use engine::core::script::drop_stray_layout;
use serde_json::{Map, Value, json};
use testkit::{chain, path, told};

use crate::behaving::{content, each, load, refused, routine, try_load};
use crate::game::game;

/// The nodes `nodes` of a creature, which talking to it begins at `first`.
fn talk(first: &str, mut nodes: Value) -> Value {
    nodes["when_talked_to"] =
        json!({ "when_talked_to": { "reach": 2.0 }, "to": { "next": first } });
    json!({ "script": { "nodes": nodes } })
}

fn remember() -> Value {
    json!({ "remember": { "memory": path("memories", "bribed"), "who": { "type": "creature" } } })
}

fn leading(mut step: Value, to: Value) -> Value {
    step["to"] = to;
    step
}

fn loads(routine: &str) -> Result<Content, String> {
    try_load(game().file("deep.routine.json", routine.to_owned()))
}

/// A file whose formula nests `deep` times inside itself, written by hand as no tool would.
fn nested(deep: usize) -> String {
    let opens = r#"{"type":"not","of":"#.repeat(deep);
    let closes = "}".repeat(deep);
    format!(
        r#"{{"script":{{"nodes":{{
            "when_started":{{"when_started":{{}},"to":{{"next":"if"}}}},
            "if":{{"if":{{"holds":{opens}true{closes}}}}}
        }}}}}}"#
    )
}

#[test]
fn a_file_of_formulas_deep_inside_formulas_is_refused_as_it_is_read() {
    loads(&nested(15)).unwrap_or_else(|report| panic!("{report}"));
    for deep in [200, 5_000] {
        let report = loads(&nested(deep))
            .err()
            .unwrap_or_else(|| panic!("{deep} deep is read"));
        assert!(report.contains("deep.routine.json"), "{report}");
    }
}

#[test]
fn an_unknown_word_in_a_node_is_refused_where_it_stands_with_the_nearest() {
    for (wrong, right, line, column) in [
        (
            r#""remembr": { "memory": "bribed.memory.json" }"#,
            "remember",
            4,
            14,
        ),
        (
            r#""wait": { "seconds": { "type": "leve" } }"#,
            "level",
            4,
            37,
        ),
    ] {
        let file = format!(
            "{{\n  \"script\": {{ \"nodes\": {{\n    \"when_started\": {{ \"when_started\": {{}}, \"to\": {{ \"next\": \"wrong\" }} }},\n    \"wrong\": {{ {wrong} }}\n  }} }}\n}}"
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
    let run = |routine: &str| json!({ "run": { "routine": routine, "part": "when_run" } });
    let wait = |seconds: u32| json!({ "wait": { "seconds": seconds } });
    let cases = [
        (
            "steps that lead to each other",
            talk(
                "a",
                json!({
                    "a": leading(remember(), json!({ "next": "b" })),
                    "b": leading(remember(), json!({ "next": "a" })),
                }),
            ),
        ),
        (
            "a part that runs itself",
            talk("run", json!({ "run": run("self.routine.json") })),
        ),
        (
            "parts that run each other",
            talk("run", json!({ "run": run("ping.routine.json") })),
        ),
        (
            "a repeat for good",
            talk(
                "a",
                json!({
                    "a": { "repeat": {}, "to": { "each_time": "b" } },
                    "b": leading(remember(), json!({ "next": "a" })),
                }),
            ),
        ),
        (
            "repeats that lead to nothing but each other",
            talk(
                "a",
                json!({
                    "a": { "repeat": {}, "to": { "each_time": "b" } },
                    "b": { "repeat": {}, "to": { "each_time": "a" } },
                }),
            ),
        ),
        (
            "a repeat while something holds",
            talk(
                "a",
                json!({
                    "a": { "repeat": { "while": true }, "to": { "each_time": "b" } },
                    "b": leading(remember(), json!({ "next": "a" })),
                }),
            ),
        ),
        (
            "a pause only some ways round come to",
            talk(
                "a",
                json!({
                    "a": { "if": { "holds": { "type": "is_npc" } }, "to": { "yes": "wait", "no": "b" } },
                    "wait": leading(wait(1), json!({ "next": "b" })),
                    "b": leading(remember(), json!({ "next": "a" })),
                }),
            ),
        ),
    ];
    each(cases, |(what, behaviour)| {
        assert!(!refused(&content, "npc", behaviour).is_empty(), "{what}");
    });
    let paced = talk(
        "a",
        json!({
            "a": leading(remember(), json!({ "next": "wait" })),
            "wait": leading(wait(0), json!({ "next": "a" })),
        }),
    );
    assert_eq!(refused(&content, "npc", paced), Vec::<String>::new());
}

/// However many ways lead through counts that follow each other, a script of a few nodes is checked
/// at once.
#[test]
fn counts_that_follow_each_other_by_both_their_ways_load() {
    let nodes: Map<String, Value> = (0..60)
        .map(|at| {
            let next = format!("n{}", at + 1);
            let count = json!({
                "repeat": { "times": 1 }, "to": { "each_time": next, "after": next },
            });
            (format!("n{at}"), count)
        })
        .chain([("n60".to_owned(), remember())])
        .collect();
    let counts = talk("n0", nodes.into());
    assert_eq!(refused(content(), "npc", counts), Vec::<String>::new());
}

#[test]
fn counts_inside_counts_are_counted_together_also_through_the_parts_they_run() {
    let count = |times: u32, what: Value| {
        json!({
            "count": { "repeat": { "times": times }, "to": { "each_time": "what" } },
            "what": leading(what, json!({ "next": "count" })),
        })
    };
    let mut many = count(1_000, remember());
    many["when_run"] = json!({ "when_run": {}, "to": { "next": "count" } });
    let busy = json!({ "script": { "nodes": many } });
    let content = load(routine(rings(), "busy", &busy));
    let run = json!({ "run": { "routine": "busy.routine.json", "part": "when_run" } });

    let alone = talk("count", count(2, run.clone()));
    assert_eq!(refused(&content, "npc", alone), Vec::<String>::new());
    let inline = talk(
        "outer",
        json!({
            "outer": { "repeat": { "times": 1_000 }, "to": { "each_time": "inner" } },
            "inner": { "repeat": { "times": 1_000 }, "to": { "each_time": "what", "after": "outer" } },
            "what": leading(remember(), json!({ "next": "inner" })),
        }),
    );
    assert!(
        !refused(&content, "npc", inline).is_empty(),
        "a million steps in one tick"
    );
    let through = talk("count", count(1_000, run));
    assert!(
        !refused(&content, "npc", through).is_empty(),
        "a million steps through a part"
    );
    let mut before = json!({
        "count": { "repeat": { "times": 1_000 }, "to": { "each_time": "n0" } },
    });
    for at in 0..12 {
        let next = (at < 11).then(|| format!("n{}", at + 1));
        let to = json!({ "next": next.unwrap_or_else(|| "count".to_owned()) });
        before[format!("n{at}")] = leading(remember(), to);
    }
    let once_more = refused(&content, "npc", talk("n0", before));
    assert!(
        once_more
            .iter()
            .any(|fault| fault.contains("too many steps")),
        "twelve steps done and then a thousand times more: {once_more:?}"
    );
}

#[test]
fn a_trigger_that_leads_to_too_many_nodes_is_refused() {
    let steps = |count: usize| {
        let nodes: Map<String, Value> = (0..count)
            .map(|at| {
                let next = (at + 1 < count).then(|| json!({ "next": format!("n{}", at + 1) }));
                let to = next.unwrap_or_else(|| json!({}));
                (format!("n{at}"), leading(remember(), to))
            })
            .collect();
        talk("n0", nodes.into())
    };
    assert_eq!(
        refused(content(), "npc", steps(1_900)),
        Vec::<String>::new()
    );
    let faults = refused(content(), "npc", steps(2_100));
    assert!(faults[0].contains("2000"), "{faults:?}");
}

/// Parts that each run another many times over are more nodes than a trigger may lead to, which is
/// told at once however deep they go.
#[test]
fn parts_that_run_parts_are_counted_among_the_nodes_of_a_trigger() {
    let runs = |part: usize, times: usize| {
        let routine = format!("deep_{part}.routine.json");
        let run = json!({ "run": { "routine": routine, "part": "when_run" } });
        Value::from(vec![run; times])
    };
    let deep = (0..8).fold(game(), |game, depth| {
        let steps = if depth < 7 {
            runs(depth + 1, 20)
        } else {
            json!([remember()])
        };
        let part = json!({ "script": chain(json!({ "when_run": {} }), steps) });
        routine(game, &format!("deep_{depth}"), &part)
    });
    let content = load(deep);
    let talks = chain(json!({ "when_talked_to": { "reach": 2.0 } }), runs(0, 20));
    let faults = refused(&content, "npc", json!({ "script": talks }));
    assert!(faults[0].contains("2000"), "{faults:?}");
}

/// Every mistake in how nodes are wired is told at the node, by what the wire or the dot is called.
#[test]
fn a_script_that_can_not_be_done_as_it_is_wired_is_refused_naming_its_place() {
    let say = json!({ "dialogue": { "text": "Hello." } });
    let wait = json!({ "wait": { "seconds": 1 } });
    let started = |nodes: Value| {
        let mut nodes = nodes;
        nodes["when_used"] = json!({ "when_used": {}, "to": { "next": "a" } });
        json!({ "script": { "nodes": nodes } })
    };
    let cases = [
        (
            "npc",
            talk(
                "a",
                json!({ "a": leading(wait.clone(), json!({ "next": "gone" })) }),
            ),
            ["/script/nodes/a/to/next", "unknown node"],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": { "dialogue": {
                "text": "Hm?", "answers": [{ "label": "Hm.", "to": "gone" }],
            } } }),
            ),
            ["/script/nodes/a/dialogue/answers/0/to", "unknown node"],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": leading(wait.clone(), json!({ "next": "when_talked_to" })) }),
            ),
            ["/script/nodes/a/to/next", "leads into a trigger"],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": leading(wait.clone(), json!({ "if_unable": "a" })) }),
            ),
            ["/script/nodes/a/to/if_unable", "no such way out"],
        ),
        (
            "npc",
            talk("a", json!({ "a": wait, "b": wait })),
            ["/script/nodes/b", "a wire that leads to it"],
        ),
        (
            "npc",
            talk("a", json!({ "a": { "wait": { "seconds": told("long") } } })),
            [
                "/script/nodes/a/wait",
                "no value is wired to this node as long",
            ],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": {
                "wait": { "seconds": told("long") },
                "reads": { "long": { "when_talked_to": "long" } },
            } }),
            ),
            [
                "/script/nodes/a/reads/long/when_talked_to",
                "hands on `player`",
            ],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": { "dialogue": { "answers": [{ "label": "Hm." }] } } }),
            ),
            ["/script/nodes/a/dialogue", "a line"],
        ),
        (
            "npc",
            talk("a", json!({ "a": { "repeat": { "times": 2 } } })),
            ["/script/nodes/a/repeat", "a step to repeat"],
        ),
        (
            "npc",
            json!({ "script": { "nodes": {
                "a": { "when_attacked": {}, "to": { "next": "wait" } },
                "b": { "when_attacked": {}, "to": { "next": "wait" } },
                "wait": wait,
            } } }),
            ["/script/nodes/b", "stands twice"],
        ),
        (
            "npc",
            json!({ "script": { "nodes": {
                "a": { "when_near": { "within": 2.0 }, "to": { "next": "wait" } },
                "b": {
                    "when_near": { "within": 2, "who": "characters", "fliers": true },
                    "to": { "next": "wait" },
                },
                "wait": wait,
            } } }),
            ["/script/nodes/b", "stands twice"],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": { "dialogue": {
                "text": "Hm?", "answers": vec![json!({ "label": "Hm." }); 13],
            } } }),
            ),
            ["/script/nodes/a/dialogue", "at most 12 answers"],
        ),
        (
            "npc",
            json!({ "script": chain(
                json!({ "when_talked_to": { "reach": 2.0 } }), Value::from(vec![say.clone(); 17]),
            ) }),
            ["/script/nodes/dialogue/dialogue", "at most 16 lines"],
        ),
        (
            "npc",
            talk(
                "a",
                json!({ "a": { "take": { "items": [], "who": { "type": "creature" } } } }),
            ),
            ["/script/nodes/a/take", ""],
        ),
        (
            "item",
            talk("a", json!({ "a": say })),
            ["/script/nodes/when_talked_to", "no such trigger"],
        ),
        (
            "item",
            started(json!({ "a": { "wander": { "priority": 1 } } })),
            ["/script/nodes/a/wander", "not for item owners"],
        ),
        (
            "item",
            started(json!({ "a": { "damage": {
                "type": "none", "amount": 1, "who": { "type": "creature" },
            } } })),
            [
                "/script/nodes/a/damage",
                "a word of npc scripts, not of item",
            ],
        ),
        (
            "shop",
            json!({ "while_active": [{ "conceal": {} }] }),
            ["/while_active", ""],
        ),
    ];
    each(cases, |(kind, behaviour, [place, said])| {
        let faults = refused(content(), kind, behaviour.clone());
        let named = faults
            .first()
            .is_some_and(|fault| fault.contains(&format!(" at {place}")) && fault.contains(said));
        assert!(named, "{behaviour} at {place}, {said}: {faults:?}");
    });
}

/// A routine's triggers hand on what it asks for, so nothing else one of them tells may go by the
/// same name.
#[test]
fn a_routine_asks_for_nothing_by_a_name_its_triggers_hand_on() {
    let talks = chain(
        json!({ "when_talked_to": { "reach": 2.0 } }),
        json!([{ "heal": { "amount": "full", "who": told("player") } }]),
    );
    let asks = |name: &str| {
        let asks = json!({ "asks": { name: {} }, "script": talks });
        let game = routine(game(), "greets", &asks).edit("npc", "fighter", |npc| {
            npc["routines"] = json!([{ "routine": "greets.routine.json", "with": { name: 1 } }]);
        });
        try_load(game).err()
    };
    assert_eq!(asks("fee"), None);
    let report = asks("player").expect("one name for two");
    assert!(report.contains("one name for two"), "{report}");
}

/// What a script says of nothing it has, as after a merge, stops no game: whoever checks it is told.
#[test]
fn a_layout_of_what_isnt_there_and_a_value_nothing_reads_are_told_by_a_check() {
    let mut script = json!({
        "nodes": {
            "begins": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "waits" } },
            "waits": { "wait": { "seconds": 1 } },
        },
        "layout": {
            "begins": { "at": [0, 0], "bends": { "next": [[10, 0]] } },
            "waits": { "at": [40, 0] },
        },
    });
    let flaws = |script: &Value| {
        let game = game().edit("npc", "fighter", |npc| npc["script"] = script.clone());
        game.flaws()
    };
    assert_eq!(flaws(&script), Vec::<&str>::new());
    let had = script.clone();

    script["layout"]["gone"] = json!({ "at": [80, 0] });
    script["layout"]["waits"]["bends"] = json!({ "next": [[50, 0]] });
    script["layout"]["waits"]["reads"] = json!({ "who": { "begins": [[20, 9]] } });
    assert_eq!(flaws(&script), ["stray layout"; 3]);
    drop_stray_layout(&mut script);
    assert_eq!(script, had);

    script["nodes"]["waits"]["reads"] = json!({ "whose": { "begins": "player" } });
    assert_eq!(flaws(&script), ["never read"]);
}

/// The test game with routines whose parts run themselves and each other.
fn rings() -> testkit::Game {
    let running = |other: &str| {
        let run = json!([{ "run": { "routine": other, "part": "when_run" } }]);
        json!({ "script": chain(json!({ "when_run": {} }), run) })
    };
    let game = routine(game(), "self", &running("self.routine.json"));
    let game = routine(game, "ping", &running("pong.routine.json"));
    routine(game, "pong", &running("ping.routine.json"))
}
