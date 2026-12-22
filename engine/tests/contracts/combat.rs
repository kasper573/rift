use bevy_ecs::prelude::*;
use engine::core::content::Fixture;
use engine::core::math::{Offset, Pos, Rng};
use engine::core::units::{Meters, Millis, Seconds};
use engine::systems::area::AreaDef;
use engine::systems::attention::{self, AttentionMark};
use engine::systems::combat::{self, AttackRequest, Attitude};
use engine::systems::movement::{self, Position, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::{self, RespawnRequest, SpawnPolicy, SpawnRules};
use engine::systems::reach;
use engine::systems::stat::{self, StatKind};
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::{actor, skill};
use serde_json::json;
use strum::VariantArray;
use testkit::{APEX, BODY, CLIP, Game, Map, Sim, clip, drawn_seed, hunting, path, rig_clips};

#[test]
fn an_attacks_clips_take_turns_each_timed_by_its_own_clip() {
    for (order, plays) in [("in_turn", vec![0, 1, 2, 0, 1]), ("random", Vec::new())] {
        let content = swinging(
            Game::new().area("field", &Map::open(7, 7), json!([])),
            order,
        )
        .hero("field", 3.0, 3.0)
        .load();
        let mut sim = Sim::new(content);
        sim.serve("field").add(actor::playing::progress);
        let player = sim.join(1);
        let played: Vec<(usize, f32, f32)> = (0..30)
            .map(|_| {
                let playing = actor::playing::play(
                    &mut sim.world,
                    player,
                    actor::Motion::Action(actor::Action::Attack),
                    None,
                )
                .expect("an attack plays");
                assert!(
                    sim.run_until(1.0, |world| world
                        .get::<actor::playing::Playing>(player)
                        .is_none()),
                    "the swing plays through"
                );
                (
                    playing.pick,
                    (playing.apex.0 - playing.started.0) as f32,
                    (playing.ends.0 - playing.started.0) as f32,
                )
            })
            .collect();
        let speed = stat::effective(&sim.world, player, StatKind::AttackSpeed);
        for (pick, apex, lasts) in &played {
            let clip = if *pick == 2 { LUNGE } else { CLIP };
            assert!(
                (apex - APEX.0 / speed).abs() <= 1.0,
                "{order}: pick {pick} strikes at its clip's apex: {played:?}"
            );
            assert!(
                (lasts - clip.0 / speed).abs() <= 1.0,
                "{order}: pick {pick} lasts as its clip does: {played:?}"
            );
        }
        let picks: Vec<usize> = played.iter().map(|(pick, ..)| *pick).collect();
        if !plays.is_empty() {
            assert_eq!(picks[..plays.len()], plays[..], "{order}");
        }
        assert!(
            picks.windows(2).all(|pair| pair[0] != pair[1]),
            "{order}: no clip plays twice running: {picks:?}"
        );
        assert!(
            (0..3).all(|pick| picks.contains(&pick)),
            "{order}: every clip takes its turn: {picks:?}"
        );
    }
}

#[test]
fn an_attacked_monster_is_fought_until_it_falls() {
    let cases = [
        (
            "a monster that never strikes back, out of the sword's reach",
            Foe::Brute,
            Offset::new(4.0, 0.0),
            1.0,
        ),
        (
            "a monster coming for the player, with a longer reach",
            Foe::Hunter,
            Offset::new(4.0, 0.0),
            1.0,
        ),
        (
            "a monster already striking from its longer reach",
            Foe::Hunter,
            Offset::new(4.0, 0.0),
            4.0,
        ),
        (
            "a monster already on its way to the player",
            Foe::Hunter,
            Offset::new(-4.5, -4.5),
            0.4,
        ),
    ];
    for (case, foe, offset, before) in cases {
        let (mut sim, player) = fight();
        let foe = match foe {
            Foe::Brute => brute(&mut sim, player, offset),
            Foe::Hunter => hunter(&mut sim, player, offset),
        };

        sim.run_until(before, |_| false);
        let full = stat::effective(&sim.world, foe, StatKind::Health);
        let conn = sim.conn(1);
        sim.send(conn, AttackRequest { target: foe });

        let reach = stat::effective(&sim.world, player, StatKind::Range);
        let mut stood_still = 0;
        assert!(
            sim.run_until(10.0, |world| {
                let apart = position(world, player)
                    .zip(position(world, foe))
                    .map_or(0.0, |(at, there)| at.distance_to(there));
                if apart > f64::from(reach) + 1.0 && !movement::moving(world, player) {
                    stood_still += 1;
                }
                stat::effective(world, foe, StatKind::Health) < full
            }),
            "{case}: the player's blow lands"
        );
        assert!(
            stood_still <= 1,
            "{case}: the player walks out to the monster, never standing still out of reach \
             ({stood_still} ticks)"
        );
        assert_eq!(
            sim.world.get::<actor::Hurt>(foe),
            Some(&actor::Hurt(1)),
            "{case}: the blow counts, for its body to flinch at"
        );
        assert!(
            sim.run_until(60.0, |world| stat::is_dead(world, foe)),
            "{case}"
        );
    }
}

/// Everyone draws from the world's one set of dice, so the order any system comes to the players
/// in, the one that marks what draws their attention as much as the fight's own, decides what
/// each rolls.
#[test]
fn a_crowds_fight_on_one_seed_plays_out_alike_from_run_to_run() {
    const FIGHTERS: u32 = 8;
    let content = swinging(
        Game::new().area("field", &Map::open(30, 30), json!([])),
        "random",
    )
    .hero("field", 5.0, 5.0)
    .sword()
    .npc("brute", 500.0, json!([]))
    .mark(AttentionMark::Talking.name())
    .shader("damage_pop")
    .vfx("defeated")
    .load();
    let seed = drawn_seed();
    let fight = || -> Vec<Vec<u32>> {
        let mut sim = Sim::new(content.clone());
        sim.world.insert_resource(Rng::new(seed));
        fighting(&mut sim);
        sim.plan(attention::MarkAttention::default());
        let brutes: Vec<Entity> = (0..FIGHTERS)
            .map(|nth| {
                let player = sim.join(nth + 1);
                sim.equip(player, "sword");
                let at = Pos::new(3.0 + 3.0 * f64::from(nth), 10.0);
                sim.world.entity_mut(player).insert(Position::at(at));
                brute(&mut sim, player, Offset::new(1.0, 0.0))
            })
            .collect();
        for (nth, &brute) in (1..).zip(&brutes) {
            let conn = sim.conn(nth);
            sim.send(conn, AttackRequest { target: brute });
        }
        (0..300)
            .map(|_| {
                sim.tick();
                brutes
                    .iter()
                    .map(|&brute| stat::effective(&sim.world, brute, StatKind::Health).to_bits())
                    .collect()
            })
            .collect()
    };

    let first = fight();
    assert!(
        first.iter().any(|healths| healths[0] != healths[1]),
        "the dice tell one fight from the next"
    );
    for run in 1..4 {
        assert!(
            fight() == first,
            "run {run} went another way on seed {seed}"
        );
    }
}

#[test]
fn a_monster_uses_its_skill_on_the_player_it_fights() {
    for (npc, case) in [
        ("howler", "a skill that picks the player"),
        (
            "wailer",
            "a skill that takes the ground the player stands on",
        ),
    ] {
        let (mut sim, player) = fight();
        let full = stat::effective(&sim.world, player, StatKind::Health);
        monster(&mut sim, npc, player, Offset::new(4.0, 0.0));

        let hexed = sim.id::<StatusEffectDef>("hexed");
        assert!(
            sim.run_until(5.0, |world| status::has(world, player, hexed)),
            "{case}: the skill its script casts lands, though it is coming for the player"
        );
        assert!(
            sim.run_until(10.0, |world| stat::effective(
                world,
                player,
                StatKind::Health
            ) < full),
            "{case}: and its blows follow"
        );
    }
}

#[test]
fn a_monster_answers_whoever_attacks_it() {
    type Attack = fn(&mut Sim, Entity, Entity);
    let cases: [(&str, Attack, bool); 4] = [
        (
            "a blow",
            |sim, _, watcher| {
                let conn = sim.conn(1);
                sim.send(conn, AttackRequest { target: watcher });
            },
            true,
        ),
        (
            "a debuff another puts on it",
            |sim, player, watcher| hold(sim, watcher, Some(player), "hexed"),
            true,
        ),
        (
            "a debuff nobody put on it",
            |sim, _, watcher| hold(sim, watcher, None, "hexed"),
            false,
        ),
        (
            "a buff another puts on it",
            |sim, player, watcher| hold(sim, watcher, Some(player), "blessed"),
            false,
        ),
    ];
    for (case, attack, answers) in cases {
        let (mut sim, player) = fight();
        let at: Pos<Meters> =
            position(&sim.world, player).expect("the player") + Offset::new(1.0, 0.0);
        let (area, watcher) = (sim.id::<AreaDef>("field"), sim.id::<NpcDef>("watcher"));
        let watcher = npc::spawn(&mut sim.world, watcher, at, area, None);
        sim.world.entity_mut(watcher).insert(Attitude::Hostile);
        sim.run(0.5);

        attack(&mut sim, player, watcher);
        sim.run(3.0);

        let roused = sim.id::<StatusEffectDef>("roused");
        assert_eq!(status::has(&sim.world, watcher, roused), answers, "{case}");
    }
}

#[test]
fn an_immortal_player_is_worn_down_but_never_falls_in_any_area() {
    let content = Game::new()
        .area("field", &Map::open(7, 7), json!([]))
        .area("meadow", &Map::open(7, 7), json!([]))
        .hero("field", 3.0, 3.0)
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let serve = |sim: &mut Sim, area: &str| {
        sim.serve(area)
            .plan(stat::SettleVitals::default())
            .add(combat::defeats);
    };
    let mut field = Sim::new(content.clone());
    serve(&mut field, "field");
    let mut meadow = Sim::new(content);
    serve(&mut meadow, "meadow");
    let player = field.join(1);
    let full = stat::effective(&field.world, player, StatKind::Health);

    stat::apply_damage(&mut field.world, player, full * 0.5);
    assert!(stat::effective(&field.world, player, StatKind::Health) < full);
    stat::apply_damage(&mut field.world, player, full * 10.0);
    field.tick();
    assert!(!stat::is_dead(&field.world, player));

    let player = field.cross(player, &mut meadow, Pos::new(3.0, 3.0));
    stat::apply_damage(&mut meadow.world, player, full * 10.0);
    meadow.tick();
    assert!(!stat::is_dead(&meadow.world, player));
}

#[test]
fn a_fallen_player_who_asks_to_rise_stands_again_where_they_came_into_the_area() {
    let content = Game::new()
        .area("field", &Map::open(9, 9), json!([]))
        .hero("field", 2.0, 2.0)
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("field")
        .plan(stat::SettleVitals::default())
        .add((combat::defeats, player::respawn).chain())
        .accept::<RespawnRequest>();
    sim.world.insert_resource(SpawnRules {
        policy: SpawnPolicy::Map,
        immortal: false,
    });
    let player = sim.join(1);
    let came_in = movement::position(&sim.world, player);
    movement::hop(&mut sim.world, player, Pos::new(6.0, 6.0).into());
    let full = stat::effective(&sim.world, player, StatKind::Health);
    stat::apply_damage(&mut sim.world, player, full * 10.0);
    sim.tick();
    assert!(stat::is_dead(&sim.world, player));

    let conn = sim.conn(1);
    sim.send(conn, RespawnRequest);
    sim.run(0.1);
    assert!(!stat::is_dead(&sim.world, player));
    assert_eq!(movement::position(&sim.world, player), came_in);
}

fn fight() -> (Sim, Entity) {
    let content = Game::new()
        .area("field", &Map::open(11, 11), json!([]))
        .hero("field", 5.0, 5.0)
        .sword()
        .npc("brute", 25.0, json!([]))
        .npc(
            "hunter",
            25.0,
            json!([{ "type": "script", "script": "hunter_hunt.script.json" }]),
        )
        .row("script", "hunter_hunt", hunting(8.0))
        .npc("howler", 25.0, noticing("howler_noticed"))
        .npc("wailer", 25.0, noticing("wailer_noticed"))
        .script("howler_noticed", "npc", using("hex"))
        .script("wailer_noticed", "npc", using("wail"))
        .row(
            "skill",
            "hex",
            hexing(json!({ "type": "single", "affects": "enemy", "range": 6.0 })),
        )
        .row(
            "skill",
            "wail",
            hexing(json!({
                "type": "ranged_area",
                "affects": "enemy",
                "range": 6.0,
                "shape": { "type": "circle", "radius": 1.5 },
            })),
        )
        .script(
            "hex_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "leap" },
                "leap": {
                    "type": "displace",
                    "to": {
                        "type": "offset",
                        "from": { "type": "skill_targets" },
                        "toward": { "type": "subject" },
                        "by": 1.0,
                    },
                    "by": { "travel": { "type": "air", "seconds": 0.5, "arc": 1.5 } },
                    "next": "wind_up",
                },
                "wind_up": { "type": "animate", "action": "attack", "wait": "apex", "next": "hex" },
                "hex": {
                    "type": "apply_status",
                    "who": { "type": "skill_targets" },
                    "effect": path("status_effect", "hexed"),
                },
            }),
        )
        .npc(
            "watcher",
            100.0,
            json!([{ "type": "script", "script": "watcher_attacked.script.json" }]),
        )
        .script(
            "watcher_attacked",
            "npc",
            json!({
                "attacked": { "type": "on", "event": "attacked", "next": "rouse" },
                "rouse": {
                    "type": "apply_status",
                    "who": { "type": "owner" },
                    "effect": path("status_effect", "roused"),
                },
            }),
        )
        .row("status_effect", "roused", held("Roused", "buff"))
        .row("status_effect", "blessed", held("Blessed", "buff"))
        .row("status_effect", "hexed", held("Hexed", "debuff"))
        .edit("npc", "hunter", |hunter| {
            hunter["basic_attack"] = json!(path("skill", "strike"));
            hunter["stats"]["range"] = json!(2.5);
        })
        .edit("npc", "howler", |howler| {
            howler["basic_attack"] = json!(path("skill", "strike"));
            howler["skills"] = json!([{ "skill": path("skill", "hex") }]);
        })
        .edit("npc", "wailer", |wailer| {
            wailer["basic_attack"] = json!(path("skill", "strike"));
            wailer["skills"] = json!([{ "skill": path("skill", "wail") }]);
        })
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let mut sim = Sim::new(content);
    fighting(&mut sim);
    let player = sim.join(1);
    sim.equip(player, "sword");
    sim.tick();
    (sim, player)
}

/// Has `sim` serve the field with everything a fight runs on.
fn fighting(sim: &mut Sim) {
    sim.serve("field")
        .accept::<AttackRequest>()
        .add(movement::displace::land)
        .add((combat::request, actor::playing::progress))
        .add(skill::hotbar::settle_basic_attack)
        .add(reach::mirror_engaged)
        .plan(skill::casting::StepCasts::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
}

/// How long the last of the swings of [`swinging`] lasts.
const LUNGE: Millis = Millis(CLIP.0 * 2.0);

/// `game` with a body whose attack takes one of three clips, by `order`.
fn swinging(game: Game, order: &str) -> Game {
    let clips: Vec<(&str, Seconds)> = rig_clips()
        .into_iter()
        .chain([("thrust", CLIP.seconds()), ("lunge", LUNGE.seconds())])
        .collect();
    let mut base: serde_json::Map<String, serde_json::Value> = actor::Action::VARIANTS
        .iter()
        .map(|action| (action.as_ref().to_owned(), json!(clip(action.as_ref()))))
        .collect();
    base.insert(
        "attack".to_owned(),
        json!({ "clips": [clip("attack"), clip("thrust"), clip("lunge")], "order": order }),
    );
    let apex = |name: &str| json!({ "clip": clip(name), "cues": [{ "at": APEX.0, "apex": true }] });
    game.skeleton_of(
        BODY,
        &clips,
        json!({
            "base": { "clips": base },
            "cues": [apex("attack"), apex("thrust"), apex("lunge")],
        }),
    )
}

/// The modules of a monster that hunts, and runs the script `noticed` on whoever comes near.
fn noticing(noticed: &str) -> serde_json::Value {
    json!([
        { "type": "script", "script": "hunter_hunt.script.json" },
        { "type": "script", "script": path("script", noticed) },
    ])
}

/// A monster's script that uses `skill` on whoever comes near, trying until it is cast.
fn using(skill: &str) -> serde_json::Value {
    json!({
        "noticed": {
            "type": "on", "event": "came_near", "within": 8.0, "by": "characters", "fliers": false, "next": "use"
        },
        "use": {
            "type": "use_skill",
            "who": { "type": "owner" },
            "skill": path("skill", skill),
            "at": { "type": "subject" },
            "refused": "rest",
        },
        "rest": { "type": "wait", "seconds": 0.25, "at_most": 0.25, "next": "use" },
    })
}

/// A skill that leaps its user at whoever it takes and hexes them.
fn hexing(target: serde_json::Value) -> serde_json::Value {
    json!({
        "name": "Hex",
        "icon": "icons/strike.png",
        "target": target,
        "levels": [{ "cost": 0, "stats": {} }],
        "modules": [{ "type": "script", "script": path("script", "hex_used") }],
    })
}

fn held(name: &str, category: &str) -> serde_json::Value {
    json!({ "name": name, "icon": "icons/strike.png", "category": category })
}

fn hold(sim: &mut Sim, on: Entity, by: Option<Entity>, status: &str) {
    let status = sim.id::<StatusEffectDef>(status);
    status::apply_by(&mut sim.world, on, by, status, 1.0, None);
}

/// A monster turned hostile that stands where it's put and never strikes back.
fn brute(sim: &mut Sim, player: Entity, offset: Offset<Meters>) -> Entity {
    let at: Pos<Meters> = position(&sim.world, player).expect("the player") + offset;
    let area = sim.id::<AreaDef>("field");
    let brute = sim.id::<NpcDef>("brute");
    let brute = npc::spawn(&mut sim.world, brute, at, area, None);
    sim.world.entity_mut(brute).insert(Attitude::Hostile);
    brute
}

enum Foe {
    Brute,
    Hunter,
}

/// A monster that comes for the nearest player and strikes from a longer reach than a sword's.
fn hunter(sim: &mut Sim, player: Entity, offset: Offset<Meters>) -> Entity {
    monster(sim, "hunter", player, offset)
}

fn monster(sim: &mut Sim, key: &str, player: Entity, offset: Offset<Meters>) -> Entity {
    let at: Pos<Meters> = position(&sim.world, player).expect("the player") + offset;
    let area = sim.id::<AreaDef>("field");
    let def = sim.id::<NpcDef>(key);
    npc::spawn(&mut sim.world, def, at, area, None)
}
