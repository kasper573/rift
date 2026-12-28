//! The pages of what the rules of a game are made of: items, skills, statuses, classes, shops, recipe
//! books, test characters and the settings.

use editor::app::Editor;
use editor::tabs::EditorPage;
use engine::core::content::SETTINGS_FILE;
use engine::core::math::Pos;
use engine::core::units::{MeterPos, Meters};
use engine::systems::player::test_character::TestCharacterDef;
use serde_json::{Value, json};
use testkit::{Game, Map, chain, path, script, told};
use ui::egui::{self, Key, Modifiers};
use ui::field::FieldState;

use crate::page::{Page, TallPage, file_of};
use crate::support;

fn skill(name: &str) -> Value {
    json!({ "name": name, "icon": "icons/hero.png", "points": [1] })
}

/// What makes a skill one that is used.
fn used() -> Value {
    let heals = json!({ "heal": { "amount": 1, "who": told("target") } });
    chain(json!({ "when_used": {} }), json!([heals]))
}

#[test]
fn a_category_picked_for_an_item_changes_nothing_else_and_leads_to_what_it_brings() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .stance("guard", "main_hand")
        .equipment("blade", json!({ "stance": path("stances", "guard") }))
        .item("ore", json!({ "category": "material", "stack": 20 }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "ore");
    let before = page.file(&mut editor);
    let places = |page: &Page| -> Vec<String> {
        let fields = page.thing.fields.iter().map(|field| field.pointer.clone());
        fields.take(4).collect()
    };
    let stood = places(&page);

    let at = page.field("/category").rect;
    page.click(&mut editor, at.left_center() + egui::vec2(180.0, 0.0));
    page.pick(&mut editor, "gear");

    let mut after = page.file(&mut editor);
    after["category"] = before["category"].clone();
    assert_eq!(after, before);
    assert_eq!(places(&page), stood, "no field moves");
    assert!(
        page.drawn.any(|text| text.starts_with("Held in a hand")),
        "{:?}",
        page.drawn
    );

    page.add(&mut editor, "Stance");
    let own = page.file(&mut editor)["stance"].clone();
    assert_eq!(own, "gear", "its own begins as the one its category has");
    support::settled(&mut editor);
}

#[test]
fn a_skills_numbers_are_a_table_of_its_ranks_and_a_rank_goes_from_all_of_them() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut slash = skill("Slash");
    slash["points"] = json!([1, 1, 2]);
    slash["power"] = json!([10.0, 12.0, 14.0]);
    slash["mana"] = json!([5.0, 5.0, 6.0]);
    let deals = |amount: f64| json!({ "damage": { "type": "none", "amount": amount, "who": told("target") } });
    let (blow, other) = (deals(7.5), deals(3.25));
    slash["script"] = chain(json!({ "when_used": {} }), json!([blow, blow, other]));
    let game = support::game().row("skill", "slash", slash);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "slash");
    let dealt = |page: &Page, rank: usize| {
        let at = format!("/script/nodes/damage/damage/amount/{rank}");
        page.field(&at).value.clone()
    };
    for rank in 0..3 {
        let said = dealt(&page, rank);
        assert_eq!(said.as_deref(), Some("7.5"), "what its blow comes to");
    }
    let nodes = &page.thing.scripts.first().expect("its script").nodes;
    let blows: Vec<_> = nodes.iter().filter(|node| node.word == "damage").collect();
    let lines = |blow: usize| {
        let said = |(drawn, _): &&(String, egui::Rect)| *drawn == blows[blow].said;
        page.drawn.0.iter().filter(said).count()
    };
    let shown = page.thing.fields.iter();
    let shown = shown.filter(|field| field.pointer.ends_with("/amount/0"));
    assert_eq!(shown.count(), 2, "one line for the steps that read alike");
    assert_eq!(
        [lines(0), lines(2)],
        [1, 1],
        "each says which step it is of"
    );

    page.type_over(&mut editor, "12", "13");
    assert_eq!(page.file(&mut editor)["power"], json!([10.0, 13.0, 14.0]));

    page.click_on(&mut editor, "Rank");
    let file = page.file(&mut editor);
    assert_eq!(file["power"], json!([10.0, 13.0, 14.0, 14.0]));
    assert_eq!(file["points"], json!([1, 1, 2, 2]));

    page.type_over(&mut editor, "10", "11");
    assert_eq!(page.file(&mut editor)["power"][0], 11.0);
    editor.undo();
    editor.undo();
    editor.undo();
    assert_eq!(
        page.file(&mut editor)["power"],
        json!([10.0, 12.0, 14.0]),
        "each is one step"
    );
}

#[test]
fn a_skills_target_is_explained_only_while_the_skill_is_passive() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut slash = skill("Slash");
    slash["script"] = used();
    let mut vigor = skill("Vigor");
    vigor["while_active"] = json!([{ "boost": { "stat": "max_health", "by": 5 } }]);
    vigor["target"] = json!("enemy");
    let game = support::game()
        .row("skill", "slash", slash)
        .row("skill", "vigor", vigor);
    let mut editor = support::open(game, &scratch);

    for (name, passive) in [("slash", false), ("vigor", true)] {
        let page = Page::of(&mut editor, "skill", name);
        page.field("/target");
        assert!(page.drawn.rect("Target").is_some(), "{:?}", page.drawn);
        let explained = page.drawn.any(|text| {
            text == "This skill is considered passive so its target property will be ignored. \
                     To make it an active skill, add \"When used\"."
        });
        assert_eq!(explained, passive, "{name}: {:?}", page.drawn);
        assert!(!page.drawn.any(|text| text.starts_with("Whom")), "{name}");
        let used = page.drawn.rect("When used").is_some();
        assert_eq!(used, !passive, "{name}: a passive skill is asked to add it");
    }
}

#[test]
fn a_number_added_to_a_skill_begins_as_one_it_can_hold_and_is_refused_for_one_reason() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut slash = skill("Slash");
    slash["script"] = used();
    slash["target"] = json!("enemy");
    let mut whirl = slash.clone();
    whirl["area"] = json!({ "circle": { "radius": 3.0 } });
    whirl["area_from"] = json!("self");
    let waits = json!([{ "wait": { "seconds": 1 } }]);
    whirl["script"] = chain(json!({ "when_used": {} }), waits);
    let game = support::game()
        .plays("hero", json!({ "wind_up": "attack" }))
        .row("skill", "whirl", whirl)
        .row("skill", "slash", slash);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "slash");

    for (added, number) in [
        ("Duration", "/duration"),
        ("Area", "/area/circle/radius"),
        ("Most targets", "/max_targets"),
        ("Use time", "/use_time/seconds"),
    ] {
        page.settle(&mut editor);
        page.add(&mut editor, added);
        support::settled(&mut editor);
        let file = page.file(&mut editor);
        let held = file.pointer(number).and_then(Value::as_f64);
        assert!(held.is_some_and(|held| held > 0.0), "{added}: {file}");
    }
    let heals = "/script/nodes/heal/reads/target/when_used";
    let falls_on = |page: &Page, editor: &mut Editor| page.file(editor).pointer(heals).cloned();
    let several = falls_on(&page, &mut editor);
    assert_eq!(several, Some(json!("targets")), "what it does falls on all");
    page.settle(&mut editor);
    page.type_in(&mut editor, "/max_targets", "3");
    let reasons = [("3", "-5"), ("-5", "0")].map(|(stood, typed)| {
        page.type_over(&mut editor, stood, typed);
        let refused = page.field("/max_targets").refused.clone();
        refused.unwrap_or_else(|| panic!("{typed} is refused"))
    });
    assert_eq!(reasons, ["must be 1 or more", "must be 1 or more"]);

    page.mark(&mut editor, "/area");
    let file = page.file(&mut editor);
    assert!(file.get("max_targets").is_none(), "{file}");
    assert_eq!(falls_on(&page, &mut editor), Some(json!("target")));

    let asks_how_far = |page: &Page| {
        page.thing
            .fields
            .iter()
            .any(|field| field.pointer == "/range")
    };
    assert!(asks_how_far(&page));
    let page = Page::of(&mut editor, "skill", "whirl");
    assert!(
        !asks_how_far(&page),
        "what starts from the user has no range"
    );
}

/// A class whose tree teaches two skills beside one another.
fn taught() -> Game {
    support::game()
        .row("skill", "guard", skill("Guard"))
        .row("skill", "brace", skill("Brace"))
        .row("skill", "lunge", skill("Lunge"))
        .row(
            "class",
            "hero",
            json!({
                "name": "Hero",
                "icon": "icons/hero.png",
                "look": { "body": path("body", "hero") },
                "xp": [0],
                "skill_points": [1],
                "tree": [
                    { "key": "guard", "skill": path("skill", "guard"), "at": [0, 0] },
                    { "key": "brace", "skill": path("skill", "brace"), "at": [2, 0] },
                ],
            }),
        )
}

#[test]
fn a_skill_of_a_tree_is_dragged_to_a_cell_or_onto_the_one_after_it_and_goes_with_what_needs_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(taught(), &scratch);
    let mut page = Page::of(&mut editor, "class", "hero");
    let node = |page: &Page, name: &str| {
        let tree = page.tree.as_ref().expect("a tree");
        let node = tree.nodes.iter().find(|node| node.name == name);
        let rect = node.and_then(|node| node.rect);
        rect.unwrap_or_else(|| panic!("{name} is in sight in the tree"))
            .center()
    };
    let cell = |page: &Page, across: f32, down: f32| {
        let [first, next] = page.tree.as_ref().expect("a tree").cells;
        first + (next - first) * egui::vec2(across, down)
    };

    for (held, to, at) in [
        (Modifiers::NONE, [3.0, 1.0], json!([3, 1])),
        (Modifiers::ALT, [2.5, 1.0], json!([2.5, 1])),
    ] {
        let (from, to) = (node(&page, "Brace"), cell(&page, to[0], to[1]));
        page.drag(&mut editor, from, to, held);
        let moved = page.file(&mut editor)["tree"][1]["at"].clone();
        let same = |axis: usize| moved[axis].as_f64() == at[axis].as_f64();
        assert!(same(0) && same(1), "{moved} is {at}");
    }

    let (from, onto) = (node(&page, "Guard"), node(&page, "Brace"));
    page.drag(&mut editor, from, onto, Modifiers::NONE);
    let requires = page.file(&mut editor)["tree"][1]["requires"].clone();
    let guarded = json!([{ "skill": { "skill": path("skill", "guard") } }]);
    assert_eq!(requires, guarded);

    let middle = node(&page, "Guard").lerp(node(&page, "Brace"), 0.5);
    page.click(&mut editor, middle);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    let tree = page.file(&mut editor)["tree"].clone();
    assert_eq!(tree[1]["skill"], path("skill", "brace"), "{tree}");
    assert!(tree[1].get("requires").is_none(), "{tree}");
    editor.undo();
    let tree = page.file(&mut editor)["tree"].clone();
    assert_eq!(tree[1]["requires"], guarded, "an arrow is its requirement");

    let guard = node(&page, "Guard");
    page.click(&mut editor, guard);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    let tree = page.file(&mut editor)["tree"].clone();
    assert_eq!(tree.as_array().map(Vec::len), Some(1), "{tree}");
    assert!(tree[0].get("requires").is_none(), "{tree}");
    editor.undo();
    let tree = page.file(&mut editor)["tree"].clone();
    assert_eq!(
        tree.as_array().map(Vec::len),
        Some(2),
        "one undo has both back"
    );

    page.settle(&mut editor);
    let adder = page.drawn.rect("Skill").expect("what adds a skill");
    page.click(&mut editor, adder.center());
    page.pick(&mut editor, "Lunge");
    let tree = page.file(&mut editor)["tree"].clone();
    assert_eq!(tree[2]["skill"], path("skill", "lunge"), "{tree}");

    let brace = node(&page, "Brace");
    page.click(&mut editor, brace);
    page.add_to(&mut editor, "/tree/1/requires");
    page.click(&mut editor, page.drawn.choice("Skill"));
    page.pick(&mut editor, "Lunge");
    let tree = page.file(&mut editor)["tree"].clone();
    let lunged = json!({ "skill": { "skill": path("skill", "lunge") } });
    assert_eq!(tree[1]["requires"][1], lunged, "{tree}");

    let (from, onto) = (node(&page, "Brace"), node(&page, "Lunge"));
    page.drag(&mut editor, from, onto, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor)["tree"],
        tree,
        "none comes after what needs it"
    );
}

/// What a skill requires is a list of rows, each of a kind picked from a menu and followed by what
/// that kind asks: a memory that is a number asks how it compares, one that is a yes or no nothing
/// more. A level is asked once, and a memory is picked from its list.
#[test]
fn what_a_skill_requires_is_a_list_of_kinds_each_with_its_own_fields() {
    let scratch = tempfile::tempdir().expect("scratch");
    let memory =
        |word: &str, name: &str, holds: &str| json!({ "word": word, "name": name, "holds": holds });
    let elder = json!([
        memory("met", "Met", "yes/no"),
        memory("title", "Title", "text")
    ]);
    let inn = json!([memory("favour", "Favour", "integer")]);
    let game = taught()
        .row(
            "memory_list",
            "inn",
            json!({ "name": "An inn", "memories": inn }),
        )
        .row(
            "memory_list",
            "elder",
            json!({ "name": "The elder", "memories": elder }),
        )
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 30]);
            hero["skill_points"] = json!([1, 1]);
        });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "class", "hero");
    let tree = page.tree.as_ref().expect("a tree");
    let brace = tree.nodes[1].rect.expect("in sight").center();
    page.click(&mut editor, brace);
    let list = "/tree/1/requires";
    let requires =
        |page: &Page, editor: &mut Editor| page.file(editor)["tree"][1]["requires"].clone();
    let add = |page: &mut Page, editor: &mut Editor, kind: &str| {
        page.add_to(editor, list);
        page.click(editor, page.drawn.choice(kind));
    };

    add(&mut page, &mut editor, "Level");
    page.type_in(&mut editor, &format!("{list}/0/level/reached"), "2");
    let level = json!({ "level": { "reached": 2 } });
    assert_eq!(requires(&page, &mut editor), json!([level]));
    add(&mut page, &mut editor, "Level");
    assert_eq!(
        requires(&page, &mut editor),
        json!([level]),
        "it is there already"
    );
    let lists = page.thing.lists.iter();
    let rows = lists.filter(|shown| shown.pointer == list);
    let mut rows = rows.flat_map(|shown| &shown.rows);
    assert!(rows.all(|row| row.marks.copy.is_none()), "nor is it copied");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);

    let compares = |page: &Page| {
        let field = format!("{list}/1/memory/number");
        page.thing.fields.iter().any(|shown| shown.pointer == field)
    };
    add(&mut page, &mut editor, "Memory");
    page.pick(&mut editor, "Met");
    let met = json!({ "memory": { "memory": "met" } });
    assert_eq!(requires(&page, &mut editor), json!([level, met]));
    assert!(!compares(&page), "a yes is all there is to ask");

    let picked = page.field(&format!("{list}/1/memory/memory")).rect;
    page.click(&mut editor, picked.center());
    let offered = page.picker.clone().expect("the memories are listed").rows;
    let offered: Vec<_> = (offered.iter())
        .map(|row| (row.group.as_deref(), row.name.as_str()))
        .collect();
    assert_eq!(
        offered,
        [(Some("The elder"), "Met"), (Some("An inn"), "Favour")],
        "by their lists, the one it asks about first, and none that is a text"
    );
    page.pick(&mut editor, "Favour");
    page.type_in(&mut editor, &format!("{list}/1/memory/number"), "5");
    let favour = json!({ "memory": { "memory": "favour", "number": 5.0 } });
    assert_eq!(requires(&page, &mut editor), json!([level, favour]));
}

#[test]
fn what_a_recipe_takes_and_makes_is_typed_as_it_is_said_and_no_two_recipes_are_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let stack = |item: &str, count: u32| json!([{ "item": path("item", item), "count": count }]);
    let game = ["ore", "coal", "ingot"]
        .into_iter()
        .fold(support::game(), |game, item| game.resource(item, 100))
        .plays("hero", json!({ "forge": "attack" }))
        .mark("anvil")
        .row("work", "forge", json!({ "move": "forge" }))
        .row(
            "recipe_book",
            "smithing",
            json!({
                "mark": testkit::mark("anvil"),
                "work": "forge",
                "recipes": [
                    { "makes": stack("ingot", 1), "from": stack("ore", 2), "takes": 2.5 },
                    { "key": "cheap", "makes": stack("ore", 1), "from": stack("coal", 1), "takes": 1.0 },
                ],
            }),
        );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "recipe_book", "smithing");

    let from = "/recipes/0/from";
    let takes = |page: &Page, editor: &mut Editor| page.file(editor)["recipes"][0]["from"].clone();
    page.type_in(&mut editor, &format!("{from}/0/count"), "3");
    page.add_to(&mut editor, from);
    page.pick(&mut editor, "Coal");
    let coal = path("item", "coal");
    assert_eq!(
        takes(&page, &mut editor),
        json!([stack("ore", 3)[0], { "item": coal }]),
        "one of it until its count is typed"
    );
    page.type_text(&mut editor, "2");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        takes(&page, &mut editor),
        json!([stack("ore", 3)[0], stack("coal", 2)[0]])
    );

    let mut lists = page.thing.lists.iter();
    let first = &lists
        .find(|list| list.pointer == from)
        .expect("listed")
        .rows[0];
    let cross = first.marks.remove.expect("a cross").center();
    page.click(&mut editor, cross);
    assert_eq!(takes(&page, &mut editor), stack("coal", 2));

    page.add_to(&mut editor, "/recipes");
    let recipes = page.file(&mut editor)["recipes"].clone();
    let recipes = recipes.as_array().expect("recipes");
    assert_eq!(recipes.len(), 3, "a recipe is there before it is filled in");
}

/// The basic attack of a creature is the first of its skills that can be one. Picking another
/// puts that one first, so there is never a second, and a skill that can't be one can't be picked.
#[test]
fn a_creature_has_one_basic_attack_picked_among_the_skills_that_can_be_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let strikes = |name: &str| {
        json!({
            "name": name, "icon": "icons/hero.png", "points": [1],
            "target": "enemy", "basic_attack": true, "script": used(),
        })
    };
    let [bite, claw, howl] = ["bite", "claw", "howl"].map(|name| path("skill", name));
    let knows = json!([{ "skill": howl }, { "skill": bite }, { "skill": claw }]);
    let game = support::game()
        .row("skill", "bite", strikes("Bite"))
        .row("skill", "claw", strikes("Claw"))
        .row("skill", "howl", skill("Howl"))
        .npc("wolf", 10.0, json!({ "skills": knows }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    let opened = |page: &mut Page, editor: &mut Editor, index: usize| {
        let mut lists = page.thing.lists.iter();
        let list = lists.find(|list| list.pointer == "/skills");
        let row = list.expect("its skills").rows[index].rect;
        page.click(editor, row.left_top() + egui::vec2(60.0, 13.0));
    };
    let is_it = |page: &Page| {
        let mut said = page
            .drawn
            .0
            .iter()
            .filter(|(text, _)| text == "Basic attack");
        let (_, at) = said.next().expect("one row says it");
        assert!(said.next().is_none(), "and no other: {:?}", page.drawn);
        let mut named = page.drawn.0.iter();
        let on_line = |(text, other): &&(String, egui::Rect)| {
            ["Bite", "Claw", "Howl"].contains(&text.as_str())
                && (other.center().y - at.center().y).abs() < 8.0
        };
        named.find(on_line).expect("the skill of the row").0.clone()
    };
    assert_eq!(is_it(&page), "Bite");

    opened(&mut page, &mut editor, 0);
    let refused = page.drawn.rect("Howl can't be used as basic attack.");
    let dot = refused.expect("it says so").left_center() - egui::vec2(16.0, 0.0);
    page.click(&mut editor, dot);
    page.click_on(&mut editor, "Is basic attack");
    let skills = |page: &Page, editor: &mut Editor| page.file(editor)["skills"].clone();
    assert_eq!(skills(&page, &mut editor), knows);
    opened(&mut page, &mut editor, 0);

    opened(&mut page, &mut editor, 2);
    page.click_on(&mut editor, "Is basic attack");
    assert_eq!(
        skills(&page, &mut editor),
        json!([{ "skill": howl }, { "skill": claw }, { "skill": bite }])
    );
    page.settle(&mut editor);
    opened(&mut page, &mut editor, 1);
    assert_eq!(is_it(&page), "Claw");
}

#[test]
fn a_test_characters_level_is_its_experience_said_by_its_class() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 100, 250]);
            hero["skill_points"] = json!([1, 1, 1]);
        })
        .row("test_character", "juno", json!({ "name": "Juno" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "test_character", "juno");
    assert!(!page.has_problems, "a name is all it needs");

    page.type_in(&mut editor, "/xp", "3");
    assert_eq!(page.file(&mut editor)["xp"], 250);

    page.type_over(&mut editor, "250", "120");
    assert_eq!(page.file(&mut editor)["xp"], 120);
    assert_eq!(page.field("/xp").value.as_deref(), Some("2"));
}

#[test]
fn a_test_character_starts_where_the_game_does_until_it_has_a_start_of_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().row("test_character", "juno", json!({ "name": "Juno" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "test_character", "juno");
    let settings = file_of(&mut editor, SETTINGS_FILE);
    assert!(page.file(&mut editor).get("start").is_none());

    page.add(&mut editor, "Start");
    let start = page.file(&mut editor)["start"].clone();
    assert_eq!(start, settings["start"]);
}

#[test]
fn a_test_character_set_up_for_a_quest_moment_has_it_and_starts_beside_whom_it_is_with() {
    let (giver, taker) = (Pos::<Meters>::new(2.0, 2.0), Pos::<Meters>::new(6.0, 5.0));
    let person = json!({
        "type": "life",
        "who": [{ "what": path("npc", "taker") }],
        "at": { "x": taker.x, "y": taker.y },
    });
    let stone = json!({
        "type": "thing",
        "at": { "x": taker.x, "y": taker.y },
        "use": { "title": "Stone", "reach": 2.0 },
        "script": chain(json!({ "when_used": {} }), json!([
            { "hand_in": { "quest": path("quest", "letter"), "who": told("user") } },
        ])),
    });
    for (moment, with, stands, takes) in [
        ("just offered", giver, None, &person),
        ("ready to hand in", taker, Some("on it"), &person),
        ("ready to hand in", taker, Some("on it"), &stone),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(letter_between(giver, takes), &scratch);
        let mut page = Page::of(&mut editor, "test_character", "tester");
        page.add(&mut editor, "Quests");

        page.click_on(&mut editor, "Set up for…");
        let picked = page.drawn.choice(moment);
        page.click(&mut editor, picked);

        assert_eq!(
            page.drawn.rect("Read the letter").is_some(),
            stands.is_some(),
            "{moment}: {:?}",
            page.drawn
        );
        let read = editor.read::<TestCharacterDef>(page.key());
        let character = read.expect("a project").expect("the test character reads");
        let start = character.start.expect("a place it starts at");
        let apart = start.at.distance(with);
        let spacing = support::spacing(&editor);
        assert!(
            apart >= spacing && apart <= Meters(spacing.0 * 3.0),
            "{moment}: starts at {:?}, beside {with:?}",
            start.at
        );
    }
}

/// A body can't stand just anywhere of the area a place is changed to.
#[test]
fn a_place_whose_area_is_changed_moves_to_ground_there_in_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let walled = Map::of(&["#####..."; 8]);
    let start = json!({ "area": path("area", support::AREA), "x": 2.0, "y": 2.0 });
    let game = support::game().area("hall", &walled, json!([])).row(
        "test_character",
        "juno",
        json!({ "name": "Juno", "start": start }),
    );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "test_character", "juno");
    let row = page.field("/start").rect;
    let mut texts = page.drawn.0.iter();
    let area = texts.rfind(|(text, at)| text == support::AREA && row.contains(at.center()));
    page.click(&mut editor, area.expect("its area").1.center());
    page.pick(&mut editor, "hall");

    let stands = page.file(&mut editor)["start"].clone();
    assert_eq!(stands["area"], json!(path("area", "hall")));
    let across = stands["x"].as_f64().expect("a number");
    assert!(across >= 5.0, "clear of the wall: {stands}");
    let project = editor.project.as_ref().expect("a project");
    assert_eq!(project.history.steps().len(), 1);
}

#[test]
fn a_quest_leads_to_each_thing_it_runs_through() {
    let scratch = tempfile::tempdir().expect("scratch");
    let of_the_hunt = json!({ "quest": path("quest", "hunt"), "who": told("player") });
    let talks = |then: Value| {
        let nodes =
            json!({ "talk": { "when_talked_to": {}, "to": { "next": "then" } }, "then": then });
        json!({ "script": script(nodes) })
    };
    let quest = |name: &str| {
        json!({
            "name": name, "blurb": "Thin them out.",
            "goals": [{ "task": { "task": "thinned", "label": "Thin them out" } }],
            "hand_over": "Well done.",
        })
    };
    let done = |name: &str| json!({ "type": "quest", "quest": path("quest", name), "is": "done" });
    let game = support::game()
        .quest("hunt", quest("The Hunt"))
        .quest("feast", quest("The Feast"))
        .quest("errand", quest("The Errand"))
        .edit("quest", "feast", |feast| feast["requires"] = done("hunt"))
        .edit("quest", "hunt", |hunt| hunt["requires"] = done("errand"))
        .npc("aldo", 8.0, talks(json!({ "hand_in": of_the_hunt })))
        .npc("wren", 8.0, talks(json!({ "offer_quest": of_the_hunt })))
        .edit("npc", "aldo", |aldo| aldo["name"] = json!("Aldo"))
        .edit("npc", "wren", |wren| wren["name"] = json!("Wren"));
    let mut editor = support::open_as_is(game, &scratch);
    let of = |table: &str, name: &str| EditorPage::Row {
        table: table.to_owned(),
        key: path(table, name),
    };
    let window = egui::vec2(1500.0, 3000.0);
    for (name, does, thing, node) in [
        (
            "Wren",
            "offer a quest: The Hunt to player",
            of("npc", "wren"),
            Some("offer_quest"),
        ),
        (
            "Aldo",
            "hand in a quest: The Hunt for player",
            of("npc", "aldo"),
            Some("hand_in"),
        ),
        (
            "The Feast",
            "asks for this quest",
            of("quest", "feast"),
            None,
        ),
        (
            "The Errand",
            "asked for by this quest",
            of("quest", "errand"),
            None,
        ),
    ] {
        let mut page = TallPage::in_window(&mut editor, of("quest", "hunt"), window);
        let tops = ["The Errand", "Wren", "Aldo", "The Feast"].map(|name| page.drawn.at(name).y);
        assert!(
            tops.is_sorted(),
            "in the order a player meets them: {tops:?}"
        );
        assert!(page.drawn.rect(does).is_some(), "{:?}", page.drawn);
        page.click_on(&mut editor, name);
        assert_eq!(editor.tabs.in_front(), Some(&thing));
        let mut nodes = page.thing.scripts.iter().flat_map(|script| &script.nodes);
        let picked = nodes.find(|node| node.picked);
        assert_eq!(picked.map(|node| node.word.as_str()), node, "{name}");
    }
}

/// A game in which one gives a letter and `taker`, placed in the area, takes it, and a test
/// character.
fn letter_between(giver: Pos<Meters>, taker: &Value) -> Game {
    let resident = json!({
        "type": "life",
        "who": [{ "what": path("npc", "giver") }],
        "at": { "x": giver.x, "y": giver.y },
    });
    let talks = |step: Value| json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([step])) });
    let of_the_letter = json!({ "quest": path("quest", "letter"), "who": told("player") });
    Game::new()
        .area(support::AREA, &Map::open(8, 8), json!([resident, taker]))
        .hero(support::AREA, 1.0, 1.0)
        .npc(
            "giver",
            40.0,
            talks(json!({ "offer_quest": of_the_letter })),
        )
        .npc("taker", 40.0, talks(json!({ "hand_in": of_the_letter })))
        .quest(
            "letter",
            json!({
                "name": "A Letter",
                "category": "Errands",
                "blurb": "A letter",
                "goals": [{ "task": { "task": "read", "label": "Read the letter" } }],
                "hand_over": "I read it.",
            }),
        )
        .row(
            "test_character",
            "tester",
            json!({ "name": "Tester", "class": path("class", "hero") }),
        )
        .engine_rows()
        .whole()
}

#[test]
fn a_test_character_holds_each_memory_as_what_it_remembers() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .memory("bribed", "never")
        .row(
            "memories",
            "visits",
            json!({ "name": "Visits", "holds": "integer" }),
        )
        .row("test_character", "juno", json!({ "name": "Juno" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "test_character", "juno");
    page.add(&mut editor, "Memories");

    for name in ["bribed", "visits"] {
        page.add_to(&mut editor, "/memories");
        page.pick(&mut editor, name);
    }

    let memories = page.file(&mut editor)["memories"].clone();
    assert_eq!(memories, json!({ "bribed": true, "visits": 1 }));
    support::settled(&mut editor);
}

#[test]
fn what_players_do_together_is_switched_off_and_back_as_the_starter_has_it() {
    let trade = |slots: u32| json!({ "reach": 6.0, "slots": slots, "accept_waits": 3.0 });
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().edit_default("settings", |starter| {
        starter["party"] = json!({
            "size": 5,
            "invite_lasts": 60.0,
            "call_lasts": 120.0,
            "absent_for": 300.0,
            "range": 40.0,
            "experience": { "split": "even", "bonus": 0.0 },
        });
        starter["friends"] = json!({ "most": 100, "requests": 20, "request_lasts": 600.0 });
        starter["trade"] = trade(8);
    });
    let game = game.edit_settings(|own| own["trade"] = trade(9));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of_settings(&mut editor);
    let before = page.file(&mut editor);
    for name in ["Party", "Friends"] {
        let key = name.to_lowercase();
        page.click_on(&mut editor, name);
        assert_eq!(page.file(&mut editor)[&key], Value::Null, "{name}");
        assert!(page.file(&mut editor).get(&key).is_some(), "{name} is off");
        page.click_on(&mut editor, name);
        assert_eq!(page.file(&mut editor), before, "{name}");
    }

    page.click_on(&mut editor, "Mail");
    assert_eq!(page.file(&mut editor), before, "trade needs the mail");
    assert!(
        page.drawn.any(|text| text.starts_with("On while Trade is")),
        "{:?}",
        page.drawn
    );
    let own = ["/trade/reach", "/trade/slots"].map(|at| page.field(at).stands.is_own());
    assert_eq!(
        own,
        [false, true],
        "only what differs from the starter's is the game's own"
    );
}

#[test]
fn a_time_added_to_the_day_stands_in_the_order_of_the_hours() {
    let scratch = tempfile::tempdir().expect("scratch");
    let time = |name: &str, from: f64| json!({ "name": name, "from": from, "color": [9, 9, 9], "icon": "icons/hero.png" });
    let game = support::game().edit_settings(|settings| {
        settings["daylight"] = json!({ "day_length": 1200.0, "start": 10.0, "times": [time("Day", 6.0), time("Night", 20.0)] });
    });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of_settings(&mut editor);

    page.click_on(&mut editor, "Time");
    let names = |page: &Page, editor: &mut Editor| -> Vec<(String, f64)> {
        let times = page.file(editor)["daylight"]["times"].clone();
        let times = times.as_array().expect("times").iter();
        times
            .map(|time| {
                let name = time["name"].as_str().expect("a name").to_owned();
                (name, time["from"].as_f64().expect("an hour"))
            })
            .collect()
    };
    let day = |name: &str, from: f64| (name.to_owned(), from);
    assert_eq!(
        names(&page, &mut editor),
        [day("Day", 6.0), day("Time 1", 13.0), day("Night", 20.0)]
    );

    page.type_over(&mut editor, "13", "4");
    assert_eq!(
        names(&page, &mut editor),
        [day("Time 1", 4.0), day("Day", 6.0), day("Night", 20.0)]
    );
}

#[test]
fn a_role_added_to_the_settings_is_named_by_its_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut page = Page::of_settings(&mut editor);

    page.click_on(&mut editor, "Role");

    let role = page.file(&mut editor)["roles"][0].clone();
    assert!(
        role["word"].as_str().is_some_and(|word| !word.is_empty()),
        "{role}"
    );
    assert!(matches!(
        page.field("/roles").stands.state(),
        FieldState::Set { .. } | FieldState::Changed { .. }
    ));
}

/// A command is for everyone again once its last role is taken off, by its row or with the whole
/// list. One based on a command for a role never is, and says so once.
#[test]
fn a_commands_last_role_taken_off_opens_it_to_everyone_where_the_game_lets_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let keeper =
        json!({ "word": "keeper", "name": "Keeper", "claim": "/roles", "value": "keeper" });
    let lists = json!({ "list_commands": { "who": { "type": "sender" } } });
    let lists = chain(json!({ "when_sent": {} }), json!([lists]));
    let game = support::game()
        .edit_settings(|settings| settings["roles"] = json!([keeper]))
        .row(
            "command",
            "ban",
            json!({ "roles": ["keeper"], "script": lists }),
        )
        .row(
            "command",
            "kick",
            json!({ "based_on": path("command", "ban") }),
        );
    let mut editor = support::open(game, &scratch);
    let take_last_off = |page: &mut Page, editor: &mut Editor| {
        let mut lists = page.thing.lists.iter();
        let roles = lists.find(|list| list.pointer == "/roles").expect("roles");
        let [role] = roles.rows.as_slice() else {
            panic!("one role: {:?}", page.drawn);
        };
        let remove = role.marks.remove.expect("what takes it off");
        page.click(editor, remove.center());
    };

    let mut page = Page::of(&mut editor, "command", "ban");
    let before = page.file(&mut editor);
    for whole_list in [false, true] {
        if whole_list {
            page.mark(&mut editor, "/roles");
        } else {
            take_last_off(&mut page, &mut editor);
        }
        assert_eq!(page.file(&mut editor).get("roles"), None);
        assert_eq!(page.field("/roles").value.as_deref(), Some("everyone"));
        support::settled(&mut editor);
        editor.undo();
        page.settle(&mut editor);
        assert_eq!(page.file(&mut editor), before, "one step");
    }

    let mut page = Page::of(&mut editor, "command", "kick");
    let before = page.file(&mut editor);
    assert!(
        page.field("/roles").mark.is_none(),
        "no way to be rid of it"
    );
    take_last_off(&mut page, &mut editor);
    support::files(&mut editor);
    editor.tell_of_load();
    page.settle(&mut editor);
    assert_eq!(page.file(&mut editor), before, "taken back");
    let drawn = page.drawn.0.iter();
    let said = drawn.filter(|(text, _)| text.contains("no role: an empty list"));
    assert_eq!(said.count(), 1, "why, once: {:?}", page.drawn);
}

/// Whom a ware is sold to is typed on a line in its row, beside what it costs.
#[test]
fn who_may_buy_a_ware_is_typed_in_its_row_as_a_formula() {
    let scratch = tempfile::tempdir().expect("scratch");
    let ware = |only_for: Value| {
        let price = json!([{ "item": path("item", "coin") }]);
        json!({ "item": path("item", "ore"), "price": price, "requires": only_for })
    };
    let twice = json!({ "type": ">=", "a": { "type": "level" }, "b": 2 });
    let sells = json!({ "name": "Stall", "sells": [ware(twice)] });
    let game = support::game()
        .resource("coin", 100)
        .resource("ore", 100)
        .row("shop", "stall", sells);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "shop", "stall");
    let line = |page: &Page| {
        let mut lines = page.formulas.iter();
        let shown = lines.find(|line| line.pointer == "/sells/0/requires");
        shown
            .unwrap_or_else(|| panic!("a line: {:?}", page.drawn))
            .clone()
    };
    let before = line(&page);
    assert!(before.wrong.is_none(), "{:?}", before.wrong);

    page.type_at(&mut editor, before.rect.center(), "level >= 3");

    assert_eq!(line(&page).text, "level >= 3");
    let written = page.file(&mut editor)["sells"][0]["requires"].clone();
    assert!(written.is_object(), "{written}");
    let at = line(&page).rect.center();
    page.click(&mut editor, at);
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.press(&mut editor, Key::Backspace, Modifiers::NONE);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let written = page.file(&mut editor)["sells"][0].clone();
    assert!(written.get("requires").is_none(), "anyone again: {written}");
}
