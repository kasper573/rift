//! Finding things by what is typed of their names, which may be unfinished or mistyped: every
//! search and filter goes by this, so that they all find alike.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::ops::Range;

use frizbee::{CaseMatching, Config, Matcher, Pattern, Scoring};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// `text` without case or accents, as every text is searched and every word typed is read.
pub fn folded(text: &str) -> String {
    text.chars().flat_map(folded_char).collect()
}

/// What was typed: its words, and all of it as one.
pub struct Sought {
    pub words: Vec<SoughtWord>,
    pub whole: String,
}

impl Sought {
    pub fn of(typed: &str) -> Sought {
        let whole = folded(typed.trim());
        Sought {
            words: whole.split_whitespace().map(SoughtWord::of).collect(),
            whole,
        }
    }

    pub fn is_nothing(&self) -> bool {
        self.words.is_empty()
    }

    /// How near `name` is to what was typed: none where a word of that isn't in it.
    pub fn near(&self, name: &str) -> Option<Nearness> {
        let name = searched(name);
        let near: Option<Vec<Nearness>> = self.words.iter().map(|word| word.near(&name)).collect();
        near.map(|near| Nearness::all_of(&near))
    }

    /// How near what stands somewhere in `text`, sentences somebody reads, is to what was typed.
    pub fn near_in_text(&self, text: &str) -> Option<Nearness> {
        let text = searched(text);
        let words = self.words.iter();
        let near: Option<Vec<Nearness>> = words.map(|word| word.near_in_text(&text)).collect();
        near.map(|near| Nearness::all_of(&near))
    }

    /// The places of those of `names` that what was typed finds, the nearest first and the shorter
    /// first of those as near: all in their order where nothing was typed.
    pub fn best_first<N: AsRef<str>>(&self, names: impl IntoIterator<Item = N>) -> Vec<usize> {
        let mut found: Vec<(usize, Nearness, usize)> = names
            .into_iter()
            .enumerate()
            .filter_map(|(place, name)| {
                let name = name.as_ref();
                Some((place, self.near(name)?, name.chars().count()))
            })
            .collect();
        if !self.is_nothing() {
            let best = found.iter().map(|(_, near, _)| *near).max();
            found.retain(|(_, near, _)| best.is_some_and(|best| near.compares_to(best)));
            found.sort_by_key(|(_, near, length)| (Reverse(*near), *length));
        }
        found.into_iter().map(|(place, ..)| place).collect()
    }

    /// As [`Sought::best_first`], in the order `names` stand in.
    pub fn in_order<N: AsRef<str>>(&self, names: impl IntoIterator<Item = N>) -> Vec<usize> {
        let mut found = self.best_first(names);
        found.sort_unstable();
        found
    }

    /// The stretches of `text` that what was typed was found in, in order and apart.
    pub fn marks(&self, text: &str) -> Vec<Range<usize>> {
        let mut plain = String::new();
        // Where each letter of the searched text comes from.
        let mut from: Vec<Range<usize>> = Vec::new();
        for (at, letter) in text.char_indices() {
            for part in folded_char(letter) {
                plain.push(part);
                from.push(at..at + letter.len_utf8());
            }
        }
        let found = self.words.iter().flat_map(|word| word.letters_in(&plain));
        let mut marks: Vec<Range<usize>> = found
            .filter_map(|letter| from.get(letter).cloned())
            .collect();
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
}

/// One of the words typed.
pub struct SoughtWord {
    pub word: String,
    letters: u32,
    matcher: RefCell<Matcher>,
}

impl SoughtWord {
    fn of(word: &str) -> SoughtWord {
        let letters = word.chars().count();
        let slips = (letters / LETTERS_A_SLIP).min(MOST_SLIPS) as u16;
        let config = Config::default()
            .max_typos(Some(slips))
            .casing(CaseMatching::Ignore)
            .scoring(scoring());
        SoughtWord {
            word: word.to_owned(),
            letters: letters as u32,
            matcher: RefCell::new(Matcher::new(Pattern::from(word), &config)),
        }
    }

    /// How near the word is to what stands in `name`, which is folded or plain ASCII.
    pub fn near(&self, name: &str) -> Option<Nearness> {
        let found = self.matcher.borrow_mut().match_one(name, 0)?;
        let whole = self.letters * u32::from(scoring().match_score);
        let near = Nearness(u32::from(found.score) * Nearness::WHOLE.0 / whole.max(1));
        (near >= FARTHEST).then_some(near)
    }

    /// How near the word is to what stands in `text`, sentences somebody reads, which has most
    /// letters of any word somewhere.
    pub fn near_in_text(&self, text: &str) -> Option<Nearness> {
        self.near(text).filter(|near| *near >= FARTHEST_IN_TEXT)
    }

    /// The places of the letters of `text` the word was found by.
    fn letters_in(&self, text: &str) -> Vec<usize> {
        if self.near_in_text(text).is_none() {
            return Vec::new();
        }
        let found = self.matcher.borrow_mut().match_one_indices(text, 0);
        let letters = found.map_or_else(Vec::new, |found| found.indices);
        letters.into_iter().map(|letter| letter as usize).collect()
    }
}

/// How near something is to what was typed, more for the nearer: `WHOLE` for a name that has every
/// letter typed in a row, and more for one that begins with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Nearness(u32);

impl Nearness {
    pub const WHOLE: Nearness = Nearness(1000);

    /// How near all is of which the words are each as near as `words`.
    pub fn all_of(words: &[Nearness]) -> Nearness {
        let sum: u32 = words.iter().map(|near| near.0).sum();
        Nearness(sum / words.len().max(1) as u32)
    }

    /// Whether something this near is worth telling of beside the `best`.
    pub fn compares_to(self, best: Nearness) -> bool {
        self.0 * 10 >= best.min(Nearness::WHOLE).0 * 7
    }
}

/// The least near a word may be to a name, which is as far as two letters swapped in a word of four
/// are, and to somewhere in a text.
const FARTHEST: Nearness = Nearness(370);
const FARTHEST_IN_TEXT: Nearness = Nearness(700);

/// How many letters of a word one of them may be wrong of, and how many may be at most.
const LETTERS_A_SLIP: usize = 3;
const MOST_SLIPS: usize = 2;

/// A letter out of place costs more than the library has it, and a word's place in a name counts
/// nothing: else letters strewn over a long name come before the short name they were typed for.
fn scoring() -> Scoring {
    Scoring {
        gap_open_penalty: 12,
        gap_extend_penalty: 3,
        delimiter_bonus: 0,
        capitalization_bonus: 0,
        matching_case_bonus: 0,
        ..Scoring::default()
    }
}

fn searched(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(folded(text))
    }
}

fn folded_char(letter: char) -> impl Iterator<Item = char> {
    letter
        .nfd()
        .filter(|part| !is_combining_mark(*part))
        .flat_map(char::to_lowercase)
        .collect::<Vec<char>>()
        .into_iter()
}
