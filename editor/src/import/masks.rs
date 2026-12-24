//! A mask that tells several paints apart by colour, parted into a grey picture for each, as the
//! paints of a body are laid.

use std::io::Cursor;

use image::{GrayImage, ImageFormat, Luma};

/// How far apart the parts of a colour may be for it to still be grey.
const GREY: u8 = 8;

/// The picture `bytes` as a grey picture where it is red, green, blue and black each, none for a
/// colour it lacks; or why it isn't one of several colours.
pub fn split(bytes: &[u8]) -> Result<[Option<Vec<u8>>; 4], String> {
    let picture = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    let picture = picture.to_rgba8();
    let coloured = picture.pixels().any(|pixel| {
        let [red, green, blue, _] = pixel.0;
        let (least, most) = (red.min(green).min(blue), red.max(green).max(blue));
        most - least > GREY
    });
    if !coloured {
        return Err("It is grey, so it masks one paint: choose it on that paint".to_owned());
    }
    let (width, height) = picture.dimensions();
    let part = |of: fn([u8; 4]) -> u8| {
        let part = GrayImage::from_fn(width, height, |x, y| Luma([of(picture.get_pixel(x, y).0)]));
        if part.pixels().all(|pixel| pixel.0[0] <= GREY) {
            return Ok(None);
        }
        let mut written = Cursor::new(Vec::new());
        part.write_to(&mut written, ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        Ok::<_, String>(Some(written.into_inner()))
    };
    Ok([
        part(|[red, ..]| red)?,
        part(|[_, green, ..]| green)?,
        part(|[_, _, blue, _]| blue)?,
        part(|[red, green, blue, seen]| seen.min(u8::MAX - red.max(green).max(blue)))?,
    ])
}
