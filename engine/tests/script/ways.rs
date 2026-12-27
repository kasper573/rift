use bevy_ecs::prelude::*;
use engine::core::content::Content;
use engine::core::math::Offset;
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
use testkit::{Sim, chain, path, told};

use crate::behaving::{compiled, content, doer, each, load, raise, refused, routine, try_load};
use crate::game::{game, health, spawn};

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

/// The nodes `nodes` of a creature, which talking to it begins at `first`.
fn talk(first: &str, mut nodes: Value) -> Value {
    nodes["when_talked_to"] =
        json!({ "when_talked_to": { "reach": 2.0 }, "to": { "next": first } });
    json!({ "script": { "nodes": nodes } })
}

/// What a talk with a creature that does `behaviour` comes to for a player who carries nothing.
fn talked(behaviour: Value) -> (Sim, Entity, Owner) {
    let (mut sim, player) = field(content().clone());
    let (_, owner) = doer(&mut sim, player, behaviour);
    raise::<Interacted>(&mut sim, owner, player);
    (sim, player, owner)
}

/// `step`, which is about whoever talks, leading on by `to`.
fn node(mut step: Value, to: Value) -> Value {
    step["reads"] = json!({ "player": { "when_talked_to": "player" } });
    step["to"] = to;
    step
}

fn take(item: &str, count: u32) -> Value {
    json!({ "take": { "items": [{ "item": path("item", item), "count": count }], "who": told("player") } })
}

fn give(item: &str) -> Value {
    json!({ "give": { "item": path("item", item), "who": told("player") } })
}

fn remember(memory: &str) -> Value {
    json!({ "remember": { "memory": path("memories", memory), "who": told("player") } })
}

/// The payment a routine asks for, as part of a script.
fn run_pay() -> Value {
    json!({ "run": {
        "routine": "bank.routine.json", "part": "when_run",
        "with": { "fee": 5, "payer": told("player") },
    } })
}

#[test]
fn a_flow_ends_where_a_payment_that_fails_leads_nowhere() {
    let cases = [
        (
            "at once",
            json!({
                "pay": node(take("gold", 5), json!({ "next": "give" })),
                "give": node(give("pass"), json!({})),
            }),
        ),
        (
            "inside a count",
            json!({
                "pay": { "repeat": { "times": 3 }, "to": { "each_time": "take", "after": "give" } },
                "take": node(take("gold", 5), json!({ "next": "pay" })),
                "give": node(give("pass"), json!({})),
            }),
        ),
        (
            "in a part of a routine",
            json!({
                "pay": node(run_pay(), json!({ "next": "give" })),
                "give": node(give("pass"), json!({})),
            }),
        ),
    ];
    each(cases, |(place, nodes)| {
        let (mut sim, player, _) = talked(talk("pay", nodes));
        assert_eq!(sim.count(player, "pass"), 0, "{place}");
        assert_eq!(sim.errors(1).len(), 1, "{place}: the player is told why");
    });
}

#[test]
fn a_payment_that_is_made_brings_the_goods_each_time() {
    let counted = |pays: Value| {
        json!({
            "pay": { "repeat": { "times": 3 }, "to": { "each_time": "take" } },
            "take": node(pays, json!({ "next": "give" })),
            "give": node(give("pass"), json!({ "next": "pay" })),
        })
    };
    each([counted(take("gold", 5)), counted(run_pay())], |nodes| {
        let (mut sim, player) = field(content().clone());
        sim.give(player, "gold", 15);
        let (_, owner) = doer(&mut sim, player, talk("pay", nodes.clone()));
        raise::<Interacted>(&mut sim, owner, player);
        assert_eq!(sim.count(player, "pass"), 3, "{nodes}");
        assert_eq!(sim.count(player, "gold"), 0, "{nodes}");
    });
}

#[test]
fn a_payment_of_two_items_takes_neither_when_one_is_missing() {
    let (mut sim, player) = field(content().clone());
    sim.give(player, "gold", 5);
    let both = json!({ "take": {
        "items": [{ "item": path("item", "gold"), "count": 5 }, { "item": path("item", "pass") }],
        "who": told("player"),
    } });
    let pays = chain(
        json!({ "when_talked_to": { "reach": 2.0 } }),
        json!([both, remember("bribed")]),
    );
    let (_, owner) = doer(&mut sim, player, json!({ "script": pays }));
    raise::<Interacted>(&mut sim, owner, player);

    assert_eq!(sim.count(player, "gold"), 5);
    assert!(!sim.remembers(player, "bribed"));
}

/// Why a step was unable is told to the player unless its way out for that leads somewhere, which
/// may be where its other way leads too.
#[test]
fn a_step_that_was_unable_goes_the_way_it_has_for_that_or_tells_the_player_why() {
    for (if_unable, told, brought, answered) in [
        (None, 1, false, false),
        (Some("goods"), 0, true, false),
        (Some("answer"), 0, false, true),
    ] {
        let mut ways = json!({ "next": "goods" });
        if let Some(to) = if_unable {
            ways["if_unable"] = json!(to);
        }
        let mut nodes = json!({
            "pay": node(take("gold", 5), ways),
            "goods": node(remember("sided"), json!({})),
        });
        if if_unable == Some("answer") {
            nodes["answer"] = node(remember("bribed"), json!({}));
        }
        let (mut sim, player, _) = talked(talk("pay", nodes));
        assert_eq!(sim.errors(1).len(), told, "what is told: {if_unable:?}");
        assert_eq!(sim.remembers(player, "sided"), brought, "{if_unable:?}");
        assert_eq!(sim.remembers(player, "bribed"), answered, "{if_unable:?}");
    }
}

/// Each time a count is come back to is one more of its times, whichever of the nodes it leads to
/// leads back; and a count another count leads to begins anew each time.
#[test]
fn a_count_leads_on_as_often_as_it_says_and_then_goes_after() {
    let (sim, player, _) = talked(talk(
        "outer",
        json!({
            "outer": { "repeat": { "times": 2 }, "to": { "each_time": "inner", "after": "done" } },
            "inner": { "repeat": { "times": 3 }, "to": { "each_time": "give", "after": "outer" } },
            "give": node(give("pass"), json!({ "next": "pay" })),
            "pay": node(take("gold", 5), json!({ "next": "inner", "if_unable": "inner" })),
            "done": node(remember("sided"), json!({})),
        }),
    ));
    assert_eq!(sim.count(player, "pass"), 6);
    assert!(sim.remembers(player, "sided"));
}

/// A step done before a count and again each time is done once more than the count says.
#[test]
fn a_count_may_lead_back_through_what_was_done_before_it() {
    let (sim, player, _) = talked(talk(
        "give",
        json!({
            "give": node(give("pass"), json!({ "next": "again" })),
            "again": { "repeat": { "times": 3 }, "to": { "each_time": "give", "after": "done" } },
            "done": node(remember("sided"), json!({})),
        }),
    ));
    assert_eq!(sim.count(player, "pass"), 4);
    assert!(sim.remembers(player, "sided"));
}

/// Going back in a talk to where a count was begun from leaves it, and it is begun anew from there.
#[test]
fn a_count_left_midway_begins_anew_when_it_is_come_to_again() {
    let (mut sim, player, _) = talked(talk(
        "menu",
        json!({
            "menu": { "dialogue": {
                "text": "Dice?", "answers": [{ "label": "Throw.", "to": "throws" }],
            } },
            "throws": {
                "repeat": { "times": 3 }, "to": { "each_time": "give", "after": "done" },
            },
            "give": node(give("pass"), json!({ "next": "ask" })),
            "ask": { "dialogue": { "text": "Again?", "answers": [
                { "label": "Go on.", "to": "throws" }, { "label": "Stop.", "to": "menu" },
            ] } },
            "done": node(remember("sided"), json!({})),
        }),
    ));
    let mut passes = Vec::new();
    for answer in ["Throw.", "Stop.", "Throw.", "Go on.", "Go on.", "Go on."] {
        assert!(!sim.remembers(player, "sided"), "done before {answer}");
        sim.pick(1, answer);
        passes.push(sim.count(player, "pass"));
    }
    assert_eq!(passes, [1, 1, 2, 3, 4, 4]);
    assert!(sim.remembers(player, "sided"));
}

/// A line that answers a failure is on show until the player leaves it, and that ends the script.
#[test]
fn a_line_that_answers_a_failure_shows_until_it_is_left() {
    let sorry = json!({ "dialogue": { "text": "Come back with gold." } });
    let pays = |then: &str| {
        json!({
            "pay": node(take("gold", 5), json!({ "next": then, "if_unable": "sorry" })),
            "sorry": sorry,
            "sided": node(remember("sided"), json!({})),
        })
    };
    let mut counted = pays("count");
    counted["count"] =
        json!({ "repeat": { "times": 2 }, "to": { "each_time": "pay", "after": "sided" } });
    for (stands, first, nodes) in [
        ("after the trigger", "pay", pays("sided")),
        ("in a count", "count", counted),
    ] {
        let (mut sim, player, _) = talked(talk(first, nodes));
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
fn a_status_a_ward_keeps_off_goes_the_way_it_has_for_that() {
    let applies = json!({ "apply": {
        "status": path("status_effect", "guarded"), "for": 5, "who": told("player"),
    } });
    let behaviour = talk(
        "apply",
        json!({
            "apply": node(applies, json!({ "next": "bribed", "if_unable": "looted" })),
            "bribed": node(remember("bribed"), json!({})),
            "looted": node(remember("looted"), json!({})),
        }),
    );
    for warded in [false, true] {
        let (mut sim, player) = field(content().clone());
        let stoic = sim.id::<StatusEffectDef>("stoic");
        let guarded = sim.id::<StatusEffectDef>("guarded");
        if warded {
            status::apply(&mut sim.world, player, stoic, 1.0, None);
            sim.tick();
        }
        let (_, owner) = doer(&mut sim, player, behaviour.clone());
        raise::<Interacted>(&mut sim, owner, player);

        assert_eq!(status::has(&sim.world, player, guarded), !warded);
        assert_eq!(sim.remembers(player, "bribed"), !warded, "warded: {warded}");
        assert_eq!(sim.remembers(player, "looted"), warded, "warded: {warded}");
    }
}

#[test]
fn lines_that_lead_to_each_other_are_read_together_and_known_again_by_their_id() {
    let (mut sim, player) = field(content().clone());
    for (first, news) in [("Well met.", true), ("Good day to you.", false)] {
        let heard = sim
            .world
            .get::<Heard>(player)
            .is_some_and(|heard| heard.has("test.npc.json", "hello"));
        assert_eq!(heard, !news);
        let behaviour = talk(
            "hello",
            json!({
                "hello": { "dialogue": { "text": first, "id": "hello" }, "to": { "next": "step" } },
                "step": { "dialogue": { "text": "Mind the step." } },
            }),
        );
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

/// A player who walks away from a line ends the talk there, and nothing it leads to is done.
#[test]
fn walking_away_from_a_line_ends_the_flow() {
    let (mut sim, player, owner) = talked(talk(
        "sit",
        json!({
            "sit": { "dialogue": { "text": "Sit down." }, "to": { "next": "drink" } },
            "drink": { "dialogue": {
                "text": "Have a drink?", "answers": [{ "label": "Gladly.", "to": "give" }],
            } },
            "give": node(give("pass"), json!({})),
        }),
    ));
    assert!(sim.world.get::<Conversation>(player).is_some());
    sim.leave(1);
    sim.run(0.5);
    assert!(sim.world.get::<Conversation>(player).is_none());
    assert_eq!(sim.count(player, "pass"), 0);
    assert_eq!(sim.world.resource::<Instances>().live_flows(owner), 0);
}

#[test]
fn an_answer_leads_where_it_says_and_several_may_lead_to_one_node() {
    let behaviour = talk(
        "ask",
        json!({
            "ask": { "dialogue": { "text": "Care for a game?", "answers": [
                { "label": "Yes.", "to": "play" },
                { "label": "No.", "to": "give" },
                { "label": "Goodbye." },
            ] } },
            "play": node(remember("bribed"), json!({ "next": "give" })),
            "give": node(give("pass"), json!({})),
        }),
    );
    for (answer, played, passes) in [("Yes.", true, 1), ("No.", false, 1), ("Goodbye.", false, 0)] {
        let (mut sim, player, _) = talked(behaviour.clone());
        sim.pick(1, answer);
        assert_eq!(sim.remembers(player, "bribed"), played, "{answer}");
        assert_eq!(sim.count(player, "pass"), passes, "{answer}");
    }
}

/// What a player may say to a quest that is offered each has a way of its own, and so has a quest
/// they can't take, which hands on why.
#[test]
fn an_offered_quest_goes_by_what_the_player_says_to_it() {
    let offers =
        json!({ "offer_quest": { "quest": path("quest", "x_marks"), "who": told("player") } });
    let behaviour = talk(
        "offer",
        json!({
            "offer": node(offers, json!({
                "accepted": "sided", "declined": "bribed", "if_unable": "reason",
            })),
            "sided": node(remember("sided"), json!({})),
            "bribed": node(remember("bribed"), json!({})),
            "reason": {
                "if": { "holds": { "type": "is", "value": "reason", "is": "unavailable_quest" } },
                "reads": { "reason": { "offer": "reason" } },
                "to": { "yes": "looted" },
            },
            "looted": node(remember("looted"), json!({})),
        }),
    );
    for (says, way) in [
        ("Accept", "sided"),
        ("Decline", "bribed"),
        ("known", "looted"),
    ] {
        let (mut sim, player) = field(content().clone());
        let x_marks = sim.id::<QuestDef>("x_marks");
        if says == "known" {
            quest::accept(&mut sim.world, player, x_marks).expect("a quest to take");
        }
        let (_, owner) = doer(&mut sim, player, behaviour.clone());
        raise::<Interacted>(&mut sim, owner, player);
        if says != "known" {
            sim.pick(1, says);
        }
        sim.run(0.2);
        for memory in ["sided", "bribed", "looted"] {
            assert_eq!(
                sim.remembers(player, memory),
                memory == way,
                "{says}: {memory}"
            );
        }
    }
}

/// Several triggers may lead to the same nodes, which read whoever came the way the flow did.
#[test]
fn a_node_several_triggers_lead_to_reads_what_the_one_that_began_it_hands_on() {
    let both = json!({ "whoever": { "when_talked_to": "player", "when_near": "approacher" } });
    let behaviour = talk(
        "heal",
        json!({
            "when_near": { "when_near": { "within": 3.0 }, "to": { "next": "heal" } },
            "heal": { "heal": { "amount": "full", "who": told("whoever") }, "reads": both },
        }),
    );
    let (mut sim, player) = field(content().clone());
    let full = health(&sim, player);
    let (_, owner) = doer(&mut sim, player, behaviour);
    stat::apply_damage(&mut sim.world, player, 3.0);
    raise::<Interacted>(&mut sim, owner, player);
    assert_eq!(health(&sim, player), full, "as it is talked to");
    stat::apply_damage(&mut sim.world, player, 3.0);
    raise::<CameNear>(&mut sim, owner, player);
    assert_eq!(health(&sim, player), full, "as someone comes near");
}

#[test]
fn a_value_kept_for_good_after_one_trigger_is_read_after_another() {
    let behaviour = talk(
        "visit",
        json!({
            "visit": {
                "keep": {
                    "name": "visits",
                    "value": { "type": "+", "a": told("visits"), "b": 1 },
                    "for_good": true,
                },
                "reads": { "visits": { "visit": "visits" } },
            },
            "when_near": { "when_near": { "within": 3.0 }, "to": { "next": "regular" } },
            "regular": {
                "if": { "holds": { "type": ">=", "a": told("visits"), "b": 2 } },
                "reads": { "visits": { "visit": "visits" } },
                "to": { "yes": "sided" },
            },
            "sided": {
                "remember": { "memory": path("memories", "sided"), "who": told("approacher") },
                "reads": { "approacher": { "when_near": "approacher" } },
            },
        }),
    );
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

/// A value reaches a node only where every way there has handed it on, and the loader says which
/// way has not.
#[test]
fn a_value_is_read_only_after_the_node_that_hands_it_on_whichever_way_the_flow_came() {
    let keep = |to: Value| json!({ "keep": { "name": "long", "value": 1 }, "to": to });
    let wait = json!({
        "wait": { "seconds": told("long") }, "reads": { "long": { "keep": "long" } },
    });
    let holds = json!({ "if": { "holds": { "type": "is_npc" } } });
    let either = |yes: &str, no: &str| {
        let mut node = holds.clone();
        node["to"] = json!({ "yes": yes, "no": no });
        node
    };
    let after = talk(
        "keep",
        json!({ "keep": keep(json!({ "next": "if" })), "if": either("wait", "wait"), "wait": wait }),
    );
    assert_eq!(refused(content(), "npc", after), Vec::<String>::new());

    let round = talk(
        "if",
        json!({
            "if": either("keep", "wait"), "keep": keep(json!({ "next": "wait" })), "wait": wait,
        }),
    );
    let unhanded = refused(content(), "npc", round);
    assert_eq!(unhanded.len(), 1, "{unhanded:?}");
    for said in ["/script/nodes/wait/reads/long", "if → wait"] {
        assert!(unhanded[0].contains(said), "{said}: {unhanded:?}");
    }

    // Each of the ways may hand on one of its own.
    let each_way = talk(
        "if",
        json!({
            "if": either("keep", "other"),
            "keep": keep(json!({ "next": "wait" })),
            "other": { "keep": { "name": "short", "value": 2 }, "to": { "next": "wait" } },
            "wait": {
                "wait": { "seconds": told("long") },
                "reads": { "long": { "keep": "long", "other": "short" } },
            },
        }),
    );
    assert_eq!(refused(content(), "npc", each_way), Vec::<String>::new());
}

/// A routine asks for what a part of it needs, and hands on what the part keeps to the script that
/// runs it, which goes on when the part has come to its end.
#[test]
fn a_part_of_a_routine_is_told_what_it_asks_and_hands_on_what_it_keeps() {
    let runs = json!({
        "pay": node(run_pay(), json!({ "next": "paid" })),
        "paid": {
            "if": { "holds": told("paid") }, "reads": { "paid": { "pay": "paid" } },
            "to": { "yes": "give" },
        },
        "give": node(give("pass"), json!({})),
    });
    let (mut sim, player) = field(content().clone());
    sim.give(player, "gold", 5);
    let (_, owner) = doer(&mut sim, player, talk("pay", runs.clone()));
    raise::<Interacted>(&mut sim, owner, player);
    assert_eq!(
        (sim.count(player, "pass"), sim.count(player, "gold")),
        (1, 0)
    );

    let mut misread = runs;
    misread["paid"]["reads"]["paid"]["pay"] = json!("owed");
    let refused = compiled(content(), "npc", talk("pay", misread))
        .map(|_| ())
        .expect_err("nothing was kept as that");
    assert!(refused[0].contains("`paid`"), "{refused:?}");
}

/// A part that ends in a question hands on what each answer to it keeps.
#[test]
fn a_part_that_ends_in_answers_hands_on_what_each_of_them_keeps() {
    let keep = |agreed: bool| json!({ "keep": { "name": "agreed", "value": agreed } });
    let asks = json!({ "script": { "nodes": {
        "when_run": { "when_run": {}, "to": { "next": "ask" } },
        "ask": { "dialogue": { "text": "Deal?", "answers": [
            { "label": "Yes.", "to": "yes" }, { "label": "No.", "to": "no" },
        ] } },
        "yes": keep(true),
        "no": keep(false),
    } } });
    let content = load(routine(game(), "deal", &asks));
    let runs = json!({ "run": { "routine": "deal.routine.json", "part": "when_run" } });
    let behaviour = talk(
        "run",
        json!({
            "run": { "run": runs["run"], "to": { "next": "if" } },
            "if": {
                "if": { "holds": told("agreed") }, "reads": { "agreed": { "run": "agreed" } },
                "to": { "yes": "give" },
            },
            "give": node(give("pass"), json!({})),
        }),
    );
    for (answer, passes) in [("Yes.", 1), ("No.", 0)] {
        let (mut sim, player) = field(content.clone());
        let (_, owner) = doer(&mut sim, player, behaviour.clone());
        raise::<Interacted>(&mut sim, owner, player);
        sim.pick(1, answer);
        assert_eq!(sim.count(player, "pass"), passes, "{answer}");
    }
}

/// A routine can't know what kind of thing shares it, so its triggers hand that on.
#[test]
fn a_routine_acts_on_whatever_shares_it() {
    let guards = json!({ "script": chain(
        json!({ "when_started": {} }),
        json!([{ "apply": {
            "status": path("status_effect", "guarded"), "for": 60, "who": told("sharer"),
        } }]),
    ) });
    let shares = json!([{ "routine": "guards.routine.json" }]);
    let of_a = |table: &str, name: &str| {
        let shared = routine(game(), "guards", &guards);
        shared.edit(table, name, |row| row["routines"] = shares.clone())
    };
    let (mut sim, player) = field(load(of_a("npc", "fighter")));
    let npc = spawn(&mut sim, "fighter", player, Offset::new(1.0, 0.0), u32::MAX);
    sim.run(0.2);
    let guarded = sim.id::<StatusEffectDef>("guarded");
    assert!(status::has(&sim.world, npc, guarded), "a creature");

    let (mut sim, player) = field(load(of_a("status_effect", "blessed")));
    engine::systems::spawn_scripts(&mut sim.world);
    let (blessed, guarded) = (
        sim.id::<StatusEffectDef>("blessed"),
        sim.id::<StatusEffectDef>("guarded"),
    );
    status::apply(&mut sim.world, player, blessed, 5.0, None);
    sim.run(0.2);
    assert!(
        status::has(&sim.world, player, guarded),
        "who bears a status"
    );

    let of_an_area = routine(game(), "guards", &guards).edit_scene("field", |scene| {
        let whole = json!({ "type": "place", "routines": shares });
        scene.as_array_mut().expect("a scene").push(whole);
    });
    let report = try_load(of_an_area).err().expect("no one is an area");
    assert!(report.contains("no body"), "{report}");
}

#[test]
fn a_wait_in_a_part_that_is_run_holds_up_the_script_that_runs_it() {
    let queue = chain(
        json!({ "when_run": {} }),
        json!([{ "wait": { "seconds": 1 } }]),
    );
    let content = load(routine(game(), "queue", &json!({ "script": queue })));
    let runs = json!({ "run": { "routine": "queue.routine.json", "part": "when_run" } });
    let (mut sim, player) = field(content);
    let behaviour = talk(
        "run",
        json!({
            "run": node(runs, json!({ "next": "sided" })),
            "sided": node(remember("sided"), json!({})),
        }),
    );
    let (_, owner) = doer(&mut sim, player, behaviour);
    raise::<Interacted>(&mut sim, owner, player);
    assert_eq!(sim.world.resource::<Instances>().live_flows(owner), 1);
    assert!(!sim.remembers(player, "sided"));
    sim.run(1.2);
    assert!(sim.remembers(player, "sided"));
}

/// A number drawn is a whole one, either end among those it may be, and a flow that draws it again
/// may draw another.
#[test]
fn a_random_number_is_whole_and_lies_from_the_one_to_the_other() {
    let drawn = |a: i64, b: i64| json!({ "type": "random", "a": a, "b": b });
    let behaviour = talk(
        "deal",
        json!({
            "deal": { "repeat": { "times": 60 }, "to": { "each_time": "give" } },
            "give": node(
                json!({ "give": {
                    "item": path("item", "gold"), "count": drawn(2, 4), "who": told("player"),
                } }),
                json!({ "next": "deal" }),
            ),
        }),
    );
    let (sim, player, _) = talked(behaviour);
    let dealt = sim.count(player, "gold");
    assert!((120..=240).contains(&dealt), "{dealt}");
    assert!(
        dealt != 120 && dealt != 240,
        "sixty draws of one number: {dealt}"
    );

    let one = talk(
        "give",
        json!({ "give": node(
            json!({ "give": {
                "item": path("item", "gold"), "count": drawn(7, 7), "who": told("player"),
            } }),
            json!({}),
        ) }),
    );
    let (sim, player, _) = talked(one);
    assert_eq!(sim.count(player, "gold"), 7);
}
