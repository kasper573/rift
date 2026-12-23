use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::core::content::SchemaMark;
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// The variant a value of a tagged enum is, by the tag every tagged content type writes it with.
#[derive(Deserialize)]
pub struct TypeTag {
    #[serde(rename = "type")]
    pub tag: String,
}

impl TypeTag {
    pub fn of_json(json: &serde_json::Value) -> Option<String> {
        TypeTag::deserialize(json).ok().map(|tagged| tagged.tag)
    }

    pub fn of<T: Serialize>(value: &T) -> Option<String> {
        TypeTag::of_json(&serde_json::to_value(value).ok()?)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::Rect.with(true))]
pub struct RectRow {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A colour that may be seen through, written `[r, g, b]`, or `[r, g, b, a]` where it isn't wholly
/// solid.
pub mod color {
    use schemars::{Schema, SchemaGenerator, json_schema};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::core::content::SchemaMark;
    use crate::core::math::{Rgb, Rgba};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum ColorRow {
        Solid([u8; 3]),
        SeenThrough([u8; 4]),
    }

    pub fn serialize<S: Serializer>(color: &Rgba, serializer: S) -> Result<S::Ok, S::Error> {
        let row = match <[u8; 4]>::from(*color) {
            [r, g, b, u8::MAX] => ColorRow::Solid([r, g, b]),
            color => ColorRow::SeenThrough(color),
        };
        row.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Rgba, D::Error> {
        Ok(match ColorRow::deserialize(deserializer)? {
            ColorRow::Solid(color) => Rgb(color).solid(),
            ColorRow::SeenThrough(color) => Rgba::from(color),
        })
    }

    pub fn schema(_: &mut SchemaGenerator) -> Schema {
        let mut schema = json_schema!({
            "type": "array",
            "items": { "type": "integer", "minimum": 0, "maximum": 255 },
            "minItems": 3,
            "maxItems": 4,
        });
        SchemaMark::Color.set(&mut schema, true);
        schema
    }

    /// The same where there may be none.
    pub mod maybe {
        use serde::{Deserializer, Serializer};

        use crate::core::math::Rgba;

        pub fn serialize<S: Serializer>(
            color: &Option<Rgba>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match color {
                Some(color) => super::serialize(color, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Rgba>, D::Error> {
            super::deserialize(deserializer).map(Some)
        }
    }
}

/// `value` as JSON holding each number as the files print it.
// `serde_json::to_value` widens an f32 bit-exactly, so 538.33 would come out as
// 538.3300170898438 while a written file holds the shortest form; going through text keeps both
// alike.
pub fn json_of<T: Serialize>(value: &T) -> serde_json::Result<serde_json::Value> {
    serde_json::from_str(&serde_json::to_string(value)?)
}

pub fn rect<S: Serializer>(rect: &Rect<Meters>, serializer: S) -> Result<S::Ok, S::Error> {
    RectRow {
        x: rect.origin.x,
        y: rect.origin.y,
        w: rect.size.width,
        h: rect.size.height,
    }
    .serialize(serializer)
}

pub fn rect_from<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Rect<Meters>, D::Error> {
    let RectRow { x, y, w, h } = RectRow::deserialize(deserializer)?;
    Ok(Rect::new(Pos::new(x, y), Size::new(w, h)))
}

pub fn opt_rect<S: Serializer>(
    rect: &Option<Rect<Meters>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match rect {
        Some(rect) => self::rect(rect, serializer),
        None => serializer.serialize_none(),
    }
}

pub fn opt_rect_from<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Rect<Meters>>, D::Error> {
    rect_from(deserializer).map(Some)
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::Pos.with(true))]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct PosRow {
    /// How far east.
    x: f64,
    /// How far south.
    y: f64,
}

impl PosRow {
    pub const ORIGIN: PosRow = PosRow { x: 0.0, y: 0.0 };
}

pub fn pos<S: Serializer>(pos: &Pos<Meters>, serializer: S) -> Result<S::Ok, S::Error> {
    PosRow { x: pos.x, y: pos.y }.serialize(serializer)
}

pub fn pos_from<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Pos<Meters>, D::Error> {
    let PosRow { x, y } = PosRow::deserialize(deserializer)?;
    Ok(Pos::new(x, y))
}

pub fn opt_pos<S: Serializer>(pos: &Option<Pos<Meters>>, serializer: S) -> Result<S::Ok, S::Error> {
    match pos {
        Some(pos) => self::pos(pos, serializer),
        None => serializer.serialize_none(),
    }
}

pub fn opt_pos_from<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Pos<Meters>>, D::Error> {
    pos_from(deserializer).map(Some)
}

pub fn points<S: Serializer>(points: &[Pos<Meters>], serializer: S) -> Result<S::Ok, S::Error> {
    let rows: Vec<PosRow> = points
        .iter()
        .map(|point| PosRow {
            x: point.x,
            y: point.y,
        })
        .collect();
    rows.serialize(serializer)
}

pub fn points_from<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Pos<Meters>>, D::Error> {
    let rows = Vec::<PosRow>::deserialize(deserializer)?;
    Ok(rows.into_iter().map(|row| Pos::new(row.x, row.y)).collect())
}

pub fn parts<S: Serializer>(parts: &[Vec<Pos<Meters>>], serializer: S) -> Result<S::Ok, S::Error> {
    let rows: Vec<Vec<PosRow>> = parts
        .iter()
        .map(|part| {
            part.iter()
                .map(|point| PosRow {
                    x: point.x,
                    y: point.y,
                })
                .collect()
        })
        .collect();
    rows.serialize(serializer)
}

pub fn parts_from<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Vec<Pos<Meters>>>, D::Error> {
    let rows = Vec::<Vec<PosRow>>::deserialize(deserializer)?;
    Ok(rows
        .into_iter()
        .map(|part| part.into_iter().map(|row| Pos::new(row.x, row.y)).collect())
        .collect())
}

/// Reads a field where `null` is a value of its own, for a field marked `SchemaMark::NoneSaid`: only
/// a field left out is none.
pub fn said<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub fn one() -> u32 {
    1
}

pub fn is_one(count: &u32) -> bool {
    *count == 1
}

pub fn is_zero(count: &u32) -> bool {
    *count == 0
}

pub fn yes() -> bool {
    true
}

pub fn is_true(flag: &bool) -> bool {
    *flag
}

pub fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

pub fn is_false(flag: &bool) -> bool {
    !*flag
}

pub fn one_f32() -> f32 {
    1.0
}

pub fn is_one_f32(value: &f32) -> bool {
    *value == 1.0
}

pub fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

pub fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}

pub fn is_zero_meters(value: &Meters) -> bool {
    value.0 == 0.0
}
