//! Small games whose things rest on one another as a game's do.

use bevy_math::{Quat, Vec3};
use engine::core::content::ContentFile;
use engine::core::vfx::Stage;
use engine::systems::area::TerrainDef;
use engine::systems::area::stages::{RAIN, SKY};
use engine::systems::build::BuildingDef;
use engine::systems::skill::SkillDef;
use engine::systems::way::WayDef;
use serde_json::json;

use crate::{
    Game, Map, STEP, box_footprint, box_glb, chain, letters, mark, path, plain_png, png, script,
    told,
};

/// The area of these games.
pub const YARD: &str = "start";
pub const GRAVEL: &str = "gravel";
pub const BARREL: &str = "barrel";

/// An area with a barrel standing at (8, 8), and what the tests lay on it.
pub fn yard() -> Game {
    let barrel = json!([
        { "type": "thing", "prop": path("prop", BARREL), "at": { "x": 8.0, "y": 8.0 } },
    ]);
    let gravel = json!({ "color": [120, 110, 80, 255], "footstep": path("sound", STEP) });
    let lane = json!({
        "width": 2.0, "terrain": path("terrain", GRAVEL), "steepest": 8.0, "shoulder": 1.0,
    });
    Game::new()
        .area(YARD, &Map::open(64, 64), barrel)
        .hero(YARD, 1.0, 1.0)
        .engine_rows()
        .whole()
        .prop(BARREL, box_footprint(1.0, 1.0))
        .row(TerrainDef::TABLE, GRAVEL, gravel)
        .row(WayDef::TABLE, "lane", lane)
}

/// A yard with a building, creatures, a quest and things named after one of the creatures besides.
pub fn village() -> Game {
    let stone = json!({ "tile": 2.0, "drawn_by": { "shader": path("shader", "stone") } });
    let wall = json!({ "thick": 0.3, "height": 3.0, "made_of": path("material", "stone") });
    let hut = json!({
        "door": path("prop", "door"),
        "walls": [path("wall", "plain")],
        "inner": path("wall", "plain"),
        "floor": path("floor", "slab"),
        "roof": { "shape": "flat", "material": path("material", "stone") },
        "windows": null,
    });
    let leaf = box_glb(Vec3::new(1.0, 2.0, 0.1), "wood", [0.5, 0.5, 0.5, 1.0]);
    let door = json!({ "footprint": [], "opening": { "passes": "shut" } });
    let beast = |name: &str| json!({ "name": name, "look": { "body": path("body", "beast") } });
    let goal =
        |name: &str, count: u32| json!({ "defeat": { "npc": path("npc", name), "count": count } });
    yard()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row("material", "stone", stone)
        .row("wall", "plain", wall)
        .row(
            "floor",
            "slab",
            json!({ "made_of": path("material", "stone") }),
        )
        .prop_of("door", leaf, door)
        .row(BuildingDef::TABLE, "hut", hut)
        .body("beast", 1.0)
        .npc("wolf", 20.0, beast("Wolf"))
        .npc("boar", 20.0, beast("Boar"))
        .quest(
            "hunt",
            json!({
                "name": "Hunt",
                "blurb": "Thin them out.",
                "goals": [goal("wolf", 2), goal("boar", 1)],
                "hand_over": "Well done.",
            }),
        )
        .item(
            "tooth",
            json!({ "name": "<ref>wolf.npc.json</ref> Tooth", "category": "material" }),
        )
        .quest(
            "feast",
            json!({
                "name": "Feast of the <ref>tooth.item.json</ref>",
                "blurb": "Bring meat.",
                "goals": [goal("boar", 1)],
                "hand_over": "Well done.",
            }),
        )
        .asset("icons/bite.png", png(1, 1))
        .row(
            "skill_types",
            "bite",
            json!({ "name": "<ref>wolf.npc.json</ref> bite", "icon": "icons/bite.png" }),
        )
        .row(
            SkillDef::TABLE,
            "snap",
            json!({ "name": "Snap", "icon": "icons/bite.png", "points": [1], "types": ["bite"] }),
        )
}

/// The village with a thing of every type there is besides, and with things resting on others in the
/// ways that take more than naming one.
pub fn one_of_each() -> Game {
    named_in_scripts(made_of_things(each_type()))
}

fn each_type() -> Game {
    let icon = "icons/bite.png";
    let waits = chain(
        json!({ "when_started": {} }),
        json!([{ "wait": { "seconds": 1 } }]),
    );
    let barrel =
        json!({ "type": "thing", "prop": path("prop", BARREL), "at": { "x": 1.0, "y": 1.0 } });
    let mut lamp = barrel.clone();
    lamp["at"] = json!({ "x": 30.0, "y": 30.0 });
    lamp["light"] = json!({
        "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0, "height": 2.0, "when": 0.5,
    });
    let asked = |quest: &str| json!({ "quest": path("quest", quest), "who": told("player") });
    let offers = script(json!({
        "met": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "hunt" } },
        "hunt": { "offer_quest": asked("hunt"), "to": { "accepted": "feast" } },
        "feast": { "offer_quest": asked("feast"), "to": { "accepted": "hunted" } },
        "hunted": { "hand_in": asked("hunt"), "to": { "handed_in": "feasted" } },
        "feasted": { "hand_in": asked("feast") },
    }));
    let host = json!({
        "type": "life", "who": [{ "what": path("npc", "boar") }], "at": { "x": 20.0, "y": 20.0 },
    });
    let camp = json!({
        "type": "group", "based_on": path("group", "camp"), "at": { "x": 40.0, "y": 12.0 },
    });
    let hut = json!({
        "type": "building", "building": path("building", "hut"),
        "at": { "x": 44.0, "y": 44.0 },
        "storeys": [{ "rooms": [[[0, 0], [8, 0], [8, 8], [0, 8]]], "openings": [{ "at": [4, 8] }] }],
    });
    let blessed = json!({ "name": "Blessed", "icon": icon, "kind": "buff" });
    let recipe = json!({
        "key": "tooth",
        "makes": [{ "item": path("item", "tooth"), "count": 1 }],
        "from": [{ "item": path("item", "sword"), "count": 1 }],
        "takes": 1.0,
        "mastery": true,
    });
    let sells = json!([{
        "item": path("item", "sword"),
        "price": [{ "item": path("item", "tooth"), "count": 3 }],
    }]);
    village()
        .sword()
        .pond()
        .vfx("sparks")
        .group("camp", json!([barrel]))
        .memory("met", "never")
        .edit("item", "sword", |sword| {
            sword["requires"] = json!({ "type": "remembers", "memory": path("memories", "met") });
        })
        .edit("npc", "boar", |boar| {
            boar["script"] = offers;
            boar["routines"] = json!([{ "routine": path("routine", "waits") }]);
        })
        .row(
            "npc",
            "dire_wolf",
            json!({ "based_on": path("npc", "wolf"), "name": "Dire wolf" }),
        )
        .edit("prop", BARREL, |barrel| {
            barrel["script"] = waits.clone();
        })
        .edit_scene(YARD, |scene| {
            let things = scene.as_array_mut().expect("the yard's things");
            things.extend([lamp, host, camp, hut]);
        })
        .status("blessed", blessed)
        .card_style("worn", json!({}))
        .edit_messages(|messages| messages["interface"]["ok"] = json!("Right"))
        .mark("anvil")
        .routine("waits", json!({ "script": waits.clone() }))
        .row(
            "floor",
            "boards",
            json!({ "made_of": path("material", "stone") }),
        )
        .row(
            "damage_types",
            "fire",
            json!({ "name": "Fire", "icon": icon }),
        )
        .row("work", "forge", json!({ "move": "forge" }))
        .pieces("hero", "torso", &["shirt"])
        .asset("paints/body.png", png(4, 4))
        .asset("paints/cloth.png", plain_png(4, 4, [255; 4]))
        .edit("body", "hero", |hero| {
            hero["wears"] = json!(["shirt"]);
            hero["texture"] = json!("paints/body.png");
            hero["paints"] = json!({
                "cloth": { "colour": [200, 30, 40], "mask": "paints/cloth.png" },
            });
            hero["plays"]["forge"] = json!("attack");
            hero["plays"]["wave"] = json!("attack");
        })
        .row(
            "recipe_book",
            "smithing",
            json!({ "mark": mark("anvil"), "work": "forge", "recipes": [recipe] }),
        )
        .row(
            "shop",
            "box",
            json!({ "name": "Box", "mark": mark("anvil"), "sells": sells }),
        )
        .row(
            "emotes",
            "wave",
            json!({ "name": "Wave", "icon": icon, "plays": "wave" }),
        )
        .row(
            "command",
            "wave",
            json!({ "cooldown": 1.0, "requires": true, "script": chain(
                json!({ "when_sent": {} }),
                json!([{ "wait": { "seconds": 1 } }]),
            ) }),
        )
        .row(
            "looks",
            "stranger",
            json!({ "name": "Stranger", "look": { "body": path("body", "beast") } }),
        )
        .row(
            "test_character",
            "novice",
            json!({ "name": "Novice", "class": path("class", "hero") }),
        )
}

/// `game` with things made of others where the others have to be of their own kind, or something
/// else has to be said along with them.
fn made_of_things(game: Game) -> Game {
    let mended = path("material", "stone");
    let rail = box_glb(Vec3::new(1.0, 1.0, 0.2), "wood", [0.5, 0.4, 0.3, 1.0]);
    let time = |name: &str, from: f32| {
        json!({
            "name": name, "from": from, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/bite.png",
        })
    };
    let quest_drop = json!([{
        "from": path("npc", "wolf"), "item": path("item", "fang"), "chance": 50.0,
    }]);
    let vein = json!({
        "type": "life", "who": [{ "what": path("prop", "vein") }], "at": { "x": 50.0, "y": 12.0 },
    });
    let lane = json!({
        "type": "way", "way": path("way", "lane"),
        "points": [{ "x": 6.0, "y": 50.0 }, { "x": 20.0, "y": 50.0 }],
    });
    let plaster = json!({ "tile": 2.0, "drawn_by": { "shader": path("shader", "stone") } });
    game.shader_on("dome", SKY)
        .shader_on("falling", RAIN)
        .row("material", "plaster", plaster)
        .edit_scene(YARD, |scene| {
            let things = scene.as_array_mut().expect("the yard's things");
            things.extend([vein, lane]);
        })
        .shader_on("glow", Stage::EFFECT)
        .letters("low")
        .edit("npc", "wolf", |wolf| {
            wolf["voice"] = json!({ "letters": letters("low") });
        })
        .edit("npc", "boar", |boar| {
            boar["away"] = json!([{
                "time": "Night", "notice": "Asleep.", "sign": path("prop", BARREL),
            }]);
        })
        .item(
            "fang",
            json!({ "category": "material", "bound": "quest_item" }),
        )
        .edit("quest", "hunt", |hunt| hunt["drops"] = quest_drop)
        .tool("pick", json!({ "category": "forge" }))
        .stance_of("sword_and_gear", ["sword", "gear"])
        .worn(
            "mail",
            json!({ "category": "chest", "looks": [{ "body": path("body", "hero") }] }),
        )
        .prop_of("rail", rail, json!({ "materials": { "wood": mended } }))
        .prop("vein", box_footprint(1.0, 1.0))
        .edit("prop", "vein", |vein| {
            vein["harvest"] = json!({
                "name": "Vein", "work": "forge", "holds": 1, "takes": 1.0,
                "drops": [{ "item": path("item", "tooth") }],
            });
        })
        .row(
            "wall",
            "fence",
            json!({
                "made_of": path("prop", "rail"), "apart": 1.0, "post": path("prop", "rail"),
                "height": 1.0, "thick": 0.2,
            }),
        )
        .edit("floor", "boards", |boards| {
            boards["along"] = json!([{ "stands": path("prop", "rail"), "apart": 2.0 }]);
        })
        .edit("terrain", GRAVEL, |gravel| {
            gravel["stands"] = json!([{
                "props": [{ "prop": path("prop", BARREL) }], "per_square_meter": 0.01,
            }]);
        })
        .edit("weather", YARD, |weather| {
            weather["lightning"] = json!({
                "flash": 1.0, "clap": path("sound", STEP), "roll": path("sound", STEP),
                "near": 100.0, "reach": 1000.0,
            });
            weather["rain"] = json!({
                "drawn_by": { "shader": path("shader", "falling") },
                "shells": [4.0], "slant": 0.0, "wets": 10.0, "dries": 10.0,
            });
        })
        .pose("hero", "raised", &[("hand.r", Quat::from_rotation_x(0.8))])
        .slots("hero", &["chest"])
        .edit("body", "hero", |hero| {
            hero["carries"] = json!([{ "in": "sword", "from": "hand.r", "as": "raised" }]);
            hero["plays"]["sit"] = json!("idle");
        })
        .ridden(
            "beast",
            json!({
                "name": "Mare", "seat": { "joint": "body" }, "rides": "sit",
                "travels": "riding", "reach": 3.0, "barred": "step_off",
            }),
        )
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([{ "skill": path("skill", "snap"), "at": [0.0, 0.0] }]);
        })
        .edit("test_character", "novice", |novice| {
            novice["bag"] = json!([{ "item": path("item", "sword") }]);
        })
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": 10.0,
                "times": [time("Day", 8.0), time("Night", 21.0)],
            });
            settings["market"] = json!({
                "currency": path("item", "tooth"),
                "max_goods_items": 2,
                "max_price_items": 2,
                "durations": [3600.0],
                "max_listings": 2,
                "page_rows": 50,
            });
        })
}

/// `game` with scripts that name things where the step that names one asks for more besides.
fn named_in_scripts(game: Game) -> Game {
    let intro = json!({
        "text": "Here it was.", "as": { "intro": { "heading": "Yard", "picture": "icons/bite.png" } },
    });
    let known = json!({
        "type": "knows_recipe", "book": path("recipe_book", "smithing"), "recipe": "tooth",
    });
    let rounds = chain(
        json!({ "when_talked_to": { "reach": 1.0 } }),
        json!([
            { "hold_prop": { "prop": path("prop", BARREL) } },
            { "apply": {
                "status": path("status_effect", "blessed"), "for": "until_removed", "power": 1,
                "who": told("player"),
            } },
            { "remember": { "memory": path("memories", "met"), "who": told("player") } },
            { "run": { "routine": path("routine", "told"), "part": "when_run" } },
            { "show": { "play": { "effect": path("effect", "sparks") }, "at": { "type": "creature" } } },
            { "notify": { "notice": intro, "who": told("player") } },
            { "open_shop": { "shop": path("shop", "box"), "who": told("player") } },
            { "open_crafting": { "title": "Forge", "books": [{ "book": path("recipe_book", "smithing") }], "who": told("player") } },
            { "if": { "holds": { "type": "and", "of": [
                { "type": "is_class", "class": path("class", "hero") },
                { "type": "knows_area", "area": path("area", YARD) },
            ] } } },
        ]),
    );
    let tells = chain(
        json!({ "when_run": {} }),
        json!([{ "wait": { "seconds": 1 } }]),
    );
    let thanks = json!({
        "text": "Well done: {here}, {hero}.",
        "values": {
            "here": { "type": "knows_area", "area": path("area", YARD) },
            "hero": { "type": "is_class", "class": path("class", "hero") },
        },
    });
    game.routine("told", json!({ "script": tells }))
        .edit("quest", "feast", |feast| feast["hand_over"] = thanks)
        .routine("rounds", json!({ "script": rounds }))
        .edit("npc", "wolf", |wolf| {
            wolf["routines"] = json!([{ "routine": path("routine", "rounds") }]);
        })
        .edit("item", "sword", |sword| {
            sword["requires"] = json!({ "type": "and", "of": [
                sword["requires"], { "type": "is_class", "class": path("class", "hero") }, known,
                { "type": ">=", "a": { "type": "carries", "item": path("item", "tooth") }, "b": 1 },
            ] });
            sword["script"] = chain(
                json!({ "when_used": {} }),
                json!([{ "mount": { "mount": path("body", "beast") } }]),
            );
        })
}
