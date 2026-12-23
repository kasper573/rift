use editor::spans;
use engine::core::content::serial::json_of;
use engine::core::text::{TextFx, TextInk};
use engine::systems::dialogue::text::ScriptText;
use serde_json::{Value, json};

fn line_of(json: Value) -> ScriptText {
    serde_json::from_value(json).expect("a line")
}

fn json(text: Option<ScriptText>) -> Option<Value> {
    text.map(|text| json_of(&text).expect("a line writes"))
}

/// `words`, the values they name beside them.
fn filled(words: &str, values: Value) -> Value {
    json!({ "text": words, "values": values })
}

#[test]
fn retyping_a_line_keeps_its_styled_words_and_its_values_whole_or_takes_them_whole() {
    {
        let line = line_of(json!("The <danger>red</danger> key"));
        assert_eq!(
            json(spans::retype(&line, "The red key", "The reed key")),
            Some(json!("The <danger>reed</danger> key"))
        );
        assert_eq!(
            json(spans::retype(&line, "The red key", "The reds key")),
            Some(json!("The <danger>reds</danger> key"))
        );
    }
    {
        let line = line_of(filled("You have {gold}", json!({ "gold": 3 })));
        let shown = spans::plain(&line);
        assert_eq!(
            json(spans::retype(&line, &shown, &format!("{shown} coins"))),
            Some(filled("You have {gold} coins", json!({ "gold": 3 })))
        );

        let line = line_of(filled("{a}{b}", json!({ "a": 1, "b": 2 })));
        let shown = spans::plain(&line);
        let between = token("a").chars().count();
        let mut typed: Vec<char> = shown.chars().collect();
        typed.insert(between, '+');
        let typed: String = typed.into_iter().collect();
        assert_eq!(
            json(spans::retype(&line, &shown, &typed)),
            Some(filled("{a}+{b}", json!({ "a": 1, "b": 2 })))
        );
    }
    {
        let line = line_of(filled("You have {gold} coins", json!({ "gold": 3 })));
        let shown = spans::plain(&line);
        let token = token("gold");
        let without = shown.replace(&token, "");
        assert_eq!(
            json(spans::retype(&line, &shown, &without)),
            Some(json!("You have  coins"))
        );
        let cut: String = token.chars().skip(1).collect();
        let partly = shown.replace(&token, &cut);
        assert_eq!(json(spans::retype(&line, &shown, &partly)), None);
    }
    {
        let line = line_of(json!("a <danger>red</danger> key"));
        let typed = json(spans::retype(&line, "a red key", "a  key"));
        assert_eq!(typed, Some(json!("a  key")));
    }
    {
        let line = line_of(json!("a key"));
        let typed = json(spans::retype(&line, "a key", "a <b> {key}"));
        let read = line_of(typed.expect("typed"));
        assert_eq!(spans::plain(&read), "a <b> {key}", "typed as it reads");
        assert!(read.named().is_empty());
    }
}

#[test]
fn restyling_a_selection_puts_tags_round_it_and_a_value_replaces_it() {
    {
        let line = line_of(json!("a red key"));
        let styled = spans::restyle(&line, (2, 5), |style| {
            style.push(TextFx::Ink(TextInk::Danger))
        });
        assert_eq!(
            json(Some(styled)),
            Some(json!("a <danger>red</danger> key"))
        );
    }
    {
        let line = line_of(filled("a {count} b", json!({ "count": 3 })));
        let shown = spans::plain(&line);
        let styled = spans::restyle(&line, (0, shown.chars().count()), |style| {
            style.push(TextFx::Slow)
        });
        assert_eq!(
            json(Some(styled)),
            Some(filled("<slow>a {count} b</slow>", json!({ "count": 3 })))
        );
    }
    {
        let line = line_of(json!("a red key"));
        assert_eq!(
            json(spans::with_value(&line, (2, 5))),
            Some(filled("a {value} key", json!({ "value": 0 })))
        );
    }
}

/// How the value `name` stands in a line as it is typed.
fn token(name: &str) -> String {
    spans::plain(&line_of(filled(&format!("{{{name}}}"), json!({ name: 1 }))))
}
