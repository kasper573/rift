//! The number a row of what a thing does states, as a cell of the table of its kind holds it: which
//! rows the things of a kind can hold, and each read and written where its page has it.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use engine::core::content::locate;
use engine::core::script::{RunnerKind, Vocabulary};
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
use super::row::{self, COUNTED, Counted, Said};
use super::{
    BodyDef, Borne, ContentFile, Held, ItemDef, Owner, Rows, held, keyed, lists_of, menu, rows_of,
    shape_of,
};
use crate::expression::{self, Known, Names};
use crate::project::Project;
use crate::relative::{is_relative, number_typed};
use crate::rules;
use crate::schema::{self, SchemaKind};

/// A kind of row the things of a kind can hold, by where it stands and by what tells it from the
/// others written with its word.
#[derive(Clone, Debug, PartialEq)]
pub struct CountedRow {
    /// The fields that lead to the list the row stands in, or to the headings it stands under.
    list: Vec<String>,
    under: Option<UnderHeading>,
    counted: &'static Counted,
    told: Map<String, Value>,
    /// Which it is of those a thing has that are told alike.
    nth: usize,
    /// How a row a thing hasn't yet begins.
    fresh: Map<String, Value>,
    /// The shape of what it counts.
    holds: Value,
    /// What its page calls it, and what it heads the list it stands in by.
    name: String,
    heading: String,
}

/// The heading a row stands under, and the field of it that holds the steps.
#[derive(Clone, Debug, PartialEq)]
struct UnderHeading {
    word: String,
    told: Map<String, Value>,
    steps: String,
}

static UNIT_VALUES: LazyLock<[Value; 2]> =
    LazyLock::new(|| AmountUnit::ALL.map(|unit| unit.word().into()));

/// What lasts, or happens under a heading, in the field at `path` of a thing of `table`, as its
/// page heads it: none for a field that holds something else.
pub(crate) fn heading_of_field(root: &Value, table: &str, field: &Value) -> Option<&'static str> {
    super::last(root, field).then(|| lasting_heading(table))
}

/// Every row that counts something which the things of `table` can hold in the list `field` at
/// `path`: those any of them may be given, and those that `things` hold besides.
pub(crate) fn rows_in_field(
    project: &Project,
    (root, table): (&Value, &str),
    (path, field): (&[String], &Value),
    things: &[&Value],
) -> Vec<CountedRow> {
    let SchemaKind::Array(items) = schema::kind(root, schema::non_null(root, field)) else {
        return Vec::new();
    };
    let Some(kind) = rows_of(root, items) else {
        return Vec::new();
    };
    let finding = Finding {
        project,
        root,
        owners: owners(table, &path[..path.len() - 1]),
        path,
        things,
    };
    let rows = schema::resolve(root, items);
    match kind {
        Rows::Lasting => finding.rows(rows, Rows::Lasting, None, lasting_heading(table)),
        Rows::Steps => {
            let name = path.last().map_or("", String::as_str);
            finding.rows(rows, Rows::Steps, None, &schema::label(name, field))
        }
        Rows::Headings => finding.under_headings(rows, table),
    }
}

/// The name of each row that counts something among `rows`, a list of what a thing does, and the
/// sentence of every row there: what a filter finds one by.
pub(crate) fn said_of_row(
    project: &Project,
    root: &Value,
    items: &Value,
    row: &Value,
) -> Option<Vec<String>> {
    rows_of(root, items).filter(|kind| *kind != Rows::Headings)?;
    let (word, body) = keyed(row)?;
    let shape = shape_of(root, schema::resolve(root, items), word)?;
    let said = row::row_said(word).or_else(|| row::step_said(word))?;
    let whole = row::lay_in(project, root, said, (shape, body), Known::BOTH).words();
    let name = Counted::of(word).map(|counted| named(project, root, counted, shape, body));
    Some(std::iter::once(whole).chain(name).collect())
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
            self.counted.word,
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
        AmountUnit::of_field((self.counted.word, self.counted.amount), &self.holds, body)
    }

    /// The shape of what it counts.
    pub fn schema<'r>(&self, root: &'r Value, field: &'r Value) -> &'r Value {
        let shape = self.shape(root, field);
        shape.map_or(&Value::Null, |shape| {
            row::part_of(root, shape, self.counted.amount)
        })
    }

    fn shape<'r>(&self, root: &'r Value, field: &'r Value) -> Option<&'r Value> {
        let mut rows = schema::item_of(root, field)?;
        if let Some(under) = &self.under {
            let heading = shape_of(root, rows, &under.word)?;
            let steps = schema::property(schema::non_null(root, heading), &under.steps);
            rows = steps_of(root, steps)?;
        }
        shape_of(root, rows, self.counted.word)
    }

    /// Where in `thing` what the row holds stands, where the thing has it.
    pub fn place(&self, thing: &Value) -> Option<String> {
        self.places(thing).into_iter().nth(self.nth)
    }

    fn places(&self, thing: &Value) -> Vec<String> {
        let mut places = Vec::new();
        for list in self.lists(thing) {
            let rows = thing.pointer(&list).and_then(Value::as_array);
            for (index, row) in rows.into_iter().flatten().enumerate() {
                if let Some((word, body)) = keyed(row)
                    && word == self.counted.word
                    && told_by(self.counted.reads, body) == self.told
                {
                    places.push(format!("{list}/{index}/{}", locate::escape(word)));
                }
            }
        }
        places
    }

    /// Every list of `thing` the row can stand in: one for each heading like its own.
    fn lists(&self, thing: &Value) -> Vec<String> {
        let field = pointer_to(&self.list);
        let Some(under) = &self.under else {
            return vec![field];
        };
        let headings = thing.pointer(&field).and_then(Value::as_array);
        let headings = headings.into_iter().flatten().enumerate();
        headings
            .filter_map(|(index, heading)| {
                let (word, body) = keyed(heading)?;
                let same = *word == under.word && heading_told(word, body) == under.told;
                same.then(|| format!("{field}/{index}/{word}/{}", locate::escape(&under.steps)))
            })
            .collect()
    }

    fn held<'v>(&self, thing: &'v Value) -> Option<&'v Value> {
        thing.pointer(&self.place(thing)?)
    }

    /// What `thing` states there, as its page says it.
    pub fn amount<'v>(&self, thing: &'v Value) -> Option<Cow<'v, Value>> {
        let body = self.held(thing)?;
        let stated = body.get(self.counted.amount)?;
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
                    body[self.counted.amount] = self.stated(body, amount);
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
        body.insert(self.counted.amount.to_owned(), amount);
        let row = menu::one_key(self.counted.word, Value::Object(body));
        if let Some(list) = self.lists(thing).first()
            && let Some(rows) = rows_at(thing, list)
        {
            rows.push(row);
            return;
        }
        if let Some(under) = &self.under
            && let Some(headings) = rows_at(thing, &pointer_to(&self.list))
        {
            let mut body = under.told.clone();
            body.insert(under.steps.clone(), Value::Array(vec![row]));
            headings.push(menu::one_key(&under.word, Value::Object(body)));
        }
    }

    /// Takes the row at `place` away, with the heading that held it alone and the list it leaves
    /// empty.
    fn take(&self, thing: &mut Value, place: &str) {
        let row = parent(place);
        remove_at(thing, row);
        let list = parent(row);
        let is_empty = |thing: &Value, list: &str| {
            let rows = thing.pointer(list).and_then(Value::as_array);
            rows.is_some_and(Vec::is_empty)
        };
        if self.under.is_some() && is_empty(thing, list) {
            let body = parent(list);
            let alone = thing.pointer(body).and_then(Value::as_object);
            if alone.is_some_and(|body| body.len() == 1) {
                remove_at(thing, parent(body));
            }
        }
        let field = pointer_to(&self.list);
        if is_empty(thing, &field) {
            remove_at(thing, &field);
        }
    }

    /// `amount` as the page's row says it.
    pub fn said(&self, project: &Project, root: &Value, schema: &Value, amount: &Value) -> String {
        let (word, field) = (self.counted.word, self.counted.amount);
        row::value_said(project, root, (word, field), schema, amount)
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
                words.into_iter().map(|(word, _)| Value::String(word))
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
        let things = |table: &str| project.names_of(table);
        let names = names_among(project, (root, schema), &things);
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
        let things = |table: &str| project.names_of(table);
        let names = names_among(project, (root, schema), &things);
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
        };
        field.show(ui, typed, &language).line
    }

    /// What `thing` counts it in, or would.
    fn unit_in(&self, thing: &Value) -> Option<AmountUnit> {
        match self.held(thing) {
            Some(body) => self.unit_of(body),
            None => self.counted_in(),
        }
    }
}

/// What an amount of the shape `schema` is typed among in a table, where nothing tells what is
/// known to it.
fn names_among<'a>(
    project: &Project,
    (root, schema): (&Value, &Value),
    things: &'a dyn Fn(&str) -> Vec<String>,
) -> Names<'a> {
    Names {
        times: crate::day::times_of_the_game(project),
        takes: schema::comes_to(root, schema),
        ..Names::among(things)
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
    owners: Vec<Owner>,
    path: &'a [String],
    things: &'a [&'a Value],
}

impl Finding<'_> {
    fn under_headings(&self, rows: &Value, table: &str) -> Vec<CountedRow> {
        let mut found = Vec::new();
        for said in row::HEADINGS {
            let Some(shape) = shape_of(self.root, rows, said.word) else {
                continue;
            };
            let lists = lists_of(self.root, shape);
            let fields = schema::non_null(self.root, shape);
            let steps = lists.iter().find_map(|name| {
                Some((name, steps_of(self.root, schema::property(fields, name))?))
            });
            let Some((name, steps)) = steps else {
                continue;
            };
            let mut told: Vec<Map<String, Value>> = Vec::new();
            let asks_nothing = schema::required(fields)
                .iter()
                .all(|field| lists.iter().any(|list| list == field));
            if asks_nothing && self.happens(said.word) {
                told.push(Map::new());
            }
            for thing in self.things {
                let headings = thing.pointer(&pointer_to(self.path));
                let headings = headings.and_then(Value::as_array).into_iter().flatten();
                for (word, body) in headings.filter_map(keyed) {
                    let tells = heading_told(word, body);
                    if word == said.word && !told.contains(&tells) {
                        told.push(tells);
                    }
                }
            }
            let reads = super::heading_reads(table, said.word).unwrap_or(said.reads);
            for told in told {
                let body = Value::Object(told.clone());
                let said = Said { reads, ..*said };
                let title =
                    row::lay_in(self.project, self.root, &said, (shape, &body), Known::BOTH);
                let under = UnderHeading {
                    word: said.word.to_owned(),
                    told,
                    steps: name.clone(),
                };
                found.extend(self.rows(steps, Rows::Steps, Some(&under), &title.words()));
            }
        }
        found
    }

    /// Whether the heading written with `word` is one a thing of the kind can have.
    fn happens(&self, word: &str) -> bool {
        menu::fresh_heading(word).is_some_and(|heading| {
            let mut owners = self.owners.iter();
            owners.any(|owner| {
                let answers = owner.answers(self.project, &heading);
                answers.is_some_and(|answers| answers.here)
            })
        })
    }

    /// Whether a thing of the kind can be given a row written with `word`.
    fn takes(&self, kind: Rows, word: &str) -> bool {
        let known = Vocabulary::get();
        let mut owners = self.owners.iter();
        match kind {
            Rows::Lasting => {
                let of = known.row_owners(word);
                owners.any(|owner| owner.lasts() && menu::is_for(of, owner))
            }
            _ => {
                let of = known.step_owners(word);
                owners.any(|owner| menu::is_for(of, owner))
            }
        }
    }

    fn rows(
        &self,
        rows: &Value,
        kind: Rows,
        under: Option<&UnderHeading>,
        heading: &str,
    ) -> Vec<CountedRow> {
        let mut found = Vec::new();
        for counted in COUNTED {
            let Some(shape) = shape_of(self.root, rows, counted.word) else {
                continue;
            };
            let said = row::row_said(counted.word).or_else(|| row::step_said(counted.word));
            let starts = said.and_then(|said| serde_json::from_str(said.starts).ok());
            let row = |told: Map<String, Value>| {
                let mut fresh: Map<String, Value> = starts.clone().unwrap_or_default();
                fresh.extend(told.clone());
                let body = Value::Object(told.clone());
                let name = named(self.project, self.root, counted, shape, &body);
                CountedRow {
                    list: self.path.to_vec(),
                    under: under.cloned(),
                    counted,
                    told,
                    nth: 0,
                    fresh,
                    holds: row::part_of(self.root, shape, counted.amount).clone(),
                    name,
                    heading: heading.to_owned(),
                }
            };
            let mut of_word: Vec<CountedRow> = Vec::new();
            if self.takes(kind, counted.word) {
                let offered = self.offered(counted, shape).into_iter().map(row);
                of_word.extend(offered.filter(|row| row.is_whole(self.root, shape)));
            }
            for thing in self.things {
                for told in self.told_in(thing, under, counted) {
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

    /// What tells apart each row like `counted` that `thing` holds.
    fn told_in(
        &self,
        thing: &Value,
        under: Option<&UnderHeading>,
        counted: &'static Counted,
    ) -> Vec<Map<String, Value>> {
        let of = CountedRow {
            list: self.path.to_vec(),
            under: under.cloned(),
            counted,
            told: Map::new(),
            nth: 0,
            fresh: Map::new(),
            holds: Value::Null,
            name: String::new(),
            heading: String::new(),
        };
        let lists = of.lists(thing);
        let rows = lists
            .iter()
            .filter_map(|list| thing.pointer(list)?.as_array());
        let rows = rows.flatten().filter_map(keyed);
        rows.filter(|(word, _)| *word == counted.word)
            .map(|(_, body)| told_by(counted.reads, body))
            .collect()
    }
}

impl CountedRow {
    /// Whether a new one lacks nothing once its amount is typed.
    fn is_whole(&self, root: &Value, shape: &Value) -> bool {
        let mut body = self.fresh.clone();
        body.insert(self.counted.amount.to_owned(), Value::from(1.0));
        row::lacked(root, shape, &Value::Object(body)).is_none()
    }
}

/// What the things of `table` may run as in the part of them at `path`: nothing where only the file
/// of one tells.
fn owners(table: &str, path: &[String]) -> Vec<Owner> {
    let kinds = match (table, pointer_to(path).as_str()) {
        (PropDef::TABLE, "") => vec![Some(OBJECT_RUNNER), Some(RESOURCE_RUNNER)],
        (BodyDef::TABLE, at) if at == engine::field!(BodyDef, ridden) => vec![Some(MOUNT_RUNNER)],
        (table, "") => vec![RunnerKind::named(table)],
        _ => Vec::new(),
    };
    let owner = |kind| Owner {
        table: table.to_owned(),
        kind,
        borne: borne_by_all(table),
        lands_on_several: None,
    };
    kinds.into_iter().map(owner).collect()
}

/// How the things of `table` are had, told alike for all of them: a column is of worn and carried
/// ones both.
fn borne_by_all(table: &str) -> Option<Borne> {
    (table == ItemDef::TABLE).then_some(Borne::Worn)
}

fn lasting_heading(table: &str) -> &'static str {
    let owner = Owner {
        table: table.to_owned(),
        kind: None,
        borne: borne_by_all(table),
        lands_on_several: None,
    };
    owner.lasting_heading()
}

/// What the row `body` of the kind `counted` is called, its amount left out.
fn named(
    project: &Project,
    root: &Value,
    counted: &Counted,
    shape: &Value,
    body: &Value,
) -> String {
    row::counted_said(project, root, counted, (shape, body)).words()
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

fn heading_told(word: &str, body: &Value) -> Map<String, Value> {
    let said = row::heading_said(word);
    said.map_or_else(Map::new, |said| told_by(said.reads, body))
}

fn steps_of<'r>(root: &'r Value, shape: &'r Value) -> Option<&'r Value> {
    match held(root, shape) {
        Held::Steps(rows) => Some(rows),
        _ => None,
    }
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
