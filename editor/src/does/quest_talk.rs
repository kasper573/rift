//! A quest put into someone's talk: ordinary steps that offer it and take it back, written where
//! the person's talk has room for them, with no trace of where they came from.

use std::sync::Arc;

use engine::core::content::{ContentFile, locate};
use engine::systems::npc::NpcDef;
use engine::systems::quest::QuestDef;
use serde_json::{Map, Value};

use super::formula::{self, Names};
use super::row;
use super::{Held, Parts, held, keyed, shape_of};
use crate::project::{ContentEdit, Project};
use crate::schema::{self, SchemaKind};

/// What of a quest is put into a talk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuestTalk {
    /// Offering it, taking it back, and what is said once it is done.
    Whole,
    /// Taking it back alone.
    HandIn,
}

/// The quest a talk is written for: its file, its name, and whether it is done again each day.
pub struct TalkedQuest<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub daily: bool,
}

/// Writes into `edit` `part` of the quest at `quest` in the talk of the creature at `person`.
pub(crate) fn write(
    project: &Project,
    edit: &mut ContentEdit,
    (quest, person): (&str, &str),
    part: QuestTalk,
) -> Result<(), String> {
    let read = project
        .read::<QuestDef>(quest)
        .map_err(|_| "the quest doesn't read yet")?;
    let talks = project
        .laid_json(person)
        .ok_or("the creature doesn't read")?;
    let mut talks = Arc::unwrap_or_clone(talks);
    let things = |table: &str| project.names_of(table);
    let names = Names {
        things: &things,
        kept: None,
        inputs: Vec::new(),
        times: Vec::new(),
        known: row::Known::BOTH,
    };
    let talked = TalkedQuest {
        path: quest,
        name: &read.name,
        daily: read.daily,
    };
    let root = schema::of_type::<NpcDef>();
    put(root, &mut talks, &talked, part, &names, |rows| {
        super::usual_values(project, root, NpcDef::TABLE, rows, row::TALK)
    })
    .ok_or("their talk has no room for it")?;
    edit.write_laid(project, person, &talks);
    Ok(())
}

/// Puts `part` of `quest` into the talk of `person`, a creature as its file holds it and `root`
/// describes it: a talk of its own where the person has none, one more answer on top where their
/// talk has answers, an answer under their last line where it has lines alone, and at its end
/// where it says nothing. A talk of its own begins with what `usual` gives a talk beside its
/// steps, by the shape of a list's rows. Returns where it was put.
pub fn put(
    root: &Value,
    person: &mut Value,
    quest: &TalkedQuest,
    part: QuestTalk,
    names: &Names,
    usual: impl FnOnce(&Value) -> Map<String, Value>,
) -> Option<String> {
    let parts = Parts::of(root, schema::resolve(root, root));
    let (headings, headings_shape) = parts.headings?;
    let SchemaKind::Array(heading_rows) =
        schema::kind(root, schema::non_null(root, headings_shape))
    else {
        return None;
    };
    let talk_shape = shape_of(root, heading_rows, row::TALK)?;
    let (list, rows) = steps_field(root, talk_shape, None)?;
    let making = Making { root, rows, names };
    let steps = making.steps(quest, part)?;
    let held_by = person.as_object_mut()?;
    let does = held_by
        .entry(headings.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()?;
    let talk = does
        .iter()
        .position(|heading| keyed(heading).is_some_and(|(word, _)| word == row::TALK));
    let at = format!("/{}", locate::escape(headings));
    let Some(talk) = talk else {
        let mut body = usual(heading_rows);
        body.insert(list.clone(), Value::Array(steps));
        does.push(one_key(row::TALK, Value::Object(body)));
        return Some(format!("{at}/{}", does.len() - 1));
    };
    let lines = does[talk]
        .get_mut(row::TALK)?
        .as_object_mut()?
        .entry(list.clone())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()?;
    let at = format!("{at}/{talk}/{}/{}", row::TALK, locate::escape(list));
    let is =
        |word: &'static str| move |row: &Value| keyed(row).is_some_and(|(held, _)| held == word);
    if let Some(answers) = lines.iter().position(is(row::ANSWERS)) {
        let answer = making.answer(quest, steps)?;
        lines[answers]
            .get_mut(row::ANSWERS)?
            .as_array_mut()?
            .insert(0, answer);
        return Some(format!("{at}/{answers}/{}/0", row::ANSWERS));
    }
    let Some(last) = lines.iter().rposition(is(row::SAYS)) else {
        let end = lines.len();
        lines.extend(steps);
        return Some(format!("{at}/{end}"));
    };
    // A line that steps follow at once is gone before anyone reads it, so what comes under a
    // line is an answer to it.
    let answers = Value::Array(vec![making.answer(quest, steps)?]);
    lines.insert(last + 1, one_key(row::ANSWERS, answers));
    Some(format!("{at}/{}/{}/0", last + 1, row::ANSWERS))
}

fn one_key(word: &str, body: Value) -> Value {
    let mut row = Map::new();
    row.insert(word.to_owned(), body);
    Value::Object(row)
}

/// The field of `shape` that holds a list of steps, with the shape of its rows: the one headed
/// `headed` in its step, or the one with no heading.
fn steps_field<'a>(
    root: &'a Value,
    shape: &'a Value,
    headed: Option<(&str, bool)>,
) -> Option<(&'a String, &'a Value)> {
    schema::properties(schema::non_null(root, shape))
        .into_iter()
        .find_map(|(name, field)| match (held(root, field), headed) {
            (Held::Steps(rows), None) => Some((name, rows)),
            (Held::Steps(rows), Some((word, wanted)))
                if row::list_heading(word, name).is_some() == wanted =>
            {
                Some((name, rows))
            }
            _ => None,
        })
}

/// Makes steps of the shapes `rows` describes.
struct Making<'a> {
    root: &'a Value,
    rows: &'a Value,
    names: &'a Names<'a>,
}

impl Making<'_> {
    /// A fresh step written with `word`: what it holds, and the shape of that.
    fn fresh(&self, word: &str) -> Option<(Map<String, Value>, &Value)> {
        let shape = shape_of(self.root, self.rows, word)?;
        let body: Value = serde_json::from_str(row::step_said(word)?.starts).ok()?;
        Some((
            body.as_object()?.clone(),
            schema::non_null(self.root, shape),
        ))
    }

    /// A line still to be written.
    fn line(&self) -> Option<Value> {
        let (body, _) = self.fresh(row::SAYS)?;
        Some(one_key(row::SAYS, Value::Object(body)))
    }

    /// The step `word` about the quest, with `declined` done where it doesn't come off.
    fn about(&self, word: &str, quest: &TalkedQuest, declined: Vec<Value>) -> Option<Value> {
        let (mut body, shape) = self.fresh(word)?;
        for (name, field) in schema::properties(shape) {
            let held_shape = schema::non_null(self.root, field);
            if schema::table_of(held_shape) == Some(QuestDef::TABLE) {
                body.insert(name.clone(), Value::String(quest.path.to_owned()));
            } else if matches!(held(self.root, field), Held::Else(_)) {
                body.insert(name.clone(), Value::Array(declined.clone()));
            }
        }
        Some(one_key(word, Value::Object(body)))
    }

    fn stands(&self, quest: &TalkedQuest, how: &str) -> Option<Value> {
        let line = format!("quest(them, \"{}\") is {how}", quest.path);
        formula::read(&line, self.names).ok()
    }

    /// `then` while `holds`, and `otherwise` while it doesn't.
    fn when(&self, holds: Value, then: Vec<Value>, otherwise: Option<Vec<Value>>) -> Option<Value> {
        let word = row::BRANCHES_ON;
        let (mut body, shape) = self.fresh(word)?;
        let condition = schema::properties(shape)
            .into_iter()
            .find(|(_, field)| matches!(held(self.root, field), Held::Formula))?;
        body.insert(condition.0.clone(), holds);
        let (main, _) = steps_field(self.root, shape, Some((word, false)))?;
        body.insert(main.clone(), Value::Array(then));
        if let Some(otherwise) = otherwise {
            let (other, _) = steps_field(self.root, shape, Some((word, true)))?;
            body.insert(other.clone(), Value::Array(otherwise));
        }
        Some(one_key(word, Value::Object(body)))
    }

    fn steps(&self, quest: &TalkedQuest, part: QuestTalk) -> Option<Vec<Value>> {
        let taking = vec![
            self.line()?,
            self.about(row::HANDS_IN, quest, vec![self.line()?])?,
            self.line()?,
        ];
        let on_it = self.stands(quest, "on it")?;
        if part == QuestTalk::HandIn {
            return Some(vec![self.when(on_it, taking, None)?]);
        }
        let done = self.stands(
            quest,
            if quest.daily {
                "done for today"
            } else {
                "done"
            },
        )?;
        let offering = vec![
            self.line()?,
            self.about(row::OFFERS, quest, vec![self.line()?])?,
            self.line()?,
        ];
        let after = self.when(done, vec![self.line()?], Some(offering))?;
        Some(vec![self.when(on_it, taking, Some(vec![after]))?])
    }

    /// An answer named after the quest, said until the quest is done, that leads to `steps`.
    fn answer(&self, quest: &TalkedQuest, steps: Vec<Value>) -> Option<Value> {
        let shape = shape_of(self.root, self.rows, row::ANSWERS)?;
        let SchemaKind::Array(items) = schema::kind(self.root, schema::non_null(self.root, shape))
        else {
            return None;
        };
        let items = schema::resolve(self.root, items);
        let mut answer = Map::new();
        let not_done = format!("not (quest(them, \"{}\") is done)", quest.path);
        let mut asked = false;
        for (name, field) in schema::properties(items) {
            let held_shape = schema::non_null(self.root, field);
            match held(self.root, field) {
                Held::Steps(_) => {
                    answer.insert(name.clone(), Value::Array(steps.clone()));
                }
                Held::Formula if !asked => {
                    asked = true;
                    answer.insert(name.clone(), formula::read(&not_done, self.names).ok()?);
                }
                _ if schema::is_words(held_shape) => {
                    answer.insert(name.clone(), Value::String(quest.name.to_owned()));
                }
                _ => {}
            }
        }
        Some(Value::Object(answer))
    }
}
