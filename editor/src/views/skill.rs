//! A skill's page: its numbers rank by rank, and what each kind of skill has no use for.

use std::borrow::Cow;

use engine::core::content::ContentFile;
use engine::systems::skill::{AreaFrom, SkillArea, SkillDef, SkillTarget, SkillTypeDef};
use engine::{field, field_name, field_names};
use serde::Deserialize;
use serde_json::{Map, Value};
use ui::egui::Ui;

use crate::does::{self, DamageAtRanks};
use crate::forms::{
    self, FormChange, FormCx, LaidFields, NumberedAct, NumberedRow, NumberedTable, Numbers,
    PageTerms, Standing,
};
use crate::project::Project;
use crate::schema;

/// The numbers every skill's ranks are told with.
const ALWAYS: &[&str] = field_names!(SkillDef, power, mana, cooldown);

const PASSIVE: &str = "This skill is considered passive so its target property will be ignored. \
                       To make it an active skill, add \"When used\".";

pub(crate) fn terms_of(
    project: &Project,
    key: &str,
    skill: &Value,
    laid: Option<&LaidFields>,
) -> PageTerms {
    let of_area = [field!(SkillDef, area_from), field!(SkillDef, max_targets)];
    let from_base = laid.is_some_and(|laid| of_area.iter().any(|field| laid.is_of_base(field)));
    let mut terms = PageTerms {
        first: field_names!(SkillDef, name, icon, target, range, points, types),
        drawn: vec![(field_name!(SkillDef, points), ranks)],
        settles: (!from_base).then_some(only_with_area),
        ..PageTerms::default()
    };
    terms.hidden.extend(ALWAYS);
    if skill.pointer(field!(SkillDef, duration)).is_some() {
        terms.hidden.insert(field_name!(SkillDef, duration));
    }
    if skill.pointer(field!(SkillDef, area)).is_none() {
        terms.hidden.insert(field_name!(SkillDef, area_from));
        let most = field_name!(SkillDef, max_targets);
        terms.barred.insert(most, "only with an area".to_owned());
    }
    let by_rank = Numbers::of(skill.pointer(field!(SkillDef, range))).told_apart();
    if by_rank.is_some() {
        let said = "How far away what it is aimed at may be, rank by rank below";
        terms
            .said
            .insert(field_name!(SkillDef, range), said.to_owned());
    }
    if is_passive(project, key, skill) {
        terms.hidden.insert(field_name!(SkillDef, range));
        terms
            .said
            .insert(field_name!(SkillDef, target), PASSIVE.to_owned());
        for of_use in field_names!(SkillDef, area, use_time, uses_up, basic_attack) {
            let never = "a passive skill is never used".to_owned();
            terms.barred.insert(*of_use, never);
        }
    } else {
        terms.plain.push(field_name!(SkillDef, target));
        // A range it has no use for stays in sight, as that is where it is taken off.
        if from_user(skill) && skill.pointer(field!(SkillDef, range)).is_none() {
            terms.hidden.insert(field_name!(SkillDef, range));
        }
        if !lands_on_some(skill) {
            let aimed = "only where it is aimed at an enemy or an ally".to_owned();
            terms.barred.insert(field_name!(SkillDef, area), aimed);
        }
    }
    if project.names_of(SkillTypeDef::TABLE).is_empty() {
        terms.said.insert(
            field_name!(SkillDef, types),
            "The game has no skill types yet".to_owned(),
        );
    }
    terms
}

/// Whether the skill is aimed at those an area could hold.
fn lands_on_some(skill: &Value) -> bool {
    let target = skill.pointer(field!(SkillDef, target));
    let target = target.and_then(|target| SkillTarget::deserialize(target).ok());
    matches!(target, Some(SkillTarget::Enemy | SkillTarget::Ally))
}

/// Whether the skill starts where its user stands, so nothing it is aimed at has a distance.
fn from_user(skill: &Value) -> bool {
    let target = skill.pointer(field!(SkillDef, target));
    let target = target.and_then(|target| SkillTarget::deserialize(target).ok());
    let from = skill.pointer(field!(SkillDef, area_from));
    let from = from.and_then(|from| AreaFrom::deserialize(from).ok());
    target == Some(SkillTarget::User) || from == Some(AreaFrom::User)
}

/// Takes off what tells of an area once the skill has none.
fn only_with_area(_: &Project, skill: &mut Value) {
    if skill.pointer(field!(SkillDef, area)).is_none()
        && let Some(skill) = skill.as_object_mut()
    {
        for of_area in field_names!(SkillDef, area_from, max_targets) {
            skill.remove(*of_area);
        }
    }
}

/// Whether nothing the skill at `key` does answers its use, so it holds by being known.
pub(crate) fn is_passive(project: &Project, key: &str, skill: &Value) -> bool {
    let does = field_names!(SkillDef, while_active, does, routines)
        .iter()
        .filter_map(|list| skill.get(*list).and_then(Value::as_array))
        .any(|held| !held.is_empty());
    let content = project.content.as_ref();
    does && content.is_some_and(|content| {
        let skill = content.by_path::<SkillDef>(key);
        skill.is_some_and(|skill| skill.is_passive(content))
    })
}

/// The table of ranks: what each costs, and every number that may differ by them.
fn ranks(ui: &mut Ui, cx: &mut FormCx, skill: &mut Map<String, Value>) -> FormChange {
    let passive = is_passive(
        cx.project,
        cx.row_key.as_deref().unwrap_or_default(),
        &Value::Object(skill.clone()),
    );
    let steps = Numbers::of(skill.get(&field!(SkillDef, points)[1..]))
        .len()
        .max(1);
    let mut held = Held::of(cx, skill, passive);
    forms::headed(ui, cx, "Ranks");
    let mut rows: Vec<NumberedRow> = held.iter().map(|held| held.row(cx, skill)).collect();
    let laid = Value::Object(skill.clone());
    let damage = does::damage_at_ranks(cx, &laid, steps);
    let one_line = damage.len() == 1;
    for DamageAtRanks {
        at,
        said,
        steps: of,
        results,
    } in damage
    {
        let from = match of {
            1 => "the damage step".to_owned(),
            of => format!("each of the {of} damage steps"),
        };
        rows.push(NumberedRow {
            label: "Damage".to_owned(),
            about: Some(format!("Worked out from {from}: it can't be typed here.")),
            follows: (!one_line).then_some(said),
            of: Value::Null,
            at,
            held: Numbers::of(Some(&Value::from(results))),
            apart: true,
            may_go: false,
            stands: Standing::Set { off: false },
            beside: None,
            worked_out: true,
        });
    }
    let table = NumberedTable {
        step: "rank",
        steps,
        fixed: None,
    };
    let shown = table.show(ui, cx, &mut rows);
    let mut changed = shown.changed;
    if let Some(row) = shown.row {
        held[row].write(skill, rows[row].held.told(rows[row].apart));
    }
    match shown.act {
        Some(NumberedAct::AddStep) => {
            for (held, row) in held.iter_mut().zip(&mut rows) {
                if held.is_each(row) {
                    row.held.add_step(steps);
                    held.write(skill, row.held.told(row.apart));
                }
            }
            changed = FormChange::at(field!(SkillDef, points));
        }
        Some(NumberedAct::RemoveStep(step)) => {
            for (held, row) in held.iter_mut().zip(&mut rows) {
                if held.is_each(row) {
                    row.held.remove_step(step, steps);
                    held.write(skill, row.held.told(row.apart));
                }
            }
            changed = FormChange::at(field!(SkillDef, points));
        }
        Some(NumberedAct::Back(row)) => cx.back_to_inherited(&held[row].at),
        Some(NumberedAct::RemoveRow(row)) => {
            let first = rows[row].held.at(0).cloned().unwrap_or(Value::Null);
            let one = if held[row].stays { first } else { Value::Null };
            held[row].write(skill, one);
            changed = FormChange::at(&held[row].at);
        }
        None => {}
    }
    changed |= more_rows(ui, cx, skill, steps, passive);
    ui.add_space(4.0);
    changed
}

/// A number of the skill the table shows, by where the skill holds it.
struct Held {
    at: String,
    label: Option<&'static str>,
    apart: bool,
    may_go: bool,
    /// Whether taking its row off leaves one number for every rank, as what holds it can't be
    /// without.
    stays: bool,
}

impl Held {
    fn of(cx: &FormCx, skill: &Map<String, Value>, passive: bool) -> Vec<Held> {
        let plain = |at: &str| Held {
            at: at.to_owned(),
            label: None,
            apart: false,
            may_go: true,
            stays: false,
        };
        let mut rows = vec![Held {
            apart: true,
            may_go: false,
            ..plain(field!(SkillDef, points))
        }];
        let has = |at: &str| skill.get(&at[1..]).is_some_and(|held| !held.is_null());
        let power = field!(SkillDef, power);
        if !passive || has(power) {
            rows.push(plain(power));
        }
        for at in [field!(SkillDef, mana), field!(SkillDef, cooldown)] {
            if !passive || has(at) {
                rows.push(plain(at));
            }
        }
        if has(field!(SkillDef, duration)) {
            rows.push(plain(field!(SkillDef, duration)));
        }
        let range = field!(SkillDef, range);
        if Numbers::of(skill.get(&range[1..])).is_listed() {
            rows.push(Held {
                apart: true,
                stays: true,
                ..plain(range)
            });
        }
        if let Some((label, at)) = widens(cx, skill)
            && Numbers::of(pointed(skill, &at)).is_listed()
        {
            rows.push(Held {
                at,
                label: Some(label),
                apart: true,
                may_go: true,
                stays: true,
            });
        }
        rows
    }

    fn row(&self, cx: &FormCx, skill: &Map<String, Value>) -> NumberedRow {
        let laid = Value::Object(skill.clone());
        let field = schema::field_at(cx.root, &laid, &self.at).unwrap_or(&Value::Null);
        let name = self.at.rsplit('/').next().unwrap_or_default();
        let of = schema::step_of(cx.root, field).map(Cow::into_owned);
        let of = of.or_else(|| schema::item_of(cx.root, field).cloned());
        NumberedRow {
            label: match self.label {
                Some(label) => label.to_owned(),
                None if self.at == field!(SkillDef, range) => "Range".to_owned(),
                None => schema::label(name, field),
            },
            about: forms::about(cx.root, field).map(str::to_owned),
            of: of.unwrap_or(Value::Null),
            at: self.at.clone(),
            held: Numbers::of(pointed(skill, &self.at)),
            apart: self.apart,
            may_go: self.may_go,
            stands: forms::stands_at(cx, field, pointed(skill, &self.at), &self.at),
            beside: None,
            worked_out: false,
            follows: None,
        }
    }

    /// Whether the skill holds a number of its own for each rank here, or is to.
    fn is_each(&self, row: &NumberedRow) -> bool {
        self.apart || row.held.told_apart().is_some()
    }

    fn write(&self, skill: &mut Map<String, Value>, told: Value) {
        write_at(skill, &self.at, told);
    }
}

fn pointed<'v>(skill: &'v Map<String, Value>, at: &str) -> Option<&'v Value> {
    let (name, within) = split(at);
    skill.get(name)?.pointer(within)
}

fn write_at(skill: &mut Map<String, Value>, at: &str, told: Value) {
    let (name, within) = split(at);
    if within.is_empty() {
        if told.is_null() {
            skill.remove(name);
        } else {
            skill.insert(name.to_owned(), told);
        }
    } else if let Some(held) = skill
        .get_mut(name)
        .and_then(|held| held.pointer_mut(within))
    {
        *held = told;
    }
}

/// The name of the field `at` points into, and where in it.
fn split(at: &str) -> (&str, &str) {
    let rest = at.trim_start_matches('/');
    match rest.find('/') {
        Some(cut) => rest.split_at(cut),
        None => (rest, ""),
    }
}

/// The measure of the skill's area ranks may widen: what it is called, and where it is held.
fn widens(cx: &FormCx, skill: &Map<String, Value>) -> Option<(&'static str, String)> {
    let at = field!(SkillDef, area);
    let area = cx.project.reader();
    let area = area.from_json::<SkillArea>(skill.get(&at[1..])?).ok()?;
    let (within, _) = area.widens()?;
    let label = if within.ends_with("radius") {
        "Radius"
    } else {
        "Length"
    };
    Some((label, format!("{at}{within}")))
}

/// Gives a number that is one for every rank a row of its own.
fn more_rows(
    ui: &mut Ui,
    cx: &mut FormCx,
    skill: &mut Map<String, Value>,
    steps: usize,
    passive: bool,
) -> FormChange {
    let mut offered: Vec<(&str, String)> = Vec::new();
    let range = field!(SkillDef, range);
    let one = |at: &str| {
        let held = Numbers::of(pointed(skill, at));
        !held.is_empty() && !held.is_listed()
    };
    if !passive && one(range) {
        offered.push(("Range", range.to_owned()));
    }
    if let Some((label, at)) = widens(cx, skill).filter(|(_, at)| one(at)) {
        offered.push((label, at));
    }
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        for (label, at) in offered {
            let said = format!("{label} at each rank");
            if ui::list_row::adder(ui, true, &said).clicked() {
                let mut held = Numbers::of(pointed(skill, &at));
                held.tell_apart(steps);
                write_at(skill, &at, held.told(true));
                changed = FormChange::at(&at);
            }
        }
    });
    changed
}
