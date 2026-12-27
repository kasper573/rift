//! What the keys do on a diagram. One thing of it has them at a time: the diagram itself, a node,
//! a dot, a wire, a bend, or a field in a node.

use egui::{EventFilter, Id, Key, Modifiers, Pos2, Rect, Response, Sense, Ui, Vec2};

use super::view::{Asked, DiagramView, SeeBy};
use super::wiring::{Lead, Wiring};
use super::{
    DiagramAct, DiagramAdd, DiagramDotOf, DiagramDotPlace, DiagramFrame, DiagramJoin, DiagramKey,
    DiagramPicked, HEAD, Laid, NodeDiagram, STEP,
};
use crate::{keys, menu};

/// The room a new node is given, whose size isn't known yet.
const NEW_NODE: Vec2 = Vec2::new(220.0, 90.0);
const BESIDE: f32 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FocusPlace {
    Ground,
    Node(usize),
    Dot(usize, usize),
    Entry(usize, usize),
    Wire(Lead),
    Bend(Lead, usize),
    /// A field in a node, and the dot of the row it stands on.
    Inside(usize, Option<usize>),
}

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    pub(super) fn focus_place(
        &self,
        ui: &Ui,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
    ) -> Option<FocusPlace> {
        let id = ui.memory(|memory| memory.focused())?;
        if id == self.id {
            return Some(FocusPlace::Ground);
        }
        for (index, node) in self.nodes.iter().enumerate() {
            if id == self.node_id(&node.key) {
                return Some(FocusPlace::Node(index));
            }
            for dot in 0..node.dots.len() {
                if id == self.dot_id(&node.dot_of(dot)) {
                    return Some(FocusPlace::Dot(index, dot));
                }
            }
            for entry in 0..node.entries.len() {
                if id == self.entry_id(&node.entry_of(entry)) {
                    return Some(FocusPlace::Entry(index, entry));
                }
            }
        }
        if let Some(lead) = self.picked_wire(wiring) {
            let join = &self.wires[lead.wire].join;
            if id == self.wire_id(join) {
                return Some(FocusPlace::Wire(*lead));
            }
            let bends = self.path(laid, &super::Live::default(), lead).corners.len();
            let bend = (0..bends).find(|bend| id == self.bend_id(join, *bend));
            if let Some(bend) = bend {
                return Some(FocusPlace::Bend(*lead, bend));
            }
        }
        let (node, field) = self.field_with_keys(ui, laid)?;
        let down = field.center().y - laid.nodes[node].rect.top();
        let beside = laid.nodes[node].parts.dots.iter();
        let beside = beside.filter(|dot| dot.row.span() > 0.0 && dot.row.contains(down));
        let dot = beside.last().and_then(|dot| {
            let mut dots = self.nodes[node].dots.iter();
            dots.position(|own| own.key == dot.key)
        });
        Some(FocusPlace::Inside(node, dot))
    }

    /// The field in a node that has the keys, with that node.
    fn field_with_keys(&self, ui: &Ui, laid: &Laid<D>) -> Option<(usize, Rect)> {
        let id = ui.memory(|memory| memory.focused())?;
        let field = keys::drawn(ui.ctx(), id)?;
        let is_here = field.layer_id.id == self.id.with("canvas");
        let node = is_here.then(|| self.node_at(laid, field.rect.center()))??;
        Some((node, field.rect))
    }

    /// Keeps the field that has the keys in view as they go from one to another and as what is
    /// typed makes its node larger, with as much of the node as there is room for. A view the hand
    /// moved since stays where it was put, and what is clicked where it was as it is let go.
    fn follow_keys(&self, ui: &Ui, view: &mut DiagramView<N, D>, laid: &Laid<D>) {
        if ui.input(|input| input.pointer.any_down() || input.pointer.any_released()) {
            return;
        }
        let at = self.field_with_keys(ui, laid);
        let at = at.map(|(node, field)| (laid.nodes[node].rect, field));
        if view.keys_at != at
            && let Some((node, field)) = at
        {
            view.see(node, SeeBy::Least);
            view.see(field, SeeBy::Least);
        }
        view.keys_at = at;
    }

    pub(super) fn keyboard(
        &self,
        ui: &Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let nothing_has_keys = ui.memory(|memory| memory.focused().is_none());
        // One with all the room there is needs no press on it first.
        let is_all = nothing_has_keys && self.frame == DiagramFrame::Whole;
        let place = self.focus_place(ui, wiring, laid);
        let place = place.or(is_all.then_some(FocusPlace::Ground));
        if nothing_has_keys
            && view.renaming.is_none()
            && ui.input(|input| keys::pressed(input, keys::CANCEL))
            && let Some(node) = view.inside.take()
        {
            give_keys(ui, self.node_id(&node));
            return;
        }
        if menu::any_open(ui.ctx()) {
            return;
        }
        self.follow_keys(ui, view, laid);
        view.inside = match place {
            Some(FocusPlace::Inside(node, _)) => Some(self.nodes[node].key.clone()),
            _ => None,
        };
        let Some(place) = place.filter(|_| view.held.is_none()) else {
            return;
        };
        if taken(ui, Modifiers::COMMAND, Key::F) {
            view.find.open = true;
            view.find.wants_keys = true;
        }
        let way_on = match place {
            FocusPlace::Node(node) => self.way_on(node).map(|dot| (node, dot)),
            FocusPlace::Dot(node, dot) | FocusPlace::Inside(node, Some(dot)) => Some((node, dot)),
            FocusPlace::Wire(lead) => Some((lead.from, lead.dot)),
            _ => None,
        };
        let hands_value = |(node, dot): &(usize, usize)| {
            self.nodes[*node].dots[*dot].place == DiagramDotPlace::Value
        };
        if let Some((node, dot)) = way_on
            && taken(ui, Modifiers::COMMAND, Key::ArrowRight)
        {
            let along = match place {
                FocusPlace::Wire(lead) => Some(lead.to),
                _ => wiring.of_dot(node, dot).next().map(|lead| lead.to),
            };
            match along {
                Some(to) => view.go_to(self.nodes[to].key.clone()),
                None if hands_value(&(node, dot)) => {}
                None => acts.push(self.asked_beside(view, laid, (node, dot), None)),
            }
        }
        match place {
            FocusPlace::Ground => {
                if taken(ui, Modifiers::COMMAND, Key::Slash) {
                    let middle = view.canvas_to_page().inverse() * view.frame.center();
                    let at = free_spot(laid, middle.round());
                    acts.push(DiagramAct::Add(DiagramAdd {
                        at,
                        screen: view.canvas_to_screen() * at,
                        from: None,
                        before: None,
                    }));
                }
                if arrow(ui, Modifiers::NONE).is_some()
                    && let Some(first) = self.nodes.first()
                {
                    view.go_to(first.key.clone());
                }
            }
            FocusPlace::Node(node) => self.node_keys(ui, view, wiring, laid, node, acts),
            FocusPlace::Dot(node, dot) => {
                self.dot_keys(ui, wiring, laid, (node, dot), acts);
            }
            FocusPlace::Entry(node, entry) => self.entry_keys(ui, wiring, (node, entry), acts),
            FocusPlace::Wire(lead) => self.wire_keys(ui, wiring, laid, lead, acts),
            FocusPlace::Bend(lead, bend) => self.bend_keys(ui, laid, lead, bend, acts),
            FocusPlace::Inside(..) => {}
        }
        let asks = match place {
            FocusPlace::Inside(node, None) => self.way_on(node).map(|dot| (node, dot)),
            _ => way_on,
        };
        if let Some((node, dot)) = asks.filter(|asks| !hands_value(asks))
            && taken(ui, Modifiers::COMMAND, Key::Slash)
        {
            let before = wiring.of_dot(node, dot).next().map(|lead| lead.to);
            acts.push(self.asked_beside(view, laid, (node, dot), before));
        }
    }

    /// Does what was asked of the view, once every node has been drawn and its size is known.
    pub(super) fn asked_of(
        &self,
        ui: &Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        if !(self.nodes.iter()).all(|node| view.drawn.contains_key(&node.key)) {
            return;
        }
        for asked in std::mem::take(&mut view.asked) {
            match asked {
                Asked::Tidy => {
                    acts.push(DiagramAct::Tidy(self.tidied(view, wiring)));
                    view.go_home();
                }
                Asked::Fit => view.fit_to(self.bounds(laid, wiring)),
                Asked::See(node, by) => {
                    if let Some(node) = wiring.place(&node) {
                        view.see(laid.nodes[node].rect, by);
                    }
                }
                Asked::GoTo(key) => {
                    let Some(node) = wiring.place(&key) else {
                        continue;
                    };
                    view.see(laid.nodes[node].rect, SeeBy::Least);
                    give_keys(ui, self.node_id(&key));
                    let alone = DiagramPicked::Nodes(vec![key.clone()]);
                    if *self.picked != alone {
                        view.grows = Some(key);
                        acts.push(DiagramAct::Pick(alone));
                    }
                }
                Asked::Remove(keys) => {
                    let gone: Vec<usize> =
                        keys.iter().filter_map(|key| wiring.place(key)).collect();
                    self.remove(ui, wiring, &gone, acts);
                }
            }
        }
    }

    fn remove(
        &self,
        ui: &Ui,
        wiring: &Wiring<N>,
        gone: &[usize],
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        acts.push(DiagramAct::Remove {
            nodes: gone
                .iter()
                .map(|node| self.nodes[*node].key.clone())
                .collect(),
            joins: wiring.joins_without(self.nodes, gone),
        });
        acts.push(DiagramAct::Pick(DiagramPicked::default()));
        give_keys(ui, self.id);
    }

    fn node_keys(
        &self,
        ui: &Ui,
        view: &mut DiagramView<N, D>,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        node: usize,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let key = &self.nodes[node].key;
        let picked = self.picked_nodes(wiring);
        let with_it = if picked.contains(&node) {
            picked
        } else {
            vec![node]
        };
        if let Some(way) = arrow(ui, Modifiers::ALT) {
            acts.push(DiagramAct::Move(self.moved(wiring, &with_it, way * STEP)));
            view.asked.push(Asked::See(key.clone(), SeeBy::Least));
        } else if let Some(way) = arrow(ui, Modifiers::NONE)
            && let Some(next) = beside(laid, node, way)
        {
            view.go_to(self.nodes[next].key.clone());
        }
        if taken(ui, Modifiers::NONE, Key::Enter) {
            view.enter(key.clone());
        }
        if delete(ui) {
            self.remove(ui, wiring, &with_it, acts);
        } else if taken(ui, Modifiers::NONE, Key::Escape) {
            acts.push(DiagramAct::Pick(DiagramPicked::default()));
            give_keys(ui, self.id);
        }
    }

    fn dot_keys(
        &self,
        ui: &Ui,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        (node, dot): (usize, usize),
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let own = &self.nodes[node];
        let to_node = || give_keys(ui, self.node_id(&own.key));
        match arrow(ui, Modifiers::NONE) {
            Some(way) if way.y != 0.0 => {
                let shown = &laid.nodes[node].parts.dots;
                let at = shown
                    .iter()
                    .position(|shown| shown.key == own.dots[dot].key);
                let next = at.and_then(|at| at.checked_add_signed(way.y as isize));
                if let Some(next) = next.and_then(|next| shown.get(next)) {
                    give_keys(
                        ui,
                        self.dot_id(&DiagramDotOf {
                            node: own.key.clone(),
                            dot: next.key.clone(),
                        }),
                    );
                }
            }
            Some(way) if way.x < 0.0 => to_node(),
            _ => {}
        }
        if taken(ui, Modifiers::NONE, Key::Escape) {
            to_node();
        }
        self.keys_of_wires(ui, wiring.of_dot(node, dot), acts);
    }

    fn entry_keys(
        &self,
        ui: &Ui,
        wiring: &Wiring<N>,
        (node, entry): (usize, usize),
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let own = &self.nodes[node];
        let to_node = || give_keys(ui, self.node_id(&own.key));
        match arrow(ui, Modifiers::NONE) {
            Some(way) if way.y != 0.0 => {
                let next = entry.checked_add_signed(way.y as isize);
                if let Some(next) = next.filter(|next| *next < own.entries.len()) {
                    give_keys(ui, self.entry_id(&own.entry_of(next)));
                }
            }
            Some(way) if way.x > 0.0 => to_node(),
            _ => {}
        }
        if taken(ui, Modifiers::NONE, Key::Escape) {
            to_node();
        }
        if taken(ui, Modifiers::NONE, Key::F2) {
            acts.push(own.renamed(&own.entries[entry]));
        }
        self.keys_of_wires(ui, wiring.of_entry(node, entry), acts);
    }

    /// `Enter` goes on to the first of the wires at a dot or an entry, and `Delete` removes the one
    /// there, where no other could be meant.
    fn keys_of_wires<'w>(
        &self,
        ui: &Ui,
        mut leads: impl Iterator<Item = &'w Lead>,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let Some(first) = leads.next() else {
            return;
        };
        let join = &self.wires[first.wire].join;
        if taken(ui, Modifiers::NONE, Key::Enter) {
            self.to_wire(ui, join, acts);
        }
        if leads.next().is_none() && delete(ui) {
            acts.push(DiagramAct::Unjoin(join.clone()));
        }
    }

    fn to_wire(&self, ui: &Ui, join: &DiagramJoin<N, D>, acts: &mut Vec<DiagramAct<N, D>>) {
        give_keys(ui, self.wire_id(join));
        acts.push(DiagramAct::Pick(DiagramPicked::Wire(join.clone())));
    }

    fn wire_keys(
        &self,
        ui: &Ui,
        wiring: &Wiring<N>,
        laid: &Laid<D>,
        lead: Lead,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let join = &self.wires[lead.wire].join;
        if let Some(way) = arrow(ui, Modifiers::NONE)
            && way.y != 0.0
            && let Some(next) = wiring.beside(&lead, way.y < 0.0)
        {
            self.to_wire(ui, &self.wires[next.wire].join, acts);
            return;
        }
        if let Some(way) = arrow(ui, Modifiers::ALT) {
            let path = self.path(laid, &super::Live::default(), &lead);
            let middle = path.middle();
            let index = if path.corners.is_empty() {
                0
            } else {
                path.nearest(middle).1
            };
            let mut bends = path.corners;
            bends.insert(index, (middle + way * STEP).round());
            give_keys(ui, self.bend_id(join, index));
            acts.push(DiagramAct::Bend {
                wire: join.clone(),
                bends,
            });
        }
        if taken(ui, Modifiers::NONE, Key::Escape) {
            self.back_to_dot(ui, &join.from, acts);
        }
        if delete(ui) {
            acts.push(DiagramAct::Unjoin(join.clone()));
            self.back_to_dot(ui, &join.from, acts);
        }
    }

    fn back_to_dot(&self, ui: &Ui, from: &DiagramDotOf<N, D>, acts: &mut Vec<DiagramAct<N, D>>) {
        give_keys(ui, self.dot_id(from));
        let source = DiagramPicked::Nodes(vec![from.node.clone()]);
        acts.push(DiagramAct::Pick(source));
    }

    fn bend_keys(
        &self,
        ui: &Ui,
        laid: &Laid<D>,
        lead: Lead,
        bend: usize,
        acts: &mut Vec<DiagramAct<N, D>>,
    ) {
        let join = &self.wires[lead.wire].join;
        let mut bends = self.path(laid, &super::Live::default(), &lead).corners;
        if let Some(way) = arrow(ui, Modifiers::ALT) {
            bends[bend] += way * STEP;
            acts.push(DiagramAct::Bend {
                wire: join.clone(),
                bends,
            });
        } else if delete(ui) {
            acts.push(self.unbent(join, &bends, bend));
            give_keys(ui, self.wire_id(join));
        }
        if taken(ui, Modifiers::NONE, Key::Escape) {
            give_keys(ui, self.wire_id(join));
        }
    }

    fn asked_beside(
        &self,
        view: &mut DiagramView<N, D>,
        laid: &Laid<D>,
        (node, dot): (usize, usize),
        before: Option<usize>,
    ) -> DiagramAct<N, D> {
        let from = self.nodes[node].dot_of(dot);
        let level = laid.dot_at(node, &from.dot) - Vec2::new(0.0, HEAD);
        let at = free_spot(laid, (level + Vec2::new(BESIDE, 0.0)).round());
        view.see(Rect::from_min_size(at, NEW_NODE), SeeBy::Least);
        DiagramAct::Add(DiagramAdd {
            at,
            screen: view.canvas_to_screen() * at,
            from: Some(from),
            before: before.map(|node| self.nodes[node].key.clone()),
        })
    }
}

pub(super) fn give_keys(ui: &Ui, id: Id) {
    ui.memory_mut(|memory| memory.request_focus(id));
}

pub(super) fn has_keys(ui: &Ui, id: Id) -> bool {
    ui.memory(|memory| memory.has_focus(id))
}

/// Keeps the arrows for what has the keys, and `Esc` where it goes back a step within the diagram.
pub(super) fn keep_keys(response: &Response, escape: bool) {
    if response.has_focus() {
        let filter = EventFilter {
            tab: false,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape,
        };
        let id = response.id;
        (response.ctx).memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
    }
}

pub(super) fn widgets_drawn(ui: &Ui) -> usize {
    ui.ctx()
        .viewport(|viewport| viewport.this_pass.widgets.get_layer(ui.layer_id()).count())
}

pub(super) fn first_field(ui: &Ui, after: usize) -> Option<Id> {
    ui.ctx().viewport(|viewport| {
        let drawn = viewport.this_pass.widgets.get_layer(ui.layer_id());
        let mut fields = drawn.skip(after);
        fields
            .find(|widget| widget.enabled && widget.sense.contains(Sense::FOCUSABLE))
            .map(|widget| widget.id)
    })
}

fn free_spot(laid: &Laid<impl DiagramKey>, mut at: Pos2) -> Pos2 {
    const APART: f32 = 20.0;
    loop {
        let room = Rect::from_min_size(at, NEW_NODE).expand(APART);
        let mut nodes = laid.nodes.iter();
        match nodes.find(|node| node.rect.intersects(room)) {
            Some(taken) => at.y = (taken.rect.bottom() + APART).round() + 1.0,
            None => return at,
        }
    }
}

fn beside(laid: &Laid<impl DiagramKey>, node: usize, way: Vec2) -> Option<usize> {
    let from = laid.nodes[node].rect.min;
    let far = |other: usize| {
        let to = laid.nodes[other].rect.min - from;
        let along = to.dot(way);
        let aside = to.dot(way.rot90()).abs();
        (along > 1.0).then_some((other, along + 2.0 * aside))
    };
    let others = (0..laid.nodes.len()).filter(|other| *other != node);
    let nearest = others
        .filter_map(far)
        .min_by(|(_, a), (_, b)| a.total_cmp(b));
    nearest.map(|(other, _)| other)
}

fn taken(ui: &Ui, held: Modifiers, key: Key) -> bool {
    ui.input_mut(|input| input.consume_key(held, key))
}

fn delete(ui: &Ui) -> bool {
    let pressed = keys::DELETE.map(|key| ui.input_mut(|input| input.consume_shortcut(&key)));
    pressed.contains(&true)
}

fn arrow(ui: &Ui, held: Modifiers) -> Option<Vec2> {
    let ways = [
        (Key::ArrowRight, Vec2::RIGHT),
        (Key::ArrowLeft, Vec2::LEFT),
        (Key::ArrowDown, Vec2::DOWN),
        (Key::ArrowUp, Vec2::UP),
    ];
    let mut ways = ways.into_iter();
    ways.find(|(key, _)| {
        let exactly = ui
            .input(|input| keys::went_down(input, *key, |modifiers| modifiers.matches_exact(held)));
        exactly && taken(ui, held, *key)
    })
    .map(|(_, way)| way)
}
