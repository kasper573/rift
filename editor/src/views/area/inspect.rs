use std::collections::{BTreeMap, HashSet};

use engine::core::content::{AssetKind, ContentFile, FolderReader, table_of};
use engine::core::jobs::Handoff;
use engine::core::math::Rng;
use engine::core::render::world::haze::MAX_HAZE_BOXES;
use engine::core::script::ScriptModule;
use engine::core::units::Meters;
use engine::core::work::Work;
use engine::field;
use engine::systems::area::automatic::AutomaticPiece;
use engine::systems::area::group::GroupDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{
    Area, AreaDef, AreaModule, AreaModuleKind, AreaPlace, Flattened, LaidModule, Life,
    OBJECT_RUNNER, Thing,
};
use engine::systems::build::{Building, BuildingDef, FloorDef, FloorId, WallDef};
use engine::systems::way::{Way, WayDef};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use strum::VariantArray;
use ui::egui::Ui;
use ui::glyph::Mark;
use ui::{chip, controls, face, form, menu, panel, sheet, theme};

use super::brush::{Brush, LARGEST_RADIUS, PaintMask, SMALLEST_RADIUS};
use super::clipboard::clipboard_panel;
use super::draw::Drawn;
use super::kinds::{Armed, Kind};
use super::life::from_npc;
use super::nodes::SceneBundle;
use super::over::typed_over;
use super::pins::place_pick_panel;
use super::{AreaViewState, copy_card, nodes, scene_tree};
use crate::app::Editor;
use crate::forms::{self, Beneath, FormAction, FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::project::{ContentEdit, IdPaths, RowSelection, file_pointer, scene_file};
use crate::row_form;
use crate::tabs::file_title;
use crate::widgets::{self, Badge};
use crate::{rows, schema};

/// The view's inspector: a paste or a pick under way, the selected nodes, the parts of a saved group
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
    let in_place = snapshot.in_place.last().map(|place| place.group.clone());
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
        [folder] if node(folder).is_some_and(nodes::is_group) => {
            group_card(editor, ui, &snapshot, folder);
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
            form::hint(ui, "This kind no longer loads; Problems says why.");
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

fn group_card(editor: &mut Editor, ui: &mut Ui, snapshot: &super::AreaSnapshot, pointer: &str) {
    let Some(node) = nodes::node(snapshot.nodes(), pointer).cloned() else {
        return;
    };
    let label = node.name().unwrap_or("group").to_owned();
    let mut counts: BTreeMap<AreaModuleKind, usize> = BTreeMap::new();
    nodes::walk(node.children(), &mut |_, child| {
        if let SceneNode::Module(module) = child {
            *counts.entry(module.kind()).or_default() += 1;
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
        panel::subtitled(ui, &label, state);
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
                action = Some(GroupAction::Toggle(scene_tree::RowToggle::Hide));
            }
        });
        form::kv(ui, "locked", |ui| {
            if controls::tick(ui, &mut flags.locked.on()).clicked() {
                action = Some(GroupAction::Toggle(scene_tree::RowToggle::Lock));
            }
        });
    });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if controls::marked(ui, Mark::Copy, "Save for reuse…").clicked() {
            action = Some(GroupAction::SaveForReuse);
        }
        if controls::button(ui, "Ungroup").clicked() {
            action = Some(GroupAction::Ungroup);
        }
        if controls::button(ui, "Select what's inside").clicked() {
            action = Some(GroupAction::SelectInside);
        }
    });
    let bundle = snapshot.bundle.clone();
    match action {
        Some(GroupAction::Toggle(toggle)) => {
            scene_tree::toggle(editor, &bundle, &[pointer.to_owned()], toggle);
        }
        Some(GroupAction::SaveForReuse) => {
            if let Some(snapshot) = super::AreaSnapshot::for_bundle(editor, &bundle) {
                super::run_action(editor, &snapshot, super::AreaAction::SaveForReuse);
            }
        }
        Some(GroupAction::Ungroup) => scene_tree::ungroup(editor, &bundle, &[pointer.to_owned()]),
        Some(GroupAction::SelectInside) => {
            let mut inside = Vec::new();
            nodes::walk(node.children(), &mut |at, child| {
                if matches!(child, SceneNode::Module(_)) {
                    inside.push(format!("{pointer}/children{at}"));
                }
            });
            nodes::select(editor, &bundle, inside);
        }
        None => {}
    }
}

enum GroupAction {
    Toggle(scene_tree::RowToggle),
    SaveForReuse,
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
                .map(|module| super::shapes::label(module, reader.as_ref()))
                .unwrap_or_default();
            changed = module_inspector(
                ui,
                &mut cx,
                view,
                ModuleSpot {
                    bundle: &bundle,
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
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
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
            controls::key_hint_text(
                ui,
                &EditorKey::SaveForReuse.cap(),
                "saves the selection for reuse",
            );
        }
    }
    if changed && let Some(project) = editor.project.as_ref() {
        let mut edit = ContentEdit::new(format!("Edit {label}"));
        let named = std::mem::take(&mut out.named);
        let wrote = inspected
            .write(&read, &mut edit, project, &bundle)
            .and_then(|()| copy_card::name_parts(&mut edit, project, named));
        match wrote {
            Ok(()) => {
                editor.apply(edit);
            }
            Err(error) => editor.warn(error),
        }
    }
    for action in actions {
        let named = match (selected.as_slice(), action) {
            ([node], FormAction::NewRow { table, path, name }) => {
                let made = Made::Thing {
                    table: &table,
                    name: &name,
                };
                name_new(
                    editor,
                    ModuleSpot {
                        bundle: &bundle,
                        node,
                    },
                    &path,
                    made,
                )
            }
            ([node], FormAction::TakeFile { kind, path }) => {
                let Some(source) = row_form::file_from_outside(kind) else {
                    continue;
                };
                let made = Made::File { kind, source };
                name_new(
                    editor,
                    ModuleSpot {
                        bundle: &bundle,
                        node,
                    },
                    &path,
                    made,
                )
            }
            (_, action) => {
                row_form::act(editor, action, &table, &bundle);
                Ok(())
            }
        };
        if let Err(error) = named {
            editor.warn(error);
        }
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

/// Where a module an inspector shows is: the bundle and its node.
#[derive(Clone, Copy)]
struct ModuleSpot<'a> {
    bundle: &'a str,
    node: &'a str,
}

/// What is made or brought in from where a module of a scene names it.
enum Made<'a> {
    Thing {
        table: &'a str,
        name: &'a str,
    },
    File {
        kind: AssetKind,
        source: std::path::PathBuf,
    },
}

/// Makes `made` and has the module at `spot` name it at `path` of its form, as one step.
fn name_new(editor: &mut Editor, spot: ModuleSpot, path: &str, made: Made) -> Result<(), String> {
    let ModuleSpot { bundle, node } = spot;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", file_title(bundle)))?;
    let pointer = forms::plain_pointer(path);
    let gone = || format!("{path} is gone from {}", file_title(bundle));
    let within = pointer
        .strip_prefix(&file_pointer(bundle, node))
        .ok_or_else(gone)?;
    let module = nodes::module(read.nodes(), node).ok_or_else(gone)?;
    let mut fields = project.reader().to_json(module)?;
    let (mut edit, file) = match &made {
        Made::Thing { table, name } => {
            let mut edit = ContentEdit::new(format!("New {name}"));
            let owner = rows::ScriptOwner {
                thing: bundle,
                runs_on: OBJECT_RUNNER,
                answered: HashSet::new(),
            };
            let file = rows::make_thing(&mut edit, project, table, name, Some(owner))?;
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
    let ModuleSpot { bundle, node } = spot;
    let path = file_pointer(bundle, node);
    let reader = cx.project.reader();
    let Some(module) = inspected.module(node) else {
        return false;
    };
    cx.placed = (reader.to_json(module).ok()).map(|fields| (path.clone(), fields));
    let kind = module.kind();
    let shown_kind = kind.tag().replace('_', " ");
    let crumbs: Vec<String> = std::iter::once(file_title(bundle).to_owned())
        .chain(folders_above(inspected.scene, node, reader.as_ref()))
        .chain(std::iter::once(shown_kind.clone()))
        .collect();
    ui.label(theme::muted(crumbs.join(" › ")).monospace().size(13.0));
    ui.add_space(4.0);
    let in_a_group = table_of(bundle) == Some(GroupDef::TABLE);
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
        let area = cx.project.read::<AreaDef>(bundle).ok();
        changed |= module_fields(ui, cx, module, &path);
        if let (AreaModule::Place(AreaPlace { fog: Some(_), .. }), Some(area)) = (&*module, &area) {
            let built = cx.content.as_ref().and_then(|content| {
                content
                    .by_path::<AreaDef>(bundle)
                    .and_then(|id| Some((id, engine::systems::area::loaded(content, id)?)))
                    .map(|(id, built)| (engine::systems::area::placed(content, id), built))
            });
            fog_extras(
                ui,
                &cx.project.work,
                area,
                built.map(|(id, built)| (id, &**built)),
                node,
            );
        }
        if let (AreaModule::Life(Life { at: None, .. }), Some(view)) = (&*module, view) {
            let preview = view.life_previews.entry(path.clone()).or_default();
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
    if let Some(scripts) = module.scripts_mut() {
        ui.add_space(4.0);
        changed |= object_scripts(ui, cx, scripts, node, &path);
        warp_extras(ui, scripts, reader.as_ref(), out, node);
    }
    match module {
        AreaModule::Group(copy) => {
            changed |= copy_card::show(ui, cx, copy, out, node, &path);
        }
        AreaModule::Life(life) => {
            let standing = super::shapes::standing(life);
            if let Some(npc) = standing.and_then(|(npc, _)| reader.path_of(npc)) {
                from_npc(ui, cx, npc);
            }
        }
        AreaModule::Thing(thing) => {
            if let Some(stands) = stands_in_words(thing) {
                form::hint(ui, &stands);
            }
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
        AreaModule::Place(AreaPlace {
            scatter: Some(scatter),
            ..
        }) => {
            ui.add_space(4.0);
            if controls::button(ui, "Roll again")
                .on_hover_text("lays the copies out anew")
                .clicked()
            {
                scatter.seed = Rng::random_seed();
                changed = true;
            }
        }
        AreaModule::Script(_) if in_a_group => {
            form::hint(ui, "In a saved group, this script runs once for each copy.");
        }
        _ => {}
    }
    if let Some(module) = inspected.module_mut(node) {
        changed |= put_back(ui, module);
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
    storey: usize,
    room: usize,
) -> bool {
    let rooms = building.rooms_laid(storey);
    let Some(held) = rooms.get(room) else {
        return false;
    };
    let height = reader
        .path_of(building.building)
        .and_then(|kind| cx.project.read::<BuildingDef>(kind).ok())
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
        let named = |floor: Option<FloorId>| {
            floor
                .and_then(|floor| reader.path_of(floor))
                .map_or("the building's", file_title)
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
                let mut on = held.open.contains(&side);
                if controls::check(ui, &mut on, name).changed() {
                    turned = Some((side, on));
                }
            }
        });
    });
    let mut done = Ok(());
    if floor != held.floor {
        done = building.lay_floor(storey, room, floor);
    }
    if let Some((side, open)) = turned {
        done = done.and_then(|()| building.open_side(storey, room, side, open));
    }
    let changed = floor != held.floor || turned.is_some();
    if let Err(why) = done {
        cx.state.errors.insert(format!("{storey}/{room}"), why);
        return false;
    }
    changed
}

/// Where a thing stands off the ground, in words: none for one that stands on it.
fn stands_in_words(thing: &Thing) -> Option<String> {
    let floor = match thing.storey.0 {
        0 => None,
        1 => Some("upstairs".to_owned()),
        storey => Some(format!("{storey} floors up")),
    };
    let lift = thing.lift.0;
    let off = (lift.abs() >= 0.005).then(|| {
        let way = if lift > 0.0 { "over" } else { "under" };
        format!("{} m {way} the floor", forms::metres(lift.abs()))
    });
    let said: Vec<String> = floor.into_iter().chain(off).collect();
    (!said.is_empty()).then(|| said.join(", "))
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

/// What the fields of the fog of the place at `node` leave unsaid: how high its top stands over the
/// ground it lies on in the area as it is built, what lights it, and how many banks the picture
/// draws of those the area lays.
fn fog_extras(
    ui: &mut Ui,
    work: &Work,
    area: &AreaDef,
    built: Option<(&[Flattened], &Area)>,
    node: &str,
) {
    let laid = built.and_then(|(placed, built)| {
        let bank = placed.iter().find_map(|placed| match &placed.module {
            LaidModule::Fog(bank) if placed.origin == node => Some(bank),
            _ => None,
        })?;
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
                forms::metres(floor.0 + laid.map_or(0.0, |(laid, _)| laid.bank.depth.0)),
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
    if area.light.over().is_air() {
        form::hint(
            ui,
            "Under the air the sky lights the fog; a glow of its own shows only under a dark sky.",
        );
    }
    let mut banks = 0;
    nodes::walk(&area.scene, &mut |_, node| {
        if let SceneNode::Module(module) = node
            && let AreaModule::Place(place) = module.as_ref()
            && place.fog.is_some()
        {
            banks += place.outlines.len();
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
/// edit and those only the stage does.
fn module_fields(ui: &mut Ui, cx: &mut FormCx, module: &mut AreaModule, path: &str) -> bool {
    let beneath = beneath(cx, module);
    let hidden = stage_fields(module);
    match module {
        AreaModule::Thing(thing) => typed_over(ui, cx, thing, &beneath, path, hidden),
        AreaModule::Group(copy) => typed_over(ui, cx, copy, &beneath, path, hidden),
        AreaModule::Building(building) => typed_over(ui, cx, building, &beneath, path, hidden),
        AreaModule::Floor(floor) => typed_over(ui, cx, floor, &beneath, path, hidden),
        AreaModule::Wall(run) => typed_over(ui, cx, run, &beneath, path, hidden),
        AreaModule::Way(way) => {
            let hidden = if is_steps(cx, way) {
                hidden
            } else {
                &["points", "left_out", "storeys"]
            };
            typed_over(ui, cx, way, &beneath, path, hidden)
        }
        AreaModule::Life(life) => first_fields(
            ui,
            cx,
            life,
            path,
            &[
                field!(Life, name),
                field!(Life, who),
                field!(Life, count),
                field!(Life, facing),
                field!(Life, pose),
                field!(Life, waves),
            ],
            hidden,
        )
        .is_some(),
        AreaModule::Place(place) => first_fields(
            ui,
            cx,
            place,
            path,
            &[
                field!(AreaPlace, name),
                field!(AreaPlace, shows_name),
                field!(AreaPlace, safe),
                field!(AreaPlace, sounds),
                field!(AreaPlace, fog),
                field!(AreaPlace, scatter),
            ],
            hidden,
        )
        .is_some(),
        AreaModule::Script(script) => forms::of_type(ui, cx, script, path).is_some(),
    }
}

/// The fields of `module` the stage sets, or another part of its card.
pub(super) fn stage_fields(module: &AreaModule) -> &'static [&'static str] {
    match module {
        AreaModule::Thing(_) => &["at", "scripts"],
        AreaModule::Group(_) => &["at", "based_on", "own"],
        AreaModule::Building(_) => &["at", "storeys", "left_out"],
        AreaModule::Floor(_) => &["outline", "left_out"],
        AreaModule::Wall(_) | AreaModule::Way(_) => &["points", "left_out"],
        AreaModule::Place(_) => &["scripts"],
        AreaModule::Life(_) | AreaModule::Script(_) => &[],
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
        whose: file_title(path).to_owned(),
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

/// The form of a module with the few fields at `first` shown, and everything else it holds
/// under More, but those `elsewhere`.
fn first_fields<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
    first: &[&str],
    elsewhere: &[&str],
) -> FormChange {
    let mut changed = forms::of_type_only(ui, cx, typed, path, first);
    ui.collapsing("More", |ui| {
        changed |= forms::of_type_without(ui, cx, typed, path, &[first, elsewhere].concat());
    });
    changed
}

/// The scripts of the thing or the place at the scene node `node`, at `path` of its file, each as a
/// card.
fn object_scripts(
    ui: &mut Ui,
    cx: &mut FormCx,
    scripts: &mut Vec<ScriptModule>,
    node: &str,
    path: &str,
) -> bool {
    let path = format!("{path}{}", field!(Thing, scripts));
    let held = cx.runner.replace(OBJECT_RUNNER);
    let changed = crate::row_form::scripts::script_cards(
        ui,
        cx,
        AreaDef::TABLE,
        OBJECT_RUNNER,
        scripts,
        &path,
        FormAction::NewObjectScript {
            node: node.to_owned(),
        },
    );
    cx.runner = held;
    changed.is_some()
}

/// Makes a script run by the thing or the place at the scene node `node` of `bundle`, beside it and
/// named after it, and names it among its scripts, as one step.
pub(crate) fn new_object_script(
    editor: &mut Editor,
    bundle: &str,
    node: &str,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", file_title(bundle)))?;
    let module = nodes::module(read.nodes(), node)
        .filter(|module| module.scripts().is_some())
        .ok_or_else(|| format!("nothing at {node} in {} runs a script", file_title(bundle)))?;
    let name = (module.name().map(str::to_owned))
        .unwrap_or_else(|| super::shapes::label(module, project.reader().as_ref()));
    let file = Some(rows::name_from(&name))
        .filter(|file| !file.is_empty())
        .unwrap_or_else(|| OBJECT_RUNNER.name().to_owned());
    let mut edit = ContentEdit::new(String::new());
    let answering = rows::answering_first(project, bundle, OBJECT_RUNNER, &HashSet::new())?;
    let (path, reader, script) =
        rows::new_script(&mut edit, project, bundle, &file, OBJECT_RUNNER, answering)?;
    edit.label = format!("New {} run by {name}", file_title(&path));
    let read = read.read_among(&project.reader(), &reader)?;
    read.write_in(&mut edit, &reader, bundle, |nodes| {
        if let Some(scripts) = nodes.module_mut(node).and_then(AreaModule::scripts_mut) {
            scripts.push(ScriptModule {
                script,
                values: BTreeMap::new(),
            });
        }
    })?;
    editor.try_apply(edit)
}

/// The selected modules of a scene as the inspector edits them, apart from the scene they lie in:
/// what a frame copies is what it shows.
struct Inspected<'a> {
    /// The scene as the bundle holds it.
    scene: &'a [SceneNode],
    modules: Vec<(String, AreaModule)>,
}

impl<'a> Inspected<'a> {
    fn of(read: &'a SceneBundle, pointers: &[String]) -> Inspected<'a> {
        let module = |pointer: &String| {
            let module = nodes::module(read.nodes(), pointer)?;
            Some((pointer.clone(), module.clone()))
        };
        Inspected {
            scene: read.nodes(),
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
    /// The parts of saved groups that a copy changed for the first time, which had no name.
    pub named: Vec<copy_card::NamedPart>,
}

fn warp_extras(
    ui: &mut Ui,
    scripts: &[ScriptModule],
    paths: &impl IdPaths,
    out: &mut Followups,
    node: &str,
) {
    let destinations = super::warps::warp_destinations(scripts, paths);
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
        let hint = "A spot whose scripts lead back here, on the nearest walkable cell outside the destination";
        if controls::button(ui, "← Return door").on_hover_text(hint).clicked() {
            out.actions.push(super::AreaAction::ReturnDoor(node.to_owned()));
        }
    });
}

/// The names of the groups above the node at `pointer`, outermost first.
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

/// Which groups the modules at `pointers` sit in, said in a line.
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
        [a, b, rest @ ..] => format!("{a}, {b} and {} more groups", rest.len()),
    };
    format!("In {shown}")
}
