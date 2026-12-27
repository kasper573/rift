//! What stands on the line of an expression, piece by piece, before any of it is known to mean
//! something.

use std::ops::Range;

use winnow::ascii::multispace0;
use winnow::combinator::{alt, delimited, eof, fail, opt};
use winnow::stream::{Location, Stream};
use winnow::token::{one_of, take_while};
use winnow::{LocatingSlice, ModalResult, Parser};

use super::Wrong;
use super::words::{IS, NO, YES};

const OR: &str = "or";
const AND: &str = "and";
const NOT: &str = "not";
/// The words that join others, by which nothing else can go.
pub(super) const JOINING: [&str; 4] = [OR, AND, NOT, IS];

/// A stretch of a line and what was read there.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct At<T> {
    pub(super) node: T,
    pub(super) at: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Typed {
    Number(f64),
    Text(String),
    Name(String),
    Call(At<String>, Vec<Arg>),
    Not(Box<At<Typed>>),
    Minus(Box<At<Typed>>),
    Pair(&'static str, Box<At<Typed>>, Box<At<Typed>>),
    Is(Box<At<Typed>>, At<String>),
    Group(Box<At<Typed>>),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Arg {
    pub(super) key: Option<At<String>>,
    pub(super) value: At<Typed>,
}

type Line<'a> = LocatingSlice<&'a str>;

pub(super) fn parse(line: &str) -> Result<At<Typed>, Wrong> {
    let mut whole = (either, space, eof).map(|(typed, (), _)| typed);
    whole.parse(LocatingSlice::new(line)).map_err(|error| {
        let from = error.offset().min(line.len());
        let rest = &line[from..];
        let stretch = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(rest.len(), |(at, _)| at)
            .max(rest.chars().next().map_or(0, char::len_utf8));
        if rest.trim().is_empty() {
            let last = line.trim_end().len();
            Wrong {
                at: last.saturating_sub(1)..last.max(1).min(line.len()),
                said: "Something is missing at the end".to_owned(),
                nearest: None,
            }
        } else {
            Wrong {
                at: from..from + stretch,
                said: format!("{} doesn't fit here", &rest[..stretch]),
                nearest: None,
            }
        }
    })
}

fn space(line: &mut Line<'_>) -> ModalResult<()> {
    multispace0.void().parse_next(line)
}

fn name(line: &mut Line<'_>) -> ModalResult<At<String>> {
    space(line)?;
    let from = line.current_token_start();
    let word = (
        one_of(|c: char| c.is_alphabetic() || c == '_'),
        take_while(0.., |c: char| c.is_alphanumeric() || c == '_'),
    )
        .take()
        .parse_next(line)?;
    Ok(At {
        node: word.to_owned(),
        at: from..line.previous_token_end(),
    })
}

/// The word `word` and no other, nothing taken where another stands.
fn keyword(line: &mut Line<'_>, word: &str) -> ModalResult<Range<usize>> {
    let before = line.checkpoint();
    match name(line) {
        Ok(found) if found.node == word => Ok(found.at),
        _ => {
            line.reset(&before);
            fail.parse_next(line)
        }
    }
}

fn sign_among(line: &mut Line<'_>, signs: &[&'static str]) -> ModalResult<&'static str> {
    let before = line.checkpoint();
    space(line)?;
    let found: ModalResult<&str> = alt((
        alt(("==", "!=", "<=", ">=", "≤", "≥", "≠")),
        alt(("<", ">", "+", "-", "*", "/")),
    ))
    .parse_next(line);
    let written = found.ok().map(|sign| match sign {
        "≤" => "<=",
        "≥" => ">=",
        "≠" => "!=",
        sign => sign,
    });
    match written.and_then(|sign| signs.iter().find(|known| **known == sign)) {
        Some(sign) => Ok(*sign),
        None => {
            line.reset(&before);
            fail.parse_next(line)
        }
    }
}

fn pair(sign: &'static str, a: At<Typed>, b: At<Typed>) -> At<Typed> {
    At {
        at: a.at.start..b.at.end,
        node: Typed::Pair(sign, Box::new(a), Box::new(b)),
    }
}

fn either(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = both(line)?;
    while keyword(line, OR).is_ok() {
        left = pair("or", left, both(line)?);
    }
    Ok(left)
}

fn both(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = negated(line)?;
    while keyword(line, AND).is_ok() {
        left = pair("and", left, negated(line)?);
    }
    Ok(left)
}

fn negated(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    match keyword(line, NOT) {
        Ok(not) => {
            let of = negated(line)?;
            Ok(At {
                at: not.start..of.at.end,
                node: Typed::Not(Box::new(of)),
            })
        }
        Err(_) => compared(line),
    }
}

fn compared(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = summed(line)?;
    while let Ok(sign) = sign_among(line, &["==", "!=", "<=", ">=", "<", ">"]) {
        left = pair(sign, left, summed(line)?);
    }
    Ok(left)
}

fn summed(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = multiplied(line)?;
    while let Ok(sign) = sign_among(line, &["+", "-"]) {
        left = pair(sign, left, multiplied(line)?);
    }
    Ok(left)
}

fn multiplied(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = signed(line)?;
    while let Ok(sign) = sign_among(line, &["*", "/"]) {
        left = pair(sign, left, signed(line)?);
    }
    Ok(left)
}

fn signed(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let before = line.checkpoint();
    space(line)?;
    let from = line.current_token_start();
    let minus: ModalResult<char> = '-'.parse_next(line);
    if minus.is_err() {
        line.reset(&before);
        return said(line);
    }
    let of = signed(line)?;
    Ok(At {
        at: from..of.at.end,
        node: Typed::Minus(Box::new(of)),
    })
}

/// A value, and what it `is` where it says so.
fn said(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let subject = value(line)?;
    let Ok(is) = keyword(line, IS) else {
        return Ok(subject);
    };
    let mut words: Vec<At<String>> = Vec::new();
    loop {
        let before = line.checkpoint();
        match name(line) {
            Ok(word) if !["and", "or"].contains(&word.node.as_str()) => words.push(word),
            _ => {
                line.reset(&before);
                break;
            }
        }
    }
    let end = words.last().map_or(is.end, |last| last.at.end);
    let said = At {
        at: words
            .first()
            .map_or(is.clone(), |first| first.at.start..end),
        node: words
            .iter()
            .map(|word| word.node.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    };
    Ok(At {
        at: subject.at.start..end,
        node: Typed::Is(Box::new(subject), said),
    })
}

fn value(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    space(line)?;
    let from = line.current_token_start();
    let digits = (
        take_while(1.., |c: char| c.is_ascii_digit()),
        opt(('.', take_while(1.., |c: char| c.is_ascii_digit()))),
    )
        .take();
    let text = delimited('"', take_while(0.., |c: char| c != '"'), '"');
    let group = delimited('(', either, (space, ')'));
    let node = alt((
        digits.try_map(|digits: &str| digits.parse::<f64>().map(Typed::Number)),
        text.map(|text: &str| Typed::Text(text.to_owned())),
        group.map(|inner| Typed::Group(Box::new(inner))),
        named,
    ))
    .parse_next(line)?;
    Ok(At {
        node,
        at: from..line.previous_token_end(),
    })
}

/// A name, with what stands in its brackets where it has them.
fn named(line: &mut Line<'_>) -> ModalResult<Typed> {
    let word = name(line)?;
    let before = line.checkpoint();
    space(line)?;
    let opens: ModalResult<char> = '('.parse_next(line);
    if opens.is_err() {
        line.reset(&before);
        return Ok(Typed::Name(word.node));
    }
    let mut args = Vec::new();
    loop {
        space(line)?;
        let closes: ModalResult<char> = ')'.parse_next(line);
        if closes.is_ok() {
            break;
        }
        if !args.is_empty() {
            let _: char = ','.parse_next(line)?;
        }
        args.push(arg(line)?);
    }
    Ok(Typed::Call(word, args))
}

/// What stands between two commas: a value, or the name it goes by and then the value, with a
/// colon between the two or none.
fn arg(line: &mut Line<'_>) -> ModalResult<Arg> {
    let before = line.checkpoint();
    if let Ok(key) = name(line)
        && !["not", YES, NO].contains(&key.node.as_str())
    {
        let after = line.checkpoint();
        space(line)?;
        let colon: ModalResult<char> = ':'.parse_next(line);
        if colon.is_ok() {
            let value = either(line)?;
            return Ok(Arg {
                key: Some(key),
                value,
            });
        }
        let begins = line.chars().next();
        let goes_on = begins.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"');
        let joins = name(line).is_ok_and(|next| [IS, "and", "or"].contains(&next.node.as_str()));
        line.reset(&after);
        if goes_on && !joins {
            let value = either(line)?;
            return Ok(Arg {
                key: Some(key),
                value,
            });
        }
    }
    line.reset(&before);
    Ok(Arg {
        key: None,
        value: either(line)?,
    })
}
