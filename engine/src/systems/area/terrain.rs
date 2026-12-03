use crate::systems::area::stages::COVER;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::SchemaMark;
use std::collections::BTreeMap;

use crate::core::content::ImageRef;
use crate::core::content::media::{GltfInfos, ImageSizes};
use crate::core::content::{
    ContentFile, ContentId, Loading, NamedContent, Nearby, RowCheck, serial,
};
use crate::core::math::Rgba;
use crate::core::render::world::terrain::{GROUND_PICTURE, WetLook};
use crate::core::units::Meters;
use crate::core::vfx::{ParamValue, VfxShaderId};
use crate::systems::area::prop::{MAX_SCALE, MIN_SCALE, PropId, ScaleRange, Wading};

pub type TerrainId = ContentId<TerrainDef>;
pub type SurfaceId = ContentId<SurfaceDef>;

/// A terrain the ground is painted with: its colour, under a picture if it has one, the surface
/// it sounds like underfoot, and whether anyone walks on it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainDef {
    pub name: String,
    pub color: Rgba,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<GroundPicture>,
    pub surface: SurfaceId,
    pub walk: Walk,
    /// How much of itself the terrain gives the water over it, 0 clean sand or rock to 1 a mud
    /// that clouds shallow water in its own colour.
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub silt: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Cover>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stand: Option<Stand>,
    /// How the ground looks soaked through where rain or a waterline wets it; they leave it as
    /// it is without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet: Option<WetLook>,
}

/// A picture laid over a terrain's ground, repeating every `tile` metres, its shades multiplied
/// into the terrain's colour: the cracks of dry earth, the ripples of sand.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundPicture {
    pub image: ImageRef,
    pub tile: Meters,
}

/// How far a ground's picture may stretch before it repeats.
pub const SMALLEST_TILE: Meters = Meters(0.5);
pub const LARGEST_TILE: Meters = Meters(64.0);

/// The props that stand wherever the terrain is painted, as a wood's trees or a scree's boulders
/// do: as many a square metre as it says, each one of `props` drawn alike, at a scale between
/// `scale`'s, turned any way and placed anywhere the terrain paints the ground and nothing placed
/// takes it, all of it laid out from `seed` a chunk of ground at a time, so a stand grows alike
/// over ground of any size and costs only the ground looked at.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stand {
    pub props: Vec<PropId>,
    pub per_square_meter: f32,
    #[serde(default, skip_serializing_if = "ScaleRange::is_default")]
    pub scale: ScaleRange,
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
    /// How it grows where water lies over the ground: without it, it grows on dry ground alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wading: Option<Wading>,
}

/// The most props a square metre of a stand holds.
pub const MAX_STAND_DENSITY: f32 = 0.25;

/// What a ground grows or lies under where it is painted, from heavily to not at all as the
/// material blends into others: a shader of the cover stage, with the parameters the ground fills
/// it with, drawing a sheet a hair over the painted cells if the cover has one, and the pieces it is
/// populated with, each a kind of thing scattered at its own ratio, size and colour, all of them
/// laid out from `seed`, so a designer can turn the seed until the scatter pleases.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cover {
    pub shader: VfxShaderId,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    pub params: BTreeMap<String, ParamValue>,
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub sheet: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<CoverPiece>,
}

/// One kind of thing a cover is populated with: its `shape`, the `ratio` of the ground it covers
/// where the material is painted at full weight (1 covers the ground entirely with it, 0 none),
/// and the sizes and colours its copies are drawn from, each copy picking its own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverPiece {
    pub shape: PieceShape,
    pub ratio: f32,
    #[serde(default = "SizeRange::one", skip_serializing_if = "SizeRange::is_one")]
    pub size: SizeRange,
    pub color: ColorRange,
}

/// What a piece is: a blade standing up from the ground, `width` across at its root and `height`
/// tall, in the piece's colour; or copies of a prop, tinted by the piece's colour.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PieceShape {
    Blade { width: Meters, height: Meters },
    Prop { prop: PropId },
}

/// The scales a piece's copies are drawn between.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeRange {
    pub min: f32,
    pub max: f32,
}

/// The colours a piece's copies are drawn between, each copy somewhere on the way from one to
/// the other.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorRange {
    pub from: Rgba,
    pub to: Rgba,
}

/// How thick a cover may grow: what a whole area at full weight draws in one pass.
pub const MAX_BLADES_PER_SQUARE_METER: f32 = 256.0;
pub const MAX_STREWN_PER_SQUARE_METER: f32 = 8.0;
pub const MAX_PIECES: usize = 8;
/// The least ground a copy is taken to cover, so a tiny prop at a full ratio stays countable.
const LEAST_BASE_AREA: f32 = 0.0025;

impl SizeRange {
    pub fn one() -> SizeRange {
        SizeRange { min: 1.0, max: 1.0 }
    }

    pub fn is_one(&self) -> bool {
        *self == SizeRange::one()
    }

    pub fn mean(&self) -> f32 {
        (self.min + self.max) / 2.0
    }
}

impl CoverPiece {
    /// How many copies a square metre holds at full weight: the ratio over the ground a copy of
    /// the mean size covers, `base_area` being what a copy of size 1 covers.
    pub fn per_square_meter(&self, base_area: f32) -> f32 {
        let mean = self.size.mean();
        self.ratio / (base_area.max(LEAST_BASE_AREA) * mean * mean)
    }
}

impl PieceShape {
    /// The ground a copy of size 1 covers: a blade its width squared, a prop the ground under its
    /// model's bounds.
    pub fn base_area(&self, prop_bounds: impl Fn(PropId) -> Option<(f32, f32)>) -> f32 {
        match self {
            PieceShape::Blade { width, .. } => (width.0 * width.0) as f32,
            PieceShape::Prop { prop } => prop_bounds(*prop).map_or(1.0, |(x, z)| x * z),
        }
    }
}

impl NamedContent for TerrainDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for TerrainDef {
    const TABLE: &'static str = "terrain";

    fn fresh(near: &Nearby) -> Result<TerrainDef, String> {
        Ok(TerrainDef {
            name: near.name(),
            color: Rgba::from([106, 143, 59, 255]),
            picture: None,
            surface: near.file()?,
            walk: Walk::Walkable,
            silt: 0.0,
            cover: None,
            stand: None,
            wet: None,
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.range("/silt", self.silt, 0.0, 1.0, "of itself given to the water");
        if let Some(wet) = &self.wet {
            cx.range(
                "/wet/darkening",
                wet.darkening,
                0.0,
                1.0,
                "of its colour left soaked",
            );
            cx.range("/wet/roughness", wet.roughness, 0.0, 1.0, "rough");
        }
        if let Some(picture) = &self.picture {
            cx.range(
                "/picture/tile",
                picture.tile.0,
                SMALLEST_TILE.0,
                LARGEST_TILE.0,
                "m",
            );
        }
        if let Some(stand) = &self.stand {
            cx.count("/stand/props", stand.props.len(), 1, 16, "props");
            cx.above_up_to(
                "/stand/per_square_meter",
                stand.per_square_meter,
                0.0,
                MAX_STAND_DENSITY,
                "props per square metre,",
            );
            cx.range(
                "/stand/scale/min",
                stand.scale.min,
                MIN_SCALE,
                stand.scale.max.min(MAX_SCALE),
                "times the model's size,",
            );
            cx.range(
                "/stand/scale/max",
                stand.scale.max,
                stand.scale.min.max(MIN_SCALE),
                MAX_SCALE,
                "times the model's size,",
            );
            if let Some(wading) = &stand.wading {
                wading.check("/stand/wading", cx);
            }
        }
        if let Some(cover) = &self.cover {
            if cover.pieces.len() > MAX_PIECES {
                cx.error(
                    "/cover/pieces",
                    "too many pieces",
                    cover.pieces.len(),
                    format!("at most {MAX_PIECES}"),
                );
            }
            for (index, piece) in cover.pieces.iter().enumerate() {
                let at = format!("/cover/pieces/{index}");
                cx.range(
                    format!("{at}/ratio"),
                    piece.ratio,
                    0.0,
                    1.0,
                    "of the ground",
                );
                cx.range(
                    format!("{at}/size/min"),
                    piece.size.min,
                    0.05,
                    4.0,
                    "a scale",
                );
                cx.range(
                    format!("{at}/size/max"),
                    piece.size.max,
                    piece.size.min,
                    4.0,
                    "a scale",
                );
                if let PieceShape::Blade { width, height } = piece.shape {
                    cx.range(format!("{at}/shape/width"), width.0, 0.01, 0.5, "m");
                    cx.range(format!("{at}/shape/height"), height.0, 0.05, 1.5, "m");
                }
            }
        }
    }
}

/// Every ground's picture is the size the ground draws its pictures at.
pub fn check_pictures(loading: &mut Loading) {
    let content = loading.content();
    let sizes = content.built::<ImageSizes>();
    for (id, terrain) in loading.rows::<TerrainDef>(&content) {
        let Some(picture) = &terrain.picture else {
            continue;
        };
        let mut check = RowCheck::default();
        if let Some(&size) = sizes.0.get(picture.image.as_str())
            && size != (GROUND_PICTURE, GROUND_PICTURE)
        {
            check.error(
                "/picture/image",
                "wrong size",
                format!("{} × {} pixels", size.0, size.1),
                format!("{GROUND_PICTURE} × {GROUND_PICTURE} pixels"),
            );
        }
        loading.row_errors(id, check);
    }
}

/// Every ground's cover names a shader of the cover stage, fills only the parameters it declares,
/// each with a value of its kind and within its range, and grows no thicker than the engine
/// draws: at a full ratio a piece's copies per square metre, counted over the ground a copy
/// covers, stay within the budget of its shape.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let models = content.built::<GltfInfos>();
    let prop_bounds = |prop: PropId| {
        let bounds = models.0.get(&prop.get(&content).model.path())?.bounds;
        Some((bounds.max.x - bounds.min.x, bounds.max.z - bounds.min.z))
    };
    for (id, terrain) in loading.rows::<TerrainDef>(&content) {
        let Some(cover) = &terrain.cover else {
            continue;
        };
        let mut check = RowCheck::default();
        let shader = cover.shader.get(&content);
        if shader.stage != COVER {
            check.error(
                "/cover/shader",
                "a shader of another stage",
                shader.stage.label(),
                "a shader of the cover stage",
            );
        }
        for (index, piece) in cover.pieces.iter().enumerate() {
            let density = piece.per_square_meter(piece.shape.base_area(prop_bounds));
            let (most, what) = match piece.shape {
                PieceShape::Blade { .. } => (MAX_BLADES_PER_SQUARE_METER, "blades"),
                PieceShape::Prop { .. } => (MAX_STREWN_PER_SQUARE_METER, "copies"),
            };
            if density > most {
                check.error(
                    format!("/cover/pieces/{index}/ratio"),
                    "too thick",
                    format!("{density:.0} {what} per square metre at full weight"),
                    format!("at most {most:.0}: a lower ratio or larger pieces"),
                );
            }
        }
        for (name, value) in &cover.params {
            shader.check_fill(
                &mut check,
                &format!("/cover/params/{name}"),
                name,
                Some(value),
            );
        }
        loading.row_errors(id, check);
    }
}

#[derive(
    JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Walk {
    Walkable,
    Blocks,
}

/// What ground sounds like underfoot.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceDef {
    pub name: String,
    pub footstep: SfxId,
}

impl NamedContent for SurfaceDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for SurfaceDef {
    const TABLE: &'static str = "surface";

    fn fresh(near: &Nearby) -> Result<SurfaceDef, String> {
        Ok(SurfaceDef {
            name: near.name(),
            footstep: near.file()?,
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
    }
}
