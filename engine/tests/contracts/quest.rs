use bevy_ecs::prelude::*;
use engine::systems::combat::Blow;
use engine::systems::dialogue::{self, ConversationPanel, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::{
    self, DropItemRequest, DroppedItem, Inventory, ItemDef, ItemStack, SlotStack, UseItemRequest,
};
use engine::systems::memory::{self, MemoryDef};
use engine::systems::player::Xp;
use engine::systems::quest::{self, QuestDef, QuestLog, QuestRequest, QuestResult};
use engine::systems::shop::{self, ShopRequest};
use engine::systems::{combat, equipment, movement, npc, reward, stat, window};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, dialogue, path, said};

#[test]
fn accepting_a_quest_logs_it_tracks_it_and_hands_over_its_items_which_abandoning_takes_back() {
    let mut sim = harbour();
    let player = sim.join(1);
    let letter = sim.id::<QuestDef>("letter");
    for round in ["first", "again"] {
        let greeting = sim.talk(1, "giver");
        assert!(sim.labels(&greeting).contains(&"A Letter".to_owned()));
        let offer = sim.pick(1, "A Letter").expect("the offer");
        assert!(sim.labels(&offer).contains(&"I'll take it.".to_owned()));
        sim.pick(1, "I'll take it.");

        let accepted = log(&sim, player);
        assert!(accepted.active(letter).is_some(), "{round}");
        assert!(accepted.tracked.contains(&letter), "{round}");
        assert_eq!(sim.count(player, "letter"), 1, "{round}");

        let conn = sim.conn(1);
        sim.send(conn, QuestRequest::Abandon { quest: letter });
        sim.tick();
        assert!(log(&sim, player).active.is_empty(), "{round}");
        assert_eq!(sim.count(player, "letter"), 0, "{round}");
    }
}

#[test]
fn a_quest_counts_and_takes_what_its_player_wears_as_it_does_their_bag() {
    let mut sim = harbour();
    let cap = sim.id::<ItemDef>("cap");
    let tide = sim.id::<QuestDef>("low_tide");
    let [finisher, quitter] = [1, 2].map(|client| {
        let player = sim.join(client);
        accept(&mut sim, player, "low_tide");
        equipment::equip_from_bag(&mut sim.world, player, cap).expect("the cap is put on");
        player
    });

    sim.give(finisher, "steak", 3);
    sim.run(0.5);
    sim.talk(1, "giver");
    sim.pick(1, "Low Tide");
    sim.pick(1, "Here are the steaks.");
    assert_eq!(
        log(&sim, finisher).finished(tide).map(|done| done.result),
        Some(QuestResult::Completed),
        "the cap worn is handed in with the steaks"
    );

    let conn = sim.conn(2);
    sim.send(conn, QuestRequest::Abandon { quest: tide });
    sim.tick();
    for player in [finisher, quitter] {
        assert!(!equipment::wears(&sim.world, player, cap));
        assert_eq!(sim.count(player, "cap"), 0);
    }
}

#[test]
fn delivering_completes_the_quest_once_and_with_the_level_unlocks_the_next_in_the_chain() {
    let mut sim = harbour();
    let player = sim.join(1);
    let levelled = sim.join(2);
    level_up(&mut sim, levelled);
    let captain = sim.talk(2, "captain");
    assert!(!sim.labels(&captain).contains(&"Bats".to_owned()));

    sim.talk(1, "giver");
    sim.pick(1, "A Letter");
    sim.pick(1, "I'll take it.");
    sim.leave(1);
    sim.run(0.5);
    let gold = sim.count(player, "gold");

    let captain = sim.talk(1, "captain");
    assert!(!sim.labels(&captain).contains(&"Bats".to_owned()));
    let thanks = sim.pick(1, "A Letter").expect("thanks");
    let letter = sim.id::<QuestDef>("letter");
    assert_eq!(thanks.panel, Some(ConversationPanel::QuestTurnIn(letter)));
    let stale = thanks.step;
    sim.pick(1, "The giver asked me to bring you this.");

    assert_eq!(sim.count(player, "letter"), 0);
    assert_eq!(sim.count(player, "gold"), gold + 10);
    assert_eq!(
        log(&sim, player).finished(letter).map(|done| done.result),
        Some(QuestResult::Completed)
    );

    let conn = sim.conn(1);
    sim.send(
        conn,
        ConversationRequest::Pick {
            step: stale,
            choice: 0,
        },
    );
    sim.tick();
    assert_eq!(sim.count(player, "gold"), gold + 10);

    sim.leave(1);
    let again = sim.talk(1, "captain");
    assert!(!sim.labels(&again).contains(&"A Letter".to_owned()));
    assert!(!sim.labels(&again).contains(&"Bats".to_owned()));

    sim.leave(1);
    level_up(&mut sim, player);
    let ready = sim.talk(1, "captain");
    assert!(!sim.locked(&ready, "Bats"));
}

#[test]
fn kills_count_only_for_the_credited_player() {
    let mut sim = harbour();
    let hunter = sim.join(1);
    let bystander = sim.join(2);
    for player in [hunter, bystander] {
        qualify_for_bats(&mut sim, player);
        accept(&mut sim, player, "bats");
    }

    slay(&mut sim, hunter, "bat");
    slay(&mut sim, hunter, "rat");

    let bats = sim.id::<QuestDef>("bats");
    let defeated = |sim: &Sim, player| log(sim, player).active(bats).map(|on| on.counts[0]);
    assert_eq!(defeated(&sim, hunter), Some(1));
    assert_eq!(defeated(&sim, bystander), Some(0));

    let at = movement::position(&sim.world, hunter).expect("player position");
    let area = sim.world.resource::<engine::systems::WorldArea>().0;
    let bat = sim.id::<npc::NpcDef>("bat");
    let unclaimed = npc::spawn(&mut sim.world, bat, at, area, None);
    combat::strike(&mut sim.world, Blow::plain(unclaimed, None, 1_000_000.0));
    sim.run(0.2);
    assert_eq!(
        (defeated(&sim, hunter), defeated(&sim, bystander)),
        (Some(1), Some(0)),
        "a foe that falls to no one's blow counts for nobody"
    );
}

#[test]
fn quest_drops_fall_only_for_players_on_the_quest() {
    let mut sim = harbour();
    let player = sim.join(1);
    let key = sim.id::<ItemDef>("key");
    let keys = |sim: &mut Sim| {
        sim.world
            .query::<&DroppedItem>()
            .iter(&sim.world)
            .filter(|dropped| dropped.item == key)
            .count()
    };

    for _ in 0..8 {
        slay(&mut sim, player, "bat");
    }
    assert_eq!(keys(&mut sim), 0);

    qualify_for_bats(&mut sim, player);
    accept(&mut sim, player, "bats");
    for _ in 0..8 {
        slay(&mut sim, player, "bat");
    }
    assert!(keys(&mut sim) >= 1);
    let fell_at = movement::position(&sim.world, player).expect("player position");
    let scatter = sim
        .content()
        .built::<engine::systems::GameSettings>()
        .drops
        .scatter;
    let lying: Vec<_> = sim
        .world
        .query::<(&DroppedItem, &movement::Position)>()
        .iter(&sim.world)
        .filter(|(dropped, _)| dropped.item == key)
        .map(|(_, at)| at.pos)
        .collect();
    assert!(
        lying
            .iter()
            .all(|at| engine::core::units::MeterPos::distance(*at, fell_at)
                <= scatter + engine::core::units::Meters(1e-3)),
        "a quest drop lies where its foe fell: {lying:?} from {fell_at:?}"
    );
}

#[test]
fn quest_items_never_sell_or_drop() {
    let mut sim = harbour();
    let player = sim.join(1);
    accept(&mut sim, player, "letter");
    sim.give(player, "tusk", 1);
    let conn = sim.conn(1);

    let slot = sim.slot_of(player, "letter");
    sim.send(conn, DropItemRequest { slot });
    sim.tick();
    assert_eq!(sim.count(player, "letter"), 1);

    sim.talk(1, "trader");
    sim.pick(1, "Show me your wares.");
    for kept in ["letter", "tusk"] {
        let slot = sim.slot_of(player, kept);
        let stack = ItemStack::new(sim.id::<ItemDef>(kept), 1);
        let stacks = vec![SlotStack { slot, stack }];
        sim.send(conn, ShopRequest::Sell { stacks });
        sim.tick();
    }
    assert_eq!(sim.count(player, "letter"), 1);
    assert_eq!(sim.count(player, "tusk"), 0);
}

#[test]
fn a_full_bag_takes_the_hand_in_and_sends_the_reward_that_has_no_room_by_message() {
    let mut sim = harbour();
    let player = sim.join(1);
    accept(&mut sim, player, "tusks");
    sim.give(player, "gold", 1);
    sim.give(player, "tusk", 7);
    fill_bag(&mut sim, player);
    sim.run(0.5);

    sim.talk(1, "trader");
    let thanks = sim.pick(1, "Tusks").expect("thanks");
    let tusks = sim.id::<QuestDef>("tusks");
    assert_eq!(thanks.panel, Some(ConversationPanel::QuestTurnIn(tusks)));
    assert!(!sim.locked(&thanks, "I'll take the shield."));
    sim.pick(1, "I'll take the shield.");
    assert_eq!(
        [
            sim.count(player, "tusk"),
            sim.count(player, "gold"),
            sim.count(player, "shield")
        ],
        [2, 36, 0],
        "the hand-in is taken, and what fits is paid into the bag"
    );
    assert_eq!(
        log(&sim, player).finished(tusks).map(|done| done.result),
        Some(QuestResult::Completed),
        "a full bag never holds a quest back"
    );
    let told: Vec<String> = sim
        .told(1)
        .iter()
        .map(|told| told.text.plain_words(sim.content()))
        .collect();
    assert!(
        told.contains(&"No room in your bag for 1 shield: sent to your mail.".to_owned()),
        "the player is told what went to their mail: {told:?}"
    );
}

#[test]
fn a_daily_quest_returns_after_the_reset() {
    let mut sim = harbour();
    let player = sim.join(1);
    accept(&mut sim, player, "tithe");
    sim.give(player, "bone", 10);
    sim.run(0.5);

    sim.talk(1, "keeper");
    sim.pick(1, "Tithe");
    sim.pick(1, "Here are today's bones.");
    assert_eq!(sim.count(player, "token"), 6);

    let today = sim.talk(1, "keeper");
    assert!(!sim.labels(&today).contains(&"Tithe".to_owned()));
    sim.leave(1);

    sim.later(24.0 * 3600.0);
    let tomorrow = sim.talk(1, "keeper");
    assert!(sim.labels(&tomorrow).contains(&"Tithe".to_owned()));
}

#[test]
fn a_timed_quest_fails_when_time_runs_out_and_is_offered_again() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.talk(1, "giver");
    sim.pick(1, "Low Tide");
    sim.pick(1, "I'll hurry.");
    let tide = sim.id::<QuestDef>("low_tide");
    assert!(log(&sim, player).active(tide).is_some());

    sim.later(601.0);

    let failed = log(&sim, player);
    assert!(failed.active(tide).is_none());
    assert_eq!(
        failed.finished(tide).map(|done| done.result),
        Some(QuestResult::Failed)
    );
    assert!(failed.tracked.contains(&tide));
    let again = sim.talk(1, "giver");
    assert!(sim.labels(&again).contains(&"Low Tide".to_owned()));
}

#[test]
fn an_item_starts_its_quest_offers_it_again_after_abandoning_and_exploring_its_spot_readies_it() {
    let mut sim = harbour();
    let player = sim.join(1);
    sim.give(player, "map", 1);
    let conn = sim.conn(1);
    let quest = sim.id::<QuestDef>("x_marks");

    let slot = sim.slot_of(player, "map");
    sim.send(conn, UseItemRequest { slot });
    assert!(sim.run_until(5.0, |world| {
        world
            .get::<dialogue::Conversation>(player)
            .is_some_and(|now| now.panel.is_some())
    }));
    let offer = sim.conversation(1).expect("the map speaks");
    assert_eq!(offer.panel, Some(ConversationPanel::QuestOffer(quest)));
    assert_eq!(offer.with, None);
    sim.pick(1, "Accept");
    assert!(log(&sim, player).active(quest).is_some());
    assert_eq!(sim.count(player, "map"), 1);
    assert!(
        sim.conversation(1).is_none(),
        "accepting the offer ends the conversation it was the last of"
    );

    sim.send(conn, QuestRequest::Abandon { quest });
    sim.tick();
    sim.send(conn, UseItemRequest { slot });
    assert!(sim.run_until(5.0, |world| {
        world
            .get::<dialogue::Conversation>(player)
            .is_some_and(|now| now.panel == Some(ConversationPanel::QuestOffer(quest)))
    }));
    sim.pick(1, "Accept");
    sim.run(0.5);

    let stone = sim.object("stone");
    sim.open_with(1, stone);
    assert!(sim.run_until(5.0, |world| {
        world
            .get::<dialogue::Conversation>(player)
            .is_some_and(|now| now.panel.is_some())
    }));
    assert_eq!(
        sim.conversation(1).and_then(|now| now.panel),
        Some(ConversationPanel::QuestTurnIn(quest)),
        "exploring the marked spot readies the quest for the object there"
    );
    sim.pick(1, "Dig where the cross says.");
    assert_eq!(sim.count(player, "map"), 0);
    assert_eq!(sim.count(player, "cutlass"), 1);
}

#[test]
fn deciding_fails_the_other_quest_and_is_remembered() {
    let mut sim = harbour();
    let player = sim.join(1);
    let hunting_too = sim.join(2);
    accept(&mut sim, player, "tusks");
    accept(&mut sim, hunting_too, "tusks");
    sim.give(player, "tusk", 5);
    sim.run(0.5);

    sim.talk(1, "shaman");
    sim.pick(1, "The Plea");
    sim.pick(1, "I'm listening.");
    let given = sim.pick(1, "Give her the tusks.").expect("her thanks");
    assert_eq!(sim.labels(&given), vec!["Rest easy.".to_owned()]);

    let tusks = sim.id::<QuestDef>("tusks");
    let plea = sim.id::<QuestDef>("plea");
    let answered = log(&sim, player);
    assert_eq!(
        answered.finished(tusks).map(|done| done.result),
        Some(QuestResult::Failed)
    );
    assert_eq!(
        log(&sim, hunting_too)
            .finished(tusks)
            .map(|done| done.result),
        Some(QuestResult::Failed),
        "the hunt is failed for everyone the step names"
    );
    assert_eq!(
        answered.finished(plea).map(|done| done.result),
        Some(QuestResult::Completed)
    );
    assert_eq!(sim.count(player, "tusk"), 0);
    let sided = sim.id::<MemoryDef>("sided");
    assert!(memory::get(&sim.world, player, sided).truthy());
    sim.leave(1);
    sim.run(0.5);
    assert!(!log(&sim, player).tracked.contains(&tusks));

    let friend = sim.talk(1, "shaman");
    assert_eq!(sim.labels(&friend), vec!["Farewell.".to_owned()]);
}

/// A harbour of quest givers, each standing for one way quests are offered, followed and handed
/// in, with what they ask for at hand.
fn harbour() -> Sim {
    let quest_item = || json!({ "category": "material", "bound": "quest_item" });
    let content = Game::new()
        .area(
            "harbour",
            &Map::open(15, 15),
            json!([
                resident("giver", 2.0, 2.0),
                resident("captain", 7.0, 2.0),
                resident("keeper", 12.0, 2.0),
                resident("trader", 2.0, 12.0),
                resident("shaman", 7.0, 12.0),
                {
                    "type": "thing",
                    "name": "stone",
                    "at": { "x": 12.0, "y": 12.0 }, "use": { "title": "Standing stone", "reach": 1.5 },
                    "prop": path("prop", "stone"),
                    "does": [{ "when_used": { "do": [{ "if": {
                        "holds": { "type": "about", "who": { "type": "them" }, "value": {
                            "type": "quest", "quest": path("quest", "x_marks"), "is": "active",
                        } },
                        "then": [
                            { "finish_task": { "quest": "x_marks.quest.json", "task": "find_stone" } },
                            { "say": { "text": "The stone matches the drawing.", "by": "narrator" } },
                            { "hand_in": { "quest": "x_marks.quest.json" } },
                        ],
                        "else": [
                            { "say": { "text": "Moss covers the runes.", "by": "narrator" } },
                            { "choose": [{ "label": "Step away." }] },
                        ],
                    } }] } }],
                },
            ]),
        )
        .prop("stone", json!([]))
        .hero("harbour", 7.0, 7.0)
        .slots("hero", &["head"])
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 100, 200]);
            hero["skill_points"] = json!([1, 0, 0])
        })
        .resource("gold", 100_000)
        .resource("bone", 50)
        .resource("token", 1000)
        .resource("tusk", 50)
        .resource("steak", 50)
        .item("pebble", json!({ "category": "material" }))
        .stance("shield", "off_hand")
        .stance("sword", "main_hand")
        .equipment("shield", json!({ "stance": "shield" }))
        .worn("helm", json!({ "category": "head" }))
        .equipment("cutlass", json!({ "stance": "sword" }))
        .item("letter", quest_item())
        .worn("cap", json!({ "category": "head", "bound": "quest_item" }))
        .item("key", quest_item())
        .item("map", {
            let mut map = quest_item();
            map["does"] = json!([{ "when_used": { "do": [
                { "if": {
                    "holds": on_quest("x_marks"),
                    "then": dialogue(
                        "The cross sits beside a standing stone.",
                        json!([{ "label": "Fold it away." }]),
                    ),
                    "else": [{ "offer_quest": { "quest": "x_marks.quest.json" } }],
                } },
            ] } }]);
            map
        })
        .npc("bat", 10.0, json!({}))
        .npc("rat", 10.0, json!({}))
        .npc(
            "giver",
            40.0,
            talker(
                json!([
                    { "label": "A Letter", "requires": not(theirs(quest_done("letter"))), "do": offered("letter", "I'll take it.") },
                    { "label": "Low Tide", "requires": not(theirs(quest_done("low_tide"))), "do": offered("low_tide", "I'll hurry.") },
                    { "label": "Goodbye." },
                ]),
            ),
        )
        .npc(
            "captain",
            40.0,
            talker(
                json!([
                    { "label": "A Letter", "requires": theirs(on_quest("letter")), "do": [
                        { "hand_in": { "quest": path("quest", "letter") } },
                        said("A letter? For me?"),
                        { "choose": [{ "label": "Never mind." }] },
                    ] },
                    {
                        "label": "Bats",
                        "requires": json!({ "type": "and", "of": [
                            not(theirs(quest_done("bats"))),
                            { "type": "or", "of": [theirs(on_quest("bats")), bats_open(theirs)] },
                        ] }),
                        "do": offered("bats", "I'll clear them."),
                    },
                    { "label": "Goodbye." },
                ]),
            ),
        )
        .npc(
            "keeper",
            40.0,
            talker(
                json!([
                    { "label": "Tithe", "requires": not(theirs(quest_cooling("tithe"))), "do": offered("tithe", "I'll bring today's bones.") },
                    { "label": "Goodbye." },
                ]),
            ),
        )
        .npc(
            "trader",
            40.0,
            talker(
                json!([
                    { "label": "Show me your wares.", "do": [
                        said("Take your time."),
                        { "open_shop": { "shop": "wares.shop.json" } },
                    ] },
                    { "label": "Tusks", "requires": not(theirs(quest_done("tusks"))), "do": offered("tusks", "I'll bring them.") },
                    { "label": "Goodbye." },
                ]),
            ),
        )
        .npc("shaman", 40.0, shaman())
        .row(
            "shop",
            "wares",
            json!({
                "mark": testkit::mark("merchant"),
                "name": "Wares",
                "buys": [{ "sort": "material", "pays": [{ "item": "gold.item.json" }] }],
            }),
        )
        .mark("merchant")
        .mark("quest_ready")
        .mark("quest_offered")
        .mark("repeatable_ready")
        .mark("repeatable_offered")
        .mark("quest_in_progress")
        .mark("quest_locked")
        .quest("letter",
            quest(
                "A Letter",
                json!({
                    "gives": [{ "item": "letter.item.json" }],
                    "goals": [{ "deliver": { "item": "letter.item.json" } }],
                    "hand_over": "The giver asked me to bring you this.",
                    "reward": { "items": [{ "item": "gold.item.json", "count": 10 }] },
                }),
            ),
        )
        .quest("bats",
            quest(
                "Bats",
                json!({
                    "requires": bats_open(|mine| mine),
                    "goals": [
                        { "defeat": { "npc": "bat.npc.json", "count": 4 } },
                        { "bring": { "item": "key.item.json" } },
                    ],
                    "hand_over": "Here's your key.",
                    "reward": { "items": [{ "item": "gold.item.json", "count": 25 }] },
                    "drops": [{ "from": "bat.npc.json", "item": "key.item.json", "chance": 10.0, "grows": 15.0 }],
                }),
            ),
        )
        .quest("tusks",
            quest(
                "Tusks",
                json!({
                    "when": not(json!({ "type": "remembers", "memory": "sided" })),
                    "goals": [{ "bring": { "item": "tusk.item.json", "count": 5 } }],
                    "reward": { "items": [{ "item": "gold.item.json", "count": 35 }] },
                    "pick_one": [{ "item": "shield.item.json" }, { "item": "helm.item.json" }],
                }),
            ),
        )
        .quest("tithe",
            quest(
                "Tithe",
                json!({
                    "goals": [{ "bring": { "item": "bone.item.json", "count": 10 } }],
                    "hand_over": "Here are today's bones.",
                    "reward": { "items": [{ "item": "token.item.json", "count": 6 }] },
                    "daily": true,
                }),
            ),
        )
        .quest("low_tide",
            quest(
                "Low Tide",
                json!({
                    "gives": [{ "item": "cap.item.json" }],
                    "goals": [{ "bring": { "item": "steak.item.json", "count": 3 } }],
                    "also_takes": [{ "item": "cap.item.json" }],
                    "hand_over": "Here are the steaks.",
                    "reward": { "items": [{ "item": "gold.item.json", "count": 15 }] },
                    "time_limit": 600.0,
                }),
            ),
        )
        .quest("x_marks",
            quest(
                "X Marks the Spot",
                json!({
                    "goals": [{ "task": { "task": "find_stone", "label": "Find the standing stone" } }],
                    "also_takes": [{ "item": "map.item.json" }],
                    "hand_over": "Dig where the cross says.",
                    "reward": { "items": [{ "item": "cutlass.item.json" }] },
                }),
            ),
        )
        .quest("plea",
            quest(
                "The Plea",
                json!({
                    "when": on_quest("tusks"),
                    "goals": [{ "decide": {
                        "label": "Answer the shaman",
                        "paths": [
                            { "path": "Give the tusks", "means": "Tusks fails" },
                            { "path": "Keep them", "means": "Tusks continues" },
                        ],
                    } }],
                }),
            ),
        )
        .memory("sided", "never")
        .memory("spurned", "never")
        .shader("damage_pop")
        .vfx("defeated")
        .sfx("ui_refuse")
        .sfx("ui_close")
        .sfx("coins")
        .sfx("quest_accepted")
        .sfx("quest_completed")
        .sfx("quest_abandoned")
        .sfx("ui_chime")
        .sfx("tally_tick")
        .sfx("ui_page")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("harbour")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<ShopRequest>()
        .accept::<QuestRequest>()
        .accept::<UseItemRequest>()
        .accept::<DropItemRequest>()
        .add((
            interact::interact_request,
            item::use_item,
            item::drop_item,
            dialogue::requests,
            shop::requests,
            quest::requests,
        ))
        .add((
            combat::credit::credit,
            reward::kills,
            quest::credit,
            npc::defeated,
        ))
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            interact::interactions,
            dialogue::hold,
            dialogue::refresh,
            window::hold::<shop::ShopVisit>,
            shop::refresh,
        ))
        .plan(quest::AnnounceQuests::default())
        .plan(stat::SettleVitals::default())
        .add(combat::defeats);
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn resident(npc: &str, x: f32, y: f32) -> Value {
    json!({ "type": "life", "who": [{ "what": path("npc", npc) }], "at": { "x": x, "y": y } })
}

fn talker(choices: Value) -> Value {
    json!({ "does": [{ "when_talked_to": { "reach": 2.0, "do": dialogue("Well met.", choices) } }] })
}

/// The steps of a quest offered on its title's choice, accepted with `accept`, and handed in on
/// the same choice once on it.
fn offered(quest: &str, accept: &str) -> Value {
    json!([{ "if": {
        "holds": theirs(on_quest(quest)),
        "then": [
            { "hand_in": { "quest": path("quest", quest), "else": [{ "if": {
                "holds": { "type": "why", "is": "refused" },
                "then": dialogue("Not yet, then.", json!([{ "label": "Right." }])),
            } }] } },
            said("Thank you."),
            { "choose": [{ "label": "Goodbye." }] },
        ],
        "else": dialogue(
            "Would you help?",
            json!([
                { "label": accept, "do": [
                    { "offer_quest": { "quest": path("quest", quest), "asks": false } },
                ] },
                { "label": "Not now." },
            ]),
        ),
    } }])
}

/// A shaman who asks for the tusks the trader wants, and befriends whoever hands them over.
fn shaman() -> Value {
    let remembers = |memory: &str| theirs(json!({ "type": "remembers", "memory": memory }));
    json!({
        "does": [{ "when_talked_to": { "reach": 2.0, "do": [{ "if": {
            "holds": remembers("sided"),
            "then": dialogue("Friend of the clan.", json!([{ "label": "Farewell." }])),
            "else": [{ "if": {
                "holds": remembers("spurned"),
                "then": [{ "go_to": { "topic": "silent" } }],
                "else": dialogue("Speak, outlander.", json!([
                    {
                        "label": "The Plea",
                        "requires": { "type": "and", "of": [
                            theirs(on_quest("tusks")),
                            not(theirs(quest_done("plea"))),
                        ] },
                        "do": [{ "if": {
                            "holds": theirs(on_quest("plea")),
                            "then": [{ "go_to": { "topic": "plea_answer" } }],
                            "else": dialogue("Those tusks were cut from our dead.", json!([
                                { "label": "I'm listening.", "do": [
                                    { "offer_quest": { "quest": "plea.quest.json", "asks": false } },
                                    { "go_to": { "topic": "plea_answer" } },
                                ] },
                                { "label": "Not now." },
                            ])),
                        } }],
                    },
                    { "label": "I'll leave you be." },
                ])),
            } }],
        } }] } }],
        "topics": {
            "silent": dialogue("She turns away.", json!([{ "label": "Leave." }])),
            "plea_answer": dialogue("Give me the tusks of my kin.", json!([
                { "label": "Give her the tusks.", "requires": theirs(on_quest("tusks")), "do": [
                    { "take": { "items": [{ "item": "tusk.item.json", "count": 5 }] } },
                    { "decide": { "quest": "plea.quest.json", "path": "Give the tusks" } },
                    { "hand_in": { "quest": "plea.quest.json" } },
                    { "fail_quest": {
                        "quest": "tusks.quest.json",
                        "who": { "type": "everyone", "among": "characters", "within": 100.0 },
                    } },
                    { "remember": { "memory": "sided" } },
                    said("Then the clan owes you."),
                    { "choose": [{ "label": "Rest easy." }] },
                ] },
                { "label": "Keep them.", "do": [
                    { "decide": { "quest": "plea.quest.json", "path": "Keep them" } },
                    { "hand_in": { "quest": "plea.quest.json" } },
                    { "remember": { "memory": "spurned" } },
                    { "go_to": { "topic": "silent" } },
                ] },
                { "label": "Let me think on it." },
            ])),
        },
    })
}

fn quest(name: &str, mut fields: Value) -> Value {
    fields["name"] = json!(name);
    fields["category"] = json!("Errands");
    fields["blurb"] = json!(name);
    fields
}

/// What opens the bats to whoever is asked through `of`.
fn bats_open(of: impl Fn(Value) -> Value) -> Value {
    json!({ "type": "and", "of": [
        { "type": ">=", "a": of(json!({ "type": "level" })), "b": 3 },
        of(quest_done("letter")),
    ] })
}

fn theirs(value: Value) -> Value {
    json!({ "type": "about", "who": { "type": "them" }, "value": value })
}

fn on_quest(quest: &str) -> Value {
    standing(quest, "active")
}

fn quest_done(quest: &str) -> Value {
    standing(quest, "done")
}

fn quest_cooling(quest: &str) -> Value {
    standing(quest, "cooling")
}

fn standing(quest: &str, is: &str) -> Value {
    json!({ "type": "quest", "quest": path("quest", quest), "is": is })
}

fn not(condition: Value) -> Value {
    json!({ "type": "not", "of": condition })
}

fn accept(sim: &mut Sim, player: Entity, key: &str) {
    let quest = sim.id::<QuestDef>(key);
    quest::accept(&mut sim.world, player, quest).expect("accepted");
}

fn log(sim: &Sim, player: Entity) -> QuestLog {
    sim.world
        .get::<QuestLog>(player)
        .cloned()
        .expect("a quest log")
}

fn level_up(sim: &mut Sim, player: Entity) {
    sim.world.get_mut::<Xp>(player).expect("xp").gain(100_000);
}

fn deliver_letter(sim: &mut Sim, player: Entity) {
    accept(sim, player, "letter");
    let letter = sim.id::<QuestDef>("letter");
    quest::turn_in(&mut sim.world, player, letter, None).expect("delivered");
}

fn qualify_for_bats(sim: &mut Sim, player: Entity) {
    level_up(sim, player);
    deliver_letter(sim, player);
}

/// A character of the npc row under `key`, struck down at `player`'s feet with the kill
/// reserved for them.
fn slay(sim: &mut Sim, player: Entity, key: &str) {
    let at = movement::position(&sim.world, player).expect("player position");
    let area = sim.world.resource::<engine::systems::WorldArea>().0;
    let def = sim.id::<npc::NpcDef>(key);
    let victim = npc::spawn(&mut sim.world, def, at, area, None);
    item::reserve(
        &mut sim.world,
        victim,
        player,
        engine::core::units::Seconds(0.0),
    );
    combat::strike(
        &mut sim.world,
        Blow::plain(victim, Some(player), 1_000_000.0),
    );
    sim.run(0.2);
}

fn fill_bag(sim: &mut Sim, player: Entity) {
    let free = sim
        .world
        .get::<Inventory>(player)
        .expect("a bag")
        .free_slots();
    for _ in 0..free {
        sim.give(player, "pebble", 1);
    }
}
