use engine::systems::GameSettings;
use engine::systems::player::names::{self, CharacterNameRefusal};
use serde_json::json;
use testkit::path;

use crate::support::game;

#[test]
fn a_name_is_screened_as_it_reads_however_its_letters_disguise_it() {
    let content = game()
        .row("word_list", "banned", json!({ "words": ["ogre"] }))
        .npc("pia", 10.0, json!([]))
        .edit("npc", "pia", |npc| npc["name"] = json!("Pia"))
        .edit_settings(|settings| {
            settings["characters"] = json!({
                "name": { "min": 3, "max": 16, "banned": path("word_list", "banned") },
            })
        })
        .load();
    let rules = &content.built::<GameSettings>().characters.name;
    let screened = |name: &str| names::screen(&content, rules, name).map(|_| ());
    let refused = [
        ("the word itself", "Ogre"),
        ("the word glued inside others", "Grogrebeard"),
        ("an accent on a letter", "Ögre"),
        ("letters stretched", "Oooggrreee"),
        ("fullwidth letters", "Ｏｇｒｅ"),
        ("mathematical letters", "𝓞𝓰𝓻𝓮"),
        ("a letter of another script in its midst", "Оgre"),
        ("stacked marks", "O\u{334}g\u{334}r\u{334}e\u{334}"),
        ("an invisible letter", "Og\u{200b}re"),
        ("a digit for a letter", "0gre"),
        ("a name of the game's own", "pia"),
        ("two separators in a row", "Ann--Marie"),
        ("a separator at the end", "Annie-"),
    ];
    for (case, name) in refused {
        assert_eq!(
            screened(name),
            Err(CharacterNameRefusal::NotAllowed),
            "{case}: {name}"
        );
    }
    let allowed = [
        "Ingo",
        "Anne-Marie",
        "O'Brien",
        "Mary Jane",
        "Søren",
        "José",
        "Ярослав",
        "李小龙",
        "  Wynn  ",
    ];
    for name in allowed {
        assert_eq!(screened(name), Ok(()), "{name}");
    }
    assert_eq!(
        screened("Al"),
        Err(CharacterNameRefusal::TooShort { min: 3 })
    );
    assert_eq!(
        screened("Bartholomewthegreat"),
        Err(CharacterNameRefusal::TooLong { max: 16 })
    );
    let padded = format!("Ann{}", "\u{345}".repeat(100_000));
    assert_eq!(
        screened(&padded),
        Err(CharacterNameRefusal::TooLong { max: 16 }),
        "a few letters carrying marks without end, which a client can send to claim a name of any size"
    );
    let claim = |name: &str| names::screen(&content, rules, name).expect("a name");
    assert_eq!(claim("Wynn"), claim("wynn"), "case claims one name");
    assert_eq!(
        claim("Wynn"),
        claim("Ｗｙｎｎ"),
        "and so do look-alike letters"
    );
}
