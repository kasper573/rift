use std::sync::Arc;

use engine::core::content::{
    ErrorPlace, LoadPurpose, RULES_FILE, SETTINGS_FILE, fields_file, load_making, version,
};
use engine::systems::skill::{Rank, SkillDef, SkillStat};
use serde_json::{Value, json};
use testkit::{Declared, Game, Map, path};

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
            "casting and steps for its use",
            json!({ "casts": path("skill", "strike"), "scripts": [{ "script": path("script", "drink") }] }),
            "casts and used",
        ),
        (
            "casting while held",
            json!({ "category": "gear", "casts": path("skill", "strike") }),
            "casts while worn or held",
        ),
    ] {
        let mut fields = fields;
        if fields.get("category").is_none() {
            fields["category"] = json!("material");
        }
        let game = armed()
            .script(
                "drink",
                "item",
                json!({ "used": { "type": "on", "event": "used" } }),
            )
            .item("thing", fields);
        refuses(case, game, &path("item", "thing"), rule);
    }
}

#[test]
fn a_skill_is_refused_where_what_it_states_means_nothing_for_how_it_is_used() {
    for (case, script, fields, rule) in [
        (
            "a passive with a cooldown",
            "held",
            json!({ "cooldown": 2.0 }),
            "passive with a cooldown",
        ),
        (
            "a passive basic attack",
            "held",
            json!({ "basic_attack": true }),
            "passive basic attack",
        ),
        (
            "a basic attack that cools",
            "strike",
            json!({ "target": "enemy", "basic_attack": true, "cooldown": 1.0 }),
            "basic attack with a cooldown",
        ),
        (
            "numbers for fewer ranks",
            "strike",
            json!({ "points": [1, 1, 1], "power": [1.0, 2.0] }),
            "ranks don't match",
        ),
        (
            "no range at all",
            "strike",
            json!({ "target": "enemy", "range": 0.0 }),
            "out of range",
        ),
        (
            "a range from where its user stands",
            "strike",
            json!({ "target": "self", "range": 2.0 }),
            "range from the caster",
        ),
        (
            "an area on its user",
            "strike",
            json!({ "target": "self", "area": { "circle": { "radius": 2.0 } } }),
            "area without targets",
        ),
        (
            "most of one target",
            "strike",
            json!({ "target": "enemy", "max_targets": 2 }),
            "no area",
        ),
    ] {
        let mut row = json!({
            "name": "Thing",
            "icon": "icons/strike.png",
            "power": 1.0,
            "scripts": [{ "script": path("script", script) }],
        });
        merge(&mut row, fields);
        let held = json!({
            "activated": { "type": "on", "event": "activated", "next": "more" },
            "more": { "type": "boost", "stat": "max_health", "by": 1.0 },
        });
        let game = armed()
            .script("held", "skill", held)
            .row("skill", "thing", row);
        refuses(case, game, &path("skill", "thing"), rule);
    }

    let unstated = || {
        let power =
            json!({ "type": "skill_stat", "skill": path("skill", "strike"), "stat": "power" });
        let strikes = json!({
            "used": { "type": "on", "event": "used", "next": "hit" },
            "hit": { "type": "damage", "who": { "type": "skill_targets" }, "by": power },
        });
        armed()
            .script("strike", "skill", strikes)
            .edit("skill", "strike", |strike| {
                strike.as_object_mut().expect("fields").remove("power");
            })
    };
    let strike = path("skill", "strike");
    refuses("a power its steps read", unstated(), &strike, "needed");
    let game = unstated();
    let made = load_making(
        game.registry(),
        Arc::new(game.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        None,
        |_| None,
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
        node["after"] = json!([{ "skill": path("skill", first) }]);
        node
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
            "starts with",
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
    ] {
        let game = armed().edit("class", "hero", |hero| {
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
        "deposit": 0,
        "max_listings": 2,
        "page_rows": 50,
    });
    for (case, fields, rule) in [
        (
            "no class to start as",
            json!({ "player": { "classes": [], "stats": testkit::stats(30.0) } }),
            "out of range",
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
        .row(
            "skill",
            "parry",
            json!({
                "name": "Parry",
                "icon": "icons/strike.png",
                "power": 1.0,
                "scripts": [{ "script": path("script", "strike") }],
            }),
        )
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
