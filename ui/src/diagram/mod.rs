//! Nodes joined by wires on a canvas: what each node says is drawn by the caller, and a wire leads
//! from a dot of one node to another node, or hands a value on to an entry of one that reads it. The
//! diagram brings moving, wiring, bending, picking, adding and removing by mouse and by keyboard,
//! panning, zooming, an overview, finding and tidying up. It changes nothing of what it is given: it
//! tells what was done, and draws what it is given next. A wire that leads back to a node that must
//! have been passed already is told apart by its colour, which follows from the wiring alone.

mod gesture;
mod keyboard;
mod node;
mod path;
mod tidy;
mod tools;
mod view;
mod wire;
mod wiring;

use std::fmt::Debug;
use std::hash::Hash;

use egui::{Color32, Id, LayerId, Pos2, Rangef, Rect, Sense, Shape, Stroke, Ui, UiBuilder, Vec2};

use crate::{controls, ink, paint, theme};
use gesture::Live;
use node::Laid;
pub use node::grip;
use path::{Arrival, WirePath};
use tidy::TidyNode;
pub use view::{DiagramView, DiagramZoom};
use wiring::Wiring;

/// A wire that goes on, one that leads back, and one that hands a value on.
pub const WAY_ON: Color32 = Color32::from_rgb(0x4C, 0x74, 0xAE);
pub const WAY_BACK: Color32 = Color32::from_rgb(0xBE, 0x5A, 0x4C);
pub const WAY_OF_VALUE: Color32 = Color32::from_rgb(0x6E, 0x62, 0x86);

/// How far under a node's top the middle of its head is, where wires arrive from the left and the
/// dot of its head stands.
const HEAD: f32 = 18.0;
const STEP: f32 = 10.0;
const GRID: f32 = 30.0;
const GRID_SHOWN: f32 = 14.0;
/// How near a wire the pointer takes hold of it, on screen.
const WIRE_REACH: f32 = 7.0;

/// What names a node, a dot, an entry or a place: whatever the caller tells them apart by.
pub trait DiagramKey: Clone + Eq + Hash + Debug + Send + Sync + 'static {}

impl<K: Clone + Eq + Hash + Debug + Send + Sync + 'static> DiagramKey for K {}

pub struct NodeDiagram<'a, N, D> {
    pub id: Id,
    pub frame: DiagramFrame,
    /// The nodes, the later over the earlier where they overlap.
    pub nodes: &'a [DiagramNode<'a, N, D>],
    pub wires: &'a [DiagramWire<N, D>],
    pub picked: &'a DiagramPicked<N, D>,
    /// The node that was asked for, for as long as the caller lets one be chosen: its wire stays
    /// drawn meanwhile.
    pub adding: Option<&'a DiagramAdd<N, D>>,
    /// Whether the value of a dot can be handed to what might take it. Only what takes it is lit
    /// while the value is dragged, and only there can it be let go.
    pub takes: &'a DiagramTakes<'a, N, D>,
    /// How far what the diagram describes has come, while it runs.
    pub playing: Option<&'a DiagramPlaying<N, D>>,
    /// What the empty field to find a node in says.
    pub find_hint: &'a str,
}

pub type DiagramTakes<'a, N, D> = dyn Fn(&DiagramDotOf<N, D>, &DiagramTaker<'_, N, D>) -> bool + 'a;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DiagramFrame {
    /// As tall as the diagram is at its full size, up to `most`.
    AsTall { most: f32 },
    /// All the room there is.
    Whole,
}

pub struct DiagramNode<'a, N, D> {
    pub key: N,
    /// Where its left top corner stands, in points at full size.
    pub at: Pos2,
    /// How wide it is, unless what it holds needs more.
    pub width: f32,
    pub look: DiagramNodeLook,
    /// What it is, at its head.
    pub kind: &'a str,
    /// The words it is found by beside its kind.
    pub words: &'a str,
    pub dots: Vec<DiagramDot<'a, D>>,
    /// The values it reads, each by the name it has in the node.
    pub entries: Vec<DiagramEntry<'a, D>>,
}

impl<N: DiagramKey, D: DiagramKey> DiagramNode<'_, N, D> {
    fn dot_of(&self, dot: usize) -> DiagramDotOf<N, D> {
        DiagramDotOf {
            node: self.key.clone(),
            dot: self.dots[dot].key.clone(),
        }
    }

    fn renamed(&self, entry: &DiagramEntry<D>) -> DiagramAct<N, D> {
        DiagramAct::Rename {
            node: self.key.clone(),
            entry: entry.key.clone(),
        }
    }

    fn entry_of(&self, entry: usize) -> DiagramEnd<N, D> {
        DiagramEnd::Entry(self.key.clone(), self.entries[entry].key.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramNodeLook {
    /// Where things start: no wire leads into it.
    Start,
    Step,
    /// One that only says which way it goes on.
    Choice,
}

/// A dot on the right edge of a node. One wire leads from it, or any number from one that hands on
/// a value.
pub struct DiagramDot<'a, D> {
    pub key: D,
    pub name: &'a str,
    pub place: DiagramDotPlace,
    pub shows: DiagramDotShows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramDotPlace {
    /// Level with the node's head.
    Head,
    /// Beside a row of the node's body, which says which: [`DiagramRows::beside`].
    Body,
    /// On a row of its own under the body, after its name.
    Row,
    /// On a row of its own under every other: it hands on the value of its name.
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramDotShows {
    Always,
    /// Only while its node is picked or a wire leads from it.
    PickedOrWired,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiagramDotOf<N, D> {
    pub node: N,
    pub dot: D,
}

/// Where a value arrives in the node that reads it, on the node's left edge under its head. Any
/// number of wires may lead to it.
pub struct DiagramEntry<'a, D> {
    pub key: D,
    pub name: &'a str,
    /// Whether the caller draws a field in place of the name: [`DiagramPart::Name`].
    pub renaming: bool,
}

/// What may take a value that is dragged onto it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagramTaker<'a, N, D> {
    Entry(&'a N, &'a D),
    /// A place in the body of a node: [`DiagramRows::place`].
    Place(&'a N, &'a D),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiagramWire<N, D> {
    pub join: DiagramJoin<N, D>,
    /// The points it runs through between the two, from its dot on.
    pub bends: Vec<Pos2>,
}

/// What a wire joins, which is what it is known by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiagramJoin<N, D> {
    pub from: DiagramDotOf<N, D>,
    pub to: DiagramEnd<N, D>,
}

/// Where a wire leads: that of a value to an entry, and every other to a node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DiagramEnd<N, D> {
    Node(N),
    Entry(N, D),
}

impl<N, D> DiagramEnd<N, D> {
    pub fn node(&self) -> &N {
        let (DiagramEnd::Node(node) | DiagramEnd::Entry(node, _)) = self;
        node
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiagramPlaying<N, D> {
    pub running: Option<N>,
    /// The wires that were walked so far.
    pub walked: Vec<DiagramJoin<N, D>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiagramPicked<N, D> {
    Nodes(Vec<N>),
    Wire(DiagramJoin<N, D>),
}

impl<N, D> Default for DiagramPicked<N, D> {
    fn default() -> Self {
        DiagramPicked::Nodes(Vec::new())
    }
}

/// What the caller draws: the head of a node after its kind, the field an entry of it is renamed
/// in, its body, and its own buttons after those of the diagram.
pub enum DiagramPart<'a, N, D> {
    Head(&'a N),
    Name(&'a N, &'a D),
    Body(&'a N, &'a mut DiagramRows<D>),
    Tools,
}

/// What of a node's body the diagram has to know: which row each dot stands beside, and where a
/// value can be let go.
pub struct DiagramRows<D> {
    dots: Vec<(D, Rangef)>,
    places: Vec<(D, Rect)>,
}

impl<D> DiagramRows<D> {
    pub fn beside(&mut self, dot: D, row: Rect) {
        self.dots.push((dot, row.y_range()));
    }

    /// A value dragged onto `room` is handed to `place`, if that takes it.
    pub fn place(&mut self, place: D, room: Rect) {
        self.places.push((place, room));
    }
}

/// What was done on a diagram. A wire that is made or led elsewhere starts with no bends.
#[derive(Clone, Debug, PartialEq)]
pub enum DiagramAct<N, D> {
    Pick(DiagramPicked<N, D>),
    /// Nodes were moved, and with them the bends of the wires between them.
    Move(DiagramLayout<N, D>),
    /// Every node and every wire was arranged by rule.
    Tidy(DiagramLayout<N, D>),
    /// A wire was led to a node, in place of the one its dot had, or to an entry, beside those its
    /// dot has.
    Join(DiagramJoin<N, D>),
    /// This wire was removed.
    Unjoin(DiagramJoin<N, D>),
    Bend {
        wire: DiagramJoin<N, D>,
        bends: Vec<Pos2>,
    },
    /// A value was let go on a place in the body of `node`.
    Hand {
        from: DiagramDotOf<N, D>,
        node: N,
        place: D,
    },
    /// Another name was asked for, for this entry of `node`.
    Rename {
        node: N,
        entry: D,
    },
    /// A new node was asked for.
    Add(DiagramAdd<N, D>),
    /// A node was put on a wire, between the two it joined.
    Insert {
        node: N,
        at: Pos2,
        joins: Vec<DiagramJoin<N, D>>,
    },
    /// Nodes were removed, with the wires that led to them and from them. The `joins` lead on past
    /// those that one wire led into and one out of.
    Remove {
        nodes: Vec<N>,
        joins: Vec<DiagramJoin<N, D>>,
    },
}

/// Where a new node goes: `at` on the diagram, which is at `screen` on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramAdd<N, D> {
    pub at: Pos2,
    pub screen: Pos2,
    /// The dot that leads to it.
    pub from: Option<DiagramDotOf<N, D>>,
    /// The node it leads on to, when it goes between two.
    pub before: Option<N>,
}

/// Where nodes stand and how wires are bent, of those that it names.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramLayout<N, D> {
    pub nodes: Vec<(N, Pos2)>,
    pub bends: Vec<(DiagramJoin<N, D>, Vec<Pos2>)>,
}

/// What a diagram drew, everywhere on screen.
pub struct DiagramShown<N, D> {
    pub rect: Rect,
    pub nodes: Vec<(N, Rect)>,
    pub dots: Vec<(DiagramDotOf<N, D>, Pos2)>,
    /// Where each entry of each node has its wires arrive.
    pub entries: Vec<(DiagramEnd<N, D>, Pos2)>,
    pub wires: Vec<DiagramWireShown<N, D>>,
    /// The bends of the picked wire, each where it is taken hold of.
    pub bends: Vec<Pos2>,
    pub overview: Option<Rect>,
    /// The nodes that what is typed to find one finds, the one in view first.
    pub found: Vec<N>,
    /// Whether the diagram or something in it has the keys.
    pub focused: bool,
    /// What was done, in order.
    pub acts: Vec<DiagramAct<N, D>>,
}

pub struct DiagramWireShown<N, D> {
    pub join: DiagramJoin<N, D>,
    pub points: Vec<Pos2>,
    /// How it is drawn, at the diagram's full size.
    pub stroke: Stroke,
}

impl<N: DiagramKey, D: DiagramKey> NodeDiagram<'_, N, D> {
    pub fn show(
        self,
        ui: &mut Ui,
        view: &mut DiagramView<N, D>,
        mut add: impl FnMut(&mut Ui, DiagramPart<'_, N, D>),
    ) -> DiagramShown<N, D> {
        let wiring = Wiring::new(self.nodes, self.wires);
        let mut acts = Vec::new();
        let room = Vec2::new(ui.available_width(), self.height(ui, view, &wiring));
        let (frame, _) = ui.allocate_exact_size(room, Sense::hover());
        ui.painter()
            .rect_filled(frame, controls::RADIUS, theme::CANVAS);

        let laid = self.laid(view, &Live::default());
        view.settle(ui, frame, &self.bounds(&laid, &wiring));
        self.wheel(ui, view, frame);
        self.keyboard(ui, view, &wiring, &laid, &mut acts);
        let live = self.follow(ui, view, &wiring, &laid, &mut acts);
        self.asked_of(ui, view, &wiring, &laid, &mut acts);

        view.place(ui);
        let to_page = view.canvas_to_page();
        let to_screen = view.canvas_to_screen();
        let layer = LayerId::new(ui.layer_id().order, self.id.with("canvas"));
        ui.ctx().set_sublayer(ui.layer_id(), layer);
        ui.ctx().set_transform_layer(layer, to_screen);
        let seen = to_page.inverse() * frame.intersect(ui.clip_rect());
        let mut canvas = ui.new_child(
            UiBuilder::new()
                .id(self.id.with("on canvas"))
                .layer_id(layer)
                .max_rect(to_page.inverse() * frame),
        );
        canvas.set_clip_rect(seen);
        if GRID * view.zoom().0 >= GRID_SHOWN {
            let dots = ink::ink_wash(0.12);
            paint::dot_grid(canvas.painter(), seen, Pos2::ZERO, GRID, dots);
        }
        let laid = self.laid(view, &live);
        self.ground(&mut canvas, view, &wiring, &laid, &mut acts);
        let under = canvas.painter().add(Shape::Noop);
        let laid = self.nodes(
            &mut canvas,
            view,
            &wiring,
            (&live, laid),
            &mut add,
            &mut acts,
        );
        let (wires, strokes) =
            self.wires_drawn(&canvas, &wiring, &laid, (&live, view.zoom().0), under);
        let bends = self.bend_handles(&mut canvas, view, &wiring, &wires, &mut acts);
        self.wire_in_hand(ui, &canvas, view, &wiring, &laid);
        self.value_in_hand(ui, &canvas, view, &wiring, &laid);

        let chrome = self.chrome(ui, view, &wiring, &laid, &mut add);
        // A widget gives the keys up as it is drawn in the frame of a click beside it, and a wire
        // takes its click from the canvas.
        if let Some(id) = view.keys_go_to.take() {
            keyboard::give_keys(ui, id);
        }
        let focused = self.focus_place(ui, &wiring, &laid).is_some();
        DiagramShown {
            rect: view.on_screen(frame),
            nodes: (self.nodes.iter().zip(&laid.nodes))
                .map(|(node, laid)| (node.key.clone(), to_screen * laid.rect))
                .collect(),
            dots: laid.dots_shown(self.nodes, |at| to_screen * at),
            entries: laid.entries_shown(self.nodes, |at| to_screen * at),
            wires: (wiring.leads.iter().zip(wires.iter().zip(strokes)))
                .map(|(lead, (path, stroke))| DiagramWireShown {
                    join: self.wires[lead.wire].join.clone(),
                    points: path.points.iter().map(|at| to_screen * *at).collect(),
                    stroke,
                })
                .collect(),
            bends: bends.into_iter().map(|at| to_screen * at).collect(),
            overview: chrome.overview.map(|rect| view.on_screen(rect)),
            found: chrome.found,
            focused,
            acts,
        }
    }

    fn height(&self, ui: &Ui, view: &DiagramView<N, D>, wiring: &Wiring<N>) -> f32 {
        match self.frame {
            DiagramFrame::Whole => ui.available_height(),
            // The frame keeps its size while something is dragged in it, so what lies under the
            // pointer stays there.
            DiagramFrame::AsTall { .. } if view.held.is_some() => view.frame.height(),
            DiagramFrame::AsTall { most } => {
                let laid = self.laid(view, &Live::default());
                let tall = self.bounds(&laid, wiring).height();
                (tall + view::HOME.y + view::MARGIN)
                    .max(LEAST_TALL)
                    .min(most)
            }
        }
    }

    fn bounds(&self, laid: &Laid<D>, wiring: &Wiring<N>) -> Rect {
        let mut bounds = (laid.nodes.iter())
            .map(|node| node.rect)
            .fold(Rect::NOTHING, Rect::union);
        for lead in &wiring.leads {
            for bend in self.path(laid, &Live::default(), lead).corners {
                bounds.extend_with(bend);
            }
        }
        if bounds.is_positive() {
            bounds
        } else {
            Rect::from_min_size(Pos2::ZERO, Vec2::ZERO)
        }
    }

    fn path(&self, laid: &Laid<D>, live: &Live, lead: &wiring::Lead) -> WirePath {
        let bends = live
            .bends
            .get(&lead.wire)
            .unwrap_or(&self.wires[lead.wire].bends);
        let dot = laid.dot_at(lead.from, &self.nodes[lead.from].dots[lead.dot].key);
        let source = laid.nodes[lead.from].rect;
        WirePath::new(dot, source, self.arrival(laid, lead), bends)
    }

    fn arrival(&self, laid: &Laid<D>, lead: &wiring::Lead) -> Arrival {
        let entry = lead.entry.map(|entry| &self.nodes[lead.to].entries[entry]);
        laid.arrival(lead.to, entry.map(|entry| &entry.key))
    }

    fn is_picked(&self, node: &N) -> bool {
        matches!(self.picked, DiagramPicked::Nodes(picked) if picked.contains(node))
    }

    fn is_running(&self, node: &N) -> bool {
        let running = self.playing.and_then(|playing| playing.running.as_ref());
        running == Some(node)
    }

    fn picked_nodes(&self, wiring: &Wiring<N>) -> Vec<usize> {
        match self.picked {
            DiagramPicked::Nodes(picked) => {
                picked.iter().filter_map(|key| wiring.place(key)).collect()
            }
            DiagramPicked::Wire(_) => Vec::new(),
        }
    }

    fn picked_wire<'w>(&self, wiring: &'w Wiring<N>) -> Option<&'w wiring::Lead> {
        let DiagramPicked::Wire(join) = self.picked else {
            return None;
        };
        let mut leads = wiring.leads.iter();
        leads.find(|lead| self.wires[lead.wire].join == *join)
    }

    /// Where everything goes by rule, by how large the nodes are while none is picked.
    fn tidied(&self, view: &DiagramView<N, D>, wiring: &Wiring<N>) -> DiagramLayout<N, D> {
        let pieces: Vec<TidyNode> = (self.nodes.iter())
            .map(|node| {
                let drawn = &view.drawn[&node.key];
                let drawn = drawn.at_rest.as_deref().unwrap_or(drawn);
                let down = |dot: &DiagramDot<D>| {
                    let mut dots = drawn.parts.dots.iter();
                    dots.find(|own| own.key == dot.key)
                        .map_or(HEAD, |dot| dot.down)
                };
                let entry_down = |entry: &DiagramEntry<D>| {
                    let mut entries = drawn.parts.entries.iter();
                    entries
                        .find(|own| own.key == entry.key)
                        .map_or(HEAD, |entry| entry.row.center().y)
                };
                TidyNode {
                    size: drawn.size,
                    dots: node.dots.iter().map(down).collect(),
                    entries: node.entries.iter().map(entry_down).collect(),
                }
            })
            .collect();
        let (at, bends) = tidy::tidy(&pieces, &wiring.leads);
        let keys = self.nodes.iter().map(|node| node.key.clone());
        let wires = wiring.leads.iter().map(|lead| &self.wires[lead.wire]);
        DiagramLayout {
            nodes: keys.zip(at).collect(),
            bends: wires.map(|wire| wire.join.clone()).zip(bends).collect(),
        }
    }

    fn node_id(&self, key: &N) -> Id {
        self.id.with(("node", key))
    }

    fn dot_id(&self, dot: &DiagramDotOf<N, D>) -> Id {
        self.id.with(("dot", dot))
    }

    fn entry_id(&self, entry: &DiagramEnd<N, D>) -> Id {
        self.id.with(("entry", entry))
    }

    fn wire_id(&self, join: &DiagramJoin<N, D>) -> Id {
        self.id.with(("wire", join))
    }

    fn bend_id(&self, join: &DiagramJoin<N, D>, index: usize) -> Id {
        self.id.with(("bend", join, index))
    }
}

const REMOVE: &str = "Remove";
const LEAST_TALL: f32 = 200.0;
const ARROW: f32 = 10.0;
