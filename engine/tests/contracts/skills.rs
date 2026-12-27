use bevy_ecs::prelude::*;
use engine::core::math::{Offset, Pos};
use engine::core::script::Value as Held;
use engine::core::time::{UnixMillis, WallClock};
use engine::core::units::{MeterPos, Meters, Seconds};
use engine::systems::actor::playing::Playing;
use engine::systems::actor::stance::HandIndex;
use engine::systems::area::AreaDef;
use engine::systems::area::vfx;
use engine::systems::class::{self, NodeKey, SkillPoints};
use engine::systems::combat::{self, AttackRequest, Attitude};
use engine::systems::equipment::{self, Equipment, EquipmentPlace, UnequipRequest};
use engine::systems::item::{self, DropItemRequest, ItemDef, UseItemRequest};
use engine::systems::memory::told::ToldMemories;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::{self, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::quest::{FinishedQuest, QuestDef, QuestLog, QuestResult};
use engine::systems::skill::{
    self, AssignBasicAttackRequest, AssignHotbarRequest, BasicAttack, BasicAttackPick, Hotbar,
    HotbarEntry, HotbarSlot, LearnSkillsRequest, Learned, Rank, ResetAnswerRequest, ResetPrompt,
    SkillAim, SkillDef, SkillId, UseSkillRequest,
};
use engine::systems::stat::{self, StatKind, Stats, Vital};
use engine::systems::{actor, insert_content, reach};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, path, script, sent, told};

#[test]
fn learning_takes_the_whole_plan_or_nothing() {
    let (mut sim, player) = yard();

    request(&mut sim, learn(&[("cleave", 1), ("guard", 1)]));
    assert_eq!(sim.world.get::<Learned>(player), Some(&Learned::default()));
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("skill points"))
    );

    request(&mut sim, learn(&[("cleave", 1)]));
    assert_eq!(learned(&sim, player, "cleave"), Rank(1));
    assert_eq!(class::points_to_spend(&sim.world, player), SkillPoints(0));

    class::grant_xp(&mut sim.world, player, 30);
    sim.run(0.5);
    assert_eq!(class::points_to_spend(&sim.world, player), SkillPoints(1));
    request(&mut sim, learn(&[("second_wind", 1)]));
    assert_eq!(learned(&sim, player, "second_wind"), Rank(0));
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("Guard rank 1"))
    );

    request(&mut sim, learn(&[("cleave", 2)]));
    assert_eq!(learned(&sim, player, "cleave"), Rank(2));
    assert_eq!(class::points_to_spend(&sim.world, player), SkillPoints(0));
}

/// Each requirement of a skill keeps it from being learned until it holds, and is what the player
/// is told they lack.
#[test]
fn a_skill_is_learned_once_all_it_requires_holds() {
    let (mut sim, player) = yard_with(|game| {
        let counted = json!({ "name": "favour", "holds": "integer" });
        game.mark("quest_offered")
            .memory("initiated", "never")
            .row("memories", "favour", counted)
            .quest(
                "errand",
                json!({
                    "name": "Errand",
                    "blurb": "Run it.",
                    "goals": [{ "bring": { "item": "potion.item.json" } }],
                    "hand_over": "Thanks.",
                }),
            )
            .edit("class", "hero", |hero| {
                hero["xp"] = json!([0, 30, 60]);
                hero["skill_points"] = json!([1, 1, 1]);
                hero["stats"] = json!({ "max_mana": [0.0, 0.0, 1.0] });
                hero["tree"][0]["requires"] = json!([
                    { "level": { "reached": 2 } },
                    { "stat": { "stat": "max_mana", "number": 5 } },
                    { "quest_done": { "quest": "errand.quest.json" } },
                    { "memory": { "memory": "initiated" } },
                    { "memory": { "memory": "favour", "is": "exactly", "number": 3 } },
                    { "carries": { "item": "potion.item.json", "count": 2 } },
                ]);
            })
    });
    let refused = |sim: &mut Sim, needs: &str| {
        request(sim, learn(&[("cleave", 1)]));
        assert_eq!(learned(sim, player, "cleave"), Rank(0), "without {needs}");
        let said = sim.errors(1);
        assert!(
            said.iter().any(|text| text.contains(needs)),
            "{needs}: {said:?}"
        );
    };

    refused(&mut sim, "Level 2");
    class::grant_xp(&mut sim.world, player, 30);
    refused(&mut sim, "5 ");
    class::grant_xp(&mut sim.world, player, 30);
    refused(&mut sim, "Errand");
    let finished = FinishedQuest {
        quest: sim.id::<QuestDef>("errand"),
        result: QuestResult::Completed,
        day: sim.world.resource::<WallClock>().day(),
        resets_at: None,
        offered_again: false,
    };
    let mut log = sim.world.get_mut::<QuestLog>(player).expect("a log");
    log.finished.push(finished);
    refused(&mut sim, "initiated");
    let initiated = sim.id::<MemoryDef>("initiated");
    memory::set(&mut sim.world, player, initiated, Held::Bool(true));
    refused(&mut sim, "favour is 3");
    let favour = sim.id::<MemoryDef>("favour");
    memory::set(&mut sim.world, player, favour, Held::Int(4));
    refused(&mut sim, "favour is 3");
    memory::set(&mut sim.world, player, favour, Held::Int(3));
    refused(&mut sim, "2 ");
    sim.give(player, "potion", 2);
    request(&mut sim, learn(&[("cleave", 1)]));
    assert_eq!(learned(&sim, player, "cleave"), Rank(1));
}

/// A card on a player's own client marks a requirement met exactly when the server holds it to be,
/// and the client learns nothing else the game remembers of the character.
#[test]
fn a_players_client_knows_which_memories_its_cards_ask_for_it_holds() {
    let (mut sim, player) = yard_with(|game| {
        game.memory("initiated", "never")
            .memory("blessed", "daily")
            .memory("rested", "never")
            .memory("watched", "never")
            .edit("class", "hero", |hero| {
                hero["tree"][0]["requires"] = json!([
                    { "memory": { "memory": "initiated" } },
                    { "memory": { "memory": "blessed" } },
                ]);
            })
            .edit("skill", "guard", |guard| {
                guard["requires"] =
                    json!({ "type": "remembered_within", "memory": "rested", "seconds": 60 });
            })
    });
    sim.add(memory::told::tell);
    let [initiated, blessed, rested, watched] =
        ["initiated", "blessed", "rested", "watched"].map(|name| sim.id::<MemoryDef>(name));
    let told = |sim: &mut Sim| {
        sim.tick();
        let shown = sent(sim.world.get::<ToldMemories>(player).expect("told"));
        let mut client = World::new();
        insert_content(&mut client, sim.content());
        client.insert_resource(*sim.world.resource::<WallClock>());
        let me = client.spawn(shown).id();
        let holds = |memory| memory::get(&client, me, memory).truthy();
        let lately = memory::set_within(&client, me, rested, Seconds(60.0));
        assert!(!holds(watched), "nothing the player is shown asks about it");
        (holds(initiated), holds(blessed), lately)
    };

    assert_eq!(told(&mut sim), (false, false, false));
    for memory in [initiated, blessed, rested, watched] {
        memory::set(&mut sim.world, player, memory, Held::Bool(true));
    }
    assert_eq!(told(&mut sim), (true, true, true));
    sim.world.resource_mut::<WallClock>().now = UnixMillis(24 * 3_600_000);
    assert_eq!(told(&mut sim), (true, false, false), "the next day");
    memory::forget(&mut sim.world, player, initiated);
    assert_eq!(told(&mut sim), (false, false, false));
}

#[test]
fn a_slot_takes_only_what_you_have_and_keeps_it_when_it_goes() {
    let (mut sim, player) = yard();
    let potion = HotbarEntry::Item(sim.id::<ItemDef>("potion"));
    let cleave = skill_entry(&sim, "cleave");
    let strike = skill_entry(&sim, "strike");

    request(&mut sim, assign(0, cleave));
    request(&mut sim, assign(1, potion));
    assert_eq!(sim.world.get::<Hotbar>(player), Some(&Hotbar::default()));
    assert_eq!(sim.errors(1).len(), 2);

    sim.give(player, "potion", 1);
    request(&mut sim, assign(0, strike));
    request(&mut sim, assign(1, potion));
    let bar = sim.world.get::<Hotbar>(player).expect("hotbar");
    assert_eq!(bar.entry(HotbarSlot(0)), strike);
    assert_eq!(bar.entry(HotbarSlot(1)), potion);

    request(
        &mut sim,
        UnequipRequest {
            slot: EquipmentPlace::Hand(HandIndex::MAIN),
            into: None,
        },
    );
    assert_eq!(
        sim.world
            .get::<Hotbar>(player)
            .map(|bar| bar.entry(HotbarSlot(0))),
        Some(strike)
    );
    assert_eq!(
        sim.world.get::<BasicAttack>(player),
        Some(&BasicAttack(None))
    );

    let sword = sim.slot_of(player, "sword");
    request(&mut sim, UseItemRequest { slot: sword });
    assert_eq!(
        basic_attack(&sim, player),
        Some(sim.id::<SkillDef>("strike"))
    );

    sim.give(player, "potion", 1);
    request(&mut sim, assign(3, potion));
    request(&mut sim, assign(2, strike));
    let bar = sim.world.get::<Hotbar>(player).expect("hotbar").clone();
    assert_eq!(
        (bar.entry(HotbarSlot(1)), bar.entry(HotbarSlot(3))),
        (HotbarEntry::Empty, potion),
        "slotting what the bar already holds moves it"
    );
    assert_eq!(bar.entry(HotbarSlot(0)), HotbarEntry::Empty);
    assert_eq!(bar.entry(HotbarSlot(2)), strike);
    request(&mut sim, assign(2, potion));
    request(&mut sim, assign(3, strike));
    let bar = sim.world.get::<Hotbar>(player).expect("hotbar");
    assert_eq!(bar.entry(HotbarSlot(2)), potion);
    assert_eq!(bar.entry(HotbarSlot(3)), strike);
}

#[test]
fn a_fresh_fighters_strike_fills_the_basic_attack_slot_which_accepts_only_known_flagged_skills() {
    let (mut sim, player) = yard();
    let strike = sim.id::<SkillDef>("strike");
    let cleave = sim.id::<SkillDef>("cleave");
    assert_eq!(basic_attack(&sim, player), Some(strike));
    assert_eq!(sim.world.get::<Hotbar>(player), Some(&Hotbar::default()));
    assert_eq!(sim.world.get::<Learned>(player), Some(&Learned::default()));
    assert_eq!(class::points_to_spend(&sim.world, player), SkillPoints(1));

    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Skill(cleave),
        },
    );
    assert_eq!(basic_attack(&sim, player), Some(strike));

    request(&mut sim, learn(&[("cleave", 1)]));
    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Skill(cleave),
        },
    );
    assert_eq!(learned(&sim, player, "cleave"), Rank(1));
    assert_eq!(basic_attack(&sim, player), Some(strike));
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("basic attack"))
    );

    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Empty,
        },
    );
    assert_eq!(basic_attack(&sim, player), None);
}

#[test]
fn a_weapon_put_in_the_basic_attack_slot_is_worn_and_lends_its_attack() {
    let (mut sim, player) = yard();
    let strike = sim.id::<SkillDef>("strike");
    let sword = sim.id::<ItemDef>("sword");
    let weapon = |sim: &Sim| {
        sim.world.get::<Equipment>(player).and_then(|equipment| {
            equipment
                .slots
                .get(&EquipmentPlace::Hand(HandIndex::MAIN))
                .copied()
        })
    };

    request(
        &mut sim,
        UnequipRequest {
            slot: EquipmentPlace::Hand(HandIndex::MAIN),
            into: None,
        },
    );
    assert_eq!(basic_attack(&sim, player), None);

    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Weapon(sword),
        },
    );
    assert_eq!(basic_attack(&sim, player), Some(strike));
    assert_eq!(weapon(&sim), Some(sword));
    assert!(sim.errors(1).is_empty());

    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Empty,
        },
    );
    let dummy = dummy(&mut sim, player, Offset::new(1.0, 0.0));
    let full = stat::effective(&sim.world, dummy, StatKind::Health);
    request(&mut sim, AttackRequest { target: dummy });
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text == "Nothing to attack with"),
        "an empty basic attack slot says so on a click"
    );
    assert_eq!(stat::effective(&sim.world, dummy, StatKind::Health), full);
    sim.forget_notified();
    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Weapon(sword),
        },
    );
    assert_eq!(basic_attack(&sim, player), Some(strike));
    assert!(sim.errors(1).is_empty());

    sim.give(player, "potion", 1);
    let potion = sim.id::<ItemDef>("potion");
    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Weapon(potion),
        },
    );
    assert_eq!(basic_attack(&sim, player), Some(strike));
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("no basic attack"))
    );

    request(
        &mut sim,
        UnequipRequest {
            slot: EquipmentPlace::Hand(HandIndex::MAIN),
            into: None,
        },
    );
    sim.world
        .get_mut::<Stats>(player)
        .expect("stats")
        .0
        .insert(StatKind::Health, 0.0);
    assert!(stat::is_dead(&sim.world, player));
    request(
        &mut sim,
        AssignBasicAttackRequest {
            pick: BasicAttackPick::Weapon(sword),
        },
    );
    assert_eq!(
        weapon(&sim),
        None,
        "a fallen player puts no weapon on through the slot, as through any other way"
    );
}

#[test]
fn a_weapon_worn_mid_fight_carries_the_attack_on_with_its_own() {
    let (mut sim, player) = yard();
    let dummy = dummy(&mut sim, player, Offset::new(1.0, 0.0));
    let full = stat::effective(&sim.world, dummy, StatKind::Health);
    request(&mut sim, AttackRequest { target: dummy });
    assert!(sim.run_until(5.0, |world| {
        stat::effective(world, dummy, StatKind::Health) < full
    }));

    sim.give(player, "wand", 1);
    let wand = sim.slot_of(player, "wand");
    request(&mut sim, UseItemRequest { slot: wand });
    assert_eq!(basic_attack(&sim, player), Some(sim.id::<SkillDef>("zap")));
    stat::drain(&mut sim.world, player, Vital::Mana, 2.0);
    let mana = stat::current(&sim.world, player, Vital::Mana);
    assert!(sim.run_until(5.0, |world| {
        stat::current(world, player, Vital::Mana) > mana
    }));
}

#[test]
fn clicking_another_player_does_nothing_hostile() {
    let (mut sim, player) = yard();
    let other = sim.join(2);
    let full = stat::effective(&sim.world, other, StatKind::Health);
    let strike = sim.id::<SkillDef>("strike");

    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: other });
    sim.send(
        conn,
        UseSkillRequest {
            skill: strike,
            aim: SkillAim::Actor(other),
        },
    );
    sim.run(0.5);

    assert_eq!(reach::attacking(&sim.world, player), None);
    assert_eq!(stat::effective(&sim.world, other, StatKind::Health), full);
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("can't target"))
    );
}

#[test]
fn an_area_skill_lands_where_its_targeting_lays_it_and_cools_down() {
    // A melee area is laid where its user stands, however far off the click: only the way
    // to it counts.
    let (mut sim, player) = yard();
    request(&mut sim, learn(&[("cleave", 1)]));
    let near = dummy(&mut sim, player, Offset::new(1.2, 0.0));
    let far = dummy(&mut sim, player, Offset::new(4.0, 0.0));
    let full = stat::effective(&sim.world, near, StatKind::Health);
    let stood = position(&sim.world, player).expect("the player");
    let cleave = sim.id::<SkillDef>("cleave");

    use_skill(
        &mut sim,
        cleave,
        SkillAim::Point((stood + Offset::new(9.0, 0.0)).into()),
    );
    assert!(sim.run_until(2.0, |world| {
        stat::effective(world, near, StatKind::Health) < full
    }));
    let struck = stat::effective(&sim.world, near, StatKind::Health);
    assert_eq!(stat::effective(&sim.world, far, StatKind::Health), full);
    assert_eq!(position(&sim.world, player), Some(stood));

    use_skill(
        &mut sim,
        cleave,
        SkillAim::Point((stood + Offset::new(9.0, 0.0)).into()),
    );
    sim.run(0.5);
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("cooling down"))
    );
    assert_eq!(stat::effective(&sim.world, near, StatKind::Health), struck);

    // A ranged area walks its user into range, lies centred on the point, and lands on the
    // nearest the point first.
    let (mut sim, player) = yard();
    class::grant_xp(&mut sim.world, player, 30);
    request(&mut sim, learn(&[("sweep", 1)]));
    let point = position(&sim.world, player).expect("the player") + Offset::new(7.0, 0.0);
    let behind = dummy(&mut sim, player, Offset::new(6.2, 0.0));
    let beyond = dummy(&mut sim, player, Offset::new(7.9, 0.0));
    let full = stat::effective(&sim.world, behind, StatKind::Health);
    let sweep = sim.id::<SkillDef>("sweep");

    use_skill(&mut sim, sweep, SkillAim::Point(point.into()));
    assert!(sim.run_until(10.0, |world| {
        stat::effective(world, behind, StatKind::Health) < full
    }));
    assert_eq!(stat::effective(&sim.world, beyond, StatKind::Health), full);
    let used_from = position(&sim.world, player).expect("the player");
    assert!(used_from.distance(point) <= Meters(2.0));
}

#[test]
fn a_skill_needs_its_cost_in_items_and_in_mana_and_takes_both_on_use() {
    let (mut sim, player) = yard();
    request(&mut sim, learn(&[("throw_knife", 1)]));
    let dummy = dummy(&mut sim, player, Offset::new(2.0, 0.0));
    let health = |sim: &Sim| stat::effective(&sim.world, dummy, StatKind::Health);
    let mana = |sim: &Sim| stat::current(&sim.world, player, Vital::Mana);
    let full = health(&sim);
    let throw = sim.id::<SkillDef>("throw_knife");

    use_skill(&mut sim, throw, SkillAim::Actor(dummy));
    sim.run(0.5);
    assert!(sim.errors(1).iter().any(|text| text.contains("knife")));
    assert_eq!(health(&sim), full);

    sim.give(player, "knife", 2);
    use_skill(&mut sim, throw, SkillAim::Actor(dummy));
    assert!(sim.run_until(10.0, |world| {
        stat::effective(world, dummy, StatKind::Health) < full
    }));
    assert_eq!(sim.count(player, "knife"), 1);
    assert_eq!(mana(&sim), 0.0, "the mana a use takes goes with the knife");
    assert!(
        stat::stands(&sim.world, player),
        "and running out of mana fells no one"
    );

    let struck = health(&sim);
    sim.run(2.5);
    use_skill(&mut sim, throw, SkillAim::Actor(dummy));
    sim.run(0.5);
    assert!(sim.errors(1).iter().any(|text| text.contains("mana")));
    assert_eq!(health(&sim), struck, "no mana, no throw");
    assert_eq!(sim.count(player, "knife"), 1, "and nothing spent on it");

    sim.give(player, "potion", 1);
    let slot = sim.slot_of(player, "potion");
    request(&mut sim, UseItemRequest { slot });
    assert_eq!(mana(&sim), 4.0, "mana is restored up to its maximum");
    use_skill(&mut sim, throw, SkillAim::Actor(dummy));
    assert!(sim.run_until(10.0, |world| {
        stat::effective(world, dummy, StatKind::Health) < struck
    }));
    assert_eq!(mana(&sim), 0.0);
}

#[test]
fn a_skill_asking_for_equipment_categories_is_used_only_with_one_of_them_equipped() {
    let (mut sim, player) = yard();
    request(&mut sim, learn(&[("lunge", 1)]));
    let dummy = dummy(&mut sim, player, Offset::new(1.0, 0.0));
    let health = |sim: &Sim| stat::effective(&sim.world, dummy, StatKind::Health);
    let full = health(&sim);
    let lunge = sim.id::<SkillDef>("lunge");

    use_skill(&mut sim, lunge, SkillAim::Actor(dummy));
    sim.run(0.5);
    assert!(
        sim.errors(1)
            .iter()
            .any(|text| text.contains("blade or spear")),
        "a sword of another category is not enough, and the refusal names every category that is"
    );
    assert_eq!(health(&sim), full);

    sim.give(player, "pike", 1);
    let pike = sim.id::<ItemDef>("pike");
    equipment::equip_from_bag(&mut sim.world, player, pike).expect("the pike is worn");
    use_skill(&mut sim, lunge, SkillAim::Actor(dummy));
    assert!(
        sim.run_until(10.0, |world| stat::effective(
            world,
            dummy,
            StatKind::Health
        ) < full),
        "any one of the categories will do"
    );
}

#[test]
fn a_single_target_skill_engages_its_target_while_walking_and_lets_go_after() {
    let (mut sim, player) = yard();
    request(&mut sim, learn(&[("throw_knife", 1)]));
    sim.give(player, "knife", 1);
    let dummy = dummy(&mut sim, player, Offset::new(8.0, 0.0));
    let full = stat::effective(&sim.world, dummy, StatKind::Health);
    let throw = sim.id::<SkillDef>("throw_knife");

    use_skill(&mut sim, throw, SkillAim::Actor(dummy));
    sim.tick();
    sim.tick();
    assert_eq!(
        sim.world.get::<reach::Engaged>(player),
        Some(&reach::Engaged(dummy))
    );
    assert!(sim.run_until(10.0, |world| {
        stat::effective(world, dummy, StatKind::Health) < full
    }));
    sim.run(0.5);
    assert_eq!(sim.world.get::<reach::Engaged>(player), None);
}

#[test]
fn a_skill_used_mid_attack_cuts_the_swing_short_and_the_attack_goes_on_after_it() {
    // Clicking the foe again while the skill is on its way keeps the skill first.
    for clicked_again in [false, true] {
        let (mut sim, player) = yard();
        request(&mut sim, learn(&[("cleave", 1)]));
        let dummy = dummy(&mut sim, player, Offset::new(1.2, 0.0));
        let cleave = sim.id::<SkillDef>("cleave");
        let conn = sim.conn(1);
        sim.send(conn, AttackRequest { target: dummy });
        assert!(sim.run_until(5.0, |world| world.get::<Playing>(player).is_some()));
        let swing_ends = sim.world.get::<Playing>(player).expect("a swing").ends;
        let stood = position(&sim.world, player).expect("the player");
        use_skill(
            &mut sim,
            cleave,
            SkillAim::Point((stood + Offset::new(1.0, 0.0)).into()),
        );
        if clicked_again {
            sim.tick();
            sim.send(conn, AttackRequest { target: dummy });
        }
        assert!(
            sim.run_until(5.0, |world| cooling(world, player, cleave)),
            "the skill is used (clicked again: {clicked_again})"
        );
        assert!(
            now(&sim) < swing_ends,
            "the skill is used before the swing it cut would have ended (clicked again: {clicked_again})"
        );
        assert!(sim.run_until(5.0, |world| reach::attacking(world, player) == Some(dummy)));
        let health = stat::effective(&sim.world, dummy, StatKind::Health);
        assert!(
            sim.run_until(5.0, |world| {
                stat::effective(world, dummy, StatKind::Health) < health
            }),
            "the attack goes on after the skill (clicked again: {clicked_again})"
        );
    }
}

#[test]
fn a_reset_asks_first_and_gives_every_point_back() {
    let (mut sim, player) = yard();
    request(&mut sim, learn(&[("cleave", 1)]));
    sim.give(player, "draught", 1);
    let slot = sim.slot_of(player, "draught");

    request(&mut sim, UseItemRequest { slot });
    assert_eq!(
        sim.world.get::<ResetPrompt>(player),
        Some(&ResetPrompt {
            ranks: 1,
            skills: 1,
            points: SkillPoints(1),
        })
    );

    request(&mut sim, ResetAnswerRequest { accepted: false });
    assert_eq!(sim.world.get::<ResetPrompt>(player), None);
    assert_eq!(learned(&sim, player, "cleave"), Rank(1));
    assert_eq!(sim.count(player, "draught"), 1);

    request(&mut sim, UseItemRequest { slot });
    request(&mut sim, ResetAnswerRequest { accepted: true });
    assert_eq!(learned(&sim, player, "cleave"), Rank(0));
    assert_eq!(class::points_to_spend(&sim.world, player), SkillPoints(1));
    assert_eq!(sim.count(player, "draught"), 0);

    request(&mut sim, learn(&[("cleave", 1)]));
    sim.give(player, "draught", 1);
    let slot = sim.slot_of(player, "draught");
    request(&mut sim, UseItemRequest { slot });
    request(&mut sim, DropItemRequest { slot });
    request(&mut sim, ResetAnswerRequest { accepted: true });
    assert_eq!(
        learned(&sim, player, "cleave"),
        Rank(1),
        "a draught dropped while the question waits pays for no reset"
    );
}

/// A fighter in a yard, wearing a sword whose strike is their basic attack, with a tree of
/// skills to learn: an area sweep, a guard, a second wind that needs both, and a knife throw
/// that costs a knife.
#[test]
fn two_uses_of_the_last_potion_in_one_tick_drink_it_once() {
    let (mut sim, player) = yard();
    stat::drain(&mut sim.world, player, Vital::Mana, 4.0);
    sim.give(player, "sip", 1);
    let slot = sim.slot_of(player, "sip");
    let conn = sim.conn(1);
    sim.send(conn, UseItemRequest { slot });
    sim.send(conn, UseItemRequest { slot });
    sim.run(0.5);
    assert_eq!(sim.count(player, "sip"), 0);
    assert_eq!(stat::current(&sim.world, player, Vital::Mana), 1.0);
}

fn yard() -> (Sim, Entity) {
    yard_with(|game| game)
}

fn yard_with(more: impl FnOnce(Game) -> Game) -> (Sim, Entity) {
    let game = Game::new()
        .area("yard", &Map::open(15, 9), json!([]))
        .hero("yard", 4.0, 4.0)
        .sword()
        .edit_settings(|settings| {
                    let hero = &mut settings["player"];
            hero["stats"]["max_mana"] = json!(4.0);
        })
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 30]);
            hero["skill_points"] = json!([1, 1]);
            hero["tree"] = json!([
                { "key": "cleave", "skill": "cleave.skill.json", "at": [0.0, -0.428571] },
                { "key": "guard", "skill": "guard.skill.json", "at": [0.5, -0.428571] },
                {
                    "key": "second_wind",
                    "skill": "second_wind.skill.json",
                    "at": [0.25, 0.142857],
                    "requires": [
                        { "skill": { "skill": "cleave.skill.json" } },
                        { "skill": { "skill": "guard.skill.json" } },
                    ],
                },
                { "key": "throw_knife", "skill": "throw_knife.skill.json", "at": [1.0, -0.428571] },
                { "key": "sweep", "skill": "sweep.skill.json", "at": [1.5, -0.428571] },
                { "key": "lunge", "skill": "lunge.skill.json", "at": [2.0, -0.428571] },
            ]);
        })
        .row(
            "skill",
            "cleave",
            skill(
                "Cleave",
                json!({
                    "target": "enemy",
                    "area": { "cone": { "angle": 90.0, "length": 2.0 } },
                    "area_from": "self",
                    "points": [1, 1],
                    "cooldown": 6.0,
                }),
                strike("targets"),
            ),
        )
        .row(
            "skill",
            "throw_knife",
            skill(
                "Throw Knife",
                json!({
                    "target": "enemy",
                    "range": 4.0,
                    "points": [1],
                    "mana": 4.0,
                    "cooldown": 2.0,
                    "uses_up": [{ "item": "knife.item.json" }],
                }),
                strike("target"),
            ),
        )
        .row(
            "skill",
            "sweep",
            skill(
                "Sweep",
                json!({
                    "target": "enemy",
                    "range": 2.0,
                    "area": { "line": { "length": 2.0, "width": 1.0 } },
                    "max_targets": 1,
                    "points": [1],
                }),
                strike("targets"),
            ),
        )
        .row(
            "skill",
            "lunge",
            skill(
                "Lunge",
                json!({
                    "target": "enemy",
                    "points": [1],
                    "wielding": [
                        path("categories", "blade"),
                        path("categories", "spear"),
                    ],
                }),
                strike("target"),
            ),
        )
        .equipment_category("blade")
        .equipment_category("spear")
        .row(
            "skill",
            "zap",
            skill(
                "Zap",
                json!({ "target": "enemy", "points": [1], "basic_attack": true }),
                on_use(json!([
                    { "animate": { "move": "attack" } },
                    { "heal": { "restores": "mana", "amount": 1.0, "who": { "type": "user" } } },
                    damages("target"),
                ])),
            ),
        )
        .equipment(
            "wand",
            json!({
                "category": path("categories", "blade"),
                "stance": path("stances", "sword"),
                "skills": [path("skill", "zap")],
            }),
        )
        .equipment(
            "pike",
            json!({
                "category": path("categories", "spear"),
                "stance": path("stances", "sword"),
            }),
        )
        .row("skill", "guard", self_skill("Guard", breathing()))
        .row("skill", "second_wind", self_skill("Second Wind", breathing()))
        .asset("icons/skill.png", testkit::png(1, 1))
        .item(
            "potion",
            json!({
                "category": "material",
                "stack": 5,
                "used_up": true,
                "script": when_used(json!([
                    { "heal": { "restores": "mana", "amount": 10.0, "who": { "type": "user" } } },
                ])),
            }),
        )
        .item(
            "sip",
            json!({
                "category": "material",
                "used_up": true,
                "script": when_used(json!([
                    { "heal": { "restores": "mana", "amount": 1.0, "who": { "type": "user" } } },
                ])),
            }),
        )
        .item("knife", json!({ "category": "material", "stack": 20 }))
        .item(
            "draught",
            json!({
                "category": "material",
                "script": script(json!({
                    "when_used": { "when_used": {}, "to": { "next": "ask" } },
                    "ask": {
                        "ask_skill_reset": { "who": { "type": "user" } }, "to": { "accepted": "take" },
                    },
                    "take": {
                        "take": { "items": [{ "item": "this" }], "who": { "type": "user" } },
                        "to": { "next": "reset" },
                    },
                    "reset": { "reset_skills": { "who": { "type": "user" } } },
                })),
            }),
        )
        .npc("dummy", 100.0, json!({}))
        .shader("damage_pop")
        .vfx("level_up")
        .shader("level_pop")
        .vfx("defeated")
        .sfx("ui_refuse")
        .sfx("level_up");
    let mut sim = Sim::new(more(game).load());
    sim.serve("yard")
        .accept::<AttackRequest>()
        .accept::<UseSkillRequest>()
        .accept::<LearnSkillsRequest>()
        .accept::<AssignHotbarRequest>()
        .accept::<AssignBasicAttackRequest>()
        .accept::<ResetAnswerRequest>()
        .accept::<UseItemRequest>()
        .accept::<DropItemRequest>()
        .accept::<UnequipRequest>()
        .add((
            vfx::expire,
            combat::request,
            skill::requests,
            item::use_item,
            item::drop_item,
            equipment::unequip,
            skill::reset::expire,
            actor::playing::progress,
        ))
        .add(reach::mirror_engaged)
        .add(skill::hotbar::settle_basic_attack)
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    let player = sim.join(1);
    sim.equip(player, "sword");
    sim.run(0.5);
    (sim, player)
}

fn skill(name: &str, fields: Value, behaviour: Value) -> Value {
    let mut row = json!({
        "name": name,
        "icon": "icons/skill.png",
    });
    for part in [fields, behaviour] {
        for (field, value) in part.as_object().expect("a skill's fields") {
            row[field] = value.clone();
        }
    }
    row
}

fn self_skill(name: &str, behaviour: Value) -> Value {
    skill(
        name,
        json!({ "target": "self", "points": [1], "cooldown": 20.0 }),
        behaviour,
    )
}

fn on_use(steps: Value) -> Value {
    json!({ "script": when_used(steps) })
}

/// What a thing does when it is used.
fn when_used(steps: Value) -> Value {
    chain(json!({ "when_used": {} }), steps)
}

fn breathing() -> Value {
    on_use(json!([{ "heal": {
        "amount": { "type": "stat", "stat": "damage" }, "who": { "type": "user" },
    } }]))
}

fn strike(whom: &str) -> Value {
    on_use(json!([
        { "animate": { "move": "attack" } },
        damages(whom),
    ]))
}

fn damages(whom: &str) -> Value {
    json!({ "damage": {
        "type": "none",
        "amount": { "type": "stat", "stat": "damage" },
        "who": told(whom),
    } })
}

/// Sends the first client's request and lets the world answer it.
fn request<M: bevy_ecs::message::Message>(sim: &mut Sim, message: M) {
    let conn = sim.conn(1);
    sim.send(conn, message);
    sim.run(0.5);
}

fn use_skill(sim: &mut Sim, skill: SkillId, aim: SkillAim) {
    let conn = sim.conn(1);
    sim.send(conn, UseSkillRequest { skill, aim });
}

fn learn(picks: &[(&str, u8)]) -> LearnSkillsRequest {
    LearnSkillsRequest {
        ranks: picks
            .iter()
            .map(|(node, rank)| (NodeKey::from(*node), Rank(*rank)))
            .collect(),
    }
}

fn assign(slot: u32, entry: HotbarEntry) -> AssignHotbarRequest {
    AssignHotbarRequest {
        slot: HotbarSlot(slot),
        entry,
    }
}

fn learned(sim: &Sim, player: Entity, node: &str) -> Rank {
    sim.world
        .get::<Learned>(player)
        .map_or(Rank(0), |learned| learned.rank(node))
}

fn cooling(world: &World, player: Entity, skill: SkillId) -> bool {
    let now = world.resource::<WallClock>().now;
    skill::using::ready(world, player, skill, now).is_err()
}

fn now(sim: &Sim) -> UnixMillis {
    sim.world.resource::<WallClock>().now
}

fn basic_attack(sim: &Sim, player: Entity) -> Option<SkillId> {
    sim.world.get::<BasicAttack>(player).and_then(|slot| slot.0)
}

fn skill_entry(sim: &Sim, key: &str) -> HotbarEntry {
    HotbarEntry::Skill(sim.id::<SkillDef>(key))
}

/// A monster turned hostile that stands where it's put and never strikes back.
fn dummy(sim: &mut Sim, player: Entity, offset: Offset<Meters>) -> Entity {
    let at: Pos<Meters> = position(&sim.world, player).expect("the player") + offset;
    let area = sim.id::<AreaDef>("yard");
    let def = sim.id::<NpcDef>("dummy");
    let dummy = npc::spawn(&mut sim.world, def, at, area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.tick();
    dummy
}
