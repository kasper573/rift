use crate::core::content::SchemaMark;
use std::ops::Range;
use ui::egui;

use bevy_ecs::prelude::{Resource, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A unit the geometry types measure in, with the number it is counted in: the world's metres in
/// `f64`, so a position stays exact to a hair however far from the origin it lies, and the
/// screen's pixels in `f32`.
pub trait Unit {
    type Scalar: Copy;
}

pub type Pos<U> = euclid::Point2D<<U as Unit>::Scalar, U>;
pub type Offset<U> = euclid::Vector2D<<U as Unit>::Scalar, U>;
pub type Size<U> = euclid::Size2D<<U as Unit>::Scalar, U>;
pub type Rect<U> = euclid::Rect<<U as Unit>::Scalar, U>;

/// Eases from 0 at `from` to 1 at `to`, flat at both ends.
pub fn smoothstep(from: f32, to: f32, at: f32) -> f32 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A range of values, open at an end it gives no bound for: written as its two ends, `null` for
/// an open one.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[Option<T>; 2]", into = "[Option<T>; 2]")]
#[serde(bound(serialize = "T: Copy + Serialize"))]
#[schemars(from = "[Option<T>; 2]", into = "[Option<T>; 2]", inline)]
pub struct Within<T> {
    /// The lowest value that counts.
    pub from: Option<T>,
    /// The highest value that counts.
    pub to: Option<T>,
}

impl<T> From<[Option<T>; 2]> for Within<T> {
    fn from([from, to]: [Option<T>; 2]) -> Within<T> {
        Within { from, to }
    }
}

impl<T> From<Within<T>> for [Option<T>; 2] {
    fn from(within: Within<T>) -> [Option<T>; 2] {
        [within.from, within.to]
    }
}

/// A range written as its two ends, the lower first.
#[macro_export]
macro_rules! two_ends {
    ($name:ident { $from:ident, $to:ident }: $end:ty) => {
        impl From<[$end; 2]> for $name {
            fn from([$from, $to]: [$end; 2]) -> $name {
                $name { $from, $to }
            }
        }

        impl From<$name> for [$end; 2] {
            fn from(range: $name) -> [$end; 2] {
                [range.$from, range.$to]
            }
        }
    };
}

impl<T: Copy> Within<T> {
    /// Whether `value` lies within the range, `of` giving each bound's value.
    pub fn holds(&self, value: f64, of: impl Fn(T) -> f64) -> bool {
        self.from.is_none_or(|from| value >= of(from)) && self.to.is_none_or(|to| value <= of(to))
    }
}

#[derive(Resource, Clone)]
pub struct Rng(oorandom::Rand32);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(oorandom::Rand32::new(seed))
    }

    pub fn from_entropy() -> Rng {
        Rng::new(Rng::random_seed())
    }

    // Worlds draw apart from one another, each the same way on every run with the same seed.
    pub fn for_world(seed: u64, ordinal: u64) -> Rng {
        Rng::new(seed.wrapping_add(ordinal))
    }

    pub fn random_seed() -> u64 {
        getrandom::u64().expect("os entropy for rng seed")
    }

    /// A generator seeded by one draw from this one: whatever draws from it plays out alike from
    /// run to run, without drawing from this one again.
    pub fn fork(&mut self) -> Rng {
        Rng::new((u64::from(self.0.rand_u32()) << 32) | u64::from(self.0.rand_u32()))
    }

    /// A generator forked from the world's own, so it plays out alike wherever the world's is
    /// seeded; from the OS where the world has none.
    pub fn fork_of(world: &mut World) -> Rng {
        world
            .get_resource_mut::<Rng>()
            .map_or_else(Rng::from_entropy, |mut rng| rng.fork())
    }

    pub fn rand_float(&mut self) -> f32 {
        self.0.rand_float()
    }

    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        (!items.is_empty()).then(|| &items[self.rand_range(0..items.len() as u32) as usize])
    }

    pub fn rand_range(&mut self, range: Range<u32>) -> u32 {
        self.0.rand_range(range)
    }

    /// A whole number from the lower of `a` and `b` to the higher, each as likely.
    pub fn whole_between(&mut self, a: i64, b: i64) -> i64 {
        let above = match u32::try_from(a.abs_diff(b)) {
            Ok(span) if span < u32::MAX => u64::from(self.rand_range(0..span + 1)),
            _ => {
                let drawn = (u64::from(self.0.rand_u32()) << 32) | u64::from(self.0.rand_u32());
                a.abs_diff(b)
                    .checked_add(1)
                    .map_or(drawn, |many| drawn % many)
            }
        };
        a.min(b).wrapping_add_unsigned(above)
    }
}

#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Default,
)]
#[serde(from = "[u8; 4]", into = "[u8; 4]")]
#[schemars(transform = SchemaMark::Color.with(true))]
pub struct Rgba(pub u32);

impl Rgba {
    pub const WHITE: Rgba = Rgba(0xffff_ffff);

    pub fn color(self) -> bevy::color::Color {
        let [r, g, b, a] = self.0.to_be_bytes();
        bevy::color::Color::srgba_u8(r, g, b, a)
    }
}

impl From<[u8; 4]> for Rgba {
    fn from(bytes: [u8; 4]) -> Rgba {
        Rgba(u32::from_be_bytes(bytes))
    }
}

impl From<Rgba> for [u8; 4] {
    fn from(rgba: Rgba) -> [u8; 4] {
        rgba.0.to_be_bytes()
    }
}

impl From<Rgba> for egui::Color32 {
    fn from(rgba: Rgba) -> egui::Color32 {
        let [r, g, b, a] = rgba.0.to_be_bytes();
        egui::Color32::from_rgba_unmultiplied(r, g, b, a)
    }
}

/// A colour nothing shows through.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[serde(transparent)]
#[schemars(transform = SchemaMark::Color.with(true))]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const WHITE: Rgb = Rgb([255, 255, 255]);

    pub fn color(self) -> bevy::color::Color {
        let [r, g, b] = self.0;
        bevy::color::Color::srgb_u8(r, g, b)
    }

    /// The colour as one that can't be seen through.
    pub fn solid(self) -> Rgba {
        let [r, g, b] = self.0;
        Rgba::from([r, g, b, u8::MAX])
    }

    /// The colour `share` of the way from this one to `other`, as light blends.
    pub fn toward(self, other: Rgb, share: f32) -> Rgb {
        use bevy::color::Mix;
        Rgb::nearest(
            self.color()
                .to_linear()
                .mix(&other.color().to_linear(), share)
                .into(),
        )
    }

    /// The colour nearest `color` that can be written so.
    pub fn nearest(color: bevy::color::Color) -> Rgb {
        let color = color.to_srgba();
        Rgb([color.red, color.green, color.blue]
            .map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8))
    }
}

impl From<Rgb> for egui::Color32 {
    fn from(rgb: Rgb) -> egui::Color32 {
        let [r, g, b] = rgb.0;
        egui::Color32::from_rgb(r, g, b)
    }
}

/// Two colours a thing is shaded between.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct ColorGradient {
    pub from: Rgb,
    pub to: Rgb,
}

impl ColorGradient {
    /// Of no colour at either end.
    pub const BLANK: ColorGradient = ColorGradient {
        from: Rgb([0; 3]),
        to: Rgb([0; 3]),
    };

    pub fn colors(self) -> [egui::Color32; 2] {
        [self.from.into(), self.to.into()]
    }
}

// The shapes the math types take in JSON, for the schemas of the types holding them: euclid's and
// glam's types know no JSON Schema of their own.

/// A point as it is written: `[x, y]`.
#[derive(JsonSchema)]
#[schemars(rename = "Pos")]
pub struct PosSchema(pub [f64; 2]);

/// An offset as it is written: `[x, y]`.
#[derive(JsonSchema)]
#[schemars(rename = "Offset")]
pub struct OffsetSchema(pub [f64; 2]);

/// A size as it is written: `[width, height]`.
#[derive(JsonSchema)]
#[schemars(rename = "Size")]
pub struct SizeSchema(pub [f64; 2]);

/// A rect as it is written: its corner nearest the origin, and its size.
#[derive(JsonSchema)]
#[schemars(rename = "Rect")]
pub struct RectSchema {
    pub origin: PosSchema,
    pub size: SizeSchema,
}

/// A 4x4 matrix as it is written: its columns one after another.
#[derive(JsonSchema)]
#[schemars(rename = "Matrix")]
pub struct MatrixSchema(pub [f32; 16]);
