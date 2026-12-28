use std::io::{self, Cursor};

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, AssetPath, AssetServer, LoadContext, RenderAssetUsages};
use bevy::image::{Image, ImageLoaderSettings};
use bevy::reflect::TypePath;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

use crate::core::content::AssetKind;

/// Reads a PNG as an image of RGBA bytes, in sRGB unless its settings ask for linear light.
#[derive(TypePath)]
pub struct PngLoader;

impl AssetLoader for PngLoader {
    type Asset = Image;
    type Settings = ImageLoaderSettings;
    type Error = io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        settings: &ImageLoaderSettings,
        _: &mut LoadContext<'_>,
    ) -> Result<Image, io::Error> {
        let mut encoded = Vec::new();
        reader.read_to_end(&mut encoded).await?;
        let mut image = decode_png(&encoded, settings.is_srgb, settings.asset_usage)?;
        image.sampler = settings.sampler.clone();
        Ok(image)
    }

    fn extensions(&self) -> &[&str] {
        AssetKind::Image.extensions()
    }
}

/// The picture at `path` among the game's assets, in sRGB, read and decoded here: for work off the
/// frame that makes something else of it, which as an asset would first be copied out on the frame.
pub async fn read_image(assets: &AssetServer, path: &str) -> Result<Image, String> {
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

/// A PNG's pixels as an image of RGBA bytes, in sRGB when `srgb` and in linear light otherwise.
pub fn decode_png(encoded: &[u8], srgb: bool, usage: RenderAssetUsages) -> io::Result<Image> {
    let mut decoder = png::Decoder::new(Cursor::new(encoded));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let (width, height) = (reader.info().width, reader.info().height);
    let (color, _) = reader.output_color_type();
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    while let Some(row) = reader.next_row().map_err(io::Error::other)? {
        match color {
            png::ColorType::Rgba => pixels.extend_from_slice(row.data()),
            png::ColorType::GrayscaleAlpha => {
                for pixel in row.data().as_chunks::<2>().0 {
                    pixels.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
                }
            }
            other => {
                return Err(io::Error::other(format!(
                    "a PNG of {other:?} samples after normalising"
                )));
            }
        }
    }
    let format = if srgb {
        TextureFormat::Rgba8UnormSrgb
    } else {
        TextureFormat::Rgba8Unorm
    };
    Ok(Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        format,
        usage,
    ))
}
