//! The box a formula is typed in: a line of words and names that says what it reads as, offers
//! how to go on, marks the stretch that doesn't read, and is taken only once all of it does.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::core::script::Formula;
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::egui::text::{LayoutJob, TextFormat};
use ui::egui::{self, Stroke, TextBuffer, TextEdit, Ui};
use ui::{face, ink, input};

use super::boost::AmountUnit;
use super::formula::{self, Names, Offer, Wrong};
use super::going_on::{self, GoingOn, Way, Ways, caret_in};
use super::{Held, boost, held, inputs_of, names_here, outline, ranks, row};
use crate::forms::{self, FormChange, FormCx, plain_pointer};
use crate::project::Project;
use crate::relative::{is_relative, number_typed};
use crate::rules;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownFormula};

/// Whether a value of the shape `shape` is typed on a formula's line.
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
/// line to type it on, with what else it may be to pick beside it.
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
                let on = value.is_object() && formula::word_of(value).is_none();
                let said = schema::told_as(one).to_lowercase();
                if ui.selectable_label(on, face::body(said)).clicked() && !on {
                    *value = schema::template(root, one, cx.nearby());
                    cx.state.accept(path);
                    changed = FormChange::at(path);
                }
                if value.is_object() && formula::word_of(value).is_none() {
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
                        formula::input_named(&picked)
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

/// The line the formula `value` is typed on.
pub(crate) fn line(ui: &mut Ui, cx: &mut FormCx, value: &mut Value, path: &str) -> FormChange {
    line_in(ui, cx, None, value, path)
}

/// The formula `value`, of the shape `shape`, on its line, with what it is counted in beside it
/// where that is said.
fn counted(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    match boost::unit_at(cx, shape, path) {
        Some(unit) => boost::amount(ui, cx, unit, value, path),
        None => line(ui, cx, value, path),
    }
}

/// The line the formula `value`, counted in `unit`, is typed on, which takes a per cent sign after
/// what is counted in per cent.
pub(super) fn line_in(
    ui: &mut Ui,
    cx: &mut FormCx,
    unit: Option<AmountUnit>,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let here = names_here(cx, true);
    let names = here.as_names();
    let held = match &*value {
        Value::Null => String::new(),
        tree => formula::typed(tree, &names).unwrap_or_default(),
    };
    let read =
        |typed: &str| formula::read(unit.map_or(typed, |unit| unit.without_sign(typed)), &names);
    let id = ui.id().with(path).with("formula");
    let asked = cx
        .row_key
        .as_deref()
        .is_some_and(|key| outline::asked_for(ui, key, path));
    let hint = cx
        .said_while_empty()
        .unwrap_or_else(|| "A number, or a formula".to_owned());
    let box_id = id.with("box");
    let now = worked_out_now(cx, path, &names, going_on::offered(ui, box_id));
    let of_several = cx.several.is_some();
    // Typed on several things at once, a number is taken as any other field of theirs takes one.
    let number = |typed: &str| {
        let signed = is_relative(typed) || typed.trim().starts_with('=');
        let typed = unit.map_or(typed, |unit| unit.without_sign_unless_relative(typed));
        number_typed(typed, Some(1.0), false).filter(|_| of_several && signed)
    };
    let mut told = None;
    let typed = forms::boxed(ui, cx, id, &held, path, |ui, draft| {
        let wrong_in = |draft: &str| {
            let typed = !draft.trim().is_empty() && number(draft).is_none();
            typed.then(|| read(draft).err()).flatten()
        };
        let wrong = wrong_in(draft);
        let mark = wrong.as_ref().map(|wrong| wrong.at.clone());
        let mut lay = |ui: &Ui, text: &dyn TextBuffer, wrap: f32| -> Arc<egui::Galley> {
            let text = text.as_str();
            let plain = TextFormat {
                font_id: face::Face::Mono.id(13.0),
                color: ink::INK,
                ..TextFormat::default()
            };
            let mut job = LayoutJob::default();
            job.wrap.max_width = wrap;
            job.keep_trailing_whitespace = true;
            match &mark {
                Some(at)
                    if at.end <= text.len()
                        && text.is_char_boundary(at.start)
                        && text.is_char_boundary(at.end) =>
                {
                    let wrong = TextFormat {
                        color: ink::RUBRIC,
                        underline: Stroke::new(1.5, ink::RUBRIC),
                        ..plain.clone()
                    };
                    job.append(&text[..at.start], 0.0, plain.clone());
                    job.append(&text[at.clone()], 0.0, wrong);
                    job.append(&text[at.end..], 0.0, plain);
                }
                _ => job.append(text, 0.0, plain),
            }
            ui.painter().layout_job(job)
        };
        let going_on = GoingOn::begin(ui, box_id);
        let response = input::boxed(ui, None, |ui| {
            let edit = input::unframed(TextEdit::singleline(draft))
                .id(box_id)
                .lock_focus(going_on.holds_keys())
                .hint_text(face::small_faint(hint.as_str()))
                .layouter(&mut lay);
            ui.add(edit)
        });
        if asked {
            response.request_focus();
        }
        let wrong = if response.changed() {
            wrong_in(draft)
        } else {
            wrong
        };
        let caret = caret_in(ui, box_id, draft);
        let whom = row::says_whom(path) && names.known.nobody() && draft.trim().is_empty();
        let ways = if whom {
            Ways::of(0..draft.len(), formula::whom_offers())
        } else {
            ways_on(draft, caret, &names, wrong.as_ref(), &now)
        };
        let offered = going_on.end(ui, &response, draft, &ways);
        if shown::probed(ui.ctx()) {
            told = Some(ShownFormula {
                pointer: path.to_owned(),
                text: draft.clone(),
                rect: response.rect,
                offers: offered,
                result: None,
                wrong: wrong.map(|wrong| (wrong.at.start, wrong.at.end, said_wrong(&wrong))),
                typing: response.has_focus(),
            });
        }
        response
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
    if let Some(number) = number(&typed) {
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
    let bare = unit.map_or(typed.as_str(), |unit| unit.without_sign(&typed));
    match read_line(cx.project, bare, &names) {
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

/// The formula `typed` is, as a file holds it, or why the game reads none in it.
pub(super) fn read_line(project: &Project, typed: &str, names: &Names) -> Result<Value, String> {
    let tree = formula::read(typed, names).map_err(|wrong| said_wrong(&wrong))?;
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

/// What each of the words `offered` comes to by itself, of those that come to something.
fn worked_out_now(
    cx: &mut FormCx,
    path: &str,
    names: &Names,
    offered: Vec<String>,
) -> BTreeMap<String, String> {
    let mut now = BTreeMap::new();
    for word in offered {
        let tree = formula::read(&word, names).ok();
        if let Some(result) = tree.and_then(|tree| result_of(cx, path, &tree)) {
            now.insert(word, result);
        }
    }
    now
}

/// What a formula comes to, where it is more than a number written out: at each rank on a
/// skill's page, and where it names nothing of the game elsewhere.
fn result_of(cx: &mut FormCx, path: &str, value: &Value) -> Option<String> {
    if !value.is_object() {
        return None;
    }
    let at_ranks = ranks::said_at_ranks(cx, &plain_pointer(path), value);
    at_ranks.or_else(|| {
        let result = formula::worked_out(value, &|_| None)?;
        Some(formula::result_typed(result))
    })
}

fn said_wrong(wrong: &Wrong) -> String {
    match &wrong.nearest {
        Some(nearest) => format!("{}. Did you mean {nearest}?", wrong.said),
        None => wrong.said.clone(),
    }
}

/// The ways to go on at `caret`, a byte of the line `draft`: the words and names that fit, each
/// with what it comes to where `now` knows that, or, where none does, the right word nearest to
/// the one that is wrong.
fn ways_on(
    draft: &str,
    caret: usize,
    names: &Names,
    wrong: Option<&Wrong>,
    now: &BTreeMap<String, String>,
) -> Ways {
    let (stretch, offers) = formula::offers(draft, caret, names);
    if !offers.is_empty() {
        let offers = offers.into_iter().map(|offer| Offer {
            means: match now.get(&offer.text) {
                Some(now) if offer.means.is_empty() => format!("= {now}"),
                Some(now) => format!("{} = {now}", offer.means),
                None => offer.means,
            },
            ..offer
        });
        return Ways::of(stretch, offers.collect());
    }
    let Some((wrong, nearest)) = wrong.and_then(|wrong| Some((wrong, wrong.nearest.clone()?)))
    else {
        return Ways::default();
    };
    let marked = &draft[wrong.at.clone()];
    let begins = wrong.at.start + marked.len() - marked.trim_start().len();
    Ways {
        stretch: begins..begins + marked.trim().len(),
        heading: format!("{}. Did you mean:", wrong.said),
        ways: vec![Way {
            said: nearest.clone(),
            means: String::new(),
            types: nearest,
        }],
    }
}
