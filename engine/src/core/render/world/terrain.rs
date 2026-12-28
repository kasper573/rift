//! How the ground is painted: every terrain its colour under the picture it repeats over the
//! ground, the pictures stacked as they load; and the meshes laid over the ground for what is drawn
//! on it.

use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
    TextureViewDimension,
};
use bevy::tasks::futures::check_ready;
use image::RgbaImage;
use image::imageops::{self, FilterType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::gpu::draw::{GroundDraw, GroundPaint};
use super::liquid::{self, LiquidOptics};
use super::material::SurfaceFinish;
use crate::core::content::FileHash;
use crate::core::ground::SAMPLES_PER_METER;
use crate::core::math::Pos;
use crate::core::render::RenderOrigin;
use crate::core::units::Meters;
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};

/// The ground's pictures stacked into the one its draw reads.
pub static STACKING: WorkKind = WorkKind::new("Stacking ground pictures", WorkStep::Preparing);

/// The side of every picture laid over the ground, in pixels: all one size, so the ground draws
/// them from one stack.
pub const GROUND_PICTURE: u32 = 512;
/// How steeply a picture may be seen and stay sharp, in times the texels a pixel reads along the
/// ground.
const SHARPNESS: u16 = 16;

/// How one terrain paints the ground: its colour, the picture laid over it, if any, repeating
/// every `tile` metres, its shades multiplied into the colour, how its colour strays in broad
/// patches, how it looks soaked, if rain or a shoreline wets it, and how much of itself it gives
/// the liquid over it.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundLayer {
    pub color: LinearRgba,
    pub picture: Option<(PictureFile, Meters)>,
    pub mottle: Option<Mottle>,
    pub wet: Option<WetLook>,
    pub silt: f32,
}

/// A picture by the file it is read from, and what the file holds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PictureFile {
    pub path: String,
    pub holds: FileHash,
}

/// How a terrain's colour strays over the ground in broad patches about `across` wide, brighter
/// and darker by up to `strength` of itself, and again in finer patches down to an eighth as wide,
/// each finer one fainter: so a wide stretch of one terrain doesn't lie at one tone under its
/// picture's every repeat, whether it is seen from a stride off or across a valley.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Mottle {
    /// How wide the broadest patches of lighter and darker ground are.
    pub across: Meters,
    /// How far the colour strays, from 0 to 1.
    pub strength: f32,
}

/// How a surface looks soaked through: `darkening` of its colour left, 0 to 1, as wet earth
/// darkens, and as rough as `roughness`, 0 a mirror to 1 matte, as liquid films it; between its
/// own look and this as it lies wet.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct WetLook {
    /// How much of its colour is left when soaked, from 0 to 1.
    #[schemars(title = "Colour left")]
    pub darkening: f32,
    /// How rough it is when soaked, from a mirror at 0 to matte at 1.
    pub roughness: f32,
}

/// A ground whose pictures are still loading, or being stacked once they have: its layers, and
/// each picture in their order.
#[derive(Component)]
pub struct GroundPictures {
    layers: Vec<GroundLayer>,
    loading: Vec<Handle<Image>>,
    stacking: Option<WorkTask<StackedPictures>>,
}

/// The pictures of a ground's layers as one stack, and where in it each layer's lies: at the white
/// one where it has none.
struct StackedPictures {
    stack: Image,
    places: Vec<u32>,
}

/// Where the pictures a ground is drawn with lie in their stack, each by its file, and the layers
/// it is drawn in.
#[derive(Component, Clone, Default)]
pub struct PicturePlaces {
    places: HashMap<PictureFile, u32>,
    drawn: Vec<GroundLayer>,
}

impl PicturePlaces {
    /// Where the picture of each of `layers` lies, at the white one where it has none: none for
    /// one the stack doesn't hold.
    fn of(&self, layers: &[GroundLayer]) -> Vec<Option<u32>> {
        layers.iter().map(|layer| self.place(layer)).collect()
    }

    fn place(&self, layer: &GroundLayer) -> Option<u32> {
        match &layer.picture {
            Some((picture, _)) => self.places.get(picture).copied(),
            None => Some(0),
        }
    }
}

/// Has the ground `ground` drawn in `layers` under `liquids`, wearing `finish`: with the pictures
/// another ground is drawn with where they hold all of its own, and else white under its colours
/// until its own are stacked.
pub fn paint(
    world: &mut World,
    ground: Entity,
    layers: &[GroundLayer],
    liquids: &[LiquidOptics],
    finish: &SurfaceFinish,
    board: Handle<Image>,
) {
    let mut grounds = world.query::<(&GroundDraw, &PicturePlaces)>();
    let stacked = grounds.iter(world).find_map(|(draw, known)| {
        let places: Option<Vec<u32>> = known.of(layers).into_iter().collect();
        Some((draw.paint.pictures.clone(), known.clone(), places?))
    });
    let origin = *world.resource::<RenderOrigin>();
    let mut images = world.resource_mut::<Assets<Image>>();
    let (pictures, known, places) = match stacked {
        Some((pictures, known, places)) => (pictures, Some(known), places),
        None => (images.add(stack(1, &[])), None, vec![0; layers.len()]),
    };
    let paint = GroundPaint {
        pictures,
        layers: images.add(phased(layers_image(layers, &places), &origin)),
        liquids: images.add(liquid::looks_image(liquids)),
        board,
        roughness: finish.roughness,
        reflectance: finish.reflectance,
    };
    let draw = GroundDraw {
        paint,
        sheets: Arc::new([]),
    };
    let loading = (world.resource::<Work>(), world.resource::<AssetServer>());
    let waiting = (known.is_none()).then(|| ground_pictures(layers, loading));
    let mut ground = world.entity_mut(ground);
    ground.insert((
        draw,
        PicturePlaces {
            drawn: layers.to_vec(),
            ..known.unwrap_or_default()
        },
    ));
    if let Some(waiting) = waiting {
        ground.insert(waiting);
    }
}

/// Paints the ground `ground` draws in `layers` in place of those it is painted in: at once with
/// the pictures it is drawn with. Until all of theirs are stacked, a layer whose picture isn't
/// among them is drawn as the one it is `another_look` of was, or in its colour alone where it is
/// of none.
pub fn repaint(
    world: &mut World,
    ground: Entity,
    layers: &[GroundLayer],
    another_look: impl Fn(usize) -> bool,
) {
    let mut known = (world.get::<PicturePlaces>(ground).cloned()).unwrap_or_default();
    let lacking = known.of(layers).contains(&None);
    let drawn = (layers.iter().enumerate()).map(|(at, layer)| {
        let was = known.drawn.get(at).filter(|_| another_look(at));
        match known.place(layer) {
            Some(_) => layer,
            None => was.unwrap_or(layer),
        }
    });
    known.drawn = drawn.cloned().collect();
    let places = known.of(&known.drawn).into_iter();
    let places: Vec<u32> = places.map(Option::unwrap_or_default).collect();
    let origin = *world.resource::<RenderOrigin>();
    let looks = phased(layers_image(&known.drawn, &places), &origin);
    let looks = world.resource_mut::<Assets<Image>>().add(looks);
    world.entity_mut(ground).insert(known);
    if let Some(mut draw) = world.get_mut::<GroundDraw>(ground) {
        draw.paint.layers = looks;
    }
    if lacking {
        let loading = (world.resource::<Work>(), world.resource::<AssetServer>());
        let pictures = ground_pictures(layers, loading);
        world.entity_mut(ground).insert(pictures);
    } else {
        world.entity_mut(ground).remove::<GroundPictures>();
    }
}

/// Whether the ground `ground` is drawn with every picture its layers have.
pub fn pictured(world: &World, ground: Entity) -> bool {
    !world.entity(ground).contains::<GroundPictures>()
}

/// What waits for the pictures of `layers` to load, to paint the ground with them once they are
/// stacked.
fn ground_pictures(
    layers: &[GroundLayer],
    (work, assets): (&Work, &AssetServer),
) -> GroundPictures {
    let loading = layers
        .iter()
        .filter_map(|layer| {
            let picture = layer.picture.as_ref()?.0.path.clone();
            // Only the stack made of them is drawn with: read for the GPU too, each would be
            // copied to the render world and sent to the GPU for nothing.
            let reading = work
                .loads(assets, &crate::core::assets::TEXTURES)
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.asset_usage = RenderAssetUsages::MAIN_WORLD;
                })
                .load(picture);
            Some(reading)
        })
        .collect();
    GroundPictures {
        layers: layers.to_vec(),
        loading,
        stacking: None,
    }
}

/// Stacks every waiting ground's pictures once they have all loaded, or failed, which leaves
/// that terrain unpictured: on a task, so the frames keep coming while each is scaled down level
/// by level.
pub(super) fn stack_pictures(
    mut waiting: Query<(Entity, &mut GroundPictures, &mut GroundDraw)>,
    origin: Res<RenderOrigin>,
    (work, assets): (Res<Work>, Res<AssetServer>),
    mut images: ResMut<Assets<Image>>,
    mut commands: Commands,
) {
    for (entity, mut ground, mut draw) in &mut waiting {
        if let Some(task) = &mut ground.stacking {
            let Some(StackedPictures { stack, places }) = check_ready(task) else {
                continue;
            };
            let files = (ground.layers.iter()).map(|layer| Some(layer.picture.as_ref()?.0.clone()));
            let known = (files.zip(&places))
                .filter_map(|(file, &place)| Some((file?, place)))
                .collect();
            draw.paint.pictures = images.add(stack);
            draw.paint.layers = images.add(phased(layers_image(&ground.layers, &places), &origin));
            (commands.entity(entity))
                .remove::<GroundPictures>()
                .insert(PicturePlaces {
                    places: known,
                    drawn: ground.layers.clone(),
                });
            continue;
        }
        if ground
            .loading
            .iter()
            .any(|picture| images.get(picture).is_none() && !assets.load_state(picture).is_failed())
        {
            continue;
        }
        let loaded: Vec<Option<Image>> = ground
            .loading
            .iter()
            .map(|picture| images.get(picture).cloned())
            .collect();
        let layers = ground.layers.clone();
        ground.stacking = Some(work.spawn(&STACKING, async move { stacked(&layers, loaded) }));
    }
}

/// The pictures of `layers`, `loaded` in their order, stacked.
fn stacked(layers: &[GroundLayer], loaded: Vec<Option<Image>>) -> StackedPictures {
    let mut loaded = loaded.into_iter().map(|image| {
        let image = image?.try_into_dynamic().ok()?;
        Some(imageops::resize(
            &image.to_rgba8(),
            GROUND_PICTURE,
            GROUND_PICTURE,
            FilterType::Triangle,
        ))
    });
    let mut stacked = Vec::new();
    let places: Vec<u32> = layers
        .iter()
        .map(|layer| {
            let picture = layer.picture.as_ref().and_then(|_| loaded.next().flatten());
            picture.map_or(0, |picture| {
                stacked.push(picture);
                stacked.len() as u32
            })
        })
        .collect();
    StackedPictures {
        stack: stack(GROUND_PICTURE, &stacked),
        places,
    }
}

/// Keeps where each terrain's picture repeats from as the origin moves, so the ground's pictures
/// stay where they lie on the ground.
pub(super) fn phase_pictures(
    origin: Res<RenderOrigin>,
    grounds: Query<&GroundDraw>,
    mut images: ResMut<Assets<Image>>,
) {
    if !origin.is_changed() {
        return;
    }
    for draw in &grounds {
        if let Some(mut layers) = images.get_mut(&draw.paint.layers) {
            *layers = phased(layers.clone(), &origin);
        }
    }
}

/// `layers`, as [`layers_image`] lays them, with each terrain's picture and mottle laid from where
/// the ground's corner puts them, told from `origin`: in the fourth row, how far into a stretch of
/// [`PICTURE_STRETCH`] tiles of its picture the origin lies, east and south, in tiles, and the
/// stretch's span; in the fifth, how far into [`MOTTLE_PERIOD`] of its mottle's patches the
/// origin lies, east and south, in patches, and that period. Worked out in the world's own
/// metres, so it holds however far out the origin is.
fn phased(mut layers: Image, origin: &RenderOrigin) -> Image {
    let width = layers.width() as usize;
    let Some(data) = layers.data.as_mut() else {
        return layers;
    };
    let texel = |row: usize, column: usize| (row * width + column) * 16;
    for column in 0..width {
        let at = texel(0, column) + 12;
        let tile = f64::from(f32::from_le_bytes([
            data[at],
            data[at + 1],
            data[at + 2],
            data[at + 3],
        ]));
        let into = |along: f64| ((along / tile).rem_euclid(PICTURE_STRETCH)) as f32;
        let phase = [
            into(origin.at().x),
            into(origin.at().y),
            PICTURE_STRETCH as f32,
            0.0,
        ];
        let at = texel(3, column);
        for (index, value) in phase.into_iter().enumerate() {
            data[at + index * 4..at + index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        let at = texel(1, column) + 8;
        let across = f64::from(f32::from_le_bytes([
            data[at],
            data[at + 1],
            data[at + 2],
            data[at + 3],
        ]));
        let into = |along: f64| ((along / across).rem_euclid(MOTTLE_PERIOD)) as f32;
        let phase = [
            into(origin.at().x),
            into(origin.at().y),
            MOTTLE_PERIOD as f32,
            0.0,
        ];
        let at = texel(4, column);
        for (index, value) in phase.into_iter().enumerate() {
            data[at + index * 4..at + index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    layers
}

/// Each layer's colour and tile in the first row; the place of its picture in the stack, its silt
/// and its mottle's width and strength in the second; how it looks soaked in the third; and the
/// fourth and fifth rows for [`phased`] to fill.
fn layers_image(layers: &[GroundLayer], places: &[u32]) -> Image {
    let looks = layers.iter().map(|layer| {
        let tile = layer
            .picture
            .as_ref()
            .map_or(1.0, |(_, tile)| tile.0 as f32);
        [layer.color.red, layer.color.green, layer.color.blue, tile]
    });
    let places = places.iter().zip(layers).map(|(&place, layer)| {
        let (across, strength) = layer.mottle.map_or((1.0, 0.0), |mottle| {
            (mottle.across.0 as f32, mottle.strength)
        });
        [place as f32, layer.silt, across, strength]
    });
    let soaked = layers.iter().map(|layer| match layer.wet {
        Some(wet) => [wet.darkening, wet.roughness, 1.0, 0.0],
        None => [1.0, 1.0, 0.0, 0.0],
    });
    let phases = layers.iter().map(|_| [0.0; 4]);
    let mottles = layers.iter().map(|_| [0.0; 4]);
    let data = looks
        .chain(places)
        .chain(soaked)
        .chain(phases)
        .chain(mottles)
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    Image::new(
        Extent3d {
            width: layers.len().max(1) as u32,
            height: 5,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba32Float,
        // Kept in the main world as well, where the phases are written as the origin moves.
        RenderAssetUsages::default(),
    )
}

/// `pictures`, each `side` pixels square, stacked over a white one, every one with its smaller
/// copies down to a pixel, for the ground to draw sharp up close and calm far off; repeating
/// every way.
fn stack(side: u32, pictures: &[RgbaImage]) -> Image {
    let white = RgbaImage::from_pixel(side, side, image::Rgba([255; 4]));
    let levels = side.max(1).ilog2() + 1;
    let layers = pictures.len() as u32 + 1;
    let data = std::iter::once(&white)
        .chain(pictures)
        .flat_map(|picture| {
            (0..levels).scan(picture.clone(), |level, _| {
                let bytes = level.as_raw().clone();
                let half = (level.width() / 2).max(1);
                *level = imageops::resize(level, half, half, FilterType::Triangle);
                Some(bytes)
            })
        })
        .flatten()
        .collect();
    let mut image = Image::new_uninit(
        Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels;
    image.data = Some(data);
    image.data_order = TextureDataOrder::LayerMajor;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        anisotropy_clamp: SHARPNESS,
        ..ImageSamplerDescriptor::linear()
    });
    image
}

/// A patch `size` metres across, centred on `at` and turned by `yaw`, as a grid of quads half a
/// metre apart laid `lift` above what stands as high as `height` says, for what is drawn on the
/// ground or the liquid over it. Its uv runs 0..1 over the patch, y down as a picture's does.
pub fn patch(
    height: impl Fn(Pos<Meters>) -> Meters,
    origin: &RenderOrigin,
    at: Vec2,
    size: Vec2,
    yaw: f32,
    lift: f32,
) -> Mesh {
    let step = 1.0 / SAMPLES_PER_METER as f32;
    let across = ((size.x / step).ceil() as u32).max(1) + 1;
    let down = ((size.y / step).ceil() as u32).max(1) + 1;
    let (sin, cos) = yaw.sin_cos();
    let mut positions = Vec::with_capacity((across * down) as usize);
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut uvs = Vec::with_capacity(positions.capacity());
    for row in 0..down {
        for column in 0..across {
            let u = column as f32 / (across - 1) as f32;
            let v = row as f32 / (down - 1) as f32;
            let local = Vec2::new((u - 0.5) * size.x, (v - 0.5) * size.y);
            let turned = Vec2::new(local.x * cos - local.y * sin, local.x * sin + local.y * cos);
            let ground = at + turned;
            let height = height(origin.ground_pos(Vec3::new(ground.x, 0.0, ground.y))).0 as f32;
            positions.push([ground.x, height + lift, ground.y]);
            normals.push([0.0, 1.0, 0.0]);
            uvs.push([u, v]);
        }
    }
    let indices: Vec<u32> = grid_indices(across, down).collect();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(indices))
}

/// The triangles of a grid of vertices `across` × `down`, laid row by row: two a quad, each wound
/// to face up.
pub(super) fn grid_indices(across: u32, down: u32) -> impl Iterator<Item = u32> {
    (0..down.saturating_sub(1)).flat_map(move |row| {
        (0..across.saturating_sub(1)).flat_map(move |column| {
            let corner = row * across + column;
            let (east, south, far) = (corner + 1, corner + across, corner + across + 1);
            [corner, south, east, east, south, far]
        })
    })
}

/// How many tiles of a terrain's picture the ground lays before its laying repeats: the picture
/// shows shifted in cells across the ground so its own repeat shows nowhere, and the cells' shifts
/// repeat only this far apart, farther than a repeat can be made out.
pub const PICTURE_STRETCH: f64 = 112.0;

/// How many of a terrain's mottle patches the ground lays before its mottle repeats: farther
/// than the eye can tell one patch from another.
pub const MOTTLE_PERIOD: f64 = 4096.0;
