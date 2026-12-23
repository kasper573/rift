use engine::core::math::Pos;
use engine::core::units::{Millis, Seconds};
use engine::systems::actor::playing::Playing;
use engine::systems::actor::skeleton::GestureName;
use engine::systems::actor::{self, Appearance, BodyDef, Motion};
use engine::systems::held_ground;
use engine::systems::movement;
use engine::systems::npc;
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, body_clips, path};

#[test]
fn a_script_makes_an_npc_gesture_where_its_body_names_the_gesture() {
    struct Case {
        case: &'static str,
        nodes: Value,
        walking: bool,
        wanders: bool,
        waves: bool,
    }
    let cases = [
        Case {
            case: "a body whose sets name the wave waves, and the script waits for it",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "wave" },
                "wave": { "type": "animate", "who": { "type": "owner" }, "gesture": "wave", "wait": "end", "next": "dress" },
                "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
            }),
            walking: false,
            wanders: false,
            waves: true,
        },
        Case {
            case: "a body on its way somewhere stops where it is to wave",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "wave" },
                "wave": { "type": "animate", "who": { "type": "owner" }, "gesture": "wave", "wait": "end", "next": "dress" },
                "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
            }),
            walking: true,
            wanders: false,
            waves: true,
        },
        Case {
            case: "a body on its way somewhere walks on past a wave asked only of those at rest",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "wave" },
                "wave": { "type": "animate", "who": { "type": "owner" }, "gesture": "wave", "at_rest": true, "wait": "end", "next": "dress" },
                "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
            }),
            walking: true,
            wanders: false,
            waves: false,
        },
        Case {
            case: "a body sent wandering as it waves sets out once the wave is over",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "wave" },
                "wave": { "type": "animate", "who": { "type": "owner" }, "gesture": "wave", "next": "roam" },
                "roam": { "type": "wander", "leash": 3, "priority": 1, "next": "dress" },
                "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
            }),
            walking: false,
            wanders: true,
            waves: true,
        },
        Case {
            case: "a body whose sets name no wave makes none, and the script goes on",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "blob" },
                "blob": { "type": "set_appearance", "look": { "body": path("body", "slime") }, "next": "wave" },
                "wave": { "type": "animate", "who": { "type": "owner" }, "gesture": "wave", "wait": "end", "next": "dress" },
                "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
            }),
            walking: false,
            wanders: false,
            waves: false,
        },
    ];
    for case in cases {
        let mut sim = Sim::new(game(case.nodes).load());
        sim.serve("room").add(actor::playing::progress).plan((
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ));
        engine::systems::spawn_scripts(&mut sim.world);
        held_ground::hold_whole(&mut sim.world);
        let guard = sim.npc("guard");
        let giant = sim.id::<BodyDef>("giant");
        if case.walking {
            movement::goto(&mut sim.world, guard, Pos::new(2.0, 6.0));
        }
        sim.tick();
        sim.tick();

        let dressed =
            |sim: &Sim| sim.world.get::<Appearance>(guard) == Some(&Appearance::of(giant));
        let playing = sim.world.get::<Playing>(guard).cloned();
        assert_eq!(
            playing.as_ref().map(|playing| playing.motion.clone()),
            case.waves
                .then(|| Motion::Gesture(GestureName::new("wave"))),
            "{}",
            case.case
        );
        assert!(
            case.waves || !case.walking || movement::moving(&sim.world, guard),
            "{}: it walks on",
            case.case
        );
        if let Some(playing) = playing {
            assert!(
                !movement::moving(&sim.world, guard),
                "{}: it walks no further",
                case.case
            );
            assert_eq!(
                Millis((playing.ends.0 - playing.started.0) as f32),
                WAVE,
                "{}: the wave lasts as its clip does",
                case.case
            );
            assert!(
                case.wanders || !dressed(&sim),
                "{}: the script waits for the wave",
                case.case
            );
            assert!(
                sim.run_until(1.0, |world| world.get::<Playing>(guard).is_none()
                    || movement::moving(world, guard)),
                "{}",
                case.case
            );
            assert!(
                sim.world.get::<Playing>(guard).is_none(),
                "{}: nothing cuts the wave short",
                case.case
            );
            assert!(
                !case.wanders || sim.run_until(1.0, |world| movement::moving(world, guard)),
                "{}: it sets out",
                case.case
            );
        }
        assert!(
            sim.run_until(10.0, |world| world.get::<Appearance>(guard)
                == Some(&Appearance::of(giant))),
            "{}: the script goes on",
            case.case
        );
    }
}

#[test]
fn a_script_asking_for_a_gesture_no_body_plays_is_refused() {
    let bowing = json!({ "type": "animate", "who": { "type": "owner" }, "gesture": "bow" });
    let said_bowing = json!({
        "type": "dialogue",
        "lines": [{ "by": { "type": "npc", "npc": "guard.npc.json", "gesture": "bow" }, "text": "Welcome." }],
    });
    for (asks, bow) in [("an animation", bowing), ("a line", said_bowing)] {
        let report = game(json!({
            "started": { "type": "on", "event": "started", "next": "bow" },
            "bow": bow,
        }))
        .try_load()
        .err()
        .expect("refused");
        let rules: Vec<&str> = report
            .errors
            .iter()
            .filter(|error| error.file == path("script", "guard_start"))
            .map(|error| error.problem.rule)
            .collect();
        assert_eq!(rules, ["undeclared play"], "{asks}: {report}");
    }
}

/// How long a wave takes.
const WAVE: Millis = Millis(400.0);

/// A room where a guard runs `nodes` as it wakes; every body waves but a slime's,
/// which makes no gestures, and there is a giant's body to dress the guard in.
fn game(nodes: Value) -> Game {
    let clips: Vec<(&str, Seconds)> = body_clips()
        .into_iter()
        .chain([("wave", WAVE.seconds())])
        .collect();
    let game = Game::new()
        .area(
            "room",
            &Map::open(9, 9),
            json!([{ "type": "life", "who": [{ "what": "guard.npc.json" }], "at": { "x": 6.0, "y": 6.0 } }]),
        )
        .hero("room", 2.0, 2.0)
        .body_of("hero", &clips, json!({}))
        .body_of("giant", &clips, json!({ "hitbox": { "radius": 0.5, "height": 4.0 } }))
        .body("slime", 1.0)
        .npc(
            "guard",
            30.0,
            json!([{ "type": "script", "script": path("script", "guard_start") }]),
        )
        .body_of("guard", &clips, json!({}))
        .script("guard_start", "npc", nodes);
    ["hero", "giant", "guard"]
        .into_iter()
        .fold(game, |game, body| {
            game.plays(body, json!({ "wave": "wave" }))
        })
}
