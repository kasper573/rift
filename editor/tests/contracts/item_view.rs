use editor::app::Editor;
use editor::rows;
use editor::views::item;
use engine::core::units::Meters;
use engine::systems::actor::skeleton::LocalOffset;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{CARD_SIZE, ICON_SIZE, ItemDef, Wear};
use serde_json::json;
use testkit::{GEAR, path};
use ui::egui::{self, Key, Modifiers};

use crate::page::Page;
use crate::script_actions::add_step;
use crate::support::{self, Frames, click};

const POTION: &str = "potion";
const FLASK: &str = "flask";

#[test]
fn an_items_pictures_are_checked_against_the_sizes_the_game_draws() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .item(POTION, json!({ "category": "material" }))
        .item(FLASK, json!({ "category": "material" }))
        .asset(&format!("icons/{FLASK}.png"), testkit::png(48, 48));
    let mut editor = support::open_as_is(game, &scratch);
    let checks = item::pictures(&mut editor, &path("item", POTION));
    assert_eq!(
        checks
            .iter()
            .map(|check| (check.field, check.wanted, check.fits()))
            .collect::<Vec<_>>(),
        vec![("picture", ICON_SIZE, true), ("art", CARD_SIZE, true)]
    );

    let checks = item::pictures(&mut editor, &path("item", FLASK));
    let icon = checks
        .iter()
        .find(|check| check.field == "picture")
        .expect("the icon is checked");
    assert_eq!(icon.size, Some((48, 48)));
    assert!(!icon.fits(), "a 48 px icon is not the 32 px the game draws");
}

#[test]
fn a_held_items_stance_and_grip_land_in_its_file() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (sword, dagger) = ("sword", "dagger");
    let game = support::game()
        .stance(sword, "main_hand")
        .stance(dagger, "either_hand")
        .equipment("blade", json!({ "stance": path("stances", sword) }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "blade");

    page.add(&mut editor, "Stance");
    page.click_on(&mut editor, "sword");
    page.pick(&mut editor, dagger);
    page.add(&mut editor, "Grip");

    let file = page.file(&mut editor);
    assert_eq!(file["stance"], path("stances", dagger));
    assert!(file.get("grip").is_some(), "{file}");
}

#[test]
fn a_thing_nothing_says_the_grip_of_is_offered_that_of_one_like_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let held = json!({ "offset": [0.0, -0.25, 0.0] });
    let game = support::game()
        .stance("sword", "main_hand")
        .equipment("sabre", json!({ "stance": "sword", "grip": held }))
        .equipment("blade", json!({ "stance": "sword" }));
    let mut editor = support::open(game, &scratch);
    let key = path("item", "blade");
    let grip = |editor: &mut Editor| {
        support::settled(editor);
        let row = editor.read::<ItemDef>(&key).expect("a project");
        let row = row.expect("the item reads");
        let category = editor
            .read::<EquipmentCategoryDef>(GEAR)
            .expect("a project");
        let category = category.expect("the category reads");
        let (_, grip) = row.wear_as(&category).and_then(Wear::grasp).expect("held");
        *grip
    };
    assert!(grip(&mut editor).is_identity());
    let mut frames = Frames::new(egui::vec2(1800.0, 1400.0));
    item::ensure_view(&mut editor, &key);
    editor.views.item.view_mut(&key).page = item::ItemPage::Model;
    let mut draw = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| item::show(editor, ui, &key))
    };
    draw(&mut editor, Vec::new());
    let offered = draw(&mut editor, Vec::new()).at("Take a proposed grip");
    for events in click(offered) {
        draw(&mut editor, events);
    }
    assert_eq!(
        grip(&mut editor).offset,
        LocalOffset([Meters(0.0), Meters(-0.25), Meters(0.0)])
    );
}

/// The rows an item has while it is had are headed by how that is, which its category says, and
/// what is worn is never used: using it puts it on.
#[test]
fn an_items_rows_are_headed_by_whether_it_is_worn_or_carried() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .equipment("blade", json!({}))
        .item("key", json!({ "category": "material" }));
    let mut editor = support::open(game, &scratch);
    rows::new_file(&mut editor, "item", "Fresh", None).expect("made");
    for (item, heading, about, barred) in [
        (
            "blade",
            "While equipped",
            "Counts only while it is worn or held.",
            true,
        ),
        ("key", "While carried", "Counts while it is carried.", false),
        (
            "fresh",
            "While equipped or carried",
            "Pick a category: it decides which.",
            false,
        ),
    ] {
        let mut page = Page::of(&mut editor, "item", item);
        page.add(&mut editor, heading);
        for said in [heading, about] {
            assert!(page.drawn.rect(said).is_some(), "{item}: {:?}", page.drawn);
        }
        page.click_on(&mut editor, "When…");
        let puts_on = page.drawn.any(|text| text.contains("Using it puts it on"));
        assert_eq!(puts_on, barred, "{item}: {:?}", page.drawn);
    }
}

/// A heading that was given no step is gone once its page is left, and one with a step stays.
#[test]
fn a_heading_left_empty_is_gone_when_its_page_is_come_back_to() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .item("key", json!({ "category": "material" }))
        .item("rope", json!({ "category": "material" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "key");
    page.add(&mut editor, "While carried");
    for heading in ["used", "hit"] {
        page.click_on(&mut editor, "When…");
        page.type_text(&mut editor, &format!("when {heading}"));
        page.press(&mut editor, Key::Enter, Modifiers::NONE);
    }
    add_step(&mut page, &mut editor, "/when_hit/do", "wait");
    let stands = |page: &Page| {
        let headings = ["While carried", "When used", "When hit"];
        headings.map(|heading| page.drawn.rect(heading).is_some())
    };
    assert_eq!(stands(&page), [true, true, true], "{:?}", page.drawn);
    page.turn_to(&mut editor, "rope");
    page.turn_to(&mut editor, "key");
    assert_eq!(stands(&page), [false, false, true], "{:?}", page.drawn);
}

/// What adds a part finds the rows and the steps of what a thing does too, each with the heading
/// it lands under, and a boost says what it makes of the number of whoever the game is played as,
/// in points or in percent of it.
#[test]
fn a_boost_is_found_by_its_stat_and_says_what_it_makes_of_yours_in_points_or_percent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().equipment("blade", json!({}));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "blade");
    page.click_on(&mut editor, "Add");
    page.type_text(&mut editor, "damage");
    let place = |text: &str| page.drawn.0.iter().position(|(drawn, _)| drawn == text);
    let boost = place("Boost damage\nGoes under While equipped");
    let step = place("Damage\nGoes under When hitting");
    let part = page.drawn.0.iter();
    let part = part
        .into_iter()
        .position(|(drawn, _)| drawn.starts_with("Damage type"));
    assert!(
        boost.is_some() && boost < step && step < part,
        "{:?}",
        page.drawn
    );
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    let by = "/while_active/0/boost/by";
    page.click(&mut editor, page.field(by).rect.center());
    page.type_text(&mut editor, "4");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let row = |page: &Page| {
        let rows = page.thing.lists.iter().flat_map(|list| &list.rows);
        let boosts = rows.filter(|row| row.pointer == "/while_active/0");
        let mut said = boosts.map(|row| {
            let beside = &row.step.as_ref().expect("a row of what it does").beside;
            let yours = beside
                .strip_prefix("yours: ")
                .expect("what it makes of yours");
            let (before, after) = yours.split_once(" → ").expect("before and after");
            let number = |text: &str| text.parse::<f32>().expect("a number");
            (row.said.clone(), number(before), number(after))
        });
        said.next().expect("the boost")
    };
    support::settled(&mut editor);
    page.settle(&mut editor);
    let (said, before, after) = row(&page);
    assert_eq!((said.as_str(), after - before), ("boost damage by 4", 4.0));

    page.click_on(&mut editor, "points");
    let percent = page.drawn.choice("percent");
    page.click(&mut editor, percent);
    assert_eq!(
        page.field(by).value.as_deref(),
        Some("4"),
        "the number stays"
    );
    page.type_in(&mut editor, by, "50");
    assert_eq!(
        page.file(&mut editor)["while_active"],
        json!([{ "boost": { "stat": "damage", "by": 0.5, "share": true } }])
    );
    let (said, before, after) = row(&page);
    assert_eq!(said, "boost damage by 50 percent");
    assert_eq!(after, before * 1.5);

    page.type_in(&mut editor, by, "2 * damage(me)");
    let typed = |page: &Page| page.formulas.first().map(|line| line.text.clone());
    let stated = page.file(&mut editor)["while_active"][0]["boost"]["by"].clone();
    assert_eq!(typed(&page).as_deref(), Some("2 * damage(me)"), "{stated}");
    page.click_on(&mut editor, "percent");
    let points = page.drawn.choice("points");
    page.click(&mut editor, points);
    let boost = page.file(&mut editor)["while_active"][0]["boost"].clone();
    assert!(boost.get("share").is_none(), "{boost}");
    assert_ne!(boost["by"], stated, "a share is a hundredth of it");
    assert_eq!(typed(&page).as_deref(), Some("2 * damage(me)"), "{boost}");
}
