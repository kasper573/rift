use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bevy::ecs::message::{MessageCursor, Messages};
use bevy::prelude::{Entity, World};
use bevy_replication::ToClient;
use engine::core::content::{Content, ContentFile, LeafKind, fields_file};
use engine::core::ground::HousedIn;
use engine::core::math::Pos;
use engine::core::script::compile::{Procedure, Step};
use engine::core::script::{
    EventKind, FlowKey, FlowSteering, FlowTrace, Instances, Lowered, LoweredOwners, Node, Owner,
    OwnerRow, Pause, RoutineDef, RunnerKind, ScriptSite, Scripts, TraceStep, Value as ScriptValue,
    ValueType,
};
use engine::core::text::{self, StyledLine, TextLook, Typesetting, Typing};
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::{HourOfDay, MeterPos, Meters, Seconds};
use engine::systems::actor::{BodyDef, mirror};
use engine::systems::area::{
    self, AREA_RUNNER, AreaDef, AreaId, AreaObject, AreaReads, LaidModule, OBJECT_RUNNER, Place,
    Started, spawned,
};
use engine::systems::combat::{self, Attitude, Blow};
use engine::systems::dialogue::{self, Conversation, ConversationRequest};
use engine::systems::input::map::{InputAction, InputMap};
use engine::systems::interact::Interacted;
use engine::systems::item::{ITEM_RUNNER, Inventory, ItemDef};
use engine::systems::launch::{ServerDay, ServerDaylight};
use engine::systems::memory::{self, MemoryDef, Remembers};
use engine::systems::movement::Position;
use engine::systems::notification::NotificationSent;
use engine::systems::npc::{self, Attacked, Defeated, NPC_RUNNER, Npc, NpcId};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::player::{AreaDrawn, ClientId};
use engine::systems::quest::{
    ActiveQuest, FinishedQuest, QuestDef, QuestId, QuestLog, QuestResult,
};
use engine::systems::reach::ReachIntent;
use engine::systems::skill::SKILL_RUNNER;
use engine::systems::skill::using::{self, ReadyingSkill, SkillUseWay};
use engine::systems::status::STATUS_EFFECT_RUNNER;
use engine::systems::window::WindowStep;
use engine::systems::{self, GameSettings, TICK_HZ};
use ui::egui::{self, RichText, Ui};
use ui::face::TextRole;
use ui::input::{InputField, NumberField};
use ui::{controls, draft, form, ink, space, theme};

use super::session::RefusedPlay;
use crate::app::Editor;
use crate::does;
use crate::keymap::EditorKey;
use crate::memories::{MemoryList, UsedMemories};
use crate::names::title_of_file;
use crate::project::files::content_holding;
use crate::reaches::{item_reach, quest_reach};
use crate::scene_graph;
use crate::shown::ShownConversation;
use crate::stage::PlayedAs;
use crate::stage::live::{self, Framed, LiveShown, SkillUsedFrom, SkillUserLevel, WorldMirror};
use crate::thumbs::ProjectImages;
use crate::views::character::QuestStanding;
use crate::views::options;
use crate::views::rounds::REST;
use crate::views::stage::StageState;

const CLIENT: u32 = 1;
const MAX_TICKS: usize = 2_000;
// Every run plays out alike.
const RUN_SEED: u64 = 1;
const NOON: UnixMillis = UnixMillis(12 * 3_600_000);
const COUNT_WIDTH: f32 = 80.0;
/// The most of the game's time a play is behind after a frame that took long.
const MOST_OWED: f32 = 0.25;
/// How near whoever plays the others there are shown.
const SHOWN_ROUND: Meters = Meters(14.0);

/// What a play starts from.
#[derive(Clone, PartialEq)]
pub struct RunSetup {
    /// The trigger that is played, by the engine's name of its event: none while the thing is
    /// shown at rest.
    pub event: Option<String>,
    pub played_as: PlayedAs,
    /// The hour of the game's day it plays at.
    pub hour: HourOfDay,
    /// The spell of weather it plays under, by its name: the first of the area's without.
    pub spell: Option<String>,
    /// Where whoever plays stands with quests, each by its file.
    pub quests: BTreeMap<String, QuestStanding>,
    /// What they remember, each memory by its file.
    pub memories: BTreeMap<String, ScriptValue>,
    /// How many of an item they hold, each by its file.
    pub bag: BTreeMap<String, u32>,
    /// The way each step that picks at random goes, where it is not left to its weights.
    pub random: BTreeMap<String, usize>,
}

impl Default for RunSetup {
    fn default() -> RunSetup {
        RunSetup {
            event: None,
            played_as: PlayedAs::default(),
            hour: HourOfDay::NOON,
            spell: None,
            quests: BTreeMap::new(),
            memories: BTreeMap::new(),
            bag: BTreeMap::new(),
            random: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StepsRunState {
    Running,
    Dialogue,
    Waiting {
        left: Duration,
    },
    Paused,
    /// Never begun: it is a talk with someone hostile, whom the game has nobody talk with.
    Unspoken,
    Ended,
}

pub struct StepsRun {
    pub of: RunOwner,
    pub generation: u64,
    setup: RunSetup,
    /// How long it has been over for.
    over_for: Seconds,
    world: World,
    clock: WallClock,
    owner: Owner,
    subject: Entity,
    conn: Entity,
    cursor: MessageCursor<ToClient<NotificationSent>>,
    traced: Traced,
    /// What the game told whoever plays, the first first.
    pub notices: Vec<String>,
    pub state: StepsRunState,
    inputs: InputMap,
    pub conversation: Option<Conversation>,
    /// The line of the conversation on show.
    line: usize,
    /// How far the line on show has typed out.
    typing: Option<LineTyping>,
    /// Whether it went on for as long as a play is run ahead without coming to a pause.
    endless: bool,
    /// The game's time it has yet to play through, in seconds.
    owed: f32,
    mirror: WorldMirror,
    /// Where it plays, and at what hour.
    pub(crate) area: AreaId,
    pub(crate) hour: HourOfDay,
    /// How it is looked at, once it was drawn.
    pub(crate) stage: Option<StageState>,
    /// Whether it is looked at with its picture still to come: what goes on would be missed.
    pub(crate) unseen: bool,
}

/// How a flow came through the nodes of a file, each told by where it is written.
#[derive(Clone)]
pub(crate) struct NodeWalk {
    flow: FlowKey,
    file: String,
    /// The one it is at.
    pub at: String,
    /// Each step from one to another it took, once, in the order it first did.
    pub steps: Vec<(String, String)>,
}

impl NodeWalk {
    pub fn go_to(&mut self, node: String) {
        let from = std::mem::replace(&mut self.at, node.clone());
        let step = (from, node);
        if step.0 != step.1 && !self.steps.contains(&step) {
            self.steps.push(step);
        }
    }
}

/// A line of a conversation as it types out.
#[derive(Clone, Copy)]
struct LineTyping {
    of: (WindowStep, usize),
    /// The seconds of the window it began at.
    since: f64,
    /// Whether it was asked for whole.
    whole: bool,
}

/// A thing whose flows can be run: what it is called, the owner the game knows it as, and the
/// file that says what it does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RunOwner {
    pub label: String,
    pub row: OwnerRow,
    pub file: String,
}

/// The owner the thing at `pointer` of the file of the `table` row `key` runs as.
pub fn owner_row(content: &Content, table: &str, key: &str, pointer: &str) -> Option<RunOwner> {
    let kind = RunnerKind::named(table)?;
    let file = fields_file(key);
    let owner = |label: String, row: OwnerRow| RunOwner {
        label,
        row,
        file: file.clone(),
    };
    Some(match kind {
        AREA_RUNNER => {
            let area = content.by_path::<AreaDef>(key)?;
            let placed = area::laid(content, area);
            let node = scene_graph::node_pointer(pointer);
            let object = placed
                .iter()
                .enumerate()
                .find_map(|(index, laid)| match &laid.module {
                    LaidModule::Object(object)
                        if laid.chain.is_empty() && **placed.origin_of(laid) == *node =>
                    {
                        Some((index as u32, object.display_name(index as u32)))
                    }
                    _ => None,
                });
            match object {
                Some((index, name)) => owner(
                    format!("{} › {name}", title_of_file(key)),
                    OwnerRow::of_object(area, placed[index as usize].key),
                ),
                None => owner(title_of_file(key), OwnerRow::of_area(area)),
            }
        }
        OBJECT_RUNNER | RunnerKind::ANY => return None,
        kind => {
            let held = content.table_named(table)?;
            let row = OwnerRow {
                kind,
                table: held.name(),
                row: held.raw_of(key)?,
                object: None,
            };
            owner(title_of_file(key), row)
        }
    })
}

/// What the play of `owner` starts from, as its page has it set.
pub(crate) fn setup_of(editor: &Editor, owner: &RunOwner) -> RunSetup {
    RunSetup {
        hour: editor.views.toggles.lights.hour,
        spell: editor.views.toggles.lights.spell().cloned(),
        ..editor.views.steps.setup_of(owner)
    }
}

/// Keeps the play of `owner` from `setup` going, round after round, and has it begin anew once the
/// game or what it starts from is another: why it can't be played, where the game refuses it.
pub(crate) fn keep_on(
    editor: &mut Editor,
    ui: &Ui,
    (owner, setup): (&RunOwner, &RunSetup),
    paused: bool,
) -> Result<(), String> {
    ui.ctx().request_repaint();
    let project = editor.project.as_ref();
    let generation = project.map_or(0, |project| project.content_generation);
    let clouds = editor.views.area.viewports.clouds();
    let steps = &mut editor.views.steps;
    let run = steps.run_of_mut(owner);
    if let Some(run) = run.filter(|run| run.generation == generation && run.setup == *setup) {
        let dt = Seconds(ui.input(|input| input.stable_dt));
        if run.lingers() && !paused {
            run.over_for += dt;
        }
        if !run.unseen && !paused {
            live::under_clouds(&mut run.world, clouds);
            run.pass_time(dt);
        }
        if paused || run.over_for < REST {
            return Ok(());
        }
    }
    let from = (owner.clone(), generation, setup.clone());
    if let Some(refused) = steps
        .refused
        .as_ref()
        .filter(|refused| refused.from == from)
    {
        return Err(refused.why.clone());
    }
    if !is_ready(editor, owner) {
        return Ok(());
    }
    match start_run(editor, owner, setup) {
        Ok(mut run) => {
            if run.state != StepsRunState::Unspoken {
                run.go();
            }
            let steps = &mut editor.views.steps;
            let last = steps.run.take();
            let same_place = last.filter(|last| last.of == run.of && last.area == run.area);
            run.stage = same_place.and_then(|last| last.stage);
            steps.run = Some(run);
            Ok(())
        }
        Err(why) => {
            let steps = &mut editor.views.steps;
            steps.run = None;
            steps.refused = Some(RefusedPlay {
                from,
                why: why.clone(),
            });
            Err(why)
        }
    }
}

/// What the play of `owner` says, in a line, what the game told whoever plays, and the
/// conversation they are in.
pub(crate) fn words(editor: &mut Editor, ui: &mut Ui, owner: &RunOwner) {
    let Some(run) = editor.views.steps.run_of(owner) else {
        return;
    };
    let said = run.said().into_iter();
    for said in said.chain(run.notices.iter().cloned()) {
        ui.add(egui::Label::new(theme::muted(said).size(12.5)).wrap());
    }
    conversation_box(editor, ui, owner);
}

/// The conversation the play of `owner` is in, as the game shows it: a line at a time, and the
/// answers once the last one shows. While it has the keys, the game's own go on in it.
fn conversation_box(editor: &mut Editor, ui: &mut Ui, owner: &RunOwner) {
    let ctx = ui.ctx().clone();
    let Editor {
        project,
        form,
        views,
        ..
    } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return;
    };
    let mut images = ProjectImages {
        ctx: &ctx,
        files: &project.files,
        thumbnails: &mut form.thumbnails,
    };
    let Some(run) = views.steps.run_of_mut(owner) else {
        return;
    };
    let Some(conversation) = run.conversation.clone() else {
        return;
    };
    let id = egui::Id::new("conversation of a play");
    let has_keys = ui.memory(|memory| memory.has_focus(id));
    if has_keys {
        // The key that leaves the talk would else only take the keys from its box.
        let kept = egui::EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, kept));
    }
    let content = run.world().resource::<Content>().clone();
    let keys = run.inputs.key_names();
    let styled = (conversation.lines.get(run.line))
        .map(|line| line.text.styled(&content))
        .unwrap_or_default();
    let typed = run.typed_of(&conversation, &styled, ui.input(|input| input.time));
    if typed.is_some() {
        ui.ctx().request_repaint();
    }
    let choosing = run.choosing() && typed.is_none();
    let mut went: Option<TalkKey> = None;
    if has_keys {
        let pressed = |action: InputAction| {
            let shortcut = run.inputs.shortcut(action);
            shortcut.is_some_and(|shortcut| ui.input_mut(|input| input.consume_shortcut(&shortcut)))
        };
        if ui.input(|input| EditorKey::Cancel.pressed(input)) {
            went = Some(TalkKey::Stop);
        } else if choosing {
            let picked = ANSWER_KEYS.iter().position(|action| pressed(*action));
            went = picked
                .filter(|index| {
                    conversation
                        .choices
                        .get(*index)
                        .is_some_and(|choice| !choice.locked)
                })
                .map(TalkKey::Answer);
        } else if pressed(InputAction::Advance) {
            went = Some(TalkKey::GoOn);
        }
    }
    let line = conversation.lines.get(run.line);
    let last = run.line + 1 >= conversation.lines.len();
    let shown = ui::slip::show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(line) = line {
            if let Some(who) = dialogue::speaker_name(run.world(), run.subject, line.by) {
                ui.label(RichText::new(who).size(15.0).strong().color(theme::TEXT));
            }
            let look = TextLook::new(13.5, theme::TEXT);
            let typesetting = Typesetting {
                keys: &keys,
                lettering: content.built::<GameSettings>().lettering,
                images: &mut images,
            };
            typesetting.show(ui, &styled, look, typed);
        }
        space::group(ui);
        if choosing {
            for (index, choice) in conversation.choices.iter().enumerate() {
                ui.horizontal(|ui| {
                    let cap = ANSWER_KEYS.get(index).and_then(|key| run.inputs.cap(*key));
                    if let Some(cap) = cap.filter(|_| has_keys && !choice.locked) {
                        controls::key_hint(ui, &cap);
                    }
                    let mut text = choice.label.words(&content, &keys);
                    if let Some(warn) = &choice.warn {
                        text.push_str(&format!("  ({warn})"));
                    }
                    if choice.locked {
                        text.push_str("  locked");
                    }
                    let answer = egui::Button::new(RichText::new(text).size(13.0)).frame(false);
                    if ui.add_enabled(!choice.locked, answer).clicked() {
                        went = Some(TalkKey::Answer(index));
                    }
                });
            }
        } else {
            ui.horizontal(|ui| {
                if let Some(cap) = run.inputs.cap(InputAction::Advance).filter(|_| has_keys) {
                    controls::key_hint(ui, &cap);
                }
                let word = if typed.is_some() {
                    "whole line"
                } else if last {
                    "end the talk"
                } else {
                    "next line"
                };
                let on = egui::Button::new(theme::muted(word).size(12.5)).frame(false);
                if ui.add(on).clicked() {
                    went = Some(TalkKey::GoOn);
                }
            });
        }
        let leave = egui::Button::new(theme::faint("Walk away").size(12.5)).frame(false);
        if ui.add(leave).clicked() {
            went = Some(TalkKey::Leave);
        }
    });
    let rect = shown.response.rect;
    let held = ui.interact(rect, id, egui::Sense::focusable_noninteractive());
    // The talk goes on by itself on its page, so it takes the keys only from who presses it.
    let pressed = |input: &egui::InputState| {
        let at = input.pointer.interact_pos();
        input.pointer.any_pressed() && at.is_some_and(|at| rect.contains(at))
    };
    if ui.input(pressed) {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    held.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "The conversation")
    });
    if has_keys {
        controls::focus_ring(ui.painter(), rect, 4.0);
    }
    crate::shown::player(ui.ctx(), |player| {
        player.conversation = run
            .on_show()
            .map(|(speaker, line, answers)| ShownConversation {
                speaker,
                line,
                typing: typed.is_some(),
                answers: if typed.is_some() { Vec::new() } else { answers },
                has_keys,
            });
    });
    match went {
        Some(TalkKey::GoOn) if typed.is_some() => run.show_whole(),
        Some(TalkKey::GoOn) => run.next_line(),
        Some(TalkKey::Answer(index)) => {
            run.pick(index);
            run.go();
        }
        Some(TalkKey::Leave) => {
            run.leave();
            run.go();
        }
        Some(TalkKey::Stop) => ui.memory_mut(|memory| memory.surrender_focus(id)),
        None => {}
    }
}

/// What is done in the conversation of a play.
enum TalkKey {
    GoOn,
    Answer(usize),
    Leave,
    Stop,
}

/// The game's keys that pick an answer by its place.
const ANSWER_KEYS: [InputAction; 9] = [
    InputAction::Choice1,
    InputAction::Choice2,
    InputAction::Choice3,
    InputAction::Choice4,
    InputAction::Choice5,
    InputAction::Choice6,
    InputAction::Choice7,
    InputAction::Choice8,
    InputAction::Choice9,
];

/// An event a thing answers, by the engine's name of it and by what the trigger that does is
/// called.
pub(crate) struct PlayedEvent {
    pub name: String,
    pub title: String,
}

/// The events the triggers of `owner` answer. Where the page is of a file `owner` shares, `shared`
/// names it, and only what that file has it do is told.
pub(crate) fn events_of(
    editor: &Editor,
    owner: &RunOwner,
    shared: Option<&str>,
) -> Vec<PlayedEvent> {
    let procedures = procedures_of(editor, owner.row);
    let content = editor.project.as_ref().and_then(|p| p.content.as_ref());
    let lowered = content.map(|content| content.built::<LoweredOwners>());
    let lowered = lowered.map_or(&[][..], |lowered| lowered.of(owner.row));
    // A thing's triggers were lowered one by one, each to the procedure at its place.
    let triggers = (lowered.len() == procedures.len()).then_some(lowered);
    let mut events: Vec<PlayedEvent> = Vec::new();
    for (index, procedure) in procedures.iter().enumerate() {
        let sites = triggers.map(|triggers| &triggers[index].sites);
        let written_in =
            |file: &str| sites.is_some_and(|sites| sites.values().any(|site| site.file == file));
        if shared.is_some_and(|file| !written_in(file)) {
            continue;
        }
        for (at, event) in &procedure.entries {
            let name = event.kind().name().to_owned();
            if events.iter().any(|known| known.name == name) {
                continue;
            }
            let site = sites.and_then(|sites| sites.get(procedure.name(*at)));
            let trigger = content.zip(site).and_then(|(content, site)| {
                does::row::says(site.pointer(content).rsplit('/').next()?)
            });
            let title = trigger.map_or_else(
                || crate::schema::title(&name),
                |trigger| trigger.name.to_owned(),
            );
            events.push(PlayedEvent { name, title });
        }
    }
    events
}

/// Picks who `owner` is played as, in a row that asks for `asked`: a new character, a test
/// character, or for a status, which creatures bear too, a new character in any body.
pub(crate) fn pick_whom(
    editor: &mut Editor,
    ui: &mut Ui,
    (asked, owner): (&str, &RunOwner),
    content: &Content,
    picked: &mut PlayedAs,
) {
    let characters = content.ids::<TestCharacterDef>().map(|id| {
        let named = id.get(content).name.clone();
        (PlayedAs::TestCharacter(id.path(content).to_owned()), named)
    });
    let bodies = content.table::<BodyDef>().paths().iter();
    let bodies = bodies
        .filter(|_| owner.row.kind == STATUS_EFFECT_RUNNER)
        .map(|path| (PlayedAs::Body(path.clone()), editor.name_of(path)));
    let anew = (PlayedAs::NewCharacter, "a new character".to_owned());
    let offered: Vec<(PlayedAs, String)> = std::iter::once(anew)
        .chain(characters)
        .chain(bodies)
        .collect();
    options::pick(ui, asked, &offered, picked);
}

/// What `setup` has the play of `owner` start from, a row each: who plays, and where they stand
/// with quests, memories and what they hold.
pub(crate) fn starts_from(
    editor: &mut Editor,
    ui: &mut Ui,
    (asked, owner): (&str, &RunOwner),
    setup: &mut RunSetup,
) {
    let Some(content) = editor.loaded() else {
        return;
    };
    let procedures = procedures_of(editor, owner.row);
    let named = NamedByPlay::of(editor, &content, owner);
    // A skill is used by someone the scene makes for it: one who knows it.
    if owner.row.kind != SKILL_RUNNER {
        pick_whom(editor, ui, (asked, owner), &content, &mut setup.played_as);
    }
    let quests = |ui: &mut Ui| {
        let said = said_of(editor, &setup.quests, "none", |name, standing| {
            format!("{name} {}", play_word(*standing))
        });
        several(
            ui,
            ("play-quests", &owner.label),
            said,
            options::rest(ui),
            |ui| {
                for key in &named.quests {
                    let key = key.clone();
                    ui.horizontal(|ui| {
                        let standing = setup.quests.get(&key).copied();
                        let standing = standing.unwrap_or(QuestStanding::NotTaken);
                        let mut picked = standing;
                        for option in [
                            QuestStanding::Active,
                            QuestStanding::Completed,
                            QuestStanding::Failed,
                        ] {
                            let on = standing == option;
                            if ui.selectable_label(on, play_word(option)).clicked() {
                                picked = if on { QuestStanding::NotTaken } else { option };
                            }
                        }
                        ui.label(editor.name_of(&key));
                        match picked {
                            QuestStanding::NotTaken => setup.quests.remove(&key),
                            picked => setup.quests.insert(key, picked),
                        };
                    });
                }
            },
        );
    };
    if !named.quests.is_empty() {
        form::kv(ui, "Quests", quests);
    }
    let memories = |ui: &mut Ui| {
        let said = said_of(editor, &setup.memories, "none", |name, _| name.to_owned());
        several(
            ui,
            ("play-memories", &owner.label),
            said,
            options::rest(ui),
            |ui| {
                for list in &named.memories {
                    ui.label(TextRole::Band.widget_text(&list.name, ink::RUBRIC));
                    for memory in &list.memories {
                        let key = &memory.word;
                        ui.horizontal(|ui| {
                            let kind = memory.holds.value_type();
                            let set = setup.memories.get(key).cloned();
                            let changed = memory_box(ui, (key, &memory.name), kind, set.clone());
                            ui.label(memory.name.as_str());
                            if let Some(value) = changed {
                                setup.memories.insert(key.clone(), value);
                            }
                            let forgets =
                                set.is_some() && controls::remove(ui, "Forget it").clicked();
                            if forgets {
                                setup.memories.remove(key);
                            }
                        });
                    }
                }
            },
        );
    };
    if !named.memories.is_empty() {
        form::kv(ui, "Memories", memories);
    }
    let bag = |ui: &mut Ui| {
        let said = said_of(editor, &setup.bag, "empty", |name, count| {
            format!("{count} {name}")
        });
        several(
            ui,
            ("play-bag", &owner.label),
            said,
            options::rest(ui),
            |ui| {
                for key in &named.items {
                    let key = key.clone();
                    ui.horizontal(|ui| {
                        let mut count = setup.bag.get(&key).copied().unwrap_or(0);
                        let changed = NumberField::new(("play-bag", &key), &mut count)
                            .range(0..=999)
                            .width(COUNT_WIDTH)
                            .show(ui);
                        ui.label(editor.name_of(&key));
                        match (changed, count) {
                            (false, _) => {}
                            (true, 0) => {
                                setup.bag.remove(&key);
                            }
                            (true, count) => {
                                setup.bag.insert(key, count);
                            }
                        }
                    });
                }
            },
        );
    };
    if !named.items.is_empty() {
        form::kv(ui, "Bag", bag);
    }
    let randoms = procedures
        .iter()
        .flat_map(|procedure| procedure.names.iter().zip(&procedure.steps))
        .filter_map(|(name, step)| match step {
            Step::Random { weights, .. } => Some((name, weights.len())),
            _ => None,
        });
    for (name, ways) in randoms {
        form::kv(ui, &crate::schema::title(name), |ui| {
            let way = |index: usize| format!("way {}", index + 1);
            let pick = setup.random.get(name).copied();
            controls::combo(("play-random", &owner.label, name))
                .selected_text(pick.map_or("by its weights".to_owned(), way))
                .width(options::rest(ui))
                .truncate()
                .show_ui(ui, |ui| {
                    let mut picked = pick;
                    ui.selectable_value(&mut picked, None, "by its weights");
                    for index in 0..ways {
                        ui.selectable_value(&mut picked, Some(index), way(index));
                    }
                    match picked {
                        Some(index) => setup.random.insert(name.clone(), index),
                        None => setup.random.remove(name),
                    };
                });
        });
    }
}

/// What of the game a play comes to, by the files that say what it does: only how whoever plays
/// stands with these can make a difference to it.
struct NamedByPlay {
    quests: BTreeSet<String>,
    items: BTreeSet<String>,
    /// The lists of the memories, each with those it comes to.
    memories: Vec<MemoryList>,
}

impl NamedByPlay {
    fn of(editor: &Editor, content: &Content, owner: &RunOwner) -> NamedByPlay {
        let mut named = NamedByPlay {
            quests: BTreeSet::new(),
            items: BTreeSet::new(),
            memories: Vec::new(),
        };
        let Some(project) = &editor.project else {
            return named;
        };
        let mut remembered: BTreeSet<String> = BTreeSet::new();
        let page = content_holding(&owner.file)
            .unwrap_or(&owner.file)
            .to_owned();
        let mut pages = vec![page];
        let mut next = 0;
        while let Some(page) = pages.get(next).cloned() {
            next += 1;
            for file in project.files.files_of(&page) {
                for (_, reference) in project.usages.of_file(&file) {
                    let value = &reference.value;
                    let names = match reference.kind {
                        LeafKind::Row(QuestDef::TABLE) => &mut named.quests,
                        LeafKind::Row(ItemDef::TABLE) => &mut named.items,
                        LeafKind::Row(MemoryDef::TABLE) => &mut remembered,
                        LeafKind::Row(RoutineDef::TABLE) if !pages.contains(value) => {
                            pages.push(value.clone());
                            continue;
                        }
                        _ => continue,
                    };
                    names.insert(value.clone());
                }
            }
        }
        for reach in &content.built::<Scripts>().may_do(owner.row).reaches {
            if let Some((_, quest)) = quest_reach(reach) {
                named.quests.insert(quest.path(content).to_owned());
            }
            if let Some((_, item)) = item_reach(reach) {
                named.items.insert(item.path(content).to_owned());
            }
            if let Some(Remembers(memory)) = reach.downcast_ref() {
                remembered.insert(memory.path(content).to_owned());
            }
        }
        named.memories = UsedMemories::of(project, &pages[0]).lists_first(project);
        for list in &mut named.memories {
            list.memories
                .retain(|memory| remembered.contains(memory.word.as_str()));
        }
        named.memories.retain(|list| !list.memories.is_empty());
        named
    }
}

/// A box that says `said` and opens a list in which several things can be set.
fn several(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    said: String,
    width: f32,
    list: impl FnOnce(&mut Ui),
) {
    controls::combo(id)
        .selected_text(said)
        .width(width)
        .truncate()
        .stays_open()
        .show_ui(ui, list);
}

/// What the box of a list says of what is `set` in it: `nothing` of none, one in the words
/// `one` makes of its name and what it is set to, and of more how many.
fn said_of<V>(
    editor: &mut Editor,
    set: &BTreeMap<String, V>,
    nothing: &str,
    one: impl Fn(&str, &V) -> String,
) -> String {
    let mut all = set.iter();
    match (all.next(), set.len()) {
        (None, _) => nothing.to_owned(),
        (Some((key, value)), 1) => one(&editor.name_of(key), value),
        (Some(_), count) => format!("{count} set"),
    }
}

/// The box a memory of `kind` is set in before a play, and what it was set to just now.
fn memory_box(
    ui: &mut Ui,
    (key, name): (&str, &str),
    kind: ValueType,
    set: Option<ScriptValue>,
) -> Option<ScriptValue> {
    let value = set.unwrap_or_else(|| kind.zero());
    match (kind, value) {
        (ValueType::Boolean, value) => {
            let mut on = value.truthy();
            let ticked = controls::tick(ui, name, &mut on).changed();
            ticked.then_some(ScriptValue::Bool(on))
        }
        (ValueType::Text, value) => {
            let text = match value {
                ScriptValue::Text(text) => text,
                _ => String::new(),
            };
            let id = ui.id().with(("play-memory", key));
            let typed = draft::drafted(ui, id, &text, |ui, draft| {
                InputField::new(draft).width(COUNT_WIDTH).show(ui)
            });
            typed.map(ScriptValue::Text)
        }
        (ValueType::Integer, value) => {
            let mut count = match value {
                ScriptValue::Int(int) => int,
                _ => 0,
            };
            let changed = NumberField::new(("play-memory", key), &mut count)
                .width(COUNT_WIDTH)
                .show(ui);
            changed.then_some(ScriptValue::Int(count))
        }
        (_, value) => {
            let mut number = match value {
                ScriptValue::Num(number) => number,
                _ => 0.0,
            };
            let changed = NumberField::new(("play-memory", key), &mut number)
                .width(COUNT_WIDTH)
                .show(ui);
            changed.then_some(ScriptValue::Num(number))
        }
    }
}

/// Where whoever plays stands with a quest, in the words formulas ask it by.
fn play_word(standing: QuestStanding) -> &'static str {
    match standing {
        QuestStanding::NotTaken => "not taken",
        QuestStanding::Active => "on it",
        QuestStanding::Completed => "done",
        QuestStanding::Failed => "failed",
    }
}

/// Whether the game in hand is what the files make it, the area `owner` plays in with it.
fn is_ready(editor: &Editor, owner: &RunOwner) -> bool {
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let stands = |content: &Content| {
        area_for(content, owner).is_none_or(|(area, _)| !area::is_behind(content, area))
    };
    !project.loading() && !project.following() && project.content.as_ref().is_none_or(stands)
}

fn set_quest_standing(
    world: &mut World,
    subject: Entity,
    content: &Content,
    quest: QuestId,
    standing: QuestStanding,
) {
    let day = world.resource::<WallClock>().day();
    let Some(mut log) = world.get_mut::<QuestLog>(subject) else {
        return;
    };
    log.active.retain(|active| active.quest != quest);
    log.finished.retain(|finished| finished.quest != quest);
    log.tracked.retain(|tracked| *tracked != quest);
    match standing {
        QuestStanding::NotTaken => {}
        QuestStanding::Active => log.active.push(ActiveQuest::fresh(content, quest)),
        QuestStanding::Completed => {
            log.finished
                .push(FinishedQuest::new(quest, QuestResult::Completed, day))
        }
        QuestStanding::Failed => {
            log.finished
                .push(FinishedQuest::new(quest, QuestResult::Failed, day))
        }
    }
}

fn procedures_of(editor: &Editor, row: OwnerRow) -> Vec<std::sync::Arc<Procedure>> {
    editor
        .project
        .as_ref()
        .and_then(|project| project.content.as_ref())
        .map(|content| content.built::<Scripts>().of(row).to_vec())
        .unwrap_or_default()
}

fn start_run(editor: &mut Editor, owner: &RunOwner, setup: &RunSetup) -> Result<StepsRun, String> {
    let project = editor.project.as_ref().ok_or("no project")?;
    let content = project.content.clone().ok_or("the folder does not load")?;
    let generation = project.content_generation;
    let (area_id, near) = area_for(&content, owner).ok_or("no area to run in")?;
    if area::is_behind(&content, area_id) {
        return Err("the last edit is still being taken in".to_owned());
    }
    let clock = WallClock {
        now: NOON,
        reset: UtcHour::MIDNIGHT,
    };
    let day = ServerDay {
        daylight: ServerDaylight::Fixed,
        hour: Some(setup.hour),
    };
    let mut world = live::sandbox(
        &content,
        area_id,
        RUN_SEED,
        clock,
        day,
        setup.spell.as_deref(),
    );
    world.insert_resource(FlowTrace::default());
    world.insert_resource(FlowSteering::default());
    let area = area::load(&content, area_id);
    let on = AreaReads::in_world(&world, area);
    let at = on
        .walk()
        .nearest(near)
        .unwrap_or_else(|| on.fallback_spawn());
    let place = Place::ground(area_id, at);
    // A skill is used as the game uses it, by someone who knows it at what it is aimed at.
    let (joined, aim) = if owner.row.kind == SKILL_RUNNER {
        let scene = live::skill_scene(
            &mut world,
            &content,
            owner.row.id(),
            place,
            (SkillUserLevel::Last, SkillUsedFrom::NearBy),
        )?;
        (scene.user, Some(scene.aim))
    } else {
        let mut snapshot = setup.played_as.snapshot(&content)?;
        if owner.row.kind == ITEM_RUNNER {
            live::carry(&mut snapshot, &content, owner.row.id());
        }
        let stands = match owner.row.kind {
            NPC_RUNNER => Place::ground(area_id, beside(&on, at)),
            _ => place,
        };
        let joined = live::join(&mut world, snapshot, stands, ClientId(CLIENT))?;
        (joined, None)
    };
    let inputs = InputMap::new(&content);
    world.insert_resource(inputs.key_names());
    let (conn, subject) = (joined.conn, joined.actor);
    stand_as(&mut world, subject, &content, setup);
    systems::from_client(&mut world, conn, AreaDrawn);
    live::tick(&mut world);
    let world_owner = locate_owner(&mut world, owner, area_id, at)?;
    mirror::overhear(&mut world, conn);
    let talk = EventKind::of::<Interacted>().name();
    let talked_to = world_owner
        .entity()
        .filter(|_| setup.event.as_deref() == Some(talk));
    if talked_to.is_some() {
        // Whoever is talked to in the game has long done what it does as it appears.
        live::tick(&mut world);
    }
    let hostile =
        talked_to.is_some_and(|who| world.get::<Attitude>(who) == Some(&Attitude::Hostile));
    let mut run = StepsRun {
        of: owner.clone(),
        generation,
        setup: setup.clone(),
        over_for: Seconds(0.0),
        world,
        clock,
        owner: world_owner,
        subject,
        conn,
        cursor: MessageCursor::default(),
        traced: Traced::default(),
        notices: Vec::new(),
        state: StepsRunState::Running,
        inputs,
        conversation: None,
        line: 0,
        typing: None,
        endless: false,
        owed: 0.0,
        mirror: WorldMirror::round(at, SHOWN_ROUND),
        area: area_id,
        hour: setup.hour,
        stage: None,
        unseen: false,
    };
    run.read();
    run.traced = Traced::from_now(&run.world);
    run.notices.clear();
    if let Some(aim) = aim {
        let user = run.subject;
        using::use_skill(
            run.world_mut(),
            user,
            owner.row.id(),
            aim,
            SkillUseWay::Once,
        )
        .map_err(|refused| refused.plain_words(&content))?;
        return Ok(run);
    }
    if hostile {
        run.state = StepsRunState::Unspoken;
        return Ok(run);
    }
    let named = setup.event.as_deref().unwrap_or(talk);
    let event = EventKind::named(named).ok_or_else(|| format!("unknown event {named}"))?;
    let raised_on = run.owner;
    let (attacked, defeated) = (EventKind::of::<Attacked>(), EventKind::of::<Defeated>());
    if let Some(foe) = raised_on.entity()
        && [attacked, defeated].contains(&event)
    {
        // It is told of a blow as the game tells it: by one that lands.
        let blow = if event == attacked { 1.0 } else { f32::MAX };
        let by = run.subject;
        combat::strike(run.world_mut(), Blow::plain(foe, Some(by), blow));
        return Ok(run);
    }
    let subject = (event != EventKind::of::<Started>()).then_some(run.subject);
    run.world_mut().resource_mut::<Instances>().raise(
        raised_on,
        event,
        subject,
        Vec::new(),
        |_| true,
    );
    Ok(run)
}

/// The nearest one can stand to where a creature stands at `at` as someone who has to do with it.
fn beside(on: &AreaReads, at: Pos<Meters>) -> Pos<Meters> {
    let aside = Pos::new(at.x + live::TARGET_REACH, at.y);
    on.walk().nearest(aside).unwrap_or(at)
}

/// Has whoever plays stand with quests, memories and their bag as `setup` says, and each step that
/// picks at random go as it does.
pub(crate) fn stand_as(world: &mut World, subject: Entity, content: &Content, setup: &RunSetup) {
    for (key, standing) in &setup.quests {
        if let Some(quest) = content.by_path::<QuestDef>(key) {
            set_quest_standing(world, subject, content, quest, *standing);
        }
    }
    for (key, value) in &setup.memories {
        if let Some(memory) = content.by_path::<MemoryDef>(key) {
            memory::set(world, subject, memory, value.clone());
        }
    }
    for (key, count) in &setup.bag {
        let item = content.by_path::<ItemDef>(key);
        if let (Some(item), Some(mut bag)) = (item, world.get_mut::<Inventory>(subject)) {
            bag.set_count(content, item, *count);
        }
    }
    let mut steering = world.resource_mut::<FlowSteering>();
    for (name, index) in &setup.random {
        steering.random.insert(name.clone(), *index);
    }
}

fn area_for(content: &Content, owner: &RunOwner) -> Option<(AreaId, Pos<Meters>)> {
    let spawn = content.built::<GameSettings>().start;
    match owner.row.kind {
        OBJECT_RUNNER if owner.row.object.is_none() => Some((spawn.area, spawn.at)),
        AREA_RUNNER | OBJECT_RUNNER => {
            let area: AreaId = owner.row.id();
            let near = match (owner.row.kind, owner.row.object) {
                (OBJECT_RUNNER, Some(_)) => match &area::owned(content, owner.row)?.1.module {
                    LaidModule::Object(object) => object.shape.bounds().center(),
                    _ => area::loaded(content, area)?.center(),
                },
                _ => area::loaded(content, area)?.center(),
            };
            Some((area, near))
        }
        NPC_RUNNER => {
            let home = area::residences(content)
                .remove(&owner.row.id())
                .unwrap_or(spawn);
            Some((home.area, home.at))
        }
        _ => Some((spawn.area, spawn.at)),
    }
}

fn locate_owner(
    world: &mut World,
    owner: &RunOwner,
    area_id: AreaId,
    at: Pos<Meters>,
) -> Result<Owner, String> {
    Ok(match owner.row.kind {
        AREA_RUNNER => Owner::Row(AREA_RUNNER, area_id.raw()),
        OBJECT_RUNNER => {
            let entity = match owner.row.object {
                Some(_) => {
                    let placed = area::owned(world.resource::<Content>(), owner.row);
                    let index = placed.map(|(index, _)| index as u32);
                    let mut objects = world.query::<(Entity, &AreaObject)>();
                    let object = (objects.iter(world))
                        .find(|(_, object)| index.is_some() && object.index == index);
                    let (object, _) = object.ok_or("the object is not in its area")?;
                    object
                }
                None => {
                    spawned::spawn(world, owner.row.id(), at).ok_or("nowhere near to stand it")?
                }
            };
            Owner::Entity(OBJECT_RUNNER, entity)
        }
        NPC_RUNNER => {
            let def: NpcId = owner.row.id();
            let found = world
                .query::<(Entity, &Npc, &Position)>()
                .iter(world)
                .filter(|(_, npc, _)| npc.def == def)
                .map(|(entity, _, stands)| (entity, stands.pos.distance(at)))
                .filter(|(_, away)| *away < SHOWN_ROUND)
                .min_by(|(_, one), (_, other)| one.0.total_cmp(&other.0))
                .map(|(entity, _)| entity);
            let entity = match found {
                Some(entity) => entity,
                None => npc::spawn(world, def, at, area_id, None),
            };
            Owner::Entity(NPC_RUNNER, entity)
        }
        kind => Owner::Row(kind, owner.row.row),
    })
}

impl StepsRun {
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The line on show in the conversation the run is in: who says it, its words, and what can
    /// be answered.
    pub(crate) fn on_show(&self) -> Option<(String, String, Vec<String>)> {
        let conversation = self.conversation.as_ref()?;
        let content = self.world().resource::<Content>().clone();
        let keys = self.inputs.key_names();
        let line = conversation.lines.get(self.line);
        let speaker =
            line.and_then(|line| dialogue::speaker_name(self.world(), self.subject, line.by));
        let shown = conversation.choices.iter().filter(|_| self.choosing());
        let answers = shown
            .map(|choice| choice.label.words(&content, &keys))
            .collect();
        Some((
            speaker.unwrap_or_default(),
            line.map(|line| line.text.words(&content, &keys))
                .unwrap_or_default(),
            answers,
        ))
    }

    /// How many letters of the line on show, `styled` of `conversation`, are typed out `now`, the
    /// window's seconds, at the pace of the game: none once it is whole.
    fn typed_of(
        &mut self,
        conversation: &Conversation,
        styled: &StyledLine,
        now: f64,
    ) -> Option<usize> {
        let of = (conversation.step, self.line);
        let typing = self.typing.filter(|typing| typing.of == of);
        let typing = typing.unwrap_or(LineTyping {
            of,
            since: now,
            whole: false,
        });
        self.typing = Some(typing);
        let pace = self.world().resource::<Typing>().pace_for(None);
        let typed = Duration::from_secs_f64((now - typing.since).max(0.0));
        let shows = !typing.whole && typed < text::reveal_duration(&styled.pieces, pace);
        shows.then(|| text::revealed(&styled.pieces, pace, typed))
    }

    /// Has the line on show stand whole at once.
    fn show_whole(&mut self) {
        if let Some(typing) = &mut self.typing {
            typing.whole = true;
        }
    }

    /// The line of the conversation on show among those of its box, and how many the box has.
    pub(crate) fn line_on_show(&self) -> Option<(usize, usize)> {
        let conversation = self.conversation.as_ref()?;
        Some((self.line, conversation.lines.len()))
    }

    /// Whether it has yet to come to its end.
    pub(crate) fn plays(&self) -> bool {
        !matches!(self.state, StepsRunState::Ended | StepsRunState::Unspoken)
    }

    /// Whether the conversation it is in shows its answers: its last line is on show.
    fn choosing(&self) -> bool {
        self.conversation.as_ref().is_some_and(|conversation| {
            self.line + 1 >= conversation.lines.len() && !conversation.choices.is_empty()
        })
    }

    /// Whether it goes on as the game's time passes, with nothing asked of the designer.
    fn goes_on_alone(&self) -> bool {
        let waits = matches!(
            self.state,
            StepsRunState::Waiting { .. } | StepsRunState::Paused
        );
        waits || (self.endless && self.state == StepsRunState::Running)
    }

    /// Whether the world it played in goes on after its end, for what it led to to be seen.
    fn lingers(&self) -> bool {
        self.state == StepsRunState::Ended
    }

    /// What its world shows now, as whoever plays would see it.
    pub(crate) fn shown(&mut self) -> LiveShown {
        let about = self.owner.entity().unwrap_or(self.subject);
        self.mirror.shown(&mut self.world, (self.subject, about))
    }

    /// How a picture shows whoever plays and whom they play with.
    pub(crate) fn framed(&self) -> Option<Framed> {
        let who = [Some(self.subject), self.owner.entity()];
        let who: Vec<Entity> = who.into_iter().flatten().collect();
        Framed::of(&self.world, &who, &[])
    }

    /// The part of a building it goes on inside of.
    pub(crate) fn inside(&self) -> Option<HousedIn> {
        let at = self.world.get::<Position>(self.subject)?;
        let area = area::load(self.world.resource::<Content>(), self.area);
        let on = AreaReads::in_world(&self.world, area);
        on.housing_at(at.pos, Meters(0.0))
    }

    /// What it says of where it stands, in a line, where there is something to say.
    fn said(&self) -> Option<String> {
        match &self.state {
            StepsRunState::Unspoken => {
                Some("None of this is said: nobody can talk with someone hostile".to_owned())
            }
            StepsRunState::Waiting { left } => Some(format!("Waits {:.1} s", left.as_secs_f64())),
            _ => None,
        }
    }

    /// Lets `seconds` of the game's time pass.
    fn pass_time(&mut self, seconds: Seconds) {
        if !self.goes_on_alone() && !self.lingers() {
            return;
        }
        let tick = TICK_HZ.period().as_secs_f32();
        self.owed = (self.owed + seconds.0).min(MOST_OWED);
        while self.owed >= tick && (self.goes_on_alone() || self.lingers()) {
            self.owed -= tick;
            self.tick();
            if self.lingers() {
                continue;
            }
            self.read();
            if self.state == StepsRunState::Running && !self.endless {
                self.go();
            }
        }
        self.mirror.into = (self.owed / tick).clamp(0.0, 1.0);
    }

    /// The node of the last step it came to, as [`Traced::node_in`] says it.
    pub(crate) fn node_in(&self, file: Option<&str>) -> Option<String> {
        let content = self.world.resource::<Content>();
        self.traced.node_in(content, self.of.row, file)
    }

    pub(crate) fn traced(&self) -> &Traced {
        &self.traced
    }

    /// Whether whoever plays a skill is still on the way to using it: set out for it, or
    /// readying it.
    fn uses_skill(&self) -> bool {
        let meant = self.world.get::<ReachIntent>(self.subject);
        self.of.row.kind == SKILL_RUNNER
            && (meant.is_some_and(|meant| meant.skill().is_some())
                || self.world.get::<ReadyingSkill>(self.subject).is_some())
    }

    /// Goes on in the conversation as the game's key does: to its next line, and after the last
    /// out of one that asks nothing.
    fn next_line(&mut self) {
        let Some(conversation) = &self.conversation else {
            return;
        };
        if self.line + 1 < conversation.lines.len() {
            self.line += 1;
        } else if conversation.choices.is_empty() {
            self.leave();
            self.go();
        }
    }

    fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    fn tick(&mut self) {
        let tick = Seconds(TICK_HZ.period().as_secs_f32());
        self.clock.now = self.clock.now.after(tick);
        self.world.insert_resource(self.clock);
        self.mirror.ticks(&mut self.world);
        live::tick(&mut self.world);
    }

    pub fn go(&mut self) {
        for _ in 0..MAX_TICKS {
            self.tick();
            self.read();
            match self.state {
                StepsRunState::Running => {}
                _ => return,
            }
        }
        self.endless = true;
    }

    fn pick(&mut self, choice: usize) {
        if let Some(conversation) = &self.conversation {
            let step = conversation.step;
            let conn = self.conn;
            systems::from_client(
                &mut self.world,
                conn,
                ConversationRequest::Pick {
                    step,
                    choice: choice as u32,
                },
            );
        }
    }

    fn leave(&mut self) {
        if let Some(conversation) = &self.conversation {
            let step = conversation.step;
            let conn = self.conn;
            systems::from_client(&mut self.world, conn, ConversationRequest::Leave { step });
        }
    }

    fn read(&mut self) {
        self.traced.read(&self.world, self.of.row, self.owner);
        let notices: Vec<String> = {
            let messages = self
                .world
                .resource::<Messages<ToClient<NotificationSent>>>();
            let (conn, inputs) = (self.conn, &self.inputs);
            let content = self.world.resource::<Content>();
            self.cursor
                .read(messages)
                .filter(|message| message.client == conn)
                .map(|message| {
                    let text = &message.message.notification.text;
                    text.words(content, &inputs.key_names())
                })
                .collect()
        };
        self.notices.extend(notices);
        let shown = self
            .conversation
            .as_ref()
            .map(|conversation| conversation.step);
        self.conversation = self.world().get::<Conversation>(self.subject).cloned();
        if shown
            != self
                .conversation
                .as_ref()
                .map(|conversation| conversation.step)
        {
            self.line = 0;
        }
        if self.conversation.is_none() {
            self.typing = None;
        }
        let now = self.world().resource::<bevy::time::Time>().elapsed();
        let instances = self.world().resource::<Instances>();
        let live = instances.live_flows(self.owner);
        let pause = self.traced.flow.and_then(|key| instances.pause_of(key));
        self.state = if self.conversation.is_some() {
            StepsRunState::Dialogue
        } else {
            match pause {
                Some(Pause::Wait { until }) => StepsRunState::Waiting {
                    left: until.saturating_sub(now),
                },
                Some(Pause::NextTick { .. }) => StepsRunState::Running,
                Some(Pause::Dialogue) => StepsRunState::Dialogue,
                Some(Pause::Effect { .. }) => StepsRunState::Paused,
                None if live == 0 && !self.uses_skill() => StepsRunState::Ended,
                None => StepsRunState::Running,
            }
        };
    }
}

/// How the flows of a thing came through what it does, by the trace a world keeps of them.
#[derive(Default)]
pub(crate) struct Traced {
    /// How many steps of the trace were taken in.
    taken: usize,
    visited: Vec<TraceStep>,
    walks: Vec<NodeWalk>,
    flow: Option<FlowKey>,
}

impl Traced {
    /// Nothing yet, what `world` traced until now left out.
    fn from_now(world: &World) -> Traced {
        Traced {
            taken: world.resource::<FlowTrace>().steps.len(),
            ..Traced::default()
        }
    }

    /// Takes in what `world` traced since of the flows of `row`, which run there as `owner`.
    pub(crate) fn read(&mut self, world: &World, row: OwnerRow, owner: Owner) {
        let steps = &world.resource::<FlowTrace>().steps;
        let from = self.taken.min(steps.len());
        self.taken = steps.len();
        for step in steps[from..].iter().filter(|step| step.key.owner == owner) {
            self.flow = Some(step.key);
            self.walk_to(world.resource::<Content>(), row, step);
            self.visited.push(step.clone());
        }
    }

    /// The node of `row` the last step came to, by where it is written: of the last in `file`
    /// where one is named.
    pub(crate) fn node_in(
        &self,
        content: &Content,
        row: OwnerRow,
        file: Option<&str>,
    ) -> Option<String> {
        let lowered = content.built::<LoweredOwners>().of(row);
        let node = |step: &TraceStep| {
            let site = lowered.iter().find_map(|lowered| site_of(lowered, step))?;
            let here = file.is_none_or(|file| site.file == file);
            here.then(|| does::step_at(&site.pointer(content)))
                .flatten()
        };
        self.visited.iter().rev().find_map(node)
    }

    /// How each of the flows came through the nodes of `file`.
    pub(crate) fn walks_in(&self, file: &str) -> impl Iterator<Item = &NodeWalk> {
        self.walks.iter().filter(move |walk| walk.file == file)
    }

    /// Takes in that `row` came to `step`.
    fn walk_to(&mut self, content: &Content, row: OwnerRow, step: &TraceStep) {
        let lowered = content.built::<LoweredOwners>().of(row);
        let site = lowered.iter().find_map(|lowered| site_of(lowered, step));
        let Some((file, node)) = site.and_then(|site| {
            Some((
                site.file.clone(),
                does::node_around(&site.pointer(content))?,
            ))
        }) else {
            return;
        };
        let mut walks = self.walks.iter_mut();
        match walks.find(|walk| walk.flow == step.key && walk.file == file) {
            Some(walk) => walk.go_to(node),
            None => self.walks.push(NodeWalk {
                flow: step.key,
                file,
                at: node,
                steps: Vec::new(),
            }),
        }
    }
}

/// Where the node that `step` came to is written, among those of `lowered` and of the parts of
/// routines it runs.
fn site_of<'l>(lowered: &'l Lowered, step: &TraceStep) -> Option<&'l ScriptSite> {
    let own = lowered.sites.get(&step.node);
    own.filter(|_| lowered.label == step.procedure).or_else(|| {
        let mut nodes = lowered.nodes.values();
        nodes.find_map(|node| match node {
            Node::RunPart(part) => site_of(&part.callee, step),
            _ => None,
        })
    })
}
