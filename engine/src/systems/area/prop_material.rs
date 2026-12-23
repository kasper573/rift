//! How the game draws a material of a prop's model in place of the world's own look: in pictures
//! of the game's, by a shader of the prop stage filled with the material's values, or both. Many
//! props share one, as many models share a material, so a kit of models that draws in the same
//! few pictures holds each of them once.

use crate::systems::area::stages::PROP;
use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;
use crate::core::content::{ContentFile, ContentId, ImageRef, Loading, RowCheck, serial};
use crate::core::math::ColorGradient;
use crate::core::units::Meters;
use crate::core::vfx::{ParamValue, VfxShaderId};

pub type PropMaterialId = ContentId<PropMaterialDef>;

/// What draws a material of a model in place of what the model gives it. `color` is the picture
/// its colours are read from and `normal` the one its relief is, each laid by the model's own
/// texture coordinates and repeating past their edges, in place of the model's own pictures: a
/// model drawn this way needs to carry none. `shader` is a shader of the prop stage, drawing in
/// place of the world's own look, and `params` the values it fills the shader's parameters with; a
/// parameter left out keeps the shader's default. A thin material, a leaf or a petal, is
/// `translucency` translucent: that share of the light falling on either side of a face shines
/// through to the other, so a crown seen from beneath glows where the sun stands over it. A shader
/// that draws past the mesh, spreading its leaves into cards facing the eye, says how far at most
/// in `overhang`, in the model's metres: the prop's bounds and its impostor's frame grow by it.
/// `wear` lies over the colours by the model's second texture coordinates.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropMaterialDef {
    /// The picture its colours are read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the model's own"))]
    pub color: Option<ImageRef>,
    /// The picture its surface relief is read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the model's own"))]
    pub normal: Option<ImageRef>,
    /// Draws the material in place of the usual look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the usual look"))]
    pub shader: Option<VfxShaderId>,
    /// The values the shader is filled with.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    #[schemars(transform = crate::core::content::laid_as_value)]
    pub params: BTreeMap<String, ParamValue>,
    /// How much light shines through from one side to the other, as through a leaf.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub translucency: f32,
    /// How far the shader draws beyond the model's surface at most.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_meters")]
    pub overhang: Meters,
    /// Weathering laid over the colours: moss on eaves, grime at a wall's foot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wear: Option<PropWear>,
    /// Whether what is drawn in it blocks light, casting a shadow. Set false only where the shadow
    /// looks wrong for the game, as a lantern's thin cage does around its flame: it still takes
    /// light and shadow as before.
    #[schemars(extend("default" = true))]
    #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
    pub shadow: bool,
}

/// Weathering over a material's colours, laid by its model's second texture coordinates so it
/// falls over a whole roof or beam however the first set repeats the colours' picture: moss on a
/// roof's eaves, grime at a wall's foot. Where `mask` is white the surface takes the wear's colour,
/// which `mottle` picks between `colors` at each point, black for its `from`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct PropWear {
    /// A picture that is white where the wear shows.
    pub mask: ImageRef,
    /// A picture that picks each spot's colour between the two wear colours.
    pub mottle: ImageRef,
    /// The two colours the wear is drawn between.
    pub colors: ColorGradient,
}

impl ContentFile for PropMaterialDef {
    const TABLE: &'static str = "prop_material";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        if self.color.is_none() && self.normal.is_none() && self.shader.is_none() && self.shadow {
            cx.flaw(
                "",
                "a material that changes nothing",
                "no picture, no shader and a shadow",
                "a colour picture, a normal picture, a shader or no shadow",
            );
        }
        cx.range(
            "/translucency",
            self.translucency,
            0.0,
            1.0,
            "of the light shining through",
        );
        cx.at_least("/overhang", self.overhang.0, 0.0, "metres past the mesh");
    }
}

/// Every prop material that names a shader names one of the prop stage and fills only the
/// parameters it declares, each with a value of its kind and within its range; one that names
/// none fills none.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, material) in loading.rows::<PropMaterialDef>(&content) {
        let mut check = RowCheck::default();
        match material.shader {
            Some(shader) => {
                let shader = shader.get(&content);
                if shader.stage != PROP {
                    check.error(
                        "/shader",
                        "a shader of another stage",
                        shader.stage.label(),
                        "a shader of the prop stage",
                    );
                }
                for (name, value) in &material.params {
                    shader.check_fill(&mut check, &format!("/params/{name}"), name, Some(value));
                }
            }
            None => {
                for name in material.params.keys() {
                    check.error(
                        format!("/params/{name}"),
                        "a value with no shader to fill",
                        name,
                        "no values, or a shader that declares them",
                    );
                }
            }
        }
        loading.row_errors(id, check);
    }
}
