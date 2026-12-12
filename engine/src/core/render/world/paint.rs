//! Textures painted for a body: a base texture with colours laid over it wherever masks mark them,
//! and where a layer is metal, the surface it lays, baked once for each way of painting it, off the
//! main thread, and shared by every mesh painted alike. Only a bake reads its images, so it reads
//! them itself rather than as assets, which would copy them on the main thread and upload them.

use std::sync::LazyLock;

use bevy::asset::{AssetPath, RenderAssetUsages};
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use rayon::prelude::*;

use super::gpu::upload::UploadBudget;
use super::material::{SurfaceFinish, WorldMaterial};
use crate::core::assets::loader::decode_png;
use crate::core::math::Rgb;
use crate::core::render::Look;
use crate::core::work::{Work, WorkKind, WorkStep};

/// Paints baked into the textures a mesh is drawn in.
pub static BAKING_PAINTS: WorkKind = WorkKind::new("Baking paints", WorkStep::Preparing);

/// A texture painted from `base` and `layers`, laid in order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Paint {
    pub base: String,
    pub layers: Vec<PaintLayer>,
}

/// `colour`, laid as thick as one channel of `mask` is bright: fully where it is white, not at all
/// where it is black; the other way round when `inverted`. A `metal` layer lays a metal's surface
/// with its colour.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaintLayer {
    pub mask: String,
    pub channel: usize,
    pub inverted: bool,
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
}

enum PaintState {
    Baking(Task<Result<Baked, String>>),
    Baked(Box<Baked>),
    Done(Painted),
    Failed,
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
                Ok(baked) => PaintState::Baked(Box::new(baked)),
                Err(problem) => {
                    warn!("could not paint {}: {problem}", paint.base);
                    PaintState::Failed
                }
            };
        }
        if matches!(state, PaintState::Baked(baked) if budget.spend(baked.bytes()))
            && let PaintState::Baked(baked) = std::mem::replace(state, PaintState::Failed)
        {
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
        let baking = self.paints.baked.entry(paint.clone()).or_insert_with(|| {
            let (assets, paint) = ((*assets).clone(), paint.clone());
            PaintState::Baking(work.spawn(&BAKING_PAINTS, async move {
                bake_read(&assets, &paint, finish).await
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
    let mut masks: Vec<(&str, Image)> = Vec::new();
    for layer in &paint.layers {
        if !masks.iter().any(|(path, _)| *path == layer.mask) {
            masks.push((&layer.mask, read_image(assets, &layer.mask).await?));
        }
    }
    let layers: Vec<(&Image, &PaintLayer)> = paint
        .layers
        .iter()
        .filter_map(|layer| {
            let (_, mask) = masks.iter().find(|(path, _)| *path == layer.mask)?;
            Some((mask, layer))
        })
        .collect();
    bake(&base, &layers, finish).ok_or_else(|| "its masks do not fit it".to_owned())
}

/// The image at `path` among the game's assets, read and decoded here.
async fn read_image(assets: &AssetServer, path: &str) -> Result<Image, String> {
    let path = AssetPath::parse(path);
    let unread = |problem: &dyn std::fmt::Display| format!("{path} did not read: {problem}");
    let source = assets
        .get_source(path.source())
        .map_err(|problem| unread(&problem))?;
    let mut reader = source
        .reader()
        .read(path.path())
        .await
        .map_err(|problem| unread(&problem))?;
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .await
        .map_err(|problem| unread(&problem))?;
    decode_png(&bytes, true, RenderAssetUsages::MAIN_WORLD).map_err(|problem| unread(&problem))
}

/// A paint as baked, before its textures are added: `base` with each layer laid over it in order,
/// as thick as its mask's channel is bright, mixed in linear light as a shader would; and where a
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

/// `layers` baked over `base` for surfaces of `finish`, every row across the threads: none when a
/// mask is not the size of the base.
pub fn bake(
    base: &Image,
    layers: &[(&Image, &PaintLayer)],
    finish: SurfaceFinish,
) -> Option<Baked> {
    let pixels = |image: &Image| Some(image.clone().try_into_dynamic().ok()?.to_rgba8());
    let base = pixels(base)?;
    let (width, height) = base.dimensions();
    let mut seen: Vec<&Image> = Vec::new();
    let mut masks = Vec::new();
    let mut laid = Vec::with_capacity(layers.len());
    for (mask, layer) in layers {
        let index = match seen
            .iter()
            .position(|earlier| std::ptr::eq(*earlier, *mask))
        {
            Some(index) => index,
            None => {
                let pixels = pixels(mask).filter(|mask| mask.dimensions() == (width, height))?;
                seen.push(mask);
                masks.push(pixels.into_raw());
                masks.len() - 1
            }
        };
        laid.push(Laid {
            mask: index,
            channel: layer.channel.min(3),
            inverted: layer.inverted,
            colour: layer.colour.0.map(|byte| LINEAR[byte as usize]),
            metal: layer.metal,
        });
    }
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
                    paint_row(&masks, &laid, finish, width, row, colour, Some(surface));
                })
        }
        None => rows.for_each(|(row, colour)| {
            paint_row(&masks, &laid, finish, width, row, colour, None);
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

/// A layer as a bake reads it: its mask among the decoded ones, and its colour in linear light.
struct Laid {
    mask: usize,
    channel: usize,
    inverted: bool,
    colour: [f32; 3],
    metal: bool,
}

/// Bakes row `row` of a paint `width` pixels wide into its `colour` and `surface` pixels.
fn paint_row(
    masks: &[Vec<u8>],
    layers: &[Laid],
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
            let bright = masks[layer.mask][index * 4 + layer.channel] as f32 / 255.0;
            let amount = if layer.inverted { 1.0 - bright } else { bright };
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
