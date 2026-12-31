//! The page of a thing: what stands at its head, its fields and what it could have besides, drawn
//! from its kind over what is laid for it.

mod bars;
pub(crate) mod built;
pub mod categories;
mod grounds;
pub(crate) mod head;
pub mod preview;
mod quest_line;
mod reads;
pub mod rows;
pub mod settings;
mod styles;
pub mod tune;
pub mod usages;

use std::ops::Range;
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{AssetKind, ContentFile, fields_file, table_of};
use engine::core::vfx::{VfxDef, VfxShaderDef};
use engine::systems::actor::LookDef;
use engine::systems::actor::body::BodyDef;
use engine::systems::area::AreaDef;
use engine::systems::area::prop::PropDef;
use engine::systems::build::BuildingDef;
use engine::systems::class::ClassDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::item::ItemDef;
use engine::systems::memory::MemoryListDef;
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::quest::QuestDef;
use engine::systems::registry;
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use engine::{field, field_name, field_names};
use serde_json::Value;
use ui::controls;
use ui::egui::{self, Rect, Ui};
use ui::glyph::{self, Mark};
use ui::legend::{self, LegendEntry};
use ui::{face, panel, space, theme, words};

pub use self::rows::show_rows_tab;
use crate::app::{Editor, PlacePick};
use crate::does::follow_input;
use crate::does::run::PlayerPlace;
use crate::findings;
use crate::forms::{
    self, AbsentPart, FormAction, FormChange, FormCx, FormState, LaidFields, MadeLast, PageTerms,
};
use crate::play;
use crate::project::{ContentEdit, Project};
use crate::rows::new_thing_into;
use crate::shown;
use crate::tabs::{EditorPage, page_in_front};
use crate::views::EditorViews;
use crate::views::body::page;
use crate::views::sheet as import_sheet;
use crate::views::sound;
use crate::views::vfx::page::EFFECT_FIELDS;
use crate::views::{
    character, class, item, letters, look, memories, recipe_book, shop, skill, spreadsheet, status,
    vfx, world,
};

/// The widest a page's fields are laid out: any wider, and what stands beside a box strays from it.
const FIELDS: f32 = 680.0;
/// The widest they are where the page is a table of rows with many cells.
const ROWS: f32 = 960.0;
/// The least room the fields keep beside a legend.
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
        preview::heading(editor, ui, table);
        preview::show(editor, ui, table, key);
        crate::does::run::player(editor, ui, table, key, PlayerPlace::UnderPreview);
        preview::reads(editor, ui, table, key);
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
    if editor.whole_script().is_some() {
        panel::whole_column(ui, |ui| {
            padded(ui, |ui| row_form(editor, ui, (table, key), 0..usize::MAX));
        });
        return;
    }
    panel::page_column(ui, "thing page", |ui| {
        padded(ui, |ui| show_row_after(editor, ui, table, key, first));
    });
}

pub(crate) fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            space::starts(ui);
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
    if editor.whole_script().is_some() {
        row_form(editor, ui, (table, key), 0..usize::MAX);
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
        ui.label(theme::muted(format!("{} is gone", editor.name_of(key))));
        return;
    }
    let Some(found) = findings::of_thing(editor, key) else {
        let name = editor.name_of(key);
        ui.label(theme::muted(format!("{name} can't be read")));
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
    with_legend(
        editor,
        ui,
        (key, &name),
        |editor, ui| {
            first(editor, ui);
            let mut from = 0;
            for (place, category, draws) in drawn_by_views(editor, table, key) {
                row_form(editor, ui, (table, key), from..place);
                FormState::in_category(editor, ui, category, |editor, ui| draws(editor, ui, key));
                from = place + 1;
            }
            row_form(editor, ui, (table, key), from..usize::MAX);
            if table == QuestDef::TABLE {
                quest_line::show(editor, ui, key);
            }
        },
        |editor, ui, button, lacks| {
            edit_row(editor, ui, (table, key, usize::MAX), |ui, cx, value, _| {
                forms::adder(ui, cx, button, &lacks, (value, ""))
            });
        },
    );
}

/// Draws a part of the page of the thing at a path.
pub(crate) type DrawsPart = fn(&mut Editor, &mut Ui, &str);

/// The fields of the thing at `key` a view draws within its page, each by its place among them all
/// and the category it stands in, in the order of the page.
fn drawn_by_views(
    editor: &mut Editor,
    table: &str,
    key: &str,
) -> Vec<(usize, &'static str, DrawsPart)> {
    if registry().default_of(key).is_some() {
        return Vec::new();
    }
    let parts: Vec<(&str, DrawsPart)> = match table {
        BodyDef::TABLE => page::parts(editor, key),
        NpcDef::TABLE => vec![(field_name!(NpcDef, look), |editor, ui, key| {
            if let Some(look) = look::on_page::<NpcDef>(editor, ui, key) {
                write_look(editor, key, &look);
            }
        })],
        _ => Vec::new(),
    };
    let terms = PageTerms {
        categories: categories::of(table),
        ..PageTerms::default()
    };
    let mut parts: Vec<_> = parts
        .into_iter()
        .filter_map(|(field, draws)| {
            let (category, place) = terms.category(field)?;
            Some((place, category.title, draws))
        })
        .collect();
    parts.sort_by_key(|(place, ..)| *place);
    parts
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
    let hidden: Vec<&str> = registry().name_field(table).into_iter().collect();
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

/// The fields of the page of the thing at `key`, which scroll across the whole view, with the legend
/// of them floating at its top right wherever the view is wide enough for both, those above the
/// first heading under its `name`. The legend never stands on a field: it gives way to fields that
/// take its room. What the page can be given more stands beside the legend, or in its place, and
/// `adds` what is picked of that.
fn with_legend(
    editor: &mut Editor,
    ui: &mut Ui,
    (key, name): (&str, &str),
    fields: impl FnOnce(&mut Editor, &mut Ui),
    adds: impl FnOnce(&mut Editor, &mut Ui, &egui::Response, Vec<AbsentPart>),
) {
    let id = ui.id().with(("page", key));
    let mut adds_at = editor.form.adds_at.take();
    let line = id.with("adds on a line of its own");
    if adds_at.is_none() && ui.data(|data| data.get_temp(line).unwrap_or(false)) {
        adds_at = Some(forms::beside_adder(ui, |_| ()));
        space::group(ui);
    }
    let room = ui.available_rect_before_wrap();
    // The page's margin is within the view, and what widens a column is held along its edge.
    let edge = ui.clip_rect().right() - ui.style().interaction.resize_grab_radius_side;
    let view = room.with_max_x(edge);
    let bar = ui.spacing().scroll.allocated_width();
    let clear = view.with_max_x(edge - bar - BESIDE_BAR);
    let known: Option<PageLength> = ui.data(|data| data.get_temp(id));
    let least = known.map_or(LEAST_FIELDS, |known| known.least);
    let aside = clear.width() - legend::ROOM;
    let beside = aside >= least;
    let widest = table_of(key).map_or(FIELDS, widest_of);
    let width = if beside {
        aside.min(widest)
    } else {
        clear.width()
    };
    let goal: Option<f32> = ui.data_mut(|data| data.remove_temp(id.with("goal")));
    let mut area = egui::ScrollArea::new([clear.width() < least, true])
        .id_salt(("page", key))
        .auto_shrink([false, false]);
    if let Some(goal) = goal.or(editor.form.scroll.goal()) {
        area = area.vertical_scroll_offset(goal);
    }
    editor.form.begin_pass();
    let mut page = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(view));
    let scrolled = area.show(&mut page, |ui| {
        ui.set_width(width);
        let top = ui.min_rect().top();
        fields(editor, ui);
        keep_keys_in_sight(ui, id.with("keys at"));
        let mut headings: Vec<(String, f32)> = std::mem::take(&mut editor.form.headings)
            .into_iter()
            .map(|heading| (heading.title, heading.rect.top() - top))
            .collect();
        if headings.first().is_some_and(|(_, first)| *first > REACHED) {
            headings.insert(0, (name.to_owned(), 0.0));
        }
        flash_heading(ui, id, top, &headings);
        headings
    });
    editor.form.scroll.drawn(ui, scrolled.state.offset.y);
    ui.advance_cursor_after_rect(room);
    let headings = scrolled.inner;
    let wide = scrolled.content_size.x;
    let covered = beside && wide > aside + legend::GAP / 2.0;
    if covered {
        ui.ctx()
            .request_discard("the legend gives its room to what stood under it");
    }
    let length = PageLength {
        least: if covered { wide } else { least },
        content: scrolled.content_size.y,
        offset: scrolled.state.offset.y,
        window: scrolled.inner_rect.height(),
        headings,
    };
    ui.data_mut(|data| data.insert_temp(id, length));
    if beside {
        legend_of(&mut page, id, clear);
    }
    let lacks = std::mem::take(&mut editor.form.page_adds);
    if adds_at.is_none() && !lacks.is_empty() {
        ui.data_mut(|data| data.insert_temp(line, true));
        ui.ctx()
            .request_discard("a page without a head has what adds to it on a line over it");
    }
    if let Some(corner) = adds_at
        && let Some((mut there, button)) = forms::corner_button(&mut page, corner, &lacks, "")
    {
        adds(editor, &mut there, &button, lacks);
    }
    if let Some(refused) = editor.form.refused_undrawn() {
        editor.warn(refused);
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

/// How far down a page its first heading may stand with nothing above it that needs one.
const REACHED: f32 = 24.0;
/// Between what stands on the page and its scroll bar.
const BESIDE_BAR: f32 = 6.0;

/// How long a page was as it was drawn last, how far it was scrolled and where its headings stand.
#[derive(Clone)]
struct PageLength {
    /// The least room its fields take, once they are found to take more than any page does.
    least: f32,
    content: f32,
    offset: f32,
    window: f32,
    headings: Vec<(String, f32)>,
}

impl PageLength {
    fn scrolls(&self) -> bool {
        self.content > self.window + 1.0
    }

    /// Whether any of the part under the heading at `index` is in the window.
    fn in_view(&self, index: usize) -> bool {
        let top = self.headings[index].1;
        let next = self.headings.get(index + 1);
        let bottom = next.map_or(self.content, |(_, next)| *next);
        top + SLIVER < self.offset + self.window && bottom > self.offset + SLIVER
    }
}

/// How much of a part may stand in the window with nothing of it to be seen yet.
const SLIVER: f32 = 12.0;

/// A heading picked on the legend that the page can't scroll up to the top of the window.
#[derive(Clone, Copy)]
struct HeadingFlash {
    heading: usize,
    since: f64,
}

/// How long it is lit for, in seconds.
const FLASH: f64 = 1.2;

fn flash_heading(ui: &Ui, id: egui::Id, top: f32, headings: &[(String, f32)]) {
    let Some(flash) = ui.data(|data| data.get_temp::<HeadingFlash>(id.with("flash"))) else {
        return;
    };
    let left = 1.0 - (ui.input(|input| input.time) - flash.since) / FLASH;
    let heading = headings.get(flash.heading).filter(|_| left > 0.0);
    let Some((_, at)) = heading else {
        ui.data_mut(|data| data.remove::<HeadingFlash>(id.with("flash")));
        return;
    };
    let across = ui.min_rect().x_range();
    let band = egui::Rangef::new(top + at, top + at + controls::CONTROL_HEIGHT);
    let color = ui::ink::wash(theme::ACCENT, 0.35 * left as f32);
    let place = Rect::from_x_y_ranges(across, band);
    ui.painter().rect_filled(place, controls::RADIUS, color);
    ui.ctx().request_repaint();
}

/// Draws the legend of the page `id`, where it has more than its window shows: whether it did.
fn legend_of(ui: &mut Ui, id: egui::Id, view: Rect) {
    let Some(known) = ui.data(|data| data.get_temp::<PageLength>(id)) else {
        return;
    };
    if known.headings.is_empty() || !known.scrolls() {
        return;
    }
    let headings = known.headings.iter().enumerate();
    let entries: Vec<LegendEntry> = headings
        .map(|(index, (title, _))| LegendEntry {
            title,
            in_view: known.in_view(index),
        })
        .collect();
    let (rects, picked) = legend::show(ui, view, &entries);
    shown::thing(ui.ctx(), |thing| {
        thing.legend = entries
            .iter()
            .zip(&rects)
            .map(|(entry, rect)| (entry.title.to_owned(), entry.in_view, *rect))
            .collect();
    });
    if let Some(picked) = picked {
        let most = (known.content - known.window).max(0.0);
        let at = known.headings[picked].1;
        let goal = at.min(most);
        if at > most {
            let since = ui.input(|input| input.time);
            let flash = HeadingFlash {
                heading: picked,
                since,
            };
            ui.data_mut(|data| data.insert_temp(id.with("flash"), flash));
        }
        ui.data_mut(|data| data.insert_temp(id.with("goal"), goal));
        ui.ctx().request_repaint();
    }
}

/// Draws the fields of the thing at `key` whose places among them all are `stretch`, or its script
/// alone where that has all the room there is.
fn row_form(editor: &mut Editor, ui: &mut Ui, (table, key): (&str, &str), stretch: Range<usize>) {
    let whole = editor.whole_script();
    let mut typed: Option<TypedWrite> = None;
    let ends = stretch.end == usize::MAX;
    let part = stretch.start;
    edit_row(editor, ui, (table, key, part), |ui, cx, value, views| {
        if let Some(thing) = &whole {
            return crate::does::show_whole(ui, cx, cx.root, value, thing);
        }
        if stretch.start == 0 {
            forms::error_line(ui, cx, "");
            crate::does::under_name(ui, cx);
        }
        let hidden = drawn_apart(cx.project, table, key);
        cx.stretch = Some(stretch);
        let (changed, lacks) = cx.lacking(|cx| {
            let mut changed = forms::object_without(ui, cx, cx.root, value, "", &hidden);
            if ends {
                changed |= apart(ui, cx, (table, key), views, value, &mut typed);
            }
            changed
        });
        cx.state.page_adds.extend(lacks);
        let categories = categories::of(table);
        cx.state.page_adds.sort_by_key(|part| {
            categories
                .iter()
                .position(|one| Some(one.title) == part.category)
        });
        changed
    });
    if let Some(write) = typed {
        write(editor);
    }
    if whole.is_none() && ends {
        if table == MemoryListDef::TABLE {
            memories::of_list(editor, ui, key);
        }
        crate::does::run::player(editor, ui, table, key, PlayerPlace::EndOfPage);
    }
}

/// Works on the thing at `key` with `edit` in the form of its page, or the `part` of it that begins
/// at that field, writes what that changes and does what it asks for.
fn edit_row(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key, part): (&str, &str, usize),
    edit: impl FnOnce(&mut Ui, &mut FormCx, &mut Value, &mut EditorViews) -> FormChange,
) {
    let Some(mut value) = editor.fields_json(key) else {
        return;
    };
    let shapes = editor.shapes;
    let root = shapes.shape_of(table);
    let mut actions = Vec::new();
    let played_as = play::current_character(editor);
    let settles;
    let changed = {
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
        cx.played_as = played_as;
        let laid = cx.laid.clone();
        cx.terms = cx.state.terms(project, key, |project| {
            terms_of(project, (table, key), &value, laid.as_deref())
        });
        settles = cx.terms.settles;
        ui.push_id(("row", table, key, part), |ui| {
            edit(ui, &mut cx, &mut value, views)
        })
        .inner
    };
    for said in std::mem::take(&mut editor.form.status) {
        let name = editor.name_of(key);
        editor.warn(format!("{name} › {said}"));
    }
    if changed.is_some() {
        if let (Some(settles), Some(project)) = (settles, &editor.project) {
            settles(project, &mut value);
        }
        let label = changed.label(&editor.name_of(key)).unwrap_or_default();
        let edit = ContentEdit::new(label);
        write_changed(editor, (table, key), edit, &changed, value);
    }
    for action in actions {
        act(editor, action, table, key);
    }
}

impl Editor {
    /// The part of the thing on the page in front whose script has the room of the list and of the
    /// page, by where it stands in the thing's file: none while no script does.
    pub(crate) fn whole_script(&self) -> Option<String> {
        let front = page_in_front(self)?;
        let (_, key) = front.row()?;
        let mut scripts = self.form.scripts.iter();
        scripts.find_map(|(at, view)| {
            let within = at.strip_prefix(&key)?;
            let thing = crate::does::thing_of_script(within)?;
            view.whole.then(|| thing.to_owned())
        })
    }

    /// Gives the list and the page the room back that a script has.
    pub(crate) fn leave_whole_script(&mut self) {
        for view in self.form.scripts.values_mut() {
            view.whole = false;
        }
    }
}

/// What the page of the thing at `key` knows of its fields by its kind.
fn terms_of(
    project: &Project,
    (table, key): (&str, &str),
    value: &Value,
    laid: Option<&LaidFields>,
) -> PageTerms {
    PageTerms {
        categories: categories::of(table),
        ..known_of(project, (table, key), value, laid)
    }
}

fn known_of(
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
        BuildingDef::TABLE => built::terms_of(project, key),
        _ => world::terms_of(project, table, value, laid)
            .unwrap_or_else(|| crate::does::terms_of(project, (table, key))),
    }
}

/// Writes `look` as the look of the creature at `key`, as its page writes any field of it: the
/// creature may be one that doesn't read yet.
fn write_look(editor: &mut Editor, key: &str, look: &LookDef) {
    let written = editor.reader().and_then(|reader| reader.to_json(look).ok());
    let (Some(mut value), Some(look)) = (editor.fields_json(key), written) else {
        return;
    };
    if let Some(fields) = value.as_object_mut() {
        fields.insert(field_name!(NpcDef, look).to_owned(), look);
    }
    let label = format!("Edit the look of {}", editor.name_of(key));
    let changed = FormChange::at(field!(NpcDef, look));
    let edit = ContentEdit::new(label).merging();
    write_changed(editor, (NpcDef::TABLE, key), edit, &changed, value);
}

/// Writes the thing at `key` laid as `value`, keeping in its box what the game refuses.
fn write_changed(
    editor: &mut Editor,
    (table, key): (&str, &str),
    mut edit: ContentEdit,
    changed: &FormChange,
    mut value: Value,
) {
    let label = edit.label.clone();
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let default = registry().default_of(key).is_some();
    if default {
        edit.write_json(key, &registry().own_fields(table, value.clone()));
    } else {
        follow_input(project, &mut edit, (table, key), &mut value);
        edit.write_laid(project, key, &value);
    }
    let Some(pointer) = &changed.0 else {
        return;
    };
    let adder = editor.form.take_adder(pointer);
    let typed = editor.form.take_typed(pointer);
    match editor.try_apply(edit) {
        Ok(()) => {
            editor.form.made(MadeLast {
                label,
                changed: pointer.clone(),
                typed,
                adder,
            });
        }
        Err(reason) => match (typed.or_else(|| in_a_box(value.pointer(pointer)?)), adder) {
            (Some(text), _) => editor.form.refuse(pointer, text, reason),
            (None, Some(adder)) => editor.form.refuse_add(label, &adder, reason),
            (None, None) => {
                editor.form.refuse_pick(pointer, &reason);
                editor.warn(format!("{label}: refused · {reason}"));
            }
        },
    }
}

/// `value` as its box shows it, for one that is typed in a box.
fn in_a_box(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => number.as_f64().map(words::figure),
        _ => None,
    }
}

/// A change a kind's own part of a page made to the file as its type, written once the page is
/// drawn.
type TypedWrite = Box<dyn FnOnce(&mut Editor)>;

/// The fields of a thing of `table` a part of its page or of the view beside it edits, which the
/// form of its type leaves out. A part of the page itself works on the thing whole, so its fields
/// stand in the form while the thing lacks what it can't be without. What the view beside edits
/// comes to the form only while what is wrong is in it, so that no card comes and goes on the page
/// as a value elsewhere on it is filled in.
fn drawn_apart(project: &Project, table: &str, key: &str) -> Vec<&'static str> {
    if table == MemoryListDef::TABLE {
        return field_names!(MemoryListDef, name, memories).to_vec();
    }
    if registry().default_of(key).is_some() {
        return Vec::new();
    }
    if table == BodyDef::TABLE {
        return project
            .read_so_far::<BodyDef>(key)
            .map_or_default(|body| page::apart(&body));
    }
    let (apart, reads): (&[&'static str], bool) = match table {
        ClassDef::TABLE => (
            field_names!(ClassDef, look),
            project.read::<ClassDef>(key).is_ok(),
        ),
        TestCharacterDef::TABLE => (
            field_names!(TestCharacterDef, look),
            project.read::<TestCharacterDef>(key).is_ok(),
        ),
        VfxDef::TABLE => (&EFFECT_FIELDS, project.read::<VfxDef>(key).is_ok()),
        VfxShaderDef::TABLE => (
            field_names!(VfxShaderDef, params),
            project.read::<VfxShaderDef>(key).is_ok(),
        ),
        SfxDef::TABLE => (
            field_names!(SfxDef, volume, pitch),
            project.read::<SfxDef>(key).is_ok() || sound::lacks_only_its_clip(project, key),
        ),
        NpcDef::TABLE => (
            field_names!(NpcDef, look),
            look::stated(project, key).is_some(),
        ),
        PropDef::TABLE => (
            field_names!(PropDef, materials, footprint),
            project.read::<PropDef>(key).is_ok(),
        ),
        _ => (&[], true),
    };
    let on_the_page = [VfxDef::TABLE, VfxShaderDef::TABLE, SfxDef::TABLE].contains(&table);
    if reads {
        return apart.to_vec();
    }
    if on_the_page {
        return Vec::new();
    }
    let wrong = project.report.as_deref().map_or_else(Vec::new, |report| {
        crate::project::errors_in(report, &fields_file(key))
    });
    let wrong_in = |field: &str| {
        wrong.iter().any(|(pointer, _)| {
            let within = pointer.strip_prefix('/').unwrap_or(pointer);
            within.split('/').next() == Some(field)
        })
    };
    apart
        .iter()
        .copied()
        .filter(|field| !wrong_in(field))
        .collect()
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
            let mut drawn = (FormChange::default(), None);
            cx.in_category(
                ui,
                categories::of(table).last().copied(),
                false,
                |ui, cx| {
                    drawn = sound::fields(ui, cx, key, &mut views.sound, value);
                },
            );
            let (changed, asked) = drawn;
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
        VfxShaderDef::TABLE => {
            let mut changed = FormChange::default();
            cx.in_category(
                ui,
                categories::of(table).last().copied(),
                false,
                |ui, cx| {
                    changed = vfx::shader_params(ui, cx, value);
                },
            );
            changed
        }
        _ => FormChange::default(),
    }
}

/// Unfolds every card of the page of the thing at `key` that holds what is at `pointer`.
pub(crate) fn unfold_to(editor: &mut Editor, key: &str, pointer: &str) {
    if let Some(project) = &editor.project {
        editor.form.follow(project, key);
    }
    let ends = pointer.match_indices('/').map(|(at, _)| at).skip(1);
    for end in ends.chain([pointer.len()]) {
        let card = format!("{key}{}", &pointer[..end]);
        editor.form.folded.remove(&card);
        editor.form.unfolded.insert(card);
    }
}

pub fn act(editor: &mut Editor, action: FormAction, table: &str, key: &str) {
    match action {
        FormAction::Follow(opens, press) => {
            editor.follow(press, |editor| act(editor, *opens, table, key));
        }
        FormAction::OpenRow { table, key } => {
            editor.open_row(&table, &key);
        }
        FormAction::OpenPlace(place) => editor.open_at(&place, false),
        FormAction::Hear(sound) => editor.views.sound.play.push(sound),
        FormAction::FindGround(sought) => editor.find_ground(sought),
        FormAction::PickPlace { path, area } => {
            editor.pick = Some(PlacePick {
                file: fields_file(key),
                pointer: path,
            });
            if let Some(area) = area {
                editor.open_page_apart(EditorPage::for_row(AreaDef::TABLE, &area));
            }
        }
        FormAction::NewRow {
            table: into_table,
            path,
            name,
            home,
        } => {
            let place = (key.to_owned(), forms::plain_pointer(&path));
            let made = new_thing_into(editor, &into_table, &name, home.as_ref(), &[place]);
            if let Err(error) = made {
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
        FormAction::NewWayToFight { list, out, uses } => {
            let list = forms::plain_pointer(&list);
            let made = crate::does::new_way_to_fight(editor, key, (&list, &out), uses.as_deref());
            if let Err(error) = made {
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
