use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::content::{
    Content, FolderReader, LoadError, LoadPurpose, LoadReport, MadeBefore, load, load_around,
    load_making, version,
};
use engine::core::script::RoutineDef;
use engine::systems::GameSettings;
use engine::systems::area::AreaDef;
use engine::systems::npc::{NpcDef, NpcId};
use engine::systems::quest::{NEVER_OFFERED, NEVER_TURNED_IN, QuestDef};
use serde_json::{Value, json};
use testkit::{Game, Map, chain, glb, path, png, script};

use crate::support::game;

/// The text of each problem of `report`, beside the file and the place it is told at.
fn told(report: &LoadReport) -> Vec<(String, String, String)> {
    report
        .errors
        .iter()
        .map(|error| {
            (
                error.file.clone(),
                error.at.pointer().to_owned(),
                error.problem.to_string(),
            )
        })
        .collect()
}

fn refused(game: Game) -> LoadReport {
    game.try_load().err().expect("refused")
}

fn lacking(file: &str, pointer: &str, problem: &str) -> (String, String, String) {
    (file.to_owned(), pointer.to_owned(), problem.to_owned())
}

/// A wolf with no look, a dire wolf based on it that says no more than its name, and a class with
/// no icon.
fn half_made() -> Game {
    game()
        .row("npc", "wolf", json!({ "stats": { "damage": 3.0 } }))
        .row(
            "npc",
            "dire_wolf",
            json!({ "based_on": path("npc", "wolf"), "name": "Dire wolf" }),
        )
        .edit("class", "hero", |hero| {
            let hero = hero.as_object_mut().expect("fields");
            hero.remove("icon");
        })
}

#[test]
fn every_value_only_a_thing_can_say_that_is_missing_is_told_at_once_where_it_is_missing() {
    let report = refused(half_made());
    assert_eq!(
        told(&report),
        [
            lacking(
                "hero.class.json",
                "/icon",
                "needed: Hero has no icon, where there must be an icon, from itself or what it is based on",
            ),
            lacking(
                "wolf.npc.json",
                "/look",
                "needed: wolf has no look, where there must be a look, from itself or what it is based on",
            ),
            lacking(
                "wolf.npc.json",
                "/name",
                "needed: wolf has no name, where there must be a name, from itself or what it is based on",
            ),
        ],
        "what is based on the wolf lacks what the wolf does and is not told apart: {report}"
    );

    let taken = refused(half_made().row(
        "npc",
        "wolf",
        json!({ "name": "Wolf", "look": null, "leash": null }),
    ));
    let rules: Vec<(&str, &str)> = taken
        .errors
        .iter()
        .filter(|error| error.file == "wolf.npc.json")
        .map(|error| (error.at.pointer(), error.problem.rule))
        .collect();
    assert_eq!(
        rules,
        [("/look", "taken off"), ("/leash", "taken off")],
        "null where nothing stands in: {taken}"
    );

    let hunt = refused(
        game()
            .npc("wolf", 5.0, json!({}))
            .resource("coin", 20)
            .quest(
                "hunt",
                json!({
                    "name": "Hunt",
                    "blurb": "Thin them out.",
                    "goals": [
                        { "defeat": { "npc": path("npc", "wolf"), "count": 2 } },
                        { "defeat": { "count": 1 } },
                    ],
                    "drops": [{ "item": path("item", "coin"), "chance": 10.0, "grows": 0.0 }],
                }),
            ),
    );
    let lines: Vec<(&str, &str, &str)> = hunt
        .errors
        .iter()
        .map(|error| (error.file.as_str(), error.at.pointer(), error.problem.rule))
        .collect();
    assert_eq!(
        lines,
        [
            ("hunt.quest.json", "/goals/1/defeat/npc", "needed"),
            ("hunt.quest.json", "/drops/0/from", "needed"),
        ],
        "a line of a list lacks a value as a thing does: {hunt}"
    );
}

/// Whoever makes a game opens it though something is wrong with a thing of it: the game is read
/// without the thing, and what names the thing without the line that does.
#[test]
fn a_game_is_read_without_a_thing_something_is_wrong_with_to_be_mended() {
    let broken =
        json!({ "script": chain(json!({ "when_started": {} }), json!([{ "no_such_step": {} }])) });
    let runs = json!({ "routines": [{ "routine": path("routine", "broken") }] });
    let guarded = game().routine("broken", broken).npc("guard", 10.0, runs);
    let refused = load_making(
        guarded.registry(),
        Arc::new(guarded.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        MadeBefore::default(),
        |_| None,
    );
    assert!(refused.is_err(), "it is told what is wrong with it");

    let around = load_around(
        guarded.registry(),
        Arc::new(guarded.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        |_| None,
    )
    .unwrap_or_else(|report| panic!("{report}"));
    let routine = around.by_path::<RoutineDef>(&path("routine", "broken"));
    assert!(routine.is_none(), "the routine something is wrong with");
    let guard = around
        .by_path::<NpcDef>(&path("npc", "guard"))
        .expect("who runs it");
    assert!(
        guard.get(&around).behaviour().routines.is_empty(),
        "less the line"
    );

    let sign = json!({ "prop": path("prop", "gone"), "reach": 3.0 });
    let signed = game().edit_settings(|settings| settings["absence_sign"] = sign);
    let around = load_around(
        signed.registry(),
        Arc::new(signed.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        |_| None,
    )
    .unwrap_or_else(|report| panic!("{report}"));
    assert!(
        around.built::<GameSettings>().absence_sign.is_none(),
        "what is wrong in the game's settings is no thing to leave out: what its starter states stands in"
    );
}

/// A quest nobody offers keeps a game from being played and not from being worked on: there it is
/// still to be made, as a value a thing lacks is. Nothing is told of it while something stands in
/// the place of what lacks a value, since whoever offers it may be what was left out.
#[test]
fn what_no_player_comes_to_is_still_to_be_made_in_a_game_worked_on() {
    let errand = || {
        Game::new()
            .area("start", &Map::of(&["........"; 8]), json!([]))
            .hero("start", 1.0, 1.0)
            .engine_rows()
            .whole()
            .quest(
                "errand",
                json!({
                    "name": "Errand",
                    "blurb": "Run it.",
                    "goals": [{ "task": { "task": "run", "label": "Run it" } }],
                    "hand_over": "Done.",
                }),
            )
    };
    let game = errand();
    let rules = |told: &[LoadError]| -> Vec<&'static str> {
        told.iter().map(|error| error.problem.rule).collect()
    };
    let unreached = [NEVER_OFFERED, NEVER_TURNED_IN];
    let held = load(
        game.registry(),
        Arc::new(game.folder()),
        version::build(),
        "the server did not start",
        LoadPurpose::Play,
    );
    let held = held.err().expect("nothing plays it");
    assert_eq!(rules(&held.errors), unreached, "{held}");

    let read = made(&game, None);
    assert_eq!(rules(read.gaps()), unreached);
    assert!(!read.stands_in(), "it is read as its files state it");

    let of_errand = json!({ "quest": path("quest", "errand"), "who": testkit::told("user") });
    let altar = json!({
        "use": { "title": "Altar", "reach": 2.0 },
        "script": script(json!({
            "when_used": { "when_used": {}, "to": { "next": "offer" } },
            "offer": { "offer_quest": of_errand, "to": { "accepted": "hand_in" } },
            "hand_in": { "hand_in": of_errand },
        })),
    });
    let offered = errand().prop_of("altar", glb(&[]), altar);
    let read = made(&offered, None);
    assert_eq!(
        rules(read.gaps()),
        [""; 0],
        "a prop offers and takes back what it says, wherever something lays it"
    );

    let lacking = game.npc("orc", 10.0, json!({})).edit("npc", "orc", |orc| {
        orc.as_object_mut().expect("fields").remove("look");
    });
    let read = made(&lacking, None);
    assert_eq!(rules(read.gaps()), ["needed"]);
    assert!(read.stands_in(), "something stands in for the orc");
}

/// Neither a server nor anything else that plays a game starts on one that lacks a value, whatever
/// it is started for, and it is told of the value alone, not of the area the thing stands in, of
/// what the area does as its rounds are cleared nor of the settings that start there.
#[test]
fn a_game_that_lacks_a_value_is_not_played() {
    for purpose in [LoadPurpose::Play, LoadPurpose::Check] {
        let round = json!({
            "who": [{ "what": path("npc", "hermit") }],
            "count": 1,
        });
        let wakes = chain(
            json!({ "when_round_cleared": {} }),
            json!([{ "wake": { "life": "waves" } }]),
        );
        let stands = json!([
            { "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 4.0, "y": 4.0 } },
            { "type": "life", "name": "waves", "waves": { "rounds": [round] }, "script": wakes },
        ]);
        let game = Game::new()
            .area("start", &Map::of(&["........"; 8]), stands)
            .hero("start", 1.0, 1.0)
            .engine_rows()
            .whole()
            .npc("orc", 10.0, json!({}))
            .npc(
                "hermit",
                10.0,
                json!({ "away": [{ "time": "Night" }] }),
            )
            .asset("icons/time.png", png(1, 1))
            .edit_settings(|settings| {
                settings["daylight"] = json!({
                    "day_length": 1200.0,
                    "start": 10.0,
                    "times": [{ "name": "Night", "from": 21.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" }],
                });
            });
        let whole = |game: &Game| {
            load(
                game.registry(),
                Arc::new(game.folder()),
                version::build(),
                "the server did not start",
                purpose,
            )
        };
        assert!(whole(&game).is_ok());
        let gapped = game.edit("npc", "orc", |orc| {
            let orc = orc.as_object_mut().expect("fields");
            orc.remove("look");
        });
        let report = whole(&gapped).err().expect("refused");
        assert_eq!(report.errors.len(), 1, "{report}");
        assert_eq!(report.errors[0].file, "orc.npc.json");
        assert!(report.to_string().contains("orc has no look"), "{report}");
    }
}

/// `game` as whoever makes it works on it, loaded after it was `earlier`.
fn made(game: &Game, earlier: Option<Content>) -> Content {
    load_making(
        game.registry(),
        Arc::new(game.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        MadeBefore {
            held: earlier.clone(),
            loaded: earlier,
            ids: None,
        },
        |_| None,
    )
    .unwrap_or_else(|report| panic!("{report}"))
}

/// Whoever makes a game works on it while a line of a list still lacks its value: the thing is
/// read without the line, so what names the thing is read as it stands, and what is lacking is
/// told all the same. So it is too once the game has loaded with the line whole, and what the
/// line named is gone since.
#[test]
fn a_thing_whose_line_lacks_a_value_is_read_without_the_line_while_the_game_is_made() {
    let hunted = |bear: Option<Value>| {
        let asks = json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([{ "offer_quest": {
            "quest": path("quest", "hunt"),
            "asks": false,
            "who": testkit::told("player"),
        } }])) });
        let mut second = json!({ "count": 1 });
        let game = match bear {
            Some(bear) => {
                second["npc"] = bear;
                game().npc("bear", 5.0, json!({}))
            }
            None => game(),
        };
        game.npc("wolf", 5.0, json!({}))
            .npc("warden", 5.0, asks)
            .quest(
                "hunt",
                json!({
                    "name": "Hunt",
                    "blurb": "Thin them out.",
                    "goals": [
                        { "defeat": { "npc": path("npc", "wolf"), "count": 2 } },
                        { "defeat": second },
                    ],
                    "hand_over": "Done.",
                }),
            )
    };
    let whole = made(&hunted(Some(json!(path("npc", "bear")))), None);
    assert!(whole.gaps().is_empty());

    for (case, earlier) in [("never whole", None), ("whole before", Some(whole))] {
        let made = made(&hunted(None), earlier);

        let lacking: Vec<(&str, &str)> = made
            .gaps()
            .iter()
            .map(|gap| (gap.file.as_str(), gap.at.pointer()))
            .collect();
        assert_eq!(
            lacking,
            [("hunt.quest.json", "/goals/1/defeat/npc")],
            "{case}"
        );
        let hunt = made
            .by_path::<QuestDef>(&path("quest", "hunt"))
            .expect("the quest is read");
        assert_eq!(hunt.get(&made).goals.len(), 1, "{case}: less the line");
        let warden = made
            .by_path::<NpcDef>(&path("npc", "warden"))
            .expect("the warden");
        assert_eq!(nodes_of(&made, warden), 2, "{case}: who offers it");
    }
}

/// What is read in the place of things that lack a value hangs on what each of them names, never
/// on which of them came first: the same game reads alike however often it is loaded.
#[test]
fn a_game_that_lacks_values_reads_alike_every_time() {
    let hunted = |game: Game, second: Value| {
        game.npc("wolf", 5.0, json!({})).quest(
            "hunt",
            json!({
                "name": "Hunt",
                "blurb": "Thin them out.",
                "goals": [
                    { "defeat": { "npc": path("npc", "cub"), "count": 2 } },
                    { "defeat": second },
                ],
                "hand_over": "Done.",
            }),
        )
    };
    let whole = hunted(
        game().npc("cub", 5.0, json!({})),
        json!({ "npc": path("npc", "wolf"), "count": 1 }),
    );
    let earlier = made(&whole, None);

    // With its body gone the cub can't be read as it last was, and the hunt as it last was names it.
    let lacking = hunted(
        game().row("npc", "cub", json!({ "name": "Cub" })),
        json!({ "count": 1 }),
    );
    let read: BTreeSet<Option<usize>> = (0..16)
        .map(|_| {
            let made = made(&lacking, Some(earlier.clone()));
            let hunt = made.by_path::<QuestDef>(&path("quest", "hunt"));
            hunt.map(|hunt| hunt.get(&made).goals.len())
        })
        .collect();
    assert_eq!(read.len(), 1, "the goals read each time: {read:?}");
}

/// A node half written is a gap of its file as a goal half written is: the game is made without
/// the least that holds it and the wires that lead there, the file names what it still needs, and
/// nobody plays the game until it is written.
#[test]
fn a_node_that_lacks_what_it_needs_is_left_out_while_the_game_is_made() {
    let player = || testkit::told("player");
    let beside = |key: &str, lacking: Value| {
        let mut nodes = json!({
            "talks": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "waits" } },
            "waits": { "wait": { "seconds": 1 } },
        });
        nodes[key] = lacking;
        nodes
    };
    let after = |lacking: Value| {
        let mut nodes = beside("lacking", lacking);
        nodes["waits"]["to"] = json!({ "next": "lacking" });
        nodes
    };
    let cases = [
        (
            "a step without a value its kind can't be without",
            after(json!({ "heal": { "who": player() } })),
            "/heal/amount",
            2,
        ),
        (
            "an if without what it asks",
            after(json!({ "if": {} })),
            "/if/holds",
            2,
        ),
        (
            "a line without its words",
            after(json!({ "dialogue": { "text": "", "by": "narrator" } })),
            "/dialogue",
            2,
        ),
        (
            "how a line is said without its words",
            after(json!({ "dialogue": { "camera": "gameplay" } })),
            "/dialogue",
            2,
        ),
        (
            "an answer without its words",
            after(testkit::dialogue("Well?", json!([{ "label": "" }]))),
            "/dialogue/answers/0",
            3,
        ),
        (
            "a repeat that leads to no step",
            after(json!({ "repeat": {} })),
            "/repeat",
            2,
        ),
        (
            "damage without its type",
            after(json!({ "damage": { "amount": 1.0, "who": player() } })),
            "/damage",
            2,
        ),
        (
            "a trigger without what it can't be without",
            beside(
                "lacking",
                json!({ "when_told": { "within": 4.0 }, "to": { "next": "waits" } }),
            ),
            "/when_told/words",
            2,
        ),
        (
            "a trigger without what its kind of thing needs of it",
            beside(
                "lacking",
                json!({ "when_entered": {}, "to": { "next": "waits" } }),
            ),
            "/when_entered",
            2,
        ),
        (
            "a step no wire leads to",
            beside("lacking", json!({ "wait": { "seconds": 1 } })),
            "",
            2,
        ),
        (
            "a value read of no node",
            after(json!({
                "heal": { "amount": "full", "who": player() }, "reads": { "player": {} },
            })),
            "/reads/player",
            2,
        ),
    ];
    for (case, nodes, lacking, left) in cases {
        let does = json!({ "script": testkit::script(nodes) });
        let game = game().npc("warden", 5.0, does);
        let made = made(&game, None);
        let gaps: Vec<(&str, &str, &str)> = made
            .gaps()
            .iter()
            .map(|gap| (gap.file.as_str(), gap.at.pointer(), gap.problem.rule))
            .collect();
        let pointer = format!("/script/nodes/lacking{lacking}");
        assert_eq!(
            gaps,
            [("warden.npc.json", pointer.as_str(), "needed")],
            "{case}"
        );
        let warden = made
            .by_path::<NpcDef>(&path("npc", "warden"))
            .unwrap_or_else(|| panic!("{case}: the warden is read"));
        assert_eq!(nodes_of(&made, warden), left, "{case}: less what lacks");

        let refused = refused(game);
        let rules: Vec<&str> = (refused.errors.iter())
            .map(|error| error.problem.rule)
            .collect();
        assert_eq!(rules, ["needed"], "{case}: nobody plays it");
    }
}

fn nodes_of(content: &Content, npc: NpcId) -> usize {
    let script = npc.get(content).behaviour().script;
    script.map_or(0, |script| script.nodes.len())
}

#[test]
fn a_private_area_is_whole_or_none_at_all() {
    let says = json!({ "empty": "Shut", "wrong": "Not that", "right": "Open" });
    let private = |own: Value, default: Value| {
        game()
            .resource("coin", 20)
            .area("vault", &Map::open(8, 8), json!([]))
            .edit("area", "vault", |vault| vault["private"] = own.clone())
            .edit_default("area", |area| area["private"] = default.clone())
    };
    let rules = json!({ "lasts": 60.0 });
    let gap = |own: Value| {
        let report = refused(private(own, rules.clone()));
        let found: Vec<(String, &str)> = report
            .errors
            .iter()
            .map(|error| (error.problem.found.clone(), error.problem.rule))
            .collect();
        assert!(!found.is_empty(), "{report}");
        found
    };
    let whole = json!({
        "players": [1, 5], "price": [{ "item": path("item", "coin") }], "says": says,
        "cooldown": 60.0, "goals": [{ "task": { "task": "gate", "label": "Seal the gate" } }],
        "empties_after": 60.0, "closes_after": 60.0,
    });
    assert!(private(whole.clone(), rules.clone()).try_load().is_ok());
    for field in ["players", "price", "says", "cooldown", "goals"] {
        let mut lacking = whole.clone();
        lacking.as_object_mut().expect("rules").remove(field);
        assert_eq!(
            gap(lacking),
            [(format!("vault's private has no {field}"), "needed")]
        );
    }
    let mut free = whole.clone();
    free["price"] = json!([]);
    assert!(!gap(free).is_empty(), "a private area that costs nothing");

    let content = game()
        .area("vault", &Map::open(8, 8), json!([]))
        .edit_default("area", |area| area["private"] = rules.clone())
        .load();
    let vault = content
        .by_path::<AreaDef>(&path("area", "vault"))
        .expect("the vault");
    assert!(
        vault.get(&content).private.is_none(),
        "what the default says of a private area makes none private"
    );
}

#[test]
fn a_default_file_says_all_a_thing_can_leave_to_it_and_nothing_only_a_thing_can() {
    let file = "starter/default.npc.json";
    let set = |field: &'static str, value: Value| {
        game()
            .npc("orc", 10.0, json!({}))
            .edit_default("npc", move |npc| npc[field] = value)
    };
    let without = game()
        .npc("orc", 10.0, json!({}))
        .edit_default("npc", |npc| {
            let npc = npc.as_object_mut().expect("fields");
            npc.remove("leash");
        });
    let cases = [
        (
            without,
            lacking(
                file,
                "/leash",
                "default: starter/default.npc.json has no leash, where there must be a value, since this \
                 release reads one",
            ),
        ),
        (
            set("name", json!("Creature")),
            lacking(
                file,
                "/name",
                "default: \"name\" is set, where there must be only values every npc could share",
            ),
        ),
        (
            set("based_on", json!("orc.npc.json")),
            lacking(
                file,
                "/based_on",
                "default: \"based_on\" is set, where there must be none in a default file",
            ),
        ),
        (
            set("id", json!("orc.npc.json")),
            lacking(
                file,
                "/id",
                "default: \"id\" is set, where there must be none in a default file",
            ),
        ),
        (
            game().edit_default("body", |body| body["swap"] = json!({ "his": "hers" })),
            lacking(
                "starter/default.body.json",
                "/swap",
                "default: \"swap\" is set, where there must be only values every body could share",
            ),
        ),
    ];
    for (game, expected) in cases {
        let report = refused(game);
        assert_eq!(told(&report), [expected], "{report}");
    }

    let settings = refused(game().edit_default("settings", |settings| {
        let settings = settings.as_object_mut().expect("settings");
        settings.remove("sight");
    }));
    assert_eq!(settings.errors.len(), 1, "{settings}");
    assert_eq!(settings.errors[0].file, "starter/default.settings.json");
}

/// A default file's values are read whether or not anything takes them, so none waits in it to
/// break the first thing that does.
#[test]
fn a_wrong_value_no_thing_takes_from_a_default_file_is_refused_there() {
    let report = refused(game().edit_default("area", |area| {
        area["private"] = json!({ "lasts": "an hour" });
    }));
    let found: Vec<(&str, &str, &str)> = report
        .errors
        .iter()
        .map(|error| (error.file.as_str(), error.at.pointer(), error.problem.rule))
        .collect();
    assert_eq!(
        found,
        [("starter/default.area.json", "/private/lasts", "wrong type")],
        "{report}"
    );
}

#[test]
fn a_default_file_takes_what_it_lacks_from_another_and_keeps_what_it_says() {
    let game = game()
        .npc("orc", 10.0, json!({}))
        .default_file("npc", json!({ "leash": 3.0, "stats": { "health": 5.0 } }));
    let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
    let other = json!({
        "leash": 9.0, "xp": 4, "stats": { "health": 1.0, "damage": 2.0 },
    });
    let completed = reader
        .completed_default("npc", other.to_string().as_bytes())
        .expect("a default file");
    assert_eq!(
        serde_json::from_slice::<Value>(&completed).expect("json"),
        json!({
            "leash": 3.0, "stats": { "health": 5.0, "damage": 2.0 }, "xp": 4,
        })
    );
}

#[test]
fn an_npc_speaks_once_it_has_letters_and_needs_a_clip_for_each() {
    let wolf = |change: fn(&mut Value)| {
        game()
            .npc("wolf", 5.0, json!({}))
            .letters("low")
            .edit("npc", "wolf", change)
    };
    let spoken = |game: Game| {
        let content = game.load();
        let wolves = content.table::<NpcDef>();
        let wolf = wolves.rows().next().expect("a wolf");
        wolf.voice().map(|voice| voice.pace.0)
    };

    assert_eq!(
        spoken(wolf(|_| ())),
        None,
        "the default's way of speaking is no voice"
    );
    let voiced: fn(&mut Value) =
        |wolf| wolf["voice"] = json!({ "letters": testkit::letters("low") });
    assert_eq!(spoken(wolf(voiced)), Some(11.0));

    let short = wolf(voiced)
        .remove(&format!("{}/q.wav", testkit::letters("low")))
        .remove(&format!("{}/x.wav", testkit::letters("low")));
    let making = made(&short, None);
    let wolf_made = making.by_path::<NpcDef>(&path("npc", "wolf"));
    let wolf_made = wolf_made.expect("the wolf").get(&making);
    assert!(
        wolf_made.voice().is_some(),
        "it keeps its voice while the clips are gathered"
    );
    let gaps: Vec<&str> = making.gaps().iter().map(|gap| gap.at.pointer()).collect();
    assert_eq!(gaps, ["/voice/letters"]);
    let told = told(&refused(short));
    assert!(
        told.iter().any(|(file, at, problem)| {
            *file == path("npc", "wolf")
                && at == "/voice/letters"
                && problem.contains("no clip for q and x")
        }),
        "{told:?}"
    );
}
