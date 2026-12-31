use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    ContentFile, ContentId, ImageRef, Loading, RowCheck, SchemaMark, serial,
};
use crate::core::ground::{ClumpField, Clumps};
use crate::core::math::Rgba;
use crate::core::render::world::terrain::{GROUND_PICTURE, Mottle, WetLook};
use crate::core::units::Meters;
use crate::core::vfx::ShaderUse;
use crate::systems::area::prop::{MAX_SCALE, MIN_SCALE, PropId, SizeRange, Wading};
use crate::systems::area::soundscape::SoundLoop;
use crate::systems::area::stages::COVER;

pub type TerrainId = ContentId<TerrainDef>;

/// A terrain the ground is painted with: its colour, under a picture if it has one, what a step
/// on it sounds like, what is heard where it lies, what grows on it, and whether anyone walks
/// on it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainDef {
    /// The colour of the ground.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub color: Rgba,
    /// What a step on it sounds like.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub footstep: SfxId,
    /// The picture laid over the ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<GroundPicture>,
    /// How its colour strays over the ground in broad patches; one tone everywhere without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mottle: Option<Mottle>,
    /// Whether nobody can walk on it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub blocks: bool,
    /// How much of itself the terrain gives the liquid over it, 0 clean sand or rock to 1 a mud
    /// that clouds shallow liquid in its own colour.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub silt: f32,
    /// How the ground looks soaked through where rain or a shoreline wets it; they leave it as
    /// it is without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet: Option<WetLook>,
    /// What is heard where the terrain lies, the wind over a snowfield or a desert's: each as
    /// loud as the share of the ground within its reach of the listener the terrain covers, so
    /// the sounds of one terrain give way to the next's over the ground between.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub sounds: Vec<SoundLoop>,
    /// How what grows on it lies in clumps and glades; evenly over all of it without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clumps: Option<Clumps>,
    /// What stands wherever the terrain is painted, a storey each: a wood's trees, the bushes
    /// between them, its boulders. Where two storeys would stand in one another, the later
    /// one's prop gives way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stands: Vec<GrowthLayer>,
    /// The small things that lie or grow on it, drawn near the viewer only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub litter: Option<Litter>,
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
    /// Whether the picture lies in one unbroken pattern, as paving or planks do; its repeat is
    /// hidden without.
    #[schemars(title = "Unbroken pattern", extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub patterned: bool,
}

/// How far a ground's picture may stretch before it repeats.
pub const SMALLEST_TILE: Meters = Meters(0.5);
pub const LARGEST_TILE: Meters = Meters(64.0);
/// How wide a terrain's mottle patches may lie.
const NARROWEST_MOTTLE: Meters = Meters(1.0);
const WIDEST_MOTTLE: Meters = Meters(5000.0);
/// How far a terrain's sounds may be read round the listener.
const NEAREST_GROUND: Meters = Meters(1.0);
const FARTHEST_GROUND: Meters = Meters(1000.0);
/// The most sounds one terrain or place is heard by.
pub const MAX_SOUNDS: usize = 16;

/// Small things drawn near the viewer only, which nobody bumps into: what a ground grows or lies
/// under where it is painted, from heavily to not at all as it blends into others. A shader of
/// the cover stage draws a `sheet` a hair over the ground, if it has one, and its `layers`, all
/// of them laid out from `seed`, so a designer can turn the seed until the scatter pleases.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
#[schemars(transform = SchemaMark::EitherOf.with(vec!["layers", "sheet"]))]
pub struct Litter {
    /// What it is made of, a layer each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<GrowthLayer>,
    /// Whether the shader also draws a layer lying just over the ground.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub sheet: bool,
    /// What draws it.
    pub drawn_by: ShaderUse,
    /// Changes where each piece lands.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
}

/// One layer of what grows on a terrain.
///
/// As a stand it sows `per_square_meter` sites, one to each cell of a lattice of its own, and on
/// each that takes root grows one of `props`, turned any way, where the terrain paints the ground
/// and nothing placed takes it. Every site follows from `seed` and where it lies, so a stand
/// grows alike over ground of any size and costs only the ground looked at.
///
/// As litter it holds so many copies of its props, or bare blades, on a square metre painted at
/// full weight.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrowthLayer {
    /// The kinds of prop that grow here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub props: Vec<GrownKind>,
    /// Bare blades standing up from the ground in place of props, drawn without a model. Litter
    /// only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blade: Option<Blade>,
    /// How many a square metre holds.
    pub per_square_meter: f32,
    /// How large its props grow, of their models' own size: in a stand the larger the thicker it
    /// takes root, and the largest of them lying evenly among the rest, the ones a view shows
    /// from farthest.
    #[schemars(extend("default" = SizeRange::default()))]
    #[serde(default, skip_serializing_if = "SizeRange::is_default")]
    pub size: SizeRange,
    /// Where among the terrain's clumps and glades it grows. Blades grow evenly.
    #[schemars(extend("default" = Among::default()))]
    #[serde(default, skip_serializing_if = "Among::is_anywhere")]
    pub among: Among,
    /// Clumps of its own it grows in and nowhere else, thickest and largest at their hearts: an
    /// outcrop's rocks, a thicket, a drift of one flower. Two layers whose clumps share a seed
    /// and a width lie in the same places, the one open over less ground inside the other.
    /// Without it, it grows wherever the terrain's clumps let it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clumps: Option<Clumps>,
    /// The least room between two of a stand's props, as a share of how wide they lie.
    ///
    /// Where two sites crowd each other the wider prop stays, so a stand sown thicker than its room
    /// allows grows as thick as it can, the large among the small. With none they stand wherever
    /// they are sown, through one another too.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub apart: f32,
    /// How a stand's kinds keep to patches of their own; mixed evenly without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patches: Option<StandPatches>,
    /// How a stand grows where liquid lies over the ground: without it, it grows on dry ground
    /// alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wading: Option<Wading>,
    /// The colours litter's copies are drawn between, each copy somewhere on the way from one to
    /// the other.
    #[schemars(extend("default" = Tint::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub tint: Tint,
    /// What a stand is laid out from; litter has one seed for all its layers.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
}

/// A kind of prop a layer grows, how common it is among the layer's kinds, and where among the
/// terrain's clumps a stand keeps it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrownKind {
    /// The prop that grows.
    pub prop: PropId,
    /// How common it is among the layer's other kinds.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub share: f32,
    /// Where among the terrain's clumps it keeps to.
    #[schemars(extend("default" = KeepsTo::default()))]
    #[serde(default, skip_serializing_if = "KeepsTo::is_anywhere")]
    pub keeps_to: KeepsTo,
}

/// Where among its terrain's clumps a kind of a stand keeps to: the heart of the clumps, where
/// the growth lies thickest, or their edges, where it thins toward a glade. It is as much
/// commoner among the stand's kinds there as the growth is thick or thin, so a wood's fringe is
/// of the kinds that take the light and its heart of those that stand the shade.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepsTo {
    /// All over them alike.
    #[default]
    Anywhere,
    /// Where the growth lies thickest.
    Heart,
    /// Where the growth thins toward a glade.
    Edge,
}

impl KeepsTo {
    pub fn is_anywhere(&self) -> bool {
        *self == KeepsTo::Anywhere
    }
}

/// Where a layer grows among its terrain's clumps and glades. In the clumps or in the glades it
/// takes root as often as the growth there is thick or open, and a stand grows no larger than
/// that share of its range of sizes, so trees thin out and shrink toward a glade and what fills
/// the glade dwindles under the trees.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Among {
    /// Evenly over all of it.
    #[default]
    Anywhere,
    /// Where the growth is thick.
    Clumps,
    /// Where the ground lies open.
    Glades,
}

impl Among {
    pub fn is_anywhere(&self) -> bool {
        *self == Among::Anywhere
    }

    /// The field something on this side of `clumps` grows by, within the field of its `own` if
    /// it has one: none where it grows evenly.
    pub fn grown_by(self, clumps: Option<Clumps>, own: Option<Clumps>) -> Option<ClumpField> {
        let sided = clumps.and_then(|clumps| match self {
            Among::Anywhere => None,
            Among::Clumps => Some(ClumpField::thick(clumps)),
            Among::Glades => Some(ClumpField::open(clumps)),
        });
        match (sided, own.map(ClumpField::thick)) {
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
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct StandPatches {
    /// How wide each kind's patches are.
    pub across: Meters,
    /// How many times thicker a kind grows where it thrives most than where it thrives least.
    pub dominance: f32,
}

/// A blade standing up from the ground, `width` across at its root and `height` tall.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blade {
    /// How wide the blade is at its root.
    pub width: Meters,
    /// How tall the blade stands.
    pub height: Meters,
}

/// The two colours what is tinted lies between.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[Rgba; 2]", into = "[Rgba; 2]")]
#[schemars(with = "[Rgba; 2]")]
pub struct Tint {
    /// One end of the range each copy picks its colour from.
    pub from: Rgba,
    /// The other end of the range each copy picks its colour from.
    pub to: Rgba,
}

crate::two_ends!(Tint { from, to }: Rgba);

impl Default for Tint {
    fn default() -> Tint {
        Tint {
            from: Rgba::WHITE,
            to: Rgba::WHITE,
        }
    }
}

/// One kind of thing a litter is made of: blades, or copies of one prop, `per_square_meter` of
/// them where the terrain is painted at full weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LitterPiece {
    pub shape: PieceShape,
    pub per_square_meter: f32,
    pub size: SizeRange,
    pub tint: Tint,
    pub among: Among,
    pub clumps: Option<Clumps>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PieceShape {
    Blade(Blade),
    Prop(PropId),
}

impl Litter {
    /// What its layers are made of, in their order: a layer of several props is a piece each,
    /// with the prop's share of the layer's thickness.
    pub fn pieces(&self) -> Vec<LitterPiece> {
        self.layers
            .iter()
            .flat_map(|layer| {
                let piece = |shape, share: f32| LitterPiece {
                    shape,
                    per_square_meter: layer.per_square_meter * share,
                    size: layer.size,
                    tint: layer.tint,
                    among: layer.among,
                    clumps: layer.clumps,
                };
                let shares: f32 = layer.props.iter().map(|kind| kind.share).sum();
                let props = layer
                    .props
                    .iter()
                    .map(move |kind| piece(PieceShape::Prop(kind.prop), kind.share / shares));
                let blade = layer
                    .blade
                    .map(|blade| piece(PieceShape::Blade(blade), 1.0));
                props.chain(blade).collect::<Vec<_>>()
            })
            .collect()
    }
}

/// The most layers a terrain grows in its stands, and in its litter.
pub const MAX_LAYERS: usize = 8;

/// How far apart a stand may keep its props, as a share of how wide they lie.
pub const MAX_STAND_APART: f32 = 4.0;

/// The narrowest and the widest a clump or a patch of a kind is told to be.
pub const NARROWEST_CLUMP: Meters = Meters(4.0);
pub const WIDEST_CLUMP: Meters = Meters(10_000.0);

/// The most a kind may stand thicker where it thrives than where it doesn't.
pub const MAX_DOMINANCE: f32 = 10_000.0;

/// The most props a square metre of a stand holds.
pub const MAX_STAND_DENSITY: f32 = 0.25;

/// How thick litter may grow: what a whole area at full weight draws in one pass.
pub const MAX_BLADES_PER_SQUARE_METER: f32 = 256.0;
pub const MAX_STREWN_PER_SQUARE_METER: f32 = 8.0;

/// The sizes litter's copies may have.
const SMALLEST_LITTER: f32 = 0.05;
const LARGEST_LITTER: f32 = 4.0;

impl ContentFile for TerrainDef {
    const TABLE: &'static str = "terrain";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range(
            "/silt",
            self.silt,
            0.0,
            1.0,
            "of itself given to the liquid",
        );
        cx.count("/sounds", self.sounds.len(), 0, MAX_SOUNDS, "sounds");
        for (index, sound) in self.sounds.iter().enumerate() {
            let at = format!("/sounds/{index}");
            sound.check(&at, (NEAREST_GROUND, FARTHEST_GROUND), cx);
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
        if let Some(clumps) = &self.clumps {
            check_clumps("/clumps", clumps, cx);
        }
        cx.count("/stands", self.stands.len(), 0, MAX_LAYERS, "stands");
        for (index, stand) in self.stands.iter().enumerate() {
            stand.check_stand(&format!("/stands/{index}"), cx);
        }
        if let Some(litter) = &self.litter {
            cx.count(
                "/litter/layers",
                litter.layers.len(),
                0,
                MAX_LAYERS,
                "layers",
            );
            for (index, layer) in litter.layers.iter().enumerate() {
                layer.check_litter(&format!("/litter/layers/{index}"), cx);
            }
        }
    }
}

impl GrowthLayer {
    fn check_stand(&self, at: &str, cx: &mut RowCheck) {
        self.check_kinds(at, cx);
        if self.blade.is_some() {
            cx.error(
                format!("{at}/blade"),
                "not in a stand",
                "bare blades",
                "Only litter can be bare blades.",
            );
        }
        if self.tint != Tint::default() {
            cx.error(
                format!("{at}/tint"),
                "not in a stand",
                "a tint",
                "Only litter can be tinted.",
            );
        }
        cx.above_up_to(
            format!("{at}/per_square_meter"),
            self.per_square_meter,
            0.0,
            MAX_STAND_DENSITY,
            "props per square metre,",
        );
        self.size
            .check(&format!("{at}/size"), (MIN_SCALE, MAX_SCALE), cx);
        cx.range(
            format!("{at}/apart"),
            self.apart,
            0.0,
            MAX_STAND_APART,
            "of how wide its props lie",
        );
        if let Some(patches) = &self.patches {
            cx.range(
                format!("{at}/patches/across"),
                patches.across.0,
                NARROWEST_CLUMP.0,
                WIDEST_CLUMP.0,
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
        if let Some(wading) = &self.wading {
            wading.check(&format!("{at}/wading"), cx);
        }
    }

    fn check_litter(&self, at: &str, cx: &mut RowCheck) {
        self.check_kinds(at, cx);
        let kept = self
            .props
            .iter()
            .position(|kind| !kind.keeps_to.is_anywhere());
        let stands_only = [
            (self.apart != 0.0, "apart".to_owned()),
            (self.patches.is_some(), "patches".to_owned()),
            (self.wading.is_some(), "wading".to_owned()),
            (self.seed != 0, "seed".to_owned()),
            (
                kept.is_some(),
                format!("props/{}/keeps_to", kept.unwrap_or_default()),
            ),
        ];
        for (_, field) in stands_only.into_iter().filter(|(stated, _)| *stated) {
            cx.error(
                format!("{at}/{field}"),
                "not in litter",
                field.rsplit('/').next().unwrap_or_default(),
                "Litter can't keep this. Move the layer to Stands.",
            );
        }
        let most = match self.blade {
            Some(_) => MAX_BLADES_PER_SQUARE_METER,
            None => MAX_STREWN_PER_SQUARE_METER,
        };
        cx.at_least(
            format!("{at}/per_square_meter"),
            self.per_square_meter,
            0.0,
            "on a square metre",
        );
        if self.per_square_meter > most {
            cx.error(
                format!("{at}/per_square_meter"),
                "too thick",
                self.per_square_meter,
                format!("Too thick: at most {most} on a square metre."),
            );
        }
        self.size
            .check(&format!("{at}/size"), (SMALLEST_LITTER, LARGEST_LITTER), cx);
        if let Some(blade) = &self.blade {
            cx.range(format!("{at}/blade/width"), blade.width.0, 0.01, 0.5, "m");
            cx.range(format!("{at}/blade/height"), blade.height.0, 0.05, 1.5, "m");
            if !self.among.is_anywhere() || self.clumps.is_some() {
                cx.error(
                    format!("{at}/blade"),
                    "blades told where to grow",
                    "among or clumps",
                    "Blades grow evenly.",
                );
            }
        }
    }

    fn check_kinds(&self, at: &str, cx: &mut RowCheck) {
        if self.props.is_empty() != self.blade.is_some() {
            let found = match self.blade {
                Some(_) => "both",
                None => "neither",
            };
            cx.error(
                format!("{at}/props"),
                "props or a blade",
                found,
                "A layer has props or a blade.",
            );
        }
        cx.count(format!("{at}/props"), self.props.len(), 0, 16, "props");
        for (index, kind) in self.props.iter().enumerate() {
            cx.above_up_to(
                format!("{at}/props/{index}/share"),
                kind.share,
                0.0,
                1000.0,
                "times as common,",
            );
        }
        if let Some(clumps) = &self.clumps {
            check_clumps(&format!("{at}/clumps"), clumps, cx);
        }
    }
}

fn check_clumps(at: &str, clumps: &Clumps, cx: &mut RowCheck) {
    cx.range(
        format!("{at}/across"),
        clumps.across.0,
        NARROWEST_CLUMP.0,
        WIDEST_CLUMP.0,
        "m",
    );
    cx.range(format!("{at}/open"), clumps.open, 0.0, 1.0, "of its ground");
    cx.range(format!("{at}/rim"), clumps.rim, 0.0, 1.0, "of its ground");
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
                format!("Ground pictures are {GROUND_PICTURE} × {GROUND_PICTURE} pixels."),
            );
        }
        loading.row_errors(id, check);
    }
}

/// Every terrain's litter is drawn by a shader of the cover stage.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, terrain) in loading.rows::<TerrainDef>(&content) {
        let Some(litter) = &terrain.litter else {
            continue;
        };
        let mut check = RowCheck::default();
        litter
            .drawn_by
            .check(&content, COVER, "/litter/drawn_by", &mut check);
        loading.row_errors(id, check);
    }
}
