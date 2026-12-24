//! What a character has at each level of a class: its skill points and its stats, and the experience
//! each level takes where the class says so itself.

use std::borrow::Cow;

use engine::field;
use engine::systems::class::ClassDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::stat::{StatKind, Stats};
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::egui::{self, Ui};
use ui::{face, list_row, menu};

use crate::forms::{
    self, FormChange, FormCx, NumberedAct, NumberedRow, NumberedTable, Numbers, Standing,
};
use crate::schema;

/// How much more experience a level added takes than the one before it, where that is the first.
const FIRST_STEP: u32 = 100;

/// Draws the table of levels, whose steps are the levels the class has.
pub(super) fn show(ui: &mut Ui, cx: &mut FormCx, class: &mut Map<String, Value>) -> FormChange {
    let experience = field!(ClassDef, xp);
    let points = field!(ClassDef, skill_points);
    let xp = Numbers::of(class.get(&experience[1..]));
    let steps = xp.len().max(1);
    let own = states_own(cx, class);
    forms::headed(ui, cx, "Levels");
    ui.label(face::small_faint(
        "What a character of each level has, over what every player starts with",
    ));
    let mut places = vec![points.to_owned()];
    if own {
        places.push(experience.to_owned());
    }
    let stats = field!(ClassDef, stats);
    let held = class.get(&stats[1..]).and_then(Value::as_object);
    let named: Vec<String> = held
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect();
    places.extend(named.iter().map(|name| format!("{stats}/{name}")));
    let mut rows: Vec<NumberedRow> = places.iter().map(|at| row(cx, class, at)).collect();
    let fixed = "The levels are the default's until this class states its own experience";
    let table = NumberedTable {
        step: "level",
        steps,
        fixed: (!own).then_some(fixed),
    };
    let shown = table.show(ui, cx, &mut rows);
    let mut changed = shown.changed;
    if let Some(row) = shown.row {
        write(class, &places[row], rows[row].held.told(rows[row].apart));
    }
    let mut steps_to = |change: &dyn Fn(&mut NumberedRow)| {
        for (at, row) in places.iter().zip(&mut rows) {
            if row.apart || row.held.told_apart().is_some() {
                change(row);
                write(class, at, row.held.told(row.apart));
            }
        }
    };
    match shown.act {
        Some(NumberedAct::AddStep) => {
            steps_to(&|row| row.held.add_step(steps));
            let next = next_level(&xp);
            let mut more = xp.clone();
            more.add_step(steps);
            more.set(steps, Value::from(next), steps + 1);
            write(class, experience, more.told(true));
            changed = FormChange::at(experience);
        }
        Some(NumberedAct::RemoveStep(step)) => {
            steps_to(&|row| row.held.remove_step(step, steps));
            if step == 0 {
                // The first level is the one a character starts at.
                let mut left = Numbers::of(class.get(&experience[1..]));
                left.set(0, Value::from(0), steps - 1);
                write(class, experience, left.told(true));
            }
            changed = FormChange::at(experience);
        }
        Some(NumberedAct::RemoveRow(row) | NumberedAct::Back(row)) if places[row] == experience => {
            cx.back_to_inherited(experience);
        }
        Some(NumberedAct::Back(row)) => cx.back_to_inherited(&places[row]),
        Some(NumberedAct::RemoveRow(row)) => {
            write(class, &places[row], Value::Null);
            changed = FormChange::at(&places[row]);
        }
        None => {}
    }
    if let Some(at) = add_stat(ui, cx, &named) {
        write(class, &at, Value::from(0));
        cx.come_to(&at);
        changed = FormChange::at(&at);
    }
    comes_to(ui, cx, class);
    ui.add_space(6.0);
    changed
}

/// Whether the class states the experience of its levels itself.
pub(super) fn states_own(cx: &FormCx, class: &Map<String, Value>) -> bool {
    let at = field!(ClassDef, xp);
    let schema = schema::property(cx.root, &at[1..]);
    forms::stands_at(cx, schema, class.get(&at[1..]), at).is_own()
}

/// The experience and the points of a class that begins to state its levels itself: those it had,
/// and one more.
pub(super) fn begun(class: &Value) -> (Value, Value) {
    let mut xp = Numbers::of(class.pointer(field!(ClassDef, xp)));
    let mut points = Numbers::of(class.pointer(field!(ClassDef, skill_points)));
    let steps = xp.len().max(1);
    let next = next_level(&xp);
    xp.add_step(steps);
    xp.set(steps, Value::from(next), steps + 1);
    points.add_step(steps);
    (xp.told(true), points.told(true))
}

/// The experience the level after the last begins at: as far again as the last was from the one
/// before.
fn next_level(xp: &Numbers) -> u32 {
    let at = |step: usize| {
        let held = xp.at(step).and_then(Value::as_u64).unwrap_or_default();
        u32::try_from(held).unwrap_or(u32::MAX)
    };
    match xp.len() {
        0 | 1 => at(0).saturating_add(FIRST_STEP),
        count => {
            let (before, last) = (at(count - 2), at(count - 1));
            last.saturating_add((last.saturating_sub(before)).max(1))
        }
    }
}

fn row(cx: &FormCx, class: &Map<String, Value>, at: &str) -> NumberedRow {
    let laid = Value::Object(class.clone());
    let field = schema::field_at(cx.root, &laid, at).unwrap_or(&Value::Null);
    let name = at.rsplit('/').next().unwrap_or_default();
    let of = schema::step_of(cx.root, field).map(Cow::into_owned);
    let of = of.or_else(|| schema::item_of(cx.root, field).cloned());
    let is_xp = at == field!(ClassDef, xp);
    let each = is_xp || at == field!(ClassDef, skill_points);
    let held = laid.pointer(at);
    let stands = forms::stands_at(cx, field, held, at);
    NumberedRow {
        label: if is_xp {
            "Experience".to_owned()
        } else {
            schema::label(name, field)
        },
        about: forms::about(cx.root, field).map(str::to_owned),
        of: of.unwrap_or(Value::Null),
        at: at.to_owned(),
        held: Numbers::of(held),
        apart: each,
        may_go: !each || is_xp,
        stands: match stands {
            Standing::Set { .. } => Standing::Set {
                off: !each || is_xp,
            },
            stands => stands,
        },
        beside: None,
        worked_out: false,
        follows: None,
    }
}

fn write(class: &mut Map<String, Value>, at: &str, told: Value) {
    let rest = at.trim_start_matches('/');
    match rest.split_once('/') {
        None => {
            class.insert(rest.to_owned(), told);
        }
        Some((group, name)) => {
            let group = class
                .entry(group)
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(group) = group.as_object_mut() {
                if told.is_null() {
                    group.remove(name);
                } else {
                    group.insert(name.to_owned(), told);
                }
            }
        }
    }
}

/// The stat picked to be raised by the levels, of those no row is of.
fn add_stat(ui: &mut Ui, cx: &FormCx, taken: &[String]) -> Option<String> {
    let at = field!(ClassDef, stats);
    let stats = schema::resolve(cx.root, schema::property(cx.root, &at[1..]));
    let left: Vec<StatKind> = StatKind::VARIANTS
        .iter()
        .copied()
        .filter(|kind| !matches!(kind, StatKind::Health | StatKind::Mana))
        .filter(|kind| !schema::property(stats, kind.key()).is_null())
        .filter(|kind| !taken.iter().any(|name| name == kind.key()))
        .collect();
    let button = list_row::adder(ui, !left.is_empty(), "Stat")
        .on_disabled_hover_text("Every stat a level raises has a row");
    let mut picked = None;
    egui::Popup::menu(&button).show(|ui| {
        for kind in left {
            let field = schema::property(stats, kind.key());
            if menu::entry(ui, schema::label(kind.key(), field)).clicked() {
                picked = Some(format!("{at}/{}", kind.key()));
                ui.close();
            }
        }
    });
    picked
}

/// What a character has at the level of whoever is played as, where that is of this class, or else
/// at the last there is.
fn comes_to(ui: &mut Ui, cx: &FormCx, class: &Map<String, Value>) {
    let reader = cx.project.reader();
    let Ok(def) = reader.row_from_json::<ClassDef>(&Value::Object(class.clone())) else {
        return;
    };
    let Ok(settings) = cx.project.settings() else {
        return;
    };
    let played = cx.played_as.as_deref();
    let played = played.and_then(|path| cx.project.read::<TestCharacterDef>(path).ok());
    let own = cx.row_key.as_deref();
    let played = played.filter(|played| {
        let class = played.class.and_then(|class| reader.path_of(class));
        class.is_some() && class == own
    });
    let level = match &played {
        Some(played) => def.level_at(played.xp),
        None => def.xp.len() as u32,
    };
    let base: &Stats = &settings.player.stats;
    let mut parts = Vec::new();
    for stat in def.stats.at(level) {
        let whole = base.get(stat.kind) + stat.value;
        let named = schema::title(stat.kind.key()).to_lowercase();
        parts.push(format!("{} {named}", shown(whole)));
    }
    if parts.is_empty() {
        return;
    }
    let whose = if played.is_some() { "yours" } else { "" };
    let said = format!("{whose} at level {level}: {}", parts.join(", "));
    ui.label(face::small_faint(said.trim_start()));
}

fn shown(number: f32) -> String {
    let hundredths = (f64::from(number) * 100.0).round() / 100.0;
    hundredths.to_string()
}
