//! What the trees of expressions come to by themselves, and trees made of others.

use serde_json::{Map, Value};

use super::words::{Form, Words};

/// The number `tree` comes to where every word of it is a number `known` knows or a sum of
/// such: none where it asks what only the running game can answer.
pub fn worked_out(tree: &Value, known: &dyn Fn(&Value) -> Option<f64>) -> Option<f64> {
    let words = Words::get();
    let held = match tree {
        Value::Number(number) => return number.as_f64(),
        Value::Object(held) => held,
        _ => return None,
    };
    let word = held.get(&words.tag)?.as_str()?;
    let of = |field: &str| worked_out(held.get(field)?, known);
    match words.shape(word)?.form {
        Form::Sign { a, b, .. } => {
            let (a, b) = (of(a)?, of(b)?);
            match word {
                "+" => Some(a + b),
                "-" => Some(a - b),
                "*" => Some(a * b),
                "/" if b != 0.0 => Some(a / b),
                _ => None,
            }
        }
        Form::Call { takes: [a, b], .. } if word == "min" => Some(of(a)?.min(of(b)?)),
        Form::Call { takes: [a, b], .. } if word == "max" => Some(of(a)?.max(of(b)?)),
        Form::Call {
            takes: [of_field], ..
        } if word == "round" => Some(of(of_field)?.round()),
        _ => known(tree),
    }
}

/// `share`, a number or a formula of a share, as one of percentages.
pub(crate) fn in_percent(share: &Value) -> Value {
    match share.as_f64() {
        // What a number loses to being counted in halves shows in no place a file has.
        Some(share) => number_value((share * HUNDRED * 1e9).round() / 1e9),
        None => by_hundred(share, "*", "/"),
    }
}

/// `percent`, a number or a formula of percentages, as one of a share.
pub(crate) fn as_share(percent: &Value) -> Value {
    match percent.as_f64() {
        Some(percent) => number_value(percent / HUNDRED),
        None => by_hundred(percent, "/", "*"),
    }
}

const HUNDRED: f64 = 100.0;

/// The formula `tree` with `sign` and a hundred after it, or without the hundred `undone` puts
/// there, so that one way after the other changes nothing.
fn by_hundred(tree: &Value, sign: &str, undone: &str) -> Value {
    let words = Words::get();
    let between = |sign: &str| match words.shape(sign)?.form {
        Form::Sign { a, b, .. } => Some((a, b)),
        _ => None,
    };
    let Value::Object(held) = tree else {
        return tree.clone();
    };
    if held.get(&words.tag).and_then(Value::as_str) == Some(undone)
        && let Some((first, second)) = between(undone)
        && held.get(second).and_then(Value::as_f64) == Some(HUNDRED)
        && let Some(within) = held.get(first)
    {
        return within.clone();
    }
    let Some((first, second)) = between(sign) else {
        return tree.clone();
    };
    let mut whole = Map::new();
    whole.insert(words.tag.clone(), Value::String(sign.to_owned()));
    whole.insert(first.to_owned(), tree.clone());
    whole.insert(second.to_owned(), number_value(HUNDRED));
    Value::Object(whole)
}

/// The word a formula's tree says its name in, and that name: `own` and which of its numbers.
pub fn word_of(tree: &Value) -> Option<(&str, Option<&str>)> {
    let words = Words::get();
    let held = tree.as_object()?;
    let word = held.get(&words.tag)?.as_str()?;
    let said = match words.shape(word)?.form {
        Form::Own { field } | Form::Stat { field } => held.get(field)?.as_str(),
        _ => None,
    };
    Some((word, said))
}

/// A result as a line shows it, to three decimals: it is worked out, no number of a file, and the
/// game counts in shorter numbers than the editor reads them as.
pub(crate) fn result_typed(number: f64) -> String {
    ui::words::figure((number * 1000.0).round() / 1000.0)
}

pub(crate) fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        Value::from(number as i64)
    } else {
        Value::from(number)
    }
}
