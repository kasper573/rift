//! What floats over a diagram: its tools, the field a node is found by, the overview, and the key
//! that removes a picked wire.

use egui::emath::TSTransform;
use egui::{
    Align, Align2, Key, LayerId, Layout, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
    Vec2, WidgetInfo, WidgetType,
};

use super::gesture::Held;
use super::keyboard::{FocusPlace, give_keys};
use super::view::{Asked, DiagramView, HOME, MARGIN, SeeBy};
use super::wiring::Wiring;
use super::{DiagramKey, DiagramPart, Laid, Live, NodeDiagram};
use crate::face::TextRole;
use crate::glyph::Mark;
use crate::keys::{self, KeyCap};
use crate::{controls, ink, input, theme};

const EDGE: f32 = 7.0;
const ROOM_TO_FIND: f32 = 800.0;
const FIND: f32 = 200.0;
const PERCENT: f32 = 40.0;
const OVERVIEW: Vec2 = Vec2::new(154.0, 100.0);
const OVERVIEW_SHARE: f32 = 0.3;

pub(super) struct Chrome<N> {
    pub overview: Option<Rect>,
    pub found: Vec<N>,
}

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    pub(super) fn chrome(
        &self,
        ui: &mut Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        add: &mut impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
    ) -> Chrome<N> {
        let frame = view.frame;
        let layer = LayerId::new(ui.layer_id().order, self.id.with("tools"));
        ui.ctx().set_sublayer(ui.layer_id(), layer);
        if let Some(outer) = ui.ctx().layer_transform_to_global(ui.layer_id()) {
            ui.ctx().set_transform_layer(layer, outer);
        }
        let mut over = ui.new_child(
            UiBuilder::new()
                .id(self.id.with("over canvas"))
                .layer_id(layer)
                .max_rect(frame),
        );
        over.set_clip_rect(frame.intersect(ui.clip_rect()));
        over.painter().rect_stroke(
            frame,
            controls::RADIUS,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        let overview = self.overview(&mut over, view, laid, wiring);
        self.key_that_removes(&mut over, view, wiring, laid);
        view.covered = overview.into_iter().collect();
        let found = self.tools(&mut over, view, add);
        Chrome { overview, found }
    }

    /// A part of what floats over the canvas, with an id of its own whichever others show.
    fn part_over(&self, name: &str, room: Rect) -> UiBuilder {
        UiBuilder::new().id(self.id.with(name)).max_rect(room)
    }

    pub(super) fn found(&self, typed: &str) -> Vec<usize> {
        let typed = typed.to_lowercase();
        let words: Vec<&str> = typed.split_whitespace().collect();
        let says = |node: &usize| {
            let node = &self.nodes[*node];
            let said = format!("{} {}", node.kind, node.words).to_lowercase();
            !words.is_empty() && words.iter().all(|word| said.contains(word))
        };
        (0..self.nodes.len()).filter(says).collect()
    }

    fn tools(
        &self,
        over: &mut Ui,
        view: &mut DiagramView<N, D>,
        add: &mut impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
    ) -> Vec<N> {
        let row = Rect::from_min_size(
            view.frame.min + Vec2::splat(EDGE),
            Vec2::new(view.frame.width() - 2.0 * EDGE, controls::CONTROL_HEIGHT),
        );
        let wide = view.frame.width() >= ROOM_TO_FIND;
        let under = over.painter().add(Shape::Noop);
        let mut found = Vec::new();
        // Each part is a child of its own: what is laid out in `over` itself makes it larger, and
        // it would keep the pointer from the canvas between them.
        let leftward = Layout::right_to_left(Align::Center);
        let mut tools = over.new_child(self.part_over("row", row).layout(leftward));
        let ui = &mut tools;
        add(ui, DiagramPart::Tools);
        if controls::button(ui, "Tidy up").clicked() {
            view.ask_to_tidy();
        }
        if controls::button(ui, "Fit").clicked() {
            view.fit();
        }
        if icon_button(ui, Mark::Plus, "Zoom in").clicked() {
            view.zoom_step(true);
        }
        let (percent, _) = ui.allocate_exact_size(Vec2::new(PERCENT, row.height()), Sense::hover());
        ui.painter().text(
            percent.center(),
            egui::Align2::CENTER_CENTER,
            format!("{:.0}%", view.zoom().0 * 100.0),
            TextRole::Small.font_id(),
            ink::INK,
        );
        if icon_button(ui, Mark::Minus, "Zoom out").clicked() {
            view.zoom_step(false);
        }
        if wide {
            found = self.find(ui, view);
        } else if controls::tool(ui, Mark::Search, self.find_hint, true).clicked() {
            view.find.open = !view.find.open;
            view.find.wants_keys = view.find.open;
        }
        let mut taken = tools.min_rect();
        if view.find.open && !wide {
            let below = row.translate(Vec2::new(0.0, row.height() + EDGE));
            let mut field = over.new_child(self.part_over("find", below).layout(leftward));
            found = self.find(&mut field, view);
            taken = taken.union(field.min_rect());
        }
        let ground = ink::wash(theme::CANVAS, 0.85);
        let ground = Shape::rect_filled(taken.expand(EDGE - 2.0), controls::RADIUS, ground);
        over.painter().set(under, ground);
        view.covered.push(taken);
        found
    }

    /// The field a node is found by: what is typed brings the first node that says it into view,
    /// `Enter` the next, and `Esc` goes on from the one in view.
    fn find(&self, ui: &mut Ui, view: &mut DiagramView<N, D>) -> Vec<N> {
        let room = Vec2::new(FIND, controls::CONTROL_HEIGHT);
        let mut typed = std::mem::take(&mut view.find.typed);
        let was = typed.clone();
        let field = ui
            .allocate_ui_with_layout(room, Layout::left_to_right(Align::Center), |ui| {
                input::clearable_search(ui, &mut typed, self.find_hint, "Clear")
            })
            .inner;
        if std::mem::take(&mut view.find.wants_keys) {
            field.request_focus();
        }
        let mut found = self.found(&typed);
        let mut at = view.find.at.min(found.len().saturating_sub(1));
        let mut moved = typed != was;
        if moved {
            at = 0;
        }
        if field.lost_focus() && ui.input(|input| keys::pressed(input, keys::CONFIRM)) {
            field.request_focus();
            at = (at + 1) % found.len().max(1);
            moved = true;
        }
        let in_view = found.get(at).map(|node| self.nodes[*node].key.clone());
        if field.lost_focus() && ui.input(|input| input.key_pressed(Key::Escape)) {
            match in_view {
                Some(node) => view.go_to(node),
                None => give_keys(ui, self.id),
            }
            typed.clear();
            found.clear();
            view.find.open = false;
        } else if let Some(node) = in_view.filter(|_| moved) {
            view.asked.push(Asked::See(node, SeeBy::Middle));
        }
        if !typed.is_empty() {
            let said = match found.len() {
                0 => "none".to_owned(),
                count => format!("{} of {count}", at + 1),
            };
            ui.label(TextRole::Small.rich(said).color(ink::INK2));
        }
        view.find.typed = typed;
        view.find.at = at;
        let (before, on) = found.split_at(at.min(found.len()));
        (on.iter().chain(before))
            .map(|node| self.nodes[*node].key.clone())
            .collect()
    }

    /// The whole diagram small, with the part in view outlined, while not all of it is in view. A
    /// press on it goes there. It stands in whichever lower corner is clear of the node that is
    /// worked on, and nowhere where neither is.
    fn overview(
        &self,
        over: &mut Ui,
        view: &mut DiagramView<N, D>,
        laid: &Laid<D>,
        wiring: &Wiring<N>,
    ) -> Option<Rect> {
        let whole = self.bounds(laid, wiring);
        let in_view = Rect::from_min_size(view.corner(), view.frame.size() / view.zoom().0);
        view.overview = None;
        if self.nodes.is_empty() || in_view.expand(1.0).contains_rect(whole) {
            return None;
        }
        let whole = whole.expand(MARGIN);
        let most = OVERVIEW.min((view.frame.size() - Vec2::new(0.0, HOME.y)) * OVERVIEW_SHARE);
        let scale = (most / whole.size()).min_elem();
        let size = whole.size() * scale;
        let room = Rect::from_min_max(
            view.frame.left_bottom() + Vec2::new(MARGIN, -MARGIN - size.y),
            view.frame.right_bottom() - Vec2::splat(MARGIN),
        );
        let corners = [Align::Min, Align::Max]
            .map(|side| Align2([side, Align::Min]).align_size_within_rect(size, room));
        // It stays under a hand that holds it, whatever that brings beneath it.
        if !matches!(view.held, Some(Held::Overview)) {
            let edited = self.edited(view, wiring).map(|node| laid.nodes[node].rect);
            let edited = edited.map(|node| view.canvas_to_page() * node);
            let is_clear = |corner: &Rect| !edited.is_some_and(|node| node.intersects(*corner));
            view.overview_corner = corners.iter().position(is_clear);
        }
        let rect = corners[view.overview_corner?];
        let shown = TSTransform::new(rect.min - whole.min * scale, scale);
        view.overview = Some(shown);

        let response = over.interact(rect, self.id.with("overview"), Sense::CLICK | Sense::DRAG);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, "Overview"));
        if response.is_pointer_button_down_on() && view.held.is_none() {
            view.held = Some(Held::Overview);
        }
        let painter = over
            .painter()
            .with_clip_rect(rect.intersect(over.clip_rect()));
        painter.rect(
            rect,
            2.0,
            ink::on(ink::LIGHT, theme::CANVAS, 0.35),
            Stroke::new(1.0, ink::INK),
            StrokeKind::Inside,
        );
        for (node, laid) in self.nodes.iter().zip(&laid.nodes) {
            let fill = if self.is_running(&node.key) {
                ink::RUBRIC
            } else {
                ink::wash(ink::INK2, 0.6)
            };
            painter.rect_filled(shown * laid.rect, 0.5, fill);
        }
        painter.rect_stroke(
            (shown * in_view).intersect(rect.shrink(1.0)),
            0.0,
            Stroke::new(1.5, ink::RUBRIC),
            StrokeKind::Inside,
        );
        Some(rect)
    }

    /// The node that is worked on: the one whose fields have the keys, or that is picked alone.
    fn edited(&self, view: &DiagramView<N, D>, wiring: &Wiring<N>) -> Option<usize> {
        let inside = view.inside.as_ref().and_then(|node| wiring.place(node));
        inside.or_else(|| match self.picked_nodes(wiring)[..] {
            [node] => Some(node),
            _ => None,
        })
    }

    /// Names the key that removes the wire, or its bend, while pressing it would.
    fn key_that_removes(
        &self,
        over: &mut Ui,
        view: &DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
    ) {
        if view.held.is_some() {
            return;
        }
        let (lead, does) = match self.focus_place(over, wiring, laid) {
            Some(FocusPlace::Wire(lead)) => (lead, "remove the wire"),
            Some(FocusPlace::Bend(lead, _)) => (lead, "remove the bend"),
            _ => return,
        };
        let middle = self.path(laid, &Live::default(), &lead).middle();
        let middle = view.canvas_to_page() * middle;
        let mut room = Rect::from_min_size(middle + Vec2::new(-70.0, 10.0), Vec2::new(220.0, 24.0));
        if room.bottom() > view.frame.bottom() {
            room = room.translate(Vec2::new(0.0, -20.0 - room.height()));
        }
        let mut hint = over.new_child(self.part_over("hint", room));
        controls::key_hint_text(&mut hint, &KeyCap::text("Delete"), does);
    }
}

fn icon_button(ui: &mut Ui, mark: Mark, name: &str) -> egui::Response {
    let response = controls::button(ui, mark.text(13.0));
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    response.on_hover_text(name)
}
