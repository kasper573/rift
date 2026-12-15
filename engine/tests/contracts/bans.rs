use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use engine::core::math::Pos;
use engine::core::time::WallClock;
use engine::core::units::{Meters, Seconds, Storey};
use engine::systems::actor::skeleton::MoveName;
use engine::systems::actor::{self, Motion, playing::Playing};
use engine::systems::area::AreaDef;
use engine::systems::class::NodeKey;
use engine::systems::combat::{self, AttackRequest, Attitude};
use engine::systems::held_ground;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::{self, PickupRequest, UseItemRequest};
use engine::systems::movement::{self, MoveRequest, MoveSeq, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::reach::ReachIntent;
use engine::systems::resource::{self, GatherRequest, StopGathering};
use engine::systems::skill::{
    self, CastAim, CastWay, Casting, Cooldowns, Rank, SkillDef, UseSkillRequest,
};
use engine::systems::stat;
use engine::systems::status::{self, StatusEffectDef};
use serde_json::{Value, json};
use testkit::{APEX, BODY, Game, Map, Sim, path, rig_clips};

const HOME: Pos<Meters> = Pos::new(4.0, 4.0);
const AWAY: Pos<Meters> = Pos::new(10.0, 4.0);
/// Where a monster wanders, out of the way of the player's walks.
const WANDERS_AT: Pos<Meters> = Pos::new(3.0, 7.5);

#[test]
fn a_ban_stops_what_it_names_for_as_long_as_it_is_held() {
    let (mut sim, player, dummy) = yard();

    walk(&mut sim, AWAY);
    sim.run(0.3);
    hold(&mut sim, player, "rooted", 2.0);
    sim.run(0.5);
    let halted = position(&sim.world, player).expect("position");
    walk(&mut sim, AWAY);
    sim.run(0.5);
    assert_eq!(
        (position(&sim.world, player), refused(&mut sim)),
        (Some(halted), Some("Rooted: you can't move".to_owned())),
        "a ban on moving halts a walk under way and refuses the next"
    );
    assert!(halted.x > HOME.x && halted.x < AWAY.x);
    sim.run(2.0);
    walk(&mut sim, AWAY);
    assert!(
        sim.run_until(8.0, |world| position(world, player) == Some(AWAY)),
        "a ban holds no longer than what holds it"
    );

    hold(&mut sim, player, "silenced", 3.0);
    sim.run(0.2);
    cast(&mut sim, "bolt");
    cast(&mut sim, "jab");
    sim.run(1.5);
    assert_eq!(
        (
            carries(&sim, player, "landed"),
            carries(&sim, player, "jabbed"),
            refused(&mut sim),
        ),
        (
            false,
            true,
            Some("Silenced: you can't use Spell skills".to_owned())
        ),
        "a ban on skills of some types stops those and no other"
    );

    hold(&mut sim, player, "stunned", 1.0);
    sim.run(0.2);
    cast(&mut sim, "bolt");
    sim.run(0.2);
    assert_eq!(
        refused(&mut sim),
        Some("Silenced: you can't use Spell skills".to_owned()),
        "of two bans on a skill, the one that lifts last is to blame"
    );
    lift(&mut sim, player, &["silenced", "jabbed"]);

    hold(&mut sim, player, "stunned", 1.0);
    sim.give(player, "tonic", 1);
    let slot = sim.slot_of(player, "tonic");
    let conn = sim.conn(1);
    sim.send(conn, UseItemRequest { slot });
    sim.run(0.1);
    let mut refusals = vec![refused(&mut sim)];
    sim.send(conn, PickupRequest { target: dummy });
    sim.run(0.1);
    refusals.push(refused(&mut sim));
    sim.send(conn, GatherRequest { target: dummy });
    sim.run(0.1);
    refusals.push(refused(&mut sim));
    sim.send(conn, InteractRequest { target: dummy });
    sim.run(0.1);
    refusals.push(refused(&mut sim));
    cast(&mut sim, "jab");
    sim.run(0.1);
    refusals.push(refused(&mut sim));
    cast(&mut sim, "roll");
    sim.run(0.2);
    assert_eq!(
        refusals,
        [
            "Stunned: you can't use items",
            "Stunned: you can't pick things up",
            "Stunned: you can't gather",
            "Stunned: you can't interact",
            "Stunned: you can't use this",
        ]
        .map(|refusal| Some(refusal.to_owned())),
    );
    assert_eq!(
        (
            sim.count(player, "tonic"),
            carries(&sim, player, "jabbed"),
            carries(&sim, player, "rolled"),
        ),
        (1, false, true),
        "a ban on every skill but some types spares those"
    );

    hold(&mut sim, dummy, "shackled", 5.0);
    sim.run(0.2);
    let jab = sim.id::<SkillDef>("jab");
    assert!(
        skill::cast(&mut sim.world, dummy, jab, CastAim::None, CastWay::Lent).is_err(),
        "a ban on every skill stops whoever holds it, a monster as a player"
    );

    let wanderer = wanderer(&sim);
    hold(&mut sim, wanderer, "rooted", 3.0);
    sim.run(0.3);
    let held_at = position(&sim.world, wanderer);
    let mut shown = Vec::new();
    for _ in 0..60 {
        sim.tick();
        let action = sim
            .world
            .get::<actor::Actor>(wanderer)
            .expect("actor")
            .action;
        if !shown.contains(&action) {
            shown.push(action);
        }
    }
    assert_eq!(
        (position(&sim.world, wanderer), shown),
        (held_at, vec![actor::Action::Idle]),
        "a monster held by a ban on moving stands idle where it is, though it would wander"
    );
    assert!(
        sim.run_until(8.0, |world| position(world, wanderer) != held_at),
        "a monster wanders again once the ban lifts"
    );
}

#[test]
fn a_ban_cuts_short_the_skill_its_holder_is_using() {
    let (mut sim, player, dummy) = yard();
    let lance = sim.id::<SkillDef>("lance");

    let conn = sim.conn(1);
    sim.send(
        conn,
        UseSkillRequest {
            skill: lance,
            aim: CastAim::Actor(dummy),
        },
    );
    sim.run(0.3);
    assert!(sim.world.get::<ReachIntent>(player).is_some());
    hold(&mut sim, player, "silenced", 2.0);
    sim.run(0.5);
    let now = sim.world.resource::<WallClock>().now;
    assert_eq!(
        (
            sim.world.get::<ReachIntent>(player).is_some(),
            cooling(&sim, player, "lance", now),
            carries(&sim, player, "landed"),
        ),
        (false, false, false),
        "a cast cut before it is performed costs nothing"
    );
    sim.run(2.0);

    cast(&mut sim, "bolt");
    assert!(sim.run_until(2.0, |world| world.get::<Playing>(player).is_some()));
    hold(&mut sim, player, "silenced", 2.0);
    sim.run(0.5);
    let now = sim.world.resource::<WallClock>().now;
    assert_eq!(
        (
            sim.world.get::<Playing>(player).is_some(),
            carries(&sim, player, "fizzled"),
            cooling(&sim, player, "bolt", now),
        ),
        (false, true, true),
        "a skill cut after it began keeps what it spent, and what it waits on is interrupted"
    );
    sim.run(3.0);
    assert!(
        !carries(&sim, player, "landed"),
        "no later step of a skill cut short runs"
    );

    lift(&mut sim, player, &["fizzled"]);
    cast(&mut sim, "bolt");
    assert!(sim.run_until(2.0, |world| world.get::<Playing>(player).is_some()));
    let apex = sim.world.get::<Playing>(player).expect("the chant").apex;
    let two_ticks = Seconds(2.0 * engine::systems::TICK_HZ.period().as_secs_f32());
    while sim.world.resource::<WallClock>().now.after(two_ticks) < apex {
        sim.tick();
    }
    let hush = sim.id::<SkillDef>("hush");
    skill::casting::cast(
        &mut sim.world,
        dummy,
        hush,
        CastAim::Actor(player),
        skill::CastWay::Lent,
    )
    .expect("the dummy hushes the player");
    sim.run(0.5);
    assert_eq!(
        (
            carries(&sim, player, "landed"),
            carries(&sim, player, "fizzled")
        ),
        (false, true),
        "a ban another's skill puts on takes hold at once, cutting short a skill about to land"
    );

    cast(&mut sim, "jab");
    sim.run(0.2);
    hold(&mut sim, player, "silenced", 2.0);
    sim.run(1.5);
    assert!(
        carries(&sim, player, "jabbed"),
        "a ban that does not bar the skill under way leaves it be"
    );
    lift(&mut sim, player, &["jabbed"]);
    sim.run(1.0);

    cast(&mut sim, "jab");
    sim.run(0.2);
    hold(&mut sim, player, "shackled", 2.0);
    sim.run(1.5);
    assert!(
        !carries(&sim, player, "jabbed"),
        "a step a cut skill had not come to does not run"
    );
}

#[test]
fn a_skill_with_a_cast_time_is_readied_that_long_and_costs_nothing_until_it_is_performed() {
    let (mut sim, player, _) = yard();
    let ritual = sim.id::<SkillDef>("ritual");
    let chanting = |sim: &Sim| {
        sim.world
            .get::<Playing>(player)
            .filter(|playing| playing.motion == Motion::Move(MoveName::new("chant")))
            .filter(|playing| playing.repeats)
            .map(|playing| playing.ends)
    };
    let readying = |sim: &Sim| {
        let now = sim.world.resource::<WallClock>().now;
        (
            sim.world.get::<Casting>(player).map(|cast| cast.skill),
            chanting(sim).is_some(),
            cooling(sim, player, "ritual", now),
            carries(sim, player, "invoked"),
        )
    };

    cast(&mut sim, "ritual");
    sim.run(0.3);
    let began = sim.world.get::<Casting>(player).copied();
    assert_eq!(
        (
            began.map(|cast| cast.until.since(cast.since)),
            readying(&sim)
        ),
        (Some(Seconds(3.0)), (Some(ritual), true, false, false)),
        "its caster readies it for the cast time, with nothing spent yet"
    );
    assert_eq!(
        chanting(&sim),
        began.map(|cast| cast.until),
        "and makes the cast's move over and over until the cast ends"
    );
    cast(&mut sim, "ritual");
    sim.run(2.2);
    assert_eq!(
        (sim.world.get::<Casting>(player).copied(), readying(&sim)),
        (began, (Some(ritual), true, false, false)),
        "asked for again, the cast under way goes on"
    );
    sim.run(1.0);
    assert_eq!(
        readying(&sim),
        (None, false, true, true),
        "the skill is performed as its cast time is up"
    );
    lift(&mut sim, player, &["invoked"]);
    sim.run(1.0);

    for cut in ["a ban on the skill", "a walk", "another skill"] {
        cast(&mut sim, "ritual");
        sim.run(0.5);
        assert_eq!(readying(&sim).0, Some(ritual), "{cut}");
        match cut {
            "a ban on the skill" => hold(&mut sim, player, "silenced", 1.0),
            "a walk" => walk(&mut sim, Pos::new(HOME.x, HOME.y + 1.0)),
            _ => cast(&mut sim, "roll"),
        }
        sim.run(0.3);
        assert_eq!(
            readying(&sim),
            (None, false, false, false),
            "{cut} cuts the cast, and its move with it"
        );
        sim.run(4.0);
        assert_eq!(
            readying(&sim),
            (None, false, false, false),
            "a cast cut short by {cut} is never performed, and cost nothing"
        );
        lift(&mut sim, player, &["rolled"]);
    }
}

#[test]
fn no_one_else_singles_out_an_actor_exempt_from_targeting() {
    let (mut sim, player, dummy) = yard();
    movement::relocate(&mut sim.world, player, Pos::new(AWAY.x - 1.0, AWAY.y));
    hold(&mut sim, dummy, "misted", 60.0);
    sim.run(0.2);

    let conn = sim.conn(1);
    let lance = sim.id::<SkillDef>("lance");
    let aim = CastAim::Actor(dummy);
    sim.send(conn, UseSkillRequest { skill: lance, aim });
    sim.run(0.5);
    let mut refusals = vec![refused(&mut sim)];
    sim.send(conn, AttackRequest { target: dummy });
    sim.run(0.5);
    refusals.push(refused(&mut sim));
    assert_eq!(
        (refusals, carries(&sim, dummy, "landed")),
        (vec![Some("Can't be singled out".to_owned()); 2], false),
    );

    let (burst, around) = (sim.id::<SkillDef>("burst"), position(&sim.world, player));
    let aim = CastAim::Point(around.expect("position").into());
    sim.send(conn, UseSkillRequest { skill: burst, aim });
    sim.run(0.5);
    assert!(
        carries(&sim, dummy, "singed"),
        "a skill that singles nobody out lands on whoever stands in it"
    );
}

/// A yard with a player who knows a spell that chants, a reflex and a plain skill that lands
/// after a wait, a dummy standing off, and the statuses that hold each ban.
fn yard() -> (Sim, Entity, Entity) {
    let caster = |name: &str, types: Value, script: &str| {
        json!({
            "name": name,
            "icon": "icons/status.png",
            "types": types,
            "target": { "type": "caster" },
            "levels": [{ "cost": 1, "stats": { "power": 1.0 } }],
            "modules": [{ "type": "script", "script": path("script", script) }],
        })
    };
    let marks =
        |mark: &str| json!({ "type": "apply_status", "effect": path("status_effect", mark) });
    let mut clips = rig_clips();
    clips.push(("chant", Seconds(2.0)));
    let mut game = Game::new()
        .skeleton_of(
            BODY,
            &clips,
            json!({
                "cues": [
                    { "clip": testkit::clip("attack"), "cues": [{ "at": APEX.0, "apex": true }] },
                    { "clip": testkit::clip("chant"), "cues": [{ "at": 1500.0, "apex": true }] },
                ],
            }),
        )
        .edit("skeleton", BODY, |body| {
            body["base"]["moves"] = json!({ "chant": testkit::clip("chant") });
        })
        .area("yard", &Map::open(16, 9), json!([]))
        .hero("yard", HOME.x, HOME.y)
        .edit("class", "hero", |hero| {
            hero["tree"] = json!({
                "bolt": { "skill": "bolt.skill.json", "at": { "x": 0.0, "y": 0.0 } },
                "roll": { "skill": "roll.skill.json", "at": { "x": 80.0, "y": 0.0 } },
                "jab": { "skill": "jab.skill.json", "at": { "x": 160.0, "y": 0.0 } },
                "lance": { "skill": "lance.skill.json", "at": { "x": 240.0, "y": 0.0 } },
                "burst": { "skill": "burst.skill.json", "at": { "x": 320.0, "y": 0.0 } },
                "ritual": { "skill": "ritual.skill.json", "at": { "x": 400.0, "y": 0.0 } },
            });
        })
        .asset("icons/status.png", testkit::png(1, 1))
        .row(
            "skill_type",
            "spell",
            json!({ "name": "Spell", "icon": "icons/status.png" }),
        )
        .row(
            "skill_type",
            "reflex",
            json!({ "name": "Reflex", "icon": "icons/status.png" }),
        )
        .row("skill", "bolt", {
            let mut bolt = caster("Bolt", json!([path("skill_type", "spell")]), "bolt_used");
            bolt["cooldown"] = json!(1.0);
            bolt
        })
        .script(
            "bolt_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "chant" },
                "chant": {
                    "type": "animate",
                    "move": "chant",
                    "wait": "apex",
                    "next": "land",
                    "interrupted": "fizzle",
                },
                "land": marks("landed"),
                "fizzle": marks("fizzled"),
            }),
        )
        .row(
            "skill",
            "roll",
            caster("Roll", json!([path("skill_type", "reflex")]), "roll_used"),
        )
        .script(
            "roll_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "roll" },
                "roll": marks("rolled"),
            }),
        )
        .row("skill", "ritual", {
            let mut ritual = caster(
                "Ritual",
                json!([path("skill_type", "spell")]),
                "ritual_used",
            );
            ritual["cooldown"] = json!(1.0);
            ritual["cast_time"] = json!({ "seconds": 3.0, "move": "chant" });
            ritual
        })
        .script(
            "ritual_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "invoke" },
                "invoke": marks("invoked"),
            }),
        )
        .row(
            "skill",
            "hush",
            json!({
                "name": "Hush",
                "icon": "icons/status.png",
                "target": { "type": "single", "affects": "enemy", "range": 50.0 },
                "levels": [{ "cost": 1, "stats": {} }],
                "modules": [{ "type": "script", "script": path("script", "hush_used") }],
            }),
        )
        .script(
            "hush_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "hush" },
                "hush": {
                    "type": "apply_status",
                    "who": { "type": "skill_targets" },
                    "effect": path("status_effect", "silenced"),
                    "seconds": 2.0,
                },
            }),
        )
        .row("skill", "jab", caster("Jab", json!([]), "jab_used"))
        .script(
            "jab_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "draw" },
                "draw": { "type": "wait", "seconds": 0.8, "at_most": 0.8, "next": "jab" },
                "jab": marks("jabbed"),
            }),
        )
        .row(
            "skill",
            "lance",
            json!({
                "name": "Lance",
                "icon": "icons/status.png",
                "types": [path("skill_type", "spell")],
                "target": { "type": "single", "affects": "enemy", "range": 1.5 },
                "cooldown": 5.0,
                "levels": [{ "cost": 1, "stats": { "power": 1.0 } }],
                "modules": [{ "type": "script", "script": path("script", "lance_used") }],
            }),
        )
        .script(
            "lance_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "land" },
                "land": marks("landed"),
            }),
        )
        .row(
            "skill",
            "burst",
            json!({
                "name": "Burst",
                "icon": "icons/status.png",
                "target": {
                    "type": "melee_area",
                    "affects": "enemy",
                    "shape": { "type": "circle", "radius": 3.0 },
                },
                "levels": [{ "cost": 1, "stats": { "power": 1.0 } }],
                "modules": [{ "type": "script", "script": path("script", "burst_used") }],
            }),
        )
        .script(
            "burst_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "singe" },
                "singe": {
                    "type": "apply_status",
                    "who": { "type": "skill_targets" },
                    "effect": path("status_effect", "singed"),
                },
            }),
        )
        .item(
            "tonic",
            json!({
                "kind": { "type": "usable" },
                "modules": [{ "type": "script", "script": path("script", "tonic_drunk") }],
            }),
        )
        .script(
            "tonic_drunk",
            "item",
            json!({
                "used": { "type": "on", "event": "used", "next": "drink" },
                "drink": { "type": "items", "take": [{ "item": path("item", "tonic") }] },
            }),
        )
        .npc("dummy", 100.0, json!([]))
        .npc(
            "wanderer",
            100.0,
            json!([{ "type": "script", "script": path("script", "roam") }]),
        )
        .edit("npc", "wanderer", |npc| npc["leash"] = json!(1.0))
        .script(
            "roam",
            "npc",
            json!({
                "spawned": { "type": "on", "event": "started", "next": "roam" },
                "roam": { "type": "wander", "priority": 1, "next": "rest" },
                "rest": { "type": "wait", "seconds": 0, "at_most": 0.5, "next": "roam" },
            }),
        )
        .sfx("ui_refuse")
        .default_card_style();
    let spell = json!({ "skills": { "of": [path("skill_type", "spell")] } });
    let but_reflex = json!({ "skills": { "but": [path("skill_type", "reflex")] } });
    let held = [
        (
            "rooted",
            "Rooted",
            json!({ "type": "ban", "acts": ["move"] }),
        ),
        (
            "silenced",
            "Silenced",
            json!({ "type": "ban", "acts": [spell] }),
        ),
        (
            "shackled",
            "Shackled",
            json!({ "type": "ban", "acts": [{ "skills": "all" }] }),
        ),
        (
            "misted",
            "Misted",
            json!({ "type": "exempt", "from": ["targeting"] }),
        ),
        (
            "stunned",
            "Stunned",
            json!({
                "type": "ban",
                "acts": ["move", but_reflex, "items", "gather", "interact", "pick_up"],
            }),
        ),
    ];
    let marked = ["landed", "fizzled", "rolled", "jabbed", "singed", "invoked"].map(|mark| {
        (
            mark,
            mark,
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        )
    });
    for (key, name, node) in held.into_iter().chain(marked) {
        let script = format!("{key}_held");
        game = game
            .row(
                "status_effect",
                key,
                json!({
                    "name": name,
                    "icon": "icons/status.png",
                    "category": "debuff",
                    "modules": [{ "type": "script", "script": path("script", &script) }],
                }),
            )
            .script(
                &script,
                "status_effect",
                json!({
                    "activated": { "type": "on", "event": "activated", "next": "hold" },
                    "hold": node,
                }),
            );
    }
    let mut sim = Sim::new(game.load());
    sim.serve("yard")
        .accept::<MoveRequest>()
        .accept::<UseSkillRequest>()
        .accept::<UseItemRequest>()
        .accept::<PickupRequest>()
        .accept::<GatherRequest>()
        .accept::<StopGathering>()
        .accept::<InteractRequest>()
        .accept::<AttackRequest>()
        .add((movement::file_by_chunk, status::expire))
        .add((
            movement::move_request,
            skill::casting::request,
            item::use_item,
            item::pickup_request,
            resource::gather_request,
            interact::interact_request,
            combat::request,
            skill::casting::cut_barred,
            actor::playing::progress,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(skill::casting::StepCasts::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .plan(actor::SettleActions::default());
    let (area, def) = (sim.id::<AreaDef>("yard"), sim.id::<NpcDef>("wanderer"));
    let wanderer = npc::spawn(&mut sim.world, def, WANDERS_AT, area, None);
    sim.world
        .entity_mut(wanderer)
        .insert(npc::Home(WANDERS_AT.into()));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    let learned = ["bolt", "roll", "jab", "lance", "burst", "ritual"]
        .map(|skill| (NodeKey::from(skill), Rank(1)));
    sim.world
        .entity_mut(player)
        .insert(skill::Learned(BTreeMap::from(learned)));
    let (area, def) = (sim.id::<AreaDef>("yard"), sim.id::<NpcDef>("dummy"));
    let dummy = npc::spawn(&mut sim.world, def, AWAY, area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.run(0.5);
    (sim, player, dummy)
}

fn wanderer(sim: &Sim) -> Entity {
    let def = sim.id::<NpcDef>("wanderer");
    let mut npcs = sim.world.try_query::<(Entity, &npc::Npc)>().expect("npcs");
    npcs.iter(&sim.world)
        .find(|(_, npc)| npc.def == def)
        .map(|(entity, _)| entity)
        .expect("the wanderer")
}

fn hold(sim: &mut Sim, on: Entity, status: &str, seconds: f32) {
    let status = sim.id::<StatusEffectDef>(status);
    status::apply(&mut sim.world, on, status, 1.0, Some(Seconds(seconds)));
}

fn lift(sim: &mut Sim, from: Entity, statuses: &[&str]) {
    for status in statuses {
        let status = sim.id::<StatusEffectDef>(status);
        status::remove(&mut sim.world, from, status);
    }
    sim.run(0.2);
}

fn carries(sim: &Sim, who: Entity, status: &str) -> bool {
    status::has(&sim.world, who, sim.id::<StatusEffectDef>(status))
}

fn cooling(sim: &Sim, who: Entity, skill: &str, now: engine::core::time::UnixMillis) -> bool {
    let skill = sim.id::<SkillDef>(skill);
    sim.world
        .get::<Cooldowns>(who)
        .is_some_and(|cooldowns| cooldowns.cooling(skill, now))
}

fn walk(sim: &mut Sim, to: Pos<Meters>) {
    static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let seq = MoveSeq(ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let conn = sim.conn(1);
    sim.send(
        conn,
        MoveRequest {
            pos: to,
            storey: Storey::GROUND,
            seq,
        },
    );
}

fn cast(sim: &mut Sim, skill: &str) {
    let skill = sim.id::<SkillDef>(skill);
    let conn = sim.conn(1);
    sim.send(
        conn,
        UseSkillRequest {
            skill,
            aim: CastAim::None,
        },
    );
}

/// What the player was last refused, forgotten once told.
fn refused(sim: &mut Sim) -> Option<String> {
    let last = sim.errors(1).pop();
    sim.forget_notified();
    last
}
