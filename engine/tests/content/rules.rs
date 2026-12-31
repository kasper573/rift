use std::sync::Arc;

use engine::core::content::{
    ErrorPlace, LoadPurpose, LoadWarnings, MadeBefore, RULES_FILE, SETTINGS_FILE, fields_file,
    load_making,
};
use engine::systems::skill::{Rank, SkillDef, SkillStat};
use serde_json::{Value, json};
use testkit::{Declared, Game, Map, chain, path, told};

use crate::support::game;

#[test]
fn a_thing_of_a_table_is_refused_where_it_contradicts_itself() {
    for (at, rule, row) in [
        (
            "categories/both",
            "held and worn",
            json!({ "held": "hand", "slot": "chest", "stance": path("stances", "sword") }),
        ),
        ("categories/neither", "held and worn", json!({})),
        ("categories/bare", "needed", json!({ "held": "hand" })),
        (
            "categories/crown",
            "no such slot",
            json!({ "slot": "halo" }),
        ),
        (
            "categories/material",
            "word taken",
            json!({ "held": "hand", "stance": path("stances", "sword") }),
        ),
        (
            "categories/idle",
            "out of place",
            json!({ "held": "hand", "stance": path("stances", "sword"), "work": "dig" }),
        ),
        (
            "categories/shovel",
            "out of place",
            json!({ "held": "tool", "stance": path("stances", "sword"), "work": "dig", "damage_type": "cut" }),
        ),
    ] {
        let (table, word) = at.split_once('/').expect("a table and a word");
        let mut row = row;
        row["name"] = json!(word);
        row["sounds"] = json!("quiet");
        let game = armed().row(table, word, row);
        refuses(at, game, RULES_FILE, rule);
    }
}

#[test]
fn an_item_is_refused_where_what_it_states_means_nothing_for_its_category() {
    let grip = json!({ "offset": [0.1, 0.0, 0.0] });
    for (case, fields, rule) in [
        (
            "a grip on what lies in the bag",
            json!({ "grip": grip }),
            "not held",
        ),
        (
            "a stance on what lies in the bag",
            json!({ "stance": path("stances", "sword") }),
            "not held",
        ),
        (
            "a damage type on what lies in the bag",
            json!({ "damage_type": "cut" }),
            "not held",
        ),
        (
            "skills on what lies in the bag",
            json!({ "skills": [path("skill", "strike")] }),
            "not worn",
        ),
        (
            "money with a stack",
            json!({ "money": true, "stack": 5 }),
            "money that stacks",
        ),
        ("a stack of nothing", json!({ "stack": 0 }), "out of range"),
        (
            "using a skill and steps for its use",
            json!({ "uses_skill": path("skill", "strike"), "script": chain(json!({ "when_used": {} }), json!([
                { "wait": { "seconds": 1 } },
            ])) }),
            "uses a skill and used",
        ),
        (
            "using a skill while equipped",
            json!({ "category": "gear", "uses_skill": path("skill", "strike") }),
            "uses a skill while equipped",
        ),
        (
            "used up by a use it has none of",
            json!({ "used_up": true }),
            "does nothing with used_up",
        ),
    ] {
        let mut fields = fields;
        if fields.get("category").is_none() {
            fields["category"] = json!("material");
        }
        let game = armed().item("thing", fields);
        refuses(case, game, &path("item", "thing"), rule);
    }
}

#[test]
fn a_skill_is_refused_where_what_it_states_means_nothing_for_how_it_is_used() {
    for (case, behaviour, fields, rule) in [
        (
            "a passive with a cooldown",
            held(),
            json!({ "cooldown": 2.0 }),
            "passive with a cooldown",
        ),
        (
            "a passive basic attack",
            held(),
            json!({ "basic_attack": true }),
            "passive basic attack",
        ),
        (
            "a basic attack that cools",
            strikes(),
            json!({ "target": "enemy", "basic_attack": true, "cooldown": 1.0 }),
            "basic attack with a cooldown",
        ),
        (
            "a basic attack that uses items up",
            strikes(),
            json!({
                "target": "enemy",
                "basic_attack": true,
                "uses_up": [{ "item": path("item", "sword"), "count": 1 }],
            }),
            "basic attack that uses items up",
        ),
        (
            "numbers for fewer ranks",
            strikes(),
            json!({ "points": [1, 1, 1], "power": [1.0, 2.0] }),
            "ranks don't match",
        ),
        (
            "no range at all",
            strikes(),
            json!({ "target": "enemy", "range": 0.0 }),
            "out of range",
        ),
        (
            "a range from where its user stands",
            strikes(),
            json!({ "target": "self", "range": 2.0 }),
            "range from the user",
        ),
        (
            "an area on its user",
            strikes(),
            json!({ "target": "self", "area": { "circle": { "radius": 2.0 } } }),
            "area without targets",
        ),
        (
            "most of one target",
            strikes(),
            json!({ "target": "enemy", "max_targets": 2 }),
            "no area",
        ),
    ] {
        let mut row = json!({
            "name": "Thing",
            "icon": "icons/strike.png",
            "power": 1.0,
        });
        merge(&mut row, behaviour);
        merge(&mut row, fields);
        let game = armed().row("skill", "thing", row);
        refuses(case, game, &path("skill", "thing"), rule);
    }

    let strike = path("skill", "strike");
    let with_a_bow = |game: Game| {
        let bow = path("categories", "bow");
        let game = game.equipment_category("bow");
        game.edit("skill", "strike", |strike| {
            strike["wielding"] = json!([bow])
        })
    };
    assert!(
        with_a_bow(armed()).flaws().contains(&"nothing to wield"),
        "nobody can use it"
    );

    let unstated = || {
        armed().edit("skill", "strike", |strike| {
            strike.as_object_mut().expect("fields").remove("power");
            strike["script"] = chain(
                json!({ "when_used": {} }),
                json!([{ "damage": {
                "type": "none",
                "amount": { "type": "own", "own": "power" },
                "who": told("target"),
            } }]),
            );
        })
    };
    refuses("a power its steps read", unstated(), &strike, "needed");
    let game = unstated();
    let made = load_making(
        game.registry(),
        Arc::new(game.folder()),
        "the game did not load",
        LoadPurpose::Check,
        MadeBefore::default(),
        |_| None,
        testkit::off(),
    )
    .unwrap_or_else(|report| panic!("{report}"));
    let lacks: Vec<(&str, &str)> = made
        .gaps()
        .iter()
        .map(|gap| (gap.file.as_str(), gap.at.pointer()))
        .collect();
    assert_eq!(
        lacks,
        [(fields_file(&strike).as_str(), "/power")],
        "the power is still to be stated, and whoever makes the game works on it meanwhile"
    );
}

/// What a skill is aimed at is one character it can ask something of, and those its area takes in
/// are several.
#[test]
fn a_skill_asks_something_of_whom_it_is_aimed_at_only_where_that_is_one() {
    let theirs = |stat: &str| {
        let value = json!({ "type": "stat", "stat": stat });
        json!({ "type": "about", "who": told("target"), "value": value })
    };
    let hurt = json!({ "type": "<=", "a": theirs("health"), "b": theirs("max_health") });
    let asks = chain(
        json!({ "when_used": {} }),
        json!([{ "if": { "holds": hurt } }]),
    );
    let aimed = |fields: Value| {
        let mut row = json!({
            "name": "Finish",
            "icon": "icons/strike.png",
            "script": asks,
        });
        merge(&mut row, fields);
        armed().row("skill", "finish", row)
    };
    for target in ["enemy", "ally", "self"] {
        if let Err(report) = aimed(json!({ "target": target })).try_load() {
            panic!("aimed at {target}: {report}");
        }
    }
    let area = json!({ "target": "enemy", "area": { "circle": { "radius": 2.0 } } });
    let finish = path("skill", "finish");
    refuses(
        "those in an area",
        aimed(area),
        &finish,
        "hands on no such value",
    );
}

#[test]
fn a_skill_is_told_it_does_nothing_only_where_it_is_never_used_and_holds_nothing() {
    let told = |behaviour: Value| {
        let mut row = json!({ "name": "Thing", "icon": "icons/strike.png" });
        merge(&mut row, behaviour);
        let content = armed().row("skill", "thing", row).load();
        let file = fields_file(&path("skill", "thing"));
        let warnings = &content.built::<LoadWarnings>().0;
        warnings
            .iter()
            .any(|warning| warning.file == file && warning.problem.rule == "does nothing")
    };
    assert!(told(json!({})), "neither used nor holding anything");
    assert!(!told(held()), "only holding something while known");
    assert!(!told(strikes()), "used");
}

#[test]
fn a_skill_says_what_each_rank_changes_of_the_rank_before() {
    let content = armed()
        .edit("skill", "strike", |strike| {
            strike["points"] = json!([1, 1, 1]);
            strike["power"] = json!([1.1, 1.4, 1.7]);
            strike["range"] = json!([2.0, 2.0, 2.5]);
            strike["cooldown"] = json!(0.0);
        })
        .load();
    let strike = content.declared::<SkillDef>("strike").expect("the strike");
    let changes = |stat: SkillStat| {
        let def = strike.get(&content);
        [1, 2, 3].map(|rank| stat.change_at(def, Rank(rank)))
    };
    assert_eq!(changes(SkillStat::Power), [1.1, 0.3, 0.3]);
    assert_eq!(
        changes(SkillStat::Range),
        [0.0, 0.0, 0.5],
        "a use says its range"
    );
    assert_eq!(changes(SkillStat::Cooldown), [0.0; 3]);
}

#[test]
fn a_class_is_refused_where_its_levels_or_its_tree_lead_nowhere() {
    let node = |skill: &str, at: [f64; 2]| json!({ "skill": path("skill", skill), "at": at });
    let after = |skill: &str, at: [f64; 2], first: &str| {
        let mut node = node(skill, at);
        node["requires"] = json!([{ "skill": { "skill": path("skill", first) } }]);
        node
    };
    let requires = |requirements: Value| {
        let mut node = node("strike", [0.0, 0.0]);
        node["requires"] = requirements;
        json!({ "tree": [node] })
    };
    for (case, fields, rule) in [
        (
            "a first level that costs",
            json!({ "xp": [5] }),
            "first level",
        ),
        (
            "levels out of order",
            json!({ "xp": [0, 20, 10], "skill_points": 1 }),
            "levels out of order",
        ),
        (
            "points for other levels",
            json!({ "xp": [0, 10], "skill_points": [1, 1, 1] }),
            "levels don't match",
        ),
        (
            "a stat for other levels",
            json!({ "stats": { "damage": [1.0, 2.0] } }),
            "levels don't match",
        ),
        (
            "health at a level",
            json!({ "stats": { "health": 5.0 } }),
            "not a character's",
        ),
        (
            "a skill taught twice",
            json!({ "tree": [node("strike", [0.0, 0.0]), node("strike", [2.0, 0.0])] }),
            "skill twice",
        ),
        (
            "nodes on one another",
            json!({ "tree": [node("strike", [0.0, 0.0]), node("parry", [0.1, 0.0])] }),
            "nodes overlap",
        ),
        (
            "a node after itself",
            json!({ "tree": [after("strike", [0.0, 0.0], "strike")] }),
            "needs itself",
        ),
        (
            "a node after no node",
            json!({ "tree": [after("strike", [0.0, 0.0], "parry")] }),
            "not in this tree",
        ),
        (
            "nodes after each other",
            json!({ "tree": [after("strike", [0.0, 0.0], "parry"), after("parry", [2.0, 0.0], "strike")] }),
            "cycle",
        ),
        (
            "a level asked twice",
            requires(json!([{ "level": { "reached": 1 } }, { "level": { "reached": 1 } }])),
            "level twice",
        ),
        (
            "a level no character reaches",
            requires(json!([{ "level": { "reached": 9 } }])),
            "out of range",
        ),
        (
            "none of an item",
            requires(json!([{ "carries": { "item": path("item", "sword"), "count": 0 } }])),
            "out of range",
        ),
        (
            "a boolean compared with a number",
            requires(json!([{ "memory": { "memory": "met", "number": 3 } }])),
            "nothing to compare",
        ),
        (
            "a number compared with none",
            requires(json!([{ "memory": { "memory": "favour" } }])),
            "needed",
        ),
        (
            "a text",
            requires(json!([{ "memory": { "memory": "title" } }])),
            "wrong type",
        ),
    ] {
        let holding = |name: &str, holds: &str| json!({ "name": name, "holds": holds });
        let game = armed()
            .memory("met", "never")
            .row("memories", "favour", holding("Favour", "integer"))
            .row("memories", "title", holding("Title", "text"));
        let game = game.edit("class", "hero", |hero| {
            if fields["skill_points"] == json!(1) {
                hero["skill_points"] = json!([1, 1, 1]);
            }
            for (key, value) in fields.as_object().expect("fields") {
                if key != "skill_points" || value.is_array() {
                    hero[key] = value.clone();
                }
            }
        });
        refuses(case, game, &path("class", "hero"), rule);
    }
}

#[test]
fn a_shop_is_refused_where_a_trade_of_its_own_is_unclear() {
    let coins = json!([{ "item": path("item", "coin"), "count": 1 }]);
    let ware = |more: Value| {
        let mut ware = json!({ "item": path("item", "ore"), "price": coins });
        merge(&mut ware, more);
        json!({ "sells": [ware] })
    };
    for (case, fields, rule) in [
        (
            "a ware without a price",
            json!({ "sells": [{ "item": path("item", "ore") }] }),
            "needed",
        ),
        (
            "a stock that never comes back",
            ware(json!({ "stock": 2 })),
            "needed",
        ),
        (
            "a stock back at once",
            ware(json!({ "stock": 2, "restock": 0.0 })),
            "out of range",
        ),
        (
            "buying an item and a sort",
            json!({ "buys": [{ "item": path("item", "ore"), "sort": "material", "pays": coins }] }),
            "one of two",
        ),
        (
            "buying what never changes hands",
            json!({ "buys": [{ "item": path("item", "relic"), "pays": coins }] }),
            "not sold",
        ),
        (
            "paying more than it asks",
            json!({
                "sells": [{ "item": path("item", "ore"), "price": coins }],
                "buys": [{ "item": path("item", "ore"), "pays": [{ "item": path("item", "coin"), "count": 2 }] }],
            }),
            "shop loses money",
        ),
    ] {
        let mut shop = json!({ "name": "Stall" });
        merge(&mut shop, fields);
        let game = armed()
            .mark("trade")
            .resource("ore", 5)
            .item("coin", json!({ "category": "material", "money": true }))
            .item("relic", json!({ "category": "material", "bound": "yes" }))
            .row("shop", "stall", shop);
        refuses(case, game, &path("shop", "stall"), rule);
    }
}

/// A condition a file states by itself, outside any script, is asked of one character: it holds
/// while it is a yes or a no about them, and is refused where it asks about anybody else, whom
/// nothing there knows, or answers with anything but a yes or a no.
#[test]
fn a_condition_a_file_states_by_itself_is_asked_of_one_character() {
    let coins = json!([{ "item": path("item", "coin"), "count": 1 }]);
    let stating =
        |place: &str, condition: Value| {
            match place {
        "an item" => armed().edit("item", "sword", |sword| sword["requires"] = condition),
        "a skill" => armed().edit("skill", "strike", |strike| strike["requires"] = condition),
        "a ware" => armed()
            .mark("trade")
            .resource("ore", 5)
            .item("coin", json!({ "category": "material", "money": true }))
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "sells": [{
                    "item": path("item", "ore"),
                    "price": coins,
                    "requires": condition,
                }] }),
            ),
        "a thing" => armed()
            .prop("crate", json!([]))
            .edit_scene("start", |scene| {
                *scene = json!([{
                    "type": "thing",
                    "prop": path("prop", "crate"),
                    "at": { "x": 5.0, "y": 5.0 },
                    "when": condition,
                }]);
            }),
        "what a shop buys" => armed()
            .mark("trade")
            .resource("ore", 5)
            .item("coin", json!({ "category": "material", "money": true }))
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "buys": [{
                    "item": path("item", "ore"),
                    "pays": coins,
                    "requires": condition,
                }] }),
            ),
        "who sees a quest" => armed().quest("errand", quest("when", condition)),
        "who may take a quest" => armed().quest("errand", quest("requires", condition)),
        "a command" => armed().row("command", "wave", json!({
                "requires": condition,
                "script": chain(json!({ "when_sent": {} }), json!([
                    { "wait": { "seconds": 1 } },
                ])),
            })),
        "a creature's skill" => armed().npc(
            "hermit",
            20.0,
            json!({ "skills": [{ "skill": path("skill", "strike"), "when": condition }] }),
        ),
        "what a status holds" => armed().status(
            "blessed",
            json!({ "name": "Blessed", "icon": "icons/strike.png", "kind": "buff", "while_active": [
                { "boost": { "stat": "max_health", "by": 1.0, "when": condition } },
            ] }),
        ),
        "an if" => {
            armed().npc("hermit", 20.0, talks(json!({ "if": { "holds": condition } })))
        }
        "an answer" => {
            let answers = json!([{ "label": "Yes.", "requires": condition }]);
            armed().npc("hermit", 20.0, talks(testkit::dialogue("Well?", answers)))
        }
        _ => armed()
            .npc("hermit", 20.0, json!({}))
            .edit_scene("start", |scene| {
                *scene = json!([{
                    "type": "life",
                    "who": [{ "what": path("npc", "hermit") }],
                    "at": { "x": 5.0, "y": 5.0 },
                    "when": condition,
                }]);
            }),
    }
        };
    let seasoned = json!({ "type": ">=", "a": { "type": "level" }, "b": 2 });
    let theirs = json!({ "type": "about", "who": told("target"), "value": { "type": "level" } });
    let of_another = json!({ "type": ">=", "a": theirs, "b": 2 });
    let of_one = [
        ("an item", "/requires"),
        ("a skill", "/requires"),
        ("a ware", "/sells/0/requires"),
        ("what a shop buys", "/buys/0/requires"),
        ("who sees a quest", "/when"),
        ("who may take a quest", "/requires"),
        ("a command", "/requires"),
        ("a thing", "/0/when"),
        ("one who stands somewhere", "/0/when"),
    ];
    let of_two = [
        ("a creature's skill", "/skills/0/when"),
        ("what a status holds", "/while_active/0/boost"),
        ("an if", "/script/nodes/if/if"),
        ("an answer", "/script/nodes/dialogue/dialogue/answers/0"),
    ];
    let refused = |place: &str, condition: &Value| -> Vec<(&'static str, String, String)> {
        let loaded = stating(place, condition.clone()).try_load();
        let report = loaded.err();
        let errors = report.iter().flat_map(|report| &report.errors);
        let told = errors.map(|error| {
            let at = error.at.pointer().to_owned();
            (error.problem.rule, at, error.problem.expected.clone())
        });
        told.collect()
    };
    for (place, _) in of_one {
        let rules: Vec<&str> = (refused(place, &of_another).iter())
            .map(|(rule, ..)| *rule)
            .collect();
        assert_eq!(rules, ["nothing called"], "{place}, of another");
    }
    let mut told = Vec::new();
    for (place, at) in of_one.into_iter().chain(of_two) {
        assert_eq!(refused(place, &seasoned), [], "{place}, asked of one");
        let every = [
            (json!({ "type": "level" }), "an integer"),
            (json!(5), "an integer"),
            (json!(0.5), "a float"),
            (json!("night"), "a text"),
        ];
        // What a condition is not is judged alike wherever one is stated.
        let tried = if place == "an item" { every.len() } else { 1 };
        for (no_condition, is) in every.into_iter().take(tried) {
            let expected = format!("a boolean, not {is}");
            let found = refused(place, &no_condition);
            if found != [("wrong type", at.to_owned(), expected)] {
                told.push(format!("{place}, {no_condition}: {found:?}"));
            }
        }
    }
    assert!(told.is_empty(), "{}", told.join("\n"));
}

#[test]
fn a_test_character_is_refused_where_no_player_could_be_so() {
    for (case, fields, rule) in [
        (
            "a skill of no tree",
            json!({ "skills": { path("skill", "parry"): 1 } }),
            "not in the tree",
        ),
        (
            "more ranks than its level grants",
            json!({ "skills": { path("skill", "strike"): 2 } }),
            "too many ranks",
        ),
        (
            "a bar of what it can't use",
            json!({ "bar": [path("skill", "parry")] }),
            "skill not known",
        ),
        (
            "a bar of what it hasn't",
            json!({ "bar": [path("item", "ore")] }),
            "item not held",
        ),
        (
            "a stack too high",
            json!({ "bag": [{ "item": path("item", "ore"), "count": 9 }] }),
            "bag too full",
        ),
        (
            "a start it knows nothing of",
            json!({ "known_areas": [path("area", "cove")] }),
            "start not known",
        ),
        (
            "a memory of another kind",
            json!({ "memories": { "met": 3 } }),
            "memory type",
        ),
    ] {
        let mut row = json!({ "name": "Wynn", "class": path("class", "hero") });
        merge(&mut row, fields);
        let game = armed()
            .resource("ore", 5)
            .memory("met", "never")
            .area("cove", &Map::open(8, 8), json!([]))
            .edit("skill", "strike", |strike| strike["points"] = json!([1, 1]))
            .edit("class", "hero", |hero| {
                hero["tree"] = json!([{ "skill": path("skill", "strike"), "at": [0.0, 0.0] }]);
            })
            .row("test_character", "wynn", row);
        refuses(case, game, &path("test_character", "wynn"), rule);
    }
}

#[test]
fn the_settings_are_refused_where_players_could_not_start_or_trade() {
    let bound = json!({
        "currency": path("item", "relic"),
        "max_goods_items": 2,
        "max_price_items": 2,
        "durations": [3600.0],
        "max_listings": 2,
        "page_rows": 50,
    });
    for (case, fields, rule) in [
        (
            "no class to start as",
            json!({ "player": { "classes": [], "stats": testkit::character_stats(30.0) } }),
            "out of range",
        ),
        (
            "health to start with",
            json!({ "player": { "classes": [path("class", "hero")], "stats": testkit::stats(30.0) } }),
            "not a character's",
        ),
        (
            "a currency that never changes hands",
            json!({ "market": bound }),
            "bound currency",
        ),
        (
            "a banned word with a space",
            json!({ "names": { "banned": [" crown"] } }),
            "not a word",
        ),
    ] {
        let game = armed()
            .item("relic", json!({ "category": "material", "bound": "yes" }))
            .edit_settings(|settings| merge(settings, fields));
        refuses(case, game, SETTINGS_FILE, rule);
    }
}

/// A game of a sword that strikes, a parry nobody learns, one kind of damage and one of work.
fn armed() -> Game {
    let mut parry = json!({
        "name": "Parry",
        "icon": "icons/strike.png",
        "power": 1.0,
    });
    merge(&mut parry, strikes());
    game()
        .sword()
        .row(
            "damage_types",
            "cut",
            json!({ "name": "Cut", "icon": "icons/strike.png" }),
        )
        .edit("body", "hero", |body| {
            body["plays"]["dig"] = json!("attack");
        })
        .row("work", "dig", json!({ "move": "dig" }))
        .row("skill", "parry", parry)
}

fn talks(steps: Value) -> Value {
    let steps = if steps.is_array() {
        steps
    } else {
        json!([steps])
    };
    json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), steps) })
}

/// A quest whose `field` states `condition`.
fn quest(field: &str, condition: Value) -> Value {
    let mut quest = json!({
        "name": "Errand",
        "blurb": "Run it.",
        "goals": [{ "task": { "task": "run", "label": "Run it" } }],
        "hand_over": "Done.",
    });
    quest[field] = condition;
    quest
}

/// What the file of a skill says that strikes its target when used.
fn strikes() -> Value {
    json!({ "script": chain(json!({ "when_used": {} }), json!([
        { "animate": { "move": "attack" } },
        { "damage": {
            "type": "none",
            "amount": { "type": "stat", "stat": "damage" },
            "who": told("target"),
        } },
    ])) })
}

/// What the file of a skill says that only holds while known.
fn held() -> Value {
    json!({ "while_active": [{ "boost": { "stat": "max_health", "by": 1.0 } }] })
}

fn merge(into: &mut Value, fields: Value) {
    for (key, value) in fields.as_object().expect("fields") {
        into[key] = value.clone();
    }
}

fn refuses(case: &str, game: Game, file: &str, rule: &str) {
    let file = fields_file(file);
    let Err(report) = game.try_load() else {
        panic!("{case}: loads");
    };
    let found = report.errors.iter().any(|error| {
        error.file == file
            && error.problem.rule == rule
            && matches!(error.at, ErrorPlace::Json { .. })
    });
    assert!(found, "{case}: wanted {rule} in {file}\n{report}");
}
