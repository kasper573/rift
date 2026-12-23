use crate::systems::area::stages::COVER;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::SchemaMark;
use std::collections::BTreeMap;

use crate::core::content::media::{GltfInfos, ImageSizes};
use crate::core::content::{AudioRef, ImageRef};
use crate::core::content::{ContentFile, ContentId, Loading, NamedContent, RowCheck, serial};
use crate::core::ground::{GroveField, Groves};
use crate::core::math::Rgba;
use crate::core::render::world::terrain::{GROUND_PICTURE, Mottle, WetLook};
use crate::core::units::Meters;
use crate::core::vfx::{ParamValue, VfxShaderId};
use crate::systems::area::prop::{MAX_SCALE, MIN_SCALE, PropId, ScaleRange, Wading};

pub type TerrainId = ContentId<TerrainDef>;
pub type SurfaceId = ContentId<SurfaceDef>;

/// A terrain the ground is painted with: its colour, under a picture if it has one, the surface
/// it sounds like underfoot, what is heard where it lies, and whether anyone walks on it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainDef {
    /// What the terrain is called.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: String,
    /// The colour of the ground.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub color: Rgba,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<GroundPicture>,
    /// How its colour strays over the ground in broad patches; one tone everywhere without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mottle: Option<Mottle>,
    /// What a step on it sounds like.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub surface: SurfaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sounds: Option<GroundSounds>,
    /// Whether anyone can walk on it.
    pub walk: Walk,
    /// How much of itself the terrain gives the liquid over it, 0 clean sand or rock to 1 a mud
    /// that clouds shallow liquid in its own colour.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub silt: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Cover>,
    /// What stands wherever the terrain is painted, a storey each: a wood's trees, the bushes
    /// between them, its boulders. Where two storeys would stand in one another, the later
    /// one's prop gives way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stands: Vec<Stand>,
    /// How its stands lie in groves and glades; evenly over all of it without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groves: Option<Groves>,
    /// How the ground looks soaked through where rain or a shoreline wets it; they leave it as
    /// it is without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet: Option<WetLook>,
}

/// What is heard where a terrain lies, the wind over a snowfield or a desert's: each sound on its
/// soundscape channel, as loud as the share of the ground within `reach` of the listener the
/// terrain covers, so the sounds of one terrain give way to the next's over the ground between.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct GroundSounds {
    /// How far round the listener the ground counts toward how loud it sounds.
    pub reach: Meters,
    /// The loops heard where this terrain lies.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub channels: Vec<GroundSound>,
}

/// A loop played on soundscape `channel` where its terrain lies, at `volume`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundSound {
    /// The channel it plays on. Sounds that share one take each other's place.
    pub channel: u32,
    /// The loop that plays.
    pub file: AudioRef,
    /// How loud it plays where the terrain covers all the ground around.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
}

/// A picture laid over a terrain's ground, repeating every `tile` metres, its shades multiplied
/// into the terrain's colour: the cracks of dry earth, the ripples of sand.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct GroundPicture {
    /// The picture laid over the ground, shading the terrain's colour.
    pub image: ImageRef,
    /// How far the picture runs before it repeats.
    pub tile: Meters,
}

/// How far a ground's picture may stretch before it repeats.
pub const SMALLEST_TILE: Meters = Meters(0.5);
pub const LARGEST_TILE: Meters = Meters(64.0);
/// How wide a terrain's mottle patches may lie.
const NARROWEST_MOTTLE: Meters = Meters(1.0);
const WIDEST_MOTTLE: Meters = Meters(5000.0);

/// Props that stand wherever the terrain is painted, as a wood's trees or a scree's boulders do.
/// It sows `per_square_meter` sites, one to each cell of a lattice of its own, and on each that
/// takes root grows one of `props` at a scale between `scale`'s, turned any way, where the
/// terrain paints the ground and nothing placed takes it. Every site follows from `seed` and
/// where it lies, so a stand grows alike over ground of any size and costs only the ground
/// looked at.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stand {
    /// The kinds of prop that grow here.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub props: Vec<StandProp>,
    /// How thickly they are sown.
    pub per_square_meter: f32,
    /// How large its props grow, of their models' own size: the larger the thicker the stand
    /// takes root, and the largest of them lying evenly among the rest, the ones a view shows
    /// from farthest.
    #[schemars(extend("default" = ScaleRange::default()))]
    #[serde(default, skip_serializing_if = "ScaleRange::is_default")]
    pub scale: ScaleRange,
    /// Changes where each one grows.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
    /// The least room between two of its props, as a share of the mean of how wide the two
    /// lie: where two sites crowd each other the wider prop stays, so a stand sown thicker
    /// than its room allows grows as thick as it can, the large among the small. With none
    /// they stand wherever they are sown, through one another too.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub apart: f32,
    /// Where among the terrain's groves and glades it grows.
    #[schemars(extend("default" = GroveSide::default()))]
    #[serde(default, skip_serializing_if = "GroveSide::is_anywhere")]
    pub grows: GroveSide,
    /// Clumps of its own it grows in and nowhere else, thickest and largest at their hearts: an
    /// outcrop's rocks, a thicket, a bed of ferns. Two stands or cover pieces whose fields
    /// share a seed and a width lie in the same places, the one open over less ground inside
    /// the other. Without it, it grows wherever the terrain's groves let it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clumps: Option<Groves>,
    /// How its kinds keep to patches of their own; mixed evenly without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patches: Option<StandPatches>,
    /// How it grows where liquid lies over the ground: without it, it grows on dry ground alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wading: Option<Wading>,
}

/// A kind of prop a stand grows, how common it is among the stand's kinds, and where among the
/// terrain's groves it keeps to.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandProp {
    /// The prop that grows.
    pub prop: PropId,
    /// How common it is among the stand's other kinds.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub share: f32,
    #[schemars(extend("default" = StandKeepsTo::default()))]
    #[serde(default, skip_serializing_if = "StandKeepsTo::is_anywhere")]
    pub keeps_to: StandKeepsTo,
}

/// Where among its terrain's groves a kind of a stand keeps to: the heart of the groves, where
/// the growth lies thickest, or their edges, where it thins toward a glade. It is as much
/// commoner among the stand's kinds there as the growth is thick or thin, so a wood's fringe is
/// of the kinds that take the light and its heart of those that stand the shade.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandKeepsTo {
    #[default]
    Anywhere,
    Heart,
    Edge,
}

impl StandKeepsTo {
    pub fn is_anywhere(&self) -> bool {
        *self == StandKeepsTo::Anywhere
    }
}

/// Where a stand or a piece of a cover grows among its terrain's groves and glades. In the
/// groves or in the glades it takes root as often as the growth there is thick or open, and a
/// stand grows no larger than that share of its range of sizes, so trees thin out and shrink
/// toward a glade and what fills the glade dwindles under the trees.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroveSide {
    #[default]
    Anywhere,
    Thick,
    Open,
}

impl GroveSide {
    pub fn is_anywhere(&self) -> bool {
        *self == GroveSide::Anywhere
    }

    /// The field something on this side of `groves` grows by, within the field of its `own` if
    /// it has one: none where it grows evenly.
    pub fn grown_by(self, groves: Option<Groves>, own: Option<Groves>) -> Option<GroveField> {
        let sided = groves.and_then(|groves| match self {
            GroveSide::Anywhere => None,
            GroveSide::Thick => Some(GroveField::thick(groves)),
            GroveSide::Open => Some(GroveField::open(groves)),
        });
        match (sided, own.map(GroveField::thick)) {
            (Some(sided), Some(own)) => Some(sided.within(own)),
            (sided, own) => sided.or(own),
        }
    }
}

/// How a stand's kinds keep to patches: each kind thrives in patches of its own about `across`
/// wide, and stands `dominance` times as thickly where it thrives most as where it thrives
/// least, so a wood is pine here and birch there with both between.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandPatches {
    /// How wide each kind's patches are.
    pub across: Meters,
    /// How many times thicker a kind grows where it thrives most than where it thrives least.
    pub dominance: f32,
}

/// The most stands a terrain grows.
pub const MAX_STANDS: usize = 8;

/// How far apart a stand may keep its props, as a share of how wide they lie.
pub const MAX_STAND_APART: f32 = 4.0;

/// The narrowest and the widest a grove or a patch of a kind is told to be.
pub const NARROWEST_GROVE: Meters = Meters(4.0);
pub const WIDEST_GROVE: Meters = Meters(10_000.0);

/// The most a kind may stand thicker where it thrives than where it doesn't.
pub const MAX_DOMINANCE: f32 = 10_000.0;

/// The most props a square metre of a stand holds.
pub const MAX_STAND_DENSITY: f32 = 0.25;

/// What a ground grows or lies under where it is painted, from heavily to not at all as the
/// material blends into others: a shader of the cover stage, with the parameters the ground fills
/// it with, drawing a sheet a hair over the painted cells if the cover has one, and the pieces it is
/// populated with, each a kind of thing scattered at its own ratio, size and colour, all of them
/// laid out from `seed`, so a designer can turn the seed until the scatter pleases.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Cover {
    /// Draws the cover.
    pub shader: VfxShaderId,
    /// The values the cover's shader is filled with.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    pub params: BTreeMap<String, ParamValue>,
    /// Changes where each piece lands.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
    /// Whether the shader also draws a layer lying just over the ground.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub sheet: bool,
    /// The kinds of small thing scattered over the ground.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<CoverPiece>,
}

/// One kind of thing a cover is populated with: its `shape`, the `ratio` of the ground it covers
/// where the material is painted at full weight (1 covers the ground entirely with it, 0 none),
/// and the sizes and colours its copies are drawn from, each copy picking its own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverPiece {
    /// What each copy is: a blade of grass or a small prop.
    pub shape: PieceShape,
    /// How much of the ground it covers where the terrain is painted fully, from 0 to 1.
    pub ratio: f32,
    #[schemars(extend("default" = SizeRange::one()))]
    #[serde(default = "SizeRange::one", skip_serializing_if = "SizeRange::is_one")]
    pub size: SizeRange,
    pub color: ColorRange,
    /// Where among the terrain's groves and glades its copies lie: litter under the trees,
    /// flowers in the open. Copies of a prop only: blades grow evenly.
    #[schemars(extend("default" = GroveSide::default()))]
    #[serde(default, skip_serializing_if = "GroveSide::is_anywhere")]
    pub grows: GroveSide,
    /// Drifts of its own its copies lie in and nowhere else, as a stand's clumps: a drift of
    /// one flower here and none there. Copies of a prop only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drifts: Option<Groves>,
}

/// What a piece is: a blade standing up from the ground, `width` across at its root and `height`
/// tall, in the piece's colour; or copies of a prop, tinted by the piece's colour.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PieceShape {
    /// A blade standing up from the ground.
    Blade {
        /// How wide the blade is at its root.
        width: Meters,
        /// How tall the blade stands.
        height: Meters,
    },
    /// Copies of a prop, tinted by the piece's colour.
    Prop {
        /// The prop that is copied.
        prop: PropId,
    },
}

/// The scales a piece's copies are drawn between.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeRange {
    /// The smallest a copy is, as a share of the piece's own size.
    pub min: f32,
    /// The largest a copy is, as a share of the piece's own size.
    pub max: f32,
}

/// The colours a piece's copies are drawn between, each copy somewhere on the way from one to
/// the other.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorRange {
    /// One end of the range each copy picks its colour from.
    pub from: Rgba,
    /// The other end of the range each copy picks its colour from.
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
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.range(
            "/silt",
            self.silt,
            0.0,
            1.0,
            "of itself given to the liquid",
        );
        if let Some(sounds) = &self.sounds {
            sounds.check(cx);
        }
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
        if let Some(mottle) = &self.mottle {
            cx.range(
                "/mottle/across",
                mottle.across.0,
                NARROWEST_MOTTLE.0,
                WIDEST_MOTTLE.0,
                "m",
            );
            cx.range(
                "/mottle/strength",
                mottle.strength,
                0.0,
                1.0,
                "of its colour",
            );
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
        cx.count("/stands", self.stands.len(), 0, MAX_STANDS, "stands");
        for (index, stand) in self.stands.iter().enumerate() {
            let at = format!("/stands/{index}");
            cx.count(format!("{at}/props"), stand.props.len(), 1, 16, "props");
            for (kind, prop) in stand.props.iter().enumerate() {
                cx.above_up_to(
                    format!("{at}/props/{kind}/share"),
                    prop.share,
                    0.0,
                    1000.0,
                    "times as common,",
                );
            }
            cx.above_up_to(
                format!("{at}/per_square_meter"),
                stand.per_square_meter,
                0.0,
                MAX_STAND_DENSITY,
                "props per square metre,",
            );
            cx.range(
                format!("{at}/scale/min"),
                stand.scale.min,
                MIN_SCALE,
                stand.scale.max.min(MAX_SCALE),
                "times the model's size,",
            );
            cx.range(
                format!("{at}/scale/max"),
                stand.scale.max,
                stand.scale.min.max(MIN_SCALE),
                MAX_SCALE,
                "times the model's size,",
            );
            cx.range(
                format!("{at}/apart"),
                stand.apart,
                0.0,
                MAX_STAND_APART,
                "of how wide its props lie",
            );
            if let Some(patches) = &stand.patches {
                cx.range(
                    format!("{at}/patches/across"),
                    patches.across.0,
                    NARROWEST_GROVE.0,
                    WIDEST_GROVE.0,
                    "m",
                );
                cx.range(
                    format!("{at}/patches/dominance"),
                    patches.dominance,
                    1.0,
                    MAX_DOMINANCE,
                    "times as thick where a kind thrives",
                );
            }
            if let Some(wading) = &stand.wading {
                wading.check(&format!("{at}/wading"), cx);
            }
            if let Some(clumps) = &stand.clumps {
                check_groves(&format!("{at}/clumps"), clumps, cx);
            }
        }
        if let Some(groves) = &self.groves {
            check_groves("/groves", groves, cx);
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
                    if !piece.grows.is_anywhere() || piece.drifts.is_some() {
                        cx.error(
                            format!("{at}/shape"),
                            "blades grow evenly",
                            "a blade told where to grow",
                            "copies of a prop, or no grows and no drifts",
                        );
                    }
                }
                if let Some(drifts) = &piece.drifts {
                    check_groves(&format!("{at}/drifts"), drifts, cx);
                }
            }
        }
    }
}

fn check_groves(at: &str, groves: &Groves, cx: &mut RowCheck) {
    cx.range(
        format!("{at}/across"),
        groves.across.0,
        NARROWEST_GROVE.0,
        WIDEST_GROVE.0,
        "m",
    );
    cx.range(format!("{at}/open"), groves.open, 0.0, 1.0, "of its ground");
    cx.range(format!("{at}/rim"), groves.rim, 0.0, 1.0, "of its ground");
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

impl GroundSounds {
    fn check(&self, cx: &mut RowCheck) {
        cx.range("/sounds/reach", self.reach.0, 1.0, 1000.0, "m");
        cx.count("/sounds/channels", self.channels.len(), 1, 16, "channels");
        for (index, sound) in self.channels.iter().enumerate() {
            let at = format!("/sounds/channels/{index}");
            cx.range(
                format!("{at}/channel"),
                sound.channel,
                1,
                64,
                "a channel number",
            );
            cx.range(format!("{at}/volume"), sound.volume, 0.0, 4.0, "volume");
        }
    }
}

/// What ground sounds like underfoot.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceDef {
    /// What the surface is called.
    pub name: String,
    /// The sound a step on it makes.
    pub footstep: SfxId,
}

impl NamedContent for SurfaceDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for SurfaceDef {
    const TABLE: &'static str = "surface";

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
    }
}
