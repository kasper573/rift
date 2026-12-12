use std::collections::BTreeMap;
use std::sync::Arc;
use ui::egui;
use ui::paint;
use ui::theme;

use crate::widgets::Badge;
use engine::core::audio::mix::AudioCategory;
use engine::core::audio::soundscape::SoundscapeShape;
use engine::core::content::{FolderReader, Nearby};
use engine::core::math::{Offset, Pos, Rect, Rgb, Size};
use engine::core::script::ScriptModule;
use engine::core::units::{Degrees, Meters, PerSquareKm, Seconds, Storey};
use engine::systems::actor::Pose;
use engine::systems::area::blueprint::Placement;
use engine::systems::area::lighting::PointLightDef;
use engine::systems::area::object::{ObjectDef, ObjectShape};
use engine::systems::area::prop::{PropPlacement, ScaleRange, Scatter};
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::area::{
    AreaModule, AreaModuleKind, FogBank, Resident, SafeZone, SoundChannel, SoundscapeDef,
};
use engine::systems::area::{CharacterPlace, Overlook, Place};
use engine::systems::build::{Building, Climb, Floor, Lattice, WallRun};
use engine::systems::habitat::{Habitat, HabitatShare};
use engine::systems::liquid::LiquidLaid;
use engine::systems::region::{MapIndicator, RegionDef, RegionKey};
use engine::systems::spawner::Spawner;
use engine::systems::way::Way;
use ui::egui::{Pos2, RichText, Ui, Vec2};
use ui::menu;

use super::select::start_paste;
use super::{AreaAction, AreaFrame, AreaTool, AreaViewState, nodes, pick, pins, placement, shapes};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::play;
use crate::project::{ContentEdit, EditChecker};
use crate::tabs::file_title;
use crate::widgets;

#[derive(Clone, Copy)]
pub struct AreaMenuAnchor {
    pub at: Pos2,
    pub ground: Pos<Meters>,
}

pub(super) fn context_menu_at(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(ground) = frame.pointer_ground else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    view.drag.take();
    let selecting = view.tool == AreaTool::Select;
    if selecting
        && let Some(hit) = frame.hit(ground)
        && !super::selected_parts(editor, &frame.bundle).contains(&hit)
    {
        nodes::select(editor, &frame.bundle, vec![hit]);
    }
    let view = editor.views.area.view_mut(view_key);
    open_menu(
        &frame.response.ctx,
        view,
        view_key,
        frame.pointer.unwrap_or(frame.canvas.screen.center()),
        ground,
    );
}

pub(super) fn open_add_menu(
    ui: &mut Ui,
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    ground: Pos<Meters>,
) {
    if let Some(view) = editor.views.area.views.get_mut(view_key) {
        let at = frame.pointer.unwrap_or(frame.canvas.screen.center());
        open_menu(ui.ctx(), view, view_key, at, ground);
    }
}

pub(super) fn open_menu(
    ctx: &egui::Context,
    view: &mut AreaViewState,
    view_key: &str,
    at: Pos2,
    ground: Pos<Meters>,
) {
    egui::Popup::open_id(ctx, menu_id(view_key));
    view.menu = Some(AreaMenuAnchor { at, ground });
}

fn menu_id(view_key: &str) -> egui::Id {
    egui::Id::new((view_key, "context"))
}

pub(crate) fn module_menu_row(ui: &mut Ui, kind: AreaModuleKind, description: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().min(260.0), 34.0),
        egui::Sense::click(),
    );
    if response.hovered() {
        paint::row_wash(ui.painter(), rect);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(6.0, 2.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    widgets::badge(&mut child, Badge::of_module(kind));
    child.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(kind.tag()).monospace().color(theme::TEXT));
        ui.label(RichText::new(description).size(11.5).color(theme::MUTED));
    });
    response.clicked()
}

pub(super) fn show_add_menu(ui: &mut Ui, editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let id = menu_id(view_key);
    if !egui::Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some(AreaMenuAnchor { at, ground }) = editor
        .views
        .area
        .views
        .get(view_key)
        .and_then(|view| view.menu)
    else {
        return;
    };
    let mut action: Option<MenuAction> = None;
    let selected = super::selected_parts(editor, &frame.bundle);
    egui::Popup::new(
        id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(at),
        ui.layer_id(),
    )
    .open_memory(None)
    .show(|ui| {
        ui.set_min_width(220.0);
        let spot = crate::views::snap(ground, false);
        ui.label(RichText::new(format!("{}, {} m", spot.x, spot.y)).weak());
        let character =
            play::current_character(editor).unwrap_or_else(|| "a test character".to_owned());
        let in_area = frame.area_id().is_some();
        if in_area
            && ui
                .add(widgets::shortcut_button(
                    format!("Play here as {character}"),
                    EditorKey::PlayHere,
                ))
                .clicked()
        {
            action = Some(MenuAction::PlayHere);
            ui.close();
        }
        ui.add_enabled_ui(in_area, |ui| {
            ui.menu_button("Play here as…", |ui| {
                for other in play::test_characters(editor) {
                    if menu::entry(
                        ui,
                        format!("{} · level {} · {}", other.key, other.level, other.area),
                    )
                    .clicked()
                    {
                        editor.play.character = Some(other.key.clone());
                        editor.settings.last_play = Some(other.key);
                        action = Some(MenuAction::PlayHere);
                        ui.close();
                    }
                }
            })
        });
        if ui
            .add(widgets::shortcut_button(
                "Play from its own start",
                EditorKey::PlayFromStart,
            ))
            .clicked()
        {
            action = Some(MenuAction::PlayFromStart);
            ui.close();
        }
        ui.separator();
        if in_area && menu::entry(ui, "Set the game's spawn here").clicked() {
            action = Some(MenuAction::SetSpawn);
            ui.close();
        }
        if in_area
            && menu::entry(
                ui,
                format!("Listen here ({} click)", EditorKey::Listen.name()),
            )
            .clicked()
        {
            action = Some(MenuAction::Listen);
            ui.close();
        }
        ui.separator();
        let folder = nodes::insertion_folder(editor, &frame.bundle);
        let into = frame
            .scene_node(&folder)
            .and_then(nodes::label_of)
            .map(|label| format!(" INTO {}", label.to_uppercase()))
            .unwrap_or_default();
        ui.label(
            RichText::new(format!("ADD MODULE{into}"))
                .size(11.0)
                .color(ui::theme::MUTED)
                .family(theme::medium()),
        );
        for (group, kinds) in ADD_MENU {
            ui.add_space(2.0);
            ui.label(RichText::new(*group).size(11.0).color(ui::theme::FAINT));
            for &(kind, description) in *kinds {
                if module_menu_row(ui, kind, description) {
                    action = Some(MenuAction::Add(kind));
                    ui.close();
                }
            }
        }
        if !selected.is_empty() {
            ui.separator();
            ui.label(RichText::new(format!("{} selected", selected.len())).strong());
            if ui
                .add(widgets::shortcut_button("Copy", EditorKey::Copy))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Copy));
                ui.close();
            }
            if ui
                .add(widgets::shortcut_button("Duplicate", EditorKey::Duplicate))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Duplicate));
                ui.close();
            }
            if ui
                .add(widgets::shortcut_button(
                    "Make blueprint",
                    EditorKey::MakeBlueprint,
                ))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::MakeBlueprint));
                ui.close();
            }
            if selected.len() == 1 {
                let node = selected.iter().next().cloned().unwrap_or_default();
                if let Some(module) = frame.module(&node) {
                    if let AreaModule::Blueprint(_) = module {
                        if ui
                            .add(widgets::shortcut_button(
                                "Edit blueprint in place",
                                EditorKey::Confirm,
                            ))
                            .clicked()
                        {
                            action = Some(MenuAction::EditInPlace(node.clone()));
                            ui.close();
                        }
                        if menu::entry(ui, "Unpack").clicked() {
                            action = Some(MenuAction::Area(AreaAction::Unpack(node.clone())));
                            ui.close();
                        }
                        if menu::entry(ui, "Replace with…").clicked() {
                            action = Some(MenuAction::Area(AreaAction::Replace(node.clone())));
                            ui.close();
                        }
                    }
                    if matches!(module, AreaModule::Object(_))
                        && menu::entry(ui, "Return door…").clicked()
                    {
                        action = Some(MenuAction::Area(AreaAction::ReturnDoor(node.clone())));
                        ui.close();
                    }
                }
            }
            if ui
                .add(widgets::shortcut_button("Delete", EditorKey::Delete))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Delete));
                ui.close();
            }
        }
        if editor.clipboard.is_some()
            && ui
                .add(widgets::shortcut_button("Paste here", EditorKey::Paste))
                .clicked()
        {
            action = Some(MenuAction::Paste);
            ui.close();
        }
    });
    let Some(action) = action else {
        return;
    };
    match action {
        MenuAction::PlayHere => {
            if let Some(area) = frame.area_id() {
                let place = Place::ground(area, crate::views::snap(ground, false));
                play::start(editor, Some(place));
            }
        }
        MenuAction::PlayFromStart => play::start(editor, None),
        MenuAction::SetSpawn => {
            pins::set_spawn(editor, &frame.bundle, crate::views::snap(ground, false))
        }
        MenuAction::Listen => {
            editor.views.area.view_mut(view_key).listener = Some(ground);
            pick::listen(editor, frame, ground);
        }
        MenuAction::Add(kind) => add_module(editor, view_key, frame, kind, ground),
        MenuAction::Paste => start_paste(editor, view_key),
        MenuAction::EditInPlace(node) => placement::edit_in_place(editor, view_key, frame, &node),
        MenuAction::Area(action) => super::run_action(editor, frame, action),
    }
}

pub(super) enum MenuAction {
    PlayHere,
    PlayFromStart,
    SetSpawn,
    Listen,
    Add(AreaModuleKind),
    Paste,
    EditInPlace(String),
    Area(AreaAction),
}

pub(crate) const ADD_MENU: &[(&str, &[(AreaModuleKind, &str)])] = &[
    (
        "Shapes",
        &[
            (AreaModuleKind::Object, "a point or rect with scripts"),
            (AreaModuleKind::SafeZone, "a rect where no one fights"),
            (AreaModuleKind::Fog, "a bank of fog over a rect"),
            (AreaModuleKind::Soundscape, "a sound zone"),
        ],
    ),
    (
        "Spawners",
        &[
            (
                AreaModuleKind::Spawner,
                "npcs or resources kept filled in a rect",
            ),
            (
                AreaModuleKind::Habitat,
                "wildlife living on its terrains, as many as a density",
            ),
            (AreaModuleKind::Resident, "one npc at one spot"),
        ],
    ),
    (
        "Things",
        &[
            (AreaModuleKind::Prop, "one model standing here"),
            (AreaModuleKind::Scatter, "models strewn over a rect"),
            (AreaModuleKind::Light, "a point light"),
            (AreaModuleKind::Building, "a building of a style"),
            (AreaModuleKind::Floor, "a floor of a kind"),
            (AreaModuleKind::Wall, "a wall of a kind along a line"),
            (AreaModuleKind::Way, "a way of a kind along a line"),
        ],
    ),
    (
        "Copies",
        &[(AreaModuleKind::Blueprint, "a blueprint, placed")],
    ),
    (
        "Area-wide",
        &[(AreaModuleKind::Script, "names a script row")],
    ),
];

/// What a module of `kind` first covers when it is placed at `at`.
pub(crate) fn template_bounds(kind: AreaModuleKind, at: Pos<Meters>) -> Rect<Meters> {
    match kind {
        AreaModuleKind::SafeZone
        | AreaModuleKind::Fog
        | AreaModuleKind::Soundscape
        | AreaModuleKind::Spawner
        | AreaModuleKind::Habitat
        | AreaModuleKind::Scatter => spot_rect(at),
        _ => shapes::cell_rect(at),
    }
}

/// A module of `kind` as it is first added at `at`, or area-wide without one, naming the file at
/// `named`; a habitat lives on `underfoot`, the terrain painted where it is added.
pub fn module_template(
    reader: &FolderReader,
    bundle: &str,
    kind: AreaModuleKind,
    at: Option<Pos<Meters>>,
    named: Option<&str>,
    underfoot: Option<&str>,
) -> Result<AreaModule, String> {
    let placed = || format!("a {} is placed on the map", kind.tag().replace('_', " "));
    let named = named.unwrap_or_default();
    let unnamed = || format!("{named} can't be named by a {}", kind.tag());
    Ok(match kind {
        AreaModuleKind::Object => AreaModule::Object(ObjectDef {
            name: None,
            title: None,
            nameplate: false,
            shape: ObjectShape::Point(at.ok_or_else(placed)?),
            look: None,
            yaw: Degrees::default(),
            shown: None,
            scripts: Vec::new(),
        }),
        AreaModuleKind::SafeZone => AreaModule::SafeZone(SafeZone {
            rect: spot_rect(at.ok_or_else(placed)?),
        }),
        AreaModuleKind::Fog => {
            AreaModule::Fog(FogBank::light_over(spot_rect(at.ok_or_else(placed)?)))
        }
        AreaModuleKind::Soundscape => AreaModule::Soundscape(SoundscapeDef {
            shape: SoundscapeShape::Rect(spot_rect(at.ok_or_else(placed)?)),
            reach: Meters(8.0),
            channels: vec![SoundChannel {
                channel: 1,
                file: Nearby::new(reader, bundle).audio()?,
                volume: 1.0,
                pan: 0.0,
                category: AudioCategory::default(),
                when: None,
            }],
        }),
        AreaModuleKind::Spawner => {
            let mut spawner = Spawner::of(
                super::spawner::spawned(reader, named).ok_or_else(unnamed)?,
                at.map(spot_rect),
            );
            for population in &mut spawner.populations {
                population.respawn = Some(Seconds(60.0));
            }
            AreaModule::Spawner(spawner)
        }
        AreaModuleKind::Habitat => AreaModule::Habitat(Habitat {
            spawns: vec![HabitatShare {
                what: super::spawner::spawned(reader, named).ok_or_else(unnamed)?,
                weight: 1,
            }],
            terrains: underfoot
                .and_then(|path| reader.id_of(path))
                .into_iter()
                .collect(),
            per_square_km: PerSquareKm(20.0),
            respawn: Some(Seconds(300.0)),
            within: at.map(spot_rect),
        }),
        AreaModuleKind::Resident => AreaModule::Resident(Resident {
            npc: reader.id_of(named).ok_or_else(unnamed)?,
            at: at.ok_or_else(placed)?,
            storey: Storey::GROUND,
            facing: Degrees::default(),
            pose: Pose::Idle,
            shown: None,
            respawn: None,
        }),
        AreaModuleKind::Blueprint => AreaModule::Blueprint(Placement {
            blueprint: reader.id_of(named).ok_or_else(unnamed)?,
            at: at.ok_or_else(placed)?,
            yaw: Degrees::default(),
            values: BTreeMap::new(),
        }),
        AreaModuleKind::Prop => AreaModule::Prop(PropPlacement {
            prop: reader.id_of(named).ok_or_else(unnamed)?,
            at: at.ok_or_else(placed)?,
            yaw: Degrees::default(),
            scale: 1.0,
            rise: Meters::default(),
        }),
        AreaModuleKind::Scatter => AreaModule::Scatter(Scatter {
            props: vec![reader.id_of(named).ok_or_else(unnamed)?],
            region: spot_rect(at.ok_or_else(placed)?),
            per_square_meter: 0.25,
            seed: 1,
            scale: ScaleRange::default(),
            wading: None,
        }),
        AreaModuleKind::CharacterPlace => AreaModule::CharacterPlace(CharacterPlace {
            at: at.ok_or_else(placed)?,
            facing: Degrees::default(),
            pose: Pose::Idle,
            view: Degrees::default(),
        }),
        AreaModuleKind::Overlook => {
            let target = at.ok_or_else(placed)?;
            AreaModule::Overlook(Overlook {
                eye: target + Offset::new(0.0, 8.0),
                eye_height: Meters(3.0),
                target,
                target_height: Meters(1.0),
                fov: Degrees(40.0),
            })
        }
        AreaModuleKind::Light => AreaModule::Light(PointLightDef {
            at: at.ok_or_else(placed)?,
            color: Rgb::WHITE,
            intensity: 20.0,
            radius: Meters(6.0),
            height: Meters(2.0),
            flicker: 0.0,
            when: None,
        }),
        AreaModuleKind::Script => AreaModule::Script(ScriptModule {
            script: reader.id_of(named).ok_or_else(unnamed)?,
            values: BTreeMap::new(),
        }),
        AreaModuleKind::Building => AreaModule::Building(Building::boxed(
            reader.id_of(named).ok_or_else(unnamed)?,
            at.ok_or_else(placed)?,
            Lattice(16, 12),
            2,
        )),
        AreaModuleKind::Floor => {
            let rect = spot_rect(at.ok_or_else(placed)?);
            AreaModule::Floor(Floor {
                floor: reader.id_of(named).ok_or_else(unnamed)?,
                outline: vec![
                    rect.origin,
                    Pos::new(rect.max_x(), rect.min_y()),
                    Pos::new(rect.max_x(), rect.max_y()),
                    Pos::new(rect.min_x(), rect.max_y()),
                ],
                height: Meters(0.0),
                storey: Storey::GROUND,
            })
        }
        AreaModuleKind::Wall => {
            let rect = spot_rect(at.ok_or_else(placed)?);
            AreaModule::Wall(WallRun {
                wall: reader.id_of(named).ok_or_else(unnamed)?,
                points: vec![rect.origin, Pos::new(rect.max_x(), rect.min_y())],
            })
        }
        AreaModuleKind::Way => {
            let rect = spot_rect(at.ok_or_else(placed)?);
            AreaModule::Way(Way {
                way: reader.id_of(named).ok_or_else(unnamed)?,
                points: vec![rect.origin, Pos::new(rect.max_x(), rect.min_y())],
                width: None,
            })
        }
        AreaModuleKind::Climb => {
            let foot = at.ok_or_else(placed)?;
            AreaModule::Climb(Climb {
                climb: reader.id_of(named).ok_or_else(unnamed)?,
                foot,
                top: foot + Offset::new(0.0, -2.0),
                from: Storey::GROUND,
                to: Storey::GROUND,
            })
        }
        AreaModuleKind::Liquid => AreaModule::Liquid(LiquidLaid::Body {
            liquid: reader.id_of(named).ok_or_else(unnamed)?,
            at: at.ok_or_else(placed)?,
            level: Meters(0.0),
            within: Meters(64.0),
        }),
        AreaModuleKind::Region => {
            let rect = spot_rect(at.ok_or_else(placed)?);
            AreaModule::Region(RegionDef {
                key: RegionKey(format!("region-{}-{}", rect.origin.x, rect.origin.y)),
                name: "Region".to_owned(),
                within: None,
                border: vec![
                    rect.origin,
                    Pos::new(rect.max_x(), rect.min_y()),
                    Pos::new(rect.max_x(), rect.max_y()),
                    Pos::new(rect.min_x(), rect.max_y()),
                ],
                map_indicator: MapIndicator::Border,
            })
        }
    })
}

/// Adds a module of `kind` where `ground` is: into the blueprint being edited in place when it is
/// selected, at its spot within it. Asks first which file it names, unless the view's stamp
/// names the blueprint to place.
pub(crate) fn add_module(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    kind: AreaModuleKind,
    ground: Pos<Meters>,
) {
    let (bundle, ground) = match frame.in_place.last() {
        Some(place) if editor.selection.keys.first() == Some(&place.blueprint) => (
            place.blueprint.clone(),
            Pos::new(0.0, 0.0) + Degrees(-place.yaw.0).rotate(ground - place.at),
        ),
        _ => (frame.bundle.clone(), ground),
    };
    let at = crate::views::snap(ground, false);
    let view = editor.views.area.view(view_key);
    let picked = match kind {
        AreaModuleKind::Blueprint => view.stamp().map(str::to_owned),
        AreaModuleKind::Prop | AreaModuleKind::Scatter => view.prop().map(str::to_owned),
        _ => None,
    };
    match (kind, picked) {
        (kind, Some(picked)) => pick::add_picked(editor, &bundle, kind, Some(at), &picked),
        (kind, _) if pick::named_table(kind).is_some() => {
            pick::pick_then_add(editor, &bundle, kind, Some(at))
        }
        (kind, _) => {
            let Some(reader) = editor.reader() else {
                return;
            };
            match module_template(&reader, &bundle, kind, Some(at), None, None) {
                Ok(module) => {
                    let label = format!(
                        "Add {} to {}",
                        shapes::label(&module, reader.as_ref()),
                        file_title(&bundle)
                    );
                    nodes::add(
                        editor,
                        &bundle,
                        vec![SceneNode::Module(ModuleNode::new(module))],
                        &label,
                    );
                }
                Err(why) => editor.toast(format!("No {} here: {why}", kind.tag())),
            }
        }
    }
}

pub(crate) enum PlaceOutcome {
    Whole,
    Partly { skipped: usize, reason: String },
}

/// Places `new` in the insertion folder of `bundle` as one step: all of them, or as many as the
/// folder's game takes, in order, when some are refused, the editor waiting while the game is
/// checked with them, after whatever else it waits on. Selects what it placed, then runs `then`
/// with how it went.
pub(crate) fn place_modules(
    editor: &mut Editor,
    bundle: &str,
    new: Vec<SceneNode>,
    label: &str,
    then: impl FnOnce(&mut Editor, PlaceOutcome) + Send + 'static,
) {
    let (bundle, label) = (bundle.to_owned(), label.to_owned());
    editor.when_idle(label.clone(), move |editor| {
        place_now(editor, &bundle, new, &label, then);
    });
}

fn place_now(
    editor: &mut Editor,
    bundle: &str,
    mut new: Vec<SceneNode>,
    label: &str,
    then: impl FnOnce(&mut Editor, PlaceOutcome) + Send + 'static,
) {
    let count = new.len();
    let folder = nodes::insertion_folder(editor, bundle);
    let (Some(project), Some(reader)) = (editor.project.as_ref(), editor.reader()) else {
        let reason = "no folder is open".to_owned();
        return then(
            editor,
            PlaceOutcome::Partly {
                skipped: count,
                reason,
            },
        );
    };
    let Some(read) = nodes::bundle_of(editor, bundle) else {
        let reason = format!("{} doesn't read", file_title(bundle));
        return then(
            editor,
            PlaceOutcome::Partly {
                skipped: count,
                reason,
            },
        );
    };
    nodes::label_placements(read.nodes(), &folder, &mut new, &reader);
    let placing = Placing {
        checker: project.checker(),
        read,
        reader,
        bundle: bundle.to_owned(),
        folder,
    };
    let (bundle, label) = (bundle.to_owned(), label.to_owned());
    editor.run_busy(
        label.clone(),
        move |_| placing.place(new, &label),
        move |editor, placed| {
            let outcome = match placed.edit {
                Some((edit, added)) => match editor.try_apply(edit) {
                    Ok(()) => {
                        nodes::select(editor, &bundle, added);
                        placed.outcome
                    }
                    Err(reason) if placed.skipped == 0 => PlaceOutcome::Partly {
                        skipped: count,
                        reason,
                    },
                    Err(_) => placed.outcome,
                },
                None => placed.outcome,
            };
            then(editor, outcome);
        },
    );
}

/// What places modules in the insertion folder of a scene, and checks the game with them.
struct Placing {
    checker: EditChecker,
    read: nodes::SceneBundle,
    reader: Arc<FolderReader>,
    bundle: String,
    folder: String,
}

/// The step placing what the game takes, with the pointers of what it adds, and how it went.
struct Placed {
    edit: Option<(ContentEdit, Vec<String>)>,
    skipped: usize,
    outcome: PlaceOutcome,
}

impl Placing {
    /// Places all of `new` as one step labelled `label`, or as many as the game takes, in order.
    /// A single module leaves no subset to look for: the load after the step refuses it as it
    /// refuses any edit.
    fn place(&self, new: Vec<SceneNode>, label: &str) -> Placed {
        let checked = match new.len() {
            1 => Ok(()),
            _ => self.check(&new),
        };
        let mut reason = match checked {
            Ok(()) => {
                return Placed {
                    edit: self.edit(&new, label.to_owned()),
                    skipped: 0,
                    outcome: PlaceOutcome::Whole,
                };
            }
            Err(reason) => reason,
        };
        let mut kept: Vec<SceneNode> = Vec::new();
        let mut skipped = 0;
        for node in new {
            let mut candidate = kept.clone();
            candidate.push(node);
            match self.check(&candidate) {
                Ok(()) => kept = candidate,
                Err(refused) => {
                    skipped += 1;
                    if kept.is_empty() {
                        reason = refused;
                    }
                }
            }
        }
        Placed {
            edit: (!kept.is_empty())
                .then(|| self.edit(&kept, format!("{label} ({skipped} skipped)")))
                .flatten(),
            skipped,
            outcome: PlaceOutcome::Partly { skipped, reason },
        }
    }

    fn check(&self, placed: &[SceneNode]) -> Result<(), String> {
        let (edit, _) = self
            .edit(placed, String::new())
            .ok_or_else(|| format!("{} doesn't read", file_title(&self.bundle)))?;
        self.checker
            .check(&edit)
            .map_err(|refusal| refusal.sentence())
    }

    /// The step labelled `label` adding `placed` to the insertion folder, and the pointers of
    /// what it adds.
    fn edit(&self, placed: &[SceneNode], label: String) -> Option<(ContentEdit, Vec<String>)> {
        let mut edit = ContentEdit::new(label);
        let mut added = Vec::new();
        self.read
            .write_in(&mut edit, &self.reader, &self.bundle, |nodes, _| {
                added = nodes::SceneTree::new(nodes).append(&self.folder, placed.to_vec());
            })
            .ok()?;
        Some((edit, added))
    }
}

fn spot_rect(at: Pos<Meters>) -> Rect<Meters> {
    Rect::new(Pos::new(at.x - 1.0, at.y - 1.0), Size::splat(2.0))
}
