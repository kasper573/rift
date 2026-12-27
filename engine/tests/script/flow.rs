use bevy_ecs::prelude::*;
use engine::core::math::{Offset, Pos};
use engine::core::script::EventKind;
use engine::core::script::Instances;
use engine::core::script::Owner;
use engine::systems::dialogue::Conversation;
use engine::systems::interact::Interacted;
use engine::systems::movement;
use engine::systems::notification::Notification;
use engine::systems::npc::CameNear;
use engine::systems::npc::body::{self, Act, Priority};
use engine::systems::stat::{self, StatKind};
use serde_json::{Map, Value, json};
use testkit::{Sim, chain, path, told};

use crate::behaving::doer;
use crate::game::{field, gulls, health, sails, spawn};

#[test]
fn a_wait_pauses_the_flow_and_an_effect_takes_the_output_it_earns() {
    let (mut sim, player) = field();
    let pay_later = json!({ "script": { "nodes": {
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "wait" } },
        "wait": { "wait": { "seconds": 1 }, "to": { "next": "ask" } },
        "ask": { "dialogue": {
            "text": "Pay up.", "by": "narrator", "answers": [{ "label": "Pay.", "to": "pay" }],
        } },
        "pay": {
            "take": {
                "items": [{ "item": path("item", "gold"), "count": 5 }], "who": told("player"),
            },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": { "next": "thanks", "if_unable": "broke" },
        },
        "thanks": said("Thanks."),
        "broke": said("No coin?"),
    } } });
    let (_, owner) = doer(&mut sim, player, pay_later);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    assert!(!sim.run_until(0.5, |world| world.get::<Conversation>(player).is_some()));
    assert!(sim.run_until(1.0, |world| world.get::<Conversation>(player).is_some()));
    assert_eq!(
        sim.conversation(1).map(|now| sim.lines(&now)),
        Some(vec!["Pay up.".to_owned()])
    );

    let broke = sim.pick(1, "Pay.").expect("talking");
    assert_eq!(sim.lines(&broke), vec!["No coin?".to_owned()]);
    sim.leave(1);

    sim.give(player, "gold", 5);
    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    assert!(sim.run_until(2.0, |world| world.get::<Conversation>(player).is_some()));
    let paid = sim.pick(1, "Pay.").expect("talking");
    assert_eq!(sim.lines(&paid), vec!["Thanks.".to_owned()]);
    assert_eq!(sim.count(player, "gold"), 0);
}

#[test]
fn flows_run_in_the_order_their_events_were_raised() {
    let (mut sim, player) = field();
    let notices = json!({ "script": { "nodes": {
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "gulls" } },
        "gulls": {
            "notify": { "notice": gulls(), "who": told("player") },
            "reads": { "player": { "when_talked_to": "player" } },
        },
        "when_near": {
            "when_near": { "within": 3.0, "who": "characters" }, "to": { "next": "sails" },
        },
        "sails": {
            "notify": { "notice": sails(), "who": told("approacher") },
            "reads": { "approacher": { "when_near": "approacher" } },
        },
    } } });
    let (gulls, sails) = (sim.spoken(gulls()), sim.spoken(sails()));
    let (_, owner) = doer(&mut sim, player, notices);
    sim.forget_notified();

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    raise(&mut sim, owner, EventKind::of::<CameNear>(), player);
    sim.tick();
    assert_eq!(read(&mut sim, &[&gulls, &sails]), vec![&gulls, &sails]);

    sim.forget_notified();
    sim.later(61.0);
    raise(&mut sim, owner, EventKind::of::<CameNear>(), player);
    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    sim.tick();
    assert_eq!(read(&mut sim, &[&gulls, &sails]), vec![&sails, &gulls]);
}

/// What several triggers of a thing do about one thing that happens is done in the order they are
/// written in, however their keys sort.
#[test]
fn triggers_that_answer_one_thing_are_done_in_the_order_they_are_written() {
    let near = |within: f64, notify: &str| json!({ "when_near": { "within": within }, "to": { "next": notify } });
    let notify = |notice: Value, from: &str| {
        json!({
            "notify": { "notice": notice, "who": told("approacher") },
            "reads": { "approacher": { (from): "approacher" } },
        })
    };
    for [first, second] in [["near_10", "near_2"], ["near_2", "near_10"]] {
        let (mut sim, player) = field();
        let mut nodes = Map::new();
        nodes.insert(first.to_owned(), near(3.0, "gulls"));
        nodes.insert(second.to_owned(), near(4.0, "sails"));
        nodes.insert("gulls".to_owned(), notify(gulls(), first));
        nodes.insert("sails".to_owned(), notify(sails(), second));
        let (said_first, said_second) = (sim.spoken(gulls()), sim.spoken(sails()));
        let (_, owner) = doer(&mut sim, player, json!({ "script": { "nodes": nodes } }));
        sim.forget_notified();
        raise(&mut sim, owner, EventKind::of::<CameNear>(), player);
        sim.tick();
        assert_eq!(
            read(&mut sim, &[&said_first, &said_second]),
            [&said_first, &said_second],
            "{first} before {second}"
        );
    }
}

#[test]
fn a_lower_priority_act_waits_while_an_equal_one_interrupts() {
    let (mut sim, player) = field();
    let interruptible = fights();
    let (npc, owner) = doer(&mut sim, player, interruptible);
    let full = health(&sim, player);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    assert!(sim.run_until(5.0, |world| {
        stat::effective(world, player, StatKind::Health) < full
    }));
    assert_eq!(body::target(&sim.world, npc), Some(player));

    body::order(
        &mut sim.world,
        npc,
        Act::Wander { leash: None },
        Priority(1),
        None,
    );
    let hurt = health(&sim, player);
    assert!(sim.run_until(5.0, |world| {
        stat::effective(world, player, StatKind::Health) < hurt
    }));
    assert_eq!(body::target(&sim.world, npc), Some(player));
    assert!(!sim.remembers(player, "bribed"));

    body::order(
        &mut sim.world,
        npc,
        Act::Wander { leash: None },
        Priority(5),
        None,
    );
    sim.tick();
    assert!(sim.remembers(player, "bribed"));
    assert_eq!(body::target(&sim.world, npc), None);
    assert!(!sim.remembers(player, "sided"));
}

#[test]
fn an_attack_loses_a_target_that_leaves_its_range() {
    let (mut sim, player) = field();
    let leashed = fights();
    let (npc, owner) = doer(&mut sim, player, leashed);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    assert!(sim.run_until(5.0, |world| body::target(world, npc) == Some(player)));

    movement::relocate(&mut sim.world, player, Pos::new(28.0, 28.0));
    assert!(sim.run_until(5.0, |world| body::target(world, npc).is_none()));
    sim.tick();
    assert!(sim.remembers(player, "sided"));
}

#[test]
fn a_step_aimed_at_nobody_goes_the_way_it_has_for_that_or_tells_the_player_why() {
    let (mut sim, player) = field();
    let nobody = json!({ "type": "my_target" });
    let remember = |key: &str, to: Value| {
        json!({
            "remember": { "memory": path("memories", key), "who": told("player") },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": to,
        })
    };
    let aimed_at_nobody = json!({ "script": { "nodes": {
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "give" } },
        "give": {
            "give": { "item": path("item", "gold"), "who": nobody },
            "to": { "next": "sided", "if_unable": "bribed" },
        },
        "sided": remember("sided", json!({})),
        "bribed": remember("bribed", json!({ "next": "heal" })),
        "heal": { "heal": { "amount": "full", "who": nobody }, "to": { "next": "despawn" } },
        "despawn": { "despawn": { "who": nobody }, "to": { "next": "looted" } },
        "looted": remember("looted", json!({})),
    } } });
    let (_, owner) = doer(&mut sim, player, aimed_at_nobody);
    stat::apply_damage(&mut sim.world, player, 1.0);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    sim.tick();

    assert!(sim.remembers(player, "bribed"));
    assert!(!sim.remembers(player, "sided"));
    assert!(!sim.remembers(player, "looted"));
    assert_eq!(sim.count(player, "gold"), 0);
    let errors = sim.errors(1);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("Nobody"), "{errors:?}");
}

#[test]
fn an_npc_can_be_the_subject_of_a_flow() {
    let (mut sim, player) = field();
    let heals = json!({ "script": chain(
        json!({ "when_near": { "within": 3.0, "who": "npcs" } }),
        json!([{ "heal": { "amount": "full", "who": told("approacher") } }]),
    ) });
    let (_, healer) = doer(&mut sim, player, heals);
    let patient = spawn(&mut sim, "fighter", player, Offset::new(0.0, 2.0), u32::MAX);
    sim.tick();
    let full = health(&sim, patient);
    stat::apply_damage(&mut sim.world, patient, 3.0);
    assert!(health(&sim, patient) < full);

    raise(&mut sim, healer, EventKind::of::<CameNear>(), patient);
    sim.tick();

    assert_eq!(health(&sim, patient), full);
}

#[test]
fn a_choice_label_fills_its_values_like_a_line_does() {
    let (mut sim, player) = field();
    let priced = json!({ "script": chain(
        json!({ "when_talked_to": { "reach": 2.0 } }),
        json!([
            { "keep": { "name": "coin", "value": "Gold" } },
            { "dialogue": {
                "text": "Pay {coin} or go.", "by": "narrator", "answers": [{ "label": "Pay {coin}" }],
            } },
        ]),
    ) });
    let (_, owner) = doer(&mut sim, player, priced);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    sim.tick();

    let conversation = sim.conversation(1).expect("in conversation");
    assert_eq!(sim.lines(&conversation), vec!["Pay Gold or go.".to_owned()]);
    assert_eq!(sim.labels(&conversation), vec!["Pay Gold".to_owned()]);
}

/// A creature that, talked to, turns on whoever did and fights them, and has them remember as
/// `sided` that it lost them, or as `bribed` that it was called away.
fn fights() -> Value {
    let remember = |key: &str| {
        json!({
            "remember": { "memory": path("memories", key), "who": told("player") },
            "reads": { "player": { "when_talked_to": "player" } },
        })
    };
    json!({ "script": { "nodes": {
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "turn" } },
        "turn": { "set_attitude": { "attitude": "hostile" }, "to": { "next": "attack" } },
        "attack": {
            "attack": { "target": told("player"), "within": 10.0, "priority": 5 },
            "reads": { "player": { "when_talked_to": "player" } },
            "to": { "if_unable": "reason" },
        },
        "reason": {
            "if": { "holds": { "type": "is", "value": "reason", "is": "lost_target" } },
            "reads": { "reason": { "attack": "reason" } },
            "to": { "yes": "sided", "no": "bribed" },
        },
        "sided": remember("sided"),
        "bribed": remember("bribed"),
    } } })
}

/// The narrator says `text` and waits to be left.
fn said(text: &str) -> Value {
    json!({ "dialogue": { "text": text, "by": "narrator", "answers": [{ "label": "Bye." }] } })
}

fn raise(sim: &mut Sim, owner: Owner, kind: EventKind, subject: Entity) {
    sim.world
        .resource_mut::<Instances>()
        .raise(owner, kind, Some(subject), Vec::new(), |_| true);
}

/// Which of `lines` the first client was told, in the order told.
fn read<'a>(sim: &mut Sim, lines: &[&'a Notification]) -> Vec<&'a Notification> {
    sim.told(1)
        .into_iter()
        .filter_map(|told| lines.iter().copied().find(|line| line.text == told.text))
        .collect()
}
