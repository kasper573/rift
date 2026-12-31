use bevy_math::{Mat4, Quat, Vec3};
use engine::core::content::gltf::{self, NodeTree, Rest, TreeNode};
use engine::core::content::{Content, LoadReport, LoadWarnings, fields_file};
use engine::core::render::world::layers::Gait;
use engine::core::units::{Degrees, Meters, Seconds};
use engine::systems::actor::render;
use engine::systems::actor::skeleton::{
    ClipName, JointName, Layer, LocalOffset, LocalTurn, MoveName,
};
use engine::systems::actor::stance::StanceRow;
use engine::systems::actor::{Action, ActorModel, BodyDef, Motion, Pose};
use engine::systems::item::{Grip, KeptOff, PropAxis, PropHold};
use serde_json::{Value, json};
use strum::VariantArray;
use testkit::{APEX, CLIP, Declared, Game, RUN_PACE, body_clips, chain, path, png, rig, skin_glb};

use crate::support::game;

#[test]
fn a_body_is_held_to_what_its_files_hold() {
    struct Case {
        case: &'static str,
        change: fn(&mut Value),
        rule: &'static str,
        found: &'static str,
    }
    let cases = [
        Case {
            case: "a clip no file of it holds",
            change: |hero| hero["plays"]["talk"] = json!("talkin"),
            rule: "unknown clip",
            found: "there is no clip talkin",
        },
        Case {
            case: "a mark on a clip no file of it holds",
            change: |hero| hero["marks"]["bite"] = json!({ "hit": 10.0 }),
            rule: "unknown clip",
            found: "there is no clip bite",
        },
        Case {
            case: "a clip that covers no ground",
            change: |hero| hero["marks"]["walk"] = json!({ "pace": 0.0 }),
            rule: "no ground covered",
            found: "a clip that covers no ground",
        },
        Case {
            case: "a hit after its clip ends",
            change: |hero| hero["marks"]["attack"] = json!({ "hit": 600.0 }),
            rule: "mark past the clip",
            found: "the hit is at 600 ms, and attack ends at 300 ms",
        },
        Case {
            case: "more marks than a clip holds",
            change: |hero| hero["marks"]["walk"] = json!({ "steps": vec![10.0; 33] }),
            rule: "out of range",
            found: "33 marks",
        },
        Case {
            case: "a part of the body the model lacks",
            change: |hero| hero["plays"]["talk"] = json!({ "clips": ["talk"], "only": "spine" }),
            rule: "unknown joint",
            found: "the model has no joint spine",
        },
        Case {
            case: "a finger the model lacks",
            change: |hero| {
                hero["hands"][0]["clasp"] = json!({ "as": "idle", "fingers": ["thumb.r"] })
            },
            rule: "unknown joint",
            found: "the model has no joint thumb.r",
        },
        Case {
            case: "a fist whose clip turns none of its fingers",
            change: |hero| {
                hero["hands"][0]["clasp"] = json!({ "as": "idle", "fingers": ["finger.r"] })
            },
            rule: "clasp turns no fingers",
            found: "idle turns none of these fingers",
        },
        Case {
            case: "a strapped arm whose clip turns none of it",
            change: |hero| hero["hands"][0]["strap"] = json!({ "as": "idle" }),
            rule: "strap holds no joints",
            found: "idle turns no joint of this arm",
        },
        Case {
            case: "two hands of one name",
            change: |hero| hero["hands"][1]["name"] = json!("right"),
            rule: "hand twice",
            found: "two hands are called right",
        },
        Case {
            case: "a way in to what isn't held",
            change: |hero| hero["plays"]["talk"] = json!({ "clips": ["talk"], "begins": "walk" }),
            rule: "not held",
            found: "talk is not held",
        },
        Case {
            case: "turns of what plays once",
            change: |hero| {
                hero["plays"]["attack"] = json!({ "clips": ["attack"], "times": [2, 3] })
            },
            rule: "plays once",
            found: "attack plays once, so its clips don't take turns",
        },
        Case {
            case: "a clip repeated less often than at least",
            change: |hero| hero["plays"]["talk"] = json!({ "clips": ["talk"], "times": [3, 2] }),
            rule: "no such number of times",
            found: "3 to 2",
        },
        Case {
            case: "a clip that joins one the play doesn't hold",
            change: |hero| {
                hero["plays"]["idle"] = json!({
                    "clips": ["idle", "walk"],
                    "joins": [{ "from": "idle", "to": "run", "clip": "talk" }],
                })
            },
            rule: "not one of its clips",
            found: "run",
        },
        Case {
            case: "a leg that isn't a chain down the model",
            change: |hero| hero["feet"] = json!({ "legs": [["hand.r", "body"]] }),
            rule: "not a chain",
            found: "leg 1 isn't a chain of joints from the hip down",
        },
        Case {
            case: "a stride no foot takes",
            change: |hero| hero["feet"] = json!({ "legs": [["body", "hand.r"]], "stride": 0.02 }),
            rule: "out of range",
            found: "0.02",
        },
        Case {
            case: "a joint that springs twice",
            change: |hero| {
                hero["springs"] =
                    json!([{ "from": ["hand.r"] }, { "from": ["hand.r"], "drag": 0.1 }])
            },
            rule: "driven twice",
            found: "hand.r springs twice",
        },
        Case {
            case: "words swapped in nothing",
            change: |hero| hero["swap"] = json!({ "Male": "Female" }),
            rule: "nothing to swap in",
            found: "words swapped in what it is not based on",
        },
    ];
    for case in cases {
        let report = refused(game().edit("body", "hero", case.change), case.case);
        let problems = problems_of(&report, "hero");
        let told = |&(rule, found): &(&str, &str)| rule == case.rule && found.contains(case.found);
        assert!(
            matches!(problems.as_slice(), [one] if told(one)),
            "{}: {problems:?}",
            case.case
        );
    }

    let report = refused(
        game().edit("body", "hero", |hero| {
            hero["springs"] = json!([{ "from": ["hand.r"], "during": ["idle", "attack"] }])
        }),
        "a tail that springs as the body attacks",
    );
    let told = problems_of(&report, "hero");
    assert!(
        told.iter()
            .any(|(_, found)| found.contains("an attack and a death always play their clip alone")),
        "{told:?}"
    );

    let short = body_clips()
        .into_iter()
        .map(|(name, lasts)| (name, if name == "idle" { Seconds(0.04) } else { lasts }));
    let short: Vec<(&str, Seconds)> = short.collect();
    let brief = Game::new().body_of("hero", &short, json!({}));
    let report = refused(brief, "a clip too short to play");
    assert_eq!(
        problems_of(&report, "hero"),
        [("clip length", "idle runs 40 ms")]
    );
}

#[test]
fn what_is_worth_a_look_at_a_body_is_told_and_stops_nothing() {
    let told = |game: Game| -> Vec<(String, String)> {
        let content = game.load();
        let warnings = &content.built::<LoadWarnings>().0;
        let found = warnings.iter();
        found
            .map(|warning| (warning.file.clone(), warning.problem.found.clone()))
            .collect()
    };
    let dressed = || {
        game()
            .stance("lamp", "main_hand")
            .equipment("lantern", json!({ "stance": path("stances", "lamp") }))
            .edit("body", "hero", |hero| {
                hero["stances"] = json!({ "lamp": { "talk": "talk" } })
            })
    };
    assert_eq!(told(dressed()), [], "a body with nothing left to say");
    let taken_in = gltf::sign(&testkit::glb(&[])).expect("a model signs");
    assert_eq!(gltf::sign(&taken_in), Some(taken_in), "taken in again");

    let hero = fields_file(&path("body", "hero"));
    type Case = (&'static str, fn(Game) -> Game, String, &'static str);
    let cases: [Case; 7] = [
        (
            "a body nothing names",
            |game| game.body("ghost", 1.0),
            fields_file(&path("body", "ghost")),
            "Nobody wears this body",
        ),
        (
            "an attack that says nowhere when it lands",
            |game| game.marks("hero", json!({ "attack": {} })),
            hero.clone(),
            "attack has no hit. The blow lands at the start",
        ),
        (
            "a walk that says nowhere how far it goes",
            |game| game.marks("hero", json!({ "walk": {} })),
            hero.clone(),
            "walk has no pace. Its feet may slide",
        ),
        (
            "a model as another program saved it",
            |game| game.part("body", "hero", ".glb", skin_glb(&rig(), &body_clips())),
            hero.clone(),
            "Saved by another program and not taken in yet",
        ),
        (
            "a model changed since it was taken in",
            |game| {
                let model = skin_glb(&rig(), &body_clips());
                let mut changed = gltf::sign(&model).expect("a model");
                let at = changed.len() - 4;
                changed[at] ^= 1;
                game.part("body", "hero", ".glb", changed)
            },
            hero,
            "Saved by another program and not taken in yet",
        ),
        (
            "a prop's model as another program saved it",
            |game| {
                let game = game.prop("crate", json!([]));
                game.file("crate.prop.glb", testkit::glb(&[]))
            },
            fields_file(&path("prop", "crate")),
            "saved by another program and not taken in yet",
        ),
        (
            "an item held as nothing in particular",
            |game| {
                game.edit("body", "hero", |hero| hero["stances"] = json!({}))
                    .edit("item", "lantern", |lantern| {
                        lantern["name"] = json!("Lantern")
                    })
            },
            path("item", "lantern"),
            "Hero does nothing of its own with a Lantern",
        ),
    ];
    for (case, change, file, found) in cases {
        assert_eq!(
            told(change(dressed())),
            [(file, found.to_owned())],
            "{case}"
        );
    }
}

#[test]
fn a_body_that_lacks_what_only_it_can_say_stops_the_game_and_is_named() {
    type Change = fn(Game) -> Game;
    let cases: [(&str, Change); 6] = [
        ("no hitbox", |game| {
            game.edit("body", "hero", |hero| {
                hero.as_object_mut().expect("fields").remove("hitbox");
            })
        }),
        ("nothing to play when idle", |game| {
            game.edit("body", "hero", |hero| {
                let plays = hero["plays"].as_object_mut().expect("plays");
                plays.remove("idle");
            })
        }),
        ("feet planted on no legs", |game| {
            game.edit("body", "hero", |hero| {
                hero["feet"] = json!({ "stride": 0.3 })
            })
        }),
        ("a squash of no joint", |game| {
            game.edit("body", "hero", |hero| {
                hero["squash"] = json!({ "most": 0.3 })
            })
        }),
        ("ridden by nobody knows how", |game| {
            game.ridden("hero", json!({ "reach": 2.0 }))
        }),
        ("no model", |game| game.remove("hero.body.glb")),
    ];
    for (case, change) in cases {
        let report = refused(change(game()), case);
        let told = report
            .errors
            .iter()
            .any(|error| error.file == fields_file(&path("body", "hero")));
        assert!(told, "{case}: {report}");
    }
}

#[test]
fn a_clip_is_found_by_its_name_in_any_file_of_a_body_and_a_name_two_files_hold_is_refused() {
    let content = game()
        .pose("hero", "shout", &[("hand.r", Quat::IDENTITY)])
        .plays("hero", json!({ "talk": "shout" }))
        .load();
    let talk = hero(&content).resolve(None, &Motion::Action(Action::Talk), Pose::Idle, 0);
    assert_eq!(
        (talk.clip, talk.length),
        (&ClipName::new("shout"), Seconds(0.5)),
        "a clip of a file beside the model"
    );

    let twice = game().pose("hero", "talk", &[("hand.r", Quat::IDENTITY)]);
    let report = refused(twice, "a clip in two files");
    assert_eq!(
        problems_of(&report, "hero"),
        [(
            "clip twice",
            "two files hold a clip talk: hero.body.glb and talk.glb"
        )]
    );
}

#[test]
fn a_body_that_moves_by_what_it_plays_when_idle_covers_ground_at_the_pace_of_that() {
    let content = game()
        .edit("body", "hero", |hero| {
            hero["plays"] = json!({ "idle": "run", "attack": "attack" });
        })
        .load();
    let flier = hero(&content);
    let paces: Vec<_> = flier.gaits(None).iter().map(|paced| paced.pace).collect();
    assert_eq!(paces, [RUN_PACE, RUN_PACE]);
}

#[test]
fn a_clip_made_on_another_rig_plays_once_its_joints_are_paired_with_ours() {
    let theirs = tree(&[
        ("his.root", None, [0.0, 0.0, 0.0]),
        ("his.hips", Some(0), [0.0, 1.0, 0.0]),
        ("his.hand", Some(1), [-0.3, 0.2, 0.0]),
    ]);
    let wave = testkit::library_glb(&theirs, &[("wave", Seconds(1.0))]);
    let waving = |joints: Value| {
        game()
            .asset("clips/wave.glb", wave.clone())
            .edit("body", "hero", |hero| {
                hero["retarget"] = json!([{ "clips": ["clips/wave.glb"], "joints": joints }])
            })
            .plays("hero", json!({ "wave": "wave" }))
    };
    let content = waving(json!({ "his.hips": "body", "his.hand": "hand.r" })).load();
    let rig = hero(&content).rig();
    let played = rig.played(&ClipName::new("wave")).expect("the wave plays");
    assert_eq!(rig.clips[played].source, Some(0));

    let report = refused(
        waving(json!({ "his.hips": "tail" })),
        "a joint of ours that isn't",
    );
    let told = problems_of(&report, "hero");
    assert!(
        told.contains(&("unknown joint", "the model has no joint tail")),
        "{told:?}"
    );
}

#[test]
fn what_is_asked_of_bodies_is_what_some_body_plays_and_not_what_the_engine_asks_for_itself() {
    let volley = |game: Game, plays: &str| {
        game.row(
            "skill",
            "volley",
            json!({
                "name": "Volley",
                "icon": "icons/volley.png",
                "target": "enemy",
                "points": [1],
                "script": chain(json!({ "when_used": {} }), json!([
                    { "animate": { "move": plays } },
                ])),
            }),
        )
        .asset("icons/volley.png", png(1, 1))
    };
    let shoots = |marks: Value| {
        game()
            .plays("hero", json!({ "shoot": "talk" }))
            .marks("hero", marks)
    };
    let hit = json!({ "talk": { "hit": 50.0 } });
    for (case, game, rule) in [
        (
            "a move no body plays",
            volley(game(), "shoot"),
            "undeclared play",
        ),
        (
            "a move the engine plays itself",
            volley(game(), "idle"),
            "played by the engine",
        ),
        (
            "a blow waited for on a clip without one",
            volley(shoots(json!({})), "shoot"),
            "no hit",
        ),
    ] {
        let report = refused(game, case);
        let rules: Vec<&str> = (report.errors.iter())
            .filter(|error| error.file == path("skill", "volley"))
            .map(|error| error.problem.rule)
            .collect();
        assert_eq!(rules, [rule], "{case}: {report}");
    }
    volley(shoots(hit), "shoot").load();
}

#[test]
fn a_body_based_on_another_plays_what_it_plays_by_its_own_names() {
    let content = twins(&["idle_F", "wave_F", "slash_F", "nod_F"]).load();
    let her = body(&content, "woman");
    let plays = |stance: Option<&str>, name: &str| {
        let stance = stance.map(|stance| content.declared::<StanceRow>(stance).expect("a stance"));
        let motion = match name {
            "idle" => Motion::Action(Action::Idle),
            "attack" => Motion::Action(Action::Attack),
            name => Motion::Move(MoveName::new(name)),
        };
        her.resolve(stance, &motion, Pose::Idle, 0).clip.0.clone()
    };
    assert_eq!(plays(None, "idle"), "idle_F", "his idle by her name");
    assert_eq!(
        plays(None, "wave"),
        "wave_M",
        "her file says his wave stays"
    );
    assert_eq!(
        plays(Some("sword"), "attack"),
        "slash_F",
        "what he plays in a stance goes ahead of what she always plays"
    );
    assert_eq!(plays(None, "attack"), "nod_F", "her own attack");

    let marks = |clip: &str| {
        let marked = her.marked();
        let played = her
            .rig()
            .played(&ClipName::new(clip))
            .expect("a clip of hers");
        marked[played].0.iter().filter(|cue| cue.apex).count()
    };
    assert_eq!(
        marks("slash_F"),
        1,
        "his marks count for her twin of the clip"
    );
    assert_eq!(marks("nod_F"), 0, "a twin she says has none has none");
    assert_eq!(her.hitbox().height, Meters(1.6), "her own height");
    assert_eq!(her.hitbox().radius, Meters(0.5), "his radius");

    let report = refused(
        twins(&["idle_F", "wave_F", "nod_F"]),
        "a twin that isn't there",
    );
    assert_eq!(
        problems_of(&report, "woman"),
        [("missing twin", "the twin slash_F of slash_M is missing")]
    );

    let report = refused(
        twins(&["idle_F", "wave_F", "slash_F", "nod_F"])
            .body("girl", 1.2)
            .edit("body", "girl", |girl| {
                girl["based_on"] = json!(path("body", "woman"))
            }),
        "a base that has a base",
    );
    assert!(!problems_of(&report, "girl").is_empty(), "{report}");
}

/// A man, and a woman based on him who takes his clips under names of her own, of which her files
/// hold `hers`. Her wave stays his, her attack is a nod, and he slashes in a sword's stance.
fn twins(hers: &[&'static str]) -> Game {
    let his = ["idle_M", "wave_M", "slash_M", "nod_M"];
    let clips: Vec<(&str, Seconds)> = (his.iter().chain(hers))
        .map(|&name| (name, CLIP.seconds()))
        .collect();
    let hit = json!({ "hit": APEX.0 });
    let man = json!({
        "plays": { "idle": "idle_M", "attack": "slash_M", "wave": "wave_M" },
        "stances": { "sword": { "attack": "slash_M" } },
        "marks": { "slash_M": hit, "nod_M": hit },
    });
    let woman = json!({
        "based_on": path("body", "man"),
        "swap": { "_M": "_F" },
        "hitbox": { "height": 1.6 },
        "plays": { "attack": "nod_F", "wave": "wave_M" },
        "marks": { "nod_F": null },
    });
    game()
        .stance("sword", "main_hand")
        .body_of("man", &clips, man)
        .row("body", "woman", woman)
}

#[test]
fn a_stance_made_of_two_plays_what_its_parts_play_and_holds_the_arms_they_hold() {
    let clips: Vec<(&str, Seconds)> = body_clips()
        .into_iter()
        .chain(["slash", "bash", "ward", "both"].map(|name| (name, CLIP.seconds())))
        .collect();
    let content = game()
        .stance("sword", "main_hand")
        .stance("shield", "off_hand")
        .stance("bow", "both_hands_off")
        .stance_of("sword_and_shield", ["sword", "shield"])
        .body_of(
            "hero",
            &clips,
            json!({
                "stances": {
                    "sword": { "attack": "slash" },
                    "shield": { "attack": "bash", "talk": "ward", "walk": "ward" },
                    "sword_and_shield": { "walk": "both" },
                },
                "carries": [{ "in": "shield", "from": "hand.r", "as": "raised", "during": ["walk"] }],
            }),
        )
        .pose("hero", "raised", &[("hand.r", Quat::from_rotation_x(0.8))])
        .load();
    let hero = hero(&content);
    let stance = |name: &str| content.declared::<StanceRow>(name).expect("a stance");
    let plays = |action| {
        let motion = Motion::Action(action);
        let played = hero.resolve(Some(stance("sword_and_shield")), &motion, Pose::Idle, 0);
        played.clip.0.as_str()
    };
    for (action, clip, why) in [
        (Action::Walk, "both", "its own row goes first"),
        (Action::Attack, "slash", "then the first of its parts"),
        (Action::Talk, "ward", "then the second"),
        (Action::Dead, "death", "then what the body always plays"),
    ] {
        assert_eq!(plays(action), clip, "{why}");
    }
    let [
        Layer::Carry {
            stances, during, ..
        },
    ] = hero.layers()
    else {
        panic!("one arm is carried: {:?}", hero.layers());
    };
    assert_eq!(*stances, [stance("shield"), stance("sword_and_shield")]);
    assert_eq!(*during, [Action::Walk]);
}

#[test]
fn clips_kept_to_parts_that_overlap_each_move_their_own_and_one_of_them_may_take_the_whole_body() {
    let content = game()
        .edit("body", "hero", |hero| {
            hero["plays"]["idle"] = json!({
                "clips": ["idle", "walk", "run"],
                "only": ["hand.r", "hand.l"],
                "clips_only": { "walk": ["body"], "run": [] },
            });
            hero["plays"]["talk"] = json!({ "clips": ["talk"], "only": "finger.r" });
        })
        .load();
    let hero = hero(&content);
    let kept = |action, pick| -> Option<Vec<&str>> {
        let played = hero.resolve(None, &Motion::Action(action), Pose::Idle, pick);
        let rig = hero.rig();
        let joints = rig.part(played.only?).iter();
        Some(
            joints
                .map(|&joint| rig.tree.nodes[joint].name.as_str())
                .collect(),
        )
    };
    assert_eq!(
        kept(Action::Idle, 0),
        Some(vec!["hand.r", "hand.l", "finger.r"])
    );
    assert_eq!(
        kept(Action::Idle, 1),
        Some(vec!["body", "hand.r", "hand.l", "finger.r"]),
        "a clip kept to a part of its own"
    );
    assert_eq!(
        kept(Action::Idle, 2),
        None,
        "an empty part is the whole body"
    );
    assert_eq!(kept(Action::Talk, 0), Some(vec!["finger.r"]));
}

#[test]
fn what_moves_a_body_over_its_clips_is_what_its_file_says_with_the_rest_as_the_first_or_the_default()
 {
    let content = game()
        .edit("body", "hero", |hero| {
            hero["feet"] = json!({
                "legs": [["body", "hand.r"]],
                "stride": 0.3,
                "gait": "sides",
                "during": ["walk", "run"],
                "more": [{ "legs": [["model", "hand.l"]], "lift": 0.5, "gait": "one_by_one" }],
            });
            hero["springs"] = json!([{ "from": ["finger.r"], "gravity": 2.0, "during": ["run"] }]);
            hero["squash"] = json!({
                "joint": "body",
                "on_step": 0.5,
                "more": [{ "joint": "hand.l", "most": 0.1, "during": ["hurt"] }],
            });
        })
        .load();
    let layers = hero(&content).layers();
    let [
        Layer::Feet {
            legs: first,
            gait: Gait::Sides,
            stride,
            during,
            ..
        },
        Layer::Feet {
            legs: second,
            gait: Gait::OneByOne,
            stride: same_stride,
            lift: Meters(0.5),
            during: same_during,
            ..
        },
        Layer::Chain {
            from,
            gravity: 2.0,
            during: runs,
            ..
        },
        Layer::Squash {
            joint: body,
            on_step: 0.5,
            ..
        },
        Layer::Squash {
            joint: hand,
            on_step: 0.5,
            most: 0.1,
            during: hurt,
            ..
        },
    ] = layers
    else {
        panic!("{layers:?}");
    };
    let named = |leg: [&str; 2]| vec![leg.map(JointName::new).to_vec()];
    assert_eq!(first, &named(["body", "hand.r"]));
    assert_eq!(second, &named(["model", "hand.l"]));
    assert_eq!((*stride, *same_stride), (Meters(0.3), Meters(0.3)));
    let walks = vec![Action::Walk, Action::Run];
    assert_eq!((during, same_during), (&walks, &walks));
    assert_eq!(from, &JointName::new("finger.r"));
    assert_eq!(runs, &[Action::Run]);
    assert_eq!(
        [body, hand],
        [&JointName::new("body"), &JointName::new("hand.l")]
    );
    assert_eq!(hurt, &[Action::Hurt]);
}

#[test]
fn a_mirrored_hand_holds_a_prop_as_the_mirror_image_of_the_hand_it_mirrors_turned_over_its_symmetry()
 {
    let content = Game::new()
        .body_of(
            "hero",
            &body_clips(),
            json!({ "hands": [
                { "name": "right", "at": { "joint": "hand.r" } },
                { "name": "left", "at": { "joint": "hand.l", "turn": [0.0, 180.0, 0.0] }, "mirrored": true },
            ] }),
        )
        .load();
    let model = ActorModel::get(
        &content,
        content.declared::<BodyDef>("hero").expect("declared"),
    );
    let tree = rig();
    let rest = |joint: &str| {
        let mut at = tree.named(joint);
        let mut world = Mat4::IDENTITY;
        while let Some(node) = at {
            world = Mat4::from_translation(tree.nodes[node].rest.translation) * world;
            at = tree.nodes[node].parent;
        }
        world
    };
    let across_the_body = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    for &symmetry in PropAxis::VARIANTS {
        let grip = Grip {
            offset: LocalOffset([Meters(0.02), Meters(-0.1), Meters(0.05)]),
            turn: LocalTurn([Degrees(20.0), Degrees(-35.0), Degrees(50.0)]),
            symmetry,
            hold: None,
        };
        let held = |hand: usize, joint: &str| {
            let placed = render::held_at(model, &model.hands()[hand], &grip);
            assert!(
                placed.scale.min_element() > 0.0,
                "{symmetry:?}: hand {hand} holds the prop turned, never inside out"
            );
            rest(joint) * placed.to_matrix()
        };
        let across_itself = Mat4::from_scale(match symmetry {
            PropAxis::X => Vec3::new(-1.0, 1.0, 1.0),
            PropAxis::Y => Vec3::new(1.0, -1.0, 1.0),
            PropAxis::Z => Vec3::new(1.0, 1.0, -1.0),
        });
        let mirrored = across_the_body * held(0, "hand.r") * across_itself;
        assert!(
            held(1, "hand.l").abs_diff_eq(mirrored, 1.0e-5),
            "{symmetry:?}: the left hand holds the prop where the right's mirror image would"
        );
    }
}

#[test]
fn a_prop_that_hangs_plumb_stays_upright_from_where_the_hand_grips_it_however_the_hand_turns() {
    let content = Game::new()
        .body_of(
            "hero",
            &body_clips(),
            json!({ "hands": [
                { "name": "right", "at": { "joint": "hand.r", "offset": [0.05, 0.02, 0.0], "turn": [90.0, 0.0, 0.0] } },
            ] }),
        )
        .load();
    let model = ActorModel::get(
        &content,
        content.declared::<BodyDef>("hero").expect("declared"),
    );
    let hand = &model.hands()[0];
    let grip = |hold| Grip {
        offset: LocalOffset([Meters(0.4), Meters(0.0), Meters(0.0)]),
        turn: LocalTurn([Degrees(0.0), Degrees(0.0), Degrees(90.0)]),
        symmetry: PropAxis::Z,
        hold,
    };
    for hold in [None, Some(PropHold::Strapped(KeptOff::default()))] {
        assert_eq!(
            render::plumb_from(model, hand, &grip(hold)),
            None,
            "{hold:?}: a prop that does not hang turns with what holds it"
        );
    }
    let plumb = render::plumb_from(
        model,
        hand,
        &grip(Some(PropHold::Hangs(KeptOff::default()))),
    )
    .expect("a prop that hangs");
    let gripped = plumb
        .rigid
        .to_matrix()
        .inverse()
        .transform_point3(plumb.pivot);
    for (case, carried) in [
        ("an arm hanging", Quat::IDENTITY),
        ("a forearm raised", Quat::from_rotation_x(1.2)),
        ("a hand turned over", Quat::from_rotation_z(2.6)),
        (
            "an arm swung out",
            Quat::from_euler(bevy_math::EulerRot::XYZ, 0.7, -1.9, 0.4),
        ),
    ] {
        let hung = plumb.hung(carried);
        assert!(
            (carried * hung.rotation * Vec3::Y).abs_diff_eq(Vec3::Y, 1.0e-4),
            "{case}: the prop's +Y points up"
        );
        assert!(
            hung.to_matrix()
                .transform_point3(gripped)
                .abs_diff_eq(plumb.pivot, 1.0e-4),
            "{case}: the point of the prop the hand grips stays in the hand"
        );
        assert_eq!(
            hung.scale, plumb.rigid.scale,
            "{case}: the prop keeps its size"
        );
    }
}

fn hero(content: &Content) -> &ActorModel {
    body(content, "hero")
}

fn body<'c>(content: &'c Content, name: &str) -> &'c ActorModel {
    let id = content.declared::<BodyDef>(name).expect("a declared body");
    ActorModel::get(content, id)
}

fn refused(game: Game, case: &str) -> LoadReport {
    match game.try_load() {
        Ok(_) => panic!("{case}: loaded"),
        Err(report) => report,
    }
}

fn problems_of<'r>(report: &'r LoadReport, body: &str) -> Vec<(&'static str, &'r str)> {
    let file = fields_file(&path("body", body));
    let errors = report.errors.iter().filter(|error| error.file == file);
    errors
        .map(|error| (error.problem.rule, error.problem.found.as_str()))
        .collect()
}

fn tree(joints: &[(&str, Option<usize>, [f32; 3])]) -> NodeTree {
    let joint = |&(name, parent, at): &(&str, Option<usize>, [f32; 3])| TreeNode {
        name: name.to_owned(),
        parent,
        rest: Rest {
            translation: Vec3::from(at),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        mesh: false,
    };
    NodeTree {
        nodes: joints.iter().map(joint).collect(),
    }
}
