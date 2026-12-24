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
use serde_json::{Value, json};
use testkit::{Sim, path};

use crate::behaving::doer;
use crate::game::{field, gulls, health, sails, spawn};

#[test]
fn a_wait_pauses_the_flow_and_an_effect_takes_the_output_it_earns() {
    let (mut sim, player) = field();
    let pay = [
        vec![json!({ "take": {
            "items": [{ "item": path("item", "gold"), "count": 5 }],
            "else": said("No coin?"),
        } })],
        said("Thanks."),
    ]
    .concat();
    let pay_later = talked_to(json!([
        { "wait": { "seconds": 1 } },
        { "say": { "text": "Pay up.", "by": "narrator" } },
        { "choose": [{ "label": "Pay.", "do": pay }] },
    ]));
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
    let notices = json!({ "does": [
        { "when_talked_to": { "reach": 2.0, "do": [{ "notify": { "notice": gulls() } }] } },
        { "when_near": { "within": 3.0, "who": "characters", "do": [
            { "notify": { "notice": sails() } },
        ] } },
    ] });
    let (gulls, sails) = (sim.spoken(gulls()), sim.spoken(sails()));
    let (_, owner) = doer(&mut sim, player, notices);
    sim.forget_notified();

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    raise(&mut sim, owner, EventKind::of::<CameNear>(), player);
    sim.tick();
    assert_eq!(told(&mut sim, &[&gulls, &sails]), vec![&gulls, &sails]);

    sim.forget_notified();
    sim.later(61.0);
    raise(&mut sim, owner, EventKind::of::<CameNear>(), player);
    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    sim.tick();
    assert_eq!(told(&mut sim, &[&gulls, &sails]), vec![&sails, &gulls]);
}

#[test]
fn a_lower_priority_act_waits_while_an_equal_one_interrupts() {
    let (mut sim, player) = field();
    let interruptible = fights(json!([{ "if": {
        "holds": { "type": "why", "is": "lost" },
        "then": [remember("sided")],
        "else": [remember("bribed")],
    } }]));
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
    let leashed = fights(json!([{ "if": {
        "holds": { "type": "why", "is": "lost" },
        "then": [remember("sided")],
    } }]));
    let (npc, owner) = doer(&mut sim, player, leashed);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    assert!(sim.run_until(5.0, |world| body::target(world, npc) == Some(player)));

    movement::relocate(&mut sim.world, player, Pos::new(28.0, 28.0));
    assert!(sim.run_until(5.0, |world| body::target(world, npc).is_none()));
    sim.tick();
    assert!(sim.remembers(player, "sided"));
}

#[test]
fn a_step_aimed_at_nobody_takes_its_else_or_tells_them_why() {
    let (mut sim, player) = field();
    let nobody = json!({ "type": "my_target" });
    let aimed_at_nobody = talked_to(json!([
        { "give": { "item": path("item", "gold"), "who": nobody, "else": [
            remember("bribed"),
            { "heal": { "amount": "full", "who": nobody } },
            { "despawn": { "who": nobody } },
            remember("looted"),
        ] } },
        remember("sided"),
    ]));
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
    let heals = json!({ "does": [{ "when_near": { "within": 3.0, "who": "npcs", "do": [
        { "heal": { "amount": "full" } },
    ] } }] });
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
    let priced = talked_to(json!([
        { "keep": { "name": "coin", "value": "Gold" } },
        { "say": { "text": "Pay {coin} or go.", "by": "narrator" } },
        { "choose": [{ "label": "Pay {coin}" }] },
    ]));
    let (_, owner) = doer(&mut sim, player, priced);

    raise(&mut sim, owner, EventKind::of::<Interacted>(), player);
    sim.tick();

    let conversation = sim.conversation(1).expect("in conversation");
    assert_eq!(sim.lines(&conversation), vec!["Pay Gold or go.".to_owned()]);
    assert_eq!(sim.labels(&conversation), vec!["Pay Gold".to_owned()]);
}

/// What a creature does with `steps` when it is talked to.
fn talked_to(steps: Value) -> Value {
    json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": steps } }] })
}

/// A creature that, talked to, turns on whoever did and fights them, and does `otherwise` once
/// they get away.
fn fights(otherwise: Value) -> Value {
    talked_to(json!([
        { "set_attitude": { "attitude": "hostile" } },
        { "attack": { "target": { "type": "them" }, "within": 10.0, "priority": 5, "else": otherwise } },
    ]))
}

/// The narrator says `text` and waits to be left.
fn said(text: &str) -> Vec<Value> {
    vec![
        json!({ "say": { "text": text, "by": "narrator" } }),
        json!({ "choose": [{ "label": "Bye." }] }),
    ]
}

fn remember(key: &str) -> Value {
    json!({ "remember": { "memory": path("memories", key) } })
}

fn raise(sim: &mut Sim, owner: Owner, kind: EventKind, subject: Entity) {
    sim.world
        .resource_mut::<Instances>()
        .raise(owner, kind, Some(subject), Vec::new(), |_| true);
}

/// Which of `lines` the first client was told, in the order told.
fn told<'a>(sim: &mut Sim, lines: &[&'a Notification]) -> Vec<&'a Notification> {
    sim.told(1)
        .into_iter()
        .filter_map(|told| lines.iter().copied().find(|line| line.text == told.text))
        .collect()
}
