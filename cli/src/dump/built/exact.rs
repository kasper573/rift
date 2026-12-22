//! Numbers written with the bits they hold, since two that print alike may still differ.

use std::fmt::Display;

use engine::core::math::{Pos, Rect};
use engine::core::units::{Degrees, Meters};
use serde::{Serialize, Serializer};

/// A number, written as its shortest text and its bits in hexadecimal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Exact {
    Single(f32),
    Double(f64),
}

impl Serialize for Exact {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn text(value: impl Display, bits: impl Display) -> String {
            format!("{value} {bits}")
        }
        serializer.serialize_str(&match self {
            Exact::Single(value) => text(value, format_args!("{:08x}", value.to_bits())),
            Exact::Double(value) => text(value, format_args!("{:016x}", value.to_bits())),
        })
    }
}

impl From<f32> for Exact {
    fn from(value: f32) -> Exact {
        Exact::Single(value)
    }
}

impl From<f64> for Exact {
    fn from(value: f64) -> Exact {
        Exact::Double(value)
    }
}

impl From<Meters> for Exact {
    fn from(value: Meters) -> Exact {
        Exact::Double(value.0)
    }
}

impl From<Degrees> for Exact {
    fn from(value: Degrees) -> Exact {
        Exact::Single(value.0)
    }
}

/// A point of the ground.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Point {
    x: Exact,
    y: Exact,
}

impl From<Pos<Meters>> for Point {
    fn from(at: Pos<Meters>) -> Point {
        Point {
            x: at.x.into(),
            y: at.y.into(),
        }
    }
}

pub fn points<'a>(all: impl IntoIterator<Item = &'a Pos<Meters>>) -> Vec<Point> {
    all.into_iter().copied().map(Point::from).collect()
}

/// A box of the ground, by the corners it lies between.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Corners {
    low: Point,
    high: Point,
}

impl From<Rect<Meters>> for Corners {
    fn from(rect: Rect<Meters>) -> Corners {
        Corners {
            low: rect.min().into(),
            high: rect.max().into(),
        }
    }
}

pub fn each<const N: usize>(values: [f32; N]) -> Vec<Exact> {
    values.into_iter().map(Exact::from).collect()
}
