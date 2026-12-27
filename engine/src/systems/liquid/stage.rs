//! The stage a liquid's shader runs in: the sheet an area lays over its ground wherever one of
//! its liquids lies, drawn after everything solid, over the picture of what lies behind it.

use crate::core::vfx::shader::{CLOCK_CHECK, site_prelude};
use crate::core::vfx::stage::{BLANK_VFX, main_defs, with_defs};
use crate::core::vfx::{ShaderPass, Stage, StageKind, StageSpec, Stages};
use crate::systems::area::stages::{treading, weather_helpers};
use crate::systems::liquid::ripples::{RIPPLE_CELL, RIPPLE_SIDE};

/// A shader painting the surface of a body of liquid.
pub const LIQUID: Stage = Stage::registered(&StageSpec {
    name: "liquid",
    title: "A liquid",
    kind: StageKind::Pass,
    header,
    check_header,
    prelude: site_prelude,
    required: &["vfx"],
    moving: None,
    blank: BLANK_VFX,
    wesl: true,
    names: &[
        "weather",
        "wind_gust",
        "bed",
        "column",
        "liquid",
        "silt",
        "seen_through",
        "mirror",
        "mirrors",
        "bends",
        "depth",
        "shore",
        "open",
        "fall",
        "position",
        "eye",
        "light",
        "shoreline",
        "ripple",
    ],
    passes,
});

pub fn register(stages: &mut Stages) {
    stages.add(LIQUID);
}

const HEADER: &str = include_str!("shaders/liquid.wesl");
const CHECK_HEADER: &str = include_str!("shaders/liquid_check.wgsl");
const WADING: &str = include_str!("shaders/wading.wgsl");

fn header() -> String {
    format!("{HEADER}\n{}", helpers())
}

fn check_header() -> String {
    format!("{CHECK_HEADER}\n{CLOCK_CHECK}\n{}", helpers())
}

fn helpers() -> String {
    format!(
        "{}\n{}\n// How far apart the points of the liquid the ripples are followed at lie, in metres, and how many of them the field holds each way.\nconst RIPPLE_CELL: f32 = {:?};\nconst RIPPLE_SIDE: f32 = {:?};",
        weather_helpers(),
        treading(WADING),
        RIPPLE_CELL.0,
        RIPPLE_SIDE as f32
    )
}

/// A liquid draws as the sheet over the ground's patches alone.
fn passes() -> Vec<ShaderPass> {
    vec![ShaderPass {
        name: "sheet",
        defs: with_defs(main_defs(), &["SHEET_PIECE"]),
    }]
}
