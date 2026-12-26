use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Loading, RowCheck, SchemaMark, serial};
use crate::core::math::{Pos, Rgb};
use crate::core::render::camera::Tone;
use crate::core::render::world::sky::Sky;
use crate::core::units::{Degrees, Meters, Stops};
use crate::core::vfx::ShaderUse;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::stages::{RAIN, SKY};
use crate::systems::area::{AreaDef, WeatherDef};

/// How many point lights a tile of ground holds at most, on average over each block of tiles an
/// area's budgets hold over: the renderer lights every fragment by all the lights clustered over
/// it, so a scene stays cheap while the ground in view holds few.
pub const MAX_LIGHTS: usize = 8;

/// The light an area stands in: a sun standing where it stands at noon, which also lights the sky
/// above it unless the sky is dark, the full moon opposite it lighting the world by night; how
/// the dome of that sky is painted, with the weather's clouds, the moon and the stars, by a shader
/// of the sky stage; the light in the shade, and the grade its picture is finished by.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct AreaLight {
    /// No sun and no sky either without one: a cave, a house.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun: Option<Sun>,
    /// What draws the sky, with the weather's clouds, the moon and the stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dome: Option<ShaderUse>,
    /// The colour of the light in the shade.
    pub ambient: Rgb,
    /// How the picture is finished.
    #[schemars(extend("default" = Grade::PLAIN))]
    #[serde(default, skip_serializing_if = "Grade::is_plain")]
    pub grade: Grade,
    /// The air's where the light has a sun and the dark without, unless it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("by the sun"))]
    pub sky: Option<Sky>,
    /// How many times more the liquid in saturated air scatters the sky's light than dry air's
    /// dust.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub moist_scatter: f32,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Sun {
    /// How high above the horizon the sun stands at noon.
    pub elevation: Degrees,
    /// Which way the noon sun stands, clockwise from north.
    pub azimuth: Degrees,
    /// The colour of the sunlight.
    pub color: Rgb,
}

/// How the picture is finished: a tint laid over the whole of it, `strength` of the way toward
/// `color`, opened `exposure` brighter than the engine opens every picture, its colours
/// `saturation` times as saturated, its midtones `contrast` times as contrasted and its light
/// warmed toward amber by `warmth`, or cooled toward blue below 0.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Grade {
    /// The colour the picture is tinted toward.
    pub color: Rgb,
    /// How far the whole picture is tinted toward the grade's colour, from 0 to 1.
    pub strength: f32,
    /// How much brighter the picture is opened than the engine opens every picture.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Stops::is_zero")]
    pub exposure: Stops,
    /// How rich the colours are, 1 unchanged.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub saturation: f32,
    /// How strong the contrast is, 1 unchanged.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub contrast: f32,
    /// Above 0 warms the light toward amber, below 0 cools it toward blue.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub warmth: f32,
}

impl Default for Grade {
    fn default() -> Grade {
        Grade::PLAIN
    }
}

impl Grade {
    /// No tint and the engine's own finish.
    pub const PLAIN: Grade = Grade {
        color: Rgb::WHITE,
        strength: 0.0,
        exposure: Stops(0.0),
        saturation: 1.0,
        contrast: 1.0,
        warmth: 0.0,
    };

    fn is_plain(&self) -> bool {
        *self == Grade::PLAIN
    }

    /// The finish `share` of the way from this one to `other`.
    pub fn toward(self, other: Grade, share: f32) -> Grade {
        let mix = |from: f32, to: f32| from + (to - from) * share;
        Grade {
            color: self.color.toward(other.color, share),
            strength: mix(self.strength, other.strength),
            exposure: Stops(mix(self.exposure.0, other.exposure.0)),
            saturation: mix(self.saturation, other.saturation),
            contrast: mix(self.contrast, other.contrast),
            warmth: mix(self.warmth, other.warmth),
        }
    }

    /// The finish the camera gives the picture.
    pub fn tone(&self) -> Tone {
        Tone {
            exposure: self.exposure,
            saturation: self.saturation,
            contrast: self.contrast,
            warmth: self.warmth,
        }
    }
}

impl Grade {
    /// Holds the grade at `pointer` to how far a picture is finished.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/strength"),
            self.strength,
            0.0,
            1.0,
            "of the way toward the grade's colour,",
        );
        cx.range(
            format!("{pointer}/exposure"),
            self.exposure.0,
            -3.0,
            3.0,
            "stops",
        );
        cx.range(
            format!("{pointer}/saturation"),
            self.saturation,
            0.0,
            2.0,
            "times the saturation",
        );
        cx.range(
            format!("{pointer}/contrast"),
            self.contrast,
            0.5,
            2.0,
            "times the contrast",
        );
        cx.range(
            format!("{pointer}/warmth"),
            self.warmth,
            -1.0,
            1.0,
            "toward amber",
        );
    }
}

impl AreaLight {
    /// Broad daylight outside.
    pub fn day() -> AreaLight {
        AreaLight {
            sun: Some(Sun {
                elevation: Degrees(52.0),
                azimuth: Degrees(215.0),
                color: Rgb([255, 248, 236]),
            }),
            sky: None,
            dome: None,
            ambient: Rgb([80, 95, 125]),
            grade: Grade::PLAIN,
            moist_scatter: 0.5,
        }
    }

    /// What stands over the area.
    pub fn over(&self) -> Sky {
        self.sky.unwrap_or(match self.sun {
            Some(_) => Sky::Air,
            None => Sky::Dark,
        })
    }

    /// What paints the dome of the open sky: nothing under the dark.
    pub fn dome_drawn(&self) -> Option<&ShaderUse> {
        self.dome.as_ref().filter(|_| self.over().is_air())
    }

    /// How many times more than dry air's dust the air scatters the sky's light as moist as
    /// `humidity`.
    pub fn scattering(&self, humidity: f32) -> f32 {
        1.0 + self.moist_scatter * humidity
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if let Some(sun) = &self.sun {
            cx.range(
                format!("{pointer}/sun/elevation"),
                sun.elevation.0,
                0.0,
                90.0,
                "degrees above the horizon",
            );
            cx.range(
                format!("{pointer}/sun/azimuth"),
                sun.azimuth.0,
                0.0,
                360.0,
                "degrees from north",
            );
        }
        self.grade.check(&format!("{pointer}/grade"), cx);
        cx.at_least(
            format!("{pointer}/moist_scatter"),
            self.moist_scatter,
            0.0,
            "times as much",
        );
    }
}

/// Every area's sky dome is painted by a shader of the sky stage, and every weather's rain and
/// snow drawn by one of the rain stage.
pub fn check_shaders(loading: &mut Loading) {
    let content = loading.content();
    for (id, area) in loading.rows::<AreaDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(dome) = &area.light.dome {
            dome.check(&content, SKY, "/light/dome", &mut check);
        }
        loading.row_errors(id, check);
    }
    for (id, weather) in loading.rows::<WeatherDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(rain) = &weather.rain {
            rain.drawn_by
                .check(&content, RAIN, "/rain/drawn_by", &mut check);
        }
        if let Some(snow) = &weather.snow {
            snow.drawn_by
                .check(&content, RAIN, "/snow/drawn_by", &mut check);
        }
        loading.row_errors(id, check);
    }
}

/// A light standing in an area: a point `height` above the ground at `at`, reaching `radius`
/// around, flickering `flicker` of the way between dark and full.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointLightDef {
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    pub color: Rgb,
    pub intensity: f32,
    pub radius: Meters,
    pub height: Meters,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub flicker: f32,
    /// How much of its brightness it shines with under the sky; all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<SkyCondition>,
}

impl PointLightDef {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        check_point(
            pointer,
            cx,
            (self.intensity, self.radius, self.height, self.flicker),
        );
    }
}

/// Holds a point light at `pointer`, a scene's own or one a prop carries, to how bright it
/// shines, how far it reaches, how high it sits and how much it flickers.
pub fn check_point(
    pointer: &str,
    cx: &mut RowCheck,
    (intensity, radius, height, flicker): (f32, Meters, Meters, f32),
) {
    cx.range(
        format!("{pointer}/intensity"),
        intensity,
        0.0,
        100.0,
        "brightness",
    );
    cx.range(format!("{pointer}/radius"), radius.0, 0.5, 32.0, "m");
    cx.range(format!("{pointer}/height"), height.0, 0.0, 16.0, "m");
    cx.range(format!("{pointer}/flicker"), flicker, 0.0, 1.0, "flicker");
}
