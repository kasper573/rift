use std::sync::Arc;

use engine::core::content::{
    Content, FolderReader, LoadPurpose, LoadReport, load, load_making, version,
};
use engine::core::script::ScriptDef;
use engine::systems::area::AreaDef;
use engine::systems::npc::NpcDef;
use engine::systems::quest::QuestDef;
use serde_json::{Value, json};
use testkit::{Game, Map, path, png};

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
                "needed: Hero has no icon; expected an icon, from itself or what it is based on",
            ),
            lacking(
                "wolf.npc.json",
                "/look",
                "needed: wolf has no look; expected a look, from itself or what it is based on",
            ),
            lacking(
                "wolf.npc.json",
                "/name",
                "needed: wolf has no name; expected a name, from itself or what it is based on",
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
            .npc("wolf", 5.0, json!([]))
            .resource("coin", 20)
            .quest(
                "hunt",
                json!({ "title": "Hunt", "blurb": "Thin them out.", "modules": [
            { "type": "defeat", "npc": path("npc", "wolf"), "count": 2 },
            { "type": "defeat", "count": 1 },
            { "type": "drop", "item": path("item", "coin"), "chance": 10.0, "grows": 0.0 },
        ] }),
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
            ("hunt.quest.json", "/modules/1/npc", "needed"),
            ("hunt.quest.json", "/modules/2/from", "needed"),
        ],
        "a line of a list lacks a value as a thing does: {hunt}"
    );
}

/// Neither a server nor anything else that plays a game starts on one that lacks a value, whatever
/// it is started for, and it is told of the value alone, not of the area the thing stands in nor of
/// the settings that start there.
#[test]
fn a_game_that_lacks_a_value_is_not_played() {
    for purpose in [LoadPurpose::Play, LoadPurpose::Check] {
        let stands = json!([{ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 4.0, "y": 4.0 } }]);
        let game = Game::new()
            .area("start", &Map::of(&["........"; 8]), stands)
            .hero("start", 1.0, 1.0)
            .engine_rows()
            .whole()
            .npc("orc", 10.0, json!([]))
            .npc(
                "hermit",
                10.0,
                json!([{ "type": "absence", "spans": [{ "time": "Night" }] }]),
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
        earlier,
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
        let asks = json!({
            "met": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "ask" },
            "ask": { "type": "accept_quest", "quest": path("quest", "hunt") },
        });
        let runs = json!([{ "type": "script", "script": path("script", "asks") }]);
        let mut second = json!({ "type": "defeat", "count": 1 });
        let game = match bear {
            Some(bear) => {
                second["npc"] = bear;
                game().npc("bear", 5.0, json!([]))
            }
            None => game(),
        };
        game.npc("wolf", 5.0, json!([]))
            .script("asks", "npc", asks)
            .npc("warden", 5.0, runs)
            .quest(
                "hunt",
                json!({ "title": "Hunt", "blurb": "Thin them out.", "modules": [
                    { "type": "defeat", "npc": path("npc", "wolf"), "count": 2 },
                    second,
                    { "type": "hand_over", "text": "Done." },
                ] }),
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
        assert_eq!(lacking, [("hunt.quest.json", "/modules/1/npc")], "{case}");
        let hunt = made
            .by_path::<QuestDef>(&path("quest", "hunt"))
            .expect("the quest is read");
        assert_eq!(hunt.get(&made).modules.len(), 2, "{case}: less the line");
        let asks = made.by_path::<ScriptDef>(&path("script", "asks"));
        assert!(asks.is_some(), "{case}: the script that names the quest");
        let warden = made
            .by_path::<NpcDef>(&path("npc", "warden"))
            .expect("the warden");
        assert_eq!(warden.get(&made).modules.len(), 1, "{case}: who runs it");
    }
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
            .npc("orc", 10.0, json!([]))
            .edit_default("npc", move |npc| npc[field] = value)
    };
    let without = game()
        .npc("orc", 10.0, json!([]))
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
                "default: starter/default.npc.json has no leash; expected a value, since this \
                 release reads one",
            ),
        ),
        (
            set("name", json!("Creature")),
            lacking(
                file,
                "/name",
                "default: \"name\" is set; expected only values every npc could share",
            ),
        ),
        (
            set("based_on", json!("orc.npc.json")),
            lacking(
                file,
                "/based_on",
                "default: \"based_on\" is set; expected none in a default file",
            ),
        ),
        (
            set("id", json!("orc.npc.json")),
            lacking(
                file,
                "/id",
                "default: \"id\" is set; expected none in a default file",
            ),
        ),
        (
            game().edit_default("body", |body| body["swap"] = json!({ "his": "hers" })),
            lacking(
                "starter/default.body.json",
                "/swap",
                "default: \"swap\" is set; expected only values every body could share",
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
        .npc("orc", 10.0, json!([]))
        .default_file("npc", json!({ "leash": 3.0, "stats": { "health": 5.0 } }));
    let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
    let other = json!({
        "leash": 9.0, "attitude": "hostile", "stats": { "health": 1.0, "damage": 2.0 },
    });
    let completed = reader
        .completed_default("npc", other.to_string().as_bytes())
        .expect("a default file");
    assert_eq!(
        serde_json::from_slice::<Value>(&completed).expect("json"),
        json!({
            "leash": 3.0, "stats": { "health": 5.0, "damage": 2.0 }, "attitude": "hostile",
        })
    );
}

#[test]
fn an_npc_speaks_once_it_has_letters_and_needs_a_clip_for_each() {
    let wolf = |change: fn(&mut Value)| {
        game()
            .npc("wolf", 5.0, json!([]))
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
