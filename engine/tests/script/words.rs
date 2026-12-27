use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::{ContentScope, with_content};
use engine::core::script::{
    Ask, Facts, Formula, Gives, Node, RunnerKind, Target, ValueType, Variable, VariableType,
    Vocabulary,
};
use engine::core::text::{TextFx, TextInk};
use engine::systems::dialogue::text::ScriptText;
use engine::systems::messages::tags::TextRun;
use serde_json::{Value, json};
use testkit::{chain, path, told};

use crate::behaving::{content, each, lower};
use crate::game::parse_in;

/// What `word` asks of a thing of the kind `kind` as `trigger` begins its script, and the type of
/// what it comes to.
fn lowered(kind: &str, trigger: &Value, word: &Value) -> (Value, ValueType) {
    let steps = json!([
        { "keep": { "name": "kept", "value": 7 } },
        { "keep": { "name": "found", "value": word } },
    ]);
    let input = Variable {
        ty: VariableType::Integer,
        table: None,
        default: None,
    };
    let inputs = BTreeMap::from([("fee".to_owned(), input)]);
    let behaviour = json!({ "script": chain(trigger.clone(), steps) });
    let lowered = lower(content(), kind, behaviour, Facts::default(), inputs)
        .unwrap_or_else(|faults| panic!("{word} on a {kind}: {faults:#?}"));
    let kept = lowered[0].nodes.values().find_map(|node| match node {
        Node::Set { values, .. } => values
            .iter()
            .find(|value| value.target == Target::Local("found".to_owned())),
        _ => None,
    });
    let (written, _) = with_content(ContentScope::of(content()), || {
        serde_json::to_value(&kept.expect("a value is kept").to)
    });
    let comes_to = lowered[0].locals["found"];
    (written.expect("an expression is written"), comes_to)
}

struct Says {
    kind: &'static str,
    trigger: Value,
    word: Value,
    means: Value,
}

fn says(kind: &'static str, trigger: &str, word: Value, means: Value) -> Says {
    Says {
        kind,
        trigger: json!({ trigger: {} }),
        word,
        means,
    }
}

/// Of a creature that is talked to.
fn of_npc(word: Value, means: Value) -> Says {
    Says {
        trigger: json!({ "when_talked_to": { "reach": 2.0 } }),
        ..says("npc", "when_talked_to", word, means)
    }
}

fn of_skill(word: Value, means: Value) -> Says {
    says("skill", "when_used", word, means)
}

fn asks_alike(word: &str, query: &str, more: Value) -> [Says; 2] {
    let tagged = |name: &str, whose: Option<(&str, Value)>| {
        let mut value = json!({ "type": name });
        for (field, held) in more.as_object().into_iter().flatten() {
            value[field] = held.clone();
        }
        if let Some((field, held)) = whose {
            value[field] = held;
        }
        value
    };
    let theirs = json!({ "type": "about", "who": told("player"), "value": tagged(word, None) });
    [
        of_npc(
            tagged(word, None),
            tagged(query, Some(("of", json!({ "type": "owner" })))),
        ),
        of_npc(theirs, tagged(query, None)),
    ]
}

fn asks_actor(word: &str) -> [Says; 2] {
    let asked = json!({ "type": word });
    let of = |who: &str| json!({ "type": word, "actor": { "type": who } });
    let theirs = json!({ "type": "about", "who": told("player"), "value": asked });
    [of_npc(asked, of("owner")), of_npc(theirs, of("subject"))]
}

fn vocabulary() -> Vec<Says> {
    let gold = path("item", "gold");
    let x_marks = path("quest", "x_marks");
    let guarded = path("status_effect", "guarded");
    let bribed = path("memories", "bribed");
    let strike = path("skill", "strike");
    let creature = json!({ "type": "creature" });
    let player = told("player");
    let owner = json!({ "type": "owner" });
    let subject = json!({ "type": "subject" });
    let pair = |word: &str, means: &str| {
        of_npc(
            json!({ "type": word, "a": 1, "b": 2.5 }),
            json!({ "type": means, "a": 1, "b": 2.5 }),
        )
    };
    let blow = |is: &str, tells: &str| {
        says(
            "status_effect",
            "when_hit",
            json!({ "type": "is", "value": "blow", "is": is }),
            json!({ "type": "event", "event": tells }),
        )
    };
    let own = |own: &str| {
        of_skill(
            json!({ "type": "own", "own": own }),
            json!({ "type": "skill_stat", "skill": strike, "stat": own }),
        )
    };
    let mut all = vec![
        of_npc(json!(6), json!(6)),
        of_npc(json!("north"), json!("north")),
        of_npc(creature.clone(), owner.clone()),
        of_npc(player.clone(), subject.clone()),
        of_skill(json!({ "type": "user" }), subject.clone()),
        of_skill(told("targets"), json!({ "type": "skill_targets" })),
        says(
            "status_effect",
            "when_ended",
            json!({ "type": "bearer" }),
            subject.clone(),
        ),
        says(
            "mount",
            "when_ended",
            json!({ "type": "rider" }),
            subject.clone(),
        ),
        says(
            "command",
            "when_sent",
            json!({ "type": "sender" }),
            subject.clone(),
        ),
        says(
            "object",
            "when_used",
            json!({ "type": "thing" }),
            owner.clone(),
        ),
        says(
            "item",
            "when_hit",
            told("attacker"),
            json!({ "type": "event", "event": "attacker" }),
        ),
        says(
            "item",
            "when_hitting",
            told("target"),
            json!({ "type": "event", "event": "target" }),
        ),
        of_npc(json!({ "type": "my_target" }), json!({ "type": "target" })),
        of_npc(
            json!({ "type": "nearest", "among": "characters", "within": 8 }),
            json!({ "type": "nearest", "among": "characters", "within": 8 }),
        ),
        of_npc(
            json!({ "type": "everyone", "among": "npcs", "within": 5, "from": player }),
            json!({ "type": "around", "among": "npcs", "within": 5, "from": { "type": "position" } }),
        ),
        of_npc(
            json!({ "type": "resources", "within": 20 }),
            json!({ "type": "resources", "within": 20 }),
        ),
        of_skill(json!({ "type": "aim" }), json!({ "type": "aimed_point" })),
        of_skill(json!({ "type": "area" }), json!({ "type": "skill_area" })),
        of_npc(
            json!({ "type": "spot", "of": creature }),
            json!({ "type": "position", "of": owner }),
        ),
        of_npc(
            json!({ "type": "offset", "from": player, "toward": creature, "by": -1.15 }),
            json!({ "type": "offset", "from": subject, "toward": owner, "by": -1.15 }),
        ),
        of_npc(
            json!({ "type": "offset", "from": creature, "by": 2, "turned": 90.0 }),
            json!({ "type": "ahead_of", "of": owner, "by": 2, "turned": 90.0 }),
        ),
        of_skill(
            json!({ "type": "own", "own": "rank" }),
            json!({ "type": "skill_rank", "skill": strike }),
        ),
        says(
            "status_effect",
            "when_started",
            json!({ "type": "own", "own": "power" }),
            json!({ "type": "status_power" }),
        ),
        of_npc(
            json!({ "type": "distance", "to": player }),
            json!({ "type": "distance", "actor": subject }),
        ),
        of_npc(told("kept"), json!({ "type": "local", "local": "kept" })),
        says("command", "when_sent", told("fee"), json!({ "var": "fee" })),
        of_npc(
            json!({ "type": "random", "a": 1, "b": 6 }),
            json!({ "type": "random", "a": 1, "b": 6 }),
        ),
        of_npc(
            json!({ "type": "present", "value": player }),
            json!({ "type": "present", "actor": subject }),
        ),
        says(
            "command",
            "when_sent",
            json!({ "type": "present", "value": told("fee") }),
            json!({ "type": "given", "var": "fee" }),
        ),
        of_npc(
            json!({ "type": "clear_line", "from": creature, "to": player }),
            json!({ "type": "clear_line", "from": owner, "to": subject }),
        ),
        of_npc(
            json!({ "type": "during", "time": "Night" }),
            json!({ "type": "during", "time": "Night" }),
        ),
        of_npc(
            json!({ "type": "time_share", "time": "Night" }),
            json!({ "type": "time_share", "time": "Night" }),
        ),
        of_skill(
            told("unseen"),
            json!({ "type": "event", "event": "concealed" }),
        ),
        blow("skill", "by_skill"),
        blow("status", "by_status"),
        blow("shield", "broke_shield"),
        says(
            "item",
            "when_hit",
            told("harm"),
            json!({ "type": "event", "event": "amount" }),
        ),
        says(
            "item",
            "when_hit",
            told("absorbed"),
            json!({ "type": "event", "event": "absorbed" }),
        ),
        says(
            "shop",
            "when_traded",
            told("goods"),
            json!({ "type": "event", "event": "item" }),
        ),
        says(
            "shop",
            "when_traded",
            told("how_many"),
            json!({ "type": "event", "event": "count" }),
        ),
        of_npc(
            json!({ "type": "count", "of": { "type": "everyone", "among": "characters", "within": 4 } }),
            json!({ "type": "count", "among": "characters", "within": 4 }),
        ),
        of_npc(
            json!({ "type": "count", "of": { "type": "resources", "within": 4 } }),
            json!({ "type": "count_of", "of": { "type": "resources", "within": 4 } }),
        ),
        of_npc(
            json!({ "type": "count", "statuses": { "status": guarded } }),
            json!({ "type": "status_count", "of": owner, "effect": guarded }),
        ),
        of_npc(
            json!({ "type": "loot", "item": gold, "within": 5 }),
            json!({ "type": "ground_items", "item": gold, "within": 5 }),
        ),
        of_npc(json!({ "type": "hour" }), json!({ "type": "hour" })),
        of_npc(json!({ "type": "wind" }), json!({ "type": "wind" })),
        of_npc(json!({ "type": "clouds" }), json!({ "type": "clouds" })),
        of_npc(
            json!({ "type": "round", "of": 2.5 }),
            json!({ "type": "round", "of": 2.5 }),
        ),
        of_npc(
            json!({ "type": "not", "of": true }),
            json!({ "type": "not", "of": true }),
        ),
        of_npc(
            json!({ "type": "and", "of": [true, false] }),
            json!({ "type": "all", "of": [true, false] }),
        ),
        of_npc(
            json!({ "type": "or", "of": [true, false] }),
            json!({ "type": "any", "of": [true, false] }),
        ),
        pair("min", "min"),
        pair("max", "max"),
        pair("==", "equal"),
        pair("!=", "not_equal"),
        pair("<", "less"),
        pair("<=", "at_most"),
        pair(">", "more"),
        pair(">=", "at_least"),
        pair("+", "add"),
        pair("-", "subtract"),
        pair("*", "multiply"),
        pair("/", "divide"),
    ];
    all.extend(["power", "range", "radius", "duration", "cooldown", "mana"].map(own));
    all.extend(
        asks_alike("giver", "status_source", json!({ "status": guarded })).map(|mut says| {
            let of = says.means.get("of").cloned();
            says.means = json!({ "type": "status_source", "effect": guarded });
            if let Some(of) = of {
                says.means["of"] = of;
            }
            says
        }),
    );
    for (word, query, more) in [
        ("stat", "stat", json!({ "stat": "health" })),
        ("level", "level", json!({})),
        ("rank", "skill_rank", json!({ "skill": strike })),
        ("carries", "holding", json!({ "item": gold })),
        ("remembers", "memory", json!({ "memory": bribed })),
        ("rain", "rain", json!({})),
        ("wears", "equipped", json!({ "item": path("item", "helm") })),
        (
            "is_class",
            "is_class",
            json!({ "class": path("class", "hero") }),
        ),
        (
            "remembered_within",
            "set_within",
            json!({ "memory": bribed, "seconds": 300 }),
        ),
        (
            "task_done",
            "task_done",
            json!({ "quest": x_marks, "task": "find_stone" }),
        ),
        ("resets_in", "quest_resets_in", json!({ "quest": x_marks })),
        ("in_combat", "in_combat", json!({})),
        ("riding", "riding", json!({})),
        ("free_slots", "free_slots", json!({})),
        ("spent_points", "spent_skill_points", json!({})),
        ("in_party", "in_party", json!({})),
        ("in_instance", "in_instance", json!({})),
        (
            "knows_area",
            "knows_area",
            json!({ "area": path("area", "forest") }),
        ),
    ] {
        all.extend(asks_alike(word, query, more));
    }
    all.extend(
        ["is_npc", "hostile", "walking"]
            .into_iter()
            .flat_map(asks_actor),
    );
    for (is, query) in [
        ("active", "on_quest"),
        ("done", "quest_done"),
        ("cooling", "quest_cooling"),
    ] {
        all.push(of_npc(
            json!({ "type": "about", "who": player, "value": { "type": "quest", "quest": x_marks, "is": is } }),
            json!({ "type": query, "quest": x_marks }),
        ));
    }
    for (statuses, filter) in [
        (json!({ "status": guarded }), json!({ "effect": guarded })),
        (
            json!({ "kinds": [path("status_types", "venom")] }),
            json!({ "types": [path("status_types", "venom")] }),
        ),
        (json!({ "harmful": true }), json!({ "category": "debuff" })),
    ] {
        let mut means = filter;
        means["type"] = json!("has_status");
        means["of"] = owner.clone();
        all.push(of_npc(
            json!({ "type": "has_status", "statuses": statuses }),
            means,
        ));
    }
    for (place, means) in [
        (
            json!("yard"),
            json!({ "type": "inside", "of": owner, "object": "yard" }),
        ),
        (
            json!(path("area", "forest")),
            json!({ "type": "in_area", "of": owner, "area": path("area", "forest") }),
        ),
    ] {
        all.push(of_npc(json!({ "type": "inside", "place": place }), means));
    }
    let recipe = json!({ "book": path("recipe_book", "smithing"), "recipe": "pass" });
    all.push(of_npc(
        json!({ "type": "knows_recipe", "book": recipe["book"], "recipe": "pass" }),
        json!({ "type": "masters_recipe", "of": owner, "recipe": recipe }),
    ));
    all
}

#[test]
fn every_word_of_a_formula_asks_what_it_says_of_whom_it_names() {
    let mut asked: BTreeSet<String> = ELSEWHERE.iter().map(|word| (*word).to_owned()).collect();
    for says in vocabulary() {
        tag_names(&says.word, &mut asked);
    }
    each(vocabulary(), |says| {
        let (means, comes_to) = lowered(says.kind, &says.trigger, &says.word);
        assert_eq!(
            sorted(means),
            sorted(says.means),
            "{} on a {}",
            says.word,
            says.kind
        );
        assert!(
            gives(&says.word, says.kind, comes_to),
            "{} on a {} comes to {}",
            says.word,
            says.kind,
            comes_to.said()
        );
    });
    let known: BTreeSet<String> = Vocabulary::get().word_names().map(str::to_owned).collect();
    assert_eq!(
        known.difference(&asked).collect::<Vec<_>>(),
        Vec::<&String>::new()
    );
}

/// Whether the vocabulary says that `word` may give a value of the type `ty` on an owner of `kind`.
fn gives(word: &Value, kind: &str, ty: ValueType) -> bool {
    let Some(name) = word.get("type").and_then(Value::as_str) else {
        return true;
    };
    match Vocabulary::get().gives(name) {
        Gives::Always(always) => always == ty,
        Gives::Worked => ValueType::Number.accepts(ty),
        Gives::Asked => gives(&word["value"], kind, ty),
        Gives::Held(types) => types.contains(&ty),
        Gives::ByWord(of) => {
            let own = word[name].as_str().expect("a word of its own");
            of(own, RunnerKind::named(kind).expect("a kind of owner")) == Some(ty)
        }
        Gives::Wired => true,
    }
}

/// The word that is read only where a move stands, which the tests of it read.
const ELSEWHERE: [&str; 1] = ["each"];

#[test]
fn every_formula_is_written_back_as_it_was_read() {
    each(vocabulary(), |says| {
        let read: Formula = parse_in(content(), says.word.clone());
        let (written, _) =
            with_content(ContentScope::of(content()), || serde_json::to_value(&read));
        assert_eq!(written.expect("a formula is written"), says.word);
    });
}

#[test]
fn a_distance_is_measured_from_whoever_the_steps_are_done_by() {
    let to = json!({ "type": "distance", "to": told("attacker") });
    let (of_item, _) = lowered("item", &json!({ "when_hit": {} }), &to);
    let attacker = json!({ "type": "event", "event": "attacker" });
    assert_eq!(
        sorted(of_item),
        sorted(json!({ "type": "distance", "actor": attacker, "from": { "type": "subject" } }))
    );
}

#[test]
fn a_word_that_asks_of_nobody_there_is_refused() {
    let about =
        |word: &str| json!({ "type": "about", "who": told("attacker"), "value": { "type": word } });
    let refused = |kind: &str, trigger: &str, word: Value| {
        let steps = json!([{ "keep": { "name": "found", "value": word } }]);
        let script = json!({ "script": chain(json!({ trigger: {} }), steps) });
        lower(content(), kind, script, Facts::default(), BTreeMap::new()).is_err()
    };
    assert!(
        refused("item", "when_started", about("level")),
        "nobody else is there as it is put on"
    );
    assert!(!refused("item", "when_hit", about("level")));
    assert!(
        refused("shop", "when_traded", json!({ "type": "level" })),
        "a shop has no body"
    );
    assert!(
        refused("item", "when_hit", json!({ "type": "creature" })),
        "an item is no creature"
    );
    assert!(
        refused("item", "when_hit", about("hour")),
        "the hour is nobody's"
    );
}

/// The vocabulary tells which words ask something of someone, so whoever writes a formula knows
/// which take whom they ask of: `about` takes those, and refuses every other.
#[test]
fn the_vocabulary_tells_which_words_ask_of_someone() {
    each(vocabulary(), |says| {
        let Some(word) = says.word.get("type").and_then(Value::as_str) else {
            return;
        };
        if word == "about" {
            let asked = says.word["value"]["type"].as_str().expect("a word");
            assert!(
                Vocabulary::get().asks_someone(asked),
                "{asked} is asked of someone"
            );
            return;
        }
        if Vocabulary::get().asks_someone(word) {
            return;
        }
        let whose = |word: &str| json!({ "type": word });
        let whose = match says.kind {
            "npc" => whose("creature"),
            "skill" | "item" => whose("user"),
            "status_effect" => whose("bearer"),
            "mount" => whose("rider"),
            "command" => whose("sender"),
            "object" => whose("thing"),
            // A shop is nobody itself.
            _ => told("customer"),
        };
        let theirs = json!({ "type": "about", "who": whose, "value": says.word });
        let steps = json!([{ "keep": { "name": "found", "value": theirs } }]);
        let behaviour = json!({ "script": chain(says.trigger, steps) });
        let faults = lower(
            content(),
            says.kind,
            behaviour,
            Facts::default(),
            BTreeMap::new(),
        )
        .err()
        .unwrap_or_default();
        assert!(
            faults.iter().any(|fault| fault.rule == "asks of nobody"),
            "{word} asks of nobody: {faults:#?}"
        );
    });
}

#[test]
fn an_input_takes_what_its_word_says_and_a_number_where_it_says_none() {
    let takes = [
        "number",
        "whole_number",
        "yes_no",
        "text",
        "word",
        "place",
        "player",
        "player_here",
        "item",
        "npc",
        "status_effect",
        "skill",
        "quest",
        "class",
        "shop",
        "recipe_book",
        "prop",
        "body",
        "effect",
        "area",
        "condition",
        "sound",
    ];
    for word in takes {
        let ask = json!({ "takes": word });
        let read: Ask = parse_in(content(), ask.clone());
        let written = serde_json::to_value(&read).expect("an input is written");
        let expected = if word == "number" { json!({}) } else { ask };
        assert_eq!(written, expected);
    }
    let unknown = serde_json::from_value::<Ask>(json!({ "takes": "itm" }));
    assert!(unknown.is_err_and(|error| error.to_string().contains("`item`")));
}

#[test]
fn a_line_with_a_typed_brace_a_tag_and_a_contraction_is_said_in_the_spans_it_means() {
    let written = "It's '{'gold'}', <danger>isn't</danger> it?";
    let said = ScriptText::try_from(written).expect("a line");
    let runs = said.runs();
    let texts: Vec<(&str, &[TextFx])> = runs
        .iter()
        .map(|run| match run {
            TextRun::Words { text, fx } => (text.as_str(), fx.as_slice()),
            TextRun::Key(_) | TextRun::Thing { .. } | TextRun::Filled { .. } => {
                panic!("words alone")
            }
        })
        .collect();
    let danger = [TextFx::Ink(TextInk::Danger)];
    assert_eq!(
        texts,
        [
            ("It's {gold}, ", &[][..]),
            ("isn't", &danger[..]),
            (" it?", &[][..])
        ]
    );
    assert_eq!(
        serde_json::to_value(&said).expect("a line is written"),
        json!(written),
        "written back as it was typed"
    );
    let refused = ScriptText::try_from("<dangr>no</dangr>")
        .err()
        .expect("no such tag");
    assert!(refused.contains("danger"), "{refused}");
}

fn tag_names(value: &Value, names: &mut BTreeSet<String>) {
    match value {
        Value::Array(parts) => parts.iter().for_each(|part| tag_names(part, names)),
        Value::Object(fields) => {
            if let Some(Value::String(name)) = fields.get("type") {
                names.insert(name.clone());
            }
            fields.values().for_each(|part| tag_names(part, names));
        }
        _ => {}
    }
}

/// `value` with its keys in order, for comparing whatever order they were written in.
fn sorted(mut value: Value) -> String {
    value.sort_all_objects();
    value.to_string()
}
