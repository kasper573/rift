use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

use crate::face::Face;
use crate::fonts;
use crate::glyph::Icon;

/// A line of text drawn in one of the faces as coverage, a byte per pixel row by row: what a
/// shader works text from. `size` is the em in pixels, as the interface sizes its text; `pad`
/// clear pixels ring the ink, room for an outline or a glow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

/// One stretch of a rastered line: words in a face, or an icon of the icon font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stretch<'a> {
    Words(Face, &'a str),
    Icon(Icon),
}

pub fn raster(face: Face, size: f32, text: &str, pad: u32) -> Raster {
    raster_line(size, &[Stretch::Words(face, text)], pad)
}

/// A line of `stretches` side by side, a gap between each two. An icon stands in the middle of
/// the line's height, as large as the words' capitals.
pub fn raster_line(size: f32, stretches: &[Stretch], pad: u32) -> Raster {
    let fonts: Vec<FontRef> = stretches
        .iter()
        .map(|stretch| {
            let bytes = match stretch {
                Stretch::Words(face, _) => fonts::bytes(*face),
                Stretch::Icon(icon) => icon.weight.font(),
            };
            FontRef::try_from_slice(bytes).expect("every face is a font")
        })
        .collect();
    let scale = |font: &FontRef| {
        let line = font.height_unscaled() / font.units_per_em().unwrap_or(1.0);
        PxScale::from(size * line)
    };
    let (ascent, descent) = stretches
        .iter()
        .zip(&fonts)
        .filter(|(stretch, _)| matches!(stretch, Stretch::Words(..)))
        .map(|(_, font)| {
            let scaled = font.as_scaled(scale(font));
            (scaled.ascent(), scaled.descent())
        })
        .fold(None, |most: Option<(f32, f32)>, (ascent, descent)| {
            Some(most.map_or((ascent, descent), |(a, d)| (a.max(ascent), d.min(descent))))
        })
        .unwrap_or((size * 0.8, size * -0.2));
    let height = (ascent - descent).ceil();
    let mut caret = 0.0;
    let mut glyphs = Vec::new();
    for (index, (stretch, font)) in stretches.iter().zip(&fonts).enumerate() {
        if index > 0 {
            caret += size * GAP;
        }
        let scaled = font.as_scaled(scale(font));
        match stretch {
            Stretch::Words(_, text) => {
                let mut previous = None;
                for ch in text.chars() {
                    let id = scaled.glyph_id(ch);
                    if let Some(previous) = previous {
                        caret += scaled.kern(previous, id);
                    }
                    let at = ab_glyph::point(caret, ascent);
                    glyphs.push((index, id.with_scale_and_position(scaled.scale(), at)));
                    caret += scaled.h_advance(id);
                    previous = Some(id);
                }
            }
            Stretch::Icon(icon) => {
                for ch in icon.glyph.chars() {
                    let id = scaled.glyph_id(ch);
                    let flat =
                        id.with_scale_and_position(scaled.scale(), ab_glyph::point(0.0, 0.0));
                    let Some(bounds) = font.outline_glyph(flat).map(|drawn| drawn.px_bounds())
                    else {
                        continue;
                    };
                    let at = ab_glyph::point(
                        caret - bounds.min.x,
                        (height - bounds.height()) / 2.0 - bounds.min.y,
                    );
                    glyphs.push((index, id.with_scale_and_position(scaled.scale(), at)));
                    caret += bounds.width();
                }
            }
        }
    }
    let width = caret.ceil() as u32 + 2 * pad;
    let height = height as u32 + 2 * pad;
    let mut coverage = vec![0; (width * height) as usize];
    for (index, glyph) in glyphs {
        let Some(outlined) = fonts[index].outline_glyph(glyph) else {
            continue;
        };
        let bounds = outlined.px_bounds();
        outlined.draw(|x, y, cover| {
            let x = bounds.min.x as i64 + i64::from(x) + i64::from(pad);
            let y = bounds.min.y as i64 + i64::from(y) + i64::from(pad);
            if (0..i64::from(width)).contains(&x) && (0..i64::from(height)).contains(&y) {
                let at = (y as u32 * width + x as u32) as usize;
                let ink = (cover.clamp(0.0, 1.0) * 255.0).round() as u8;
                coverage[at] = coverage[at].max(ink);
            }
        });
    }
    Raster {
        width,
        height,
        coverage,
    }
}

/// How far apart two stretches of a line stand, in ems.
const GAP: f32 = 0.22;
