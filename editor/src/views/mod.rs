pub mod area;
pub mod body;
pub mod character;
pub mod class;
pub mod controls;
pub mod cues;
pub mod interface;
pub mod item;
pub mod letters;
pub mod look;
pub mod look_paste;
pub(crate) mod memories;
pub mod navigation;
pub mod npc;
pub(crate) mod options;
pub(crate) mod own_row;
pub mod preview_face;
pub mod prop;
pub mod recipe_book;
pub(crate) mod returned;
pub mod rounds;
pub(crate) mod sheet;
pub mod shop;
pub mod skill;
pub(crate) mod snapping;
pub mod sound;
pub mod spreadsheet;
pub mod stage;
pub mod status;
pub mod steps;
pub mod text;
mod view_map;
pub use view_map::ViewMap;
pub mod vfx;
pub(crate) mod world;

use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use bevy::winit::{UpdateMode, WinitSettings};
use engine::core::assets::{self, SyncedAssetReader};
use engine::core::content::sync::SyncedAssets;
use engine::core::content::{Content, ContentFile, LoadError, table_of};
use engine::core::gui;
use engine::core::math::Pos;
use engine::core::time::{UnixMillis, server_now};
use engine::core::units::Meters;
use engine::core::work;
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::area::{AreaDef, sixteenth};
use ui::egui::{self, Ui};

use crate::app::Editor;
use crate::findings;
use crate::play;
use crate::project::AreaCameraState;
use crate::row_form::preview::RowPreviewState;

use crate::stage::Stages;

/// Snaps a ground point to the half metre, or the sixteenth when `fine`.
pub(crate) fn snap(at: Pos<Meters>, fine: bool) -> Pos<Meters> {
    if fine {
        Pos::new(sixteenth(at.x), sixteenth(at.y))
    } else {
        Pos::new((at.x * 2.0).round() / 2.0, (at.y * 2.0).round() / 2.0)
    }
}

#[derive(Component)]
pub(crate) struct EditorCamera;

#[derive(Default)]
pub struct EditorViews {
    pub gltfs: crate::project::GltfCache,
    /// The files the world reads its assets from, as they stood at the generation beside them.
    pub(crate) shared_files: Option<(u64, crate::project::ProjectFiles)>,
    pub area: area::AreaViews,
    pub steps: steps::StepsViews,
    pub body: body::BodyViews,
    pub prop: prop::PropViews,
    pub returned: crate::import::returning::ReturnedModels,
    /// What the model just brought in becomes, while that is being answered.
    pub sheet: Option<crate::import::sheet::ImportSheet>,
    pub spreadsheet: ViewMap<spreadsheet::SpreadsheetState>,
    /// What stands for each name in what was copied last that the place it was pasted lacks.
    pub(crate) paste_answers: spreadsheet::PasteAnswers,
    pub sound: sound::SoundViews,
    pub letters: letters::LettersView,
    pub interface: interface::InterfaceView,
    pub text: text::TextView,
    pub look: look::LookViews,
    pub(crate) memories: memories::MemoriesView,
    pub item: ViewMap<item::ItemView>,
    pub vfx: vfx::VfxViews,
    pub controls: controls::ControlsView,
    pub preview: RowPreviewState,
    pub stage: Stages,
    /// The moment the views show, by the clock their effects play by.
    pub now: Option<UnixMillis>,
    pub toggles: stage::StageToggles,
    pub camera: area::camera::CameraHand,
}

impl EditorViews {
    pub fn close(&mut self) {
        self.area.close();
        self.steps.close();
    }

    pub(crate) fn camera_state(&self) -> Option<AreaCameraState> {
        self.area.camera_state()
    }

    pub(crate) fn restore_camera(&mut self, camera: Option<AreaCameraState>) {
        if let Some(camera) = camera {
            self.area.restore_camera(&camera);
        }
    }
}

/// The content file at `key` for the view beside its page, or `None` once `ui` says why there is
/// nothing to show.
pub(crate) fn read_beside<Row: ContentFile>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
) -> Option<Arc<Row>> {
    match editor.read::<Row>(key)? {
        Ok(row) => Some(row),
        Err(errors) => {
            egui::Frame::new()
                .inner_margin(crate::widgets::VIEW_PADDING)
                .show(ui, |ui| {
                    if only_lacks(&errors) {
                        let size = crate::views::options::stage_size(ui);
                        not_shown(editor, ui, key, size);
                    } else {
                        crate::widgets::unreadable(editor, ui, key);
                    }
                });
            None
        }
    }
}

/// Stands in for the view of the thing at `key`, `size` large, which has nothing of it to draw though
/// its files read: dark while the game is still being brought to them, and else why it shows
/// nothing.
pub(crate) fn not_shown(editor: &mut Editor, ui: &mut Ui, key: &str, size: egui::Vec2) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let needs =
        (project.reader().laid(key)).and_then(|laid| findings::needs_of(project, key, &laid.gaps));
    let why = if let Some(needs) = needs {
        needs
    } else if project.following() || project.loading() {
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let waits = match &project.content {
            Some(_) => "Taking in the edit…",
            None => "Loading the game…",
        };
        stage::placeholder(&ui.painter_at(rect), rect, waits);
        return;
    } else if let Some(finding) = findings::of_thing(editor, key) {
        finding.under_its_name()
    } else {
        "It shows here once the game's problems are fixed.".to_owned()
    };
    stage::impossible(ui, size, &why);
}

/// Stands in for the view of the thing at `key`, which doesn't read for `errors`.
pub(crate) fn unread(editor: &mut Editor, ui: &mut Ui, key: &str, errors: &[LoadError]) {
    let Some(table) = table_of(key).filter(|_| only_lacks(errors)) else {
        crate::widgets::unreadable(editor, ui, key);
        return;
    };
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            crate::row_form::show_fields(editor, ui, table, key)
        });
}

fn only_lacks(errors: &[LoadError]) -> bool {
    (errors.iter()).all(|error| error.problem.weight.is_lacking())
}

pub fn sync(editor: &mut Editor, world: &mut World) {
    editor.views.now = server_now(world);
    share_content(editor, world);
    share_assets(editor, world);
    take_settings(editor, world);
    sound::sync(editor, world);
    crate::stage::sync(editor);
    crate::thumbs::effects::sync(editor, world);
    area::viewport::sync(editor, world);
    crate::thumbs::props::sync(editor, world);
    look::sync(editor, world);
    crate::thumbs::actors::sync(editor, world);
    pace(editor, world);
}

/// How long the editor rests between frames while nothing asks for one.
const IDLE_FRAME: Duration = Duration::from_millis(100);

/// Draws every frame while a view shows the world, whose weather and bodies move of themselves,
/// and otherwise a frame only when the interface or the input asks for one.
fn pace(editor: &Editor, world: &mut World) {
    let mode = if editor.views.area.viewports.showing() {
        UpdateMode::Continuous
    } else {
        UpdateMode::reactive(IDLE_FRAME)
    };
    let mut settings = world.resource_mut::<WinitSettings>();
    if settings.focused_mode != mode || settings.unfocused_mode != mode {
        settings.focused_mode = mode;
        settings.unfocused_mode = mode;
    }
}

fn share_content(editor: &mut Editor, world: &mut World) {
    let Some(content) = editor.staged() else {
        return;
    };
    let shared = world.get_resource::<Content>();
    if !shared.is_some_and(|shared| shared.is(&content)) {
        if let Some(replaced) = world.remove_resource::<Content>() {
            work::drop_off_thread(replaced);
        }
        world.insert_resource(content);
    }
}

/// The world reads its assets from the open game's files as the content in hand was built from
/// them, an image many files hold alike read once, and reads again what changed since.
fn share_assets(editor: &mut Editor, world: &mut World) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let shared = &mut editor.views.shared_files;
    let files = project.content_files();
    if shared
        .as_ref()
        .is_some_and(|(generation, _)| *generation == project.content_generation)
    {
        return;
    }
    let renamed = world
        .resource::<SyncedAssetReader>()
        .replace(SyncedAssets::read_from(
            Arc::new(files.clone()),
            project.asset_copies.clone(),
        ));
    let changed = match shared {
        Some((_, before)) => files.changed_since(before),
        None => {
            gui::forget_pictures(world);
            Default::default()
        }
    };
    for path in changed.iter().chain(&renamed) {
        assets::reload(world, path);
    }
    *shared = Some((project.content_generation, files.clone()));
}

/// The world draws, sounds and speaks as the open game does.
fn take_settings(editor: &Editor, world: &mut World) {
    let Some(settings) = editor
        .project
        .as_ref()
        .and_then(|project| project.content.as_ref())
        .and_then(|content| content.try_built::<GameSettings>())
    else {
        return;
    };
    insert_if_changed(world, &settings.look);
    insert_if_changed(world, &settings.hearing);
    insert_if_changed(world, &settings.speech);
    insert_if_changed(world, &settings.lettering);
    insert_if_changed(world, &settings.typing.pace_for(None));
}

fn insert_if_changed<R: Resource + Clone + PartialEq>(world: &mut World, value: &R) {
    if world.get_resource::<R>() != Some(value) {
        world.insert_resource(value.clone());
    }
}

pub(crate) fn play_here(editor: &mut Editor) {
    let Some(hover) = editor.views.area.hover.clone() else {
        editor.warn("Play here needs an area view under the pointer");
        return;
    };
    let Some(content) = editor.project.as_ref().and_then(|p| p.content.clone()) else {
        return;
    };
    let Some(area) = content.by_path::<AreaDef>(&hover.area) else {
        return;
    };
    play::start(editor, Some(Place::ground(area, snap(hover.ground, false))));
}
