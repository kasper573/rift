//! How numbers and lists read in a line of text.

use std::fmt::Display;
use std::str::FromStr;

pub fn plural<N: PartialEq + From<u8>>(count: N) -> &'static str {
    if count == N::from(1) { "" } else { "s" }
}

/// `count` of `noun`, the noun in the plural unless there is one.
pub fn counted<N: Display + PartialEq + From<u8>>(count: N, noun: &str) -> String {
    let shown = count.to_string();
    if count == N::from(1) {
        format!("{shown} {noun}")
    } else {
        format!("{shown} {}", several(noun))
    }
}

/// `noun` for several of them: *categories* of *category*.
pub fn several(noun: &str) -> String {
    if let Some((head, rest)) = noun.split_once(" of ") {
        return format!("{} of {rest}", several(head));
    }
    let ends = |end: &str| noun.ends_with(end);
    if let Some(stem) = noun.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'i', 'o', 'u'])
    {
        format!("{stem}ies")
    } else if ends("s") || ends("x") || ends("ch") || ends("sh") {
        format!("{noun}es")
    } else {
        format!("{noun}s")
    }
}

/// `number` in figures as its file writes it: every digit it has, none rounded away, and a whole
/// one without decimals. A number written as JSON says itself otherwise (*20.0*), so it is read
/// as a number first.
pub fn figure<N: Display + Into<f64>>(number: N) -> String {
    number.to_string()
}

/// `number` as a line of text shows it: one below nothing after a true minus sign, where a file
/// writes a hyphen.
pub fn with_minus(number: impl Display) -> String {
    number.to_string().replace('-', "−")
}

/// `number` as [`with_minus`] writes it, its whole part in thousands: *10,000*.
pub fn grouped(number: impl Display) -> String {
    let text = with_minus(number);
    let from = text.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
    let whole = text[from..].split('.').next().unwrap_or_default().len();
    let mut out = String::new();
    for (at, c) in text.char_indices() {
        let left = (from + whole).saturating_sub(at);
        if at > from && left > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The number `typed` means, its minus a hyphen or a true minus sign.
pub fn read_number<N: FromStr>(typed: &str) -> Option<N> {
    typed.trim().replace('−', "-").parse().ok()
}

/// `count` as a word of a sentence: *five*, and numerals past ten.
pub fn number(count: usize) -> String {
    let small = [
        "none", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    small
        .get(count)
        .map_or_else(|| thousands(count), |word| (*word).to_owned())
}

/// What one of `plural` is called: *skill* of *skills*.
pub fn singular(plural: &str) -> String {
    if let Some(stem) = plural.strip_suffix("ies") {
        return format!("{stem}y");
    }
    let hissed = ["ches", "shes", "sses", "xes"]
        .iter()
        .any(|ending| plural.ends_with(ending));
    let ending = if hissed { "es" } else { "s" };
    plural.strip_suffix(ending).unwrap_or(plural).to_owned()
}

/// `words` with a capital first.
pub fn capitalised(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

pub fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

pub fn join_and(items: &[String]) -> String {
    joined(items, "and")
}

pub fn join_or(items: &[String]) -> String {
    joined(items, "or")
}

fn joined(items: &[String], last_by: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} {last_by} {last}", head.join(", ")),
    }
}

pub fn thousands(n: usize) -> String {
    grouped(n)
}

/// The point of the compass a step `east` and `north` heads nearest to.
pub fn compass(east: f64, north: f64) -> &'static str {
    const POINTS: [&str; 8] = [
        "east",
        "north-east",
        "north",
        "north-west",
        "west",
        "south-west",
        "south",
        "south-east",
    ];
    let eighths = (north.atan2(east) / std::f64::consts::FRAC_PI_4).round() as i32;
    POINTS[eighths.rem_euclid(8) as usize]
}

/// `number` with its sign, a plus for a gain and a typographic minus for a loss, to hundredths.
pub fn signed(number: f64) -> String {
    let magnitude = (number.abs() * 100.0).round() / 100.0;
    let sign = if number < 0.0 { '−' } else { '+' };
    format!("{sign}{magnitude}")
}

/// `text` cut to `max` characters, an ellipsis ending what was cut.
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The time of day `unix_millis` after the epoch falls on in the user's own time zone.
pub fn clock(unix_millis: u64, with_seconds: bool) -> String {
    let format = if with_seconds { "%H:%M:%S" } else { "%H:%M" };
    i64::try_from(unix_millis)
        .ok()
        .and_then(|millis| jiff::Timestamp::from_millisecond(millis).ok())
        .map(|at| {
            at.to_zoned(jiff::tz::TimeZone::system())
                .strftime(format)
                .to_string()
        })
        .unwrap_or_default()
}

/// How long ago something was, in the largest unit that reads naturally.
pub fn ago(elapsed_seconds: f32) -> String {
    let seconds = elapsed_seconds.max(0.0) as u64;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    if seconds < 60 {
        "just now".to_owned()
    } else if minutes < 60 {
        format!("{minutes} min ago")
    } else if hours < 24 {
        format!("{hours} h ago")
    } else if days == 1 {
        "yesterday".to_owned()
    } else if days < 7 {
        format!("{days} days ago")
    } else if days < 14 {
        "last week".to_owned()
    } else if days < 31 {
        format!("{} weeks ago", days / 7)
    } else {
        format!("{} months ago", days / 30)
    }
}
