//! A picture of a game's own area with its models standing in it and its props playing their vfx,
//! drawn off screen by the world's own camera and lights, to compare how the game looks against a
//! reference picture.
//!
//! The shot names its area, the lens the picture is taken through, its eye and target set above the
//! ground beneath them, and each body standing on the ground in it: its model, where it stands, the
//! spot it faces, the items in its hands, and the moment it holds of its stance's idle or of another
//! clip it plays; the camera may follow one of them, as it follows a player's own. A shot may stand
//! at an hour of the day, and film the day turning from it: a picture a frame into the folder `out`
//! names, `0000.png` on. It may hold the area's weather at a spell of its weather, part way through
//! it, with its clouds drifted for a while and lightning striking at a frame; be drawn at any video
//! settings; and arrive: stand the area for one lens, jump to its own, and film every frame as the
//! area stands anew.
//!
//! Every draw of chance on the client's side is seeded by the shot, and time stands still while the
//! area loads and then steps a frame at a time, so the same shot draws the same picture twice.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::camera::RenderTarget;
use bevy::diagnostic::FrameCount;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::gpu_readback::{ReadbackComplete, ReadbackOnce};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::render::renderer::RenderAdapterInfo;
use bevy::time::TimeUpdateStrategy;
use engine::core::audio::playback::Listener;
use engine::core::content::Content;
use engine::core::ground::Heightfield;
use engine::core::jobs::{self, Handoff};
use engine::core::math::{Pos, Rng};
use engine::core::os::Profile;
use engine::core::render::camera::{self, Zoom};
use engine::core::render::origin::{self, RenderOrigin};
use engine::core::render::sample::FrameSamplingPlugin;
use engine::core::render::video::{Quality, VideoPreferences};
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::clouds::CloudDrift;
use engine::core::render::world::gpu::clearing::{Clearing, ClearingAim};
use engine::core::render::world::gpu::upload::Unwatched;
use engine::core::render::world::sky::Daylight;
use engine::core::render::{CameraFocus, CameraRig, Look, ShownStoreys};
use engine::core::time::{ServerClock, UnixMillis, real_uptime};
use engine::core::units::{DayHours, Degrees, HourOfDay, Meters, Radians, Seconds, StoreyPos};
use engine::core::vfx::render::VfxRenderPlugin;
use engine::core::work::wait_for;
use engine::systems::GameSettings;
use engine::systems::actor::BodyDef;
use engine::systems::actor::skeleton::ClipName;
use engine::systems::area::rain::{RainField, Shelter};
use engine::systems::area::render::{covers_reach, view_reach};
use engine::systems::area::scenery::{self, CloudShade, Eyes, SceneryPlugin, Sight};
use engine::systems::area::sky::{self, Sky};
use engine::systems::area::{self, Area, AreaDef, AreaId, Kept, Pictured, Weather, rain};
use serde::{Deserialize, Serialize};

use body::{Body, Posed};

mod body;
pub mod vfx;

/// How far around the target the scenery stands, in times the eye's distance from it: as far as a
/// lens looking down at the target takes in, and the haze beyond; but never farther than the game
/// stands it round a player at the shot's video settings, past which the far field shows it.
const SCENERY_REACH: f32 = 4.0;

/// Frames the picture settles for once every body stands dressed, while what it shows loads and
/// the frames it is smoothed over fill.
pub const SETTLE: u32 = 180;

/// How long each frame steps time on, so a shot plays out alike from run to run.
const FRAME_STEP: f64 = 1.0 / 60.0;

/// The moment the world's clock reads as the area stands: any, as long as it is the same each
/// run.
const CLOCK_START: UnixMillis = UnixMillis(1_000_000);

/// How far two pictures of one shot may differ, in levels of 255, for the shot to count as drawn
/// alike: less than the eye can tell.
const ALIKE_WITHIN: f64 = 0.5;

/// What a render says once it has drawn: the adapter it drew on, and for a shot that arrives,
/// how many frames after the jump the area stood whole.
#[derive(Serialize, Deserialize, Debug)]
pub struct RenderOutcome {
    pub adapter: String,
    pub stood_after_frames: Option<usize>,
}

/// A shot of an area, as its file holds it.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub area: String,
    /// A multiple of 64, so each row read back fills whole blocks of 256 bytes and comes unpadded.
    pub width: u32,
    pub height: u32,
    pub view: ViewSpec,
    /// The hour the area stands at, its light as authored when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour: Option<HourOfDay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film: Option<Film>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<Standing>,
    /// The video settings the picture is drawn at: the highest unless given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoChoice>,
    /// The spell of the area's weather the weather holds at, by its name; the first unless given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spell: Option<String>,
    /// How far through the spell the weather stands, 0 to 1: it turns toward the next spell over
    /// the last of it.
    #[serde(default)]
    pub spell_phase: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning: Option<LightningAt>,
    /// How long the clouds have drifted on the spell's wind when the picture is taken, in seconds.
    #[serde(default)]
    pub clouds_time: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrive: Option<Arrive>,
    /// What every draw of chance on the client's side is seeded by.
    #[serde(default)]
    pub seed: u64,
}

/// Where the picture is taken from: a lens of its own, with its eye and target and field of view,
/// or the world's own camera placed as a player would have it.
#[derive(Serialize, Deserialize, Clone, Copy)]
pub enum ViewSpec {
    #[serde(rename = "lens")]
    Lens(Lens),
    #[serde(rename = "camera")]
    Camera(CameraShot),
}

/// The world's camera looking at `at` from `yaw`, tilted down by `pitch`, at `zoom`, framed as the
/// game frames it.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct CameraShot {
    pub at: Spot,
    pub yaw: Degrees,
    pub pitch: Degrees,
    pub zoom: Zoom,
}

/// The day turning `hours` on from the shot's hour over `frames` pictures.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Film {
    pub hours: DayHours,
    pub frames: u32,
}

/// Video settings by a preset's name, or each setting given.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(untagged)]
pub enum VideoChoice {
    Preset(VideoPreset),
    Each(VideoPreferences),
}

/// The video settings a picture is drawn or a bench watches at: every costly part of the picture
/// at its best, and every one off.
#[derive(
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
)]
#[serde(rename_all = "lowercase")]
pub enum VideoPreset {
    Highest,
    Lowest,
}

impl VideoPreset {
    pub const BOTH: [VideoPreset; 2] = [VideoPreset::Highest, VideoPreset::Lowest];

    pub fn name(self) -> &'static str {
        match self {
            VideoPreset::Highest => "highest",
            VideoPreset::Lowest => "lowest",
        }
    }

    pub fn preferences(self) -> VideoPreferences {
        match self {
            VideoPreset::Highest => VideoPreferences::default(),
            VideoPreset::Lowest => VideoPreferences::default().at(Quality::Lowest),
        }
    }
}

/// Which of the video presets a command runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum VideoFilter {
    Both,
    Highest,
    Lowest,
}

impl VideoFilter {
    pub fn takes(self, preset: VideoPreset) -> bool {
        match self {
            VideoFilter::Both => true,
            VideoFilter::Highest => preset == VideoPreset::Highest,
            VideoFilter::Lowest => preset == VideoPreset::Lowest,
        }
    }

    pub fn presets(self) -> Vec<VideoPreset> {
        VideoPreset::BOTH
            .into_iter()
            .filter(|&preset| self.takes(preset))
            .collect()
    }
}

impl VideoChoice {
    fn preferences(self) -> VideoPreferences {
        match self {
            VideoChoice::Preset(preset) => preset.preferences(),
            VideoChoice::Each(preferences) => preferences,
        }
    }
}

/// Lightning striking close by at the `at_frame`th frame of the settling, lighting that frame as
/// the weather's lightning does; the picture is taken at frame [`SETTLE`].
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct LightningAt {
    pub at_frame: u32,
}

/// Arriving: the area stood for the view `from`, then the camera jumped to the shot's own, and
/// every frame from the jump to the `frames`th taken as the area stands anew.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Arrive {
    pub from: ViewSpec,
    pub frames: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Lens {
    pub eye: Spot,
    pub target: Spot,
    pub fov: Degrees,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Standing {
    pub body: String,
    pub at: Place,
    pub faces: Place,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipName>,
    pub moment: Seconds,
    /// Whether the camera follows this body as it follows a player's own: what hides it clears
    /// round it, and the building it stands in shows no more than the storey it is on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub followed: bool,
}

/// A point `height` above the ground at `x`, `y`, so a lens frames alike on any area's terrain.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    pub x: Meters,
    pub y: Meters,
    pub height: Meters,
}

/// A view as the renderer places it: where the eye and the target are, and the field of view.
#[derive(Clone, Copy)]
struct Framed {
    eye: Vec3,
    target: Vec3,
    target_ground: Pos<Meters>,
    fov: Degrees,
}

impl Framed {
    /// How high the target stands, in the world's own metres.
    fn target_height(&self) -> Meters {
        Meters(f64::from(self.target.y))
    }
}

impl ViewSpec {
    /// Where the view looks at on the ground.
    fn looked_at(self) -> Pos<Meters> {
        match self {
            ViewSpec::Lens(lens) => lens.target.ground(),
            ViewSpec::Camera(camera) => camera.at.ground(),
        }
    }

    /// The view as the renderer places it, told from `origin`.
    fn framed(self, ground: &Heightfield, look: &Look, origin: &RenderOrigin) -> Framed {
        match self {
            ViewSpec::Lens(lens) => Framed {
                eye: lens.eye.point(ground, origin),
                target: lens.target.point(ground, origin),
                target_ground: lens.target.ground(),
                fov: lens.fov,
            },
            ViewSpec::Camera(camera) => {
                let mut rig = CameraRig::new(look.camera);
                rig.look_at(
                    origin,
                    camera.at.ground(),
                    Meters(lies(ground, camera.at.ground()).0 + camera.at.height.0),
                );
                rig.put(camera.yaw, camera.pitch, camera.zoom);
                Framed {
                    eye: rig.eye(),
                    target: rig.target(),
                    target_ground: camera.at.ground(),
                    fov: look.camera.fov,
                }
            }
        }
    }
}

impl Spot {
    fn ground(self) -> Pos<Meters> {
        Pos::new(self.x.0, self.y.0)
    }

    fn point(self, ground: &Heightfield, origin: &RenderOrigin) -> Vec3 {
        let at = self.ground();
        origin.world_point(at, Meters(lies(ground, at).0 + self.height.0))
    }
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub x: Meters,
    pub y: Meters,
}

impl Place {
    fn ground(self) -> Pos<Meters> {
        Pos::new(self.x.0, self.y.0)
    }
}

impl Standing {
    /// Stands the body on `ground` where the shot says, facing its spot, holding its items in its
    /// stance's idle.
    fn stand(&self, world: &mut World, content: &Content, ground: &Heightfield) -> Body {
        let at = self.at.ground();
        let faces = self.faces.ground();
        let placed = Transform::from_translation(
            world
                .resource::<RenderOrigin>()
                .world_point(at, lies(ground, at)),
        )
        .with_rotation(camera::facing_rotation(Radians(
            (faces.y - at.y).atan2(faces.x - at.x) as f32,
        )));
        let posed = Posed {
            body: &self.body,
            held: &self.held,
            clip: self.clip.as_ref(),
            moment: Some(self.moment),
        };
        body::stand(world, content, &posed, placed)
    }
}

#[derive(Resource)]
struct Taking {
    shot: Shot,
    out: PathBuf,
    image: Handle<Image>,
    stage: Stage,
    stood: Option<Stood>,
    frame: u32,
}

/// The area as it stands for the picture, for the day to turn over it and its weather to go on.
struct Stood {
    id: AreaId,
    area: Arc<Area>,
    scenery: scenery::Scenery,
    camera: Entity,
    weather: Weather,
}

enum Stage {
    Empty,
    /// The shot's bodies hung and the area being laid, and how many frames that has taken.
    Standing {
        bodies: Vec<Body>,
        frames: u32,
    },
    Settling(u32),
    Reading(Entity),
    /// Every frame since the jump taken, each read back once drawn, and after how many the area
    /// stood whole.
    Arriving {
        frames: u32,
        readbacks: Vec<Entity>,
        stood_after: Option<u32>,
    },
    /// Every frame taken, waiting for the last to be read back.
    Draining {
        readbacks: Vec<Entity>,
        stood_after: Option<u32>,
    },
}

/// How many frames of waiting for the area to stand pass between telling what it waits on.
const TOLD_EVERY: u32 = 600;

/// Frames a picture settles for once the hour turns, for the light to reach every pass.
const TURNING: u32 = 2;

#[derive(Resource, Default)]
struct Read(Vec<(Entity, Vec<u8>)>);

/// Draws `shot` of the game in `folder` as the picture `out`, keeping what the renderer works out
/// once (the models' impostors) under `profile`, or under a folder of this run's alone.
pub fn area(folder: &Path, shot: &Path, out: &Path, profile: Option<&Path>) {
    let folder = std::fs::canonicalize(folder).expect("a game folder");
    let own_profile = tempfile::tempdir().expect("a scratch profile");
    let profile =
        Profile(profile.map_or_else(|| own_profile.path().to_path_buf(), Path::to_path_buf));
    let shot: Shot =
        serde_json::from_slice(&std::fs::read(shot).expect("a shot file")).expect("a shot");
    assert!(
        shot.width.is_multiple_of(64),
        "a shot's width is a multiple of 64"
    );
    let content = crate::folder::load(
        &folder,
        "the game did not load",
        engine::core::content::LoadPurpose::Play,
    )
    .unwrap_or_else(|report| panic!("{report}"));
    let out = out.to_path_buf();
    if shot.film.is_some() || shot.arrive.is_some() {
        std::fs::create_dir_all(&out).expect("a folder to film into");
    }
    let video = shot
        .video
        .map_or_else(VideoPreferences::default, VideoChoice::preferences);
    let seed = shot.seed;
    let mut shot = Some(shot);
    let mut app = App::new();
    engine::core::assets::serve_folder(&mut app, &folder);
    app.add_plugins(crate::headless::plugins())
        .add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
            FRAME_STEP,
        )))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            FRAME_STEP,
        )))
        .insert_resource(Rng::new(seed))
        .insert_resource(Handoff::NextFrame)
        .insert_resource(Unwatched)
        .insert_resource(profile)
        .add_plugins((
            WorldScenePlugin,
            VfxRenderPlugin,
            SceneryPlugin,
            FrameSamplingPlugin,
        ))
        .insert_resource(content.built::<GameSettings>().look)
        .insert_resource(content)
        .insert_resource(video)
        .init_resource::<Read>()
        .init_resource::<RainField>()
        .init_resource::<Shelter>()
        .init_resource::<Listener>()
        .add_observer(|read: On<ReadbackComplete>, mut taken: ResMut<Read>| {
            taken.0.push((read.entity, read.data.clone()));
        })
        .add_systems(Startup, move |world: &mut World| {
            world.resource_mut::<Time<Virtual>>().pause();
            let shot = shot.take().expect("startup runs once");
            let mut image = Image::new_target_texture(
                shot.width,
                shot.height,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            image.sampler = ImageSampler::linear();
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            let image = world.resource_mut::<Assets<Image>>().add(image);
            world.insert_resource(Taking {
                shot,
                out: out.clone(),
                image,
                stage: Stage::Empty,
                stood: None,
                frame: 0,
            });
        })
        .add_systems(Update, step);
    jobs::run(&mut app);
}

/// Draws `shot` twice, each in a process of its own, and tells how far the two pictures differ:
/// refused when they differ by more than the eye can tell. Of an arrival, the frames before the
/// area stood whole in both runs, and the frames the picture settles over after that, come as
/// the loading happens to go and are left out.
pub fn check_determinism(
    folder: &Path,
    shot: &Path,
    out: &Path,
    profile: Option<&Path>,
) -> Result<(), String> {
    let again = tempfile::tempdir().map_err(|error| error.to_string())?;
    let twin = again.path().join(out.file_name().ok_or("an output name")?);
    let profile = profile.map_or_else(|| again.path().join("profile"), Path::to_path_buf);
    let mut stood = Vec::new();
    for out in [out, twin.as_path()] {
        let rift = std::env::current_exe().map_err(|error| error.to_string())?;
        let drawn = Command::new(rift)
            .args(["render", "area"])
            .args([folder, shot, out])
            .arg("--profile")
            .arg(&profile)
            .output()
            .map_err(|error| format!("rift doesn't run again: {error}"))?;
        println!("{}", String::from_utf8_lossy(&drawn.stdout).trim_end());
        if !drawn.status.success() {
            return Err(format!(
                "the render of {} failed: {}",
                shot.display(),
                drawn.status
            ));
        }
        let outcome: RenderOutcome = String::from_utf8_lossy(&drawn.stdout)
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str(line).ok())
            .ok_or("the render told no outcome")?;
        stood.extend(outcome.stood_after_frames);
    }
    let from = stood
        .iter()
        .max()
        .map_or(0, |stood| stood + TAA_SETTLE as usize);
    let (rms, pictures) = rms_between(out, &twin, from)?;
    println!("determinism rms={rms:.4}/255 over {pictures} pictures");
    if rms < ALIKE_WITHIN {
        Ok(())
    } else {
        Err(format!(
            "two renders of {} differ by {rms:.4}/255 RMS, more than {ALIKE_WITHIN}",
            shot.display()
        ))
    }
}

/// Frames after which what the picture's history held before a change, blended in a little less
/// each frame, has faded below what the eye can tell.
pub const TAA_SETTLE: u32 = 24;

/// The root mean square difference, in levels of 255, between the picture or folder of pictures
/// at `a` and the same at `b`, the first `from` of a folder's left out, and how many pictures were
/// compared.
fn rms_between(a: &Path, b: &Path, from: usize) -> Result<(f64, usize), String> {
    let pictures: Vec<(PathBuf, PathBuf)> = if a.is_dir() {
        let mut names: Vec<PathBuf> = std::fs::read_dir(a)
            .map_err(|error| error.to_string())?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
            .collect();
        names.sort();
        names
            .into_iter()
            .skip(from)
            .map(|path| {
                let name = path.file_name().expect("a picture's name").to_owned();
                (path, b.join(name))
            })
            .collect()
    } else {
        vec![(a.to_path_buf(), b.to_path_buf())]
    };
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for (a, b) in &pictures {
        let open = |path: &Path| {
            image::open(path)
                .map(|picture| picture.to_rgb8())
                .map_err(|error| format!("{}: {error}", path.display()))
        };
        let (a, b) = (open(a)?, open(b)?);
        if a.dimensions() != b.dimensions() {
            return Err("the two pictures differ in size".to_owned());
        }
        for (a, b) in a.as_raw().iter().zip(b.as_raw()) {
            let difference = f64::from(*a) - f64::from(*b);
            sum += difference * difference;
        }
        count += a.as_raw().len();
    }
    if count == 0 {
        return Err("no pictures to compare".to_owned());
    }
    Ok(((sum / count as f64).sqrt(), pictures.len()))
}

fn step(world: &mut World) {
    let content = world.resource::<Content>().clone();
    world.resource_scope(|world, mut taking: Mut<Taking>| {
        let taking = &mut *taking;
        match &mut taking.stage {
            Stage::Empty => {
                let (bodies, stood) = set_up(world, &content, &taking.shot, &taking.image);
                taking.stage = Stage::Standing { bodies, frames: 0 };
                taking.stood = Some(stood);
            }
            Stage::Standing { bodies, frames } => {
                let mut all = true;
                for standing in bodies.iter_mut() {
                    all &= standing.hang(world, &content);
                }
                body::drive(world, bodies.iter());
                shine(world, taking.stood.as_ref().expect("the area stood"), false);
                *frames += 1;
                let laying = scenery::standing(world);
                let coming = engine::core::render::world::on_its_way(world);
                if frames.is_multiple_of(TOLD_EVERY) {
                    warn!(
                        "the area hasn't stood after {frames} frames: bodies hung {all}, \
                         scenery laying {laying} ({:?}), on its way {coming}",
                        scenery::shortfalls(world)
                    );
                }
                if all && !laying && !coming.any() {
                    world.remove_resource::<Unwatched>();
                    world.resource_mut::<Time<Virtual>>().unpause();
                    world.resource_mut::<FrameCount>().0 = 0;
                    start_clock(world);
                    camera::forget_history(world);
                    taking.stage = match taking.shot.arrive {
                        Some(_) => {
                            jump(world, &taking.shot, taking.stood.as_ref().expect("stood"));
                            Stage::Arriving {
                                frames: 0,
                                readbacks: Vec::new(),
                                stood_after: None,
                            }
                        }
                        None => Stage::Settling(0),
                    };
                }
            }
            Stage::Arriving {
                frames,
                readbacks,
                stood_after,
            } => {
                shine(world, taking.stood.as_ref().expect("the area stood"), false);
                if stood_after.is_none()
                    && !scenery::standing(world)
                    && !engine::core::render::world::readying(world)
                {
                    *stood_after = Some(*frames);
                    camera::forget_history(world);
                }
                readbacks.push(
                    world
                        .spawn(ReadbackOnce::texture(taking.image.clone()))
                        .id(),
                );
                *frames += 1;
                let wanted = taking.shot.arrive.expect("an arriving shot").frames;
                if *frames >= wanted {
                    taking.stage = Stage::Draining {
                        readbacks: std::mem::take(readbacks),
                        stood_after: *stood_after,
                    };
                }
            }
            Stage::Draining {
                readbacks,
                stood_after,
            } => {
                let read = world.resource::<Read>();
                if !readbacks
                    .iter()
                    .all(|readback| read.0.iter().any(|(entity, _)| entity == readback))
                {
                    return;
                }
                let mut read = world.resource_mut::<Read>();
                for (frame, readback) in readbacks.iter().enumerate() {
                    let index = read
                        .0
                        .iter()
                        .position(|(entity, _)| entity == readback)
                        .expect("every frame read back");
                    let pixels = read.0.remove(index).1;
                    let path = taking.out.join(format!("{frame:04}.png"));
                    save(pixels, taking.shot.width, taking.shot.height, &path);
                }
                done(world, *stood_after);
            }
            Stage::Settling(frames) => {
                *frames += 1;
                let flashing = taking
                    .shot
                    .lightning
                    .is_some_and(|lightning| lightning.at_frame == *frames);
                shine(
                    world,
                    taking.stood.as_ref().expect("the area stood"),
                    flashing,
                );
                if *frames >= SETTLE {
                    let readback = world
                        .spawn(ReadbackOnce::texture(taking.image.clone()))
                        .id();
                    taking.stage = Stage::Reading(readback);
                }
            }
            Stage::Reading(readback) => {
                let mut read = world.resource_mut::<Read>();
                let Some(index) = read.0.iter().position(|(entity, _)| entity == readback) else {
                    return;
                };
                let pixels = read.0.remove(index).1;
                let Some(film) = taking.shot.film else {
                    save(pixels, taking.shot.width, taking.shot.height, &taking.out);
                    done(world, None);
                    return;
                };
                let path = taking.out.join(format!("{:04}.png", taking.frame));
                save(pixels, taking.shot.width, taking.shot.height, &path);
                taking.frame += 1;
                if taking.frame >= film.frames {
                    done(world, None);
                    return;
                }
                let start = taking.shot.hour.expect("a filmed shot stands at an hour");
                let turned = film.hours.0 * taking.frame as f32 / film.frames as f32;
                world.insert_resource(Daylight::Hour(HourOfDay::wrapped(start.0 + turned)));
                taking.stage = Stage::Settling(SETTLE - TURNING);
            }
        }
    });
}

fn done(world: &mut World, stood_after_frames: Option<u32>) {
    let outcome = RenderOutcome {
        adapter: world
            .get_resource::<RenderAdapterInfo>()
            .map(|adapter| adapter.name.clone())
            .unwrap_or_default(),
        stood_after_frames: stood_after_frames.map(|frames| frames as usize),
    };
    println!(
        "{}",
        serde_json::to_string(&outcome).expect("a serializable outcome")
    );
    world.write_message(AppExit::Success);
}

/// Stands the shot's area and its bodies and points the camera.
fn set_up(
    world: &mut World,
    content: &Content,
    shot: &Shot,
    image: &Handle<Image>,
) -> (Vec<Body>, Stood) {
    let area_id = content
        .by_path::<AreaDef>(&shot.area)
        .unwrap_or_else(|| panic!("no area {}", shot.area));
    let picture = wait_for(|off| area::picture(content, Pictured::Area(area_id), Kept::All, off))
        .unwrap_or_else(|| panic!("{} does not picture", shot.area));
    let look = *world.resource::<Look>();
    let view = shot.arrive.map_or(shot.view, |arrive| arrive.from);
    origin::move_origin(world, RenderOrigin::around(view.looked_at()));
    let told = *world.resource::<RenderOrigin>();
    let framed = view.framed(&picture.area.heights, &look, &told);
    let placed = Transform::from_translation(framed.eye).looking_at(framed.target, Vec3::Y);
    let camera = world
        .spawn((
            Camera3d::default(),
            Camera {
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(image.clone().into()),
            camera::lens(framed.fov, shot.width, shot.height),
            camera::picture(look.picture),
            CameraFocus(framed.target),
            placed,
        ))
        .id();
    let mut rig = CameraRig::new(look.camera);
    rig.look_at(&told, framed.target_ground, framed.target_height());
    world.insert_resource(rig);
    world.insert_resource(CloudDrift::carried_for(shot.clouds_time));
    let stood = scenery::spawn(world, content, &picture.area, default());
    see(world, stood, &picture.area.heights, framed, shot);
    follow(world, content, &picture.area, shot, camera);
    world.insert_resource(shot.hour.map_or(Daylight::Fixed, Daylight::Hour));
    let weather = &picture.area.weather;
    let spell = match &shot.spell {
        Some(name) => weather
            .spell_named(name)
            .unwrap_or_else(|| panic!("{} has no spell named {name}", shot.area)),
        None => 0,
    };
    // Lightning strikes only where the shot says, never by chance.
    let weather = Weather {
        lightning: 0.0,
        ..weather.held_at(spell, shot.spell_phase)
    };
    let stood = Stood {
        id: area_id,
        area: picture.area.clone(),
        scenery: stood,
        camera,
        weather,
    };
    shine(world, &stood, false);
    let bodies = shot
        .bodies
        .iter()
        .map(|standing| standing.stand(world, content, &picture.area.heights))
        .collect();
    (bodies, stood)
}

/// How high the ground of `heights` lies at `at`, however little of it is in memory.
fn lies(heights: &Heightfield, at: Pos<Meters>) -> Meters {
    wait_for(|off| heights.whole(off).height_at(at))
}

/// Tells the scenery where the view stands and how far around it to stand.
fn see(
    world: &mut World,
    stood: scenery::Scenery,
    heights: &Heightfield,
    framed: Framed,
    shot: &Shot,
) {
    let at = framed.target_ground;
    let video = world.resource::<VideoPreferences>();
    let framing = world.resource::<Look>().camera;
    let reach = Meters(
        f64::from(framed.eye.distance(framed.target) * SCENERY_REACH)
            .min(view_reach(&framing, video).0),
    );
    scenery::view_from(
        world,
        stood,
        Sight {
            at,
            reach,
            covered: covers_reach(&framing, video),
            horizon: video.view_distance.horizon(),
            lens: camera::Lens::new(shot.height as f32, framed.fov),
            eyes: Eyes::standing(
                world.resource::<RenderOrigin>().world_space(framed.eye),
                at,
                lies(heights, at),
            ),
        },
    );
}

/// Follows the body the shot has the camera follow, if any, as the client follows a player's own.
fn follow(world: &mut World, content: &Content, area: &Area, shot: &Shot, camera: Entity) {
    let Some(standing) = shot.bodies.iter().find(|standing| standing.followed) else {
        return;
    };
    let at = standing.at.ground();
    let body = content
        .by_path::<BodyDef>(&standing.body)
        .unwrap_or_else(|| panic!("no body {}", standing.body))
        .get(content);
    let foot = world
        .resource::<RenderOrigin>()
        .world_point(at, lies(&area.heights, at));
    let half = Vec3::Y * body.hitbox.height.0 as f32 / 2.0;
    let shown = ShownStoreys {
        inside: area.seen_inside(StoreyPos::ground(at)),
    };
    let radius = world.resource::<Look>().clearing.radius;
    world.insert_resource(Clearing(Some(ClearingAim {
        camera,
        target: foot + half,
        span: half,
        girth: body.hitbox.radius.0 as f32,
        everything: false,
        inside: shown.housed(),
        step: 1.0,
        radius,
    })));
    world.insert_resource(shown);
}

/// Jumps the camera from the view the area stood for to the shot's own.
fn jump(world: &mut World, shot: &Shot, stood: &Stood) {
    let look = *world.resource::<Look>();
    origin::move_origin(world, RenderOrigin::around(shot.view.looked_at()));
    let told = *world.resource::<RenderOrigin>();
    let framed = shot.view.framed(&stood.area.heights, &look, &told);
    world.entity_mut(stood.camera).insert((
        camera::lens(framed.fov, shot.width, shot.height),
        Transform::from_translation(framed.eye).looking_at(framed.target, Vec3::Y),
        CameraFocus(framed.target),
    ));
    world
        .resource_mut::<CameraRig>()
        .look_at(&told, framed.target_ground, framed.target_height());
    see(world, stood.scenery, &stood.area.heights, framed, shot);
    let content = world.resource::<Content>().clone();
    follow(world, &content, &stood.area, shot, stood.camera);
}

/// Tells the world its sky at the shot's hour, so what follows the hour or the weather stands as
/// a player finds it then, lights the stood area under its weather at the moment and lets its
/// rain fall, as the client does every frame; lightning striking close by this frame when
/// `flashing`.
fn shine(world: &mut World, stood: &Stood, flashing: bool) {
    let daylight = *world.resource::<Daylight>();
    let hour = match daylight {
        Daylight::Hour(hour) => Some(hour),
        Daylight::Fixed => None,
    };
    sky::turn(
        world,
        Sky {
            hour,
            weather: stood.weather,
            rain: 0.0,
        },
    );
    sky::answer(world);
    scenery::light(
        world,
        &stood.area,
        (
            &stood.weather,
            &stood.weather.cloud_cover(),
            CloudShade::Falls,
        ),
        stood.weather.wind,
        daylight,
        stood.scenery,
        stood.camera,
    );
    let subject = world.resource::<CameraRig>().target();
    rain::fall(
        world,
        &stood.area,
        &stood.weather,
        rain::RainedRound {
            subject: world.resource::<RenderOrigin>().ground_pos(subject),
            shown: Some(stood.id),
            left_by: None,
            silent: true,
        },
        rain::FallShells {
            rain: stood.scenery.rain,
            snow: stood.scenery.snow,
        },
        stood.camera,
    );
    let flash = if flashing { 1.0 } else { 0.0 };
    if flashing && let Some(lightning) = stood.area.weather.lightning {
        let day = world.resource::<Look>().light.ambient_nits;
        if let Some(mut ambient) = world.get_mut::<AmbientLight>(stood.camera) {
            ambient.brightness += lightning.flash * day;
        }
    }
    world.insert_resource(scenery::shown_weather(
        &stood.area.weather,
        &stood.weather,
        flash,
    ));
}

fn save(pixels: Vec<u8>, width: u32, height: u32, path: &std::path::Path) {
    let picture = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        default(),
    );
    picture
        .try_into_dynamic()
        .expect("an rgba picture")
        .to_rgba8()
        .save(path)
        .expect("a written picture");
}

/// Starts the world's clock as the area stands, so the vfx its props play all start on that frame,
/// whatever order their props loaded in, and play out alike from run to run.
fn start_clock(world: &mut World) {
    let mut clock = ServerClock::default();
    clock.record(CLOCK_START, real_uptime(world.resource::<Time<Real>>()));
    world.insert_resource(clock);
}
