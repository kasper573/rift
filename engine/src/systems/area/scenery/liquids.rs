//! The liquids an area names, readied to lie as the view comes: each one's sheet, drawn with the
//! ground over its patches wherever the area's liquid map names it and liquid stands, through the
//! shader the liquid names; and what each is like from within, for its sheet and the ground under
//! it to read.

use bevy::prelude::*;

use crate::core::content::Content;
use crate::core::geometry::{PlacedShape, Shape};
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::RenderOrigin;
use crate::core::render::origin::ORIGIN_REACH;
use crate::core::render::world::gpu::draw::{GroundSheet, SheetOver};
use crate::core::render::world::liquid::{self, LiquidMaterial, LiquidOptics};
use crate::core::units::{MeterSize, Meters, Radians, Seconds};
use crate::core::vfx::board::ShaderBoardImage;
use crate::core::vfx::field::ShaderFieldImage;
use crate::core::vfx::render::{self as vfx_render, Run, SiteFrame};
use crate::core::vfx::uniform::{ParamsUniform, ShaderValue};
use crate::systems::area::Area;
use crate::systems::liquid::{LiquidId, SnowOn};

/// What each of `liquids` is like from within, by its place among them.
pub(super) fn looks(content: &Content, liquids: &[LiquidId]) -> Vec<LiquidOptics> {
    liquids
        .iter()
        .map(|liquid| {
            let def = liquid.get(content);
            LiquidOptics {
                clarity: def.look.clarity,
                depths: def.look.depths.color().to_linear(),
                murk: def.look.murk,
                glow: def.look.glow.map_or(LinearRgba::BLACK, |glow| {
                    glow.color.color().to_linear() * glow.strength
                }),
                settles: def.snow == SnowOn::Settles,
            }
        })
        .collect()
}

/// The sheet of each of `liquids`, by its place among them, whose shader has compiled, mirroring
/// the picture of the sky `sky` where the area has one. Its site is the area's ground within the
/// reach of the views' origin, told from it: what a shader reads of the site stays exact however
/// wide the area, and is laid again as the origin moves.
pub(super) fn sheets(
    world: &mut World,
    content: &Content,
    area: &Area,
    liquids: &[LiquidId],
    sky: Option<&Handle<Image>>,
) -> Vec<GroundSheet> {
    let origin = *world.resource::<RenderOrigin>();
    let reach = ORIGIN_REACH.0;
    let around = Rect::new(origin.at(), Size::zero()).inflate(reach, reach);
    let bounds = area.size.bounds().intersection(&around).unwrap_or(around);
    let site = PlacedShape {
        at: Pos::new(
            bounds.origin.x + bounds.size.width / 2.0,
            bounds.origin.y + bounds.size.height / 2.0,
        ),
        facing: Radians::default(),
        shape: Shape::Rect {
            width: Meters(bounds.size.width),
            height: Meters(bounds.size.height),
        },
    };
    let frame = SiteFrame::of_area(&site, |at| area.heights.height_at(at), &origin);
    let run = Run {
        progress: 0.0,
        time: Seconds(0.0),
    };
    let mut sheets = Vec::new();
    for (slot, id) in liquids.iter().enumerate() {
        let def = id.get(content);
        let (Ok(slot), Some(shader)) = (
            u8::try_from(slot),
            vfx_render::compiled_shader(world, def.look.shader),
        ) else {
            continue;
        };
        let params = ParamsUniform::pack(def.look.shader.get(content), |name| {
            def.look.params.get(name).copied().map(ShaderValue::from)
        });
        let board = world.resource::<ShaderBoardImage>().image.clone();
        let field = world.resource::<ShaderFieldImage>().image.clone();
        let material = world
            .resource_mut::<Assets<LiquidMaterial>>()
            .add(liquid::material(
                frame.uniform(run),
                params,
                shader,
                board,
                field,
            ));
        sheets.push(GroundSheet {
            over: SheetOver::Liquid {
                liquid: slot,
                sky: sky.cloned(),
            },
            color: def.look.depths.color().to_linear(),
            material: material.untyped(),
        });
    }
    sheets
}
