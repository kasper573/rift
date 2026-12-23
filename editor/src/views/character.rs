use std::sync::Arc;
use ui::chip;
use ui::egui;
use ui::face;

use crate::views::navigation::PX_PER_METER;
use ui::draft;
use ui::form;
use ui::menu;
use ui::paint;
use ui::panel;
use ui::sheet;
use ui::theme;

use engine::core::content::{Content, ContentFile, ContentId, FolderReader, fields_file};
use engine::core::math::Pos;
use engine::core::script::Scripts;
use engine::core::script::ValueType;
use engine::core::units::{MeterPos, Meters};
use engine::field;
use engine::systems::area::Place;
use engine::systems::area::{self, AreaDef};
use engine::systems::class::ClassDef;
use engine::systems::item::{ItemDef, ItemStack};
use engine::systems::memory::MemoryDef;
use engine::systems::player::snapshot::{MemoryValue, QuestState};
use engine::systems::player::test_character::{OnBar, QuestMoment, TestCharacterDef};
use engine::systems::quest::{
    Objective, Parties, QuestDef, QuestId, QuestLog, QuestModule, QuestParty, QuestResult,
};
use engine::systems::skill::{Rank, SkillDef, SkillId};
use engine::systems::stat::StatKind;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, VariantArray};
use ui::controls;
use ui::egui::{Align, Layout, Ui, Vec2};
use ui::glyph::Mark;

use crate::app::{Editor, PlacePick};
use crate::forms::{self, FormChange, FormCx};
use crate::project::{ContentEdit, Project};
use crate::row_form;
use crate::tabs::{EditorPage, file_title, shown_path};
use crate::thing_menu::{self, ThingAction};
use crate::thumbs::areas::AreaThumbnails;
use crate::views::EditorViews;
use crate::views::look::{self, LookEdit};
use crate::{picker, play, stage};
use ui::input::{InputField, NumberField};

const NAV: f32 = 150.0;
const COLUMN: f32 = 300.0;
const MAP: Vec2 = Vec2::new(272.0, 96.0);
const MEMORY_WIDTH: f32 = 140.0;
const HOTBAR_COLUMN: f32 = 440.0;

#[derive(Default)]
pub struct CharacterView {
    pub section: CharacterSection,
    pub more_quests: bool,
    pub more_memories: bool,
}

#[derive(
    Clone, Copy, PartialEq, Eq, Default, Debug, Deserialize, Serialize, VariantArray, AsRefStr,
)]
#[serde(rename_all = "snake_case")]
pub enum CharacterSection {
    #[default]
    Identity,
    Appearance,
    Stats,
    Bag,
    Equipment,
    Skills,
    Hotbar,
    #[serde(rename = "masteries")]
    #[strum(serialize = "Recipe masteries")]
    RecipeMasteries,
    Statuses,
    Start,
    #[serde(rename = "areas")]
    #[strum(serialize = "Areas known")]
    AreasKnown,
    Quests,
    Memories,
}

impl CharacterSection {
    fn page(self) -> (&'static [CharacterSection], &'static [CharacterSection]) {
        match self {
            CharacterSection::Identity
            | CharacterSection::Bag
            | CharacterSection::Equipment
            | CharacterSection::Start => (
                &[CharacterSection::Bag, CharacterSection::Equipment],
                &[CharacterSection::Identity, CharacterSection::Start],
            ),
            CharacterSection::Appearance => (&[CharacterSection::Appearance], &[]),
            CharacterSection::Stats | CharacterSection::AreasKnown | CharacterSection::Statuses => {
                (
                    &[CharacterSection::Stats, CharacterSection::Statuses],
                    &[CharacterSection::AreasKnown],
                )
            }
            CharacterSection::Skills
            | CharacterSection::Hotbar
            | CharacterSection::RecipeMasteries => (
                &[CharacterSection::Skills],
                &[CharacterSection::Hotbar, CharacterSection::RecipeMasteries],
            ),
            CharacterSection::Quests | CharacterSection::Memories => {
                (&[CharacterSection::Quests], &[CharacterSection::Memories])
            }
        }
    }
}

/// What a section of the character editor reads beside the character itself.
struct Sheet<'a> {
    reader: &'a FolderReader,
    key: &'a str,
}

impl Sheet<'_> {
    fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> String {
        self.reader.path_of(id).unwrap_or_default().to_owned()
    }

    fn read<Row: ContentFile>(&self, cx: &FormCx, id: ContentId<Row>) -> Option<Arc<Row>> {
        cx.project.read::<Row>(self.reader.path_of(id)?).ok()
    }

    /// The class of `character`: the first players are offered, where it names none.
    fn class(&self, cx: &FormCx, character: &TestCharacterDef) -> Option<Arc<ClassDef>> {
        let first = || cx.project.settings().ok()?.player.classes.first().copied();
        self.read(cx, character.class.or_else(first)?)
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

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let (Some(character), Some(reader)) = (
        super::read_shown::<TestCharacterDef>(editor, ui, key),
        editor.reader(),
    ) else {
        return;
    };
    let mut character = (*character).clone();
    let sheet = Sheet {
        reader: &reader,
        key,
    };
    let shapes = editor.shapes;
    let root = shapes.shape_of(TestCharacterDef::TABLE);
    let section = editor.views.character.section;
    let characters = reader.paths_of::<TestCharacterDef>().to_vec();
    let mut switch: Option<String> = None;
    let mut changed = FormChange::default();
    let mut look = LookEdit::None;
    let mut label = String::new();
    let mut actions = Vec::new();
    let mut pick: Option<PlacePick> = None;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(NAV);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    theme::faint(shown_path(key).to_uppercase())
                        .monospace()
                        .size(11.5),
                );
                menu::button(ui, theme::faint("other…"), |ui| {
                    for other in &characters {
                        if ui
                            .selectable_label(
                                other == key,
                                face::mono(shown_path(other)).size(12.5),
                            )
                            .clicked()
                        {
                            switch = Some(other.clone());
                            ui.close();
                        }
                    }
                });
            });
            ui.add_space(6.0);
            for &candidate in CharacterSection::VARIANTS {
                let selected = candidate == section;
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(NAV, 26.0), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        selected,
                        candidate.as_ref(),
                    )
                });
                if selected {
                    paint::row_wash(ui.painter(), rect);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, 4.0, theme::RAISED);
                }
                ui.painter().text(
                    rect.left_center() + egui::vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    candidate.as_ref(),
                    egui::FontId::proportional(13.5),
                    if selected { theme::TEXT } else { theme::MUTED },
                );
                if response.clicked() {
                    editor.views.character.section = candidate;
                }
            }
        });
        ui.add_space(14.0);
        let preview_width = stage::preview_width(ui.available_width() / 3.0);
        let middle = ui.available_width() - preview_width - 16.0;
        let columns = if middle >= 2.0 * (COLUMN + 32.0) {
            egui::Layout::left_to_right(egui::Align::Min)
        } else {
            egui::Layout::top_down(egui::Align::Min)
        };
        ui.vertical(|ui| {
            ui.set_width(middle);
            let Editor {
                project,
                form,
                shapes,
                views,
                ..
            } = editor;
            let project = project.as_ref().expect("a project");
            let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
                .editing(TestCharacterDef::TABLE, Some(key));
            let character = &mut character;
            ui.push_id(("character", key), |ui| {
                if section == CharacterSection::Appearance {
                    changed |= appearance(ui, project, &sheet, character, views, &mut look);
                    return;
                }
                let (left, right) = section.page();
                ui.with_layout(columns, |ui| {
                    for column in [left, right] {
                        ui.vertical(|ui| {
                            ui.set_width(COLUMN + 16.0);
                            ui.set_max_width(COLUMN + 16.0);
                            for card in column {
                                let result = match card {
                                    CharacterSection::Identity => {
                                        identity(ui, &mut cx, &sheet, character)
                                    }
                                    CharacterSection::Appearance => FormChange::default(),
                                    CharacterSection::Stats => section_of(
                                        ui,
                                        &mut cx,
                                        "Stats",
                                        &mut character.stats,
                                        field!(TestCharacterDef, stats),
                                    ),
                                    CharacterSection::Bag => bag(ui, &mut cx, &sheet, character),
                                    CharacterSection::Equipment => {
                                        equipment(ui, &mut cx, &sheet, character)
                                    }
                                    CharacterSection::Skills => {
                                        skills(ui, &mut cx, &sheet, character)
                                    }
                                    CharacterSection::Hotbar => hotbar(ui, &mut cx, character),
                                    CharacterSection::Start => start(
                                        ui,
                                        &mut cx,
                                        &sheet,
                                        character,
                                        &mut views.areas,
                                        &mut pick,
                                    ),
                                    CharacterSection::AreasKnown => {
                                        areas_known(ui, &sheet, character)
                                    }
                                    CharacterSection::Quests => quests(
                                        ui,
                                        &mut cx,
                                        &sheet,
                                        character,
                                        &mut views.character,
                                        &mut label,
                                    ),
                                    CharacterSection::Memories => memories(
                                        ui,
                                        &mut cx,
                                        &sheet,
                                        character,
                                        &mut views.character,
                                    ),
                                    CharacterSection::RecipeMasteries => section_of(
                                        ui,
                                        &mut cx,
                                        "Recipe masteries",
                                        &mut character.recipes,
                                        field!(TestCharacterDef, recipes),
                                    ),
                                    CharacterSection::Statuses => section_of(
                                        ui,
                                        &mut cx,
                                        "Statuses",
                                        &mut character.statuses,
                                        field!(TestCharacterDef, statuses),
                                    ),
                                };
                                changed |= result;
                                ui.add_space(8.0);
                            }
                        });
                        ui.add_space(16.0);
                    }
                });
            });
        });
        ui.vertical(|ui| {
            ui.set_width(preview_width);
            crate::shell::preview_heading(ui);
            row_form::preview::show(editor, ui, TestCharacterDef::TABLE, key);
        });
    });
    editor.foot.left.push(format!(
        "test character {} › {}",
        shown_path(key),
        section.as_ref().to_lowercase()
    ));
    editor.foot.left.push(match section {
        CharacterSection::Quests => {
            "Set up for… fills bag, counts, memories and start in one step".to_owned()
        }
        CharacterSection::Start => {
            "the start is where Play puts the character; Play here overrides it once".to_owned()
        }
        CharacterSection::Bag => "counts stop at each item's stack size".to_owned(),
        CharacterSection::Skills => {
            "ranks must fit the points the class grants at this xp".to_owned()
        }
        CharacterSection::Hotbar => "in slot order, each a known skill or a held item".to_owned(),
        _ => "what a section leaves out is as a new character of the class has it".to_owned(),
    });
    if let Some(request) = pick {
        if let Some(area) = request.area.clone() {
            editor.open_page(EditorPage::Area { key: area });
        }
        editor.pick = Some(request);
    }
    if look == LookEdit::Share
        && let Some(own) = character.look.take()
    {
        look::share(
            editor,
            key,
            own,
            |character: &mut TestCharacterDef, shared| {
                character.look = Some(shared);
            },
        );
    } else if let Some(what) = changed.0 {
        if label.is_empty() {
            label = format!("Edit {} {}", shown_path(key), what.trim_start_matches('/'));
        }
        // A drag edits a field every frame; those frames are one step to undo.
        editor.write_content_as(ContentEdit::new(label).merging(), key, &character);
    }
    for action in actions {
        row_form::act(editor, action, TestCharacterDef::TABLE, key);
    }
    if let Some(other) = switch {
        editor.open_row(TestCharacterDef::TABLE, &other);
    }
}

fn identity(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
) -> FormChange {
    let mut changed = FormChange::default();
    let level = level_of(cx, sheet, character);
    card(ui, "Identity", |ui| {
        form::kv(ui, "name", |ui| {
            changed |= forms::of_type(ui, cx, &mut character.name, field!(TestCharacterDef, name));
        });
        form::kv(ui, "class", |ui| {
            let path = field!(TestCharacterDef, class);
            if picker::maybe_content(ui, cx, &mut character.class, path) {
                changed = FormChange::at(path);
            }
        });
        form::kv(ui, "xp", |ui| {
            let level = format!("level {level}");
            if NumberField::new(&mut character.xp).unit(&level).show(ui) {
                changed = FormChange::at(field!(TestCharacterDef, xp));
            }
        });
    });
    changed
}

/// What the character looks like without its gear, in the model editor, and whether the preview
/// shows the gear on.
fn appearance(
    ui: &mut Ui,
    project: &Project,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
    views: &mut EditorViews,
    edit: &mut LookEdit,
) -> FormChange {
    ui.horizontal(|ui| {
        sheet::section(ui, "Appearance");
        ui.add_space(12.0);
        controls::check(ui, &mut views.preview.show_equipment, "Show equipment")
            .on_hover_text("Show the preview in what the character wears and holds");
    });
    let Some(own) = &mut character.look else {
        let class = character.class.or_else(|| {
            let settings = project.settings().ok()?;
            settings.player.classes.first().copied()
        });
        let class = class.and_then(|class| {
            let path = sheet.reader.path_of(class)?;
            project.read::<ClassDef>(path).ok()
        });
        form::hint(ui, "It looks as its class does.");
        if let Some(class) = class
            && controls::button(ui, "Give it its own look").clicked()
        {
            character.look = Some(class.look.clone());
            return FormChange::at(field!(TestCharacterDef, look));
        }
        return FormChange::default();
    };
    *edit = look::card(ui, &mut views.look, project, sheet.key, own, None);
    let mut changed = *edit == LookEdit::Changed;
    if controls::button(ui, "Look as the class does").clicked() {
        character.look = None;
        changed = true;
    }
    if changed {
        FormChange::at(field!(TestCharacterDef, look))
    } else {
        FormChange::default()
    }
}

/// A card of the form of one part of the character, drawn from its type.
fn section_of<T>(ui: &mut Ui, cx: &mut FormCx, title: &str, part: &mut T, path: &str) -> FormChange
where
    T: schemars::JsonSchema + serde::Serialize + serde::de::DeserializeOwned + 'static,
{
    let mut changed = FormChange::default();
    card(ui, title, |ui| {
        changed = forms::of_type(ui, cx, part, path);
    });
    changed
}

fn bag(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
) -> FormChange {
    let mut changed = FormChange::default();
    let first_item = sheet
        .reader
        .paths_of::<ItemDef>()
        .first()
        .and_then(|item| sheet.reader.id_of::<ItemDef>(item));
    let mut remove = None;
    card(ui, "Bag", |ui| {
        for (index, stack) in character.bag.iter_mut().enumerate() {
            let path = format!("{}/{index}", field!(TestCharacterDef, bag));
            ui.horizontal(|ui| {
                if controls::remove(ui, "Remove").clicked() {
                    remove = Some(index);
                }
                let mut picked = false;
                ui.scope(|ui| {
                    ui.set_width(200.0);
                    let item = format!("{path}{}", field!(ItemStack, item));
                    picked = picker::content(ui, cx, &mut stack.item, &item);
                });
                let cap = sheet
                    .read(cx, stack.item)
                    .map_or(1, |item| item.stack_max());
                if picked {
                    stack.count = stack.count.clamp(1, cap);
                    changed = FormChange::at(&path);
                }
                let of = format!("/{cap}");
                if NumberField::new(&mut stack.count)
                    .range(1..=cap)
                    .unit(&of)
                    .show(ui)
                {
                    changed = FormChange::at(&path);
                }
            });
        }
        if character.bag.is_empty() {
            ui.label(theme::muted("empty").size(13.0));
        }
        if controls::button(ui, "+ item").clicked()
            && let Some(item) = first_item
        {
            character.bag.push(ItemStack::new(item, 1));
            changed = FormChange::at(field!(TestCharacterDef, bag));
        }
    });
    if let Some(index) = remove {
        character.bag.remove(index);
        changed = FormChange::at(field!(TestCharacterDef, bag));
    }
    changed
}

fn equipment(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
) -> FormChange {
    let mut changed = FormChange::default();
    let wearable: Vec<String> = sheet
        .reader
        .paths_of::<ItemDef>()
        .iter()
        .filter(|item| {
            cx.project
                .read::<ItemDef>(item)
                .is_ok_and(|item| item.category.equipment().is_some())
        })
        .cloned()
        .collect();
    let path = field!(TestCharacterDef, wears);
    let of_class = character.wears.is_none();
    let mut wears = character.wears.clone().unwrap_or_else(|| {
        let class = sheet.class(cx, character);
        class.map_or_else(Vec::new, |class| class.starting_items.clone())
    });
    let mut remove = None;
    let mut edited = false;
    card(ui, "Equipment", |ui| {
        if of_class {
            ui.label(theme::faint("what its class starts with").size(12.0));
        } else if controls::button(ui, "Wear what the class starts with").clicked() {
            character.wears = None;
            changed = FormChange::at(path);
            return;
        }
        for (index, worn) in wears.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                if controls::remove(ui, "Take off").clicked() {
                    remove = Some(index);
                }
                let current = sheet.path_of(*worn);
                let mut picked = current.clone();
                controls::combo(("equipped", index))
                    .width(ui.available_width() - 8.0)
                    .selected_text(face::mono(shown_path(&current)).size(13.0))
                    .show_ui(ui, |ui| {
                        for item in &wearable {
                            ui.selectable_value(&mut picked, item.clone(), shown_path(item));
                        }
                    });
                if picked != current
                    && let Some(item) = sheet.reader.id_of::<ItemDef>(&picked)
                {
                    *worn = item;
                    edited = true;
                }
            });
        }
        if wears.is_empty() {
            ui.label(theme::muted("nothing worn").size(13.0));
        }
        if let Some(first) = wearable.first()
            && controls::button(ui, "+ item").clicked()
            && let Some(item) = sheet.reader.id_of::<ItemDef>(first)
        {
            wears.push(item);
            edited = true;
        }
        ui.label(
            theme::faint("put on in order, each where equipping puts it: held items by their stance's hand, worn items in their slot")
                .size(12.0),
        );
    });
    if let Some(index) = remove {
        wears.remove(index);
        edited = true;
    }
    if edited {
        character.wears = Some(wears);
        changed = FormChange::at(path);
    }
    changed
}

fn skills(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
) -> FormChange {
    let mut changed = FormChange::default();
    let class = sheet.class(cx, character);
    let taught: Vec<SkillId> = class.as_ref().map_or_else(Vec::new, |class| {
        class.tree.0.iter().map(|node| node.skill).collect()
    });
    let granted = class
        .as_ref()
        .map_or(0, |class| class.granted_points(character.xp).0);
    let path = field!(TestCharacterDef, skills);
    let open: Vec<SkillId> = taught
        .iter()
        .filter(|skill| !character.skills.contains_key(skill))
        .copied()
        .collect();
    let mut remove = None;
    let mut swap = None;
    let mut spent = 0;
    card(ui, "Skills", |ui| {
        for (&learned, rank) in &mut character.skills {
            let skill = sheet.read(cx, learned);
            let ranks = skill.as_ref().map_or(1, |skill| skill.rank_count());
            spent += skill.as_ref().map_or(0, |skill| skill.cost_to(*rank).0);
            let shown = sheet.path_of(learned);
            ui.horizontal(|ui| {
                if controls::remove(ui, "Forget").clicked() {
                    remove = Some(learned);
                }
                controls::combo(("learned", &shown))
                    .width(170.0)
                    .selected_text(face::mono(shown_path(&shown)).size(13.0))
                    .show_ui(ui, |ui| {
                        for &other in &open {
                            let other_path = sheet.path_of(other);
                            if ui
                                .selectable_label(false, shown_path(&other_path))
                                .clicked()
                            {
                                swap = Some((learned, other));
                            }
                        }
                    });
                let mut draft = rank.0.min(ranks);
                let of = format!("of {ranks}");
                let typed = NumberField::new(&mut draft)
                    .range(1..=ranks)
                    .unit(&of)
                    .show(ui);
                if draft != rank.0 && (typed || draft < rank.0) {
                    *rank = Rank(draft);
                    changed = FormChange::at(path);
                }
            });
        }
        if character.skills.is_empty() {
            ui.label(theme::muted("nothing learned").size(13.0));
        }
        if taught.is_empty() {
            ui.label(theme::faint("the class has no tree to learn from").size(12.0));
        } else if let Some(&next) = open.first()
            && controls::button(ui, "+ skill").clicked()
        {
            character.skills.insert(next, Rank::FIRST);
            changed = FormChange::at(path);
        }
        let line = format!("{spent} of {granted} points spent");
        if spent > granted {
            ui.label(theme::warn(format!(
                "{line} · more than the class grants at this xp"
            )));
        } else {
            ui.label(theme::faint(line).size(12.0));
        }
    });
    if let Some(skill) = remove {
        character.skills.remove(&skill);
        changed = FormChange::at(path);
    }
    if let Some((old, new)) = swap {
        character.skills.remove(&old);
        character.skills.insert(new, Rank::FIRST);
        changed = FormChange::at(path);
    }
    changed
}

fn hotbar(ui: &mut Ui, cx: &mut FormCx, character: &mut TestCharacterDef) -> FormChange {
    let mut changed = FormChange::default();
    let mut remove = None;
    let path = field!(TestCharacterDef, bar);
    panel::tile(false).show(ui, |ui| {
        ui.set_width(HOTBAR_COLUMN);
        panel::title(ui, "Hotbar");
        for (index, on) in character.bar.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                if controls::remove(ui, "Take off the bar").clicked() {
                    remove = Some(index);
                }
                ui.scope(|ui| {
                    ui.set_width(ui.available_width());
                    if on_bar(ui, cx, on, &format!("{path}/{index}")) {
                        changed = FormChange::at(path);
                    }
                });
            });
        }
        if character.bar.is_empty() {
            ui.label(theme::muted("empty").size(13.0));
        }
        let tables = &[SkillDef::TABLE, ItemDef::TABLE];
        let added = picker::row_added_among(ui, cx, tables, path);
        if let Some(on) = added.and_then(|(table, key)| bar_entry(cx, &table, &key)) {
            character.bar.push(on);
            changed = FormChange::at(path);
        }
    });
    if let Some(index) = remove {
        character.bar.remove(index);
        changed = FormChange::at(path);
    }
    changed
}

/// A field picking what lies on the bar: a skill or an item, either of the files there.
fn on_bar(ui: &mut Ui, cx: &mut FormCx, on: &mut OnBar, path: &str) -> bool {
    let reader = cx.project.reader();
    let (table, held) = match *on {
        OnBar::Skill(skill) => (SkillDef::TABLE, reader.path_of(skill)),
        OnBar::Item(item) => (ItemDef::TABLE, reader.path_of(item)),
    };
    let mut table = table.to_owned();
    let mut key = held.unwrap_or_default().to_owned();
    let tables = &[SkillDef::TABLE, ItemDef::TABLE];
    if !picker::row_among(ui, cx, tables, &mut table, &mut key, path) {
        return false;
    }
    let Some(picked) = bar_entry(cx, &table, &key) else {
        return false;
    };
    *on = picked;
    true
}

fn bar_entry(cx: &FormCx, table: &str, key: &str) -> Option<OnBar> {
    let reader = cx.project.reader();
    if table == ItemDef::TABLE {
        reader.id_of(key).map(OnBar::Item)
    } else {
        reader.id_of(key).map(OnBar::Skill)
    }
}

fn start(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
    arts: &mut AreaThumbnails,
    pick: &mut Option<PlacePick>,
) -> FormChange {
    let mut changed = FormChange::default();
    let spawn = cx
        .project
        .settings()
        .ok()
        .map(|settings| (sheet.path_of(settings.start.area), settings.start.at));
    let path = field!(TestCharacterDef, start);
    let (at_spawn, area_key, at) = match character.start {
        None => {
            let (area, at) = spawn.clone().unwrap_or_default();
            (true, area, at)
        }
        Some(place) => (false, sheet.path_of(place.area), place.at),
    };
    card(ui, "Start", |ui| {
        form::kv(ui, "area", |ui| {
            if at_spawn {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::faint("· the game's start").size(12.0));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(face::mono(shown_path(&area_key)).size(13.0))
                                .truncate(),
                        );
                    });
                });
            } else if let Some(place) = &mut character.start {
                let area = format!("{path}{}", field!(Place, area));
                if picker::content(ui, cx, &mut place.area, &area) {
                    changed = FormChange::at(path);
                }
            }
        });
        form::kv(ui, "at", |ui| {
            if at_spawn {
                ui.label(face::mono(format!("{}, {}", at.x, at.y)).size(13.0));
                ui.label(theme::faint("m").size(12.0));
            } else if let Some(place) = &mut character.start {
                let (mut x, mut y) = (at.x, at.y);
                if NumberField::of([&mut x, &mut y]).unit("m").show(ui) {
                    place.at = Pos::new(x, y);
                    changed = FormChange::at(path);
                }
            }
        });
        if let Some(content) = cx.content.clone()
            && let Some(area_id) = content.by_path::<AreaDef>(&area_key)
        {
            let size = area::load(&content, area_id).size;
            let (rect, _) = ui.allocate_exact_size(MAP, egui::Sense::hover());
            let px_per_meter = 8.0;
            let half = MAP / px_per_meter / 2.0;
            let center = Pos::<Meters>::new(
                kept_in_view(at.x, f64::from(half.x), size.width),
                kept_in_view(at.y, f64::from(half.y), size.height),
            );
            ui.painter().rect_filled(rect, 4.0, theme::INPUT);
            let stamp = arts.stamp(&cx.project.files, &area_key);
            match arts.art(&area_key, &stamp) {
                Some(art) => art.draw(
                    &ui.painter_at(rect),
                    crate::views::navigation::Viewport {
                        screen: rect,
                        center,
                        zoom: px_per_meter / PX_PER_METER,
                    },
                    egui::Color32::WHITE,
                ),
                None => ui.ctx().request_repaint(),
            }
            let marker = rect.center()
                + egui::vec2(
                    ((at.x - center.x) * f64::from(px_per_meter)) as f32,
                    ((at.y - center.y) * f64::from(px_per_meter)) as f32,
                );
            ui.painter().circle(
                marker,
                4.0,
                theme::WARN,
                egui::Stroke::new(1.5, egui::Color32::BLACK),
            );
            ui.painter().rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0, theme::BORDER),
                egui::StrokeKind::Outside,
            );
        }
        ui.horizontal(|ui| {
            if controls::marked(ui, Mark::Pin, "Pick on the map").clicked() {
                if at_spawn && let Some(area) = sheet.reader.id_of::<AreaDef>(&area_key) {
                    character.start = Some(Place::ground(area, at));
                    changed = FormChange::at(path);
                }
                *pick = Some(PlacePick {
                    file: fields_file(sheet.key),
                    pointer: path.to_owned(),
                    area: Some(area_key.clone()),
                });
            }
            if controls::button_if(ui, !at_spawn, "Use the game's start").clicked() {
                character.start = None;
                changed = FormChange::at(path);
            }
        });
    });
    changed
}

fn areas_known(ui: &mut Ui, sheet: &Sheet, character: &mut TestCharacterDef) -> FormChange {
    let mut changed = FormChange::default();
    let unknown: Vec<&String> = sheet
        .reader
        .paths_of::<AreaDef>()
        .iter()
        .filter(|area| {
            sheet
                .reader
                .id_of::<AreaDef>(area)
                .is_some_and(|area| !character.known_areas.contains(&area))
        })
        .collect();
    let mut remove = None;
    let mut add = None;
    card(ui, "Areas known", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (index, &area) in character.known_areas.iter().enumerate() {
                let (_, closed) = chip::closable(ui, shown_path(&sheet.path_of(area)));
                if closed {
                    remove = Some(index);
                }
            }
            if character.known_areas.is_empty() {
                ui.label(
                    theme::muted("only the start's area · the map shows nothing else").size(13.0),
                );
            }
        });
        let response = controls::dropdown(ui, "+ area");
        egui::Popup::from_toggle_button_response(&response).show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    for area in &unknown {
                        if ui
                            .selectable_label(false, face::mono(shown_path(area)).size(12.5))
                            .clicked()
                        {
                            add = sheet.reader.id_of::<AreaDef>(area);
                        }
                    }
                });
        });
    });
    if let Some(index) = remove {
        character.known_areas.remove(index);
        changed = FormChange::at(field!(TestCharacterDef, known_areas));
    }
    if let Some(area) = add {
        character.known_areas.push(area);
        changed = FormChange::at(field!(TestCharacterDef, known_areas));
    }
    changed
}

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

    pub(crate) fn of_log(log: &QuestLog, quest: QuestId) -> QuestStanding {
        if log.active(quest).is_some() {
            return QuestStanding::Active;
        }
        match log.finished(quest).map(|finished| finished.result) {
            Some(QuestResult::Completed) => QuestStanding::Completed,
            Some(QuestResult::Failed) => QuestStanding::Failed,
            None => QuestStanding::NotTaken,
        }
    }

    fn of(state: Option<QuestState>) -> QuestStanding {
        match state {
            Some(QuestState::Active) => QuestStanding::Active,
            Some(QuestState::Completed) => QuestStanding::Completed,
            Some(QuestState::Failed) => QuestStanding::Failed,
            None => QuestStanding::NotTaken,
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
            Objective::Hold(stack) => {
                let item = sheet.path_of(stack.item);
                ObjectiveLine {
                    label: format!("hold {}", shown_path(&item)),
                    subject: shown_path(&item).to_owned(),
                    held: Some(stack.item),
                    max: stack.count,
                }
            }
            Objective::Defeat { npc, count } => {
                let npc = sheet.path_of(*npc);
                ObjectiveLine {
                    label: format!("defeat {}", shown_path(&npc)),
                    subject: shown_path(&npc).to_owned(),
                    held: None,
                    max: *count,
                }
            }
            Objective::Task { label, .. } | Objective::Decide { label, .. } => ObjectiveLine {
                label: label.clone(),
                subject: label.clone(),
                held: None,
                max: 1,
            },
            Objective::Deliver { item } => {
                let item = sheet.path_of(*item);
                ObjectiveLine {
                    label: format!("deliver {}", shown_path(&item)),
                    subject: shown_path(&item).to_owned(),
                    held: None,
                    max: 1,
                }
            }
        })
        .collect()
}

fn quests(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
    view: &mut CharacterView,
    label: &mut String,
) -> FormChange {
    let mut changed = FormChange::default();
    let all: Vec<QuestId> = sheet
        .reader
        .paths_of::<QuestDef>()
        .iter()
        .filter_map(|quest| sheet.reader.id_of(quest))
        .collect();
    let in_log: Vec<QuestId> = character.quests.keys().copied().collect();
    let parties = cx
        .content
        .as_ref()
        .filter(|content| content.has_built::<Scripts>())
        .map(|content| {
            (
                content.clone(),
                Parties::of(content, content.built::<Scripts>()),
            )
        });
    let mut order = in_log.clone();
    let rest: Vec<QuestId> = all
        .iter()
        .filter(|quest| !in_log.contains(quest))
        .copied()
        .collect();
    let hidden = if view.more_quests {
        0
    } else {
        rest.len().saturating_sub(3)
    };
    order.extend(rest.iter().take(rest.len() - hidden).copied());
    let mut setup: Option<(QuestId, Moment)> = None;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(COLUMN);
            form::section_count(ui, "Quests", all.len());
            for &quest in &order {
                let path = sheet.path_of(quest);
                let standing = QuestStanding::of(character.quests.get(&quest).map(|held| held.is));
                let giver =
                    giver_of(sheet, parties.as_ref(), quest).map(|party| party.name.clone());
                let requires = sheet.read(cx, quest).and_then(|def| {
                    def.modules.iter().find_map(|module| match module {
                        QuestModule::Requires { condition } => Some(cx.project.describe(condition)),
                        _ => None,
                    })
                });
                let subtitle = match standing {
                    QuestStanding::NotTaken => requires
                        .map(|requires| format!("needs {requires}"))
                        .or_else(|| giver.clone().map(|giver| format!("offered by {giver}")))
                        .unwrap_or_default(),
                    _ => giver
                        .clone()
                        .map(|giver| format!("from {giver}"))
                        .unwrap_or_default(),
                };
                panel::tile_across(ui, standing == QuestStanding::Active, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(face::mono(shown_path(&path)).size(13.0));
                            if !subtitle.is_empty() {
                                ui.label(theme::faint(subtitle).size(12.0));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            let mut picked = standing;
                            controls::combo(("quest-state", &path))
                                .selected_text(face::mono(standing.label()).size(12.5))
                                .show_ui(ui, |ui| {
                                    for &option in QuestStanding::VARIANTS {
                                        ui.selectable_value(&mut picked, option, option.label());
                                    }
                                });
                            if picked != standing {
                                set_standing(character, quest, picked);
                                changed = FormChange::at(field!(TestCharacterDef, quests));
                            }
                        });
                    });
                    if standing == QuestStanding::Active
                        && let Some(entry) = character.quests.get_mut(&quest)
                    {
                        let objectives = objectives_of(cx, sheet, quest);
                        for (i, objective) in objectives.iter().enumerate() {
                            form::kv(ui, &objective.label, |ui| {
                                let held = entry.progress.get(i).copied().unwrap_or(0);
                                let mut draft = held;
                                let of = format!("/ {}", objective.max);
                                if NumberField::new(&mut draft)
                                    .range(0..=objective.max)
                                    .unit(&of)
                                    .show(ui)
                                {
                                    entry.progress.resize(objectives.len(), 0);
                                    entry.progress[i] = draft;
                                    changed = FormChange::at(field!(TestCharacterDef, quests));
                                }
                            });
                        }
                    }
                });
            }
            if hidden > 0
                && ui
                    .add(
                        egui::Label::new(
                            theme::muted(format!("… {hidden} more not taken")).size(12.5),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .clicked()
            {
                view.more_quests = true;
            }
            ui.add_space(6.0);
            let response = controls::dropdown(ui, "Set up for…");
            egui::Popup::from_toggle_button_response(&response)
                .width(300.0)
                .show(|ui| {
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            let subjects: Vec<QuestId> = if in_log.is_empty() {
                                all.iter().take(3).copied().collect()
                            } else {
                                in_log.clone()
                            };
                            for &quest in &subjects {
                                sheet::section(
                                    ui,
                                    &format!("Set up for {}", shown_path(&sheet.path_of(quest))),
                                );
                                for moment in Moment::all(cx, sheet, quest) {
                                    let hint = moment.hint(
                                        cx,
                                        sheet,
                                        quest,
                                        moment.party(sheet, parties.as_ref(), quest),
                                    );
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 36.0),
                                        egui::Sense::click(),
                                    );
                                    response.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            true,
                                            moment.label(),
                                        )
                                    });
                                    if response.hovered() {
                                        paint::row_wash(ui.painter(), rect);
                                    }
                                    ui.painter().text(
                                        rect.left_top() + egui::vec2(8.0, 4.0),
                                        egui::Align2::LEFT_TOP,
                                        moment.label(),
                                        egui::FontId::proportional(13.0),
                                        theme::TEXT,
                                    );
                                    ui.painter().text(
                                        rect.left_bottom() + egui::vec2(8.0, -4.0),
                                        egui::Align2::LEFT_BOTTOM,
                                        &hint,
                                        egui::FontId::proportional(11.5),
                                        theme::FAINT,
                                    );
                                    if response.clicked() {
                                        setup = Some((quest, moment));
                                        ui.close();
                                    }
                                }
                            }
                        });
                });
        });
    });
    if let Some((quest, moment)) = setup {
        *label = format!(
            "Set up {} for {} · {}",
            shown_path(sheet.key),
            shown_path(&sheet.path_of(quest)),
            moment.label()
        );
        apply_moment(cx, sheet, character, quest, moment, parties.as_ref());
        changed = FormChange::at(field!(TestCharacterDef, quests));
    }
    changed
}

/// Who offers `quest`, as the content loaded last knows it.
fn giver_of<'p>(
    sheet: &Sheet,
    parties: Option<&'p (Content, Parties)>,
    quest: QuestId,
) -> Option<&'p QuestParty> {
    let (content, parties) = parties?;
    parties.giver(content.by_path::<QuestDef>(&sheet.path_of(quest))?)
}

fn set_standing(character: &mut TestCharacterDef, quest: QuestId, standing: QuestStanding) {
    match standing.state() {
        Some(state) => character.quests.insert(quest, QuestMoment::of(state)),
        None => character.quests.remove(&quest),
    };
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
                            .map(|path| Moment::Decided(path.choice.clone())),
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
                    "taken, every count full".to_owned()
                } else {
                    format!("taken, {} done", done.join(", "))
                }
            }
            Moment::Decided(choice) => format!("every count full, {choice} chosen"),
            Moment::ReadyToHandIn => format!("every count full, {by}"),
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
    parties: Option<&(Content, Parties)>,
) {
    let objectives = objectives_of(cx, sheet, quest);
    let beside_party = moment.party(sheet, parties, quest).and_then(|party| {
        let (content, _) = parties?;
        let home = area::residence(content, party.npc?)?;
        let there = area::load(content, home.area);
        let spacing = there.bodies.spacing();
        let beside = there
            .walk()
            .nearest_where(home.at, spacing, |at| at.distance(home.at) >= spacing)?;
        Some(Place::ground(sheet.now(content, home.area)?, beside))
    });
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
    if let Some(place) = beside_party {
        character.start = Some(place);
    }
}

fn give(character: &mut TestCharacterDef, item: ContentId<ItemDef>, count: u32) {
    match character.bag.iter_mut().find(|stack| stack.item == item) {
        Some(stack) => stack.count = stack.count.max(count),
        None => character.bag.push(ItemStack::new(item, count)),
    }
}

fn memories(
    ui: &mut Ui,
    cx: &mut FormCx,
    sheet: &Sheet,
    character: &mut TestCharacterDef,
    view: &mut CharacterView,
) -> FormChange {
    let mut changed = FormChange::default();
    let defs: Vec<(String, Arc<MemoryDef>)> = sheet
        .reader
        .paths_of::<MemoryDef>()
        .iter()
        .filter_map(|key| Some((key.clone(), cx.project.read::<MemoryDef>(key).ok()?)))
        .collect();
    let held = |key: &str| {
        character
            .memories
            .get(&sheet.reader.id_of::<MemoryDef>(key)?)
    };
    let mut order: Vec<&(String, Arc<MemoryDef>)> =
        defs.iter().filter(|(key, _)| held(key).is_some()).collect();
    order.extend(defs.iter().filter(|(key, _)| held(key).is_none()));
    let mut updates: Vec<(String, Option<MemoryValue>)> = Vec::new();
    form::section_count(ui, "Memories", defs.len());
    let hidden = if view.more_memories {
        0
    } else {
        order.len().saturating_sub(6)
    };
    egui::Grid::new("memories")
        .num_columns(3)
        .spacing([10.0, 6.0])
        .min_col_width(10.0)
        .show(ui, |ui| {
            ui.label(theme::faint("MEMORY").size(11.0).monospace());
            ui.label("");
            ui.end_row();
            for (key, def) in order.iter().take(order.len() - hidden) {
                let value = held(key);
                ui.label(face::mono(shown_path(key)).size(13.0))
                    .on_hover_text(&def.name);
                match def.holds.value_type() {
                    ValueType::Boolean => {
                        let mut on = matches!(value, Some(MemoryValue::Bool(true)));
                        if controls::tick(ui, &mut on).changed() {
                            updates.push((key.clone(), Some(MemoryValue::Bool(on))));
                        }
                    }
                    ValueType::Text => {
                        let text = match value {
                            Some(MemoryValue::Text(text)) => text.as_str(),
                            _ => "",
                        };
                        let id = ui.id().with(("memory", key));
                        if let Some(typed) = draft::drafted(ui, id, text, |ui, draft| {
                            InputField::new(draft).width(MEMORY_WIDTH).show(ui)
                        }) {
                            updates.push((key.clone(), Some(MemoryValue::Text(typed))));
                        }
                    }
                    ValueType::Integer => {
                        let mut count = match value {
                            Some(MemoryValue::Int(count)) => *count,
                            Some(MemoryValue::Num(number)) => *number as i64,
                            _ => 0,
                        };
                        if NumberField::new(&mut count)
                            .unit("times")
                            .width(MEMORY_WIDTH)
                            .show(ui)
                        {
                            updates.push((key.clone(), Some(MemoryValue::Int(count))));
                        }
                    }
                    _ => {
                        let mut number = match value {
                            Some(MemoryValue::Int(count)) => *count as f64,
                            Some(MemoryValue::Num(number)) => *number,
                            _ => 0.0,
                        };
                        if NumberField::new(&mut number)
                            .unit("times")
                            .width(MEMORY_WIDTH)
                            .show(ui)
                        {
                            updates.push((key.clone(), Some(MemoryValue::Num(number))));
                        }
                    }
                }
                if value.is_some()
                    && controls::remove(ui, "Remove")
                        .on_hover_text("Unset")
                        .clicked()
                {
                    updates.push((key.clone(), None));
                }
                ui.end_row();
            }
        });
    if hidden > 0
        && ui
            .add(
                egui::Label::new(theme::muted(format!("… {hidden} more")).size(12.5))
                    .sense(egui::Sense::click()),
            )
            .clicked()
    {
        view.more_memories = true;
    }
    for (key, update) in updates {
        let Some(memory) = sheet.reader.id_of::<MemoryDef>(&key) else {
            continue;
        };
        match update {
            Some(value) => character.memories.insert(memory, value),
            None => character.memories.remove(&memory),
        };
        changed = FormChange::at(field!(TestCharacterDef, memories));
    }
    changed
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    panel::tile(false).show(ui, |ui| {
        ui.set_width(COLUMN);
        panel::title(ui, title);
        body(ui);
    });
}

fn level_of(cx: &FormCx, sheet: &Sheet, character: &TestCharacterDef) -> u32 {
    sheet
        .class(cx, character)
        .map_or(0, |class| class.level_at(character.xp))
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
        .map(|need| format!(" · {xp} of {need} xp to {}", level + 1))
        .unwrap_or_else(|| format!(" · {xp} xp · top level"));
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
    let path_of = |area| shown_path(reader.path_of(area).unwrap_or_default()).to_owned();
    let starts = match character.start {
        Some(place) => {
            format!("{} · {}, {}", path_of(place.area), place.at.x, place.at.y)
        }
        None => format!("{} · the game's start", path_of(settings.start.area)),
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
    form::kv_code(ui, "file", shown_path(key));
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if controls::marked_primary(ui, Mark::Play, format!("Play as {}", file_title(key)))
            .clicked()
        {
            play::play_as(editor, Some(key.to_owned()), None);
        }
        if controls::marked(ui, Mark::Duplicate, "Duplicate").clicked() {
            thing_menu::act(editor, key, ThingAction::Duplicate);
        }
    });
}

/// Where along an area `extent` metres long a view reaching `half` metres each way centres on `at`
/// without showing past the area's edges, or the area's middle when the view is the longer.
fn kept_in_view(at: f64, half: f64, extent: f64) -> f64 {
    if extent <= 2.0 * half {
        extent / 2.0
    } else {
        at.clamp(half, extent - half)
    }
}
