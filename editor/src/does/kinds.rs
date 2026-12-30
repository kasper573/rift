//! What the pages of a creature, a quest and a command show beside the script of what they do: the
//! order their fields stand in, a creature's numbers and what it leaves, how it fights, picked
//! among the routines that fight, and how a command is typed.

use engine::core::content::{ContentFile, FolderReader, name_of};
use engine::core::script::{Ask, ChoiceReveal, RoutineDef, Takes, WrittenNode, written_nodes};
use engine::core::work::OffFrame;
use engine::systems::GameSettings;
use engine::systems::actor::{BodySize, LookRow};
use engine::systems::build::FloorDef;
use engine::systems::command::input::InputKind;
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::systems::dialogue::steps::DialogueStep;
use engine::systems::item::ITEM_RUNNER;
use engine::systems::item::steps::Goods;
use engine::systems::npc::absence::AbsenceSpan;
use engine::systems::npc::{NPC_RUNNER, NpcDef};
use engine::systems::quest::QuestDef;
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::egui::{self, Id, Ui};
use ui::field::{Beside, FieldRoom};
use ui::glyph::{self, Mark};
use ui::{controls, face, ink, list_row, words};

use super::wiring::{self, Wiring};
use super::{routines, row, shape_of};
use crate::app::Editor;
use crate::forms::{self, FormAction, FormChange, FormCx, LentValue, PageTerms, Standing};
use crate::overview::GameState;
use crate::project::{ContentEdit, Project};
use crate::views::look;
use crate::{rows, schema};

/// What the page of the thing `value` of the kind `table` knows of its fields besides what their
/// types say: the order they stand in, and what stands among what can be added.
pub(crate) fn terms_of(project: &Project, (table, key): (&str, &str)) -> PageTerms {
    match table {
        NpcDef::TABLE => creature_terms(project, key),
        QuestDef::TABLE => quest_terms(),
        FloorDef::TABLE => floor_terms(project, key),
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
            terms.barred.insert(*of_a_slab);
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
    let inputs = cx.holds(field!(TerminalCommandDef, inputs), Value::clone);
    let inputs = inputs.as_ref().and_then(Value::as_array);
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
    /// How it has the creature stand to players, where it says.
    attitude: Option<String>,
}

impl Fighting {
    fn name(&self, cx: &FormCx) -> String {
        forms::name_in(cx.project, RoutineDef::TABLE, &self.path)
    }

    /// What the way does, in a line: how it has the creature stand, and whom it attacks.
    fn words(&self, cx: &FormCx) -> String {
        let attacks = self.attacks(cx);
        let attacks = attacks.as_deref().unwrap_or("never attacks");
        match &self.attitude {
            Some(attitude) => format!("{}: {attacks}", words::capitalised(attitude)),
            None => words::capitalised(attacks),
        }
    }

    /// Its step that attacks, as its row reads.
    fn attacks(&self, cx: &FormCx) -> Option<String> {
        let laid = cx.project.laid_json(&self.path)?;
        let (_, fights) = fights_of(laid.pointer(field!(RoutineDef, script))?);
        let step = fights.iter().find(|step| step.word == row::ATTACKS)?;
        let root = cx.shapes.shape_of(RoutineDef::TABLE);
        let kinds = super::script::kinds_of(root, schema::resolve(root, root));
        let shape = shape_of(root, kinds, step.word).unwrap_or(&Value::Null);
        let said = (shape, step.body);
        Some(row::lay(cx.project, root, step.word, said, Some(NPC_RUNNER)).words())
    }
}

/// What the routines of the game do that matters to how a creature fights: those that fight, and
/// those that use skills.
#[derive(Default)]
pub(crate) struct FightRoutines {
    fighting: Vec<Fighting>,
    /// The routines that have a creature use its skills.
    use_skills: Vec<String>,
}

impl FightRoutines {
    pub fn of(game: &GameState, _: &OffFrame) -> FightRoutines {
        let mut found = FightRoutines::default();
        for path in game.reader.scope().paths_named(RoutineDef::TABLE) {
            let Some(laid) = game.reader.laid_json(path) else {
                continue;
            };
            let Some(written) = laid.pointer(field!(RoutineDef, script)) else {
                continue;
            };
            if written_nodes(written).any(|(_, node)| node.word == row::USES_SKILLS) {
                found.use_skills.push(path.clone());
            }
            let (true, fights) = fights_of(written) else {
                continue;
            };
            let (stands, attitude) = row::ATTITUDE;
            let attitude = (fights.iter().find(|step| step.word == stands))
                .and_then(|step| step.body.get(attitude)?.as_str());
            found.fighting.push(Fighting {
                path: path.clone(),
                attitude: attitude.map(str::to_owned),
            });
        }
        found
    }
}

/// Whether the script `written` is a way to fight, and the steps it fights by.
fn fights_of(written: &Value) -> (bool, Vec<WrittenNode<'_>>) {
    let begins = written_nodes(written);
    let begins = begins.filter(|(_, node)| row::FIGHTS_FROM.contains(&node.word));
    let mut fights: Vec<WrittenNode> = Vec::new();
    let mut is_way = false;
    for (trigger, node) in begins {
        let steps = wiring::written_after(written, trigger).into_iter();
        let steps: Vec<WrittenNode> = steps.map(|(_, step)| step).collect();
        // What only answers an attack, and says nothing of how the creature stands, goes beside
        // whichever way it fights.
        let begins = node.word != row::ANSWERS_ATTACKS;
        is_way |= steps
            .iter()
            .any(|step| step.word == row::ATTITUDE.0 || begins && step.word == row::ATTACKS);
        fights.extend(steps);
    }
    (is_way, fights)
}

/// Whether something has the creature `value` use the skills it has: a step of its own, or a
/// routine among the `attached` ones.
fn uses_skills(value: &Value, attached: &[String], known: &FightRoutines) -> bool {
    let script = value.pointer(field!(NpcDef, script));
    let mut own = script.into_iter().flat_map(written_nodes);
    own.any(|(_, node)| node.word == row::USES_SKILLS)
        || attached.iter().any(|path| known.use_skills.contains(path))
}

fn has_skills(value: &Value) -> bool {
    let skills = value.pointer(field!(NpcDef, skills));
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
    shape: &Value,
    value: &mut Value,
) -> (FormChange, Option<usize>) {
    let mut changed = FormChange::default();
    let filled = routines::filled_of(cx.root, shape);
    let overview = cx.project.overview();
    let known = &overview.fights;
    let attached = routines::shared_by(value);
    let mut rows = routines::shared(value);
    let way_at = |path: &String| {
        known
            .fighting
            .iter()
            .find(|fighting| fighting.path == *path)
    };
    let at_row = attached.iter().position(|path| way_at(path).is_some());
    let now = at_row.and_then(|row| way_at(&attached[row]));
    let said = now.map_or_else(|| DOESNT_FIGHT.0.to_owned(), |fighting| fighting.name(cx));
    let list = field!(NpcDef, routines);
    let mut picked: Option<Way> = None;
    let top = ui.cursor().min;
    beside_label(ui, cx.room, HOW_IT_FIGHTS, |ui| {
        let button = controls::dropdown(ui, face::body(&said));
        egui::Popup::from_toggle_button_response(&button)
            .id(Id::new(("how it fights", cx.row_key.as_deref())))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .width(WAYS_WIDTH)
            .show(|ui| {
                let (title, about) = NEW_WAY;
                if ui::menu::line(ui, title, about, false).clicked() {
                    picked = Some(Way::New);
                }
                for fighting in &known.fighting {
                    let on = now.is_some_and(|now| now.path == fighting.path);
                    let line = ui::menu::line(ui, &fighting.name(cx), &fighting.words(cx), on);
                    ui.painter().text(
                        line.rect.right_center() - egui::vec2(8.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        cx.usages.of_content(&fighting.path).len(),
                        face::TextRole::Small.font_id(),
                        ink::INK3,
                    );
                    if line.clicked() {
                        picked = Some(Way::Shared(fighting.path.clone()));
                    }
                }
                let (title, about) = DOESNT_FIGHT;
                if ui::menu::line(ui, title, about, now.is_none()).clicked() {
                    picked = Some(Way::None);
                }
            });
        let (Some(now), Some(row)) = (now, at_row) else {
            return;
        };
        let open = format!("Open {said}");
        let arrow = glyph::button(ui, Mark::Arrow, 14.0, ink::INK2, &open);
        cx.leads(&arrow, || FormAction::OpenRow {
            table: RoutineDef::TABLE.to_owned(),
            key: now.path.clone(),
        });
        let at = format!("{list}/{row}");
        changed |= routines::asked(ui, cx, (&mut rows[row], &at), &now.path, filled);
    });
    ui.horizontal_wrapped(|ui| {
        forms::label_column(ui, cx.room);
        let worked_out = now.map_or_else(|| DOESNT_FIGHT.1.to_owned(), |now| now.words(cx));
        ui.label(face::small_faint(worked_out));
    });
    let stands = Standing::Set { off: false };
    let told = (HOW_IT_FIGHTS, &stands, list);
    forms::tell_field(ui, cx, told, Some(said), top, Beside::default());
    let uses = known
        .use_skills
        .first()
        .filter(|_| has_skills(value) && !uses_skills(value, &attached, known));
    if changed.is_some() {
        routines::share(value, rows.clone());
    }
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
            list: list.to_owned(),
            out,
            uses: uses.cloned(),
        });
        return (changed, at_row);
    }
    let before = at_row.map(|row| rows[row].clone());
    let stood = out.first().copied().unwrap_or(rows.len() - out.len());
    let mut at = 0..;
    rows.retain(|_| at.next().is_some_and(|at| !out.contains(&at)));
    if let Way::Shared(path) = way {
        let mut row = before.unwrap_or_else(|| routines::sharing(&path));
        routines::share_instead(cx, &mut row, &path);
        rows.insert(stood, row);
        rows.extend(uses.map(|uses| routines::sharing(uses)));
    }
    routines::share(value, rows);
    changed |= FormChange::at(list);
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
/// them: what says so and adds the routine that does.
pub(super) fn skills_unused(ui: &mut Ui, cx: &FormCx, value: &mut Value, at: &str) -> FormChange {
    let of_creature = cx.row_table.as_deref() == Some(NpcDef::TABLE);
    if !of_creature || at != field!(NpcDef, skills) || !has_skills(value) {
        return FormChange::default();
    }
    let overview = cx.project.overview();
    let known = &overview.fights;
    let attached = routines::shared_by(value);
    let Some(uses) = known.use_skills.first() else {
        return FormChange::default();
    };
    if uses_skills(value, &attached, known) {
        return FormChange::default();
    }
    let adds = ui
        .horizontal_wrapped(|ui| {
            ui.label(face::small("Nothing uses these skills").color(ink::RUBRIC));
            list_row::adder(ui, true, "Add").clicked()
        })
        .inner;
    if !adds {
        return FormChange::default();
    }
    let mut rows = routines::shared(value);
    rows.push(routines::sharing(uses));
    let at = format!("{}/{}", field!(NpcDef, routines), rows.len() - 1);
    routines::share(value, rows);
    FormChange::at(&at)
}

/// Under the times the creature `value` is away, at `at` of its page: *Only at…* picks the times
/// of the game's day it is there instead and writes the others as away, each one it adds with
/// the notice the times written already share.
pub(super) fn only_at(ui: &mut Ui, cx: &FormCx, value: &mut Value, at: &str) -> FormChange {
    let of_creature = cx.row_table.as_deref() == Some(NpcDef::TABLE);
    if !of_creature || at != field!(NpcDef, away) {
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
    let time = field!(AbsenceSpan, time).trim_start_matches('/');
    let notice = field!(AbsenceSpan, notice).trim_start_matches('/');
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

/// Makes a routine a creature fights by, one that has it hostile from the moment it appears,
/// and has the creature at `key` share it, in its list of routines at `list`, in place of those
/// at `out`, with the routine `uses` at the end. Its page opens in the next tab.
pub(crate) fn new_way_to_fight(
    editor: &mut Editor,
    key: &str,
    (list, out): (&str, &[usize]),
    uses: Option<&str>,
) -> Result<(), String> {
    let reader = editor.reader().ok_or("no folder is open")?;
    let fights = fresh_way(&reader)?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let laid = (project.laid_json(key)).ok_or("the creature doesn't read")?;
    let mut fields = (*laid).clone();
    let mut edit = ContentEdit::new("New way to fight");
    let routine = rows::make_thing(&mut edit, project, RoutineDef::TABLE, "Way to fight")?;
    edit.write_content(project, &routine, &fights)?;
    let mut at = 0..;
    let mut shared = routines::shared(&fields);
    shared.retain(|_| at.next().is_some_and(|at| !out.contains(&at)));
    let stood = out.first().copied().unwrap_or(shared.len());
    shared.insert(stood, routines::sharing(&routine));
    shared.extend(uses.map(routines::sharing));
    forms::put_at(&mut fields, list, Some(Value::Array(shared)));
    edit.write_laid(project, key, &fields);
    editor.try_apply(edit)?;
    rows::show_made(editor, RoutineDef::TABLE, &routine);
    Ok(())
}

/// A routine that is a way to fight and no more: from the first trigger a creature fights from, the
/// step that says how it stands.
fn fresh_way(reader: &FolderReader) -> Result<RoutineDef, String> {
    let mut way = Value::Object(Map::new());
    let stands = row::fresh(row::ATTITUDE.0);
    if let Some((mut script, stands)) = Wiring::of(&mut way).zip(stands)
        && let Some(from) = script.add_fresh(row::FIGHTS_FROM[0])
    {
        script.follow(&from, stands);
    }
    reader.from_json(&way)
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
    let reader = cx.project.reader();
    let stated = |takes: &Value| reader.from_json(takes).ok();
    let takes = cx.holds(&format!("{input}{takes}"), stated);
    takes.unwrap_or(Some(Takes::FLOAT))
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

/// Whether `word` can be picked at `path` as the thing stands: a quest's card shows only what the
/// quest has, only a creature makes the gesture of a line, and only an item is the item whose script
/// it is.
pub(crate) fn fits_now(cx: &FormCx, path: &str, word: &str) -> bool {
    let pointer = forms::plain_pointer(path);
    if let Some(key) = cx.row_key.as_deref()
        && cx.row_table.as_deref() == Some(QuestDef::TABLE)
        && pointer == field!(QuestDef, reveal)
    {
        let kind = ChoiceReveal::VARIANTS
            .iter()
            .find(|kind| kind.name() == word);
        let quest = cx.project.read_so_far::<QuestDef>(key);
        return kind
            .zip(quest)
            .is_none_or(|(kind, quest)| quest.revealable().lacks(*kind).is_none());
    }
    if word == Goods::THIS {
        return super::runs_as(cx, path) == Some(ITEM_RUNNER);
    }
    let by = pointer.strip_suffix(field!(DialogueStep, by));
    let Some(line) = by.filter(|line| line.ends_with(&format!("/{}", row::SAYS))) else {
        return true;
    };
    let gesture = format!("{line}{}", field!(DialogueStep, gesture));
    cx.holds(&gesture, Value::is_null).unwrap_or(true)
}

/// The words a quest is handed in with are tucked away while only the default says them. Players on
/// it keep their counts by a goal's place.
fn quest_terms() -> PageTerms {
    let mut terms = PageTerms {
        tucked: field_names!(QuestDef, hand_over),
        ..PageTerms::default()
    };
    let by_place = "players on this quest keep their counts by place";
    terms
        .reordered
        .insert(field_name!(QuestDef, goals), by_place);
    terms
}

/// A creature's size is its look's until it states one, and what only the default says of it is
/// tucked away.
fn creature_terms(project: &Project, key: &str) -> PageTerms {
    let mut terms = PageTerms {
        tucked: field_names!(NpcDef, voice, leash, nameplate),
        ..PageTerms::default()
    };
    if let Some(lent) = size_of_look(project, key) {
        terms.lent.insert(field_name!(NpcDef, size), lent);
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
