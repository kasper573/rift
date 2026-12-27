//! How a surface looks and sounds, on props and on what is built. Many props share one, as many
//! models share a material, so a kit of models that draws in the same few pictures holds each of
//! them once.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::{
    Content, ContentFile, ContentId, ImageRef, Loading, RowCheck, SchemaMark, serial,
};
use crate::core::math::Rgb;
use crate::core::units::Meters;
use crate::core::vfx::ShaderUse;
use crate::systems::area::stages::PROP;

pub type MaterialId = ContentId<MaterialDef>;

/// How a surface looks and sounds, wherever a prop's model or what is built is made of it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::EitherOf.with(vec!["picture", "drawn_by", "relief", "shadow"]))]
pub struct MaterialDef {
    /// The picture its colours are read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("its shader's, or its model's own colours"))]
    pub picture: Option<ImageRef>,
    /// The shader that draws it in place of the usual look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the usual look"))]
    pub drawn_by: Option<ShaderUse>,
    /// The picture its surface relief is read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("flat"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub relief: Option<ImageRef>,
    /// How many metres the picture covers on what is built. A model lays it its own way.
    pub tile: Meters,
    /// Heard under whoever walks on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the ground's under it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub footstep: Option<SfxId>,
    /// How much light shines through from one side to the other, as through a leaf.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub translucency: f32,
    /// Whether what is drawn in it casts a shadow. It takes light and shadow either way.
    #[schemars(extend("default" = true))]
    #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
    pub shadow: bool,
    /// Weathering laid over the colours: moss on eaves, grime at a wall's foot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub wear: Option<Wear>,
    /// How a roof raises the picture into tiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub rolled: Option<RolledTiles>,
}

/// Weathering over a material's colours, laid by its model's second texture coordinates so it
/// falls over a whole roof or beam however the first set repeats the colours' picture.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Wear {
    /// A picture that is white where the wear shows.
    pub mask: ImageRef,
    /// A picture that picks each spot's colour between the two wear colours.
    pub mottle: ImageRef,
    /// The colour of the wear where the mottle is black.
    pub from: Rgb,
    /// The colour of the wear where the mottle is white.
    pub to: Rgb,
}

/// How the picture of a roof's tiles is laid out, so each can be raised out of it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct RolledTiles {
    /// How many rows of tiles the picture holds.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(transform = SchemaMark::Start.with(6))]
    pub rows: u32,
    /// How many courses of tiles the picture holds.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(transform = SchemaMark::Start.with(4))]
    pub courses: u32,
    /// How far a tile stands out of the roof.
    pub proud: Meters,
}

/// The most rows or courses of tiles one picture holds.
const MAX_TILES: u32 = 64;

impl MaterialDef {
    /// How far past the shape it is on it draws: as far as its shader moves it.
    pub fn reach(&self, content: &Content) -> Meters {
        let drawn_by = self.drawn_by.as_ref();
        drawn_by.map_or(Meters(0.0), |drawn_by| drawn_by.reach(content))
    }

    /// Whether its shader moves the shape it is on from moment to moment.
    pub fn moves(&self, content: &Content) -> bool {
        (self.drawn_by.as_ref()).is_some_and(|drawn_by| drawn_by.shader.get(content).moves())
    }
}

impl ContentFile for MaterialDef {
    const TABLE: &'static str = "material";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range(
            "/translucency",
            self.translucency,
            0.0,
            1.0,
            "of the light shining through",
        );
        cx.range("/tile", self.tile.0, 0.05, 64.0, "m");
        if let Some(rolled) = &self.rolled {
            cx.range("/rolled/rows", rolled.rows, 1, MAX_TILES, "rows of tiles");
            cx.range(
                "/rolled/courses",
                rolled.courses,
                1,
                MAX_TILES,
                "courses of tiles",
            );
            let row = self.tile.0 / f64::from(rolled.rows.max(1));
            if !(0.0..=row).contains(&rolled.proud.0) {
                cx.error(
                    "/rolled/proud",
                    "out of range",
                    format!("{} m", rolled.proud.0),
                    format!("no more than a row is wide, which is {row:.3} m"),
                );
            }
        }
    }
}

/// Every material drawn by a shader names one of the prop stage and fills only the parameters it
/// declares, each with a value of its kind and within its range.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, material) in loading.rows::<MaterialDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(drawn_by) = &material.drawn_by {
            drawn_by.check(&content, PROP, "/drawn_by", &mut check);
        }
        loading.row_errors(id, check);
    }
}
