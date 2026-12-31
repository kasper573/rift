//! The area's own panel, shown while nothing is selected and no card is held: what every area
//! states, the parts it has besides, what happens in it, and the warps into it and out of it. A
//! saved group has none of these.

use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::content::{ContentFile, SETTINGS_FILE, table_of};
use engine::core::ground::{self, GroundSize};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::area::AreaDef;
use engine::systems::interface::InterfaceSettings;
use ui::egui::{self, Ui};
use ui::glyph::Mark;
use ui::input::NumberField;
use ui::{controls, form, link, menu, sheet, theme, words};

use super::area_start::{self, StartAs};
use super::{
    area_parts, area_places, area_select, area_size, area_told, height_import, inspect, nodes,
};
use crate::app::Editor;
use crate::forms::{self, FormAction, FormChange, FormCx, FormState};
use crate::landing::PagePlace;
use crate::tabs::EditorPage;
use crate::thing_menu::{self, MenuOn, ThingMenu};
use crate::{naming, picker, row_form, try_this};

/// What the panel remembers of a view from one frame to the next.
#[derive(Default)]
pub struct PanelState {
    /// The parts added that the area's file states nothing of yet.
    pub(super) added: BTreeSet<&'static str>,
    pub(super) waiting: area_parts::WaitingParts,
    /// The smaller size asked for, which waits to be confirmed for what it cuts off.
    pub(super) cut: Option<GroundSize>,
    pub(super) cuts_off: area_size::CutsOff,
    pub(super) light_open: bool,
    pub(super) select_folded: bool,
    /// The body shown waiting in every slot of character select, by its file.
    pub(super) waits_as: Option<String>,
    pub(super) kept: area_told::KeptTold,
}

impl PanelState {
    /// The size that waits to be confirmed.
    pub fn cut(&self) -> Option<GroundSize> {
        self.cut
    }
}

pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let corner = head(editor, ui, &bundle);
    if table_of(&bundle) != Some(AreaDef::TABLE) {
        form::nothing_selected(
            ui,
            "Select nodes in the scene or on the stage, or arm a kind in the catalogue, to see \
             its fields here.",
        );
        return;
    }
    let is_first = editor.views.area.view(view_key).cache.is_none();
    let project = editor.project.as_ref();
    if is_first && project.is_some_and(|project| !nodes::read_yet(project, &bundle)) {
        ui.spinner();
        return;
    }
    let Some(area) = read(editor, &bundle) else {
        ui.label(theme::muted("This area doesn't load; Problems says why.").size(12.5));
        return;
    };
    editor.form.begin_pass();
    for part in PanelPart::ALL {
        if part == PanelPart::MapAndView && !area_parts::has_any(editor, &bundle, part) {
            area_parts::unseen(editor, ui, &bundle, part);
            continue;
        }
        FormState::in_category(editor, ui, part.title(), |editor, ui| match part {
            PanelPart::Place => {
                shown_as(editor, ui, &bundle);
                name(editor, ui, &bundle, &area);
                size(editor, ui, &bundle, &area);
                area_parts::extras(editor, ui, &bundle, part);
            }
            PanelPart::SkyAndAir => {
                weather(editor, ui, &bundle, &area);
                area_parts::light(editor, ui, view_key, &bundle);
                area_places::sound_card(editor, ui, &bundle);
                area_parts::extras(editor, ui, &bundle, part);
            }
            PanelPart::Ground => {
                ground_under(editor, ui, &bundle);
                if area_told::told(editor, &bundle).is_some_and(|told| told.untouched) {
                    start_as(editor, ui, &bundle);
                }
                area_parts::extras(editor, ui, &bundle, part);
            }
            PanelPart::MapAndView => {
                area_select::card(editor, ui, &bundle);
                area_parts::extras(editor, ui, &bundle, part);
            }
            PanelPart::Behaviour => {
                area_places::whens(editor, ui, &bundle);
                area_places::warps(editor, ui, &bundle);
            }
        });
    }
    area_parts::adder(editor, ui, &bundle, corner);
    editor.form.begin_pass();
}

/// What the fields of an area are sorted under in its panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelPart {
    Place,
    SkyAndAir,
    Ground,
    MapAndView,
    Behaviour,
}

impl PanelPart {
    const ALL: [PanelPart; 5] = [
        PanelPart::Place,
        PanelPart::SkyAndAir,
        PanelPart::Ground,
        PanelPart::MapAndView,
        PanelPart::Behaviour,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PanelPart::Place => "Place",
            PanelPart::SkyAndAir => "Sky and air",
            PanelPart::Ground => "Ground",
            PanelPart::MapAndView => "Map and view",
            PanelPart::Behaviour => "Behaviour",
        }
    }
}

/// The area at `bundle` as its files read now.
pub(super) fn read(editor: &Editor, bundle: &str) -> Option<Arc<AreaDef>> {
    editor.read_so_far::<AreaDef>(bundle)
}

/// Writes the fields of the area at `bundle` as `change` leaves them, as a step labelled `label`.
pub(super) fn change(
    editor: &mut Editor,
    label: &str,
    bundle: &str,
    change: impl FnOnce(&mut AreaDef),
) -> bool {
    let Some(area) = read(editor, bundle) else {
        return false;
    };
    let mut changed = (*area).clone();
    change(&mut changed);
    editor.write_area_fields(label, bundle, Arc::new(changed))
}

/// Draws with `add` the forms of values the area's own file states, then does what they asked for.
pub(super) fn area_form<R>(
    editor: &mut Editor,
    bundle: &str,
    add: impl FnOnce(&mut FormCx) -> R,
) -> Option<R> {
    let mut actions = Vec::new();
    let made = {
        let Editor {
            project,
            form,
            shapes,
            ..
        } = editor;
        let project = project.as_ref()?;
        let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
            .editing(AreaDef::TABLE, Some(bundle));
        add(&mut cx)
    };
    for action in actions {
        row_form::act(editor, in_the_file(action), AreaDef::TABLE, bundle);
    }
    Some(made)
}

/// The sky's part is drawn under a name of its own, while the area's file keeps it in its light.
fn in_the_file(action: FormAction) -> FormAction {
    let moved = |path: String| match path.strip_prefix("/sky/") {
        Some(rest) => format!("/light/{rest}"),
        None => path,
    };
    match action {
        FormAction::NewRow {
            table,
            path,
            name,
            home,
        } => FormAction::NewRow {
            table,
            path: moved(path),
            name,
            home,
        },
        FormAction::TakeFile { kind, path } => FormAction::TakeFile {
            kind,
            path: moved(path),
        },
        action => action,
    }
}

/// Whether the name of the area or the saved group at `bundle` is being typed.
pub(super) fn is_named(editor: &Editor, bundle: &str) -> bool {
    let table = table_of(bundle).unwrap_or(AreaDef::TABLE);
    naming::is_on(editor, &EditorPage::for_row(table, bundle))
}

/// The name of the area or the saved group over the panel, with what is done to it whole, what
/// tries and uses it, and what it still needs.
pub(super) fn head(editor: &mut Editor, ui: &mut Ui, bundle: &str) -> egui::Pos2 {
    let Some(project) = &editor.project else {
        return ui.cursor().min;
    };
    let done = ThingMenu::of(&project.files.index(), bundle);
    let is_area = table_of(bundle) == Some(AreaDef::TABLE);
    let mut picked = None;
    let mut import = false;
    if !is_named(editor, bundle) {
        let name = words::clip(&editor.name_of(bundle), inspect::LONGEST_HEAD);
        let more = sheet::section_with(ui, &name, |ui| {
            controls::tool(ui, Mark::More, "What can be done to it", true)
        });
        egui::Popup::menu(&more).show(|ui| {
            picked = done.show(ui, MenuOn::Page { keyed: false });
            if is_area {
                ui.separator();
                import = menu::entry(ui, "Start ground from a heightmap…").clicked();
            }
        });
    }
    let adds_at = forms::beside_adder(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            try_this::button(editor, ui, bundle);
            row_form::head::used_by(editor, ui, bundle);
            try_this::why_not(editor, ui, bundle);
        });
    });
    row_form::head::has_problems(editor, ui, bundle);
    if let Some(action) = picked {
        thing_menu::act(editor, bundle, action);
    }
    if import {
        height_import::ask(editor, bundle, None);
    }
    adds_at
}

/// That the game's settings name the area for character select, with the way to that setting.
fn shown_as(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    if !area_select::is_named(editor, bundle) {
        return;
    }
    let mut go = None;
    form::kv(ui, "Shown", |ui| {
        ui.label("as");
        ui::chip::plain(ui, "Character select".to_owned());
        go = link::pressed(&controls::tool(ui, Mark::Arrow, "Open the setting", true));
    });
    if let Some(press) = go {
        let setting = format!(
            "{}{}",
            field!(GameSettings, interface),
            field!(InterfaceSettings, character_select_area)
        );
        editor.open_at(
            &PagePlace {
                file: SETTINGS_FILE.to_owned(),
                pointer: setting,
            },
            press.apart,
        );
    }
}

fn name(editor: &mut Editor, ui: &mut Ui, bundle: &str, area: &Arc<AreaDef>) {
    row(editor, bundle, area, |cx, edited| {
        let mut changed = FormChange::default();
        form::kv(ui, "Name", |ui| {
            changed = forms::of_type(ui, cx, &mut edited.name, "/name");
        });
        changed
    });
}

fn weather(editor: &mut Editor, ui: &mut Ui, bundle: &str, area: &Arc<AreaDef>) {
    row(editor, bundle, area, |cx, edited| {
        let mut changed = FormChange::default();
        form::kv(ui, "Weather", |ui| {
            if picker::content(ui, cx, &mut edited.weather, "/weather") {
                changed = FormChange::at("/weather");
            }
        });
        changed
    });
}

/// Draws a row of the area's own with `draw`, and writes the area as it leaves it.
fn row(
    editor: &mut Editor,
    bundle: &str,
    area: &Arc<AreaDef>,
    draw: impl FnOnce(&mut FormCx, &mut AreaDef) -> FormChange,
) {
    let mut edited = (**area).clone();
    let changed = area_form(editor, bundle, |cx| draw(cx, &mut edited));
    if let Some(label) = changed.and_then(|changed| changed.label(&editor.name_of(bundle))) {
        editor.write_area_fields(&label, bundle, Arc::new(edited));
    }
}

/// The ground that lies where nothing is painted.
fn ground_under(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let Some(area) = read(editor, bundle) else {
        return;
    };
    let mut edited = (*area).clone();
    let changed = area_form(editor, bundle, |cx| {
        let mut changed = false;
        form::kv(ui, "Ground", |ui| {
            if let Some(ground) = edited.terrains.0.get_mut(&0) {
                changed = picker::content(ui, cx, ground, "/terrains/0");
            }
        });
        changed
    });
    if changed == Some(true) {
        let label = FormChange::at("/terrains/0")
            .label(&editor.name_of(bundle))
            .unwrap_or_default();
        editor.write_area_fields(&label, bundle, Arc::new(edited));
    }
}

/// How wide the sign between the two sides of a size stands, and each side at its widest.
const TIMES: f32 = 12.0;
const WIDEST_SIDE: f32 = 96.0;
/// The room of the unit both sides are in, which the last tells.
const UNIT: f32 = 22.0;
const KILOMETRE: u32 = 1000;
const LONG_SIDE: u32 = 100_000;

fn size(editor: &mut Editor, ui: &mut Ui, bundle: &str, area: &AreaDef) {
    let asked = editor
        .views
        .area
        .view(&super::view_key(bundle))
        .panel
        .cut
        .unwrap_or(area.size);
    let GroundSize {
        mut width,
        mut height,
    } = asked;
    // A side too long to show in metres is told in kilometres, where it is a whole number of them.
    let long = |side: u32| side >= LONG_SIDE && side.is_multiple_of(KILOMETRE);
    let (each, unit) = if long(width) && long(height) {
        (KILOMETRE, "km")
    } else {
        (1, "m")
    };
    width /= each;
    height /= each;
    let mut changed = false;
    // What players see behind character select is composed in its view, not entered.
    let composed = area_select::is_named(editor, bundle);
    ui.add_enabled_ui(!composed, |ui| {
        form::kv(ui, "Size", |ui| {
            let gap = ui.spacing().item_spacing.x;
            let sides = ui.available_width() - TIMES - UNIT - 2.0 * gap;
            let side_width = (sides / 2.0).min(WIDEST_SIDE);
            for (nth, side) in [&mut width, &mut height].into_iter().enumerate() {
                if nth > 0 {
                    ui.add_sized(
                        egui::vec2(TIMES, ui.spacing().interact_size.y),
                        egui::Label::new("×"),
                    );
                }
                let field = NumberField::new(("side", nth), side)
                    .range(ground::MIN_SIDE.div_ceil(each)..=ground::MAX_SIDE / each)
                    .grouped();
                changed |= if nth > 0 {
                    field.unit(unit).width(side_width + UNIT).show(ui)
                } else {
                    field.width(side_width).show(ui)
                };
            }
        })
    });
    if changed {
        let size = GroundSize {
            width: width * each,
            height: height * each,
        };
        area_size::resize(editor, bundle, size);
    }
}

fn start_as(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let mut picked = None;
    form::kv(ui, "Start as", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (words, shape) in [
                ("Flat", StartAs::Flat),
                ("Hills", StartAs::Hills),
                ("Valley", StartAs::Valley),
                ("Island", StartAs::Island),
            ] {
                if controls::button(ui, words).clicked() {
                    picked = Some(shape);
                }
            }
        });
    });
    if let Some(shape) = picked
        && let Err(why) = area_start::start_as(editor, bundle, shape)
    {
        editor.warn(why);
    }
}
