//! How the ground is painted: every terrain its colour under the picture it repeats over the
//! ground, the pictures stacked as they load; and the meshes laid over the ground for what is drawn
//! on it.

use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::platform::collections::{HashMap, HashSet};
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

/// The ground's pictures scaled to the size they are all drawn at.
pub static SCALING: WorkKind = WorkKind::new("Scaling ground pictures", WorkStep::Preparing);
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

/// A ground whose pictures aren't all stacked: its layers, their pictures as far as they are in
/// hand, and those still being read or scaled.
#[derive(Component)]
pub struct GroundPictures {
    layers: Vec<GroundLayer>,
    in_hand: PicturesInHand,
    making: HashMap<PictureFile, PictureMaking>,
    stacking: Option<WorkTask<Image>>,
}

enum PictureMaking {
    Reading(Handle<Image>),
    Scaling(WorkTask<ScaledPicture>),
}

/// The pictures of a ground's layers, each by the file it is made from: white where the file
/// doesn't read.
type PicturesInHand = HashMap<PictureFile, ScaledPicture>;

/// A picture [`GROUND_PICTURE`] pixels square with its smaller copies down to a pixel, as bytes,
/// the largest first.
#[derive(Clone)]
struct ScaledPicture(Arc<[u8]>);

/// The pictures a ground is drawn with, where each lies in their stack, and the layers it is drawn
/// in.
#[derive(Component, Clone, Default)]
pub struct PicturePlaces {
    in_hand: PicturesInHand,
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
    let in_hand = || -> PicturesInHand {
        (grounds.iter(world))
            .flat_map(|(_, known)| known.in_hand.clone())
            .collect()
    };
    let in_hand = stacked.is_none().then(in_hand);
    let origin = *world.resource::<RenderOrigin>();
    let mut images = world.resource_mut::<Assets<Image>>();
    let (pictures, known, places) = match stacked {
        Some((pictures, known, places)) => (pictures, Some(known), places),
        None => (images.add(white()), None, vec![0; layers.len()]),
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
    let waiting =
        in_hand.map(|in_hand| GroundPictures::of(layers, in_hand, HashMap::default(), loading));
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
    let mut in_hand = known.in_hand.clone();
    let origin = *world.resource::<RenderOrigin>();
    let looks = phased(layers_image(&known.drawn, &places), &origin);
    let looks = world.resource_mut::<Assets<Image>>().add(looks);
    world.entity_mut(ground).insert(known);
    if let Some(mut draw) = world.get_mut::<GroundDraw>(ground) {
        draw.paint.layers = looks;
    }
    let waited = world.entity_mut(ground).take::<GroundPictures>();
    if lacking {
        let making = waited.map_or_else(HashMap::default, |waited| {
            in_hand.extend(waited.in_hand);
            waited.making
        });
        let loading = (world.resource::<Work>(), world.resource::<AssetServer>());
        let pictures = GroundPictures::of(layers, in_hand, making, loading);
        world.entity_mut(ground).insert(pictures);
    }
}

/// Whether the ground `ground` is drawn with every picture its layers have.
pub fn pictured(world: &World, ground: Entity) -> bool {
    !world.entity(ground).contains::<GroundPictures>()
}

impl GroundPictures {
    /// The pictures of `layers` on their way: those neither `in_hand` nor in the `making` are read
    /// from their files.
    fn of(
        layers: &[GroundLayer],
        mut in_hand: PicturesInHand,
        mut making: HashMap<PictureFile, PictureMaking>,
        (work, assets): (&Work, &AssetServer),
    ) -> GroundPictures {
        let files: HashSet<&PictureFile> = pictures_of(layers).collect();
        in_hand.retain(|file, _| files.contains(file));
        making.retain(|file, _| files.contains(file));
        for &file in &files {
            if in_hand.contains_key(file) || making.contains_key(file) {
                continue;
            }
            // Only the stack made of them is drawn with: read for the GPU too, each would be
            // copied to the render world and sent to the GPU for nothing.
            let reading = work
                .loads(assets, &crate::core::assets::TEXTURES)
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.asset_usage = RenderAssetUsages::MAIN_WORLD;
                })
                .load(file.path.clone());
            making.insert(file.clone(), PictureMaking::Reading(reading));
        }
        GroundPictures {
            layers: layers.to_vec(),
            in_hand,
            making,
            stacking: None,
        }
    }

    /// Takes on every picture as far as it has come: whether all of them are in hand.
    fn make(&mut self, (work, assets): (&Work, &AssetServer), images: &Assets<Image>) -> bool {
        let in_hand = &mut self.in_hand;
        self.making.retain(|file, making| {
            if let PictureMaking::Reading(reading) = making {
                let read = images.get(&*reading).cloned();
                if read.is_none() && !assets.load_state(&*reading).is_failed() {
                    return true;
                }
                let scaling = async move { ScaledPicture::of(read) };
                *making = PictureMaking::Scaling(work.spawn(&SCALING, scaling));
            }
            let PictureMaking::Scaling(scaling) = making else {
                return true;
            };
            let Some(scaled) = check_ready(scaling) else {
                return true;
            };
            in_hand.insert(file.clone(), scaled);
            false
        });
        self.making.is_empty()
    }

    /// The pictures in hand in the order they lie in their stack, over the white one.
    fn stacked(&self) -> Vec<(PictureFile, ScaledPicture)> {
        let mut listed = HashSet::new();
        pictures_of(&self.layers)
            .filter(|file| listed.insert(*file))
            .filter_map(|file| Some((file.clone(), self.in_hand.get(file)?.clone())))
            .collect()
    }
}

fn pictures_of(layers: &[GroundLayer]) -> impl Iterator<Item = &PictureFile> {
    layers
        .iter()
        .filter_map(|layer| Some(&layer.picture.as_ref()?.0))
}

/// Stacks every waiting ground's pictures once all of them are in hand: each scaled on a task of
/// its own and stacked on another, so the frames keep coming meanwhile.
pub(super) fn stack_pictures(
    mut waiting: Query<(Entity, &mut GroundPictures, &mut GroundDraw)>,
    origin: Res<RenderOrigin>,
    (work, assets): (Res<Work>, Res<AssetServer>),
    mut images: ResMut<Assets<Image>>,
    mut commands: Commands,
) {
    for (entity, mut ground, mut draw) in &mut waiting {
        if !ground.make((&work, &assets), &images) {
            continue;
        }
        if ground.stacking.is_none() {
            let pictures = ground.stacked().into_iter().map(|(_, picture)| picture);
            let pictures: Vec<ScaledPicture> = pictures.collect();
            ground.stacking = Some(work.spawn(&STACKING, async move { stack(&pictures) }));
            continue;
        }
        let Some(stack) = ground.stacking.as_mut().and_then(check_ready) else {
            continue;
        };
        let files = ground.stacked().into_iter().map(|(file, _)| file);
        let known = PicturePlaces {
            places: files.zip(1..).collect(),
            in_hand: std::mem::take(&mut ground.in_hand),
            drawn: ground.layers.clone(),
        };
        let places = known.of(&ground.layers).into_iter();
        let places: Vec<u32> = places.map(Option::unwrap_or_default).collect();
        draw.paint.pictures = images.add(stack);
        draw.paint.layers = images.add(phased(layers_image(&ground.layers, &places), &origin));
        (commands.entity(entity))
            .remove::<GroundPictures>()
            .insert(known);
    }
}

impl ScaledPicture {
    /// `read` scaled, or white where it is none or holds no picture.
    fn of(read: Option<Image>) -> ScaledPicture {
        let picture = read.and_then(|image| image.try_into_dynamic().ok());
        let side = GROUND_PICTURE;
        let mut level = picture.map_or_else(
            || RgbaImage::from_pixel(side, side, image::Rgba([255; 4])),
            |picture| imageops::resize(&picture.to_rgba8(), side, side, FilterType::Triangle),
        );
        let mut bytes = Vec::new();
        loop {
            bytes.extend_from_slice(level.as_raw());
            if level.width() == 1 {
                return ScaledPicture(bytes.into());
            }
            let half = level.width() / 2;
            level = imageops::resize(&level, half, half, FilterType::Triangle);
        }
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

/// `pictures` stacked over a white one, every one with its smaller copies, for the ground to draw
/// sharp up close and calm far off; repeating every way.
fn stack(pictures: &[ScaledPicture]) -> Image {
    let white = ScaledPicture::of(None);
    let layers: Vec<&[u8]> = (std::iter::once(&white).chain(pictures))
        .map(|picture| &*picture.0)
        .collect();
    let mut image = stack_of(GROUND_PICTURE, layers.len() as u32);
    image.data = Some(layers.concat());
    image
}

/// The picture a ground draws until its own are stacked: a white pixel.
fn white() -> Image {
    let mut image = stack_of(1, 1);
    image.data = Some(vec![255; 4]);
    image
}

/// A stack of `layers` pictures `side` pixels square with their smaller copies, holding nothing
/// yet.
fn stack_of(side: u32, layers: u32) -> Image {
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
    image.texture_descriptor.mip_level_count = side.ilog2() + 1;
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
