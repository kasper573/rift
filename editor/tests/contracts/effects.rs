//! What effects are drawn with: their layers and what each can be given, and the code of shaders.

use editor::app::Editor;
use editor::tabs::EditorPage;
use engine::core::content::fields_file;
use engine::core::units::Seconds;
use engine::core::vfx::Stage;
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers, PointerButton};

use crate::page::{Page, TallPage};
use crate::support::{self, key};

/// An effect of one ring, which nothing plays.
fn arc() -> Game {
    let layer = json!({
        "type": "shader",
        "shader": path("shader", "blade"),
        "on": { "type": "ring", "inner": 0.5, "outer": 1.0 },
        "blend": "add",
    });
    support::game().shader_on("blade", Stage::EFFECT).row(
        "effect",
        "arc",
        json!({ "lasts": 1.0, "layers": [layer] }),
    )
}

fn layer(page: &Page, editor: &mut Editor, pointer: &str) -> Option<Value> {
    let laid = page.file(editor);
    laid.pointer(&format!("/layers/0{pointer}")).cloned()
}

#[test]
fn whatever_a_layer_is_given_by_name_it_then_has_and_shows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(arc(), &scratch);
    let mut page = Page::of(&mut editor, "effect", "arc");
    page.click_on(&mut editor, "Blade");
    for (name, pointer) in [
        ("Fit", "/fit"),
        ("Faces the viewer", "/faces_viewer"),
        ("Turn", "/motion/spin"),
        ("Turned by", "/place/turn"),
        ("Roll", "/place/roll"),
        ("Stays where it was laid", "/place/stays"),
    ] {
        assert_eq!(layer(&page, &mut editor, pointer), None);
        // The first of the word is how the layer is laid over what is behind it.
        let add = page.drawn.nth("Add", 1);
        page.click(&mut editor, add);
        page.type_text(&mut editor, name);
        page.press(&mut editor, Key::Enter, Modifiers::NONE);
        assert!(layer(&page, &mut editor, pointer).is_some(), "{name}");
        page.field(&format!("/layers/0{pointer}"));
        support::content(&mut editor);
    }
}

#[test]
fn a_value_is_one_until_it_is_let_change_and_one_again_when_a_key_is_left() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(arc(), &scratch);
    let mut page = Page::of(&mut editor, "effect", "arc");
    page.click_on(&mut editor, "Blade");
    let size = "/motion/size";
    let keys = |page: &Page, editor: &mut Editor| {
        let track = layer(page, editor, size).expect("a size");
        track["keys"].as_array().expect("its keys").len()
    };

    let row = page.field(&format!("/layers/0{size}")).rect.center();
    page.click_with(&mut editor, row, PointerButton::Secondary);
    page.click_on(&mut editor, "Change over time");
    assert_eq!(keys(&page, &mut editor), 2);
    page.drawn.nth("The same each way", 1);
    // The last row of the keys, by the moment it stands at.
    let moment = page.drawn.rect("1 s").expect("the last key's moment");
    let cross = ui::glyph::Mark::Cross.text(1.0).text().to_owned();
    let crosses = page.drawn.0.iter().filter(|(text, _)| *text == cross);
    let cross = crosses
        .map(|(_, rect)| rect.center())
        .find(|at| moment.y_range().contains(at.y))
        .unwrap_or_else(|| panic!("what takes the key off at {moment}: {:?}", page.drawn));
    page.click(&mut editor, cross);
    assert_eq!(keys(&page, &mut editor), 1);
    support::content(&mut editor);
}

/// A roll left to whoever plays the effect keeps what it was as what holds otherwise, and its own
/// box asks for nothing.
#[test]
fn a_roll_left_to_whoever_plays_the_effect_asks_for_nothing_more() {
    let scratch = tempfile::tempdir().expect("scratch");
    let rolled = arc().edit("effect", "arc", |arc| {
        arc["layers"][0]["place"] = json!({ "roll": 45.0 });
    });
    let mut editor = support::open(rolled, &scratch);
    let mut page = Page::of(&mut editor, "effect", "arc");
    page.click_on(&mut editor, "Blade");
    let left = page
        .drawn
        .following("plus", "Let whoever plays this choose it");
    page.click(&mut editor, left);

    let params = page.file(&mut editor)["params"].clone();
    assert_eq!(params, json!({ "roll": 45.0 }));
    assert!(page.drawn.rect("set by whoever plays it").is_some());
    let roll = page.drawn.following("Roll", "0");
    let row = page.field("/layers/0/place/roll").rect;
    assert!(row.contains(roll), "the box says what is added to");
}

#[test]
fn what_is_worked_on_of_an_effect_is_what_is_renamed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(arc(), &scratch);
    let mut page = Page::of(&mut editor, "effect", "arc");
    page.click_on(&mut editor, "Blade");
    page.press(&mut editor, Key::F2, Modifiers::NONE);
    page.run(&mut editor, key(Key::A, Modifiers::COMMAND));
    page.type_text(&mut editor, "Cut");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(layer(&page, &mut editor, "/name"), Some(json!("Cut")));

    page.click_on(&mut editor, "Value");
    page.type_text(&mut editor, "tilt");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    page.press(&mut editor, Key::F2, Modifiers::NONE);
    page.type_text(&mut editor, "lean");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let params = page.file(&mut editor)["params"].clone();
    assert_eq!(params, json!({ "lean": 0.0 }));
}

#[test]
fn a_mistake_in_a_shader_stays_as_it_is_typed_and_the_game_keeps_the_last_that_compiled() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(arc(), &scratch);
    let blade = path("shader", "blade");
    let file = fields_file(&blade);
    let code = |editor: &mut Editor| {
        let files = support::files(editor);
        files.text(&file).expect("the shader").to_string()
    };
    let before = code(&mut editor);
    let mut page = TallPage::of(&mut editor, EditorPage::for_row("shader", &blade));
    let written = |page: &TallPage, text: &str| page.drawn.any(|drawn| drawn.contains(text));

    page.click_on(&mut editor, "compiles");
    page.click_on(&mut editor, "uv");
    page.settle(&mut editor);
    assert!(written(&page, "uv"));
    assert_eq!(code(&mut editor), before, "it doesn't compile");
    assert!(written(&page, "the last that compiled goes on drawing"));

    for _ in 0.."uv".len() {
        page.run(&mut editor, key(Key::Backspace, Modifiers::NONE));
    }
    let comment = vec![egui::Event::Text("\n// a note".to_owned())];
    page.run(&mut editor, comment);
    page.settle(&mut editor);
    assert!(code(&mut editor).contains("// a note"), "it compiles again");
}

#[test]
fn an_effect_plays_over_and_over_until_it_is_paused() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = arc().edit("effect", "arc", |arc| arc["lasts"] = json!(0.5));
    let mut editor = support::open(game, &scratch);
    let key = path("effect", "arc");
    let mut page = TallPage::of(&mut editor, EditorPage::for_row("effect", &key));
    let at = |editor: &Editor| editor.views.vfx.pages[&key].playhead;
    let seen = |page: &mut TallPage, editor: &mut Editor| {
        let moments = (0..200).map(|_| {
            page.run(editor, Vec::new());
            at(editor)
        });
        moments.collect::<Vec<Seconds>>()
    };
    let begun_again = |seen: &[Seconds]| seen.windows(2).filter(|two| two[1] < two[0]).count();
    assert!(begun_again(&seen(&mut page, &mut editor)) > 1);
    page.click_on(&mut editor, "Pause");
    let stood = seen(&mut page, &mut editor);
    assert!(stood.iter().all(|at| *at == stood[0]), "{stood:?}");
    page.click_on(&mut editor, "Play");
    assert!(begun_again(&seen(&mut page, &mut editor)) > 1);
}
