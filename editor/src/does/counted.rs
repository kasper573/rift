//! The number a step or a row that lasts states, as a cell of the table of its kind holds it: which
//! the things of a kind can have, and each read and written where its page has it.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use engine::core::content::{ContentFile, locate};
use engine::core::script::{Counted, RunnerKind, Vocabulary, WrittenNode, written_nodes};
use engine::systems::actor::BodyDef;
use engine::systems::area::OBJECT_RUNNER;
use engine::systems::area::prop::PropDef;
use engine::systems::mount::MOUNT_RUNNER;
use engine::systems::resource::RESOURCE_RUNNER;
use serde_json::{Map, Value};
use ui::egui::{Id, Response, Ui};
use ui::expression::{ExpressionField, ExpressionHelp, ExpressionLanguage};
use ui::going_on::Ways;

use super::boost::AmountUnit;
use super::field::FieldLanguage;
use super::wiring::{self, Wiring};
use super::{Held, are_lasting, held, is_script, keyed, kinds_in, row, script, shape_of};
use crate::expression::{self, Itself, Names, ThingKeys};
use crate::project::Project;
use crate::relative::{is_relative, number_typed};
use crate::rules;
use crate::schema::{self, SchemaKind};

/// A kind of row or of step the things of a kind can have, by where it stands and by what tells it
/// from the others written with its word.
#[derive(Clone, Debug)]
pub struct CountedRow {
    /// What has it, where the things of a kind are all one.
    owner: Option<RunnerKind>,
    /// The fields that lead to the list the row stands in, or to the script the step is of.
    list: Vec<String>,
    under: Option<UnderTrigger>,
    word: &'static str,
    counted: Counted,
    told: Map<String, Value>,
    /// Which it is of those a thing has that are told alike.
    nth: usize,
    /// How a row a thing hasn't yet begins.
    fresh: Map<String, Value>,
    /// The shape of what it counts.
    holds: Value,
    /// What its page calls it, and what it heads where it stands by.
    name: String,
    heading: String,
}

/// The trigger that comes to a step, by its word and the values that tell it from the others.
#[derive(Clone, Debug, PartialEq)]
struct UnderTrigger {
    word: &'static str,
    told: Map<String, Value>,
}

static UNIT_VALUES: LazyLock<[Value; 2]> =
    LazyLock::new(|| AmountUnit::ALL.map(|unit| unit.word().into()));

/// Every row or step that counts something which the things of `table` can have in the field
/// `field` at `path`: those any of them may be given, and those that `things` have besides.
pub(crate) fn rows_in_field(
    project: &Project,
    (root, table): (&Value, &str),
    (path, field): (&[String], &Value),
    things: &[&Value],
) -> Vec<CountedRow> {
    let finding = Finding {
        project,
        root,
        kinds: kinds_of(table, &path[..path.len() - 1]),
        path,
        things,
    };
    if is_script(root, field) {
        return finding.under_triggers(kinds_in(root, field));
    }
    match schema::item_of(root, field).filter(|rows| are_lasting(root, rows)) {
        Some(rows) => {
            let name = path.last().map_or("", String::as_str);
            finding.rows(rows, None, &schema::label(name, field))
        }
        None => Vec::new(),
    }
}

/// The name of each thing a filter finds `row` by, a row of a list of `items` that last: its whole
/// sentence, and that without the number it comes down to.
pub(crate) fn said_of_row(
    project: &Project,
    root: &Value,
    items: &Value,
    row: &Value,
    owner: Option<RunnerKind>,
) -> Option<Vec<String>> {
    let whole = super::lasting_said(project, root, items, row, owner)?;
    let (word, body) = keyed(row)?;
    let shape = shape_of(root, items, word)?;
    let name = row::counted(word).map(|_| named(project, root, word, (shape, body), owner));
    Some(std::iter::once(whole).chain(name).collect())
}

/// The name of each thing a filter finds the script `value`, of the shape `shape`, by: the
/// sentences of its nodes.
pub(crate) fn said_of_nodes(
    project: &Project,
    root: &Value,
    (shape, value): (&Value, &Value),
    owner: Option<RunnerKind>,
) -> Vec<String> {
    let kinds = kinds_in(root, shape);
    let said = written_nodes(value).filter_map(|(_, node)| {
        let shape = shape_of(root, kinds, node.word)?;
        let whole = row::lay(project, root, node.word, (shape, node.body), owner).words();
        let name = row::counted(node.word);
        let name = name.map(|_| named(project, root, node.word, (shape, node.body), owner));
        Some(std::iter::once(whole).chain(name))
    });
    said.flatten().collect()
}

impl CountedRow {
    /// What tells it from every other row of its kind, whatever it is called.
    pub fn id(&self) -> String {
        let told = |told: &Map<String, Value>| -> String {
            let each = told.iter().map(|(name, value)| match value {
                Value::String(text) => format!("/{name}={text}"),
                value => format!("/{name}={value}"),
            });
            each.collect()
        };
        let under = self.under.as_ref();
        let under = under.map(|under| format!("/{}{}", under.word, told(&under.told)));
        let nth = (self.nth > 0).then(|| format!("/{}", self.nth + 1));
        format!(
            "{}{}/{}{}{}",
            self.list.join("."),
            under.unwrap_or_default(),
            self.word,
            told(&self.told),
            nth.unwrap_or_default()
        )
    }

    /// What its page heads it by and calls it: *While equipped · boost armor*.
    pub fn title(&self) -> String {
        format!("{} · {}", self.heading, self.name)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it is a row of the list itself, and of those told alike the first.
    pub fn stands_alone(&self) -> bool {
        self.under.is_none() && self.nth == 0
    }

    /// The field of the thing it stands in.
    pub fn list(&self) -> &[String] {
        &self.list
    }

    /// What it is counted in, where that is said.
    pub(crate) fn counted_in(&self) -> Option<AmountUnit> {
        self.unit_of(&Value::Object(self.fresh.clone()))
    }

    /// Whether what it counts can be points or a share.
    pub fn has_unit(&self) -> bool {
        self.counted_in() == Some(AmountUnit::Points)
    }

    fn unit_of(&self, body: &Value) -> Option<AmountUnit> {
        AmountUnit::of_field((self.word, self.counted.field), &self.holds, body)
    }

    /// The shape of what it counts.
    pub fn schema<'r>(&self, root: &'r Value, field: &'r Value) -> &'r Value {
        let shape = self.shape(root, field);
        shape.map_or(&Value::Null, |shape| {
            row::part_of(root, shape, self.counted.field)
        })
    }

    fn shape<'r>(&self, root: &'r Value, field: &'r Value) -> Option<&'r Value> {
        let kinds = match self.under {
            Some(_) => kinds_in(root, field),
            None => schema::item_of(root, field)?,
        };
        shape_of(root, kinds, self.word)
    }

    /// Where in `thing` what the row or the step says stands, where the thing has it.
    pub fn place(&self, thing: &Value) -> Option<String> {
        self.places(thing).into_iter().nth(self.nth)
    }

    fn places(&self, thing: &Value) -> Vec<String> {
        let is_it = |word: &str, body: &Value| {
            word == self.word && told_by(self.counted.reads, body) == self.told
        };
        if self.under.is_none() {
            let list = pointer_to(&self.list);
            let rows = thing.pointer(&list).and_then(Value::as_array);
            let rows = rows.into_iter().flatten().enumerate();
            let rows = rows.filter_map(|(index, row)| Some((index, keyed(row)?)));
            return rows
                .filter(|(_, (word, body))| is_it(word, body))
                .map(|(index, (word, _))| format!("{list}/{index}/{}", locate::escape(word)))
                .collect();
        }
        let steps = self.steps(thing).into_iter();
        steps
            .filter(|(_, step)| is_it(step.word, step.body))
            .map(|(key, step)| {
                let node = script::node_at(&self.thing(), key);
                format!("{node}/{}", locate::escape(step.word))
            })
            .collect()
    }

    /// The thing whose script the step is of, as a pointer from the one it is a part of.
    fn thing(&self) -> String {
        pointer_to(&self.list[..self.list.len() - 1])
    }

    /// The steps of `thing` a trigger like its own comes to, each once.
    fn steps<'v>(&self, thing: &'v Value) -> Vec<(&'v str, WrittenNode<'v>)> {
        let mut steps: Vec<(&str, WrittenNode)> = Vec::new();
        let Some(script) = thing.pointer(&pointer_to(&self.list)) else {
            return steps;
        };
        for trigger in self.triggers(script) {
            for (key, step) in wiring::written_after(script, trigger) {
                if steps.iter().all(|(known, _)| *known != key) {
                    steps.push((key, step));
                }
            }
        }
        steps
    }

    /// The triggers of `script` like the one it stands under, by their keys.
    fn triggers<'v>(&self, script: &'v Value) -> Vec<&'v str> {
        let like = |node: &WrittenNode| {
            let under = self.under.as_ref();
            under.is_some_and(|under| {
                node.word == under.word && trigger_told(node.word, node.body) == under.told
            })
        };
        let nodes = written_nodes(script).filter(|(_, node)| like(node));
        nodes.map(|(key, _)| key).collect()
    }

    fn held<'v>(&self, thing: &'v Value) -> Option<&'v Value> {
        thing.pointer(&self.place(thing)?)
    }

    /// What `thing` states there, as its page says it.
    pub fn amount<'v>(&self, thing: &'v Value) -> Option<Cow<'v, Value>> {
        let body = self.held(thing)?;
        let stated = body.get(self.counted.field)?;
        Some(match self.unit_of(body) {
            Some(unit) => Cow::Owned(unit.said(stated)),
            None => Cow::Borrowed(stated),
        })
    }

    /// What `thing` counts it in, as a cell holds that.
    pub fn unit(&self, thing: &Value) -> Option<&'static Value> {
        let unit = self.unit_of(self.held(thing)?)?;
        let words = AmountUnit::ALL.iter().zip(UNIT_VALUES.iter());
        words
            .into_iter()
            .find_map(|(one, word)| (*one == unit).then_some(word))
    }

    /// Has `thing` state `amount` there, given the row where it has none, or takes the row away.
    pub fn put_amount(&self, thing: &mut Value, amount: Option<Value>) {
        match (self.place(thing), amount) {
            (Some(place), Some(amount)) => {
                if let Some(body) = thing.pointer_mut(&place) {
                    body[self.counted.field] = self.stated(body, amount);
                }
            }
            (Some(place), None) => self.take(thing, &place),
            (None, Some(amount)) => self.give(thing, amount),
            (None, None) => {}
        }
    }

    /// `amount`, as a page says it, as the row `body` states it.
    fn stated(&self, body: &Value, amount: Value) -> Value {
        match self.unit_of(body) {
            Some(unit) => unit.stated(&amount),
            None => amount,
        }
    }

    /// Counts what `thing` states there in `unit`, the number itself staying as it reads.
    pub fn put_unit(&self, thing: &mut Value, unit: Option<&Value>) {
        let named = |one: &AmountUnit| unit.and_then(Value::as_str) == Some(one.word());
        let unit = AmountUnit::ALL.into_iter().find(named);
        if let Some(place) = self.place(thing)
            && let Some(body) = thing.pointer_mut(&place)
            && let Some(was) = self.unit_of(body)
        {
            unit.unwrap_or(AmountUnit::Points).count(was, body);
        }
    }

    fn give(&self, thing: &mut Value, amount: Value) {
        let mut body = self.fresh.clone();
        let amount = self.stated(&Value::Object(body.clone()), amount);
        body.insert(self.counted.field.to_owned(), amount);
        let row = row::one_key(self.word, Value::Object(body));
        let Some(under) = &self.under else {
            if let Some(rows) = rows_at(thing, &pointer_to(&self.list)) {
                rows.push(row);
            }
            return;
        };
        let Some(mut script) = thing.pointer_mut(&self.thing()).and_then(Wiring::of) else {
            return;
        };
        let answers = self
            .triggers(script.written())
            .first()
            .map(|key| (*key).to_owned());
        let answers = answers.or_else(|| {
            let mut told = row::fresh(under.word)?;
            if let Some(body) = told.get_mut(under.word).and_then(Value::as_object_mut) {
                body.extend(under.told.clone());
            }
            script.add(told)
        });
        if let Some(answers) = answers {
            script.follow(&answers, row);
        }
    }

    /// Takes what stands at `place` away, with the trigger that came to it alone or the list it
    /// leaves empty.
    fn take(&self, thing: &mut Value, place: &str) {
        if self.under.is_some() {
            let of = self.thing();
            let Some(whole) = thing.pointer_mut(&of) else {
                return;
            };
            let Some((_, step)) = script::node_of(place) else {
                return;
            };
            if let Some(mut script) = Wiring::of(whole) {
                let answers = self.triggers(script.written());
                let answers: Vec<String> = answers.into_iter().map(str::to_owned).collect();
                script.take_out(&step);
                for trigger in answers {
                    if wiring::written_after(script.written(), &trigger).is_empty() {
                        script.take_out(&trigger);
                    }
                }
            }
            wiring::settle(whole);
            return;
        }
        remove_at(thing, parent(place));
        let field = pointer_to(&self.list);
        let rows = thing.pointer(&field).and_then(Value::as_array);
        if rows.is_some_and(Vec::is_empty) {
            remove_at(thing, &field);
        }
    }

    /// `amount` as the page's row says it.
    pub fn said(&self, project: &Project, root: &Value, schema: &Value, amount: &Value) -> String {
        let (word, field) = (self.word, self.counted.field);
        row::value_said(project, root, (word, field), (schema, amount), self.owner)
    }

    /// What `text` typed over what `thing` states makes of the amount: a number, one worked out from the one
    /// that stood there, a word that can stand there, or a formula as its page reads one.
    pub fn read(
        &self,
        project: &Project,
        (root, schema): (&Value, &Value),
        thing: &Value,
        text: &str,
    ) -> Result<Value, String> {
        let before = self.amount(thing);
        let before = before.as_deref();
        let unit = self.unit_in(thing);
        let text = unit.map_or(text, |unit| unit.without_sign_unless_relative(text));
        let stood = before.and_then(Value::as_f64);
        if let Some(number) = number_typed(text, stood, false) {
            if is_relative(text) && before.is_some() && stood.is_none() {
                return Err("it holds no number to work on".to_owned());
            }
            return Ok(match unit {
                Some(AmountUnit::Percent) => expression::number_value(number),
                _ => Value::from(number),
            });
        }
        if let Held::Mixed(beside) = held(root, schema) {
            let words = beside.into_iter().flat_map(|one| {
                let words = schema::words_of(root, schema::resolve(root, one));
                words.into_iter().map(Value::String)
            });
            let mut words = words;
            let called = |word: &Value| {
                let said = self.said(project, root, schema, word);
                word.as_str() == Some(text) || said.eq_ignore_ascii_case(text)
            };
            if let Some(word) = words.find(called) {
                return Ok(word);
            }
        }
        let things = |table: &str| project.keys_of(table);
        let names = self.names_among(project, (root, schema), &things);
        super::field::read_line(project, text, &names)
    }

    /// The box what `thing` states there is typed over in, holding `typed`.
    pub fn typed_over(
        &self,
        ui: &mut Ui,
        project: &Project,
        (root, schema): (&Value, &Value),
        thing: &Value,
        (id, typed, refused): (Id, &mut String, bool),
    ) -> Response {
        let things = |table: &str| project.keys_of(table);
        let names = self.names_among(project, (root, schema), &things);
        let language = CellLanguage {
            line: FieldLanguage {
                names: &names,
                unit: self.unit_in(thing),
                of_several: true,
                now: BTreeMap::new(),
            },
            reads: &|text| self.read(project, (root, schema), thing, text).is_ok(),
        };
        let takes = names.takes.as_ref();
        let field = ExpressionField {
            id,
            hint: "",
            help: ExpressionHelp {
                about: super::field::about(takes),
                takes: &super::field::kinds_taken(takes),
            },
            refused,
            focus: false,
            wraps: false,
            close: false,
        };
        field.show(ui, typed, &language).line
    }

    /// What an amount of the shape `schema` is typed among in a table, where nothing tells what is
    /// known to it but what has it.
    fn names_among<'a>(
        &self,
        project: &Project,
        (root, schema): (&Value, &Value),
        things: &'a dyn Fn(&str) -> ThingKeys,
    ) -> Names<'a> {
        Names {
            times: crate::day::times_of_the_game(project),
            takes: schema::comes_to(root, schema),
            owner: self.owner,
            itself: Itself::of(self.owner),
            ..Names::among(things)
        }
    }

    /// What `thing` counts it in, or would.
    fn unit_in(&self, thing: &Value) -> Option<AmountUnit> {
        match self.held(thing) {
            Some(body) => self.unit_of(body),
            None => self.counted_in(),
        }
    }
}

/// How what is typed over an amount in a table reads: as its page has it, or as a word that can
/// stand there.
struct CellLanguage<'a> {
    line: FieldLanguage<'a>,
    reads: &'a dyn Fn(&str) -> bool,
}

impl ExpressionLanguage for CellLanguage<'_> {
    fn wrong(&self, typed: &str) -> Option<Range<usize>> {
        self.line.wrong(typed).filter(|_| !(self.reads)(typed))
    }

    fn ways(&self, typed: &str, caret: usize, all: bool) -> Ways {
        self.line.ways(typed, caret, all)
    }
}

struct Finding<'a> {
    project: &'a Project,
    root: &'a Value,
    /// What a thing of the kind may run as: nothing where only its file tells.
    kinds: Vec<Option<RunnerKind>>,
    path: &'a [String],
    things: &'a [&'a Value],
}

impl Finding<'_> {
    fn under_triggers(&self, nodes: &Value) -> Vec<CountedRow> {
        let known = Vocabulary::get();
        let mut found = Vec::new();
        for word in known.trigger_names() {
            let Some(shape) = shape_of(self.root, nodes, word) else {
                continue;
            };
            let mut told: Vec<Map<String, Value>> = Vec::new();
            let asks_nothing = schema::required(schema::non_null(self.root, shape)).is_empty();
            if asks_nothing && self.are_for(known.trigger_owners(word)) {
                told.push(Map::new());
            }
            for thing in self.things {
                let script = thing.pointer(&pointer_to(self.path));
                for (_, node) in script.into_iter().flat_map(written_nodes) {
                    let tells = trigger_told(node.word, node.body);
                    if node.word == word && !told.contains(&tells) {
                        told.push(tells);
                    }
                }
            }
            for told in told {
                let body = Value::Object(told.clone());
                let title = row::lay(self.project, self.root, word, (shape, &body), self.owner());
                let under = UnderTrigger { word, told };
                found.extend(self.rows(nodes, Some(&under), &title.words()));
            }
        }
        found
    }

    fn owner(&self) -> Option<RunnerKind> {
        self.kinds.first().copied().flatten()
    }

    /// Whether what `owners` have is had by a thing of the kind.
    fn are_for(&self, owners: &[RunnerKind]) -> bool {
        let mut kinds = self.kinds.iter().flatten();
        kinds.any(|kind| owners.contains(kind))
    }

    /// Whether a thing of the kind can be given what is written with `word`, a step where it comes
    /// under a trigger.
    fn takes(&self, word: &str, is_step: bool) -> bool {
        let known = Vocabulary::get();
        if is_step {
            let owners = known.step_owners(word);
            return owners.is_empty() && !self.kinds.is_empty() || self.are_for(owners);
        }
        let mut kinds = self.kinds.iter().flatten();
        let lasts = kinds.any(|kind| known.spec(*kind).lasts_from.is_some());
        let owners = known.row_owners(word);
        lasts && (owners.is_empty() || self.are_for(owners))
    }

    fn rows(&self, kinds: &Value, under: Option<&UnderTrigger>, heading: &str) -> Vec<CountedRow> {
        let known = Vocabulary::get();
        let words: Vec<&'static str> = match under {
            Some(_) => known.step_names().collect(),
            None => known.row_names().collect(),
        };
        let mut found = Vec::new();
        for word in words {
            let (Some(counted), Some(shape)) =
                (row::counted(word), shape_of(self.root, kinds, word))
            else {
                continue;
            };
            let starts = row::fresh(word);
            let starts = starts.as_ref().and_then(|row| row.get(word)?.as_object());
            let row = |told: Map<String, Value>| {
                let mut fresh: Map<String, Value> = starts.cloned().unwrap_or_default();
                fresh.extend(told.clone());
                let body = Value::Object(told.clone());
                CountedRow {
                    owner: self.owner(),
                    list: self.path.to_vec(),
                    under: under.cloned(),
                    word,
                    counted,
                    told,
                    nth: 0,
                    fresh,
                    holds: row::part_of(self.root, shape, counted.field).clone(),
                    name: named(self.project, self.root, word, (shape, &body), self.owner()),
                    heading: heading.to_owned(),
                }
            };
            let mut of_word: Vec<CountedRow> = Vec::new();
            if self.takes(word, under.is_some()) {
                let offered = self.offered(&counted, shape).into_iter().map(row);
                of_word.extend(offered.filter(|row| row.is_whole(self.root, shape)));
            }
            for thing in self.things {
                for told in self.told_in(thing, under, word, counted) {
                    if !of_word.iter().any(|known| known.told == told) {
                        of_word.push(row(told));
                    }
                }
            }
            for row in of_word {
                let most = self.things.iter().map(|thing| row.places(thing).len());
                let most = most.max().unwrap_or_default().max(1);
                found.extend((0..most).map(|nth| CountedRow {
                    nth,
                    name: match nth {
                        0 => row.name.clone(),
                        nth => format!("{} {}", row.name, nth + 1),
                    },
                    ..row.clone()
                }));
            }
        }
        found
    }

    /// What tells the rows a thing could be given apart: nothing, or for each value that is one of
    /// a few words or one of the rules, each of those.
    fn offered(&self, counted: &Counted, shape: &Value) -> Vec<Map<String, Value>> {
        let mut offered = vec![Map::new()];
        let fields = schema::non_null(self.root, shape);
        for name in row::fields_of(counted.reads) {
            let field = schema::non_null(self.root, schema::property(fields, &name));
            let words = match schema::table_of(field) {
                Some(table) if rules::lists(table) => {
                    let reader = self.project.reader();
                    reader.scope().paths_named(table).to_vec()
                }
                _ => match schema::kind(self.root, field) {
                    SchemaKind::Enum(words) => words,
                    _ => Vec::new(),
                },
            };
            offered.extend(words.into_iter().map(|word| {
                let mut told = Map::new();
                told.insert(name.clone(), Value::String(word));
                told
            }));
        }
        offered
    }

    /// What tells apart what `thing` has that is written with `word`.
    fn told_in(
        &self,
        thing: &Value,
        under: Option<&UnderTrigger>,
        word: &'static str,
        counted: Counted,
    ) -> Vec<Map<String, Value>> {
        let of = CountedRow {
            owner: self.owner(),
            list: self.path.to_vec(),
            under: under.cloned(),
            word,
            counted,
            told: Map::new(),
            nth: 0,
            fresh: Map::new(),
            holds: Value::Null,
            name: String::new(),
            heading: String::new(),
        };
        let told = |(of, body): (&str, &Value)| (of == word).then(|| told_by(counted.reads, body));
        if under.is_some() {
            let steps = of.steps(thing).into_iter();
            return steps
                .filter_map(|(_, step)| told((step.word, step.body)))
                .collect();
        }
        let rows = thing
            .pointer(&pointer_to(self.path))
            .and_then(Value::as_array);
        let rows = rows.into_iter().flatten().filter_map(keyed);
        rows.filter_map(|(of, body)| told((of, body))).collect()
    }
}

impl CountedRow {
    /// Whether a new one lacks nothing once its amount is typed.
    fn is_whole(&self, root: &Value, shape: &Value) -> bool {
        let mut body = self.fresh.clone();
        body.insert(self.counted.field.to_owned(), Value::from(1.0));
        row::is_whole(root, shape, &Value::Object(body))
    }
}

/// What the things of `table` may run as in the part of them at `path`: nothing where only the file
/// of one tells.
fn kinds_of(table: &str, path: &[String]) -> Vec<Option<RunnerKind>> {
    match (table, pointer_to(path).as_str()) {
        (PropDef::TABLE, "") => vec![Some(OBJECT_RUNNER), Some(RESOURCE_RUNNER)],
        (BodyDef::TABLE, at) if at == engine::field!(BodyDef, ridden) => vec![Some(MOUNT_RUNNER)],
        (table, "") => vec![RunnerKind::named(table)],
        _ => Vec::new(),
    }
}

/// What the row or the step written with `word` that holds `body` is called, its amount left out.
fn named(
    project: &Project,
    root: &Value,
    word: &str,
    held: (&Value, &Value),
    owner: Option<RunnerKind>,
) -> String {
    row::counted_said(project, root, word, held, owner).words()
}

/// The values of `body` that `reads` names, those it states.
fn told_by(reads: &str, body: &Value) -> Map<String, Value> {
    let said = |held: &Value| !held.is_null() && *held != Value::Bool(false);
    let named = row::fields_of(reads).into_iter();
    named
        .filter_map(|name| {
            let held = body.get(&name).filter(|held| said(held))?.clone();
            Some((name, held))
        })
        .collect()
}

fn trigger_told(word: &str, body: &Value) -> Map<String, Value> {
    let says = row::says(word);
    says.map_or_else(Map::new, |says| told_by(says.reads, body))
}

fn pointer_to(path: &[String]) -> String {
    let names = path.iter().map(|name| format!("/{}", locate::escape(name)));
    names.collect()
}

fn parent(pointer: &str) -> &str {
    pointer.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The list at `at` of `thing`, made empty where the thing has none yet.
fn rows_at<'v>(thing: &'v mut Value, at: &str) -> Option<&'v mut Vec<Value>> {
    if thing.pointer(at).is_none_or(Value::is_null) {
        crate::forms::put_at(thing, at, Some(Value::Array(Vec::new())));
    }
    thing.pointer_mut(at)?.as_array_mut()
}

fn remove_at(thing: &mut Value, at: &str) {
    let Some((around, last)) = at.rsplit_once('/') else {
        return;
    };
    match thing.pointer_mut(around) {
        Some(Value::Array(rows)) => {
            if let Ok(index) = last.parse::<usize>()
                && index < rows.len()
            {
                rows.remove(index);
            }
        }
        Some(Value::Object(fields)) => {
            fields.shift_remove(&locate::unescape(last));
        }
        _ => {}
    }
}
