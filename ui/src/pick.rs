//! What picking among looks is drawn with: the mark on what is picked, a swatch of colour, the
//! padlock that keeps a pick, and the block a picture stands in for while it is on its way.

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

use crate::ink;

/// The mark on what is picked, so a pick reads without its outline's weight or colour.
pub fn check_badge(painter: &Painter, center: Pos2) {
    painter.circle(center, 9.0, ink::INK, Stroke::new(1.5, ink::CREAM));
    painter.line(
        vec![
            center + Vec2::new(-4.0, 0.3),
            center + Vec2::new(-1.2, 3.2),
            center + Vec2::new(4.2, -3.0),
        ],
        Stroke::new(1.8, ink::CREAM),
    );
}

/// A disc of `colour` `across` wide round `center`: ringed when picked or pointed at, and ticked
/// when picked in an ink that reads on the colour.
pub fn swatch(
    painter: &Painter,
    center: Pos2,
    across: f32,
    colour: Color32,
    picked: bool,
    pointed: bool,
) {
    let radius = across / 2.0;
    if picked {
        painter.circle_stroke(center, radius + 4.0, Stroke::new(2.5, ink::INK));
    } else if pointed {
        painter.circle_stroke(center, radius + 3.0, Stroke::new(1.5, ink::INK2));
    }
    painter.circle(
        center,
        radius,
        colour,
        Stroke::new(1.0, ink::ink_wash(0.35)),
    );
    if picked {
        painter.line(
            vec![
                center + Vec2::new(-7.0, 0.5),
                center + Vec2::new(-2.0, 5.5),
                center + Vec2::new(8.0, -5.5),
            ],
            Stroke::new(2.5, readable_on(colour)),
        );
    }
}

/// A padlock in `rect`, shut when `locked`, on a pill when shut or pointed at.
pub fn padlock(painter: &Painter, rect: Rect, locked: bool, pointed: bool) {
    let ink = if locked { ink::INK } else { ink::INK3 };
    if locked || pointed {
        painter.rect(
            rect,
            CornerRadius::same(11),
            if locked { ink::HONEY } else { ink::LIGHT },
            Stroke::new(1.0, ink::ink_wash(0.35)),
            StrokeKind::Inside,
        );
    }
    let c = rect.center();
    let body = Rect::from_center_size(c + Vec2::new(0.0, 2.5), Vec2::new(10.0, 7.5));
    painter.rect_filled(body, CornerRadius::same(1), ink);
    let (lift, slide) = if locked { (0.0, 0.0) } else { (-2.5, 1.5) };
    let shackle = egui::epaint::PathShape::line(
        (0..=12)
            .map(|step| {
                let a = std::f32::consts::PI * step as f32 / 12.0;
                Pos2::new(
                    c.x - 3.2 * a.cos() + slide,
                    c.y - 1.5 + lift - 4.0 * a.sin(),
                )
            })
            .chain(std::iter::once(Pos2::new(c.x + 3.2 + slide, c.y - 1.0)))
            .collect(),
        Stroke::new(1.6, ink),
    );
    painter.add(shackle);
}

/// What stands where a picture is on its way: a block that breathes, so it reads as waiting.
pub fn waiting_block(painter: &Painter, rect: Rect) {
    let t = painter.ctx().input(|input| input.time) as f32;
    let shade = 0.06 + 0.03 * (t * 3.0).sin().abs();
    painter.rect_filled(rect, CornerRadius::same(4), ink::ink_wash(shade));
    painter.ctx().request_repaint();
}

/// The ink that reads on `colour`: dark on a light colour, white on a dark one.
pub fn readable_on(colour: Color32) -> Color32 {
    let light = 0.299 * colour.r() as f32 + 0.587 * colour.g() as f32 + 0.114 * colour.b() as f32;
    if light > 140.0 {
        ink::INK
    } else {
        Color32::WHITE
    }
}
