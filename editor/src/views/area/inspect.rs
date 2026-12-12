use engine::systems::area::OBJECT_RUNNER;
use std::collections::{BTreeMap, HashSet};
use ui::chip;
use ui::controls;
use ui::egui::Ui;
use ui::face;
use ui::form;
use ui::glyph::Mark;
use ui::menu;
use ui::panel;
use ui::sheet;
use ui::theme;

use crate::widgets::Badge;
use engine::core::content::{Content, ContentFile, FolderReader, table_of};
use engine::core::ground::GroundSize;
use engine::core::math::{Pos, Rng};
use engine::core::script::VariableType;
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::core::work::Work;
use engine::systems::area::AreaModuleKind;
use engine::systems::area::TerrainDef;
use engine::systems::area::prop::PropDef;
use strum::VariantArray;

use super::brush::{Brush, LARGEST_RADIUS, PaintMask, SMALLEST_RADIUS, SculptMode};
use super::liquid::LiquidMode;
use super::tools::{flood_said, refusal_said};
use engine::core::jobs::Handoff;
use engine::core::render::world::haze::MAX_HAZE_BOXES;
use engine::core::script::ScriptModule;
use engine::core::script::VarValue;
use engine::core::script::Variable;
use engine::field;
use engine::systems::area::blueprint;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::object::ObjectDef;
use engine::systems::area::scene::{self, ModuleNode, SceneNode, scene_file};
use engine::systems::area::{Area, AreaDef, AreaModule, FogBank, LightingDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::spawner::Spawner;

use super::clipboard::clipboard_panel;
use super::nodes::SceneBundle;
use super::pins::place_pick_panel;
use super::placement::{self, placement_extras};
use super::spawner::{from_npc, from_population, populations_card};
use super::{AreaTool, AreaViewState, nodes, scene_tree, stamp};
use crate::app::Editor;
use crate::forms::{self, FieldHole, FormAction, FormCx, FormHoles, HoleRequest};
use crate::keymap::EditorKey;
use crate::project::{ContentEdit, IdPaths, RowSelection};
use crate::row_form;
use crate::tabs::file_title;
use crate::widgets;
use crate::{picker, rows, schema};

/// The view's inspector: a paste or a pick under way, the selected nodes, the blueprint parts
/// edited in place, or else the card of the tool in hand.
pub fn sidebar(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    if !editor.views.area.views.contains(view_key) {
        return;
    }
    if editor.views.area.view(view_key).paste.is_some() {
        clipboard_panel(editor, ui);
        return;
    }
    if editor.pick.is_some() {
        place_pick_panel(editor, ui);
        return;
    }
    let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    let selection = editor.selection.clone();
    let in_place = snapshot
        .in_place
        .last()
        .map(|place| place.blueprint.clone());
    if in_place.is_some()
        && selection.keys.first() == in_place.as_ref()
        && !selection.parts.is_empty()
    {
        show_parts(editor, ui, view_key, &selection);
        return;
    }
    let parts: Vec<String> = super::selected_parts_of(editor, &snapshot.bundle)
        .into_iter()
        .cloned()
        .collect();
    let node = |part: &String| nodes::node(snapshot.nodes(), part);
    match parts.as_slice() {
        [folder] if node(folder).is_some_and(nodes::is_folder) => {
            folder_card(editor, ui, &snapshot, folder);
        }
        [] => tool(editor, ui, view_key, &snapshot),
        _ => show_parts(editor, ui, view_key, &selection),
    }
}

fn tool(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let content = snapshot.content.clone();
    match editor.views.area.view(view_key).tool {
        AreaTool::Sculpt => sculpt_card(editor, ui, view_key),
        AreaTool::Paint => paint_card(editor, ui, view_key, snapshot),
        AreaTool::Liquid => liquid_card(editor, ui, view_key, snapshot),
        AreaTool::Place => match editor.views.area.view(view_key).placeable.clone() {
            Some(super::Placeable::Prop(prop)) => prop_card(editor, ui, view_key, &prop),
            _ => stamp_card(editor, ui, view_key, &content),
        },
        AreaTool::Scatter => scatter_card(editor, ui, view_key),
        AreaTool::Select | AreaTool::Module | AreaTool::Region => form::nothing_selected(
            ui,
            "Select nodes in the scene or on the map, or take a tool with settings, to inspect them here.",
        ),
    }
}

fn brush_fields(ui: &mut Ui, brush: &mut Brush) {
    form::kv(ui, "radius", |ui| {
        let mut radius = brush.radius.0 as f32;
        if controls::doubling_slider(
            ui,
            &mut radius,
            SMALLEST_RADIUS.0 as f32..=LARGEST_RADIUS.0 as f32,
        )
        .changed()
        {
            brush.radius = Meters(f64::from(radius));
        }
        controls::key_hint_text(ui, &EditorKey::BrushLarger.cap(), "grows");
    });
    form::kv(ui, "strength", |ui| {
        controls::slider(ui, &mut brush.strength, 0.0..=1.0);
    });
    form::kv(ui, "falloff", |ui| {
        controls::slider(ui, &mut brush.falloff, 0.0..=1.0);
    });
}

fn sculpt_card(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    tool_card(ui, "Sculpt", |ui| {
        form::kv(ui, "mode", |ui| {
            for mode in SculptMode::VARIANTS {
                if chip::mode(ui, mode.as_ref(), view.sculpt == *mode).clicked() {
                    view.sculpt = *mode;
                }
            }
        });
        form::hint(ui, "Ctrl smooths, Shift inverts while you drag.");
        brush_fields(ui, &mut view.brush);
        if view.sculpt == SculptMode::Level {
            form::kv(ui, "level", |ui| {
                let mut level = view.level.0 as f32;
                if controls::slider(ui, &mut level, -8.0..=16.0).changed() {
                    view.level = Meters(f64::from(level));
                }
            });
        }
    });
}

fn paint_card(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let viewed = snapshot.bundle.clone();
    let mut picked = editor
        .views
        .area
        .view(view_key)
        .paint_terrain
        .clone()
        .unwrap_or_default();
    let mut actions = Vec::new();
    let mut changed = false;
    tool_card(ui, "Paint", |ui| {
        {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = editor;
            let project = project.as_ref().expect("a project");
            let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
                .editing(table_of(&viewed).unwrap_or_default(), Some(&viewed));
            form::kv(ui, "terrain", |ui| {
                changed = picker::row(
                    ui,
                    &mut cx,
                    TerrainDef::TABLE,
                    &mut picked,
                    "/paint/terrain",
                );
            });
        }
        match editor.read::<TerrainDef>(&picked).and_then(Result::ok) {
            Some(terrain) => {
                let [r, g, b, _] = terrain.color.0.to_be_bytes();
                let color = ui::egui::Color32::from_rgb(r, g, b);
                let blocks = terrain.walk == engine::systems::area::Walk::Blocks;
                form::kv(ui, "", |ui| {
                    let (rect, _) = ui.allocate_exact_size(
                        ui::egui::Vec2::new(ui.available_width(), 14.0),
                        ui::egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rect, 3.0, color);
                    if blocks {
                        ui::paint::hatched(
                            ui.painter(),
                            rect,
                            ui::ink::wash(theme::TEXT, 0.4),
                            8.0,
                        );
                    }
                });
                if blocks {
                    form::hint(ui, "Nobody walks where this terrain is painted.");
                }
                if terrain.silt > 0.0 {
                    form::hint(
                        ui,
                        &format!(
                            "Silts {}: it clouds shallow liquid over it in its own colour.",
                            terrain.silt
                        ),
                    );
                }
            }
            None => form::hint(
                ui,
                "Pick a terrain file to paint with; any in the game will do.",
            ),
        }
        let view = editor.views.area.view_mut(view_key);
        form::kv(ui, "radius", |ui| {
            let mut radius = view.brush.radius.0 as f32;
            if controls::doubling_slider(
                ui,
                &mut radius,
                SMALLEST_RADIUS.0 as f32..=LARGEST_RADIUS.0 as f32,
            )
            .changed()
            {
                view.brush.radius = Meters(f64::from(radius));
            }
            controls::key_hint_text(ui, &EditorKey::BrushLarger.cap(), "grows");
        });
        form::kv(ui, "fray", |ui| {
            controls::slider(ui, &mut view.brush.falloff, 0.0..=1.0)
                .on_hover_text("how far in from the rim the edge dithers");
        });
        form::kv(ui, "where", |ui| {
            ui.horizontal_wrapped(|ui| {
                for mask in PaintMask::VARIANTS {
                    if chip::mode(ui, mask.as_ref(), view.paint_mask == *mask).clicked() {
                        view.paint_mask = *mask;
                    }
                }
            });
        });
        form::kv(ui, "liquid", |ui| {
            let mut shown = !view.bare_bed;
            if controls::tick(ui, &mut shown)
                .on_hover_text("off, the picture leaves the liquid out and shows the bare bed")
                .changed()
            {
                view.bare_bed = !shown;
            }
        });
    });
    for action in actions {
        row_form::act(editor, action, AreaDef::TABLE, "");
    }
    if changed && !picked.is_empty() {
        editor.views.area.view_mut(view_key).paint_terrain = Some(picked);
    }
}
/// The Liquid tool's card: the liquid it lays, what it does where it is used, and for a flood the
/// level it fills to and what it would lay.
fn liquid_card(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    let viewed = snapshot.bundle.clone();
    let mut picked = editor
        .views
        .area
        .view(view_key)
        .liquid
        .file
        .clone()
        .unwrap_or_default();
    let mut actions = Vec::new();
    let mut changed = false;
    let mut make = false;
    tool_card(ui, "Liquid", |ui| {
        {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = editor;
            let project = project.as_ref().expect("a project");
            let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
                .editing(table_of(&viewed).unwrap_or_default(), Some(&viewed));
            form::kv(ui, "liquid", |ui| {
                changed = picker::row(ui, &mut cx, LiquidDef::TABLE, &mut picked, "/liquid/file");
            });
        }
        let view = editor.views.area.view_mut(view_key);
        let tool = &mut view.liquid;
        if picked.is_empty() {
            form::hint(ui, "Liquid lies over the ground you sculpt and paint.");
            make = controls::marked_primary(ui, Mark::Plus, "New liquid").clicked();
            return;
        }
        form::kv(ui, "", |ui| {
            make = controls::marked(ui, Mark::Plus, "New").clicked();
        });
        form::kv(ui, "mode", |ui| {
            ui.horizontal_wrapped(|ui| {
                for mode in LiquidMode::VARIANTS {
                    if chip::mode(ui, mode.as_ref(), tool.mode == *mode)
                        .on_hover_text(mode.hint())
                        .clicked()
                    {
                        tool.cancel();
                        tool.mode = *mode;
                    }
                }
            });
        });
        form::hint(ui, tool.mode.hint());
        if tool.mode != LiquidMode::Flood {
            brush_fields(ui, &mut view.brush);
            return;
        }
        form::kv(ui, "level", |ui| {
            let shown = tool.level.or(tool.flood.as_ref().map(|flood| flood.level));
            let mut level = shown.map_or(0.0, |level| level.0);
            let field = ui::egui::DragValue::new(&mut level)
                .speed(0.05)
                .max_decimals(2)
                .suffix(" m");
            if ui.add_enabled(!tool.laying, field).changed() {
                tool.level = Some(Meters(level));
            }
            if chip::mode(ui, "pick", tool.picking_level)
                .on_hover_text("click liquid in the picture to take its level and lay more of it")
                .clicked()
            {
                tool.picking_level = !tool.picking_level;
            }
            if tool.level.is_some()
                && controls::button(ui, "Follow the ground")
                    .on_hover_text("a metre over whatever lies under the pointer")
                    .clicked()
            {
                tool.level = None;
            }
        });
        form::hint(ui, "The wheel moves the level while a flood shows.");
        controls::key_hint_text(ui, &EditorKey::Zoom.cap(), "and the wheel zoom");
        controls::key_hint_sentence(
            ui,
            &EditorKey::Unsnapped.cap(),
            "and a click take the level and the liquid under the pointer",
        );
        ui.add_space(4.0);
        match (&tool.flood, tool.refused) {
            (Some(flood), _) if tool.laying => {
                let (done, reached) = flood.tiles();
                ui.label(theme::muted(format!("Flooding… {done} of {reached} tiles")).size(12.5));
                ui::paint::progress_line(
                    ui,
                    ui::egui::Vec2::new(ui.available_width(), 4.0),
                    done as f32 / reached.max(1) as f32,
                    theme::ACCENT,
                );
                controls::key_hint_text(ui, &EditorKey::Cancel.cap(), "leaves it dry");
            }
            (Some(flood), _) => {
                ui.label(format!("Would flood {}.", flood_said(flood)));
                if !flood.is_whole() {
                    let (done, reached) = flood.tiles();
                    ui.label(
                        theme::muted(format!("Spreading… {done} of {reached} tiles")).size(12.5),
                    );
                }
                if let Some((last, rest)) = flood.open.names().split_last() {
                    let sides = match rest {
                        [] => (*last).to_owned(),
                        rest => format!("{} and {last}", rest.join(", ")),
                    };
                    controls::notice(ui, "Runs off the area");
                    form::hint(ui, &format!("The basin has no rim to the {sides}."));
                }
                if let Some((last, rest)) = flood.past_reach.names().split_last() {
                    let sides = match rest {
                        [] => (*last).to_owned(),
                        rest => format!("{} and {last}", rest.join(", ")),
                    };
                    controls::notice(ui, "Stops at its reach");
                    form::hint(
                        ui,
                        &format!(
                            "The basin has no rim within {} tiles to the {sides}: the flood stops there.",
                            super::liquid::FLOOD_REACH_TILES
                        ),
                    );
                }
                form::hint(ui, "Click the ground to flood it, as one step to undo.");
            }
            (None, Some(refused)) => form::hint(ui, &refusal_said(refused, tool.level)),
            (None, None) => form::hint(ui, "Point at the ground to see what a flood would fill."),
        }
    });
    for action in actions {
        row_form::act(editor, action, AreaDef::TABLE, "");
    }
    if make {
        let folder = engine::core::content::parent_of(&viewed).to_owned();
        match rows::new_file(editor, &folder, LiquidDef::TABLE) {
            Ok(path) => picked = path,
            Err(error) => editor.toast(format!("No new liquid: {error}")),
        }
        changed = !picked.is_empty();
    }
    if changed && !picked.is_empty() {
        let tool = &mut editor.views.area.view_mut(view_key).liquid;
        tool.cancel();
        tool.file = Some(picked);
    }
}

fn prop_card(editor: &mut Editor, ui: &mut Ui, view_key: &str, prop: &str) {
    let def = editor.read::<PropDef>(prop).and_then(Result::ok);
    let view = editor.views.area.view_mut(view_key);
    tool_card(ui, "Place", |ui| {
        form::kv_text(ui, "prop", prop);
        if let Some(def) = def
            && let Some(bounds) = def.footprint.bounds(Pos::new(0.0, 0.0), Degrees(0.0), 1.0)
        {
            form::kv_text(
                ui,
                "footprint",
                format!(
                    "{} × {} m",
                    crate::forms::metres(bounds.size.width),
                    crate::forms::metres(bounds.size.height)
                ),
            );
        }
        form::kv(ui, "turned", |ui| {
            ui.label(face::mono(format!("{}°", view.place_yaw.0.round())));
            controls::key_hint_text(ui, &EditorKey::TurnClockwise.cap(), "turns");
        });
        form::kv(ui, "snap", |ui| {
            ui.label(theme::muted("half metres").size(12.5));
            controls::key_hint_text(ui, &EditorKey::Unsnapped.cap(), "for 1/16");
        });
        form::hint(
            ui,
            "Click the ground to place one. Pick another prop in the palette below.",
        );
    });
}

fn scatter_card(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view(view_key);
    tool_card(ui, "Scatter", |ui| {
        match view.prop() {
            Some(prop) => form::kv_text(ui, "prop", prop),
            None => form::hint(ui, "Pick a prop in the palette below."),
        }
        form::hint(
            ui,
            "Drag a region on the ground to scatter copies of the prop over it. Reseed a scatter from its card to lay them out anew.",
        );
    });
}

fn folder_card(editor: &mut Editor, ui: &mut Ui, snapshot: &super::AreaSnapshot, pointer: &str) {
    let Some(node) = nodes::node(snapshot.nodes(), pointer).cloned() else {
        return;
    };
    let label = node.label().unwrap_or_default().to_owned();
    let mut counts: BTreeMap<AreaModuleKind, usize> = BTreeMap::new();
    nodes::walk(nodes::children_of(&node), &mut |_, child| {
        if let SceneNode::Module(module) = child {
            *counts.entry(module.module.kind()).or_default() += 1;
        }
    });
    let flags = snapshot.flags.row(pointer);
    let mut action = None;
    ui.label(
        theme::muted(format!("{} › {label}", file_title(&snapshot.bundle)))
            .monospace()
            .size(13.0),
    );
    ui.add_space(4.0);
    panel::tile_across(ui, true, |ui| {
        let state = if flags.hidden.on() { "hidden" } else { "" };
        panel::subtitled(ui, &format!("folder {label}"), state);
        ui.add_space(4.0);
        if counts.is_empty() {
            ui.label(theme::muted("Empty").size(12.5));
        }
        for (kind, count) in &counts {
            ui.horizontal(|ui| {
                widgets::badge(ui, Badge::of_module(*kind));
                ui.label(face::mono(format!("{count} × {}", schema::title(kind.tag()))).size(13.0));
            });
        }
        ui.add_space(4.0);
        form::kv(ui, "shown", |ui| {
            if controls::tick(ui, &mut !flags.hidden.on()).clicked() {
                action = Some(FolderAction::Toggle(scene_tree::RowToggle::Hide));
            }
        });
        form::kv(ui, "locked", |ui| {
            if controls::tick(ui, &mut flags.locked.on()).clicked() {
                action = Some(FolderAction::Toggle(scene_tree::RowToggle::Lock));
            }
        });
    });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if controls::marked(ui, Mark::Copy, "Make blueprint").clicked() {
            action = Some(FolderAction::MakeBlueprint);
        }
        if controls::button(ui, "Ungroup").clicked() {
            action = Some(FolderAction::Ungroup);
        }
        if controls::button(ui, "Select what's inside").clicked() {
            action = Some(FolderAction::SelectInside);
        }
    });
    let bundle = snapshot.bundle.clone();
    match action {
        Some(FolderAction::Toggle(toggle)) => {
            scene_tree::toggle(editor, &bundle, &[pointer.to_owned()], toggle);
        }
        Some(FolderAction::MakeBlueprint) => {
            if let Some(snapshot) = super::AreaSnapshot::for_bundle(editor, &bundle) {
                super::run_action(editor, &snapshot, super::AreaAction::MakeBlueprint);
            }
        }
        Some(FolderAction::Ungroup) => scene_tree::ungroup(editor, &bundle, &[pointer.to_owned()]),
        Some(FolderAction::SelectInside) => {
            let mut inside = Vec::new();
            nodes::walk(nodes::children_of(&node), &mut |at, child| {
                if matches!(child, SceneNode::Module(_)) {
                    inside.push(format!("{pointer}/children{at}"));
                }
            });
            nodes::select(editor, &bundle, inside);
        }
        None => {}
    }
}

enum FolderAction {
    Toggle(scene_tree::RowToggle),
    MakeBlueprint,
    Ungroup,
    SelectInside,
}

fn tool_card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    panel::tile_across(ui, true, |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::strong(title).monospace());
        });
        ui.add_space(4.0);
        body(ui);
    });
}

fn stamp_card(editor: &mut Editor, ui: &mut Ui, view_key: &str, content: &Content) {
    let stamp = editor.views.area.view(view_key).stamp().map(str::to_owned);
    let viewed = super::viewed_bundle(view_key)
        .expect("an area or blueprint view")
        .to_owned();
    let mut save = false;
    tool_card(ui, "Stamp", |ui| {
        let mut picked = stamp.clone().unwrap_or_default();
        let mut actions = Vec::new();
        {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = editor;
            let project = project.as_ref().expect("a project");
            let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
                .editing(table_of(&viewed).unwrap_or_default(), Some(&viewed));
            form::kv(ui, "blueprint", |ui| {
                if picker::row(
                    ui,
                    &mut cx,
                    BlueprintDef::TABLE,
                    &mut picked,
                    "/stamp/blueprint",
                ) && !picked.is_empty()
                {
                    editor.views.area.view_mut(view_key).placeable =
                        Some(super::Placeable::Blueprint(picked.clone()));
                }
            });
        }
        for action in actions {
            row_form::act(editor, action, AreaDef::TABLE, "");
        }
        let Some(stamp) = editor.views.area.view(view_key).stamp().map(str::to_owned) else {
            form::hint(
                ui,
                "Pick a blueprint below, then click to place one or drag a line.",
            );
            return;
        };
        let Some(reader) = editor.reader() else {
            return;
        };
        let footprint = {
            let values = stamp::stamp_values(editor, Some(&stamp));
            let size = stamp::stamp_footprint(editor, content, &reader, &stamp, &values);
            (
                size.width.round().max(1.0) as u32,
                size.height.round().max(1.0) as u32,
            )
        };
        let variables = editor
            .read::<BlueprintDef>(&stamp)
            .and_then(Result::ok)
            .map(|def| def.variables.clone())
            .unwrap_or_default();
        let settings = editor.settings.stamps.entry(stamp.clone()).or_default();
        form::kv(ui, "turned", |ui| {
            for quarters in 0..4u8 {
                let on = settings.quarter_turns == quarters;
                if chip::mode(ui, format!("{}°", u32::from(quarters) * 90), on).clicked() {
                    settings.quarter_turns = quarters;
                    save = true;
                }
            }
            controls::key_hint_text(ui, &EditorKey::TurnClockwise.cap(), "turns");
        });
        form::kv(ui, "spacing", |ui| {
            let label = match settings.spacing {
                None => format!("footprint · {} × {}", footprint.0, footprint.1),
                Some(n) => format!("{n} m"),
            };
            controls::combo((view_key, "spacing"))
                .selected_text(face::mono(label))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            settings.spacing.is_none(),
                            face::mono(format!("footprint · {} × {}", footprint.0, footprint.1)),
                        )
                        .clicked()
                    {
                        settings.spacing = None;
                        save = true;
                    }
                    for n in [1u32, 2, 4, 8, 16, 32] {
                        if ui
                            .selectable_label(
                                settings.spacing == Some(n),
                                face::mono(format!("{n} m")),
                            )
                            .clicked()
                        {
                            settings.spacing = Some(n);
                            save = true;
                        }
                    }
                });
        });
        form::kv(ui, "snap", |ui| {
            ui.label(theme::muted("half metres").size(12.5));
            controls::key_hint_text(ui, &EditorKey::Unsnapped.cap(), "for 1/16");
        });
        if variables.is_empty() {
            form::kv_text(ui, "values", "none: no variables");
        } else {
            let mut values = settings.values.clone();
            let mut values_changed = false;
            {
                let Editor {
                    project,
                    form,
                    shapes,
                    ..
                } = editor;
                let project = project.as_ref().expect("a project");
                let mut actions = Vec::new();
                let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
                    .editing(table_of(&viewed).unwrap_or_default(), Some(&viewed));
                for (name, variable) in &variables {
                    form::kv(ui, name, |ui| {
                        let mut value = values.get(name).cloned().unwrap_or_else(|| {
                            placement::variable_default(&reader, variable).unwrap_or_else(|| {
                                placement::variable_template(variable, cx.nearby())
                            })
                        });
                        if variable.ty == VariableType::Name {
                            ui.label(theme::muted("named per copy").size(12.5));
                            return;
                        }
                        let edited = placement::variable_field(
                            ui,
                            &mut cx,
                            variable,
                            &mut value,
                            &format!("/stamp/{stamp}/{name}"),
                        );
                        if edited || (!values.contains_key(name) && variable.default.is_none()) {
                            values.insert(name.clone(), value);
                            values_changed = true;
                        }
                    });
                }
            }
            if values_changed {
                let settings = editor.settings.stamps.entry(stamp.clone()).or_default();
                settings.values = values;
                save = true;
            }
        }
    });
    if save {
        editor.save_settings();
    }
}

fn show_parts(editor: &mut Editor, ui: &mut Ui, view_key: &str, selection: &RowSelection) {
    let Some(bundle) = selection.keys.first().cloned() else {
        return;
    };
    let Some(read) = nodes::bundle_of(editor, &bundle) else {
        return;
    };
    let size = read.size();
    let selected: Vec<String> = selection
        .parts
        .iter()
        .filter(|part| nodes::module_node(read.nodes(), part).is_some())
        .cloned()
        .collect();
    if selected.is_empty() {
        return;
    }
    let mut inspected = Inspected::of(&read, &selected);
    let shapes = editor.shapes.clone();
    let table = table_of(&bundle).unwrap_or(AreaDef::TABLE).to_owned();
    let mut changed = false;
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
                .map(|module| super::shapes::label(&module.module, reader.as_ref()))
                .unwrap_or_default();
            changed = module_inspector(
                ui,
                &mut cx,
                view,
                ModuleSpot {
                    bundle: &bundle,
                    size,
                    node,
                },
                &mut inspected,
                &mut out,
            );
        } else {
            label = format!("{} modules", selected.len());
            ui.label(
                theme::muted(format!(
                    "{} › {} modules",
                    file_title(&bundle),
                    selected.len()
                ))
                .monospace()
                .size(13.0),
            );
            ui.label(theme::muted(spans(read.nodes(), &selected, reader.as_ref())).size(12.5));
            ui.add_space(4.0);
            panel::tile_across(ui, true, |ui| {
                panel::header(ui, &format!("{} modules", selected.len()), "", |ui| {
                    if menu::entry(ui, "Copy").clicked() {
                        out.actions.push(super::AreaAction::Copy);
                        ui.close();
                    }
                    if menu::entry(ui, "Duplicate").clicked() {
                        out.actions.push(super::AreaAction::Duplicate);
                        ui.close();
                    }
                    if ui
                        .add(widgets::shortcut_button("Remove all", EditorKey::Delete))
                        .clicked()
                    {
                        out.actions.push(super::AreaAction::Delete);
                        ui.close();
                    }
                });
                ui.add_space(4.0);
                changed |= placement::shared_values(ui, &mut cx, &mut inspected.modules);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add(widgets::shortcut_button(
                        "Group into folder",
                        EditorKey::Group,
                    ))
                    .clicked()
                {
                    group = true;
                }
                if controls::marked(ui, Mark::Copy, "Make blueprint").clicked() {
                    out.actions.push(super::AreaAction::MakeBlueprint);
                }
            });
            controls::key_hint_text(
                ui,
                &EditorKey::MakeBlueprint.cap(),
                "makes a blueprint of the selection",
            );
        }
    }
    if changed && let Some(project) = editor.project.as_ref() {
        let mut edit = ContentEdit::new(format!("Edit {label}"));
        match inspected.write(&read, &mut edit, project, &bundle) {
            Ok(()) => {
                editor.apply(edit);
            }
            Err(error) => editor.toast(error),
        }
    }
    for action in actions {
        row_form::act(editor, action, &table, &bundle);
    }
    if group {
        let ids = super::AreaSnapshot::for_view(editor, view_key)
            .map(|snapshot| scene_tree::selected_ids(&snapshot, &editor.selection))
            .unwrap_or_default();
        editor.views.area.view_mut(view_key).scene.queued =
            Some(scene_tree::SceneAction::Group(ids));
    }
    for action in out.actions {
        if let Some(snapshot) = super::AreaSnapshot::for_bundle(editor, &bundle) {
            super::run_action(editor, &snapshot, action);
        }
    }
    if editor.pick.is_some() {
        ui.add_space(6.0);
        place_pick_panel(editor, ui);
    }
}

/// Where a module an inspector shows is: the bundle, the size of its ground and its node.
#[derive(Clone, Copy)]
struct ModuleSpot<'a> {
    bundle: &'a str,
    size: GroundSize,
    node: &'a str,
}

/// The card of the module at `node` of what is inspected of the area or blueprint at `bundle`:
/// its fields as the game reads them, a blueprint's holes among them, and what its kind adds.
fn module_inspector(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: Option<&mut AreaViewState>,
    spot: ModuleSpot,
    inspected: &mut Inspected,
    out: &mut Followups,
) -> bool {
    let ModuleSpot { bundle, size, node } = spot;
    let path = node.to_owned();
    let reader = cx.project.reader();
    let Some(module) = inspected.module(node) else {
        return false;
    };
    let kind = module.module.kind();
    let shown_kind = kind.tag().replace('_', " ");
    let crumbs: Vec<String> = std::iter::once(file_title(bundle).to_owned())
        .chain(folders_above(inspected.scene, node, reader.as_ref()))
        .chain(std::iter::once(shown_kind.clone()))
        .collect();
    ui.label(theme::muted(crumbs.join(" › ")).monospace().size(13.0));
    ui.add_space(4.0);
    let holes_here = table_of(bundle) == Some(BlueprintDef::TABLE);
    if holes_here {
        cx.holes = Some(form_holes(
            &reader,
            &inspected.variables,
            &module.module,
            &module.holes,
            &path,
        ));
    }
    let Some(module) = inspected.module_mut(node) else {
        return false;
    };
    let mut changed = false;
    panel::tile_across(ui, true, |ui| {
        panel::header(ui, &shown_kind, "", |ui| {
            if menu::entry(ui, "Copy").clicked() {
                out.actions.push(super::AreaAction::Copy);
                ui.close();
            }
            if menu::entry(ui, "Duplicate").clicked() {
                out.actions.push(super::AreaAction::Duplicate);
                ui.close();
            }
            ui.separator();
            if ui
                .add(widgets::shortcut_button("Remove", EditorKey::Delete))
                .clicked()
            {
                out.actions.push(super::AreaAction::Delete);
                ui.close();
            }
        });
        ui.add_space(4.0);
        let bounded = matches!(&module.module, AreaModule::Spawner(s) if s.within.is_some());
        let area = cx.project.read::<AreaDef>(bundle).ok();
        let under_air = area.as_ref().is_some_and(|area| {
            let reader = cx.project.reader();
            reader
                .path_of(area.lighting)
                .and_then(|lighting| cx.project.read::<LightingDef>(lighting).ok())
                .is_some_and(|lighting| lighting.sky.is_air())
        });
        changed |= module_fields(ui, cx, &mut module.module, &path, under_air);
        if let (AreaModule::Fog(bank), Some(area)) = (&module.module, &area) {
            let built = cx.content.as_ref().and_then(|content| {
                content
                    .by_path::<AreaDef>(bundle)
                    .and_then(|id| engine::systems::area::loaded(content, id))
            });
            fog_extras(
                ui,
                &cx.project.work,
                (area, under_air),
                built.map(|built| &**built),
                bank,
            );
        }
        if let AreaModule::Spawner(spawner) = &mut module.module
            && !bounded
            && let Some(within) = &mut spawner.within
        {
            *within = size.meters().bounds();
        }
        if let (AreaModule::Spawner(_) | AreaModule::Population(_), Some(view)) =
            (&mut module.module, view)
        {
            let preview = view.spawner_previews.entry(path.clone()).or_default();
            form::kv(ui, "preview", |ui| {
                let mut shown = !preview.hidden;
                if controls::tick(ui, &mut shown).changed() {
                    preview.hidden = !shown;
                }
                if controls::marked(ui, Mark::Reload, "Re-roll").clicked() {
                    preview.seed = preview.seed.wrapping_add(1);
                }
            });
        }
    });
    match &mut module.module {
        AreaModule::Blueprint(placement) => {
            let placed = reader
                .path_of(placement.blueprint)
                .map(str::to_owned)
                .and_then(|path| Some((cx.project.read::<BlueprintDef>(&path).ok()?, path)));
            if let Some((def, placed)) = placed
                && !def.variables.is_empty()
            {
                sheet::section(ui, &format!("Values · {}", file_title(&placed)));
                panel::titled_tile(ui, false, "values", |ui| {
                    changed |= placement::placement_card(ui, cx, placement, &def, &path);
                });
            }
            placement_extras(ui, cx, placement, out, node);
        }
        AreaModule::Spawner(spawner) => {
            let mut shown = Vec::new();
            for wave in &spawner.populations {
                if !shown.contains(&wave.population) {
                    shown.push(wave.population);
                    from_population(ui, cx, wave.population);
                }
            }
        }
        AreaModule::Population(lives) => from_population(ui, cx, lives.population()),
        AreaModule::Resident(resident) => {
            if let Some(npc) = reader.path_of(resident.npc) {
                from_npc(ui, cx, npc);
            }
        }
        AreaModule::Object(object) => {
            ui.add_space(4.0);
            changed |= object_scripts(ui, cx, object, node);
            object_extras(ui, object, reader.as_ref(), out, node);
        }
        AreaModule::Strewn(strewn) => {
            ui.add_space(4.0);
            if controls::button(ui, "Roll again")
                .on_hover_text("lays the copies out anew")
                .clicked()
            {
                strewn.seed = Rng::random_seed();
                changed = true;
            }
        }
        AreaModule::Script(_) if holes_here => {
            form::hint(
                ui,
                "In a blueprint, this script runs once for each placement.",
            );
        }
        _ => {}
    }
    if let Some(holes) = cx.holes.take() {
        for request in holes.requests {
            changed |= apply_hole(&reader, inspected, node, &path, request);
        }
    }
    changed
}

/// What a fog bank's fields leave unsaid: how high its top stands over the ground it lies on in
/// the area as `built`, what lights it, and how many banks the picture draws of those the area
/// lays.
fn fog_extras(
    ui: &mut Ui,
    work: &Work,
    (area, under_air): (&AreaDef, bool),
    built: Option<&Area>,
    bank: &FogBank,
) {
    let laid = built.and_then(|built| {
        built
            .fogs
            .iter()
            .find(|laid| laid.bank == *bank)
            .map(|laid| (laid, built))
    });
    let floor = laid
        .map(|(laid, built)| laid.floor(&built.heights, &built.liquid, (work, Handoff::AsDone)));
    match floor.flatten() {
        Some(floor) => form::hint(
            ui,
            &format!(
                "Its top stands at {} m, over the lowest ground or liquid in it at {} m: whatever \
                 is higher rises out of it.",
                forms::metres(floor.0 + bank.depth.0),
                forms::metres(floor.0),
            ),
        ),
        None => {
            form::hint(
                ui,
                "How high its top stands is worked out from the lowest ground or liquid in it.",
            );
            if floor.is_some() {
                ui.ctx().request_repaint();
            }
        }
    }
    if under_air {
        form::hint(
            ui,
            "Under the air the sky lights the fog; a glow of its own shows only under a dark sky.",
        );
    }
    let mut banks = 0;
    nodes::walk(&area.scene, &mut |_, node| {
        if let SceneNode::Module(module) = node
            && matches!(module.module, AreaModule::Fog(_))
        {
            banks += 1;
        }
    });
    if banks + NEARLY_TOO_MANY >= MAX_HAZE_BOXES {
        controls::notice(
            ui,
            &format!(
                "{banks} fog banks lie here; the picture draws the {MAX_HAZE_BOXES} nearest the eye"
            ),
        );
    }
}

/// How many banks short of all the picture draws an area's count is warned of.
const NEARLY_TOO_MANY: usize = 4;

/// The fields of `module` as the game reads them, without those its kind's own parts of the card
/// edit; `under_air` when the area's sky is the air, which leaves a fog bank's glow unused.
fn module_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    module: &mut AreaModule,
    path: &str,
    under_air: bool,
) -> bool {
    match module {
        AreaModule::Object(object) => {
            forms::of_type_without(ui, cx, object, path, &[field!(ObjectDef, scripts)])
        }
        AreaModule::Fog(bank) if under_air && bank.glow.is_none() => {
            forms::of_type_without(ui, cx, bank, path, &[field!(FogBank, glow)])
        }
        AreaModule::Fog(bank) => forms::of_type(ui, cx, bank, path),
        AreaModule::Prop(prop) => forms::of_type(ui, cx, prop, path),
        AreaModule::Strewn(strewn) => forms::of_type(ui, cx, strewn, path),
        AreaModule::Light(light) => forms::of_type(ui, cx, light, path),
        AreaModule::Blueprint(placement) => forms::of_type_without(
            ui,
            cx,
            placement,
            path,
            &[field!(engine::systems::area::Placement, values)],
        ),
        AreaModule::Spawner(spawner) => {
            let rest =
                forms::of_type_without(ui, cx, spawner, path, &[field!(Spawner, populations)]);
            let populations = populations_card(ui, cx, spawner, path);
            return populations || rest.is_some();
        }
        AreaModule::Population(lives) => forms::of_type(ui, cx, lives, path),
        AreaModule::Resident(resident) => forms::of_type(ui, cx, resident, path),
        AreaModule::Script(script) => forms::of_type(ui, cx, script, path),
        AreaModule::CharacterPlace(place) => forms::of_type(ui, cx, place, path),
        AreaModule::Overlook(overlook) => forms::of_type(ui, cx, overlook, path),
        AreaModule::Region(region) => forms::of_type(ui, cx, region, path),
        AreaModule::Building(building) => forms::of_type(ui, cx, building, path),
        AreaModule::Liquid(laid) => forms::of_type(ui, cx, laid, path),
        AreaModule::Floor(floor) => forms::of_type(ui, cx, floor, path),
        AreaModule::Wall(run) => forms::of_type(ui, cx, run, path),
        AreaModule::Way(way) => forms::of_type(ui, cx, way, path),
        AreaModule::Climb(climb) => forms::of_type(ui, cx, climb, path),
    }
    .is_some()
}

/// The scripts of the object at the scene node `node`, each as a card.
fn object_scripts(ui: &mut Ui, cx: &mut FormCx, object: &mut ObjectDef, node: &str) -> bool {
    let path = format!("{node}{}", field!(ObjectDef, scripts));
    let held = cx.runner.replace(OBJECT_RUNNER);
    let changed = crate::row_form::scripts::script_cards(
        ui,
        cx,
        AreaDef::TABLE,
        OBJECT_RUNNER,
        &mut object.scripts,
        &path,
        FormAction::NewObjectScript {
            node: node.to_owned(),
        },
    );
    cx.runner = held;
    changed.is_some()
}

/// Makes a script run by the object at the scene node `node` of `bundle`, beside it and named after
/// the object, and names it in the object's scripts, as one step.
pub(crate) fn new_object_script(
    editor: &mut Editor,
    bundle: &str,
    node: &str,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", file_title(bundle)))?;
    let Some(AreaModule::Object(object)) =
        nodes::module_node(read.nodes(), node).map(|module| &module.module)
    else {
        return Err(format!("no object at {node} in {}", file_title(bundle)));
    };
    let name = object.name.clone().unwrap_or_else(|| "object".to_owned());
    let mut edit = ContentEdit::new(String::new());
    let answering = rows::answering_first(project, bundle, OBJECT_RUNNER, &HashSet::new())?;
    let (path, reader, script) =
        rows::new_script(&mut edit, project, bundle, &name, OBJECT_RUNNER, answering)?;
    edit.label = format!("New {} run by {name}", file_title(&path));
    read.write_in(&mut edit, &reader, bundle, |nodes, _| {
        if let Some(AreaModule::Object(object)) =
            nodes.module_mut(node).map(|module| &mut module.module)
        {
            object.scripts.push(ScriptModule {
                script,
                values: BTreeMap::new(),
            });
        }
    })?;
    editor.try_apply(edit)
}

/// The holes of a blueprint's module as its form shows them: each filled by its variable, and
/// every other field a variable of its type could fill.
fn form_holes(
    reader: &FolderReader,
    variables: &BTreeMap<String, Variable>,
    module: &AreaModule,
    holes: &scene::Holes,
    path: &str,
) -> FormHoles {
    let mut fields: std::collections::HashMap<String, FieldHole> = Default::default();
    if let Ok(json) = reader.to_json(module) {
        for field in schema::holeable_fields(schema::of_type::<AreaModule>(), &json) {
            fields.insert(
                format!("{path}{}", field.pointer),
                FieldHole::Open(field.kind),
            );
        }
    }
    for (pointer, name) in &holes.0 {
        fields.insert(format!("{path}{pointer}"), FieldHole::Filled(name.clone()));
    }
    FormHoles {
        fields,
        variables: variables
            .iter()
            .map(|(name, variable)| (name.clone(), variable.ty))
            .collect(),
        requests: Vec::new(),
    }
}

/// Makes a field of the module at `node` of what is inspected a hole, fills it from another
/// variable, or fixes it to a value again, as `request` asks.
fn apply_hole(
    reader: &FolderReader,
    inspected: &mut Inspected,
    node: &str,
    path: &str,
    request: HoleRequest,
) -> bool {
    let relative = |field: &str| field.strip_prefix(path).unwrap_or(field).to_owned();
    let Inspected {
        scene,
        modules,
        variables,
    } = inspected;
    let Some((_, module)) = modules.iter_mut().find(|(pointer, _)| pointer == node) else {
        return false;
    };
    match request {
        HoleRequest::Make { field, kind } => {
            let pointer = relative(&field);
            let Ok(json) = reader.to_json(&module.module) else {
                return false;
            };
            let table = schema::holeable_fields(schema::of_type::<AreaModule>(), &json)
                .into_iter()
                .find(|holeable| holeable.pointer == pointer)
                .and_then(|holeable| holeable.table);
            let default = json
                .pointer(&pointer)
                .and_then(|value| reader.from_json::<VarValue>(value).ok())
                .map(|value| match (kind, value) {
                    (VariableType::Number, VarValue::Integer(whole)) => {
                        VarValue::Number(whole as f64)
                    }
                    (_, value) => value,
                });
            let name = rows::hole_name(&pointer, &variables.keys().cloned().collect());
            module.holes.0.insert(pointer, name.clone());
            variables.insert(
                name,
                Variable {
                    ty: kind,
                    table,
                    default,
                },
            );
            true
        }
        HoleRequest::Use { field, name } => {
            module.holes.0.insert(relative(&field), name);
            true
        }
        HoleRequest::Fix { field, name } => {
            let pointer = relative(&field);
            module.holes.0.remove(&pointer);
            if let Some(default) = variables
                .get(&name)
                .and_then(|variable| variable.default.as_ref())
                .and_then(|default| reader.to_json(default).ok())
                && let Ok(mut json) = reader.to_json(&module.module)
                && let Some(at) = json.pointer_mut(&pointer)
            {
                *at = default;
                if let Ok(fixed) = reader.from_json(&json) {
                    module.module = fixed;
                }
            }
            if !names_hole(scene, modules, &name) {
                variables.remove(&name);
            }
            true
        }
    }
}

/// The selected modules of a scene as the inspector edits them, apart from the scene they lie in,
/// with the variables their holes may name: what a frame copies is what it shows.
struct Inspected<'a> {
    /// The scene as the bundle holds it.
    scene: &'a [SceneNode],
    modules: Vec<(String, ModuleNode)>,
    variables: BTreeMap<String, Variable>,
}

impl<'a> Inspected<'a> {
    fn of(read: &'a SceneBundle, pointers: &[String]) -> Inspected<'a> {
        Inspected {
            scene: read.nodes(),
            modules: pointers
                .iter()
                .filter_map(|pointer| {
                    Some((
                        pointer.clone(),
                        nodes::module_node(read.nodes(), pointer)?.clone(),
                    ))
                })
                .collect(),
            variables: read.variables().clone(),
        }
    }

    fn module(&self, pointer: &str) -> Option<&ModuleNode> {
        self.modules
            .iter()
            .find(|(at, _)| at == pointer)
            .map(|(_, module)| module)
    }

    fn module_mut(&mut self, pointer: &str) -> Option<&mut ModuleNode> {
        self.modules
            .iter_mut()
            .find(|(at, _)| at == pointer)
            .map(|(_, module)| module)
    }

    /// Writes `read`, the bundle at `bundle`, with the modules and variables as inspected, as
    /// part of `edit`.
    fn write(
        self,
        read: &SceneBundle,
        edit: &mut ContentEdit,
        project: &crate::project::Project,
        bundle: &str,
    ) -> Result<(), String> {
        read.write(edit, project, bundle, |nodes, variables| {
            for (pointer, module) in self.modules {
                if let Some(at) = nodes.module_mut(&pointer) {
                    *at = module;
                }
            }
            *variables = self.variables;
        })
    }
}

/// Whether a hole of the scene takes its value from the variable `name`, the modules at `edited`
/// as edited and the rest as `scene` holds them.
fn names_hole(scene: &[SceneNode], edited: &[(String, ModuleNode)], name: &str) -> bool {
    let names =
        |module: &ModuleNode| blueprint::variables_of(&module.holes).any(|held| held == name);
    if edited.iter().any(|(_, module)| names(module)) {
        return true;
    }
    let mut found = false;
    nodes::walk(scene, &mut |pointer, node| {
        if let SceneNode::Module(module) = node
            && !edited.iter().any(|(at, _)| at == pointer)
        {
            found |= names(module);
        }
    });
    found
}

#[derive(Default)]
pub(super) struct Followups {
    pub actions: Vec<super::AreaAction>,
}

fn object_extras(
    ui: &mut Ui,
    object: &ObjectDef,
    paths: &impl IdPaths,
    out: &mut Followups,
    node: &str,
) {
    let destinations = super::warps::warp_destinations(object, paths);
    if destinations.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for (area, at) in &destinations {
            let where_ = format!("{area} · {}, {}", forms::metres(at.x), forms::metres(at.y));
            if controls::button(ui, "→ Go to destination")
                .on_hover_text(where_)
                .clicked()
            {
                out.actions.push(super::AreaAction::GoTo(area.clone(), *at));
            }
        }
        let hint = "An object with script/warp leading back here, on the nearest walkable cell outside the destination";
        if controls::button(ui, "← Return door").on_hover_text(hint).clicked() {
            out.actions.push(super::AreaAction::ReturnDoor(node.to_owned()));
        }
    });
}

/// The labels of the folders above the node at `pointer`, outermost first.
fn folders_above(scene: &[SceneNode], pointer: &str, paths: &impl IdPaths) -> Vec<String> {
    let mut labels: Vec<String> = std::iter::successors(nodes::place_of(pointer), |(folder, _)| {
        nodes::place_of(folder)
    })
    .map(|(folder, _)| folder)
    .take_while(|folder| !folder.is_empty())
    .filter_map(|folder| {
        nodes::node(scene, folder).map(|node| super::shapes::node_label(node, paths))
    })
    .collect();
    labels.reverse();
    labels
}

/// Which folders the modules at `pointers` sit in, said in a line.
fn spans(scene: &[SceneNode], pointers: &[String], paths: &impl IdPaths) -> String {
    let mut folders: Vec<String> = Vec::new();
    for pointer in pointers {
        let folder = nodes::place_of(pointer).map_or("", |(folder, _)| folder);
        let label = match folder {
            "" => "the top level".to_owned(),
            folder => nodes::node(scene, folder)
                .map(|node| super::shapes::node_label(node, paths))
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
        [a, b, rest @ ..] => format!("{a}, {b} and {} more folders", rest.len()),
    };
    format!("In {shown}")
}
