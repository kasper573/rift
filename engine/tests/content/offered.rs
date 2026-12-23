use engine::core::content::SchemaMark;
use engine::systems::registry;
use serde_json::Value;

/// What a thing may be given goes by name until it has it, so it starts as something else than what
/// a thing without it has: given that, the thing would go on lacking it, and nothing would show.
#[test]
fn whatever_a_thing_is_given_starts_as_something_it_lacked() {
    let shapes = registry().shapes();
    let tables = shapes
        .tables
        .iter()
        .flat_map(|table| [&table.shape].into_iter().chain(table.part_shapes.values()));
    let mut unseen = Vec::new();
    for shape in tables.chain(&shapes.settings) {
        gather(shape, String::new(), &mut unseen);
    }
    unseen.sort();
    unseen.dedup();
    assert!(unseen.is_empty(), "{}", unseen.join("\n"));
}

/// Gathers into `unseen` where in `schema` a thing may be given what it has without it.
fn gather(schema: &Value, at: String, unseen: &mut Vec<String>) {
    let entries: Vec<(String, &Value)> = match schema {
        Value::Object(entries) => entries
            .iter()
            .map(|(key, held)| (key.clone(), held))
            .collect(),
        Value::Array(items) => (0..).map(|at: usize| at.to_string()).zip(items).collect(),
        _ => return,
    };
    for (key, held) in entries {
        let without = held.get("default").filter(|without| !without.is_null());
        if SchemaMark::Part.is_on(held)
            && let Some(without) = without
            && SchemaMark::Start.on(held).unwrap_or(without) == without
        {
            unseen.push(format!("{at}/{key} is given as {without}"));
        }
        gather(held, format!("{at}/{key}"), unseen);
    }
}
