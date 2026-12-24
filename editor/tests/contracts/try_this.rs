//! *Try this*: whoever is played made ready to try a thing, and where it can't be tried, what its
//! page says instead.

use editor::app::Editor;
use editor::play;
use editor::shown::ShownTry;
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
use serde_json::json;
use testkit::{Game, Map, path};
use ui::egui::{Key, Modifiers};

use crate::appears::{SECOND_LEVEL, valley};
use crate::page::TallPage;
use crate::support;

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
    let away = |times: &[&str]| {
        let spans = times.iter().map(|time| json!({ "time": time }));
        json!({ "type": "absence", "spans": spans.collect::<Vec<_>>() })
    };
    valley()
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0, "start": 5.0,
                "times": [time("Dawn", 4.0), time("Day", 7.0), time("Night", 20.0)],
            });
        })
        .edit("npc", "smith", |smith| {
            let modules = smith["modules"].as_array_mut().expect("modules");
            modules.push(away(&["Dawn", "Night"]));
        })
        .npc("toad", 8.0, json!([]))
        .npc("ghost", 8.0, json!([away(&["Dawn", "Day", "Night"])]))
        .edit_scene(support::AREA, |scene| {
            let ghost = json!({
                "type": "life", "who": [{ "what": path("npc", "ghost") }], "at": { "x": 7.0, "y": 1.0 },
            });
            let toads = json!({
                "type": "life",
                "who": [{
                    "what": path("npc", "toad"),
                    "when": { "type": "at_least", "a": { "type": "rain" }, "b": 0.3 },
                }],
                "per_square_km": 9000.0,
            });
            let scene = scene.as_array_mut().expect("a scene");
            scene.extend([ghost, toads]);
        })
        .npc("bat", 8.0, json!([]))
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
        .row(
            "shop",
            "booth",
            json!({
                "mark": testkit::mark("sign"), "buys_back": 12, "name": "Booth",
                "sells": [{ "item": path("item", "ore"), "price": [] }],
            }),
        )
}

fn try_it(content: &Content, table: &str, name: &str) -> Trying {
    tried(content, &path(table, name), newcomer(content))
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
    let content = game().remove(&path("shop", "booth")).load();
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
    for (table, name, x, hour) in [
        ("npc", "wolf", 5.0, None),
        ("npc", "smith", 3.0, day),
        ("quest", "hunt", 3.0, day),
        ("shop", "furs", 3.0, day),
        ("recipe_book", "furs", 3.0, day),
    ] {
        let trying = try_it(content, table, name);
        assert_eq!(trying.hour, hour, "while who has {name} is there");
        let start = trying.start.expect("a place to stand");
        let away = start.at.distance_to(Pos::new(x, 3.0));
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
        let problems = ready.problems(content, true).into_errors();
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
        ("npc", "toad", Some("It waits for rain ≥ 0.3")),
        ("npc", "ghost", Some("It is away at every time of day")),
        ("shop", "booth", Some("Nobody offers it yet")),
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

    // A shop nobody opens stops the game, which is told before anything else.
    support::delete(&mut editor, vec![path("shop", "booth")]);
    support::settled(&mut editor);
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

/// Nothing starts a game that something stops: what does is named and opened, however playing it
/// was asked for.
#[test]
fn what_stops_the_game_is_named_and_opened_in_place_of_playing_it() {
    type Asks = fn(&mut TallPage, &mut Editor);
    let of = |table: &str, name: &str| EditorPage::for_row(table, &path(table, name));
    let pelt = of("item", "pelt");
    let ways: [(&str, EditorPage, Asks); 6] = [
        ("Play", pelt.clone(), |_, editor| play::start(editor, None)),
        ("F6", pelt.clone(), |page, editor| {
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
        ("F8", pelt.clone(), |page, editor| {
            page.press(editor, Key::F8, Modifiers::NONE)
        }),
        ("Try this", pelt, |page, editor| {
            let ShownTry { rect, .. } = page.thing.tries.clone().expect("a button");
            page.click(editor, rect.center());
        }),
    ];
    for (way, on, asks) in ways {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let told = support::delete(&mut editor, vec![path("npc", "wolf")]);
        assert!(!told.alarming, "{}", told.text);
        let mut page = TallPage::of(&mut editor, on);
        asks(&mut page, &mut editor);

        assert!(editor.play.running.is_none(), "{way}");
        let front = page_in_front(&editor).and_then(|page| page.file());
        assert_eq!(front, Some(path("quest", "hunt")), "{way}");
        let said = editor
            .messages
            .newest()
            .map(|told| told.text.clone())
            .unwrap_or_default();
        assert!(
            said.starts_with("The game doesn't start: ") && said.contains("The Hunt"),
            "{way}: {said}"
        );
    }
}
