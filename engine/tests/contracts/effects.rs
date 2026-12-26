use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use bevy_replication::Interest;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos};
use engine::core::script::OwnerRow;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::{VfxDef, VfxInstance, VfxShaderDef, VfxShaderId, VfxSite};
use engine::systems::actor;
use engine::systems::actor::stance::HandIndex;
use engine::systems::area::AreaDef;
use engine::systems::area::vfx;
use engine::systems::class::NodeKey;
use engine::systems::combat::effects::dealt_lines;
use engine::systems::combat::{self, Attitude};
use engine::systems::equipment::{self, EquipmentPlace, UnequipRequest};
use engine::systems::held_ground;
use engine::systems::item::{self, Inventory, ItemDef, ItemStack, UseItemRequest};
use engine::systems::movement::{self, position};
use engine::systems::notification::NotificationKind;
use engine::systems::notification::pop::PopSubject;
use engine::systems::npc::{self, NpcDef};
use engine::systems::skill::{
    self, AssignBasicAttackRequest, AssignHotbarRequest, Hotbar, HotbarEntry, HotbarSlot, Rank,
    SkillAim, SkillDef, UseSkillRequest,
};
use engine::systems::stat::{self, StatKind};
use engine::systems::status::{
    self, Applied, AspectSource, StatusCategory, StatusEffectDef, StatusFilter, Statuses, traits,
};
use engine::systems::visibility::ClientSight;
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, path, script, told};

#[test]
fn a_status_holds_its_boost_until_its_time_runs_out_and_applying_it_again_refreshes_it() {
    let (mut sim, player) = clinic();
    let base = stat::max_health(&sim.world, player);
    let guarded = sim.id::<StatusEffectDef>("guarded");

    status::apply(&mut sim.world, player, guarded, 10.0, Some(Seconds(1.0)));
    sim.run(0.5);
    assert_eq!(stat::max_health(&sim.world, player), base + 10.0);

    status::apply(&mut sim.world, player, guarded, 18.0, Some(Seconds(5.0)));
    sim.run(0.5);
    assert_eq!(statuses(&sim, player).0.len(), 1, "it does not stack");
    assert_eq!(stat::max_health(&sim.world, player), base + 18.0);
    sim.later(1.5);
    assert_eq!(
        stat::max_health(&sim.world, player),
        base + 18.0,
        "it lasts as long as it was applied again for"
    );

    sim.later(5.0);
    assert_eq!(stat::max_health(&sim.world, player), base);
    assert!(!status::has(&sim.world, player, guarded));
}

#[test]
fn a_cleanse_takes_only_the_statuses_it_means() {
    let (mut sim, player) = clinic();
    let [guarded, poisoned, slowed, hobbled] = ["guarded", "poisoned", "slowed", "hobbled"]
        .map(|status| sim.id::<StatusEffectDef>(status));
    status::apply(&mut sim.world, player, guarded, 10.0, None);
    status::apply(&mut sim.world, player, poisoned, 1.0, None);
    status::apply(&mut sim.world, player, slowed, 1.0, Some(Seconds(60.0)));
    status::apply(&mut sim.world, player, hobbled, 1.0, Some(Seconds(30.0)));
    sim.run(0.5);

    use_item(&mut sim, player, "venom_cure");
    assert!(
        !status::has(&sim.world, player, poisoned),
        "a status of the type it names"
    );
    assert!(status::has(&sim.world, player, slowed) && status::has(&sim.world, player, hobbled));

    use_item(&mut sim, player, "sponge");
    assert!(
        !status::has(&sim.world, player, hobbled) && status::has(&sim.world, player, slowed),
        "a counted cleanse takes the soonest to end first"
    );

    status::apply(&mut sim.world, player, poisoned, 1.0, None);
    use_item(&mut sim, player, "antidote");
    assert!(status::has(&sim.world, player, guarded));
    assert_eq!(sim.count(player, "antidote"), 0);
    let content = sim.world.resource::<Content>();
    let debuffs = StatusFilter {
        category: Some(StatusCategory::Debuff),
        ..StatusFilter::default()
    };
    assert_eq!(statuses(&sim, player).count(content, &debuffs), 0);
}

#[test]
fn a_status_is_refused_by_a_ward_its_target_holds() {
    let (mut sim, player) = clinic();
    let [
        stoic,
        hale,
        blessed,
        frozen,
        poisoned,
        slowed,
        guarded,
        sanctified,
    ] = [
        "stoic",
        "hale",
        "blessed",
        "frozen",
        "poisoned",
        "slowed",
        "guarded",
        "sanctified",
    ]
    .map(|status| sim.id::<StatusEffectDef>(status));
    let put = |sim: &mut Sim, status| {
        let came = status::apply(&mut sim.world, player, status, 1.0, None);
        sim.run(0.5);
        came
    };
    let lift = |sim: &mut Sim, lifted: &[_]| {
        for status in lifted {
            status::remove(&mut sim.world, player, *status);
        }
        sim.run(0.5);
    };

    assert_eq!(put(&mut sim, frozen), Applied::Took);
    put(&mut sim, stoic);
    assert!(
        status::has(&sim.world, player, frozen),
        "a ward takes nothing off that was there before it"
    );
    lift(&mut sim, &[frozen]);
    assert_eq!(
        put(&mut sim, frozen),
        Applied::Warded(AspectSource::Status(stoic)),
        "a ward against one status"
    );
    assert!(!status::has(&sim.world, player, frozen));
    assert_eq!(put(&mut sim, slowed), Applied::Took);
    lift(&mut sim, &[stoic, slowed]);
    assert_eq!(
        put(&mut sim, frozen),
        Applied::Took,
        "a ward ends with its aspect"
    );
    lift(&mut sim, &[frozen]);

    put(&mut sim, hale);
    assert_eq!(
        put(&mut sim, poisoned),
        Applied::Warded(AspectSource::Status(hale)),
        "a ward against a type of status"
    );
    assert_eq!(put(&mut sim, slowed), Applied::Took);
    lift(&mut sim, &[hale, slowed]);

    put(&mut sim, blessed);
    sim.forget_notified();
    assert_eq!(
        put(&mut sim, slowed),
        Applied::Warded(AspectSource::Status(blessed)),
        "a ward against a category"
    );
    assert_eq!(put(&mut sim, guarded), Applied::Took);
    let told: Vec<(Option<Entity>, PopSubject, Option<VfxShaderId>)> = sim
        .notified(1)
        .into_iter()
        .filter_map(|sent| match sent.notification.kind {
            NotificationKind::Pop {
                subject, shader, ..
            } => Some((sent.actor, subject, shader)),
            _ => None,
        })
        .filter(|(_, subject, _)| *subject != PopSubject::Words)
        .collect();
    let look = Some(sim.id::<VfxShaderDef>("immune_pop"));
    assert_eq!(
        told,
        [(Some(player), PopSubject::Warded(slowed), look)],
        "whoever sees a status kept off is told which, in the look of what could not touch"
    );

    use_item(&mut sim, player, "frost_vial");
    assert!(
        !status::has(&sim.world, player, frozen) && status::has(&sim.world, player, sanctified),
        "the script goes on along its warded output"
    );
    lift(&mut sim, &[blessed, sanctified]);
    use_item(&mut sim, player, "frost_vial");
    assert!(
        status::has(&sim.world, player, frozen) && !status::has(&sim.world, player, sanctified)
    );
}

#[test]
fn a_status_on_an_interval_strikes_or_heals_every_period_while_it_holds() {
    let (mut sim, player) = clinic();
    let full = stat::current_health(&sim.world, player);
    let poisoned = sim.id::<StatusEffectDef>("poisoned");

    use_item(&mut sim, player, "bog_water");
    assert!(status::has(&sim.world, player, poisoned));
    assert_eq!(stat::current_health(&sim.world, player), full);

    sim.later(2.0);
    assert_eq!(stat::current_health(&sim.world, player), full - 2.0);
    sim.later(2.0);
    assert_eq!(stat::current_health(&sim.world, player), full - 4.0);

    sim.later(10.0);
    assert!(!status::has(&sim.world, player, poisoned));
    let bitten = stat::current_health(&sim.world, player);
    sim.later(2.0);
    assert_eq!(stat::current_health(&sim.world, player), bitten);
    let (every, lasts) = (Seconds(2.0), Seconds(6.0));
    status::apply(&mut sim.world, player, poisoned, 3.0, Some(lasts));
    sim.run(lasts.0 + 1.0);
    let beats = status::aspect::beats_within(every, lasts).expect("a length");
    assert_eq!(beats, 2, "the one due as it ends never comes");
    assert_eq!(
        stat::current_health(&sim.world, player),
        bitten - 3.0 * beats as f32
    );

    let at = position(&sim.world, player).expect("position") + Offset::new(3.0, 0.0);
    let dummy = dummy(&mut sim, at);
    stat::apply_damage(&mut sim.world, dummy, 20.0);
    let hurt = stat::current_health(&sim.world, dummy);
    let sanctified = sim.id::<StatusEffectDef>("sanctified");
    status::apply(&mut sim.world, dummy, sanctified, 3.0, Some(Seconds(9.0)));
    sim.run(0.5);
    assert_eq!(stat::current_health(&sim.world, dummy), hurt);
    sim.later(2.0);
    assert_eq!(
        stat::current_health(&sim.world, dummy),
        hurt + 3.0,
        "a status of positive power heals each period"
    );
    sim.later(2.0);
    assert_eq!(stat::current_health(&sim.world, dummy), hurt + 6.0);
}

#[test]
fn an_items_boost_holds_only_while_it_is_worn_or_carried_as_its_script_asks() {
    let (mut sim, player) = clinic();
    let bare = stat::effective(&sim.world, player, StatKind::Damage);

    sim.give(player, "blade", 1);
    let blade = sim.id::<ItemDef>("blade");
    equipment::equip_from_bag(&mut sim.world, player, blade).expect("the blade is worn");
    sim.run(0.5);
    assert_eq!(
        stat::effective(&sim.world, player, StatKind::Damage),
        bare + 4.0
    );

    let conn = sim.conn(1);
    sim.send(
        conn,
        UnequipRequest {
            slot: EquipmentPlace::Hand(HandIndex::MAIN),
            into: None,
        },
    );
    sim.run(0.5);
    assert_eq!(
        stat::effective(&sim.world, player, StatKind::Damage),
        bare,
        "a blade in the bag boosts nothing"
    );

    let base = stat::effective(&sim.world, player, StatKind::MovementSpeed);
    sim.give(player, "wing", 1);
    sim.run(0.5);
    assert_eq!(
        stat::effective(&sim.world, player, StatKind::MovementSpeed),
        base + 0.5,
        "a charm boosts from the bag"
    );

    let wing = sim.id::<ItemDef>("wing");
    let content = sim.world.resource::<Content>().clone();
    sim.world
        .get_mut::<Inventory>(player)
        .expect("bag")
        .exchange(&content, &[ItemStack::new(wing, 1)], &[])
        .expect("the wing is handed over");
    sim.run(0.5);
    assert_eq!(
        stat::effective(&sim.world, player, StatKind::MovementSpeed),
        base
    );
}

#[test]
fn a_stat_is_its_base_plus_the_points_times_one_plus_the_shares_and_never_below_zero() {
    let (mut sim, player) = clinic();
    let pace = |sim: &Sim| stat::effective(&sim.world, player, StatKind::MovementSpeed);
    let close = |pace: f32, wanted: f32| (pace - wanted).abs() < 1e-4;
    let base = pace(&sim);
    let [slowed, hobbled, frozen] =
        ["slowed", "hobbled", "frozen"].map(|status| sim.id::<StatusEffectDef>(status));

    status::apply(&mut sim.world, player, slowed, 1.0, None);
    sim.run(0.5);
    assert!(close(pace(&sim), base * 0.7), "a share of the stat");

    sim.give(player, "wing", 1);
    sim.run(0.5);
    assert!(
        close(pace(&sim), (base + 0.5) * 0.7),
        "the points are added before the share is taken"
    );

    status::apply(&mut sim.world, player, hobbled, 1.0, None);
    sim.run(0.5);
    assert!(
        close(pace(&sim), (base + 0.5) * 0.2),
        "shares from two sources add before they multiply"
    );

    status::apply(&mut sim.world, player, frozen, 1.0, None);
    sim.run(0.5);
    assert_eq!(
        pace(&sim),
        0.0,
        "shares past the whole stat leave none of it"
    );

    status::remove(&mut sim.world, player, frozen);
    status::remove(&mut sim.world, player, hobbled);
    status::remove(&mut sim.world, player, slowed);
    sim.run(0.5);
    assert!(close(pace(&sim), base + 0.5));
}

#[test]
fn a_passive_skill_holds_its_boost_while_known_and_cannot_be_used_or_slotted() {
    let (mut sim, player) = clinic();
    let base = stat::max_health(&sim.world, player);
    let toughness = sim.id::<SkillDef>("toughness");

    skill::learn::learn(
        &mut sim.world,
        player,
        &[(NodeKey::from("toughness"), Rank(1))],
    )
    .expect("toughness is learned");
    sim.run(0.5);
    assert_eq!(stat::max_health(&sim.world, player), base + 6.0);

    sim.forget_notified();
    let conn = sim.conn(1);
    sim.send(
        conn,
        UseSkillRequest {
            skill: toughness,
            aim: SkillAim::Actor(player),
        },
    );
    sim.run(0.5);
    assert!(sim.errors(1).iter().any(|text| text.contains("passive")));

    sim.send(
        conn,
        AssignHotbarRequest {
            slot: HotbarSlot(8),
            entry: HotbarEntry::Skill(toughness),
        },
    );
    sim.run(0.5);
    let hotbar = sim.world.get::<Hotbar>(player).cloned().unwrap_or_default();
    assert_eq!(hotbar.entry(HotbarSlot(8)), HotbarEntry::Empty);

    skill::reset::reset(&mut sim.world, player);
    sim.run(0.5);
    assert_eq!(stat::max_health(&sim.world, player), base);
}

#[test]
fn a_status_plays_its_vfx_coming_staying_and_going() {
    let (mut sim, player) = clinic();
    let warded = sim.id::<StatusEffectDef>("warded");

    status::apply(&mut sim.world, player, warded, 10.0, Some(Seconds(3.0)));
    sim.run(0.5);
    assert!(playing(&mut sim, "ward_up", player));
    let bubble = instance(&mut sim, "ward_bubble", player);
    assert!(bubble.is_some());

    sim.later(1.6);
    assert_eq!(
        instance(&mut sim, "ward_bubble", player),
        bubble,
        "what a status shows while it holds plays on as the one instance, however often it loops"
    );
    assert!(!playing(&mut sim, "ward_break", player));

    sim.later(1.5);
    assert!(!status::has(&sim.world, player, warded));
    assert!(playing(&mut sim, "ward_break", player));
    sim.later(2.0);
    assert!(!playing(&mut sim, "ward_bubble", player));
}

#[test]
fn an_area_skill_leaves_its_status_on_everyone_it_hit() {
    let (mut sim, player) = clinic();
    knows_fireball(&mut sim, player);
    for listening in ["attuned", "hushed"] {
        let listening = sim.id::<StatusEffectDef>(listening);
        status::apply(&mut sim.world, player, listening, 1.0, None);
    }
    let aimed = position(&sim.world, player).expect("position") + Offset::new(3.0, 0.0);
    let near = dummy(&mut sim, aimed);
    let far = dummy(&mut sim, aimed + Offset::new(1.0, 0.0));
    let area = sim.id::<AreaDef>("clinic");
    let roamer = sim.id::<NpcDef>("roamer");
    let scripted = npc::spawn(
        &mut sim.world,
        roamer,
        aimed + Offset::new(0.0, 1.0),
        area,
        None,
    );
    sim.run(0.5);
    let burning = sim.id::<StatusEffectDef>("burning");

    use_fireball(&mut sim, aimed);
    let hit = [near, far, scripted];
    assert!(sim.run_until(10.0, |world| {
        hit.iter()
            .all(|target| status::has(world, *target, burning))
    }));
    sim.run(0.5);
    let [guarded, sanctified] =
        ["guarded", "sanctified"].map(|status| sim.id::<StatusEffectDef>(status));
    assert!(
        status::has(&sim.world, player, sanctified) && !status::has(&sim.world, player, guarded),
        "a skill used is answered by the aspects that listen for skills of its types"
    );
    for target in hit {
        assert!(playing(&mut sim, "embers", target));
        assert_eq!(
            status::source(&sim.world, target, burning),
            Some(player),
            "a status knows who put it there"
        );
    }
}

#[test]
fn a_monsters_kind_is_told_to_nobody() {
    let (mut sim, player) = clinic();
    knows_fireball(&mut sim, player);
    let aimed = position(&sim.world, player).expect("position") + Offset::new(3.0, 0.0);
    let (golem, area) = (sim.id::<NpcDef>("golem"), sim.id::<AreaDef>("clinic"));
    let golem = npc::spawn(&mut sim.world, golem, aimed, area, None);
    let bystander = dummy(&mut sim, aimed + Offset::new(1.0, 0.0));
    sim.run(0.5);
    let burning = sim.id::<StatusEffectDef>("burning");
    sim.forget_notified();

    use_fireball(&mut sim, aimed);
    assert!(sim.run_until(10.0, |world| status::has(world, bystander, burning)));
    sim.run(0.5);
    assert!(
        !status::has(&sim.world, golem, burning),
        "what a monster is by nature holds, and wards what it says"
    );

    let conn = sim.conn(1);
    let mut sight = ClientSight::default();
    sight.prepare(&mut sim.world);
    let mut shown = Vec::new();
    sight.seen_by(&sim.world, conn, &mut shown);
    assert!(
        shown.iter().any(|seen| seen.entity == golem) && !sight.owns(&sim.world, conn, golem),
        "a client is shown the monster and none of what only its own client is told: the skills \
         it knows and what they hold on it"
    );
    assert_eq!(
        sim.world.get::<Statuses>(golem).map(|held| held.0.len()),
        Some(0),
        "what everyone is told it carries holds no kind"
    );
    let told: Vec<String> = sim
        .told(1)
        .iter()
        .map(|told| told.text.plain_words(sim.content()))
        .collect();
    assert!(
        told.iter().all(|line| !line.contains("Stoneborn")),
        "nor is whoever's status it kept off told by what: {told:?}"
    );
}

#[test]
fn the_loader_refuses_a_trait_a_blow_a_move_and_rules_of_blows_that_cannot_be() {
    let held = |row: Value| {
        move |game: Game| {
            game.edit("status_effect", "kindling", |status| {
                status["while_active"] = json!([row]);
            })
        }
    };
    let smite = |field: &'static str, value: Value| {
        move |game: Game| game.edit("skill", "smite", |skill| skill[field] = value)
    };
    let used = |step: Value| smite("script", chain(json!({ "when_used": {} }), json!([step])));
    let passive = |row: Value| smite("while_active", json!([row]));
    let settings = |at: &'static str, field: &'static str, to: f32| {
        move |game: Game| game.edit_settings(|settings| settings[at][field] = json!(to))
    };
    let resist = json!({ "resist": { "by": 0.5 } });
    let way = |by: Value| json!({ "move": { "to": { "type": "aim" }, "by": by } });
    let blow = json!({ "damage": {
        "type": "none", "amount": 5.0, "penetration": -1.0, "who": told("targets"),
    } });
    type Mistake<'a> = Box<dyn FnOnce(Game) -> Game + 'a>;
    let cases: Vec<(&str, &str, Mistake<'_>)> = vec![
        (
            "a trait in a skill that is used",
            "trait in an active skill",
            Box::new(passive(resist.clone())),
        ),
        (
            "a trait of a thing no state of which lasts",
            "nothing lasts",
            Box::new(|game: Game| {
                game.edit_scene("yard", |scene| {
                    scene[0]["while_active"] = json!([{ "resist": { "by": 0.5 } }]);
                })
            }),
        ),
        (
            "a trait held from the start by a number drawn by chance",
            "drawn anew each time",
            Box::new(|game: Game| {
                game.edit("status_effect", "kindling", |status| {
                    let drawn = json!({ "type": "random", "a": 0, "b": 1 });
                    status["while_active"] = json!([{ "resist": { "by": drawn } }]);
                })
            }),
        ),
        (
            "a resistance of more than the whole blow",
            "share out of range",
            Box::new(held(json!({ "resist": { "by": 1.5 } }))),
        ),
        (
            "a dash at no speed",
            "out of range",
            Box::new(used(way(json!({ "ground": { "speed": 0.0 } })))),
        ),
        (
            "a leap that takes no time",
            "out of range",
            Box::new(used(way(json!({ "air": { "seconds": 0.0, "arc": 2.0 } })))),
        ),
        (
            "a cap over the whole blow",
            "out of range",
            Box::new(settings("resistance", "cap", 1.5)),
        ),
        (
            "a floor that resists",
            "out of range",
            Box::new(settings("resistance", "floor", 0.2)),
        ),
        (
            "Armor that halves at none",
            "out of range",
            Box::new(settings("armor", "half_at", 0.0)),
        ),
        (
            "a blow that adds to Armor",
            "penetration below zero",
            Box::new(used(blow)),
        ),
        (
            "a shield in a skill that is used",
            "shield outside a status",
            Box::new(passive(json!({ "shield": { "points": 5.0 } }))),
        ),
        (
            "a shield of nothing",
            "shield of nothing",
            Box::new(held(json!({ "shield": { "points": 0.0 } }))),
        ),
        (
            "two shields in one status",
            "two shields in one status",
            Box::new(|game: Game| {
                game.edit("status_effect", "kindling", |status| {
                    status["while_active"] = json!([
                        { "shield": { "points": 5.0 } },
                        { "shield": { "points": 5.0 } },
                    ]);
                })
            }),
        ),
        (
            "a boost of the Shield stat",
            "unknown variant",
            Box::new(|game: Game| {
                game.plays("hero", json!({ "sit": "walk" }))
                    .body("steed", 2.0)
                    .ridden(
                        "steed",
                        json!({
                            "name": "Steed",
                            "seat": { "joint": "body" },
                            "rides": "sit",
                            "travels": "riding",
                            "reach": 3.0,
                            "barred": "refuse",
                            "while_active": [{ "boost": { "stat": "shield", "by": 5.0 } }],
                        }),
                    )
            }),
        ),
        (
            "a shield of an npc's own",
            "shield among base stats",
            Box::new(|game: Game| {
                game.edit("npc", "guard", |guard| {
                    guard["stats"]["shield"] = json!(5.0)
                })
            }),
        ),
        (
            "a strip of more than every shield",
            "share out of range",
            Box::new(used(
                json!({ "strip_shield": { "share": 1.5, "who": told("targets") } }),
            )),
        ),
        (
            "shields gained less than none",
            "share out of range",
            Box::new(held(
                json!({ "boost": { "stat": "shields_gained", "by": -1.5 } }),
            )),
        ),
        (
            "a blow that lands softer on shields",
            "weaker on shields",
            Box::new(used(
                json!({ "damage": { "type": "none", "amount": 5.0, "to_shields": -1.0, "who": told("targets") } }),
            )),
        ),
        (
            "a catalogue without one of the words for blows",
            "default",
            Box::new(|game: Game| {
                game.edit_default("messages", |messages| {
                    messages["combat"]
                        .as_object_mut()
                        .expect("the section")
                        .remove("immune");
                })
            }),
        ),
        (
            "a style for blows that starts no higher than the one before it",
            "out of order",
            Box::new(|game: Game| {
                game.edit_default("settings", |settings| {
                    settings["damage_numbers"][1]["from"] = json!(0.0);
                })
            }),
        ),
    ];
    for (mistake, rule, mistaken) in cases {
        let wait = json!([{ "wait": { "seconds": 1 } }]);
        let game = Game::new()
            .area(
                "yard",
                &Map::open(9, 9),
                json!([{
                    "type": "thing",
                    "name": "post",
                    "at": { "x": 2.0, "y": 2.0 },
                    "use": {},
                    "script": chain(json!({ "when_started": {} }), json!([
                        { "wait": { "seconds": 1 } },
                    ])),
                }]),
            )
            .hero("yard", 4.0, 4.0)
            .asset("icons/status.png", testkit::png(1, 1))
            .status(
                "kindling",
                effect(
                    "debuff",
                    json!({ "while_active": [{ "resist": { "by": -0.5 } }] }),
                ),
            )
            .row(
                "skill",
                "smite",
                json!({
                    "name": "Smite",
                    "icon": "icons/status.png",
                    "target": "spot",
                    "range": 6.0,
                    "points": [1],
                    "script": chain(json!({ "when_used": {} }), wait.clone()),
                }),
            )
            .npc(
                "guard",
                10.0,
                json!({ "script": chain(json!({ "when_started": {} }), wait) }),
            );
        let report = mistaken(game).try_load().err();
        let rules: Vec<&str> = report
            .iter()
            .flat_map(|report| &report.errors)
            .map(|error| error.problem.rule)
            .collect();
        let said = report.as_ref().map(ToString::to_string).unwrap_or_default();
        assert_eq!(rules, [rule], "{mistake}: {said}");
    }
}

#[test]
fn a_tooltip_and_a_card_say_what_a_shield_and_its_answers_do() {
    let held = |game: Game, name: &str, row: Value| {
        game.status(name, effect("buff", json!({ "while_active": [row] })))
    };
    let used = |game: Game, name: &str, steps: Value| {
        game.row(
            "skill",
            name,
            json!({
                "name": name,
                "icon": "icons/status.png",
                "target": "spot",
                "range": 6.0,
                "points": [1],
                "script": chain(json!({ "when_used": {} }), steps),
            }),
        )
    };
    let crushing = path("damage_types", "crushing");
    let blow = |more: Value| {
        let mut blow = json!({ "type": crushing, "amount": 5.0, "who": told("targets") });
        for (key, value) in more.as_object().expect("fields") {
            blow[key] = value.clone();
        }
        json!({ "damage": blow })
    };
    let game = Game::new()
        .area("yard", &Map::open(9, 9), json!([]))
        .hero("yard", 4.0, 4.0)
        .asset("icons/status.png", testkit::png(1, 1))
        .row(
            "damage_types",
            "crushing",
            json!({ "name": "Crushing", "icon": "icons/status.png", "armor": true }),
        );
    let game = held(game, "ironbark", json!({ "shield": { "points": 30.0 } }));
    let game = held(
        game,
        "warded",
        json!({ "shield": { "points": { "type": "own", "own": "power" } } }),
    );
    let game = held(
        game,
        "corroded",
        json!({ "boost": { "stat": "shields_gained", "by": -0.5 } }),
    );
    let game = held(
        game,
        "sundering",
        json!({ "empower": { "by": 3.0, "against": "shields" } }),
    );
    let game = used(
        game,
        "shatter",
        json!([blow(json!({ "to_shields": 10.0 }))]),
    );
    let game = used(
        game,
        "breaker",
        json!([blow(json!({})), { "strip_shield": { "share": 0.1, "who": told("targets") } }]),
    );
    let content = game.load();
    let status = |name: &str| -> Vec<String> {
        let row = OwnerRow::of_row(
            content
                .by_path::<StatusEffectDef>(&path("status_effect", name))
                .expect("the status"),
        );
        traits::lines(&content, row)
            .iter()
            .map(|line| line.plain_words(&content))
            .collect()
    };
    let card = |name: &str| -> Vec<String> {
        let skill = content
            .by_path::<SkillDef>(&path("skill", name))
            .expect("the skill");
        dealt_lines(&content, OwnerRow::of_row(skill), None)
    };
    assert_eq!(
        status("ironbark"),
        ["Shield of 30"],
        "a shield of a stated size"
    );
    assert_eq!(
        status("warded"),
        ["Holds a shield"],
        "a shield its script works out as it is put on, named without a number"
    );
    assert_eq!(status("corroded"), ["Shields gained are 50% weaker"]);
    assert_eq!(status("sundering"), ["+300% damage to shields"]);
    assert_eq!(
        card("shatter"),
        ["Deals Crushing damage", "1,000% harder on shields"],
        "a blow that lands harder on shields"
    );
    assert_eq!(
        card("breaker"),
        ["Deals Crushing damage", "Strips 10% of shields"],
        "a strip of a share of every shield"
    );
}

fn clinic() -> (Sim, Entity) {
    let content = Game::new()
        .area("clinic", &Map::open(13, 9), json!([]))
        .hero("clinic", 4.0, 4.0)
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([
                { "key": "toughness", "skill": "toughness.skill.json", "at": [0.0, -0.428571] },
                { "key": "fireball", "skill": "fireball.skill.json", "at": [0.5, -0.428571] },
            ]);
        })
        .status(
            "guarded",
            effect(
                "buff",
                json!({
                    "start_effect": { "effect": "guard_up.effect.json" },
                    "while_active": [boost_by_power()],
                }),
            ),
        )
        .status(
            "warded",
            effect(
                "buff",
                json!({
                    "start_effect": { "effect": "ward_up.effect.json" },
                    "effect": { "effect": "ward_bubble.effect.json" },
                    "end_effect": { "effect": "ward_break.effect.json" },
                    "while_active": [boost_by_power()],
                }),
            ),
        )
        .status(
            "poisoned",
            effect(
                "debuff",
                json!({
                    "effect": { "effect": "poison_bubbles.effect.json" },
                    "script": every(2.0, "damage"),
                }),
            ),
        )
        .status(
            "sanctified",
            effect(
                "buff",
                json!({
                    "effect": { "effect": "holy_motes.effect.json" },
                    "script": every(2.0, "heal"),
                }),
            ),
        )
        .status(
            "burning",
            effect(
                "debuff",
                json!({
                    "effect": { "effect": "embers.effect.json" },
                    "script": every(1.0, "damage"),
                }),
            ),
        )
        .status(
            "slowed",
            effect(
                "debuff",
                json!({ "while_active": [sharing("movement_speed", -0.3)] }),
            ),
        )
        .status(
            "hobbled",
            effect(
                "debuff",
                json!({ "while_active": [sharing("movement_speed", -0.5)] }),
            ),
        )
        .status(
            "frozen",
            effect(
                "debuff",
                json!({ "while_active": [sharing("movement_speed", -0.9)] }),
            ),
        )
        .row(
            "status_types",
            "venom",
            json!({
                "name": "Venom",
                "icon": "icons/status.png",
                "description": "A poison.",
                "harmful": true,
            }),
        )
        .edit("status_effect", "poisoned", |poisoned| {
            poisoned["kind"] = json!("venom");
        })
        .status(
            "stoic",
            effect(
                "buff",
                json!({ "while_active": [warding(json!({ "status": "frozen.status_effect.json" }))] }),
            ),
        )
        .status(
            "hale",
            effect(
                "buff",
                json!({ "while_active": [warding(json!({ "kinds": [path("status_types", "venom")] }))] }),
            ),
        )
        .status(
            "blessed",
            effect(
                "buff",
                json!({ "while_active": [warding(json!({ "harmful": true }))] }),
            ),
        )
        .asset("icons/status.png", testkit::png(1, 1))
        .item(
            "antidote",
            usable(json!([{ "remove": { "statuses": { "harmful": true }, "who": { "type": "user" } } }])),
        )
        .item(
            "venom_cure",
            usable(json!([
                { "remove": {
                    "statuses": { "kinds": [path("status_types", "venom")] },
                    "who": { "type": "user" },
                } },
            ])),
        )
        .item(
            "sponge",
            usable(json!([{ "remove": { "statuses": { "harmful": true }, "count": 1, "who": { "type": "user" } } }])),
        )
        .item(
            "frost_vial",
            json!({
                "category": "material",
                "stack": 5,
                "used_up": true,
                "script": script(json!({
                    "when_used": { "when_used": {}, "to": { "next": "freeze" } },
                    "freeze": {
                        "apply": {
                            "status": "frozen.status_effect.json",
                            "for": "until_removed",
                            "who": { "type": "user" },
                        },
                        "to": { "if_unable": "sanctify" },
                    },
                    "sanctify": { "apply": {
                        "status": "sanctified.status_effect.json",
                        "for": "until_removed",
                        "who": { "type": "user" },
                    } },
                })),
            }),
        )
        .item(
            "bog_water",
            usable(json!([{ "apply": {
                "status": "poisoned.status_effect.json",
                "power": 2.0,
                "for": 12.0,
                "who": { "type": "user" },
            } }])),
        )
        .item(
            "wing",
            json!({
                "category": "material",
                "stack": 50,
                "while_active": [boosting("movement_speed", 0.5)],
            }),
        )
        .stance("sword", "main_hand")
        .equipment(
            "blade",
            json!({
                "stance": "sword",
                "while_active": [boosting("damage", 4.0)],
            }),
        )
        .row(
            "skill",
            "toughness",
            json!({
                "name": "Toughness",
                "icon": "icons/status.png",
                "target": "self",
                "points": [1],
                "power": 6.0,
                "while_active": [
                    { "boost": { "stat": "max_health", "by": { "type": "own", "own": "power" } } },
                ],
            }),
        )
        .row(
            "skill_types",
            "spell",
            json!({ "name": "Spell", "icon": "icons/status.png" }),
        )
        .row(
            "skill_types",
            "shout",
            json!({ "name": "Shout", "icon": "icons/status.png" }),
        )
        .status(
            "attuned",
            effect("buff", listening("spell", "sanctified.status_effect.json")),
        )
        .status(
            "hushed",
            effect("buff", listening("shout", "guarded.status_effect.json")),
        )
        .row(
            "skill",
            "fireball",
            json!({
                "name": "Fireball",
                "icon": "icons/status.png",
                "types": [path("skill_types", "spell")],
                "target": "enemy",
                "range": 6.0,
                "area": { "circle": { "radius": 2.0 } },
                "points": [1],
                "power": 1.0,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "animate": { "move": "attack" } },
                    { "apply": {
                        "status": "burning.status_effect.json",
                        "power": 1.0,
                        "for": 6.0,
                        "who": told("targets"),
                    } },
                ])),
            }),
        )
        .npc("dummy", 100.0, json!({}))
        .npc("roamer", 100.0, resting())
        .npc("golem", 100.0, resting())
        .edit("npc", "golem", |golem| {
            golem["skills"] = json!([{ "skill": "stoneborn.skill.json" }]);
        })
        .row(
            "skill",
            "stoneborn",
            json!({
                "name": "Stoneborn",
                "icon": "icons/status.png",
                "target": "self",
                "points": [1],
                "while_active": [warding(json!({ "status": "burning.status_effect.json" }))],
            }),
        )
        .vfx("guard_up")
        .vfx("ward_up")
        .vfx("ward_bubble")
        .vfx("ward_break")
        .vfx("poison_bubbles")
        .vfx("holy_motes")
        .vfx("embers")
        .shader("damage_pop")
        .vfx("healed")
        .shader("heal_pop")
        .shader("immune_pop")
        .vfx("defeated")
        .sfx("ui_refuse")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("clinic")
        .accept::<UseItemRequest>()
        .accept::<UnequipRequest>()
        .accept::<UseSkillRequest>()
        .accept::<AssignHotbarRequest>()
        .accept::<AssignBasicAttackRequest>()
        .add((movement::file_by_chunk, status::expire))
        .add((
            vfx::expire,
            item::use_item,
            equipment::unequip,
            actor::playing::progress,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .add((skill::using::request, skill::hotbar::requests))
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
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    sim.run(0.5);
    (sim, player)
}

fn effect(kind: &str, more: Value) -> Value {
    let mut status = json!({
        "name": "Effect",
        "icon": "icons/status.png",
        "kind": kind,
        "description": "An effect.",
    });
    for (field, value) in more.as_object().expect("fields") {
        status[field] = value.clone();
    }
    status
}

fn boost_by_power() -> Value {
    json!({ "boost": { "stat": "max_health", "by": { "type": "own", "own": "power" } } })
}

fn every(seconds: f32, act: &str) -> Value {
    let amount = json!({ "type": "own", "own": "power" });
    let bearer = json!({ "type": "bearer" });
    let step = match act {
        "damage" => json!({ "damage": { "type": "none", "amount": amount, "who": bearer } }),
        _ => json!({ "heal": { "amount": amount, "who": bearer } }),
    };
    chain(json!({ "every": { "seconds": seconds } }), json!([step]))
}

/// A consumable one of which goes with each use, doing `steps`.
fn usable(steps: Value) -> Value {
    json!({
        "category": "material",
        "stack": 5,
        "used_up": true,
        "script": chain(json!({ "when_used": {} }), steps),
    })
}

fn boosting(stat: &str, by: f32) -> Value {
    json!({ "boost": { "stat": stat, "by": by } })
}

fn warding(statuses: Value) -> Value {
    json!({ "ward": { "statuses": statuses } })
}

fn sharing(stat: &str, by: f32) -> Value {
    json!({ "boost": { "stat": stat, "by": by, "share": true } })
}

/// A status that puts `status` on its bearer as they use a skill of the type `kind`.
fn listening(kind: &str, status: &str) -> Value {
    json!({ "script": chain(json!({ "when_using_skill": { "skills": [path("skill_types", kind)] } }), json!([
        { "apply": { "status": status, "for": "until_removed", "who": { "type": "bearer" } } },
    ])) })
}

/// A creature hostile from the start, which only ever stands about.
fn resting() -> Value {
    json!({ "script": script(json!({
        "when_started": { "when_started": {}, "to": { "next": "set_attitude" } },
        "set_attitude": { "set_attitude": { "attitude": "hostile" }, "to": { "next": "repeat" } },
        "repeat": { "repeat": {}, "to": { "each_time": "wait" } },
        "wait": { "wait": { "seconds": 0 }, "to": { "next": "repeat" } },
    })) })
}

fn use_item(sim: &mut Sim, player: Entity, key: &str) {
    sim.give(player, key, 1);
    let slot = sim.slot_of(player, key);
    let conn = sim.conn(1);
    sim.send(conn, UseItemRequest { slot });
    sim.run(0.5);
}

fn knows_fireball(sim: &mut Sim, player: Entity) {
    sim.world
        .entity_mut(player)
        .insert(skill::Learned(BTreeMap::from([(
            NodeKey::from("fireball"),
            Rank(1),
        )])));
}

fn use_fireball(sim: &mut Sim, at: Pos<Meters>) {
    let conn = sim.conn(1);
    let fireball = sim.id::<SkillDef>("fireball");
    sim.send(
        conn,
        UseSkillRequest {
            skill: fireball,
            aim: SkillAim::Point(at.into()),
        },
    );
}

/// A hostile dummy that stands where it's put and never fights back.
fn dummy(sim: &mut Sim, at: Pos<Meters>) -> Entity {
    let area = sim.id::<AreaDef>("clinic");
    let def = sim.id::<NpcDef>("dummy");
    let dummy = npc::spawn(&mut sim.world, def, at, area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.tick();
    dummy
}

fn statuses(sim: &Sim, who: Entity) -> Statuses {
    sim.world.get::<Statuses>(who).cloned().unwrap_or_default()
}

fn playing(sim: &mut Sim, vfx: &str, on: Entity) -> bool {
    instance(sim, vfx, on).is_some()
}

fn instance(sim: &mut Sim, vfx: &str, on: Entity) -> Option<Entity> {
    let wanted = sim.id::<VfxDef>(vfx);
    sim.world
        .query::<(Entity, &VfxInstance)>()
        .iter(&sim.world)
        .find(|(_, instance)| instance.vfx == wanted && instance.site == VfxSite::Actor(on))
        .map(|(entity, _)| entity)
}
