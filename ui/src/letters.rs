//! The interface's letters drawn into egui's atlas ahead of the pages that show them. Drawn as they
//! are first shown, all the letters of a page new to the eye would hold up its first frame.

use egui::text::{LayoutJob, TextFormat};
use egui::{Context, FontId, Id};
use strum::VariantArray;

use crate::face::{Face, TextRole};

/// Draws the next few letters not yet drawn, in the fonts and sizes the interface is written in:
/// called every frame, all of them are drawn after some hundred.
pub fn draw_ahead(ctx: &Context) {
    let (id, pixels_per_point) = (Id::new("letters drawn ahead"), ctx.pixels_per_point());
    let ahead = ctx.data(|data| data.get_temp::<Ahead>(id));
    let ahead = ahead.filter(|ahead| ahead.pixels_per_point == pixels_per_point);
    let mut ahead = ahead.unwrap_or(Ahead {
        pixels_per_point,
        drawn: 0,
    });
    let fonts = fonts();
    let Some(font) = fonts.get(ahead.drawn / OF_A_FONT) else {
        return;
    };
    let of_font = ahead.drawn % OF_A_FONT;
    for place in of_font..(of_font + A_FRAME).min(OF_A_FONT) {
        let letter = letter(place / OFFSETS);
        let offset = (place % OFFSETS) as f32 / OFFSETS as f32 / pixels_per_point;
        let format = TextFormat {
            font_id: font.clone(),
            ..TextFormat::default()
        };
        let mut job = LayoutJob::default();
        job.append(letter, offset, format);
        ctx.fonts_mut(|fonts| fonts.layout_job(job));
        ahead.drawn += 1;
    }
    ctx.data_mut(|data| data.insert_temp(id, ahead));
}

/// How far the letters are drawn, for the size of pixel they are drawn at.
#[derive(Clone, Copy)]
struct Ahead {
    pixels_per_point: f32,
    drawn: usize,
}

const LETTERS: &str = "etaoinsrhldcumfpgwybvkxjqzETAOINSRHLDCUMFPGWYBVKXJQZ0123456789.,:;!?'\"()-+/%&*=<>[]{}_#@$|~^`\\";
/// What the interface's faces draw as one letter of its own where these stand side by side.
const JOINED: &[&str] = &["Th", "ff", "fi", "fl", "ffi", "ffl", "fj", "tt", "ti"];
/// Egui draws a letter anew at each quarter of a pixel it starts at.
const OFFSETS: usize = 4;
const OF_A_FONT: usize = (LETTERS.len() + JOINED.len()) * OFFSETS;
/// How many are drawn a frame: under a millisecond's work.
const A_FRAME: usize = 8;

fn letter(nth: usize) -> &'static str {
    match nth.checked_sub(LETTERS.len()) {
        Some(joined) => JOINED[joined],
        None => &LETTERS[nth..=nth],
    }
}

/// The fonts the interface is written in, each in its size.
fn fonts() -> Vec<FontId> {
    let bold = Face::BookBold.id(TextRole::Body.size());
    let roles = TextRole::VARIANTS.iter().map(|role| role.font_id());
    let mut fonts: Vec<FontId> = Vec::new();
    for font in roles.chain([bold]) {
        if !fonts.contains(&font) {
            fonts.push(font);
        }
    }
    fonts
}
