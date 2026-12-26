use bevy_ecs::prelude::*;
use engine::core::content::LoadReport;
use engine::systems::dialogue::{self, ConversationRequest};
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::{DroppedItem, ItemDef, ItemId, ItemStack};
use engine::systems::prompt::{self, PromptRequest, PromptView};
use engine::systems::window::{self, WindowStep};
use engine::systems::{held_ground, movement};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, dialogue, leads, path, said, script, sent, told};

#[test]
fn what_is_placed_reaches_the_script_as_offered_and_nothing_leaves_the_bag_until_it_is_taken() {
    let mut sim = gate();
    let player = sim.join(1);
    sim.give(player, "key", 1);
    sim.give(player, "coin", 3);

    let asked = approach(&mut sim, 1);
    assert_eq!(asked.title, "The lock");
    assert_eq!(asked.slots, 2);
    assert!(asked.text.is_some(), "the script's own words");

    submit(&mut sim, 1, asked.step, &[("coin", 2)]);
    let again = shown(&sim, player).expect("the lock asks again");
    assert_ne!(again.step, asked.step);
    assert_eq!(heard(&sim, 1), ["Nothing happens."]);
    assert_eq!(sim.count(player, "coin"), 3, "an offer not wanted is kept");

    submit(&mut sim, 1, asked.step, &[("key", 1)]);
    assert_eq!(
        shown(&sim, player),
        Some(again.clone()),
        "an answer to a turn that is over"
    );

    submit(&mut sim, 1, again.step, &[("key", 1), ("coin", 1)]);
    assert_eq!(shown(&sim, player), None, "submitting closes the prompt");
    assert_eq!(heard(&sim, 1), ["The key fits."]);
    assert_eq!(
        (sim.count(player, "key"), sim.count(player, "coin")),
        (1, 3),
        "nothing leaves the bag before the script takes it"
    );

    sim.pick(1, "Turn it.");
    assert_eq!(
        (sim.count(player, "key"), sim.count(player, "coin")),
        (0, 2),
        "all that was offered is taken"
    );
    assert_eq!(sim.count(player, "pass"), 1);
    assert_eq!(sim.errors(1), Vec::<String>::new());
}

#[test]
fn an_offer_the_bag_does_not_cover_is_never_handed_on() {
    let mut sim = gate();
    let player = sim.join(1);
    sim.give(player, "key", 1);
    sim.give(player, "coin", 3);
    sim.give(player, "pebble", 1);
    let asked = approach(&mut sim, 1);

    submit(&mut sim, 1, asked.step, &[("key", 2)]);
    assert_eq!(sim.errors(1), ["Needs 1 key more"]);
    let asked = shown(&sim, player).expect("still asking");

    sim.forget_notified();
    submit(
        &mut sim,
        1,
        asked.step,
        &[("key", 1), ("coin", 1), ("pebble", 1)],
    );
    assert_eq!(
        shown(&sim, player),
        Some(asked.clone()),
        "more stacks than slots"
    );

    submit(&mut sim, 1, asked.step, &[("key", 1), ("coin", 3)]);
    assert_eq!(heard(&sim, 1), ["The key fits."]);
    sim.take(player, "coin", 1);
    sim.pick(1, "Turn it.");
    assert_eq!(
        (sim.count(player, "key"), sim.count(player, "coin")),
        (1, 2),
        "an offer the bag stopped covering is taken in no part"
    );
    assert_eq!(sim.count(player, "pass"), 0);
    let again = shown(&sim, player).expect("the lock asks again");

    sim.leave(1);
    assert_eq!(shown(&sim, player), None);
    assert_eq!(sim.count(player, "slip"), 1, "leaving goes down closed");
    submit(&mut sim, 1, again.step, &[("key", 1)]);
    assert_eq!(
        sim.count(player, "pass"),
        0,
        "a prompt left takes no answer"
    );
}

/// What a prompt hands on is what was handed over to it, whatever is offered or taken later.
#[test]
fn what_was_handed_over_stays_what_it_was_after_another_prompt_and_after_it_is_taken() {
    let ask = |to: Value| {
        json!({
            "ask_for_items": { "title": "The lock", "slots": 2, "who": told("player") }, "to": to,
        })
    };
    let first = json!({ "offered": { "ask": "offered" } });
    let asks_twice = json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "ask" } },
        "ask": ask(json!({ "handed_over": "again" })),
        "again": ask(json!({ "handed_over": "take" })),
        "take": {
            "take_offered": { "offered": told("offered") }, "reads": first,
            "to": { "next": "give" },
        },
        "give": {
            "give": {
                "item": path("item", "pass"),
                "count": { "type": "count", "of": told("offered") },
                "who": told("player"),
            },
            "reads": first,
        },
    })) });
    let mut sim = gate_of(|keeper| *keeper = asks_twice);
    let player = sim.join(1);
    sim.give(player, "key", 2);
    sim.give(player, "coin", 1);

    let (conn, target) = (sim.conn(1), sim.npc("keeper"));
    sim.send(conn, InteractRequest { target });
    sim.run(0.5);
    let asked = shown(&sim, player).expect("the lock asks");
    submit(&mut sim, 1, asked.step, &[("key", 2)]);
    let again = shown(&sim, player).expect("the lock asks again");
    submit(&mut sim, 1, again.step, &[("coin", 1)]);
    let held = ["key", "coin", "pass"].map(|item| sim.count(player, item));
    assert_eq!(held, [0, 1, 2], "two keys taken, and two passes for them");
}

/// A prompt nobody can be shown is one that was closed: nothing was handed over.
#[test]
fn a_prompt_before_nobody_is_closed() {
    let drops = |item: &str| json!({ "drop_loot": { "items": [{ "item": path("item", item) }] } });
    let asks_itself = json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "ask" } },
        "ask": {
            "ask_for_items": { "title": "The lock", "slots": 2, "who": { "type": "creature" } },
            "to": { "handed_over": "pass", "closed": "slip" },
        },
        "pass": drops("pass"),
        "slip": drops("slip"),
    })) });
    let mut sim = gate_of(|keeper| *keeper = asks_itself);
    sim.join(1);
    let (conn, target) = (sim.conn(1), sim.npc("keeper"));
    sim.send(conn, InteractRequest { target });
    sim.run(0.5);
    let dropped: Vec<ItemId> = (sim.world.query::<&DroppedItem>().iter(&sim.world))
        .map(|dropped| dropped.item)
        .collect();
    assert_eq!(dropped, [sim.id::<ItemDef>("slip")]);
}

#[test]
fn the_loader_refuses_a_prompt_without_slots_and_an_offer_read_where_none_was_handed_over() {
    let slotless = refused(|keeper| {
        keeper["script"]["nodes"]["ask"]["ask_for_items"]["slots"] = json!(0);
    });
    assert_eq!(rules(&slotless), ["no slots"]);

    let closed = refused(|keeper| {
        keeper["script"]["nodes"]["slip"]["to"] = json!({ "next": "if" });
    });
    assert_eq!(
        rules(&closed),
        ["not handed on"; 2],
        "closed with nothing in it, the prompt hands on no offer to either step that reads one"
    );
}

/// A gate whose keeper's lock asks for items in two slots: an offer holding a key fits, and is
/// taken for a pass once the player says to turn it; any other goes back to the lock; leaving it
/// hands over a slip.
fn gate() -> Sim {
    gate_of(|_| {})
}

fn gate_of(change: impl FnOnce(&mut Value)) -> Sim {
    let mut sim = Sim::new(game(change).load());
    sim.serve("gate")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<PromptRequest>()
        .add((
            interact::interact_request,
            dialogue::requests,
            prompt::requests,
        ))
        .plan((
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            interact::interactions,
            dialogue::hold,
            dialogue::refresh,
            window::hold::<prompt::PromptSession>,
        ));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn game(change: impl FnOnce(&mut Value)) -> Game {
    let offered = json!({ "offered": { "ask": "offered" } });
    let mut keeper = json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "empty" } },
        "empty": leads(said("The lock is empty."), json!({ "next": "ask" })),
        "ask": {
            "ask_for_items": {
                "title": "The lock", "text": "What fits?", "slots": 2, "who": told("player"),
            },
            "to": { "handed_over": "if", "closed": "slip" },
        },
        "slip": { "give": { "item": path("item", "slip"), "who": told("player") } },
        "if": {
            "if": { "holds": { "type": ">=", "a": {
                "type": "count", "of": told("offered"), "item": path("item", "key"),
            }, "b": 1 } },
            "reads": offered,
            "to": { "yes": "fits", "no": "wrong" },
        },
        "fits": dialogue("The key fits.", json!([{ "label": "Turn it.", "to": "take" }])),
        "take": {
            "take_offered": { "offered": told("offered") },
            "reads": offered,
            "to": { "next": "pass", "if_unable": "wrong" },
        },
        "pass": { "give": { "item": path("item", "pass"), "who": told("player") } },
        "wrong": leads(said("Nothing happens."), json!({ "next": "ask" })),
    })) });
    change(&mut keeper);
    Game::new()
        .area(
            "gate",
            &Map::open(12, 12),
            json!([{ "type": "life", "who": [{ "what": path("npc", "keeper") }], "at": { "x": 4.0, "y": 4.0 } }]),
        )
        .hero("gate", 4.0, 5.0)
        .resource("key", 10)
        .resource("coin", 10)
        .resource("pebble", 10)
        .resource("pass", 10)
        .resource("slip", 10)
        .npc("keeper", 40.0, keeper)
        .sfx("ui_refuse")
        .sfx("ui_close")
}

fn refused(change: impl FnOnce(&mut Value)) -> LoadReport {
    game(change).try_load().err().expect("refused")
}

fn rules(report: &LoadReport) -> Vec<&str> {
    report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect()
}

/// Talks to the keeper until the lock's prompt stands open.
fn approach(sim: &mut Sim, client: u32) -> PromptView {
    let player = sim.player(client);
    sim.talk(client, "keeper");
    assert!(
        sim.run_until(20.0, |world| world.get::<PromptView>(player).is_some()),
        "the lock never asked"
    );
    shown(sim, player).expect("the lock asks")
}

fn submit(sim: &mut Sim, client: u32, step: WindowStep, offer: &[(&str, u32)]) {
    let conn = sim.conn(client);
    let offer = offer
        .iter()
        .map(|(item, count)| ItemStack::new(sim.id::<ItemDef>(item), *count))
        .collect();
    sim.send(conn, PromptRequest::Submit { step, offer });
    sim.run(0.5);
}

/// The prompt as its player's client is shown it.
fn shown(sim: &Sim, player: Entity) -> Option<PromptView> {
    sim.world.get::<PromptView>(player).map(sent)
}

fn heard(sim: &Sim, client: u32) -> Vec<String> {
    sim.lines(&sim.conversation(client).expect("talking"))
}
