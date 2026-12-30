//! Stills: a picture of something standing alone under a light of its own, taken once by the
//! world's renderer and kept for the interface to show wherever it has a use for it.
//!
//! A still shows its subject in the colours it is painted in: drawn without the world's tone,
//! bloom or smoothing over frames, under a key light and an even light that together light a
//! matte face turned to the key at its own colour. What the world's picture adds over the frames
//! and around the bright would land on the clear ground round the subject, where the interface
//! shows it as a glow and a flickering rim.

use std::f32::consts::PI;

use bevy::app::Propagate;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, Exposure, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::image::ImageSampler;
use bevy::light::AmbientLight;
use bevy::prelude::*;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy_egui::{EguiTextureHandle, EguiUserTextures};
use ui::egui;

use super::{PLAIN_EXPOSURE, StageLayers};
use crate::core::render::camera::{self as world_camera};
use crate::core::render::world::{DRAWN_FRAMES_AFTER, RenderProgress, lights};
use crate::core::units::Degrees;

/// What a still shows of what stands under it: the square `side` across round `center`, seen
/// from the front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StillFrame {
    pub center: Vec3,
    pub side: f32,
}

/// A still being taken: its camera and its light, with what it shows standing under it.
#[derive(Component)]
pub struct StillTaking {
    layer: usize,
    image: Handle<Image>,
    texture: egui::TextureId,
    /// How many frames the renderer had drawn when what the still shows first stood whole.
    whole_since: Option<u64>,
}

/// Sets a still of `frame` up where the world begins, on a layer of its own, and tells what its
/// subject is to stand under.
pub fn stand(world: &mut World, frame: StillFrame) -> Entity {
    let layer = world.resource_mut::<StageLayers>().take();
    let layers = RenderLayers::layer(layer);
    let mut image = Image::new_target_texture(SIDE, SIDE, TextureFormat::Rgba8UnormSrgb, None);
    image.sampler = ImageSampler::linear();
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let texture = world
        .resource_mut::<EguiUserTextures>()
        .add_image(EguiTextureHandle::Strong(image.clone()));
    let still = world
        .spawn((
            Transform::default(),
            Visibility::default(),
            Propagate(layers.clone()),
            StillTaking {
                layer,
                image: image.clone(),
                texture,
                whole_since: None,
            },
        ))
        .id();
    let toward_key = lights::toward(KEY_ELEVATION, KEY_AZIMUTH);
    world.spawn((
        DirectionalLight {
            color: Color::WHITE,
            // What lights a matte face turned square to the key to the key's share of its colour.
            illuminance: KEY * PI,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_translation(toward_key).looking_at(Vec3::ZERO, Vec3::Y),
        layers.clone(),
        ChildOf(still),
    ));
    world.spawn((
        Camera3d::default(),
        Camera {
            order: ORDER,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        RenderTarget::Image(image.into()),
        world_camera::lens(LENS, SIDE, SIDE),
        world_camera::CameraFocus(frame.center),
        Tonemapping::None,
        DebandDither::Disabled,
        Msaa::Sample4,
        Exposure {
            ev100: PLAIN_EXPOSURE,
        },
        AmbientLight {
            color: Color::WHITE,
            brightness: EVEN,
            ..default()
        },
        layers,
        eye_on(frame),
        ChildOf(still),
    ));
    still
}

/// Turns the still `still` to `frame`: for a subject whose size shows only once it stands.
pub fn aim(world: &mut World, still: Entity, frame: StillFrame) {
    let mut cameras = world.query_filtered::<(Entity, &ChildOf), With<Camera3d>>();
    let of_it = cameras
        .iter(world)
        .find(|(_, under)| under.parent() == still);
    if let Some((camera, _)) = of_it {
        let focus = world_camera::CameraFocus(frame.center);
        world.entity_mut(camera).insert((focus, eye_on(frame)));
    }
    if let Some(mut taking) = world.get_mut::<StillTaking>(still) {
        taking.whole_since = None;
    }
}

/// Where the eye stands that sees `frame`.
fn eye_on(frame: StillFrame) -> Transform {
    let away = frame.side / 2.0 / (LENS.radians().0 / 2.0).tan();
    Transform::from_translation(frame.center + Vec3::Z * away).looking_at(frame.center, Vec3::Y)
}

/// The picture of the still `still`, for the interface to draw from then on, once the renderer
/// has drawn what it shows, which `whole` says all stands there: taking it clears the still and
/// everything under it away.
pub fn take(world: &mut World, still: Entity, whole: bool) -> Option<TakenStill> {
    let progress = world.get_resource::<RenderProgress>()?;
    let (drawn, compiling) = (progress.drawn(), progress.compiling());
    let mut taking = world.get_mut::<StillTaking>(still)?;
    if !whole {
        taking.whole_since = None;
        return None;
    }
    let since = *taking.whole_since.get_or_insert(drawn);
    if compiling > 0 || drawn < since + DRAWN_FRAMES_AFTER {
        return None;
    }
    let texture = taking.texture;
    let image = clear(world, still)?;
    Some(TakenStill { texture, image })
}

/// A still once taken: the picture the interface draws, and the image it is drawn from, which
/// `discard` gives up.
#[derive(Clone, Debug)]
pub struct TakenStill {
    pub texture: egui::TextureId,
    image: Handle<Image>,
}

impl TakenStill {
    /// The image the still is drawn in, which can be read back.
    pub fn image(&self) -> &Handle<Image> {
        &self.image
    }
}

/// Gives up a still taken before: the interface can no longer draw it.
pub fn discard(world: &mut World, taken: &TakenStill) {
    world
        .resource_mut::<EguiUserTextures>()
        .remove_image(&taken.image);
}

/// Gives up on the still `still`: clears it away, its picture with it.
pub fn strike(world: &mut World, still: Entity) {
    if let Some(image) = clear(world, still) {
        world
            .resource_mut::<EguiUserTextures>()
            .remove_image(&image);
    }
}

/// Clears the still `still` and everything under it away, and tells the image it drew into.
fn clear(world: &mut World, still: Entity) -> Option<Handle<Image>> {
    let mut standing = world.get_entity_mut(still).ok()?;
    let taking = standing.take::<StillTaking>()?;
    standing.despawn();
    world.resource_mut::<StageLayers>().give_back(taking.layer);
    Some(taking.image)
}

/// How many pixels a still is across: enough for the largest the interface shows one.
pub const SIDE: u32 = 96;
/// A lens narrow enough to show what it frames nearly without perspective, as a portrait is
/// drawn.
const LENS: Degrees = Degrees(12.0);
/// The key falls from above and a little to one side of the eye, so what a still shows has a lit
/// side and a shaded one.
const KEY_ELEVATION: Degrees = Degrees(40.0);
const KEY_AZIMUTH: Degrees = Degrees(150.0);
/// How much of a matte face's colour the key gives it, turned square to it, and how much the even
/// light gives it whichever way it faces: a face turned to the key shows its colour whole, and
/// one turned away from it keeps enough of it to read.
const KEY: f32 = 0.55;
const EVEN: f32 = 0.45;
/// A still is drawn before every camera that draws to the window.
const ORDER: isize = -100;
