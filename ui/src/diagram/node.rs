//! How a node is drawn round what the caller puts in it, and taken hold of.

use egui::epaint::Shadow;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Layout, PointerButton, Pos2, Rangef,
    Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};

use super::gesture::{Held, Live};
use super::path::Arrival;
use super::view::{Asked, DiagramView, DotDrawn, EntryDrawn, NodeDrawn, NodeParts, SeeBy};
use super::wiring::Wiring;
use super::{
    DiagramAct, DiagramDot, DiagramDotOf, DiagramDotPlace, DiagramDotShows, DiagramEnd,
    DiagramEntry, DiagramKey, DiagramNode, DiagramNodeLook, DiagramPart, DiagramPicked,
    DiagramRows, DiagramZoom, HEAD, NodeDiagram, REMOVE, WAY_OF_VALUE, keyboard,
};
use crate::face::TextRole;
use crate::glyph::Mark;
use crate::{controls, form, ink, menu};

const PAD: f32 = 10.0;
const ABOVE_HEAD: f32 = HEAD - controls::CONTROL_HEIGHT / 2.0;
const GRIP: Vec2 = Vec2::new(14.0, 14.0);
const GRIP_ROOM: f32 = 19.0;
const DOT: f32 = 5.5;
const VALUE_DOT: f32 = 3.5;
const DOT_REACH: f32 = 22.0;
const DOT_ROW: f32 = 21.0;
const UNDER_ROWS: f32 = 6.0;
const DOT_NAME: f32 = 12.0;
const RUNNING: f32 = 3.0;
/// The least the outline of the running node takes on screen, however small the diagram is drawn.
const LEAST_RUNNING: f32 = 2.0;
/// How tall a node is taken for until it has been drawn once.
const UNDRAWN: f32 = 60.0;

/// Where every node stands this frame, by its place in the caller's list.
pub(super) struct Laid<D> {
    pub nodes: Vec<NodeLaid<D>>,
    /// The node that a value is held over, which lies over the rest for as long.
    pub held_over: Option<usize>,
}

pub(super) struct NodeLaid<D> {
    pub rect: Rect,
    pub parts: NodeParts<D>,
}

impl<D: DiagramKey> Laid<D> {
    pub fn dot_at(&self, node: usize, key: &D) -> Pos2 {
        let NodeLaid { rect, parts } = &self.nodes[node];
        let down = (parts.dots.iter())
            .find(|dot| dot.key == *key)
            .map_or(HEAD, |dot| dot.down);
        Pos2::new(rect.right(), rect.top() + down)
    }

    pub fn arrival(&self, node: usize, entry: Option<&D>) -> Arrival {
        let NodeLaid { rect, parts } = &self.nodes[node];
        let level = |entry: &D| {
            let own = parts.entries.iter().find(|own| own.key == *entry);
            rect.top() + own.map_or(HEAD, |own| own.row.center().y)
        };
        Arrival {
            node: *rect,
            entry: entry.map(level),
        }
    }

    pub fn entries_shown<N: DiagramKey>(
        &self,
        nodes: &[DiagramNode<'_, N, D>],
        on_screen: impl Fn(Pos2) -> Pos2,
    ) -> Vec<(DiagramEnd<N, D>, Pos2)> {
        let mut shown = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            for (place, entry) in node.entries.iter().enumerate() {
                let at = self.arrival(index, Some(&entry.key)).left();
                shown.push((node.entry_of(place), on_screen(at)));
            }
        }
        shown
    }

    pub fn dots_shown<N: DiagramKey>(
        &self,
        nodes: &[DiagramNode<'_, N, D>],
        on_screen: impl Fn(Pos2) -> Pos2,
    ) -> Vec<(DiagramDotOf<N, D>, Pos2)> {
        let each = nodes.iter().zip(&self.nodes);
        each.flat_map(|(node, laid)| laid.parts.dots.iter().map(move |dot| (node, laid, dot)))
            .map(|(node, laid, dot)| {
                let of = DiagramDotOf {
                    node: node.key.clone(),
                    dot: dot.key.clone(),
                };
                let at = Pos2::new(laid.rect.right(), laid.rect.top() + dot.down);
                (of, on_screen(at))
            })
            .collect()
    }
}

impl DiagramNodeLook {
    pub(super) fn rounding(self) -> CornerRadius {
        match self {
            DiagramNodeLook::Start => CornerRadius::same(14),
            DiagramNodeLook::Step | DiagramNodeLook::Choice => {
                CornerRadius::same(controls::RADIUS as u8)
            }
        }
    }

    fn fill(self) -> Color32 {
        match self {
            DiagramNodeLook::Start => ink::HONEY,
            DiagramNodeLook::Step => ink::LIGHT,
            DiagramNodeLook::Choice => ink::on(ink::LIGHT, ink::HONEY, 0.55),
        }
    }
}

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    pub(super) fn laid(&self, view: &DiagramView<N, D>, live: &Live) -> Laid<D> {
        let laid = |(index, node): (usize, &DiagramNode<N, D>)| {
            let moved = live.moved.get(index).copied().unwrap_or(Vec2::ZERO);
            let drawn = view.drawn.get(&node.key);
            let size = drawn.map_or(Vec2::new(node.width, UNDRAWN), |drawn| drawn.size);
            NodeLaid {
                rect: Rect::from_min_size(node.at + moved, size),
                parts: drawn.map_or_else(NodeParts::default, |drawn| drawn.parts.clone()),
            }
        };
        let over = view.handed_over();
        Laid {
            nodes: self.nodes.iter().enumerate().map(laid).collect(),
            held_over: over.and_then(|over| self.nodes.iter().position(|node| node.key == *over)),
        }
    }

    pub(super) fn drawing_order(&self, laid: &Laid<D>) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        order.sort_by_key(|node| {
            let is_picked = self.is_picked(&self.nodes[*node].key);
            (laid.held_over == Some(*node), is_picked)
        });
        order
    }

    pub(super) fn nodes(
        &self,
        canvas: &mut Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        (live, mut laid): (&Live, Laid<D>),
        add: &mut impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
        acts: &mut Vec<DiagramAct<N, D>>,
    ) -> Laid<D> {
        view.drawn.retain(|key, _| wiring.place(key).is_some());
        view.renaming = (view.renaming.take()).filter(|(key, name)| {
            let node = wiring.place(key).map(|node| &self.nodes[node]);
            node.is_some_and(|node| node.entries.iter().any(|entry| entry.key == *name))
        });
        let found = self.found(&view.find.typed);
        let in_view = found.get(view.find.at).copied();
        let tab_stop = self.picked_nodes(wiring).first().copied();
        let seen = canvas.clip_rect().expand(DOT_REACH);
        for index in self.drawing_order(&laid) {
            let node = &self.nodes[index];
            let rect = laid.nodes[index].rect;
            let held_open = self.is_picked(&node.key)
                || node.entries.iter().any(|entry| entry.renaming)
                || view.entering.as_ref() == Some(&node.key)
                || view.inside.as_ref() == Some(&node.key);
            let known = view.drawn.contains_key(&node.key);
            if known && !held_open && !rect.intersects(seen) {
                continue;
            }
            if let Some(near) = found.contains(&index).then_some(in_view == Some(index)) {
                let halo = ink::gold_wash(if near { 0.75 } else { 0.35 });
                let rounding = CornerRadius::same(10);
                canvas
                    .painter()
                    .rect_filled(rect.expand(6.0), rounding, halo);
            }
            let stop = tab_stop == Some(index);
            let drawn = self.node(canvas, view, (index, rect, stop), wiring, add, acts);
            laid.nodes[index] = NodeLaid {
                rect: Rect::from_min_size(rect.min, drawn.size),
                parts: drawn.parts.clone(),
            };
            let was = view.drawn.remove(&node.key);
            match &was {
                // Everything was laid out by a guess at its size, which nobody should see.
                None => canvas.ctx().request_discard("a node of a diagram is new"),
                Some(was) if was.size != drawn.size => canvas.ctx().request_repaint(),
                Some(_) => {}
            }
            let at_rest = if self.is_picked(&node.key) {
                was.and_then(|was| was.at_rest)
            } else {
                Some(Box::new(drawn.clone()))
            };
            view.drawn
                .insert(node.key.clone(), NodeDrawn { at_rest, ..drawn });
        }
        if live.moved.is_empty() {
            self.pressed(canvas, view, &laid, acts);
        }
        self.see_grown(canvas, view);
        laid
    }

    fn node(
        &self,
        canvas: &mut Ui,
        view: &mut DiagramView<N, D>,
        (index, rect, tab_stop): (usize, Rect, bool),
        wiring: &Wiring<N>,
        add: &mut impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
        acts: &mut Vec<DiagramAct<N, D>>,
    ) -> NodeDrawn<D> {
        let node = &self.nodes[index];
        let id = self.node_id(&node.key);
        let picked = self.is_picked(&node.key);
        let has_keys = keyboard::has_keys(canvas, id);
        let sense = Sense::CLICK | Sense::DRAG;
        let sense = if tab_stop || has_keys {
            sense | Sense::FOCUSABLE
        } else {
            sense
        };
        let response = canvas.interact(rect, id, sense);
        let running = self.is_running(&node.key);
        let now = if running { ", running" } else { "" };
        let said = format!("{} {}{now}", node.kind, node.words);
        response.widget_info(|| WidgetInfo::selected(WidgetType::Other, true, picked, &said));
        keyboard::keep_keys(&response, true);
        self.taken_hold_of(canvas, view, index, &response, acts);

        let under = canvas.painter().add(Shape::Noop);
        let entering = view.entering.as_ref() == Some(&node.key);
        let widgets_before = keyboard::widgets_drawn(canvas);
        let room = Vec2::new(node.width - 2.0 * PAD, f32::INFINITY);
        let mut inside = canvas.new_child(
            UiBuilder::new()
                // Its own whatever is drawn before it, as nodes come into view and are picked.
                .id(id.with("inside"))
                .max_rect(Rect::from_min_size(
                    rect.min + Vec2::new(PAD, ABOVE_HEAD),
                    room,
                ))
                .layout(Layout::top_down(Align::Min)),
        );
        let grip = grip(rect, DiagramZoom(1.0));
        inside.horizontal_wrapped(|ui| {
            ui.add_space(GRIP_ROOM);
            ui.label(form::section_heading(node.kind));
            add(ui, DiagramPart::Head(&node.key));
        });
        let mut parts = NodeParts::default();
        inside.spacing_mut().item_spacing.y = 0.0;
        for (place, entry) in node.entries.iter().enumerate() {
            let at = node.entry_of(place);
            let row = self.entry(&mut inside, view, (node, entry, at), picked, add, acts);
            parts.entries.push(EntryDrawn {
                key: entry.key.clone(),
                row: row.translate(-rect.min.to_vec2()),
            });
        }
        inside.spacing_mut().item_spacing.y = canvas.spacing().item_spacing.y;
        let widgets_in_body = keyboard::widgets_drawn(&inside);
        let mut rows = DiagramRows {
            dots: Vec::new(),
            places: Vec::new(),
        };
        inside.scope(|ui| add(ui, DiagramPart::Body(&node.key, &mut rows)));
        if entering {
            let body = keyboard::first_field(&inside, widgets_in_body);
            let field = body.or_else(|| keyboard::first_field(&inside, widgets_before));
            keyboard::give_keys(canvas, field.unwrap_or(id));
            view.entering = None;
        }

        let shows = |dot: usize| {
            node.dots[dot].shows == DiagramDotShows::Always
                || picked
                || wiring.of_dot(index, dot).next().is_some()
        };
        let in_place = |place: DiagramDotPlace| {
            (0..node.dots.len()).filter(move |dot| node.dots[*dot].place == place)
        };
        let on_rows: Vec<usize> = in_place(DiagramDotPlace::Row)
            .chain(in_place(DiagramDotPlace::Value))
            .filter(|dot| shows(*dot))
            .collect();
        inside.spacing_mut().item_spacing.y = 0.0;
        for dot in &on_rows {
            let (font, _) = name_look(node.dots[*dot].place);
            let wide = crate::paint::text_size(inside.ctx(), node.dots[*dot].name, font).x;
            let (_, row) = inside.allocate_space(Vec2::new(wide + DOT_NAME - PAD, DOT_ROW));
            rows.beside(node.dots[*dot].key.clone(), row);
        }
        let filled = inside.min_rect();
        let foot = if on_rows.is_empty() { PAD } else { UNDER_ROWS };
        let rect = Rect::from_min_max(
            rect.min,
            Pos2::new(
                (rect.left() + node.width).max(filled.right() + PAD),
                filled.bottom() + foot,
            ),
        );
        let edge = if running {
            Stroke::new(RUNNING.max(LEAST_RUNNING / view.zoom().0), ink::RUBRIC)
        } else if picked {
            Stroke::new(2.0, ink::GOLD)
        } else {
            Stroke::new(1.0, ink::INK)
        };
        paint_node(canvas, under, rect, node.look, edge, has_keys);
        let over_grip = response
            .hover_pos()
            .is_some_and(|at| grip.expand(3.0).contains(at));
        let ink = if over_grip { ink::INK } else { ink::INK3 };
        Mark::Grip.paint(canvas.painter(), grip, ink);
        if over_grip {
            canvas.set_cursor_icon(CursorIcon::Grab);
        }

        let values = in_place(DiagramDotPlace::Value);
        let mut in_order: Vec<usize> = (0..node.dots.len()).collect();
        in_order.retain(|dot| node.dots[*dot].place != DiagramDotPlace::Value);
        in_order.extend(values);
        for place in in_order {
            let dot = &node.dots[place];
            let row = match dot.place {
                DiagramDotPlace::Head => Some(Rangef::point(rect.top() + HEAD)),
                DiagramDotPlace::Body | DiagramDotPlace::Row | DiagramDotPlace::Value => {
                    (rows.dots.iter())
                        .find(|(key, _)| *key == dot.key)
                        .map(|(_, row)| *row)
                }
            };
            let Some(row) = row.filter(|_| shows(place)) else {
                continue;
            };
            // Whole, so that a node can stand level with the dot that leads to it.
            let down = (row.center() - rect.top()).round();
            let at = Pos2::new(rect.right(), rect.top() + down);
            if matches!(dot.place, DiagramDotPlace::Row | DiagramDotPlace::Value) {
                let (font, ink) = name_look(dot.place);
                let end = at - Vec2::new(DOT_NAME, 0.0);
                canvas
                    .painter()
                    .text(end, Align2::RIGHT_CENTER, dot.name, font, ink);
            }
            self.dot(canvas, view, (node.dot_of(place), dot), at, picked);
            parts.dots.push(DotDrawn {
                key: dot.key.clone(),
                down,
                row: Rangef::new(row.min - rect.top(), row.max - rect.top()),
            });
        }
        parts.places = (rows.places.into_iter())
            .map(|(place, room)| (place, room.translate(-rect.min.to_vec2())))
            .collect();
        NodeDrawn {
            size: rect.size(),
            parts,
            at_rest: None,
        }
    }

    /// The row of an entry, over the whole width of its node.
    fn entry(
        &self,
        inside: &mut Ui,
        view: &mut DiagramView<N, D>,
        (node, entry, at): (&DiagramNode<N, D>, &DiagramEntry<D>, DiagramEnd<N, D>),
        tab_stop: bool,
        add: &mut impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
        acts: &mut Vec<DiagramAct<N, D>>,
    ) -> Rect {
        let (font, ink) = name_look(DiagramDotPlace::Value);
        let wide = crate::paint::text_size(inside.ctx(), entry.name, font.clone()).x;
        let (_, name) = inside.allocate_space(Vec2::new(wide + DOT_NAME - PAD, DOT_ROW));
        let left = inside.max_rect().left() - PAD;
        let wide = (node.width).max(name.right() + PAD - left);
        let row = Rect::from_min_size(Pos2::new(left, name.top()), Vec2::new(wide, DOT_ROW));
        let id = self.entry_id(&at);
        let own = (node.key.clone(), entry.key.clone());
        let was_renaming = view.renaming.as_ref() == Some(&own);
        if entry.renaming {
            // Up into the room under the head, so that it leaves the body uncovered.
            let field = Rect::from_min_max(
                Pos2::new(left + PAD, row.bottom() - controls::CONTROL_HEIGHT),
                Pos2::new(row.right() - PAD, row.bottom()),
            );
            let mut field = inside.new_child(
                UiBuilder::new()
                    .id(id.with("name"))
                    .max_rect(field)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let before = keyboard::widgets_drawn(&field);
            add(&mut field, DiagramPart::Name(&node.key, &entry.key));
            if !was_renaming {
                view.keys_go_to = keyboard::first_field(&field, before);
                view.renaming = Some(own);
            }
        } else {
            if was_renaming {
                view.renaming = None;
                if inside.memory(|memory| memory.focused().is_none()) {
                    view.keys_go_to = Some(id);
                }
            }
            let named = Rect::from_min_max(row.min, Pos2::new(name.right(), row.bottom()));
            let sense = if tab_stop || keyboard::has_keys(inside, id) {
                Sense::CLICK | Sense::FOCUSABLE
            } else {
                Sense::CLICK
            };
            let response = inside.interact(named, id, sense);
            response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, entry.name));
            keyboard::keep_keys(&response, true);
            if response.clicked() {
                keyboard::give_keys(inside, id);
                acts.push(node.renamed(entry));
            }
            if response.hovered() {
                inside.set_cursor_icon(CursorIcon::Text);
            }
            let start = Pos2::new(left + DOT_NAME, row.center().y);
            let painter = inside.painter();
            painter.text(start, Align2::LEFT_CENTER, entry.name, font, ink);
            if response.has_focus() {
                controls::focus_ring(painter, named.shrink2(Vec2::new(PAD - 4.0, 1.0)), 3.0);
            }
        }
        let dot = Pos2::new(left, row.center().y);
        inside.painter().circle_filled(dot, VALUE_DOT, WAY_OF_VALUE);
        row
    }

    fn dot(
        &self,
        canvas: &Ui,
        view: &mut DiagramView<N, D>,
        (dot, of): (DiagramDotOf<N, D>, &DiagramDot<D>),
        at: Pos2,
        tab_stop: bool,
    ) {
        let id = self.dot_id(&dot);
        let has_keys = keyboard::has_keys(canvas, id);
        let sense = Sense::CLICK | Sense::DRAG;
        let sense = if tab_stop || has_keys {
            sense | Sense::FOCUSABLE
        } else {
            sense
        };
        let hands_value = of.place == DiagramDotPlace::Value;
        let high = if hands_value { DOT_ROW } else { DOT_REACH };
        let room = Rect::from_center_size(at, Vec2::new(DOT_REACH, high));
        let response = canvas.interact(room, id, sense);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, of.name));
        keyboard::keep_keys(&response, true);
        if response.drag_started_by(PointerButton::Primary) {
            let from = dot.clone();
            view.held = Some(if hands_value {
                Held::Value { from }
            } else {
                Held::Wire { from }
            });
        }
        if response.clicked() {
            keyboard::give_keys(canvas, id);
        }
        let leads = matches!(
            &view.held,
            Some(Held::Wire { from } | Held::Value { from }) if *from == dot
        );
        let lit = leads || response.hovered();
        let painter = canvas.painter();
        if hands_value {
            let reach = if lit { VALUE_DOT + 1.5 } else { VALUE_DOT };
            painter.circle_filled(at, reach, WAY_OF_VALUE);
        } else {
            let fill = if lit { ink::GOLD2 } else { ink::LIGHT };
            painter.circle(at, DOT, fill, Stroke::new(1.25, ink::INK));
        }
        if has_keys {
            painter.circle_stroke(at, DOT + 3.5, Stroke::new(2.0, controls::FOCUS));
        }
        if lit {
            canvas.set_cursor_icon(CursorIcon::Crosshair);
        }
    }

    fn taken_hold_of(
        &self,
        canvas: &Ui,
        view: &mut DiagramView<N, D>,
        index: usize,
        response: &Response,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let key = &self.nodes[index].key;
        let picked: Vec<N> = match self.picked {
            DiagramPicked::Nodes(picked) => picked.clone(),
            DiagramPicked::Wire(_) => Vec::new(),
        };
        let with_it = || {
            if picked.contains(key) {
                picked.clone()
            } else {
                vec![key.clone()]
            }
        };
        if response.drag_started()
            && let Some(pressed) = canvas.input(|input| input.pointer.press_origin())
        {
            let grabbed = view.on_canvas(pressed);
            view.held = Some(if response.drag_started_by(PointerButton::Primary) {
                keyboard::give_keys(canvas, response.id);
                Held::Nodes {
                    nodes: with_it(),
                    grabbed,
                }
            } else {
                Held::View { grabbed }
            });
        }
        if response.clicked() {
            let several = canvas.input(|input| input.modifiers.command || input.modifiers.shift);
            let mut now = vec![key.clone()];
            if several {
                now = picked.clone();
                match now.iter().position(|picked| picked == key) {
                    Some(at) => _ = now.remove(at),
                    None => now.push(key.clone()),
                }
            }
            if now != picked {
                acts.push(DiagramAct::Pick(DiagramPicked::Nodes(now)));
            }
            keyboard::give_keys(canvas, response.id);
        }
        if response.secondary_clicked() && !picked.contains(key) {
            let alone = vec![key.clone()];
            acts.push(DiagramAct::Pick(DiagramPicked::Nodes(alone)));
        }
        response.context_menu(|ui| {
            if menu::entry(ui, REMOVE).clicked() {
                view.asked.push(Asked::Remove(with_it()));
            }
        });
    }

    /// Picks the node a press goes down in, whatever of it is pressed, so that a field that is
    /// clicked into belongs to the picked node. A dot is only taken hold of.
    fn pressed(
        &self,
        canvas: &Ui,
        view: &mut DiagramView<N, D>,
        laid: &Laid<D>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let pressed = canvas.input(|input| {
            let plain = !input.modifiers.command && !input.modifiers.shift;
            let pressed = input.pointer.primary_pressed() && plain;
            pressed.then(|| input.pointer.interact_pos()).flatten()
        });
        let Some(screen) = pressed else {
            return;
        };
        let at = view.on_canvas(screen);
        let on_dot = laid.nodes.iter().any(|node| {
            let mut dots = node.parts.dots.iter();
            dots.any(|dot| {
                let dot = Pos2::new(node.rect.right(), node.rect.top() + dot.down);
                Rect::from_center_size(dot, Vec2::splat(DOT_REACH)).contains(at)
            })
        });
        let reached = view.open_at(canvas, screen) && canvas.clip_rect().contains(at);
        if let Some(node) = self.node_at(laid, at).filter(|_| reached && !on_dot) {
            let key = &self.nodes[node].key;
            if !self.is_picked(key) {
                view.grows = Some(key.clone());
                let alone = vec![key.clone()];
                acts.push(DiagramAct::Pick(DiagramPicked::Nodes(alone)));
            }
        }
    }

    /// Brings what a node shows only while it is picked into view. While the button is down that
    /// would take what is pressed from under the pointer, and a node that is dragged stays where it
    /// is let go.
    fn see_grown(&self, canvas: &Ui, view: &mut DiagramView<N, D>) {
        if view.held.is_some() {
            view.grows = None;
        }
        let down = canvas.input(|input| input.pointer.any_down());
        if let Some(node) = (view.grows).take_if(|node| !down && self.is_picked(node)) {
            view.asked.push(Asked::See(node, SeeBy::Least));
        }
    }
}

/// What a node that is drawn in `node` at `zoom` is moved by.
pub fn grip(node: Rect, zoom: DiagramZoom) -> Rect {
    let into = Vec2::new(PAD, HEAD - GRIP.y / 2.0) * zoom.0;
    Rect::from_min_size(node.min + into, GRIP * zoom.0)
}

/// How the name on a row of its own is written.
fn name_look(place: DiagramDotPlace) -> (FontId, Color32) {
    match place {
        DiagramDotPlace::Value => (TextRole::Mono.font_id(), WAY_OF_VALUE),
        _ => (TextRole::Small.font_id(), ink::INK2),
    }
}

fn paint_node(
    canvas: &Ui,
    under: egui::layers::ShapeIdx,
    rect: Rect,
    look: DiagramNodeLook,
    edge: Stroke,
    has_keys: bool,
) {
    const SHADOW: Shadow = Shadow {
        offset: [0, 1],
        blur: 5,
        spread: 0,
        color: Color32::from_black_alpha(60),
    };
    let rounding = look.rounding();
    let mut shapes = vec![
        Shape::from(SHADOW.as_shape(rect, rounding)),
        Shape::from(egui::epaint::RectShape::new(
            rect,
            rounding,
            look.fill(),
            edge,
            StrokeKind::Inside,
        )),
    ];
    if has_keys {
        shapes.push(Shape::rect_stroke(
            rect,
            rounding,
            Stroke::new(3.0, ink::gold_wash(0.45)),
            StrokeKind::Outside,
        ));
    }
    canvas.painter().set(under, Shape::Vec(shapes));
}
