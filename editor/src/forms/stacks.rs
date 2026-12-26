//! Things with how many of each, said and read in a line: *2 Plank, 1 Coal*.

use serde_json::{Map, Value};

use super::{name_in, names_like, thing_called};
use crate::project::Project;
use crate::schema::StackShape;

/// `value`, a list of stacks as `shape` has them, in a line.
pub(crate) fn said(project: &Project, shape: &StackShape, value: &Value) -> String {
    let stacks = value.as_array().into_iter().flatten();
    let said = stacks.map(|stack| {
        let count = stack.get(shape.count).and_then(Value::as_u64).unwrap_or(1);
        let key = stack.get(shape.thing).and_then(Value::as_str);
        let name = key.map_or_else(|| "?".to_owned(), |key| name_in(project, shape.table, key));
        format!("{count} {name}")
    });
    said.collect::<Vec<_>>().join(", ")
}

/// The stacks `text` lists, one of each where it says no number.
pub(crate) fn read(project: &Project, shape: &StackShape, text: &str) -> Result<Value, String> {
    let mut stacks = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (count, name) = split(part);
        let key = thing_called(project, shape.table, name)
            .or_else(|| match names_like(project, shape.table, name).as_slice() {
                [(key, _)] => Some(key.clone()),
                _ => None,
            })
            .ok_or_else(|| format!("nothing here is called “{name}”"))?;
        if count == 0 {
            return Err(format!("0 {name}: leave it out instead"));
        }
        let mut stack = Map::new();
        stack.insert(shape.thing.to_owned(), Value::from(key));
        if count != 1 {
            stack.insert(shape.count.to_owned(), Value::from(count));
        }
        stacks.push(Value::Object(stack));
    }
    Ok(Value::Array(stacks))
}

/// How many `part` says and of what.
fn split(part: &str) -> (u64, &str) {
    let end = part
        .find(|sign: char| !sign.is_ascii_digit())
        .unwrap_or(part.len());
    let (digits, name) = part.split_at(end);
    match digits.parse() {
        Ok(count) => (count, name.trim_start().trim_start_matches("× ").trim()),
        Err(_) => (1, part),
    }
}
