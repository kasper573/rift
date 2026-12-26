//! A game to bench a server on: one wide area crowded with monsters that hunt whoever comes near
//! and townsfolk who roam and stop to talk, and the test characters a bench's players join as,
//! who fight with what they hold, lunge at what they fight, drink potions, and carry gold and
//! goods to the market. Monsters and fighters alike are drilled: a status that holds a trait of
//! every kind, so the crowd pays for all of them. Every file is a placeholder, as a server's cost
//! is in its counts and its simulation.

use engine::core::ground::GroundSize;
use serde_json::json;

use crate::script::{chain, dialogue, hunting, leads, said, script, told};
use crate::{Game, Map, path, png};

/// The area every player of the crowd starts in.
const CROWD_AREA: &str = "crowd";

const SIDE: usize = 96;
const RAIDERS: u32 = 36;
const TOWNSFOLK: u32 = 18;
const FIGHTERS: usize = 5;
/// The status that holds a trait of every kind.
const DRILLED: &str = "drilled";
/// What the market trades: names a search finds them by.
const GOODS: [&str; 12] = [
    "Iron Ore",
    "Copper Ore",
    "Wolf Hide",
    "Bear Hide",
    "Healing Herb",
    "Silver Trout",
    "Oak Timber",
    "Linen Cloth",
    "Rough Gem",
    "Old Bone",
    "Sheep Wool",
    "Sea Salt",
];

/// The crowd as a whole game, loadable on its own.
pub fn crowd() -> Game {
    crowd_on(|game, modules| game.area(CROWD_AREA, &Map::open(SIDE, SIDE), modules))
}

/// The crowd as a whole game in a corner of an area as wide as a continent, the rest of it open
/// ground nobody comes to: what a server costs where its area is vast and its players few and
/// close together.
pub fn wide_crowd() -> Game {
    crowd_on(|game, modules| game.area_of_size(CROWD_AREA, WIDE, &Map::open(SIDE, SIDE), modules))
}

/// How wide the area of [`wide_crowd`] is.
const WIDE: GroundSize = GroundSize {
    width: 10_000_000,
    height: 10_000_000,
};

/// A life all over the area, of the npc `npc` in one round without end, `at_once` of it alive.
fn everywhere(npc: &str, at_once: u32) -> serde_json::Value {
    json!({
        "type": "life",
        "respawn": null,
        "waves": { "rounds": [{
            "who": [{ "what": path("npc", npc) }], "count": "endless", "at_once": at_once,
        }] },
    })
}

fn crowd_on(area: impl FnOnce(Game, serde_json::Value) -> Game) -> Game {
    let middle = SIDE as f64 / 2.0;
    let mut game = area(
        Game::new(),
        json!([
            everywhere("raider", RAIDERS),
            everywhere("townsfolk", TOWNSFOLK),
        ]),
    )
    .hero(CROWD_AREA, middle, middle)
    .sword()
    .npc("raider", 60.0, hunting(10.0))
    .edit("npc", "raider", |raider| {
        raider["skills"] = json!([{ "skill": path("skill", "strike") }]);
        let nodes = &mut raider["script"]["nodes"];
        nodes["when_started"]["to"]["next"] = json!("drill");
        nodes["drill"] = json!({
            "apply": {
                "status": path("status_effect", DRILLED),
                "for": "until_removed",
                "who": { "type": "creature" },
            },
            "to": { "next": "turn_hostile" },
        });
    })
    .npc(
        "townsfolk",
        30.0,
        json!({ "script": script(json!({
            "when_started": { "when_started": {}, "to": { "next": "roam" } },
            "roam": { "repeat": {}, "to": { "each_time": "wander" } },
            "wander": { "wander": { "priority": 1 }, "to": { "next": "pause" } },
            "pause": { "wait": { "seconds": 1 }, "to": { "next": "roam" } },
            "when_talked_to": {
                "when_talked_to": { "reach": 2.0 },
                "to": { "next": "greeting" },
            },
            "greeting": dialogue(
                "Fine weather for it.",
                json!([
                    { "label": "What news?", "to": "news" },
                    { "label": "Goodbye." },
                ]),
            ),
            "news": leads(
                said("Raiders on the north road again."),
                json!({ "next": "parting" }),
            ),
            "parting": dialogue("Mind how you go.", json!([{ "label": "Goodbye." }])),
        })) }),
    );
    game = game
        .edit("item", "sword", |sword| {
            sword["skills"] =
                json!([path("skill", "strike"), path("skill", "lunge"), path("skill", "drill")]);
        })
        .asset("icons/drill.png", png(1, 1))
        .status(DRILLED,
            json!({
                "name": "Drilled",
                "icon": "icons/drill.png",
                "kind": "buff",
                "while_active": [
                    { "boost": { "stat": "max_health", "by": 5.0 } },
                    { "resist": { "by": 0.1 } },
                    { "ward": { "statuses": { "harmful": true } } },
                    { "ban": { "acts": ["gather"] } },
                    { "exempt": { "from": ["displacement"] } },
                    { "conceal": {} },
                    { "perceive": {} },
                    { "empower": { "by": 0.1 } },
                ],
            }),
        )
        .row(
            "skill",
            "drill",
            json!({
                "name": "Drill",
                "icon": "icons/drill.png",
                "target": "self",
                "points": [1],
                "cooldown": 20.0,
                "script": chain(json!({ "when_used": {} }), json!([{ "apply": {
                    "status": path("status_effect", DRILLED),
                    "for": 60.0,
                    "who": told("target"),
                } }])),
            }),
        )
        .row(
            "skill",
            "lunge",
            json!({
                "name": "Lunge",
                "icon": "icons/drill.png",
                "target": "spot",
                "range": 6.0,
                "points": [1],
                "cooldown": 4.0,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "move": { "to": { "type": "aim" }, "by": { "ground": { "speed": 12.0 } } } },
                ])),
            }),
        )
        .item(
            "potion",
            json!({
                "name": "Potion",
                "category": "material",
                "stack": 50,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "heal": { "amount": 25.0, "who": { "type": "user" } } },
                ])),
            }),
        )
        .item(
            "gold",
            json!({ "name": "Gold", "category": "material", "stack": 100000 }),
        )
        .edit_settings(|settings| {
            settings["mail"] = json!({
                "inbox": 50, "attachments": 6, "title_length": 60, "notice_title_length": 25, "text_length": 1000, "a_minute": 6
            });
            settings["market"] = json!({
                "currency": path("item", "gold"),
                "max_goods_items": 3,
                "max_price_items": 3,
                "durations": [43200.0, 86400.0, 172800.0],
                "deposit": { "item": path("item", "gold"), "count": 5 },
                "max_listings": 20,
                "page_rows": 50,
            });
        });
    for good in GOODS {
        game = game.item(
            &file_name(good),
            json!({ "name": good, "category": "material", "stack": 50 }),
        );
    }
    for fighter in 0..FIGHTERS {
        let carried: Vec<_> = (0..3)
            .map(|nth| {
                let good = GOODS[(fighter * 3 + nth) % GOODS.len()];
                json!({ "item": path("item", &file_name(good)), "count": 50 })
            })
            .chain([
                json!({ "item": path("item", "gold"), "count": 5000 }),
                json!({ "item": path("item", "potion"), "count": 50 }),
            ])
            .collect();
        let bar = ["strike", "lunge", "drill"].map(|skill| path("skill", skill));
        game = game.row(
            "test_character",
            &format!("fighter_{fighter}"),
            json!({
                "name": format!("Fighter {fighter}"),
                "class": path("class", "hero"),
                "wears": [path("item", "sword")],
                "bar": bar,
                "bag": carried,
            }),
        );
    }
    game.engine_rows().whole()
}

fn file_name(good: &str) -> String {
    good.to_lowercase().replace(' ', "_")
}
