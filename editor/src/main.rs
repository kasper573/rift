use std::net::SocketAddr;
use std::path::PathBuf;

use bevy::app::TaskPoolPlugin;
use bevy::prelude::*;
use bevy::window::{PresentMode, WindowResolution};
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use editor::app::{EditorLaunch, EditorPlugin};
use editor::scenes::SceneStep;
use engine::core::assets::SyncedAssetReader;
use engine::core::audio::playback::SfxPlugin;
use engine::core::audio::soundscape::SoundscapePlugin;
use engine::core::babble::BabblePlugin;
use engine::core::jobs;
use engine::core::math::Rng;
use engine::core::render::world::WorldScenePlugin;
use engine::core::stage::StagePlugin;
use engine::core::text::StyledTextPlugin;
use engine::core::timeline;
use engine::core::vfx::render::VfxRenderPlugin;
use engine::core::work::Work;
use engine::systems::actor::mirror::MirrorPlugin;
use engine::systems::actor::portrait::PortraitPlugin;
use engine::systems::area::scenery::SceneryPlugin;
use engine::systems::budgets::VideoBudgetPlugin;
use engine::systems::launch;
use strum::VariantNames;

/// The Rift editor.
#[derive(Parser)]
struct Options {
    /// Opens this game folder right away.
    folder: Option<PathBuf>,
    #[arg(long, value_name = "JSON", long_help = scene_help())]
    scene: Option<String>,
    /// Keeps settings, undo histories and import records here instead of in the user's folder.
    #[arg(long, value_name = "PATH")]
    user_folder: Option<PathBuf>,
    /// Writes a line of JSON per frame: how long it took, the active tab, what the world holds and
    /// how its scenery stands.
    #[arg(long, value_name = "PATH")]
    frame_log: Option<PathBuf>,
    /// Plays games on the game server and client in this folder instead of those beside the editor.
    #[arg(long, value_name = "PATH")]
    binaries: Option<PathBuf>,
    /// Shows how many frames are drawn a second.
    #[arg(long)]
    frame_rate: bool,
    /// Answers the probe's driver listening at this address, as a client's probe does.
    #[arg(long, value_name = "ADDRESS")]
    probe: Option<SocketAddr>,
    /// Prints the build and exits.
    #[arg(long)]
    build_info: bool,
}

service::windowed_allocator!();

fn main() -> AppExit {
    timeline::start();
    let options = Options::parse();
    if options.build_info {
        println!("{}", launch::build_info_line());
        return AppExit::Success;
    }
    let scene = options.scene.map(|json| {
        serde_json::from_str(&json).unwrap_or_else(|error| {
            Options::command()
                .error(ErrorKind::ValueValidation, format!("--scene: {error}"))
                .exit()
        })
    });
    let launch = EditorLaunch {
        folder: options.folder,
        scene,
        user: options.user_folder,
        frame_log: options.frame_log,
        binaries: options.binaries,
        frame_rate: options.frame_rate,
        probe: options.probe,
    };
    // The threads are shared out before the editor starts on its folder, which works on them.
    let task_pool_options = jobs::view_threads(FRAME_WORKERS);
    let work = Work::default();
    let editor = launch.editor(work.clone());
    let files = SyncedAssetReader::default();
    let mut app = App::new();
    if launch.probe.is_some() || launch.frame_log.is_some() {
        engine::systems::probe::time_systems(&mut app);
    }
    app.insert_resource(files.clone())
        .insert_resource(Rng::from_entropy())
        .insert_resource(work)
        .insert_resource(editor);
    files.register(&mut app);
    app.add_plugins(
        DefaultPlugins
            .set(bevy::log::LogPlugin {
                filter: format!("{},symphonia=warn", bevy::log::DEFAULT_FILTER),
                custom_layer: engine::systems::probe::timing_layer,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "Rift editor".to_owned(),
                    resolution: WindowResolution::new(1600, 1000),
                    present_mode: PresentMode::AutoNoVsync,
                    ..default()
                }),
                // The editor closes once everything done to the game is on disk.
                close_when_requested: false,
                ..default()
            })
            .set(ImagePlugin::default_nearest())
            .set(TaskPoolPlugin { task_pool_options }),
    )
    .add_plugins(engine::core::render::HardwareAdapterPlugin)
    .add_plugins((SfxPlugin, SoundscapePlugin, StyledTextPlugin, BabblePlugin))
    .add_plugins((WorldScenePlugin, VfxRenderPlugin, SceneryPlugin))
    .add_plugins((StagePlugin, PortraitPlugin, MirrorPlugin))
    .add_plugins(VideoBudgetPlugin(editor::budget::editor))
    .add_plugins(engine::systems::area::practice::hold_tiles)
    .add_plugins(EditorPlugin { launch })
    .add_plugins(jobs::FramesOnOneThread);
    jobs::run(&mut app)
}

/// How many workers at most run the parallel passes within a frame's systems. The editor's frame
/// is its interface and a view of a world at rest, where waking one more worker costs a pass more
/// than the worker takes off it. What takes long is worked off the frame, on the pools kept for
/// that.
const FRAME_WORKERS: usize = 4;

fn scene_help() -> String {
    format!(
        "Opens the folder on a state, for recordings and tests: a JSON array of steps, each an object \
         keyed by its step name, e.g. [{{\"area\":\"island\"}},{{\"body\":{{\"open\":\"biped.body\"}}}}]. \
         The steps: {}. A step that opens a view, as body does, takes that view's own steps.",
        SceneStep::VARIANTS.join(", ")
    )
}
