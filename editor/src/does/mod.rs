//! What a thing does, on its page: the rows that last while its state does, the headings with
//! their steps, the topics a talk jumps to and the routines it shares with others. Every list is
//! an outline read from top to bottom, each row a sentence.

mod boost;
pub(crate) mod counted;
pub mod field;
mod kinds;
mod menu;
mod outline;
pub mod quest_talk;
mod ranks;
pub mod row;
pub(crate) mod run;
pub(crate) mod status_step;
mod strength;
pub mod talk;
mod told;

use std::collections::BTreeMap;

use engine::core::content::serial::TypeTag;
use engine::core::content::{ContentFile, locate, table_of};
use engine::core::script::{
    Ask, Behaviour, ComesTo, Facts, Heading, Me, NoHeading, RoutineDef, RunnerKind, Them, Trigger,
    ValueType, Vocabulary,
};
use engine::field;
use engine::systems::actor::BodyDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{AREA_RUNNER, AreaModuleKind, OBJECT_RUNNER};
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::systems::item::{ItemDef, ItemSort};
use engine::systems::memory::MemoryDef;
use engine::systems::mount::MOUNT_RUNNER;
use engine::systems::npc::{NPC_RUNNER, NpcDef};
use engine::systems::quest::QuestDef;
use engine::systems::resource::RESOURCE_RUNNER;
use engine::systems::skill::{SkillDef, Targeting};
use engine::systems::status::StatusEffectDef;
use serde_json::{Map, Value};
use ui::egui::{self, Id, Ui};
use ui::glyph::Mark;
use ui::{controls, face, list_row, sheet};

pub(crate) use self::boost::{AmountUnit, BoostAmount, in_words, unit_at};
pub(crate) use self::kinds::{barred, can_stand, heading_at, new_way_to_fight, taken_at, terms_of};
pub(crate) use self::menu::{StepMade, new_thing_in_step};
pub(crate) use self::outline::handed;
use self::outline::{Act, Draft, DraftStands, ListLook, Outline};
pub(crate) use self::ranks::RankUsers;
pub(crate) use self::strength::StatusGivers;
pub(crate) use self::told::{rows_told, topic_step};
use crate::day;
use crate::expression::{self, Comes, InputName, KeptHere, Known};
use crate::forms::{self, AddedKind, FormChange, FormCx, FoundBy, ListEdit, plain_pointer};
use crate::project::Project;
use crate::schema::{self, SchemaKind};
use crate::views::skill;

/// What a value on a page of steps is, by the shape its type gives it.
pub(crate) enum Held<'a> {
    /// A list of steps, whose rows are of this shape.
    Steps(&'a Value),
    /// A list of steps done when a step fails, or the word that has the list go on.
    Else(&'a Value),
    Formula,
    /// A formula, or one of these besides.
    Mixed(Vec<&'a Value>),
    Other,
}

/// The kinds of row the lists of what a thing does hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rows {
    Steps,
    Headings,
    Lasting,
}

/// What the rows of a list are, `items` being the shape of each, told by the word its first kind
/// is written with.
pub(crate) fn rows_of(root: &Value, items: &Value) -> Option<Rows> {
    let first = schema::alternatives(schema::resolve(root, items)).first()?;
    let (word, _) = schema::only_field(schema::resolve(root, first))?;
    let known = Vocabulary::get();
    if known.step_names().any(|step| step == word) {
        Some(Rows::Steps)
    } else if known.trigger_names().any(|heading| heading == word) {
        Some(Rows::Headings)
    } else if known.row_names().any(|row| row == word) {
        Some(Rows::Lasting)
    } else {
        None
    }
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
    let mut asked = Vec::new();
    for (name, held) in value.as_object().into_iter().flatten() {
        amounts(&format!("/{}", locate::escape(name)), held, &mut asked);
    }
    let mut found: Vec<DamageAtRanks> = Vec::new();
    for (at, amount) in asked {
        let results = match amount.as_f64() {
            Some(number) => Some(vec![number; ranks]),
            None => ranks::at_ranks(cx, &at, amount),
        };
        let Some(results) = results else {
            continue;
        };
        let said = said_at(cx, value, &at).unwrap_or_default();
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

/// How the page of `value`, the form being of it, words the step that holds the value at `at`.
fn said_at(cx: &FormCx, value: &Value, at: &str) -> Option<String> {
    let (step, _) = at.rsplit_once('/')?;
    let (_, word) = step.rsplit_once('/')?;
    let shape = schema::resolve(cx.root, schema::field_at(cx.root, value, step)?);
    let body = value.pointer(step)?;
    let owner = Owner::of(cx, "");
    let under = step.match_indices('/').nth(2).map(|(end, _)| &step[..end]);
    let heading = under.and_then(|heading| value.pointer(heading));
    let answers = heading.and_then(|heading| owner.answers(cx.project, heading));
    Some(row::lay(cx, row::step_said(word)?, shape, body, owner.knows(answers)).words())
}

/// Every amount a damage step under `value`, at `at` of its file, states.
fn amounts<'v>(at: &str, value: &'v Value, found: &mut Vec<(String, &'v Value)>) {
    let (step, amount) = row::COMES_TO;
    match value {
        Value::Array(rows) => {
            for (index, row) in rows.iter().enumerate() {
                amounts(&format!("{at}/{index}"), row, found);
            }
        }
        Value::Object(fields) => {
            let stated = fields
                .get(step)
                .filter(|_| fields.len() == 1)
                .and_then(|body| body.get(amount));
            if let Some(stated) = stated {
                found.push((format!("{at}/{step}/{amount}"), stated));
                return;
            }
            for (name, held) in fields {
                amounts(&format!("{at}/{}", locate::escape(name)), held, found);
            }
        }
        _ => {}
    }
}

/// Whether `shape` is a list of rows that last, which stand in no order.
pub(crate) fn last(root: &Value, shape: &Value) -> bool {
    matches!(
        schema::kind(root, schema::non_null(root, shape)),
        SchemaKind::Array(rows) if rows_of(root, rows) == Some(Rows::Lasting)
    )
}

pub(crate) fn held<'a>(root: &'a Value, shape: &'a Value) -> Held<'a> {
    let shape = schema::non_null(root, shape);
    if let Some(rows) = steps_in(root, shape) {
        return Held::Steps(rows);
    }
    match beside_formula(root, shape) {
        Some(beside) if beside.is_empty() => return Held::Formula,
        Some(beside) => return Held::Mixed(beside),
        None => {}
    }
    if let [one, other] = schema::alternatives(shape)
        && (goes_on(root, shape).is_some())
        && let Some(rows) = [one, other]
            .into_iter()
            .find_map(|list| steps_in(root, schema::resolve(root, list)))
    {
        return Held::Else(rows);
    }
    Held::Other
}

/// The word that has a list go on past a step that failed, where `shape` is a choice between that
/// word and steps to do first.
pub(crate) fn goes_on(root: &Value, shape: &Value) -> Option<Value> {
    let shape = schema::non_null(root, shape);
    schema::alternatives(shape)
        .iter()
        .find_map(|one| match schema::kind(root, one) {
            SchemaKind::Const(word) => Some(word.clone()),
            SchemaKind::Enum(words) if words.len() == 1 => Some(Value::String(words[0].clone())),
            _ => None,
        })
}

/// The shape of the rows of `shape`, where it is a list of steps.
fn steps_in<'a>(root: &'a Value, shape: &'a Value) -> Option<&'a Value> {
    match schema::kind(root, shape) {
        SchemaKind::Array(items) if rows_of(root, items) == Some(Rows::Steps) => {
            Some(schema::resolve(root, items))
        }
        _ => None,
    }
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

/// The shape of what the row written with `word` holds, among the kinds `rows` describes.
pub(crate) fn shape_of<'a>(root: &'a Value, rows: &'a Value, word: &str) -> Option<&'a Value> {
    schema::alternatives(schema::resolve(root, rows))
        .iter()
        .find_map(|kind| {
            let (written, shape) = schema::only_field(schema::resolve(root, kind))?;
            (written == word).then_some(shape)
        })
}

/// The fields of a thing that say what it does, each by its name and its shape.
#[derive(Default)]
struct Parts<'a> {
    lasting: Option<(&'a str, &'a Value)>,
    headings: Option<(&'a str, &'a Value)>,
    topics: Option<(&'a str, &'a Value)>,
    routines: Option<(&'a str, &'a Value)>,
    /// Lists of steps that stand in a field of their own.
    lists: Vec<(&'a str, &'a Value)>,
}

impl<'a> Parts<'a> {
    fn of(root: &'a Value, shape: &'a Value) -> Parts<'a> {
        let mut parts = Parts::default();
        let shape = schema::non_null(root, shape);
        for (name, field) in schema::properties(shape) {
            let held_shape = schema::non_null(root, field);
            match schema::kind(root, held_shape) {
                SchemaKind::Array(items) => match rows_of(root, items) {
                    Some(Rows::Lasting) => parts.lasting = Some((name, field)),
                    Some(Rows::Headings) => parts.headings = Some((name, field)),
                    Some(Rows::Steps) => parts.lists.push((name, field)),
                    None => {
                        let names_routine = schema::properties(schema::resolve(root, items))
                            .iter()
                            .any(|(_, held)| schema::table_of(held) == Some(RoutineDef::TABLE));
                        if names_routine {
                            parts.routines = Some((name, field));
                        }
                    }
                },
                SchemaKind::Map(values) if matches!(held(root, values), Held::Steps(_)) => {
                    parts.topics = Some((name, field));
                }
                _ => {}
            }
        }
        parts
    }

    fn any(&self) -> bool {
        self.headings.is_some() || !self.lists.is_empty()
    }

    fn names(&self) -> Vec<&'a str> {
        let named = [self.lasting, self.headings, self.topics, self.routines];
        let mut names: Vec<&str> = named.into_iter().flatten().map(|(name, _)| name).collect();
        names.extend(self.lists.iter().map(|(name, _)| *name));
        names
    }
}

/// What a page says of its thing right under its name: how a command is typed.
pub(crate) fn under_name(ui: &mut Ui, cx: &FormCx) {
    if cx.row_table.as_deref() == Some(TerminalCommandDef::TABLE) {
        kinds::typed_as(ui, cx);
    }
}

/// What stands under the field at `at` of the thing `value`, of the shape `shape`, on its page:
/// a creature's skills say so while nothing has it use them, and the times it is away can be
/// picked as the times it is there.
pub(crate) fn under_field(
    ui: &mut Ui,
    cx: &FormCx,
    shape: &Value,
    value: &mut Value,
    at: &str,
) -> FormChange {
    let mut changed = kinds::skills_unused(ui, cx, shape, value, at);
    changed |= kinds::only_at(ui, cx, value, at);
    changed
}

/// What the open row at `path` of a list of the page holds beside its fields, and the edit of
/// the list it asks for: a creature's skill says whether it is its basic attack.
pub(crate) fn in_entry(ui: &mut Ui, cx: &mut FormCx, path: &str) -> Option<ListEdit> {
    kinds::basic_attack(ui, cx, path)
}

/// The fields of the thing `shape` describes that [`show`] draws, which the form of its type
/// leaves out: none where it is nothing that does anything.
pub(crate) fn fields_shown<'a>(root: &'a Value, shape: &'a Value) -> Vec<&'a str> {
    let parts = Parts::of(root, shape);
    if !parts.any() {
        return Vec::new();
    }
    let mut names = parts.names();
    let heard_as = field!(Behaviour, heard_as).trim_start_matches('/');
    let own = schema::properties(schema::non_null(root, shape));
    names.extend(
        own.iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| *name == heard_as),
    );
    names
}

/// Whose page it is, as far as it tells what its steps may be.
pub(crate) struct Owner {
    pub table: String,
    /// What it runs as, when it is a thing of a file of its own.
    pub kind: Option<RunnerKind>,
    /// How it is had, when it is an item.
    borne: Option<Borne>,
    /// Whether it lands on several at once, when it is a skill the game has loaded.
    lands_on_several: Option<bool>,
}

/// How whoever has an item has it, which its category decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Borne {
    /// Worn or held.
    Worn,
    Carried,
    /// It has no category yet.
    Undecided,
}

impl Borne {
    fn of(cx: &FormCx) -> Borne {
        let laid = cx
            .row_key
            .as_deref()
            .and_then(|key| cx.project.laid_json(key));
        let category = laid
            .as_deref()
            .and_then(|laid| laid.pointer(field!(ItemDef, category)));
        match category.map(|category| cx.project.reader().from_json::<ItemSort>(category)) {
            Some(Ok(ItemSort::Equipment(_))) => Borne::Worn,
            Some(Ok(ItemSort::Material)) => Borne::Carried,
            Some(Err(_)) | None => Borne::Undecided,
        }
    }

    /// What the rows that last are headed by, and when they count.
    fn lasting(self) -> (&'static str, &'static str) {
        match self {
            Borne::Worn => ("While equipped", "Counts only while it is worn or held."),
            Borne::Carried => ("While carried", "Counts while it is carried."),
            Borne::Undecided => (
                "While equipped or carried",
                "Pick a category: it decides which.",
            ),
        }
    }
}

impl Owner {
    fn of(cx: &FormCx, path: &str) -> Owner {
        let table = cx.row_table.clone().unwrap_or_default();
        Owner {
            kind: Owner::runs_as(cx, &table, path),
            borne: (table == ItemDef::TABLE).then(|| Borne::of(cx)),
            lands_on_several: (table == SkillDef::TABLE)
                .then(|| lands_on_several(cx))
                .flatten(),
            table,
        }
    }

    /// What the thing at `path` of a file of `table` runs as.
    fn runs_as(cx: &FormCx, table: &str, path: &str) -> Option<RunnerKind> {
        let placed = cx.placed.as_ref();
        // What happens around a part of what is placed is the area's to do.
        if placed.is_some_and(|(at, _)| path.starts_with(&format!("{at}/"))) {
            return Some(AREA_RUNNER);
        }
        if let Some((_, module)) = placed.filter(|(at, _)| at == path) {
            let kind = TypeTag::of_json(module)?;
            let is_place = kind == AreaModuleKind::Place.tag();
            return Some(if is_place { AREA_RUNNER } else { OBJECT_RUNNER });
        }
        match (table, plain_pointer(path).as_str()) {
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
            (table, "") => RunnerKind::named(table),
            _ => None,
        }
    }

    /// What is known to its steps under a heading that `answers`: anything may be, where the heading
    /// can't be read to tell.
    fn knows(&self, answers: Option<HeadingAnswers>) -> Known {
        let me = self
            .kind
            .is_none_or(|kind| Vocabulary::get().spec(kind).me != Me::Nobody);
        let answers = answers.unwrap_or(HeadingAnswers::ANYTHING);
        Known {
            me,
            them: answers.about_someone,
            several: answers.about_several,
            owner: self.kind,
            told: answers.tells,
        }
    }

    fn heading_reads(&self, word: &str) -> Option<&'static str> {
        heading_reads(&self.table, word)
    }

    /// What the rows that last are headed by.
    fn lasting_heading(&self) -> &'static str {
        if let Some(borne) = self.borne {
            return borne.lasting().0;
        }
        match self.table.as_str() {
            SkillDef::TABLE => "While known",
            StatusEffectDef::TABLE => "While it lasts",
            NpcDef::TABLE => "While alive",
            BodyDef::TABLE => "While ridden",
            _ => "While it lasts",
        }
    }

    /// Why the heading written with `word`, which things of the kind can have, can't be added to
    /// this one.
    fn barred(&self, word: &str) -> Option<&'static str> {
        let worn = self.borne == Some(Borne::Worn);
        (worn && word == row::USED).then_some("Using it puts it on")
    }

    /// Whether a thing of the kind has a state for rows to last through.
    fn lasts(&self) -> bool {
        let lasting = [
            ItemDef::TABLE,
            SkillDef::TABLE,
            StatusEffectDef::TABLE,
            NpcDef::TABLE,
            RoutineDef::TABLE,
            BodyDef::TABLE,
        ];
        lasting.contains(&self.table.as_str())
    }

    /// Whether the page of a thing of the kind says nothing of what it does until it does
    /// something: its headings are offered by name with its parts.
    fn starts_silent(&self) -> bool {
        [QuestDef::TABLE, PropDef::TABLE].contains(&self.table.as_str())
    }

    /// The heading a new thing of the kind stands with, though its file has none.
    fn standing(&self) -> Option<&'static str> {
        match self.table.as_str() {
            NpcDef::TABLE => Some("when_talked_to"),
            SkillDef::TABLE => Some("when_used"),
            TerminalCommandDef::TABLE => Some("when_sent"),
            _ => None,
        }
    }

    /// The heading the page of a thing of the kind just made begins with, beside the one of what
    /// lasts: left empty, it is gone the next time the page is opened.
    fn begins(&self) -> Option<&'static str> {
        (self.table == ItemDef::TABLE).then_some("when_used")
    }

    /// Whether what it keeps for good is one value for everyone, there being one of it for all.
    pub fn keeps_for_all(&self) -> bool {
        [ItemDef::TABLE, SkillDef::TABLE, StatusEffectDef::TABLE].contains(&self.table.as_str())
    }

    /// What a heading written as `heading`, of the shape `shape`, can't be without on this owner
    /// and hasn't, as the game says it.
    fn needs(&self, cx: &FormCx, heading: &Value, shape: &Value) -> Option<String> {
        let (_, body) = keyed(heading)?;
        let waits_for = row::waited_for(cx.root, shape, body);
        if waits_for.is_some() {
            return waits_for;
        }
        let kind = self.kind?;
        let read = read_by_itself(cx.project, heading)?;
        let facts = Facts::default();
        let heading = Heading {
            owner: kind,
            facts: &facts,
        };
        match read.event(&heading) {
            Err(NoHeading::Needs(what)) => Some(what.to_owned()),
            _ => None,
        }
    }

    /// What a heading written as `heading` is to this owner: none where the heading can't be read to
    /// tell.
    fn answers(&self, project: &Project, heading: &Value) -> Option<HeadingAnswers> {
        let Some(kind) = self.kind else {
            return Some(HeadingAnswers::ANYTHING);
        };
        let read = read_by_itself(project, heading)?;
        let facts = Facts::default();
        let event = read.event(&Heading {
            owner: kind,
            facts: &facts,
        });
        let them = read.them(kind);
        Some(HeadingAnswers {
            here: !matches!(event, Err(NoHeading::NotHere)),
            about_someone: !matches!(them, Them::Nobody),
            about_several: if them.may_be_several() {
                self.lands_on_several
            } else {
                Some(false)
            },
            tells: event.ok().map(|event| event.fields()),
        })
    }
}

/// Whether the skill the form is of lands on several at once, as the game last loaded it.
fn lands_on_several(cx: &FormCx) -> Option<bool> {
    let content = cx.content.as_ref()?;
    let skill = content.table::<SkillDef>().id_of(cx.row_key.as_deref()?)?;
    let targeting = skill.targeting(content);
    Some(!matches!(
        targeting,
        Targeting::User | Targeting::Single { .. }
    ))
}

/// What a heading is to the owner it stands on.
#[derive(Clone, Copy, Debug)]
struct HeadingAnswers {
    /// Whether it is one the owner can have.
    here: bool,
    about_someone: bool,
    /// Whether it is about several at once, where that is known.
    about_several: Option<bool>,
    /// What is told of what happens, by name, where that is known.
    tells: Option<&'static [(&'static str, ValueType)]>,
}

impl HeadingAnswers {
    /// A heading of which nothing tells what it is about.
    const ANYTHING: HeadingAnswers = HeadingAnswers {
        here: true,
        about_someone: true,
        about_several: None,
        tells: None,
    };
    /// No heading: steps that are done of themselves.
    const NOBODY: HeadingAnswers = HeadingAnswers {
        here: true,
        about_someone: false,
        about_several: Some(false),
        tells: None,
    };
}

/// The heading written as `heading` with none of its steps: when it happens and whom it is about
/// hang on none of them, and one may still lack a value.
fn read_by_itself(project: &Project, heading: &Value) -> Option<Trigger> {
    let root = schema::of_type::<Trigger>();
    let (word, body) = keyed(heading)?;
    let shape = shape_of(root, root, word)?;
    let mut alone = body.as_object()?.clone();
    for list in lists_of(root, shape) {
        alone.insert(list, Value::Array(Vec::new()));
    }
    let mut heading = Map::new();
    heading.insert(word.clone(), Value::Object(alone));
    project.reader().from_json(&Value::Object(heading)).ok()
}

/// The heading written with `word` as the page of a thing of `table` says it, where that is not
/// how every page says it.
fn heading_reads(table: &str, word: &str) -> Option<&'static str> {
    const READS: &[(&str, &str, &str)] = &[
        (NpcDef::TABLE, "when_started", "When it appears"),
        (ItemDef::TABLE, "when_started", "When put on"),
        (ItemDef::TABLE, "when_ended", "When taken off"),
    ];
    READS
        .iter()
        .find(|(of, heading, _)| *of == table && *heading == word)
        .map(|(_, _, reads)| *reads)
}

/// What an expression on the page is typed among, the things of a kind named by `Things` and what
/// one of them holds told by `Holds`.
pub(crate) struct NamesHere<Things, Holds> {
    things: Things,
    holds: Holds,
    kept: Option<Vec<KeptHere>>,
    inputs: Vec<InputName>,
    times: Vec<String>,
    known: Known,
    of_the_sky: bool,
}

impl<Things, Holds> NamesHere<Things, Holds>
where
    Things: Fn(&str) -> Vec<String>,
    Holds: Fn(&str, &str) -> Option<ValueType>,
{
    /// The names, for an expression of a field that takes `takes`: one that comes to anything,
    /// where it doesn't say.
    pub fn as_names(&self, takes: Option<ComesTo>) -> expression::Names<'_> {
        expression::Names {
            things: &self.things,
            holds: &self.holds,
            kept: self.kept.clone(),
            inputs: self.inputs.clone(),
            times: self.times.clone(),
            known: self.known,
            of_the_sky: self.of_the_sky,
            takes,
        }
    }
}

/// Whether a value of the shape `shape` is a formula and nothing else.
pub(crate) fn holds_a_formula(root: &Value, shape: &Value) -> bool {
    matches!(held(root, shape), Held::Formula)
}

/// The formula `value` as a line of a page has it, where every word of it is one a line knows.
pub(crate) fn typed_as(project: &Project, value: &Value) -> Option<String> {
    let things = |table: &str| project.names_of(table);
    expression::typed(value, &expression::Names::among(&things))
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

/// The names an expression at `path` of the page `cx` draws is typed among: with those the lists of
/// the page keep and those typed for it.
pub(crate) fn names_here<'a>(
    cx: &FormCx<'a>,
    path: &str,
) -> NamesHere<
    impl Fn(&str) -> Vec<String> + use<'a>,
    impl Fn(&str, &str) -> Option<ValueType> + use<'a>,
> {
    let project = cx.project;
    let (kept, inputs) = match cx.row_key.as_deref() {
        // The sky is the same for everyone, so a condition of it has nothing kept to ask of.
        _ if cx.of_the_sky => (Some(Vec::new()), Vec::new()),
        Some(key) => {
            let inputs = inputs_of(cx);
            (kept_in(cx, key, &inputs), inputs)
        }
        None => (None, Vec::new()),
    };
    NamesHere {
        things: move |table: &str| project.names_of(table),
        holds: move |table: &str, key: &str| held_in(project, table, key),
        kept,
        inputs,
        times: day::times_of_the_game(project),
        known: cx.known.unwrap_or_else(|| known_at(cx, path)),
        of_the_sky: cx.of_the_sky,
    }
}

/// What is known to the value at `path` where no list tells: in a list drawn apart from its page
/// anything may be, while a condition a thing states by itself is asked of whoever it is about,
/// who is its *me*.
fn known_at(cx: &FormCx, path: &str) -> Known {
    let kind = cx.row_table.as_deref().and_then(RunnerKind::named);
    let whole = schema::of_type::<Behaviour>();
    let does = schema::properties(schema::resolve(whole, whole));
    let mut within = path.split('/');
    if within.any(|part| does.iter().any(|(name, _)| name.as_str() == part)) {
        return Known {
            owner: kind,
            ..Known::BOTH
        };
    }
    Known {
        me: true,
        // What a creature states by itself it asks of whoever it acts on.
        them: kind == Some(NPC_RUNNER),
        several: Some(false),
        owner: Some(kind.unwrap_or(RunnerKind::ANY)),
        told: Some(&[]),
    }
}

/// What the lists of the thing at `key` keep, where what it does reads and stands in the file
/// itself, each with what it comes to beside those kept before it.
fn kept_in(cx: &FormCx, key: &str, inputs: &[InputName]) -> Option<Vec<KeptHere>> {
    let laid = cx.project.laid_json(key)?;
    let whole = schema::of_type::<Behaviour>();
    let mut does = Map::new();
    for (name, _) in schema::properties(schema::resolve(whole, whole)) {
        if let Some(held) = laid.get(name.as_str()) {
            does.insert(name.clone(), held.clone());
        }
    }
    if does.is_empty() {
        return None;
    }
    let project = cx.project;
    let reader = project.reader();
    let read: Behaviour = reader.from_json(&Value::Object(does)).ok()?;
    let things = |table: &str| project.names_of(table);
    let mut names = expression::Names {
        holds: &|table, key| held_in(project, table, key),
        kept: Some(Vec::new()),
        inputs: inputs.to_vec(),
        ..expression::Names::among(&things)
    };
    let mut see = |step: &engine::core::script::Step| {
        for keeps in step.keeps() {
            let held = keeps.value.and_then(|value| reader.to_json(value).ok());
            let comes = held.map_or(Comes::Anything, |tree| names.comes(&tree));
            let kept = names.kept.get_or_insert_default();
            match kept.iter_mut().find(|kept| kept.name == keeps.name) {
                Some(before) => before.comes = before.comes.clone().or(comes),
                None => kept.push(KeptHere {
                    name: keeps.name.to_owned(),
                    comes,
                }),
            }
        }
    };
    for heading in &read.does {
        heading.steps().visit(&mut see);
    }
    for steps in read.topics.values() {
        steps.visit(&mut see);
    }
    names.kept
}

/// What is typed or filled in for the thing of the page `cx` draws, each read by itself: a step of
/// the thing, or another input, may still lack a value.
fn inputs_of(cx: &FormCx) -> Vec<InputName> {
    let laid = (cx.row_key.as_deref()).and_then(|key| cx.project.laid_json(key));
    let Some(laid) = laid else {
        return Vec::new();
    };
    let reader = cx.project.reader();
    match cx.row_table.as_deref() {
        Some(TerminalCommandDef::TABLE) => {
            let inputs = laid.pointer(field!(TerminalCommandDef, inputs));
            let inputs = inputs.and_then(Value::as_array).into_iter().flatten();
            let read = inputs.filter_map(|input| reader.from_json::<CommandInputDef>(input).ok());
            read.map(|input| InputName {
                name: input.name,
                takes: input.takes,
            })
            .collect()
        }
        Some(RoutineDef::TABLE) => {
            let asks = laid.pointer(field!(RoutineDef, asks));
            let asks = asks.and_then(Value::as_object).into_iter().flatten();
            let read = asks.filter_map(|(name, ask)| {
                let ask: Ask = reader.from_json(ask).ok()?;
                Some(InputName {
                    name: name.clone(),
                    takes: ask.takes,
                })
            });
            read.collect()
        }
        _ => Vec::new(),
    }
}

/// The headings and topics a page shows that its file doesn't hold yet: an empty one writes
/// nothing.
#[derive(Clone, Default)]
struct Waiting {
    headings: Vec<Draft>,
    /// The headings written that the game has yet to load with.
    in_the_file: Vec<Draft>,
    lasting: bool,
    topics: Vec<String>,
    /// The lists that stand in a field of their own, by its name.
    lists: Vec<String>,
    /// The part added since the page was last drawn, still to be brought in sight.
    came: Option<CamePart>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CamePart {
    Heading,
    Lasting,
}

impl Waiting {
    /// Forgets what was added and left empty: every heading that no step stands or waits under.
    /// `headings` and `lasting` are where the lists of the two stand in the thing, `written` how
    /// many headings the file holds.
    fn leave(&mut self, outline: &mut Outline, (headings, written): (&str, usize), lasting: &str) {
        let mut stand = Vec::new();
        for (index, heading) in std::mem::take(&mut self.headings).into_iter().enumerate() {
            let was = format!("{headings}/{}", written + index);
            if holds_step(&heading.row) || outline.waits_in(&was) {
                let now = format!("{headings}/{}", written + stand.len());
                outline.follow(&was, &now);
                stand.push(heading);
            }
        }
        self.headings = stand;
        self.lasting = self.lasting && outline.waits_in(lasting);
        self.lists
            .retain(|name| outline.waits_in(&format!("/{}", locate::escape(name))));
        // A step that waits may go to a topic that holds nothing yet.
        if !outline.waits_in("") {
            self.topics.clear();
        }
        self.came = None;
    }

    /// Has the headings the page of a new thing of the kind begins with stand on it, empty.
    fn begin(&mut self, owner: &Owner, parts: &Parts, value: &Value) {
        let (Some(word), Some((name, _))) = (owner.begins(), parts.headings) else {
            return;
        };
        self.lasting = true;
        let written = value.get(name).and_then(Value::as_array);
        let mut held = (written.into_iter().flatten())
            .chain(self.headings.iter().map(|heading| &heading.row))
            .filter_map(keyed);
        if held.all(|(held, _)| held != word)
            && let Some(fresh) = menu::fresh_heading(word)
        {
            let list = format!("/{}", locate::escape(name));
            self.headings.push(Draft::new(&list, fresh));
        }
    }

    /// Brings `part` in sight, drawn from `top` to where the page now stands, where it just came.
    fn bring(&mut self, ui: &Ui, part: CamePart, top: egui::Pos2) {
        if self.came == Some(part) {
            self.came = None;
            let end = egui::pos2(ui.max_rect().right(), ui.cursor().top());
            ui.scroll_to_rect(egui::Rect::from_min_max(top, end), None);
        }
    }
}

fn waiting_id(cx: &FormCx, path: &str) -> Id {
    Id::new((
        "does waiting",
        cx.row_table.as_deref().unwrap_or_default(),
        cx.row_key.as_deref().unwrap_or_default(),
        path,
    ))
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
    let root = cx.root;
    let parts = Parts::of(root, shape);
    if !parts.any() || !value.is_object() {
        return FormChange::default();
    }
    let owner = Owner::of(cx, path);
    let key = cx.row_key.clone().unwrap_or_default();
    let waiting_at = waiting_id(cx, path);
    let mut waiting: Waiting = ui
        .data(|data| data.get_temp(waiting_at))
        .unwrap_or_default();
    let mut changed = FormChange::default();
    let mut outline = Outline::begin(ui, &key, path, &owner);
    let made = cx.state.step_made.as_ref();
    if ui::menu::opened_afresh(ui, waiting_at) && !made.is_some_and(|made| made.is_for(&key)) {
        let headings = parts.headings.map_or("", |(name, _)| name);
        let written = value.get(headings).and_then(Value::as_array);
        let lasting = parts.lasting.map_or("", |(name, _)| name);
        waiting.leave(
            &mut outline,
            (&list_at(headings), written.map_or(0, Vec::len)),
            &list_at(lasting),
        );
        ui.data_mut(|data| data.insert_temp(waiting_at, waiting.clone()));
    }
    if path.is_empty() && cx.begins_page() {
        waiting.begin(&owner, &parts, value);
    }
    if owner.starts_silent() && does_nothing(&parts, value, &waiting) {
        return FormChange::default();
    }
    if let Some((name, _)) = parts.topics {
        outline.topics = Some(name.to_owned());
        outline.topic_names = value
            .get(name)
            .and_then(Value::as_object)
            .map(|topics| topics.keys().cloned().collect())
            .unwrap_or_default();
        let mut still = std::mem::take(&mut waiting.topics);
        still.retain(|topic| !outline.topic_names.contains(topic));
        outline.topic_names.extend(still.iter().cloned());
        outline.waiting_topics = still;
    }
    if parts.headings.is_some() {
        let top = ui.cursor().min;
        sheet::section(ui, "What it does");
        forms::heading(
            cx,
            "What it does",
            egui::Rect::from_min_size(top, forms::HEADING),
        );
    }
    if let Some((name, field)) = parts.routines {
        let mut apart = None;
        if path.is_empty() && owner.table == NpcDef::TABLE {
            let steps = parts.topics.and_then(|(_, topics)| {
                match schema::kind(root, schema::non_null(root, topics)) {
                    SchemaKind::Map(lists) => match held(root, lists) {
                        Held::Steps(rows) => Some(rows),
                        _ => None,
                    },
                    _ => None,
                }
            });
            let (edited, row) = kinds::fights(ui, cx, &mut outline, (name, field), steps, value);
            changed |= edited;
            apart = row;
        }
        changed |= outline::routines(ui, cx, &mut outline, (name, field), value, apart);
    }
    if let Some((name, field)) = parts.lasting {
        let at = format!("/{}", locate::escape(name));
        let has = value
            .get(name)
            .is_some_and(|rows| !rows.as_array().is_none_or(Vec::is_empty));
        if has || waiting.lasting {
            let rows = rows_shape(root, field);
            let top = ui.cursor().min;
            let mut taken_off = false;
            sheet::section_with(ui, owner.lasting_heading(), |ui| {
                taken_off = controls::remove(ui, "Remove these rows").clicked();
            });
            if let Some(borne) = owner.borne
                && cx.room == ui::field::FieldRoom::Page
            {
                ui.label(face::small_faint(borne.lasting().1));
            }
            let look = ListLook::lasting(owner.kind);
            changed |= outline.list(ui, cx, rows, value.get_mut(name), &at, &look);
            waiting.bring(ui, CamePart::Lasting, top);
            if taken_off {
                outline.acts.push(Act::Take { at });
                waiting.lasting = false;
            }
        } else if !path.is_empty() && owner.lasts() {
            waiting.lasting = list_row::adder(ui, true, owner.lasting_heading()).clicked();
        }
    }
    if let Some((name, field)) = parts.headings {
        let rows = rows_shape(root, field);
        changed |= headings(
            ui,
            cx,
            &mut outline,
            (&owner, &mut waiting),
            (name, rows),
            value,
        );
        ui.add_space(4.0);
        let written = value.get(name).and_then(Value::as_array);
        let has: Vec<&String> = written
            .into_iter()
            .flatten()
            .chain(waiting.headings.iter().map(|heading| &heading.row))
            .filter_map(keyed)
            .map(|(word, _)| word)
            .collect();
        let lines = menu::heading_lines(cx, &owner, rows, &has);
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            if menu::any_to_add(&lines) {
                let button = list_row::adder(ui, true, "When…");
                picked = menu::headings(&button, &lines);
            }
            let takes_topics = owner.table == RoutineDef::TABLE || talks(value.get(name), &waiting);
            if parts.topics.is_some() && takes_topics {
                talk::add_topic(ui, &mut outline);
            }
        });
        if let Some(heading) = picked {
            let at = format!("/{}", locate::escape(name));
            waiting.headings.push(Draft::new(&at, heading));
            waiting.came = Some(CamePart::Heading);
        }
    }
    if let Some((name, field)) = parts.topics {
        changed |= topics(ui, cx, &mut outline, (name, field), value);
    }
    changed |= own_lists(ui, cx, &mut outline, (&owner, &mut waiting), &parts, value);
    waiting.topics = std::mem::take(&mut outline.waiting_topics);
    ui.data_mut(|data| data.insert_temp(waiting_at, waiting));
    changed |= outline.end(ui, cx, value);
    if path.is_empty() && owner.table == StatusEffectDef::TABLE {
        strength::show(ui, cx);
    }
    changed
}

/// The lists of steps that stand in a field of their own, each under its heading while the file
/// holds it or it was just added, with a menu of the others.
fn own_lists(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (owner, waiting): (&Owner, &mut Waiting),
    parts: &Parts,
    value: &mut Value,
) -> FormChange {
    let mut changed = FormChange::default();
    let mut absent = Vec::new();
    for (name, field) in &parts.lists {
        let Held::Steps(rows) = held(cx.root, field) else {
            continue;
        };
        let title = schema::label(name, field);
        let written = value.get(*name).is_some_and(|steps| !steps.is_null());
        if !written && !waiting.lists.iter().any(|waits| waits == name) {
            absent.push((*name, title));
            continue;
        }
        let at = format!("/{}", locate::escape(name));
        let taken_off = sheet::section_with(ui, &title, |ui| {
            controls::remove(ui, &format!("Remove {title} with its steps")).clicked()
        });
        let look = ListLook::steps(false, owner.knows(Some(HeadingAnswers::NOBODY)));
        changed |= outline.list(ui, cx, rows, value.get_mut(*name), &at, &look);
        if taken_off {
            waiting.lists.retain(|waits| waits != name);
            if written {
                outline.acts.push(Act::Take { at });
            }
        }
    }
    if !absent.is_empty() {
        let offers: Vec<String> = (absent.iter())
            .map(|(_, title)| title.to_lowercase())
            .collect();
        let button = ui.horizontal(|ui| {
            let button = list_row::adder(ui, true, "When…");
            ui.label(face::small_faint(offers.join(" · ")));
            button
        });
        egui::Popup::menu(&button.inner).show(|ui| {
            for (name, title) in absent {
                if ui::menu::entry(ui, title).clicked() {
                    waiting.lists.push(name.to_owned());
                }
            }
        });
    }
    changed
}

/// Whether the thing `value` does nothing yet, written or waiting on its page.
fn does_nothing(parts: &Parts, value: &Value, waiting: &Waiting) -> bool {
    let held = [parts.headings, parts.routines, parts.lasting, parts.topics];
    let held = held.into_iter().flatten().map(|(name, _)| value.get(name));
    let written = held.flatten().any(|held| match held {
        Value::Array(rows) => !rows.is_empty(),
        Value::Object(named) => !named.is_empty(),
        _ => false,
    });
    !written && waiting.headings.is_empty() && !waiting.lasting && waiting.topics.is_empty()
}

/// Whether the thing talks: it has the heading that is typed as a talk, written or waiting.
fn talks(written: Option<&Value>, waiting: &Waiting) -> bool {
    let written = written.and_then(Value::as_array).into_iter().flatten();
    written
        .chain(waiting.headings.iter().map(|heading| &heading.row))
        .filter_map(keyed)
        .any(|(word, _)| menu::is_talk(word))
}

/// Every heading with its steps: those the file holds, the one a thing of the kind stands with
/// from the start unless it is a skill that is passive, and those added that the file doesn't hold yet. A heading is written with its
/// first step.
fn headings(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (owner, waiting): (&Owner, &mut Waiting),
    (name, rows): (&str, &Value),
    value: &mut Value,
) -> FormChange {
    let mut changed = FormChange::default();
    let list_at = format!("/{}", locate::escape(name));
    let written = value
        .get(name)
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let on_their_way = std::mem::take(&mut waiting.in_the_file);
    let added = std::mem::take(&mut waiting.headings);
    for mut heading in on_their_way.into_iter().chain(added) {
        match heading.stands(cx.project, written) {
            DraftStands::OnThePage { .. } => waiting.headings.push(heading),
            DraftStands::InTheFile => waiting.in_the_file.push(heading),
            DraftStands::Kept => {}
        }
    }
    let has = |word: &str, waiting: &Waiting| {
        let written = value.get(name).and_then(Value::as_array);
        let waiting = waiting.headings.iter().map(|heading| &heading.row);
        written
            .into_iter()
            .flatten()
            .chain(waiting)
            .filter_map(keyed)
            .any(|(held, _)| held == word)
    };
    let passive = owner.table == SkillDef::TABLE
        && skill::is_passive(cx.project, cx.row_key.as_deref().unwrap_or_default(), value);
    if let Some(standing) = owner.standing().filter(|_| !passive)
        && !has(standing, waiting)
        && let Some(fresh) = menu::fresh_heading(standing)
    {
        let fresh = usual_heading(cx, owner, rows, fresh);
        waiting.headings.insert(0, Draft::new(&list_at, fresh));
    }
    for index in 0..written {
        let Some(heading) = value.get_mut(name).and_then(|list| list.get_mut(index)) else {
            continue;
        };
        let at = (list_at.as_str(), index);
        let shown = heading_shown(ui, cx, outline, owner, rows, heading, at, true);
        changed |= shown.changed;
        if shown.removed {
            outline.acts.push(Act::Remove {
                list: list_at.clone(),
                at: index,
            });
        }
    }
    let mut stand = Vec::new();
    let mut drawn = std::mem::take(&mut waiting.headings).into_iter().peekable();
    while let Some(mut heading) = drawn.next() {
        let top = ui.cursor().min;
        let index = written + stand.len();
        let before = outline.acts.len();
        let at = (list_at.as_str(), index);
        let shown = heading_shown(ui, cx, outline, owner, rows, &mut heading.row, at, false);
        if drawn.peek().is_none() {
            waiting.bring(ui, CamePart::Heading, top);
        }
        let row_at = format!("{list_at}/{index}");
        if outline.make_within(ui, &row_at, &mut heading.row, before) || shown.removed {
            continue;
        }
        if holds_step(&heading.row)
            && let Some(row) = heading.send(cx.project, written)
        {
            outline.follow(&row_at, &format!("{list_at}/{written}"));
            outline.acts.push(Act::Land {
                list: list_at.clone(),
                at: written,
                row,
            });
        }
        stand.push(heading);
    }
    waiting.headings = stand;
    forms::error_line(ui, cx, &format!("{}{list_at}", outline.path));
    changed
}

/// Whether the heading `heading` holds a step in one of its lists.
fn holds_step(heading: &Value) -> bool {
    let lists = keyed(heading).and_then(|(_, body)| body.as_object());
    lists.is_some_and(|fields| {
        fields
            .values()
            .any(|held| held.as_array().is_some_and(|rows| !rows.is_empty()))
    })
}

/// A fresh heading with the values this game's things of the owner's kind state most under the
/// same heading, beside its steps: how near a talk is offered from, where every talk of the game
/// says the same.
fn usual_heading(cx: &FormCx, owner: &Owner, rows: &Value, fresh: Value) -> Value {
    let Some((word, _)) = keyed(&fresh) else {
        return fresh;
    };
    let word = word.clone();
    let usual = usual_values(cx.project, cx.root, &owner.table, rows, &word);
    let mut fresh = fresh;
    if let Some(body) = fresh.get_mut(word.as_str()).and_then(Value::as_object_mut) {
        for (name, held) in usual {
            body.entry(name).or_insert(held);
        }
    }
    fresh
}

/// The values the things of `table`, which `root` describes, state most under the heading
/// written with `word`, beside its steps: none where no thing of the game has the heading.
pub(crate) fn usual_values(
    project: &Project,
    root: &Value,
    table: &str,
    rows: &Value,
    word: &str,
) -> Map<String, Value> {
    let Some(shape) = shape_of(root, rows, word) else {
        return Map::new();
    };
    let lists = lists_of(root, shape);
    let Some((headings, _)) = Parts::of(root, schema::resolve(root, root)).headings else {
        return Map::new();
    };
    let mut stated: BTreeMap<String, (usize, Map<String, Value>)> = BTreeMap::new();
    for path in project.names_of(table) {
        let Some(laid) = project.laid_json(&path) else {
            continue;
        };
        let does = laid.get(headings).and_then(Value::as_array);
        for heading in does.into_iter().flatten() {
            let Some(body) = heading.get(word).and_then(Value::as_object) else {
                continue;
            };
            let values: Map<String, Value> = body
                .iter()
                .filter(|(name, _)| !lists.contains(name))
                .map(|(name, held)| (name.clone(), held.clone()))
                .collect();
            let said = Value::Object(values.clone()).to_string();
            stated.entry(said).or_insert((0, values)).0 += 1;
        }
    }
    let usual = stated.into_values().max_by_key(|(times, _)| *times);
    usual.map_or_else(Map::new, |(_, values)| values)
}

/// What drawing a heading told.
#[derive(Default)]
struct HeadingShown {
    changed: FormChange,
    removed: bool,
    /// What the heading can't be without and hasn't, in the game's words.
    needs: Option<String>,
}

/// A heading with its values and its steps, drawn at `index` of the list at `list_at`:
/// `in_file` says whether the file holds it, and so whether what is changed in it changes the
/// file.
#[expect(clippy::too_many_arguments)]
fn heading_shown(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    owner: &Owner,
    rows: &Value,
    heading: &mut Value,
    (list_at, index): (&str, usize),
    in_file: bool,
) -> HeadingShown {
    let root = cx.root;
    let mut shown = HeadingShown::default();
    let Some(word) = keyed(heading).map(|(word, _)| word.clone()) else {
        return shown;
    };
    let Some(shape) = shape_of(root, rows, &word) else {
        return shown;
    };
    let known = owner.knows(owner.answers(cx.project, heading));
    shown.needs = owner.needs(cx, heading, shape);
    let at = format!("{list_at}/{index}/{}", locate::escape(&word));
    let Some(body) = heading.get_mut(word.as_str()) else {
        return shown;
    };
    let said = row::heading_said(&word);
    let title = heading_title(cx, owner, &word, (shape, body), known);
    let top = ui.cursor().min;
    let folds = format!("{}{}{at}", outline.key, outline.path);
    let open = cx.state.unfolded.contains(&folds) || shown.needs.is_some();
    let mut turned = false;
    sheet::section_with(ui, &title, |ui| {
        shown.removed = controls::remove(ui, &format!("Remove {title} with its steps")).clicked();
        if shape_has_values(root, shape) && shown.needs.is_none() {
            let mark = if open {
                Mark::CaretDown
            } else {
                Mark::Settings
            };
            turned = ui::glyph::button(ui, mark, 14.0, ui::ink::INK3, "Its values").clicked();
        }
    });
    forms::heading(cx, &title, egui::Rect::from_min_size(top, forms::HEADING));
    if turned {
        if open {
            cx.state.unfolded.remove(&folds);
        } else {
            cx.state.unfolded.insert(folds);
        }
    }
    if let Some(needs) = &shown.needs {
        ui::field::refusal(ui, &format!("Needs {needs}"));
    }
    if open {
        let hidden = lists_of(root, shape);
        let hidden: Vec<&str> = hidden.iter().map(String::as_str).collect();
        let body_path = format!("{}{at}", outline.path);
        let fields = schema::non_null(root, shape);
        let around = cx.known.replace(known);
        let edited = forms::step_without(ui, cx, fields, body, &body_path, &hidden);
        cx.known = around;
        if in_file {
            shown.changed |= edited;
        }
    }
    if let Some(said) = said
        && !said.about.is_empty()
        && cx.room == ui::field::FieldRoom::Page
    {
        let about = if known.them {
            format!("Them is {}.", said.about)
        } else if known.nobody() {
            "It is about nobody: a step says whom or where it is for.".to_owned()
        } else {
            "It is about nobody: a step acts on me.".to_owned()
        };
        ui.label(face::small_faint(about));
    }
    if index == 0 && in_file {
        outline::may_do(ui, cx);
    }
    for (list, field) in schema::properties(schema::non_null(root, shape)) {
        let Held::Steps(steps) = held(root, field) else {
            continue;
        };
        let list_pointer = format!("{at}/{}", locate::escape(list));
        let look = ListLook::steps(menu::is_talk(&word), known);
        if !in_file
            && body.get(list.as_str()).is_none()
            && let Some(body) = body.as_object_mut()
        {
            body.insert(list.clone(), Value::Array(Vec::new()));
        }
        let rows = body.get_mut(list.as_str());
        let edited = outline.list(ui, cx, steps, rows, &list_pointer, &look);
        if in_file {
            shown.changed |= edited;
        }
    }
    ui.add_space(4.0);
    shown
}

/// The heading `body` written with `word`, as it stands on the page of `owner`.
fn heading_title(
    cx: &FormCx,
    owner: &Owner,
    word: &str,
    (shape, body): (&Value, &Value),
    known: Known,
) -> String {
    let Some(said) = row::heading_said(word) else {
        return schema::title(word);
    };
    let reads = owner.heading_reads(word).unwrap_or(said.reads);
    row::lay(cx, &row::Said { reads, ..*said }, shape, body, known).words()
}

/// Whether a heading of the shape `shape` holds values beside its steps.
fn shape_has_values(root: &Value, shape: &Value) -> bool {
    schema::properties(schema::non_null(root, shape))
        .iter()
        .any(|(_, field)| !matches!(held(root, field), Held::Steps(_) | Held::Else(_)))
}

/// The fields of `shape` that hold lists of steps, which an outline draws and no form.
pub(crate) fn lists_of(root: &Value, shape: &Value) -> Vec<String> {
    schema::properties(schema::non_null(root, shape))
        .into_iter()
        .filter(|(_, field)| matches!(held(root, field), Held::Steps(_) | Held::Else(_)))
        .map(|(name, _)| name.clone())
        .collect()
}

/// The topics, each under its name with the lines it holds: those of the file, then those that
/// wait for their first step.
fn topics(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (name, field): (&str, &Value),
    value: &mut Value,
) -> FormChange {
    let root = cx.root;
    let SchemaKind::Map(lists) = schema::kind(root, schema::non_null(root, field)) else {
        return FormChange::default();
    };
    let Held::Steps(rows) = held(root, lists) else {
        return FormChange::default();
    };
    let mut changed = FormChange::default();
    for topic in outline.topic_names.clone() {
        let waits = outline.waiting_topics.contains(&topic);
        let at = talk::topic_at(name, &topic);
        let title = format!("# {topic}");
        let top = ui.cursor().min;
        let mut removed = false;
        sheet::section_with(ui, &title, |ui| {
            removed =
                controls::remove(ui, &format!("Remove the topic {topic} with its lines")).clicked();
        });
        forms::heading(cx, &title, egui::Rect::from_min_size(top, forms::HEADING));
        let renamed = talk::rename_topic(ui, outline, &topic);
        let list = value
            .get_mut(name)
            .and_then(|topics| topics.get_mut(topic.as_str()));
        let known = Known {
            owner: outline.owner.kind,
            ..Known::BOTH
        };
        let look = ListLook::steps(true, known);
        changed |= outline.list(ui, cx, rows, list, &at, &look);
        match (waits, removed, renamed) {
            (true, true, _) => outline.waiting_topics.retain(|waiting| *waiting != topic),
            (true, false, Some(renamed)) => {
                let waiting = outline.waiting_topics.iter_mut();
                waiting
                    .filter(|waiting| **waiting == topic)
                    .for_each(|waiting| waiting.clone_from(&renamed));
            }
            (false, true, _) => outline.acts.push(Act::TakeTopic {
                within: format!("/{}", locate::escape(name)),
                topic,
            }),
            (false, false, Some(renamed)) => outline.acts.push(Act::Rename {
                within: format!("/{}", locate::escape(name)),
                from: topic,
                to: renamed,
            }),
            (_, false, None) => {}
        }
        ui.add_space(4.0);
    }
    changed
}

/// What can be added to the thing `value` beside the parts its form offers: the rows that last,
/// where it has a state they last through and none of them yet, by name each heading a kind that
/// starts silent has not got, and, where something is being typed for, each row that lasts and each
/// step under each of the headings it can land under.
pub(crate) fn adds(
    ui: &Ui,
    cx: &FormCx,
    shape: &Value,
    value: &Value,
    finding: bool,
) -> Vec<AddedKind> {
    let offered = offered(ui, cx, shape, value, finding);
    offered.into_iter().map(|(kind, _)| kind).collect()
}

/// Adds what [`adds`] offered at `index`: its heading stands on the page from then on, and the row
/// or the step under it.
pub(crate) fn add(
    ui: &Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &Value,
    (finding, index): (bool, usize),
) {
    let offered = offered(ui, cx, shape, value, finding);
    let Some((_, lands)) = offered.into_iter().nth(index) else {
        return;
    };
    let mut waiting = waiting_of(ui, cx);
    let mut made = None;
    match lands {
        Lands::Heading { list, heading } => {
            waiting.headings.push(Draft::new(&list, heading));
            waiting.came = Some(CamePart::Heading);
        }
        Lands::Lasting => {
            waiting.lasting = true;
            waiting.came = Some(CamePart::Lasting);
        }
        Lands::LastingRow { list, row } => {
            waiting.lasting = true;
            made = Some((list, row));
        }
        Lands::Step {
            list,
            fresh_heading,
            row,
        } => {
            if let Some((list, heading)) = fresh_heading {
                waiting.headings.push(Draft::new(&list, heading));
            }
            made = Some((list, row));
        }
    }
    ui.data_mut(|data| data.insert_temp(waiting_id(cx, ""), waiting));
    if let (Some((list, row)), Some(key)) = (made, cx.row_key.as_deref()) {
        cx.state.step_made = Some(StepMade::at_the_end(key, list, row));
    }
}

/// Where something added lands on the page.
enum Lands {
    /// The heading of the rows that last.
    Lasting,
    LastingRow {
        list: String,
        row: Value,
    },
    /// A heading of its own.
    Heading {
        list: String,
        heading: Value,
    },
    /// A step at the end of `list`, whose heading comes with it where the thing hasn't it yet.
    Step {
        list: String,
        fresh_heading: Option<(String, Value)>,
        row: Value,
    },
}

fn waiting_of(ui: &Ui, cx: &FormCx) -> Waiting {
    ui.data(|data| data.get_temp(waiting_id(cx, "")))
        .unwrap_or_default()
}

/// Where the list in the field `name` of the thing stands in it.
fn list_at(name: &str) -> String {
    format!("/{}", locate::escape(name))
}

/// What the rows of the list in the field `field` may be.
fn rows_shape<'a>(root: &'a Value, field: &'a Value) -> &'a Value {
    match schema::kind(root, schema::non_null(root, field)) {
        SchemaKind::Array(items) => schema::resolve(root, items),
        _ => &Value::Null,
    }
}

/// What [`adds`] offers, each with where it lands.
fn offered(
    ui: &Ui,
    cx: &FormCx,
    shape: &Value,
    value: &Value,
    finding: bool,
) -> Vec<(AddedKind, Lands)> {
    let parts = Parts::of(cx.root, shape);
    if !parts.any() {
        return Vec::new();
    }
    let owner = Owner::of(cx, "");
    let waiting = waiting_of(ui, cx);
    let mut kinds = Vec::new();
    if let Some((name, field)) = parts.lasting.filter(|_| owner.lasts()) {
        let heading = owner.lasting_heading();
        let none_yet = value
            .get(name)
            .is_none_or(|rows| rows.as_array().is_none_or(Vec::is_empty));
        if none_yet && !waiting.lasting {
            let kind = AddedKind {
                title: heading.to_owned(),
                about: "Rows that hold for as long as it lasts: a boost, a resistance, a ward."
                    .to_owned(),
                field: name.to_owned(),
                blocked: None,
                found: FoundBy::Listed,
            };
            kinds.push((kind, Lands::Lasting));
        }
        if finding {
            for found in menu::lasting_found(cx, &owner, rows_shape(cx.root, field)) {
                let row = found.row.clone();
                let list = list_at(name);
                kinds.push((under(found, name, heading), Lands::LastingRow { list, row }));
            }
        }
    }
    let Some((name, field)) = parts.headings else {
        return kinds;
    };
    let rows = rows_shape(cx.root, field);
    let written = value.get(name).and_then(Value::as_array);
    let waits = waiting.headings.iter().map(|heading| &heading.row);
    let has: Vec<&Value> = written.into_iter().flatten().chain(waits).collect();
    if owner.starts_silent() {
        for heading in menu::headings_by_name(cx, &owner, rows) {
            if has.iter().any(|held| heading.is(held)) {
                continue;
            }
            let kind = AddedKind {
                title: heading.title,
                about: heading.about,
                field: name.to_owned(),
                blocked: None,
                found: FoundBy::Listed,
            };
            let list = list_at(name);
            let heading = heading.row;
            kinds.push((kind, Lands::Heading { list, heading }));
        }
    }
    if finding {
        for heading in headings_to_land_under(cx, &owner, (name, rows), &has) {
            for found in menu::steps_found(cx, &owner, heading.steps) {
                let row = found.row.clone();
                let lands = Lands::Step {
                    list: heading.list.clone(),
                    fresh_heading: heading.fresh.clone().map(|fresh| (list_at(name), fresh)),
                    row,
                };
                kinds.push((under(found, name, &heading.title), lands));
            }
        }
    }
    kinds
}

/// The line that offers `found`, which lands under `heading` in the field `field`.
fn under(found: menu::FoundRow, field: &str, heading: &str) -> AddedKind {
    AddedKind {
        title: found.title,
        about: format!("Goes under {heading}"),
        field: field.to_owned(),
        blocked: None,
        found: FoundBy::Typed(found.word),
    }
}

/// A heading a step can be added under from elsewhere on the page.
struct LandingHeading<'a> {
    title: String,
    /// The list its steps stand in, and what they may be.
    list: String,
    steps: &'a Value,
    /// The heading itself, where the thing hasn't it yet.
    fresh: Option<Value>,
}

/// The headings of `owner` a step can land under, in the field `name`, whose rows are of the shape
/// `rows`: those it `has`, then its use and each it could have that is about someone, where they
/// need no more than steps.
fn headings_to_land_under<'a>(
    cx: &FormCx<'a>,
    owner: &Owner,
    (name, rows): (&str, &'a Value),
    has: &[&Value],
) -> Vec<LandingHeading<'a>> {
    let landing = |heading: &Value, index: usize, fresh: bool| {
        let (word, body) = keyed(heading)?;
        let shape = shape_of(cx.root, rows, word)?;
        let known = owner.knows(owner.answers(cx.project, heading));
        let fields = schema::properties(schema::non_null(cx.root, shape));
        let (field, steps) =
            fields
                .into_iter()
                .find_map(|(field, held_shape)| match held(cx.root, held_shape) {
                    Held::Steps(steps) => Some((field, steps)),
                    _ => None,
                })?;
        let at = list_at(name);
        Some(LandingHeading {
            title: heading_title(cx, owner, word, (shape, body), known),
            list: format!(
                "{at}/{index}/{}/{}",
                locate::escape(word),
                locate::escape(field)
            ),
            steps,
            fresh: fresh.then(|| heading.clone()),
        })
    };
    let mut headings: Vec<LandingHeading> = (has.iter().enumerate())
        .filter_map(|(index, heading)| landing(heading, index, false))
        .collect();
    for heading in menu::headings_by_name(cx, owner, rows) {
        let Some((word, body)) = keyed(&heading.row) else {
            continue;
        };
        let answers = owner.answers(cx.project, &heading.row);
        let about_someone = answers.is_some_and(|answers| answers.about_someone);
        let whole =
            shape_of(cx.root, rows, word).is_some_and(|shape| states_all(cx.root, shape, body));
        let fits = whole && (about_someone || word == row::USED);
        if fits && !has.iter().any(|held| heading.is(held)) {
            headings.extend(landing(&heading.row, has.len(), true));
        }
    }
    headings
}

/// Whether the heading `body`, of the shape `shape`, states every value it can't be without, its
/// steps aside.
fn states_all(root: &Value, shape: &Value, body: &Value) -> bool {
    let shape = schema::non_null(root, shape);
    schema::required(shape).into_iter().all(|field| {
        matches!(held(root, schema::property(shape, field)), Held::Steps(_))
            || body
                .get(field)
                .is_some_and(|held| !held.is_null() && held.as_str() != Some(""))
    })
}
