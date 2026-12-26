use engine::core::script::{RoutineDef, Vocabulary, WordForm};
use schemars::SchemaGenerator;
use serde_json::Value;

use crate::behaving::{content, each};

/// Whoever shows a trigger, a step, a lasting row or a word by what it says of itself finds
/// everything that reads in what a file states of it.
#[test]
fn what_each_kind_says_of_itself_reads_only_what_it_holds() {
    content();
    let schema = SchemaGenerator::default().into_root_schema_for::<RoutineDef>();
    let schema = schema.to_value();
    let vocabulary = Vocabulary::get();
    let steps = vocabulary.step_names();
    let steps = steps.map(|word| ("ScriptNode", word, vocabulary.step_says(word)));
    let triggers = vocabulary.trigger_names();
    let triggers = triggers.map(|word| ("ScriptNode", word, vocabulary.trigger_says(word)));
    let rows = vocabulary.row_names();
    let rows = rows.map(|word| ("WhileRow", word, vocabulary.row_says(word)));
    each(steps.chain(triggers).chain(rows), |(holder, word, says)| {
        assert!(!says.reads.is_empty(), "{word} has a typed form");
        let kinds = options(&schema, &schema["$defs"][holder]);
        let mut kinds = kinds.into_iter().map(|kind| &kind["properties"][word]);
        let written = kinds.find(|kind| !kind.is_null()).expect("a kind of it");
        let on = says.on.iter().map(|(_, reads)| *reads);
        let counted = says.counted.iter().flat_map(|counted| {
            let told = fields_read(counted.reads).into_iter();
            told.chain([counted.field])
        });
        let read = std::iter::once(says.reads).chain(on).flat_map(fields_read);
        let read = read
            .chain(counted)
            .chain(says.words.iter().map(|(field, ..)| *field));
        for field in read {
            assert!(
                holds(&schema, written, field),
                "{word} doesn't hold the {field} it reads"
            );
        }
        for (part, reads) in says.parts {
            for field in fields_read(reads) {
                assert!(
                    parts(&schema, written, part)
                        .iter()
                        .any(|part| holds(&schema, part, field)),
                    "the {part} of {word} doesn't hold the {field} it reads"
                );
            }
        }
    });
    each(vocabulary.word_names(), |word| {
        let form = vocabulary.word_says(word).form;
        let written = kind_of(&schema, &schema["$defs"]["Formula"], word).expect("a word");
        for field in fields_of(form) {
            assert!(
                holds(&schema, written, field),
                "{word} is typed with {field}, which it doesn't hold: {form:?}"
            );
        }
    });
}

/// The fields a typed form reads: those between its braces, and those it asks whether they are set.
fn fields_read(form: &str) -> Vec<&str> {
    let values = form.split('{').skip(1);
    let values = values.filter_map(|rest| rest.split([':', '|', '}']).next());
    let asked = form.split(['<', '>']);
    let asked = asked.filter_map(|part| part.strip_prefix(['?', '~']));
    let asked = asked.filter_map(|rest| rest.split(' ').next());
    values
        .chain(asked.flat_map(|names| names.split(',')))
        .collect()
}

fn fields_of(form: WordForm) -> Vec<&'static str> {
    match form {
        WordForm::Bare => Vec::new(),
        WordForm::Call { takes, keyed } => [takes, keyed].concat(),
        WordForm::CallIs { takes, is, .. } => [takes, &[is]].concat(),
        WordForm::Sign { a, b, .. } => vec![a, b],
        WordForm::Joined { of, .. } | WordForm::Before { of, .. } => vec![of],
        WordForm::WordOfField { field } | WordForm::OwnWordOfField { field } => vec![field],
        WordForm::ValueName { value } => vec![value],
        WordForm::ValueIs { value, is } => vec![value, is],
        WordForm::CallOfOne { of, takes } => [of, takes].concat(),
        WordForm::About { who, value } => vec![who, value],
    }
}

/// Whether what `at` describes may hold the field `path` leads to, one name in another.
fn holds(schema: &Value, at: &Value, path: &str) -> bool {
    let (first, rest) = path.split_once('.').unwrap_or((path, ""));
    options(schema, at).into_iter().any(|option| {
        let held = &option["properties"][first];
        !held.is_null() && (rest.is_empty() || holds(schema, held, rest))
    })
}

/// What the field `name` of what `at` describes holds, or of what a field of it does, or `at` itself
/// where it is named nothing: each of a list, where it is one.
fn parts<'s>(schema: &'s Value, at: &'s Value, name: &str) -> Vec<&'s Value> {
    let each = |at: &'s Value| {
        let options = options(schema, at).into_iter();
        options.map(|option| {
            if option["items"].is_null() {
                option
            } else {
                &option["items"]
            }
        })
    };
    if name.is_empty() {
        return each(at).collect();
    }
    let fields = |at: &'s Value| {
        let options = options(schema, at).into_iter();
        options
            .filter_map(|option| option["properties"].as_object())
            .flatten()
    };
    let within = fields(at).flat_map(|(_, held)| each(held)).flat_map(fields);
    let named = fields(at).chain(within).filter(|(held, _)| *held == name);
    named.flat_map(|(_, held)| each(held)).collect()
}

fn kind_of<'s>(schema: &'s Value, at: &'s Value, word: &str) -> Option<&'s Value> {
    let mut kinds = options(schema, at).into_iter();
    kinds.find(|kind| kind["properties"]["type"]["const"] == word)
}

/// The kinds of thing `at` may be, one that is by itself among them.
fn options<'s>(schema: &'s Value, at: &'s Value) -> Vec<&'s Value> {
    if let Some(name) = at["$ref"].as_str() {
        let name = name.trim_start_matches("#/$defs/");
        return options(schema, &schema["$defs"][name]);
    }
    let held = ["anyOf", "oneOf", "allOf"].map(|of| at[of].as_array());
    let held = held.into_iter().flatten().flatten();
    std::iter::once(at)
        .chain(held.flat_map(|one| options(schema, one)))
        .collect()
}
