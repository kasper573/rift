//! A small game whose things name each other in most of the ways things do.

use serde_json::{Value, json};
use testkit::{Game, path};

use crate::support;

/// The experience the valley's one class reaches its second level at.
pub const SECOND_LEVEL: u32 = 10;

/// A valley where a wolf drops its pelt, a smith sells and works it, asks for more of it and is
/// taught by it.
pub fn valley() -> Game {
    let named = |name: &str| {
        let name = name.to_owned();
        move |row: &mut Value| row["name"] = json!(name)
    };
    let based = |name: &str| json!({ "based_on": path("npc", "wolf"), "name": name });
    let mut barrow = based("Barrow Wolf");
    barrow["drops"] = json!([{ "item": path("item", "fang") }]);
    let skill = |name: &str| json!({ "name": name, "icon": "icons/skill.png", "points": [1] });
    let mut scorch = skill("Scorch");
    scorch["target"] = json!("enemy");
    scorch["does"] = json!([{ "when_used": { "do": [
        { "apply": { "status": path("status_effect", "burning"), "for": 5 } },
    ] } }]);
    let status =
        |name: &str, kind: &str| json!({ "name": name, "icon": "icons/skill.png", "kind": kind });
    let mut blessed = status("Blessed", "buff");
    blessed["while_active"] = json!([{ "ward": { "statuses": { "harmful": true } } }]);
    let talks = json!([{ "when_talked_to": { "reach": 2.0, "do": [
        { "say": { "text": "Bring me pelts." } },
        { "offer_quest": { "quest": path("quest", "hunt") } },
        { "hand_in": { "quest": path("quest", "hunt") } },
        { "open_shop": { "shop": path("shop", "furs") } },
        { "open_shop": { "shop": path("shop", "stall") } },
        { "open_crafting": { "title": "Furs", "books": [{ "book": path("recipe_book", "furs") }] } },
    ] } }]);
    let shop = |name: &str, sells: Value| json!({ "mark": testkit::mark("sign"), "buys_back": 12, "name": name, "sells": sells });
    let recipe = json!({
        "key": "cap", "makes": [{ "item": path("item", "cap") }],
        "from": [{ "item": path("item", "pelt"), "count": 3 }], "takes": 1.0,
    });
    let vein = json!({
        "name": "Vein", "holds": 1, "work": "forge", "takes": 1.0,
        "drops": [{ "item": path("item", "ore"), "count": 2 }],
    });
    support::game()
        .asset("icons/skill.png", testkit::png(16, 16))
        .mark("sign")
        .plays("hero", json!({ "forge": "attack" }))
        .row("work", "forge", json!({ "move": "forge" }))
        .resource("pelt", 20)
        .edit("item", "pelt", named("Pelt"))
        .resource("fang", 20)
        .edit("item", "fang", named("Fang"))
        .resource("ore", 20)
        .edit("item", "ore", named("Ore"))
        .resource("cap", 20)
        .edit("item", "cap", named("Cap"))
        .equipment("blade", json!({ "name": "Blade", "skills": [path("skill", "scorch")] }))
        .equipment("club", json!({ "name": "Club" }))
        .item(
            "salve",
            json!({
                "name": "Salve", "category": "material", "stack": 5,
                "does": [{ "when_used": { "do": [
                    { "remove": { "statuses": { "harmful": true } } },
                ] } }],
            }),
        )
        .item(
            "scroll",
            json!({ "name": "Scroll", "category": "material", "stack": 5, "uses_skill": path("skill", "scorch") }),
        )
        .prop_of("vein", testkit::glb(&[]), json!({ "harvest": vein }))
        .prop("rock", json!([]))
        .npc(
            "wolf",
            8.0,
            json!({ "drops": [{ "item": path("item", "pelt"), "chance": 3.0 }] }),
        )
        .edit("npc", "wolf", named("Wolf"))
        .edit("npc", "wolf", |wolf| {
            wolf["skills"] = json!([{ "skill": path("skill", "scorch"), "rank": 1 }]);
        })
        .row("npc", "dire_wolf", based("Dire Wolf"))
        .row("npc", "barrow_wolf", barrow)
        .npc("smith", 8.0, json!({ "does": talks }))
        .edit("npc", "smith", named("Smith"))
        .row(
            "shop",
            "furs",
            shop("Furs", json!([{ "item": path("item", "pelt"), "price": [{ "item": path("item", "ore"), "count": 6 }] }])),
        )
        .row("shop", "stall", shop("Stall", json!([{ "item": path("item", "ore"), "price": [] }])))
        .row(
            "recipe_book",
            "furs",
            json!({ "mark": testkit::mark("sign"), "work": "forge", "recipes": [recipe] }),
        )
        .quest(
            "hunt",
            json!({
                "name": "The Hunt", "blurb": "Thin them out.",
                "goals": [{ "defeat": { "npc": path("npc", "wolf"), "count": 2 } }],
                "hand_over": "Well done.",
                "reward": { "items": [{ "item": path("item", "cap") }] },
            }),
        )
        .row("skill", "guard", skill("Guard"))
        .row("skill", "brace", skill("Brace"))
        .row("skill", "scorch", scorch)
        .status("burning", status("Burning", "debuff"))
        .status("blessed", blessed)
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, SECOND_LEVEL]);
            hero["skill_points"] = json!([1, 1]);
            hero["tree"] = json!([
                { "key": "guard", "skill": path("skill", "guard"), "at": [0.0, -0.428571] },
                { "key": "brace", "skill": path("skill", "brace"), "at": [0.0, 0.285714],
                  "after": [{ "skill": path("skill", "guard"), "rank": 1 }] },
            ]);
        })
        .edit_scene(support::AREA, |scene| {
            let lives = |name: &str, x: f64| json!({ "type": "life", "who": [{ "what": path("npc", name) }], "at": { "x": x, "y": 3.0 } });
            scene.as_array_mut().expect("a scene").extend([
                lives("wolf", 5.0),
                lives("smith", 3.0),
                json!({ "type": "life", "who": [{ "what": path("prop", "vein") }], "at": { "x": 6.0, "y": 6.0 } }),
            ]);
        })
}
