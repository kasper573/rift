use std::collections::HashMap;

use egui::emath::{GuiRounding as _, TSTransform};
use egui::{Id, LayerId, Pos2, Rangef, Rect, Ui, Vec2};

use super::gesture::Held;
use super::{DiagramDotOf, DiagramJoin, DiagramKey};

/// Where the diagram's left top corner lies in its frame at first, under the tools.
pub(super) const HOME: Vec2 = Vec2::new(16.0, 48.0);
pub(super) const MARGIN: f32 = 16.0;
/// How much of the diagram stays in its frame however far it is moved.
const KEPT_IN_VIEW: f32 = 60.0;
const LEAST_ZOOM: f32 = 0.1;
const MOST_ZOOM: f32 = 2.0;
const ZOOMS: [f32; 11] = [0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0];

/// How large a diagram is drawn: 1 for its full size.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct DiagramZoom(pub f32);

/// A diagram's own state between frames: what of it is in view, how large its nodes came out, what
/// is being dragged and what is being looked for.
pub struct DiagramView<N, D> {
    zoom: DiagramZoom,
    /// The point of the diagram at the frame's left top corner, none for its beginning.
    corner: Option<Pos2>,
    pub(super) frame: Rect,
    /// How the canvas stands on the page the diagram is on, and that page on screen.
    placed: TSTransform,
    page: TSTransform,
    /// The layer the diagram's page is drawn on.
    layer: Option<LayerId>,
    /// What floats over the canvas: the tools and the overview.
    pub(super) covered: Vec<Rect>,
    /// How the overview shows the canvas, while it shows.
    pub(super) overview: Option<TSTransform>,
    /// Which of the lower corners the overview stands in, from the left.
    pub(super) overview_corner: Option<usize>,
    pub(super) drawn: HashMap<N, NodeDrawn<D>>,
    pub(super) held: Option<Held<N, D>>,
    /// The node the pointer was over last while it dragged a value.
    pub(super) over: Option<N>,
    pub(super) pointed_wire: Option<DiagramJoin<N, D>>,
    pub(super) menu_on_wire: bool,
    /// What takes the keys once everything is drawn.
    pub(super) keys_go_to: Option<Id>,
    /// The node whose fields have the keys.
    pub(super) inside: Option<N>,
    /// Where on the canvas the field that has the keys stood last, after its node.
    pub(super) keys_at: Option<(Rect, Rect)>,
    /// The entry whose name the caller draws a field in place of.
    pub(super) renaming: Option<(N, D)>,
    pub(super) asked: Vec<Asked<N>>,
    pub(super) entering: Option<N>,
    /// The node that was just picked, which is larger while it is.
    pub(super) grows: Option<N>,
    pub(super) find: Find,
}

/// How a node came out when it was drawn last.
#[derive(Clone)]
pub(super) struct NodeDrawn<D> {
    pub size: Vec2,
    pub parts: NodeParts<D>,
    /// How it came out when it was last drawn unpicked, which is how it stands most of the time.
    pub at_rest: Option<Box<NodeDrawn<D>>>,
}

/// What a node drew that wires and values are led to and from, by how it lies from the node's left
/// top corner.
#[derive(Clone)]
pub(super) struct NodeParts<D> {
    pub dots: Vec<DotDrawn<D>>,
    pub entries: Vec<EntryDrawn<D>>,
    pub places: Vec<(D, Rect)>,
}

impl<D> Default for NodeParts<D> {
    fn default() -> Self {
        NodeParts {
            dots: Vec::new(),
            entries: Vec::new(),
            places: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub(super) struct EntryDrawn<D> {
    pub key: D,
    pub row: Rect,
}

#[derive(Clone)]
pub(super) struct DotDrawn<D> {
    pub key: D,
    /// How far under the node's top it stands.
    pub down: f32,
    /// What of the node's height the row it stands beside takes.
    pub row: Rangef,
}

pub(super) enum Asked<N> {
    Tidy,
    Fit,
    /// To bring a node into view: to its middle, or no further than it takes.
    See(N, SeeBy),
    GoTo(N),
    Remove(Vec<N>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SeeBy {
    Middle,
    Least,
}

#[derive(Default)]
pub(super) struct Find {
    pub typed: String,
    pub at: usize,
    /// Whether its field stands open where there is no room for it to stand always.
    pub open: bool,
    pub wants_keys: bool,
}

impl<N, D> Default for DiagramView<N, D> {
    fn default() -> Self {
        DiagramView {
            zoom: DiagramZoom(1.0),
            corner: None,
            frame: Rect::ZERO,
            placed: TSTransform::IDENTITY,
            page: TSTransform::IDENTITY,
            layer: None,
            covered: Vec::new(),
            overview: None,
            overview_corner: None,
            drawn: HashMap::new(),
            held: None,
            over: None,
            pointed_wire: None,
            menu_on_wire: false,
            keys_go_to: None,
            inside: None,
            keys_at: None,
            renaming: None,
            asked: Vec::new(),
            entering: None,
            grows: None,
            find: Find::default(),
        }
    }
}

impl<N: DiagramKey, D: DiagramKey> DiagramView<N, D> {
    /// Has every node and wire arranged by rule: the next frame tells how.
    pub fn ask_to_tidy(&mut self) {
        self.asked.push(Asked::Tidy);
    }

    /// Brings the whole diagram into view.
    pub fn fit(&mut self) {
        self.asked.push(Asked::Fit);
    }

    /// Brings `node` into view and gives it the keys.
    pub fn go_to(&mut self, node: N) {
        self.asked.push(Asked::GoTo(node));
    }

    /// Brings `node` into view and gives the keys to the first of its fields.
    pub fn enter(&mut self, node: N) {
        self.asked.push(Asked::See(node.clone(), SeeBy::Least));
        self.entering = Some(node);
    }

    /// Brings `node` into view and leaves the keys where they are.
    pub fn show_node(&mut self, node: N) {
        self.asked.push(Asked::See(node, SeeBy::Least));
    }

    pub fn zoom(&self) -> DiagramZoom {
        self.zoom
    }

    /// The dot whose value is being dragged.
    pub fn handing(&self) -> Option<&DiagramDotOf<N, D>> {
        match &self.held {
            Some(Held::Value { from }) => Some(from),
            _ => None,
        }
    }

    /// The node the value being dragged is held over, which may show what of it takes the value.
    pub fn handed_over(&self) -> Option<&N> {
        self.handing().and(self.over.as_ref())
    }

    pub(super) fn go_home(&mut self) {
        self.corner = None;
    }

    pub(super) fn corner(&self) -> Pos2 {
        self.corner.unwrap_or(Pos2::ZERO)
    }

    pub(super) fn pan(&mut self, by: Vec2) {
        self.corner = Some(self.corner() + by);
    }

    pub(super) fn settle(&mut self, ui: &Ui, frame: Rect, bounds: &Rect) {
        let grew = frame.size() - self.frame.size();
        self.frame = frame;
        self.layer = Some(ui.layer_id());
        let corner = (self.corner).unwrap_or(bounds.min - HOME / self.zoom.0);
        let kept = Vec2::splat(KEPT_IN_VIEW / self.zoom.0).min(bounds.size());
        let (least, most) = (
            bounds.min + kept - frame.size() / self.zoom.0,
            bounds.max - kept,
        );
        self.corner = Some(corner.clamp(least.min(most), most.max(least)));
        self.see(self.now_fitting(*bounds, grew), SeeBy::Least);
        self.place(ui);
    }

    /// What of `bounds` a frame that `grew` has all the room for: the way it grew, the whole of
    /// them where they fit, and otherwise no more than is in view.
    fn now_fitting(&self, bounds: Rect, grew: Vec2) -> Rect {
        let room = self.room();
        let along = |axis: usize| {
            let fits = bounds.size()[axis] <= room.size()[axis];
            let of = if fits && grew[axis] > 0.0 {
                bounds
            } else {
                room
            };
            Rangef::new(of.min[axis], of.max[axis])
        };
        Rect::from_x_y_ranges(along(0), along(1))
    }

    /// What of the diagram lies clear of the frame's edges and its tools.
    fn room(&self) -> Rect {
        let zoom = self.zoom.0;
        Rect::from_min_max(
            self.corner() + Vec2::new(MARGIN, HOME.y) / zoom,
            self.corner() + (self.frame.size() - Vec2::splat(MARGIN)) / zoom,
        )
    }

    pub(super) fn center_on(&mut self, at: Pos2) {
        self.corner = Some(at - self.frame.size() / 2.0 / self.zoom.0);
    }

    /// Zooms to `zoom`, what lies `fixed` into the frame staying where it is.
    pub(super) fn zoom_to(&mut self, zoom: f32, fixed: Vec2) {
        let zoom = zoom.clamp(LEAST_ZOOM, MOST_ZOOM);
        let under = self.corner() + fixed / self.zoom.0;
        self.zoom = DiagramZoom(zoom);
        self.corner = Some(under - fixed / zoom);
    }

    pub(super) fn zoom_step(&mut self, larger: bool) {
        let now = self.zoom.0;
        let next = if larger {
            ZOOMS.into_iter().find(|zoom| *zoom > now + 0.005)
        } else {
            ZOOMS.into_iter().rfind(|zoom| *zoom < now - 0.005)
        };
        if let Some(next) = next {
            self.zoom_to(next, self.frame.size() / 2.0);
        }
    }

    pub(super) fn fit_to(&mut self, bounds: Rect) {
        let room = self.frame.size() - Vec2::new(2.0 * MARGIN, HOME.y + MARGIN);
        let share = room / bounds.size().max(Vec2::splat(1.0));
        self.zoom = DiagramZoom(share.min_elem().clamp(LEAST_ZOOM, 1.0));
        let left = (self.frame.size() - bounds.size() * self.zoom.0) / 2.0;
        let into = Vec2::new(left.x, HOME.y);
        self.corner = Some(bounds.min - into / self.zoom.0);
    }

    pub(super) fn see(&mut self, node: Rect, by: SeeBy) {
        let room = self.room();
        match by {
            SeeBy::Middle => self.center_on(node.center()),
            SeeBy::Least => {
                // Too far right or down is mended first, so a node larger than the view shows its
                // head.
                let over = (node.max - room.max).max(Vec2::ZERO);
                let under = (room.min + over - node.min).max(Vec2::ZERO);
                self.pan(over - under);
            }
        }
    }

    pub(super) fn place(&mut self, ui: &Ui) {
        let gui = ui.ctx();
        let page = gui.layer_transform_to_global(ui.layer_id());
        self.page = page.unwrap_or(TSTransform::IDENTITY);
        // Text is sharp only where its pixels fall on the screen's.
        let at = self.frame.min - self.corner().to_vec2() * self.zoom.0;
        let at = at.round_to_pixels(gui.pixels_per_point());
        self.placed = TSTransform::new(at.to_vec2(), self.zoom.0);
    }

    pub(super) fn canvas_to_page(&self) -> TSTransform {
        self.placed
    }

    pub(super) fn canvas_to_screen(&self) -> TSTransform {
        self.page * self.placed
    }

    pub(super) fn on_page(&self, screen: Pos2) -> Pos2 {
        self.page.inverse() * screen
    }

    pub(super) fn on_screen(&self, rect: Rect) -> Rect {
        self.page * rect
    }

    pub(super) fn on_canvas(&self, screen: Pos2) -> Pos2 {
        self.canvas_to_screen().inverse() * screen
    }

    /// Whether nothing floats over the canvas at `screen`: a menu, a tool, the overview.
    pub(super) fn open_at(&self, ui: &Ui, screen: Pos2) -> bool {
        let above = ui.ctx().layer_id_at(screen);
        let on_top = above.is_none_or(|layer| Some(layer) == self.layer);
        let at = self.on_page(screen);
        on_top && !self.covered.iter().any(|rect| rect.contains(at))
    }
}
