//! How what is typed is held against what the game holds: by words, whatever their case and their
//! accents, the start of a word before its inside.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// `text` without case or accents, as every text searched is kept and every word typed is read.
pub(super) fn folded(text: &str) -> String {
    text.chars().flat_map(folded_char).collect()
}

fn folded_char(letter: char) -> impl Iterator<Item = char> {
    letter
        .nfd()
        .filter(|part| !is_combining_mark(*part))
        .flat_map(char::to_lowercase)
        .collect::<Vec<char>>()
        .into_iter()
}

/// What was typed: its words, and all of it as one.
pub(super) struct Typed {
    pub words: Vec<String>,
    pub whole: String,
}

impl Typed {
    /// `text` as it is searched for: none where it holds no word.
    pub fn of(text: &str) -> Option<Typed> {
        let whole = folded(text.trim());
        let words: Vec<String> = whole.split_whitespace().map(str::to_owned).collect();
        (!words.is_empty()).then_some(Typed { words, whole })
    }
}

/// Where a word stands in a text it is found in, the better first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Found {
    Start,
    Inside,
}

/// Where `word` stands in `text`, both folded: at the start of one of its words if anywhere.
pub(super) fn find(text: &str, word: &str) -> Option<Found> {
    let mut letters = word.chars();
    match (letters.next(), letters.next()) {
        // Looked for as a letter, for which nothing of the word is worked out at every text.
        (Some(letter), None) => stands(text, text.match_indices(letter)),
        _ => stands(text, text.match_indices(word)),
    }
}

fn stands<'t>(text: &str, found: impl Iterator<Item = (usize, &'t str)>) -> Option<Found> {
    let mut at = found.peekable();
    at.peek()?;
    let starts = at.any(|(at, _)| starts_word(text, at));
    Some(if starts { Found::Start } else { Found::Inside })
}

fn starts_word(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(|before| !before.is_alphanumeric())
}

/// The least that is typed of a word that narrows by what a thing is, such as its kind: less
/// would be found in most of what there is.
const NARROWS: usize = 3;

/// Whether `word` is one, or the beginning, of the words of `label`, which tells what a thing is
/// rather than what it is called.
pub(super) fn narrows(label: &str, word: &str) -> bool {
    word.chars().count() >= NARROWS && find(label, word) == Some(Found::Start)
}

/// The stretches of `text` the typed `words` stand in, in order and apart: at the starts of its
/// words where a word stands at any.
pub(super) fn marks(text: &str, words: &[String]) -> Vec<Range<usize>> {
    let mut plain = String::new();
    // Where each byte of the folded text comes from.
    let mut from: Vec<Range<usize>> = Vec::new();
    for (at, letter) in text.char_indices() {
        for part in folded_char(letter) {
            plain.push(part);
            from.resize(plain.len(), at..at + letter.len_utf8());
        }
    }
    let mut marks: Vec<Range<usize>> = Vec::new();
    for word in words {
        let anywhere = find(&plain, word) != Some(Found::Start);
        marks.extend(
            plain
                .match_indices(word.as_str())
                .filter(|(at, _)| anywhere || starts_word(&plain, *at))
                .map(|(at, found)| from[at].start..from[at + found.len() - 1].end),
        );
    }
    marks.sort_by_key(|mark| mark.start);
    let mut apart: Vec<Range<usize>> = Vec::new();
    for mark in marks {
        match apart.last_mut() {
            Some(last) if mark.start <= last.end => last.end = last.end.max(mark.end),
            _ => apart.push(mark),
        }
    }
    apart
}
