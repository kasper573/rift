use engine::core::math::{Offset, Pos, Rect as GroundRect, Unit};
use ui::egui::{Pos2, Rect, Vec2};

#[derive(Clone, Copy)]
pub struct Viewport<U: Unit> {
    pub screen: Rect,
    pub center: Pos<U>,
    pub zoom: f32,
}

/// How many canvas pixels a metre of the world takes at a zoom of one.
pub const PX_PER_METER: f32 = 16.0;

impl<U: Unit<Scalar = f64>> Viewport<U> {
    pub fn scale(&self) -> f32 {
        self.zoom * PX_PER_METER
    }

    pub(crate) fn to_screen(&self, p: Pos<U>) -> Pos2 {
        let c = self.screen.center();
        let d = (p - self.center) * f64::from(self.scale());
        Pos2::new(c.x + d.x as f32, c.y + d.y as f32)
    }

    pub(crate) fn to_ground(&self, p: Pos2) -> Pos<U> {
        self.center + offset(p - self.screen.center()) / f64::from(self.scale())
    }

    pub fn rect(&self, r: GroundRect<U>) -> Rect {
        Rect::from_min_max(self.to_screen(r.min()), self.to_screen(r.max()))
    }

    pub fn visible(&self) -> GroundRect<U> {
        GroundRect::from_points([
            self.to_ground(self.screen.min),
            self.to_ground(self.screen.max),
        ])
    }
}

pub(crate) fn pixels_per_unit(available: Vec2, content: Vec2) -> f32 {
    (available.x / content.x.max(1.0)).min(available.y / content.y.max(1.0))
}

/// The zoom that fits `content`, in metres, into `available` pixels.
pub(crate) fn fit_zoom(available: Vec2, content: Vec2) -> f32 {
    pixels_per_unit(available, content) / PX_PER_METER
}

fn offset<U: Unit<Scalar = f64>>(v: Vec2) -> Offset<U> {
    Offset::new(f64::from(v.x), f64::from(v.y))
}
