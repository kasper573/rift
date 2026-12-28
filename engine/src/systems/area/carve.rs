//! Where the props that carve stand in the walls that take them: each wall a gate stands in is cut
//! to the gate's outline round it, in its model and on the ground one walks over.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::math::{DVec2, DVec3, Vec3Swizzles};
use geo::{BooleanOps, Coord, LineString, MultiPolygon, Polygon};

use crate::core::carve::Opening;
use crate::core::content::Content;
use crate::core::content::gltf::MeshBounds;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::{Degrees, MeterPos, Meters};
use crate::systems::area::prop::{PropId, PropPlacement};

/// The walls of an area cut by the gates set into them: each placed wall a gate stands in, by its
/// place among the area's prop sources, and the cuts, one for each set of openings a wall's
/// model is cut by, which walls cut alike share.
#[derive(Clone, Debug, Default)]
pub struct Carvings {
    /// Which of the cuts each is drawn as.
    by_source: BTreeMap<u32, usize>,
    pub cuts: Vec<CutModel>,
}

/// A placed wall cut by the gates standing in it, and by what fits it where it is laid: the
/// openings its model is cut by, in its own space, and the ground each gate opens through it, as
/// placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Carved {
    openings: Vec<Opening>,
    traces: Vec<Vec<Pos<Meters>>>,
}

/// A wall's model cut by openings, in the model's own space.
#[derive(Clone, Debug, PartialEq)]
pub struct CutModel {
    pub prop: PropId,
    pub openings: Arc<[Opening]>,
}

impl Carvings {
    /// The walls of `carved`, each with its place among the area's prop sources.
    pub(super) fn of<'a>(carved: impl Iterator<Item = (u32, PropId, &'a Carved)>) -> Carvings {
        let mut carvings = Carvings::default();
        for (source, prop, carved) in carved {
            let alike = |cut: &CutModel| cut.prop == prop && *cut.openings == *carved.openings;
            let cut = carvings.cuts.iter().position(alike);
            let cut = cut.unwrap_or_else(|| {
                carvings.cuts.push(CutModel {
                    prop,
                    openings: carved.openings.clone().into(),
                });
                carvings.cuts.len() - 1
            });
            carvings.by_source.insert(source, cut);
        }
        carvings
    }

    /// Which of the cuts the prop source `source` is drawn as, when a gate stands in it.
    pub fn cut_of(&self, source: u32) -> Option<usize> {
        self.by_source.get(&source).copied()
    }
}

impl Carved {
    /// How the gates that reach into `wall` cut it: `near` gives those over a stretch of ground, and
    /// `foot` how high a prop's foot stands. None for a prop no gate cuts.
    pub fn of<'a>(
        content: &Content,
        wall: &PropPlacement,
        near: impl FnOnce(Rect<Meters>) -> Vec<(&'a PropPlacement, &'a Gate)>,
        foot: impl Fn(&PropPlacement) -> Meters,
    ) -> Option<Carved> {
        let def = wall.prop.get(content);
        if !def.carvable {
            return None;
        }
        let bounds = def.info(content)?.bounds;
        let across = Frame::flat(wall);
        // A prop's height moves none of it across, and standing one is far dearer than looking
        // from above, so only the walls and gates that meet seen from above are stood.
        let reach = across.reach_of(&bounds);
        let within = Rect::new(wall.at, Size::zero()).inflate(reach, reach);
        let mut near = near(within);
        near.retain(|(gate, cuts)| cuts.meets_across(&Frame::flat(gate), &across, &bounds));
        if near.is_empty() {
            return None;
        }
        let frame = Frame::of(wall, foot(wall));
        let standing = near
            .into_iter()
            .filter_map(|(gate, cuts)| cuts.within(&Frame::of(gate, foot(gate)), &frame, &bounds));
        let (openings, traces): (Vec<_>, Vec<_>) = standing.unzip();
        (!openings.is_empty()).then_some(Carved { openings, traces })
    }

    /// What its model is cut by, in its own space.
    pub fn openings(&self) -> &[Opening] {
        &self.openings
    }

    /// The wall cut by `opening` too.
    pub fn cut_by(mut self, opening: Opening) -> Carved {
        self.openings.push(opening);
        self
    }

    /// The `outlines` of the ground the wall takes, less the ground the gates standing in it open
    /// through it.
    pub fn opened(&self, outlines: Vec<Vec<Pos<Meters>>>) -> Vec<Vec<Pos<Meters>>> {
        let taken = MultiPolygon::new(outlines.iter().map(|outline| polygon(outline)).collect());
        let opened = MultiPolygon::new(self.traces.iter().map(|trace| polygon(trace)).collect());
        taken
            .difference(&opened)
            .into_iter()
            .map(|left| {
                let mut corners: Vec<Pos<Meters>> = left
                    .exterior()
                    .coords()
                    .map(|corner| Pos::new(corner.x, corner.y))
                    .collect();
                corners.pop();
                corners
            })
            .filter(|corners| corners.len() >= 3)
            .collect()
    }
}

/// A gate's outline seen along the way one passes through it, across and up its model, and how
/// deep and wide its model runs.
#[derive(Debug, PartialEq)]
pub(super) struct Gate {
    outline: Vec<DVec2>,
    through: DVec3,
    across: DVec3,
    deep: f64,
    /// How far from its foot it reaches at most, seen from above.
    wide: f64,
}

impl Gate {
    pub fn of(content: &Content, prop: PropId) -> Option<Gate> {
        let carving = &prop.get(content).opening.as_ref()?.cut;
        let (through, across) = (carving.through.way(), carving.through.across());
        let reaches =
            |at: &DVec2| (across * at.x).xz().length() + (through * carving.deep).xz().length();
        (carving.outline.len() >= 3).then(|| Gate {
            wide: carving.outline.iter().map(reaches).fold(0.0, f64::max),
            outline: carving.outline.clone(),
            through,
            across,
            deep: carving.deep,
        })
    }

    /// How far from where `placed` stands the gate it is reaches at most.
    pub fn reaches(&self, placed: &PropPlacement) -> Meters {
        Meters(self.wide * Frame::flat(placed).scale)
    }

    /// Whether the gate at `gate` reaches into the wall at `wall`, whose model fills `bounds`, seen
    /// from above: as it would standing at any height.
    fn meets_across(&self, gate: &Frame, wall: &Frame, bounds: &MeshBounds) -> bool {
        let (min, max) = (bounds.min.as_dvec3(), bounds.max.as_dvec3());
        let wall_wide = wall.reach_of(bounds);
        // Nearly every gate of an area is far from any one wall, which is told far sooner than
        // whether two near each other meet.
        if gate.at.distance(wall.at).0 > self.wide * gate.scale + wall_wide {
            return false;
        }
        let (low, high) = self.reach(gate, wall);
        low.x <= max.x && low.z <= max.z && high.x >= min.x && high.z >= min.z
    }

    /// The box the gate at `gate` reaches through, in the space of the wall at `wall`.
    fn reach(&self, gate: &Frame, wall: &Frame) -> (DVec3, DVec3) {
        self.outline
            .iter()
            .flat_map(|at| [-self.deep, self.deep].map(|along| (*at, along)))
            .map(|(at, along)| {
                wall.local(gate.world(self.across * at.x + DVec3::Y * at.y + self.through * along))
            })
            .fold(
                (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
                |(low, high), at| (low.min(at), high.max(at)),
            )
    }

    /// The opening the gate standing at `gate` cuts in the wall standing at `wall`, whose model
    /// fills `bounds`, in the wall's own space, and the ground it opens, as placed: none when the
    /// gate doesn't stand in the wall.
    fn within(
        &self,
        gate: &Frame,
        wall: &Frame,
        bounds: &MeshBounds,
    ) -> Option<(Opening, Vec<Pos<Meters>>)> {
        let corner = |at: DVec2, along: f64| {
            wall.local(gate.world(self.across * at.x + DVec3::Y * at.y + self.through * along))
        };
        let (min, max) = (bounds.min.as_dvec3(), bounds.max.as_dvec3());
        let (low, high) = self.reach(gate, wall);
        if low.cmpgt(max).any() || high.cmplt(min).any() {
            return None;
        }
        let floor = self.outline.iter().map(|at| at.y).fold(f64::MAX, f64::min);
        let sink = (max - min).length() * wall.scale / gate.scale;
        let sunk = |at: DVec2| {
            if at.y <= floor + SILL {
                DVec2::new(at.x, at.y - sink)
            } else {
                at
            }
        };
        let through = wall.local_way(gate.world_way(self.through));
        let deep = (max - min).length() + self.deep;
        let opening = Opening {
            corners: self
                .outline
                .iter()
                .map(|at| corner(sunk(*at), 0.0))
                .collect(),
            through,
            deep,
        };
        let (left, right) = self
            .outline
            .iter()
            .fold((f64::MAX, f64::MIN), |(left, right), at| {
                (left.min(at.x), right.max(at.x))
            });
        let ground = |across: f64, along: f64| {
            let at = gate.world(self.across * across + self.through * along);
            Pos::new(at.x, at.z)
        };
        let trace = vec![
            ground(left, -deep),
            ground(right, -deep),
            ground(right, deep),
            ground(left, deep),
        ];
        Some((opening, trace))
    }
}

/// How near a gate's foot a corner of its outline counts as on its sill: the opening is cut on
/// down from there through all the wall below, so no wall is left across the way where the
/// ground falls away from the gate's foot.
const SILL: f64 = 0.02;

/// Where a placed prop stands: its model's own space carried to the world's, the world's x and z
/// being the ground's east and south and its y the height.
struct Frame {
    at: Pos<Meters>,
    yaw: Degrees,
    scale: f64,
    foot: f64,
}

impl Frame {
    /// How `placed` stands seen from above, at no height in particular.
    fn flat(placed: &PropPlacement) -> Frame {
        Frame::of(placed, Meters(0.0))
    }

    /// How far from where it stands a model filling `bounds` reaches at most, seen from above.
    fn reach_of(&self, bounds: &MeshBounds) -> f64 {
        let (min, max) = (bounds.min.as_dvec3(), bounds.max.as_dvec3());
        min.abs().max(max.abs()).xz().length() * self.scale
    }

    fn of(placed: &PropPlacement, foot: Meters) -> Frame {
        Frame {
            at: placed.at,
            yaw: placed.yaw,
            scale: f64::from(placed.scale).max(f64::EPSILON),
            foot: foot.0,
        }
    }

    fn world(&self, local: DVec3) -> DVec3 {
        let ground = self.at + self.world_way_flat(local);
        DVec3::new(ground.x, self.foot + local.y * self.scale, ground.y)
    }

    fn world_way(&self, local: DVec3) -> DVec3 {
        let flat = self.yaw.rotate(Offset::new(local.x, local.z));
        DVec3::new(flat.x, local.y, flat.y)
    }

    fn world_way_flat(&self, local: DVec3) -> Offset<Meters> {
        self.yaw
            .rotate(Offset::new(local.x * self.scale, local.z * self.scale))
    }

    fn local(&self, world: DVec3) -> DVec3 {
        let flat = Degrees(-self.yaw.0).rotate(Pos::new(world.x, world.z) - self.at);
        DVec3::new(
            flat.x / self.scale,
            (world.y - self.foot) / self.scale,
            flat.y / self.scale,
        )
    }

    fn local_way(&self, world: DVec3) -> DVec3 {
        let flat = Degrees(-self.yaw.0).rotate(Offset::new(world.x, world.z));
        DVec3::new(flat.x, world.y, flat.y).normalize()
    }
}

fn polygon(corners: &[Pos<Meters>]) -> Polygon<f64> {
    Polygon::new(
        LineString::from(
            corners
                .iter()
                .map(|corner| Coord {
                    x: corner.x,
                    y: corner.y,
                })
                .collect::<Vec<_>>(),
        ),
        Vec::new(),
    )
}
