//! How wires are drawn and taken hold of, and the canvas they lie on.

use egui::{
    Color32, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
    WidgetType,
};

use super::gesture::{Held, Live};
use super::path::{Arrival, WirePath};
use super::view::DiagramView;
use super::wiring::{Lead, Wiring};
use super::{
    ARROW, DiagramAct, DiagramAdd, DiagramJoin, DiagramKey, DiagramPicked, DiagramTaker, HEAD,
    Laid, NodeDiagram, REMOVE, WAY_BACK, WAY_OF_VALUE, WAY_ON, WIRE_REACH, keyboard,
};
use crate::{controls, ink, menu, paint};

const BEND: f32 = 6.0;
const BEND_REACH: f32 = 16.0;
const WIDE: f32 = 1.5;
const VALUE_WIDE: f32 = 1.0;
/// The least a walked wire takes on screen, however small the diagram is drawn.
const LEAST_WALKED: f32 = 1.5;

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    /// The canvas under the nodes: pressed on a wire it takes hold of that, and elsewhere of the
    /// view.
    pub(super) fn ground(
        &self,
        canvas: &mut Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let nothing_picked =
            self.picked_nodes(wiring).is_empty() && self.picked_wire(wiring).is_none();
        let reached_by_tab = nothing_picked || keyboard::has_keys(canvas, self.id);
        let sense = Sense::CLICK | Sense::DRAG;
        let sense = if reached_by_tab {
            sense | Sense::FOCUSABLE
        } else {
            sense
        };
        let ground = canvas.interact(canvas.clip_rect(), self.id, sense);
        ground.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, "Diagram"));
        keyboard::keep_keys(&ground, false);
        let reach = WIRE_REACH / view.zoom().0;
        let wire_at = |at: Pos2| {
            let paths = wiring
                .leads
                .iter()
                .map(|lead| (lead, self.path(laid, &Live::default(), lead)));
            let near = paths.map(|(lead, path)| (lead, path.nearest(at), path.corners));
            let near = near.filter(|(_, (off, _), _)| *off <= reach);
            near.min_by(|(_, (a, _), _), (_, (b, _), _)| a.total_cmp(b))
                .map(|(lead, (_, stretch), corners)| (*lead, stretch, corners))
        };
        view.pointed_wire = (ground.hover_pos().filter(|_| view.held.is_none()))
            .and_then(wire_at)
            .map(|(lead, ..)| self.wires[lead.wire].join.clone());
        if view.pointed_wire.is_some() {
            canvas.set_cursor_icon(CursorIcon::PointingHand);
        }

        if ground.drag_started()
            && let Some(at) = canvas.input(|input| input.pointer.press_origin())
        {
            let at = view.on_canvas(at);
            let by_primary = ground.drag_started_by(egui::PointerButton::Primary);
            view.held = Some(match wire_at(at).filter(|_| by_primary) {
                Some((lead, stretch, mut bends)) => {
                    let wire = self.wires[lead.wire].join.clone();
                    let picked = DiagramPicked::Wire(wire.clone());
                    if *self.picked != picked {
                        acts.push(DiagramAct::Pick(picked));
                    }
                    let index = if bends.is_empty() { 0 } else { stretch };
                    bends.insert(index, at);
                    Held::Bend { wire, bends, index }
                }
                None => Held::View { grabbed: at },
            });
        } else if ground.double_clicked()
            && let Some(screen) = canvas.input(|input| input.pointer.interact_pos())
        {
            acts.push(DiagramAct::Add(DiagramAdd {
                at: view.on_canvas(screen).round(),
                screen,
                from: None,
                before: None,
            }));
        } else if (ground.clicked() || ground.secondary_clicked())
            && let Some(at) = ground.interact_pointer_pos()
        {
            let wire = wire_at(at).map(|(lead, ..)| self.wires[lead.wire].join.clone());
            view.menu_on_wire = wire.is_some();
            view.keys_go_to = Some(wire.as_ref().map_or(self.id, |wire| self.wire_id(wire)));
            let picked = wire.map_or_else(DiagramPicked::default, DiagramPicked::Wire);
            if *self.picked != picked {
                acts.push(DiagramAct::Pick(picked));
            }
        }
        if view.menu_on_wire {
            ground.context_menu(|ui| {
                if let DiagramPicked::Wire(wire) = self.picked
                    && menu::entry(ui, REMOVE).clicked()
                {
                    acts.push(DiagramAct::Unjoin(wire.clone()));
                }
            });
        }
        let keep = canvas.input(|input| !input.pointer.any_down());
        if ground.has_focus() && nothing_picked && keep {
            let edge = canvas.clip_rect().shrink(1.0);
            controls::focus_ring(canvas.painter(), edge, controls::RADIUS);
        }
    }

    pub(super) fn wires_drawn(
        &self,
        canvas: &Ui,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        (live, zoom): (&Live, f32),
        under: egui::layers::ShapeIdx,
    ) -> (Vec<WirePath>, Vec<Stroke>) {
        let paths: Vec<WirePath> = (wiring.leads.iter())
            .map(|lead| self.path(laid, live, lead))
            .collect();
        let seen = canvas.clip_rect().expand(ARROW);
        let stroke = |lead: &Lead| self.stroke_of(wiring, live, zoom, lead);
        let strokes: Vec<Stroke> = wiring.leads.iter().map(stroke).collect();
        let mut shapes = Vec::new();
        // The way the diagram goes on is never hidden by what it hands on.
        let mut in_order: Vec<usize> = (0..paths.len()).collect();
        in_order.sort_by_key(|index| wiring.leads[*index].entry.is_none());
        for index in in_order {
            let (path, stroke) = (&paths[index], strokes[index]);
            if !Rect::from_points(&path.points).intersects(seen) {
                continue;
            }
            shapes.push(Shape::line(path.points.clone(), stroke));
            if wiring.leads[index].entry.is_none() {
                shapes.extend(arrow(&path.points, stroke.color));
            }
        }
        canvas.painter().set(under, Shape::Vec(shapes));
        (paths, strokes)
    }

    fn stroke_of(&self, wiring: &Wiring<N>, live: &Live, zoom: f32, lead: &Lead) -> Stroke {
        let at_rest = if lead.entry.is_some() {
            VALUE_WIDE
        } else {
            WIDE
        };
        let walked = self.playing.is_some_and(|playing| {
            let mut walked = playing.walked.iter();
            walked.any(|walked| *walked == self.wires[lead.wire].join)
        });
        let mut wide = at_rest;
        if walked {
            wide = (2.0 * at_rest).max(LEAST_WALKED / zoom);
        }
        if self.picked_wire(wiring) == Some(lead) {
            wide += 1.25;
        } else if live.onto == Some(lead.wire) || live.pointed == Some(lead.wire) {
            wide += 1.0;
        }
        Stroke::new(wide, color_of(lead))
    }

    pub(super) fn bend_handles(
        &self,
        canvas: &mut Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        paths: &[WirePath],
        acts: &mut Vec<DiagramAct<N, D>>,
    ) -> Vec<Pos2> {
        let Some(lead) = self.picked_wire(wiring) else {
            return Vec::new();
        };
        let join = &self.wires[lead.wire].join;
        let Some((_, path)) =
            (wiring.leads.iter().zip(paths)).find(|(other, _)| other.wire == lead.wire)
        else {
            return Vec::new();
        };
        let middle = Rect::from_center_size(path.middle(), Vec2::splat(BEND_REACH));
        let wire = canvas.interact(
            middle,
            self.wire_id(join),
            Sense::focusable_noninteractive(),
        );
        let [source, target] = [lead.from, lead.to].map(|node| self.nodes[node].kind);
        let said = format!("Wire from {source} to {target}");
        wire.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, &said));
        keyboard::keep_keys(&wire, true);
        for (index, corner) in path.corners.iter().enumerate() {
            let room = Rect::from_center_size(*corner, Vec2::splat(BEND_REACH));
            let bend = canvas.interact(room, self.bend_id(join, index), Sense::click_and_drag());
            let said = format!("Bend {}", index + 1);
            bend.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, &said));
            keyboard::keep_keys(&bend, true);
            if bend.drag_started() {
                view.held = Some(Held::Bend {
                    wire: join.clone(),
                    bends: path.corners.clone(),
                    index,
                });
            }
            if bend.clicked() {
                keyboard::give_keys(canvas, self.bend_id(join, index));
            }
            bend.context_menu(|ui| {
                if menu::entry(ui, REMOVE).clicked() {
                    acts.push(self.unbent(join, &path.corners, index));
                }
            });
            let square = Rect::from_center_size(*corner, Vec2::splat(BEND));
            let lit = bend.hovered() || bend.has_focus();
            let square = if lit { square.expand(1.5) } else { square };
            let edge = Stroke::new(1.5, color_of(lead));
            let painter = canvas.painter();
            painter.rect(square, 1.0, ink::LIGHT, edge, StrokeKind::Middle);
            if bend.has_focus() {
                controls::focus_ring(painter, square.expand(4.0), 3.0);
            }
        }
        path.corners.clone()
    }

    pub(super) fn wire_in_hand(
        &self,
        ui: &Ui,
        canvas: &Ui,
        view: &DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
    ) {
        let (from, end) = match (&view.held, self.adding) {
            (Some(Held::Wire { from }), _) => {
                let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) else {
                    return;
                };
                (from, view.on_canvas(pointer))
            }
            (
                None,
                Some(DiagramAdd {
                    from: Some(from),
                    at,
                    ..
                }),
            ) => (from, *at + Vec2::new(0.0, HEAD)),
            _ => return,
        };
        let Some(source) = wiring.place(&from.node) else {
            return;
        };
        let dot = laid.dot_at(source, &from.dot);
        let rect = laid.nodes[source].rect;
        let onto = (view.held.is_some())
            .then(|| self.may_lead(laid, from, end))
            .flatten();
        let target = match onto {
            Some(node) => laid.arrival(node, None),
            None => loose(end),
        };
        let points = if onto.is_some() || end.x > dot.x {
            WirePath::new(dot, rect, target, &[]).points
        } else {
            vec![dot, end]
        };
        let painter = canvas.painter();
        if let Some(node) = onto {
            let room = laid.nodes[node].rect.expand(3.0);
            controls::focus_ring(painter, room, self.nodes[node].look.rounding());
        }
        paint::dashed_line(painter, &points, Stroke::new(1.75, ink::INK2), 6.0, 4.0);
        painter.extend(arrow(&points, ink::INK2));
    }

    /// The value that is dragged, and everything that takes it.
    pub(super) fn value_in_hand(
        &self,
        ui: &Ui,
        canvas: &Ui,
        view: &DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
    ) {
        let Some(from) = view.handing() else {
            return;
        };
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let (Some(pointer), Some(source)) = (pointer, wiring.place(&from.node)) else {
            return;
        };
        let end = view.on_canvas(pointer);
        let painter = canvas.painter();
        for (node, taker, room) in self.takers(laid, from) {
            if self.node_at(laid, room.center()) == Some(node) {
                let near = room.contains(end);
                let wash = ink::gold_wash(if near { 0.55 } else { 0.25 });
                painter.rect_filled(room, 3.0, wash);
                let edge = Stroke::new(if near { 2.0 } else { 1.0 }, ink::GOLD);
                painter.rect_stroke(room, 3.0, edge, StrokeKind::Inside);
                if let DiagramTaker::Entry(..) = taker {
                    painter.circle_filled(room.left_center(), 5.0, WAY_OF_VALUE);
                }
            }
        }
        let target = match self.taker_at(laid, from, end) {
            Some((node, DiagramTaker::Entry(_, entry), _)) => laid.arrival(node, Some(entry)),
            Some((_, DiagramTaker::Place(..), room)) => Arrival {
                node: room,
                entry: Some(room.center().y),
            },
            None => loose(end),
        };
        let dot = laid.dot_at(source, &from.dot);
        let points = if target.left().x > dot.x {
            WirePath::new(dot, laid.nodes[source].rect, target, &[]).points
        } else {
            vec![dot, target.left()]
        };
        paint::dashed_line(painter, &points, Stroke::new(1.5, WAY_OF_VALUE), 6.0, 4.0);
    }

    pub(super) fn unbent(
        &self,
        wire: &DiagramJoin<N, D>,
        corners: &[Pos2],
        without: usize,
    ) -> DiagramAct<N, D> {
        let mut bends = corners.to_vec();
        bends.remove(without);
        DiagramAct::Bend {
            wire: wire.clone(),
            bends,
        }
    }
}

fn color_of(lead: &Lead) -> Color32 {
    match (lead.entry, lead.back) {
        (Some(_), _) => WAY_OF_VALUE,
        (None, true) => WAY_BACK,
        (None, false) => WAY_ON,
    }
}

/// Where a wire arrives that ends at `end`, in empty room.
fn loose(end: Pos2) -> Arrival {
    Arrival {
        node: Rect::from_pos(end),
        entry: Some(end.y),
    }
}

fn arrow(points: &[Pos2], color: Color32) -> Option<Shape> {
    let [.., before, tip] = points else {
        return None;
    };
    let along = (*tip - *before).normalized();
    let back = *tip - along * ARROW;
    let aside = along.rot90() * ARROW * 0.42;
    let corners = vec![*tip, back + aside, back - aside];
    Some(Shape::convex_polygon(corners, color, Stroke::NONE))
}
