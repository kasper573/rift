//! A test character's page: its level told by its experience, its quests with the moments it can be
//! set up for, and what it remembers.

use std::sync::Arc;

use engine::core::content::serial::json_of;
use engine::core::content::{Content, ContentFile, ContentId, FolderReader};
use engine::core::script::ValueType;
use engine::systems::area::{self, Area, Place};
use engine::systems::class::ClassDef;
use engine::systems::item::{ItemDef, ItemStack};
use engine::systems::memory::MemoryDef;
use engine::systems::player::snapshot::{MemoryValue, QuestState};
use engine::systems::player::test_character::{QuestMoment, TestCharacterDef};
use engine::systems::quest::{self, Objective, Parties, QuestDef, QuestId, QuestParty};
use engine::systems::skill::SkillDef;
use engine::systems::stat::StatKind;
use engine::{field, field_name};
use serde::Deserialize;
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::draft;
use ui::egui::{self, Ui};
use ui::field::{self as control, FieldRow};
use ui::find::Sought;
use ui::glyph::Mark;
use ui::input::{self, InputField, NumberField};
use ui::menu::SteadyPopup;
use ui::{controls, face, form, menu, panel, sheet};

use crate::app::Editor;
use crate::forms::{
    self, EntryTerms, FormChange, FormCx, PageTerms, Standing, name_in, name_of_thing,
};
use crate::play;
use crate::project::{ContentEdit, Project};
use crate::row_form;
use crate::schema::{self, SchemaKind};
use crate::views::look::{self, LookEdit};
use crate::views::{look_paste, spreadsheet};

/// The page of the test character at `key`, beside it as it stands in the world and its look.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, TestCharacterDef::TABLE, key);
    let Some(row) = super::read_beside::<TestCharacterDef>(editor, ui, key) else {
        return;
    };
    let mut character = (*row).clone();
    let mut edit = LookEdit::None;
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        row_form::preview::show(editor, ui, TestCharacterDef::TABLE, key);
        ui.add_space(12.0);
        let top = ui.cursor().min;
        sheet::section_with(ui, "Look", |ui| {
            look_paste::buttons(editor, ui, TestCharacterDef::TABLE, key);
        });
        look::tell::<TestCharacterDef>(editor, ui, key, top);
        edit = own_look(editor, ui, key, &mut character);
    });
    spreadsheet::ask_pasted(editor, ui, TestCharacterDef::TABLE);
    match edit {
        LookEdit::None => {}
        LookEdit::Changed => {
            let label = format!("Edit the look of {}", editor.name_of(key));
            editor.write_content_as(ContentEdit::new(label).merging(), key, &character);
        }
        LookEdit::Share => {
            if let Some(own) = character.look {
                look::share(
                    editor,
                    key,
                    own,
                    |character: &mut TestCharacterDef, shared| {
                        character.look = Some(shared);
                    },
                );
            }
        }
    }
}

/// The look of the character, or what gives it one of its own where it looks as its class does.
fn own_look(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    character: &mut TestCharacterDef,
) -> LookEdit {
    let Some(project) = editor.project.as_ref() else {
        return LookEdit::None;
    };
    let Some(own) = &mut character.look else {
        form::hint(ui, "It looks as its class does.");
        let first = || project.settings().ok()?.player.classes.first().copied();
        let class = character.class.or_else(first);
        if let Some(class) = class.and_then(|class| project.read_id(class))
            && controls::button(ui, "Give it its own look").clicked()
        {
            character.look = Some(class.look.clone());
            return LookEdit::Changed;
        }
        return LookEdit::None;
    };
    let edit = look::card(editor, ui, (TestCharacterDef::TABLE, key), own);
    if controls::button(ui, "Look as the class does").clicked() {
        character.look = None;
        return LookEdit::Changed;
    }
    edit
}

pub(crate) fn terms_of(project: &Project, character: &Value) -> PageTerms {
    let mut terms = PageTerms {
        drawn: vec![(field_name!(TestCharacterDef, xp), level)],
        tools: vec![(field_name!(TestCharacterDef, quests), set_up_for)],
        entries: vec![
            (
                field_name!(TestCharacterDef, quests),
                EntryTerms {
                    fresh: |_, _| on_it(),
                    draws: quest,
                },
            ),
            (
                field_name!(TestCharacterDef, memories),
                EntryTerms {
                    fresh: nothing_kept,
                    draws: memory,
                },
            ),
        ],
        ..PageTerms::default()
    };
    let start = project.settings().ok();
    let start = start.and_then(|settings| project.reader().to_json(&settings.start).ok());
    if let Some(start) = start {
        let at = field!(TestCharacterDef, start).to_owned();
        terms.begins.insert(at, start);
    }
    if let Some(said) = points_spent(project, character) {
        terms
            .said
            .insert(field_name!(TestCharacterDef, skills), said);
    }
    terms
}

/// What the sections of the page read beside the character itself.
struct Sheet {
    reader: Arc<FolderReader>,
}

impl Sheet {
    fn of(cx: &FormCx) -> Sheet {
        Sheet {
            reader: cx.project.reader(),
        }
    }

    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> String {
        self.reader.path_of(id).unwrap_or_default().to_owned()
    }

    fn read<Row: ContentFile>(&self, cx: &FormCx, id: ContentId<Row>) -> Option<Arc<Row>> {
        cx.project.read::<Row>(self.reader.path_of(id)?).ok()
    }

    /// The id the content loaded last gave a file, as the files stand now.
    fn now<Row: ContentFile>(
        &self,
        loaded: &Content,
        id: ContentId<Row>,
    ) -> Option<ContentId<Row>> {
        self.reader.id_of(id.path(loaded))
    }
}

/// The class of `character`, read from its fields: the first players are offered, where it names
/// none.
fn class_of(project: &Project, character: &Value) -> Option<Arc<ClassDef>> {
    let named = character.pointer(field!(TestCharacterDef, class));
    if let Some(path) = named.and_then(Value::as_str) {
        return project.read::<ClassDef>(path).ok();
    }
    let first = project.settings().ok()?.player.classes.first().copied()?;
    project.read_id(first)
}

/// The level of the character, which its experience sets: a level typed is the experience that
/// level begins at, and the experience under it takes one between two levels.
fn level(ui: &mut Ui, cx: &mut FormCx, character: &mut Map<String, Value>) -> FormChange {
    let at = field!(TestCharacterDef, xp);
    let held = character.get(&at[1..]).cloned();
    let xp = held.as_ref().and_then(Value::as_u64).unwrap_or_default() as u32;
    let class = class_of(cx.project, &Value::Object(character.clone()));
    let levels = class.as_ref().map_or(1, |class| class.xp.len() as u32);
    let reached = class.as_ref().map_or(1, |class| class.level_at(xp));
    let field = schema::property(cx.root, &at[1..]);
    let stands = match forms::stands_at(cx, field, held.as_ref(), at) {
        Standing::Set { .. } => Standing::Set { off: true },
        stands => stands,
    };
    let mut set = None;
    let refused = cx.wrong_at(at).map(str::to_owned);
    let top = ui.cursor().min;
    let shown = FieldRow {
        label: "Level",
        about: None,
        state: stands.state(),
        refused: refused.as_deref(),
        width: Some(LEVEL),
        room: cx.room,
    }
    .show(ui, |ui| {
        let mut typed = reached;
        let of = format!("of {levels}");
        let number = NumberField::new("level", &mut typed)
            .range(1..=levels)
            .unit(&of);
        if number.show(ui)
            && let Some(class) = &class
        {
            set = class.xp.get(typed.saturating_sub(1) as usize).copied();
        }
    });
    let next = class.as_ref().and_then(|class| {
        let next = class.xp.get(reached as usize)?;
        Some(format!("level {} begins at {next}", reached + 1))
    });
    control::under_box(ui, cx.room, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let mut typed = Value::from(xp);
            if forms::number_box(ui, cx, field, &mut typed, at).is_some() {
                set = Some(typed.as_u64().unwrap_or_default() as u32);
            }
            let words = match next {
                Some(next) => format!("experience · {next}"),
                None => "experience · the last level".to_owned(),
            };
            ui.label(face::small_faint(words));
        });
    });
    ui.add_space(4.0);
    let said = Some(reached.to_string());
    forms::tell_field(ui, cx, ("Level", &stands, at), said, top, shown.beside);
    match shown.beside.act {
        Some(control::FieldAct::BackToInherited) => cx.back_to_inherited(at),
        Some(control::FieldAct::TakeOff) => {
            character.remove(&at[1..]);
            return FormChange::at(at);
        }
        _ => {}
    }
    match set.filter(|set| *set != xp) {
        Some(set) => {
            character.insert(at[1..].to_owned(), Value::from(set));
            FormChange::at(at)
        }
        None => FormChange::default(),
    }
}

const LEVEL: f32 = 104.0;

/// How many of the points its class gives the character's skills cost.
fn points_spent(project: &Project, character: &Value) -> Option<String> {
    let reader = project.reader();
    let read = reader.row_from_json::<TestCharacterDef>(character).ok()?;
    let class = class_of(project, character)?;
    let granted = class.granted_points(read.xp).0;
    let spent: u32 = read
        .skills
        .iter()
        .filter_map(|(skill, rank)| Some(project.read_id(*skill)?.cost_to(*rank).0))
        .sum();
    let more = if spent > granted {
        ", more than its class gives at this level"
    } else {
        ""
    };
    Some(format!("{spent} of {granted} points spent{more}"))
}

fn on_it() -> Value {
    json_of(&QuestMoment::of(QuestState::Active)).unwrap_or_default()
}

/// The sides a quest can stand on, in their order.
const STANDINGS: [QuestState; 3] = [
    QuestState::Active,
    QuestState::Completed,
    QuestState::Failed,
];

/// Where the quest at `key` stands and, while the character is on it, how far its goals are.
fn quest(ui: &mut Ui, cx: &mut FormCx, key: &str, entry: &mut Value, path: &str) -> FormChange {
    let Ok(mut told) = QuestMoment::deserialize(&*entry) else {
        return FormChange::default();
    };
    let mut is = told.is;
    let words = |standing| standing_words(cx.root, standing);
    let mut changed = control::kind_of(ui, "Where it stands", &STANDINGS, words, &mut is).1;
    if changed {
        told = QuestMoment::of(is);
    }
    if told.is == QuestState::Active {
        let sheet = Sheet::of(cx);
        let id = sheet.reader.id_of::<QuestDef>(key);
        let goals = id
            .map(|id| objectives_of(cx, &sheet, id))
            .unwrap_or_default();
        for (index, goal) in goals.iter().enumerate() {
            ui.horizontal(|ui| {
                let mut done = told.progress.get(index).copied().unwrap_or(0);
                let of = format!("of {}", goal.max);
                let number = NumberField::new((path, index), &mut done)
                    .range(0..=goal.max)
                    .unit(&of);
                if number.width(GOAL).show(ui) {
                    told.progress.resize(goals.len(), 0);
                    told.progress[index] = done;
                    changed = true;
                }
                ui.add(egui::Label::new(face::small(&goal.label)).truncate());
            });
        }
    }
    match json_of(&told) {
        Ok(told) if changed => {
            *entry = told;
            FormChange::at(path)
        }
        _ => FormChange::default(),
    }
}

const GOAL: f32 = 96.0;

/// What a designer reads for a standing, as the schema of the character calls it.
fn standing_words(root: &Value, standing: QuestState) -> String {
    let word = json_of(&standing).unwrap_or_default();
    let word = word.as_str().unwrap_or_default();
    let quests = schema::property(root, &field!(TestCharacterDef, quests)[1..]);
    let SchemaKind::Map(told) = schema::kind(root, schema::non_null(root, quests)) else {
        return word.to_owned();
    };
    match schema::kind(root, told) {
        SchemaKind::Choice(shapes) => shapes
            .iter()
            .map(|shape| schema::called(root, shape, word))
            .find(|called| called != word)
            .unwrap_or_else(|| word.to_owned()),
        _ => schema::called(root, told, word),
    }
}

/// What takes a moment of a quest and gives the character what it has by then.
fn set_up_for(ui: &mut Ui, cx: &mut FormCx, character: &mut Map<String, Value>) -> FormChange {
    let mut picked = None;
    let button = controls::dropdown(ui, "Set up for…");
    egui::Popup::from_toggle_button_response(&button)
        .width(SETUPS.x)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_steady(|ui| picked = moments(ui, cx, character));
    let at = field!(TestCharacterDef, quests);
    let found = cx.ground_found(at);
    if picked.is_none() && found.is_none() {
        return FormChange::default();
    }
    let sheet = Sheet::of(cx);
    let parties = parties_of(cx);
    let (quest, moment, beside) = match picked {
        Some((quest, moment)) => {
            if let Some(home) = home_of(&sheet, &moment, parties.as_ref(), quest) {
                let spacing = home.area.bodies.spacing();
                cx.seek_ground(at, home.area, home.place.at, Some(spacing));
                let quest = sheet.path_of(quest);
                cx.state.sets_up_for = Some(SetUpMoment { quest, moment });
                return FormChange::default();
            }
            (quest, moment, None)
        }
        None => {
            let Some(SetUpMoment { quest, moment }) = cx.state.sets_up_for.take() else {
                return FormChange::default();
            };
            let Some(quest) = sheet.reader.id_of::<QuestDef>(&quest) else {
                return FormChange::default();
            };
            let home = home_of(&sheet, &moment, parties.as_ref(), quest);
            let beside = home.zip(found.flatten()).and_then(|(home, found)| {
                let (content, _) = parties.as_ref()?;
                let found = found.map(|along| (along * 10.0).round() / 10.0);
                Some(Place::ground(sheet.now(content, home.place.area)?, found))
            });
            (quest, moment, beside)
        }
    };
    let Ok(mut read) = sheet
        .reader
        .row_from_json::<TestCharacterDef>(&Value::Object(character.clone()))
    else {
        let waits = "it can be set up once it has what it needs".to_owned();
        cx.state.status.push(waits);
        return FormChange::default();
    };
    apply_moment(cx, &sheet, &mut read, quest, moment);
    if let Some(place) = beside {
        read.start = Some(place);
    }
    match sheet.reader.to_json(&read) {
        Ok(Value::Object(told)) => {
            *character = told;
            FormChange::at(at)
        }
        _ => FormChange::default(),
    }
}

/// Where the one a moment of a quest is with is at home.
struct PartyHome {
    place: Place,
    area: Arc<Area>,
}

fn home_of(
    sheet: &Sheet,
    moment: &Moment,
    parties: Option<&(Content, Parties)>,
    quest: QuestId,
) -> Option<PartyHome> {
    let place = moment.party(sheet, parties, quest)?.at?;
    let (content, _) = parties?;
    let area = area::loaded(content, place.area)?.clone();
    Some(PartyHome { place, area })
}

const SETUPS: egui::Vec2 = egui::vec2(340.0, 420.0);

fn parties_of(cx: &FormCx) -> Option<(Content, Parties)> {
    let content = cx.content.as_ref()?;
    let parties = quest::parties(content)?.clone();
    Some((content.clone(), parties))
}

/// The quests found by typing, those of the character first, each with its moments: what was
/// picked.
fn moments(ui: &mut Ui, cx: &FormCx, character: &Map<String, Value>) -> Option<(QuestId, Moment)> {
    let id = ui.id().with("moments");
    if menu::opened_afresh(ui, id) {
        draft::clear_draft(ui, id);
    }
    let mut typed = draft::draft_of(ui, id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Find a quest");
    if search.changed() {
        draft::set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &search);
    let sheet = Sheet::of(cx);
    let own = character
        .get(&field!(TestCharacterDef, quests)[1..])
        .and_then(Value::as_object);
    let named: Vec<(String, String)> = (sheet.reader.paths_of::<QuestDef>().iter())
        .map(|path| (path.clone(), name_in(cx.project, QuestDef::TABLE, path)))
        .collect();
    let found = Sought::of(&typed).best_first(named.iter().map(|(_, name)| name.as_str()));
    let mut quests: Vec<(String, String)> = found
        .into_iter()
        .map(|place| named[place].clone())
        .collect();
    quests.sort_by_key(|(path, _)| !own.is_some_and(|own| own.contains_key(path)));
    if quests.is_empty() {
        form::hint(ui, "No quest is called that");
        return None;
    }
    let parties = parties_of(cx);
    let mut picked = None;
    ui::menu::list(SETUPS.y).show(ui, |ui| {
        for (path, name) in &quests {
            let Some(quest) = sheet.reader.id_of::<QuestDef>(path) else {
                continue;
            };
            sheet::section(ui, name);
            for moment in Moment::all(cx, &sheet, quest) {
                let party = moment.party(&sheet, parties.as_ref(), quest);
                let hint = moment.hint(cx, &sheet, quest, party);
                if ui::menu::line(ui, &moment.label(), &hint, false).clicked() {
                    picked = Some((quest, moment));
                }
            }
        }
    });
    if picked.is_some() {
        ui.close();
    }
    picked
}

fn kind_of_memory(cx: &FormCx, key: &str) -> ValueType {
    let memory = cx.project.read::<MemoryDef>(key);
    memory.map_or(ValueType::Boolean, |memory| memory.holds.value_type())
}

/// What a memory is given first: a memory of yes or no is one the character has.
fn nothing_kept(cx: &FormCx, key: &str) -> Value {
    json_of(&match kind_of_memory(cx, key) {
        ValueType::Boolean => MemoryValue::Bool(true),
        ValueType::Text => MemoryValue::Text(String::new()),
        ValueType::Integer => MemoryValue::Int(1),
        _ => MemoryValue::Num(1.0),
    })
    .unwrap_or_default()
}

/// What the character remembers under the memory at `key`, as that memory holds it.
fn memory(ui: &mut Ui, cx: &mut FormCx, key: &str, entry: &mut Value, path: &str) -> FormChange {
    let held = MemoryValue::deserialize(&*entry).ok();
    let set = match kind_of_memory(cx, key) {
        ValueType::Boolean => {
            let on = matches!(held, Some(MemoryValue::Bool(true)));
            let (_, pressed) = control::yes_or_no(ui, "What it remembers", Some(on));
            pressed.map(MemoryValue::Bool)
        }
        ValueType::Text => {
            let text = match &held {
                Some(MemoryValue::Text(text)) => text.as_str(),
                _ => "",
            };
            let id = ui.id().with(path);
            draft::drafted(ui, id, text, |ui, draft| {
                InputField::new(draft).width(MEMORY).show(ui)
            })
            .map(MemoryValue::Text)
        }
        ValueType::Integer => {
            let mut count = match held {
                Some(MemoryValue::Int(count)) => count,
                Some(MemoryValue::Num(number)) => number as i64,
                _ => 0,
            };
            let typed = NumberField::new(path, &mut count).width(MEMORY).show(ui);
            typed.then_some(MemoryValue::Int(count))
        }
        _ => {
            let mut number = match held {
                Some(MemoryValue::Int(count)) => count as f64,
                Some(MemoryValue::Num(number)) => number,
                _ => 0.0,
            };
            let typed = NumberField::new(path, &mut number).width(MEMORY).show(ui);
            typed.then_some(MemoryValue::Num(number))
        }
    };
    match set.and_then(|set| json_of(&set).ok()) {
        Some(set) if set != *entry => {
            *entry = set;
            FormChange::at(path)
        }
        _ => FormChange::default(),
    }
}

const MEMORY: f32 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq, VariantArray)]
pub enum QuestStanding {
    NotTaken,
    Active,
    Completed,
    Failed,
}

impl QuestStanding {
    pub fn label(self) -> &'static str {
        match self {
            QuestStanding::NotTaken => "not taken",
            QuestStanding::Active => "in progress",
            QuestStanding::Completed => "completed",
            QuestStanding::Failed => "failed",
        }
    }

    fn state(self) -> Option<QuestState> {
        match self {
            QuestStanding::NotTaken => None,
            QuestStanding::Active => Some(QuestState::Active),
            QuestStanding::Completed => Some(QuestState::Completed),
            QuestStanding::Failed => Some(QuestState::Failed),
        }
    }
}

struct ObjectiveLine {
    label: String,
    subject: String,
    held: Option<ContentId<ItemDef>>,
    max: u32,
}

fn objectives_of(cx: &FormCx, sheet: &Sheet, quest: QuestId) -> Vec<ObjectiveLine> {
    let Some(def) = sheet.read(cx, quest) else {
        return Vec::new();
    };
    def.objectives()
        .map(|objective| match objective {
            Objective::Bring { item, count, .. } => {
                let name = name_of_thing(cx.project, &sheet.path_of(*item));
                ObjectiveLine {
                    label: format!("hold {name}"),
                    subject: name,
                    held: Some(*item),
                    max: *count,
                }
            }
            Objective::Defeat { npc, count } => {
                let npc = name_of_thing(cx.project, &sheet.path_of(*npc));
                ObjectiveLine {
                    label: format!("defeat {npc}"),
                    subject: npc,
                    held: None,
                    max: *count,
                }
            }
            Objective::Task { label, .. } | Objective::Decide { label, .. } => ObjectiveLine {
                label: label.to_string(),
                subject: label.to_string(),
                held: None,
                max: 1,
            },
            Objective::Deliver { item } => {
                let item = name_of_thing(cx.project, &sheet.path_of(*item));
                ObjectiveLine {
                    label: format!("deliver {item}"),
                    subject: item,
                    held: None,
                    max: 1,
                }
            }
        })
        .collect()
}

fn set_standing(character: &mut TestCharacterDef, quest: QuestId, standing: QuestStanding) {
    match standing.state() {
        Some(state) => character.quests.insert(quest, QuestMoment::of(state)),
        None => character.quests.remove(&quest),
    };
}

/// A moment of the quest at a path that a test character is to be set up for.
pub(crate) struct SetUpMoment {
    quest: String,
    moment: Moment,
}

#[derive(Clone, PartialEq, Eq)]
enum Moment {
    JustOffered,
    ObjectivesMet,
    Decided(String),
    ReadyToHandIn,
    Completed,
    Failed,
}

impl Moment {
    fn all(cx: &FormCx, sheet: &Sheet, quest: QuestId) -> Vec<Moment> {
        let mut moments = vec![Moment::JustOffered, Moment::ObjectivesMet];
        if let Some(def) = sheet.read(cx, quest) {
            for objective in def.objectives() {
                if let Objective::Decide { paths, .. } = objective {
                    moments.extend(
                        paths
                            .iter()
                            .map(|path| Moment::Decided(path.saved().to_owned())),
                    );
                }
            }
        }
        moments.extend([Moment::ReadyToHandIn, Moment::Completed, Moment::Failed]);
        moments
    }

    fn label(&self) -> String {
        match self {
            Moment::JustOffered => "just offered".to_owned(),
            Moment::ObjectivesMet => "objectives met".to_owned(),
            Moment::Decided(choice) => format!("decided: {choice}"),
            Moment::ReadyToHandIn => "ready to hand in".to_owned(),
            Moment::Completed => "completed".to_owned(),
            Moment::Failed => "failed".to_owned(),
        }
    }

    /// Whom the character stands beside at this moment: who offers the quest before it is taken,
    /// who takes it once it is ready to hand in.
    fn party<'p>(
        &self,
        sheet: &Sheet,
        parties: Option<&'p (Content, Parties)>,
        quest: QuestId,
    ) -> Option<&'p QuestParty> {
        let (content, parties) = parties?;
        let quest = content.by_path::<QuestDef>(&sheet.path_of(quest))?;
        match self {
            Moment::JustOffered => parties.giver(quest),
            Moment::ReadyToHandIn | Moment::Decided(_) => parties.turn_in(quest),
            Moment::ObjectivesMet | Moment::Completed | Moment::Failed => None,
        }
    }

    fn hint(
        &self,
        cx: &FormCx,
        sheet: &Sheet,
        quest: QuestId,
        party: Option<&QuestParty>,
    ) -> String {
        let by = party
            .filter(|party| party.at.is_some())
            .map(|party| format!("standing by {}", party.name))
            .unwrap_or_else(|| "at its start".to_owned());
        let done: Vec<String> = objectives_of(cx, sheet, quest)
            .iter()
            .filter(|objective| objective.max > 0)
            .map(|objective| format!("{} {}", objective.max, objective.subject))
            .collect();
        match self {
            Moment::JustOffered => format!("{by}, quest not taken"),
            Moment::ObjectivesMet => {
                if done.is_empty() {
                    "taken, every goal done".to_owned()
                } else {
                    format!("taken, {} done", done.join(", "))
                }
            }
            Moment::Decided(choice) => format!("every goal done, {choice} chosen"),
            Moment::ReadyToHandIn => format!("every goal done, {by}"),
            Moment::Completed => "done and rewarded".to_owned(),
            Moment::Failed => "failed, in the log as such".to_owned(),
        }
    }
}

fn apply_moment(
    cx: &FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
    quest: QuestId,
    moment: Moment,
) {
    let objectives = objectives_of(cx, sheet, quest);
    match &moment {
        Moment::JustOffered => set_standing(character, quest, QuestStanding::NotTaken),
        Moment::ObjectivesMet | Moment::ReadyToHandIn | Moment::Decided(_) => {
            set_standing(character, quest, QuestStanding::Active);
            if let Some(entry) = character.quests.get_mut(&quest) {
                entry.progress = objectives.iter().map(|objective| objective.max).collect();
                if let Moment::Decided(choice) = &moment {
                    entry.decided = Some(choice.clone());
                }
            }
            for objective in &objectives {
                if let Some(item) = objective.held {
                    give(character, item, objective.max);
                }
            }
        }
        Moment::Completed => set_standing(character, quest, QuestStanding::Completed),
        Moment::Failed => set_standing(character, quest, QuestStanding::Failed),
    }
}

fn give(character: &mut TestCharacterDef, item: ContentId<ItemDef>, count: u32) {
    match character.bag.iter_mut().find(|stack| stack.item == item) {
        Some(stack) => stack.count = stack.count.max(count),
        None => character.bag.push(ItemStack::new(item, count)),
    }
}

pub(crate) fn preview_extras(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let (Some(Ok(character)), Some(reader), Some(project)) = (
        editor.read::<TestCharacterDef>(key),
        editor.reader(),
        editor.project.as_ref(),
    ) else {
        return;
    };
    let Ok(settings) = project.settings() else {
        return;
    };
    let read = |path: Option<&str>| project.read::<ClassDef>(path?).ok();
    let first = settings.player.classes.first().copied();
    let class = character.class.or(first);
    let class = read(class.and_then(|class| reader.path_of(class)));
    let xp = character.xp;
    let level = class.as_ref().map_or(0, |class| class.level_at(xp));
    let needs = class.as_ref().map_or(&[][..], |class| class.xp.as_slice());
    let next = needs
        .iter()
        .find(|need| **need > xp)
        .map(|need| format!(" · {xp} of {need} experience to level {}", level + 1))
        .unwrap_or_else(|| format!(" · {xp} experience · the last level"));
    let from_class: f32 = class.as_ref().map_or(0.0, |class| {
        let stats = class.stats_at(xp);
        let most = stats.filter(|stat| stat.kind == StatKind::MaxHealth);
        most.map(|stat| stat.value).sum()
    });
    let health = character
        .stats
        .0
        .get(&StatKind::MaxHealth)
        .copied()
        .unwrap_or(settings.player.stats.get(StatKind::MaxHealth) + from_class);
    let name_of = |area| name_of_thing(project, reader.path_of(area).unwrap_or_default());
    let starts = match character.start {
        Some(place) => {
            format!("{} · {}, {}", name_of(place.area), place.at.x, place.at.y)
        }
        None => format!("{} · the game's start", name_of(settings.start.area)),
    };
    form::kv_text(ui, "level", format!("{level}{next}"));
    let granted = class.as_ref().map_or(0, |class| class.granted_points(xp).0);
    let spent: u32 = character
        .skills
        .iter()
        .filter_map(|(skill, rank)| {
            let skill = project.read::<SkillDef>(reader.path_of(*skill)?).ok()?;
            Some(skill.cost_to(*rank).0)
        })
        .sum();
    form::kv_text(
        ui,
        "skill points",
        format!(
            "{spent} spent of {granted} · {} left",
            granted.saturating_sub(spent)
        ),
    );
    form::kv_text(ui, "health", format!("{} of {}", health, health));
    form::kv_text(ui, "starts", starts);
    controls::check(
        ui,
        &mut editor.views.preview.show_equipment,
        "Show equipment",
    )
    .on_hover_text("Show the preview in what the character wears and holds");
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let play = play::plays(editor, ui, |ui| {
            controls::marked_primary(ui, Mark::Play, format!("Play as {}", character.name))
        });
        if play.clicked() {
            play::play_as(editor, Some(key.to_owned()), None);
        }
    });
}
