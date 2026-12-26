//! What an amount is counted in, points or percent, and the row that boosts a stat: what it makes
//! of the stat of whoever the game is played as.

use engine::core::content::{ContentFile, SchemaMark};
use engine::core::script::ComesTo;
use engine::field_name;
use engine::systems::actor::BodyDef;
use engine::systems::item::ItemDef;
use engine::systems::skill::SkillDef;
use engine::systems::stat::BoostBy;
use engine::systems::status::StatusEffectDef;
use engine::systems::status::steps::{BoostRow, BoostedStat};
use serde::Deserialize;
use serde_json::{Map, Value};
use ui::egui::Ui;
use ui::field::Choice;
use ui::{controls, face, field, words};

use super::field::line;
use super::ranks::{at_ranks, by_rank};
use super::{Owner, keyed, row};
use crate::boosted::boosted_on;
use crate::expression;
use crate::forms::{FormChange, FormCx, plain_pointer};
use crate::play;
use crate::relative::is_relative;
use crate::schema;

const UNIT_WIDTH: f32 = 110.0;

/// What an amount is counted in. A file holds percentages as a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AmountUnit {
    Points,
    Percent,
}

impl AmountUnit {
    pub const ALL: [AmountUnit; 2] = [AmountUnit::Points, AmountUnit::Percent];

    /// What the boost `body` counts in.
    pub fn of(body: &Value) -> AmountUnit {
        let share = body.get(field_name!(BoostRow, share));
        if share.and_then(Value::as_bool) == Some(true) || always_a_share(body) {
            AmountUnit::Percent
        } else {
            AmountUnit::Points
        }
    }

    /// What the number in the field `name` of the row `body`, written with `word`, is counted in
    /// where that is said, `shape` being what the field holds.
    pub fn of_field((word, name): (&str, &str), shape: &Value, body: &Value) -> Option<AmountUnit> {
        if word == row::BOOSTS && name == field_name!(BoostRow, by) {
            return Some(AmountUnit::of(body));
        }
        AmountUnit::of_share(shape)
    }

    /// What a number of the shape `shape` is counted in whatever stands beside it.
    pub fn of_share(shape: &Value) -> Option<AmountUnit> {
        (SchemaMark::Share.is_on(shape)).then_some(AmountUnit::Percent)
    }

    /// How a table's cell holds it.
    pub fn word(self) -> &'static str {
        match self {
            AmountUnit::Points => "points",
            AmountUnit::Percent => "percent",
        }
    }

    /// What stands after a number counted in nothing else.
    fn sign(self) -> &'static str {
        match self {
            AmountUnit::Points => "points",
            AmountUnit::Percent => "%",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            AmountUnit::Points => "points",
            AmountUnit::Percent => "percent",
        }
    }

    fn about(self) -> &'static str {
        match self {
            AmountUnit::Points => "Added to the number.",
            AmountUnit::Percent => "So much of the number is added to it.",
        }
    }

    /// The amount a file states as `stated`, as a page says it.
    pub fn said(self, stated: &Value) -> Value {
        match self {
            AmountUnit::Points => stated.clone(),
            AmountUnit::Percent => expression::in_percent(stated),
        }
    }

    /// The amount a page says as `said`, as a file states it.
    pub fn stated(self, said: &Value) -> Value {
        match self {
            AmountUnit::Points => said.clone(),
            AmountUnit::Percent => expression::as_share(said),
        }
    }

    /// The amount `typed` in a box counted in this, without the sign of the unit after it.
    pub fn without_sign(self, typed: &str) -> &str {
        let bare = typed.trim_end().strip_suffix('%');
        let bare = bare.filter(|_| self == AmountUnit::Percent);
        bare.unwrap_or(typed)
    }

    /// As [`Self::without_sign`], where `typed` may work on the number that stands there: a sign
    /// after that is of the number's own percentages.
    pub fn without_sign_unless_relative(self, typed: &str) -> &str {
        if is_relative(typed) {
            typed
        } else {
            self.without_sign(typed)
        }
    }

    /// Has the boost `body`, whose amount was counted in `was`, count in this, the amount staying
    /// the number its page says.
    pub fn count(self, was: AmountUnit, body: &mut Value) {
        let fixed = always_a_share(body);
        let Some(fields) = body.as_object_mut() else {
            return;
        };
        if self != was
            && let Some(by) = fields.get_mut(field_name!(BoostRow, by))
        {
            *by = self.stated(&was.said(by));
        }
        let share = field_name!(BoostRow, share);
        if self == AmountUnit::Percent && !fixed {
            fields.insert(share.to_owned(), Value::Bool(true));
        } else {
            fields.shift_remove(share);
        }
    }
}

/// The amount of the boost whose fields are being drawn.
pub(crate) struct BoostAmount {
    /// Where the boost stands in its file.
    row: String,
    unit: AmountUnit,
    picked: Option<AmountUnit>,
    /// Whether what it raises is only ever raised by a share.
    fixed: bool,
}

impl BoostAmount {
    /// The amount of the row `body`, which stands at `path` of its page.
    pub fn of(body: &Value, path: &str) -> BoostAmount {
        BoostAmount {
            row: plain_pointer(path),
            unit: AmountUnit::of(body),
            picked: None,
            fixed: always_a_share(body),
        }
    }

    /// The amount of `row`, an entry of a list at `path`, where it is a boost.
    pub fn of_row(row: &Value, path: &str) -> Option<BoostAmount> {
        let (word, body) = keyed(row)?;
        (word == row::BOOSTS).then(|| BoostAmount::of(body, &format!("{path}/{word}")))
    }

    /// Whether the value at `path` is told and picked beside the amount, and so is no field.
    pub fn tells(&self, path: &str) -> bool {
        plain_pointer(path) == self.at(field_name!(BoostRow, share))
    }

    fn at(&self, field: &str) -> String {
        format!("{}/{field}", self.row)
    }

    /// What it is counted in, where it is the amount at `path`.
    fn unit_at(&self, path: &str) -> Option<AmountUnit> {
        (plain_pointer(path) == self.at(field_name!(BoostRow, by))).then_some(self.unit)
    }

    /// Has the row `body`, whose fields were just changed, count in what was picked, or in what
    /// its stat is raised by, the amount staying the number its page says. On the page of several
    /// things each keeps the number it says.
    pub fn settle(self, cx: &mut FormCx, body: &mut Value) {
        let unit = if always_a_share(body) {
            AmountUnit::Percent
        } else {
            self.picked.unwrap_or(self.unit)
        };
        unit.count(self.unit, body);
        if unit != self.unit {
            let was = self.unit;
            cx.rework_in_all(&self.at(field_name!(BoostRow, by)), &|by| {
                unit.stated(&was.said(by))
            });
            for field in [field_name!(BoostRow, stat), field_name!(BoostRow, share)] {
                cx.set_in_all(&self.at(field), body.get(field));
            }
        }
    }
}

/// What the amount at `path`, of the shape `shape`, is counted in where that is said: that of a
/// boost in what its row picks, and a share of a whole always in percent.
pub(crate) fn unit_at(cx: &FormCx, shape: &Value, path: &str) -> Option<AmountUnit> {
    let of_boost = cx.boosts.as_ref().and_then(|boost| boost.unit_at(path));
    of_boost.or_else(|| AmountUnit::of_share(shape))
}

/// The row `body`, written with `word` and of the shape `shape`, with each number of it that is
/// counted in percent said in words, for what tells of a row by the numbers it states.
pub(crate) fn in_words(root: &Value, (word, shape): (&str, &Value), body: &Value) -> Value {
    let shape = schema::non_null(root, shape);
    let Some(fields) = body.as_object() else {
        return body.clone();
    };
    let fields = fields.iter().map(|(name, held)| {
        let of = schema::property(shape, name);
        let unit = AmountUnit::of_field((word, name), of, body);
        let unit = unit.filter(|unit| *unit == AmountUnit::Percent);
        let number = unit.and_then(|unit| Some((unit, unit.said(held).as_f64()?)));
        let said = number.map(|(unit, number)| {
            let label = schema::label(name, of).to_lowercase();
            Value::String(format!(
                "{label} {} {}",
                words::figure(number),
                unit.title()
            ))
        });
        (name.clone(), said.unwrap_or_else(|| held.clone()))
    });
    Value::Object(fields.collect::<Map<String, Value>>())
}

/// The line the amount `value` is typed on, as its page says it, with what it is counted in
/// beside it, to pick where it is a boost's.
pub(super) fn amount(
    ui: &mut Ui,
    cx: &mut FormCx,
    (unit, takes): (AmountUnit, Option<ComesTo>),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let mut said = unit.said(value);
    let mut changed = FormChange::default();
    ui.horizontal_top(|ui| {
        let typed = ui.available_width() - UNIT_WIDTH - ui.spacing().item_spacing.x;
        ui.vertical(|ui| {
            ui.set_width(typed);
            changed = line(ui, cx, (Some(unit), takes), &mut said, path);
        });
        let boost = cx
            .boosts
            .as_mut()
            .filter(|boost| boost.unit_at(path).is_some());
        let Some(boost) = boost.filter(|boost| !boost.fixed) else {
            controls::on_box_line(ui, |ui| ui.label(face::body(unit.sign())));
            return;
        };
        let choices = AmountUnit::ALL.map(|unit| Choice {
            title: unit.title(),
            about: Some(unit.about()),
        });
        let on = AmountUnit::ALL.iter().position(|one| *one == unit);
        let shown = face::body(unit.title());
        let (_, picked) = field::dropdown(ui, "Counted in", shown, UNIT_WIDTH, &choices, on);
        let picked = picked.and_then(|picked| AmountUnit::ALL.get(picked).copied());
        if let Some(picked) = picked.filter(|picked| *picked != unit) {
            boost.picked = Some(picked);
            changed |= FormChange::at(path);
        }
    });
    if changed.is_some() {
        *value = unit.stated(&said);
    }
    changed
}

/// What the boost `body`, at `path` of the page of `owner`, makes of the stat of whoever the game
/// is played as, at each rank of a skill: nothing where it is no player who has it, and where the
/// amount is known only as it is given.
pub(super) fn yours(cx: &mut FormCx, owner: &Owner, body: &Value, path: &str) -> Option<String> {
    let borne_by_players = [
        ItemDef::TABLE,
        SkillDef::TABLE,
        StatusEffectDef::TABLE,
        BodyDef::TABLE,
    ];
    if !borne_by_players.contains(&owner.table.as_str()) {
        return None;
    }
    let stat = stat_of(body)?.kind()?;
    let by = body.get(field_name!(BoostRow, by))?;
    let at = format!("{path}/{}", field_name!(BoostRow, by));
    let amounts = match expression::worked_out(by, &|_| None) {
        Some(amount) => vec![amount],
        None => at_ranks(cx, &at, by)?,
    };
    let boosts = amounts
        .into_iter()
        .map(|amount| match AmountUnit::of(body) {
            AmountUnit::Points => BoostBy::Points(amount as f32),
            AmountUnit::Percent => BoostBy::Share(amount as f32),
        });
    let boosts: Vec<BoostBy> = boosts.collect();
    let content = cx.content.as_ref()?;
    let character = play::picked(content, cx.played_as.as_deref()).ok()?;
    let worn = match (owner.table.as_str(), cx.row_key.as_deref()) {
        (ItemDef::TABLE, Some(key)) => Some(cx.project.loaded_as(key)),
        _ => None,
    };
    let (before, after) = boosted_on(content, &character, worn.as_deref(), stat, &boosts)?;
    let after: Vec<String> = after.iter().map(f32::to_string).collect();
    let (after, ranks) = by_rank(&after)?;
    let ranks = ranks.map(|ranks| format!(" {ranks}")).unwrap_or_default();
    Some(format!("yours: {before} → {after}{ranks}"))
}

/// Whether what the row `body` raises is only ever raised by a share.
fn always_a_share(body: &Value) -> bool {
    stat_of(body).is_some_and(BoostedStat::is_always_a_share)
}

fn stat_of(body: &Value) -> Option<BoostedStat> {
    BoostedStat::deserialize(body.get(field_name!(BoostRow, stat))?).ok()
}
