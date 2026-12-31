//! What the view draws over the viewport's picture: the area's edge, its modules as outlines on
//! the ground, where bodies walk, the height contours and every prop's footprint, each bent over the
//! terrain the way the picture shows it: the modules as lines the viewport draws in its picture, the
//! rest over it. Scatters and copies of saved groups, which can tile a
//! whole area, are outlined only when selected or hovered, and a module is named only when
//! hovered, on the map or in the scene tree.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use ui::egui;
use ui::ink;
use ui::theme;

use bevy::math::DVec3;
use bevy::tasks::futures::check_ready;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos, Rect};
use engine::core::units::{GroundCell, MeterSize, Meters};
use engine::core::work::{Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::{
    Area, AreaClimb, AreaModule, AreaModuleKind, Pictured, PropPlacement, PropSource, StoodObject,
};
use ui::egui::epaint::{Mesh, Tessellator};
use ui::egui::{Color32, Id, LayerId, Order, Pos2, Rect as ERect, Stroke as EStroke, Vec2};

use super::camera::{AreaCanvas, WorkedFloor};
use super::scene_map::{Bent, Footing, SceneMap};
use super::shapes::LineKind;
use super::show::ShowTick;
use super::sky_marks::SkyMarks;
use super::{AreaFrame, Picked, draw, handles, shapes};
use crate::app::Editor;
use crate::doc::{DocModule, HeldNode, SceneDoc};
use crate::forms;
use crate::pools::drop_in_background;
use crate::project::IdPaths;

const LABEL_GAP: f32 = 2.0;
const LABEL_SHIFTS: u32 = 3;
/// The side of the cells of the screen placed labels are filed by.
const LABEL_CELL: f32 = 64.0;
/// The size of a label's text, monospaced, so a label's size is known before it is laid out.
const LABEL_TEXT: f32 = 11.5;
/// The room the shortest label takes on the screen.
const LABEL_SPOT: Vec2 = Vec2::new(48.0, 20.0);

/// The edge of the area's ground, or a saved group's canvas with its size.
pub(super) fn overlay_bounds(painter: &egui::Painter, frame: &AreaFrame) {
    let canvas = &frame.canvas;
    let area = frame.area();
    let bounds = area.size.bounds();
    if matches!(frame.pictured, Pictured::Group(_)) {
        ui::paint::dashed_line(
            painter,
            &canvas.outline(bounds),
            EStroke::new(1.5, theme::DROP),
            6.0,
            4.0,
        );
        frame.labels.chip(
            canvas.rect(bounds).right_top() + Vec2::new(6.0, 18.0),
            format!("{} × {} canvas", area.size.width, area.size.height),
            theme::DROP,
        );
    } else {
        painter.add(egui::Shape::closed_line(
            canvas.outline(bounds),
            EStroke::new(1.0, Color32::from_gray(120)),
        ));
    }
}

/// The line round the ground bodies walk on, wherever the view comes close enough to tell it,
/// the stretches of it a climb joins tinted as one, ground too steep to climb hatched, with how
/// much too steep under the pointer, the safe zones, and each climb as a link between its ends.
pub(super) fn overlay_walk(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    let area = frame.area();
    // Dark on light, for the line to be told from any ground it runs over.
    let outline = [
        EStroke::new(4.0, ink::wash(ink::LIGHT, 0.7)),
        EStroke::new(2.0, theme::BLOCKED),
    ];
    let shown = editor
        .views
        .area
        .view_mut(view_key)
        .walk_outlines
        .shown(canvas);
    let mut joined = egui::Mesh::default();
    let tint = ink::wash(theme::ACCENT, 0.22);
    for square in shown.joined.iter().filter(|square| canvas.sees(**square)) {
        let first = joined.vertices.len() as u32;
        for corner in engine::core::geometry::corners(*square) {
            joined.colored_vertex(canvas.to_screen(corner), tint);
        }
        joined.add_triangle(first, first + 1, first + 2);
        joined.add_triangle(first, first + 2, first + 3);
    }
    painter.add(joined);
    let seen: Vec<[Pos2; 2]> = (shown.traces.iter())
        .flat_map(|traced| traced.outline.iter())
        .filter(|[from, to]| canvas.sees(Rect::from_points([*from, *to])))
        .map(|line| line.map(|at| canvas.to_screen(at)))
        .collect();
    for stroke in outline {
        for line in &seen {
            painter.line_segment(*line, stroke);
        }
    }
    let hatch = EStroke::new(1.5, ink::wash(theme::BLOCKED, 0.6));
    let mut under_pointer = None;
    for (cell, slope) in shown.traces.iter().flat_map(|traced| traced.steep.iter()) {
        let square = cell.bounds();
        if !canvas.sees(square) {
            continue;
        }
        let low = square.origin;
        let high = low + Offset::new(square.size.width, square.size.height);
        painter.line_segment([canvas.to_screen(low), canvas.to_screen(high)], hatch);
        if frame.pointer_ground.is_some_and(|at| square.contains(at)) {
            under_pointer = Some(slope.0 - area.max_slope.0);
        }
    }
    if let (Some(steeper), Some(at)) = (under_pointer, frame.pointer_ground) {
        frame.labels.chip(
            canvas.to_screen(at) + egui::Vec2::new(12.0, 14.0),
            format!(
                "{:.0}° steeper than the {:.0}° a body climbs",
                steeper, area.max_slope.0
            ),
            theme::BLOCKED,
        );
    }
    let seen = frame.seen_ground();
    for ground in area.safe_grounds(seen) {
        painter.add(egui::Shape::closed_line(
            canvas.closed(&ground.outline),
            EStroke::new(2.0, Color32::from_rgba_unmultiplied(80, 120, 220, 160)),
        ));
    }
    let link = EStroke::new(2.0, ink::wash(theme::ACCENT, 0.85));
    for (_, climb) in area.parts.near::<AreaClimb>(seen) {
        if !canvas.sees(climb.bounds) {
            continue;
        }
        let ends = [climb.line.foot, climb.line.top]
            .map(|end| canvas.point_at(DVec3::new(end.at.x, end.height.0, end.at.y)));
        painter.line_segment(ends, link);
        for (from, to) in [(ends[0], ends[1]), (ends[1], ends[0])] {
            arrowhead(painter, from, to, link);
        }
    }
}

/// An arrowhead at `to` on the line from `from`.
fn arrowhead(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: EStroke) {
    let along = (to - from).normalized();
    if !along.is_finite() {
        return;
    }
    let across = along.rot90();
    let back = to - along * ARROW_PIXELS;
    painter.line_segment([to, back + across * ARROW_PIXELS * 0.5], stroke);
    painter.line_segment([to, back - across * ARROW_PIXELS * 0.5], stroke);
}

/// How long an arrowhead's sides are on the screen.
const ARROW_PIXELS: f32 = 8.0;

/// Draws which way the liquid the view shows runs and how fast: an arrow down its fall at each
/// point of a grid over the tiles it sees, longer the faster it runs, and under the pointer how
/// fast it runs there. A liquid lying still has none.
pub(super) fn overlay_flow(painter: &egui::Painter, frame: &AreaFrame) {
    let canvas = &frame.canvas;
    let area = frame.area();
    let size = area.ground_size();
    let tiles = canvas.seen_tiles(size, |_, across| across <= FLOW_TILE_PIXELS);
    let ink = ink::wash(theme::DROP, 0.9);
    let stroke = EStroke::new(1.5, ink);
    for key in tiles {
        let rect = key.rect(size);
        let step = rect.size.width / f64::from(FLOW_ARROWS);
        for column in 0..FLOW_ARROWS {
            for row in 0..FLOW_ARROWS {
                let at = rect.origin
                    + Offset::new(
                        (f64::from(column) + 0.5) * step,
                        (f64::from(row) + 0.5) * step,
                    );
                let Some(flow) = area.at_hand().flow_at(&frame.content, at) else {
                    continue;
                };
                let speed = flow.length();
                let reach = step * 0.8 * speed / (speed + 1.0);
                let tail = at - flow * (reach / (2.0 * speed));
                let head = at + flow * (reach / (2.0 * speed));
                let (from, to) = (canvas.to_screen(tail), canvas.to_screen(head));
                painter.line_segment([from, to], stroke);
                arrowhead(painter, from, to, stroke);
            }
        }
    }
    let Some(pointer) = frame.pointer_ground else {
        return;
    };
    if area.at_hand().lying_at(pointer).is_none() {
        return;
    }
    let said = match area.at_hand().flow_at(&frame.content, pointer) {
        Some(flow) => format!("runs {:.1} m a second", flow.length()),
        None => "lies still".to_owned(),
    };
    if let Some(screen) = frame.pointer {
        frame
            .labels
            .chip(screen + Vec2::new(14.0, -10.0), said, ink);
    }
}

/// How many pixels across a tile shows at most before its arrows are drawn, and how many arrows
/// a side of it holds.
const FLOW_TILE_PIXELS: f32 = 320.0;
const FLOW_ARROWS: u32 = 8;

/// Lines where the ground crosses each whole metre of height, every fifth one stronger, and where
/// the bed under liquid drops to each depth traced.
pub(super) fn overlay_contours(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    let shown = editor.views.area.view_mut(view_key).contours.shown(canvas);
    let deep = Color32::from_rgba_unmultiplied(120, 190, 255, 170);
    for contours in &shown {
        for contour in &contours.depths {
            draw_contour(painter, canvas, contour, deep);
            if let Some([from, _]) = contour.segments.first() {
                frame.labels.chip(
                    canvas.to_screen(*from),
                    format!("{} m deep", contour.level.0),
                    deep,
                );
            }
        }
        for contour in &contours.heights {
            let color = if contour.major {
                Color32::from_rgba_unmultiplied(255, 255, 255, 150)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 70)
            };
            draw_contour(painter, canvas, contour, color);
            if contour.major
                && let Some([from, _]) = contour.segments.first()
            {
                frame.labels.chip(
                    canvas.to_screen(*from),
                    format!("{:+} m", contour.level.0),
                    Color32::from_gray(200),
                );
            }
        }
    }
}

fn draw_contour(
    painter: &egui::Painter,
    canvas: &super::camera::AreaCanvas,
    contour: &super::contours::Contour,
    color: Color32,
) {
    for [from, to] in &contour.segments {
        if !canvas.sees(Rect::from_points([*from, *to])) {
            continue;
        }
        painter.line_segment(
            [canvas.to_screen(*from), canvas.to_screen(*to)],
            EStroke::new(1.0, color),
        );
    }
}

/// Every prop the area stands, those its objects stand as too, and the scattered ones wherever
/// the view comes close enough to tell them apart, as its footprint and the outline walkers
/// keep clear of.
pub(super) fn overlay_footprints(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let work = editor.work.clone();
    let outlines = &mut editor.views.area.view_mut(view_key).outlines;
    let sight = outlines.sees(Sight::of(painter, frame));
    let laid_for = (sight, SameContent(frame.content.clone()));
    (outlines.footprints).show((&work, painter), frame, laid_for, |laid| {
        lay_footprints(laid, frame);
    });
}

fn lay_footprints(laid: &mut MarksLaid, frame: &AreaFrame) {
    let color = ink::wash(module_color(AreaModuleKind::Thing), 0.6);
    let area = frame.area();
    let size = area.ground_size();
    let seen = (frame.canvas).seen_tiles(size, |_, across| across < STREWN_TILE_PIXELS);
    let scattered: Vec<&PropPlacement> = (seen.iter())
        .filter(|key| key.level == 0)
        .flat_map(|key| area.strewn_within(key.rect(size)))
        .map(|(_, placed)| placed)
        .collect();
    // One lying across two of the tiles is found on both.
    let mut placed: BTreeMap<_, &PropPlacement> = BTreeMap::new();
    let mut objects: BTreeMap<_, &PropPlacement> = BTreeMap::new();
    for ground in seen.iter().map(|key| key.rect(size)) {
        let near = area.parts.near::<PropSource>(ground).into_iter();
        placed.extend(near.filter_map(|(by, source)| Some((by, source.placed()?))));
        let near = area.parts.near::<StoodObject>(ground).into_iter();
        objects.extend(near.map(|(by, object)| (by, &object.placed)));
    }
    for prop in placed
        .into_values()
        .chain(objects.into_values())
        .chain(scattered.iter().copied())
    {
        let def = prop.prop.get(&frame.content);
        let ground = def
            .footprint
            .bounds(prop.at, prop.yaw, prop.scale)
            .unwrap_or_else(|| shapes::cell_rect(prop.at));
        let Some((at, across)) = frame.canvas.glance(ground) else {
            continue;
        };
        if !frame.canvas.shows(at, across) {
            continue;
        }
        if !shapes::shows_shape(across) {
            (laid.dots).add(laid.mesh, at, color, laid.pixels_per_point);
            continue;
        }
        shapes::draw_footprint(
            &laid.painter,
            &frame.canvas,
            &def.footprint,
            prop.at,
            prop.yaw,
            prop.scale,
            EStroke::new(1.0, color),
        );
    }
}

/// How many pixels across a tile of the finest ground shows at the least for the props scattered
/// over it to be drawn: on a tile any smaller, each would be lost in the pixel it falls on.
const STREWN_TILE_PIXELS: f32 = 64.0;

/// The colour `module` is outlined in.
pub(crate) fn color_of(module: &AreaModule) -> Color32 {
    module_color(module.kind())
}

pub(crate) fn module_color(kind: AreaModuleKind) -> Color32 {
    match kind {
        AreaModuleKind::Thing => Color32::from_rgb(140, 220, 140),
        AreaModuleKind::Group => Color32::from_rgb(90, 220, 220),
        AreaModuleKind::Life => Color32::from_rgb(255, 120, 120),
        AreaModuleKind::Place => Color32::from_rgb(0, 220, 240),
        AreaModuleKind::Building => Color32::from_rgb(220, 170, 120),
        AreaModuleKind::Floor => Color32::from_rgb(190, 190, 170),
        AreaModuleKind::Wall => Color32::from_rgb(170, 150, 140),
        AreaModuleKind::Way => Color32::from_rgb(210, 190, 140),
    }
}

/// Lines along the ground the viewport draws in its picture, numbered so it lays them again only when
/// they change: from wherever they are looked at they cost a frame nothing.
#[derive(Clone, Default)]
pub struct GroundLines {
    pub revision: u64,
    pub runs: Arc<[GroundLine]>,
}

impl GroundLines {
    fn new(runs: Vec<GroundLine>) -> GroundLines {
        static REVISION: AtomicU64 = AtomicU64::new(1);
        GroundLines {
            revision: REVISION.fetch_add(1, Ordering::Relaxed),
            runs: runs.into(),
        }
    }
}

/// A set of outlines the viewport draws in its picture: around what stands of the modules `standing`,
/// wherever the picture shows it, in `color`, and along the ground.
#[derive(Clone, Default)]
pub struct OutlineSet {
    pub standing: Arc<[HeldNode]>,
    pub color: Color32,
    pub lines: GroundLines,
}

/// What the view draws of its scene's modules, each part kept until what it was laid for is another:
/// the outlines the viewport draws in its picture, the scene's as the view holds it and those of the
/// modules hovered where the scene's leave them out, kept apart so hovering lays only its own, and the
/// shapes of those the map marks unasked; and what is drawn over the picture: the dots of those too
/// far off for a shape, and the marks of those the sky shown takes away and of those the view holds.
#[derive(Default)]
pub struct Outlines {
    seen_from: Option<Arc<Sight>>,
    scene: LaidSet,
    hovered: LaidSet,
    unasked: LaidMarks<(Same<Sight>, bool)>,
    shapes: ShapesInSight,
    away: LaidMarks<(Same<Sight>, Same<SkyMarks>, bool)>,
    held: LaidMarks<(Same<Sight>, Asked)>,
    footprints: LaidMarks<(Same<Sight>, SameContent)>,
}

impl Outlines {
    /// Both sets, the scene's first.
    pub fn sets(&self) -> [OutlineSet; 2] {
        [&self.scene, &self.hovered].map(|laid| laid.set.clone())
    }

    /// The shapes of the modules the map marks unasked.
    pub fn shapes(&self) -> GroundLines {
        self.shapes.lines.clone()
    }

    /// Takes in that the view sees `now`: the same sight for as long as it does. What it saw before
    /// may be the last to hold a whole area, which no frame lets go of.
    fn sees(&mut self, now: Sight) -> Same<Sight> {
        if let Some(seen) = self.seen_from.as_ref().filter(|seen| ***seen == now) {
            return Same(seen.clone());
        }
        let now = Arc::new(now);
        let before = self.seen_from.replace(now.clone());
        if let Some(before) = before.filter(|before| {
            !Arc::ptr_eq(&before.map, &now.map)
                || !Arc::ptr_eq(before.canvas.area(), now.canvas.area())
        }) {
            drop_in_background(before);
        }
        Same(now)
    }
}

/// What the map shows and from where: marks laid for it lie where the same sight shows them.
struct Sight {
    map: Arc<SceneMap>,
    canvas: AreaCanvas,
    /// The ground the canvas shows things standing on.
    ground: Rect<Meters>,
    clip: ERect,
    pixels_per_point: f32,
}

impl PartialEq for Sight {
    fn eq(&self, other: &Sight) -> bool {
        Arc::ptr_eq(&self.map, &other.map)
            && self.canvas == other.canvas
            && self.ground == other.ground
            && self.clip == other.clip
            && self.pixels_per_point == other.pixels_per_point
    }
}

impl Sight {
    fn of(painter: &egui::Painter, frame: &AreaFrame) -> Sight {
        Sight {
            map: frame.map.clone(),
            canvas: frame.canvas.clone(),
            ground: frame.drawn_ground(),
            clip: painter.clip_rect(),
            pixels_per_point: frame.pixels_per_point,
        }
    }
}

/// A value that is another only where it is held apart.
struct Same<T>(Arc<T>);

impl<T> PartialEq for Same<T> {
    fn eq(&self, other: &Same<T>) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Clone for Same<T> {
    fn clone(&self) -> Same<T> {
        Same(self.0.clone())
    }
}

/// The content of a load, another once another load made it.
struct SameContent(Content);

impl PartialEq for SameContent {
    fn eq(&self, SameContent(other): &SameContent) -> bool {
        self.0.is(other)
    }
}

/// Which modules of the scene the view asks for: those selected, and the one hovered on the map and
/// the row of the scene tree hovered.
#[derive(Clone, PartialEq)]
struct Asked {
    /// Which making of the snapshot they are of.
    made: u64,
    picked: Same<Picked>,
    pointed: Option<String>,
    row: Option<String>,
    /// Whether everything is outlined, rather than only what is selected or hovered.
    everything: bool,
}

impl Asked {
    fn held(&self, module: DocModule) -> Held {
        let pointer = module.pointer;
        Held {
            selected: self.picked.0.ids.contains(&module.id),
            hovered: self.pointed.as_deref() == Some(pointer)
                || (self.row.as_deref()).is_some_and(|row| holds(row, pointer)),
            part: self.picked.0.parts.contains(pointer),
        }
    }

    /// The modules selected, in tree order.
    fn selected<'a>(&'a self, doc: &'a SceneDoc) -> impl Iterator<Item = DocModule<'a>> {
        (self.picked.0.modules.iter()).filter_map(|pointer| doc.module_at(pointer))
    }

    /// The modules hovered on the map or under the scene tree's row, "" the whole scene: of a row's,
    /// those in sight, as the rest show nothing of being hovered.
    fn hovered<'a>(&self, frame: &'a AreaFrame) -> Vec<DocModule<'a>> {
        let doc = &frame.doc;
        let mut hovered: Vec<DocModule> = (self.pointed.iter())
            .filter_map(|pointer| doc.module_at(pointer))
            .collect();
        let drawn = frame.drawn_ground();
        if let Some(module) = self.row.as_ref().and_then(|row| doc.module_at(row)) {
            let room = frame.bounds_of(module);
            let room = room.filter(|room| room.intersects(&drawn));
            let seen = frame.told_in_sight(room.map(|room| (module.id, room)).into_iter());
            hovered.extend(seen.first().map(|_| module));
        } else if let Some(row) = &self.row {
            let within = frame.map.within(drawn);
            let seen = frame.told_in_sight(within.map(|(id, mark)| (id, mark.footing.bounds)));
            let seen = seen.into_iter().filter_map(|id| frame.here(id));
            hovered.extend(seen.filter(|module| holds(row, module.pointer)));
        }
        in_tree_order(doc, hovered)
    }
}

fn in_tree_order<'a>(doc: &'a SceneDoc, modules: Vec<DocModule<'a>>) -> Vec<DocModule<'a>> {
    let mut ids = doc.in_order(modules.into_iter().map(|module| module.id));
    ids.dedup();
    (ids.into_iter())
        .filter_map(|id| doc.doc_module(id))
        .collect()
}

/// Marks laid once and drawn again as they lie on every frame, until what they are laid for is
/// another or the ground they lie on comes to hand to its finest.
struct LaidMarks<For> {
    laid_for: Option<For>,
    settled: bool,
    mesh: Arc<Mesh>,
    /// The mesh of the marks before, laid in again once the last frame that drew it is.
    before: Arc<Mesh>,
    dots: shapes::Dots,
    labels: Vec<AreaLabel>,
    bending: Option<WorkTask<()>>,
}

impl<For> Default for LaidMarks<For> {
    fn default() -> LaidMarks<For> {
        LaidMarks {
            laid_for: None,
            settled: false,
            mesh: Arc::default(),
            before: Arc::default(),
            dots: shapes::Dots::default(),
            labels: Vec::new(),
            bending: None,
        }
    }
}

impl<For: PartialEq> LaidMarks<For> {
    fn show(
        &mut self,
        (work, painter): (&Work, &egui::Painter),
        frame: &AreaFrame,
        laid_for: For,
        lay: impl FnOnce(&mut MarksLaid),
    ) {
        if self.bending.as_mut().and_then(check_ready).is_some() {
            self.bending = None;
        }
        let waits = self.bending.is_some();
        if (!self.settled && !waits) || self.laid_for.as_ref() != Some(&laid_for) {
            let mut unbent = Vec::new();
            let is_known = frame.canvas.settled(|| {
                unbent = self.lay(painter, frame.pixels_per_point, lay);
            });
            self.settled = is_known && unbent.is_empty();
            self.laid_for = Some(laid_for);
            if !unbent.is_empty() && !waits {
                self.bending = Some(bend(work, frame.picture.area.clone(), unbent));
            }
        }
        if !self.mesh.is_empty() {
            painter.add(self.mesh.clone());
        }
        frame.labels.again(&self.labels);
    }

    /// Lays the marks anew: those of them yet to be bent over the ground as it is.
    fn lay(
        &mut self,
        painter: &egui::Painter,
        pixels_per_point: f32,
        lay: impl FnOnce(&mut MarksLaid),
    ) -> Vec<Arc<Footing>> {
        std::mem::swap(&mut self.mesh, &mut self.before);
        if Arc::get_mut(&mut self.mesh).is_none() {
            self.mesh = Arc::default();
        }
        let mesh = Arc::get_mut(&mut self.mesh).expect("a mesh just made is held once");
        // `Mesh::clear` lets go of the room the vertices took.
        mesh.vertices.clear();
        mesh.indices.clear();
        self.dots.clear();
        let layer = LayerId::new(Order::Background, Id::new("marks being laid"));
        let mut laid = MarksLaid {
            painter: painter.clone().with_layer_id(layer),
            mesh,
            dots: &mut self.dots,
            labels: AreaLabels::default(),
            pixels_per_point,
            unbent: Vec::new(),
        };
        lay(&mut laid);
        let unbent = laid.unbent;
        self.labels = laid.labels.labels.take();
        let ctx = painter.ctx();
        let drawn = ctx.graphics_mut(|layers| std::mem::take(layers.entry(layer)));
        let mut tessellator = Tessellator::new(
            pixels_per_point,
            ctx.tessellation_options(|options| *options),
            [1, 1],
            Vec::new(),
        );
        tessellator.set_clip_rect(painter.clip_rect());
        for shape in drawn.all_entries() {
            tessellator.tessellate_shape(shape.shape.clone(), mesh);
        }
        unbent
    }
}

/// Marks being laid: shapes through the painter, and dots.
struct MarksLaid<'a> {
    painter: egui::Painter,
    mesh: &'a mut Mesh,
    dots: &'a mut shapes::Dots,
    labels: AreaLabels,
    pixels_per_point: f32,
    unbent: Vec<Arc<Footing>>,
}

impl MarksLaid<'_> {
    /// Marks what stands on `footing` by its shape, or by a dot where it shows too small for one.
    fn mark(
        &mut self,
        canvas: &AreaCanvas,
        footing: &Footing,
        (at, across): (Pos2, f32),
        stroke: EStroke,
    ) {
        if shapes::shows_shape(across) {
            draw_shape(&self.painter, canvas, &footing.over(canvas.area()), stroke);
        } else {
            self.dot(at, stroke.color);
        }
    }

    fn dot(&mut self, at: Pos2, color: Color32) {
        (self.dots).add(self.mesh, at, color, self.pixels_per_point);
    }
}

/// Bends `unbent` over the terrain of `area` beside the frames.
fn bend(work: &Work, area: Arc<Area>, unbent: Vec<Arc<Footing>>) -> WorkTask<()> {
    let bent = off_frame(move |off| unbent.iter().for_each(|footing| footing.bend(&area, off)));
    work.spawn(&OUTLINING, bent)
}

/// A set of outlines as last laid, for what it was laid for. A line shows from the first frame on:
/// bent over the ground as the map brings it, or over what of the ground is at hand until a job
/// beside the frames has bent it.
#[derive(Default)]
struct LaidSet {
    laid_for: Option<(Same<Sight>, Asked)>,
    /// Whether what is in sight was told by the ground as it lies to its finest.
    settled: bool,
    picked: PickedOutlines,
    set: OutlineSet,
    /// Whether a line of it is yet to be bent over the ground as it is.
    waits: bool,
    bending: Option<WorkTask<()>>,
}

impl LaidSet {
    fn lay(
        &mut self,
        work: &Work,
        frame: &AreaFrame,
        laid_for: (Same<Sight>, Asked),
        pick: impl FnOnce() -> PickedOutlines,
    ) {
        let area = &frame.picture.area;
        let bent = self.bending.as_mut().and_then(check_ready).is_some();
        if bent {
            self.bending = None;
        }
        let mut changed = bent;
        if !self.settled || self.laid_for.as_ref() != Some(&laid_for) {
            self.settled = frame.canvas.settled(|| {
                let picked = pick();
                changed |= picked != self.picked;
                self.picked = picked;
            });
            self.laid_for = Some(laid_for);
        }
        if changed {
            (self.set, self.waits) = self.picked.laid(area);
        }
        if self.waits && self.bending.is_none() {
            self.bending = Some(self.picked.bend(work, area.clone()));
        }
    }
}

/// The modules a set outlines, as the view holds them.
#[derive(Default, PartialEq)]
struct PickedOutlines {
    /// The floor worked on, which the lines over it are lifted onto.
    floor: Option<WorkedFloor>,
    standing: Vec<HeldNode>,
    color: Color32,
    outlined: Vec<Outlined>,
}

struct Outlined {
    footing: Arc<Footing>,
    color: Color32,
    bold: bool,
}

impl PartialEq for Outlined {
    fn eq(&self, other: &Outlined) -> bool {
        Arc::ptr_eq(&self.footing, &other.footing)
            && self.color == other.color
            && self.bold == other.bold
    }
}

impl PickedOutlines {
    /// The set of their lines over `area`, and whether any is yet to be bent over its ground as it is.
    fn laid(&self, area: &Area) -> (OutlineSet, bool) {
        let mut runs = Vec::new();
        for outlined in &self.outlined {
            let bent = outlined.footing.over(area);
            runs.extend(bent.outlines.iter().map(|points| GroundLine {
                points: on_floor(self.floor.as_ref(), points),
                color: outlined.color,
                drawn: if outlined.bold {
                    LineDrawn::Bold
                } else {
                    LineDrawn::Thin
                },
            }));
        }
        let set = OutlineSet {
            standing: self.standing.clone().into(),
            color: self.color,
            lines: GroundLines::new(runs),
        };
        let waits = (self.outlined.iter()).any(|outlined| outlined.footing.bent().is_none());
        (set, waits)
    }

    fn bend(&self, work: &Work, area: Arc<Area>) -> WorkTask<()> {
        let unbent: Vec<Arc<Footing>> = (self.outlined.iter())
            .map(|outlined| &outlined.footing)
            .filter(|footing| footing.bent().is_none())
            .cloned()
            .collect();
        bend(work, area, unbent)
    }
}

/// `points`, those over the `floor` worked on lifted onto it.
fn on_floor(floor: Option<&WorkedFloor>, points: &Arc<[DVec3]>) -> Arc<[DVec3]> {
    let Some(floor) = floor else {
        return points.clone();
    };
    (points.iter())
        .map(|&at| {
            if floor.holds(Pos::new(at.x, at.z)) {
                at.with_y(floor.height.0)
            } else {
                at
            }
        })
        .collect()
}

/// One line over the ground.
pub struct GroundLine {
    pub points: Arc<[DVec3]>,
    pub color: Color32,
    pub drawn: LineDrawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineDrawn {
    Thin,
    Bold,
    Dashed,
}

/// The modules the map marks unasked that show by their shape from where the view looks, and the lines
/// of those: the same while it looks from elsewhere at the same ones.
#[derive(Default)]
struct ShapesInSight {
    floor: Option<WorkedFloor>,
    shaped: Vec<ShapedMark>,
    lines: GroundLines,
}

struct ShapedMark {
    bent: Arc<Bent>,
    color: Color32,
}

impl PartialEq for ShapedMark {
    fn eq(&self, other: &ShapedMark) -> bool {
        Arc::ptr_eq(&self.bent, &other.bent) && self.color == other.color
    }
}

impl ShapesInSight {
    fn see(&mut self, shaped: Vec<ShapedMark>, floor: Option<&WorkedFloor>) {
        if self.shaped == shaped && self.floor.as_ref() == floor {
            return;
        }
        let lines = shaped.iter().flat_map(|mark| {
            (mark.bent.shape.iter()).map(|(points, kind)| GroundLine {
                points: on_floor(floor, points),
                color: kind.inked(mark.color),
                drawn: match kind {
                    LineKind::Open | LineKind::Closed => LineDrawn::Thin,
                    LineKind::Dashed(_) => LineDrawn::Dashed,
                },
            })
        });
        self.lines = GroundLines::new(lines.collect());
        self.floor = floor.cloned();
        self.shaped = shaped;
    }
}

/// How the view holds a module: selected, hovered on the map or in the scene tree, or one of the
/// parts the selection names.
struct Held {
    selected: bool,
    hovered: bool,
    part: bool,
}

static OUTLINING: WorkKind = WorkKind::new("Outlining modules", WorkStep::Drawing);

/// Outlines each module that is away under the sky the view is shown under where it will be,
/// so it can still be found, picked and moved.
fn lay_away(laid: &MarksLaid, frame: &AreaFrame, marks: &SkyMarks) {
    let following = frame.map.following_sky(frame.drawn_ground());
    for id in following {
        let Some((module, mark)) = frame.here(id).zip(frame.map.mark(id)) else {
            continue;
        };
        let is_away = || (marks.following(module.pointer)).is_some_and(|following| following.away);
        if !frame.map.shows(id) || !is_away() {
            continue;
        }
        let room = mark.footing.bounds.inflate(0.4, 0.4);
        if !frame.canvas.sees(room) {
            continue;
        }
        ui::paint::dashed_line(
            &laid.painter,
            &frame.canvas.outline(room),
            EStroke::new(1.0, theme::MUTED),
            4.0,
            3.0,
        );
    }
}

/// Every module of the view's scene shown on the map: those outlined on the ground as lines the
/// viewport draws, laid again only when what is outlined changes, the rest drawn over the picture,
/// and each hovered module, on the map or in the scene tree, named.
pub(super) fn overlay_modules(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    let picked = frame.picked(&frame.selected(editor));
    let marks = super::sky_marks(editor, frame);
    let view = editor.views.area.view(view_key);
    let row = view.hovered_row().map(str::to_owned);
    let everything = view.show.contains(&ShowTick::Outlines);
    if let Some((bounds, label)) = &picked.folder {
        ui::paint::dashed_line(
            painter,
            &canvas.outline(bounds.inflate(0.2, 0.2)),
            EStroke::new(1.5, theme::ACCENT),
            6.0,
            4.0,
        );
        if row.as_ref().is_some_and(|row| picked.parts.contains(row)) {
            frame.labels.chip(
                canvas.rect(*bounds).min + Vec2::new(0.0, -4.0),
                label.as_str(),
                theme::ACCENT,
            );
        }
    }
    let pointed = if view.draws() {
        None
    } else {
        frame.hit_pointer()
    };
    let asked = Asked {
        made: frame.made,
        picked: Same(picked),
        pointed,
        row,
        everything,
    };
    let work = editor.work.clone();
    let outlines = &mut editor.views.area.view_mut(view_key).outlines;
    let sight = outlines.sees(Sight::of(painter, frame));
    let laid_for = (sight.clone(), asked.clone());
    (outlines.scene).lay(&work, frame, laid_for.clone(), || {
        scene_outlines(frame, &asked)
    });
    (outlines.hovered).lay(&work, frame, laid_for.clone(), || {
        hovered_outlines(frame, &asked)
    });
    let by = (&work, painter);
    let shapes = &mut outlines.shapes;
    (outlines.unasked).show(by, frame, (sight.clone(), everything), |laid| {
        let shaped = if everything {
            lay_unasked(laid, frame)
        } else {
            Vec::new()
        };
        shapes.see(shaped, canvas.floor());
    });
    let away_for = (sight, Same(marks.clone()), everything);
    (outlines.away).show(by, frame, away_for, |laid| {
        if everything {
            lay_away(laid, frame, &marks);
        }
    });
    (outlines.held).show(by, frame, laid_for, |laid| lay_held(laid, frame, &asked));
}

/// Marks every module the map shows though nothing asks for it, as the picture has it: gives those that
/// show by their shape, which the viewport draws.
fn lay_unasked(laid: &mut MarksLaid, frame: &AreaFrame) -> Vec<ShapedMark> {
    let mut shaped = Vec::new();
    let (map, canvas) = (&frame.map, &frame.canvas);
    for id in map.drawn_unasked(frame.drawn_ground()) {
        let Some((module, mark)) = map.doc().module(id).zip(map.mark(id)) else {
            continue;
        };
        let Some(glance) = mark.footing.glance(canvas) else {
            continue;
        };
        let (at, across) = glance;
        let color = washed(module, false);
        let Some(bent) = mark.footing.bent() else {
            laid.unbent.push(mark.footing.clone());
            // Until its shape is bent it is a dot, which reads the ground at one point alone.
            laid.dot(at, color);
            continue;
        };
        if shapes::shows_shape(across) {
            draw_bulb(&laid.painter, canvas, bent, EStroke::new(1.0, color));
            shaped.push(ShapedMark {
                bent: bent.clone(),
                color,
            });
        } else {
            laid.dot(at, color);
        }
    }
    shaped
}

/// Marks every module the view asks for as it holds it, one that the picture doesn't show yet among
/// them, and names those hovered.
fn lay_held(laid: &mut MarksLaid, frame: &AreaFrame, asked: &Asked) {
    let canvas = &frame.canvas;
    let mut modules = asked.hovered(frame);
    modules.extend(asked.selected(&frame.doc));
    for node in in_tree_order(&frame.doc, modules) {
        let Some(footing) = frame.footing(node).filter(|_| frame.shown(node)) else {
            continue;
        };
        let module = node.module;
        let held = asked.held(node);
        let on_ground = outlined_on_ground(&frame.content, &frame.reader, module);
        if on_ground && !held.hovered && !held.part {
            continue;
        }
        let Some(glance) = footing.glance(canvas) else {
            continue;
        };
        if !loads(&frame.content, &frame.reader, module) {
            ui::paint::dashed_line(
                &laid.painter,
                &canvas.outline(footing.bounds),
                EStroke::new(1.5, theme::DANGER),
                5.0,
                3.0,
            );
            laid.labels.chip(
                footing.screen_box(canvas).min + Vec2::new(0.0, -4.0),
                format!("{} doesn't load", frame.label(module)),
                theme::DANGER,
            );
            continue;
        }
        let color = washed(module, held.selected);
        let is_marked = || {
            let mark = frame.mark_of(node);
            asked.everything && shown_unasked(module) && mark.is_some() && frame.shown(node)
        };
        if !on_ground && (held.selected || !is_marked()) {
            let width = if held.selected { 2.0 } else { 1.0 };
            laid.mark(canvas, &footing, glance, EStroke::new(width, color));
        }
        // What is selected bears its name over its box already.
        let tagged = held.selected && handles::tags(asked.picked.0.modules.len());
        if held.hovered && !tagged {
            let anchor = footing.screen_box(canvas).min + Vec2::new(0.0, -4.0);
            let label = || frame.label(module);
            if asked.pointed.as_deref() == Some(node.pointer) {
                laid.labels.chip(anchor, label(), color);
            } else {
                laid.labels.aside(anchor, label, color);
            }
        }
    }
}

/// Whether the tree row `row` holds the module at `pointer`: the module's own row, or a folder
/// above it, "" the whole scene.
fn holds(row: &str, pointer: &str) -> bool {
    pointer
        .strip_prefix(row)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether a module shows on the map when nothing asks for it: a place with a scatter or a
/// copy of a saved group, which can tile a whole area, only when selected or hovered.
pub(super) fn shown_unasked(module: &AreaModule) -> bool {
    !scatters(module) && !matches!(module, AreaModule::Group(_))
}

/// Whether a module is outlined on the ground, as lines the viewport draws: every module with an
/// outline of its own or shaped as the rectangle it takes, rather than as a point, a circle or a footprint.
pub(super) fn outlined_on_ground(
    content: &Content,
    ids: &impl IdPaths,
    module: &AreaModule,
) -> bool {
    match module {
        AreaModule::Group(_) => loads(content, ids, module),
        AreaModule::Life(life) => !life.outline.is_empty(),
        AreaModule::Place(place) => place.scatter.is_some() || place.fog.is_some(),
        AreaModule::Thing(_)
        | AreaModule::Building(_)
        | AreaModule::Floor(_)
        | AreaModule::Wall(_)
        | AreaModule::Way(_) => false,
    }
}

/// Whether a module loads: a copy of a saved group whose group does; every other module.
fn loads(content: &Content, ids: &impl IdPaths, module: &AreaModule) -> bool {
    match module {
        AreaModule::Group(placement) => draw::loaded(content, ids, placement.based_on).is_some(),
        _ => true,
    }
}

/// The outlines of the scene as the view holds it: of what is selected and, where everything is
/// outlined, of every module in sight the map outlines unasked, as the picture has it.
fn scene_outlines(frame: &AreaFrame, asked: &Asked) -> PickedOutlines {
    let mut picked = PickedOutlines::on(frame, module_color(AreaModuleKind::Thing));
    let selected: Vec<DocModule> = asked.selected(&frame.doc).collect();
    for &node in &selected {
        picked.add(frame, node, true);
    }
    let bold: HashSet<*const Footing> = (picked.outlined.iter())
        .map(|outlined| Arc::as_ptr(&outlined.footing))
        .collect();
    if !asked.everything {
        return picked;
    }
    let map = &frame.map;
    let outlined = map.outlined_unasked(frame.drawn_ground());
    for id in frame.told_in_sight(outlined) {
        let Some((module, mark)) = map.doc().module(id).zip(map.mark(id)) else {
            continue;
        };
        if !bold.contains(&Arc::as_ptr(&mark.footing)) {
            picked.outlined.push(Outlined {
                footing: mark.footing.clone(),
                color: washed(module, false),
                bold: false,
            });
        }
    }
    picked
}

/// The outlines of what is hovered and not selected.
fn hovered_outlines(frame: &AreaFrame, asked: &Asked) -> PickedOutlines {
    let mut picked = PickedOutlines::on(frame, HOVERED_OUTLINE);
    for node in asked.hovered(frame) {
        if !asked.held(node).selected {
            picked.add(frame, node, false);
        }
    }
    picked
}

impl PickedOutlines {
    fn on(frame: &AreaFrame, color: Color32) -> PickedOutlines {
        PickedOutlines {
            floor: frame.canvas.floor().cloned(),
            standing: Vec::new(),
            color,
            outlined: Vec::new(),
        }
    }

    /// Takes in `node`, which the view asks for: what stands of it where it stands props, and on the
    /// ground where it shows as a line there.
    fn add(&mut self, frame: &AreaFrame, node: DocModule, bold: bool) {
        if !frame.shown(node) {
            return;
        }
        let module = node.module;
        if stands_props(module) {
            self.standing.push(frame.held(node.pointer));
        }
        if outlined_on_ground(&frame.content, &frame.reader, module)
            && let Some(footing) = frame.footing(node)
        {
            self.outlined.push(Outlined {
                footing,
                color: washed(module, bold),
                bold,
            });
        }
    }
}

/// The colour `module` is marked in, stronger where it is `selected`.
fn washed(module: &AreaModule, selected: bool) -> Color32 {
    ink::wash(color_of(module), if selected { 1.0 } else { 0.67 })
}

/// Whether a module stands props the picture shows: a thing, a place with a scatter, or a copy of a
/// saved group.
fn stands_props(module: &AreaModule) -> bool {
    scatters(module) || matches!(module, AreaModule::Thing(_) | AreaModule::Group(_))
}

fn scatters(module: &AreaModule) -> bool {
    matches!(module, AreaModule::Place(place) if place.scatter.is_some())
}

/// Draws over the picture the shape of a module that lies as `bent` has it.
fn draw_shape(painter: &egui::Painter, canvas: &AreaCanvas, bent: &Bent, stroke: EStroke) {
    for (line, kind) in &bent.shape {
        let points = line.iter().map(|&at| canvas.point_at(canvas.on_ground(at)));
        kind.draw(painter, points.collect(), stroke);
    }
    draw_bulb(painter, canvas, bent, stroke);
}

/// Draws the bulb of a module that is only a light over where it stands.
fn draw_bulb(painter: &egui::Painter, canvas: &AreaCanvas, bent: &Bent, stroke: EStroke) {
    if let Some((foot, height)) = bent.bulb {
        let foot = canvas.on_ground(foot);
        let bulb = canvas.point_at(foot + DVec3::Y * height.0);
        painter.line_segment(
            [canvas.point_at(foot), bulb],
            EStroke::new(stroke.width, ink::wash(stroke.color, 0.6)),
        );
        painter.circle_stroke(bulb, 5.0, stroke);
    }
}

pub(super) fn overlay_soundscape_reach(
    editor: &Editor,
    painter: &egui::Painter,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    for part in frame.selected(editor) {
        let Some(AreaModule::Place(place)) = frame.module(&part) else {
            continue;
        };
        let farthest = (place.sounds.iter())
            .map(|sound| sound.reach.0)
            .reduce(f64::max);
        let (Some(reach), Some(bounds)) = (farthest, place.bounds()) else {
            continue;
        };
        let outer = bounds.inflate(reach, reach);
        let color = Color32::from_rgba_unmultiplied(170, 110, 255, 120);
        let line = canvas.outline(outer);
        ui::paint::dashed_line(painter, &line, EStroke::new(1.0, color), 6.0, 6.0);
        frame.labels.chip(
            canvas.rect(outer).left_bottom() + Vec2::new(0.0, 22.0),
            format!("heard within {} m", forms::metres(reach)),
            Color32::from_rgb(190, 150, 255),
        );
    }
}

/// The labels drawn over the map this frame, each kept clear of those before it: those it must
/// show, and those it shows only where they find room, so however many ask, the labels never pile
/// over one another. Of those shown where they find room, one at most begins on each spot a label
/// takes, so however many ask, no more are named than the screen has room for.
#[derive(Default)]
pub struct AreaLabels {
    labels: RefCell<Vec<AreaLabel>>,
    spots: RefCell<HashSet<(i32, i32)>>,
}

#[derive(Clone)]
struct AreaLabel {
    bottom_left: Pos2,
    text: String,
    color: Color32,
    /// Whether the label must show, else only where it finds room.
    needed: bool,
    /// The thing it is the name of, where it is one's tag.
    names: Option<String>,
}

/// Where the name tag of the thing `node` stands on the screen.
#[derive(Clone, Debug)]
pub struct NameTag {
    pub node: HeldNode,
    pub rect: ERect,
}

impl AreaLabels {
    pub fn chip(&self, bottom_left: Pos2, text: impl Into<String>, color: Color32) {
        self.push(bottom_left, text.into(), color, true, None);
    }

    /// The name of the thing `node`, which is taken hold of by it.
    pub fn tag(&self, bottom_left: Pos2, name: String, color: Color32, node: String) {
        self.push(bottom_left, name, color, true, Some(node));
    }

    /// A label shown only where it finds room among the others, its text asked for only when no
    /// other has begun on its spot.
    pub fn aside(&self, bottom_left: Pos2, text: impl FnOnce() -> String, color: Color32) {
        let spot = (
            (bottom_left.x / LABEL_SPOT.x).floor() as i32,
            (bottom_left.y / LABEL_SPOT.y).floor() as i32,
        );
        if self.spots.borrow_mut().insert(spot) {
            self.push(bottom_left, text(), color, false, None);
        }
    }

    /// Asks for `labels` once more, as they were asked for on a frame before.
    fn again(&self, labels: &[AreaLabel]) {
        self.labels.borrow_mut().reserve(labels.len());
        for label in labels {
            if label.needed {
                self.labels.borrow_mut().push(label.clone());
            } else {
                self.aside(label.bottom_left, || label.text.clone(), label.color);
            }
        }
    }

    /// Draws the labels, and tells where the name of each thing tagged stands.
    pub fn draw(&self, painter: &egui::Painter, held: impl Fn(String) -> HeldNode) -> Vec<NameTag> {
        let mut tags = Vec::new();
        let mut placed = Placed::default();
        let clip = painter.clip_rect();
        let labels = self.labels.take();
        let needed = labels.iter().filter(|label| label.needed);
        let aside = labels.iter().filter(|label| !label.needed);
        let font = egui::FontId::monospace(LABEL_TEXT);
        let glyph = painter
            .layout_no_wrap("0".to_owned(), font.clone(), theme::TEXT)
            .size();
        for label in needed.chain(aside) {
            if !clip.contains(label.bottom_left) {
                continue;
            }
            let size = Vec2::new(glyph.x * label.text.chars().count() as f32, glyph.y)
                + Vec2::new(14.0, 6.0);
            let preferred = ERect::from_min_size(label.bottom_left - Vec2::new(0.0, size.y), size);
            // A label begun near the stage's side stands as far in as it is long, never cut off.
            let past = (preferred.right() - clip.right()).max(0.0);
            let room = preferred.left() - clip.left();
            let preferred = preferred.translate(Vec2::new(-past.min(room), 0.0));
            let back = match placed.free_slot(preferred) {
                Some(slot) => slot,
                None if label.needed => preferred,
                None => continue,
            };
            placed.add(back);
            let galley = painter.layout_no_wrap(label.text.clone(), font.clone(), theme::TEXT);
            ui::slip::paint(painter, back);
            painter.rect_filled(
                ERect::from_min_size(back.min, Vec2::new(3.0, back.height())),
                0.0,
                label.color,
            );
            painter.galley(back.min + Vec2::new(9.0, 3.0), galley, theme::TEXT);
            tags.extend(label.names.clone().map(|node| NameTag {
                node: held(node),
                rect: back,
            }));
        }
        tags
    }

    fn push(
        &self,
        bottom_left: Pos2,
        text: String,
        color: Color32,
        needed: bool,
        names: Option<String>,
    ) {
        self.labels.borrow_mut().push(AreaLabel {
            bottom_left,
            text,
            color,
            needed,
            names,
        });
    }
}

/// The labels placed so far, filed by the cells of the screen they cover.
#[derive(Default)]
struct Placed(HashMap<(i32, i32), Vec<ERect>>);

impl Placed {
    /// Where a label wanting `preferred` goes clear of those placed: there, or a few rows above or
    /// below; none where all of those are taken.
    fn free_slot(&self, preferred: ERect) -> Option<ERect> {
        let row = preferred.height() + LABEL_GAP;
        let shifted = (1..=LABEL_SHIFTS)
            .flat_map(|shift| [-(shift as f32), shift as f32])
            .map(|rows| preferred.translate(Vec2::new(0.0, rows * row)));
        std::iter::once(preferred).chain(shifted).find(|slot| {
            !cells(*slot).any(|cell| {
                self.0
                    .get(&cell)
                    .is_some_and(|rects| rects.iter().any(|other| other.intersects(*slot)))
            })
        })
    }

    fn add(&mut self, rect: ERect) {
        for cell in cells(rect) {
            self.0.entry(cell).or_default().push(rect);
        }
    }
}

/// The cells of the screen `rect` covers.
fn cells(rect: ERect) -> impl Iterator<Item = (i32, i32)> {
    let cell = |at: f32| (at / LABEL_CELL).floor() as i32;
    (cell(rect.min.y)..=cell(rect.max.y))
        .flat_map(move |row| (cell(rect.min.x)..=cell(rect.max.x)).map(move |column| (column, row)))
}

/// The colour of the outline around what stands of a hovered module.
const HOVERED_OUTLINE: Color32 = Color32::from_gray(235);
