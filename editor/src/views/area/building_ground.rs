//! The ground a building may be laid on by hand: dry, and held by no other building, floor or way.

use engine::core::geometry::inside_outline;
use engine::core::math::{Offset, Pos, Rect};
use engine::core::units::{Meters, Storey};
use engine::systems::area::group::{GroupCopy, standing_alone};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind, LiquidLying};
use engine::systems::build::Building;
use engine::systems::way::{Way, WayDef};
use geo::{Area, BooleanOps, BoundingRect, Buffer, MultiPolygon};

use super::draw::{DrawCx, DrawnChange, Refused};
use super::{enclose, nodes, shapes};
use crate::names::Naming;

/// How far a building may reach over what stands beside it: walls lie flush, and a house stands
/// at the edge of its street.
const BESIDE: f64 = 0.25;

/// The least ground two things hold that is told as one lying over the other, in square metres.
const OVER: f64 = 0.05;

/// How far apart the ground under a building is asked for liquid.
const ASKED_EVERY: f64 = 0.5;

/// Refuses `changes` where the ground storey of a building they lay would take ground that
/// something else holds, naming what is there. Ground a building held already is its own.
pub(super) fn refuse_held(changes: &[DrawnChange], cx: &DrawCx) -> Result<(), Refused> {
    for change in changes {
        match change {
            DrawnChange::Add(AreaModule::Building(building)) => clear(building, None, cx)?,
            DrawnChange::Add(AreaModule::Group(copy)) => {
                for node in copied(copy, cx) {
                    each_clear(&node, cx)?;
                }
            }
            DrawnChange::AddNodes(nodes) => {
                for node in nodes {
                    each_clear(node, cx)?;
                }
            }
            DrawnChange::Set(pointer, AreaModule::Building(building)) => {
                clear(building, Some(pointer), cx)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn copied(copy: &GroupCopy, cx: &DrawCx) -> Vec<SceneNode> {
    cx.group(copy.based_on)
        .and_then(|group| standing_alone(cx.reader.scope(), &group, copy).ok())
        .map(|group| group.children)
        .unwrap_or_default()
}

fn each_clear(node: &SceneNode, cx: &DrawCx) -> Result<(), Refused> {
    for placed in nodes::modules(std::slice::from_ref(node)) {
        if let AreaModule::Building(building) = &placed.module {
            clear(building, None, cx)?;
        }
    }
    Ok(())
}

/// Whether the ground `building` newly takes is free, where it stands at `pointer` already.
fn clear(building: &Building, pointer: Option<&str>, cx: &DrawCx) -> Result<(), Refused> {
    let mut taken = ground_of(building);
    if let Some(AreaModule::Building(stood)) = pointer.and_then(|pointer| cx.module(pointer)) {
        taken = taken.difference(&ground_of(stood));
    }
    let taken = taken.buffer(-BESIDE);
    if let Some(lying) = liquid_under(&taken, cx) {
        let name = (cx.names).called(lying.liquid.path(cx.content));
        return Err(Refused::because(format!(
            "Can't stand in {name}, {:.1} m deep here",
            lying.depth.0
        )));
    }
    let holds = |(at, module): &(&str, &AreaModule)| {
        Some(*at) != pointer
            && held_by(module, cx)
                .is_some_and(|held| held.intersection(&taken).unsigned_area() > OVER)
    };
    let held = taken.bounding_rect().and_then(|taken| {
        let taken = Rect::from_points([
            Pos::new(taken.min().x, taken.min().y),
            Pos::new(taken.max().x, taken.max().y),
        ]);
        let reach = widest_way(cx).0 / 2.0;
        let near = |kind, reach: f64| cx.near(kind, taken.inflate(reach, reach));
        (near(AreaModuleKind::Building, 0.0).find(&holds))
            .or_else(|| near(AreaModuleKind::Floor, 0.0).find(&holds))
            .or_else(|| near(AreaModuleKind::Way, reach).find(&holds))
    });
    match held {
        Some((_, module)) => {
            let name = shapes::label(module, cx.reader, cx.names);
            Err(Refused::because(format!("Can't stand on {name}")))
        }
        None => Ok(()),
    }
}

fn ground_of(building: &Building) -> MultiPolygon {
    together(&enclose::outlines(building, Storey::GROUND))
}

fn together(outlines: &[Vec<Pos<Meters>>]) -> MultiPolygon {
    outlines
        .iter()
        .fold(MultiPolygon::new(Vec::new()), |held, outline| {
            held.union(&enclose::polygon_of(outline))
        })
}

/// The ground `module` holds, where a building can't share it.
fn held_by(module: &AreaModule, cx: &DrawCx) -> Option<MultiPolygon> {
    match module {
        AreaModule::Building(building) => Some(ground_of(building)),
        AreaModule::Floor(floor) if floor.storey.is_ground() => {
            Some(together(std::slice::from_ref(&floor.outline)))
        }
        AreaModule::Way(way) if way.storeys.iter().all(|storey| storey.is_ground()) => {
            let half = width_of(way, cx)?.0 / 2.0;
            Some(enclose::band(&way.points, half))
        }
        _ => None,
    }
}

/// How wide the widest kind of way of the game is.
fn widest_way(cx: &DrawCx) -> Meters {
    let widths = cx.content.table::<WayDef>().rows().map(|way| way.width);
    widths.fold(
        Meters(0.0),
        |widest, width| if width.0 > widest.0 { width } else { widest },
    )
}

fn width_of(way: &Way, cx: &DrawCx) -> Option<Meters> {
    way.width.or_else(|| Some(cx.def(way.way)?.width))
}

fn liquid_under(ground: &MultiPolygon, cx: &DrawCx) -> Option<LiquidLying> {
    ground.iter().find_map(|piece| {
        let outline = enclose::corners_of(piece.exterior());
        let bounds = Rect::from_points(outline.iter().copied());
        let steps = |length: f64| (length / ASKED_EVERY).ceil().max(1.0) as u32;
        let (across, down) = (steps(bounds.size.width), steps(bounds.size.height));
        let within = (0..=down).flat_map(|row| {
            (0..=across).map(move |column| {
                bounds.origin
                    + Offset::new(
                        bounds.size.width * f64::from(column) / f64::from(across),
                        bounds.size.height * f64::from(row) / f64::from(down),
                    )
            })
        });
        (outline.iter().copied())
            .chain(within.filter(|at| inside_outline(&outline, *at)))
            .find_map(|at| cx.area.at_hand().lying_at(at))
    })
}
