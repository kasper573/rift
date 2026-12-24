//! What is kept of the rows of a thing by where they stand, moved along with each row as the
//! thing changes: by an act on its page, an undo or another program.

use std::collections::{HashMap, HashSet};

use engine::core::content::locate;
use serde_json::Value;

/// The things whose pages were drawn, each as it stood then.
#[derive(Default)]
pub(super) struct FollowedRows {
    seen: HashMap<String, SeenThing>,
    /// The rows an act in hand adds open, by their places once it is made.
    opening: Vec<(String, String)>,
}

struct SeenThing {
    revision: u64,
    value: Value,
}

impl FollowedRows {
    /// Has the row at `place` of the thing at `key` open once the act that adds it is made.
    pub fn open_added(&mut self, key: &str, place: &str) {
        self.opening.push((key.to_owned(), place.to_owned()));
    }

    /// Has each of `kept`, places of the thing at `key` after its key, go where its row stands in
    /// `now`, the thing as the files at `revision` have it. Answers the rows that act added open.
    pub fn follow(
        &mut self,
        (key, now): (&str, &Value),
        revision: u64,
        kept: [&mut HashSet<String>; 2],
    ) -> Vec<String> {
        let opening = std::mem::take(&mut self.opening);
        let seen = self.seen.get_mut(key);
        if seen.as_ref().is_some_and(|seen| seen.revision == revision) {
            return Vec::new();
        }
        let was = seen.map(|seen| {
            seen.revision = revision;
            (seen.value != *now).then(|| std::mem::replace(&mut seen.value, now.clone()))
        });
        let Some(was) = was else {
            let value = now.clone();
            let seen = SeenThing { revision, value };
            self.seen.insert(key.to_owned(), seen);
            return Vec::new();
        };
        let Some(was) = was else {
            return Vec::new();
        };
        for places in kept {
            *places = std::mem::take(places)
                .into_iter()
                .filter_map(|place| {
                    let within = place.strip_prefix(key).filter(|at| at.starts_with('/'));
                    match within {
                        Some(within) => Some(format!("{key}{}", place_now(&was, now, within)?)),
                        None => Some(place),
                    }
                })
                .collect();
        }
        let added = opening.into_iter().filter(|(thing, _)| thing == key);
        added.map(|(_, place)| place).collect()
    }
}

/// Where what stood at `place` of `was` stands in `now`: none where its row is gone.
fn place_now(was: &Value, now: &Value, place: &str) -> Option<String> {
    let mut stands = String::new();
    let (mut old, mut new) = (was, now);
    let mut rest = place;
    while let Some(part) = rest.strip_prefix('/') {
        let end = part.find('/').unwrap_or(part.len());
        let name = locate::unescape(&part[..end]);
        rest = &part[end..];
        let held = match old {
            Value::Array(rows) => name.parse().ok().and_then(|at: usize| rows.get(at)),
            Value::Object(fields) => fields.get(&name),
            _ => None,
        };
        let Some(held) = held else {
            return Some(place.to_owned());
        };
        let next = match (old, new) {
            (Value::Array(rows), Value::Array(there)) => {
                let at: usize = name.parse().ok()?;
                rows_now(rows, there)[at].map(|to| (to.to_string(), &there[to]))
            }
            (Value::Object(_), Value::Object(there)) => {
                let same = there.get(&name);
                same.map(|value| (locate::escape(&name), value))
            }
            _ => None,
        };
        match next {
            Some((name, value)) => {
                stands = format!("{stands}/{name}");
                new = value;
            }
            None => {
                stands = moved_to(was, now, held)?;
                new = now.pointer(&stands)?;
            }
        }
        old = held;
    }
    Some(stands)
}

/// Where each of `was` stands in `now`, two states of one list: as itself, or as the one most like
/// it of those that were not there before.
fn rows_now(was: &[Value], now: &[Value]) -> Vec<Option<usize>> {
    let same = was.iter().zip(now).take_while(|(a, b)| a == b).count();
    let ends = was[same..].iter().rev().zip(now[same..].iter().rev());
    let ends = ends.take_while(|(a, b)| a == b).count();
    let mut to: Vec<Option<usize>> = (0..was.len())
        .map(|at| match at {
            at if at < same => Some(at),
            at if at >= was.len() - ends => Some(at + now.len() - was.len()),
            _ => None,
        })
        .collect();
    let mut free: Vec<usize> = (same..now.len() - ends).collect();
    for at in same..was.len() - ends {
        if let Some(found) = free.iter().position(|to| now[*to] == was[at]) {
            to[at] = Some(free.remove(found));
        }
    }
    for at in same..was.len() - ends {
        if to[at].is_some() {
            continue;
        }
        let near = |to: &usize| {
            (
                alike(&was[at], &now[*to]),
                std::cmp::Reverse(to.abs_diff(at)),
            )
        };
        let best = (0..free.len()).max_by_key(|found| near(&free[*found]));
        to[at] = best.map(|found| free.remove(found));
    }
    to
}

/// How much of what `a` holds `b` holds too.
fn alike(a: &Value, b: &Value) -> usize {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .filter_map(|(name, held)| Some(alike(held, b.get(name)?)))
            .sum(),
        (Value::Array(a), Value::Array(b)) => a.iter().zip(b).map(|(a, b)| alike(a, b)).sum(),
        (a, b) => usize::from(a == b),
    }
}

/// Where `row`, gone from its place in `was`, was put in `now`.
fn moved_to(was: &Value, now: &Value, row: &Value) -> Option<String> {
    fn places(value: &Value, row: &Value, at: &str, found: &mut Vec<String>) {
        if value == row {
            found.push(at.to_owned());
            return;
        }
        match value {
            Value::Array(rows) => {
                for (index, held) in rows.iter().enumerate() {
                    places(held, row, &format!("{at}/{index}"), found);
                }
            }
            Value::Object(fields) => {
                for (name, held) in fields {
                    places(held, row, &format!("{at}/{}", locate::escape(name)), found);
                }
            }
            _ => {}
        }
    }
    if !row.is_object() && !row.is_array() {
        return None;
    }
    let (mut before, mut after) = (Vec::new(), Vec::new());
    places(was, row, "", &mut before);
    places(now, row, "", &mut after);
    // One of several alike can't be told from the others.
    match (&before[..], &mut after[..]) {
        ([_], [one]) => Some(std::mem::take(one)),
        _ => None,
    }
}
