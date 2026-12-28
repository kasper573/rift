//! Ways over an area's storeys. A body goes on foot over the field of the storey it is on, and
//! from one storey to another, or across what parts the ground, only by a climb: a leg of its
//! way like any other, which it goes along from where one stands at an end of it.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use super::sky::SkyOver;
use super::stood_things::spot;
use super::storey::{AreaClimb, AreaClimbKind};
use super::walk::WalkLayer;
use super::{Area, AreaWalk};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, Storey};

/// Who goes a way on foot, as far as the way cares: whether the safe zones keep it out, whether
/// it takes the climbs that are climbed rather than walked, and the sky it goes under, which
/// opens and shuts the doors that keep hours.
#[derive(Clone, Copy)]
pub struct Goer<'a> {
    pub wild: bool,
    pub climbs: bool,
    pub sky: SkyOver<'a>,
}

impl Goer<'_> {
    /// Whether the goer sets out along `climb`.
    pub fn takes(self, climb: &AreaClimb) -> bool {
        match climb.kind {
            AreaClimbKind::Made(_) => climb.walked() || self.climbs,
            AreaClimbKind::Door(_) => !climb.shut(self.sky),
        }
    }
}

/// A way found over an area's storeys: its corners, the last where it ends, each a point to go
/// straight to from the one before, and whether any stretch of it is along a climb.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundWay {
    pub corners: Vec<Pos<Meters>>,
    pub climbs: bool,
}

/// A body's step along a climb.
#[derive(Clone, Copy, Debug)]
pub struct ClimbStep<'a> {
    pub climb: &'a AreaClimb,
    /// The share of its pace over the ground the body makes where it stands.
    pub pace: f64,
    /// How far on it makes that pace: to where the climb's rise begins or ends.
    pub ahead: Meters,
}

impl ClimbStep<'_> {
    /// The storey the body is on once the step has taken it to `at`.
    pub fn storey_at(&self, at: Pos<Meters>) -> Storey {
        self.climb.line.storey_at(at)
    }

    /// The way the body faces on the step, heading for `to` from `at`: where it heads on a
    /// climb that is walked, and up one that is climbed, whichever way it goes.
    pub fn heading(&self, at: Pos<Meters>, to: Pos<Meters>) -> Offset<Meters> {
        let line = &self.climb.line;
        if self.climb.walked() || !line.rising_at(at) {
            to - at
        } else {
            line.top.at - line.foot.at
        }
    }
}

impl Area {
    /// Where bodies of `storey` go on foot: over the ground on its own storey, over the floors
    /// of a storey above it. The safe zones keep the wild out.
    pub fn walk_on(&self, storey: Storey, wild: bool) -> AreaWalk<'_> {
        if storey.is_ground() {
            self.walk_for(wild, false)
        } else {
            AreaWalk::of(self, WalkLayer::Upper { storey, wild })
        }
    }

    /// The climbs over any of `within`: those of a kind first, then the ways through the doors that
    /// stand open only under a condition of the sky.
    fn climbs_near(&self, within: Rect<Meters>) -> Vec<&AreaClimb> {
        let near = self.parts.near::<AreaClimb>(within).into_iter();
        let mut near: Vec<&AreaClimb> = near.map(|(_, climb)| climb).collect();
        near.sort_by_key(|climb| matches!(climb.kind, AreaClimbKind::Door(_)));
        near
    }

    /// The climb a body standing at `at` is going up or down: one whose line it stands on,
    /// between its ends, on the storey a body there is on.
    pub fn climb_at(&self, at: StoreyPos) -> Option<&AreaClimb> {
        let near = self.climbs_near(spot(at.pos));
        near.into_iter().find(|climb| {
            let line = &climb.line;
            climb.bounds.contains(at.pos)
                && line.storey_at(at.pos) == at.storey
                && line.share_at(at.pos).is_some()
                && line.foot.at.distance_to(at.pos) > AT_AN_END
                && line.top.at.distance_to(at.pos) > AT_AN_END
        })
    }

    /// The climb that is climbed rather than walked whose rise a body standing at `at` is on:
    /// what it goes up or down, and does nothing else on, until it steps off.
    pub fn climbed_at(&self, at: StoreyPos) -> Option<&AreaClimb> {
        self.climb_at(at)
            .filter(|climb| !climb.walked() && climb.line.rising_at(at.pos))
    }

    /// The climb whose rise a body standing at `at` is on, between the floors it leads from
    /// and to.
    pub fn rise_under(&self, at: StoreyPos) -> Option<&AreaClimb> {
        self.climbs_near(spot(at.pos)).into_iter().find(|climb| {
            climb.bounds.contains(at.pos)
                && climb.line.foot.storey == at.storey
                && climb.line.rise_at(at.pos).is_some()
        })
    }

    /// What going straight from `at` to `to` is, when that is a step along a climb: both on
    /// the line of one, `at` on the storey a body there is on.
    pub fn climb_step(&self, at: StoreyPos, to: Pos<Meters>) -> Option<ClimbStep<'_>> {
        self.climbs_near(spot(at.pos))
            .into_iter()
            .find_map(|climb| {
                let line = &climb.line;
                let along = climb.bounds.contains(at.pos)
                    && climb.bounds.contains(to)
                    && line.storey_at(at.pos) == at.storey
                    && line.share_at(at.pos).is_some()
                    && line.share_at(to).is_some();
                along.then(|| ClimbStep {
                    climb,
                    pace: climb.pace_at(at.pos),
                    ahead: climb.level_ahead(at.pos, to),
                })
            })
    }

    /// A walk from `from` to `to`: over the field of each storey it leads over and along the
    /// climbs between them that `goer` takes. None when no walk the game lets one be leads
    /// there.
    pub fn way(&self, goer: Goer, from: StoreyPos, to: StoreyPos) -> Option<FoundWay> {
        let direct = || self.walk_on(from.storey, goer.wild).route(from.pos, to.pos);
        if !self.parts.any::<AreaClimb>() {
            return (from.storey == to.storey)
                .then(direct)?
                .map(FoundWay::afield);
        }
        if from.storey == to.storey
            && self.afield(goer, from)
            && self.afield(goer, to)
            && let Some(direct) = direct()
        {
            return Some(self.shortened(goer, from, to, direct));
        }
        ClimbSearch::of(self, goer, from, to).run()
    }

    /// Whether a body standing at `at` stands where the field of its storey carries it, rather
    /// than part way along a climb.
    fn afield(&self, goer: Goer, at: StoreyPos) -> bool {
        self.climb_at(at).is_none() || self.walk_on(at.storey, goer.wild).walkable(at.pos)
    }

    /// `direct`, the walk from `from` to `to` over the field of the one storey both are on, or
    /// a shorter one by a climb that leads from that storey back onto it, where one does.
    fn shortened(
        &self,
        goer: Goer,
        from: StoreyPos,
        to: StoreyPos,
        direct: Vec<Pos<Meters>>,
    ) -> FoundWay {
        let walk = self.walk_on(from.storey, goer.wild);
        let mut best = (length_of(from.pos, &direct), FoundWay::afield(direct));
        // A climb that begins farther off than the walk is long shortens nothing.
        let within = spot(from.pos).inflate(best.0, best.0);
        let across = self.climbs_near(within).into_iter().filter(|climb| {
            goer.takes(climb)
                && climb.line.foot.storey == from.storey
                && climb.line.top.storey == from.storey
        });
        for climb in across {
            let line = &climb.line;
            for (near, far) in [(line.foot, line.top), (line.top, line.foot)] {
                let least =
                    from.pos.distance_to(near.at) + climb.cost() + far.at.distance_to(to.pos);
                if least >= best.0 {
                    continue;
                }
                let (Some(mut first), Some(last)) =
                    (walk.route(from.pos, near.at), walk.route(far.at, to.pos))
                else {
                    continue;
                };
                let whole = length_of(from.pos, &first) + climb.cost() + length_of(far.at, &last);
                if whole < best.0 {
                    first.push(far.at);
                    first.extend(last);
                    best = (
                        whole,
                        FoundWay {
                            corners: first,
                            climbs: true,
                        },
                    );
                }
            }
        }
        best.1
    }
}

impl FoundWay {
    fn afield(corners: Vec<Pos<Meters>>) -> FoundWay {
        FoundWay {
            corners,
            climbs: false,
        }
    }
}

/// How near the end of a climb a body stands to stand at it.
const AT_AN_END: f64 = 0.003;

/// How long the walk from `from` along `corners` is.
fn length_of(from: Pos<Meters>, corners: &[Pos<Meters>]) -> f64 {
    let mut at = from;
    let mut length = 0.0;
    for &corner in corners {
        length += at.distance_to(corner);
        at = corner;
    }
    length
}

/// A search for a way from one place to another by the climbs of an area, led from the goal
/// back to where the way sets out. It is found over the places the way may lead through, a walk
/// between two of them counted as long as the straight line and known to lead there by what a
/// walk from one reaches, and only the walks of the way found are then routed: a goal no way
/// leads to costs no route at all.
struct ClimbSearch<'a> {
    area: &'a Area,
    goer: Goer<'a>,
    /// The climbs near enough where the way sets out to lead it anywhere, and those its ends lie on.
    climbs: Vec<&'a AreaClimb>,
    nodes: Vec<Node>,
    settled: Vec<Option<Settled>>,
    /// The places a walk leads between, a number each for those of one stretch of a storey's
    /// field: none for a place not looked at yet.
    stretch: Vec<Option<usize>>,
    stretches: usize,
    open: BinaryHeap<Open>,
    opened: u64,
}

/// A place the way may lead through: where it ends, where it sets out, or an end of a climb.
#[derive(Clone, Copy)]
struct Node {
    at: StoreyPos,
    /// The climb it is an end of, by its place among the search's, and whether it is its top.
    end_of: Option<(usize, bool)>,
    /// The climb it lies part way along, for the two ends of the way.
    along: Option<usize>,
}

const GOAL: usize = 0;
const START: usize = 1;

/// The way from a place on to the goal: what it costs at the least, and the place it goes on
/// to, along a climb or over the field.
#[derive(Clone, Copy)]
struct Settled {
    cost: f64,
    on: Option<(usize, bool)>,
}

/// A way found to the goal from a place, the least costly first.
struct Open {
    /// No more than a way from where the search set out through the place costs.
    least: f64,
    /// The order it was opened in, which settles what costs the same.
    order: u64,
    node: usize,
    way: Settled,
}

impl PartialEq for Open {
    fn eq(&self, other: &Open) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Open) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Open {
    fn cmp(&self, other: &Open) -> Ordering {
        other
            .least
            .total_cmp(&self.least)
            .then(other.order.cmp(&self.order))
    }
}

impl<'a> ClimbSearch<'a> {
    fn of(area: &'a Area, goer: Goer<'a>, from: StoreyPos, to: StoreyPos) -> ClimbSearch<'a> {
        let reach = area.walk_cap.0;
        let mut climbs = area.climbs_near(spot(from.pos).inflate(reach, reach));
        let mut part_way = |at: StoreyPos| {
            let climb = area
                .climb_at(at)
                .filter(|_| !area.walk_on(at.storey, goer.wild).walkable(at.pos))?;
            let known = climbs.iter().position(|known| std::ptr::eq(*known, climb));
            Some(known.unwrap_or_else(|| {
                climbs.push(climb);
                climbs.len() - 1
            }))
        };
        let (leaves, arrives) = (part_way(from), part_way(to));
        let mut nodes = vec![
            Node {
                at: to,
                end_of: None,
                along: arrives,
            },
            Node {
                at: from,
                end_of: None,
                along: leaves,
            },
        ];
        for (index, climb) in climbs.iter().enumerate() {
            // A body part way along a climb leaves it by its ends, whoever it is.
            let taken = goer.takes(climb) || leaves == Some(index);
            let near = |end: Pos<Meters>| end.distance(from.pos) <= area.walk_cap;
            if !taken || !near(climb.line.foot.at) || !near(climb.line.top.at) {
                continue;
            }
            for (end, top) in [(climb.line.foot, false), (climb.line.top, true)] {
                nodes.push(Node {
                    at: StoreyPos::new(end.at, end.storey),
                    end_of: Some((index, top)),
                    along: None,
                });
            }
        }
        ClimbSearch {
            area,
            goer,
            climbs,
            settled: vec![None; nodes.len()],
            stretch: vec![None; nodes.len()],
            stretches: 0,
            nodes,
            open: BinaryHeap::new(),
            opened: 0,
        }
    }

    fn run(mut self) -> Option<FoundWay> {
        self.open(
            GOAL,
            Settled {
                cost: 0.0,
                on: None,
            },
        );
        while let Some(Open { node, way, .. }) = self.open.pop() {
            if self.settled[node].is_some() {
                continue;
            }
            self.settled[node] = Some(way);
            if node == START {
                return self.found();
            }
            self.lead_on(node, way.cost);
        }
        None
    }

    /// Opens every way that leads to `node`, settled at `cost` from the goal: along the climb
    /// it is an end of or lies on, and over its storey's field from every place the field
    /// leads from.
    fn lead_on(&mut self, node: usize, cost: f64) {
        let here = self.nodes[node];
        let mut along = Vec::new();
        for (other, there) in self.nodes.iter().enumerate() {
            if self.settled[other].is_some() {
                continue;
            }
            let climb = match (here.end_of, here.along, there.end_of, there.along) {
                (Some((climb, top)), _, Some((other, other_top)), _)
                    if climb == other && top != other_top =>
                {
                    climb
                }
                (Some((climb, _)), _, _, Some(lies)) | (_, Some(lies), Some((climb, _)), _)
                    if climb == lies =>
                {
                    climb
                }
                (_, Some(climb), _, Some(lies)) if climb == lies => climb,
                _ => continue,
            };
            along.push((
                other,
                self.climbs[climb].cost_between(here.at.pos, there.at.pos),
            ));
        }
        for (other, climbed) in along {
            self.open(
                other,
                Settled {
                    cost: cost + climbed,
                    on: Some((node, true)),
                },
            );
        }
        if here.along.is_some() {
            return;
        }
        for other in self.beside(node) {
            let walked = here.at.pos.distance_to(self.nodes[other].at.pos);
            self.open(
                other,
                Settled {
                    cost: cost + walked,
                    on: Some((node, false)),
                },
            );
        }
    }

    /// The places not settled yet that a walk over the field of `node`'s storey leads to it
    /// from.
    fn beside(&mut self, node: usize) -> Vec<usize> {
        let here = self.nodes[node].at;
        let walk = self.area.walk_on(here.storey, self.goer.wild);
        let afield = |other: &Node| other.at.storey == here.storey && other.along.is_none();
        if self.stretch[node].is_none() {
            if !walk.walkable(here.pos) {
                return Vec::new();
            }
            let others: Vec<usize> = (0..self.nodes.len())
                .filter(|&other| self.stretch[other].is_none() && afield(&self.nodes[other]))
                .collect();
            let around = Rect::from_points(others.iter().map(|&other| self.nodes[other].at.pos));
            let reached = walk.reach_around(here.pos, around);
            for other in others {
                let there = self.nodes[other].at.pos;
                // Where the way sets out a body may stand a step off the field, which a walk
                // from there begins with.
                let led = if other == START {
                    walk.connects(there, here.pos)
                } else {
                    reached.holds(&walk, there)
                };
                if led {
                    self.stretch[other] = Some(self.stretches);
                }
            }
            self.stretch[node] = Some(self.stretches);
            self.stretches += 1;
        }
        (0..self.nodes.len())
            .filter(|&other| {
                other != node
                    && self.settled[other].is_none()
                    && self.stretch[other] == self.stretch[node]
            })
            .collect()
    }

    fn open(&mut self, node: usize, way: Settled) {
        self.opened += 1;
        let ahead = self.nodes[node]
            .at
            .pos
            .distance_to(self.nodes[START].at.pos);
        self.open.push(Open {
            least: way.cost + ahead,
            order: self.opened,
            node,
            way,
        });
    }

    /// The way found, from where it sets out to the goal, each walk of it routed over its
    /// storey's field: none when a walk of it is longer than the game lets one be.
    fn found(&self) -> Option<FoundWay> {
        let mut corners = Vec::new();
        let mut node = START;
        while let Some(Settled {
            on: Some((next, climbed)),
            ..
        }) = self.settled[node]
        {
            let (here, there) = (self.nodes[node].at, self.nodes[next].at);
            if climbed {
                corners.push(there.pos);
            } else {
                let walk = self.area.walk_on(there.storey, self.goer.wild);
                corners.extend(walk.route(here.pos, there.pos)?);
            }
            node = next;
        }
        Some(FoundWay {
            corners,
            climbs: true,
        })
    }
}
