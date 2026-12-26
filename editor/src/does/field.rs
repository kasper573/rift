//! The box an expression is typed in on a form: taken only once all of it reads and comes to what the
//! field takes, with what it comes to beside it where that can be told.

use std::collections::BTreeMap;
use std::ops::Range;

use engine::core::content::ContentFile;
use engine::core::script::{ComesTo, Formula, ValueType};
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::egui::{Id, Ui};
use ui::expression::{ExpressionField, ExpressionHelp, ExpressionLanguage};
use ui::face;
use ui::going_on::{Way, WayListed, Ways};
use ui::signature::ValueKind;

use super::boost::{self, AmountUnit};
use super::{Held, held, inputs_of, names_here, outline, ranks, row};
use crate::expression::{self, Names, Offer, Wrong, kind_of};
use crate::forms::{self, FormChange, FormCx, plain_pointer};
use crate::project::Project;
use crate::relative::{is_relative, number_typed};
use crate::rules;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownFormula};

/// Whether a value of the shape `shape` is typed as an expression.
pub(crate) fn typed_here(root: &Value, shape: &Value) -> bool {
    match held(root, shape) {
        Held::Formula => true,
        Held::Mixed(beside) => beside.iter().all(|one| picked(root, one)),
        _ => false,
    }
}

/// Whether [`any`] draws a value of the shape `shape` in a way of its own.
pub(crate) fn takes(root: &Value, shape: &Value) -> bool {
    typed_here(root, shape) || among(root, shape).is_some()
}

/// The words and the kind of thing a value of the shape `shape` is picked among, where it is one
/// of some words or a thing of one kind.
fn among<'a>(root: &'a Value, shape: &'a Value) -> Option<Vec<&'a Value>> {
    let shape = schema::non_null(root, shape);
    let all: Vec<&Value> = schema::alternatives(shape).iter().collect();
    let is_thing = |one: &Value| schema::table_of(schema::resolve(root, one)).is_some();
    let is_word = |one: &Value| {
        matches!(
            schema::kind(root, schema::resolve(root, one)),
            SchemaKind::Const(_) | SchemaKind::Enum(_)
        )
    };
    let things = all.iter().filter(|one| is_thing(one)).count();
    let fits = things == 1 && all.len() > 1 && all.iter().all(|one| is_thing(one) || is_word(one));
    fits.then_some(all)
}

/// Whether what `one` describes is picked or filled in beside a formula's line: a word, a thing
/// of a kind, or a group of fields.
fn picked(root: &Value, one: &Value) -> bool {
    let one = schema::resolve(root, one);
    matches!(
        schema::kind(root, one),
        SchemaKind::Const(_) | SchemaKind::Enum(_) | SchemaKind::Object
    ) || schema::table_of(one).is_some()
}

/// The control of `value` where its shape is a formula's, or a formula beside other things: a
/// box to type it in, with what else it may be to pick beside it.
pub(crate) fn any(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    match held(cx.root, shape) {
        Held::Formula => counted(ui, cx, shape, value, path),
        Held::Mixed(beside) if typed_here(cx.root, shape) => {
            mixed(ui, cx, (&beside, Some(shape)), value, path)
        }
        _ => match among(cx.root, shape) {
            Some(among) => {
                let row = ui.horizontal_wrapped(|ui| mixed(ui, cx, (&among, None), value, path));
                row.inner
            }
            None => forms::value(ui, cx, shape, value, path),
        },
    }
}

/// A value that is one of the things `beside`, or a formula where it is of the shape `typed`: what
/// it is picked or typed as.
fn mixed(
    ui: &mut Ui,
    cx: &mut FormCx,
    (beside, typed): (&[&Value], Option<&Value>),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let root = cx.root;
    let mut changed = FormChange::default();
    let is_formula = typed.is_some()
        && !value.is_null()
        && !beside
            .iter()
            .any(|one| schema::fits(root, one, value) && !value.is_number());
    let mut filled = None;
    for one in beside {
        let one = schema::resolve(root, one);
        match schema::kind(root, one) {
            SchemaKind::Object => {
                let on = value.is_object() && expression::word_of(value).is_none();
                let said = schema::told_as(one).to_lowercase();
                if ui.selectable_label(on, face::body(said)).clicked() && !on {
                    *value = schema::template(root, one, cx.nearby());
                    cx.state.accept(path);
                    changed = FormChange::at(path);
                }
                if value.is_object() && expression::word_of(value).is_none() {
                    filled = Some(one);
                }
            }
            SchemaKind::Const(word) => {
                let said = word.as_str().unwrap_or_default().replace('_', " ");
                let on = value == word;
                if ui.selectable_label(on, face::body(said)).clicked() && !on {
                    *value = word.clone();
                    cx.state.accept(path);
                    changed = FormChange::at(path);
                }
            }
            SchemaKind::Enum(words) => {
                for word in words {
                    let on = value.as_str() == Some(word.as_str());
                    if ui
                        .selectable_label(on, face::body(word.replace('_', " ")))
                        .clicked()
                        && !on
                    {
                        *value = Value::String(word);
                        cx.state.accept(path);
                        changed = FormChange::at(path);
                    }
                }
            }
            _ => {
                let Some(table) = schema::table_of(one) else {
                    continue;
                };
                let is_word = |one: &&Value| {
                    schema::table_of(schema::resolve(root, one)).is_none()
                        && schema::fits(root, one, value)
                };
                let names_one = value.as_str().is_some_and(|named| {
                    match engine::core::content::table_of(named) {
                        Some(of) => of == table,
                        None => rules::lists(table) && !beside.iter().any(is_word),
                    }
                });
                let read_here = if typed.is_some() {
                    inputs_of(cx)
                } else {
                    Vec::new()
                };
                let inputs = read_here.iter().filter(|input| input.names_one_of(table));
                let inputs: Vec<&str> = inputs.map(|input| input.name.as_str()).collect();
                let reads = input_read(cx, value).filter(|name| inputs.contains(&name.as_str()));
                let mut picked = if names_one {
                    value.as_str().unwrap_or_default().to_owned()
                } else {
                    reads.unwrap_or_default()
                };
                if forms::reference_or_input(ui, cx, (table, &inputs), &mut picked, path) {
                    *value = if inputs.contains(&picked.as_str()) {
                        expression::input_named(&picked)
                    } else {
                        Value::String(picked)
                    };
                    cx.state.accept(path);
                    changed = FormChange::at(path);
                }
            }
        }
    }
    if let Some(fields) = filled {
        changed |= forms::value(ui, cx, fields, value, path);
        return changed;
    }
    // Where only an input that names a thing would do, it is picked with the things.
    let typed = typed.filter(|shape| {
        schema::comes_to(root, shape)
            .is_none_or(|takes| takes.held_by.is_some() || !takes.types.is_empty())
    });
    let Some(shape) = typed else {
        return changed;
    };
    let mut formula = if is_formula {
        value.clone()
    } else {
        Value::Null
    };
    let edited = counted(ui, cx, shape, &mut formula, path);
    if edited.is_some() {
        *value = formula;
        changed = edited;
    }
    changed
}

/// The name of the input `value` reads, where it is that and nothing else.
fn input_read(cx: &FormCx, value: &Value) -> Option<String> {
    let formula = value.is_object().then(|| cx.project.reader());
    let formula: Formula = formula?.from_json(value).ok()?;
    formula.as_input().map(str::to_owned)
}

/// The formula `value`, of the shape `shape`, in its box, with what it is counted in beside it where
/// that is said.
fn counted(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let takes = cx.decided.clone();
    let takes = takes.or_else(|| schema::comes_to(cx.root, shape));
    let takes = takes.filter(|takes| takes.held_by.is_none());
    match boost::unit_at(cx, shape, path) {
        Some(unit) => boost::amount(ui, cx, (unit, takes), value, path),
        None => line(ui, cx, (None, takes), value, path),
    }
}

/// The box the formula `value` is typed in, which `takes` what its field does something with. One
/// counted in percent takes the sign after it.
pub(super) fn line(
    ui: &mut Ui,
    cx: &mut FormCx,
    (unit, takes): (Option<AmountUnit>, Option<ComesTo>),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let here = names_here(cx, path);
    let names = here.as_names(takes);
    let held = match &*value {
        Value::Null => String::new(),
        tree => expression::typed(tree, &names).unwrap_or_default(),
    };
    let id = ui.id().with(path).with("formula");
    let focus = cx
        .row_key
        .as_deref()
        .is_some_and(|key| outline::asked_for(ui, key, path));
    let kinds = kinds_taken(names.takes.as_ref());
    let hint = cx.said_while_empty();
    let hint = hint.unwrap_or_else(|| hint_of(names.takes.as_ref()).to_owned());
    let language = FieldLanguage {
        names: &names,
        unit,
        of_several: cx.several.is_some(),
        now: worked_out_now(ui, cx, (id, path), &names),
    };
    let wrong = !value.is_null() && cx.wrong_at(path).is_some();
    let mut told = None;
    let typed = forms::kept_typed(ui, cx, id, &held, path, |ui, draft, refused| {
        let field = ExpressionField {
            id: id.with("box"),
            hint: &hint,
            help: ExpressionHelp {
                about: about(names.takes.as_ref()),
                takes: &kinds,
            },
            refused: refused || wrong,
            focus,
        };
        let shown = field.show(ui, draft, &language);
        remember_offered(ui, id, &shown.offered);
        if shown::probed(ui.ctx()) {
            told = Some(ShownFormula {
                pointer: path.to_owned(),
                text: draft.clone(),
                rect: shown.rect,
                help: shown.help,
                offers: shown.offered.iter().map(Way::text).collect(),
                result: None,
                wrong: (language.wrong_in(draft))
                    .map(|wrong| (wrong.at.start, wrong.at.end, said_wrong(&wrong))),
                typing: shown.line.has_focus(),
            });
        }
        shown.line
    });
    // A refused line stays in the box while `value` is still what it was typed over.
    let refused = cx.wrong_at(path).is_some();
    let result = (!refused).then(|| result_of(cx, path, value)).flatten();
    if let Some(result) = &result {
        ui.label(face::small_faint(format!("= {result}")));
    }
    if let Some(mut told) = told {
        told.result = result;
        shown::formula(ui.ctx(), told);
    }
    let as_its_skill = strong_as_its_skill(ui, cx, &held, path);
    let Some(typed) = as_its_skill.or(typed) else {
        return FormChange::default();
    };
    if typed.trim().is_empty() {
        cx.state.accept(path);
        *value = Value::Null;
        return FormChange::at(path);
    }
    if let Some(number) = language.number(&typed) {
        // What stood there and was left as it was reads as a change once it is below zero.
        if typed.trim() == held {
            cx.state.accept(path);
            return FormChange::default();
        }
        if !is_relative(&typed) {
            cx.state.accept(path);
            *value = Value::from(number);
            return FormChange::at(path);
        }
        return match cx.work_on_each(path, &typed, unit, (&schema::Bounds::default(), false)) {
            Ok(()) => {
                cx.state.accept(path);
                FormChange::at(path)
            }
            Err(reason) => {
                cx.state.refuse(path, typed, reason);
                FormChange::default()
            }
        };
    }
    match read_line(cx.project, language.bare(&typed), &names) {
        Ok(tree) => {
            cx.state.accept(path);
            *value = tree;
            FormChange::at(path)
        }
        Err(reason) => {
            cx.state.refuse(path, typed, reason);
            FormChange::default()
        }
    }
}

/// How the line of a field reads: among the names of its page, counted in what its field is.
pub(super) struct FieldLanguage<'a> {
    pub names: &'a Names<'a>,
    pub unit: Option<AmountUnit>,
    /// Whether it is typed on several things at once.
    pub of_several: bool,
    /// What the ways to go on come to by themselves, by what each types, where that is known.
    pub now: BTreeMap<String, String>,
}

impl FieldLanguage<'_> {
    fn bare<'t>(&self, typed: &'t str) -> &'t str {
        self.unit.map_or(typed, |unit| unit.without_sign(typed))
    }

    /// The number `typed` is for several things at once, taken as any other field of theirs takes
    /// one.
    fn number(&self, typed: &str) -> Option<f64> {
        let signed = is_relative(typed) || typed.trim().starts_with('=');
        let bare = |unit: AmountUnit| unit.without_sign_unless_relative(typed);
        let typed = self.unit.map_or(typed, bare);
        number_typed(typed, Some(1.0), false).filter(|_| self.of_several && signed)
    }

    fn wrong_in(&self, typed: &str) -> Option<Wrong> {
        if typed.trim().is_empty() || self.number(typed).is_some() {
            return None;
        }
        expression::read(self.bare(typed), self.names).err()
    }

    /// As a way to go on, with what it comes to where that is known.
    fn way(&self, offer: Offer) -> Way {
        let means = match self.now.get(&offer.types) {
            Some(now) if offer.means.is_empty() => format!("= {now}"),
            Some(now) => format!("{} = {now}", offer.means),
            None => offer.means,
        };
        Way {
            listed: WayListed::Signature(offer.signature),
            means,
            types: offer.types,
        }
    }
}

impl ExpressionLanguage for FieldLanguage<'_> {
    fn wrong(&self, typed: &str) -> Option<Range<usize>> {
        self.wrong_in(typed).map(|wrong| wrong.at)
    }

    /// The words and names that fit, or where none does the right word nearest to the wrong one.
    fn ways(&self, typed: &str, caret: usize, all: bool) -> Ways {
        let (stretch, offers) = expression::offers(typed, caret, self.names, all);
        if !offers.is_empty() {
            return Ways {
                stretch,
                heading: String::new(),
                ways: offers.into_iter().map(|offer| self.way(offer)).collect(),
            };
        }
        let wrong = self.wrong_in(typed);
        let Some((wrong, nearest)) = wrong.and_then(|mut wrong| {
            let nearest = wrong.nearest.take()?;
            Some((wrong, nearest))
        }) else {
            return Ways::default();
        };
        let marked = &typed[wrong.at.clone()];
        let begins = wrong.at.start + marked.len() - marked.trim_start().len();
        Ways {
            stretch: begins..begins + marked.trim().len(),
            heading: format!("{}. Did you mean:", wrong.said),
            ways: vec![Way {
                listed: WayListed::Words(nearest.clone()),
                means: String::new(),
                types: nearest,
            }],
        }
    }
}

/// The kinds of value a field takes that `takes` them: any, where it doesn't say.
pub(super) fn kinds_taken(takes: Option<&ComesTo>) -> Vec<ValueKind> {
    let types = takes.map_or(&[][..], |takes| &takes.types);
    types.iter().map(|ty| kind_of(*ty)).collect()
}

fn takes_a(takes: Option<&ComesTo>, ty: ValueType) -> bool {
    takes.is_none_or(|takes| takes.types.iter().any(|taken| taken.accepts(ty)))
}

fn hint_of(takes: Option<&ComesTo>) -> &'static str {
    if takes_a(takes, ValueType::Integer) {
        "A number, or an expression"
    } else {
        "An expression"
    }
}

/// What an expression is, to whoever meets one for the first time in a field that `takes` this.
pub(super) fn about(takes: Option<&ComesTo>) -> &'static str {
    if takes_a(takes, ValueType::Integer) {
        "An expression is a value the game works out as it plays. Type a number, a name from the \
         list, or several joined by signs and brackets: (5 + 3) * 2."
    } else if takes_a(takes, ValueType::Boolean) {
        "An expression is a value the game works out as it plays. This one is a question answered \
         with yes or no: hour >= 6 and hour < 18."
    } else {
        "An expression is a value the game works out as it plays. Type the name of what is meant, \
         one from the list."
    }
}

/// The formula `typed` is, as a file holds it, or why the game reads none in it.
pub(super) fn read_line(project: &Project, typed: &str, names: &Names) -> Result<Value, String> {
    let tree = expression::read(typed, names).map_err(|wrong| said_wrong(&wrong))?;
    let reads = project.reader().from_json::<Formula>(&tree);
    reads.map(|_| tree).map_err(|error| error.to_string())
}

/// Offers the value at `path`, typed as `held`, to be as strong as the skill the form is of, where
/// it is one that can be and isn't: what is typed for it once pressed.
fn strong_as_its_skill(ui: &mut Ui, cx: &FormCx, held: &str, path: &str) -> Option<String> {
    let (word, field, typed) = row::STRONG_AS_ITS_SKILL;
    let of_skill = cx.row_table.as_deref() == Some(SkillDef::TABLE);
    let can_be = plain_pointer(path).ends_with(&format!("/{word}/{field}"));
    if !of_skill || !can_be || held == typed {
        return None;
    }
    let pressed = ui.small_button(face::small("this skill's own")).clicked();
    pressed.then(|| typed.to_owned())
}

fn offered_id(id: Id) -> Id {
    id.with("offered")
}

/// Keeps what the box `id` lists for the next pass, where what each comes to is told.
fn remember_offered(ui: &Ui, id: Id, offered: &[Way]) {
    let whole = offered.iter().map(|way| way.types.clone());
    let whole: Vec<String> = whole.filter(|typed| !typed.ends_with(['(', ' '])).collect();
    ui.data_mut(|data| {
        if whole.is_empty() {
            data.remove::<Vec<String>>(offered_id(id));
            data.remove::<WorkedOut>(offered_id(id));
        } else {
            data.insert_temp(offered_id(id), whole);
        }
    });
}

/// What each of the words `of` comes to by itself, of those that come to something.
#[derive(Clone, Default)]
struct WorkedOut {
    of: Vec<String>,
    now: BTreeMap<String, String>,
}

/// What each way to go on that the box `id` of the value at `path` lists comes to by itself: worked
/// out once for as long as it lists the same.
fn worked_out_now(
    ui: &Ui,
    cx: &mut FormCx,
    (id, path): (Id, &str),
    names: &Names,
) -> BTreeMap<String, String> {
    let offered: Option<Vec<String>> = ui.data(|data| data.get_temp(offered_id(id)));
    let Some(offered) = offered else {
        return BTreeMap::new();
    };
    let kept: Option<WorkedOut> = ui.data(|data| data.get_temp(offered_id(id)));
    if let Some(kept) = kept.filter(|kept| kept.of == offered) {
        return kept.now;
    }
    let mut now = BTreeMap::new();
    for typed in &offered {
        let tree = expression::read(typed, names).ok();
        if let Some(result) = tree.and_then(|tree| result_of(cx, path, &tree)) {
            now.insert(typed.clone(), result);
        }
    }
    let worked = WorkedOut { of: offered, now };
    ui.data_mut(|data| data.insert_temp(offered_id(id), worked.clone()));
    worked.now
}

/// What a formula comes to, where it is more than a number written out: at each rank on a
/// skill's page, and where it names nothing of the game elsewhere.
fn result_of(cx: &mut FormCx, path: &str, value: &Value) -> Option<String> {
    if !value.is_object() {
        return None;
    }
    let at_ranks = ranks::said_at_ranks(cx, &plain_pointer(path), value);
    at_ranks.or_else(|| {
        let result = expression::worked_out(value, &|_| None)?;
        Some(expression::result_typed(result))
    })
}

fn said_wrong(wrong: &Wrong) -> String {
    match &wrong.nearest {
        Some(nearest) => format!("{}. Did you mean {nearest}?", wrong.said),
        None => wrong.said.clone(),
    }
}
