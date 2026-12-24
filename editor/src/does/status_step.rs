//! A status given or taken off by the use of a skill or an item, written into that thing from the
//! status's own page: the same step the thing's page would have there.

use std::sync::Arc;

use engine::core::content::{ContentFile, table_of};
use engine::core::script::{Behaviour, Formula};
use engine::core::units::Seconds;
use engine::field_name;
use engine::systems::item::ItemDef;
use engine::systems::skill::SkillDef;
use serde_json::{Map, Value};

use super::menu::{fresh_heading, fresh_step};
use super::{Held, Parts, held, keyed, row, shape_of};
use crate::project::{ContentEdit, Project};
use crate::schema::{self, SchemaKind};

/// What is done with a status as a thing is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StatusStep {
    Gives,
    TakesOff,
}

/// How long a status is given for, by a step that gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GivenFor {
    Unsaid,
    For(Seconds),
    /// Until something ends it, or as long as a formula says.
    Otherwise,
}

/// What is done to the step.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StepChange {
    Put(Option<Seconds>),
    TakeOut,
}

impl StatusStep {
    /// The word of the step, and where the step names the status.
    fn written(self) -> (&'static str, &'static [&'static str]) {
        match self {
            StatusStep::Gives => (row::GIVES.0, &[row::GIVES.1]),
            StatusStep::TakesOff => (row::TAKES_OFF.0, &[row::TAKES_OFF.1, row::TAKES_OFF.2]),
        }
    }

    /// What such a step holds the field in that names the status, from the word of the step on.
    pub fn names_within(self) -> String {
        let (word, names) = self.written();
        let around = names.split_last().map_or(&[][..], |(_, around)| around);
        let within: Vec<&str> = [word].iter().chain(around).copied().collect();
        within.join("/")
    }

    fn fresh(self, status: &str) -> Option<Value> {
        let (word, names) = self.written();
        let mut step = fresh_step(word)?;
        let mut held_by = step.get_mut(word)?;
        let (last, around) = names.split_last()?;
        for name in around {
            held_by = held_by
                .as_object_mut()?
                .entry(*name)
                .or_insert_with(|| Value::Object(Map::new()));
        }
        let status = Value::String(status.to_owned());
        held_by.as_object_mut()?.insert((*last).to_owned(), status);
        Some(step)
    }

    fn is_about(self, step: &Value, status: &str) -> bool {
        let (word, names) = self.written();
        let named = names
            .iter()
            .try_fold(step.get(word), |held, name| Some(held?.get(*name)))
            .flatten();
        named.and_then(Value::as_str) == Some(status)
    }

    /// How long the last step of the use of the thing at `other` that is about `status` gives it
    /// for: none where no step is.
    pub fn held(self, project: &Project, status: &str, other: &str) -> Option<GivenFor> {
        let laid = project.laid_json(other)?;
        let steps_in = used_steps(other)?;
        let headings = laid.get(field_name!(Behaviour, does))?.as_array()?;
        let used = headings.iter().filter_map(|heading| {
            let (word, body) = keyed(heading)?;
            (word == row::USED).then(|| body.get(&steps_in)?.as_array())?
        });
        let step = used
            .flatten()
            .rfind(|step| self.is_about(step, status))?
            .get(self.written().0)?;
        Some(match step.get(row::GIVES.2) {
            None => GivenFor::Unsaid,
            Some(lasts) => match lasts.as_f64() {
                Some(seconds) => GivenFor::For(Seconds(seconds as f32)),
                None => GivenFor::Otherwise,
            },
        })
    }

    /// Writes into `edit` the thing at `other` as `change` leaves the step of its use that is
    /// about `status`.
    pub fn write(
        self,
        project: &Project,
        edit: &mut ContentEdit,
        (status, other): (&str, &str),
        change: StepChange,
    ) -> Result<(), String> {
        let laid = project.laid_json(other).ok_or("it doesn't read")?;
        let mut thing = Arc::unwrap_or_clone(laid);
        self.changed(&mut thing, (status, other), change)
            .ok_or("what it does has no room for it")?;
        edit.write_laid(project, other, &thing);
        Ok(())
    }

    fn changed(
        self,
        thing: &mut Value,
        (status, other): (&str, &str),
        change: StepChange,
    ) -> Option<()> {
        let steps_in = used_steps(other)?;
        let held_by = thing.as_object_mut()?;
        let does = held_by
            .entry(field_name!(Behaviour, does))
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()?;
        let is_used = |heading: &Value| keyed(heading).is_some_and(|(word, _)| word == row::USED);
        let holds = |heading: &Value| {
            let steps = heading.get(row::USED).and_then(|body| body.get(&steps_in));
            let mut steps = steps.and_then(Value::as_array).into_iter().flatten();
            steps.any(|step| self.is_about(step, status))
        };
        let at = does.iter().rposition(holds);
        let at = match (at.or_else(|| does.iter().position(is_used)), change) {
            (Some(at), _) => at,
            (None, StepChange::Put(_)) => {
                does.push(fresh_heading(row::USED)?);
                does.len() - 1
            }
            (None, StepChange::TakeOut) => return Some(()),
        };
        let steps = does[at]
            .get_mut(row::USED)?
            .as_object_mut()?
            .entry(steps_in)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()?;
        let known = steps.iter().rposition(|step| self.is_about(step, status));
        match change {
            StepChange::Put(lasts) => {
                let known = match known {
                    Some(known) => known,
                    None => {
                        steps.push(self.fresh(status)?);
                        steps.len() - 1
                    }
                };
                if self == StatusStep::Gives {
                    let step = steps[known].get_mut(self.written().0)?.as_object_mut()?;
                    match lasts {
                        Some(lasts) => {
                            step.insert(row::GIVES.2.to_owned(), seconds_written(lasts)?);
                        }
                        None => {
                            step.remove(row::GIVES.2);
                        }
                    }
                }
            }
            StepChange::TakeOut => {
                if let Some(known) = known {
                    steps.remove(known);
                }
                if steps.is_empty() {
                    does.remove(at);
                }
                if does.is_empty() {
                    held_by.remove(field_name!(Behaviour, does));
                }
            }
        }
        Some(())
    }
}

/// The seconds as they are typed, which their nearest number of twice the digits is not.
fn seconds_written(seconds: Seconds) -> Option<Value> {
    let typed: f64 = seconds.0.to_string().parse().ok()?;
    let formula = if typed.fract() == 0.0 {
        Formula::Whole(typed as i64)
    } else {
        Formula::Number(typed)
    };
    serde_json::to_value(formula).ok()
}

/// The field of *when used* on the thing at `other` that holds its steps.
fn used_steps(other: &str) -> Option<String> {
    let root = match table_of(other)? {
        SkillDef::TABLE => schema::of_type::<SkillDef>(),
        ItemDef::TABLE => schema::of_type::<ItemDef>(),
        _ => return None,
    };
    let (_, headings) = Parts::of(root, schema::resolve(root, root)).headings?;
    let SchemaKind::Array(rows) = schema::kind(root, schema::non_null(root, headings)) else {
        return None;
    };
    let used = schema::non_null(root, shape_of(root, rows, row::USED)?);
    let mut fields = schema::properties(used).into_iter();
    fields
        .find_map(|(name, field)| matches!(held(root, field), Held::Steps(_)).then(|| name.clone()))
}
