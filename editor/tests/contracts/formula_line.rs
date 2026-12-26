//! A formula typed on its line, and a line of a talk typed with its tags: what is offered as they
//! are typed, and what is written of them.

use editor::app::Editor;
use editor::does::line::{Line, LinePart};
use editor::expression::{self, Comes, Names, ValueHere, ValueIs};
use editor::schema::{self, Nearby, SchemaKind};
use editor::shown::ShownListRow;
use engine::core::script::{ComesTo, Formula, Takes, ValueType, Vocabulary};
use engine::core::text::{TextFx, TextInk};
use serde_json::{Value, json};
use testkit::{path, told};
use ui::egui::{Key, Modifiers};

use crate::page::Page;
use crate::support;

/// The rows of what holds while the thing on the page lasts.
fn lasting(page: &Page) -> &[ShownListRow] {
    let lists = page.thing.lists.iter();
    let mut lasting = lists.filter(|list| list.pointer == "/while_active");
    &lasting.next().expect("what holds while it lasts").rows
}

#[test]
fn a_formula_line_takes_what_it_offers_by_the_keys_and_is_written_when_confirmed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let before = json!({ "type": ">", "a": { "type": "level" }, "b": 1 });
    let tough = json!({ "while_active": [{ "resist": { "by": 0.5, "when": before } }] });
    let mut editor = support::open(support::game().npc("guard", 8.0, tough), &scratch);
    let mut page = Page::of(&mut editor, "npc", "guard");
    let row = lasting(&page)[0].rect;
    page.click(&mut editor, row.right_center() - ui::egui::vec2(120.0, 0.0));
    let at = "/while_active/0/resist/when";
    let line = |page: &Page| {
        let mut lines = page.formulas.iter();
        let shown = lines.rfind(|line| line.pointer == at);
        shown
            .cloned()
            .unwrap_or_else(|| panic!("the line shows: {:?}", page.drawn))
    };
    let holds = |page: &Page, editor: &mut Editor| {
        let file = page.file(editor);
        file.pointer(at).cloned().expect("it is written")
    };
    let of_guard = json!({ "type": "<", "a": 2, "b": { "type": "level" } });
    let type_over = |page: &mut Page, editor: &mut Editor, typed: &str| {
        let at = line(page).rect.center();
        page.click(editor, at);
        page.press(editor, Key::A, Modifiers::COMMAND);
        page.type_text(editor, typed);
    };

    type_over(&mut page, &mut editor, "2 < lev");
    assert_eq!(line(&page).offers, ["level(who: actor): int"]);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(line(&page).text, "2 < level(");
    assert_eq!(
        line(&page).offers[..2],
        ["attacker: actor", "creature: actor"]
    );
    page.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let taken = line(&page);
    assert_eq!(
        (taken.text.as_str(), taken.typing),
        ("2 < level(creature)", true),
        "the key that confirms takes the offer the arrows lit, and the line keeps the keys"
    );
    assert_eq!(holds(&page, &mut editor), before, "nothing is written yet");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let written = holds(&page, &mut editor);
    assert!(
        alike(&written, &of_guard),
        "with no offer left to take, the key that confirms writes the line: {written}"
    );

    type_over(&mut page, &mut editor, "2 < lev");
    page.press(&mut editor, Key::Tab, Modifiers::NONE);
    let taken = line(&page);
    assert_eq!(
        (taken.text.as_str(), taken.typing),
        ("2 < level(", true),
        "the key that moves on takes the first offer"
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    let kept = holds(&page, &mut editor);
    assert!(
        alike(&kept, &of_guard),
        "the key that cancels leaves what was written: {kept}"
    );

    type_over(&mut page, &mut editor, "attacker");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let shown = line(&page);
    assert_eq!(shown.text, "attacker", "what the field can't take stays");
    let kept = holds(&page, &mut editor);
    assert!(alike(&kept, &of_guard), "the file: {kept}");
    let why = "A yes or no goes here, not an actor";
    assert!(page.drawn.rect(why).is_some(), "with why: {:?}", page.drawn);
    if !shown.typing {
        page.click(&mut editor, shown.rect.center());
    }
    page.type_text(&mut editor, "x");
    assert_eq!(line(&page).text, "attackerx");
    assert!(
        page.drawn.rect(why).is_none(),
        "the refusal goes as the line is corrected: {:?}",
        page.drawn
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    if line(&page).typing {
        page.press(&mut editor, Key::Escape, Modifiers::NONE);
    }
    assert_eq!(line(&page).text, "2 < level(creature)", "until it is left");

    type_over(&mut page, &mut editor, "2 < level(");
    let creature = page.drawn.at("creature: actor");
    page.click(&mut editor, creature);
    let taken = line(&page);
    assert_eq!(
        (taken.text.as_str(), taken.typing),
        ("2 < level(creature)", true)
    );

    type_over(&mut page, &mut editor, "2 < armo");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        line(&page).text,
        "2 < armor(",
        "a stat is taken like a word"
    );
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        line(&page).text,
        "2 < armor(attacker)",
        "and so is whose it is"
    );

    type_over(&mut page, &mut editor, "");
    page.press(&mut editor, Key::Backspace, Modifiers::NONE);
    assert!(line(&page).offers.is_empty(), "nothing is asked for");
    page.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    assert!(
        !line(&page).offers.is_empty(),
        "everything is, by the arrows"
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    let closed = line(&page);
    assert!(
        closed.offers.is_empty() && closed.typing,
        "the list alone is closed"
    );
    type_over(&mut page, &mut editor, "2 < ");
    page.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    let every = line(&page).offers;
    for (signature, fits) in [
        ("level(who: actor): int", true),
        ("hour: number", true),
        ("creature: actor", false),
        ("in_combat(who: actor): bool", false),
    ] {
        let listed = every.iter().any(|offer| offer == signature);
        assert_eq!(listed, fits, "{signature} where a number goes: {every:?}");
    }

    type_over(&mut page, &mut editor, "levle(creature) > 1");
    let mistaken = line(&page);
    assert_eq!(mistaken.offers, ["level"], "{:?}", mistaken.wrong);
    let right = page.drawn.at("level");
    page.click(&mut editor, right);
    let mended = line(&page);
    assert_eq!(
        (mended.text.as_str(), mended.wrong),
        ("level(creature) > 1", None)
    );
}

/// A part of a whole is told and typed in percent, with the sign or without it.
#[test]
fn a_share_is_told_and_typed_in_percent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let tough = json!({ "while_active": [{ "resist": { "by": 0.5 } }] });
    let mut editor = support::open(support::game().npc("guard", 8.0, tough), &scratch);
    let mut page = Page::of(&mut editor, "npc", "guard");
    let row = lasting(&page)[0].clone();
    assert!(row.said.contains("50 percent"), "{}", row.said);
    page.click(&mut editor, row.rect.center());
    for (typed, by, told) in [
        ("25%", json!(0.25), "25"),
        ("30", json!(0.3), "30"),
        ("12.5 %", json!(0.125), "12.5"),
        ("-5%", json!(-0.05), "-5"),
    ] {
        let mut lines = page.formulas.iter();
        let line = lines.rfind(|line| line.pointer.ends_with("/resist/by"));
        let at = line.expect("its line").rect.center();
        page.click(&mut editor, at);
        page.press(&mut editor, Key::A, Modifiers::COMMAND);
        page.type_text(&mut editor, typed);
        page.press(&mut editor, Key::Enter, Modifiers::NONE);
        assert_eq!(support::refused(&mut editor), None, "{typed}");
        let file = page.file(&mut editor);
        assert_eq!(file["while_active"][0]["resist"]["by"], by, "{typed}");
        let mut lines = page.formulas.iter();
        let line = lines.rfind(|line| line.pointer.ends_with("/resist/by"));
        assert_eq!(line.expect("its line").text, told, "{typed}");
    }
}

/// A tree of the word `variant` describes: what a fresh one holds, with a thing of the game
/// wherever it names one, and for the words a fresh tree of which says nothing, one that does.
fn sample(root: &Value, variant: &schema::SchemaVariant, nearby: Nearby) -> Value {
    let said = match variant.tag.as_str() {
        "about" => {
            Some(json!({ "type": "about", "who": told("target"), "value": { "type": "level" } }))
        }
        "value" => Some(told("spot")),
        "is" => Some(json!({ "type": "is", "value": "why", "is": "out_of_reach" })),
        "and" | "or" => Some(json!({ "type": variant.tag, "of": [true, false] })),
        "count" => Some(json!({ "type": "count", "of": told("target") })),
        _ => None,
    };
    if let Some(said) = said {
        return said;
    }
    let mut tree = schema::variant_template(root, variant, nearby);
    for (name, field) in schema::properties(variant.schema) {
        if let Some(takes) = ComesTo::on(field).filter(|_| tree.get(name.as_str()).is_some()) {
            tree[name.as_str()] = match takes.types.first() {
                Some(ValueType::Boolean) => json!(true),
                Some(ValueType::Integer | ValueType::Number) => json!(1),
                _ => told("target"),
            };
            continue;
        }
        let held = schema::non_null(root, field);
        let listed = match schema::kind(root, held) {
            SchemaKind::Array(items) => schema::table_of(schema::non_null(root, items)),
            _ => None,
        };
        let within = schema::properties(held)
            .into_iter()
            .find_map(|(inner, shape)| {
                Some((inner, schema::table_of(schema::non_null(root, shape))?))
            });
        if let Some(table) = schema::table_of(held) {
            tree[name.as_str()] = json!(path(table, "sample"));
        } else if let Some(table) = listed {
            tree[name.as_str()] = json!([path(table, "sample")]);
        } else if let Some((inner, table)) = within {
            let mut block = serde_json::Map::new();
            block.insert(inner.clone(), json!(path(table, "sample")));
            tree[name.as_str()] = Value::Object(block);
        }
    }
    tree
}

/// Whether two trees are the same, a whole number being the same however it is written.
fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(name, held)| b.get(name).is_some_and(|other| alike(held, other)))
        }
        (a, b) => a == b,
    }
}

#[test]
fn a_formula_typed_on_the_line_reads_back_as_the_same_tree_for_every_word() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let project = support::settled(&mut editor);
    let things = |table: &str| vec![path(table, "sample")];
    let value = |name: &str, is: ValueIs| ValueHere {
        name: name.to_owned(),
        is,
    };
    let input = |name: &str, takes: &str| {
        let takes = Takes::named(takes).expect("something an input takes");
        value(name, ValueIs::Input(takes.variable()))
    };
    let names = Names {
        values: Some(vec![
            value("target", ValueIs::Of(Comes::to(ValueType::Actor))),
            value("spot", ValueIs::Of(Comes::Anything)),
            value("why", ValueIs::Said(vec!["out_of_reach".to_owned()])),
            input("a_player", "player_here"),
            input("a_prop", "prop"),
        ]),
        times: vec!["Night".to_owned()],
        ..Names::among(&things)
    };
    let nearby = Nearby {
        files: &project.files,
        from: None,
        loaded: project.content.as_ref(),
    };
    let root = schema::of_type::<Formula>();
    let words = schema::tagged_variants(root, root);
    let mut wrong = Vec::new();
    for word in Vocabulary::get().word_names() {
        let Some(variant) = words.iter().find(|variant| variant.tag == word) else {
            wrong.push(format!("{word} is in no formula"));
            continue;
        };
        let tree = sample(root, variant, nearby);
        let Some(line) = expression::typed(&tree, &names) else {
            wrong.push(format!("{word} is typed as nothing: {tree}"));
            continue;
        };
        match expression::read(&line, &names) {
            Ok(read) if alike(&read, &tree) => {}
            Ok(read) => wrong.push(format!("{word}: {line} reads as {read}, not {tree}")),
            Err(refused) => wrong.push(format!("{word}: {line} is refused, {}", refused.said)),
        }
    }
    for (line, tree) in [
        (
            "1 + 2 * 3",
            "{\"type\":\"+\",\"a\":1,\"b\":{\"type\":\"*\",\"a\":2,\"b\":3}}",
        ),
        (
            "(1 + 2) * 3",
            "{\"type\":\"*\",\"a\":{\"type\":\"+\",\"a\":1,\"b\":2},\"b\":3}",
        ),
        ("12", "12"),
        ("spot", "{\"type\":\"value\",\"value\":\"spot\"}"),
        ("yes", "true"),
    ] {
        let tree: Value = serde_json::from_str(tree).expect("the tree reads");
        match expression::read(line, &names) {
            Ok(read) if alike(&read, &tree) => {}
            Ok(read) => wrong.push(format!("{line} reads as {read}, not {tree}")),
            Err(refused) => wrong.push(format!("{line} is refused, {}", refused.said)),
        }
    }
    for (line, stretch) in [
        ("1 + helth(target)", "helth"),
        ("level >", ">"),
        ("2 * (3", "(3"),
    ] {
        match expression::read(line, &names) {
            Ok(read) => wrong.push(format!("{line} reads, as {read}")),
            Err(refused) if line[refused.at.clone()].trim() != stretch => wrong.push(format!(
                "{line} is wrong at {:?}, not at {stretch:?}",
                &line[refused.at]
            )),
            Err(_) => {}
        }
    }
    let (_, offers) = expression::offers("nig", 3, &names, false);
    if !offers.iter().any(|offer| offer.types == "during(Night)") {
        wrong.push("a time of day begun is not offered".to_owned());
    }
    for (line, input) in [("resources(", "a_prop"), ("level(", "a_player")] {
        let (_, offers) = expression::offers(line, line.len(), &names, false);
        if !offers.iter().any(|offer| offer.signature.name == input) {
            wrong.push(format!("{input} is not offered after {line}: {offers:?}"));
        }
    }
    let bare = expression::read("night", &names).err();
    if bare.and_then(|wrong| wrong.nearest).as_deref() != Some("during(Night)") {
        wrong.push("a time of day by itself doesn't say how it is asked for".to_owned());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_line_typed_with_a_brace_a_tag_and_a_contraction_is_said_as_typed() {
    let plain = |text: &str| LinePart::Words {
        text: text.to_owned(),
        fx: Vec::new(),
    };
    let danger = |text: &str| LinePart::Words {
        text: text.to_owned(),
        fx: vec![TextFx::Ink(TextInk::Danger)],
    };
    for (typed, spans) in [
        (
            "Use { here <danger>now</danger>, don't wait",
            vec![plain("Use { here "), danger("now"), plain(", don't wait")],
        ),
        (
            "It's '{' they say'<danger>run</danger>",
            vec![plain("It's '{' they say'"), danger("run")],
        ),
        (
            "a < b > c, <b>bold</b>",
            vec![plain("a < b > c, <b>bold</b>")],
        ),
        ("don'", vec![plain("don'")]),
    ] {
        let source = Line::typed(typed).source();
        let read = Line::read(&source).unwrap_or_else(|wrong| {
            panic!("{typed} is written as {source}, which doesn't read: {wrong}")
        });
        assert_eq!(read.0, spans, "{typed} as {source}");
        assert_eq!(read.shown(), typed, "what the box shows of {source}");
    }
    let valued = Line::typed("Hello {name}, <slow>wait</slow><pause>0.5</pause>").source();
    let read = Line::read(&valued).expect("it reads");
    let named = read.0.iter().filter_map(|part| match part {
        LinePart::Named { name, .. } => Some(name.as_str()),
        _ => None,
    });
    assert_eq!(named.collect::<Vec<_>>(), ["name"], "{valued}");
}
