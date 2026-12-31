use editor::tabs::EditorPage;
use engine::core::content::ContentFile;
use engine::systems::messages::{MESSAGES_FILE, Messages};
use serde_json::json;
use ui::egui::{Key, Modifiers};

use crate::page::TallPage;
use crate::support;

#[test]
fn messages_are_worded_beside_what_the_starter_says_one_after_another() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = support::game().edit_messages(|messages| {
        messages["crafting"] = json!({
            "crafts": "{count, plural, one {# making} other {# makings}}",
        });
        messages["quest"] = json!({ "rewards_text": "No room", "kind": "Task" });
    });
    let mut editor = support::open(game, &scratch);
    let mut page = TallPage::of(
        &mut editor,
        EditorPage::for_row(Messages::TABLE, MESSAGES_FILE),
    );
    let declared = Messages::declared().into_iter();
    let count: usize = declared.map(|(_, messages)| messages.len()).sum();
    page.click_on(&mut editor, &format!("All · {count}"));
    page.click_on(&mut editor, "Reworded · 3");
    for says in ["2 makings", "2 crafts", "No room", "Task"] {
        assert!(page.drawn.seen(says).is_some(), "{says}: {:?}", page.drawn);
    }

    page.click_on(&mut editor, "2 makings");
    for form in ["1 making", "2 makings"] {
        assert!(
            page.drawn.seen(form).is_some(),
            "{form} is a form of it: {:?}",
            page.drawn
        );
    }

    let first = ["No room", "Task"].map(|says| (page.drawn.at(says).y, says));
    let first = first.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
    page.click_on(&mut editor, first.expect("two").1);
    for words in ["The one", "The next"] {
        page.press(&mut editor, Key::A, Modifiers::COMMAND);
        page.type_text(&mut editor, words);
        page.press(&mut editor, Key::Enter, Modifiers::COMMAND);
    }
    let quest = support::files(&mut editor)
        .json(MESSAGES_FILE)
        .expect("its messages")["quest"]
        .clone();
    let mut said = [&quest["rewards_text"], &quest["kind"]].map(|said| said.as_str());
    said.sort_unstable();
    assert_eq!(said, [Some("The next"), Some("The one")]);
}
