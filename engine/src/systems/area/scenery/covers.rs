//! The covers an area's terrains grow, readied to stand as the view comes: each cover's sheet,
//! drawn with the ground over its patches wherever its terrain paints; the blades the GPU grows
//! round the views; and the copies of the props its pieces strew, which the scenery's arena holds
//! chunk by chunk as it holds the area's props.

use std::sync::Arc;

use bevy::platform::collections::HashSet;
use bevy::prelude::*;

use super::expand::StrewnCover;
use crate::core::content::Content;
use crate::core::geometry::{PlacedShape, Shape};
use crate::core::ground::ClumpField;
use crate::core::math::Pos;
use crate::core::render::world::cover::{self, CoverMaterial, StrewnPiece};
use crate::core::render::world::gpu::draw::{GroundSheet, SheetOver};
use crate::core::render::world::gpu::grass::{BladeShape, GrassPiece, GrassPieceKey, GrassPieces};
use crate::core::units::{MeterSize, Meters, Radians, Seconds};
use crate::core::vfx::board::ShaderBoardImage;
use crate::core::vfx::render::{self as vfx_render, Run, SiteFrame};
use crate::systems::area::Area;
use crate::systems::area::prop::PropId;
use crate::systems::area::terrain::{Blade, PieceShape};

/// The covers of an area's terrains as its scenery stands them: each terrain's that has one.
pub(super) struct Covers {
    layers: Vec<CoverLayer>,
}

/// A cover a terrain grows, ready to stand: its slot among the area's terrains, the row of its
/// terrain's look, whether it lays a
/// sheet and the terrain's colour that is drawn in, its pieces strewing props and growing
/// blades, and the material its sheet and blades are drawn with.
#[derive(Clone)]
struct CoverLayer {
    slot: usize,
    look: u8,
    sheet: bool,
    ground_color: LinearRgba,
    copies: Vec<CopyPiece>,
    grass: Vec<GrassPiece>,
    blended: Handle<CoverMaterial>,
}

/// A piece of a cover strewing copies of a prop: the cover it belongs to, how it is spread, the
/// prop, the most its prop's model measures any way, how far from its middle it reaches on the
/// ground and how high it stands, and the material its copies are drawn with.
#[derive(Clone)]
pub(super) struct CopyPiece {
    pub cover: StrewnCover,
    pub spread: cover::Spread,
    pub grown: Option<ClumpField>,
    pub prop: PropId,
    pub extent: Meters,
    pub foot: Meters,
    pub height: Meters,
    pub material: Handle<CoverMaterial>,
}

impl CopyPiece {
    /// How far across the piece's largest copies measure.
    pub(super) fn largest(&self) -> Meters {
        Meters(self.extent.0 * f64::from(self.spread.size.1))
    }
}

impl Covers {
    pub(super) fn new(
        world: &mut World,
        content: &Content,
        area: &Area,
        looks: &[Option<u8>],
    ) -> Covers {
        Covers {
            layers: cover_layers(world, content, (area, looks), |_| None),
        }
    }

    /// These covers with those at `slots` among the area's terrains as `content` tells of them now.
    pub(super) fn following(
        &self,
        world: &mut World,
        content: &Content,
        (area, looks): (&Area, &[Option<u8>]),
        slots: &HashSet<usize>,
    ) -> Covers {
        let layers = cover_layers(world, content, (area, looks), |slot| {
            let kept = self.layers.iter().find(|layer| layer.slot == slot);
            let looks_alike = |layer: &&CoverLayer| looks.get(slot) == Some(&Some(layer.look));
            (kept.filter(|_| !slots.contains(&slot)))
                .filter(looks_alike)
                .cloned()
        });
        Covers { layers }
    }

    /// The pieces of the covers that grow blades.
    pub(super) fn grass(&self) -> Arc<GrassPieces> {
        let pieces = self.layers.iter().flat_map(|layer| &layer.grass);
        Arc::new(pieces.map(|piece| (piece.key, piece.clone())).collect())
    }

    /// The pieces of the covers that strew copies of a prop, in the order the scenery's arena
    /// draws them.
    pub(super) fn copies(&self) -> Vec<CopyPiece> {
        self.layers
            .iter()
            .flat_map(|layer| layer.copies.iter().cloned())
            .collect()
    }

    /// The sheets the covers lay over the ground.
    pub(super) fn sheets(&self) -> Vec<GroundSheet> {
        self.layers
            .iter()
            .filter(|layer| layer.sheet)
            .map(|layer| GroundSheet {
                over: SheetOver::Terrain(layer.look),
                color: layer.ground_color,
                material: layer.blended.clone().untyped(),
            })
            .collect()
    }
}

/// Each terrain with a cover, drawn in the look at the row `looks` has for its slot, readied to
/// lay it as the view comes: the material its sheet and blades are drawn with, through the terrain's cover shader with the area as its site, its pieces
/// growing blades, and those strewing a prop with how each is spread and the material its copies
/// are drawn with; or the one `kept` keeps for the terrain's slot.
fn cover_layers(
    world: &mut World,
    content: &Content,
    (area, looks): (&Area, &[Option<u8>]),
    kept: impl Fn(usize) -> Option<CoverLayer>,
) -> Vec<CoverLayer> {
    let bounds = area.size.bounds();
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
    let measures = |prop: PropId| {
        let info = prop.get(content).info(content)?;
        let bounds = info.bounds;
        Some((
            Meters(f64::from((bounds.max - bounds.min).max_element())),
            Meters(f64::from(info.top.foot())),
            Meters(f64::from(bounds.max.y)),
        ))
    };
    let mut layers = Vec::new();
    for (slot, terrain) in area.terrains.iter().enumerate() {
        if let Some(kept) = kept(slot) {
            layers.push(kept);
            continue;
        }
        let ground = terrain.get(content);
        let Some(look) = looks.get(slot).copied().flatten() else {
            continue;
        };
        let Some(litter) = &ground.litter else {
            continue;
        };
        let Some(shader) = vfx_render::compiled_shader(world, content, litter.drawn_by.shader)
        else {
            continue;
        };
        let frame = SiteFrame::of_area(&site);
        let run = Run {
            progress: 0.0,
            time: Seconds(0.0),
        };
        let params = litter.drawn_by.uniform(content);
        let material = |world: &mut World, strewn: Option<&StrewnPiece>| {
            let weather = world.resource::<ShaderBoardImage>().image.clone();
            world
                .resource_mut::<Assets<CoverMaterial>>()
                .add(cover::material(
                    frame.uniform(run),
                    params,
                    shader.clone(),
                    weather,
                    strewn,
                ))
        };
        let blended = material(world, None);
        let ground_color = ground.color.color().to_linear();
        let mut copies = Vec::new();
        let mut grass = Vec::new();
        for (index, piece) in litter.pieces().iter().enumerate() {
            let spread = cover::Spread {
                piece: index as u32,
                per_square_meter: piece.per_square_meter,
                size: (piece.size.min, piece.size.max),
                color: (
                    piece.tint.from.color().to_linear(),
                    piece.tint.to.color().to_linear(),
                ),
            };
            match piece.shape {
                PieceShape::Prop(prop) => {
                    let Some((extent, foot, height)) = measures(prop) else {
                        continue;
                    };
                    let strewn = StrewnPiece { spread, height };
                    copies.push(CopyPiece {
                        cover: StrewnCover {
                            slot,
                            seed: litter.seed,
                        },
                        spread,
                        grown: piece.among.grown_by(ground.clumps, piece.clumps),
                        prop,
                        extent,
                        foot,
                        height,
                        material: material(world, Some(&strewn)),
                    });
                }
                PieceShape::Blade(Blade { width, height }) => {
                    if let Ok(terrain) = u8::try_from(slot) {
                        grass.push(GrassPiece {
                            key: GrassPieceKey {
                                look,
                                nth: grass.len() as u32,
                            },
                            terrain,
                            piece: spread.piece,
                            seed: litter.seed,
                            per_square_meter: spread.per_square_meter,
                            size: spread.size,
                            color: spread.color,
                            shape: BladeShape {
                                width: width.0 as f32,
                                height: height.0 as f32,
                            },
                            material: blended.clone(),
                        });
                    }
                }
            }
        }
        layers.push(CoverLayer {
            slot,
            look,
            sheet: litter.sheet,
            ground_color,
            copies,
            grass,
            blended,
        });
    }
    layers
}
