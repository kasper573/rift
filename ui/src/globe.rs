//! The seat a globe of liquid sits in on the interface: the dark socket behind its glass, the
//! rim round it, a shield laid over the rim, the amount written over it, and the liquid drawn
//! flat for when nothing lights it.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::face::Face;
use crate::glyph::{self, Halo};
use crate::{ink, slip};

/// How wide a globe is in its seat, rim and all.
pub const SIZE: f32 = 72.0;
/// How far from its middle a globe's glass reaches.
pub const GLASS: f32 = SIZE / 2.0 - RIM;

/// The socket a globe's glass stands in, under the globe itself.
pub fn socket(painter: &Painter, center: Pos2) {
    let radius = SIZE / 2.0;
    let around = Rect::from_center_size(center, Vec2::splat(SIZE));
    painter.add(slip::SHADOW.as_shape(around, CornerRadius::same(radius as u8)));
    painter.circle_filled(center, radius, ink::FRAME);
    painter.circle_filled(center, GLASS, HOLLOW);
}

/// The rim round a globe, over the globe itself. One that warns beats in the warning's colour.
pub fn rim(painter: &Painter, center: Pos2, warns: bool, seconds: f64) {
    let beat = if warns { beat(seconds) } else { 0.0 };
    painter.circle_stroke(
        center,
        SIZE / 2.0 - 2.0,
        Stroke::new(2.0 + beat, ink::on(ink::GOLD, WARNING, beat)),
    );
}

/// A shield round a globe's rim, over the rim: an arc clockwise from the top, a full turn for each
/// of `laps`. Each lap lies over the one before it, in the other of two tones, and the arc's
/// leading end carries a bright tip. As the last of a shield goes, the stripe `flare`s toward the
/// tip's brightness, from none to all.
pub fn shield(painter: &Painter, center: Pos2, laps: f32, flare: f32) {
    if laps <= 0.0 {
        return;
    }
    let (whole, part) = (laps.floor(), laps.fract());
    if whole >= 1.0 {
        let under = Stroke::new(STRIPE, flared(lap_tone(whole - 1.0), flare));
        painter.circle_stroke(center, STRIPE_AT, under);
    }
    if part > 0.0 {
        let turned: Vec<Pos2> = (0..=ARC_STEPS)
            .map(|step| turn(center, part * step as f32 / ARC_STEPS as f32))
            .collect();
        let over = Stroke::new(STRIPE, flared(lap_tone(whole), flare));
        painter.add(Shape::line(turned, over));
    }
    painter.circle_filled(turn(center, part), STRIPE / 2.0, ink::STEEL_TIP);
}

/// The beat of a low warning along the inside of a shield's stripe, which a shield over the rim
/// would hide otherwise.
pub fn warning(painter: &Painter, center: Pos2, seconds: f64) {
    let beat = beat(seconds);
    let stroke = Stroke::new(1.0 + beat, WARNING.gamma_multiply(0.5 + 0.5 * beat));
    painter.circle_stroke(center, GLASS + 0.5, stroke);
}

/// The tone of the lap `lap` of a shield, counting from none: the laps alternate between two.
pub fn lap_tone(lap: f32) -> Color32 {
    if (lap as u32).is_multiple_of(2) {
        ink::STEEL
    } else {
        ink::STEEL2
    }
}

/// How much a globe holds, written across its middle.
pub fn amount(painter: &Painter, center: Pos2, amount: &str) {
    glyph::haloed(
        painter,
        center,
        Align2::CENTER_CENTER,
        amount,
        Face::BookBold.id(AMOUNT),
        ink::LIGHT,
        HALO,
    );
}

/// The liquid of a globe filled to `full`, flat: what stands in for the lit globe until the
/// renderer has drawn it.
// egui clips to rects alone, so the round edge is the shape's own.
pub fn flat(painter: &Painter, center: Pos2, full: f32, liquid: Color32) {
    let full = full.clamp(0.0, 1.0);
    if full <= 0.0 {
        return;
    }
    if full >= 1.0 {
        painter.circle_filled(center, GLASS, liquid);
        return;
    }
    let level = GLASS - 2.0 * GLASS * full;
    let from = (level / GLASS).asin();
    let to = std::f32::consts::PI - from;
    let rim: Vec<Pos2> = (0..=ARC_STEPS)
        .map(|step| {
            let angle = from + (to - from) * step as f32 / ARC_STEPS as f32;
            center + Vec2::new(angle.cos(), angle.sin()) * GLASS
        })
        .collect();
    painter.add(Shape::convex_polygon(rim, liquid, Stroke::NONE));
}

fn flared(tone: Color32, flare: f32) -> Color32 {
    ink::on(tone, ink::STEEL_TIP, flare)
}

/// Where on a turn of the rim `share` of it lies, clockwise from the top, on the shield's stripe.
fn turn(center: Pos2, share: f32) -> Pos2 {
    let angle = share * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    center + Vec2::new(angle.cos(), angle.sin()) * STRIPE_AT
}

/// How far a warning has swollen, from none to all, at `seconds`.
fn beat(seconds: f64) -> f32 {
    0.5 + 0.5 * (seconds * std::f64::consts::TAU / PULSE_SECONDS).sin() as f32
}

const RIM: f32 = 5.0;
/// How wide a shield's stripe is, and how far from a globe's middle it runs: over the rim.
const STRIPE: f32 = RIM - 1.0;
const STRIPE_AT: f32 = GLASS + RIM / 2.0;
const AMOUNT: f32 = 15.0;
const PULSE_SECONDS: f64 = 1.1;
const HOLLOW: Color32 = Color32::from_rgb(0x1C, 0x13, 0x10);
const WARNING: Color32 = Color32::from_rgb(0xE8, 0x4A, 0x3A);
const HALO: Halo = Halo {
    color: HOLLOW,
    width: 1.5,
};
const ARC_STEPS: usize = 40;
