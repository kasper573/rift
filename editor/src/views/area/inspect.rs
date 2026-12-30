use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use engine::core::content::{AssetKind, ContentFile, FolderReader, Over, SchemaMark, table_of};
use engine::core::math::{Rect, Rng, Size};
use engine::core::render::world::haze::MAX_HAZE_BANKS;
use engine::core::script::Behaviour;
use engine::core::units::{Degrees, Meters, Storey};
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::character_select;
use engine::systems::area::life::LifeGround;
use engine::systems::area::prop::{LetsThrough, PropDef, PropId, PropLight};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::{
    Area, AreaBuilding, AreaDef, AreaModule, AreaModuleKind, AreaPlace, GroupCopy, LaidModule,
    Life, PlacedModules, Thing,
};
use engine::systems::build::{
    Building, BuildingDef, BuildingPartition, BuildingStairs, Floor, FloorDef, FloorId,
    MAX_STOREYS, WallDef, WallRun,
};
use engine::systems::interact::ThingUse;
use engine::systems::way::{Way, WayDef};
use engine::{field, field_name, field_names};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use strum::VariantArray;
use ui::egui::{self, Ui};
use ui::find::Sought;
use ui::glyph::Mark;
use ui::input::{InputField, NumberField, OptionalNumberField};
use ui::link::{self, LinkPress};
use ui::menu::SteadyPopup;
use ui::{chip, controls, field, form, list_row, menu, sheet, theme};

use super::brush::{LARGEST_RADIUS, PaintMask, SMALLEST_RADIUS, SculptMode};
use super::draw::{CardInHand, GoesInto, LaysWithin};
use super::handles::Fitting;
use super::kinds::{Armed, GroupCard, Kind, PlaceCard};
use super::lay::{LIGHT_FOG, RIVER_WIDTH};
use super::life::from_npc;
use super::nodes::SceneBundle;
use super::over::{Whole, fields_over, typed_over};
use super::warps::LeadsTo;
use super::{AreaViewState, PickedInside, copy_card, nodes, placement, scene_tree};
use crate::app::Editor;
use crate::doc::HeldNode;
use crate::forms::{self, Beneath, FormAction, FormChange, FormCx, PageCategory, PageTerms};
use crate::keymap::EditorKey;
use crate::names::{Naming, owner_called, title_of_file};
use crate::picker;
use crate::project::{ContentEdit, IdPaths, Project, RowSelection, file_pointer, scene_file};
use crate::row_form::{self, categories};
use crate::rules::ListHome;
use crate::widgets::{self, Badge};
use crate::{naming, rows, schema};

const MIN_SLIDER: f32 = 60.0;

/// The page's panel: the piece worked out that is selected, what is selected, the card in hand,
/// or else the area's own.
pub fn sidebar(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    if !editor.views.area.views.contains(view_key) {
        return;
    }
    let bundle = editor.views.area.view(view_key).bundle.clone();
    if super::area_fields::is_named(editor, &bundle) {
        ui.add_space(6.0);
        naming::name_box(editor, ui);
        naming::beneath(editor, ui);
    }
    let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key) else {
        super::area_fields::head(editor, ui, &bundle);
        return;
    };
    if let Some(pick) = &editor.pick {
        controls::notice(
            ui,
            &format!(
                "Click the ground to set the place for {}. {} keeps the old one.",
                owner_called(snapshot.names.as_ref(), &pick.file),
                EditorKey::Cancel.name()
            ),
        );
        ui.add_space(6.0);
    }
    if let Some(armed) = editor.views.area.view(view_key).drawing.armed().cloned() {
        armed_card(editor, ui, view_key, &snapshot, &armed);
        return;
    }
    if editor.views.area.view(view_key).worked.is_some() {
        super::automatic::panel(editor, ui, view_key, &snapshot);
        return;
    }
    let pin = editor.views.area.view(view_key).pin.as_ref();
    if pin.is_some_and(|pin| !matches!(pin, super::pins::PinHit::Slot(_))) {
        super::pins::panel(editor, ui, view_key);
        return;
    }
    let selection = editor.selection.clone();
    let parts = snapshot.selected_in_order(editor);
    let node = |part: &String| nodes::node(snapshot.nodes(), part);
    match parts.as_slice() {
        [folder] if node(folder).is_some_and(nodes::is_group) => {
            group_card(editor, ui, view_key, &snapshot, folder);
        }
        [] => super::area_fields::show(editor, ui, view_key),
        _ => show_parts(editor, ui, view_key, &selection),
    }
}

/// The card in hand: its picture and name, then what is set on it before it is laid, and the
/// fields the next one laid from it has.
fn armed_card(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    armed: &Armed,
) {
    ui.horizontal(|ui| {
        let (art, _) =
            ui.allocate_exact_size(ui::egui::Vec2::splat(40.0), ui::egui::Sense::hover());
        let mut decodes = 1;
        super::catalogue::art_of(editor, ui, snapshot, armed, art, &mut decodes);
        ui.label(theme::strong(format!(
            "Drawing: {}",
            armed.name(&snapshot.names)
        )));
    });
    ui.add_space(6.0);
    let kind = match CardInHand::of(editor, armed, snapshot) {
        CardInHand::Lays(kind) => kind,
        CardInHand::OnItsWay => {
            form::hint(
                ui,
                "The game is still loading it. A click lays it once it has.",
            );
            return;
        }
        CardInHand::Gone => {
            form::hint(ui, "This card's file no longer loads. Problems says why.");
            return;
        }
    };
    amount_row(editor, ui, view_key, snapshot, &kind);
    click_lays_row(editor, ui, view_key, snapshot, &kind);
    if kind.turns() {
        let view = editor.views.area.view_mut(view_key);
        form::kv(ui, "Facing", |ui| {
            let mut turn = view.drawing.set.turn.0;
            if NumberField::new("facing", &mut turn)
                .range(-360.0..=360.0)
                .unit("°")
                .width(64.0)
                .show(ui)
            {
                view.drawing.set.turn = Degrees(turn.rem_euclid(360.0));
            }
            controls::key_hint_text(ui, &EditorKey::TurnClockwise.cap(), "turns by 15°");
        });
    }
    brush_rows(editor, ui, view_key, &kind);
    if matches!(kind, Kind::Place(_) | Kind::Scatter) {
        adds_to_row(editor, ui, view_key, snapshot);
    }
    if kind.makes_node() {
        goes_into_row(editor, ui, view_key, snapshot);
    }
    if kind == Kind::Group(GroupCard::Warp) {
        warp_rows(editor, ui, view_key, snapshot);
    }
    next_fields(editor, ui, view_key, snapshot, &kind);
    let brings = kind.brings(&snapshot.content, &snapshot.reader);
    if !brings.is_empty() {
        ui.add_space(6.0);
        sheet::section(ui, "Comes with it");
        for line in brings {
            form::hint(ui, &line);
        }
    }
    if let Armed::File(path) | Armed::Harvest(path) = armed {
        ui.add_space(8.0);
        if let Some(press) = link::pressed(&controls::button(ui, "Open its page")) {
            editor.follow(press, |editor| editor.open_path(path));
        }
    }
}

/// The card's amount, with the keys that step it.
fn amount_row(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    kind: &Kind,
) {
    let view = editor.views.area.view_mut(view_key);
    let amount = (view.drawing.set).amount_of(kind, &snapshot.content, &snapshot.reader);
    let Some(amount) = amount else {
        return;
    };
    form::kv(ui, amount.word, |ui| {
        if kind.strokes() {
            let mut across = (view.brush.radius.0 * 2.0) as f32;
            let widest = (LARGEST_RADIUS.0 * 2.0) as f32;
            let narrowest = (SMALLEST_RADIUS.0 * 2.0) as f32;
            // A tenth of a metre is told where it can be seen of the ring.
            let told = |across: f32| {
                if across < 100.0 {
                    (across * 10.0).round() / 10.0
                } else {
                    across.round()
                }
            };
            let words = |across: f32| format!("{} m across", told(across));
            let room = left_beside(ui, &words(widest));
            ui.spacing_mut().slider_width = room.clamp(MIN_SLIDER, ui.spacing().slider_width);
            if controls::doubling_slider(ui, &mut across, narrowest..=widest).changed() {
                view.brush.radius = Meters(f64::from(across) / 2.0);
            }
            ui.label(words(across));
        } else {
            let mut value = amount.at(view.drawing.set.notches);
            let before = value;
            let range = amount.least..=amount.most;
            if NumberField::new("amount", &mut value)
                .range(range)
                .width(72.0)
                .show(ui)
                && value != before
            {
                view.drawing.set.notches = amount.kept(amount.notches_for(value));
            }
        }
        if !kind.strokes() {
            less_and_more(ui);
        }
    });
    if kind.strokes() {
        form::kv(ui, "", less_and_more);
    }
}

/// What the row has left for something with `words` after it.
fn left_beside(ui: &Ui, words: &str) -> f32 {
    let galley = egui::WidgetText::from(words).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let taken = galley.size().x + ui.spacing().item_spacing.x;
    (ui.available_width() - taken).max(0.0)
}

fn less_and_more(ui: &mut Ui) {
    controls::key_hint_text(ui, &EditorKey::Less.cap(), "less");
    controls::key_hint_text(ui, &EditorKey::More.cap(), "more");
}

/// *A click lays*: the size a click of the card gives what has an extent.
fn click_lays_row(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    kind: &Kind,
) {
    let Some(size) = super::draw::click_lays(editor, view_key, snapshot, kind) else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    form::kv(ui, "A click lays", |ui| {
        let (mut wide, mut deep) = (size.width, size.height);
        let reach = 0.5..=4096.0;
        let set = if deep > 0.0 {
            NumberField::of("a click lays", [&mut wide, &mut deep])
                .range(reach)
                .unit("m")
                .width(96.0)
                .show(ui)
        } else {
            NumberField::new("a click lays", &mut wide)
                .range(reach)
                .unit("m")
                .width(72.0)
                .show(ui)
        };
        if set {
            view.drawing.set.click_lays = Some(Size::new(wide, deep));
        }
        if matches!(kind, Kind::Floor(_) | Kind::Place(_) | Kind::Scatter) {
            ui.label(theme::muted("or the room it is in").size(12.5));
        }
    });
}

/// What a brush keeps from card to card: which way it shapes, how hard, how soft its edge, and
/// what it stops at or paints over.
fn brush_rows(editor: &mut Editor, ui: &mut Ui, view_key: &str, kind: &Kind) {
    let view = editor.views.area.view_mut(view_key);
    match kind {
        Kind::Shape => {
            let modes = [SculptMode::Raise, SculptMode::Level, SculptMode::Smooth];
            let title = |mode| match mode {
                SculptMode::Raise => "Raise",
                SculptMode::Lower => "Lower",
                SculptMode::Level => "Level",
                SculptMode::Smooth => "Smooth",
            };
            form::kv(ui, "Shaped", |ui| {
                field::kind_of(ui, "Shaped", &modes, title, &mut view.shape);
            });
            form::hint(
                ui,
                &format!("With {} all three lower", EditorKey::ToggleSelection.name()),
            );
            if view.shape == SculptMode::Raise {
                form::kv(ui, "Stops at", |ui| {
                    stop_field(ui, &mut view.brush.stops_at);
                });
            }
        }
        Kind::Terrain(_) => {
            form::kv(ui, "Paint over", |ui| {
                controls::combo("paint-over")
                    .selected_text(view.paint_mask.says())
                    .show_ui(ui, |ui| {
                        for mask in PaintMask::VARIANTS {
                            ui.selectable_value(&mut view.paint_mask, *mask, mask.says());
                        }
                    });
            });
            form::kv(ui, "Only steeper than", |ui| {
                steepness_field(ui, &mut view.brush.steeper_than);
            });
        }
        Kind::Liquid(_) => {
            form::kv(ui, "A river's width", |ui| {
                let mut width = view
                    .drawing
                    .set
                    .click_lays
                    .map_or(RIVER_WIDTH.0, |size| size.width);
                if NumberField::new("river width", &mut width)
                    .range(0.5..=256.0)
                    .unit("m")
                    .width(72.0)
                    .show(ui)
                {
                    view.drawing.set.click_lays = Some(Size::new(width, 0.0));
                }
            });
            return;
        }
        _ => return,
    }
    form::kv(ui, "Strength", |ui| {
        controls::slider(ui, &mut view.brush.strength, 0.0..=1.0);
    });
    form::kv(ui, "Soft edge", |ui| {
        controls::tick(ui, "Soft edge", &mut view.brush.soft_edge);
    });
}

/// A height a brush stops at: empty for none.
fn stop_field(ui: &mut Ui, stop: &mut Option<Meters>) {
    let mut typed = stop.map(|stop| stop.0);
    if OptionalNumberField::new("stops at", &mut typed)
        .unit("m")
        .width(72.0)
        .show(ui)
    {
        *stop = typed.map(Meters);
    }
    if stop.is_none() {
        ui.label(theme::muted("no stop").size(12.5));
    }
}

/// A slope a brush paints only above: empty for any.
fn steepness_field(ui: &mut Ui, steeper: &mut Option<Degrees>) {
    let mut typed = steeper.map(|slope| slope.0);
    if OptionalNumberField::new("steeper than", &mut typed)
        .range(0.0..=89.0)
        .unit("°")
        .width(72.0)
        .show(ui)
    {
        *steeper = typed.map(Degrees);
    }
    if steeper.is_none() {
        ui.label(theme::muted("any slope").size(12.5));
    }
}

/// *Shift adds to*: the place a piece drawn apart from every other joins.
fn adds_to_row(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let said = |module: &AreaModule| match module {
        AreaModule::Place(place) => {
            let (name, pieces) = (snapshot.label(module), place.outlines.len());
            Some(format!(
                "{name} ({pieces} piece{})",
                ui::words::plural(pieces)
            ))
        }
        _ => None,
    };
    let set = &editor.views.area.view(view_key).drawing.set;
    let mut adds_to = (set.adds_to.as_ref()).and_then(|node| snapshot.place_of(editor, node));
    let before = adds_to.clone();
    let chosen = (before.as_deref())
        .and_then(|chosen| said(snapshot.doc.module_at(chosen)?.module))
        .unwrap_or_else(|| "the one the drag touches".to_owned());
    form::kv(ui, "Shift adds to", |ui| {
        controls::combo("adds-to")
            .selected_text(chosen)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut adds_to, None, "the one the drag touches");
                for place in snapshot.doc.of_kind(AreaModuleKind::Place) {
                    if let Some(said) = said(place.module) {
                        ui.selectable_value(&mut adds_to, Some(place.pointer.to_owned()), said);
                    }
                }
            });
    });
    if adds_to != before {
        let view = editor.views.area.view_mut(view_key);
        view.drawing.set.adds_to = adds_to.map(|node| snapshot.held(&node));
    }
}

/// *Goes into*: the group what is laid joins, the area itself with none.
fn goes_into_row(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let area = snapshot.called(&snapshot.bundle);
    let view = editor.views.area.view(view_key);
    let within = LaysWithin::of(editor, snapshot, &view.drawing.set, view.inside_of());
    let into = within.map_or_else(|_| String::new(), |within| within.folder);
    let mut chosen = into.clone();
    let said =
        (snapshot.doc.at(&into)).map_or_else(|| area.clone(), |node| snapshot.node_label(node));
    form::kv(ui, "Goes into", |ui| {
        controls::combo("goes-into")
            .selected_text(said)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, String::new(), &area);
                for (pointer, node) in snapshot.doc.groups() {
                    let depth = pointer.matches("/children").count();
                    let name = format!("{}{}", "  ".repeat(depth), snapshot.node_label(node));
                    ui.selectable_value(&mut chosen, pointer.to_owned(), name);
                }
            });
    });
    if chosen != into {
        let goes_into = if chosen.is_empty() {
            GoesInto::Scene
        } else {
            GoesInto::Group(snapshot.held(&chosen))
        };
        let view = editor.views.area.view_mut(view_key);
        view.drawing.set.goes_into = Some(goes_into);
    }
}

/// The fields of a warp's card: where it leads, what marks it, and where leaving a private
/// copy comes back to.
fn warp_rows(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let content = &snapshot.content;
    let here = snapshot.bundle.clone();
    let mut areas: Vec<(String, String)> = (content.ids::<AreaDef>())
        .filter(|id| !character_select::is_select(content, *id))
        .map(|id| id.path(content).to_owned())
        .filter(|path| *path != here)
        .map(|path| {
            let name = snapshot.called(&path);
            (path, name)
        })
        .collect();
    areas.sort_by(|a, b| a.1.cmp(&b.1));
    let view = editor.views.area.view_mut(view_key);
    let warp = &mut view.drawing.set.warp;
    let private = match &warp.leads_to {
        Some(LeadsTo::Area(path)) => content
            .by_path::<AreaDef>(path)
            .is_some_and(|area| area.get(content).private.is_some()),
        _ => false,
    };
    form::kv(ui, "Leads to", |ui| {
        let id = ui.id().with("leads to");
        let mut typed = ui::draft::draft_of(ui, id).unwrap_or_else(|| match &warp.leads_to {
            Some(LeadsTo::Area(path)) => (areas.iter().find(|(at, _)| at == path))
                .map_or_else(String::new, |(_, name)| name.clone()),
            Some(LeadsTo::NewArea(name)) => name.clone(),
            None => String::new(),
        });
        let field = InputField::new(&mut typed)
            .hint("an area")
            .width(180.0)
            .show(ui);
        if warp.leads_to.is_none()
            && !field.has_focus()
            && ui.memory(|memory| memory.focused().is_none())
        {
            field.request_focus();
        }
        if field.changed() {
            ui::draft::set_draft(ui, id, &typed);
            warp.leads_to = None;
        }
        let popup = egui::Popup::from_response(&field)
            .id(id.with("choices"))
            .open(field.has_focus() && warp.leads_to.is_none())
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
        popup.show_steady(|ui| {
            ui.set_min_width(220.0);
            let found = Sought::of(&typed).best_first(areas.iter().map(|(_, name)| name.as_str()));
            let found: Vec<&(String, String)> = found
                .into_iter()
                .take(12)
                .map(|place| &areas[place])
                .collect();
            for (path, name) in &found {
                if menu::entry(ui, name).clicked() {
                    warp.leads_to = Some(LeadsTo::Area(path.clone()));
                    ui::draft::clear_draft(ui, id);
                }
            }
            let new = typed.trim();
            if new.is_empty() && found.is_empty() {
                ui.label(theme::muted("No other area yet. Type a name to make one."));
            }
            if !new.is_empty() && menu::entry(ui, format!("New area \"{new}\"")).clicked() {
                warp.leads_to = Some(LeadsTo::NewArea(new.to_owned()));
                ui::draft::clear_draft(ui, id);
            }
        });
    });
    let marked_by = match (warp.unmarked, &warp.marked_by) {
        (true, _) => None,
        (false, Some(path)) => Some(path.clone()),
        (false, None) => super::warps::usual_mark(content),
    };
    if let Some(picked) = mark_row(editor, ui, &here, marked_by) {
        let warp = &mut editor.views.area.view_mut(view_key).drawing.set.warp;
        warp.unmarked = picked.is_none();
        warp.marked_by = picked;
    }
    let view = editor.views.area.view_mut(view_key);
    let warp = &mut view.drawing.set.warp;
    if private {
        form::kv(ui, "Back to", |ui| {
            ui.horizontal_wrapped(|ui| {
                match warp.back_to {
                    Some(at) => {
                        ui.label(format!("{}, {}", forms::metres(at.x), forms::metres(at.y)));
                        if controls::button(ui, "Just outside this warp").clicked() {
                            warp.back_to = None;
                        }
                    }
                    None => {
                        ui.label("just outside this warp");
                    }
                }
                let picking = view.picks_back_to;
                if chip::mode(ui, "Pick on the stage", picking).clicked() {
                    view.picks_back_to = !picking;
                }
            });
        });
    }
}

/// *Marked by*, with `marked_by` in it: the prop picked in its place, or none, once one is.
fn mark_row(
    editor: &mut Editor,
    ui: &mut Ui,
    bundle: &str,
    marked_by: Option<String>,
) -> Option<Option<String>> {
    const NONE: &str = "none";
    let table = table_of(bundle).unwrap_or(AreaDef::TABLE).to_owned();
    let shapes = editor.shapes;
    let mut actions = Vec::new();
    let mut key = marked_by.unwrap_or_else(|| NONE.to_owned());
    let mut picked = false;
    {
        let Editor {
            project,
            form,
            shapes: editor_shapes,
            ..
        } = editor;
        let mut cx = FormCx::new(
            project.as_ref()?,
            &shapes.scene_module,
            editor_shapes,
            form,
            &mut actions,
        )
        .editing(&table, Some(bundle));
        form::kv(ui, "Marked by", |ui| {
            ui.allocate_ui(egui::vec2(MARK_WIDTH, controls::CONTROL_HEIGHT), |ui| {
                let words = vec![(NONE.to_owned(), NONE.to_owned())];
                let props = (PropDef::TABLE, words);
                picked = picker::known_row_or_word(ui, &mut cx, props, &mut key, "/marked_by");
            });
        });
    }
    for action in actions {
        row_form::act(editor, action, &table, bundle);
    }
    picked.then(|| (key != NONE).then_some(key))
}

/// How wide the box of a warp's mark is.
const MARK_WIDTH: f32 = 180.0;

/// The fields the next one laid from the card has, set here before it is laid, with what it
/// could have besides and what it does.
fn next_fields(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    kind: &Kind,
) {
    let set = editor.views.area.view(view_key).drawing.set.next.clone();
    let Some(mut next) = set.or_else(|| super::lay::plain(kind, &snapshot.content)) else {
        return;
    };
    let bundle = snapshot.bundle.clone();
    let table = table_of(&bundle).unwrap_or(AreaDef::TABLE).to_owned();
    // As many as the card lays come in the first round, once it is given rounds.
    let count = (editor.views.area.view(view_key).drawing.set)
        .amount_of(kind, &snapshot.content, &snapshot.reader)
        .map(|amount| amount.at(editor.views.area.view(view_key).drawing.set.notches) as u32);
    if let AreaModule::Life(life) = &mut next
        && life.waves.is_none()
    {
        life.count = count;
    }
    let path = file_pointer(&bundle, "/next");
    let shapes = editor.shapes;
    let mut actions = Vec::new();
    let mut changed = false;
    let corner = corner_of(ui);
    {
        let Editor {
            project,
            form,
            shapes: editor_shapes,
            ..
        } = editor;
        let Some(project) = project.as_ref() else {
            return;
        };
        let mut cx = FormCx::new(
            project,
            &shapes.scene_module,
            editor_shapes,
            form,
            &mut actions,
        )
        .editing(&table, Some(&bundle))
        .unwritten();
        let drawn = Drawn::Next {
            turns: kind.turns(),
            sized: kind.amount(&snapshot.content, &snapshot.reader).is_some(),
        };
        if let (Kind::Place(PlaceCard::Sound), AreaModule::Place(place)) = (kind, &mut next)
            && place.sounds.is_empty()
        {
            let sounds = format!("{path}{}", field!(AreaPlace, sounds));
            cx.in_category(
                ui,
                Some(PageCategory::titled("Air and sound")),
                false,
                |ui, cx| {
                    changed |= forms::of_type(ui, cx, &mut place.sounds, &sounds).is_some();
                },
            );
        }
        cx.places(&next, &path);
        changed |= module_fields(ui, &mut cx, &mut next, (&path, corner), drawn);
    }
    if changed {
        editor.views.area.view_mut(view_key).drawing.set.next = Some(next);
    }
    for action in actions {
        row_form::act(editor, action, &table, &bundle);
    }
}

/// A group that is selected: its name, what is in it by kind, and what is done with it whole.
fn group_card(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    pointer: &str,
) {
    let Some(node) = nodes::node(snapshot.nodes(), pointer).cloned() else {
        return;
    };
    let label = node.name().unwrap_or("Group").to_owned();
    let mut counts: BTreeMap<AreaModuleKind, usize> = BTreeMap::new();
    nodes::walk(node.children(), &mut |_, child| {
        if let SceneNode::Module(module) = child {
            *counts.entry(module.kind()).or_default() += 1;
        }
    });
    let mut action = None;
    ui.label(theme::strong(&label));
    ui.add_space(4.0);
    if counts.is_empty() {
        form::hint(
            ui,
            "Nothing in it yet. Things laid with it chosen under Goes into join it.",
        );
    }
    for (kind, count) in &counts {
        ui.horizontal(|ui| {
            widgets::badge(ui, Badge::of_module(*kind));
            ui.label(format!("{count} × {}", schema::title(kind.tag())));
        });
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if node.name().is_some() && controls::button(ui, "Lay a copy").clicked() {
            action = Some(GroupAction::LayACopy);
        }
        if controls::marked(ui, Mark::Copy, "Save for reuse…").clicked() {
            action = Some(GroupAction::SaveForReuse);
        }
        if controls::button(ui, "Ungroup").clicked() {
            action = Some(GroupAction::Ungroup);
        }
    });
    let mut through = Followups::default();
    if let Some((warp, _)) = super::menu::warp_of(snapshot, pointer)
        && let Some(does) = snapshot.module(&warp).and_then(AreaModule::behaviour)
        && let Some(project) = editor.project.as_ref()
    {
        warp_extras(ui, project, &snapshot.bundle, &does, &mut through, pointer);
    }
    for action in through.actions {
        super::run_action(editor, snapshot, action);
    }
    let bundle = snapshot.bundle.clone();
    match action {
        Some(GroupAction::LayACopy) => {
            let card = Armed::AreaGroup {
                area: bundle,
                name: label,
            };
            super::catalogue::arm(editor, view_key, card);
        }
        Some(GroupAction::SaveForReuse) => {
            super::run_action(editor, snapshot, super::AreaAction::SaveForReuse);
        }
        Some(GroupAction::Ungroup) => {
            let group = [pointer.to_owned()];
            snapshot.once_told(editor, move |editor, snapshot| {
                if let Some(group) = snapshot.filed(editor, &group) {
                    scene_tree::ungroup(editor, &bundle, &group);
                }
            });
        }
        None => {}
    }
}

enum GroupAction {
    LayACopy,
    SaveForReuse,
    Ungroup,
}

fn show_parts(editor: &mut Editor, ui: &mut Ui, view_key: &str, selection: &RowSelection) {
    let Some(bundle) = selection.keys.first().cloned() else {
        return;
    };
    let Some(read) = nodes::bundle_of(editor, &bundle) else {
        return;
    };
    let selected: Vec<String> = selection
        .parts
        .iter()
        .filter(|part| nodes::module(read.nodes(), part).is_some())
        .cloned()
        .collect();
    if selected.is_empty() {
        return;
    }
    let mut inspected = Inspected::of(&read, &selected);
    let shapes = editor.shapes;
    let table = table_of(&bundle).unwrap_or(AreaDef::TABLE).to_owned();
    let changed;
    let mut actions = Vec::new();
    let mut out = Followups::default();
    let mut group = false;
    let label;
    {
        let Editor {
            project,
            form,
            shapes: editor_shapes,
            views,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let reader = project.reader();
        let names = project.overview().names.clone();
        let mut cx = FormCx::new(
            project,
            &shapes.scene_module,
            editor_shapes,
            form,
            &mut actions,
        )
        .editing(&table, Some(&bundle))
        .errors_of(&scene_file(&bundle));
        if let [node] = selected.as_slice() {
            let view = views.area.views.get_mut(&super::view_key(&bundle));
            label = inspected
                .module(node)
                .map(|module| super::shapes::label(module, reader.as_ref(), names.as_ref()))
                .unwrap_or_default();
            let group = (node.rsplit_once("/children/"))
                .and_then(|(group, _)| nodes::node(read.nodes(), group))
                .and_then(|group| group.name().map(str::to_owned));
            changed = module_inspector(
                ui,
                &mut cx,
                view,
                ModuleSpot {
                    bundle: &bundle,
                    node,
                    group: group.as_deref(),
                    piece: selection.piece(),
                },
                &mut inspected,
                &mut out,
            );
        } else {
            let kinds: HashSet<String> = (selected.iter())
                .filter_map(|node| inspected.module(node))
                .map(|module| super::shapes::kind_label(module, reader.as_ref(), names.as_ref()))
                .collect();
            label = format!(
                "{} things, {} kind{}",
                selected.len(),
                kinds.len(),
                ui::words::plural(kinds.len())
            );
            ui.label(theme::strong(&label));
            ui.label(
                theme::muted(spans(
                    read.nodes(),
                    &selected,
                    reader.as_ref(),
                    names.as_ref(),
                ))
                .size(12.5),
            );
            ui.add_space(6.0);
            changed = shared_fields(ui, &mut cx, &mut inspected, &file_pointer(&bundle, ""));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(widgets::shortcut_button("Group", EditorKey::Group))
                    .clicked()
                {
                    group = true;
                }
                if controls::marked(ui, Mark::Copy, "Save for reuse…").clicked() {
                    out.actions.push(super::AreaAction::SaveForReuse);
                }
            });
        }
    }
    if changed && let Some(project) = editor.project.as_ref() {
        let step = match selected.as_slice() {
            [node] => nodes::module(read.nodes(), node)
                .zip(inspected.module(node))
                .and_then(|(was, now)| super::life::rounds_step(project, was, now)),
            _ => None,
        };
        let mut edit = ContentEdit::new(match step {
            Some(step) => format!("{label} · {step}"),
            None => format!("Edit {label}"),
        });
        let named = std::mem::take(&mut out.named);
        let wrote = inspected
            .write(&read, &mut edit, project, &bundle)
            .and_then(|()| copy_card::name_parts(&mut edit, project, named));
        match wrote {
            Ok(()) => {
                if editor.apply(edit) && out.parted.is_some() {
                    let view = editor.views.area.view_mut(view_key);
                    let picked = (out.parted).map(|fitting| PickedInside::Fitting(fitting.held()));
                    view.pick_inside(picked);
                }
            }
            Err(error) => editor.warn(error),
        }
    }
    for action in actions {
        let named = match selected.as_slice() {
            [node] => act_on_module(editor, &bundle, node, action),
            _ => {
                row_form::act(editor, action, &table, &bundle);
                Ok(())
            }
        };
        if let Err(error) = named {
            editor.warn(error);
        }
    }
    if group && let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key) {
        let nodes = snapshot.selected_in_order(editor);
        let action = scene_tree::SceneAction::Group(nodes);
        super::panel::act(editor, view_key, &snapshot, action);
    }
    for action in out.actions {
        if let Some(snapshot) = super::AreaSnapshot::for_bundle(editor, &bundle) {
            super::run_action(editor, &snapshot, action);
        }
    }
    if out.go_inside
        && let [node] = selected.as_slice()
        && let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key)
    {
        super::select::go_inside(editor, view_key, &snapshot, node, None);
    }
    if let Some((page, press)) = out.open {
        editor.follow(press, |editor| editor.open_path(&page));
    }
}

/// Carries out what a form of the module at `node` of `bundle` asked for: what it makes or
/// brings in is named by the module, in the scene.
pub(super) fn act_on_module(
    editor: &mut Editor,
    bundle: &str,
    node: &str,
    action: FormAction,
) -> Result<(), String> {
    let spot = ModuleSpot {
        bundle,
        node,
        group: None,
        piece: None,
    };
    match action {
        FormAction::NewRow {
            table,
            path,
            name,
            home,
        } => {
            let made = Made::Thing {
                table: &table,
                name: &name,
                home: home.as_ref(),
            };
            name_new(editor, spot, &path, made)
        }
        FormAction::TakeFile { kind, path } => match row_form::file_from_outside(kind) {
            Some(source) => name_new(editor, spot, &path, Made::File { kind, source }),
            None => Ok(()),
        },
        action => {
            let table = table_of(bundle).unwrap_or(AreaDef::TABLE);
            row_form::act(editor, action, table, bundle);
            Ok(())
        }
    }
}

/// Where a module an inspector shows is: the bundle and its node.
#[derive(Clone, Copy)]
struct ModuleSpot<'a> {
    bundle: &'a str,
    node: &'a str,
    /// What the group it stands in is called.
    group: Option<&'a str>,
    /// The piece picked of its outlines.
    piece: Option<usize>,
}

/// What is made or brought in from where a module of a scene names it.
enum Made<'a> {
    Thing {
        table: &'a str,
        name: &'a str,
        home: Option<&'a ListHome>,
    },
    File {
        kind: AssetKind,
        source: std::path::PathBuf,
    },
}

/// Makes `made` and has the module at `spot` name it at `path` of its form, as one step.
fn name_new(editor: &mut Editor, spot: ModuleSpot, path: &str, made: Made) -> Result<(), String> {
    let ModuleSpot { bundle, node, .. } = spot;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", title_of_file(bundle)))?;
    let pointer = forms::plain_pointer(path);
    let gone = || format!("What was picked for is gone from {}", title_of_file(bundle));
    let within = pointer
        .strip_prefix(&file_pointer(bundle, node))
        .ok_or_else(gone)?;
    let module = nodes::module(read.nodes(), node).ok_or_else(gone)?;
    let mut fields = project.reader().to_json(module)?;
    let (mut edit, file) = match &made {
        Made::Thing { table, name, home } => {
            let mut edit = ContentEdit::new(format!("New {name}"));
            let file = rows::make_thing_in(&mut edit, project, (table, name), *home)?;
            (edit, file)
        }
        Made::File { kind, source } => rows::take_file(project, *kind, source)?,
    };
    rows::name_at(&mut fields, within, &file);
    let reader = project.reader_after(&edit);
    let named: AreaModule = reader.from_json(&fields)?;
    let read = read.read_among(&project.reader(), &reader)?;
    read.write_in(&mut edit, &reader, bundle, |nodes| {
        if let Some(module) = nodes.module_mut(node) {
            *module = named;
        }
    })?;
    editor.try_apply(edit)?;
    match made {
        Made::Thing { table, .. } => rows::show_made(editor, table, &file),
        Made::File { kind, .. } => editor.form.last_used.used(kind.into(), &file),
    }
    Ok(())
}

/// The most letters of a name a heading of the panel has room for.
pub(super) const LONGEST_HEAD: usize = 32;

/// The head of the panel of a module: its picture, or the badge of its `kind`, and what it and its
/// kind are called.
fn module_head(
    ui: &mut Ui,
    pictured: Option<egui::TextureId>,
    kind: AreaModuleKind,
    (name, shown_kind): (&str, &str),
) {
    ui.horizontal(|ui| {
        match pictured {
            Some(picture) => {
                let (art, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::hover());
                let whole = crate::thumbs::FULL_UV;
                ui.painter_at(art)
                    .image(picture, art, whole, egui::Color32::WHITE);
            }
            None => widgets::badge(ui, Badge::of_module(kind)),
        }
        let room = left_beside(ui, shown_kind);
        ui.scope(|ui| {
            ui.set_max_width(room);
            ui.add(egui::Label::new(theme::strong(name)).truncate());
        });
        ui.label(theme::muted(shown_kind).size(12.5));
    });
}

/// The card of the module at `node` of what is inspected of the area or the saved group at `bundle`:
/// its fields as the game reads them, and what its kind adds.
fn module_inspector(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: Option<&mut AreaViewState>,
    spot: ModuleSpot,
    inspected: &mut Inspected,
    out: &mut Followups,
) -> bool {
    let ModuleSpot { bundle, node, .. } = spot;
    let path = file_pointer(bundle, node);
    let reader = cx.project.reader();
    let Some(module) = inspected.module(node) else {
        return false;
    };
    cx.places(module, &path);
    let kind = module.kind();
    let shown_kind = schema::title(kind.tag());
    let name = super::shapes::label(module, reader.as_ref(), cx.project);
    let version = cx.project.files.scene_version(bundle);
    let place = |held: &HeldNode| held.place(cx.project, version?).ok();
    let inside_here = (view.as_deref())
        .and_then(|view| view.inside.as_ref())
        .filter(|inside| place(&inside.building).as_deref() == Some(node));
    let picked = inside_here.and_then(|inside| Some((inside.storey.index(), inside.picked?)));
    let (room, fitting) = match picked {
        Some((storey, PickedInside::Room(room))) => (Some((storey, room.place())), None),
        Some((storey, PickedInside::Fitting(fitting))) => (None, Some((storey, fitting.places()))),
        None => (None, None),
    };
    let copy_part = (view.as_deref())
        .and_then(|view| view.copy_part.as_ref())
        .filter(|part| place(&part.node).as_deref() == Some(node))
        .and_then(|part| {
            let version = cx.project.files.scene_version(part.part.bundle())?;
            part.part.place(cx.project, version).ok()
        });
    let inside = match module {
        AreaModule::Place(place) => cx.content.as_ref().and_then(|content| {
            let id = content.by_path::<AreaDef>(bundle)?;
            inside_of(engine::systems::area::loaded(content, id)?, place)
        }),
        _ => None,
    };
    let page = Armed::of_module(module, &reader).and_then(|card| match card {
        Armed::File(path) | Armed::Harvest(path) => Some(path),
        _ => None,
    });
    let Some(module) = inspected.module_mut(node) else {
        return false;
    };
    let mut changed = false;
    let pictured = (page.as_deref())
        .filter(|page| table_of(page) == Some(PropDef::TABLE))
        .and_then(|prop| cx.state.thumbnails.renders.props.thumbnail(prop));
    if let AreaModule::Life(_) = &*module {
        sheet::section(ui, &ui::words::clip(&name, LONGEST_HEAD));
        let area = forms::name_of_thing(cx.project, bundle);
        let within = spot.group.map(|group| format!(" › {group}"));
        let stands = format!("Life in {area}{}", within.unwrap_or_default());
        ui.add(egui::Label::new(theme::muted(stands).size(12.5)).truncate());
    } else {
        module_head(ui, pictured, kind, (&name, &shown_kind));
    }
    if let AreaModule::Place(place) = &*module {
        let pieces = place.outlines.len();
        let pieces = (pieces > 1).then(|| match spot.piece {
            Some(piece) => format!("Piece {} of {pieces}", piece + 1),
            None => format!("{pieces} pieces"),
        });
        let inside = inside.map(|name| format!("Inside {name}"));
        for said in pieces.into_iter().chain(inside) {
            ui.label(theme::muted(said).size(12.5));
        }
    }
    let corner = corner_of(ui);
    let first = categories::of_placed(kind).first().copied();
    let mut kind_changed = FormChange::default();
    if let Some(kind) = kind_of(module) {
        cx.in_category(ui, first, false, |ui, cx| {
            kind_changed = kind(ui, cx, module, &path);
        });
    }
    if let AreaModule::Building(building) = &mut *module {
        if let Some((storey, fitting)) = fitting {
            changed |= fitting_fields(ui, cx, building, storey, fitting, &path);
        } else if let Some((storey, room)) = room {
            changed |= room_fields(ui, cx, &reader, building, (storey, room), out);
        }
    }
    {
        let area = cx.project.read_so_far::<AreaDef>(bundle);
        let ground = area.as_ref().map(|area| area.size.bounds());
        let before = module.clone();
        if let AreaModule::Way(way) = &mut *module
            && is_steps(cx, way)
        {
            cx.in_category(ui, first, false, |ui, _| changed |= climbs_row(ui, way));
        }
        let drawn = Drawn::Standing { ground };
        changed |= module_fields(ui, cx, module, (&path, corner), drawn);
        if let AreaModule::Building(building) = &mut *module {
            let actions = &mut out.actions;
            cx.in_category(
                ui,
                Some(PageCategory::titled("Storeys")),
                false,
                |ui, cx| {
                    changed |= storeys_row(ui, cx, building, (node, path.as_str()), actions);
                },
            );
        }
        if changed {
            settle(cx, module, &before, bundle);
        }
        if let AreaModule::Place(AreaPlace { fog: Some(_), .. }) = &*module {
            let built = cx.content.as_ref().and_then(|content| {
                content
                    .by_path::<AreaDef>(bundle)
                    .and_then(|id| Some((id, engine::systems::area::loaded(content, id)?)))
                    .map(|(id, built)| (engine::systems::area::placed(content, id), built))
            });
            let version = cx.project.files.scene_version(bundle);
            let there = version.zip(cx.project.scene_in_hand(bundle));
            let there =
                there.and_then(|(now, there)| cx.project.nodes_between(now, there).place(node));
            let built = built.map(|(placed, built)| (placed, &**built));
            fog_extras(ui, built, there.as_deref());
        }
    }
    changed |= kind_changed.is_some();
    if let Some(does) = module.behaviour() {
        warp_extras(ui, cx.project, bundle, &does, out, node);
    }
    match module {
        AreaModule::Group(copy) => {
            changed |= copy_card::show(ui, cx, copy, out, node, &path, copy_part.as_deref());
        }
        AreaModule::Life(life) => {
            let standing = super::shapes::standing(life);
            if let Some(npc) = standing.and_then(|(npc, _)| reader.path_of(npc)) {
                from_npc(ui, cx, npc);
            }
        }
        AreaModule::Building(_) => {
            ui.add_space(4.0);
            if room.is_none() && controls::button(ui, "Go inside").clicked() {
                out.go_inside = true;
            }
        }
        AreaModule::Place(AreaPlace {
            scatter: Some(scatter),
            ..
        }) => {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if controls::button(ui, "Lay it another way")
                    .on_hover_text("lays the copies out anew")
                    .clicked()
                {
                    scatter.seed = Rng::random_seed();
                    changed = true;
                }
                if controls::button(ui, "Make separate things")
                    .on_hover_text("each copy becomes a thing of its own, where it stands")
                    .clicked()
                {
                    out.actions
                        .push(super::AreaAction::MakeSeparate(node.to_owned()));
                }
            });
        }
        _ => {}
    }
    if let Some(module) = inspected.module_mut(node) {
        changed |= put_back(ui, module);
    }
    if let Some(page) = page {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if let Some(press) = link::pressed(&controls::button(ui, "Open its page")) {
                out.open = Some((page.clone(), press));
            }
            ui.label(theme::muted(placement::placed_count(cx.project, &page)).size(12.5));
        });
    }
    changed
}

/// The fields of a room of a building: the floor it has in place of the building's, how high its
/// storey stands, and which of its sides stand open.
fn room_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    reader: &FolderReader,
    building: &mut Building,
    (storey, room): (usize, usize),
    out: &mut Followups,
) -> bool {
    let rooms = building.rooms_laid(storey);
    let Some(held) = rooms.get(room) else {
        return false;
    };
    let kind = reader
        .path_of(building.building)
        .and_then(|kind| cx.project.read::<BuildingDef>(kind).ok());
    let height = kind
        .as_ref()
        .and_then(|kind| {
            let walls = &kind.walls;
            let wall = *walls.get(storey.min(walls.len().saturating_sub(1)))?;
            reader.path_of(wall).map(str::to_owned)
        })
        .and_then(|wall| cx.project.read::<WallDef>(&wall).ok())
        .map(|wall| wall.height);
    let corners: Vec<_> = (held.outline.iter())
        .map(|corner| building.place(corner.meters()))
        .collect();
    let sides = side_names(&corners);
    let mut floor = held.floor;
    let mut turned = None;
    sheet::section(ui, "Room");
    form::kv(ui, "Floor", |ui| {
        let named = |floor: FloorId| {
            (reader.path_of(floor))
                .map_or_else(String::new, |floor| forms::name_of_thing(cx.project, floor))
        };
        let Some(own) = floor else {
            let kinds = kind.as_ref().map(|kind| named(kind.floor));
            ui.label(kinds.unwrap_or_default());
            ui.label(theme::muted("the building's").size(12.5));
            return;
        };
        controls::combo(("room-floor", storey, room))
            .selected_text(named(own))
            .show_ui(ui, |ui| {
                for path in reader.paths_of::<FloorDef>() {
                    let id = reader.id_of::<FloorDef>(path);
                    ui.selectable_value(&mut floor, id, forms::name_of_thing(cx.project, path));
                }
            });
        if controls::remove(ui, "Back to the building's floor").clicked() {
            floor = None;
        }
    });
    form::kv(ui, "Height", |ui| {
        ui.label(height.map_or_else(
            || "unknown".to_owned(),
            |height| format!("{:.2} m", height.0),
        ));
    });
    form::kv(ui, "Open sides", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (side, name) in sides.iter().enumerate() {
                let side = side as u16;
                let mut on = held.open.contains(&side);
                if controls::check(ui, &mut on, name).changed() {
                    turned = Some((side, on));
                }
            }
        });
    });
    let mut parted = false;
    let add = list_row::adder(ui, true, "Add");
    egui::Popup::menu(&add).show(|ui| {
        parted = menu::entry(ui, "Partition wall")
            .on_hover_text("across the middle of the room, as the building's inner wall")
            .clicked();
        let whole = kind.as_ref().map(|kind| kind.floor);
        if held.floor.is_none() && menu::entry(ui, "A floor of its own").clicked() {
            floor = whole;
        }
    });
    let mut done = Ok(());
    if floor != held.floor {
        done = building.lay_floor(storey, room, floor);
    }
    if parted {
        done = done
            .and_then(|()| building.part_room(storey, room))
            .map(|at| {
                out.parted = Some(Fitting::Partition(at));
            });
    }
    if let Some((side, open)) = turned {
        done = done.and_then(|()| building.open_side(storey, room, side, open));
    }
    let changed = parted || floor != held.floor || turned.is_some();
    if let Err(why) = done {
        cx.state.errors.insert(format!("{storey}/{room}"), why);
        return false;
    }
    changed
}

/// The fields of what is set in a storey of a building besides its rooms: a door's or a window's
/// kind, whom it lets through and when; what stairs have of their own; the wall a partition is
/// built as. Where each is set shows on the stage alone.
fn fitting_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    building: &mut Building,
    storey: usize,
    fitting: Fitting,
    path: &str,
) -> bool {
    let Some(held) = building.storeys.get_mut(storey) else {
        return false;
    };
    let under = format!("{path}/storeys/{storey}");
    match fitting {
        Fitting::Opening(at) => {
            let Some(opening) = held.openings.get_mut(at) else {
                return false;
            };
            sheet::section(ui, "Door or window");
            let mut shown = OpeningShown {
                prop: opening.prop,
                passes: opening.passes,
                when: opening.when.clone(),
            };
            let changed = forms::of_type(ui, cx, &mut shown, &format!("{under}/openings/{at}"));
            (opening.prop, opening.passes, opening.when) = (shown.prop, shown.passes, shown.when);
            changed.is_some()
        }
        Fitting::Stairs(at) => {
            let Some(stairs) = held.stairs.get_mut(at) else {
                return false;
            };
            sheet::section(ui, "Stairs");
            let own = [field!(BuildingStairs, steps)];
            forms::of_type_only(ui, cx, stairs, &format!("{under}/stairs/{at}"), &own).is_some()
        }
        Fitting::Partition(at) => {
            let Some(wall) = held.partitions.get_mut(at) else {
                return false;
            };
            sheet::section(ui, "Partition wall");
            let own = [field!(BuildingPartition, wall)];
            forms::of_type_only(ui, cx, wall, &format!("{under}/partitions/{at}"), &own).is_some()
        }
    }
}

/// A door or a window set in a wall, as its card words it.
#[derive(JsonSchema, Serialize, serde::Deserialize)]
struct OpeningShown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Kind", transform = SchemaMark::Blank.with("the building's door"))]
    prop: Option<PropId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(
        title = "Who it lets through",
        transform = SchemaMark::Blank.with("as its kind does")
    )]
    passes: Option<LetsThrough>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Only when", transform = SchemaMark::Blank.with("when its kind does"))]
    when: Option<SkyCondition>,
}

/// How many storeys a building has, with one more or one less at its top.
fn storeys_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    building: &mut Building,
    (node, path): (&str, &str),
    actions: &mut Vec<super::AreaAction>,
) -> bool {
    let count = building.storeys.len();
    let mut changed = None;
    form::kv(ui, "Storeys", |ui| {
        let less =
            controls::tool(ui, Mark::Minus, "Remove the top storey", count > 1).on_hover_text(
                format!("with all that stands on it ({})", EditorKey::Less.name()),
            );
        ui.label(count.to_string());
        let more = controls::tool(ui, Mark::Plus, "Add a storey", true).on_hover_text(format!(
            "with the outline of the one below ({})",
            EditorKey::More.name()
        ));
        if less.clicked() {
            actions.push(super::AreaAction::RemoveTopStorey(node.to_owned()));
        } else if more.clicked() {
            changed = Some(building.add_storey());
        }
    });
    match changed {
        Some(Ok(())) => true,
        Some(Err(why)) => {
            cx.state.errors.insert(path.to_owned(), why);
            false
        }
        None => false,
    }
}

/// The storeys the first and the last point of a way of steps stand on, counted from one.
fn climbs_row(ui: &mut Ui, way: &mut Way) -> bool {
    let [mut from, mut to] = way.storeys.map(Storey::number);
    let mut changed = false;
    form::kv(ui, "From storey", |ui| {
        for (nth, end) in [&mut from, &mut to].into_iter().enumerate() {
            if nth > 0 {
                ui.label("to");
            }
            changed |= NumberField::new(("storey", nth), end)
                .range(1..=MAX_STOREYS)
                .width(48.0)
                .show(ui);
        }
    });
    if changed {
        way.storeys = [from, to].map(|number| Storey((number - 1) as u8));
    }
    changed
}

/// The pieces the engine works out of `module` that are left out, each put back at a click:
/// whether one was.
fn put_back(ui: &mut Ui, module: &mut AreaModule) -> bool {
    let Some(left_out) = module
        .left_out_mut()
        .filter(|left_out| !left_out.is_empty())
    else {
        return false;
    };
    let mut back = None;
    ui.add_space(4.0);
    ui.menu_button(format!("{} left out · Put back", left_out.len()), |ui| {
        for (index, gone) in left_out.iter().enumerate() {
            let at = gone.at();
            let said = format!(
                "{} at {}, {}",
                match gone.piece {
                    AutomaticPiece::Prop => "Prop",
                    AutomaticPiece::Wall => "Wall",
                    AutomaticPiece::Steps => "Steps",
                },
                forms::metres(at.x),
                forms::metres(at.y)
            );
            if menu::entry(ui, said).clicked() {
                back = Some(index);
                ui.close();
            }
        }
    });
    back.map(|back| left_out.remove(back)).is_some()
}

/// Each side of an outline named by the way it faces out, numbered where two face alike.
fn side_names(outline: &[engine::core::math::Pos<Meters>]) -> Vec<String> {
    let faces: Vec<&str> = (0..outline.len())
        .map(|side| {
            let (_, out) = super::handles::side_of(outline, side);
            ui::words::compass(out.x, -out.y)
        })
        .collect();
    faces
        .iter()
        .enumerate()
        .map(|(side, face)| {
            let alike = faces.iter().filter(|other| *other == face).count();
            if alike == 1 {
                (*face).to_owned()
            } else {
                let nth = faces[..=side].iter().filter(|other| *other == face).count();
                format!("{face} {nth}")
            }
        })
        .collect()
}

/// What the fields of the fog of a place leave unsaid: how high its top stands over the ground it lies
/// on in the area as it is `built`, which has the place at `node`, and how many banks the
/// picture draws of those the area lays.
fn fog_extras(ui: &mut Ui, built: Option<(&PlacedModules, &Area)>, node: Option<&str>) {
    let laid = built.zip(node).and_then(|((placed, built), node)| {
        let bank = placed.iter().find_map(|one| match &one.module {
            LaidModule::Fog(bank) if **placed.origin_of(one) == *node => Some(bank),
            _ => None,
        })?;
        built.fogs().find(|laid| laid.bank == *bank)
    });
    if let Some(laid) = laid {
        let top = laid.floor + laid.bank.depth;
        form::hint(ui, &format!("Its top stands at {} m", forms::metres(top.0)));
    }
    let banks = built.map_or(0, |(_, built)| built.fogs().count());
    if banks + NEARLY_TOO_MANY >= MAX_HAZE_BANKS {
        controls::notice(
            ui,
            &format!(
                "{banks} fog banks lie here; the picture draws the {MAX_HAZE_BANKS} nearest the eye"
            ),
        );
    }
}

/// How many banks short of all the picture draws an area's count is warned of.
const NEARLY_TOO_MANY: usize = 4;

/// What the fields of a module are drawn of.
#[derive(Clone, Copy)]
enum Drawn {
    /// One that stands in a scene, on `ground` where that is an area's.
    Standing { ground: Option<Rect<Meters>> },
    /// The next one a card lays, which the card's own rows say the `turns` and the size of.
    Next { turns: bool, sized: bool },
}

/// The fields of `module` as the game reads them, without those its kind's own parts of the card
/// edit and those only the stage does.
fn module_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    module: &mut AreaModule,
    (path, corner): (&str, egui::Pos2),
    drawn: Drawn,
) -> bool {
    let beneath = beneath(cx, module);
    let Some(alone) = without_kinds(ui, cx, module, &beneath) else {
        return false;
    };
    let under = (beneath.as_slice(), alone.as_slice());
    let hidden = panel_hidden(module, drawn);
    let hidden = hidden.as_slice();
    let offered = Arc::new(offers(cx, module, path));
    let around = std::mem::replace(&mut cx.terms, offered);
    let stood = std::mem::replace(&mut cx.sorts_at, path.to_owned());
    if !matches!(module, AreaModule::Life(_)) {
        cx.corner = Some(corner);
    }
    let changed = match module {
        AreaModule::Thing(thing) => typed_over(ui, cx, thing, under, path, hidden),
        // Its turn stands among what is done with a copy whole.
        AreaModule::Group(_) if matches!(drawn, Drawn::Standing { .. }) => false,
        AreaModule::Group(copy) => typed_over(ui, cx, copy, under, path, hidden),
        AreaModule::Building(building) => typed_over(ui, cx, building, under, path, hidden),
        AreaModule::Floor(floor) => typed_over(ui, cx, floor, under, path, hidden),
        AreaModule::Wall(run) => typed_over(ui, cx, run, under, path, hidden),
        AreaModule::Way(way) => typed_over(ui, cx, way, under, path, hidden),
        AreaModule::Life(life) => {
            let (ground, next) = match drawn {
                Drawn::Standing { ground } => (ground, false),
                Drawn::Next { .. } => (None, true),
            };
            let (changed, lacks) =
                cx.lacking(|cx| super::life::fields(ui, cx, life, path, ground, next));
            let before = life.clone();
            let added = forms::corner_adder(ui, cx, life, (path, corner), &lacks).is_some();
            if added {
                super::life::keep_rounds(life, &before, ground);
            }
            changed | added
        }
        AreaModule::Place(place) => typed_over(ui, cx, place, under, path, hidden),
    };
    cx.terms = around;
    cx.sorts_at = stood;
    cx.corner = None;
    changed
}

/// Where what adds to the thing whose fields `ui` draws next stands.
fn corner_of(ui: &Ui) -> egui::Pos2 {
    egui::pos2(ui.max_rect().right(), ui.cursor().top())
}

/// Draws the field that names the kind of a module of a scene, where it has one.
type DrawsKind = fn(&mut Ui, &mut FormCx, &mut AreaModule, &str) -> FormChange;

fn kind_of(module: &AreaModule) -> Option<DrawsKind> {
    let named = matches!(
        module,
        AreaModule::Thing(_)
            | AreaModule::Building(_)
            | AreaModule::Floor(_)
            | AreaModule::Wall(_)
            | AreaModule::Way(_)
    );
    named.then_some(|ui, cx, module, path| match module {
        AreaModule::Thing(thing) => {
            forms::of_type_only(ui, cx, thing, path, &[field!(Thing, prop)])
        }
        AreaModule::Building(building) => {
            forms::of_type_only(ui, cx, building, path, &[field!(Building, building)])
        }
        AreaModule::Floor(floor) => {
            forms::of_type_only(ui, cx, floor, path, &[field!(Floor, floor)])
        }
        AreaModule::Wall(run) => forms::of_type_only(ui, cx, run, path, &[field!(WallRun, wall)]),
        AreaModule::Way(way) => forms::of_type_only(ui, cx, way, path, &[field!(Way, way)]),
        _ => FormChange::default(),
    })
}

/// What can be added to `module` as it stands: what a part begins as where the thing itself tells,
/// and why one can't be added now.
fn offers(cx: &FormCx, module: &AreaModule, path: &str) -> PageTerms {
    let mut terms = PageTerms {
        categories: categories::of_placed(module.kind()),
        ..PageTerms::default()
    };
    let at = |field: &str| format!("{path}{field}");
    let reader = cx.project.reader();
    match module {
        AreaModule::Way(way) => {
            let kind =
                (reader.path_of(way.way)).and_then(|kind| cx.project.read::<WayDef>(kind).ok());
            let width = kind.and_then(|kind| reader.to_json(&kind.width).ok());
            terms
                .begins
                .extend(width.map(|width| (at(field!(Way, width)), width)));
        }
        AreaModule::Life(life) => {
            let lives_on = at(field!(Life, lives_on));
            let ground = ground_under(cx, life).and_then(|ground| reader.to_json(&[ground]).ok());
            terms
                .begins
                .extend(ground.map(|ground| (lives_on.clone(), ground)));
            if life.on_water {
                terms.barred_within.insert(lives_on, ON_WATER.to_owned());
            } else if !life.lives_on.is_empty() {
                (terms.barred_within).insert(at(field!(Life, on_water)), ON_GROUND.to_owned());
            }
        }
        AreaModule::Building(building) => {
            let kind = (reader.path_of(building.building))
                .and_then(|kind| cx.project.read::<BuildingDef>(kind).ok());
            let roof = kind.and_then(|kind| {
                let own = building.roof.as_ref();
                Over::laid(reader.scope(), own, Some(&kind.roof), "the roof").ok()?
            });
            let roofed = at(field!(Building, roof));
            (terms.barred_within)
                .extend(roof.and_then(|roof| row_form::built::span_barred(&roof, &roofed)));
        }
        AreaModule::Place(_) => {
            let fog = at(field!(AreaPlace, fog));
            let light = reader.to_json(&LIGHT_FOG).ok();
            terms.begins.extend(light.map(|light| (fog, light)));
        }
        _ => {}
    }
    terms
}

/// The terrain the middle of where `life` lives is painted with, or the area's own ground where it
/// lives all over it.
fn ground_under(cx: &FormCx, life: &Life) -> Option<LifeGround> {
    let content = cx.content.as_ref()?;
    let bundle = content.by_path::<AreaDef>(cx.row_key.as_deref()?)?;
    let area = engine::systems::area::loaded(content, bundle)?;
    let outline = (!life.outline.is_empty())
        .then(|| Rect::from_points(life.outline.iter().copied()).center());
    let painted = (life.at.or(outline)).map_or(0, |at| usize::from(area.at_hand().laid().at(at)));
    let terrain = area.terrains.get(painted).or(area.terrains.first())?;
    let named = cx.project.reader().id_of(terrain.path(content))?;
    Some(LifeGround::Terrain(named))
}

const ON_WATER: &str = "It lies on water, whichever liquid that is";
const ON_GROUND: &str = "What it lives on is picked already";

/// The fields of `module` its panel leaves out: what the stage sets or another row of the panel,
/// and what it can't have as it stands.
fn panel_hidden(module: &AreaModule, drawn: Drawn) -> Vec<&'static str> {
    let next = match drawn {
        Drawn::Next { turns, sized } => Some((turns, sized)),
        Drawn::Standing { .. } => None,
    };
    let turns = next.is_some_and(|(turns, _)| turns);
    let mut hidden = stage_fields(module).to_vec();
    match module {
        AreaModule::Thing(_) => {
            hidden.push(field_name!(Thing, prop));
            if turns {
                hidden.push(field_name!(Thing, turn));
            }
            if next.is_some_and(|(_, sized)| sized) {
                hidden.push(field_name!(Thing, scale));
            }
        }
        AreaModule::Group(_) if turns => hidden.push(field_name!(GroupCopy, turn)),
        AreaModule::Building(_) => {
            hidden.push(field_name!(Building, building));
            if turns {
                hidden.push(field_name!(Building, turn));
            }
        }
        AreaModule::Floor(_) => {
            hidden.push(field_name!(Floor, floor));
            if next.is_some() {
                hidden.push(field_name!(Floor, height));
            }
        }
        AreaModule::Wall(_) => hidden.push(field_name!(WallRun, wall)),
        AreaModule::Way(_) => hidden.extend(field_names!(Way, way, storeys)),
        AreaModule::Place(place) => {
            let whole = next.is_none() && place.outlines.is_empty();
            if whole {
                hidden.push(field_name!(AreaPlace, scatter));
            }
            if place.name.is_none() {
                hidden.push(field_name!(AreaPlace, shows_name));
            }
            if whole
                || place
                    .shows_name
                    .is_none_or(|shows| shows.on_map().is_none())
            {
                hidden.push(field_name!(AreaPlace, inside));
            }
        }
        AreaModule::Group(_) | AreaModule::Life(_) => {}
    }
    // A place's name is one of the things added to it, unlike what the others are called.
    if !matches!(module, AreaModule::Place(_)) {
        hidden.push(name_field(module));
    }
    hidden
}

/// Fills in what a part just added to `module` needs and its form can't know: a name no other
/// object of the scene has, and the height a building stands at.
fn settle(cx: &FormCx, module: &mut AreaModule, before: &AreaModule, bundle: &str) {
    match (module, before) {
        (AreaModule::Place(place), AreaModule::Place(before))
            if before.name.is_none() && place.name.as_deref() == Some("") =>
        {
            let mut names = HashSet::new();
            if let Some(area) = cx.project.read_so_far::<AreaDef>(bundle) {
                nodes::walk(&area.scene, &mut |_, node| {
                    names.extend(node.name().map(str::to_owned));
                });
            }
            place.name = Some(rows::free_name("Place", &names));
        }
        (AreaModule::Building(building), AreaModule::Building(before))
            if before.base.is_none() && building.base == Some(Meters(0.0)) =>
        {
            let stands = cx.content.as_ref().and_then(|content| {
                let id = content.by_path::<AreaDef>(bundle)?;
                let area = engine::systems::area::loaded(content, id)?;
                let buildings = area.parts.every::<AreaBuilding>();
                let mut buildings = buildings.into_iter().map(|(_, stood)| stood);
                let stood = buildings.find(|stood| stood.at == building.at)?;
                Some(stood.storeys.first()?.low)
            });
            building.base = stands.map(|low| Meters((low.0 * 4.0).round() / 4.0));
        }
        _ => {}
    }
}

/// The name of the place players read that `place` lies in, as the area `built` has it.
fn inside_of(built: &Area, place: &AreaPlace) -> Option<String> {
    let regions = &built.regions;
    let own = place.name.as_deref().and_then(|name| regions.by_name(name));
    let around = match own {
        Some(own) => regions.chain(own).get(1).copied(),
        None => {
            let points = place.outlines.iter().flatten().copied();
            (!place.outlines.is_empty())
                .then(|| regions.holding(Rect::from_points(points)))
                .flatten()
        }
    };
    around.map(|region| regions.name(region).to_owned())
}

/// The fields of `module` the stage sets, or another part of its card.
pub(super) fn stage_fields(module: &AreaModule) -> &'static [&'static str] {
    match module {
        AreaModule::Thing(_) => field_names!(Thing, at, storey),
        AreaModule::Group(_) => field_names!(GroupCopy, at, based_on, own),
        AreaModule::Building(_) => field_names!(Building, at, storeys, left_out),
        AreaModule::Floor(_) => field_names!(Floor, outline, storey, left_out),
        AreaModule::Wall(_) => field_names!(WallRun, points, left_out),
        AreaModule::Way(_) => field_names!(Way, points, left_out),
        AreaModule::Place(_) => field_names!(AreaPlace, outlines, left_out),
        AreaModule::Life(_) => field_names!(Life, at, outline, storey),
    }
}

/// The field of `module` holding what it is called.
pub(super) fn name_field(module: &AreaModule) -> &'static str {
    match module {
        AreaModule::Thing(_) => field_name!(Thing, name),
        AreaModule::Group(_) => field_name!(GroupCopy, name),
        AreaModule::Building(_) => field_name!(Building, name),
        AreaModule::Floor(_) => field_name!(Floor, name),
        AreaModule::Wall(_) => field_name!(WallRun, name),
        AreaModule::Way(_) => field_name!(Way, name),
        AreaModule::Place(_) => field_name!(AreaPlace, name),
        AreaModule::Life(_) => field_name!(Life, name),
    }
}

/// What lies under what `module` says of its own: what its prop shines and is used as, or the roof
/// of its kind of building.
pub(super) fn beneath(cx: &FormCx, module: &AreaModule) -> Vec<Beneath> {
    let reader = cx.project.reader();
    fn held<T: Serialize>(reader: &FolderReader, value: &T) -> Option<Value> {
        reader.to_json(value).ok()
    }
    let (path, fields) = match module {
        AreaModule::Thing(thing) => {
            let Some(path) = thing.prop.and_then(|prop| reader.path_of(prop)) else {
                return Vec::new();
            };
            let Ok(prop) = cx.project.read::<PropDef>(path) else {
                return Vec::new();
            };
            let light = prop.light.as_ref().and_then(|light| held(&reader, light));
            let used = prop.used.as_ref().and_then(|used| held(&reader, used));
            (path, vec![("light", light), ("use", used)])
        }
        AreaModule::Building(building) => {
            let Some(path) = reader.path_of(building.building) else {
                return Vec::new();
            };
            let Ok(kind) = cx.project.read::<BuildingDef>(path) else {
                return Vec::new();
            };
            (path, vec![("roof", held(&reader, &kind.roof))])
        }
        _ => return Vec::new(),
    };
    let fields = (fields.into_iter()).filter_map(|(name, value)| Some((name.to_owned(), value?)));
    vec![Beneath {
        whose: forms::name_of_thing(cx.project, path),
        fields: fields.collect(),
    }]
}

fn is_steps(cx: &FormCx, way: &Way) -> bool {
    let reader = cx.project.reader();
    let kind = reader
        .path_of(way.way)
        .map(|path| cx.project.read::<WayDef>(path));
    kind.is_some_and(|kind| kind.is_ok_and(|kind| kind.is_steps()))
}

/// The fields of `module` that say what differs from its kind where its kind says nothing, each
/// with the shape of the whole of it: none until those shapes are made.
pub(super) fn without_kinds(
    ui: &Ui,
    cx: &FormCx,
    module: &AreaModule,
    beneath: &[Beneath],
) -> Option<Vec<Whole>> {
    if !matches!(module, AreaModule::Thing(_)) {
        return Some(Vec::new());
    }
    let work = &cx.project.work;
    let wholes = [
        ("light", schema::at_hand::<PropLight>(work)),
        ("use", schema::at_hand::<ThingUse>(work)),
    ];
    let lies_under = |name: &str| beneath.iter().any(|lower| lower.fields.contains_key(name));
    let alone = (wholes.into_iter())
        .filter(|(name, _)| !lies_under(name))
        .map(|(name, whole)| Some((name, whole?)))
        .collect::<Option<Vec<Whole>>>();
    if alone.is_none() {
        ui.ctx().request_repaint();
    }
    alone
}

/// What the thing or the place `module` does, at `path` of its file: the one place every panel of
/// this page shows it. Whether any of it changed.
pub(super) fn what_it_does(
    ui: &mut Ui,
    cx: &mut FormCx,
    place: &mut AreaPlace,
    path: &str,
) -> bool {
    cx.places(&AreaModule::Place(place.clone()), path);
    forms::of_type_only(ui, cx, place, path, BEHAVIOUR).is_some()
}

/// The fields of a place that say what it does.
const BEHAVIOUR: &[&str] = &[
    field!(Behaviour, while_active),
    field!(Behaviour, script),
    field!(Behaviour, routines),
    field!(Behaviour, heard_as),
];

/// The fields several selected things share, as one form: a value they all have stands plain, one
/// they differ in is told as mixed, and an edit reaches every one of them. Things of different
/// kinds share what each kind has alike.
fn shared_fields(ui: &mut Ui, cx: &mut FormCx, inspected: &mut Inspected, path: &str) -> bool {
    let mut alone_in_each = Vec::new();
    for (_, module) in &inspected.modules {
        let Some(alone) = without_kinds(ui, cx, module, &beneath(cx, module)) else {
            return false;
        };
        alone_in_each.push(alone);
    }
    // What only some of their kinds have can't be said of all: alike it would be whole for some
    // and lack what it is for the others.
    let first = alone_in_each.first().cloned().unwrap_or_default();
    let in_all = |name: &str| {
        (alone_in_each.iter()).all(|each| each.iter().any(|(other, _)| *other == name))
    };
    let alone: Vec<Whole> = (first.into_iter())
        .filter(|(name, _)| in_all(name))
        .collect();
    let apart = (alone_in_each.iter().flatten()).filter(|(name, _)| !in_all(name));
    let hidden: Vec<&str> = (NEVER_SHARED.iter().copied())
        .chain(apart.map(|(name, _)| *name))
        .collect();
    let kinds: BTreeSet<AreaModuleKind> = (inspected.modules.iter())
        .map(|(_, module)| module.kind())
        .collect();
    let hidden = [hidden, unshared(cx, &kinds)].concat();
    let asked = (path, hidden.as_slice());
    if let [kind] = kinds.iter().copied().collect::<Vec<_>>().as_slice() {
        cx.terms = Arc::new(PageTerms {
            categories: categories::of_placed(*kind),
            ..PageTerms::default()
        });
        cx.sorts_at = path.to_owned();
    }
    let modules = inspected.modules.iter_mut().map(|(_, module)| module);
    let several: Vec<&mut AreaModule> = modules.collect();
    match kinds.first() {
        Some(AreaModuleKind::Thing) => shared_over::<Thing>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Life) => shared_over::<Life>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Place) => shared_over::<AreaPlace>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Wall) => shared_over::<WallRun>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Floor) => shared_over::<Floor>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Way) => shared_over::<Way>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Building) => shared_over::<Building>(ui, cx, several, &alone, asked),
        Some(AreaModuleKind::Group) => shared_over::<GroupCopy>(ui, cx, several, &alone, asked),
        None => false,
    }
}

/// What tells `kinds` apart in a scene, and the fields one of them has and another hasn't alike.
fn unshared<'a>(cx: &FormCx<'a>, kinds: &BTreeSet<AreaModuleKind>) -> Vec<&'a str> {
    let shapes = cx.shapes;
    let variants = shapes.scene_variants();
    let fields: Vec<Vec<(&'a String, &'a Value)>> = (variants.iter())
        .filter(|variant| kinds.iter().any(|kind| variant.tag == <&str>::from(*kind)))
        .map(|variant| schema::properties(variant.schema))
        .collect();
    let tells = |name: &String| variants.iter().any(|variant| variant.field == *name);
    let in_all = |name: &String, shape: &Value| {
        (fields.iter()).all(|fields| {
            let mut fields = fields.iter();
            fields.any(|(other, of)| *other == name && schema::alike(of, shape))
        })
    };
    let every = fields.iter().flatten();
    every
        .filter(|(name, shape)| tells(name) || !in_all(name, shape))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// What a panel never shows of a placed thing: where it lies, its seeds and keys, and what only
/// one of them can have.
const NEVER_SHARED: &[&str] = &[
    "name",
    "at",
    "outline",
    "outlines",
    "points",
    "storeys",
    "left_out",
    "based_on",
    "own",
    "seed",
    "storey",
    "while_active",
    "script",
    "routines",
    "heard_as",
];

/// The fields of `several` things as one form at `path`, the first of them a `T`: whether any
/// changed.
fn shared_over<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    several: Vec<&mut AreaModule>,
    alone: &[Whole],
    (path, hidden): (&str, &[&str]),
) -> bool {
    let reader = cx.project.reader();
    let held: Vec<serde_json::Map<String, Value>> = (several.iter())
        .filter_map(|one| match reader.to_json(&**one) {
            Ok(Value::Object(fields)) => Some(fields),
            _ => None,
        })
        .collect();
    let [first, others @ ..] = held.as_slice() else {
        return false;
    };
    if held.len() != several.len() {
        return false;
    }
    let mut alike = serde_json::Map::new();
    let mut mixed = serde_json::Map::new();
    for fields in &held {
        for (name, value) in fields {
            if held.iter().all(|other| other.get(name) == Some(value)) {
                alike.insert(name.clone(), value.clone());
            } else if !mixed.contains_key(name) {
                let shown = first.get(name).unwrap_or(value);
                mixed.insert(name.clone(), shown.clone());
            }
        }
    }
    // What can't be said of all of them stays as each has it.
    let shown = |name: &String| !hidden.contains(&name.as_str());
    alike.retain(|name, _| shown(name));
    mixed.retain(|name, _| shown(name));
    // A value of its own is told as mixed. What holds others shows as the first has it.
    let (groups, plain): (serde_json::Map<_, _>, serde_json::Map<_, _>) =
        (mixed.into_iter()).partition(|(_, value)| value.is_object() || value.is_array());
    let beneath = [Beneath {
        whose: format!("mixed among the {}", others.len() + 1),
        fields: groups,
    }];
    let apart = plain.keys().map(|name| format!("{path}/{name}")).collect();
    let around = std::mem::replace(&mut cx.mixed, apart);
    let said = fields_over::<T>(ui, cx, &alike, (&beneath, alone), path, hidden);
    cx.mixed = around;
    let Some(said) = said else {
        return false;
    };
    let mut changed = false;
    for (one, mut fields) in several.into_iter().zip(held) {
        for (name, value) in &said {
            if alike.get(name) != Some(value) {
                fields.insert(name.clone(), value.clone());
            }
        }
        fields.retain(|name, _| said.contains_key(name) || !alike.contains_key(name));
        match reader.from_json(&Value::Object(fields)) {
            Ok(read) => {
                *one = read;
                changed = true;
            }
            Err(why) => {
                cx.state.errors.insert(path.to_owned(), why);
            }
        }
    }
    changed
}

/// The selected modules of a scene as the inspector edits them, apart from the scene they lie in:
/// what a frame copies is what it shows.
struct Inspected {
    modules: Vec<(String, AreaModule)>,
}

impl Inspected {
    fn of(read: &SceneBundle, pointers: &[String]) -> Inspected {
        let module = |pointer: &String| {
            let module = nodes::module(read.nodes(), pointer)?;
            Some((pointer.clone(), module.clone()))
        };
        Inspected {
            modules: pointers.iter().filter_map(module).collect(),
        }
    }

    fn module(&self, pointer: &str) -> Option<&AreaModule> {
        self.modules
            .iter()
            .find(|(at, _)| at == pointer)
            .map(|(_, module)| module)
    }

    fn module_mut(&mut self, pointer: &str) -> Option<&mut AreaModule> {
        self.modules
            .iter_mut()
            .find(|(at, _)| at == pointer)
            .map(|(_, module)| module)
    }

    /// Writes `read`, the bundle at `bundle`, with the modules as inspected, as
    /// part of `edit`.
    fn write(
        self,
        read: &SceneBundle,
        edit: &mut ContentEdit,
        project: &crate::project::Project,
        bundle: &str,
    ) -> Result<(), String> {
        read.write(edit, project, bundle, |nodes| {
            for (pointer, module) in self.modules {
                if let Some(at) = nodes.module_mut(&pointer) {
                    *at = module;
                }
            }
        })
    }
}

#[derive(Default)]
pub(super) struct Followups {
    pub actions: Vec<super::AreaAction>,
    /// The file whose page is opened.
    pub open: Option<(String, LinkPress)>,
    /// Whether the building shown is gone inside of.
    pub go_inside: bool,
    /// The wall just put in the room shown, which is shown in its place.
    pub parted: Option<Fitting>,
    /// The parts of saved groups that a copy changed for the first time, which had no name.
    pub named: Vec<copy_card::NamedPart>,
}

/// What a warp of the area at `here` offers beside its fields: going through it, and laying its
/// other end where the area it leads to has no warp back.
fn warp_extras(
    ui: &mut Ui,
    project: &Project,
    here: &str,
    does: &Behaviour,
    out: &mut Followups,
    node: &str,
) {
    let destinations = super::warps::warp_destinations(does, project.reader().as_ref());
    if destinations.is_empty() {
        return;
    }
    let leads_back =
        (destinations.iter()).any(|(area, _)| super::warps::has_way_back(project, here, area));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for (area, at) in &destinations {
            let where_ = format!(
                "{} · {}, {}",
                forms::name_of_thing(project, area),
                forms::metres(at.x),
                forms::metres(at.y)
            );
            if controls::button(ui, "Go through")
                .on_hover_text(where_)
                .clicked()
            {
                out.actions.push(super::AreaAction::GoTo(area.clone(), *at));
            }
        }
        if !leads_back
            && controls::button(ui, "Add a warp back")
                .on_hover_text("Beside where this warp arrives, leading back here")
                .clicked()
        {
            out.actions
                .push(super::AreaAction::ReturnWarp(node.to_owned()));
        }
    });
}

/// Which groups the modules at `pointers` sit in, said in a line.
fn spans(
    scene: &[SceneNode],
    pointers: &[String],
    paths: &impl IdPaths,
    names: &impl Naming,
) -> String {
    let mut folders: Vec<String> = Vec::new();
    for pointer in pointers {
        let folder = nodes::place_of(pointer).map_or("", |(folder, _)| folder);
        let label = match folder {
            "" => "the top level".to_owned(),
            folder => nodes::node(scene, folder)
                .map(|node| super::shapes::node_label(node, paths, names))
                .unwrap_or_default(),
        };
        if !folders.contains(&label) {
            folders.push(label);
        }
    }
    let shown = match folders.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] if folders.len() <= 3 => format!("{} and {last}", first.join(", ")),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more groups", rest.len()),
    };
    format!("In {shown}")
}
