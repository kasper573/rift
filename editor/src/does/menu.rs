//! The menus that add to what a thing does: a step, found in its group or by typing; a heading,
//! with who *them* is under it; a row that lasts.

use engine::core::content::{ContentFile, locate};
use engine::core::script::{RunnerKind, Vocabulary};
use engine::systems::skill::SkillDef;
use serde_json::{Map, Value};
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Id, Response, Ui};
use ui::{face, form, ink, input, sheet, words};

use super::row::{self, Group, Known, Piece, Said};
use super::{Held, Owner, formula, held, keyed, names_here, shape_of};
use crate::app::Editor;
use crate::forms::{self, FormAction, FormCx};
use crate::keymap::EditorKey;
use crate::rows;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownMenu, ShownMenuGroup, ShownMenuRow};
use crate::tabs::shown_path;

const WIDTH: f32 = 340.0;
const HEIGHT: f32 = 420.0;

/// A line of a menu: what it adds, and why it can't be added here when it can't.
pub(super) struct Line<'a> {
    said: &'a Said,
    title: String,
    about: String,
    grey: Option<String>,
    fresh: Value,
    /// The thing it makes for its row to act on.
    makes: Option<Made>,
    on: Option<On>,
}

/// The thing a line has its step hold.
struct On {
    /// What it is called, in small letters.
    name: String,
    /// Whether the step's own sentence says it: it is no more than one of the step's values else.
    said: bool,
}

/// A thing a line of the menu makes: of which kind, called what, and where its row names it.
struct Made {
    table: String,
    name: String,
    names_at: String,
}

impl Line<'_> {
    /// Whether it is found by `sought`, typed in small letters.
    fn holds(&self, sought: &str) -> bool {
        sought.is_empty()
            || self.title.to_lowercase().contains(sought)
            || self.about.to_lowercase().contains(sought)
            || self.said.word.replace('_', " ").contains(sought)
    }

    /// How near what it is called is to `sought`, typed in small letters, the nearest least: the
    /// step's own word or name, one that begins so, one with a word that does, one that holds it
    /// anywhere, and one that only what is said of it does. Of those as near, a step about the
    /// thing named comes before one that only holds it, and the thing called just that before one
    /// whose name goes on.
    fn farness(&self, sought: &str) -> (usize, bool, bool) {
        let named = [self.said.word.replace('_', " "), self.title.to_lowercase()];
        let any = |near: &dyn Fn(&str) -> bool| named.iter().any(|name| near(name));
        let begins_a_word = |name: &str| name.split(' ').any(|word| word.starts_with(sought));
        let nearness = [
            any(&|name| name == sought),
            any(&|name| name.starts_with(sought)),
            any(&begins_a_word),
            any(&|name| name.contains(sought)),
        ];
        let place = nearness.iter().position(|near| *near);
        let held = self.on.as_ref();
        (
            place.unwrap_or(nearness.len()),
            held.is_some_and(|on| !on.said),
            held.is_some_and(|on| on.name != sought),
        )
    }
}

/// Whether any of `lines` can be added.
pub(super) fn any_to_add(lines: &[Line]) -> bool {
    lines.iter().any(|line| line.grey.is_none())
}

/// What opens a menu.
#[derive(Clone, Copy)]
pub(super) enum Opens {
    /// A press on what it hangs under.
    Press,
    /// Only what asks for it by its name: it hangs under a box that is typed in.
    Asked,
}

/// The menu of steps under `button`, each in its group and only as far as `owner` can run it:
/// the row picked, as a list of the shape `rows` holds it. `told` is the list the row goes into,
/// as its row `at`. A line that makes the thing its step acts on has the editor make it, and add
/// the row once it is there.
pub(super) fn steps(
    cx: &mut FormCx,
    (button, id, opens): (&Response, Id, Opens),
    owner: &Owner,
    rows: &Value,
    (told, at): (&str, usize),
) -> Option<Value> {
    let mut picked = None;
    popup(button, id, opens).show(|ui| {
        let typed = typed_in(ui, id, "Find a step, or a thing to act on");
        let can = |said: &Said| is_for(Vocabulary::get().step_owners(said.word), owner);
        let known: Vec<&Said> = row::STEPS
            .iter()
            .filter(|said| shape_of(cx.root, rows, said.word).is_some())
            .collect();
        let mut lines: Vec<Line> = known
            .iter()
            .filter(|said| can(said))
            .filter_map(|said| {
                Some(Line {
                    said,
                    title: said.title.to_owned(),
                    about: said.about.to_owned(),
                    grey: None,
                    fresh: fresh_on(cx, owner, said)?,
                    makes: None,
                    on: None,
                })
            })
            .collect();
        let left_out = lines.len() < known.len();
        if typed.chars().count() >= 2 {
            let sought = typed.to_lowercase();
            let (acting, making) = on_things(cx, rows, &typed);
            lines.extend(acting.into_iter().filter(|line| can(line.said)));
            let any = lines.iter().any(|line| line.holds(&sought));
            for (line, like_others) in making {
                let table = line.makes.as_ref().map(|made| &made.table);
                let made = |other: &Line| other.makes.as_ref().map(|made| &made.table) == table;
                if can(line.said) && (like_others || !any) && !lines.iter().any(made) {
                    lines.push(line);
                }
            }
        }
        let line = pick(ui, &typed, &lines, true, told).map(|line| &lines[line]);
        picked = match line.map(|line| (line, &line.makes)) {
            Some((line, Some(made))) => {
                cx.actions.push(FormAction::NewThingInStep {
                    table: made.table.clone(),
                    name: made.name.clone(),
                    list: told.to_owned(),
                    at,
                    row: line.fresh.clone(),
                    names_at: made.names_at.clone(),
                });
                None
            }
            Some((line, None)) => Some(line.fresh.clone()),
            None => None,
        };
        if left_out {
            let name = crate::lists::one_of_kind(&owner.table);
            let one = words::article(&name);
            ui.label(face::small_faint(format!(
                "Only steps {one} {name} can run are listed."
            )));
        }
    });
    picked
}

/// The menu of rows that last.
pub(super) fn lasting(
    cx: &mut FormCx,
    (button, id): (&Response, Id),
    owner: &Owner,
    rows: &Value,
    told: &str,
) -> Option<Value> {
    let mut picked = None;
    popup(button, id, Opens::Press).show(|ui| {
        let typed = typed_in(ui, id, "Find a row");
        let lines: Vec<Line> = row::ROWS
            .iter()
            .filter(|said| shape_of(cx.root, rows, said.word).is_some())
            .filter(|said| is_for(Vocabulary::get().row_owners(said.word), owner))
            .filter_map(|said| {
                Some(Line {
                    said,
                    title: said.title.to_owned(),
                    about: said.about.to_owned(),
                    grey: None,
                    fresh: fresh(said)?,
                    makes: None,
                    on: None,
                })
            })
            .collect();
        picked = pick(ui, &typed, &lines, false, told).map(|line| lines[line].fresh.clone());
    });
    picked
}

/// The headings that happen to `owner`, each as a line of the menu that adds one: it says who
/// *them* is under it, and one of those in `has` that holds nothing but steps says it is there
/// already.
pub(super) fn heading_lines(
    cx: &FormCx,
    owner: &Owner,
    rows: &Value,
    has: &[&String],
) -> Vec<Line<'static>> {
    let lines = row::HEADINGS.iter().filter_map(|said| {
        let shape = shape_of(cx.root, rows, said.word)?;
        let fresh = fresh_heading_of(cx, shape, said.word);
        let answers = owner.answers(cx.project, &fresh);
        if matches!(answers, Some((false, _))) {
            return None;
        }
        let valueless = schema::properties(schema::non_null(cx.root, shape))
            .iter()
            .all(|(_, field)| matches!(held(cx.root, field), Held::Steps(_)));
        let there = valueless && has.iter().any(|word| *word == said.word);
        let about = match answers {
            Some((_, false)) => "About nobody: its steps act on me.".to_owned(),
            _ if said.about.is_empty() => "About nobody: its steps act on me.".to_owned(),
            _ => format!("Them is {}.", said.about),
        };
        Some(Line {
            said,
            title: owner
                .heading_reads(said.word)
                .unwrap_or(said.title)
                .to_owned(),
            about,
            grey: there
                .then(|| "It has this heading already".to_owned())
                .or_else(|| owner.barred(said.word).map(str::to_owned)),
            fresh,
            makes: None,
            on: None,
        })
    });
    lines.collect()
}

/// A heading offered by its name: what it is called as its page will head it, who *them* is
/// under it, the row that begins it, and the field and word that tell it from the others written
/// with the same word.
pub(super) struct NamedHeading {
    pub title: String,
    pub about: String,
    pub row: Value,
    pub told_by: Option<(String, Value)>,
}

impl NamedHeading {
    /// Whether `heading`, a row a thing has, is this one.
    pub fn is(&self, heading: &Value) -> bool {
        let (Some((word, held)), Some((own, _))) = (keyed(heading), keyed(&self.row)) else {
            return false;
        };
        let told = self.told_by.as_ref();
        word == own && told.is_none_or(|(field, by)| held.get(field) == Some(by))
    }
}

/// A row or a step that is found by typing: what it is called, the word it is found by besides,
/// and the row that begins it.
pub(super) struct FoundRow {
    pub title: String,
    pub word: String,
    pub row: Value,
}

/// The rows that last that `owner` can hold, `rows` being what they may be: one that can't be
/// without a word of several is one for each of those words.
pub(super) fn lasting_found(cx: &FormCx, owner: &Owner, rows: &Value) -> Vec<FoundRow> {
    let mut found = Vec::new();
    for said in row::ROWS {
        let shape = shape_of(cx.root, rows, said.word);
        let (Some(shape), Some(fresh)) = (shape, fresh(said)) else {
            continue;
        };
        if !is_for(Vocabulary::get().row_owners(said.word), owner) {
            continue;
        }
        let fields = schema::non_null(cx.root, shape);
        let of_words = schema::required(fields).into_iter().find_map(|name| {
            let field = schema::non_null(cx.root, schema::property(fields, name));
            match schema::kind(cx.root, field) {
                SchemaKind::Enum(words) => Some((name, field, words)),
                _ => None,
            }
        });
        let Some((name, field, words)) = of_words else {
            found.push(FoundRow {
                title: said.title.to_owned(),
                word: said.word.replace('_', " "),
                row: fresh,
            });
            continue;
        };
        for by in words {
            let called = schema::called(cx.root, field, &by).to_lowercase();
            let mut row = fresh.clone();
            if let Some(held) = row.get_mut(said.word).and_then(Value::as_object_mut) {
                held.insert(name.to_owned(), Value::String(by));
            }
            found.push(FoundRow {
                title: format!("{} {called}", words::capitalised(said.word)),
                word: called,
                row,
            });
        }
    }
    found
}

/// The steps `owner` can run, `rows` being what a step under one of its headings may be.
pub(super) fn steps_found(cx: &FormCx, owner: &Owner, rows: &Value) -> Vec<FoundRow> {
    let known = row::STEPS.iter().filter(|said| {
        shape_of(cx.root, rows, said.word).is_some()
            && is_for(Vocabulary::get().step_owners(said.word), owner)
    });
    let found = known.filter_map(|said| {
        Some(FoundRow {
            title: said.title.to_owned(),
            word: said.word.replace('_', " "),
            row: fresh_on(cx, owner, said)?,
        })
    });
    found.collect()
}

/// The headings that happen to `owner`, each by its name: a heading that one word of several
/// tells apart is one for each of those words.
pub(super) fn headings_by_name(cx: &FormCx, owner: &Owner, rows: &Value) -> Vec<NamedHeading> {
    let mut named = Vec::new();
    let lines = heading_lines(cx, owner, rows, &[]).into_iter();
    for line in lines.filter(|line| line.grey.is_none()) {
        let word = line.said.word;
        let Some(shape) = shape_of(cx.root, rows, word) else {
            continue;
        };
        let fields = schema::properties(schema::non_null(cx.root, shape));
        let told_by = fields.into_iter().find_map(|(name, field)| {
            match schema::kind(cx.root, schema::non_null(cx.root, field)) {
                SchemaKind::Enum(words) => Some((name.clone(), words)),
                _ => None,
            }
        });
        let reads = owner.heading_reads(word).unwrap_or(line.said.reads);
        let said = Said {
            reads,
            ..*line.said
        };
        let titled = |row: &Value| {
            let body = row.get(word).unwrap_or(&Value::Null);
            row::lay(cx, &said, shape, body, Known::BOTH).words()
        };
        let Some((field, words)) = told_by else {
            named.push(NamedHeading {
                title: titled(&line.fresh),
                about: line.about,
                row: line.fresh,
                told_by: None,
            });
            continue;
        };
        for by in words {
            let mut row = line.fresh.clone();
            if let Some(held) = row.get_mut(word).and_then(Value::as_object_mut) {
                held.insert(field.clone(), Value::String(by.clone()));
            }
            named.push(NamedHeading {
                title: titled(&row),
                about: line.about.clone(),
                row,
                told_by: Some((field.clone(), Value::String(by))),
            });
        }
    }
    named
}

/// The menu of the headings `lines` under `button`: the one picked.
pub(super) fn headings(button: &Response, lines: &[Line]) -> Option<Value> {
    let id = button.id.with("when");
    let mut picked = None;
    popup(button, id, Opens::Press).show(|ui| {
        let typed = typed_in(ui, id, "Find what it answers to");
        picked = pick(ui, &typed, lines, false, "").map(|line| lines[line].fresh.clone());
    });
    picked
}

/// A step asked for with a thing made for it: the list of the page of `key` it goes into, where,
/// and the row, which names the thing.
pub(crate) struct StepMade {
    key: String,
    list: String,
    at: usize,
    row: Value,
}

/// Makes a thing of `table` called `name` and hands `row`, naming it at `names_at`, to the list
/// `list` of the page of the thing at `key`, which adds it as its row `at` like any row picked.
pub(crate) fn new_thing_in_step(
    editor: &mut Editor,
    key: &str,
    (table, name): (&str, &str),
    (list, at): (&str, usize),
    mut row: Value,
    names_at: &str,
) -> Result<(), String> {
    let made = rows::new_thing_into(editor, table, name, &[])?;
    let named = row.pointer_mut(names_at).ok_or("The step doesn't read")?;
    *named = Value::String(made);
    editor.form.step_made = Some(StepMade {
        key: key.to_owned(),
        list: list.to_owned(),
        at,
        row,
    });
    Ok(())
}

impl StepMade {
    /// The row `row` for the end of the list `list` of the page of `key`.
    pub fn at_the_end(key: &str, list: String, row: Value) -> StepMade {
        StepMade {
            key: key.to_owned(),
            list,
            at: usize::MAX,
            row,
        }
    }

    /// Whether it waits for the page of `key`.
    pub fn is_for(&self, key: &str) -> bool {
        self.key == key
    }
}

/// The step made for the list `list` of the page of `key`, once: the row and where it goes.
pub(super) fn take_made(cx: &mut FormCx, key: &str, list: &str) -> Option<(usize, Value)> {
    let made = cx
        .state
        .step_made
        .take_if(|made| made.key == key && made.list == list)?;
    Some((made.at, made.row))
}

/// A heading written with `word` that holds no step yet.
pub(super) fn fresh_heading(word: &str) -> Option<Value> {
    fresh(row::heading_said(word)?)
}

/// A step written with `word` as it starts out.
pub(super) fn fresh_step(word: &str) -> Option<Value> {
    fresh(row::step_said(word)?)
}

pub(super) fn is_talk(word: &str) -> bool {
    word == row::TALK
}

pub(super) fn branch_said(of: &str) -> Option<&'static Said> {
    row::branch_said(of)
}

/// What the button that adds a row to the list of the step `of` says.
pub(super) fn branch_adds(of: &str) -> &'static str {
    row::branch_said(of).map_or("Add row", |said| said.title)
}

pub(super) fn fresh_branch(of: &str) -> Option<Value> {
    serde_json::from_str(row::branch_said(of)?.starts).ok()
}

/// Whether the step written with `word`, which holds a list of rows, stands in its list as a row
/// of its own above them.
pub(super) fn has_row_of_its_own(word: &str) -> bool {
    word != row::ANSWERS
}

fn fresh(said: &Said) -> Option<Value> {
    Some(one_key(said.word, serde_json::from_str(said.starts).ok()?))
}

/// A step as it starts out on `owner`: one a skill starts with a value of its own has it typed.
fn fresh_on(cx: &FormCx, owner: &Owner, said: &Said) -> Option<Value> {
    let mut row = fresh(said)?;
    let (word, field, typed) = row::STARTS_ON_A_SKILL;
    if said.word == word && owner.table == SkillDef::TABLE {
        let names = names_here(cx, true);
        let body = row.get_mut(word).and_then(Value::as_object_mut);
        if let (Some(body), Ok(value)) = (body, formula::read(typed, &names.as_names())) {
            body.insert(field.to_owned(), value);
        }
    }
    Some(row)
}

pub(super) fn one_key(word: &str, body: Value) -> Value {
    let mut row = Map::new();
    row.insert(word.to_owned(), body);
    Value::Object(row)
}

/// A heading of the shape `shape` with what it can't be without, and its lists empty.
fn fresh_heading_of(cx: &FormCx, shape: &Value, word: &str) -> Value {
    let fields = schema::non_null(cx.root, shape);
    let mut body = schema::template(cx.root, fields, cx.nearby());
    if !body.is_object() {
        body = Value::Object(Map::new());
    }
    if let Some(held_by) = body.as_object_mut() {
        for (name, field) in schema::properties(fields) {
            if matches!(held(cx.root, field), Held::Steps(_))
                && schema::required(fields).contains(&name.as_str())
            {
                held_by.insert(name.clone(), Value::Array(Vec::new()));
            }
        }
    }
    one_key(word, body)
}

/// The steps that act on a thing whose name holds `typed`, each with that thing in place and
/// called by what it then says (*Give Burning*); and those that act on a new thing called what
/// was typed, where no thing is, each with whether things of its kind hold what was typed.
fn on_things<'a>(cx: &FormCx, rows: &Value, typed: &str) -> (Vec<Line<'a>>, Vec<(Line<'a>, bool)>) {
    let mut lines = Vec::new();
    let mut making = Vec::new();
    let sought = typed.to_lowercase();
    for said in row::STEPS {
        let Some(shape) = shape_of(cx.root, rows, said.word) else {
            continue;
        };
        let fields = schema::non_null(cx.root, shape);
        let Some(held) = ThingHeld::in_step(cx, fields) else {
            continue;
        };
        let mut called_so = false;
        let mut like_others = false;
        let mut lines_of_step: Vec<(Line, String)> = Vec::new();
        for path in cx.project.names_of(&held.table) {
            let name = forms::name_in(cx.project, &held.table, &path);
            let found = name.to_lowercase();
            called_so |= found == sought;
            like_others |= found.contains(&sought);
            if !found.contains(&sought) || lines.len() + lines_of_step.len() >= MOST_THINGS {
                continue;
            }
            let Some(fresh) = fresh(said).and_then(|fresh| held.naming(said, fresh, &path)) else {
                continue;
            };
            let says = fresh
                .get(said.word)
                .and_then(|body| held.said(cx, said, shape, body));
            let line = Line {
                said,
                on: Some(On {
                    name: found,
                    said: says.is_some(),
                }),
                title: says.unwrap_or_else(|| format!("{} · {name}", said.title)),
                about: said.about.to_owned(),
                grey: None,
                fresh,
                makes: None,
            };
            lines_of_step.push((line, path));
        }
        let titles: Vec<String> = (lines_of_step.iter())
            .map(|(line, _)| line.title.clone())
            .collect();
        lines.extend(lines_of_step.into_iter().map(|(mut line, path)| {
            if titles.iter().filter(|title| **title == line.title).count() > 1 {
                line.about = format!("{} · {}", shown_path(&path), line.about);
            }
            line
        }));
        if called_so || row::ACTS_ON_WHAT_IS.contains(&said.word) {
            continue;
        }
        let Some(fresh) = fresh(said).and_then(|fresh| held.naming(said, fresh, "")) else {
            continue;
        };
        let one = crate::lists::one_of_kind(&held.table);
        let line = Line {
            said,
            title: format!("New {one} “{typed}”"),
            about: "Made here; its page opens in the next tab.".to_owned(),
            grey: None,
            fresh,
            makes: Some(Made {
                table: held.table.clone(),
                name: typed.to_owned(),
                names_at: held.place_in(said),
            }),
            on: None,
        };
        making.push((line, like_others));
    }
    (lines, making)
}

/// Where a step holds the thing it acts on.
struct ThingHeld {
    /// The field of the step the thing stands in or under.
    field: String,
    table: String,
    /// What the field holds with the thing in it, the thing left out.
    around: Value,
    /// Where the thing is named within what the field holds.
    within: String,
}

impl ThingHeld {
    /// Where a step of the shape `fields` holds a thing: in the first of its fields that names
    /// one, alone or where a formula could stand, in a list of them, or one level down in what
    /// the field or the rows of its list hold.
    fn in_step(cx: &FormCx, fields: &Value) -> Option<ThingHeld> {
        let named = schema::properties(fields).into_iter();
        let mut held = named.filter_map(|(field, shape)| {
            let (table, around, within) = thing_in(cx, shape, true)?;
            Some(ThingHeld {
                field: field.clone(),
                table,
                around,
                within,
            })
        });
        held.next()
    }

    /// Where the thing is named in a row of the kind `said`.
    fn place_in(&self, said: &Said) -> String {
        let (word, field) = (locate::escape(said.word), locate::escape(&self.field));
        format!("/{word}/{field}{}", self.within)
    }

    /// The row `fresh` of the kind `said` with the thing at `path` in place.
    fn naming(&self, said: &Said, mut fresh: Value, path: &str) -> Option<Value> {
        let at = self.place_in(said);
        if fresh.pointer(&at).is_none() {
            let body = fresh.get_mut(said.word).and_then(Value::as_object_mut)?;
            body.insert(self.field.clone(), self.around.clone());
        }
        *fresh.pointer_mut(&at)? = Value::String(path.to_owned());
        Some(fresh)
    }

    /// What the row `body` of the kind `said` says up to its thing, and the word after it where
    /// that is one of the step's name: *Give Burning*, *Put Boots on*.
    fn said(&self, cx: &FormCx, said: &Said, shape: &Value, body: &Value) -> Option<String> {
        let under = format!("/{}", locate::escape(&self.field));
        let mut says = String::new();
        let mut pieces = row::lay(cx, said, shape, body, Known::BOTH)
            .pieces
            .into_iter();
        loop {
            match pieces.next()? {
                Piece::Words { text, .. } => says.push_str(&text),
                Piece::Value { at, said, .. } => {
                    says.push_str(&said);
                    if at == under || at.starts_with(&format!("{under}/")) {
                        break;
                    }
                }
            }
        }
        if let Some(Piece::Words { text, .. }) = pieces.next()
            && let Some(after) = text.split_whitespace().next()
            && said.title.split(' ').any(|word| word == after)
        {
            says.push_str(&format!(" {after}"));
        }
        Some(words::capitalised(says.trim()))
    }
}

/// The kind of thing what `shape` describes names, what it holds around that thing, and where in
/// it the thing is named: itself, one of a list, or, while `deeper`, a field of what it holds.
fn thing_in(cx: &FormCx, shape: &Value, deeper: bool) -> Option<(String, Value, String)> {
    let shape = schema::non_null(cx.root, shape);
    let beside_a_formula = || {
        let among = schema::alternatives(shape).iter();
        let mut named = among.filter_map(|one| schema::table_of(schema::resolve(cx.root, one)));
        named.next()
    };
    if let Some(table) = schema::table_of(shape).or_else(beside_a_formula) {
        return Some((table.to_owned(), Value::Null, String::new()));
    }
    match schema::kind(cx.root, shape) {
        SchemaKind::Array(items) => {
            let (table, row, within) = thing_in(cx, schema::resolve(cx.root, items), deeper)?;
            Some((table, Value::Array(vec![row]), format!("/0{within}")))
        }
        SchemaKind::Object if deeper => {
            let fields = schema::properties(shape).into_iter();
            let mut held = fields.filter_map(|(name, field)| {
                let (table, inner, within) = thing_in(cx, field, false)?;
                let mut around = schema::template(cx.root, shape, cx.nearby());
                around.as_object_mut()?.insert(name.clone(), inner);
                Some((table, around, format!("/{}{within}", locate::escape(name))))
            });
            held.next()
        }
        _ => None,
    }
}

/// How many things a menu lists the steps that act on them for.
const MOST_THINGS: usize = 24;

fn popup<'a>(button: &'a Response, id: Id, opens: Opens) -> egui::Popup<'a> {
    let popup = match opens {
        Opens::Press => egui::Popup::from_toggle_button_response(button),
        Opens::Asked => egui::Popup::from_response(button).open_memory(None),
    };
    popup
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(WIDTH)
}

/// The box a menu is searched in: what is typed.
fn typed_in(ui: &mut Ui, id: Id, hint: &str) -> String {
    let draft = id.with("typed");
    if ui::menu::opened_afresh(ui, id) {
        clear_draft(ui, draft);
    }
    let mut typed = draft_of(ui, draft).unwrap_or_default();
    let search = input::search(ui, &mut typed, hint, None);
    if search.changed() {
        set_draft(ui, draft, &typed);
    }
    input::default_focus(ui, &search);
    typed.trim().to_owned()
}

/// The lines of a menu that hold `typed`, under their groups where `grouped`, what is called most
/// like it first and those that make a thing last: the line pressed, by its place among `lines`.
/// The key that confirms takes the first that can be added.
fn pick(ui: &mut Ui, typed: &str, lines: &[Line], grouped: bool, told: &str) -> Option<usize> {
    let typed = &typed.to_lowercase();
    let among = |wanted: &dyn Fn(&Line) -> bool| -> Vec<usize> {
        let found = lines.iter().enumerate();
        let found = found.filter(|(_, line)| wanted(line) && line.holds(typed));
        let mut found: Vec<usize> = found.map(|(at, _)| at).collect();
        if !typed.is_empty() {
            found.sort_by_key(|at| lines[*at].farness(typed));
        }
        found
    };
    let all = [None];
    let each = Group::ALL.map(Some);
    let headed: &[Option<Group>] = if grouped { &each } else { &all };
    let mut parts: Vec<(&str, Vec<usize>)> = (headed.iter())
        .map(|group| {
            let within = |line: &Line| {
                line.makes.is_none() && group.is_none_or(|group| line.said.group == group)
            };
            (group.map_or("", Group::title), among(&within))
        })
        .collect();
    if !typed.is_empty() {
        let nearest = |at: Option<&usize>| at.map(|at| lines[*at].farness(typed));
        parts.sort_by_key(|(_, within)| nearest(within.first()));
    }
    let making = if grouped { "New" } else { "" };
    parts.push((making, among(&|line| line.makes.is_some())));
    parts.retain(|(_, within)| !within.is_empty());
    let mut shown = parts.iter().flat_map(|(_, within)| within).copied();
    let first = shown.find(|at| lines[*at].grey.is_none());
    let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
    let mut picked = None;
    let mut groups: Vec<ShownMenuGroup> = Vec::new();
    egui::ScrollArea::vertical()
        .max_height(HEIGHT)
        .show(ui, |ui| {
            for (title, within) in &parts {
                if !title.is_empty() {
                    sheet::section(ui, title);
                }
                let mut told_rows = Vec::new();
                for at in within {
                    let line = &lines[*at];
                    let lit = first == Some(*at) && !typed.is_empty();
                    let pressed =
                        menu_line(ui, &line.title, &line.about, line.grey.as_deref(), lit);
                    if pressed.clicked() {
                        picked = Some(*at);
                    }
                    told_rows.push(ShownMenuRow {
                        title: line.title.clone(),
                        about: line.about.clone(),
                        rect: pressed.rect.intersect(ui.clip_rect()),
                        grey: line.grey.clone(),
                    });
                }
                groups.push(ShownMenuGroup {
                    title: (*title).to_owned(),
                    rows: told_rows,
                });
            }
            if parts.is_empty() {
                form::hint(ui, "Nothing of that name can be added here");
            }
        });
    if shown::probed(ui.ctx()) {
        shown::menu(
            ui.ctx(),
            ShownMenu {
                list: told.to_owned(),
                groups,
            },
        );
    }
    if picked.is_none() && confirmed {
        picked = first;
    }
    if picked.is_some() {
        ui.close();
    }
    picked
}

/// A line of a menu: what it is, and under that what it does in small.
/// An entry of a menu with what it is `about` under its title, or why it is `refused`.
pub(super) fn menu_line(
    ui: &mut Ui,
    title: &str,
    about: &str,
    refused: Option<&str>,
    lit: bool,
) -> Response {
    let about = refused.unwrap_or(about);
    let mut said = egui::text::LayoutJob::default();
    said.append(title, 0.0, face::TextRole::Body.format(ink::INK));
    if !about.is_empty() {
        let small = face::TextRole::Small.format(ink::INK3);
        said.append(&format!("\n{about}"), 0.0, small);
    }
    said.wrap.max_width = ui.available_width() - 16.0;
    let line = egui::Button::selectable(lit, said)
        .wrap()
        .min_size(egui::vec2(ui.available_width(), 0.0));
    let response = ui.add_enabled(refused.is_none(), line);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, refused.is_none(), title)
    });
    if let Some(reason) = refused {
        ui::menu::tell_refused(&response, reason);
    }
    response
}

/// Whether what is for the kinds `owners`, every kind where it names none, is for `owner`.
pub(super) fn is_for(owners: &[RunnerKind], owner: &Owner) -> bool {
    owners.is_empty() || owner.kind.is_none_or(|kind| owners.contains(&kind))
}
