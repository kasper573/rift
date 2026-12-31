use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};
use ui::egui;
use ui::space::Spaces;
use ui::words;

use bevy::app::MainScheduleOrder;
use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::WindowCloseRequested;
use bevy_egui::{EguiContext, EguiPreUpdateSet, EguiPrimaryContextPass, PrimaryEguiContext};
use engine::core::content::{Content, ContentFile, FolderReader, Unreadable};
use engine::core::ground::{FINEST_STEP, Heightfield};
use engine::core::gui::GuiHostPlugin;
use engine::core::math::Pos;
use engine::core::parts::KindWork;
use engine::core::render::camera;
use engine::core::render::video::VideoPreferences;
use engine::core::render::world::{DRAWN_FRAMES_AFTER, OnItsWay, frames_drawn};
use engine::core::stage::card as card_stage;
use engine::core::timeline;
use engine::core::units::{Meters, Millis};
use engine::core::work::{Work, WorkKind, WorkPlugin, WorkStep, WorkTask, WorkUnderWay, off_frame};
use engine::systems;
use engine::systems::area::AreaDef;
use engine::systems::area::scenery;
use engine::systems::frame_rate::{self, FrameCountPlugin, FrameRates};
use engine::systems::probe::{
    self, EditorScenery, FRAMES_KEPT, FrameSample, FrameSamples, ProbeFramesPlugin,
};
use engine::systems::region::ShownPlace;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clipboard::Clipboard;
use crate::deletion::{self, UnseenDeletion};
use crate::forms::{FormCx, FormState};
use crate::left_wrong::UnseenActs;
use crate::lists::ListPanel;
use crate::messages::{MessageAction, Messages};
use crate::modal::{CloseThen, ModalDialog};
use crate::names::title_of_file;
use crate::naming::Naming;
use crate::output_log::OutputLog;
use crate::play::{self, PlayTest};
use crate::pools;
use crate::project::files::content_of;
use crate::project::journal::HistoryRead;
use crate::project::lent::LentModels;
use crate::project::lock::ProjectLock;
use crate::project::watch::{FolderChange, FolderWatcher};
use crate::project::{
    self, AppliedStep, ContentEdit, EditRefusal, EditViewpoint, FilesStep, KeptModels, Project,
    RefusedEdit, RowSelection,
};
use crate::row_form;
use crate::rules;
use crate::scene_places::Selected;
use crate::scenes::{self, SceneStep, WindowMenu};
use crate::schema::SchemaShapes;
use crate::search::{self, SearchBox};
use crate::shell;
use crate::shown;
use crate::tabs::{EditorPage, PageTabs};
use crate::thumbs::Thumbnail;
use crate::typed_keys::TypedKeysPlugin;
use crate::user::{EditorSettings, UserFolder, set_aside};
use crate::views::area::camera::CameraHand;
use crate::views::area::viewport::ShownStep;
use crate::views::{self, EditorCamera, EditorViews};
use crate::visited::VisitedPlaces;

#[derive(Clone, Debug, Default)]
pub struct EditorLaunch {
    pub folder: Option<PathBuf>,
    pub scene: Option<Vec<SceneStep>>,
    pub user: Option<PathBuf>,
    pub frame_log: Option<PathBuf>,
    /// The folder of the game server and client that games are played on: the editor's own where
    /// none is given.
    pub binaries: Option<PathBuf>,
    /// Whether the meter of frames drawn a second shows.
    pub frame_rate: bool,
    /// Where a driver waits for the editor's probe to answer it.
    pub probe: Option<SocketAddr>,
}

impl EditorLaunch {
    /// The editor as launched, counting its work into `work` and already opening the folder it
    /// was launched on. Made before the app that draws it is built, the folder loads while the
    /// window comes up.
    pub fn editor(&self, work: Work) -> Editor {
        let user = match &self.user {
            Some(root) => UserFolder::at(root.clone()),
            None => UserFolder::locate(),
        };
        let read = user.load_settings();
        user.profile()
            .install_derived(engine::systems::launch::LOCAL_DERIVED_MOST);
        let mut editor = Editor::new(user, read.settings, work);
        editor.play.programs = self.binaries.clone();
        editor.frame_rate = self.frame_rate;
        editor.scene = self.scene.clone();
        if let Some(folder) = &self.folder {
            editor.open_folder(folder);
        } else if let Some(scene) = editor.scene.take() {
            scenes::open(&mut editor, &scene);
        }
        if let Some(aside) = read.aside {
            editor.warn(format!(
                "The editor's settings didn't read, so it starts without any; they are kept in {}",
                shell::pretty_path(&aside)
            ));
        }
        editor
    }
}

/// Draws the [`Editor`] the app holds, which counts its work into the app's [`Work`]: both are
/// in the app before the plugin is added, as [`EditorLaunch::editor`] makes the editor.
pub struct EditorPlugin {
    pub launch: EditorLaunch,
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        WorkPlugin::ensure(app);
        let profile = app.world().resource::<Editor>().user.profile();
        app.insert_resource(profile);
        if let Some(log) = self
            .launch
            .frame_log
            .as_ref()
            .and_then(|path| File::create(path).ok())
        {
            app.insert_resource(FrameLog {
                writer: BufWriter::new(log),
                logged: 0,
            })
            .add_systems(Last, log_frames.after(probe::sample_frame));
        }
        if self.launch.frame_log.is_some() || self.launch.probe.is_some() {
            app.add_plugins(ProbeFramesPlugin)
                .init_resource::<DrawnPasses>()
                .add_systems(Last, keep_pass.after(probe::sample_frame));
        }
        if let Some(driver) = self.launch.probe {
            crate::probe::install(app, driver);
        }
        app.init_schedule(Background);
        app.world_mut()
            .resource_mut::<MainScheduleOrder>()
            .insert_after(Update, Background);
        app.add_plugins((GuiHostPlugin, TypedKeysPlugin, FrameCountPlugin))
            .init_resource::<crate::thumbs::ReadThumbnails>()
            .insert_resource(views::area::viewport::clock())
            .add_observer(crate::thumbs::took)
            .add_systems(Startup, setup_camera)
            .add_systems(
                PreUpdate,
                theme_context.after(EguiPreUpdateSet::InitContexts),
            )
            .add_systems(EguiPrimaryContextPass, editor_ui)
            .add_systems(Update, (show_video, take_shot, close_when_asked))
            .add_systems(Background, background);
    }
}

const FRAME_RATE_MARGIN: f32 = 8.0;
/// How long the game folder keeps quiet before the editor takes in what changed on disk, so a
/// tool writing many files is taken in once.
const FOLDER_QUIET: Duration = Duration::from_millis(500);

/// A line per frame, each a [`FrameRecord`] in JSON, written once the frame's sample has settled.
#[derive(Resource)]
struct FrameLog {
    writer: BufWriter<File>,
    /// The latest frame written.
    logged: u32,
}

/// What the frame log tells of a frame: its sample, how long its interface took to draw and its
/// trees and the stage's overlays of that, the tab in front and its camera, how many images and
/// meshes the world holds, and how its scenery stands.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FrameRecord {
    #[serde(flatten)]
    pub sample: FrameSample,
    #[serde(flatten)]
    pub pass: DrawnPass,
}

/// What a frame of the editor drew besides what every frame's sample tells.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DrawnPass {
    pub ui_ms: Millis,
    pub tree_ms: Millis,
    pub overlay_ms: Millis,
    pub tab: Option<String>,
    /// How far the open area or saved group view's camera stands from what it looks at.
    pub camera: Option<Meters>,
    pub images: usize,
    pub meshes: usize,
    pub scenery: EditorScenery,
    pub sceneries_standing: u32,
    pub on_its_way: OnItsWay,
    /// How the area in front follows the edits made: none where no area is.
    pub edits: Option<EditsShown>,
    /// What the areas in sight had made again to follow the edits, on the frame they had.
    pub follows: Option<EditsFollowed>,
}

/// What each kind of part of the areas in sight took to follow the files to a change, which may
/// take in several edits.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EditsFollowed {
    pub to: FilesStep,
    pub work: BTreeMap<String, KindWork>,
}

/// How the area in front stands to the changes made to the files, each told by its number.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct EditsShown {
    /// The change the files are at.
    pub made: FilesStep,
    /// Whether the editor was still working an act out.
    pub working: bool,
    pub shows: ShownStep,
    /// Whether nothing is left of the change to stand, to draw or to judge.
    pub settled: bool,
}

/// The passes of the frames whose samples haven't settled yet, by frame.
#[derive(Resource, Default)]
pub(crate) struct DrawnPasses {
    kept: VecDeque<(u32, DrawnPass)>,
    /// The change the areas in sight were last told to have followed.
    followed: Option<FilesStep>,
}

impl DrawnPasses {
    pub(crate) fn latest(&self) -> Option<&DrawnPass> {
        self.kept.back().map(|(_, pass)| pass)
    }

    pub(crate) fn of(&self, frame: u32) -> Option<&DrawnPass> {
        self.kept
            .iter()
            .find(|(drawn, _)| *drawn == frame)
            .map(|(_, pass)| pass)
    }
}

/// What the latest pass of the interface took, kept for the frame it ends.
#[derive(Resource, Default)]
struct PassTimes {
    ui_ms: Millis,
    tab: Option<String>,
    camera: Option<Meters>,
}

/// Takes the picture the scene waits on once the editor is idle, with no edit still being applied,
/// and every view's scenery stands and has been drawn as it stands, then goes on with the scene.
fn take_shot(world: &mut World, mut stood_at: Local<Option<u64>>) {
    let editor = world.resource::<Editor>();
    let applying = editor
        .project
        .as_ref()
        .is_some_and(|project| project.loading())
        || !search::is_settled(editor);
    if editor.shot.is_none() || editor.busy.is_busy() || applying {
        *stood_at = None;
        return;
    }
    // A picture kept of the scene shows it at its best, so it waits on the impostors baking and
    // on all that stands round the views too.
    let settling = scenery::sceneries(world) > 0
        && (scenery::standing(world) || engine::core::render::world::readying(world));
    if settling {
        *stood_at = None;
        return;
    }
    let drawn = frames_drawn(world);
    let Some(stood) = *stood_at else {
        camera::forget_history(world);
        *stood_at = Some(drawn.unwrap_or_default());
        return;
    };
    if drawn.is_some_and(|drawn| drawn < stood + DRAWN_FRAMES_AFTER) {
        return;
    }
    *stood_at = None;
    let Some(shot) = world.resource_mut::<Editor>().shot.take() else {
        return;
    };
    world.spawn(Screenshot::primary_window()).observe(
        move |captured: On<ScreenshotCaptured>,
              mut editor: ResMut<Editor>,
              mut windows: Query<&mut EguiContext, With<PrimaryEguiContext>>| {
            let written = captured
                .image
                .clone()
                .try_into_dynamic()
                .map_err(|error| error.to_string())
                .and_then(|picture| {
                    // Written aside and moved into place, so whoever waits on the picture never
                    // reads it half written.
                    let aside = shot.path.with_extension(WRITING);
                    picture
                        .to_rgb8()
                        .save_with_format(&aside, image::ImageFormat::Png)
                        .map_err(|error| error.to_string())?;
                    std::fs::rename(&aside, &shot.path).map_err(|error| error.to_string())
                });
            if let Err(error) = written {
                editor.warn(format!(
                    "The scene's picture {}: {error}",
                    shot.path.display()
                ));
            }
            // The menu the picture is of would stand over what the scene shows next.
            for mut window in &mut windows {
                ui::menu::close_all(window.get_mut());
            }
            scenes::open(&mut editor, &shot.rest);
        },
    );
}

/// The extension a scene's picture is written under before it is moved into place.
const WRITING: &str = "writing";

/// The step the editor waits on as the game closes.
pub(crate) const CLOSING: &str = "Closing the game";

/// How the scenery of the views stands: stood once every view drawn shows all its sight does of the
/// game as its files are, and no work a view waits on is under way. A view just opened has set no
/// work going yet.
pub fn scenery_of(world: &World) -> EditorScenery {
    let editor = world.resource::<Editor>();
    let follows = editor.project.as_ref().is_some_and(Project::following);
    let shown_whole = !follows && editor.views.area.viewports.show_whole(world);
    if scenery::sceneries(world) == 0 {
        EditorScenery::None
    } else if !shown_whole || world.resource::<WorkUnderWay>().awaited() {
        EditorScenery::Standing
    } else {
        EditorScenery::Stood
    }
}

fn edits_shown(world: &World) -> Option<EditsShown> {
    let editor = world.resource::<Editor>();
    let project = editor.project.as_ref()?;
    let page = crate::tabs::page_in_front(editor)?;
    let key = crate::views::area::view_key(page.scene()?);
    let made = project.files.step();
    let shows = editor.views.area.viewports.shown_step(&key)?;
    Some(EditsShown {
        made,
        working: editor.busy.is_busy(),
        shows,
        settled: shows.scene == Some(made)
            && !shows.stroked
            && !project.loading()
            && scenery_of(world) == EditorScenery::Stood,
    })
}

/// What the areas in sight had made again to follow the files past `told`.
fn followed_since(world: &World, told: Option<FilesStep>) -> Option<EditsFollowed> {
    let project = world.resource::<Editor>().project.as_ref()?;
    let (to, work) = project.area_work()?;
    (told != Some(to)).then(|| EditsFollowed {
        to,
        work: (work.iter())
            .map(|(kind, work)| ((*kind).to_owned(), *work))
            .collect(),
    })
}

pub(crate) fn keep_pass(world: &mut World) {
    let Some(ctx) = primary_context(world) else {
        return;
    };
    let frame = world.resource::<FrameCount>().0;
    let shown = shown::pass(&ctx);
    let times = world.remove_resource::<PassTimes>().unwrap_or_default();
    let told = world.resource::<DrawnPasses>().followed;
    let pass = DrawnPass {
        ui_ms: times.ui_ms,
        tree_ms: Millis(shown.tree_time.as_secs_f32() * 1000.0),
        overlay_ms: Millis(shown.overlay_time.as_secs_f32() * 1000.0),
        tab: times.tab,
        camera: times.camera,
        images: world.resource::<Assets<Image>>().len(),
        meshes: world.resource::<Assets<Mesh>>().len(),
        scenery: scenery_of(world),
        sceneries_standing: scenery::sceneries_standing(world),
        on_its_way: engine::core::render::world::on_its_way(world),
        edits: edits_shown(world),
        follows: followed_since(world, told),
    };
    let mut passes = world.resource_mut::<DrawnPasses>();
    if passes.kept.len() == FRAMES_KEPT {
        passes.kept.pop_front();
    }
    passes.followed = pass.follows.as_ref().map(|now| now.to).or(told);
    passes.kept.push_back((frame, pass));
}

fn log_frames(world: &mut World) {
    let logged = world.resource::<FrameLog>().logged;
    let settled = world.resource::<FrameSamples>().since(logged).samples;
    let records: Vec<FrameRecord> = settled
        .into_iter()
        .filter_map(|sample| {
            let pass = world.resource::<DrawnPasses>().of(sample.frame)?.clone();
            Some(FrameRecord { sample, pass })
        })
        .collect();
    let mut log = world.resource_mut::<FrameLog>();
    for record in &records {
        log.logged = record.sample.frame;
        let _ = serde_json::to_writer(&mut log.writer, record)
            .map_err(std::io::Error::from)
            .and_then(|()| writeln!(log.writer));
    }
    let _ = log.writer.flush();
}

pub(crate) fn primary_context(world: &mut World) -> Option<egui::Context> {
    let mut contexts = world.query_filtered::<&mut EguiContext, With<PrimaryEguiContext>>();
    let mut context = contexts.single_mut(world).ok()?;
    Some(context.get_mut().clone())
}

/// Where the editor edits the world its views draw: a schedule of its own after `Update`, since
/// an exclusive system sharing a schedule may despawn an entity between another system queueing a
/// command on it and that command landing.
#[derive(bevy::ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Background;

fn setup_camera(mut commands: Commands) {
    commands.spawn((Camera2d, PrimaryEguiContext, EditorCamera));
}

// egui takes up new fonts as a pass begins, so they must be set before the first pass draws text.
fn theme_context(mut contexts: Query<&mut EguiContext, Added<PrimaryEguiContext>>) {
    for mut context in &mut contexts {
        ui::apply(context.get_mut());
        ui::space::keep(context.get_mut(), Spaces::ROOMY);
    }
}

#[derive(Resource)]
pub struct Editor {
    pub user: UserFolder,
    pub settings: EditorSettings,
    pub shapes: &'static LazyLock<SchemaShapes>,
    pub project: Option<Project>,
    pub lock: Option<ProjectLock>,
    pub watcher: Option<FolderWatcher>,
    /// What the game is being closed for, while edits that can't be written keep it open.
    pub(crate) closing: Option<CloseThen>,
    /// What the game is to be closed for once all that was asked of it is done.
    pub(crate) closes_once_done: Option<CloseThen>,
    /// What the line says of a write that fails, while it does.
    write_failure: Option<String>,
    pub frame_rate: bool,
    pub tabs: PageTabs,
    pub visited: VisitedPlaces,
    pub lists: ListPanel,
    pub search: SearchBox,
    pub messages: Messages,
    pub foot: PageFoot,
    /// The page drawn last, which what was typed in it goes with.
    pub shown_page: Option<EditorPage>,
    pub last_refusal: Option<EditRefusal>,
    pub(crate) unseen_acts: Option<UnseenActs>,
    /// The deletions the game has yet to load with.
    pub(crate) unseen_deletions: Vec<UnseenDeletion>,
    /// How many times loads have taken edits back.
    pub(crate) taken_back: u64,
    pub selection: Selected,
    pub form: FormState,
    pub output: OutputLog,
    pub dialogs: Vec<ModalDialog>,
    /// The name being typed on a page.
    pub naming: Option<Naming>,
    /// Text to put on the system clipboard on the next frame.
    pub copied: Option<String>,
    pub start: StartScreen,
    pub scene: Option<Vec<SceneStep>>,
    /// The menu of the window the scene opens, until it is drawn.
    pub opens: Option<WindowMenu>,
    /// The picture of the window the scene waits to take.
    pub shot: Option<scenes::PendingShot>,
    pub clipboard: Option<Clipboard>,
    pub views: EditorViews,
    /// Where the editor's work off the frame is counted.
    pub work: Work,
    /// The work under way as the last frame ended.
    pub under_way: WorkUnderWay,
    pub play: play::PlayTest,
    pub pick: Option<PlacePick>,
    pub busy: crate::busy::Busy,
    /// The files another program holds over the window, where they need reading.
    pub(crate) held: Option<crate::drops::HeldFiles>,
    /// The acts that wait for the ground they read, in order.
    pub(crate) awaiting_ground: VecDeque<AwaitsGround>,
    pub quit: bool,
}

static READING_GROUND: WorkKind = WorkKind::new("Reading the ground", WorkStep::Loading);

/// An act that writes what it reads of a ground, once that is read whole.
pub(crate) struct AwaitsGround {
    pub reading: WorkTask<()>,
    pub act: Box<dyn FnOnce(&mut Editor) + Send + Sync>,
}

/// What the page in front says of itself at its foot while it is worked on.
#[derive(Default)]
pub struct PageFoot {
    pub left: Vec<String>,
    /// The place under the pointer, after the rest of the left side.
    pub place: Option<ShownPlace>,
    pub right: Vec<String>,
}

#[derive(Default)]
pub struct StartScreen {
    /// The game folder being opened, the start page standing aside for it meanwhile.
    pub opening: Option<PathBuf>,
    pub failed: Option<(PathBuf, String)>,
    pub report: Option<(PathBuf, String)>,
    pub watch: Option<FolderWatcher>,
    /// The game just made, which opens on the area it starts in.
    pub made: Option<PathBuf>,
    pub names: Vec<(PathBuf, String)>,
}

#[derive(Clone, Debug)]
pub struct PlacePick {
    pub file: String,
    pub pointer: String,
}

impl Editor {
    pub fn new(user: UserFolder, settings: EditorSettings, work: Work) -> Editor {
        Editor {
            work,
            under_way: WorkUnderWay::default(),
            user,
            shapes: SchemaShapes::load(),
            project: None,
            lock: None,
            watcher: None,
            closing: None,
            closes_once_done: None,
            write_failure: None,
            frame_rate: false,
            tabs: PageTabs::default(),
            visited: VisitedPlaces::default(),
            lists: ListPanel::default(),
            search: SearchBox::default(),
            messages: Messages::default(),
            foot: PageFoot::default(),
            shown_page: None,
            last_refusal: None,
            unseen_acts: None,
            unseen_deletions: Vec::new(),
            taken_back: 0,
            selection: Selected::default(),
            form: FormState::default(),
            output: OutputLog::default(),
            dialogs: Vec::new(),
            naming: None,
            copied: None,
            start: StartScreen::default(),
            scene: None,
            opens: None,
            shot: None,
            clipboard: None,
            views: EditorViews {
                camera: CameraHand::flying_at(settings.fly_speed),
                ..EditorViews::default()
            },
            settings,
            play: PlayTest::default(),
            pick: None,
            busy: Default::default(),
            held: None,
            awaiting_ground: VecDeque::new(),
            quit: false,
        }
    }

    pub(crate) fn open_asked(&mut self, menu: WindowMenu, button: &egui::Response) {
        if self.opens == Some(menu) {
            self.opens = None;
            egui::Popup::open_id(&button.ctx, egui::Popup::default_response_id(button));
        }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.output.say("editor", text);
    }

    pub(crate) fn save_settings(&self) {
        self.user.save_settings(&self.settings);
    }

    pub fn open_folder(&mut self, folder: &Path) {
        // Whatever else reads the folder, such as a play-test's binaries or a later session, may
        // not start from where this one did.
        let folder = match std::path::absolute(folder) {
            Ok(folder) => folder,
            Err(error) => {
                let reason = format!("{}: {error}", folder.display());
                self.start.failed = Some((folder.to_path_buf(), reason.clone()));
                self.say(reason);
                return;
            }
        };
        self.close_project();
        let (root, shapes, work) = (folder.clone(), self.shapes, self.work.clone());
        let history = self.user.history_file(&folder);
        let aside = self.user.aside_dir();
        self.start.opening = Some(folder.clone());
        self.run_busy(
            format!("Opening {}", shell::start::game_name(&folder)),
            move |progress, off| {
                let watcher = FolderWatcher::on(&root, FOLDER_QUIET);
                let opened =
                    Project::open((&root, &aside), (shapes, work), progress, off).map(|project| {
                        let history = HistoryRead::of(history, &root, &project.files);
                        (project, history)
                    });
                (opened, watcher)
            },
            move |editor, (opened, watcher)| editor.opened(&folder, opened, watcher),
        );
    }

    fn opened(
        &mut self,
        folder: &Path,
        opened: Result<(Project, HistoryRead), String>,
        watcher: FolderWatcher,
    ) {
        self.start.opening = None;
        match opened {
            Ok((project, _)) if project.content.is_none() => {
                self.say_opened(folder, &project);
                self.settings.opened(folder);
                self.save_settings();
                self.start.failed = None;
                self.start.report = project
                    .report
                    .as_ref()
                    .map(|report| (folder.to_path_buf(), report.to_string()));
                self.start.watch = Some(watcher);
            }
            Ok((project, history)) => timeline::time("editor: project entered", || {
                self.enter(project, history, folder, watcher)
            }),
            Err(reason) => {
                self.start.failed = Some((folder.to_path_buf(), reason.clone()));
                self.say(reason);
            }
        }
    }

    fn enter(
        &mut self,
        mut project: Project,
        history: HistoryRead,
        folder: &Path,
        watcher: FolderWatcher,
    ) {
        let lock = match ProjectLock::take(&self.user, folder) {
            Ok(lock) => Some(lock),
            Err(reason) => {
                project.read_only = Some(reason.clone());
                self.say(format!("Read-only: {reason}"));
                None
            }
        };
        // Only the editor that holds the game keeps its history.
        if lock.is_some()
            && let Some(broken) = project.take_history(history)
        {
            let kept = set_aside(&broken).map_or_else(String::new, |aside| {
                format!("; it is kept in {}", shell::pretty_path(&aside))
            });
            self.warn(format!(
                "What was done before to this game didn't read, so it can't be undone{kept}"
            ));
        }
        self.say_opened(folder, &project);
        self.settings.opened(folder);
        self.save_settings();
        if lock.is_some() {
            project.keep_models(KeptModels::at(self.user.models_dir(folder)));
            match LentModels::at(self.user.lent_dir(folder), FOLDER_QUIET) {
                Ok(lent) => project.lent_models = Some(lent),
                Err(error) => self.say(format!("No file of clips can be lent: {error}")),
            }
        }
        self.lock = lock;
        self.watcher = Some(watcher);
        self.search = SearchBox::default();
        self.lists = ListPanel::default();
        self.selection = Selected::default();
        self.form = FormState::default();
        self.views = EditorViews::default();
        self.start.failed = None;
        self.start.report = None;
        self.start.watch = None;
        self.project = Some(project);
        self.reopen_pages();
        if let Some(scene) = self.scene.take() {
            scenes::open(self, &scene);
        }
    }

    fn say_opened(&mut self, folder: &Path, project: &Project) {
        match (&project.report, project.last_load) {
            (Some(_), Some(_)) => self.say(format!(
                "Opened {} without what has problems: Problems lists it",
                folder.display()
            )),
            (Some(report), None) => self.say(format!(
                "{} did not load: {} errors",
                folder.display(),
                report.errors.len()
            )),
            (None, Some(took)) => {
                let usages = project.last_usages.map_or(0, |d| d.as_millis());
                self.say(format!(
                    "Opened {} in {} ms (load), {usages} ms (usages) alongside",
                    folder.display(),
                    took.as_millis()
                ));
            }
            _ => {}
        }
    }

    /// Closes the open game once everything done to it is on disk, or can't be for now.
    pub fn close_project(&mut self) {
        self.when_told(CLOSING, |editor| {
            editor.when_written(CLOSING, |editor| {
                editor.tell_kept_nodes(CLOSING, Editor::let_go)
            });
        });
    }

    fn let_go(&mut self) {
        self.save_settings();
        self.play.running = None;
        self.views.close();
        self.watcher = None;
        if let Some(project) = self.project.take() {
            if let Some(refusal) = project.unwritten() {
                self.say(format!(
                    "Closed without what couldn't be saved: {}: {}",
                    title_of_file(&refusal.file),
                    refusal.reason
                ));
            }
            pools::drop_in_background(project);
        }
        self.lock = None;
        self.closing = None;
        self.closes_once_done = None;
        self.write_failure = None;
        self.tabs = PageTabs::default();
        self.visited = VisitedPlaces::default();
        self.messages = Messages::default();
        self.unseen_acts = None;
        self.unseen_deletions.clear();
    }

    /// Applies `edit`, telling on the line why it was refused where it was.
    pub fn apply(&mut self, edit: ContentEdit) -> bool {
        self.apply_from(edit, self.viewpoint())
    }

    /// Applies `edit`, made in the view of the scene at `bundle`, as [`Editor::apply`] does. Going
    /// back over it leads there, whichever page is in front by now.
    pub(crate) fn apply_in(&mut self, bundle: &str, edit: ContentEdit) -> bool {
        self.apply_from(edit, self.viewpoint_in(bundle))
    }

    fn apply_from(&mut self, edit: ContentEdit, viewpoint: EditViewpoint) -> bool {
        let label = edit.label.clone();
        let applied = self.try_apply_from(edit, viewpoint);
        if let Err(reason) = &applied {
            self.warn(format!("{label}: refused · {reason}"));
        }
        applied.is_ok()
    }

    /// Applies `edit`, or gives why it was refused, for its caller to tell. One made while the
    /// editor waits on something is applied once that is done. One whose check reads more than a
    /// frame can afford is applied unchecked: the load after it takes it back, and says so, when
    /// the folder doesn't load with it.
    pub fn try_apply(&mut self, edit: ContentEdit) -> Result<(), String> {
        self.try_apply_from(edit, self.viewpoint())
    }

    fn try_apply_from(
        &mut self,
        edit: ContentEdit,
        viewpoint: EditViewpoint,
    ) -> Result<(), String> {
        if self.busy.is_busy() {
            self.when_idle(edit.label.clone(), move |editor| {
                editor.apply_from(edit, viewpoint);
            });
            return Ok(());
        }
        if self.project.is_none() {
            return Err("no folder is open".to_owned());
        }
        self.make(edit, viewpoint)
            .map_err(|refusal| self.refused(&refusal))
    }

    /// Where an edit made now is made from.
    pub(crate) fn viewpoint(&self) -> EditViewpoint {
        EditViewpoint {
            page: self.tabs.in_front().cloned(),
            selection: RowSelection::clone(&self.selection),
            camera: self.views.camera_state(),
        }
    }

    /// Where an edit made now in the view of the scene at `bundle` is made from.
    fn viewpoint_in(&self, bundle: &str) -> EditViewpoint {
        if self.tabs.in_front().and_then(EditorPage::scene) == Some(bundle) {
            return self.viewpoint();
        }
        let (page, selection) = match self.tabs.showing_scene(bundle) {
            Some((page, selection)) => (Some(page.clone()), selection.clone()),
            None => {
                let files = self.project.as_ref().map(|project| &project.files);
                let page = files.and_then(|files| EditorPage::of_file(files, bundle));
                (page, RowSelection::default())
            }
        };
        EditViewpoint {
            page,
            selection,
            camera: self.views.area.camera_in(bundle),
        }
    }

    /// Makes `edit` in the open folder here and now, or gives what refuses it. Going back over it
    /// leads to `viewpoint`.
    pub(crate) fn make(
        &mut self,
        edit: ContentEdit,
        viewpoint: EditViewpoint,
    ) -> Result<(), Box<EditRefusal>> {
        self.follow_scenes();
        let Some(project) = &mut self.project else {
            return Ok(());
        };
        let Some(prepared) = project.prepare(edit)? else {
            return Ok(());
        };
        let checked = if prepared.checks_on_the_frame() {
            prepared.check()
        } else {
            prepared.unchecked()
        };
        if let Some(refusal) = checked.refusal() {
            return Err(refusal);
        }
        let acts = UnseenActs::with(self.unseen_acts.take(), project, &checked);
        project.commit(checked, viewpoint)?;
        self.unseen_acts = Some(acts);
        self.drop_told_acts();
        self.follow_scenes();
        self.form.went_through();
        Ok(())
    }

    /// Keeps `refusal` at the place it names. Gives why.
    fn refused(&mut self, refusal: &EditRefusal) -> String {
        self.last_refusal = Some(refusal.clone());
        self.drop_told_acts();
        let mut said = refusal.problem.to_string();
        if let Some(project) = &self.project {
            said = crate::findings::in_names(project, &said);
        }
        if !refusal.pointer.is_empty() {
            let errors = &mut self.form.errors;
            errors.insert(refusal.pointer.clone(), said.clone());
        }
        said
    }

    /// Takes the last step back. A stroke still being made or laid is the last there is: it ends
    /// there, and is taken back once it is written.
    pub fn undo(&mut self) {
        if !self.views.area.take_back_laid_last() {
            self.take_back_step();
        }
    }

    /// Takes the last step back, whatever is still being laid.
    pub(crate) fn take_back_step(&mut self) {
        self.revisit(UNDO);
    }

    /// Takes the last step back for an act that puts another in its place, which leads to where
    /// that one was made instead.
    pub(crate) fn undo_for_another(&mut self) {
        self.revisit(UNDO);
        self.form.landing.leave();
    }

    /// Makes again the step taken back last. There is none after a stroke still being made or laid,
    /// but where that is itself to be taken back, it stays.
    pub fn redo(&mut self) {
        if self.views.area.keep_laid_last() {
            return;
        }
        self.revisit(Travel {
            may: |project| project.history.applied() < project.history.steps().len(),
            go: Project::redo,
            cannot: "What was undone last can't be done again: what it changed isn't as it was",
        });
    }

    /// Goes to where `applied` was made, the pages about what it moved going along.
    pub fn return_to(&mut self, applied: AppliedStep) {
        self.follow_scenes();
        for moves in &applied.moves {
            crate::moves::follow(self, moves);
        }
        self.close_gone_pages();
        self.show_where_made(&applied);
        self.select(applied.viewpoint.selection);
        self.views.restore_camera(applied.viewpoint.camera);
        self.show_in_front(applied.changed);
    }

    /// Opens the page `applied` was made on. Where that is gone, or was there only to make
    /// something, opens the page of what `applied` changed, unless the one in front shows some of
    /// it.
    fn show_where_made(&mut self, applied: &AppliedStep) {
        let Some(files) = self.project.as_ref().map(|project| project.files.clone()) else {
            return;
        };
        let made_on = applied.viewpoint.page.as_ref();
        if let Some(page) = made_on.filter(|page| page.stands(&files) && !page.makes_a_thing()) {
            if self.tabs.in_front() != Some(page) {
                self.open_page(page.clone());
            }
            return;
        }
        let front = self.tabs.in_front();
        if front.is_some_and(|page| applied.touched.iter().any(|file| page.shows(file))) {
            return;
        }
        let selected = &applied.viewpoint.selection;
        let together = selected.keys.len() > 1
            && (selected.keys.iter()).all(|key| applied.touched.contains(key));
        let page = if together {
            Some(EditorPage::Rows {
                table: selected.table.clone(),
                keys: selected.keys.clone(),
            })
        } else {
            let picked = (selected.keys.iter()).filter(|key| applied.touched.contains(key));
            let mut touched = picked.chain(&applied.touched);
            touched.find_map(|file| EditorPage::of_file(&files, file))
        };
        if let Some(page) = page.filter(|page| page.stands(&files)) {
            self.open_page(page);
        }
    }

    fn revisit(&mut self, travel: Travel) {
        let Some(project) = self
            .project
            .as_mut()
            .filter(|project| (travel.may)(project))
        else {
            return;
        };
        match (travel.go)(project) {
            Some(applied) => {
                self.unseen_acts = None;
                self.drop_told_acts();
                self.return_to(applied);
            }
            None => self.warn(travel.cannot),
        }
    }

    pub(crate) fn open_media(&mut self, path: &str) {
        self.open_page(EditorPage::Asset {
            path: path.to_owned(),
        });
        crate::lists::reveal(self, path);
    }

    pub fn open_path(&mut self, path: &str) {
        if let Some(table) = engine::core::content::table_of(path) {
            let table = table.to_owned();
            self.open_row(&table, path);
        }
    }

    pub fn open_row(&mut self, table: &str, key: &str) {
        if let Some(place) = self
            .project
            .as_ref()
            .and_then(|p| rules::place(p, table, key))
        {
            self.open_at(&place, false);
            return;
        }
        self.open_page(EditorPage::for_row(table, key));
        self.select(RowSelection::row(table, key));
    }

    /// The content file at `path` as the game reads it, as the editor holds it now; `None` without
    /// a project.
    pub fn read<Row: ContentFile>(&self, path: &str) -> Option<Result<Arc<Row>, Arc<Unreadable>>> {
        Some(self.project.as_ref()?.read::<Row>(path))
    }

    /// The content file at `path` as far as it stands, for what shows it while it lacks a value:
    /// `None` where it doesn't read at all.
    pub fn read_so_far<Row: ContentFile>(&self, path: &str) -> Option<Arc<Row>> {
        self.project.as_ref()?.read_so_far::<Row>(path)
    }

    /// What reads the project's files as they stand now; `None` without a project.
    pub fn reader(&self) -> Option<Arc<FolderReader>> {
        Some(self.project.as_ref()?.reader())
    }

    /// Writes `row` as the content file at `path`, as one History step labelled `label`.
    pub fn write_content<Row: ContentFile>(&mut self, label: &str, path: &str, row: &Row) -> bool {
        self.write_content_as(ContentEdit::new(label), path, row)
    }

    /// Writes the fields of `area`, the one at `path`, as a step labelled `label`, its parts left as
    /// they stand.
    pub(crate) fn write_area_fields(
        &mut self,
        label: &str,
        path: &str,
        area: Arc<AreaDef>,
    ) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        let mut edit = ContentEdit::new(label);
        if let Err(reason) = edit.write_area_fields(project, path, area) {
            self.warn(format!("{label}: {reason}"));
            return false;
        }
        self.apply(edit)
    }

    /// Writes `row` as the content file at `path` as part of `edit`, merging or amending as it
    /// says.
    pub(crate) fn write_content_as<Row: ContentFile>(
        &mut self,
        mut edit: ContentEdit,
        path: &str,
        row: &Row,
    ) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        if let Err(reason) = edit.write_content(project, path, row) {
            self.warn(format!("{}: {reason}", edit.label));
            return false;
        }
        self.apply(edit)
    }

    /// Writes the content file at `path` as `change` leaves it, as part of `edit`. Writes nothing
    /// when `change` refuses, which is told to the designer, or leaves the file as it was.
    pub fn change<Row: ContentFile + Clone>(
        &mut self,
        edit: ContentEdit,
        path: &str,
        change: impl FnOnce(&mut Row) -> Result<(), String>,
    ) -> bool {
        let label = edit.label.clone();
        self.try_change(edit, path, change)
            .unwrap_or_else(|reason| {
                self.warn(format!("{label}: refused · {reason}"));
                false
            })
    }

    /// [`Editor::change`], or why it was refused, for its caller to tell.
    pub(crate) fn try_change<Row: ContentFile + Clone>(
        &mut self,
        mut edit: ContentEdit,
        path: &str,
        change: impl FnOnce(&mut Row) -> Result<(), String>,
    ) -> Result<bool, String> {
        let Some(row) = self.read_so_far::<Row>(path) else {
            return Ok(false);
        };
        let mut changed = (*row).clone();
        change(&mut changed)?;
        let reader = self.reader();
        // As text, since JSON objects compare equal in any order and an order is a change too.
        let unchanged = reader.is_some_and(|reader| {
            let text = |row: &Row| Some(reader.to_json(row).ok()?.to_string());
            matches!((text(&changed), text(&row)), (Some(now), Some(before)) if now == before)
        });
        if unchanged {
            return Ok(false);
        }
        let Some(project) = &self.project else {
            return Ok(false);
        };
        edit.write_changed(project, path, &changed)?;
        self.try_apply(edit)?;
        Ok(true)
    }

    /// The fields of the content file at `path`, laid over what is under them, as raw JSON: for
    /// the forms that walk a file by its type's schema, which know no field by name. Code that
    /// names a field reads the file as its type with `read`.
    pub fn fields_json(&self, path: &str) -> Option<Value> {
        let fields = self.project.as_ref()?.laid_json(path)?;
        Some(Arc::unwrap_or_clone(fields))
    }

    pub fn thumb(&mut self, ctx: &egui::Context, path: &str) -> Option<Thumbnail> {
        let project = self.project.as_ref()?;
        self.form.thumbnails.image(ctx, &project.files, path)
    }

    /// The picture at `path`, decoded while one of the frame's `decodes` is left: none until
    /// then, with a frame asked for to decode it in.
    pub(crate) fn thumb_within(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        decodes: &mut u32,
    ) -> Option<Thumbnail> {
        let project = self.project.as_ref()?;
        self.form
            .thumbnails
            .image_within(ctx, &project.files, path, decodes)
    }

    pub fn loaded(&self) -> Option<Content> {
        self.project
            .as_ref()
            .and_then(|project| project.content.clone())
    }

    /// The game as last loaded, with the ground stages stand on.
    pub fn staged(&self) -> Option<Content> {
        self.project.as_ref().and_then(Project::staged)
    }

    /// Shows a form owned by `key` of `table` against the schema `root`, then carries out the
    /// actions its fields raised; nothing is shown without a project.
    pub(crate) fn with_form<R>(
        &mut self,
        table: &str,
        key: Option<&str>,
        root: &Value,
        show: impl FnOnce(&mut FormCx) -> R,
    ) -> Option<R> {
        let mut actions = Vec::new();
        let shown = {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = self;
            let project = project.as_ref()?;
            let mut cx = FormCx::new(project, root, shapes, form, &mut actions).editing(table, key);
            show(&mut cx)
        };
        for action in actions {
            row_form::act(self, action, table, key.unwrap_or_default());
        }
        Some(shown)
    }

    /// Has `act`, which writes what it reads of `ground` under `spots`, done once all of that is at
    /// hand to its finest: at once where it is, else after a read of it beside the frames.
    pub fn once_known(
        &mut self,
        ground: &Heightfield,
        spots: &[Pos<Meters>],
        act: impl FnOnce(&mut Editor) + Send + Sync + 'static,
    ) {
        let reads = ground.at_hand();
        let known = spots.iter().all(|&at| reads.knows(at, FINEST_STEP));
        if known && self.awaiting_ground.is_empty() {
            return act(self);
        }
        let (ground, spots) = (ground.clone(), spots.to_vec());
        let reading = off_frame(move |off| {
            for at in spots {
                ground.whole(off).height_at(at);
            }
        });
        self.awaiting_ground.push_back(AwaitsGround {
            reading: self.work.spawn(&READING_GROUND, reading),
            act: Box::new(act),
        });
    }

    /// Whether something asked of the game is still to be done: a stroke to be laid, or an act that waits
    /// for its nodes to be told apart or for the ground under it.
    pub(crate) fn has_asked(&self) -> bool {
        let project = self.project.as_ref();
        project.is_some_and(|project| project.scene_places.has_asked())
            || !self.awaiting_ground.is_empty()
            || self.views.area.lays()
    }

    fn poll_ground(&mut self) {
        while let Some(awaits) =
            (self.awaiting_ground).pop_front_if(|first| first.reading.is_finished())
        {
            (awaits.act)(self);
        }
    }

    /// Takes in a load that finished, and says why it took back an edit, before any step the editor
    /// waits on goes on from there.
    pub fn poll_project(&mut self) {
        if let Some(project) = &mut self.project {
            project.poll();
            self.tell_of_load();
            self.follow_scenes();
            self.do_asked();
        }
        if let Some(project) = &mut self.project {
            project.poll_bringing();
        }
    }

    /// Has the game the views draw be brought to the files as this frame leaves them, and hold the
    /// scenes the views show, once they are drawn, what was laid in one no longer shown laid whole.
    pub fn follow_files(&mut self) {
        views::area::lay_out_of_sight(self);
        shell::close_once_done(self);
        let scenes = views::area::scenes_shown(self);
        if let Some(project) = &mut self.project {
            project.show_scenes(scenes);
            project.poll_bringing();
        }
    }

    /// Tells what the last load found of the acts it loaded with: why one was taken back, and what
    /// they left wrong with other things, and of what in the folder no copy can be kept.
    pub fn tell_of_load(&mut self) {
        let unheld = self.project.as_mut().and_then(Project::take_clips_unheld);
        if let Some(unheld) = unheld {
            self.warn(unheld);
        }
        self.take_refused();
        self.tell_left_wrong();
    }

    /// Says why loads took back edits, where they did.
    fn take_refused(&mut self) {
        while let Some(refused) = self.project.as_mut().and_then(Project::take_refused) {
            self.taken_back += 1;
            if let Some(step) = refused.judged_alone() {
                deletion::refused(self, &refused, step);
            } else {
                self.tell_refused(&refused);
            }
        }
        if (self.project.as_ref()).is_none_or(|project| !project.loading()) {
            deletion::loaded(self);
        }
    }

    fn tell_refused(&mut self, refused: &RefusedEdit) {
        self.follow_scenes();
        if let Some(selected) = refused.selected()
            && self.selection.parts.is_empty()
            && self.selection.keys == selected.keys
        {
            self.select(selected.clone());
        }
        let project = self.project.as_ref();
        for moves in project.map_or_else(Vec::new, |project| refused.moves(project)) {
            crate::moves::follow(self, &moves);
        }
        let reason = self.refused(&refused.refusal);
        let revision = (self.project.as_ref()).map_or(0, |project| project.files.revision());
        self.form.took_back(&refused.refusal.pointer, revision);
        crate::import::sheet::refused(self, &refused.label, &reason);
        if !self.form.refuse_made(&refused.label, &reason, revision)
            && !crate::views::body::refused(self, &refused.label, &reason)
        {
            self.warn(format!("{}: refused · {reason}", refused.label));
        }
    }

    fn poll_outside(&mut self) {
        if self.project.is_none()
            && let Some(watch) = &mut self.start.watch
            && watch.poll().is_some()
            && let Some((folder, _)) = self.start.report.clone()
        {
            self.open_folder(&folder);
            return;
        }
        let Some(project) = &mut self.project else {
            return;
        };
        let looked_over = project.take_looked_over();
        if !looked_over.is_empty() {
            crate::import::returning::came_back(self, &looked_over);
            return;
        }
        crate::import::elsewhere::take_lent(self);
        let Some(project) = &mut self.project else {
            return;
        };
        // What the editor is writing would read as changed by another.
        if project.writing() {
            return;
        }
        let found = project
            .finds_disk_changed()
            .then(|| FolderChange::Files(Vec::new()));
        let changed = self.watcher.as_mut().and_then(FolderWatcher::poll);
        let changed = changed.and_then(|changed| project.unknown_of(changed));
        let Some(changed) = changed.or(found) else {
            return;
        };
        self.when_written("Reading changes on disk", move |editor| {
            let Some(project) = &mut editor.project else {
                return;
            };
            let reading = project.reading_disk(changed);
            editor.run_busy(
                "Reading changes on disk",
                move |progress, _| reading.read(progress),
                |editor, read| editor.take_outside(read),
            );
        });
    }

    /// Takes in what changed on disk, then once the folder loads again tells what that broke.
    fn take_outside(&mut self, read: project::DiskRead) {
        self.follow_scenes();
        let Some(project) = &mut self.project else {
            return;
        };
        let first = |project: &Project| project.history.steps().first().map(|step| step.version);
        let before = first(project);
        let taken = project.take_outside(read);
        if taken.is_empty() {
            return;
        }
        let forgot = before.is_some() && first(project) != before;
        self.when_settled("Loading the changed files", move |editor| {
            editor.reloaded_outside(&taken, forgot);
        });
    }

    /// Tells what taking in the files `taken` from disk broke: the game, which no longer loads, or
    /// the way back over steps that were let go of, where it `forgot` some.
    fn reloaded_outside(&mut self, taken: &[String], forgot: bool) {
        let things: BTreeSet<&str> = taken
            .iter()
            .map(|file| content_of(file).map_or(file.as_str(), |(_, key)| key))
            .collect();
        let changed = match things.first() {
            Some(thing) if things.len() == 1 => {
                format!("{} was changed by another program", self.name_of(thing))
            }
            _ => format!("{} files were changed by another program", taken.len()),
        };
        let Some(project) = &mut self.project else {
            return;
        };
        project.reloaded_outside(taken.len());
        let moved = project.moved_outside.clone();
        if project.loads() {
            if forgot {
                let lost = "what was done to it before can't be undone any more";
                self.warn(format!("{changed} · {lost}"));
            }
        } else if !moved.is_empty() && !project.broken_on_disk() {
            for step in &moved {
                self.output.say(
                    "editor",
                    format!(
                        "{} reference{} name{} {}, which another program moved",
                        step.references,
                        words::plural(step.references),
                        if step.references == 1 { "s" } else { "" },
                        title_of_file(&step.from)
                    ),
                );
            }
            let text = crate::moves::moved_outside_summary(&moved, &project.files.index());
            let actions = vec![MessageAction::PointThere, MessageAction::ShowProblems];
            self.tell_standing(text, actions);
        } else {
            self.tell_standing(
                format!("{changed}, and the game no longer loads"),
                vec![MessageAction::ShowProblems],
            );
        }
        crate::import::returning::came_back(self, taken);
    }

    /// Says on the line why the edits can't be written, for as long as they can't.
    pub fn tell_write_failure(&mut self) {
        let refusal = self.project.as_ref().and_then(Project::not_written);
        let said = refusal.map(|refusal| {
            format!(
                "Can't save {}: {} · trying again",
                title_of_file(&refusal.file),
                refusal.reason
            )
        });
        if said == self.write_failure {
            return;
        }
        if let Some(over) = std::mem::replace(&mut self.write_failure, said.clone()) {
            self.messages.withdraw(&over);
        }
        if let Some(said) = said {
            self.tell_standing(said, Vec::new());
        }
    }
}

/// A way through the steps of the history.
struct Travel {
    /// Whether there is a step that way.
    may: fn(&Project) -> bool,
    go: fn(&mut Project) -> Option<AppliedStep>,
    cannot: &'static str,
}

const UNDO: Travel = Travel {
    may: |project| project.history.applied() > 0,
    go: Project::undo,
    cannot: "What was done last can't be undone any more: what it changed isn't as it left it",
};

fn editor_ui(world: &mut World) {
    let Some(ctx) = primary_context(world) else {
        return;
    };
    let (pass_asked, spots) = world
        .get_resource::<crate::probe::Probed>()
        .map(|probed| (probed.pass_asked, probed.spots.clone()))
        .unwrap_or_default();
    shown::begin(&ctx, pass_asked, spots);
    let (ui_ms, tab, camera) = world.resource_scope(|world, mut editor: Mut<Editor>| {
        let started = Instant::now();
        editor.under_way = world.resource::<WorkUnderWay>().clone();
        shell::show(&mut editor, &ctx);
        editor.follow_files();
        stage_cards(world, &mut editor, &ctx);
        if editor.frame_rate {
            frame_rate::show_meter(
                &ctx,
                world.resource::<FrameRates>(),
                egui::Order::Foreground,
                egui::Align2::RIGHT_BOTTOM,
                egui::vec2(-FRAME_RATE_MARGIN, -FRAME_RATE_MARGIN),
            );
        }
        let ui_ms = started.elapsed().as_secs_f32() * 1000.0;
        (
            ui_ms,
            crate::tabs::page_in_front(&editor).map(|tab| tab.title()),
            editor
                .views
                .area
                .camera_state()
                .map(|state| state.camera.distance),
        )
    });
    world.insert_resource(PassTimes {
        ui_ms: Millis(ui_ms),
        tab,
        camera,
    });
    if world.resource::<Editor>().quit {
        world.write_message(bevy::app::AppExit::Success);
    }
}

/// Closes the editor once everything done to the game is on disk, for a window asked to close.
fn close_when_asked(mut asked: MessageReader<WindowCloseRequested>, mut editor: ResMut<Editor>) {
    if asked.read().count() > 0 {
        shell::request_close(&mut editor, CloseThen::Quit);
    }
}

/// Puts the cards the previews painted this pass on the game's card stage, under the lamp the
/// project's settings hang.
fn stage_cards(world: &mut World, editor: &mut Editor, ctx: &egui::Context) {
    let staged = std::mem::take(&mut editor.form.staged);
    let Some(content) = editor.loaded() else {
        return;
    };
    world.insert_resource(content.built::<systems::GameSettings>().cards);
    for (card, onto) in staged {
        card_stage::stage(world, ctx, card, onto);
    }
}

/// The editor's window and views are shown as its video settings ask.
fn show_video(editor: Res<Editor>, mut video: ResMut<VideoPreferences>) {
    video.set_if_neq(editor.settings.video);
}

fn background(world: &mut World) {
    world.resource_scope(|world, mut editor: Mut<Editor>| {
        editor.poll_project();
        editor.poll_ground();
        editor.poll_busy();
        // What the editor waits on may still change the files, so the disk is not looked at
        // meanwhile.
        if !editor.busy.is_busy() {
            editor.poll_outside();
        }
        editor.tell_write_failure();
        play::poll(&mut editor);
        views::sync(&mut editor, world);
    });
}

pub fn content_version() -> &'static str {
    VERSION.get_or_init(|| systems::registry().version().0)
}

/// [`content_version`] once it is worked out, which the first ask sets going: it hashes the shape
/// of everything a game can hold.
pub(crate) fn content_version_at_hand(work: &Work, ctx: &egui::Context) -> Option<&'static str> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if VERSION.get().is_none() && !ASKED.swap(true, Ordering::Relaxed) {
        let ctx = ctx.clone();
        let made = async move {
            content_version();
            ctx.request_repaint();
        };
        work.spawn(&READING_VERSION, made).detach();
    }
    VERSION.get().map(String::as_str)
}

static VERSION: OnceLock<String> = OnceLock::new();
static READING_VERSION: WorkKind =
    WorkKind::new("Reading the content version", WorkStep::Preparing);
