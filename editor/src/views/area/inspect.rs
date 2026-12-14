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
use engine::core::content::{ContentFile, FolderReader, table_of};
use engine::core::ground::GroundSize;
use engine::core::math::Rng;
use engine::core::script::VariableType;
use engine::core::units::{MeterSize, Meters};
use engine::core::work::Work;
use engine::systems::area::AreaModuleKind;
use strum::VariantArray;

use super::brush::{Brush, LARGEST_RADIUS, PaintMask, SMALLEST_RADIUS};
use super::draw::Drawn;
use super::kinds::{Armed, Kind};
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
use engine::systems::spawner::Spawner;

use super::clipboard::clipboard_panel;
use super::nodes::SceneBundle;
use super::pins::place_pick_panel;
use super::placement::{self, placement_extras};
use super::spawner::{from_npc, from_population, populations_card};
use super::{AreaViewState, nodes, scene_tree};
use crate::app::Editor;
use crate::forms::{self, FieldHole, FormAction, FormChange, FormCx, FormHoles, HoleRequest};
use crate::keymap::EditorKey;
use crate::project::{ContentEdit, IdPaths, RowSelection};
use crate::row_form;
use crate::tabs::file_title;
use crate::widgets;
use crate::{rows, schema};
use engine::systems::area::Resident;
use engine::systems::area::prop::{PropPlacement, Strewn};
use engine::systems::build::{
    Building, BuildingStyleDef, Climb, Floor, FloorDef, FloorId, Roof, WallDef, WallRun,
};
use engine::systems::region::RegionDef;
use engine::systems::way::Way;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;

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

/// With nothing selected: the card of the kind armed, else the area's own fields.
fn tool(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &super::AreaSnapshot) {
    match editor.views.area.view(view_key).drawing.armed().cloned() {
        Some(armed) => armed_card(editor, ui, view_key, snapshot, &armed),
        None => super::area_fields::show(editor, ui, view_key),
    }
}

/// The armed kind: the few things to change for the next gesture, what comes with the kind
/// without asking, and its file a click away.
fn armed_card(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &super::AreaSnapshot,
    armed: &Armed,
) {
    let kind = Kind::of(armed, &snapshot.reader);
    let mut open = None;
    let view = editor.views.area.view_mut(view_key);
    tool_card(ui, &armed.name(), |ui| {
        let Some(kind) = kind else {
            form::hint(ui, "This kind no longer loads; Output says why.");
            return;
        };
        if let Some(amount) = kind.amount() {
            form::kv(ui, amount.word, |ui| {
                let mut value = amount.at(view.drawing.notches) as f32;
                if controls::slider(ui, &mut value, amount.least as f32..=amount.most as f32)
                    .changed()
                {
                    view.drawing.notches =
                        ((f64::from(value) - amount.from) / amount.step).round() as i32;
                }
                ui.label(theme::muted("the wheel").size(12.5));
            });
        }
        if kind.turns() {
            form::kv(ui, "turned", |ui| {
                ui.label(face::mono(format!("{}°", view.drawing.turn.0.round())));
                controls::key_hint_text(ui, &EditorKey::TurnClockwise.cap(), "turns");
            });
        }
        if kind.strokes() {
            brush_fields(ui, &mut view.brush);
        }
        if matches!(kind, Kind::Terrain(_)) {
            form::kv(ui, "lay it on", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for mask in PaintMask::VARIANTS {
                        if chip::mode(ui, mask.as_ref(), view.paint_mask == *mask).clicked() {
                            view.paint_mask = *mask;
                        }
                    }
                });
            });
        }
        if matches!(kind, Kind::Terrain(_) | Kind::Liquid(_) | Kind::Brush(_)) {
            form::kv(ui, "liquid", |ui| {
                let mut shown = !view.bare_bed;
                if controls::tick(ui, &mut shown)
                    .on_hover_text("off, the picture leaves the liquid out and shows the bare bed")
                    .changed()
                {
                    view.bare_bed = !shown;
                }
            });
        }
        if !kind.strokes() {
            form::kv(ui, "snap", |ui| {
                ui.label(theme::muted("half metres").size(12.5));
                controls::key_hint_text(ui, &EditorKey::Unsnapped.cap(), "off the snap");
            });
        }
        let brings = kind.brings(&snapshot.content, &snapshot.reader);
        if !brings.is_empty() {
            ui.add_space(4.0);
            ui.label(form::section_heading("Comes with it"));
            for line in brings {
                form::hint(ui, &line);
            }
        }
        if let Armed::File(path) = armed {
            ui.add_space(6.0);
            if controls::button(ui, "Open the kind").clicked() {
                open = Some(path.clone());
            }
        }
    });
    if let Some(path) = open {
        editor.open_path(&path);
    }
    if let Some(Kind::Land(_)) = kind {
        land_status(editor, ui, &snapshot.bundle);
    }
}

/// The card telling of the land being generated over `bundle`, or of the last time it was, where
/// there is anything to tell.
pub(super) fn land_status(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let generating = (editor.views.area.generating.as_ref())
        .is_some_and(|generating| generating.from.bundle == bundle);
    let news = (editor.views.area.land_news.as_ref()).is_some_and(|news| news.bundle() == bundle);
    if generating || news {
        ui.add_space(6.0);
        tool_card(ui, "The land", |ui| super::land::status(ui, editor, bundle));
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
    form::kv(ui, "falloff", |ui| {
        controls::slider(ui, &mut brush.falloff, 0.0..=1.0)
            .on_hover_text("how far in from the rim the brush fades, or a terrain's edge frays");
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
    let scene = inspected.scene;
    let room = view.as_deref().and_then(|view| {
        let (storey, room) = view.room?;
        (view.inside.as_deref() == Some(node) && storey == view.storey)
            .then_some((storey.index(), room))
    });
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
        if let AreaModule::Region(region) = &mut module.module {
            // A region has a key exactly when it has a name, and its form asks for the name
            // alone.
            region.key = match (&region.name, region.key.take()) {
                (Some(_), key) => key.or_else(|| super::lay::region_key(&region.border)),
                (None, _) => None,
            };
            if region.key.is_some() && region.within.is_none() {
                let modules = nodes::modules(scene);
                region.within = super::lay::region_around(
                    modules.iter().map(|module| module.module()),
                    &region.border,
                );
            }
        }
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
        AreaModule::Building(building) => {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(theme::muted(format!(
                    "{} storey{}",
                    building.storeys.len(),
                    ui::words::plural(building.storeys.len())
                )));
                let storeys = if controls::button(ui, "Add a storey")
                    .on_hover_text("with the outline of the one below")
                    .clicked()
                {
                    Some(building.add_storey())
                } else if building.storeys.len() > 1
                    && controls::button(ui, "Remove the top storey")
                        .on_hover_text("with all that stands on it")
                        .clicked()
                {
                    Some(building.remove_storey(building.storeys.len() - 1))
                } else {
                    None
                };
                match storeys {
                    Some(Ok(())) => changed = true,
                    Some(Err(why)) => {
                        cx.state.errors.insert(path.clone(), why);
                    }
                    None => {}
                }
            });
            controls::key_hint_text(ui, &EditorKey::Confirm.cap(), "goes inside, to its rooms");
            if let Some((storey, room)) = room {
                changed |= room_fields(ui, cx, &reader, building, storey, room);
            }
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

/// The fields of a room of a building: the floor it has in place of its style's, how high its
/// storey stands, and which of its sides stand open.
fn room_fields(
    ui: &mut Ui,
    cx: &FormCx,
    reader: &FolderReader,
    building: &mut Building,
    storey: usize,
    room: usize,
) -> bool {
    let Some(held) = building
        .storeys
        .get(storey)
        .and_then(|held| held.rooms.get(room))
    else {
        return false;
    };
    let height = reader
        .path_of(building.style)
        .and_then(|style| cx.project.read::<BuildingStyleDef>(style).ok())
        .and_then(|style| {
            let walls = &style.walls;
            let wall = *walls.get(storey.min(walls.len().saturating_sub(1)))?;
            reader.path_of(wall).map(str::to_owned)
        })
        .and_then(|wall| cx.project.read::<WallDef>(&wall).ok())
        .map(|wall| wall.height);
    let corners: Vec<_> = held
        .outline
        .iter()
        .map(|corner| building.place(corner.meters()))
        .collect();
    let sides = side_names(&corners);
    let mut floor = held.floor;
    let mut open = held.open.clone();
    sheet::section(ui, "Room");
    form::kv(ui, "Floor", |ui| {
        let named = |floor: Option<FloorId>| {
            floor
                .and_then(|floor| reader.path_of(floor))
                .map_or("the style's", file_title)
                .to_owned()
        };
        controls::combo(("room-floor", storey, room))
            .selected_text(named(floor))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut floor, None, named(None));
                for path in reader.paths_of::<FloorDef>() {
                    let id = reader.id_of::<FloorDef>(path);
                    ui.selectable_value(&mut floor, id, file_title(path));
                }
            });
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
                let mut on = open.contains(&side);
                if controls::check(ui, &mut on, name).changed() {
                    open.retain(|open| *open != side);
                    if on {
                        open.push(side);
                        open.sort_unstable();
                    }
                }
            }
        });
    });
    let changed = floor != held.floor || open != held.open;
    if changed {
        let held = &mut building.storeys[storey].rooms[room];
        held.floor = floor;
        held.open = open;
    }
    changed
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
        AreaModule::Prop(prop) => first_fields(
            ui,
            cx,
            prop,
            path,
            &[
                field!(PropPlacement, prop),
                field!(PropPlacement, yaw),
                field!(PropPlacement, scale),
                field!(PropPlacement, rise),
            ],
        ),
        AreaModule::Strewn(strewn) => first_fields(
            ui,
            cx,
            strewn,
            path,
            &[
                field!(Strewn, strew),
                field!(Strewn, thick),
                field!(Strewn, seed),
            ],
        ),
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
        AreaModule::Resident(resident) => first_fields(
            ui,
            cx,
            resident,
            path,
            &[
                field!(Resident, npc),
                field!(Resident, facing),
                field!(Resident, pose),
                field!(Resident, storey),
            ],
        ),
        AreaModule::Script(script) => forms::of_type(ui, cx, script, path),
        AreaModule::CharacterPlace(place) => forms::of_type(ui, cx, place, path),
        AreaModule::Overlook(overlook) => forms::of_type(ui, cx, overlook, path),
        AreaModule::Region(region) => first_fields(
            ui,
            cx,
            region,
            path,
            &[
                field!(RegionDef, name),
                field!(RegionDef, safe),
                field!(RegionDef, soundscape),
                field!(RegionDef, reach),
            ],
        ),
        AreaModule::Building(building) => first_fields(
            ui,
            cx,
            building,
            path,
            &[
                field!(Building, style),
                field!(Building, roof),
                field!(Building, yaw),
                field!(Building, base),
            ],
        ),
        AreaModule::Liquid(laid) => forms::of_type(ui, cx, laid, path),
        AreaModule::Floor(floor) => first_fields(
            ui,
            cx,
            floor,
            path,
            &[
                field!(Floor, floor),
                field!(Floor, height),
                field!(Floor, storey),
            ],
        ),
        AreaModule::Roof(roof) => first_fields(
            ui,
            cx,
            roof,
            path,
            &[
                field!(Roof, roof),
                field!(Roof, height),
                field!(Roof, turns),
            ],
        ),
        AreaModule::Wall(run) => first_fields(ui, cx, run, path, &[field!(WallRun, wall)]),
        AreaModule::Way(way) => {
            first_fields(ui, cx, way, path, &[field!(Way, way), field!(Way, width)])
        }
        AreaModule::Climb(climb) => first_fields(
            ui,
            cx,
            climb,
            path,
            &[field!(Climb, climb), field!(Climb, from), field!(Climb, to)],
        ),
    }
    .is_some()
}

/// The form of a module with the few fields at `first` shown, and everything else it holds
/// under More.
fn first_fields<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
    first: &[&str],
) -> FormChange {
    let mut changed = forms::of_type_only(ui, cx, typed, path, first);
    ui.collapsing("More", |ui| {
        changed |= forms::of_type_without(ui, cx, typed, path, first);
    });
    changed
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
