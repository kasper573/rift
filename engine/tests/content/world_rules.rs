use engine::core::content::ErrorPlace;
use engine::core::ground::{GroundSize, Heightfield, LiquidMap, PaintMap};
use engine::core::units::Meters;
use engine::systems::area;
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, POND, ROCK, box_border, box_footprint, chain, path, told};

const YARD: &str = "yard";

/// What a designer reads where an area says something the game can't play, at the field that says
/// it.
#[test]
fn what_an_area_says_wrong_is_told_where_it_says_it() {
    let size = GroundSize {
        width: 8,
        height: 8,
    };
    let cases = [
        (
            yard(json!([])).tiles(YARD, area::PAINT, &PaintMap::from_fn(size, |_, _| 12)),
            "The paint names terrain 12, and this area has none of that number.",
        ),
        (
            yard(json!([])).tiles(YARD, area::LIQUID_MAP, &LiquidMap::from_fn(size, |_, _| 3)),
            "The liquid map names liquid 3, and this area has none of that number.",
        ),
        (
            area_with("relief", json!({ "lowest": 2.0, "highest": 16.0 })),
            "Ground level, 0 m, must lie between the lowest and the highest.",
        ),
        (
            area_with(
                "made",
                json!({ "rules": [{ "terrain": path("terrain", ROCK), "warmth": [null, 0.0] }] }),
            ),
            "This area doesn't say how warm it is. Add Colder with height.",
        ),
        (
            area_with(
                "made",
                json!({ "rules": [{ "terrain": path("terrain", "moss") }] }),
            )
            .row("terrain", "moss", ground()),
            "This area doesn't paint it. Paint it once, or pick one it has.",
        ),
        (
            area_with(
                "overlook",
                json!({
                    "eye": { "x": 2.0, "y": 6.0 }, "eye_height": 2.0,
                    "target": { "x": 2.0, "y": 2.0 }, "target_height": 1.0,
                    "fov": 40.0, "slots": [{ "at": { "x": 2.0, "y": 2.0 } }],
                }),
            ),
            "Only the area named under Game › Interface can be character select.",
        ),
    ];
    for (game, sentence) in cases {
        assert_told(game, sentence);
    }
}

/// Two tiles of an area's ground that share an edge say the same of it: a height that differs is a
/// crack in the ground, and a check of the game finds it.
#[test]
fn tiles_of_ground_that_do_not_meet_are_told() {
    let size = GroundSize {
        width: 512,
        height: 32,
    };
    let step = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        Meters(if column >= 600 { 1.0 } else { 0.0 })
    });
    let game = || {
        Game::new()
            .area(YARD, &Map::open(512, 32), json!([]))
            .hero(YARD, 1.0, 1.0)
            .tiles(YARD, area::HEIGHT, &step)
    };
    assert!(game().try_load().is_ok(), "one ground meets itself");
    let [first, ..] = step.sources().into_iter().collect::<Vec<_>>()[..] else {
        panic!("a step has tiles");
    };
    let torn = game().part(
        "area",
        YARD,
        &area::HEIGHT.named(&first.name(), "png"),
        (Heightfield::from_fn(size, HEIGHTS, |_, _| Meters(2.0)).encode_tile(first))
            .expect("it reads")
            .expect("a tile")
            .to_vec(),
    );
    let report = torn.try_load().err().expect("refused");
    assert!(
        report.errors.iter().any(|error| error
            .problem
            .expected
            .starts_with("Two tiles of ground don't meet: heights ")),
        "{report}"
    );
}

#[test]
fn what_a_life_says_wrong_is_told_where_it_says_it() {
    let all = box_border([1.0, 1.0, 5.0, 5.0]);
    let wolf = json!([{ "what": path("npc", "wolf") }]);
    let ore = json!([{ "what": path("prop", "vein") }]);
    let spot = json!({ "x": 3.0, "y": 3.0 });
    let sunny = json!({ "type": "during", "time": "Day" });
    let cases = [
        (
            json!({ "who": wolf, "at": spot, "outline": all }),
            "/outline",
            "One stands here, or many live in the outline.",
        ),
        (
            json!({ "who": wolf, "outline": all, "count": 2, "per_square_km": 3.0 }),
            "/per_square_km",
            "Say how many, or how many a km².",
        ),
        (
            json!({ "who": wolf, "outline": all }),
            "",
            "How many live here?",
        ),
        (json!({ "who": wolf }), "", "How many live here?"),
        (
            json!({ "who": [{ "what": path("npc", "wolf") }, { "what": path("npc", "bear") }], "at": spot }),
            "/who",
            "Only one can stand here.",
        ),
        (
            json!({ "who": [{ "what": path("npc", "wolf") }, { "what": path("npc", "wolf") }], "outline": all, "count": 2 }),
            "/who/1",
            "Listed twice. Give it one share.",
        ),
        (
            json!({ "who": wolf, "outline": all, "count": 2, "on_water": true }),
            "/who/0/what",
            "Creatures walk the ground. Only what is harvested can lie on water.",
        ),
        (
            json!({ "who": ore, "outline": all, "count": 2, "on_water": true, "lives_on": [path("terrain", ROCK)] }),
            "/lives_on",
            "Ground or water, not both.",
        ),
        (
            json!({ "who": ore, "outline": all, "count": 2, "lives_on": [path("terrain", "moss")] }),
            "/lives_on",
            "This area paints none of these.",
        ),
        (
            json!({ "who": [{ "what": path("npc", "wolf"), "when": sunny }], "outline": all, "count": 2, "respawn": null }),
            "/respawn",
            "It comes and goes with the hour, so it needs a time to come back in.",
        ),
        (
            json!({ "who": [{ "what": path("npc", "wolf"), "when": { "type": "level" } }], "outline": all, "count": 2 }),
            "/who/0/when",
            "Who lives here is the same for everyone. Ask only about the hour and the weather.",
        ),
        (
            json!({ "who": wolf, "outline": all, "count": 2, "when": { "type": "remembers", "memory": path("memories", "met") } }),
            "/when",
            "Only one who stands here can be shown to some players.",
        ),
        (
            json!({ "outline": all, "waves": { "rounds": [{ "who": wolf, "count": "endless" }] } }),
            "/waves/rounds/0/at_once",
            "how many are there at a time",
        ),
        (
            json!({ "outline": all, "waves": { "rounds": [{ "who": wolf, "count": 2, "at_once": 3 }] } }),
            "/waves/rounds/0/at_once",
            "At once can't be more than there are.",
        ),
        (
            json!({ "outline": all, "respawn": null, "waves": { "rounds": [{ "who": wolf, "count": 3, "at_once": 1 }] } }),
            "/respawn",
            "A fallen one's place must fill again. Set Comes back after.",
        ),
        (
            json!({
                "outline": all, "waves": { "rounds": [{ "who": wolf, "count": 3 }, { "who": wolf, "count": 1 }] },
                "script": chain(
                    json!({ "when_round_cleared": { "round": 3 } }),
                    json!([{ "wait": { "seconds": 1 } }]),
                ),
            }),
            "/script/nodes/when_round_cleared/when_round_cleared/round",
            "Its rounds are counted from 1 to 2.",
        ),
    ];
    for (life, field, sentence) in cases {
        assert_node_told("life", life, field, sentence);
    }
    let twice = json!([
        { "type": "life", "who": wolf, "at": spot },
        { "type": "life", "who": wolf, "at": { "x": 5.0, "y": 5.0 } },
    ]);
    assert_told(yard(twice), "wolf already lives in this area.");
}

#[test]
fn what_a_place_says_wrong_is_told_where_it_says_it() {
    let all = json!([box_border([1.0, 1.0, 5.0, 5.0])]);
    let props = json!([path("prop", "pebble")]);
    let cases = [
        (
            json!({ "outlines": all }),
            "",
            "A place does only what is added to it.",
        ),
        (
            json!({ "outlines": all, "shows_name": "border" }),
            "/name",
            "Players need a name to read.",
        ),
        (
            json!({ "scatter": { "props": props, "per_square_meter": 0.2 } }),
            "/scatter",
            "Say where: scatter needs an outline.",
        ),
    ];
    for (place, field, sentence) in cases {
        assert_node_told("place", place, field, sentence);
    }
}

#[test]
fn a_warp_that_covers_no_ground_to_walk_on_is_told() {
    let warp = |outline: [f64; 4]| {
        json!([
            { "type": "thing", "prop": path("prop", "boulder"), "at": { "x": 5.0, "y": 5.0 } },
            { "type": "place", "outlines": [box_border(outline)], "script": chain(
                json!({ "when_entered": {} }),
                json!([{ "send_to": {
                    "to": { "area": path("area", YARD), "x": 1.0, "y": 1.0 },
                    "who": told("visitor"),
                } }]),
            ) },
        ])
    };
    for (outline, covers_none) in [([4.0, 4.0, 2.0, 2.0], true), ([2.0, 4.0, 4.0, 2.0], false)] {
        let game = yard(warp(outline)).prop("boulder", box_footprint(3.0, 3.0));
        let wrong = game.try_load().err().map(|report| report.errors);
        let mut wrong = wrong.iter().flatten();
        let told = wrong.any(|error| error.problem.rule == "warp object has no ground");
        assert_eq!(told, covers_none, "{outline:?}");
    }
}

#[test]
fn what_a_terrain_says_wrong_is_told_where_it_says_it() {
    let pebble = json!([{ "prop": path("prop", "pebble") }]);
    let blade = json!({ "width": 0.05, "height": 0.4 });
    let either = "A layer has props or a blade.";
    let stands_alone = "Litter can't keep this. Move the layer to Stands.";
    let cases = [
        (
            "stands",
            json!({ "per_square_meter": 0.1 }),
            "/props",
            either,
        ),
        (
            "stands",
            json!({ "blade": blade, "per_square_meter": 0.1 }),
            "/blade",
            "Only litter can be bare blades.",
        ),
        (
            "stands",
            json!({ "props": pebble, "per_square_meter": 0.1, "tint": [[255, 0, 0, 255], [0, 0, 255, 255]] }),
            "/tint",
            "Only litter can be tinted.",
        ),
        (
            "litter",
            json!({ "props": pebble, "blade": blade, "per_square_meter": 1.0 }),
            "/props",
            either,
        ),
        (
            "litter",
            json!({ "props": pebble, "per_square_meter": 1.0, "apart": 0.5 }),
            "/apart",
            stands_alone,
        ),
        (
            "litter",
            json!({ "props": pebble, "per_square_meter": 1.0, "seed": 7 }),
            "/seed",
            stands_alone,
        ),
        (
            "litter",
            json!({ "blade": blade, "per_square_meter": 1.0, "among": "glades" }),
            "/blade",
            "Blades grow evenly.",
        ),
        (
            "litter",
            json!({ "props": pebble, "per_square_meter": 9.0 }),
            "/per_square_meter",
            "Too thick: at most 8 on a square metre.",
        ),
    ];
    for (group, layer, field, sentence) in cases {
        let game = yard(json!([])).shader("grass").edit("shader", "grass", |shader| shader["stage"] = json!("cover")).row("terrain", "moss", {
            let mut moss = ground();
            moss[group] = match group {
                "litter" => json!({ "drawn_by": { "shader": path("shader", "grass") }, "layers": [layer] }),
                _ => json!([layer]),
            };
            moss
        });
        let layers = if group == "litter" {
            "/litter/layers/0"
        } else {
            "/stands/0"
        };
        assert_told_at(
            game,
            &path("terrain", "moss"),
            &format!("{layers}{field}"),
            sentence,
        );
    }
}

#[test]
fn what_a_liquid_or_a_weather_says_wrong_is_told_where_it_says_it() {
    let pond = |change: fn(&mut Value)| yard(json!([])).pond().edit("liquid", POND, change);
    for (game, field, sentence) in [
        (
            pond(|pond| pond["freezes"] = json!({ "into": path("liquid", POND), "below": -2.0 })),
            "/freezes/into",
            "Pick another liquid.",
        ),
        (
            pond(|pond| pond["wading"] = json!({ "deepest": 2.0, "too_deep": 1.0 })),
            "/wading/too_deep",
            "Too deep can't be shallower than where one is slowest.",
        ),
    ] {
        assert_told_at(game, &path("liquid", POND), field, sentence);
    }
    let fair = |next: Value| json!({ "name": "Fair", "lasts": [60.0, 120.0], "next": next });
    for (weather, field, sentence) in [
        (
            json!({ "spells": [fair(json!([{ "spell": "Rain" }]))] }),
            "/spells/0/next/0/spell",
            "There is no spell of that name.",
        ),
        (
            json!({ "spells": [{ "name": "Fair" }, { "name": "Fair" }] }),
            "/spells/1/name",
            "Each spell needs a name of its own.",
        ),
        (
            json!({ "spells": [fair(json!([{ "spell": "Fair", "share": 0.0 }]))] }),
            "/spells/0/next",
            "One of the spells must be able to follow.",
        ),
        (
            json!({ "spells": [{ "name": "Fair", "next": [{ "spell": "Fair" }] }] }),
            "/spells/0/lasts",
            "How long does it last, before another follows?",
        ),
        (
            json!({ "rain": null, "spells": [{ "name": "Wet", "rain": 0.5 }] }),
            "/spells/0/rain",
            "This weather can't rain. Add Rain or take it off the spell.",
        ),
    ] {
        let game = yard(json!([])).row("weather", "odd", weather);
        assert_told_at(game, &path("weather", "odd"), field, sentence);
    }
}

fn yard(scene: Value) -> Game {
    Game::new()
        .terrains()
        .area(YARD, &Map::open(8, 8), scene)
        .hero(YARD, 1.0, 1.0)
        .npc("wolf", 5.0, json!({}))
        .npc("bear", 5.0, json!({}))
        .prop("pebble", json!([]))
        .memory("met", "never")
}

fn area_with(field: &str, value: Value) -> Game {
    yard(json!([])).edit("area", YARD, |area| area[field] = value)
}

fn ground() -> Value {
    json!({ "color": [70, 110, 60, 255], "footstep": path("sound", testkit::STEP) })
}

fn assert_node_told(kind: &str, mut node: Value, field: &str, sentence: &str) {
    node["type"] = json!(kind);
    let game = yard(json!([node]))
        .row("terrain", "moss", ground())
        .resource("ore", 10)
        .plays("wolf", json!({ "dig": "attack" }))
        .row("work", "dig", json!({ "move": "dig" }))
        .prop_of(
            "vein",
            testkit::glb(&[]),
            json!({ "harvest": {
                "name": "Vein", "work": "dig", "holds": 1, "takes": 1.0,
                "drops": [{ "item": path("item", "ore") }],
            } }),
        );
    let scene = format!("{}/{}", path("area", YARD), area::scene::SCENE_FILE);
    assert_told_at(game, &scene, &format!("/0{field}"), sentence);
}

fn assert_told_at(game: Game, file: &str, pointer: &str, sentence: &str) {
    let report = game.try_load().err().expect(sentence);
    assert!(
        report.errors.iter().any(|error| {
            error.file == file
                && matches!(&error.at, ErrorPlace::Json { pointer: at, .. } if at == pointer)
                && error.problem.expected == sentence
        }),
        "{sentence} at {file} {pointer}:\n{report}"
    );
}

fn assert_told(game: Game, sentence: &str) {
    let report = game.try_load().err().expect(sentence);
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.problem.expected == sentence),
        "{sentence}:\n{report}"
    );
}
