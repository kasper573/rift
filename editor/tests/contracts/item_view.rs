use editor::views::{item, stance};
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::skeleton::{LocalOffset, LocalTurn};
use engine::systems::actor::stance::StanceDef;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{CARD_SIZE, Grip, ICON_SIZE, ItemDef, PropAxis, PropHold, Wear};
use serde_json::json;
use testkit::{GEAR, path};

use crate::support;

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
fn a_held_items_stance_and_grip_land_in_its_file_and_its_pairs_in_the_stances() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (sword, dagger, dual) = ("sword", "dagger", "dual");
    let game = support::game()
        .stance(sword, 1, "main")
        .stance(dagger, 1, "either")
        .stance(dual, 2, "main")
        .equipment("blade", json!({ "stance": path("stance", sword) }));
    let mut editor = support::open(game, &scratch);
    let key = path("item", "blade");
    let grip = Grip {
        offset: LocalOffset([Meters(0.0), Meters(-0.25), Meters(0.0)]),
        turn: LocalTurn([Degrees(0.0), Degrees(180.0), Degrees(0.0)]),
        symmetry: PropAxis::X,
        hold: PropHold::Strapped,
        steady: None,
    };

    assert!(item::wield::set_wield(
        &mut editor,
        &key,
        &path("stance", dagger),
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
    assert_eq!(reader.path_of(held), Some(path("stance", dagger).as_str()));
    assert_eq!(*kept, grip);

    assert!(stance::add_pair(
        &mut editor,
        &path("stance", dagger),
        &path("stance", dagger),
        &path("stance", dual),
    ));
    support::settled(&mut editor);
    let paired = editor
        .read::<StanceDef>(&path("stance", dagger))
        .expect("the stance is in the project")
        .expect("the stance reads");
    let reader = editor.reader().expect("a project");
    assert_eq!(
        paired
            .paired
            .iter()
            .map(|pairing| (
                reader.path_of(pairing.with),
                reader.path_of(pairing.becomes)
            ))
            .collect::<Vec<_>>(),
        vec![(
            Some(path("stance", dagger).as_str()),
            Some(path("stance", dual).as_str())
        )]
    );
}
