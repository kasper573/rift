//! Textures painted for a body: a base texture with colours laid over it wherever masks mark them,
//! and where a layer is metal, the surface it lays, baked once for each way of painting it, off the
//! main thread, and shared by every mesh painted alike. Only a bake reads its images, so it reads
//! them itself rather than as assets, which would copy them on the main thread and upload them.

use std::sync::{Arc, LazyLock};

use async_lock::{Semaphore, SemaphoreGuardArc};
use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::futures::check_ready;
use rayon::prelude::*;

use super::gpu::upload::UploadBudget;
use super::material::{SurfaceFinish, WorldMaterial};
use crate::core::assets::loader::read_image;
use crate::core::math::Rgb;
use crate::core::render::Look;
use crate::core::work::{self, Work, WorkKind, WorkStep, WorkTask};

/// Paints baked into the textures a mesh is drawn in.
pub static BAKING_PAINTS: WorkKind = WorkKind::new("Baking paints", WorkStep::Preparing);

/// A texture painted from `base` and `layers`, laid in order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Paint {
    pub base: String,
    pub layers: Vec<PaintLayer>,
}

/// `colour`, laid as thick as the grey picture `mask` is bright: fully where it is white, not at
/// all where it is black. A `metal` layer lays a metal's surface with its colour.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaintLayer {
    pub mask: String,
    pub colour: Rgb,
    pub metal: bool,
}

/// A paint as baked: its colours, and the surface of its metal where any layer is metal.
#[derive(Clone, Debug)]
pub struct Painted {
    pub colour: Handle<Image>,
    pub surface: Option<Handle<Image>>,
}

/// Every paint asked for, baked from its images, and the materials drawn with each.
#[derive(Resource, Default)]
pub struct Paints {
    baked: HashMap<Paint, PaintState>,
    materials: HashMap<(AssetId<WorldMaterial>, AssetId<Image>), Handle<WorldMaterial>>,
    /// One for each thread that can bake, kept by a paint from before its images are read until its
    /// textures are taken in, so paints are baked no faster than the uploads have room for them.
    turns: Option<Arc<Semaphore>>,
}

enum PaintState {
    Baking(WorkTask<Result<Finished, String>>),
    Baked(Box<Finished>),
    Done(Painted),
    Failed,
}

/// A paint baked and not yet taken in, with the turn it was baked in.
struct Finished {
    baked: Baked,
    _turn: SemaphoreGuardArc,
}

/// Takes in every paint whose bake has finished, as the frame's uploads have room for its
/// textures: a body's paints finish together, and would all go to the GPU in one frame.
pub(super) fn advance_bakes(
    mut paints: ResMut<Paints>,
    mut images: ResMut<Assets<Image>>,
    mut budget: UploadBudget,
) {
    let paints = paints.as_mut();
    for (paint, state) in paints.baked.iter_mut() {
        if let PaintState::Baking(task) = state
            && let Some(baked) = check_ready(task)
        {
            *state = match baked {
                Ok(finished) => PaintState::Baked(Box::new(finished)),
                Err(problem) => {
                    warn!("could not paint {}: {problem}", paint.base);
                    PaintState::Failed
                }
            };
        }
        if matches!(state, PaintState::Baked(finished) if budget.spend(finished.baked.bytes()))
            && let PaintState::Baked(finished) = std::mem::replace(state, PaintState::Failed)
        {
            let baked = finished.baked;
            *state = PaintState::Done(Painted {
                colour: images.add(baked.colour),
                surface: baked.surface.map(|surface| images.add(surface)),
            });
        }
    }
}

/// Forgets the painted materials made from world materials that are gone.
pub(super) fn forget_dropped(
    mut events: MessageReader<AssetEvent<WorldMaterial>>,
    mut paints: ResMut<Paints>,
) {
    let gone = super::dropped(&mut events);
    if !gone.is_empty() {
        paints
            .materials
            .retain(|(material, _), _| !gone.contains(material));
    }
}

/// What paints a mesh: the paints baked so far, the assets their images are read from, and the
/// materials they are drawn with.
#[derive(SystemParam)]
pub struct Painter<'w> {
    paints: ResMut<'w, Paints>,
    work: Res<'w, Work>,
    assets: Res<'w, AssetServer>,
    materials: ResMut<'w, Assets<WorldMaterial>>,
    look: Option<Res<'w, Look>>,
}

impl Painter<'_> {
    /// The textures `paint` makes, once it is baked.
    pub fn texture(&mut self, paint: &Paint) -> Option<Painted> {
        let finish = self.look.as_ref()?.materials;
        let (work, assets) = (&self.work, &self.assets);
        let Paints { baked, turns, .. } = &mut *self.paints;
        let baking = baked.entry(paint.clone()).or_insert_with(|| {
            let turns = turns.get_or_insert_with(|| Arc::new(Semaphore::new(work::threads())));
            let (assets, paint, turns) = ((*assets).clone(), paint.clone(), turns.clone());
            PaintState::Baking(work.spawn(&BAKING_PAINTS, async move {
                let turn = turns.acquire_arc().await;
                let baked = bake_read(&assets, &paint, finish).await?;
                Ok(Finished { baked, _turn: turn })
            }))
        });
        match baking {
            PaintState::Done(texture) => Some(texture.clone()),
            PaintState::Baking(_) | PaintState::Baked(_) | PaintState::Failed => None,
        }
    }

    /// Whether `paint` will never bake, so what waits for it draws without it.
    pub fn failed(&self, paint: &Paint) -> bool {
        matches!(self.paints.baked.get(paint), Some(PaintState::Failed))
    }

    /// `material` drawing `texture`'s colours in place of its own, and its surface where it has
    /// one, shared by every mesh painted alike.
    pub fn painted(
        &mut self,
        material: &Handle<WorldMaterial>,
        texture: &Painted,
    ) -> Option<Handle<WorldMaterial>> {
        let key = (material.id(), texture.colour.id());
        if let Some(painted) = self.paints.materials.get(&key) {
            return Some(painted.clone());
        }
        let mut painted = self.materials.get(material)?.clone();
        painted.base.base_color = Color::WHITE;
        painted.base.base_color_texture = Some(texture.colour.clone());
        if let Some(surface) = &texture.surface {
            painted.base.metallic = 1.0;
            painted.base.perceptual_roughness = 1.0;
            painted.base.metallic_roughness_texture = Some(surface.clone());
        }
        let painted = self.materials.add(painted);
        self.paints.materials.insert(key, painted.clone());
        Some(painted)
    }
}

/// `paint` baked from its images as the game's assets hold them, or why it can't be.
async fn bake_read(
    assets: &AssetServer,
    paint: &Paint,
    finish: SurfaceFinish,
) -> Result<Baked, String> {
    let base = read_image(assets, &paint.base).await?;
    let mut masks: Vec<(&str, Mask)> = Vec::new();
    for layer in &paint.layers {
        if !masks.iter().any(|(path, _)| *path == layer.mask) {
            let mask = Mask::of(read_image(assets, &layer.mask).await?);
            masks.push((&layer.mask, mask.ok_or("a mask is no picture")?));
        }
    }
    let layers: Vec<(&Mask, &PaintLayer)> = paint
        .layers
        .iter()
        .filter_map(|layer| {
            let (_, mask) = masks.iter().find(|(path, _)| *path == layer.mask)?;
            Some((mask, layer))
        })
        .collect();
    bake(base, &layers, finish).ok_or_else(|| "its masks do not fit it".to_owned())
}

/// A paint as baked, before its textures are added: `base` with each layer laid over it in order,
/// as thick as its mask is bright, mixed in linear light as a shader would; and where a
/// layer is metal, the surface as glTF reads it, roughness in green and metalness in blue: the
/// world's own surface, turned to metal as thick as each metal layer lies. No surface when no
/// layer is metal, and the base keeps the world's surface.
pub struct Baked {
    pub colour: Image,
    pub surface: Option<Image>,
}

impl Baked {
    fn bytes(&self) -> usize {
        [Some(&self.colour), self.surface.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|image| image.data.as_ref())
            .map(Vec::len)
            .sum()
    }
}

/// How bright each pixel of the picture a layer is laid by is.
pub struct Mask {
    size: (u32, u32),
    bright: Vec<u8>,
}

impl Mask {
    /// The grey `picture` as a mask: none when it holds no pixels to read.
    pub fn of(picture: Image) -> Option<Mask> {
        let picture = picture.try_into_dynamic().ok()?.into_rgba8();
        Some(Mask {
            size: picture.dimensions(),
            bright: picture.pixels().map(|pixel| pixel[0]).collect(),
        })
    }
}

/// `layers` baked over `base` for surfaces of `finish`, every row across the threads: none when a
/// mask is not the size of the base.
pub fn bake(base: Image, layers: &[(&Mask, &PaintLayer)], finish: SurfaceFinish) -> Option<Baked> {
    let base = base.try_into_dynamic().ok()?.into_rgba8();
    let (width, height) = base.dimensions();
    if layers.iter().any(|(mask, _)| mask.size != (width, height)) {
        return None;
    }
    let laid: Vec<Laid> = layers
        .iter()
        .map(|(mask, layer)| Laid {
            mask: &mask.bright,
            colour: layer.colour.0.map(|byte| LINEAR[byte as usize]),
            metal: layer.metal,
        })
        .collect();
    let mut colour = base.into_raw();
    let mut surface = laid
        .iter()
        .any(|layer| layer.metal)
        .then(|| vec![0u8; (width * height * 4) as usize]);
    let row_bytes = width as usize * 4;
    let rows = colour.par_chunks_mut(row_bytes).enumerate();
    match surface.as_mut() {
        Some(surface) => {
            rows.zip(surface.par_chunks_mut(row_bytes))
                .for_each(|((row, colour), surface)| {
                    paint_row(&laid, finish, width, row, colour, Some(surface));
                })
        }
        None => rows.for_each(|(row, colour)| {
            paint_row(&laid, finish, width, row, colour, None);
        }),
    }
    let image = |data: Vec<u8>, format: TextureFormat| {
        Image::new(
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            format,
            RenderAssetUsages::RENDER_WORLD,
        )
    };
    Some(Baked {
        colour: image(colour, TextureFormat::Rgba8UnormSrgb),
        surface: surface.map(|surface| image(surface, TextureFormat::Rgba8Unorm)),
    })
}

/// A layer as a bake reads it: how bright its mask is, and its colour in linear light.
struct Laid<'a> {
    mask: &'a [u8],
    colour: [f32; 3],
    metal: bool,
}

/// Bakes row `row` of a paint `width` pixels wide into its `colour` and `surface` pixels.
fn paint_row(
    layers: &[Laid<'_>],
    finish: SurfaceFinish,
    width: u32,
    row: usize,
    colour: &mut [u8],
    surface: Option<&mut [u8]>,
) {
    let srgb = &*SRGB;
    let SurfaceFinish {
        roughness,
        metal_roughness,
        metallic,
        ..
    } = finish;
    let mut surface = surface
        .map(|surface| surface.as_chunks_mut::<4>().0.iter_mut())
        .into_iter()
        .flatten();
    for (offset, pixel) in colour.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let index = row * width as usize + offset;
        let mut mixed = [pixel[0], pixel[1], pixel[2]].map(|byte| LINEAR[byte as usize]);
        let mut metal = 0.0f32;
        for layer in layers {
            let amount = layer.mask[index] as f32 / 255.0;
            for (mixed, colour) in mixed.iter_mut().zip(layer.colour) {
                *mixed += (colour - *mixed) * amount;
            }
            let target = if layer.metal { 1.0 } else { 0.0 };
            metal += (target - metal) * amount;
        }
        for (byte, mixed) in pixel.iter_mut().zip(mixed) {
            *byte = srgb[(mixed.clamp(0.0, 1.0) * SRGB_STEPS as f32).round() as usize];
        }
        if let Some(pixel) = surface.next() {
            let rough = roughness + (metal_roughness - roughness) * metal;
            *pixel = [
                0,
                (rough * 255.0).round() as u8,
                (metallic * metal * 255.0).round() as u8,
                255,
            ];
        }
    }
}

/// Linear light for every sRGB byte.
static LINEAR: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|byte| to_linear(byte as f32 / 255.0)));

// A bake converts every pixel of a texture back to sRGB, and a table lookup is far cheaper than a
// `powf` per channel.
const SRGB_STEPS: usize = u16::MAX as usize;

/// The sRGB byte for linear light in steps of `1 / SRGB_STEPS`, fine enough that every byte comes
/// back from light as it went in.
static SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=SRGB_STEPS)
        .map(|step| (to_srgb(step as f32 / SRGB_STEPS as f32) * 255.0).round() as u8)
        .collect()
});

fn to_linear(srgb: f32) -> f32 {
    if srgb <= 0.04045 {
        srgb / 12.92
    } else {
        ((srgb + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}
