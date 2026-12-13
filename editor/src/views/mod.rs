pub mod area;
pub mod character;
pub mod class;
pub mod cues;
pub mod item;
pub mod look;
pub mod model;
pub mod model_part;
pub mod model_preset;
pub mod navigation;
pub mod npc;
pub mod prop;
pub mod recipe_book;
pub mod script;
pub mod skeleton;
pub mod skill;
pub mod sound;
pub mod spreadsheet;
pub mod stage;
pub mod stance;
mod view_map;
pub use view_map::ViewMap;
pub mod vfx;
pub mod world;

use std::sync::Arc;
use std::time::Duration;
use ui::egui;
use ui::theme;

use bevy::prelude::*;
use bevy::winit::{UpdateMode, WinitSettings};
use engine::core::assets::{self, SyncedAssetReader};
use engine::core::content::sync::SyncedAssets;
use engine::core::content::{Content, ContentFile};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::core::work;
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::area::{AreaDef, sixteenth};
use ui::egui::Ui;
use ui::sheet::Tab;

use crate::app::{BottomTab, Editor, LeftTab};
use crate::play;
use crate::project::AreaCameraState;
use crate::row_form::preview::RowPreviewState;
use crate::row_form::usages;

use crate::stage::Stages;
use crate::tabs::EditorTab;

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
    shared_generation: Option<u64>,
    /// The files the world reads its assets from, as they stood at the generation beside them.
    shared_files: Option<(u64, crate::project::ProjectFiles)>,
    pub area: area::AreaViews,
    pub world: world::WorldView,
    pub script: script::ScriptViews,
    pub model: ViewMap<model::ModelView>,
    pub model_part: ViewMap<model_part::ModelPartView>,
    pub skeleton: skeleton::SkeletonViews,
    pub prop: prop::PropViews,
    pub spreadsheet: ViewMap<spreadsheet::SpreadsheetState>,
    pub sound: sound::SoundViews,
    pub character: character::CharacterView,
    pub look: look::LookViews,
    pub class: class::ClassViews,
    pub item: ViewMap<item::ItemView>,
    pub recipe_book: ViewMap<recipe_book::RecipeBookView>,
    pub vfx: vfx::VfxViews,
    pub preview: RowPreviewState,
    pub stage: Stages,
    pub toggles: stage::StageToggles,
    pub areas: crate::thumbs::areas::AreaThumbnails,
}

impl EditorViews {
    pub fn close(&mut self) {
        self.area.close();
        self.script.close();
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

/// The content file at `key` as the game reads it, or `None` once `ui` says why it doesn't read.
pub(crate) fn read_shown<Row: ContentFile>(
    editor: &Editor,
    ui: &mut Ui,
    key: &str,
) -> Option<Arc<Row>> {
    match editor.read::<Row>(key)? {
        Ok(row) => Some(row),
        Err(errors) => {
            crate::widgets::unreadable(ui, key, &errors);
            None
        }
    }
}

pub fn sync(editor: &mut Editor, world: &mut World) {
    share_content(editor, world);
    share_assets(editor, world);
    take_settings(editor, world);
    sound::sync(editor, world);
    crate::stage::sync(editor);
    area::viewport::sync(editor, world);
    crate::thumbs::props::sync(editor, world);
    crate::thumbs::areas::sync(editor, world);
    look::sync(editor, world);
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
    let content = editor
        .project
        .as_ref()
        .and_then(|project| Some((project.content.clone()?, project.generation)));
    let Some((content, generation)) = content else {
        editor.views.shared_generation = None;
        return;
    };
    if editor.views.shared_generation != Some(generation) {
        if let Some(replaced) = world.remove_resource::<Content>() {
            work::drop_off_thread(replaced);
        }
        world.insert_resource(content);
        editor.views.shared_generation = Some(generation);
    }
}

/// The world reads its assets from the open game's files as they stood at its last load, an
/// image many files hold alike read once, and reads again what changed since.
fn share_assets(editor: &mut Editor, world: &mut World) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let shared = &mut editor.views.shared_files;
    let files = &project.files;
    if shared
        .as_ref()
        .is_some_and(|(generation, _)| *generation == project.generation)
    {
        return;
    }
    let renamed = world
        .resource::<SyncedAssetReader>()
        .replace(SyncedAssets::read_from(
            Arc::new(files.clone()),
            project.asset_copies.clone(),
        ));
    let changed = shared
        .as_ref()
        .map(|(_, before)| files.changed_since(before))
        .unwrap_or_default();
    let server = world.resource::<AssetServer>();
    for path in changed.iter().chain(&renamed) {
        assets::reload(server, path);
    }
    *shared = Some((project.generation, files.clone()));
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

/// The tabs of the left panel: the game's content, and the scene of the area or blueprint in
/// front, which is listed first as what a designer at a stage works in.
pub(crate) fn left_tabs(editor: &Editor) -> Vec<Tab<LeftTab>> {
    let scene = matches!(
        crate::tabs::active_tab(editor),
        Some(EditorTab::Area { .. } | EditorTab::Blueprint { .. })
    );
    scene
        .then_some(LeftTab::Scene)
        .into_iter()
        .chain([LeftTab::Content])
        .map(|tab| Tab::new(tab, tab.title()))
        .collect()
}

/// The scene of the area or blueprint in front, in the left panel.
pub(crate) fn left_show(editor: &mut Editor, ui: &mut Ui) {
    if let Some(EditorTab::Area { key } | EditorTab::Blueprint { key }) =
        crate::tabs::active_tab(editor)
    {
        area::left(editor, ui, &key);
    }
}

pub(crate) fn bottom_tabs(editor: &Editor) -> Vec<Tab<BottomTab>> {
    let mut tabs: Vec<BottomTab> = match crate::tabs::active_tab(editor) {
        Some(EditorTab::Area { .. }) | Some(EditorTab::Blueprint { .. }) => {
            let mut tabs = vec![BottomTab::Catalogue];
            if editor.views.sound.listening.is_some() {
                tabs.push(BottomTab::Listen);
            }
            tabs
        }
        Some(EditorTab::Script(_)) => vec![BottomTab::MayDo, BottomTab::UsedBy, BottomTab::Run],
        _ => Vec::new(),
    };
    if used_by_subject(editor).is_some() && !tabs.contains(&BottomTab::UsedBy) {
        tabs.push(BottomTab::UsedBy);
    }
    tabs.push(BottomTab::History);
    tabs.push(BottomTab::Output);
    tabs.into_iter()
        .map(|tab| {
            let title = match (tab, crate::tabs::active_tab(editor)) {
                (BottomTab::UsedBy, Some(EditorTab::Script(owner))) => format!(
                    "{}   {}",
                    tab.title(),
                    script::panel::used_by_count(editor, &owner)
                ),
                (BottomTab::UsedBy, _) => format!(
                    "{}   {}",
                    tab.title(),
                    used_by_subject(editor).map_or(0, |subject| subject.count(editor))
                ),
                _ => tab.title().to_owned(),
            };
            Tab::new(tab, title)
        })
        .collect()
}

pub(crate) fn bottom_show(editor: &mut Editor, ui: &mut Ui, tab: BottomTab) {
    match (crate::tabs::active_tab(editor), tab) {
        (
            Some(EditorTab::Area { key } | EditorTab::Blueprint { key }),
            BottomTab::Catalogue | BottomTab::Listen,
        ) => area::bottom(editor, ui, &area::view_key(&key), tab),
        (Some(EditorTab::Script(owner)), BottomTab::MayDo | BottomTab::UsedBy | BottomTab::Run) => {
            script::bottom(editor, ui, &owner, tab)
        }
        (_, BottomTab::UsedBy) => {
            let Some(subject) = used_by_subject(editor) else {
                return;
            };
            egui::ScrollArea::vertical()
                .id_salt("used-by")
                .show(ui, |ui| match subject {
                    UsedBySubject::Row { key } => {
                        usages::show_usages_grouped(editor, ui, &key, false);
                    }
                    UsedBySubject::Asset { path } => usages::show_asset_usages(editor, ui, &path),
                });
        }
        _ => {
            ui.label(theme::muted("nothing to show here"));
        }
    }
}

/// What the active window's Used by panel lists the users of: the row or file it shows.
enum UsedBySubject {
    Row { key: String },
    Asset { path: String },
}

impl UsedBySubject {
    fn count(&self, editor: &Editor) -> usize {
        let Some(project) = &editor.project else {
            return 0;
        };
        match self {
            UsedBySubject::Row { key } => project.usages.of_content(key).len(),
            UsedBySubject::Asset { path } => project.usages.of_media(path).len(),
        }
    }
}

fn used_by_subject(editor: &Editor) -> Option<UsedBySubject> {
    match crate::tabs::active_tab(editor)? {
        EditorTab::World | EditorTab::Rows { .. } | EditorTab::Spreadsheet { .. } => None,
        EditorTab::Asset { path } => Some(UsedBySubject::Asset { path }),
        tab => tab.row().map(|(_, key)| UsedBySubject::Row { key }),
    }
}

pub(crate) fn play_here(editor: &mut Editor) {
    let Some(hover) = editor.views.area.hover.clone() else {
        editor.toast("Play here needs an area view under the pointer");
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
