//! What is kept of the rows of a thing by where they stand, moved along with each row as the
//! thing changes: by an act on its page, an undo or another program.

use std::borrow::Borrow;
use std::collections::HashMap;

use engine::core::content::locate;
use serde_json::Value;

use super::several::without_shape;

/// The things whose pages were drawn, each as it stood then.
#[derive(Default)]
pub(super) struct FollowedRows {
    seen: HashMap<String, SeenThing>,
    /// The rows an act in hand adds open, by their places once it is made.
    opening: Vec<(String, String)>,
}

struct SeenThing {
    /// None while it stands in no file.
    revision: Option<u64>,
    value: Value,
}

/// How a thing changed since it was drawn last.
pub(super) struct ThingChange {
    was: Value,
    now: Value,
    /// The rows the act that changed it added open.
    pub opened: Vec<String>,
}

impl FollowedRows {
    /// Has the row at `place` of the thing at `key` open once the act that adds it is made.
    pub fn open_added(&mut self, key: &str, place: &str) {
        self.opening.push((key.to_owned(), place.to_owned()));
    }

    /// How the thing at `key` changed since this was last asked: it is `now`, as the files at
    /// `revision` have it.
    pub fn follow<Held: Borrow<Value>>(
        &mut self,
        key: &str,
        revision: Option<u64>,
        now: impl FnOnce() -> Option<Held>,
    ) -> Option<ThingChange> {
        let opening = self.opening.extract_if(.., |(thing, _)| thing == key);
        let opened: Vec<String> = opening.map(|(_, place)| place).collect();
        let seen = self.seen.get_mut(key);
        if revision.is_some() && seen.as_ref().is_some_and(|seen| seen.revision == revision) {
            return None;
        }
        let now = now()?;
        let now = now.borrow();
        let Some(seen) = seen else {
            let value = now.clone();
            self.seen
                .insert(key.to_owned(), SeenThing { revision, value });
            return None;
        };
        seen.revision = revision;
        if seen.value == *now {
            return None;
        }
        Some(ThingChange {
            was: std::mem::replace(&mut seen.value, now.clone()),
            now: now.clone(),
            opened,
        })
    }

    /// Forgets how the thing at `key` was drawn, and what stands within it, as what was kept of
    /// them has gone where they stand now.
    pub fn forget(&mut self, key: &str) {
        let is_of = |seen: &str| {
            seen.strip_prefix(key)
                .is_some_and(|at| at.is_empty() || at.starts_with('/'))
        };
        self.seen.retain(|seen, _| !is_of(seen));
    }
}

impl ThingChange {
    /// Where what stood at `place` of the thing stands now: none where its row is gone.
    pub fn place_now(&self, place: &str) -> Option<String> {
        place_now(&self.was, &self.now, place, false)
    }

    /// The same, none also where its row may be gone: one of several alike was taken away, and
    /// which of them isn't told.
    pub fn sure_place_now(&self, place: &str) -> Option<String> {
        place_now(&self.was, &self.now, place, true)
    }
}

/// Where what stood at `place` of `was` stands in `now`: none where its row is gone, or where it is
/// to be `sure` and may be.
fn place_now(was: &Value, now: &Value, place: &str, sure: bool) -> Option<String> {
    let mut stands = String::new();
    // The same with which of its shapes the form says each value has.
    let mut shown = String::new();
    let (mut old, mut new) = (was, now);
    let mut rest = place;
    while let Some(part) = rest.strip_prefix('/') {
        let end = part.find('/').unwrap_or(part.len());
        let plain = without_shape(&part[..end]);
        let shape = &part[plain.len()..end];
        let name = locate::unescape(plain);
        let held = match old {
            Value::Array(rows) => name.parse().ok().and_then(|at: usize| rows.get(at)),
            Value::Object(fields) => fields.get(&name),
            _ => None,
        };
        let Some(held) = held else {
            return Some(format!("{shown}{rest}"));
        };
        rest = &part[end..];
        let next = match (old, new) {
            (Value::Array(rows), Value::Array(there)) => {
                let at: usize = name.parse().ok()?;
                if sure && is_one_of_fewer(rows, there, held) {
                    return None;
                }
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
                shown = format!("{shown}/{name}{shape}");
                new = value;
            }
            None => {
                stands = moved_to(was, now, held)?;
                shown = format!("{stands}{shape}");
                new = now.pointer(&stands)?;
            }
        }
        old = held;
    }
    Some(shown)
}

/// Whether `row`, one of `was`, is one of several alike of which `now` has fewer.
fn is_one_of_fewer(was: &[Value], now: &[Value], row: &Value) -> bool {
    let alike = |rows: &[Value]| rows.iter().filter(|other| *other == row).count();
    now.len() < was.len() && alike(was) > 1 && alike(now) < alike(was)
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
