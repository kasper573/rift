//! *Try this*: whoever is played made ready to try a thing, and where it can't be tried, what its
//! page says instead.

use editor::app::Editor;
use editor::tabs::{EditorPage, page_in_front};
use editor::try_this::{Trying, tried};
use engine::core::content::{Content, ContentFile, default_file};
use engine::core::ground::{GroundSize, PaintMap, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::HourOfDay;
use engine::systems::GameSettings;
use engine::systems::area::{self, AreaDef};
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use engine::systems::player::test_character::{OnBar, TestCharacterDef};
use engine::systems::skill::{Rank, SkillDef};
use engine::systems::status::StatusEffectDef;
use serde_json::{Value, json};
use testkit::{Game, Map, chain, path};
use ui::egui::{self, Key, Modifiers};

use crate::page::TallPage;
use crate::support;
use crate::valley::{SECOND_LEVEL, valley};

/// Where in the cave its moss begins, along its length.
const MOSS_FROM: f64 = 18.0;

/// The valley, whose smith is away at dawn, as its day starts, and whose ghost always is and whose toad
/// comes out for rain, with a
/// cave nobody starts in, bats all over its moss by night, and more that nothing leads to.
fn game() -> Game {
    let size = GroundSize {
        width: 24,
        height: 12,
    };
    let paint = PaintMap::from_fn(size, |column, _| {
        u8::from(f64::from(column / SAMPLES_PER_METER) >= MOSS_FROM)
    });
    let bats = json!({
        "type": "life",
        "who": [{ "what": path("npc", "bat"), "when": { "type": "time_share", "time": "Night" } }],
        "lives_on": [path("terrain", "moss")], "per_square_km": 9000.0,
    });
    let time = |name: &str, from: f64| {
        json!({
            "name": name, "from": from, "eases": 1.0,
            "color": [9, 9, 9], "icon": "icons/hero.png",
        })
    };
    let away = |times: &[&str]| -> Vec<Value> {
        let spans = times.iter().map(|time| json!({ "time": time }));
        spans.collect()
    };
    valley()
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0, "start": 5.0,
                "times": [time("Dawn", 4.0), time("Day", 7.0), time("Night", 20.0)],
            });
        })
        .edit("npc", "smith", |smith| {
            smith["away"] = json!(away(&["Dawn", "Night"]));
        })
        .npc("toad", 8.0, json!({}))
        .npc(
            "ghost",
            8.0,
            json!({ "away": away(&["Dawn", "Day", "Night"]) }),
        )
        .npc(
            "brute",
            8.0,
            json!({ "script": chain(
                json!({ "when_started": {} }),
                json!([{ "set_attitude": { "attitude": "hostile" } }]),
            ) }),
        )
        .edit_scene(support::AREA, |scene| {
            let brute = json!({
                "type": "life", "who": [{ "what": path("npc", "brute") }], "at": { "x": 2.0, "y": 6.0 },
            });
            let ghost = json!({
                "type": "life", "who": [{ "what": path("npc", "ghost") }], "at": { "x": 7.0, "y": 1.0 },
            });
            let toads = json!({
                "type": "life",
                "who": [{
                    "what": path("npc", "toad"),
                    "when": { "type": ">=", "a": { "type": "rain" }, "b": 0.3 },
                }],
                "per_square_km": 9000.0,
            });
            let scene = scene.as_array_mut().expect("a scene");
            scene.extend([brute, ghost, toads]);
        })
        .npc("bat", 8.0, json!({}))
        .terrains()
        .row(
            "terrain",
            "moss",
            json!({ "color": [70, 110, 60, 255], "footstep": path("sound", testkit::STEP) }),
        )
        .area("cave", &Map::open(24, 12), json!([bats]))
        .edit("area", "cave", |cave| {
            cave["terrains"] = json!({
                "0": path("terrain", testkit::TURF), "1": path("terrain", "moss"),
            });
        })
        .tiles("cave", area::PAINT, &paint)
        .row(
            "skill",
            "forgotten",
            json!({ "name": "Forgotten", "icon": "icons/skill.png", "points": [1] }),
        )
        .row(
            "class",
            "mage",
            json!({
                "name": "Mage, Sparkborn",
                "icon": "icons/hero.png",
                "look": { "body": path("body", "hero") },
                "xp": [0],
                "skill_points": [1],
                "tree": [{ "key": "spark", "skill": path("skill", "spark"), "at": [0.0, 0.0] }],
            }),
        )
        .row(
            "skill",
            "spark",
            json!({ "name": "Spark", "icon": "icons/skill.png", "points": [1] }),
        )
        .row(
            "test_character",
            "wren",
            json!({ "name": "Wren", "class": path("class", "hero") }),
        )
}

fn try_it(content: &Content, table: &str, name: &str) -> Trying {
    tried(
        content,
        testkit::off(),
        &path(table, name),
        newcomer(content),
    )
    .unwrap_or_else(|refused| panic!("{name}: {refused:?}"))
}

fn newcomer(content: &Content) -> TestCharacterDef {
    let class = content.by_path::<ClassDef>(&path("class", "hero"));
    let class = class.expect("the class");
    TestCharacterDef::beginning(content, class)
}

/// Whoever is played holds what is tried, by its kind, and the server takes them as they are.
#[test]
fn whoever_tries_a_thing_is_made_ready_for_it() {
    let content = game().load();
    let content = &content;
    let item = |name: &str| {
        content
            .by_path::<ItemDef>(&path("item", name))
            .expect("an item")
    };
    let skill = |name: &str| {
        content
            .by_path::<SkillDef>(&path("skill", name))
            .expect("a skill")
    };
    let learned = |trying: &Trying, name: &str| trying.character.skills.get(&skill(name)).copied();

    let worn = try_it(content, "item", "blade");
    assert!(
        worn.character.worn(content).contains(&item("blade")),
        "worn"
    );
    let carried = try_it(content, "item", "pelt").character;
    assert_eq!(
        carried.bag.first().map(|stack| stack.item),
        Some(item("pelt")),
        "in the bag"
    );
    let from_the_bag = try_it(content, "item", "pelt").start;
    assert_eq!(from_the_bag, None, "it asks for nobody to fight");

    let taught = try_it(content, "skill", "brace");
    assert_eq!(learned(&taught, "brace"), Some(Rank::first()));
    assert_eq!(
        learned(&taught, "guard"),
        Some(Rank::first()),
        "what comes before it"
    );
    assert_eq!(
        taught.character.xp, SECOND_LEVEL,
        "at the first level that grants as much"
    );
    let granted = try_it(content, "skill", "scorch").character;
    assert!(
        granted.worn(content).contains(&item("blade")),
        "what teaches it is worn"
    );
    assert_eq!(granted.bar.first(), Some(&OnBar::Skill(skill("scorch"))));
    let others = try_it(content, "skill", "spark");
    let mage = content.by_path::<ClassDef>(&path("class", "mage"));
    assert_eq!(others.character.class, mage, "the class that has it");
    assert_eq!(learned(&others, "spark"), Some(Rank::first()));

    let burning = try_it(content, "status_effect", "burning").character;
    let burns = content.by_path::<StatusEffectDef>(&path("status_effect", "burning"));
    assert_eq!(burning.statuses.first().map(|held| held.status), burns);

    let begins = try_it(content, "class", "mage");
    assert_eq!(
        (begins.character.class, begins.start),
        (mage, None),
        "as a player of it begins"
    );
    assert_eq!(
        begins.character.name, "Mage Sparkborn",
        "a class may have a name no character may"
    );

    let ground = |area: &str| {
        content
            .by_path::<AreaDef>(&path("area", area))
            .expect("an area")
    };
    let home = ground(support::AREA);
    let day = Some(HourOfDay(7.5));
    let brute = (2.0, 6.0);
    for (table, name, (x, y), hour) in [
        ("npc", "wolf", (5.0, 3.0), None),
        ("npc", "smith", (3.0, 3.0), day),
        ("quest", "hunt", (3.0, 3.0), day),
        ("shop", "furs", (3.0, 3.0), day),
        ("recipe_book", "furs", (3.0, 3.0), day),
        ("skill", "brace", brute, None),
        ("status_effect", "burning", brute, None),
        ("item", "blade", brute, None),
        ("item", "scroll", brute, None),
    ] {
        let trying = try_it(content, table, name);
        assert_eq!(trying.hour, hour, "while who has {name} is there");
        let start = trying.start.expect("a place to stand");
        let away = start.at.distance_to(Pos::new(x, y));
        assert_eq!(start.area, home, "{name}");
        assert!(away > 0.5 && away < 4.0, "{away} m from who has {name}");
    }
    let started = content.built::<GameSettings>().start;
    assert_eq!(try_it(content, "area", support::AREA).start, Some(started));
    let cave = try_it(content, "area", "cave")
        .start
        .expect("a place to stand");
    assert_eq!(cave.area, ground("cave"));
    let roams = try_it(content, "npc", "bat");
    assert_eq!(roams.hour, Some(HourOfDay(20.5)), "while bats are out");
    let roams = roams.start.expect("a place to stand");
    assert_eq!(roams.area, ground("cave"));
    assert!(
        roams.at.x > MOSS_FROM - 3.0,
        "on the ground it lives on: {:?}",
        roams.at
    );

    for (table, name) in [
        ("item", "blade"),
        ("item", "pelt"),
        ("skill", "brace"),
        ("skill", "scorch"),
        ("skill", "spark"),
        ("status_effect", "burning"),
        ("class", "mage"),
        ("quest", "hunt"),
    ] {
        let ready = try_it(content, table, name).character;
        let problems = ready.problems(content, Some(testkit::off())).into_errors();
        assert!(problems.is_empty(), "{name}: {problems:?}");
    }
}

/// The page of a kind that can be tried has the button, which says why where it can't be, and
/// shows its key only where that works.
#[test]
fn a_page_offers_to_try_its_thing_or_says_why_it_cannot_be() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let cap = "F6";
    for (table, name, refused) in [
        ("item", "pelt", None),
        ("skill", "brace", None),
        ("status_effect", "burning", None),
        ("class", "hero", None),
        ("npc", "wolf", None),
        ("quest", "hunt", None),
        ("shop", "furs", None),
        ("recipe_book", "furs", None),
        ("npc", "dire_wolf", Some("It stands nowhere yet")),
        ("npc", "toad", Some("It waits for rain >= 0.3")),
        ("npc", "ghost", Some("It is away at every time of day")),
        ("skill", "forgotten", Some("Nothing teaches it yet")),
    ] {
        let page = TallPage::of(&mut editor, EditorPage::for_row(table, &path(table, name)));
        let tries = page
            .thing
            .tries
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: {:?}", page.drawn));
        assert_eq!(tries.refused.as_deref(), refused, "{name}");
        assert_eq!(
            page.drawn.any(|text| text == cap),
            refused.is_none(),
            "{name}"
        );
        if let Some(said) = refused {
            assert!(page.drawn.any(|text| text == said), "{:?}", page.drawn);
        }
    }
    for (table, key) in [
        ("prop", path("prop", "vein")),
        ("test_character", path("test_character", "wren")),
        ("item", default_file(ItemDef::TABLE)),
    ] {
        let page = TallPage::of(&mut editor, EditorPage::for_row(table, &key));
        assert!(page.thing.tries.is_none(), "{key}");
        assert!(!page.drawn.any(|text| text == cap), "{key}");
    }

    let mut page = TallPage::of(
        &mut editor,
        EditorPage::for_row("npc", &path("npc", "dire_wolf")),
    );
    page.press(&mut editor, Key::F6, Modifiers::NONE);
    assert!(editor.play.running.is_none());
    let said = editor.messages.newest().map(|told| told.text.clone());
    assert_eq!(
        said.as_deref(),
        Some("Dire Wolf can't be tried: It stands nowhere yet")
    );
}

/// Nothing plays a game that has problems, however it is asked for, and all that would says the
/// same of why.
#[test]
fn nothing_plays_the_game_while_it_has_problems_and_all_that_would_says_why_alike() {
    const WHY: &str = "All problems must be fixed before the game can be played";
    type Asks = fn(&mut TallPage, &mut Editor);
    let of = |table: &str, name: &str| EditorPage::for_row(table, &path(table, name));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let pelt = of("item", "pelt");
    let plays = [
        ("Play", pelt.clone()),
        ("Try this", pelt.clone()),
        ("Play as Wren", of("test_character", "wren")),
    ];
    let said_over = |editor: &mut Editor, (button, on): &(&str, EditorPage)| {
        let mut page = TallPage::of(editor, on.clone());
        let at = page.drawn.at(button);
        page.run(editor, vec![egui::Event::PointerMoved(at)]);
        for _ in 0..60 {
            page.run(editor, Vec::new());
        }
        let said = page.drawn.any(|text| text == WHY);
        (page, at, said)
    };
    for play in &plays {
        assert!(!said_over(&mut editor, play).2, "{}", play.0);
    }

    let told = support::delete(&mut editor, vec![path("npc", "wolf")]);
    assert!(
        told.expect("what it left")
            .text
            .starts_with("The Hunt needs")
    );
    editor.close_message();
    for play in &plays {
        let (mut page, at, said) = said_over(&mut editor, play);
        assert!(said, "{}: {:?}", play.0, page.drawn);
        page.click(&mut editor, at);
        assert!(editor.play.running.is_none(), "{}", play.0);
        assert_eq!(support::told(&editor), "", "{}", play.0);
    }

    let ways: [(&str, EditorPage, Asks); 4] = [
        ("F5", pelt.clone(), |page, editor| {
            page.press(editor, Key::F5, Modifiers::NONE)
        }),
        ("F6", pelt, |page, editor| {
            page.press(editor, Key::F6, Modifiers::NONE)
        }),
        (
            "F6 with nothing to try",
            of("prop", "vein"),
            |page, editor| page.press(editor, Key::F6, Modifiers::NONE),
        ),
        (
            "F6 on what can't be tried",
            of("npc", "dire_wolf"),
            |page, editor| page.press(editor, Key::F6, Modifiers::NONE),
        ),
    ];
    for (way, on, asks) in ways {
        let mut page = TallPage::of(&mut editor, on.clone());
        asks(&mut page, &mut editor);

        assert!(editor.play.running.is_none(), "{way}");
        assert_eq!(page_in_front(&editor), Some(on), "{way}: the page stays");
        assert_eq!(support::told(&editor), WHY, "{way}");
        editor.close_message();
    }
}
