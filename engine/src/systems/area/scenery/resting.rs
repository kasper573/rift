//! How far what stands on an area's ground reads the ground, and what lies over it: so that ground
//! changing changes all that rests on it, however wide, and what grows round that.

use bevy::math::Vec2;

use super::expand::SceneryChunk;
use crate::core::aged::AgedHold;
use crate::core::content::Content;
use crate::core::ground::{Heightfield, LiquidSurface};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;
use crate::systems::area::prop::PropId;
use crate::systems::area::{Area, LaidModule};

/// How far the widest of an area's props reaches from where it stands.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resting {
    /// Of those that rest on all that lies under their model: none where the area stands none.
    snapping: Option<Meters>,
    /// Of those scattered and grown, which lie over the ground wherever they come to stand.
    strewn: Meters,
}

impl Resting {
    pub(super) fn of(content: &Content, area: &Area) -> Resting {
        let reach = |prop: PropId, scale: f32| {
            let bounds = prop.get(content).info(content)?.bounds;
            let corner = bounds.min.abs().max(bounds.max.abs());
            Some(f64::from(Vec2::new(corner.x, corner.z).length() * scale))
        };
        let mut resting = Resting {
            snapping: None,
            strewn: Meters(0.0),
        };
        let mut stands = |prop: PropId, scale: f32, strewn: bool| {
            let Some(reach) = reach(prop, scale) else {
                return;
            };
            if area.snap_surfaces.snaps(prop) {
                let widest = resting.snapping.map_or(reach, |widest| widest.0.max(reach));
                resting.snapping = Some(Meters(widest));
            }
            if strewn {
                // What lies over a stretch is looked for no farther off than a chunk.
                let within = reach.min(SceneryChunk::SIDE.0);
                resting.strewn = Meters(resting.strewn.0.max(within));
            }
        };
        for source in area.prop_sources.iter() {
            match source {
                LaidModule::Prop(placed) => stands(placed.prop, placed.scale, false),
                LaidModule::Strewn(strewn) => {
                    for prop in &strewn.scatter.props {
                        stands(*prop, strewn.scatter.size.max, true);
                    }
                }
                _ => {}
            }
        }
        for grown in area.stands.grown() {
            for kind in &grown.stand.props {
                stands(kind.prop, grown.stand.size.max, true);
            }
        }
        resting
    }

    /// How far off what comes to stand or rest by itself, wherever that is, may lie over the
    /// ground.
    pub(super) fn reach(&self) -> Meters {
        let snapping = self.snapping.map_or(0.0, |reach| reach.0);
        Meters(self.strewn.0.max(snapping.min(SceneryChunk::SIDE.0)))
    }

    /// Where props of `area` stand otherwise once the ground in `changed` lies otherwise.
    pub(super) fn on_ground(&self, area: &Area, changed: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        let mut otherwise = changed.to_vec();
        if self.snapping.is_some() {
            otherwise.extend(self.on_props(&lifted(area, changed)));
        }
        otherwise.extend(self.on_props(changed));
        otherwise
    }

    /// Where props stand otherwise once what stands in `changed` for them to rest on does.
    pub(super) fn on_props(&self, changed: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        let widened = |reach: Meters| widened(changed, reach).collect();
        self.snapping.map_or_else(Vec::new, widened)
    }

    /// The ground that what stands by itself at `at` reads to stand on it.
    pub(super) fn under(&self, at: Pos<Meters>) -> Rect<Meters> {
        let reach = self.snapping.map_or(0.0, |reach| reach.0);
        Rect::new(at, Size::zero()).inflate(reach, reach)
    }

    /// Holds at hand the ground of `heights` under the liquid of `liquid` that what stands at
    /// `places` reads to stand on it.
    pub(super) fn hold_under(
        &self,
        places: impl Iterator<Item = Pos<Meters>>,
        (heights, liquid): (&Heightfield, &LiquidSurface),
    ) -> AgedHold {
        let under = places.map(|at| self.under(at));
        under.fold(AgedHold::default(), |held, rect| {
            held.and(heights.hold(rect)).and(liquid.hold(rect))
        })
    }

    /// Where something else lies over the ground of `area` once the ground in `changed`, or what
    /// stands there, lies otherwise.
    pub(super) fn lying_over(&self, area: &Area, changed: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        // What snaps moves as far off as it reaches, and lies as far over the ground past that.
        let snapping = 2.0 * self.snapping.map_or(0.0, |reach| reach.0);
        let reach = Meters(snapping.max(self.strewn.0));
        (widened(changed, reach))
            .chain(widened(&lifted(area, changed), reach))
            .collect()
    }
}

/// The ground under every prop of `area` whose foot stands on the ground in `changed`.
fn lifted(area: &Area, changed: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
    (changed.iter())
        .flat_map(|stretch| area.snap_surfaces.standing_on(*stretch))
        .collect()
}

fn widened(stretches: &[Rect<Meters>], by: Meters) -> impl Iterator<Item = Rect<Meters>> {
    (stretches.iter()).map(move |stretch| stretch.inflate(by.0, by.0))
}
