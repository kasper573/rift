use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use engine::core::content::{
    Content, ContentFile, ContentId, ContentScope, SavedList, with_content,
};
use engine::core::math::Pos;
use engine::core::script::Value;
use engine::core::text::LineText;
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::Seconds;
use engine::systems::actor::stance::HandIndex;
use engine::systems::actor::{Appearance, Name};
use engine::systems::area::AreaDef;
use engine::systems::area::Place;
use engine::systems::area::transition::Discovered;
use engine::systems::class::{Class, ClassDef, NodeKey};
use engine::systems::command::{CommandCooldowns, TerminalCommandDef};
use engine::systems::equipment::{Equipment, EquipmentPlace};
use engine::systems::history::{History, HistoryEntry, HistoryTopic};
use engine::systems::item::{Inventory, ItemDef, ItemStack};
use engine::systems::launch::TestCharacterRequest;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::Position;
use engine::systems::player::snapshot::{
    AtInitialSpawn, BagEntry, CharacterSnapshot, CharacterStart, HeardLine, JoinAs, JoinOrigin,
    MemoryValue, QuestState, RunningStatus, SavedLook, ShopStock, SnapshotBeat,
    SnapshotCommandCooldown, SnapshotCooldown, SnapshotInstanceCooldown, SnapshotMemory,
    SnapshotQuest, SnapshotRecord, SnapshotShop, SnapshotSkill, SnapshotSlot, SnapshotStatus,
};
use engine::systems::player::standing::{GameNames, StandingCharacter};
use engine::systems::player::test_character::{StartsUnder, TestCharacterDef};
use engine::systems::player::{CharacterState, ClientId, SpawnPoint, SpawnPolicy, SpawnRules, Xp};
use engine::systems::quest::{QuestDef, QuestLog, QuestResult};
use engine::systems::shop::{Sale, ShopDef, ShopLedger};
use engine::systems::skill::{
    self, BasicAttack, Cooldowns, HotbarEntry, HotbarSlot, Rank, SkillDef,
};
use engine::systems::stat::{self, StatKind, Stats, Vital};
use engine::systems::status::{self, StatusEffectDef, Statuses};
use engine::systems::{GameSettings, dialogue};
use serde_json::json;
use testkit::{Declared, Game, Map, Sim, chain, path, script, told};

#[test]
fn a_character_joined_from_a_row_is_that_character_and_a_start_of_its_own_moves_it_and_nothing_else()
 {
    let mut sim = returning_to("forest");
    let content = sim.world.resource::<Content>().clone();
    let forest = sim.id::<AreaDef>("forest");
    let start = Place::ground(forest, Pos::new(6.0, 4.0));
    let snapshot = tess(&content, start);

    let player = sim.join_as(
        1,
        JoinAs {
            snapshot: snapshot.clone(),
            start,
            origin: JoinOrigin::Staged,
        },
    );
    let world = &sim.world;

    assert_eq!(
        world.get::<Name>(player).map(|name| name.name.as_str()),
        Some("Tess")
    );
    let landed = world
        .get::<Position>(player)
        .map(|position| position.pos)
        .expect("a position");
    assert!(
        landed.distance_to(start.at) <= 1.5,
        "landed at {landed:?}, asked for {:?}",
        start.at
    );
    assert_eq!(world.get::<Xp>(player), Some(&Xp { amount: 60 }));
    assert_eq!(
        world.get::<Class>(player),
        Some(&Class {
            def: id::<ClassDef>(&content, "hero")
        })
    );
    let stats = world.get::<Stats>(player).expect("stats");
    assert_eq!(stats.get(StatKind::Damage), 9.0);
    assert_eq!(stats.get(StatKind::MaxHealth), 30.0);
    let guard = id::<SkillDef>(&content, "guard");
    assert_eq!(
        skill::known(world, player).get(&guard),
        Some(&Rank::FIRST),
        "the rank it learned"
    );
    assert_eq!(
        world.get::<BasicAttack>(player),
        Some(&BasicAttack(Some(id(&content, "punch"))))
    );
    assert_eq!(
        world.get::<Inventory>(player).map(|bag| bag
            .stacks()
            .map(|(slot, stack)| BagEntry::of(slot as u32, stack))
            .collect::<Vec<_>>()),
        Some(snapshot.bag.to_vec()),
        "every stack in the slot it was saved in"
    );
    assert_eq!(
        world.get::<Equipment>(player),
        Some(&Equipment {
            slots: BTreeMap::from([(EquipmentPlace::Hand(HandIndex::OFF), id(&content, "shield"))])
        })
    );
    let known = world.get::<Discovered>(player).expect("known areas");
    assert!(known.knows(forest) && known.knows(id::<AreaDef>(&content, "village")));
    let joined_at = world.resource::<WallClock>().now;
    let log = world.get::<QuestLog>(player).expect("quest log");
    let errand = id::<QuestDef>(&content, "errand");
    assert_eq!(
        log.active(errand).expect("on the errand").counts,
        vec![0, 1]
    );
    assert_eq!(
        log.finished(id::<QuestDef>(&content, "letter"))
            .map(|finished| finished.result),
        Some(QuestResult::Completed)
    );
    assert_eq!(log.tracked, vec![errand]);
    let taunted = id::<MemoryDef>(&content, "taunted");
    assert_eq!(memory::get(world, player, taunted), Value::Bool(true));
    assert!(memory::set_within(world, player, taunted, Seconds(20.0)));
    assert!(!memory::set_within(world, player, taunted, Seconds(5.0)));
    assert!(dialogue::heard(world, player, "npc/crier", "news"));
    let mut ledger = ShopLedger::default();
    let wares = id::<ShopDef>(&content, "wares");
    ledger.record_sale(wares, sale(&content), wares.get(&content).buys_back);
    ledger.stocked(wares, 1, 2, joined_at.after(Seconds(400.0)));
    assert_eq!(world.get::<ShopLedger>(player), Some(&ledger));
    let history = world.get::<History>(player).expect("history");
    let records: Vec<_> = history.records().collect();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].entry.text, hello());
    assert_eq!(records[0].at, joined_at.before(Seconds(5.0)));

    let mut sim = returning_to("village");
    let content = sim.world.resource::<Content>().clone();
    let village = sim.id::<AreaDef>("village");
    let spawn = content.built::<GameSettings>().start;
    let snapshot = CharacterSnapshot {
        start: CharacterStart::InitialSpawn(AtInitialSpawn::InitialSpawn),
        ..tess(&content, spawn)
    };
    let here = Place::ground(village, Pos::new(spawn.at.x + 3.0, spawn.at.y));

    let player = sim.join_as(
        1,
        JoinAs {
            snapshot: snapshot.clone(),
            start: here,
            origin: JoinOrigin::Staged,
        },
    );
    let world = &sim.world;

    assert_eq!(
        world.get::<Position>(player).map(|position| position.pos),
        Some(here.at)
    );
    assert_eq!(world.get::<Xp>(player), Some(&Xp { amount: 60 }));
    assert!(
        world
            .get::<Discovered>(player)
            .expect("known areas")
            .knows(village)
    );
}

#[test]
fn a_character_keeps_everything_across_a_warp_and_across_being_saved() {
    let mut village = returning_to("village");
    let mut forest = returning_to("forest");
    let content = village.world.resource::<Content>().clone();
    let start = content.built::<GameSettings>().start;
    let player = village.join_as(
        1,
        JoinAs {
            snapshot: tess(&content, start),
            start,
            origin: JoinOrigin::Staged,
        },
    );
    let blessed = village.id::<StatusEffectDef>("blessed");
    let guard = village.id::<SkillDef>("guard");
    let unblessed = stat::max_health(&village.world, player);
    status::apply(
        &mut village.world,
        player,
        blessed,
        7.0,
        Some(Seconds(600.0)),
    );
    village.run(1.5);
    assert_eq!(village.count(player, "mark"), 1, "applied");
    assert_eq!(village.count(player, "beat"), 0, "its interval not yet up");

    let landing = Pos::new(5.0, 5.0);
    let arrived = village.cross(player, &mut forest, landing);
    forest
        .world
        .insert_resource(*village.world.resource::<WallClock>());
    forest.run(1.0);
    assert!(
        status::has(&forest.world, arrived, blessed),
        "an effect crosses a warp"
    );
    assert_eq!(
        forest.count(arrived, "mark"),
        1,
        "and is not applied again there"
    );
    assert_eq!(
        stat::max_health(&forest.world, arrived),
        unblessed + 7.0,
        "what it holds is held on"
    );
    assert_eq!(
        forest.count(arrived, "beat"),
        1,
        "its interval kept its beat"
    );
    let cooling = |sim: &Sim, character: Entity| {
        let now = sim.world.resource::<WallClock>().now;
        sim.world
            .get::<Cooldowns>(character)
            .is_some_and(|cooldowns| cooldowns.cooling(guard, now))
    };
    assert!(cooling(&forest, arrived), "a cooldown crosses a warp");
    skill::reset::reset(&mut forest.world, arrived);
    assert!(cooling(&forest, arrived), "and outlasts a reset of skills");

    let live = state(&forest, arrived);
    assert!(
        live.history
            .records()
            .any(|record| record.entry.text == hello()),
        "history crosses a warp"
    );
    let snapshot = CharacterSnapshot::of_live(&forest.world, arrived).expect("a character");
    let scope = ContentScope::saves(&content);
    let (written, _) = with_content(scope.clone(), || serde_json::to_string(&snapshot));
    let written = written.expect("a snapshot is written");
    let (read, _) = with_content(scope, || {
        serde_json::from_str::<CharacterSnapshot>(&written)
    });
    let read = read.expect("and read back");
    assert!(read.history.is_empty(), "history is never saved");
    assert_eq!(
        read,
        CharacterSnapshot {
            history: Vec::new(),
            ..snapshot
        }
    );
    let CharacterStart::At(place) = read.start else {
        panic!(
            "a live character is saved where it stands: {:?}",
            read.start
        );
    };
    assert_eq!(place.area, forest.id::<AreaDef>("forest"));

    let mut again = returning_to("forest");
    let clock = *forest.world.resource::<WallClock>();
    again.world.insert_resource(clock);
    let loaded = again.join_as(
        1,
        JoinAs {
            snapshot: read,
            start: place,
            origin: JoinOrigin::Saved {
                saved: testkit::saved_as(),
                at: clock.now,
                told: Vec::new(),
            },
        },
    );
    again.tick();
    let loaded_state = state(&again, loaded);
    assert!(
        !loaded_state
            .history
            .records()
            .any(|record| record.entry.text == hello()),
        "and is gone once the character comes back from being saved"
    );
    assert_eq!(
        loaded_state,
        CharacterState {
            history: loaded_state.history.clone(),
            ..live
        }
    );
    assert_eq!(
        stat::max_health(&again.world, loaded),
        unblessed + 7.0,
        "what the effect holds is held on"
    );
    assert_eq!(
        again.count(loaded, "mark"),
        1,
        "and it is not applied again"
    );
    let stands = again.world.get::<Position>(loaded).expect("a position").pos;
    assert!(stands.distance_to(place.at) <= 1.5, "stands at {stands:?}");
}

#[test]
fn what_runs_on_the_clock_ran_while_a_saved_character_was_away_and_its_effects_waited() {
    let mut forest = returning_to("forest");
    let content = forest.world.resource::<Content>().clone();
    let start = Place::ground(forest.id::<AreaDef>("forest"), Pos::new(4.0, 4.0));
    let blessed = forest.id::<StatusEffectDef>("blessed");
    let guard = forest.id::<SkillDef>("guard");
    let snapshot = CharacterSnapshot {
        statuses: vec![SnapshotStatus {
            effect: blessed,
            power: 7.0,
            ago: Seconds(30.0),
            left: Some(Seconds(60.0)),
            running: Some(RunningStatus {
                beats: vec![SnapshotBeat {
                    every: Seconds(2.0),
                    next_in: Seconds(1.0),
                }],
                traits: Vec::new(),
            }),
        }]
        .into(),
        ..tess(&content, start)
    };
    let now = forest.world.resource::<WallClock>().now;
    let away = Seconds(250.0);

    let back = forest.join_as(
        1,
        JoinAs {
            snapshot,
            start,
            origin: JoinOrigin::Saved {
                saved: testkit::saved_as(),
                at: now.before(away),
                told: Vec::new(),
            },
        },
    );
    forest.run(1.5);
    let world = &forest.world;

    let ready = world
        .get::<Cooldowns>(back)
        .and_then(|cooldowns| cooldowns.ready_at(guard))
        .expect("a cooldown");
    let wave = forest.id::<TerminalCommandDef>("wave");
    let command_left = world
        .get::<CommandCooldowns>(back)
        .and_then(|cooldowns| cooldowns.left(wave, now));
    assert_eq!(
        (ready, command_left),
        (now.after(Seconds(50.0)), Some(Seconds(50.0))),
        "250 of its 300 seconds are served, a skill's and a command's alike"
    );
    let log = world.get::<QuestLog>(back).expect("quest log");
    let errand = log
        .active(forest.id::<QuestDef>("errand"))
        .expect("on the errand");
    assert_eq!(errand.deadline, Some(now.after(Seconds(650.0))));
    assert!(!memory::set_within(
        world,
        back,
        forest.id::<MemoryDef>("taunted"),
        Seconds(200.0)
    ));
    let held = world
        .get::<Statuses>(back)
        .and_then(|statuses| statuses.get(blessed).copied())
        .expect("the effect");
    assert_eq!(
        held.until,
        Some(now.after(Seconds(60.0))),
        "it has all it had left"
    );
    assert_eq!(
        forest.count(back, "beat"),
        1,
        "and bites when it would have"
    );
    assert_eq!(forest.count(back, "mark"), 0, "without being applied again");
}

#[test]
fn what_a_running_status_holds_is_saved_and_read_back_to_the_byte() {
    let mut village = returning_to("village");
    let content = village.world.resource::<Content>().clone();
    let start = content.built::<GameSettings>().start;
    let staged = |snapshot| JoinAs {
        snapshot,
        start,
        origin: JoinOrigin::Staged,
    };
    let player = village.join_as(1, staged(tess(&content, start)));
    let armored = village.id::<StatusEffectDef>("armored");
    status::apply(&mut village.world, player, armored, 7.0, None);
    village.run(0.5);

    let saves = ContentScope::saves(&content);
    let held_by = |sim: &Sim, who: Entity| {
        let snapshot = CharacterSnapshot::of_live(&sim.world, who).expect("a character");
        let running = snapshot
            .statuses
            .iter()
            .find(|held| held.effect == armored)
            .and_then(|held| held.running.clone())
            .expect("the status is running");
        with_content(saves.clone(), || serde_json::to_string(&running))
            .0
            .expect("what it holds is written")
    };
    let written = held_by(&village, player);
    assert_eq!(
        written,
        concat!(
            r#"{"traits":[{"ward":{"category":"debuff"}},"#,
            r#"{"ward":{"effect":"blessed.status_effect.json"}},"#,
            r#"{"boost":{"stat":"armor","by":{"points":7.0}}},"#,
            r#"{"boost":{"stat":"movement_speed","by":{"share":0.25}}},"#,
            r#"{"resistance":{"damage":null,"by":{"part":0.5},"when":4503141345043229333}}]}"#,
        )
    );
    let running = with_content(saves.clone(), || {
        serde_json::from_str::<RunningStatus>(&written)
    })
    .0
    .expect("and read back");

    let mut snapshot = tess(&content, start);
    snapshot.statuses = vec![SnapshotStatus {
        effect: armored,
        power: 7.0,
        ago: Seconds(0.5),
        left: None,
        running: Some(running),
    }]
    .into();
    let mut again = returning_to("village");
    let back = again.join_as(1, staged(snapshot));
    again.run(0.5);
    assert_eq!(held_by(&again, back), written, "held on as it was saved");
}

/// A game changes while a character is played in it: a server of what it has become takes the
/// character as it stands, with what it holds by whatever name that goes now, and without what is
/// gone.
#[test]
fn a_character_asked_for_as_it_stands_is_played_on_in_the_game_as_it_has_become() {
    let gold = json!({ "category": "material", "stack": 1000 });
    let material = json!({ "category": "material" });
    let game = || {
        Game::new()
            .area("village", &Map::open(9, 9), json!([]))
            .area("forest", &Map::open(9, 9), json!([]))
            .hero("village", 4.0, 4.0)
    };
    let was = game()
        .item("gold", gold.clone())
        .item("bone", material.clone())
        .item("tusk", material.clone())
        .load();
    let mut renamed = gold;
    renamed["id"] = json!(path("item", "gold"));
    let now = game().item("coin", renamed).item("tusk", material).load();

    let mut sim = serving(was.clone(), "forest");
    let start = Place::ground(id(&was, "forest"), Pos::new(6.0, 4.0));
    let mut snapshot = CharacterSnapshot::of_class(&was, "Tess", id(&was, "hero"));
    snapshot.bag = vec![
        BagEntry::of(0, ItemStack::new(id(&was, "bone"), 1)),
        BagEntry::of(2, ItemStack::new(id(&was, "gold"), 20)),
        BagEntry::of(3, ItemStack::new(id(&was, "tusk"), 1)),
    ]
    .into();
    let player = sim.join_as(
        1,
        JoinAs {
            snapshot,
            start,
            origin: JoinOrigin::Staged,
        },
    );
    let stood = sim.world.get::<Position>(player).expect("a position").pos;
    let standing = StandingCharacter::of(&sim.world, ClientId(1)).expect("a character");
    let answered = with_content(ContentScope::of(&was), || serde_json::to_string(&standing))
        .0
        .expect("written");

    let names = GameNames::of(&was);
    let carried = StandingCharacter::read(&answered, &names)
        .expect("read")
        .carried(&names, &now, testkit::off())
        .expect("carried over");

    assert_eq!(carried.left_out, ["bone"]);
    assert_eq!(carried.inside, None);
    let request = TestCharacterRequest {
        test_character: carried.character,
        start: None,
    };
    let join_as = request
        .staged(&now, testkit::off())
        .expect("a server of the game takes it");
    assert_eq!(join_as.start.area, id(&now, "forest"));
    assert_eq!(join_as.start.at, stood);
    assert_eq!(
        join_as.snapshot.bag.to_vec(),
        [
            BagEntry::of(0, ItemStack::new(id(&now, "coin"), 20)),
            BagEntry::of(1, ItemStack::new(id(&now, "tusk"), 1)),
        ]
    );
}

/// A character of a client's own making may say a status has less than no time left.
#[test]
fn a_status_a_character_is_brought_under_with_no_time_left_does_nothing_for_it() {
    for left in [0.0, -5.0, f32::MIN] {
        let mut sim = returning_to("forest");
        let content = sim.world.resource::<Content>().clone();
        let start = Place::ground(sim.id::<AreaDef>("forest"), Pos::new(4.0, 4.0));
        let brought = |statuses| TestCharacterRequest {
            test_character: TestCharacterDef {
                statuses,
                ..TestCharacterDef::beginning(&content, id::<ClassDef>(&content, "hero"))
            },
            start: Some(start),
        };
        let over = ["blessed", "armored"].map(|name| StartsUnder {
            status: id(&content, name),
            power: 7.0,
            left: Some(Seconds(left)),
        });
        let plain = brought(Vec::new())
            .staged(&content, testkit::off())
            .expect("taken");
        let under = brought(over.to_vec())
            .staged(&content, testkit::off())
            .expect("taken");
        let (plain, under) = (sim.join_as(1, plain), sim.join_as(2, under));
        let stats = |sim: &Sim, character| {
            [
                StatKind::Armor,
                StatKind::MovementSpeed,
                StatKind::MaxHealth,
            ]
            .map(|kind| stat::effective(&sim.world, character, kind))
        };

        sim.tick();
        for name in ["blessed", "armored"] {
            assert!(
                !status::has(&sim.world, under, id(&content, name)),
                "{name} with {left} s left"
            );
        }
        assert_eq!(stats(&sim, under), stats(&sim, plain), "{left} s left");
        sim.run(5.0);
        assert_eq!(sim.count(under, "mark"), 0, "{left} s left: applied");
        assert_eq!(sim.count(under, "beat"), 0, "{left} s left: its interval");
        assert_eq!(stats(&sim, under), stats(&sim, plain), "{left} s left");
    }
}

/// Everything `character` is, as it would cross to another world.
fn state(sim: &Sim, character: Entity) -> CharacterState {
    let rises = sim
        .world
        .get::<SpawnPoint>(character)
        .expect("a spawn point");
    CharacterState::of(&sim.world, character, rises.0).expect("a character")
}

fn returning_to(area: &str) -> Sim {
    let content = Game::new()
        .area("village", &Map::open(9, 9), json!([]))
        .area("forest", &Map::open(9, 9), json!([]))
        .hero("village", 4.0, 4.0)
        .item("gold", json!({ "category": "material", "stack": 1000 }))
        .item("tusk", json!({ "category": "material", "stack": 50 }))
        .item("bone", json!({ "category": "material" }))
        .stance("shield", "off_hand")
        .equipment("shield", json!({ "stance": "shield" }))
        .npc("chief", 60.0, json!({}))
        .quest(
            "errand",
            json!({
                "name": "An errand",
                "category": "Errands",
                "blurb": "Bring five tusks, and the chief down.",
                "goals": [
                    { "bring": { "item": "tusk.item.json", "count": 5, "takes": false } },
                    { "defeat": { "npc": "chief.npc.json" } },
                ],
                "hand_over": "Done.",
            }),
        )
        .quest(
            "letter",
            json!({
                "name": "A letter",
                "category": "Errands",
                "blurb": "Hold on to this.",
                "goals": [{ "bring": { "item": "bone.item.json", "takes": false } }],
                "hand_over": "Here.",
            }),
        )
        .row(
            "shop",
            "wares",
            json!({
                "mark": testkit::mark("merchant"),
                "buys_back": 3,
                "name": "Wares",
                "sells": [
                    {
                        "item": "bone.item.json",
                        "price": [{ "item": "gold.item.json", "count": 2 }],
                    },
                    {
                        "item": "tusk.item.json",
                        "price": [{ "item": "gold.item.json", "count": 3 }],
                        "stock": 3,
                        "restock": 600.0,
                    },
                ],
            }),
        )
        .mark("merchant")
        .memory("taunted", "never")
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([
                { "key": "guard", "skill": "guard.skill.json", "at": [0.0, -0.428571] },
                { "key": "punch", "skill": "punch.skill.json", "at": [0.5, -0.428571] },
            ]);
            hero["xp"] = json!([0]);
            hero["skill_points"] = json!([2]);
        })
        .row(
            "skill",
            "guard",
            json!({
                "name": "Guard",
                "icon": "icons/hero.png",
                "target": "self",
                "points": [1],
                "cooldown": 600.0,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "heal": { "amount": 1.0, "who": told("target") } },
                ])),
            }),
        )
        .row(
            "command",
            "wave",
            json!({
                "cooldown": 600.0,
                "script": chain(json!({ "when_sent": {} }), json!([
                    { "heal": { "amount": 1.0, "who": { "type": "sender" } } },
                ])),
            }),
        )
        .row(
            "skill",
            "punch",
            json!({
                "name": "Punch",
                "icon": "icons/hero.png",
                "target": "enemy",
                "points": [1],
                "basic_attack": true,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "damage": { "type": "none", "amount": 1.0, "who": told("target") } },
                ])),
            }),
        )
        .item("mark", json!({ "category": "material", "stack": 50 }))
        .item("beat", json!({ "category": "material", "stack": 50 }))
        .status(
            "blessed",
            json!({
                "name": "Blessed",
                "icon": "icons/hero.png",
                "kind": "buff",
                "while_active": [
                    { "boost": { "stat": "max_health", "by": { "type": "own", "own": "power" } } },
                ],
                "script": script(json!({
                    "when_started": { "when_started": {}, "to": { "next": "give" } },
                    "every": { "every": { "seconds": 2.0 }, "to": { "next": "give_2" } },
                    "give": { "give": { "item": "mark.item.json", "who": { "type": "bearer" } } },
                    "give_2": { "give": { "item": "beat.item.json", "who": { "type": "bearer" } } },
                })),
            }),
        )
        .status(
            "armored",
            json!({
                "name": "Armored",
                "icon": "icons/hero.png",
                "kind": "buff",
                "while_active": [
                    { "ward": { "statuses": { "harmful": true } } },
                    { "ward": { "statuses": { "status": "blessed.status_effect.json" } } },
                    { "boost": { "stat": "armor", "by": { "type": "own", "own": "power" } } },
                    { "boost": { "stat": "movement_speed", "by": 0.25, "share": true } },
                    { "resist": {
                        "by": 0.5,
                        "when": { "type": "is", "value": "blow", "is": "skill" },
                        "id": "armored_holds.script.json#hold_out",
                    } },
                ],
            }),
        )
        .load();
    serving(content, area)
}

// A snapshot counts its times back from now, which needs a clock well past zero, and its stats
// hold only for a mortal character.
fn serving(content: Content, area: &str) -> Sim {
    let mut sim = Sim::new(content);
    sim.serve(area)
        .add(status::expire)
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(engine::core::script::run::FlowRunner::default());
    engine::systems::spawn_scripts(&mut sim.world);
    sim.world.insert_resource(WallClock {
        now: UnixMillis(1_000_000_000),
        reset: UtcHour::MIDNIGHT,
    });
    sim.world.insert_resource(SpawnRules {
        policy: SpawnPolicy::Map,
        immortal: false,
    });
    sim
}

#[test]
fn a_new_character_has_all_the_health_and_mana_its_level_and_what_it_wears_give_it() {
    let content = Game::new()
        .area("yard", &Map::open(9, 9), json!([]))
        .hero("yard", 4.0, 4.0)
        .edit_settings(|settings| {
            settings["player"]["stats"]["max_health"] = json!(30.0);
            settings["player"]["stats"]["max_mana"] = json!(20.0);
        })
        .sword()
        .edit("item", "sword", |sword| {
            sword["while_active"] = json!([{ "boost": { "stat": "max_health", "by": 4.0 } }])
        })
        .edit("class", "hero", |hero| {
            hero["stats"] = json!({ "max_health": 5.0, "max_mana": 3.0 });
            hero["starting_items"] = json!([path("item", "sword")]);
        })
        .load();
    let mut sim = serving(content, "yard");
    sim.plan(stat::SettleVitals::default());
    let character = sim.sign_in(1, "Wynn", None);
    sim.run(0.1);
    let held = Vital::BOTH.map(|vital| stat::current(&sim.world, character, vital));
    assert_eq!(held, [39.0, 23.0]);
}

/// A character with every part of one filled. It names each field, so a part added to a
/// character is a part these tests fill.
fn tess(content: &Content, start: Place) -> CharacterSnapshot {
    CharacterSnapshot {
        name: "Tess".to_owned(),
        class: id(content, "hero"),
        appearance: SavedLook::of(content, &Appearance::of(id(content, "hero"))),
        xp: 60,
        skills: vec![
            SnapshotSkill {
                node: NodeKey("guard".to_owned()),
                rank: Rank::FIRST,
            },
            SnapshotSkill {
                node: NodeKey("punch".to_owned()),
                rank: Rank::FIRST,
            },
        ],
        recipe_masteries: SavedList::default(),
        hotbar: vec![SnapshotSlot {
            slot: HotbarSlot(2),
            entry: HotbarEntry::Skill(id(content, "guard")),
        }]
        .into(),
        basic_attack: Some(id(content, "punch")),
        stats: Stats(BTreeMap::from([(StatKind::Damage, 9.0)])),
        bag: vec![
            BagEntry::of(0, ItemStack::new(id(content, "tusk"), 5)),
            BagEntry::of(3, ItemStack::new(id(content, "gold"), 20)),
        ]
        .into(),
        equipped: vec![id(content, "shield")].into(),
        known_areas: vec![id(content, "village"), id(content, "forest")].into(),
        quests: vec![
            SnapshotQuest {
                progress: vec![0, 1],
                left: Some(Seconds(900.0)),
                dry_kills: 3,
                told_ready: true,
                ..SnapshotQuest::of(id(content, "errand"), QuestState::Active)
            },
            SnapshotQuest {
                days_ago: 2,
                resets_in: Some(Seconds(1200.0)),
                offered_again: true,
                ..SnapshotQuest::of(id(content, "letter"), QuestState::Completed)
            },
        ]
        .into(),
        tracked_quests: None,
        memories: vec![SnapshotMemory {
            memory: id(content, "taunted"),
            value: MemoryValue::Bool(true),
            ago: Seconds(10.0),
        }]
        .into(),
        lines_heard: vec![HeardLine {
            script: "npc/crier".to_owned(),
            node: "news".to_owned(),
        }],
        shops: vec![SnapshotShop {
            shop: id(content, "wares"),
            stock: vec![ShopStock {
                ware: 1,
                left: 2,
                restocks_in: Seconds(400.0),
            }],
            sales: vec![sale(content)],
        }]
        .into(),
        history: vec![SnapshotRecord {
            ago: Seconds(5.0),
            entry: HistoryEntry::of(HistoryTopic::Talk, hello()),
        }],
        statuses: SavedList::default(),
        cooldowns: vec![SnapshotCooldown {
            skill: id(content, "guard"),
            left: Seconds(300.0),
        }]
        .into(),
        command_cooldowns: vec![SnapshotCommandCooldown {
            command: id(content, "wave"),
            left: Seconds(300.0),
        }]
        .into(),
        instance_cooldowns: vec![SnapshotInstanceCooldown {
            area: id(content, "forest"),
            left: Seconds(900.0),
        }]
        .into(),
        rises_at: None,
        start: CharacterStart::At(start),
    }
}

fn hello() -> LineText {
    LineText::plain("Hello")
}

fn sale(content: &Content) -> Sale {
    Sale {
        item: id::<ItemDef>(content, "bone"),
        count: 2,
        paid: vec![ItemStack::new(id(content, "gold"), 4)],
    }
}

fn id<Row: ContentFile>(content: &Content, key: &str) -> ContentId<Row> {
    content
        .declared::<Row>(key)
        .unwrap_or_else(|| panic!("no {} row `{key}`", Row::TABLE))
}
