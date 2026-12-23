use editor::app::Editor;
use editor::views::item;
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::skeleton::{LocalOffset, LocalTurn};
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{
    CARD_SIZE, Grip, ICON_SIZE, ItemDef, KeptOff, PropAxis, PropHold, Wear,
};
use serde_json::json;
use testkit::{GEAR, path};
use ui::egui;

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
        vec![("icon", ICON_SIZE, true), ("card", CARD_SIZE, true)]
    );

    let checks = item::pictures(&mut editor, &path("item", FLASK));
    let icon = checks
        .iter()
        .find(|check| check.field == "icon")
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
    let key = path("item", "blade");
    let grip = Grip {
        offset: LocalOffset([Meters(0.0), Meters(-0.25), Meters(0.0)]),
        turn: LocalTurn([Degrees(0.0), Degrees(180.0), Degrees(0.0)]),
        symmetry: PropAxis::X,
        hold: Some(PropHold::Strapped(KeptOff::default())),
    };

    assert!(item::wield::set_wield(
        &mut editor,
        &key,
        &path("stances", dagger),
        grip
    ));
    support::settled(&mut editor);
    let row = editor
        .read::<ItemDef>(&key)
        .expect("the item is in the project")
        .expect("the item reads");
    let reader = editor.reader().expect("a project");
    let category = editor
        .read::<EquipmentCategoryDef>(GEAR)
        .expect("the category is in the project")
        .expect("the category reads");
    let (held, kept) = row
        .wear_as(&category)
        .and_then(Wear::grasp)
        .expect("the item is held");
    assert_eq!(reader.path_of(held), Some(path("stances", dagger).as_str()));
    assert_eq!(*kept, grip);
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
    editor.views.item.view_mut(&key).page = item::ItemPage::Wield;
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
