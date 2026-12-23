//! The page of a thing: what stands at its head, its fields, its modules and what it could have
//! besides, drawn from its kind over what is laid for it.

mod grounds;
mod head;
mod modules;
pub mod preview;
pub mod quests;
mod reads;
pub mod rows;
pub mod scripts;
pub mod settings;
mod styles;
pub mod tune;
pub mod usages;

use std::collections::BTreeMap;

use engine::core::audio::playback::SfxDef;
use engine::core::content::serial::TypeTag;
use engine::core::content::{ContentFile, MODULES, ModuleRule, fields_file, name_of};
use engine::core::script::{ListedScriptModule, RunnerKind, ScriptDef, ScriptId, ScriptModule};
use engine::core::vfx::VfxShaderDef;
use engine::systems::actor::ModelDef;
use engine::systems::class::ClassDef;
use engine::systems::item::{ITEM_RUNNER, ItemDef};
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::controls;
use ui::egui::{self, Rect, Ui};
use ui::glyph::Mark;
use ui::legend::{self, LegendEntry};
use ui::{panel, theme};

use self::modules::ModuleOp;
use self::preview::PreviewPlace;
use self::rows::show_rows;
use self::scripts::{module_lines, speaker_of};
use crate::app::{Editor, PlacePick};
use crate::clipboard::{Clipboard, ModuleClip};
use crate::forms::{self, Added, FormAction, FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::modal::{ConfirmAction, ConfirmDialog, ModalDialog, TextComparison};
use crate::project::{ContentEdit, FileBytes, Project, RowSelection};
use crate::rows::new_file_into;
use crate::tabs::{file_title, shown_path};
use crate::views::{class, skill, vfx};
use crate::{make, scene_graph, shown};

const WIDE: f32 = 760.0;
pub(super) const LEFT_COLUMN: f32 = 390.0;
/// The widest a page's fields are laid out: any wider, and what stands beside a box strays from it.
const FIELDS: f32 = 680.0;
/// The room the legend stands in beside the fields, and the least gap between them.
const LEGEND: f32 = legend::WIDTH + 20.0;
const LEAST_FIELDS: f32 = 480.0;

/// The page of the thing at `key`, beside what shows it, where its kind has such a view.
pub(crate) fn show_row_tab(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    match preview::preview_place(table) {
        Some(place) => {
            page_beside(editor, ui, table, key);
            panel::scrolled(ui, |ui| {
                if place == PreviewPlace::Beside {
                    ui.set_min_height(ui.available_height());
                }
                crate::shell::preview_heading(ui);
                preview::show(editor, ui, table, key);
            });
        }
        None => padded(ui, |ui| show_row(editor, ui, table, key)),
    }
}

/// The page of the thing at `key` down the left of the room there is, the rest left for what
/// shows it.
pub(crate) fn page_beside(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    panel::page_column(ui, "thing page", |ui| {
        padded(ui, |ui| show_row(editor, ui, table, key));
    });
}

/// The page as `page_beside` lays it, `fields` under its head in place of the form of its type:
/// a kind edited whole by an editor of its own.
pub(crate) fn page_of_its_own(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    key: &str,
    fields: impl FnOnce(&mut Editor, &mut Ui),
) {
    panel::page_column(ui, "thing page", |ui| {
        padded(ui, |ui| {
            head::show(editor, ui, table, key);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| fields(editor, ui));
        });
    });
}

fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add(ui);
        });
}

pub fn show_rows_tab(editor: &mut Editor, ui: &mut Ui, table: &str, keys: &[String]) {
    egui::ScrollArea::vertical()
        .id_salt(("rows-tab", table))
        .show(ui, |ui| {
            let selection = RowSelection::rows(table, keys.to_vec());
            show_rows(editor, ui, &selection, ui.available_width() >= WIDE);
        });
}

/// The page of the thing at `key`: its head, and under it its fields.
pub fn show_row(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if editor.fields_json(key).is_none() {
        ui.label(theme::muted(format!("{} is gone", fields_file(key))));
        return;
    }
    head::show(editor, ui, table, key);
    let name = editor.name_of(key);
    with_legend(editor, ui, (key, &name), |editor, ui| {
        row_form(editor, ui, table, key);
    });
}

/// The fields of the page of the thing at `key`, which scroll, with the legend of them at the top
/// right while they are longer than the room, those above the first heading under its `name`.
fn with_legend(
    editor: &mut Editor,
    ui: &mut Ui,
    (key, name): (&str, &str),
    fields: impl FnOnce(&mut Editor, &mut Ui),
) {
    let id = ui.id().with(("page", key));
    let room = ui.available_rect_before_wrap();
    let beside = room.width() >= LEAST_FIELDS + LEGEND;
    let known: Option<PageLength> = ui.data(|data| data.get_temp(id));
    let long = known.is_some_and(|known| known.content > room.height() + 1.0);
    let width = if beside {
        (room.width() - LEGEND).min(FIELDS)
    } else {
        room.width()
    };
    if long && !beside {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = controls::dropdown(ui, "On this page");
                egui::Popup::menu(&button).show(|ui| legend_of(ui, id, &room));
            });
        });
    }
    let goal: Option<f32> = ui.data_mut(|data| data.remove_temp(id.with("goal")));
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("page", key))
        .max_width(width + BAR)
        .auto_shrink([false, false]);
    if let Some(goal) = goal {
        area = area.vertical_scroll_offset(goal);
    }
    editor.form.headings.clear();
    let scrolled = area.show(ui, |ui| {
        ui.set_width(width - BAR);
        let top = ui.min_rect().top();
        fields(editor, ui);
        top
    });
    let top = scrolled.inner;
    let mut headings: Vec<(String, f32)> = std::mem::take(&mut editor.form.headings)
        .into_iter()
        .map(|heading| (heading.title, heading.rect.top() - top))
        .collect();
    if headings.first().is_some_and(|(_, first)| *first > REACHED) {
        headings.insert(0, (name.to_owned(), 0.0));
    }
    let length = PageLength {
        content: scrolled.content_size.y,
        offset: scrolled.state.offset.y,
        window: scrolled.inner_rect.height(),
        headings,
    };
    ui.data_mut(|data| data.insert_temp(id, length));
    if long && beside {
        let at = egui::pos2(scrolled.inner_rect.right() + 16.0, room.top());
        let place = Rect::from_min_size(at, egui::vec2(legend::WIDTH, room.height()));
        let mut aside = ui.new_child(egui::UiBuilder::new().max_rect(place));
        legend_of(&mut aside, id, &room);
    }
}

/// How far under the top of the window a heading may stand and still be the one in view.
const REACHED: f32 = 24.0;
/// What the scroll bar takes of the width.
const BAR: f32 = 12.0;

/// How long a page was as it was drawn last, how far it was scrolled and where its headings stand.
#[derive(Clone)]
struct PageLength {
    content: f32,
    offset: f32,
    window: f32,
    headings: Vec<(String, f32)>,
}

impl PageLength {
    /// The heading what is at the top of the window stands under: the last one, once the page is
    /// scrolled to its end.
    fn in_view(&self) -> usize {
        if self.offset + self.window >= self.content - 1.0 && self.offset > 0.0 {
            return self.headings.len().saturating_sub(1);
        }
        let above = |(_, top): &&(String, f32)| *top <= self.offset + REACHED;
        let above = self.headings.iter().filter(above).count();
        above.saturating_sub(1)
    }
}

fn legend_of(ui: &mut Ui, id: egui::Id, room: &Rect) {
    let Some(known) = ui.data(|data| data.get_temp::<PageLength>(id)) else {
        return;
    };
    let in_view = known.in_view();
    let entries: Vec<LegendEntry> = known
        .headings
        .iter()
        .enumerate()
        .map(|(index, (title, _))| LegendEntry {
            title,
            in_view: index == in_view,
        })
        .collect();
    let (rects, picked) = legend::show(ui, &entries);
    shown::thing(ui.ctx(), |thing| {
        thing.legend = entries
            .iter()
            .zip(&rects)
            .map(|(entry, rect)| (entry.title.to_owned(), entry.in_view, *rect))
            .collect();
    });
    if let Some(picked) = picked {
        let most = (known.content - room.height()).max(0.0);
        let goal = known.headings[picked].1.min(most);
        ui.data_mut(|data| data.insert_temp(id.with("goal"), goal));
        ui.ctx().request_repaint();
        ui.close();
    }
}

fn row_form(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(mut value) = editor.fields_json(key) else {
        return;
    };
    let selected_module: Option<usize> = editor
        .selection
        .parts
        .first()
        .and_then(|part| part.strip_prefix(&modules_pointer()))
        .and_then(|index| index.strip_prefix('/')?.parse().ok());
    let shapes = editor.shapes;
    let root = shapes.shape_of(table);
    let Some(reader) = editor.reader() else {
        return;
    };
    let mut held = registry()
        .holds_modules(table)
        .then(|| reader.modules_in(table, &value));
    let mut modules_changed = FormChange::default();
    let mut actions = Vec::new();
    let mut changed = FormChange::default();
    let mut typed: Option<TypedWrite> = None;
    let mut ops: Vec<ModuleOp> = Vec::new();
    {
        let Editor {
            project,
            form,
            shapes,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
            .editing(table, Some(key))
            .page_of(key, ui.available_width());
        cx.speaker = speaker_of(table, key);
        ui.push_id(("row", table, key), |ui| {
            forms::error_line(ui, &cx, "");
            let hidden = drawn_apart(project, table, key);
            let absent = forms::fields(ui, &mut cx, root, &mut value, "", &hidden, &mut changed);
            changed |= apart(ui, &mut cx, table, key, &mut value, &mut typed);
            if let Some(held) = &mut held {
                let shown = (table, key);
                modules_changed |=
                    modules::show(ui, &mut cx, shown, held, &mut ops, selected_module);
            }
            let kinds = match &held {
                Some(Ok(held)) => modules::kinds(&cx, table, held),
                _ => Vec::new(),
            };
            if absent.is_empty() && kinds.is_empty() {
                return;
            }
            ui.add_space(6.0);
            let button = controls::marked(ui, Mark::Plus, "Add");
            shown::thing(ui.ctx(), |thing| {
                thing.add = Some(button.rect).filter(|rect| ui.clip_rect().intersects(*rect));
            });
            let mut picked = None;
            egui::Popup::from_toggle_button_response(&button)
                .id(ui.id().with("add"))
                .width(forms::ADDS_WIDTH)
                .show(|ui| picked = forms::adds(ui, &absent, &kinds));
            match (picked, &mut held) {
                (Some(Added::Part(index)), _) => {
                    changed |= forms::add_part(&mut cx, &absent[index], &mut value);
                }
                (Some(Added::Kind(index)), Some(Ok(held))) => {
                    modules_changed |= modules::add(&mut cx, table, held, index);
                }
                _ => {}
            }
        });
    }
    for said in std::mem::take(&mut editor.form.status) {
        editor.tell(format!("{} › {said}", shown_path(key)));
    }
    if let Some(Ok(held)) = &mut held {
        for op in ops {
            match op {
                ModuleOp::Copy(index) => {
                    editor.clipboard = Some(Clipboard::Modules(ModuleClip {
                        from: key.to_owned(),
                        modules: vec![held[index].clone()],
                    }));
                    editor.tell("Module copied");
                }
                ModuleOp::Paste => paste_modules(editor, table, key, held, &mut modules_changed),
            }
        }
        if modules_changed.is_some() {
            match reader.with_modules_in(table, &value, held) {
                Ok(with) => {
                    value = with;
                    changed |= modules_changed;
                }
                Err(error) => editor.warn(error),
            }
        }
    }
    if let Some(write) = typed {
        write(editor);
    } else if let Some(label) = changed.label(key) {
        write_changed(editor, table, key, label, &changed, value);
    }
    for action in actions {
        act(editor, action, table, key);
    }
}

/// Writes the thing at `key` laid as `value`, keeping in its box what the game refuses.
fn write_changed(
    editor: &mut Editor,
    table: &str,
    key: &str,
    label: String,
    changed: &FormChange,
    mut value: Value,
) {
    let mut edit = ContentEdit::new(label);
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let reader = project.reader();
    if table == ItemDef::TABLE
        && let Ok(item) = reader.row_from_json::<ItemDef>(&value)
        && make::usable_without_used(project, &reader, &item)
    {
        match with_used_script(&mut edit, project, key, &value) {
            Ok(with) => value = with,
            Err(error) => {
                editor.warn(error);
                return;
            }
        }
    }
    edit.write_laid(project, key, &value);
    if let Err(reason) = editor.try_apply(edit)
        && let Some(pointer) = &changed.0
        && let Some(refused) = value.pointer(pointer)
        && let Some(text) = in_a_box(refused)
    {
        editor.form.refuse(pointer, text, reason);
    }
}

/// `value` as its box shows it, for one that is typed in a box.
fn in_a_box(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A change a kind's own part of a page made to the file as its type, written once the page is
/// drawn.
type TypedWrite = Box<dyn FnOnce(&mut Editor) -> bool>;

/// The fields of a thing of `table` a part of its page or of the view beside it edits, which the
/// form of its type leaves out: none while the thing lacks what it can't be without, as those parts
/// work on it whole.
fn drawn_apart(project: &Project, table: &str, key: &str) -> Vec<&'static str> {
    let reads = match table {
        ClassDef::TABLE => project.read::<ClassDef>(key).is_ok(),
        SkillDef::TABLE => project.read::<SkillDef>(key).is_ok(),
        VfxShaderDef::TABLE => project.read::<VfxShaderDef>(key).is_ok(),
        SfxDef::TABLE => project.read::<SfxDef>(key).is_ok(),
        ModelDef::TABLE => project.read::<ModelDef>(key).is_ok(),
        NpcDef::TABLE => project.read::<NpcDef>(key).is_ok(),
        _ => false,
    };
    let apart: &[&str] = match table {
        _ if !reads => &[],
        ClassDef::TABLE => &["levels", "tree", "backdrop"],
        SkillDef::TABLE => &["levels"],
        VfxShaderDef::TABLE => &["params"],
        SfxDef::TABLE => &["volume", "pitch"],
        ModelDef::TABLE => &["hitbox"],
        NpcDef::TABLE => &["appearance"],
        _ => &[],
    };
    std::iter::once(MODULES)
        .chain(apart.iter().copied())
        .collect()
}

fn apart(
    ui: &mut Ui,
    cx: &mut FormCx,
    table: &str,
    key: &str,
    value: &mut Value,
    typed: &mut Option<TypedWrite>,
) -> FormChange {
    if drawn_apart(cx.project, table, key).len() < 2 {
        return FormChange::default();
    }
    match table {
        SfxDef::TABLE => {
            if let Ok(sound) = cx.project.read::<SfxDef>(key) {
                let mut sound = (*sound).clone();
                if let Some(field) = tune::show(ui, &mut sound) {
                    let label = format!("Edit {field} of {}", file_title(key));
                    let key = key.to_owned();
                    *typed = Some(Box::new(move |editor| {
                        editor.write_content_as(ContentEdit::new(label).merging(), &key, &sound)
                    }));
                }
            }
            FormChange::default()
        }
        ClassDef::TABLE => class::levels(ui, cx, value),
        SkillDef::TABLE => skill::ranks(ui, cx, value),
        VfxShaderDef::TABLE => vfx::shader_params(ui, cx, value),
        _ => FormChange::default(),
    }
}

/// Unfolds the module of a row of `table` that what is at `pointer` belongs to.
pub(crate) fn unfold_module_at(editor: &mut Editor, table: &str, pointer: &str) {
    if let Some(module) = scene_graph::module_pointer(pointer) {
        let card = format!("{table}{module}");
        editor.form.folded.remove(&card);
        editor.form.unfolded.insert(card);
    }
}

/// Where a row's modules are, as a pointer into its file.
pub(super) fn modules_pointer() -> String {
    format!("/{MODULES}")
}

/// The script nearest the row being edited that its owner, of `kind`, can run: one run by `kind`,
/// one named for the row first among those as near.
pub(crate) fn runnable_script(cx: &FormCx, kind: RunnerKind) -> Option<ScriptId> {
    let index = cx.project.files.index();
    let row = cx.row_key.as_deref().map(name_of).unwrap_or_default();
    let nearest = index
        .paths_of(ScriptDef::TABLE)
        .filter(|path| {
            cx.project
                .read::<ScriptDef>(path)
                .is_ok_and(|script| script.runs_on == kind)
        })
        .min_by_key(|path| {
            let named_for_row = !row.is_empty() && name_of(path).starts_with(row);
            (cx.seen_from_here(path).0, !named_for_row, path.to_owned())
        })?;
    cx.project.reader().id_of(nearest)
}

pub fn act(editor: &mut Editor, action: FormAction, table: &str, key: &str) {
    match action {
        FormAction::OpenRow { table, key } => {
            editor.open_row(&table, &key);
        }
        FormAction::PickPlace { path } => {
            editor.pick = Some(PlacePick {
                file: fields_file(key),
                pointer: path,
                area: None,
            });
            editor.tell(format!(
                "Click a walkable cell on an area to pick the place ({} click for any point)",
                EditorKey::Unsnapped.name()
            ));
        }
        FormAction::NewRow {
            table: into_table,
            path,
        } => {
            if let Err(error) = new_file_into(editor, &into_table, &fields_file(key), &path) {
                editor.warn(error);
            }
        }
        FormAction::BackToInherited { pointer } => {
            let label = FormChange::at(&pointer).label(key).unwrap_or_default();
            let without = editor
                .reader()
                .and_then(|reader| reader.without(key, &pointer));
            if let Some(without) = without {
                let mut edit = ContentEdit::new(label);
                edit.write(fields_file(key), FileBytes::from(without));
                editor.apply(edit);
            }
        }
        FormAction::NewScriptModule => {
            if let Err(error) = crate::rows::new_script_module(editor, table, key) {
                editor.warn(error);
            }
        }
        FormAction::NewObjectScript { node } => {
            if let Err(error) = crate::views::area::inspect::new_object_script(editor, key, &node) {
                editor.warn(error);
            }
        }
    }
}

fn paste_modules(
    editor: &mut Editor,
    table: &str,
    key: &str,
    list: &mut Vec<Value>,
    changed: &mut FormChange,
) {
    let Some(Clipboard::Modules(clip)) = editor.clipboard.clone() else {
        editor.warn("Nothing copied");
        return;
    };
    let from = clip.from;
    let registry = registry();
    let shapes = editor.shapes;
    let root = shapes.shape_of(table);
    for module in &clip.modules {
        let tag = TypeTag::of_json(module).unwrap_or_default();
        let Some(rule) = registry.module_rule(table, module) else {
            editor.warn(format!("a {table} row takes no {tag} module"));
            continue;
        };
        let existing = list
            .iter()
            .position(|known| TypeTag::of_json(known).as_ref() == Some(&tag));
        match (rule, existing) {
            (ModuleRule::AtMostOne, Some(index)) => {
                editor.dialogs.push(ModalDialog::Confirm(ConfirmDialog {
                    title: format!("{} already has {tag}", shown_path(key)),
                    body: format!(
                        "A {table} has at most one {tag} module. Replace it with {from}'s?"
                    ),
                    label: format!("Replace {tag}"),
                    compare: Some(TextComparison {
                        left_title: format!("{key} now"),
                        left: module_lines(root, &list[index]),
                        right_title: format!("copied from {from}"),
                        right: module_lines(root, module),
                    }),
                    action: ConfirmAction::ReplaceModule {
                        table: table.to_owned(),
                        key: key.to_owned(),
                        index,
                        module: module.clone(),
                    },
                }));
            }
            _ => {
                list.push(module.clone());
                *changed = FormChange::at(&modules_pointer());
            }
        }
    }
}

/// The usable item `value` at `key` with a script answering used made for it in `edit`, as the
/// game takes no usable item without one.
fn with_used_script(
    edit: &mut ContentEdit,
    project: &Project,
    key: &str,
    value: &Value,
) -> Result<Value, String> {
    let (reader, script) = make::answering_used(edit, project, key, ITEM_RUNNER)?;
    let module = reader
        .to_json(&ListedScriptModule::Script(ScriptModule {
            script,
            values: BTreeMap::new(),
        }))
        .map_err(|error| error.to_string())?;
    let mut modules = reader.modules_in(ItemDef::TABLE, value)?;
    modules.push(module);
    reader.with_modules_in(ItemDef::TABLE, value, &modules)
}
