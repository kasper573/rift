use bevy_ecs::prelude::*;
use engine::core::math::Offset;
use engine::systems::actor::Hurt;
use engine::systems::area::AreaDef;
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::combat::{self, Attackers, Attitude, Blow, Landed, Verdict};
use engine::systems::movement::{self, position};
use engine::systems::notification::NotificationKind;
use engine::systems::notification::pop::{PopSubject, PoppedBlow, PoppedPart};
use engine::systems::npc::{self, NpcDef};
use engine::systems::stat::{self, StatKind};
use engine::systems::status::traits::Traits;
use engine::systems::status::{self, StatusEffectDef, StatusEffectId};
use engine::systems::{actor, region};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path, sent};

#[test]
fn a_blow_is_mitigated_by_what_its_target_and_its_attacker_hold() {
    let (mut sim, player, dummy) = yard();
    let [fire, slashing] = ["fire", "slashing"].map(|of| sim.id::<DamageTypeDef>(of));
    let blow = move |amount: f32, of| Blow {
        of,
        ..Blow::plain(dummy, Some(player), amount)
    };
    let came = |sim: &mut Sim, blow: Blow| {
        let before = stat::current_health(&sim.world, blow.target);
        let landed = combat::strike(&mut sim.world, blow);
        let taken = before - stat::current_health(&sim.world, blow.target);
        assert!((taken - landed.dealt).abs() < 1e-3, "it takes what it says");
        landed
    };
    let hold = |sim: &mut Sim, who: Entity, by: Option<Entity>, held: &[&str]| {
        for status in held {
            let status = sim.id::<StatusEffectDef>(status);
            status::apply_by(&mut sim.world, who, by, status, 1.0, None);
        }
        sim.run(0.5);
    };
    let lift = |sim: &mut Sim, who: Entity, held: &[&str]| {
        for status in held {
            let status = sim.id::<StatusEffectDef>(status);
            status::remove(&mut sim.world, who, status);
        }
        sim.run(0.5);
    };
    let is = |landed: Landed, dealt: f32, verdict: Verdict, case: &str| {
        assert!(
            (landed.dealt - dealt).abs() < 1e-3 && landed.verdict == verdict,
            "{case}: {landed:?}, not {dealt} {verdict:?}"
        );
    };

    is(
        came(&mut sim, blow(20.0, Some(fire))),
        20.0,
        Verdict::Plain,
        "nothing held",
    );

    hold(&mut sim, dummy, None, &["kindling"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        30.0,
        Verdict::Weak,
        "a weakness",
    );
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        20.0,
        Verdict::Plain,
        "a weakness to another type",
    );
    is(
        came(&mut sim, blow(20.0, None)),
        20.0,
        Verdict::Plain,
        "a blow of no type",
    );
    hold(&mut sim, dummy, None, &["tinder", "straw"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        40.0,
        Verdict::Weak,
        "weaknesses past the floor",
    );
    lift(&mut sim, dummy, &["kindling", "tinder", "straw"]);

    hold(&mut sim, dummy, None, &["ember_ward"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        12.0,
        Verdict::Resisted,
        "a resistance",
    );
    hold(&mut sim, dummy, None, &["ash_ward", "soot_ward"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        5.0,
        Verdict::Resisted,
        "resistances past the cap",
    );
    lift(&mut sim, dummy, &["ember_ward", "ash_ward", "soot_ward"]);

    hold(&mut sim, dummy, None, &["charm"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        19.0,
        Verdict::Plain,
        "a share too small to tell",
    );
    lift(&mut sim, dummy, &["charm"]);

    hold(&mut sim, dummy, None, &["fireproof", "kindling"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        0.0,
        Verdict::Immune,
        "immune to a type, whatever else is held",
    );
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        20.0,
        Verdict::Plain,
        "and to no other",
    );
    lift(&mut sim, dummy, &["fireproof", "kindling"]);
    hold(&mut sim, dummy, None, &["icebound"]);
    is(
        came(&mut sim, blow(20.0, None)),
        0.0,
        Verdict::Immune,
        "immune to all damage",
    );
    lift(&mut sim, dummy, &["icebound"]);

    hold(&mut sim, player, None, &["enraged"]);
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        25.0,
        Verdict::Plain,
        "might",
    );
    hold(&mut sim, player, None, &["pyromancy"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        35.0,
        Verdict::Plain,
        "might for a type adds to might for all",
    );
    lift(&mut sim, player, &["enraged", "pyromancy"]);

    hold(&mut sim, dummy, Some(player), &["marked"]);
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        30.0,
        Verdict::Weak,
        "a test that holds for the blow",
    );
    let stranger = Blow {
        attacker: None,
        ..blow(20.0, Some(fire))
    };
    is(
        came(&mut sim, stranger),
        20.0,
        Verdict::Plain,
        "a test that does not",
    );
    lift(&mut sim, dummy, &["marked"]);

    hold(&mut sim, dummy, None, &["plated"]);
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        10.0,
        Verdict::Plain,
        "Armor on a type it lowers",
    );
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        20.0,
        Verdict::Plain,
        "Armor on a type it does not lower",
    );
    let pierce = Blow {
        penetration: 50.0,
        ..blow(20.0, Some(slashing))
    };
    is(
        came(&mut sim, pierce),
        20.0 * 100.0 / 150.0,
        Verdict::Plain,
        "the blow's own penetration",
    );
    hold(&mut sim, player, None, &["honed"]);
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        20.0 * 100.0 / 150.0,
        Verdict::Plain,
        "its attacker's Armor Penetration",
    );
    is(
        came(&mut sim, pierce),
        15.0,
        Verdict::Plain,
        "both together",
    );
    is(
        came(&mut sim, blow(20.0, Some(fire))),
        20.0,
        Verdict::Plain,
        "penetration on a type Armor does not lower",
    );
    hold(&mut sim, dummy, None, &["ember_ward", "slash_ward"]);
    lift(&mut sim, player, &["honed"]);
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        6.0,
        Verdict::Resisted,
        "Armor and a resistance each take their share",
    );
    lift(&mut sim, dummy, &["ember_ward", "slash_ward"]);
    hold(&mut sim, dummy, None, &["sundered"]);
    is(
        came(&mut sim, blow(20.0, Some(slashing))),
        20.0,
        Verdict::Plain,
        "Armor lowered to none",
    );
    is(
        came(&mut sim, pierce),
        20.0,
        Verdict::Plain,
        "penetration against no Armor",
    );
    lift(&mut sim, dummy, &["plated", "sundered"]);

    let full = stat::current_health(&sim.world, dummy);
    sim.world.entity_mut(dummy).remove::<Attackers>();
    hold(&mut sim, dummy, Some(player), &["burning"]);
    sim.later(1.0);
    assert_eq!(
        stat::current_health(&sim.world, dummy),
        full - 4.0,
        "a tick is a blow"
    );
    assert_eq!(
        sim.world.get::<Attackers>(dummy).map(|by| by.ids.clone()),
        Some(vec![player]),
        "whoever put the status on is who its ticks are the blows of"
    );
    hold(&mut sim, dummy, None, &["ember_ward"]);
    let before = stat::current_health(&sim.world, dummy);
    sim.later(1.0);
    assert!(
        (before - stat::current_health(&sim.world, dummy) - 2.4).abs() < 1e-3,
        "a tick is mitigated as it lands"
    );
    lift(&mut sim, dummy, &["burning", "ember_ward"]);

    hold(&mut sim, player, None, &["leeching"]);
    let fed = sim.id::<StatusEffectDef>("fed");
    came(&mut sim, blow(5.0, Some(slashing)));
    sim.run(0.5);
    assert!(
        !status::has(&sim.world, player, fed),
        "a blow of another type than the one an answer is narrowed to"
    );
    came(&mut sim, blow(5.0, Some(fire)));
    sim.run(0.5);
    assert!(
        status::has(&sim.world, player, fed),
        "a blow dealt is answered by its dealer"
    );
    lift(&mut sim, player, &["leeching", "fed"]);

    hold(&mut sim, dummy, None, &["thorned"]);
    hold(&mut sim, player, None, &["thorned"]);
    let (mine, theirs) = (
        stat::current_health(&sim.world, player),
        stat::current_health(&sim.world, dummy),
    );
    came(&mut sim, blow(10.0, None));
    sim.run(0.5);
    assert_eq!(
        (
            mine - stat::current_health(&sim.world, player),
            theirs - stat::current_health(&sim.world, dummy)
        ),
        (3.0, 10.0),
        "a blow dealt in answer to a blow is answered by none"
    );
    lift(&mut sim, dummy, &["thorned"]);
    lift(&mut sim, player, &["thorned"]);

    let shelled = sim.id::<StatusEffectDef>("shelled");
    let shell = |sim: &mut Sim, points: f32| {
        status::apply_by(&mut sim.world, dummy, None, shelled, points, None);
        sim.run(0.5);
    };
    let shield_left = |sim: &Sim| stat::effective(&sim.world, dummy, StatKind::Shield);
    let flinches = |sim: &Sim| sim.world.get::<Hurt>(dummy).map_or(0, |hurt| hurt.0);
    let took = |landed: Landed, dealt: f32, absorbed: f32, broke: bool, case: &str| {
        assert!(
            (landed.dealt - dealt).abs() < 1e-3
                && (landed.absorbed - absorbed).abs() < 1e-3
                && landed.broke == broke,
            "{case}: {landed:?}, not {dealt} to health and {absorbed} to shields"
        );
    };
    let harder = |amount: f32, to_shields: f32| Blow {
        to_shields,
        ..blow(amount, Some(slashing))
    };

    shell(&mut sim, 30.0);
    let flinched = flinches(&sim);
    took(
        came(&mut sim, blow(20.0, None)),
        0.0,
        20.0,
        false,
        "a shield takes a blow whole",
    );
    assert_eq!(
        flinches(&sim),
        flinched,
        "a blow health doesn't feel moves no one"
    );
    took(
        came(&mut sim, blow(20.0, None)),
        10.0,
        10.0,
        true,
        "and what it can't cover reaches health",
    );
    assert_eq!(flinches(&sim), flinched + 1, "which flinches");

    shell(&mut sim, 30.0);
    hold(&mut sim, dummy, None, &["icebound"]);
    took(
        came(&mut sim, blow(20.0, None)),
        0.0,
        0.0,
        false,
        "an immune blow takes no shield",
    );
    assert_eq!(shield_left(&sim), 30.0);
    lift(&mut sim, dummy, &["icebound"]);
    hold(&mut sim, dummy, None, &["plated"]);
    took(
        came(&mut sim, blow(20.0, Some(slashing))),
        0.0,
        10.0,
        false,
        "Armor lowers a blow before shields take it",
    );
    lift(&mut sim, dummy, &["plated"]);

    shell(&mut sim, 60.0);
    took(
        came(&mut sim, harder(20.0, 10.0)),
        20.0 - 60.0 / 11.0,
        60.0,
        true,
        "a blow harder on shields breaks one, and the rest reaches health at its plain strength",
    );
    shell(&mut sim, 300.0);
    took(
        came(&mut sim, harder(20.0, 10.0)),
        0.0,
        220.0,
        false,
        "a large enough shield holds",
    );
    lift(&mut sim, dummy, &["shelled"]);
    took(
        came(&mut sim, harder(20.0, 10.0)),
        20.0,
        0.0,
        false,
        "with no shield, nothing more",
    );
    shell(&mut sim, 300.0);
    hold(&mut sim, player, None, &["shield_breaking"]);
    took(
        came(&mut sim, harder(20.0, 0.0)),
        0.0,
        220.0,
        false,
        "might against shields alone",
    );
    lift(&mut sim, player, &["shield_breaking"]);
    hold(&mut sim, player, None, &["soft_on_shields"]);
    took(
        came(&mut sim, harder(20.0, 0.0)),
        0.0,
        20.0,
        false,
        "a blow never lands softer on shields than on health",
    );
    lift(&mut sim, player, &["soft_on_shields"]);

    hold(&mut sim, player, None, &["gap_finder"]);
    let held = sim
        .world
        .get::<Traits>(player)
        .expect("what its statuses hold");
    assert_eq!(
        sent(held),
        *held,
        "its client is told what it holds, might of every kind, whole"
    );
    shell(&mut sim, 10.0);
    took(
        came(&mut sim, blow(20.0, None)),
        15.0,
        10.0,
        true,
        "might against the shielded raises the whole blow",
    );
    took(
        came(&mut sim, blow(20.0, None)),
        20.0,
        0.0,
        false,
        "and the unshielded take it plain",
    );
    lift(&mut sim, player, &["gap_finder"]);

    let felt = |sim: &mut Sim, landing: Blow| {
        stat::refill(&mut sim.world, player, stat::Vital::Health);
        let before = stat::current_health(&sim.world, player);
        came(sim, landing);
        sim.run(0.5);
        before - stat::current_health(&sim.world, player)
    };
    hold(&mut sim, dummy, None, &["counting"]);
    shell(&mut sim, 30.0);
    assert_eq!(
        felt(&mut sim, blow(4.0, None)),
        4.0,
        "a blow its shield takes whole still sets off what answers it, as what it came to"
    );
    shell(&mut sim, 10.0);
    assert_eq!(
        felt(&mut sim, harder(16.0, 1.0)),
        16.0,
        "what it came to counts the part shields covered, never the points they lost"
    );
    lift(&mut sim, dummy, &["counting"]);
    hold(&mut sim, dummy, None, &["absorbing"]);
    shell(&mut sim, 10.0);
    assert_eq!(
        felt(&mut sim, harder(16.0, 1.0)),
        10.0,
        "the points shields lost"
    );
    lift(&mut sim, dummy, &["absorbing"]);
    hold(&mut sim, dummy, None, &["stormshell"]);
    assert_eq!(
        felt(&mut sim, blow(5.0, None)),
        0.0,
        "a shield that holds answers nothing"
    );
    assert_eq!(
        felt(&mut sim, blow(15.0, None)),
        10.0,
        "a shield that answers its breaking, on whoever broke it"
    );
    sim.run(0.5);
    assert!(
        !status::has(&sim.world, dummy, sim.id::<StatusEffectDef>("stormshell")),
        "and ends once it has"
    );
}

#[test]
fn the_blows_one_effect_lands_at_once_pop_as_one_number() {
    let (mut sim, player, dummy) = yard();
    sim.add(combat::tell_blows);
    let [fire, slashing] = ["fire", "slashing"].map(|of| sim.id::<DamageTypeDef>(of));
    let [searing, fireproof, icebound, shelled] = ["searing", "fireproof", "icebound", "shelled"]
        .map(|status| sim.id::<StatusEffectDef>(status));
    let popped = |sim: &mut Sim, held: Option<StatusEffectId>| {
        if let Some(held) = held {
            status::apply_by(&mut sim.world, dummy, None, held, 1.0, None);
        }
        sim.run(0.1);
        sim.forget_notified();
        sim.run(1.0);
        let pops: Vec<(String, PoppedPart, Vec<PoppedBlow>)> = sim
            .notified(1)
            .into_iter()
            .filter_map(|sent| match sent.notification.kind {
                NotificationKind::Pop {
                    subject: PopSubject::Blows { blows, tick, part },
                    ..
                } => {
                    assert_eq!(tick, Some(searing), "told as the status's own");
                    let text = sent.notification.text.plain_words(sim.content());
                    Some((text, part, blows))
                }
                _ => None,
            })
            .collect();
        pops
    };
    let blow = |amount, of, verdict| PoppedBlow {
        amount,
        absorbed: 0.0,
        of: Some(of),
        verdict,
    };
    let shielded = |amount, absorbed, of| PoppedBlow {
        absorbed,
        ..blow(amount, of, Verdict::Plain)
    };
    let health = PoppedPart::Health;
    status::apply_by(&mut sim.world, dummy, Some(player), searing, 1.0, None);

    assert_eq!(
        popped(&mut sim, None),
        [(
            "5".to_owned(),
            health,
            vec![
                blow(3.0, fire, Verdict::Plain),
                blow(2.0, slashing, Verdict::Plain)
            ]
        )],
        "two blows of one script's run, as their total"
    );
    status::apply_by(&mut sim.world, dummy, None, shelled, 10.0, None);
    let taken_whole = vec![shielded(0.0, 3.0, fire), shielded(0.0, 2.0, slashing)];
    assert_eq!(
        popped(&mut sim, None),
        [("5".to_owned(), PoppedPart::Shields, taken_whole)],
        "what shields took whole pops as theirs alone"
    );
    status::apply_by(&mut sim.world, dummy, None, shelled, 4.0, None);
    let broken = vec![shielded(0.0, 3.0, fire), shielded(1.0, 1.0, slashing)];
    assert_eq!(
        popped(&mut sim, None),
        [
            ("4".to_owned(), PoppedPart::Shields, broken.clone()),
            ("1".to_owned(), health, broken)
        ],
        "a shield broken pops what it took, then what health took"
    );
    assert_eq!(
        popped(&mut sim, Some(fireproof)),
        [(
            "2".to_owned(),
            health,
            vec![
                blow(0.0, fire, Verdict::Immune),
                blow(2.0, slashing, Verdict::Plain)
            ]
        )],
        "the total of what got through"
    );
    assert_eq!(
        popped(&mut sim, Some(icebound)),
        [(
            String::new(),
            health,
            vec![
                blow(0.0, fire, Verdict::Immune),
                blow(0.0, slashing, Verdict::Immune)
            ]
        )],
        "no number when none could touch it"
    );
}

/// A yard with a player and a hostile dummy in it, and the statuses that hold each trait.
fn yard() -> (Sim, Entity, Entity) {
    let resist = |damage: Option<&str>, by: Value| {
        let mut node = json!({ "type": "resist", "by": by });
        if let Some(damage) = damage {
            node["damage"] = json!(path("damage_type", damage));
        }
        node
    };
    let fire = Some("fire");
    let held: Vec<(&str, Value)> = vec![
        ("kindling", resist(fire, json!(-0.5))),
        ("tinder", resist(fire, json!(-0.4))),
        ("straw", resist(fire, json!(-0.4))),
        ("ember_ward", resist(fire, json!(0.4))),
        ("ash_ward", resist(fire, json!(0.4))),
        ("soot_ward", resist(fire, json!(0.4))),
        ("slash_ward", resist(Some("slashing"), json!(0.4))),
        ("charm", resist(None, json!(0.05))),
        ("fireproof", resist(fire, json!("immune"))),
        ("icebound", resist(None, json!("immune"))),
        ("enraged", json!({ "type": "empower", "by": 0.25 })),
        (
            "pyromancy",
            json!({ "type": "empower", "damage": path("damage_type", "fire"), "by": 0.5 }),
        ),
        (
            "marked",
            json!({
                "type": "resist",
                "damage": path("damage_type", "fire"),
                "by": -0.5,
                "when": {
                    "type": "equal",
                    "a": { "type": "event", "event": "attacker" },
                    "b": { "type": "status_source" },
                },
            }),
        ),
        (
            "plated",
            json!({ "type": "boost", "stat": "armor", "by": 50.0 }),
        ),
        (
            "sundered",
            json!({ "type": "boost", "stat": "armor", "by": -80.0 }),
        ),
        (
            "honed",
            json!({ "type": "boost", "stat": "armor_penetration", "by": 50.0 }),
        ),
        (
            "fed",
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        ),
        (
            "shelled",
            json!({ "type": "shield", "by": { "type": "status_power" } }),
        ),
        (
            "shield_breaking",
            json!({ "type": "empower", "by": 10.0, "to": "shields" }),
        ),
        (
            "soft_on_shields",
            json!({ "type": "empower", "by": -20.0, "to": "shields" }),
        ),
        (
            "gap_finder",
            json!({
                "type": "empower",
                "by": 0.25,
                "when": { "type": "shielded", "actor": { "type": "event", "event": "target" } },
            }),
        ),
    ];
    let mut game = Game::new()
        .area("yard", &Map::open(13, 9), json!([]))
        .hero("yard", 4.0, 4.0)
        .asset("icons/status.png", testkit::png(1, 1))
        .row("damage_type", "fire", damage_type(false))
        .row("damage_type", "slashing", damage_type(true))
        .npc("dummy", 10_000.0, json!([]))
        .shader("damage_pop")
        .shader("immune_pop")
        .vfx("struck_weak")
        .vfx("struck_resisted")
        .vfx("struck_immune")
        .vfx("defeated")
        .vfx("shield_absorbed")
        .sfx("ui_refuse");
    for (name, node) in held {
        let script = format!("{name}_held");
        game = game.row("status_effect", name, effect(&script)).script(
            &script,
            "status_effect",
            json!({
                "activated": { "type": "on", "event": "activated", "next": "hold" },
                "hold": node,
            }),
        );
    }
    let content = game
        .row("status_effect", "burning", effect("burning_ticks"))
        .script(
            "burning_ticks",
            "status_effect",
            json!({
                "every": { "type": "on", "event": "interval", "seconds": 1.0, "next": "burn" },
                "burn": { "type": "damage", "of": path("damage_type", "fire"), "by": 4.0 },
            }),
        )
        .row("status_effect", "searing", effect("searing_ticks"))
        .script(
            "searing_ticks",
            "status_effect",
            json!({
                "every": { "type": "on", "event": "interval", "seconds": 1.0, "next": "burn" },
                "burn": {
                    "type": "damage",
                    "of": path("damage_type", "fire"),
                    "by": 3.0,
                    "next": "cut",
                },
                "cut": { "type": "damage", "of": path("damage_type", "slashing"), "by": 2.0 },
            }),
        )
        .row("status_effect", "leeching", effect("leeching_feeds"))
        .script(
            "leeching_feeds",
            "status_effect",
            json!({
                "fed": {
                    "type": "on",
                    "event": "dealt",
                    "damage": path("damage_type", "fire"),
                    "next": "feed",
                },
                "feed": { "type": "apply_status", "effect": path("status_effect", "fed") },
            }),
        )
        .row("status_effect", "counting", effect("counting_back"))
        .script("counting_back", "status_effect", back_by("amount"))
        .row("status_effect", "absorbing", effect("absorbing_back"))
        .script("absorbing_back", "status_effect", back_by("absorbed"))
        .row("status_effect", "stormshell", effect("stormshell_back"))
        .script(
            "stormshell_back",
            "status_effect",
            json!({
                "activated": { "type": "on", "event": "activated", "next": "hold" },
                "hold": { "type": "shield", "by": 15.0 },
                "hurt": { "type": "on", "event": "struck", "next": "broken" },
                "broken": {
                    "type": "if",
                    "test": { "type": "event", "event": "broke_shield" },
                    "yes": "back",
                },
                "back": {
                    "type": "damage",
                    "who": { "type": "event", "event": "attacker" },
                    "by": 10.0,
                },
            }),
        )
        .row("status_effect", "thorned", effect("thorned_back"))
        .script(
            "thorned_back",
            "status_effect",
            json!({
                "hurt": { "type": "on", "event": "struck", "next": "back" },
                "back": {
                    "type": "damage",
                    "who": { "type": "event", "event": "attacker" },
                    "by": 3.0,
                },
            }),
        )
        .load();
    let mut sim = Sim::new(content);
    sim.serve("yard")
        .add((movement::file_by_chunk, status::expire))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    region::hold_whole(&mut sim.world);
    let player = sim.join(1);
    let at = position(&sim.world, player).expect("position") + Offset::new(3.0, 0.0);
    let (area, def) = (sim.id::<AreaDef>("yard"), sim.id::<NpcDef>("dummy"));
    let dummy = npc::spawn(&mut sim.world, def, at, area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.run(0.5);
    (sim, player, dummy)
}

/// A script that answers a blow struck with one back at whoever dealt it, of what the blow's
/// `field` reads.
fn back_by(field: &str) -> Value {
    json!({
        "hurt": { "type": "on", "event": "struck", "next": "back" },
        "back": {
            "type": "damage",
            "who": { "type": "event", "event": "attacker" },
            "by": { "type": "event", "event": field },
        },
    })
}

fn damage_type(armor: bool) -> Value {
    json!({ "name": "Damage", "icon": "icons/status.png", "armor": armor })
}

fn effect(script: &str) -> Value {
    json!({
        "name": "Effect",
        "icon": "icons/status.png",
        "category": "debuff",
        "modules": [{ "type": "script", "script": path("script", script) }],
    })
}
