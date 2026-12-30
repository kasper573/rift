pub mod actors;
pub mod effects;
pub mod props;

use std::collections::{BTreeSet, HashMap};
use ui::egui;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::gpu_readback::ReadbackComplete;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy_egui::{EguiTextureHandle, EguiUserTextures};

use engine::core::content::{ContentFile, ImageRef, table_of};
use engine::core::gui::{GuiImage, ImageSource};
use engine::core::render::SurfaceFinish;
use engine::core::render::world::paint::{Mask, Paint, bake};
use engine::core::vfx::VfxDef;
use engine::systems::actor::BodyDef;
use engine::systems::area::prop::PropDef;
use engine::systems::npc::NpcDef;
use image::RgbaImage;
use image::imageops::FilterType;
use ui::egui::{ColorImage, TextureHandle, TextureOptions};

use crate::project::ProjectFiles;

/// What stands for things nobody drew a picture of: pictures the game's renderer made of them.
#[derive(Default)]
pub struct Renders {
    pub props: props::PropThumbnails,
    pub effects: effects::EffectStills,
    pub actors: actors::ActorStills,
}

impl Renders {
    /// Whether the things of `table` are pictured so.
    pub fn picture(table: &str) -> bool {
        [PropDef::TABLE, VfxDef::TABLE, NpcDef::TABLE, BodyDef::TABLE].contains(&table)
    }

    /// The picture of the thing at `path`, made before long when there is none yet.
    pub fn of(&mut self, ctx: &egui::Context, path: &str) -> Option<egui::TextureId> {
        match table_of(path)? {
            PropDef::TABLE => self.props.thumbnail(path),
            VfxDef::TABLE => self.effects.still(ctx, path),
            NpcDef::TABLE | BodyDef::TABLE => self.actors.still(ctx, path),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Thumbnails {
    entries: HashMap<String, Entry>,
    /// Each picture's size in pixels as its header says, by path, with the hash it was read at.
    dimensions: HashMap<String, (String, Option<[u32; 2]>)>,
    pub renders: Renders,
}

enum Entry {
    Decoded(Thumbnail),
    Undecodable { hash: String },
}

#[derive(Clone)]
pub struct Thumbnail {
    pub texture: TextureHandle,
    /// The picture's own size in pixels, which a texture too big for the GPU is drawn down from.
    pub size: [usize; 2],
    pub hash: String,
}

/// A project's pictures, for drawing the engine's own gui in the editor.
pub(crate) struct ProjectImages<'a> {
    pub ctx: &'a egui::Context,
    pub files: &'a ProjectFiles,
    pub thumbnails: &'a mut Thumbnails,
}

impl ImageSource for ProjectImages<'_> {
    fn image(&mut self, asset: &ImageRef) -> Option<GuiImage> {
        let thumb = self
            .thumbnails
            .image(self.ctx, self.files, asset.as_str())?;
        Some(GuiImage {
            texture: thumb.texture.id(),
            size: thumb.texture.size_vec2(),
            path: asset.as_str().to_owned(),
        })
    }
}

pub const ICON: u32 = 32;
pub(crate) const FULL_UV: egui::Rect =
    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));

impl Thumbnails {
    pub fn image(
        &mut self,
        ctx: &egui::Context,
        files: &ProjectFiles,
        path: &str,
    ) -> Option<Thumbnail> {
        let mut unlimited = u32::MAX;
        self.image_within(ctx, files, path, &mut unlimited)
    }

    /// The size in pixels of the picture at `path`, read from its header without decoding it.
    pub fn dimensions(&mut self, files: &ProjectFiles, path: &str) -> Option<[u32; 2]> {
        let hash = files.stamp_of(path)?.to_string();
        if let Some((known, dimensions)) = self.dimensions.get(path)
            && *known == hash
        {
            return *dimensions;
        }
        let dimensions = image::ImageReader::new(std::io::Cursor::new(&files.get(path)?[..]))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .map(|(width, height)| [width, height]);
        self.dimensions.insert(path.to_owned(), (hash, dimensions));
        dimensions
    }

    pub fn image_within(
        &mut self,
        ctx: &egui::Context,
        files: &ProjectFiles,
        path: &str,
        budget: &mut u32,
    ) -> Option<Thumbnail> {
        let file = path.to_owned();
        self.load(ctx, files, file.clone(), file, budget, Some)
    }

    /// The texture `paint` makes, baked from the project's pictures as the game bakes it.
    pub fn painted(
        &mut self,
        ctx: &egui::Context,
        files: &ProjectFiles,
        paint: &Paint,
        finish: SurfaceFinish,
    ) -> Option<Thumbnail> {
        let key = format!("paint:{paint:?}");
        let paths: BTreeSet<&str> = std::iter::once(paint.base.as_str())
            .chain(paint.layers.iter().map(|layer| layer.mask.as_str()))
            .collect();
        let hash = paths
            .iter()
            .map(|path| files.stamp_of(path).map(|stamp| stamp.to_string()))
            .collect::<Option<Vec<String>>>()?
            .join(" ");
        match self.entries.get(&key) {
            Some(Entry::Decoded(thumb)) if thumb.hash == hash => return Some(thumb.clone()),
            Some(Entry::Undecodable { hash: known }) if *known == hash => return None,
            _ => {}
        }
        let picture = |path: &str| {
            let decoded = image::load_from_memory(&files.get(path)?).ok()?;
            let usage = RenderAssetUsages::default();
            Some(Image::from_dynamic(decoded, true, usage))
        };
        let bakes = || {
            let mut masks: HashMap<&str, Mask> = HashMap::default();
            for layer in &paint.layers {
                if !masks.contains_key(layer.mask.as_str()) {
                    masks.insert(&layer.mask, Mask::of(picture(&layer.mask)?)?);
                }
            }
            let layers: Vec<_> = (paint.layers.iter())
                .map(|layer| (&masks[layer.mask.as_str()], layer))
                .collect();
            let baked = bake(picture(&paint.base)?, &layers, finish)?;
            baked.colour.try_into_dynamic().ok()
        };
        let baked = bakes();
        let max_side = ctx.input(|i| i.max_texture_side) as u32;
        let thumb = baked.map(|image| {
            let image = image.into_rgba8();
            let size = [image.width() as usize, image.height() as usize];
            Thumbnail {
                texture: ctx.load_texture(
                    key.clone(),
                    to_color_image(shrink(image, max_side)),
                    TextureOptions::LINEAR,
                ),
                size,
                hash: hash.clone(),
            }
        });
        let entry = match &thumb {
            Some(thumb) => Entry::Decoded(thumb.clone()),
            None => Entry::Undecodable { hash },
        };
        self.entries.insert(key, entry);
        thumb
    }

    /// The `frame`th cell, each `size` pixels, of the sheet at `path`, cut down to the pixels it
    /// draws, so what it shows fills the room it is given.
    pub fn icon(
        &mut self,
        ctx: &egui::Context,
        files: &ProjectFiles,
        path: &str,
        budget: &mut u32,
    ) -> Option<Thumbnail> {
        let file = path.to_owned();
        let key = format!("icon:{file}");
        self.load(ctx, files, key, file, budget, |image| {
            Some(shrink(image, ICON))
        })
    }

    fn load(
        &mut self,
        ctx: &egui::Context,
        files: &ProjectFiles,
        key: String,
        file: String,
        budget: &mut u32,
        prepare: impl FnOnce(RgbaImage) -> Option<RgbaImage>,
    ) -> Option<Thumbnail> {
        let hash = files.stamp_of(&file)?.to_string();
        match self.entries.get(&key) {
            Some(Entry::Decoded(thumb)) if thumb.hash == hash => return Some(thumb.clone()),
            Some(Entry::Undecodable { hash: known }) if *known == hash => return None,
            _ => {}
        }
        if *budget == 0 {
            ctx.request_repaint();
            return None;
        }
        *budget -= 1;
        let max_side = ctx.input(|i| i.max_texture_side) as u32;
        let bytes = files.get(&file)?;
        let thumb = decode(&bytes).and_then(prepare).map(|image| {
            let size = [image.width() as usize, image.height() as usize];
            let image = to_color_image(shrink(image, max_side));
            Thumbnail {
                texture: ctx.load_texture(key.clone(), image, TextureOptions::NEAREST),
                size,
                hash: hash.clone(),
            }
        });
        let entry = match &thumb {
            Some(thumb) => Entry::Decoded(thumb.clone()),
            None => Entry::Undecodable { hash },
        };
        self.entries.insert(key, entry);
        thumb
    }
}

pub fn uv(size: [usize; 2], x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
    let (sw, sh) = (size[0] as f32, size[1] as f32);
    egui::Rect::from_min_max(
        egui::pos2(x / sw, y / sh),
        egui::pos2((x + w) / sw, (y + h) / sh),
    )
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    image::load_from_memory(bytes)
        .ok()
        .map(|image| image.into_rgba8())
}

fn to_color_image(image: RgbaImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

fn shrink(image: RgbaImage, longest: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    if w <= longest && h <= longest {
        return image;
    }
    let scale = longest as f64 / w.max(h) as f64;
    let sw = ((w as f64 * scale).round() as u32).max(1);
    let sh = ((h as f64 * scale).round() as u32).max(1);
    image::imageops::resize(&image, sw, sh, FilterType::Nearest)
}

/// What the renderer read back of a thumbnail, kept until the thumbnails that asked take it.
#[derive(Resource, Default)]
pub struct ReadThumbnails(Vec<(Entity, Vec<u8>)>);

/// Takes what the renderer read back, for the thumbnails to pick up on their next frame.
pub fn took(read: On<ReadbackComplete>, mut taken: ResMut<ReadThumbnails>, mut commands: Commands) {
    taken.0.push((read.entity, read.data.clone()));
    commands.entity(read.entity).despawn();
}

/// Keeps `pixels`, a picture `side` wide and high, for the interface to draw.
pub(crate) fn keep(
    world: &mut World,
    pixels: Vec<u8>,
    side: u32,
) -> (egui::TextureId, Handle<Image>) {
    let mut image = Image::new(
        Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::linear();
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let texture = world
        .resource_mut::<EguiUserTextures>()
        .add_image(EguiTextureHandle::Strong(image.clone()));
    (texture, image)
}

/// The pixels read back for `readback`, once they are.
pub(crate) fn taken(world: &mut World, readback: Entity) -> Option<Vec<u8>> {
    let mut read = world.resource_mut::<ReadThumbnails>();
    let index = read.0.iter().position(|(entity, _)| *entity == readback)?;
    Some(read.0.remove(index).1)
}
