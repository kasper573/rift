//! A rendered thumbnail of every prop, for the palette, the prop picker and the row previews: the
//! model alone under a fixed day light from a fixed camera, drawn once by the game's renderer, read
//! back and kept as a texture until the model changes. The editor's alone: the game never draws
//! one.

use std::collections::{HashMap, VecDeque};

use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::asset::RecursiveDependencyLoadState;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::light::AmbientLight;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::prelude::*;
use bevy::render::gpu_readback::ReadbackOnce;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::world_serialization::WorldAssetRoot;
use bevy_egui::{EguiTextureHandle, EguiUserTextures};
use engine::core::content::media::GltfInfos;
use engine::core::render::Look;
use engine::core::render::camera::{self as world_camera};
use engine::core::render::world::sky::{self, Sky};
use engine::core::render::world::{RenderProgress, lights};
use engine::core::units::Degrees;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scenery::ShowsProp;
use ui::egui;

use crate::app::Editor;
use crate::views::area::camera::LENS;

pub const SIZE: u32 = 128;
const LAYER: usize = 399;
const YAW: Degrees = Degrees(30.0);
const PITCH: Degrees = Degrees(35.0);
const SUN_ELEVATION: Degrees = Degrees(50.0);
const SUN_AZIMUTH: Degrees = Degrees(300.0);
/// How much a prop's thumbnail's air scatters the light, of dry air's dust: as dry air does.
const DRY_AIR: f32 = 1.0;

/// The thumbnails rendered so far, by prop path, and the queue of those still to draw.
#[derive(Default)]
pub struct PropThumbnails {
    ready: HashMap<String, Ready>,
    /// The props whose model failed to load, by the hash of the model that did: drawn again once
    /// it changes.
    failed: HashMap<String, String>,
    queue: VecDeque<String>,
    drawing: Option<Drawing>,
    stage: Option<Stage>,
}

/// What every thumbnail is drawn on, set up once for the look it lights props in: the sun, the
/// air and a camera drawing into one picture, the camera at work only while a thumbnail is drawn.
/// Set up anew for each thumbnail, the renderer made the air and the view over again every time,
/// a frame's worth of work each.
struct Stage {
    look: Look,
    root: Entity,
    camera: Entity,
    target: Handle<Image>,
}

struct Ready {
    model_hash: String,
    texture: egui::TextureId,
    image: Handle<Image>,
}

struct Drawing {
    prop: String,
    model_hash: String,
    shown: Entity,
    /// The frame the renderer had drawn when the model stood loaded whole.
    stood: Option<u64>,
    readback: Option<Entity>,
}

impl PropThumbnails {
    /// The thumbnail of the prop at `prop`, queued for drawing when it has none yet.
    pub fn thumbnail(&mut self, prop: &str) -> Option<egui::TextureId> {
        match self.ready.get(prop) {
            Some(ready) => Some(ready.texture),
            None => {
                if !self.failed.contains_key(prop)
                    && !self.queue.iter().any(|queued| queued == prop)
                    && self
                        .drawing
                        .as_ref()
                        .is_none_or(|drawing| drawing.prop != prop)
                {
                    self.queue.push_back(prop.to_owned());
                }
                None
            }
        }
    }

    /// Forgets every thumbnail whose model changed, so it is drawn again when asked for.
    fn forget_stale(
        &mut self,
        editor_hashes: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<Handle<Image>> {
        self.failed
            .retain(|prop, failed| editor_hashes(prop).as_deref() == Some(failed.as_str()));
        let mut freed = Vec::new();
        self.ready.retain(|prop, ready| {
            let kept = editor_hashes(prop).as_deref() == Some(ready.model_hash.as_str());
            if !kept {
                freed.push(ready.image.clone());
            }
            kept
        });
        freed
    }
}

/// Draws the next queued thumbnail, one at a time, and takes finished ones.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(content) = project.content.clone() else {
        return;
    };
    let files = &project.files;
    let model_hash = |prop: &str| -> Option<String> {
        let def = content.by_path::<PropDef>(prop)?.get(&content);
        files
            .stamp_of(&def.model.path())
            .map(|stamp| stamp.to_string())
    };
    let freed = editor.form.prop_thumbnails.forget_stale(&model_hash);
    for image in freed {
        world
            .resource_mut::<EguiUserTextures>()
            .remove_image(&image);
    }
    let thumbnails = &mut editor.form.prop_thumbnails;
    if let (Some(drawing), Some(stage)) = (&mut thumbnails.drawing, &thumbnails.stage) {
        let model = world
            .get::<WorldAssetRoot>(drawing.shown)
            .map(|root| root.0.id());
        let state = model.map(|model| {
            world
                .resource::<AssetServer>()
                .recursive_dependency_load_state(model)
        });
        if state
            .as_ref()
            .is_some_and(RecursiveDependencyLoadState::is_failed)
        {
            let drawing = thumbnails.drawing.take().expect("a thumbnail being drawn");
            stage.put_away(world, drawing.shown);
            thumbnails.failed.insert(drawing.prop, drawing.model_hash);
            return;
        }
        let loaded = state
            .as_ref()
            .is_some_and(RecursiveDependencyLoadState::is_loaded)
            && world
                .get::<Children>(drawing.shown)
                .is_some_and(|children| !children.is_empty());
        let drawn = loaded
            && world
                .get_resource::<RenderProgress>()
                .is_some_and(|progress| progress.drawn_since(&mut drawing.stood));
        if drawn && drawing.readback.is_none() {
            drawing.readback = Some(
                world
                    .spawn(ReadbackOnce::texture(stage.target.clone()))
                    .id(),
            );
        }
        let read = drawing
            .readback
            .and_then(|readback| super::taken(world, readback));
        let blank = read
            .as_ref()
            .is_some_and(|pixels| pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0));
        if blank {
            drawing.readback = None;
        } else if let Some(pixels) = read {
            let drawing = thumbnails.drawing.take().expect("a thumbnail being drawn");
            stage.put_away(world, drawing.shown);
            let mut image = Image::new(
                bevy::render::render_resource::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                bevy::render::render_resource::TextureDimension::D2,
                pixels,
                TextureFormat::Rgba8UnormSrgb,
                bevy::asset::RenderAssetUsages::default(),
            );
            image.sampler = bevy::image::ImageSampler::linear();
            let image = world.resource_mut::<Assets<Image>>().add(image);
            let texture = world
                .resource_mut::<EguiUserTextures>()
                .add_image(EguiTextureHandle::Strong(image.clone()));
            thumbnails.ready.insert(
                drawing.prop,
                Ready {
                    model_hash: drawing.model_hash,
                    texture,
                    image,
                },
            );
        }
        return;
    }
    while let Some(prop) = thumbnails.queue.pop_front() {
        let Some(hash) = model_hash(&prop) else {
            continue;
        };
        let id = content
            .by_path::<PropDef>(&prop)
            .expect("a prop with a model hash");
        let def = id.get(&content);
        let path = def.model.path();
        let bounds = content
            .built::<GltfInfos>()
            .0
            .get(&path)
            .map(|info| info.bounds);
        let (center, radius) = match bounds {
            Some(bounds) => (
                (bounds.min + bounds.max) / 2.0,
                ((bounds.max - bounds.min).length() / 2.0).max(0.2),
            ),
            None => (Vec3::new(0.0, 0.5, 0.0), 1.0),
        };
        let look = *world.resource::<Look>();
        if thumbnails
            .stage
            .as_ref()
            .is_none_or(|stage| stage.look != look)
        {
            if let Some(stage) = thumbnails.stage.take() {
                world.despawn(stage.root);
                world.despawn(stage.camera);
            }
            thumbnails.stage = Some(Stage::set_up(world, look));
        }
        let stage = thumbnails.stage.as_ref().expect("the stage just set up");
        let shown = world
            .spawn((
                ShowsProp(id),
                Transform::default(),
                bevy::app::Propagate(RenderLayers::from_layers(&[LAYER])),
            ))
            .id();
        let distance = radius / (LENS.radians().0 / 2.0).sin() * 1.1;
        let (sin_p, cos_p) = PITCH.radians().0.sin_cos();
        let back = Vec3::new(0.0, distance * sin_p, distance * cos_p);
        let eye = center + Quat::from_rotation_y(YAW.radians().0) * back;
        stage.aim(world, eye, center);
        thumbnails.drawing = Some(Drawing {
            prop,
            model_hash: hash,
            shown,
            stood: None,
            readback: None,
        });
        break;
    }
}

impl Stage {
    fn set_up(world: &mut World, look: Look) -> Stage {
        let target = {
            let mut image =
                Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba8UnormSrgb, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            world.resource_mut::<Assets<Image>>().add(image)
        };
        let layers = RenderLayers::from_layers(&[LAYER]);
        let root = world
            .spawn((Transform::default(), bevy::app::Propagate(layers.clone())))
            .id();
        world.spawn((
            lights::sun(Color::WHITE, look.light.sun_lux, SUN_ELEVATION, SUN_AZIMUTH),
            layers.clone(),
            ChildOf(root),
        ));
        let atmosphere = sky::atmosphere(
            &mut world.resource_mut::<Assets<ScatteringMedium>>(),
            Sky::Air,
            DRY_AIR,
            &look.sky,
        );
        world.spawn((atmosphere, layers.clone(), ChildOf(root)));
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -100,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    is_active: false,
                    ..default()
                },
                RenderTarget::Image(target.clone().into()),
                world_camera::lens(LENS, SIZE, SIZE),
                world_camera::picture(look.picture),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: look.light.ambient_nits,
                    ..default()
                },
                layers,
            ))
            .id();
        Stage {
            look,
            root,
            camera,
            target,
        }
    }

    /// Sets the camera to work, looking from `eye` at `center`, with nothing of the thumbnail
    /// drawn before it in its picture's smoothing.
    fn aim(&self, world: &mut World, eye: Vec3, center: Vec3) {
        let mut camera = world.entity_mut(self.camera);
        camera.insert((
            Transform::from_translation(eye).looking_at(center, Vec3::Y),
            world_camera::CameraFocus(center),
        ));
        if let Some(mut camera) = camera.get_mut::<Camera>() {
            camera.is_active = true;
        }
        if let Some(mut smoothing) = camera.get_mut::<TemporalAntiAliasing>() {
            smoothing.reset = true;
        }
    }

    /// Takes `shown` off the stage, and the camera off work until the next thumbnail.
    fn put_away(&self, world: &mut World, shown: Entity) {
        world.despawn(shown);
        if let Some(mut camera) = world.get_mut::<Camera>(self.camera) {
            camera.is_active = false;
        }
    }
}
