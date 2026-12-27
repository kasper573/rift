use editor::app::Editor;
use editor::project::Project;
use editor::rows;
use editor::views::area::scene_tree;
use engine::systems::item::ItemDef;
use serde_json::json;
use testkit::path;
use ui::egui::{Key, Modifiers};

use crate::page::{Page, file_of};
use crate::support;

fn read(editor: &mut Editor, item: &str) -> String {
    let project: &Project = support::settled(editor);
    let item = project.read::<ItemDef>(&path("item", item));
    let item = item.expect("the item reads");
    let flavour = item.flavour.as_ref();
    flavour.expect("its flavour").to_string()
}

#[test]
fn a_thing_named_in_a_text_is_picked_by_its_name_and_followed_wherever_it_goes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .npc("wren", 8.0, json!({ "name": "Wren" }))
        .npc("wrestler", 8.0, json!({ "name": "Wrestler" }))
        .item("bone", json!({ "category": "material", "flavour": "Old." }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "bone");
    let written = |editor: &mut Editor| file_of(editor, &path("item", "bone"))["flavour"].clone();

    let at = page.drawn.at("Old.");
    page.click(&mut editor, at);
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.type_text(&mut editor, "Dear to {wre");
    for offered in ["Wren", "Wrestler"] {
        assert!(
            page.drawn.rect(offered).is_some(),
            "{offered}: {:?}",
            page.drawn
        );
    }
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    page.type_text(&mut editor, ".");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    assert_eq!(written(&mut editor), "Dear to <ref>wren.npc.json</ref>.");
    assert_eq!(read(&mut editor, "bone"), "Dear to Wren.");
    assert!(
        page.drawn.rect("Dear to {Wren}.").is_some(),
        "its box says whom it names: {:?}",
        page.drawn
    );

    rows::rename(&mut editor, &path("npc", "wren"), "Magpie").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(written(&mut editor), "Dear to <ref>magpie.npc.json</ref>.");
    assert_eq!(read(&mut editor, "bone"), "Dear to Magpie.");

    support::delete(&mut editor, vec!["magpie.npc.json".to_owned()]);
    assert_eq!(
        written(&mut editor),
        "Dear to Magpie.",
        "a text still reads whole once what it named is gone"
    );

    let names = "<ref>wrestler.npc.json</ref> wants <ref>coal.item.json</ref>.";
    let flavoured = "<ref>wrestler.npc.json</ref> wants Coal.";
    let both = support::game()
        .npc("wrestler", 8.0, json!({ "name": "Wrestler" }))
        .item("coal", json!({ "category": "material", "name": "Coal" }))
        .item("bone", json!({ "category": "material", "flavour": names }))
        .prop("plank", json!([]))
        .edit_scene(support::AREA, |scene| {
            let titled = json!({ "title": "<ref>coal.item.json</ref> pit" });
            *scene = json!([{
                "type": "thing", "prop": path("prop", "plank"), "use": titled,
                "at": { "x": 6.0, "y": 6.0 },
            }]);
        });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(both, &scratch);
    support::delete(&mut editor, vec![path("item", "coal")]);
    assert_eq!(
        written(&mut editor),
        flavoured,
        "and goes on naming the others"
    );
    let scene = file_of(&mut editor, &format!("{}/scene.json", support::area()));
    assert_eq!(
        scene[0]["use"]["title"], "Coal pit",
        "so does one said over what a thing is made of"
    );
    let told = support::delete(&mut editor, vec![path("body", "wrestler")]);
    let told = told.expect("what the wrestler lacks").text;
    assert!(told.starts_with("Wrestler needs a "), "{told}");
    assert_eq!(
        written(&mut editor),
        flavoured,
        "nor does it matter to a text what a thing it names lacks"
    );
}

#[test]
fn a_name_that_names_another_thing_goes_on_doing_so_in_its_box_and_in_a_copy() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .npc("wren", 8.0, json!({ "name": "Wren" }))
        .item(
            "rod",
            json!({ "category": "material", "name": "<ref>wren.npc.json</ref>'s Rod" }),
        );
    let mut editor = support::open(game, &scratch);
    let name = |editor: &mut Editor, file: &str| file_of(editor, file)["name"].clone();

    let rod = rows::rename(&mut editor, &path("item", "rod"), "{Wren}'s Old Rod").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(rod, "wrens_old_rod.item.json");
    assert_eq!(
        name(&mut editor, &rod),
        "<ref>wren.npc.json</ref>'s Old Rod"
    );

    let copy = rows::duplicate(&mut editor, &rod).expect("copied");
    support::settled(&mut editor);
    assert_eq!(
        name(&mut editor, &copy),
        "<ref>wren.npc.json</ref>'s Old Rod 2"
    );
    assert_eq!(editor.name_of(&copy), "Wren's Old Rod 2");
}

#[test]
fn a_place_renamed_is_named_so_in_every_text() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .edit_scene("start", |scene| {
            *scene = json!([{
                "type": "place", "name": "Stillquay", "shows_name": "dot",
                "outlines": [testkit::box_border([1.0, 1.0, 2.0, 2.0])],
            }]);
        })
        .item(
            "bone",
            json!({ "category": "material", "flavour": "From <ref>start.area/Stillquay</ref>." }),
        );
    let mut editor = support::open(game, &scratch);
    let snapshot = support::shown(&mut editor, &support::area());

    scene_tree::rename(&mut editor, &snapshot, "/0", "Pearlmere");
    support::settled(&mut editor);

    assert_eq!(read(&mut editor, "bone"), "From Pearlmere.");
}
