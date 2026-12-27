//! The box an expression is typed in on a form: taken only once all of it reads and comes to what the
//! field takes, with what it comes to beside it where that can be told.

use std::collections::BTreeMap;
use std::ops::Range;

use engine::core::content::ContentFile;
use engine::core::script::{ComesTo, Formula, ValueType};
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::draft::set_draft;
use ui::egui::{Align, Id, Layout, Rect, Ui};
use ui::expression::{ExpressionField, ExpressionHelp, ExpressionLanguage};
use ui::face;
use ui::field::{self, Choice};
use ui::going_on::{Way, WayListed, Ways};
use ui::signature::ValueKind;
use ui::words;

use super::boost::{self, AmountUnit};
use super::following::names_in;
use super::{Held, held, names_here, ranks, row, script};
use crate::expression::{self, Names, Offer, ValueHere, Wrong, kind_of};
use crate::forms::{self, FormChange, FormCx, plain_pointer};
use crate::keymap::EditorKey;
use crate::lists;
use crate::picker;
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

/// The control of `value` where its shape is a formula's, or a formula beside other things: which
/// of them it is, and beside that the box of the one it is.
pub(crate) fn any(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    taking(ui, cx, shape, path, |ui, cx| {
        control(ui, cx, shape, value, path)
    })
}

/// The kind of thing a value of the shape `shape` names, and the words it may be in its place, each
/// with what it is called.
pub(crate) fn thing_or_word<'a>(
    root: &'a Value,
    shape: &'a Value,
) -> Option<(&'a str, Vec<(String, String)>)> {
    if let Some(table) = schema::table_of(schema::non_null(root, shape)) {
        return Some((table, Vec::new()));
    }
    let beside = match held(root, shape) {
        Held::Mixed(beside) if typed_here(root, shape) => beside,
        _ => among(root, shape)?,
    };
    let mut table = None;
    let mut words = Vec::new();
    for (called, kind) in kinds_of(root, &beside, None) {
        match kind {
            MixedKind::Word(word) => words.push((word.as_str()?.to_owned(), called)),
            MixedKind::Thing(of) if table.is_none() => table = Some(of),
            _ => return None,
        }
    }
    Some((table?, words))
}

/// The chip of `value`, of the shape `shape`, as wide as what it names: a thing of `table`, one of
/// `words` or a value that names one.
pub(crate) fn thing(
    ui: &mut Ui,
    cx: &mut FormCx,
    (shape, table, words): (&Value, &str, &[(String, String)]),
    value: &mut Value,
    path: &str,
) -> FormChange {
    taking(ui, cx, shape, path, |ui, cx| {
        let handed = values_naming(cx, table, path);
        let read = value_read(cx, value);
        let mut picked = read
            .or_else(|| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let besides = (table, words.to_vec(), handed.clone());
        if !picker::fitted_row(ui, cx, besides, &mut picked, path) {
            return FormChange::default();
        }
        *value = as_picked(&handed, picked);
        FormChange::at(path)
    })
}

/// The box of the count `value`, of the shape `shape`, which stands close to what it counts. It
/// `begins` empty, to be typed in at once.
pub(crate) fn count(
    ui: &mut Ui,
    cx: &mut FormCx,
    (shape, begins): (&Value, bool),
    value: &mut Value,
    path: &str,
) -> FormChange {
    taking(ui, cx, shape, path, |ui, cx| {
        if begins {
            set_draft(ui, line_id(ui, path), "");
            cx.waits_at(path);
        }
        line(
            ui,
            cx,
            (None, schema::comes_to(cx.root, shape), true),
            value,
            path,
        )
    })
}

/// What `draw` shows of the value at `path`, of the shape `shape`, where a value being dragged can be
/// let go if it fits.
fn taking(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    path: &str,
    draw: impl FnOnce(&mut Ui, &mut FormCx) -> FormChange,
) -> FormChange {
    let within = cx.in_hand.as_ref().map_or(0, |held| held.places.len());
    let drawn = ui.scope(|ui| draw(ui, cx));
    let takes = cx.decided.clone();
    if let Some(held) = &mut cx.in_hand
        && let Some(said) = said_in(cx.root, shape, takes, &held.value)
    {
        let room = drawn.response.rect;
        let place = HandedPlace {
            at: path.to_owned(),
            room,
            said,
        };
        // Under the fields it holds, which take the value before it does.
        held.places.insert(within, place);
    }
    drawn.inner
}

/// A value being dragged from the node that hands it on, over the node whose fields are drawn.
pub(crate) struct ValueInHand {
    pub value: ValueHere,
    /// Where it can be let go.
    pub places: Vec<HandedPlace>,
}

/// A field that takes a value being dragged.
pub(crate) struct HandedPlace {
    pub at: String,
    pub room: Rect,
    /// What it holds once the value is let go in it.
    said: Value,
}

impl ValueInHand {
    pub fn new(value: ValueHere) -> ValueInHand {
        let places = Vec::new();
        ValueInHand { value, places }
    }

    /// What the field at `place` holds once the value is let go in it.
    pub fn said_at(self, place: &str) -> Option<Value> {
        let mut places = self.places.into_iter();
        places
            .find(|taken| taken.at == place)
            .map(|taken| taken.said)
    }
}

/// What a field of the shape `shape` holds so as to be what `handed` is, where it can.
fn said_in(
    root: &Value,
    shape: &Value,
    decided: Option<ComesTo>,
    handed: &ValueHere,
) -> Option<Value> {
    let (beside, typed) = match held(root, shape) {
        Held::Formula => (Vec::new(), true),
        Held::Mixed(beside) if typed_here(root, shape) => (beside, true),
        _ => (among(root, shape)?, false),
    };
    let tables = (beside.iter()).filter_map(|one| schema::table_of(schema::resolve(root, one)));
    if tables.into_iter().any(|table| handed.names_one_of(table)) {
        return Some(expression::value_named(&handed.name));
    }
    let takes = decided.or_else(|| schema::comes_to(root, shape));
    typed.then(|| handed.taken_by(takes.as_ref()))?
}

fn control(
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
            Some(among) => mixed(ui, cx, (&among, None), value, path),
            None => forms::value(ui, cx, shape, value, path),
        },
    }
}

/// What a value of several shapes may be.
enum MixedKind<'a> {
    Word(Value),
    Fields(&'a Value),
    /// A thing of a table.
    Thing(&'a str),
    Formula(&'a Value),
}

/// The kinds `beside` describes, and a formula of the shape `typed` where one can be typed.
fn kinds_of<'a>(
    root: &'a Value,
    beside: &[&'a Value],
    typed: Option<&'a Value>,
) -> Vec<(String, MixedKind<'a>)> {
    let mut kinds = Vec::new();
    for shape in beside {
        let one = schema::resolve(root, shape);
        match schema::kind(root, one) {
            SchemaKind::Object => kinds.push((schema::told_as(one), MixedKind::Fields(one))),
            SchemaKind::Const(word) => {
                let said = schema::title(word.as_str().unwrap_or_default());
                kinds.push((said, MixedKind::Word(word.clone())));
            }
            SchemaKind::Enum(words) => kinds.extend(words.into_iter().map(|word| {
                let said = schema::called(root, one, &word);
                (said, MixedKind::Word(Value::String(word)))
            })),
            _ => {
                if let Some(table) = schema::table_of(one) {
                    let said = words::capitalised(&lists::one_of_kind(table));
                    kinds.push((said, MixedKind::Thing(table)));
                }
            }
        }
    }
    // Where only an input that names a thing would do, it is picked with the things.
    let typed = typed.filter(|shape| {
        schema::comes_to(root, shape)
            .is_none_or(|takes| takes.held_by.is_some() || !takes.types.is_empty())
    });
    if let Some(shape) = typed {
        let takes = schema::comes_to(root, shape);
        let said = match AmountUnit::of_share(shape) {
            Some(AmountUnit::Percent) => "Percentage",
            _ if takes_a(takes.as_ref(), ValueType::Number) => "Amount",
            _ => "Expression",
        };
        kinds.push((said.to_owned(), MixedKind::Formula(shape)));
    }
    kinds
}

/// A value that is one of the things `beside`, or a formula where it is of the shape `typed`: which
/// it is, in a dropdown, and what that one is picked or typed as beside it.
fn mixed(
    ui: &mut Ui,
    cx: &mut FormCx,
    (beside, typed): (&[&Value], Option<&Value>),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let kinds = kinds_of(cx.root, beside, typed);
    if let [(_, only)] = &kinds[..] {
        return own_box(ui, cx, only, value, path);
    }
    let held = (kinds.iter()).position(|(_, kind)| is_of(cx, kind, value, path));
    // One picked with nothing to begin as waits for what is typed or picked in its box.
    let waits = ui.id().with(path).with("kind picked");
    let waiting: Option<(usize, Value)> = ui.data(|data| data.get_temp(waits));
    let waiting = waiting
        .filter(|(_, over)| over == value)
        .map(|(kind, _)| kind);
    let typed = |(_, kind): &(String, MixedKind)| matches!(kind, MixedKind::Formula(_));
    let at = waiting.or(held).or_else(|| kinds.iter().position(typed));
    let titles: Vec<Choice> = (kinds.iter())
        .map(|(title, _)| Choice { title, about: None })
        .collect();
    let mut changed = FormChange::default();
    let picks_a_thing = at.is_some_and(|at| matches!(kinds[at].1, MixedKind::Thing(_)));
    let beside = if picks_a_thing { BESIDE_NAME } else { BESIDE };
    let kinds_box = if cx.in_node {
        field::kinds_close
    } else {
        field::kinds
    };
    let layout = if ui.available_width() < beside {
        Layout::top_down(Align::Min)
    } else {
        Layout::left_to_right(Align::Min)
    };
    ui.with_layout(layout, |ui| {
        if cx.in_node {
            ui.spacing_mut().item_spacing.x = IN_NODE;
        }
        let name = cx.name_at(path);
        let (_, picked) = ui
            .push_id(path, |ui| kinds_box(ui, &name, &titles, at))
            .inner;
        if let Some(picked) = picked {
            cx.forget(path);
            match begins_as(cx, &kinds[picked].1) {
                Some(fresh) => {
                    *value = fresh;
                    changed = FormChange::at(path);
                }
                None => {
                    ui.data_mut(|data| data.insert_temp(waits, (picked, value.clone())));
                    cx.waits_at(path);
                }
            }
            return;
        }
        let Some(at) = at else {
            return;
        };
        let mut own = if held == Some(at) {
            value.clone()
        } else {
            cx.says_while_empty(None);
            Value::Null
        };
        let edited = ui.vertical(|ui| own_box(ui, cx, &kinds[at].1, &mut own, path));
        if edited.inner.is_some() {
            *value = own;
            changed = edited.inner;
        }
    });
    if changed.is_some() {
        ui.data_mut(|data| data.remove_temp::<(usize, Value)>(waits));
    }
    changed
}

/// The least room in which the box of a value stands beside the kind of it, and one that shows a
/// name with the way to its page.
const BESIDE: f32 = 200.0;
const BESIDE_NAME: f32 = 280.0;
/// How far apart the two stand in a node, where an amount called by a word has just the room.
const IN_NODE: f32 = 4.0;

/// The box of `value`, which is of the kind `kind` or nothing yet.
fn own_box(
    ui: &mut Ui,
    cx: &mut FormCx,
    kind: &MixedKind,
    value: &mut Value,
    path: &str,
) -> FormChange {
    match kind {
        MixedKind::Word(_) => FormChange::default(),
        MixedKind::Fields(fields) => forms::value(ui, cx, fields, value, path),
        MixedKind::Formula(shape) => counted(ui, cx, shape, value, path),
        MixedKind::Thing(table) => {
            let handed = values_naming(cx, table, path);
            let read = value_read(cx, value);
            let mut picked = read
                .or_else(|| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            let listed: Vec<&str> = handed.iter().map(String::as_str).collect();
            if !forms::reference_or_input(ui, cx, (table, &listed), &mut picked, path) {
                return FormChange::default();
            }
            *value = as_picked(&handed, picked);
            cx.forget(path);
            FormChange::at(path)
        }
    }
}

/// What a field holds once `picked` is picked in it: one of the values `handed` on to it by its name,
/// or else a thing or a word.
fn as_picked(handed: &[String], picked: String) -> Value {
    if handed.contains(&picked) {
        expression::value_named(&picked)
    } else {
        Value::String(picked)
    }
}

/// Whether `value`, which stands at `path`, is of the kind `kind`: anything a formula's box is left
/// with is a formula.
fn is_of(cx: &FormCx, kind: &MixedKind, value: &Value, path: &str) -> bool {
    match kind {
        MixedKind::Word(word) => value == word,
        MixedKind::Fields(_) => value.is_object() && expression::word_of(value).is_none(),
        MixedKind::Thing(table) => match (value.as_str(), value_read(cx, value)) {
            (_, Some(read)) => values_naming(cx, table, path).contains(&read),
            (Some(named), None) => match engine::core::content::table_of(named) {
                Some(of) => of == *table,
                None => rules::lists(table),
            },
            (None, None) => false,
        },
        MixedKind::Formula(_) => !value.is_null(),
    }
}

/// What a value just picked to be of the kind `kind` is: nothing where that is still to be told.
fn begins_as(cx: &FormCx, kind: &MixedKind) -> Option<Value> {
    match kind {
        MixedKind::Word(word) => Some(word.clone()),
        MixedKind::Fields(fields) => Some(schema::template(cx.root, fields, cx.nearby())),
        MixedKind::Thing(_) => None,
        MixedKind::Formula(shape) => {
            let among = schema::alternatives(schema::non_null(cx.root, shape));
            let formula = among
                .iter()
                .find(|one| super::holds_a_formula(cx.root, one))?;
            schema::usual(formula).cloned()
        }
    }
}

/// The values handed on to what stands at `path` that name a thing of `table`.
fn values_naming(cx: &FormCx, table: &str, path: &str) -> Vec<String> {
    let handed = names_here(cx, path).values.unwrap_or_default();
    let naming = handed.iter().filter(|value| value.names_one_of(table));
    naming.map(|value| value.name.clone()).collect()
}

/// The name `value` reads what is handed on to it by, where it is that and nothing else.
fn value_read(cx: &FormCx, value: &Value) -> Option<String> {
    let formula = value.is_object().then(|| cx.project.reader());
    let formula: Formula = formula?.from_json(value).ok()?;
    formula.as_value().map(str::to_owned)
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
        None => line(ui, cx, (None, takes, false), value, path),
    }
}

/// The box the formula `value` is typed in, which `takes` what its field does something with. One
/// counted in percent takes the sign after it, and one that stands `close` to other boxes has no mark
/// beside it.
pub(super) fn line(
    ui: &mut Ui,
    cx: &mut FormCx,
    (unit, takes, close): (Option<AmountUnit>, Option<ComesTo>, bool),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let here = names_here(cx, path);
    let names = here.as_names(takes);
    let held = match &*value {
        Value::Null => String::new(),
        tree => expression::typed(tree, &names).unwrap_or_default(),
    };
    let id = line_id(ui, path);
    let focus = cx.takes_wait(path);
    let kinds = kinds_taken(names.takes.as_ref());
    let hint = cx.said_while_empty().unwrap_or_default();
    let language = FieldLanguage {
        names: &names,
        unit,
        of_several: cx.several.is_some(),
        now: worked_out_now(ui, cx, (id, path), &names),
    };
    let wrong = !value.is_null() && cx.wrong_at(path).is_some();
    let wraps = cx.in_node;
    let mut told = None;
    let mut left = false;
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
            wraps,
            close,
        };
        let shown = field.show(ui, draft, &language);
        left = shown.line.lost_focus();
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
        let confirmed = left && ui.input(|input| EditorKey::Confirm.pressed(input));
        return if confirmed && waits_for_a_node(cx, value, path) {
            FormChange::at(path)
        } else {
            FormChange::default()
        };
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

/// What the draft of the line at `path` typed in `ui` is kept under.
fn line_id(ui: &Ui, path: &str) -> Id {
    ui.id().with(path).with("formula")
}

/// Whether `value`, which stands at `path`, reads what the ways to its node hand on, from none of the
/// nodes there.
fn waits_for_a_node(cx: &FormCx, value: &Value, path: &str) -> bool {
    let around = script::node_of(path).zip(cx.script.as_ref());
    around.is_some_and(|((_, key), script)| script.waits_for(&key, &names_in(value)))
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
            heading: format!("{}. Nearest:", wrong.said),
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
        Some(nearest) => format!("{}. The nearest word is {nearest}", wrong.said),
        None => wrong.said.clone(),
    }
}
