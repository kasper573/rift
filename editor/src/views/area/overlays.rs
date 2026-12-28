//! What the view draws over the viewport's picture: the area's edge, its modules as outlines on
//! the ground, where bodies walk, the height contours and every prop's footprint, each bent over the
//! terrain the way the picture shows it: the modules shaped as rectangles as lines the viewport
//! draws in its picture, the rest over it. Scatters and copies of saved groups, which can tile a
//! whole area, are outlined only when selected or hovered, and a module is named only when
//! hovered, on the map or in the scene tree.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use ui::egui;
use ui::ink;
use ui::theme;

use bevy::math::DVec3;
use bevy::tasks::futures::check_ready;
use engine::core::content::{Content, FolderReader};
use engine::core::math::{Offset, Pos, Rect};
use engine::core::units::{GroundCell, MeterPos, MeterSize, Meters};
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::{
    Area, AreaClimb, AreaModule, AreaModuleKind, Pictured, PropPlacement, PropSource, StoodObject,
    Thing,
};
use ui::egui::{Color32, Pos2, Rect as ERect, Stroke as EStroke, Vec2};

use super::camera::{AreaCanvas, WorkedFloor};
use super::{AreaFrame, AreaSnapshot, draw, handles, selected_parts, shapes};
use crate::app::Editor;
use crate::doc::{DocModule, NodeId};
use crate::forms;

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
    for ground in area.safe_grounds(area.size.bounds()) {
        painter.add(egui::Shape::closed_line(
            canvas.closed(&ground.outline),
            EStroke::new(2.0, Color32::from_rgba_unmultiplied(80, 120, 220, 160)),
        ));
    }
    let link = EStroke::new(2.0, ink::wash(theme::ACCENT, 0.85));
    for (_, climb) in area.parts.every::<AreaClimb>() {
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
pub(super) fn overlay_footprints(painter: &egui::Painter, frame: &AreaFrame) {
    let color = ink::wash(module_color(AreaModuleKind::Thing), 0.6);
    let mut dots = shapes::Dots::default();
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
            dots.add(painter, at, color);
            continue;
        }
        shapes::draw_footprint(
            painter,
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

/// Where a module lies on the ground, worked out once for a snapshot: its rectangle and the
/// rectangle a glance at it measures (a prop's footprint). How high the ground lies under them a
/// frame reads off the ground its canvas has at hand.
pub struct Footing {
    bounds: Rect<Meters>,
    glanced: Rect<Meters>,
    /// The ways round it on the ground: those it was drawn with, else that round its rectangle.
    outlines: Vec<Vec<Pos<Meters>>>,
    /// The outlines bent over the terrain, once they are drawn.
    bent: OnceLock<Arc<[Arc<[DVec3]>]>>,
}

impl Footing {
    pub(super) fn of(
        content: &Content,
        reader: &FolderReader,
        module: &AreaModule,
        bounds: Rect<Meters>,
    ) -> Footing {
        let glanced = match module {
            AreaModule::Thing(thing) => thing
                .prop
                .and_then(|prop| draw::loaded(content, reader, prop))
                .and_then(|def| def.footprint.bounds(thing.at, thing.turn, thing.scale))
                .unwrap_or(bounds),
            _ => bounds,
        };
        let drawn: &[Vec<Pos<Meters>>] = match module {
            AreaModule::Life(life) => std::slice::from_ref(&life.outline),
            AreaModule::Place(place) => &place.outlines,
            _ => &[],
        };
        let mut outlines: Vec<_> = (drawn.iter())
            .filter(|outline| !outline.is_empty())
            .cloned()
            .collect();
        if outlines.is_empty() {
            outlines.push(engine::core::geometry::corners(bounds).to_vec());
        }
        Footing {
            bounds,
            glanced,
            outlines,
            bent: OnceLock::new(),
        }
    }

    /// The middle of what a glance measures, on the ground `canvas` has at hand.
    fn middle(&self, canvas: &AreaCanvas) -> DVec3 {
        let at = self.glanced.center();
        DVec3::new(at.x, canvas.height_at(at).0, at.y)
    }

    /// The corners of the rectangle, on the ground `canvas` has at hand.
    fn corners(&self, canvas: &AreaCanvas) -> [DVec3; 4] {
        engine::core::geometry::corners(self.bounds)
            .map(|at| DVec3::new(at.x, canvas.height_at(at).0, at.y))
    }

    /// The ways round it on the ground, each closed back to its start and its sides bent over the
    /// terrain in pieces no longer than `BENT_STEP`.
    fn bent(&self, area: &Area, off: &OffFrame) -> Arc<[Arc<[DVec3]>]> {
        self.bent
            .get_or_init(|| {
                let mut ground = area.heights.whole(off).reader();
                (self.outlines.iter())
                    .map(|corners| {
                        let mut round: Vec<DVec3> = (0..corners.len())
                            .flat_map(|side| {
                                let (from, to) =
                                    (corners[side], corners[(side + 1) % corners.len()]);
                                let pieces = (from.distance(to).0 / BENT_STEP.0)
                                    .ceil()
                                    .clamp(1.0, MOST_PIECES)
                                    as usize;
                                (0..pieces)
                                    .map(move |piece| from.lerp(to, piece as f64 / pieces as f64))
                            })
                            .map(|at| DVec3::new(at.x, ground.height_at(at).0, at.y))
                            .collect();
                        round.extend(round.first().copied());
                        round.into()
                    })
                    .collect()
            })
            .clone()
    }

    /// The box on the screen around the rectangle.
    fn screen_box(&self, canvas: &AreaCanvas) -> ERect {
        ERect::from_points(&self.corners(canvas).map(|corner| canvas.point_at(corner)))
    }
}

/// How long the pieces of a module's outline are at most, and how many a side takes at most: the
/// outline bends with the terrain as far as a view shows the bends.
const BENT_STEP: Meters = Meters(4.0);
const MOST_PIECES: f64 = 32.0;

/// A set of outlines the viewport draws in its picture, numbered so it lays them again only when
/// they change: around what stands of the modules at `standing`, wherever the picture shows it, in
/// `color`, and along the ground as the lines `runs`.
#[derive(Clone, Default)]
pub struct OutlineSet {
    pub revision: u64,
    pub standing: Arc<HashSet<String>>,
    pub color: Color32,
    pub runs: Arc<[GroundLine]>,
}

/// The outlines the view draws, each set kept with what it was laid for: the scene's as
/// the view holds it, and the modules hovered on the map or in the scene tree where the scene's
/// leave them out, kept apart so hovering lays only its own.
#[derive(Default)]
pub struct Outlines {
    scene: LaidSet,
    hovered: LaidSet,
}

impl Outlines {
    /// Both sets, the scene's first.
    pub fn sets(&self) -> [OutlineSet; 2] {
        [&self.scene, &self.hovered].map(|laid| {
            laid.shown
                .as_ref()
                .map(|(_, lines)| lines.clone())
                .unwrap_or_default()
        })
    }
}

/// A set of outlines as last laid, for what it was laid for, and the one being laid on the
/// view's task threads: each line is bent over the ground, which a frame never waits for.
#[derive(Default)]
struct LaidSet {
    shown: Option<(u64, OutlineSet)>,
    laying: Option<(u64, WorkTask<OutlineSet>)>,
}

impl LaidSet {
    /// Takes the set being laid once it is, and lays the set `key` names when it is neither shown
    /// nor being laid: one laid for an earlier key is shown first, so the outlines keep up with a
    /// view that changes every frame.
    fn lay(&mut self, work: &Work, key: u64, picked: impl FnOnce() -> PickedOutlines) {
        if let Some((laid_for, laying)) = self.laying.as_mut()
            && let Some(set) = check_ready(laying)
        {
            self.shown = Some((*laid_for, set));
            self.laying = None;
        }
        let shown = self.shown.as_ref().is_some_and(|(shown, _)| *shown == key);
        if !shown && self.laying.is_none() {
            self.laying = Some((key, picked().lay(work)));
        }
    }
}

/// The modules a set outlines, picked on the frame from what the view holds of them, to be bent
/// over the ground beside it.
struct PickedOutlines {
    mapped: Arc<super::Mapped>,
    area: Arc<Area>,
    /// The floor worked on, and its building.
    floor: Option<(WorkedFloor, Option<NodeId>)>,
    standing: HashSet<String>,
    color: Color32,
    outlined: Vec<(NodeId, Color32, bool)>,
}

impl PickedOutlines {
    fn lay(self, work: &Work) -> WorkTask<OutlineSet> {
        static REVISION: AtomicU64 = AtomicU64::new(0);
        let laid = off_frame(move |off| {
            let runs: Vec<GroundLine> = self
                .outlined
                .iter()
                .filter_map(|&(id, color, bold)| {
                    let footing = self.mapped.footings.get(id, || None)?.as_ref()?;
                    Some((id, color, bold, footing.bent(&self.area, off)))
                })
                .flat_map(|(id, color, bold, outlines)| {
                    let lines: Vec<GroundLine> = (outlines.iter())
                        .map(|points| GroundLine {
                            points: self.on_floor(id, points),
                            color,
                            bold,
                        })
                        .collect();
                    lines
                })
                .collect();
            OutlineSet {
                revision: REVISION.fetch_add(1, Ordering::Relaxed),
                standing: Arc::new(self.standing),
                color: self.color,
                runs: runs.into(),
            }
        });
        work.spawn(&OUTLINING, laid)
    }

    /// `points` of the module `id`, those over the floor worked on lifted onto it.
    fn on_floor(&self, id: NodeId, points: &Arc<[DVec3]>) -> Arc<[DVec3]> {
        let Some((floor, building)) = &self.floor else {
            return points.clone();
        };
        let whole = *building == Some(id);
        (points.iter())
            .map(|&at| {
                if whole || floor.holds(Pos::new(at.x, at.z)) {
                    at.with_y(floor.height.0)
                } else {
                    at
                }
            })
            .collect()
    }
}

/// One closed line over the ground, its colour, and whether it is drawn bold.
pub struct GroundLine {
    pub points: Arc<[DVec3]>,
    pub color: Color32,
    pub bold: bool,
}

/// How the view holds a module: selected, hovered on the map or in the scene tree, or one of the
/// parts the selection names.
struct Held {
    selected: bool,
    hovered: bool,
    part: bool,
}

impl Held {
    fn asked(&self) -> bool {
        self.selected || self.hovered || self.part
    }
}

/// Outlines each module that is away under the sky the view is shown under where it will be,
/// so it can still be found, picked and moved.
static OUTLINING: WorkKind = WorkKind::new("Outlining modules", WorkStep::Drawing);

pub(super) fn overlay_away(painter: &egui::Painter, frame: &AreaFrame, marks: &super::SkyMarks) {
    for (pointer, following) in marks {
        if !following.away {
            continue;
        }
        let Some(node) = frame
            .doc
            .module_at(pointer)
            .filter(|node| frame.shown(*node))
        else {
            continue;
        };
        let Some(footing) = frame.footing(node) else {
            continue;
        };
        let room = footing.bounds.inflate(0.4, 0.4);
        if !frame.canvas.sees(room) {
            continue;
        }
        ui::paint::dashed_line(
            painter,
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
    let parts: HashSet<String> = selected_parts(editor, &frame.bundle);
    let selected: HashSet<String> = frame.selected_modules(&parts).into_iter().collect();
    let view = editor.views.area.view(view_key);
    let row = view.hovered_row().map(str::to_owned);
    if let Some((bounds, label)) = frame.folder_box(&parts) {
        ui::paint::dashed_line(
            painter,
            &canvas.outline(bounds.inflate(0.2, 0.2)),
            EStroke::new(1.5, theme::ACCENT),
            6.0,
            4.0,
        );
        if row.as_ref().is_some_and(|row| parts.contains(row)) {
            frame.labels.chip(
                canvas.rect(bounds).min + Vec2::new(0.0, -4.0),
                label,
                theme::ACCENT,
            );
        }
    }
    let pointed = if view.draws() {
        None
    } else {
        frame.hit_pointer()
    };
    let held = |pointer: &str| Held {
        selected: !selected.is_empty() && selected.contains(pointer),
        hovered: pointed.as_deref() == Some(pointer)
            || row.as_deref().is_some_and(|row| holds(row, pointer)),
        part: !parts.is_empty() && parts.contains(pointer),
    };
    let held_still = |pointer: &str| Held {
        hovered: false,
        ..held(pointer)
    };
    let wash = |module: &AreaModule, selected: bool| {
        ink::wash(color_of(module), if selected { 1.0 } else { 0.67 })
    };
    let in_sight = frame.told_in_sight();
    let seen: HashSet<NodeId> = in_sight.iter().map(|module| module.id).collect();
    let key = |hovered: Option<(&Option<String>, &Option<String>)>| {
        let mut hasher = std::hash::DefaultHasher::new();
        let mut asked: Vec<&String> = selected.iter().chain(&parts).collect();
        asked.sort_unstable();
        let seen: Vec<NodeId> = in_sight.iter().map(|module| module.id).collect();
        let floor = canvas.floor().map(|floor| floor.height.0.to_bits());
        (frame.made, floor, hovered, asked, seen).hash(&mut hasher);
        hasher.finish()
    };
    let (scene_key, hovered_key) = (key(None), key(Some((&pointed, &row))));
    let work = editor.work.clone();
    let view = editor.views.area.view_mut(view_key);
    view.outlines.scene.lay(&work, scene_key, || {
        let asked = selected
            .iter()
            .chain(&parts)
            .filter_map(|pointer| frame.doc.module_at(pointer));
        let mut outlined: Vec<DocModule> = in_sight.iter().copied().chain(asked).collect();
        outlined.sort_by_key(|module| module.id);
        outlined.dedup_by_key(|module| module.id);
        pick_outlines(
            frame,
            outlined.into_iter(),
            &|pointer| Some(held_still(pointer)),
            &wash,
            module_color(AreaModuleKind::Thing),
        )
    });
    view.outlines.hovered.lay(&work, hovered_key, || {
        let only_hovered = |pointer: &str| {
            let held = held(pointer);
            (held.hovered && !held_still(pointer).asked()).then_some(held)
        };
        let hovered = hovered_modules(frame, pointed.as_deref(), row.as_deref(), &seen);
        pick_outlines(
            frame,
            hovered.into_iter(),
            &only_hovered,
            &wash,
            HOVERED_OUTLINE,
        )
    });
    let mut dots = shapes::Dots::default();
    let mut kinds: HashMap<PropId, Option<&PropDef>> = HashMap::new();
    let asked = hovered_modules(frame, pointed.as_deref(), row.as_deref(), &seen)
        .into_iter()
        .chain(
            selected
                .iter()
                .chain(&parts)
                .filter_map(|pointer| frame.doc.module_at(pointer)),
        );
    let drawn = frame.drawn_ground();
    let mut seen: Vec<DocModule> = frame.drawn_unasked_within(drawn).chain(asked).collect();
    seen.sort_by_key(|module| module.id);
    seen.dedup_by_key(|module| module.id);
    for node in seen {
        let Some(footing) = frame.footing(node).filter(|_| frame.shown(node)) else {
            continue;
        };
        let module = node.module;
        let held = held(node.pointer);
        let on_ground = outlined_on_ground(frame, module);
        if on_ground && !held.hovered && !held.part {
            continue;
        }
        if !on_ground && !held.asked() && !shown_unasked(module) {
            continue;
        }
        let Some((at, across)) = canvas.glance_from(footing.middle(canvas), footing.glanced) else {
            continue;
        };
        if !canvas.shows(at, across) {
            continue;
        }
        let bounds = footing.bounds;
        let color = wash(module, held.selected);
        let width = if held.selected { 2.0 } else { 1.0 };
        if !loads(frame, module) {
            ui::paint::dashed_line(
                painter,
                &canvas.outline(bounds),
                EStroke::new(1.5, theme::DANGER),
                5.0,
                3.0,
            );
            frame.labels.chip(
                footing.screen_box(canvas).min + Vec2::new(0.0, -4.0),
                format!("{} doesn't load", frame.label(module)),
                theme::DANGER,
            );
            continue;
        }
        if !on_ground {
            if shapes::shows_shape(across) {
                let kind = match module {
                    AreaModule::Thing(Thing {
                        prop: Some(prop), ..
                    }) => *kinds
                        .entry(*prop)
                        .or_insert_with(|| draw::loaded(&frame.content, &frame.reader, *prop)),
                    _ => None,
                };
                draw_shape(
                    painter,
                    canvas,
                    module,
                    bounds,
                    kind,
                    EStroke::new(width, color),
                );
            } else {
                dots.add(painter, at, color);
                if !held.asked() {
                    continue;
                }
            }
        }
        // What is selected bears its name over its box already.
        let tagged = held.selected && handles::tags(selected.len());
        if held.hovered && !tagged {
            let anchor = footing.screen_box(canvas).min + Vec2::new(0.0, -4.0);
            let label = || frame.label(module);
            if pointed.as_deref() == Some(node.pointer) {
                frame.labels.chip(anchor, label(), color);
            } else {
                frame.labels.aside(anchor, label, color);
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

/// Whether the map draws `module` though nothing asks for it: one it doesn't outline on the
/// ground, of a kind that shows unasked.
pub(super) fn drawn_unasked(snapshot: &AreaSnapshot, module: &AreaModule) -> bool {
    !outlined_on_ground(snapshot, module) && shown_unasked(module)
}

/// Whether a module shows on the map when nothing asks for it: a place with a scatter or a
/// copy of a saved group, which can tile a whole area, only when selected or hovered.
fn shown_unasked(module: &AreaModule) -> bool {
    !scatters(module) && !matches!(module, AreaModule::Group(_))
}

/// Whether a module is outlined on the ground, as lines the viewport draws: every module with an
/// outline of its own or shaped as the rectangle it takes, rather than as a point, a circle or a footprint.
fn outlined_on_ground(snapshot: &AreaSnapshot, module: &AreaModule) -> bool {
    match module {
        AreaModule::Group(_) => loads(snapshot, module),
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
fn loads(snapshot: &AreaSnapshot, module: &AreaModule) -> bool {
    match module {
        AreaModule::Group(placement) => snapshot
            .reader
            .path_of(placement.based_on)
            .is_some_and(|path| snapshot.has_group(path)),
        _ => true,
    }
}

/// The modules hovered on the map, at `pointed`, or under the scene tree's row `row`, "" the
/// whole scene: of a row's, those `seen`, as the rest show nothing of being hovered.
fn hovered_modules<'a>(
    frame: &'a AreaFrame,
    pointed: Option<&str>,
    row: Option<&str>,
    seen: &HashSet<NodeId>,
) -> Vec<DocModule<'a>> {
    let doc = &frame.doc;
    let mut hovered: Vec<DocModule> = pointed
        .and_then(|pointer| doc.module_at(pointer))
        .into_iter()
        .collect();
    let seen = |module: &DocModule| seen.contains(&module.id);
    match row {
        Some("") => hovered.extend(doc.modules().filter(seen)),
        Some(row) => hovered.extend(
            (doc.id(row).into_iter())
                .flat_map(|id| doc.modules_under(id))
                .filter(seen),
        ),
        None => {}
    }
    hovered.sort_by_key(|module| module.id);
    hovered.dedup_by_key(|module| module.id);
    hovered
}

/// The outlines, in `color`, of every module among `modules` that `held` says how the view holds:
/// what stands of those that stand props, and on the ground those that show as a line there.
fn pick_outlines<'a>(
    frame: &'a AreaFrame,
    modules: impl Iterator<Item = DocModule<'a>>,
    held: &dyn Fn(&str) -> Option<Held>,
    wash: &dyn Fn(&AreaModule, bool) -> Color32,
    color: Color32,
) -> PickedOutlines {
    let mut standing = HashSet::new();
    let outlined: Vec<(NodeId, Color32, bool)> = modules
        .filter_map(|node| {
            if !frame.shown(node) {
                return None;
            }
            let module = node.module;
            let held = held(node.pointer)?;
            if held.asked() && stands_props(module) {
                standing.insert(node.pointer.to_owned());
            }
            if !outlined_on_ground(frame, module) || !(held.asked() || shown_unasked(module)) {
                return None;
            }
            frame.footing(node)?;
            Some((node.id, wash(module, held.selected), held.selected))
        })
        .collect();
    PickedOutlines {
        mapped: frame.mapped.clone(),
        area: frame.picture.area.clone(),
        floor: frame.canvas.floor().map(|floor| {
            let building = frame.doc.module_at(&floor.building);
            (floor.clone(), building.map(|building| building.id))
        }),
        standing,
        color,
        outlined,
    }
}

/// Whether a module stands props the picture shows: a thing, a place with a scatter, or a copy of a
/// saved group.
fn stands_props(module: &AreaModule) -> bool {
    scatters(module) || matches!(module, AreaModule::Thing(_) | AreaModule::Group(_))
}

fn scatters(module: &AreaModule) -> bool {
    matches!(module, AreaModule::Place(place) if place.scatter.is_some())
}

/// A module drawn over the picture by its own shape.
fn draw_shape(
    painter: &egui::Painter,
    canvas: &AreaCanvas,
    module: &AreaModule,
    bounds: Rect<Meters>,
    kind: Option<&PropDef>,
    stroke: EStroke,
) {
    match module {
        AreaModule::Thing(thing) => match kind {
            Some(def) if def.model.is_some() => shapes::draw_footprint(
                painter,
                canvas,
                &def.footprint,
                thing.at,
                thing.turn,
                thing.scale,
                stroke,
            ),
            Some(PropDef {
                light: Some(light), ..
            }) => {
                let foot = canvas.to_screen(thing.at);
                let bulb = canvas.lifted(thing.at, light.height);
                painter.line_segment(
                    [foot, bulb],
                    EStroke::new(stroke.width, ink::wash(stroke.color, 0.6)),
                );
                painter.circle_stroke(bulb, 5.0, stroke);
                ui::paint::dashed_line(
                    painter,
                    &canvas.circle(thing.at, light.radius.0),
                    EStroke::new(1.0, ink::wash(stroke.color, 0.5)),
                    6.0,
                    6.0,
                );
            }
            _ => {
                painter.add(egui::Shape::closed_line(
                    canvas.circle(thing.at, 0.25),
                    stroke,
                ));
            }
        },
        AreaModule::Place(place) => {
            for outline in &place.outlines {
                painter.add(egui::Shape::closed_line(canvas.polyline(outline), stroke));
            }
        }
        AreaModule::Life(life) if let Some((_, at)) = shapes::standing(life) => {
            painter.add(egui::Shape::closed_line(canvas.circle(at, 0.35), stroke));
            let heading = at + life.facing.rotate(Offset::new(0.0, -0.7));
            painter.add(egui::Shape::line(canvas.polyline(&[at, heading]), stroke));
        }
        _ => {
            let center = bounds.center();
            painter.add(egui::Shape::closed_line(
                canvas.circle(Pos::new(center.x, center.y), 0.35),
                stroke,
            ));
        }
    }
}

pub(super) fn overlay_soundscape_reach(
    editor: &Editor,
    painter: &egui::Painter,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    for part in selected_parts(editor, &frame.bundle) {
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
    pub node: String,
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

    /// Draws the labels, and tells where the name of each thing tagged stands.
    pub fn draw(&self, painter: &egui::Painter) -> Vec<NameTag> {
        let mut tags = Vec::new();
        let mut placed = Placed::default();
        let clip = painter.clip_rect();
        let (needed, aside): (Vec<AreaLabel>, Vec<AreaLabel>) = self
            .labels
            .take()
            .into_iter()
            .partition(|label| label.needed);
        let font = egui::FontId::monospace(LABEL_TEXT);
        let glyph = painter
            .layout_no_wrap("0".to_owned(), font.clone(), theme::TEXT)
            .size();
        for label in needed.into_iter().chain(aside) {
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
            let galley = painter.layout_no_wrap(label.text, font.clone(), theme::TEXT);
            ui::slip::paint(painter, back);
            painter.rect_filled(
                ERect::from_min_size(back.min, Vec2::new(3.0, back.height())),
                0.0,
                label.color,
            );
            painter.galley(back.min + Vec2::new(9.0, 3.0), galley, theme::TEXT);
            tags.extend(label.names.map(|node| NameTag { node, rect: back }));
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
