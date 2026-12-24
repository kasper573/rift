//! What typing into a number's box makes of the number that stood there: `+5`, `-2`, `+20%` and
//! `*1.2` work on it, and `=-10` sets one below zero.

use ui::words;

/// The number `typed` stands for in a box that held `before`, rounded to the nearest whole one
/// where `whole`. None where it is no number.
pub fn number_typed(typed: &str, before: Option<f64>, whole: bool) -> Option<f64> {
    let typed = typed.trim().replace(',', ".");
    let before = before.unwrap_or_default();
    let mut signs = typed.chars();
    let number = match (signs.next()?, signs.as_str()) {
        ('=', number) => read(number)?,
        ('*' | '×', factor) => before * read(factor)?,
        ('/', share) => Some(read(share)?)
            .filter(|share| *share != 0.0)
            .map(|share| before / share)?,
        (sign @ ('+' | '-' | '−'), change) => {
            let change = match change.strip_suffix('%') {
                Some(share) => before.abs() * read(share)? / 100.0,
                None => read(change)?,
            };
            before + if sign == '+' { change } else { -change }
        }
        _ => {
            let number = read(&typed)?;
            if whole && number.fract() != 0.0 {
                return None;
            }
            number
        }
    };
    Some(if whole { number.round() } else { tidy(number) })
}

/// Whether `typed` works on the number that stands in a box rather than setting one.
pub fn is_relative(typed: &str) -> bool {
    typed.trim().starts_with(['+', '-', '−', '*', '×', '/'])
}

fn read(number: &str) -> Option<f64> {
    let number: f64 = number.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

/// `number` without the noise working on it leaves in its last digits.
pub(crate) fn tidy(number: f64) -> f64 {
    (number * 1e6).round() / 1e6
}

const TIMES: [(f64, &[&str]); 4] = [
    (86_400.0, &["days", "day", "d"]),
    (3_600.0, &["hours", "hour", "h"]),
    (60.0, &["minutes", "minute", "min"]),
    (1.0, &["seconds", "second", "s"]),
];

/// `seconds` as a designer says a long time, *7 days* or *12 h*: none for one under an hour, or one
/// that is no whole number of either.
pub fn long_time(seconds: f64) -> Option<String> {
    let whole = |of: f64| seconds >= of && seconds % of == 0.0;
    if whole(86_400.0) {
        let days = seconds / 86_400.0;
        return Some(match days {
            1.0 => "1 day".to_owned(),
            days => format!("{} days", words::figure(days)),
        });
    }
    whole(3_600.0).then(|| format!("{} h", words::figure(seconds / 3_600.0)))
}

/// The seconds `typed` says with the word for a time after the number, as `long_time` does.
pub fn time_typed(typed: &str) -> Option<f64> {
    let typed = typed.trim().replace(',', ".");
    let split = typed.find(|sign: char| !(sign.is_ascii_digit() || sign == '.'))?;
    let (number, unit) = typed.split_at(split);
    let unit = unit.trim().to_lowercase();
    let (seconds, _) = TIMES
        .iter()
        .find(|(_, words)| words.contains(&unit.as_str()))?;
    Some(read(number)? * seconds)
}
