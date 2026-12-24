//! What the pages of a creature, a quest and a command show beside the lists of what they do: the
//! order their fields stand in, a creature's numbers and what it leaves, how it fights, picked
//! among the routines that fight, and how a command is typed.

use engine::core::content::{ContentFile, locate, name_of};
use engine::core::script::{Ask, ChoiceReveal, RoutineDef, Takes};
use engine::systems::GameSettings;
use engine::systems::actor::{BodySize, LookRow};
use engine::systems::build::FloorDef;
use engine::systems::command::input::InputKind;
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::systems::dialogue::steps::SayStep;
use engine::systems::npc::absence::AbsenceSpan;
use engine::systems::npc::{NpcDef, NpcSkill};
use engine::systems::quest::QuestDef;
use engine::systems::skill::SkillDef;
use engine::systems::stat::StatKind;
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::egui::{self, Id, Ui};
use ui::field::{Beside, FieldRoom};
use ui::glyph::{self, Mark};
use ui::{controls, face, ink, list_row, words};

use super::outline::{Act, Outline};
use super::{Parts, keyed, row};
use crate::app::Editor;
use crate::forms::{
    self, FormAction, FormChange, FormCx, LaidFields, LentValue, ListEdit, OfferedField, PageTerms,
    Standing,
};
use crate::project::{ContentEdit, Project};
use crate::views::look;
use crate::{rows, schema};

/// What the page of the thing `value` of the kind `table` knows of its fields besides what their
/// types say: the order they stand in, and what stands among what can be added.
pub(crate) fn terms_of(
    project: &Project,
    (table, key): (&str, &str),
    value: &Value,
    laid: Option<&LaidFields>,
) -> PageTerms {
    match table {
        NpcDef::TABLE => creature_terms(project, key, value, laid),
        QuestDef::TABLE => quest_terms(),
        FloorDef::TABLE => floor_terms(project, key),
        TerminalCommandDef::TABLE => PageTerms {
            first: field_names!(TerminalCommandDef, roles, inputs, requires, cooldown),
            ..PageTerms::default()
        },
        _ => PageTerms::default(),
    }
}

/// What lies under a slab is none of a floor that is the ground itself.
fn floor_terms(project: &Project, key: &str) -> PageTerms {
    let mut terms = PageTerms::default();
    if project
        .read::<FloorDef>(key)
        .is_ok_and(|floor| !floor.is_slab())
    {
        for of_a_slab in field_names!(FloorDef, ground, posts) {
            let why = "only for a floor made of a material".to_owned();
            terms.barred.insert(*of_a_slab, why);
        }
    }
    terms
}

/// How the command of the page is typed in chat: its name, then what it asks for, what may be
/// left out in square brackets.
pub(super) fn typed_as(ui: &mut Ui, cx: &FormCx) {
    let Some(key) = cx.row_key.as_deref() else {
        return;
    };
    // Read input by input: the line stands while a step of the command lacks a value.
    let laid = cx.project.laid_json(key);
    let inputs = laid.as_deref().and_then(|laid| {
        let inputs = laid.get(field_name!(TerminalCommandDef, inputs))?;
        inputs.as_array()
    });
    let inputs: Vec<String> = (inputs.into_iter().flatten())
        .map(|input| {
            let name = input.get(field_name!(CommandInputDef, name));
            let name = name.and_then(Value::as_str).unwrap_or("…");
            let optional = input.get(field_name!(CommandInputDef, optional));
            if optional.and_then(Value::as_bool) == Some(true) {
                format!("[{name}]")
            } else {
                format!("<{name}>")
            }
        })
        .collect();
    ui.horizontal_wrapped(|ui| {
        ui.label(face::secondary("Typed as"));
        let typed = format!("/{} {}", name_of(key), inputs.join(", "));
        ui.label(face::mono(typed.trim_end()));
    });
}

/// A routine a creature can fight by.
struct Fighting {
    path: String,
    name: String,
    /// How it has the creature stand to players, where it says.
    attitude: Option<String>,
    /// Its step that attacks, as its row reads.
    attacks: Option<String>,
    /// How many things of the game share it.
    shared: usize,
}

impl Fighting {
    /// What the way does, in a line: how it has the creature stand, and whom it attacks.
    fn words(&self) -> String {
        let attacks = self.attacks.as_deref().unwrap_or("never attacks");
        match &self.attitude {
            Some(attitude) => format!("{}: {attacks}", words::capitalised(attitude)),
            None => words::capitalised(attacks),
        }
    }
}

/// What the routines of the game do that matters to how a creature fights.
struct FightRoutines {
    fighting: Vec<Fighting>,
    /// The routines that have a creature use its skills.
    use_skills: Vec<String>,
}

/// The routines of the game that fight and those that use skills, `steps` being the shape of
/// the rows of a list of steps.
fn fight_routines(cx: &FormCx, steps: Option<&Value>) -> FightRoutines {
    let shape = cx.shapes.shape_of(RoutineDef::TABLE);
    let parts = Parts::of(shape, schema::resolve(shape, shape));
    let mut found = FightRoutines {
        fighting: Vec::new(),
        use_skills: Vec::new(),
    };
    let Some((headings, _)) = parts.headings else {
        return found;
    };
    for path in cx.project.names_of(RoutineDef::TABLE) {
        let Some(laid) = cx.project.laid_json(&path) else {
            continue;
        };
        let headings = laid.get(headings).and_then(Value::as_array);
        let mut fights = Vec::new();
        let mut all = Vec::new();
        let mut is_way = false;
        for heading in headings.into_iter().flatten() {
            let Some((word, body)) = keyed(heading) else {
                continue;
            };
            if row::FIGHTS_FROM.contains(&word.as_str()) {
                let mut held = Vec::new();
                steps_in(body, &mut held);
                // What only answers an attack, and says nothing of how the creature stands, goes
                // beside whichever way it fights.
                let begins = word != row::ANSWERS_ATTACKS;
                is_way |= held
                    .iter()
                    .any(|(step, _)| *step == row::ATTITUDE.0 || (begins && *step == row::ATTACKS));
                fights.append(&mut held);
            }
            steps_in(body, &mut all);
        }
        if all.iter().any(|(word, _)| *word == row::USES_SKILLS) {
            found.use_skills.push(path.clone());
        }
        if !is_way {
            continue;
        }
        let (stands, attitude) = row::ATTITUDE;
        let attitude = fights
            .iter()
            .find(|(word, _)| *word == stands)
            .and_then(|(_, body)| body.get(attitude)?.as_str())
            .map(str::to_owned);
        let attacks = fights.iter().find_map(|(word, body)| {
            let said = row::step_said(word).filter(|_| *word == row::ATTACKS)?;
            let shape = super::shape_of(cx.root, steps?, word)?;
            Some(row::lay(cx, said, shape, body, row::Known::BOTH).words())
        });
        found.fighting.push(Fighting {
            name: forms::name_in(cx.project, RoutineDef::TABLE, &path),
            attitude,
            attacks,
            shared: cx.usages.of_content(&path).len(),
            path,
        });
    }
    found
}

/// Every row of one key under `value`, by its word: the steps among them, and what they hold.
pub(super) fn steps_in<'v>(value: &'v Value, into: &mut Vec<(&'v str, &'v Value)>) {
    match value {
        Value::Array(each) => each.iter().for_each(|one| steps_in(one, into)),
        Value::Object(fields) => {
            if let Some((word, body)) = keyed(value) {
                into.push((word.as_str(), body));
            }
            fields.values().for_each(|held| steps_in(held, into));
        }
        _ => {}
    }
}

/// The routines the thing `value` shares, by their files, `routines` being the list that holds
/// them and `names` the field of a row that names one.
fn shared_by(value: &Value, routines: &str, names: &str) -> Vec<String> {
    let rows = value.get(routines).and_then(Value::as_array);
    let named = rows
        .into_iter()
        .flatten()
        .filter_map(|used| used.get(names)?.as_str());
    named.map(str::to_owned).collect()
}

/// A row of the routines a thing shares that names the routine at `path`.
fn sharing(names: &str, path: &str) -> Value {
    let mut used = Map::new();
    used.insert(names.to_owned(), Value::String(path.to_owned()));
    Value::Object(used)
}

/// Whether something has the creature `value` use the skills it has: a step of its own, or a
/// routine among the `attached` ones.
fn uses_skills(value: &Value, attached: &[String], known: &FightRoutines) -> bool {
    let mut own = Vec::new();
    steps_in(value, &mut own);
    own.iter().any(|(word, _)| *word == row::USES_SKILLS)
        || attached.iter().any(|path| known.use_skills.contains(path))
}

fn has_skills(value: &Value) -> bool {
    let skills = value.pointer(engine::field!(NpcDef, skills));
    skills
        .and_then(Value::as_array)
        .is_some_and(|skills| !skills.is_empty())
}

/// How the creature of the page fights: the routine it does so by, picked among those that
/// fight, each with what it does in a line and how many share it, and with what it asks for on
/// the same line. Picking one takes the place of the one before with what that one was filled in
/// with, where it asks for the same, and a creature with skills is given the routine that uses
/// them when it has none. Tells which row of the list of routines stands on this line.
pub(super) fn fights(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (routines, routines_shape): (&str, &Value),
    steps: Option<&Value>,
    value: &mut Value,
) -> (FormChange, Option<usize>) {
    let mut changed = FormChange::default();
    let Some((names, with)) = super::outline::routine_fields(cx.root, routines_shape) else {
        return (changed, None);
    };
    let known = fight_routines(cx, steps);
    let attached = shared_by(value, routines, names);
    let way_at = |path: &String| {
        known
            .fighting
            .iter()
            .find(|fighting| fighting.path == *path)
    };
    let at_row = attached.iter().position(|path| way_at(path).is_some());
    let now = at_row.and_then(|row| way_at(&attached[row]));
    let said = now.map_or(DOESNT_FIGHT.0, |fighting| fighting.name.as_str());
    let list = format!("/{}", locate::escape(routines));
    let mut picked: Option<Way> = None;
    let top = ui.cursor().min;
    beside_label(ui, cx.room, HOW_IT_FIGHTS, |ui| {
        let button = controls::dropdown(ui, face::body(said));
        egui::Popup::from_toggle_button_response(&button)
            .id(Id::new(("how it fights", outline.key)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .width(WAYS_WIDTH)
            .show(|ui| {
                let (title, about) = NEW_WAY;
                if super::menu::menu_line(ui, title, about, None, false).clicked() {
                    picked = Some(Way::New);
                }
                for fighting in &known.fighting {
                    let on = now.is_some_and(|now| now.path == fighting.path);
                    let line =
                        super::menu::menu_line(ui, &fighting.name, &fighting.words(), None, on);
                    ui.painter().text(
                        line.rect.right_center() - egui::vec2(8.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        fighting.shared,
                        face::TextRole::Small.font_id(),
                        ink::INK3,
                    );
                    if line.clicked() {
                        picked = Some(Way::Shared(fighting.path.clone()));
                    }
                }
                let (title, about) = DOESNT_FIGHT;
                if super::menu::menu_line(ui, title, about, None, now.is_none()).clicked() {
                    picked = Some(Way::None);
                }
            });
        let (Some(now), Some(row)) = (now, at_row) else {
            return;
        };
        let opens = glyph::button(ui, Mark::Arrow, 14.0, ink::INK2, "Open the way it fights");
        if opens.clicked() {
            cx.actions.push(FormAction::OpenRow {
                table: RoutineDef::TABLE.to_owned(),
                key: now.path.clone(),
            });
        }
        let used = value.get_mut(routines).and_then(|list| list.get_mut(row));
        if let (Some(used), Some(with)) = (used, with) {
            let at = format!("{}{list}/{row}", outline.path);
            changed |= super::outline::asked(ui, cx, (used, &at), &now.path, with);
        }
    });
    ui.horizontal_wrapped(|ui| {
        forms::label_column(ui, cx.room);
        let worked_out = now.map_or(DOESNT_FIGHT.1.to_owned(), Fighting::words);
        ui.label(face::small_faint(worked_out));
    });
    let told = format!("{}{list}", outline.path);
    let stands = Standing::Set { off: false };
    let told = (HOW_IT_FIGHTS, &stands, told.as_str());
    forms::tell_field(ui, cx, told, Some(said.to_owned()), top, Beside::default());
    let uses = known
        .use_skills
        .first()
        .filter(|_| has_skills(value) && !uses_skills(value, &attached, &known));
    let way = match picked {
        None => return (changed, at_row),
        Some(Way::Shared(path)) if now.is_some_and(|now| now.path == path) => {
            return (changed, at_row);
        }
        Some(Way::None) if now.is_none() => return (changed, at_row),
        Some(way) => way,
    };
    let out: Vec<usize> = (0..attached.len())
        .filter(|at| way_at(&attached[*at]).is_some())
        .collect();
    if let Way::New = way {
        cx.actions.push(FormAction::NewWayToFight {
            list: format!("{}{list}", outline.path),
            out,
            uses: uses.cloned(),
        });
        return (changed, at_row);
    }
    let left = attached.len() - out.len();
    let stood = out.first().copied().unwrap_or(left);
    for at in out.into_iter().rev() {
        outline.acts.push(Act::Remove {
            list: list.clone(),
            at,
        });
    }
    match way {
        Way::None | Way::New => return (changed, at_row),
        Way::Shared(path) => {
            let before = at_row.and_then(|row| value.get(routines)?.get(row));
            let mut row = before.cloned().unwrap_or_else(|| sharing(names, &path));
            super::outline::share_instead(cx, &mut row, (names.as_str(), with), &path);
            outline.acts.push(Act::Insert {
                list: list.clone(),
                at: stood,
                row,
            });
        }
    }
    if let Some(uses) = uses {
        outline.acts.push(Act::Insert {
            list,
            at: left + 1,
            row: sharing(names, uses),
        });
    }
    (changed, at_row)
}

/// A line of the page under `label`, whose values go on under the first of them where they don't
/// fit beside each other.
fn beside_label(ui: &mut Ui, room: FieldRoom, label: &str, values: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        forms::label_column(ui, room).label(face::secondary(label));
        ui.horizontal_wrapped(values);
    });
}

/// What is picked in the list of the ways a creature fights.
enum Way {
    New,
    Shared(String),
    None,
}

const HOW_IT_FIGHTS: &str = "How it fights";
const NEW_WAY: (&str, &str) = ("New way to fight…", "Its page opens in the next tab.");
const DOESNT_FIGHT: (&str, &str) = ("Doesn't fight", "Starts no fight.");
const WAYS_WIDTH: f32 = 320.0;

/// Under the skills of the creature `value`, at `at` of its page, while nothing has it use
/// them: what says so and adds the routine that does. `shape` is what a creature holds.
pub(super) fn skills_unused(
    ui: &mut Ui,
    cx: &FormCx,
    shape: &Value,
    value: &mut Value,
    at: &str,
) -> FormChange {
    let of_creature = cx.row_table.as_deref() == Some(NpcDef::TABLE);
    if !of_creature || at != engine::field!(NpcDef, skills) || !has_skills(value) {
        return FormChange::default();
    }
    let Some((routines, field)) = Parts::of(cx.root, shape).routines else {
        return FormChange::default();
    };
    let Some((names, _)) = super::outline::routine_fields(cx.root, field) else {
        return FormChange::default();
    };
    let known = fight_routines(cx, None);
    let attached = shared_by(value, routines, names);
    let Some(uses) = known.use_skills.first() else {
        return FormChange::default();
    };
    if uses_skills(value, &attached, &known) {
        return FormChange::default();
    }
    let adds = ui
        .horizontal_wrapped(|ui| {
            ui.label(face::small("Nothing uses these skills").color(ink::RUBRIC));
            list_row::adder(ui, true, "Add").clicked()
        })
        .inner;
    let Some(held) = value.as_object_mut().filter(|_| adds) else {
        return FormChange::default();
    };
    let list = held
        .entry(routines.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(rows) = list.as_array_mut() else {
        return FormChange::default();
    };
    rows.push(sharing(names, uses));
    FormChange::at(&format!("/{}/{}", locate::escape(routines), rows.len() - 1))
}

/// Under the times the creature `value` is away, at `at` of its page: *Only at…* picks the times
/// of the game's day it is there instead and writes the others as away, each one it adds with
/// the notice the times written already share.
pub(super) fn only_at(ui: &mut Ui, cx: &FormCx, value: &mut Value, at: &str) -> FormChange {
    let of_creature = cx.row_table.as_deref() == Some(NpcDef::TABLE);
    if !of_creature || at != engine::field!(NpcDef, away) {
        return FormChange::default();
    }
    let settings = cx
        .content
        .as_ref()
        .map(|content| content.built::<GameSettings>());
    let cycle = settings.and_then(|settings| settings.daylight.as_ref());
    let times = cycle.map_or(&[][..], |cycle| cycle.times.as_slice());
    if times.is_empty() {
        return FormChange::default();
    }
    let time = engine::field!(AbsenceSpan, time).trim_start_matches('/');
    let notice = engine::field!(AbsenceSpan, notice).trim_start_matches('/');
    let Some(Value::Array(away)) = value.pointer_mut(at) else {
        return FormChange::default();
    };
    let away_at = |away: &[Value], name: &str| {
        let written = |span: &Value| span.get(time).and_then(Value::as_str) == Some(name);
        away.iter().position(written)
    };
    let mut turned = None;
    controls::combo(("only at", cx.row_key.as_deref()))
        .selected_text("Only at…")
        .stays_open()
        .show_ui(ui, |ui| {
            for of_day in times {
                let mut there = away_at(away, &of_day.name.0).is_none();
                if controls::check(ui, &mut there, &of_day.name.0).changed() {
                    turned = Some(&of_day.name.0);
                }
            }
        });
    let Some(name) = turned else {
        return FormChange::default();
    };
    match away_at(away, name) {
        Some(index) => {
            away.remove(index);
        }
        None => {
            let mut span = Map::new();
            span.insert(time.to_owned(), Value::String(name.clone()));
            let shared = away.first().and_then(|first| first.get(notice));
            let all_share = away.iter().all(|span| span.get(notice) == shared);
            if let Some(shared) = shared.filter(|_| all_share) {
                span.insert(notice.to_owned(), shared.clone());
            }
            away.push(Value::Object(span));
        }
    }
    FormChange::at(at)
}

/// In the open row at `path` of a creature's skills, the tick that says whether the skill is its
/// basic attack: the first of its skills that is marked as one. Ticking moves the row above the
/// other marked ones, and a skill that isn't marked says so, with the way to it.
pub(super) fn basic_attack(ui: &mut Ui, cx: &mut FormCx, path: &str) -> Option<ListEdit> {
    let skills = engine::field!(NpcDef, skills);
    let index: usize = path.strip_prefix(skills)?.strip_prefix('/')?.parse().ok()?;
    let key = cx.row_key.as_deref()?;
    if cx.row_table.as_deref() != Some(NpcDef::TABLE) {
        return None;
    }
    let laid = cx.project.laid_json(key)?;
    let rows = laid.pointer(skills)?.as_array()?;
    let marked = |row: &Value| {
        let skill = skill_of(row).and_then(|skill| cx.project.read::<SkillDef>(skill).ok());
        skill.is_some_and(|skill| skill.basic_attack)
    };
    let others: Vec<usize> = (0..rows.len())
        .filter(|other| *other != index && marked(&rows[*other]))
        .collect();
    let skill = skill_of(rows.get(index)?)?.to_owned();
    let can_be = marked(&rows[index]);
    let before = others.first().is_none_or(|first| index < *first);
    let mut on = can_be && before;
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        let mut label = forms::label_column(ui, cx.room);
        label.label(face::secondary("Basic attack"));
        // The only skill that can be it stays it: something has to be attacked with.
        let stays = on && others.is_empty();
        let ticked = ui
            .add_enabled_ui(can_be && !stays, |ui| {
                controls::tick(ui, "Basic attack", &mut on)
            })
            .inner;
        if ticked.changed() {
            let to = match (
                on,
                others.first(),
                others.iter().find(|other| **other > index),
            ) {
                (true, Some(first), _) => Some(*first),
                (false, _, Some(next)) => Some(*next),
                _ => None,
            };
            asked = to.map(|to| ListEdit::Move(index, to));
        }
        if can_be {
            return;
        }
        let name = forms::name_in(cx.project, SkillDef::TABLE, &skill);
        ui.label(face::small_faint(format!(
            "{name} isn't marked as a basic attack"
        )));
        if glyph::button(ui, Mark::Arrow, 14.0, ink::INK2, "Open the skill").clicked() {
            cx.actions.push(FormAction::OpenRow {
                table: SkillDef::TABLE.to_owned(),
                key: skill.clone(),
            });
        }
    });
    asked
}

/// The skill a row of a creature's skills names, by its file.
fn skill_of(row: &Value) -> Option<&str> {
    row.pointer(engine::field!(NpcSkill, skill))?.as_str()
}

/// Makes a routine a creature fights by, one that has it hostile from the moment it appears,
/// and has the creature at `key` share it, in its list of routines at `list`, in place of those
/// at `out`, with the routine `uses` at the end. Its page opens in the next tab.
pub(crate) fn new_way_to_fight(
    editor: &mut Editor,
    key: &str,
    (list, out): (&str, &[usize]),
    uses: Option<&str>,
) -> Result<(), String> {
    let fights = fresh_way(editor.shapes.shape_of(RoutineDef::TABLE))
        .ok_or("A routine holds no steps a creature fights by")?;
    let reader = editor.reader().ok_or("no folder is open")?;
    let fights: RoutineDef = reader
        .from_json(&fights)
        .map_err(|error| error.to_string())?;
    let creature = editor.shapes.shape_of(NpcDef::TABLE).clone();
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let laid = (project.laid_json(key)).ok_or("the creature doesn't read")?;
    let mut fields = (*laid).clone();
    let field = list.trim_start_matches('/');
    let (names, _) = (Parts::of(&creature, schema::resolve(&creature, &creature)).routines)
        .and_then(|(_, field)| super::outline::routine_fields(&creature, field))
        .ok_or("a creature shares no routines")?;
    let mut edit = ContentEdit::new("New way to fight");
    let routine = rows::make_thing(&mut edit, project, RoutineDef::TABLE, "Way to fight")?;
    edit.write_content(project, &routine, &fights)?;
    let mut shared: Vec<Value> = (fields.get(field).and_then(Value::as_array))
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(at, _)| !out.contains(at))
        .map(|(_, row)| row.clone())
        .collect();
    let stood = out.first().copied().unwrap_or(shared.len());
    shared.insert(stood, sharing(names, &routine));
    shared.extend(uses.map(|uses| sharing(names, uses)));
    forms::put_at(&mut fields, list, Some(Value::Array(shared)));
    edit.write_laid(project, key, &fields);
    editor.try_apply(edit)?;
    rows::show_made(editor, RoutineDef::TABLE, &routine);
    Ok(())
}

/// What a routine holds that makes it a way to fight and no more, `shape` being what a routine
/// is: the first heading a creature fights from, with the step that says how it stands.
fn fresh_way(shape: &Value) -> Option<Value> {
    let (headings, _) = Parts::of(shape, schema::resolve(shape, shape)).headings?;
    let mut heading = super::menu::fresh_heading(row::FIGHTS_FROM[0])?;
    let stands = super::menu::fresh_step(row::ATTITUDE.0)?;
    let (_, body) = heading.as_object_mut()?.iter_mut().next()?;
    let steps = body
        .as_object_mut()?
        .values_mut()
        .find_map(Value::as_array_mut)?;
    steps.push(stands);
    let mut routine = Map::new();
    routine.insert(headings.to_owned(), Value::Array(vec![heading]));
    Some(Value::Object(routine))
}

/// The kind whose things are listed under the words the value at `path` holds, and where each of
/// them holds its own, where it is such a value.
pub(crate) fn heading_at(cx: &FormCx, path: &str) -> Option<(&'static str, &'static str)> {
    let category = field!(QuestDef, category);
    let of_quest = cx.row_table.as_deref() == Some(QuestDef::TABLE);
    (of_quest && forms::plain_pointer(path) == category).then_some((QuestDef::TABLE, category))
}

/// What the input whose value when left out stands at `path` takes, where one of a routine's or a
/// command's does.
pub(crate) fn taken_at(cx: &FormCx, path: &str) -> Option<Takes> {
    let (inputs, takes, left_out) = match cx.row_table.as_deref()? {
        RoutineDef::TABLE => (
            field!(RoutineDef, asks),
            field!(Ask, takes),
            field!(Ask, default),
        ),
        TerminalCommandDef::TABLE => (
            field!(TerminalCommandDef, inputs),
            field!(CommandInputDef, takes),
            field!(CommandInputDef, default),
        ),
        _ => return None,
    };
    let pointer = forms::plain_pointer(path);
    let input = pointer.strip_suffix(left_out)?;
    let (list, _) = input.rsplit_once('/')?;
    if list != inputs {
        return None;
    }
    let laid = cx.project.laid_json(cx.row_key.as_deref()?)?;
    match laid.pointer(&format!("{input}{takes}")) {
        Some(stated) => cx.project.reader().from_json(stated).ok(),
        None => Some(Takes::NUMBER),
    }
}

/// Whether `word` can stand at `path`: an input of a command takes only what a command line can
/// type.
pub(crate) fn can_stand(cx: &FormCx, path: &str, word: &str) -> bool {
    let pointer = forms::plain_pointer(path);
    let typed = cx.row_table.as_deref() == Some(TerminalCommandDef::TABLE)
        && pointer.starts_with(field!(TerminalCommandDef, inputs))
        && pointer.ends_with(field!(CommandInputDef, takes));
    !typed || Takes::named(word).is_some_and(|takes| InputKind::of(takes).is_some())
}

/// Why `word` can't be picked at `path` as the thing stands: a quest's card shows only what the
/// quest has, and only a creature makes the gesture of a line.
pub(crate) fn barred(cx: &FormCx, path: &str, word: &str) -> Option<String> {
    let pointer = forms::plain_pointer(path);
    let key = cx.row_key.as_deref()?;
    if cx.row_table.as_deref() == Some(QuestDef::TABLE) && pointer == field!(QuestDef, reveal) {
        let quest = cx.project.read_so_far::<QuestDef>(key)?;
        let mut kinds = ChoiceReveal::VARIANTS.iter().copied();
        let lacks = quest
            .revealable()
            .lacks(kinds.find(|kind| kind.name() == word)?)?;
        return Some(format!("Give the quest {lacks} first"));
    }
    let line = pointer
        .strip_suffix(field!(SayStep, by))
        .filter(|line| line.ends_with(&format!("/{}", row::SAYS)))?;
    let laid = cx.project.laid_json(key)?;
    let gesture = laid.pointer(&format!("{line}{}", field!(SayStep, gesture)));
    let makes_one = gesture.is_some_and(|gesture| !gesture.is_null());
    makes_one.then(|| "the line has a gesture, which only a creature makes".to_owned())
}

/// A quest's fields in the order its page shows them, the words it hands in with tucked away
/// while only the default says them. Players on it keep their counts by a goal's place.
fn quest_terms() -> PageTerms {
    let mut terms = PageTerms {
        first: field_names!(
            QuestDef, art, blurb, goals, reward, category, gives, also_takes, pick_one, hand_over,
            time_limit, reveal, when, requires, daily, drops, finish
        ),
        adds: field_names!(
            QuestDef, gives, also_takes, hand_over, pick_one, when, requires, daily, time_limit,
            drops, reveal, finish
        ),
        tucked: field_names!(QuestDef, hand_over),
        ..PageTerms::default()
    };
    terms.hidden.insert(field_name!(QuestDef, name));
    let by_place = "players on this quest keep their counts by place";
    terms
        .reordered
        .insert(field_name!(QuestDef, goals), by_place);
    terms
}

/// A creature's fields in the order its page shows them. Its size is its look's until it states
/// one; of its numbers the most health it has stands alone, the others under *Strength* once it
/// states one or they are asked for; its experience stands with what it leaves; and what only
/// the default says of it is tucked away.
fn creature_terms(
    project: &Project,
    key: &str,
    creature: &Value,
    laid: Option<&LaidFields>,
) -> PageTerms {
    let (stats, drops) = (field_name!(NpcDef, stats), field_name!(NpcDef, drops));
    let mut terms = PageTerms {
        first: field_names!(
            NpcDef,
            look,
            size,
            stats,
            skills,
            while_active,
            held,
            drops,
            voice,
            away,
            leash,
            nameplate,
            climbs
        ),
        drawn: vec![(stats, strength)],
        heads: vec![(drops, experience)],
        tucked: field_names!(NpcDef, voice, leash, nameplate),
        ..PageTerms::default()
    };
    terms
        .hidden
        .extend(field_names!(NpcDef, name, xp).iter().copied());
    if let Some(lent) = size_of_look(project, key) {
        terms.lent.insert(field_name!(NpcDef, size), lent);
    }
    let nothing_yet = Value::Array(Vec::new());
    terms
        .begins
        .insert(field!(NpcDef, drops).to_owned(), nothing_yet);
    let gives = creature.pointer(field!(NpcDef, xp)).and_then(Value::as_u64);
    if gives.is_some_and(|experience| experience > 0) {
        terms.stand.push(drops);
    }
    if !states_strength(laid, creature.get(stats)) {
        terms.offered.push(OfferedField {
            name: stats,
            fresh: Value::Null,
            with: Vec::new(),
        });
    }
    terms
}

/// The size the creature at `key` stands at while it states none: its look's, the shared one's
/// where that says it, or its body's own.
fn size_of_look(project: &Project, key: &str) -> Option<LentValue> {
    let look = look::stated(project, key)?;
    let own = look.size.map(|size| (size, "its look".to_owned()));
    let of_shared = || {
        let shared = project.read_id::<LookRow>(look.based_on?)?;
        Some((shared.look.size?, shared.name.clone()))
    };
    let of_body = (BodySize::OWN, "its body".to_owned());
    let (size, from) = own.or_else(of_shared).unwrap_or(of_body);
    let value = project.reader().to_json(&size).ok()?;
    Some(LentValue { value, from })
}

/// Whether the creature whose numbers are `stats`, or what it is based on, states one of them
/// besides the most health it has.
fn states_strength(laid: Option<&LaidFields>, stats: Option<&Value>) -> bool {
    let stated = stats.and_then(Value::as_object).into_iter().flatten();
    let mut others = stated.filter(|(stat, _)| *stat != StatKind::MaxHealth.key());
    others.any(|(stat, _)| {
        let at = format!("{}/{}", field!(NpcDef, stats), locate::escape(stat));
        laid.is_some_and(|laid| laid.is_own(&at) || laid.is_of_base(&at))
    })
}

/// A creature's numbers: *Health*, the most it has, and under *Strength* the others and what it
/// starts with, where they stand.
fn strength(ui: &mut Ui, cx: &mut FormCx, creature: &mut Map<String, Value>) -> FormChange {
    let (name, at) = (field_name!(NpcDef, stats), field!(NpcDef, stats));
    let field = schema::property(cx.root, name);
    let shape = schema::non_null(cx.root, field);
    let most = StatKind::MaxHealth.key();
    let starts_with = [StatKind::Health.key(), StatKind::Mana.key()];
    let stats = schema::properties(shape).into_iter();
    let stats: Vec<&str> = stats.map(|(stat, _)| stat.as_str()).collect();
    let all_but = |shown: &[&str]| -> Vec<&str> {
        let others = stats.iter().copied();
        others.filter(|stat| !shown.contains(stat)).collect()
    };
    let mut alone = shape.clone();
    let titled = alone.pointer_mut(&format!("/properties/{most}"));
    if let Some(titled) = titled.and_then(Value::as_object_mut) {
        titled.insert("title".to_owned(), "Health".into());
    }
    let mut held = creature.get(name).cloned().unwrap_or(Value::Null);
    let stands = cx.is_brought(at) || states_strength(cx.laid.as_deref(), Some(&held));
    let mut changed = forms::object_without(ui, cx, &alone, &mut held, at, &all_but(&[most]));
    if stands {
        forms::headed(ui, cx, &schema::label(name, field));
        if let Some(about) = forms::about(cx.root, field) {
            ui.label(face::small_faint(about));
        }
        let apart = [most, starts_with[0], starts_with[1]];
        changed |= forms::object_without(ui, cx, shape, &mut held, at, &apart);
        ui.label(face::secondary("Starts with"));
        changed |= forms::object_without(ui, cx, shape, &mut held, at, &all_but(&starts_with));
    }
    if changed.is_some() {
        creature.insert(name.to_owned(), held);
    }
    changed
}

/// The experience a creature gives, at the head of what it leaves.
fn experience(ui: &mut Ui, cx: &mut FormCx, creature: &mut Map<String, Value>) -> FormChange {
    let (name, at) = (field_name!(NpcDef, xp), field!(NpcDef, xp));
    let shape = schema::property(cx.root, name);
    let title = schema::label(name, shape);
    let stands = forms::stands_at(cx, shape, creature.get(name), at);
    let usual = || schema::usual(shape).cloned().unwrap_or(Value::Null);
    let mut held = creature.get(name).cloned().unwrap_or_else(usual);
    let said = held.as_f64().map(words::figure);
    let shown = ui.horizontal(|ui| {
        forms::label_column(ui, cx.room).label(face::secondary(title.as_str()));
        forms::number_box(ui, cx, shape, &mut held, at)
    });
    forms::tell_shown(ui, cx, (&title, &stands, at), said, shown.response.rect);
    if shown.inner.is_some() {
        creature.insert(name.to_owned(), held);
    }
    shown.inner
}
