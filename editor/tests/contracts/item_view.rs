use editor::app::Editor;
use editor::rows;
use editor::views::item;
use engine::core::units::Meters;
use engine::systems::actor::skeleton::LocalOffset;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{CARD_SIZE, ICON_SIZE, ItemDef, Wear};
use serde_json::json;
use testkit::{GEAR, path};
use ui::egui;

use crate::page::Page;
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
    editor.views.item.view_mut(&key).page = editor::views::preview_face::PreviewFace::Model;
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

/// What lasts while an item is had is headed by how that is, which its category says.
#[test]
fn what_lasts_with_an_item_is_headed_by_whether_it_is_worn_or_carried() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .equipment("blade", json!({}))
        .item("key", json!({ "category": "material" }));
    let mut editor = support::open(game, &scratch);
    rows::new_file(&mut editor, "item", "Fresh").expect("made");
    for (item, heading) in [
        ("blade", "While equipped"),
        ("key", "While carried"),
        ("fresh", "While equipped or carried"),
    ] {
        let mut page = Page::of(&mut editor, "item", item);
        if page.drawn.rect(heading).is_none() {
            page.add(&mut editor, heading);
        }
        assert!(
            page.drawn.rect(heading).is_some(),
            "{item}: {:?}",
            page.drawn
        );
    }
}

/// A boost says what it makes of the number of whoever the game is played as, in points or in
/// percent of it.
#[test]
fn a_boost_says_what_it_makes_of_yours_in_points_or_percent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let boosts = json!([{ "boost": { "stat": "damage", "by": 4 } }]);
    let game = support::game().equipment("blade", json!({ "while_active": boosts }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "blade");
    let boost = |page: &Page| {
        let mut rows = page.thing.lists.iter().flat_map(|list| &list.rows);
        let boost = rows.find(|row| row.pointer == "/while_active/0");
        boost.expect("the boost").clone()
    };
    let row = boost(&page).rect.center();
    page.click(&mut editor, row);

    let by = "/while_active/0/boost/by";
    let row = |page: &Page| {
        let mut drawn = page.drawn.0.iter();
        let on_one = drawn.find_map(|(text, _)| text.strip_prefix("on a character: "));
        let on_one =
            on_one.unwrap_or_else(|| panic!("what it makes of a character: {:?}", page.drawn));
        let (before, after) = on_one.split_once(" → ").expect("before and after");
        let number = |text: &str| text.parse::<f32>().expect("a number");
        (boost(page).said, number(before), number(after))
    };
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

    page.type_in(&mut editor, by, "2 * damage(user)");
    let typed = |page: &Page| page.formulas.first().map(|line| line.text.clone());
    let stated = page.file(&mut editor)["while_active"][0]["boost"]["by"].clone();
    assert!(stated.is_object(), "it is worked out: {stated}");
    assert_eq!(
        typed(&page).as_deref(),
        Some("2 * damage(user)"),
        "{stated}"
    );
    page.click_on(&mut editor, "percent");
    let points = page.drawn.choice("points");
    page.click(&mut editor, points);
    let boost = page.file(&mut editor)["while_active"][0]["boost"].clone();
    assert!(boost.get("share").is_none(), "{boost}");
    assert_ne!(boost["by"], stated, "a share is a hundredth of it");
    assert_eq!(typed(&page).as_deref(), Some("2 * damage(user)"), "{boost}");
}

/// What lasts while a thing is had is a list of its own: a row added to it stands open, a boost
/// until it is made one of another kind.
#[test]
fn a_row_added_to_what_lasts_stands_open_and_becomes_the_kind_picked_in_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let boosts = json!([{ "boost": { "stat": "damage", "by": 4 } }]);
    let game = support::game().equipment("blade", json!({ "while_active": boosts }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "blade");

    page.add_to(&mut editor, "/while_active");
    page.click_on(&mut editor, "Boost a stat");
    let resist = page.drawn.choice("Resist damage");
    page.click(&mut editor, resist);
    page.type_in(&mut editor, "/while_active/1/resist/by", "25");

    let rows = page.file(&mut editor)["while_active"].clone();
    assert_eq!(rows[0], boosts[0], "{rows}");
    assert_eq!(rows[1]["resist"]["by"], json!(0.25), "{rows}");
}
