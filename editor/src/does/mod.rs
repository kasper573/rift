//! What a thing does, on its page: the routines it shares with others, how it fights by them, and
//! its script, a diagram of what starts it and what follows what.

mod boost;
pub(crate) mod counted;
mod diagram;
pub mod field;
mod following;
mod kinds;
pub mod line;
mod ranks;
mod renamed;
mod routines;
pub mod row;
pub(crate) mod run;
mod script;
mod strength;
mod told;
pub(crate) mod wiring;

use engine::core::content::serial::TypeTag;
use engine::core::content::{ContentFile, table_of};
use engine::core::script::{
    Behaviour, ComesTo, Expr, RoutineDef, RunnerKind, Says, Script, ValueType, Vocabulary,
    WhileRow, written_nodes,
};
use engine::systems::actor::BodyDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{AREA_RUNNER, AreaModuleKind, OBJECT_RUNNER};
use engine::systems::command::TerminalCommandDef;
use engine::systems::item::ItemDef;
use engine::systems::memory::MemoryDef;
use engine::systems::mount::MOUNT_RUNNER;
use engine::systems::npc::{NPC_RUNNER, NpcDef, NpcSkill};
use engine::systems::quest::QuestDef;
use engine::systems::resource::RESOURCE_RUNNER;
use engine::systems::skill::SkillDef;
use engine::systems::skill::steps::PreferredSkills;
use engine::systems::status::StatusEffectDef;
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::Ui;

pub(crate) use self::boost::{AmountUnit, BoostAmount, unit_at};
pub(crate) use self::diagram::ScriptView;
pub(crate) use self::kinds::{
    FightRoutines, can_stand, fits_now, heading_at, new_way_to_fight, taken_at, terms_of,
};
pub(crate) use self::ranks::RankUsers;
pub(crate) use self::renamed::follow_input;
pub(crate) use self::routines::handed;
pub(crate) use self::script::{
    PageScript, is_node, kinds_in, node_around, node_at, node_of, step_at,
};
pub(crate) use self::strength::StatusGivers;
pub(crate) use self::told::{node_said, rows_told};
use crate::day;
use crate::expression::{self, Itself, ThingKeys, ValueHere};
use crate::forms::{AbsentPart, FormChange, FormCx, plain_pointer};
use crate::project::Project;
use crate::schema;

/// What a value of a node or of a row that lasts is, by the shape its type gives it.
pub(crate) enum Held<'a> {
    Formula,
    /// A formula, or one of these besides.
    Mixed(Vec<&'a Value>),
    Other,
}

/// What the damage steps of a skill that read alike come to at each of its ranks.
pub(crate) struct DamageAtRanks {
    /// Where the amount of the first of them stands in the file.
    pub at: String,
    /// How the page words each of them.
    pub said: String,
    pub steps: usize,
    pub results: Vec<f64>,
}

/// What the damage steps of the skill `value`, the form being of it, come to at each of its
/// `ranks`: a plain number is the same at every rank, and a step whose amount only a use can
/// answer is left out.
pub(crate) fn damage_at_ranks(cx: &mut FormCx, value: &Value, ranks: usize) -> Vec<DamageAtRanks> {
    let (step, amount) = row::COMES_TO;
    let mut found: Vec<DamageAtRanks> = Vec::new();
    let script = value.pointer(field!(Behaviour, script));
    let nodes = script.into_iter().flat_map(written_nodes);
    for (key, node) in nodes.filter(|(_, node)| node.word == step) {
        let Some(stated) = node.body.get(amount) else {
            continue;
        };
        let body_at = format!("{}/{step}", script::node_at("", key));
        let at = format!("{body_at}/{amount}");
        let results = match stated.as_f64() {
            Some(number) => Some(vec![number; ranks]),
            None => ranks::at_ranks(cx, &at, stated),
        };
        let Some(results) = results else {
            continue;
        };
        let shape = schema::field_at(cx.root, value, &body_at).unwrap_or(&Value::Null);
        let owner = runs_as(cx, "");
        let said = row::lay(cx.project, cx.root, step, (shape, node.body), owner).words();
        let alike = |other: &&mut DamageAtRanks| other.said == said && other.results == results;
        match found.iter_mut().find(alike) {
            Some(other) => other.steps += 1,
            None => found.push(DamageAtRanks {
                at,
                said,
                steps: 1,
                results,
            }),
        }
    }
    found
}

/// What the game says of the kind of row that lasts written with `word`, where it is one.
pub(crate) fn lasting(word: &str) -> Option<Says> {
    let known = Vocabulary::get();
    let mut rows = known.row_names();
    rows.any(|row| row == word).then(|| known.row_says(word))
}

/// Whether `rows` is what a row of a list of those that last may be.
pub(crate) fn are_lasting(root: &Value, rows: &Value) -> bool {
    let kinds = schema::alternatives(schema::resolve(root, rows)).first();
    let first = kinds.and_then(|kind| schema::only_field(schema::resolve(root, kind)));
    first.is_some_and(|(word, _)| lasting(word).is_some())
}

/// The sentence of `row`, one of `rows`, where it is one that lasts: `owner` is what has it, where
/// that is known.
pub(crate) fn lasting_said(
    project: &Project,
    root: &Value,
    rows: &Value,
    row: &Value,
    owner: Option<RunnerKind>,
) -> Option<String> {
    let (word, body) = keyed(row).filter(|(word, _)| lasting(word).is_some())?;
    let shape = shape_of(root, rows, word)?;
    Some(row::lay(project, root, word, (shape, body), owner).words())
}

/// What has the list of rows that last at or around `path`, where that is known.
pub(crate) fn lasts_with(cx: &FormCx, path: &str) -> Option<RunnerKind> {
    let (thing, _) = path.split_once(field!(Behaviour, while_active))?;
    runs_as(cx, thing)
}

/// Whether a row that lasts written with `word` can stand in the list at or around `path`, by what
/// has the list.
pub(crate) fn can_last(cx: &FormCx, path: &str, word: &str) -> bool {
    if lasting(word).is_none() {
        return true;
    }
    let owners = Vocabulary::get().row_owners(word);
    let kind = lasts_with(cx, path);
    owners.is_empty() || kind.is_none_or(|kind| owners.contains(&kind))
}

pub(crate) fn can_share(cx: &FormCx, path: &str, routine: &str) -> bool {
    let Some((thing, _)) = path.split_once(field!(Behaviour, routines)) else {
        return true;
    };
    let Some((content, kind)) = cx.content.as_ref().zip(runs_as(cx, thing)) else {
        return true;
    };
    let table = cx.row_table.as_deref().unwrap_or_default();
    let facts = cx.holds(thing, |held| script::facts_of(table, held));
    content
        .by_path::<RoutineDef>(routine)
        .is_none_or(|routine| {
            engine::core::script::can_share(content, kind, facts.unwrap_or_default(), routine)
        })
}

/// What a new row begins as in the list at `path` of `rows`, where those last.
pub(crate) fn fresh_lasting(cx: &FormCx, rows: &Value, path: &str) -> Option<Value> {
    if !are_lasting(cx.root, rows) {
        return None;
    }
    let mut words = std::iter::once(row::BOOSTS).chain(Vocabulary::get().row_names());
    row::fresh(words.find(|word| can_last(cx, path, word))?)
}

pub(crate) fn held<'a>(root: &'a Value, shape: &'a Value) -> Held<'a> {
    match beside_formula(root, schema::non_null(root, shape)) {
        Some(beside) if beside.is_empty() => Held::Formula,
        Some(beside) => Held::Mixed(beside),
        None => Held::Other,
    }
}

/// Whether what `shape` describes may be a formula.
pub(crate) fn holds_formula(root: &Value, shape: &Value) -> bool {
    beside_formula(root, shape).is_some()
}

/// What `shape` may hold beside a formula, where it may hold one: nothing, where it is one.
fn beside_formula<'a>(root: &'a Value, shape: &'a Value) -> Option<Vec<&'a Value>> {
    let shape = schema::resolve(root, shape);
    if is_formula(root, shape) {
        return Some(Vec::new());
    }
    let mut beside = Vec::new();
    let mut found = false;
    for one in schema::alternatives(shape) {
        let one = schema::resolve(root, one);
        if schema::type_names(one) == ["null"] {
            continue;
        }
        match beside_formula(root, one) {
            Some(more) => {
                found = true;
                beside.extend(more);
            }
            None => beside.push(one),
        }
    }
    found.then_some(beside)
}

/// Whether `shape` is a formula's: a number, a yes or no, a text, or a word of the vocabulary.
fn is_formula(root: &Value, shape: &Value) -> bool {
    let among = schema::alternatives(shape);
    among.len() == 4
        && among.iter().any(|one| {
            let said = schema::tagged_variants(root, one);
            said.first()
                .is_some_and(|first| Vocabulary::get().word_names().any(|word| word == first.tag))
        })
}

/// The word a row of one key is written with, and what it holds under it.
pub(crate) fn keyed(row: &Value) -> Option<(&String, &Value)> {
    match row.as_object()?.iter().next() {
        Some(only) if row.as_object()?.len() == 1 => Some(only),
        _ => None,
    }
}

/// The shape of what is written with `word`, among the kinds of row or of node `kinds` describes.
pub(crate) fn shape_of<'a>(root: &'a Value, kinds: &'a Value, word: &str) -> Option<&'a Value> {
    let mut kinds = schema::alternatives(schema::resolve(root, kinds)).iter();
    kinds.find_map(|kind| {
        let kind = schema::resolve(root, kind);
        (schema::required(kind) == [word]).then(|| schema::property(kind, word))
    })
}

/// What a page says of its thing right under its name: how a command is typed.
pub(crate) fn under_name(ui: &mut Ui, cx: &FormCx) {
    if cx.row_table.as_deref() == Some(TerminalCommandDef::TABLE) {
        kinds::typed_as(ui, cx);
    }
}

/// Whether anything may stand under the field at `at` of the page.
pub(crate) fn has_under(cx: &FormCx, at: &str) -> bool {
    let of_creature = cx.row_table.as_deref() == Some(NpcDef::TABLE);
    of_creature && [field!(NpcDef, skills), field!(NpcDef, away)].contains(&at)
}

/// What stands under the field at `at` of the thing `value` on its page:
/// a creature's skills say so while nothing has it use them, and the times it is away can be
/// picked as the times it is there.
pub(crate) fn under_field(ui: &mut Ui, cx: &FormCx, value: &mut Value, at: &str) -> FormChange {
    let mut changed = kinds::skills_unused(ui, cx, value, at);
    changed |= kinds::only_at(ui, cx, value, at);
    changed
}

/// The fields of the thing `value`, which `shape` describes and which stands at `path` of the page,
/// that the form of its type leaves out: those [`show`] draws, and the rows that last where no
/// state of it is one they could last through. The page of several things shows none of their
/// scripts.
pub(crate) fn fields_shown(
    cx: &FormCx,
    shape: &Value,
    value: &Value,
    path: &str,
) -> Vec<&'static str> {
    let own = schema::non_null(cx.root, shape);
    if !is_script(
        cx.root,
        schema::property(own, field_name!(Behaviour, script)),
    ) {
        return Vec::new();
    }
    let has = |field: &&str| !schema::property(own, field).is_null();
    let fields = match cx.several {
        Some(_) => field_names!(Behaviour, script),
        None => field_names!(Behaviour, script, routines, heard_as),
    };
    let mut fields: Vec<&str> = fields.iter().copied().filter(has).collect();
    let rows = field_name!(Behaviour, while_active);
    let holds_some = value.get(rows).and_then(Value::as_array);
    if holds_some.is_none_or(Vec::is_empty) && never_lasts(cx, path) {
        fields.push(rows);
    }
    fields
}

/// Whether `shape` is that of a script.
pub(crate) fn is_script(root: &Value, shape: &Value) -> bool {
    let script = schema::non_null(root, shape);
    !schema::property(script, field_name!(Script, nodes)).is_null()
}

/// The part the pages of things of `table` just made begin with, by where it stands.
pub(crate) fn begins_with(table: Option<&str>) -> Option<&'static str> {
    (table == Some(ItemDef::TABLE)).then_some(field!(Behaviour, while_active))
}

/// Whether the rows that last of the thing at `path` of the page say nothing, no state of it being
/// one they could last through.
fn never_lasts(cx: &FormCx, path: &str) -> bool {
    let kind = runs_as(cx, path);
    let is_routine = cx.row_table.as_deref() == Some(RoutineDef::TABLE);
    !is_routine
        && kind.is_none_or(|kind| {
            let spec = Vocabulary::get().spec(kind);
            spec.lasts_from.is_none()
        })
}

/// What the thing at `path` of a page runs as: for a routine what everything that shares it does,
/// where that is one kind.
fn runs_as(cx: &FormCx, path: &str) -> Option<RunnerKind> {
    let placed = cx.placed();
    // What happens around a part of what is placed is the area's to do.
    if placed.is_some_and(|placed| path.starts_with(&format!("{}/", placed.at))) {
        return Some(AREA_RUNNER);
    }
    if let Some(module) = placed.filter(|placed| placed.at == path) {
        let kind = TypeTag::of_json(&module.written)?;
        let of_the_area = [AreaModuleKind::Place, AreaModuleKind::Life];
        let is_area = of_the_area.into_iter().any(|of| kind == of.tag());
        return Some(if is_area { AREA_RUNNER } else { OBJECT_RUNNER });
    }
    match (cx.row_table.as_deref()?, plain_pointer(path).as_str()) {
        (PropDef::TABLE, "") => {
            let prop = cx.project.read_so_far::<PropDef>(cx.row_key.as_deref()?);
            let harvested = prop.is_some_and(|prop| prop.harvest.is_some());
            Some(if harvested {
                RESOURCE_RUNNER
            } else {
                OBJECT_RUNNER
            })
        }
        (BodyDef::TABLE, at) if at == field!(BodyDef, ridden) => Some(MOUNT_RUNNER),
        (RoutineDef::TABLE, "") => {
            let users = cx.usages.of_content(cx.row_key.as_deref()?);
            let mut kinds = users.files().map(|file| {
                let table = table_of(file)?;
                RunnerKind::named(table)
            });
            let first = kinds.next()??;
            kinds.all(|kind| kind == Some(first)).then_some(first)
        }
        (table, "") => RunnerKind::named(table),
        _ => None,
    }
}

/// Whether what the thing the form is of keeps for good is one value for everyone, there being one
/// of it for all.
fn keeps_for_all(cx: &FormCx) -> bool {
    let table = cx.row_table.as_deref().unwrap_or_default();
    [ItemDef::TABLE, SkillDef::TABLE, StatusEffectDef::TABLE].contains(&table)
}

/// What an expression on the page is typed among, the things of a kind named by `Things` and what
/// one of them holds told by `Holds`.
pub(crate) struct NamesHere<Things, Holds> {
    things: Things,
    holds: Holds,
    values: Option<Vec<ValueHere>>,
    times: Vec<String>,
    owner: Option<RunnerKind>,
    itself: Itself,
    of_the_sky: bool,
}

impl<Things, Holds> NamesHere<Things, Holds>
where
    Things: Fn(&str) -> ThingKeys,
    Holds: Fn(&str, &str) -> Option<ValueType>,
{
    /// The names, for an expression of a field that takes `takes`: one that comes to anything,
    /// where it doesn't say.
    pub fn as_names(&self, takes: Option<ComesTo>) -> expression::Names<'_> {
        expression::Names {
            things: &self.things,
            holds: &self.holds,
            values: self.values.clone(),
            times: self.times.clone(),
            owner: self.owner,
            itself: self.itself,
            of_the_sky: self.of_the_sky,
            takes,
        }
    }
}

/// Whether a value of the shape `shape` is a formula and nothing else.
pub(crate) fn holds_a_formula(root: &Value, shape: &Value) -> bool {
    matches!(held(root, shape), Held::Formula)
}

/// The formula `value` as a line of a page has it, whose own word is `itself`, where every word of
/// it is one a line knows.
pub(crate) fn typed_as(project: &Project, value: &Value, itself: Itself) -> Option<String> {
    let things = |table: &str| project.keys_of(table);
    let names = expression::Names {
        itself,
        ..expression::Names::among(&things)
    };
    expression::typed(value, &names)
}

/// The type of the value the thing of `table` files name by `key` holds, where it holds one.
fn held_in(project: &Project, table: &str, key: &str) -> Option<ValueType> {
    let memory = (table == MemoryDef::TABLE).then(|| project.read::<MemoryDef>(key).ok())??;
    Some(memory.holds.value_type())
}

/// What the field of the shape `field` takes of an expression in the thing `around`, where another
/// field of the thing decides: remembering takes what the memory holds.
pub(crate) fn decided(
    project: &Project,
    root: &Value,
    field: &Value,
    around: &Map<String, Value>,
) -> Option<ComesTo> {
    let beside = schema::comes_to(root, field)?.held_by?;
    let key = around.get(&beside)?.as_str()?;
    let holds = held_in(project, table_of(key)?, key)?;
    Some(ComesTo::one_of([holds]))
}

/// The names an expression at `path` of the page `cx` draws is typed among: with those the values
/// that reach it there go by.
pub(crate) fn names_here<'a>(
    cx: &FormCx<'a>,
    path: &str,
) -> NamesHere<
    impl Fn(&str) -> ThingKeys + use<'a>,
    impl Fn(&str, &str) -> Option<ValueType> + use<'a>,
> {
    let project = cx.project;
    let here = Here::of(cx, path);
    NamesHere {
        things: move |table: &str| project.keys_of(table),
        holds: move |table: &str, key: &str| held_in(project, table, key),
        values: here.values,
        times: day::times_of_the_game(project),
        owner: here.owner,
        itself: here.itself,
        of_the_sky: cx.of_the_sky,
    }
}

/// What can be said by a name where an expression stands.
struct Here {
    /// The values it can read by one: anything may be, where nothing tells.
    values: Option<Vec<ValueHere>>,
    owner: Option<RunnerKind>,
    itself: Itself,
}

impl Here {
    fn of(cx: &FormCx, path: &str) -> Here {
        // The sky is the same for everyone, so a condition of it has nobody to ask of.
        if cx.of_the_sky {
            return Here::told(None, Itself::Unsaid, Vec::new());
        }
        if let Some((thing, node)) = script::node_of(path) {
            let owner = runs_as(cx, thing);
            let script = cx.script.as_ref();
            return Here {
                values: script.and_then(|script| script.values_at(&node)),
                owner,
                itself: Itself::of(owner),
            };
        }
        if let Some((thing, row)) = within_list(path, field!(Behaviour, while_active)) {
            let owner = runs_as(cx, thing);
            return Here {
                values: told_to_row(cx, &path[..path.len() - row.len()], row),
                owner,
                itself: Itself::of(owner),
            };
        }
        if let Some((thing, _)) = within_list(path, field!(Behaviour, routines)) {
            let owner = runs_as(cx, thing);
            return Here::told(owner, Itself::of(owner), Vec::new());
        }
        let owner = cx.row_table.as_deref().and_then(RunnerKind::named);
        let skills = field!(NpcDef, skills);
        if let Some((_, row)) = within_list(path, skills).filter(|_| owner == Some(NPC_RUNNER))
            && row.ends_with(field!(NpcSkill, when))
        {
            let told = PreferredSkills::told(Expr::Bool(true)).into_iter();
            let told = told.filter_map(ValueHere::of);
            return Here::told(owner, Itself::of(owner), told.collect());
        }
        // A condition a thing states by itself is asked of whoever it is about.
        let itself = match Itself::of(Some(owner.unwrap_or(RunnerKind::ANY))) {
            Itself::Nobody => Itself::Unsaid,
            itself => itself,
        };
        Here::told(Some(owner.unwrap_or(RunnerKind::ANY)), itself, Vec::new())
    }

    fn told(owner: Option<RunnerKind>, itself: Itself, values: Vec<ValueHere>) -> Here {
        Here {
            values: Some(values),
            owner,
            itself,
        }
    }
}

/// The thing whose list in its field `list` the value at `path` is in, and where in that it is.
fn within_list<'p>(path: &'p str, list: &str) -> Option<(&'p str, &'p str)> {
    let (thing, within) = path.split_once(&format!("{list}/"))?;
    Some((thing, &path[path.len() - within.len()..]))
}

/// What the value at `within` of the rows that last in the list at `list`, *0/shield/points*, is
/// told beside what it asks: nothing tells while its row doesn't read.
fn told_to_row(cx: &FormCx, list: &str, within: &str) -> Option<Vec<ValueHere>> {
    let mut parts = within.split('/');
    let (index, word, field) = (parts.next()?, parts.next()?, parts.next()?);
    let reader = cx.project.reader();
    let read = |row: &Value| reader.from_json::<WhileRow>(row).ok();
    let read = cx.holds(&format!("{list}{index}"), read)??;
    let told = (read.name() == word).then(|| read.tells(field))?;
    Some(told.into_iter().filter_map(ValueHere::of).collect())
}

/// What the thing `value` does, `shape` being what its type says it holds and `path` where it
/// stands in the file the form is of: every page that shows what a thing does shows it by this.
pub(crate) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    if !value.is_object() {
        return changed;
    }
    let shape = schema::non_null(cx.root, shape);
    let routines = schema::property(shape, field_name!(Behaviour, routines));
    if !routines.is_null() && !is_silent(cx, value, path) {
        let of_creature = path.is_empty() && cx.row_table.as_deref() == Some(NpcDef::TABLE);
        let mut apart = None;
        if of_creature {
            let (edited, row) = kinds::fights(ui, cx, routines, value);
            changed |= edited;
            apart = row;
        }
        changed |= routines::routines(ui, cx, routines, value, path, apart);
    }
    changed |= diagram::show(ui, cx, shape, value, path);
    if path.is_empty() && cx.row_table.as_deref() == Some(StatusEffectDef::TABLE) {
        strength::show(ui, cx);
    }
    changed
}

/// Draws the script of the part at `path` of the thing `value` in all the room there is.
pub(crate) fn show_whole(
    ui: &mut Ui,
    cx: &mut FormCx,
    root: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let shape = match path {
        "" => Some(root),
        path => schema::field_at(root, value, path),
    };
    let shape = shape.map(|shape| schema::non_null(root, shape));
    match (shape, value.pointer_mut(path)) {
        (Some(shape), Some(value)) => diagram::show_whole(ui, cx, shape, value, path),
        _ => FormChange::default(),
    }
}

/// The thing whose script stands at `at` of a file.
pub(crate) fn thing_of_script(at: &str) -> Option<&str> {
    at.strip_suffix(diagram::SCRIPT)
}

/// Whether the page of a thing of the kind says nothing of what it does until it does something.
/// Whether the thing at `path` shows nothing of what it does, doing nothing.
pub(crate) fn is_silent(cx: &FormCx, value: &Value, path: &str) -> bool {
    starts_silent(cx, path) && does_nothing(value)
}

fn starts_silent(cx: &FormCx, path: &str) -> bool {
    let table = cx.row_table.as_deref().unwrap_or_default();
    path.is_empty() && [QuestDef::TABLE, PropDef::TABLE].contains(&table)
}

fn does_nothing(value: &Value) -> bool {
    let routines = value.get(field_name!(Behaviour, routines));
    let routines = routines.and_then(Value::as_array);
    !has_nodes(value) && routines.is_none_or(Vec::is_empty)
}

/// Whether the thing `value` has a script that holds anything.
pub(crate) fn has_nodes(value: &Value) -> bool {
    script_in(value).is_some_and(|script| written_nodes(script).next().is_some())
}

/// The script of the thing `value`, as its file writes it.
fn script_in(value: &Value) -> Option<&Value> {
    value.pointer(field!(Behaviour, script))
}

pub(crate) fn one_more_routine(
    cx: &FormCx,
    shape: &Value,
    value: &Value,
    path: &str,
) -> Option<AbsentPart> {
    let list = schema::property(
        schema::non_null(cx.root, shape),
        field_name!(Behaviour, routines),
    );
    (!list.is_null() && cx.nearby().holds_content(RoutineDef::TABLE))
        .then(|| routines::one_more(value, path))
}

/// Where the thing at `path` of a page, `value`, would have its script, where it has none and its
/// page doesn't show one yet.
pub(crate) fn lacks_script(cx: &FormCx, value: &Value, path: &str) -> Option<String> {
    let at = format!("{path}{}", diagram::SCRIPT);
    (!has_nodes(value) && !cx.is_brought(&at)).then_some(at)
}
