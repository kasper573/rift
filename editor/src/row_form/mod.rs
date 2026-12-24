//! The page of a thing: what stands at its head, its fields, its modules and what it could have
//! besides, drawn from its kind over what is laid for it.

pub(crate) mod appears;
mod built;
mod grounds;
mod head;
mod modules;
pub mod preview;
mod reads;
pub mod rows;
pub mod scripts;
pub mod settings;
mod styles;
pub mod tune;
pub mod usages;

use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::serial::TypeTag;
use engine::core::content::{AssetKind, ContentFile, ModuleRule, fields_file, name_of, table_of};
use engine::core::script::{RunnerKind, ScriptDef, ScriptId};
use engine::core::vfx::{VfxDef, VfxShaderDef};
use engine::systems::actor::body::BodyDef;
use engine::systems::area::prop::PropDef;
use engine::systems::class::ClassDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::item::ItemDef;
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::registry;
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use engine::{field, field_names};
use serde_json::Value;
use ui::controls;
use ui::egui::{self, Rect, Ui};
use ui::glyph::{self, Mark};
use ui::legend::{self, LegendEntry};
use ui::{face, panel, theme, words};

pub(crate) use self::modules::DoingList;
use self::modules::ModuleOp;
pub use self::rows::show_rows_tab;
use self::scripts::{module_lines, speaker_of};
use crate::app::{Editor, PlacePick};
use crate::clipboard::{Clipboard, ModuleClip};
use crate::findings;
use crate::forms::{
    self, AbsentPart, Added, FormAction, FormChange, FormCx, LaidFields, MadeLast, PageTerms,
};
use crate::keymap::EditorKey;
use crate::modal::{ConfirmAction, ConfirmDialog, ModalDialog, TextComparison};
use crate::project::{ContentEdit, Project};
use crate::rows::new_thing_into;
use crate::schema;
use crate::shown;
use crate::tabs::{EditorPage, shown_path};
use crate::views::EditorViews;
use crate::views::body::page;
use crate::views::sheet as import_sheet;
use crate::views::sound;
use crate::views::vfx::page::EFFECT_FIELDS;
use crate::views::{
    character, class, item, letters, recipe_book, shop, skill, spreadsheet, status, vfx, world,
};

/// The widest a page's fields are laid out: any wider, and what stands beside a box strays from it.
const FIELDS: f32 = 680.0;
/// The widest they are where the page is a table of rows with many cells.
const ROWS: f32 = 960.0;
/// The room the legend stands in beside the fields, and the least gap between them.
const LEGEND: f32 = legend::WIDTH + 20.0;
const LEAST_FIELDS: f32 = 480.0;

/// The page of the thing at `key`, beside what shows it, where its kind has such a view.
pub(crate) fn show_row_tab(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if !preview::is_shown(table) {
        padded(ui, |ui| show_row(editor, ui, table, key));
        return;
    }
    page_beside(editor, ui, table, key);
    panel::scrolled(ui, |ui| {
        ui.set_min_height(ui.available_height());
        crate::shell::preview_heading(ui);
        preview::show(editor, ui, table, key);
    });
}

/// The page of the thing at `key` down the left of the room there is, the rest left for what
/// shows it.
pub(crate) fn page_beside(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    page_after(editor, ui, table, key, |_, _| {});
}

/// The page as `page_beside` lays it, with `first` between its head and the fields of its form.
pub(crate) fn page_after(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    key: &str,
    first: impl FnOnce(&mut Editor, &mut Ui),
) {
    panel::page_column(ui, "thing page", |ui| {
        padded(ui, |ui| show_row_after(editor, ui, table, key, first));
    });
}

pub(crate) fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add(ui);
        });
}

/// The page of the thing at `key`: its head, and under it its fields.
pub fn show_row(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    show_row_after(editor, ui, table, key, |_, _| {});
}

fn show_row_after(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    key: &str,
    first: impl FnOnce(&mut Editor, &mut Ui),
) {
    if editor.fields_json(key).is_none() {
        unread(editor, ui, key);
        return;
    }
    head::show(editor, ui, table, key);
    show_fields_after(editor, ui, table, key, first);
}

/// What the page of the thing at `key` says while its file gives no fields: what keeps the file
/// from being read, with what would mend it, or that the file is gone.
fn unread(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let file = fields_file(key);
    let project = editor.project.as_ref();
    if !project.is_some_and(|project| project.files.contains(&file)) {
        ui.label(theme::muted(format!("{file} is gone")));
        return;
    }
    let Some(found) = findings::of_thing(editor, key) else {
        ui.label(theme::muted(format!("{file} can't be read")));
        return;
    };
    let said = format!("{}.", found.sentence());
    ui.horizontal_wrapped(|ui| {
        glyph::show(ui, Mark::Warning, 16.0, theme::DANGER);
        ui.label(face::body(&said));
    });
    if let Some(mend) = &found.mend
        && controls::button(ui, mend.label()).clicked()
    {
        findings::mend(editor, mend);
    }
}

/// The fields of the thing at `key`, under a head drawn already.
pub(crate) fn show_fields(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    show_fields_after(editor, ui, table, key, |_, _| {});
}

fn show_fields_after(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    key: &str,
    first: impl FnOnce(&mut Editor, &mut Ui),
) {
    let name = editor.name_of(key);
    if table == BodyDef::TABLE {
        import_sheet::show(editor, ui, key);
    }
    with_legend(editor, ui, (key, &name), |editor, ui| {
        first(editor, ui);
        if table == BodyDef::TABLE {
            page::show(editor, ui, key);
        }
        row_form(editor, ui, table, key);
        let heading = appears::show(editor, ui, key);
        editor.form.headings.extend(heading);
        let form = &mut editor.form;
        for heading in &form.headings {
            form.landing.headed(ui, key, &heading.title, heading.rect);
        }
    });
}

/// The fields a thing that isn't made yet will have at `key`, `laid` as `value`: none can be
/// changed until it is there.
pub(crate) fn show_unmade(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    mut value: Value,
    laid: Arc<LaidFields>,
) {
    let Editor {
        project: Some(project),
        form,
        shapes,
        ..
    } = editor
    else {
        return;
    };
    let root = shapes.shape_of(table);
    let mut hidden: Vec<&str> = registry().name_field(table).into_iter().collect();
    hidden.extend(DoingList::of(shapes, table).map(DoingList::key));
    let mut actions = Vec::new();
    ui.set_max_width(ui.available_width().min(widest_of(table)));
    let width = ui.available_width();
    let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
        .editing(table, None)
        .page_of(key, width);
    cx.terms = Arc::new(terms_of(project, (table, key), &value, Some(&laid)));
    cx.laid = Some(laid);
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_enabled_ui(false, |ui| {
            forms::object_without(ui, &mut cx, root, &mut value, "", &hidden);
        });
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
    let widest = table_of(key).map_or(FIELDS, widest_of);
    let known: Option<PageLength> = ui.data(|data| data.get_temp(id));
    let long = known
        .as_ref()
        .is_some_and(|known| known.content > room.height() + 1.0 && !known.headings.is_empty());
    let width = if beside {
        (room.width() - LEGEND).min(widest)
    } else {
        room.width()
    };
    if long && !beside {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = controls::dropdown(ui, "On this page");
                let titles = known.as_ref().map(PageLength::titles);
                shown::thing(ui.ctx(), |thing| {
                    thing.legend_button = Some(button.rect);
                    thing.legend = titles.unwrap_or_default();
                });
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
        keep_keys_in_sight(ui, id.with("keys at"));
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

fn widest_of(table: &str) -> f32 {
    match table {
        ShopDef::TABLE | RecipeBookDef::TABLE => ROWS,
        _ => FIELDS,
    }
}

/// Scrolls to what the keys came to on the page, which may stand out of the window.
fn keep_keys_in_sight(ui: &Ui, id: egui::Id) {
    let focused = ui::keys::focused(ui.ctx()).filter(|at| at.layer_id == ui.layer_id());
    let now = focused.as_ref().map(|at| at.id);
    let before: Option<Option<egui::Id>> = ui.data(|data| data.get_temp(id));
    ui.data_mut(|data| data.insert_temp(id, now));
    if let Some(at) = focused
        && before != Some(now)
        && ui.min_rect().contains(at.rect.center())
        && !ui.clip_rect().contains_rect(at.rect)
    {
        ui.scroll_to_rect(at.rect.expand(BESIDE_KEYS), None);
    }
}

/// How much of the page shows round what the keys came to.
const BESIDE_KEYS: f32 = 24.0;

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
    /// The headings, whether each is the one in view, and no place where any is pressed.
    fn titles(&self) -> Vec<(String, bool, Rect)> {
        let in_view = self.in_view();
        let headings = self.headings.iter().enumerate();
        let told = |(index, (title, _)): (usize, &(String, f32))| {
            (title.clone(), index == in_view, Rect::ZERO)
        };
        headings.map(told).collect()
    }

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
    let titles = known.titles();
    let entries: Vec<LegendEntry> = titles
        .iter()
        .map(|(title, in_view, _)| LegendEntry {
            title,
            in_view: *in_view,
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
    let shapes = editor.shapes;
    let does = DoingList::of(shapes, table);
    let selected_module: Option<usize> = editor.selection.parts.first().and_then(|part| {
        let index = part.strip_prefix(&does?.pointer())?.strip_prefix('/')?;
        index.parse().ok()
    });
    let root = shapes.shape_of(table);
    let Some(reader) = editor.reader() else {
        return;
    };
    let mut held = does.map(|does| (does, does.held(&reader, table, &value)));
    let mut modules_changed = FormChange::default();
    let mut actions = Vec::new();
    let mut changed = FormChange::default();
    let mut typed: Option<TypedWrite> = None;
    let played_as = editor.remembered().and_then(|game| game.play_as.clone());
    let mut ops: Vec<ModuleOp> = Vec::new();
    let settles;
    {
        let Editor {
            project,
            form,
            shapes,
            views,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
            .editing(table, Some(key))
            .page_of(key, ui.available_width());
        cx.speaker = speaker_of(table, key);
        cx.played_as = played_as;
        let laid = cx.laid.clone();
        cx.terms = cx.state.terms(project, key, |project| {
            terms_of(project, (table, key), &value, laid.as_deref())
        });
        settles = cx.terms.settles;
        ui.push_id(("row", table, key), |ui| {
            forms::error_line(ui, &mut cx, "");
            let mut hidden = drawn_apart(project, table, key);
            hidden.extend(does.map(DoingList::key));
            let absent = forms::fields(ui, &mut cx, root, &mut value, "", &hidden, &mut changed);
            changed |= apart(ui, &mut cx, (table, key), views, &mut value, &mut typed);
            if let Some((does, held)) = &mut held {
                let raw = value.get(does.key()).cloned().unwrap_or(Value::Null);
                let shown = (*does, table, key);
                modules_changed |=
                    modules::show(ui, &mut cx, shown, (&raw, held), &mut ops, selected_module);
            }
            let kinds = match &held {
                Some((does, Ok(held))) => modules::kinds(&cx, *does, table, held),
                _ => Vec::new(),
            };
            if absent.is_empty() && kinds.is_empty() {
                return;
            }
            ui.add_space(6.0);
            let offered: Vec<&str> = (absent.iter())
                .filter_map(AbsentPart::offered)
                .chain(
                    kinds
                        .iter()
                        .filter_map(|kind| kind.blocked.is_none().then_some(kind.title.as_str())),
                )
                .collect();
            let button = ui
                .horizontal(|ui| {
                    let button = controls::marked(ui, Mark::Plus, "Add");
                    let names = face::small_faint(offered.join(" · "));
                    ui.add(egui::Label::new(names).truncate().selectable(false));
                    button
                })
                .inner;
            shown::thing(ui.ctx(), |thing| {
                thing.add = Some(button.rect).filter(|rect| ui.clip_rect().intersects(*rect));
            });
            forms::add_refused(ui, &mut cx, &button, "");
            let mut picked = None;
            egui::Popup::from_toggle_button_response(&button)
                .id(ui.id().with("add"))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .width(forms::ADDS_WIDTH)
                .show(|ui| picked = forms::adds(ui, &absent, &kinds));
            let part = picked.and_then(Added::part);
            changed |= forms::add_part(ui, &mut cx, &button, &absent, part, &mut value);
            if let (Some(Added::Kind(index)), Some((does, Ok(held)))) = (picked, &mut held) {
                modules_changed |= modules::add(&mut cx, *does, table, held, index);
            }
        });
    }
    for said in std::mem::take(&mut editor.form.status) {
        let name = editor.name_of(key);
        editor.tell(format!("{name} › {said}"));
    }
    if let Some(refused) = editor.form.refused_undrawn() {
        editor.warn(refused);
    }
    if let Some((does, Ok(held))) = &mut held {
        for op in ops {
            match op {
                ModuleOp::Copy(index) => {
                    editor.clipboard = Some(Clipboard::Modules(ModuleClip {
                        from: key.to_owned(),
                        modules: vec![held[index].clone()],
                    }));
                    editor.tell("Module copied");
                }
                ModuleOp::Paste => {
                    paste_modules(editor, *does, (table, key), held, &mut modules_changed);
                }
            }
        }
        if modules_changed.is_some() {
            match does.with(&reader, table, &value, held) {
                Ok(with) => {
                    value = with;
                    changed |= modules_changed;
                }
                Err(error) => editor.warn(error),
            }
        }
    }
    if changed.is_some()
        && let (Some(settles), Some(project)) = (settles, &editor.project)
    {
        settles(project, &mut value);
    }
    if let Some(write) = typed {
        write(editor);
    } else if changed.is_some() {
        let label = changed.label(&editor.name_of(key)).unwrap_or_default();
        write_changed(
            editor,
            (table, key),
            ContentEdit::new(label),
            &changed,
            value,
        );
    }
    for action in actions {
        act(editor, action, table, key);
    }
}

/// What the page of the thing at `key` knows of its fields by its kind.
fn terms_of(
    project: &Project,
    (table, key): (&str, &str),
    value: &Value,
    laid: Option<&LaidFields>,
) -> PageTerms {
    match table {
        // What every thing of a kind starts from is no thing of it: nothing is ruled out there.
        _ if registry().default_of(key).is_some() => PageTerms::default(),
        ItemDef::TABLE => item::terms::terms_of(project, value),
        SkillDef::TABLE => skill::terms_of(project, key, value, laid),
        StatusEffectDef::TABLE => status::terms_of(project, value),
        ShopDef::TABLE => shop::terms_of(),
        RecipeBookDef::TABLE => recipe_book::terms_of(),
        TestCharacterDef::TABLE => character::terms_of(project, value),
        ClassDef::TABLE => {
            let own = laid.is_some_and(|laid| laid.is_own(field!(ClassDef, xp)));
            class::terms_of(value, own)
        }
        _ => world::terms_of(table, laid).unwrap_or_default(),
    }
}

/// Writes the thing at `key` laid as `value`, keeping in its box what the game refuses.
fn write_changed(
    editor: &mut Editor,
    (table, key): (&str, &str),
    mut edit: ContentEdit,
    changed: &FormChange,
    value: Value,
) {
    let label = edit.label.clone();
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let default = registry().default_of(key).is_some();
    if default {
        edit.write_json(key, &registry().own_fields(table, value.clone()));
    } else {
        edit.write_laid(project, key, &value);
    }
    let Some(pointer) = &changed.0 else {
        return;
    };
    let adder = editor.form.take_adder(pointer);
    let held = value.pointer(pointer);
    match editor.try_apply(edit) {
        Ok(()) => {
            let reach_told = default
                .then(|| tell_reached(editor, key, pointer, &value))
                .flatten();
            editor.form.made(MadeLast {
                label,
                changed: pointer.clone(),
                adder,
                reach_told,
            });
        }
        Err(reason) => match (held.and_then(in_a_box), adder) {
            (Some(text), _) => editor.form.refuse(pointer, text, reason),
            (None, Some(adder)) => editor.form.refuse_add(label, &adder, reason),
            (None, None) => {
                editor.form.refuse_pick(pointer, &reason);
                editor.warn(format!("{label}: refused · {reason}"));
            }
        },
    }
}

/// Tells how many things the change at `pointer` of the default file at `key` reaches, the first
/// time one of its lists is changed, as nothing on the page of any of them says so: the list it
/// told of, when it did.
fn tell_reached(editor: &mut Editor, key: &str, pointer: &str, value: &Value) -> Option<String> {
    let Editor { project, form, .. } = &mut *editor;
    let starts = project
        .as_ref()
        .and_then(|project| form.starts(project, key))?;
    let ends = pointer.match_indices('/').map(|(at, _)| at).skip(1);
    let mut places = ends.chain([pointer.len()]).map(|end| &pointer[..end]);
    let list = places.find(|place| value.pointer(place).is_some_and(Value::is_array));
    let (list, uses) = list.and_then(|list| Some((list, starts.use_of(list)?)))?;
    if !form.lists_told.insert(list.to_owned()) {
        return None;
    }
    let field = schema::title(list.rsplit('/').next().unwrap_or_default());
    let things = words::counted(starts.things, &starts.one);
    editor.tell_undoable(format!(
        "{field}: this list reaches {} of {things}, all that state none of their own",
        words::thousands(uses.taken),
    ));
    Some(list.to_owned())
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
type TypedWrite = Box<dyn FnOnce(&mut Editor)>;

/// The fields of a thing of `table` a part of its page or of the view beside it edits, which the
/// form of its type leaves out: none while the thing lacks what it can't be without, as those parts
/// work on it whole.
fn drawn_apart(project: &Project, table: &str, key: &str) -> Vec<&'static str> {
    if table == BodyDef::TABLE && registry().default_of(key).is_none() {
        return project
            .read_so_far::<BodyDef>(key)
            .map_or_default(|body| page::apart(&body));
    }
    let reads = match table {
        ClassDef::TABLE => project.read::<ClassDef>(key).is_ok(),
        TestCharacterDef::TABLE => project.read::<TestCharacterDef>(key).is_ok(),
        VfxDef::TABLE => project.read::<VfxDef>(key).is_ok(),
        VfxShaderDef::TABLE => project.read::<VfxShaderDef>(key).is_ok(),
        SfxDef::TABLE => project.read::<SfxDef>(key).is_ok(),
        NpcDef::TABLE => project.read::<NpcDef>(key).is_ok(),
        PropDef::TABLE => project.read::<PropDef>(key).is_ok(),
        _ => false,
    };
    let apart: &[&str] = match table {
        _ if !reads || registry().default_of(key).is_some() => &[],
        ClassDef::TABLE => field_names!(ClassDef, look),
        TestCharacterDef::TABLE => field_names!(TestCharacterDef, look),
        VfxDef::TABLE => &EFFECT_FIELDS,
        VfxShaderDef::TABLE => field_names!(VfxShaderDef, params),
        SfxDef::TABLE => field_names!(SfxDef, volume, pitch),
        NpcDef::TABLE => field_names!(NpcDef, look, size),
        PropDef::TABLE => field_names!(PropDef, materials, footprint),
        _ => &[],
    };
    apart.to_vec()
}

fn apart(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, key): (&str, &str),
    views: &mut EditorViews,
    value: &mut Value,
    typed: &mut Option<TypedWrite>,
) -> FormChange {
    if drawn_apart(cx.project, table, key).is_empty() {
        return FormChange::default();
    }
    match table {
        SfxDef::TABLE => {
            let (changed, asked) = sound::fields(ui, cx, key, &mut views.sound, value);
            let name = forms::name_of_thing(cx.project, key);
            let key = key.to_owned();
            if let Some(asked) = asked {
                *typed = Some(Box::new(move |editor| sound::act(editor, &key, asked)));
            } else if let Some(label) = changed.label(&name) {
                let value = value.clone();
                *typed = Some(Box::new(move |editor| {
                    let edit = ContentEdit::new(label).merging();
                    write_changed(editor, (SfxDef::TABLE, &key), edit, &changed, value);
                }));
            }
            FormChange::default()
        }
        VfxDef::TABLE => {
            let view = views.vfx.pages.entry(key.to_owned()).or_default();
            vfx::page::effect_fields(ui, cx, value, view)
        }
        VfxShaderDef::TABLE => vfx::shader_params(ui, cx, value),
        _ => FormChange::default(),
    }
}

/// Unfolds every card of the page of the thing at `key` that holds what is at `pointer`.
pub(crate) fn unfold_to(editor: &mut Editor, key: &str, pointer: &str) {
    let ends = pointer.match_indices('/').map(|(at, _)| at).skip(1);
    for end in ends.chain([pointer.len()]) {
        let card = format!("{key}{}", &pointer[..end]);
        editor.form.folded.remove(&card);
        editor.form.unfolded.insert(card);
    }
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
        FormAction::Hear(sound) => editor.views.sound.play.push(sound),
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
            name,
        } => {
            let place = (key.to_owned(), forms::plain_pointer(&path));
            if let Err(error) = new_thing_into(editor, &into_table, &name, &[place]) {
                editor.warn(error);
            }
        }
        FormAction::NewLetters { path, name } => {
            let pointer = forms::plain_pointer(&path);
            if let Err(error) = letters::make(editor, key, &pointer, &name) {
                editor.warn(error);
            }
        }
        FormAction::OpenLetters(folder) => editor.open_page(EditorPage::Letters { folder }),
        FormAction::TakeFile { kind, path } => {
            take_file(
                editor,
                kind,
                &[(key.to_owned(), forms::plain_pointer(&path))],
            );
        }
        FormAction::NewBase { name } => {
            if let Err(error) = crate::rows::new_base(editor, table, key, &name) {
                editor.warn(error);
            }
        }
        FormAction::BackToInherited { pointer } => {
            let name = editor.name_of(key);
            let label = FormChange::at(&pointer).label(&name).unwrap_or_default();
            let without = editor
                .reader()
                .and_then(|reader| reader.without(key, &pointer));
            if let Some(without) = without {
                let mut edit = ContentEdit::new(label);
                edit.hold(key, without);
                editor.apply(edit);
            }
        }
        FormAction::LetChoose { pointer } => {
            if let Err(error) = vfx::let_choose(editor, key, &pointer) {
                editor.warn(error);
            }
        }
        FormAction::RenameValue { from, to } => {
            if let Err(error) = vfx::rename_value(editor, key, &from, &to) {
                editor.warn(error);
            }
        }
        FormAction::RemoveValue(name) => {
            if let Err(error) = vfx::remove_value(editor, key, &name) {
                editor.warn(error);
            }
        }
        FormAction::TakeStarters { pointer } => {
            if let Err(error) = findings::take_starters(editor, table, &[pointer]) {
                editor.warn(error);
            }
        }
        FormAction::OpenThoseWith {
            table,
            pointer,
            values,
        } => spreadsheet::open_narrowed(editor, table, pointer, &values),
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

/// Asks for a file of `kind` and has each of `places` name it, brought into the game.
/// The file of `kind` its user picks from outside the game.
pub(crate) fn file_from_outside(kind: AssetKind) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .set_title("Take one from a file")
        .add_filter(<&str>::from(kind), kind.extensions())
        .pick_file()
}

fn take_file(editor: &mut Editor, kind: AssetKind, places: &[(String, String)]) {
    if let Some(source) = file_from_outside(kind)
        && let Err(error) = crate::rows::take_file_into(editor, kind, &source, places)
    {
        editor.warn(error);
    }
}

fn paste_modules(
    editor: &mut Editor,
    does: DoingList,
    (table, key): (&str, &str),
    list: &mut Vec<Value>,
    changed: &mut FormChange,
) {
    let Some(Clipboard::Modules(clip)) = editor.clipboard.clone() else {
        editor.warn("Nothing copied");
        return;
    };
    let from = clip.from;
    let shapes = editor.shapes;
    let root = shapes.shape_of(table);
    for module in &clip.modules {
        let tag = TypeTag::of_json(module).unwrap_or_default();
        let Some(rule) = does.rule(table, module) else {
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
                *changed = FormChange::at(&does.pointer());
            }
        }
    }
}
