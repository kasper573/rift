//! What is dragged on a diagram, from the press that takes hold of it until it is let go.

use std::collections::HashMap;

use egui::{CursorIcon, Pos2, Rect, Ui, Vec2};

use super::path::straightened;
use super::view::DiagramView;
use super::wiring::{Lead, Wiring};
use super::{
    DiagramAct, DiagramAdd, DiagramDotOf, DiagramDotPlace, DiagramDotShows, DiagramEnd,
    DiagramJoin, DiagramKey, DiagramLayout, DiagramNodeLook, DiagramTaker, DiagramWire, HEAD, Laid,
    NodeDiagram, STEP, WIRE_REACH,
};
use crate::keys;

const EDGE: f32 = 12.0;
const EDGE_SPEED: f32 = 600.0;
/// How near the line to the bend beside it a dragged bend falls in with it, on screen.
const FALLS_IN: f32 = 7.0;
/// How far from its dot a wire is dragged before its own node takes it.
const OWN_NODE: f32 = 28.0;

pub(super) enum Held<N, D> {
    View {
        /// The point of the canvas that was pressed, which stays under the pointer.
        grabbed: Pos2,
    },
    Overview,
    Nodes {
        nodes: Vec<N>,
        grabbed: Pos2,
    },
    Wire {
        from: DiagramDotOf<N, D>,
    },
    Value {
        from: DiagramDotOf<N, D>,
    },
    Bend {
        wire: DiagramJoin<N, D>,
        bends: Vec<Pos2>,
        index: usize,
    },
}

/// What a drag shows otherwise than the caller gave it.
#[derive(Default)]
pub(super) struct Live {
    /// How far each node is from where it stands, by its place, none where nothing is.
    pub moved: Vec<Vec2>,
    /// The bends of each wire that is bent otherwise.
    pub bends: HashMap<usize, Vec<Pos2>>,
    /// The wire that the dragged node would go on, and the one the pointer is on.
    pub onto: Option<usize>,
    pub pointed: Option<usize>,
}

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    pub(super) fn follow(
        &self,
        ui: &Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) -> Live {
        view.over = None;
        let mut live = Live {
            pointed: (view.pointed_wire.as_ref()).and_then(|join| self.wire_of(join)),
            ..Live::default()
        };
        let Some(held) = view.held.take() else {
            return live;
        };
        let (pointer, down, cancelled) = ui.input(|input| {
            (
                input.pointer.latest_pos(),
                input.pointer.any_down(),
                keys::pressed(input, keys::CANCEL),
            )
        });
        let Some(pointer) = pointer.filter(|_| !cancelled) else {
            return live;
        };
        if !matches!(held, Held::View { .. } | Held::Overview) && down {
            self.pan_at_the_edge(ui, view, pointer);
        }
        let at = view.on_canvas(pointer);
        match &held {
            Held::View { grabbed } => {
                view.pan(*grabbed - at);
                ui.set_cursor_icon(CursorIcon::Grabbing);
            }
            Held::Overview => {
                if let Some(overview) = view.overview {
                    view.center_on(overview.inverse() * view.on_page(pointer));
                }
            }
            Held::Nodes { nodes, grabbed } => {
                let nodes: Vec<usize> = nodes.iter().filter_map(|key| wiring.place(key)).collect();
                let by = self.stepped(&nodes, at - *grabbed);
                let onto = match nodes[..] {
                    [node] => self.wire_to_go_on(wiring, laid, node, at, view.zoom().0),
                    _ => None,
                };
                live.onto = onto.map(|lead| lead.wire);
                live.moved = vec![Vec2::ZERO; self.nodes.len()];
                for node in &nodes {
                    live.moved[*node] = by;
                }
                let layout = self.moved(wiring, &nodes, by);
                for (join, bends) in &layout.bends {
                    live.bends
                        .extend(self.wire_of(join).map(|wire| (wire, bends.clone())));
                }
                if !down && let (Some(lead), [node]) = (onto, &nodes[..]) {
                    acts.push(self.inserted(wiring, *node, by, lead));
                } else if !down && by != Vec2::ZERO {
                    acts.push(DiagramAct::Move(layout));
                }
                ui.set_cursor_icon(CursorIcon::Grabbing);
            }
            Held::Wire { from } => {
                if !down && view.frame.contains(view.on_page(pointer)) {
                    acts.extend(self.led(wiring, laid, from, (at, pointer)));
                }
            }
            Held::Value { from } => {
                if view.frame.contains(view.on_page(pointer)) {
                    let over = self.node_at(laid, at);
                    view.over = over.map(|node| self.nodes[node].key.clone());
                    if !down {
                        acts.extend(self.handed(laid, from, at));
                    }
                }
                ui.set_cursor_icon(CursorIcon::Grabbing);
            }
            Held::Bend {
                wire: join,
                bends,
                index,
            } => {
                if let Some(wire) = self.wire_of(join)
                    && let Some(lead) = wiring.leads.iter().find(|lead| lead.wire == wire)
                {
                    let mut bends = bends.clone();
                    let dot = laid.dot_at(lead.from, &join.from.dot);
                    let target = self.arrival(laid, lead);
                    let before = index.checked_sub(1).map_or(dot, |before| bends[before]);
                    let after = bends.get(index + 1).copied();
                    let level = Pos2::new(f32::INFINITY, target.left().y);
                    let reach = FALLS_IN / view.zoom().0;
                    bends[*index] = fallen_in(at, &[before, after.unwrap_or(level)], reach);
                    if !down {
                        bends = straightened(dot, target, &bends);
                        if bends != self.wires[wire].bends {
                            acts.push(DiagramAct::Bend {
                                wire: join.clone(),
                                bends: bends.clone(),
                            });
                        }
                    }
                    live.bends.insert(wire, bends);
                }
                ui.set_cursor_icon(CursorIcon::Grabbing);
            }
        }
        if down {
            view.held = Some(held);
        }
        live
    }

    /// Zooms with the wheel while the command key is held, at the pointer. The wheel alone is left
    /// to the page.
    pub(super) fn wheel(&self, ui: &Ui, view: &mut DiagramView<N, D>, frame: egui::Rect) {
        let by = ui.input(|input| input.zoom_delta());
        let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) else {
            return;
        };
        let at = view.on_page(pointer);
        let over = frame.intersect(ui.clip_rect()).contains(at) && view.open_at(ui, pointer);
        if by != 1.0 && over {
            view.zoom_to(view.zoom().0 * by, at - frame.min);
            view.place(ui);
        }
    }

    pub(super) fn moved(
        &self,
        wiring: &Wiring<N>,
        nodes: &[usize],
        by: Vec2,
    ) -> DiagramLayout<N, D> {
        let between = |lead: &&Lead| nodes.contains(&lead.from) && nodes.contains(&lead.to);
        let bent = wiring.leads.iter().filter(between).map(|lead| lead.wire);
        DiagramLayout {
            nodes: (nodes.iter())
                .map(|node| (self.nodes[*node].key.clone(), self.nodes[*node].at + by))
                .collect(),
            bends: bent
                .filter(|wire| !self.wires[*wire].bends.is_empty())
                .map(|wire| {
                    let DiagramWire { join, bends } = &self.wires[wire];
                    (join.clone(), bends.iter().map(|bend| *bend + by).collect())
                })
                .collect(),
        }
    }

    pub(super) fn may_lead(
        &self,
        laid: &Laid<D>,
        from: &DiagramDotOf<N, D>,
        at: Pos2,
    ) -> Option<usize> {
        let node = self.node_at(laid, at)?;
        let own = self.nodes[node].key == from.node
            && laid.dot_at(node, &from.dot).distance(at) < OWN_NODE;
        (self.nodes[node].look != DiagramNodeLook::Start && !own).then_some(node)
    }

    pub(super) fn node_at(&self, laid: &Laid<D>, at: Pos2) -> Option<usize> {
        let mut order = self.drawing_order(laid).into_iter().rev();
        order.find(|node| laid.nodes[*node].rect.contains(at))
    }

    pub(super) fn way_on(&self, node: usize) -> Option<usize> {
        let dots = &self.nodes[node].dots;
        dots.iter().position(|dot| {
            dot.shows == DiagramDotShows::Always && dot.place != DiagramDotPlace::Value
        })
    }

    fn wire_of(&self, join: &DiagramJoin<N, D>) -> Option<usize> {
        self.wires.iter().position(|wire| wire.join == *join)
    }

    /// Everything that takes the value of `from`, with its node and where it stands.
    pub(super) fn takers<'l>(
        &'l self,
        laid: &'l Laid<D>,
        from: &DiagramDotOf<N, D>,
    ) -> Vec<(usize, DiagramTaker<'l, N, D>, Rect)> {
        let mut takers = Vec::new();
        for (index, (node, laid)) in self.nodes.iter().zip(&laid.nodes).enumerate() {
            let on_canvas = laid.rect.min.to_vec2();
            for (place, entry) in node.entries.iter().enumerate() {
                let join = DiagramJoin {
                    from: from.clone(),
                    to: node.entry_of(place),
                };
                let taker = DiagramTaker::Entry(&node.key, &entry.key);
                let drawn = laid.parts.entries.iter().find(|own| own.key == entry.key);
                if let Some(drawn) = drawn
                    && self.wire_of(&join).is_none()
                    && (self.takes)(from, &taker)
                {
                    takers.push((index, taker, drawn.row.translate(on_canvas)));
                }
            }
            for (place, room) in &laid.parts.places {
                let taker = DiagramTaker::Place(&node.key, place);
                if (self.takes)(from, &taker) {
                    takers.push((index, taker, room.translate(on_canvas)));
                }
            }
        }
        takers
    }

    pub(super) fn taker_at<'l>(
        &'l self,
        laid: &'l Laid<D>,
        from: &DiagramDotOf<N, D>,
        at: Pos2,
    ) -> Option<(usize, DiagramTaker<'l, N, D>, Rect)> {
        let node = self.node_at(laid, at)?;
        let mut takers = self.takers(laid, from).into_iter();
        takers.rfind(|(own, _, room)| *own == node && room.contains(at))
    }

    fn handed(
        &self,
        laid: &Laid<D>,
        from: &DiagramDotOf<N, D>,
        at: Pos2,
    ) -> Option<DiagramAct<N, D>> {
        let (_, taker, _) = self.taker_at(laid, from, at)?;
        let from = from.clone();
        Some(match taker {
            DiagramTaker::Entry(node, entry) => DiagramAct::Join(DiagramJoin {
                from,
                to: DiagramEnd::Entry(node.clone(), entry.clone()),
            }),
            DiagramTaker::Place(node, place) => DiagramAct::Hand {
                from,
                node: node.clone(),
                place: place.clone(),
            },
        })
    }

    fn stepped(&self, nodes: &[usize], by: Vec2) -> Vec2 {
        nodes.first().map_or(by, |node| {
            let at = self.nodes[*node].at;
            ((at + by) / STEP).round() * STEP - at
        })
    }

    /// The wire at `at` that `node` can go on: one of two other nodes, while `node` has nothing to
    /// lose by it. That is one whose way on is free, or that one wire leads into and one out of,
    /// which then lead past it.
    fn wire_to_go_on(
        &self,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        node: usize,
        at: Pos2,
        zoom: f32,
    ) -> Option<Lead> {
        let way_on = self.way_on(node)?;
        let free = wiring.of_dot(node, way_on).next().is_none();
        if self.nodes[node].look == DiagramNodeLook::Start || !(free || wiring.passes_through(node))
        {
            return None;
        }
        let others = wiring.ways();
        let others = others.filter(|lead| lead.from != node && lead.to != node);
        let near = others.map(|lead| (lead, self.path(laid, &Live::default(), lead).nearest(at).0));
        near.filter(|(_, off)| *off <= WIRE_REACH / zoom)
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(lead, _)| *lead)
    }

    fn inserted(&self, wiring: &Wiring<N>, node: usize, by: Vec2, onto: Lead) -> DiagramAct<N, D> {
        let own = &self.nodes[node];
        let mut joins = if wiring.passes_through(node) {
            wiring.joins_without(self.nodes, &[node])
        } else {
            Vec::new()
        };
        joins.push(DiagramJoin {
            from: self.nodes[onto.from].dot_of(onto.dot),
            to: DiagramEnd::Node(own.key.clone()),
        });
        joins.extend(self.way_on(node).map(|dot| DiagramJoin {
            from: own.dot_of(dot),
            to: DiagramEnd::Node(self.nodes[onto.to].key.clone()),
        }));
        DiagramAct::Insert {
            node: own.key.clone(),
            at: own.at + by,
            joins,
        }
    }

    fn led(
        &self,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        from: &DiagramDotOf<N, D>,
        (at, screen): (Pos2, Pos2),
    ) -> Option<DiagramAct<N, D>> {
        if let Some(node) = self.may_lead(laid, from, at) {
            let join = DiagramJoin {
                from: from.clone(),
                to: DiagramEnd::Node(self.nodes[node].key.clone()),
            };
            let leads_there = self.wire_of(&join).is_some();
            return (!leads_there).then_some(DiagramAct::Join(join));
        }
        let from_there = wiring.place(&from.node).is_some();
        (from_there && self.node_at(laid, at).is_none()).then(|| {
            DiagramAct::Add(DiagramAdd {
                // The wire then arrives where it was let go.
                at: (at - Vec2::new(0.0, HEAD)).round(),
                screen,
                from: Some(from.clone()),
                before: None,
            })
        })
    }

    fn pan_at_the_edge(&self, ui: &Ui, view: &mut DiagramView<N, D>, pointer: Pos2) {
        let inner = view.frame.shrink(EDGE);
        let at = view.on_page(pointer);
        let past = at - at.clamp(inner.min, inner.max);
        if past != Vec2::ZERO {
            let seconds = ui.input(|input| input.stable_dt).min(0.05);
            let way = (past / EDGE).clamp(Vec2::splat(-1.0), Vec2::splat(1.0));
            view.pan(way * EDGE_SPEED * seconds / view.zoom().0);
            view.place(ui);
            ui.ctx().request_repaint();
        }
    }
}

fn fallen_in(at: Pos2, beside: &[Pos2], reach: f32) -> Pos2 {
    let near = |own: f32, of: fn(&Pos2) -> f32| {
        let lines = beside.iter().map(of);
        let near = lines.filter(|line| (line - own).abs() <= reach);
        near.min_by(|a, b| (a - own).abs().total_cmp(&(b - own).abs()))
            .unwrap_or(own.round())
    };
    Pos2::new(near(at.x, |point| point.x), near(at.y, |point| point.y))
}
