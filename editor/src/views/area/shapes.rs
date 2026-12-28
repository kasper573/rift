use std::collections::HashSet;

use super::camera::AreaCanvas;
use super::draw::box_outline;
use super::kinds::ReadyCard;
use super::{nodes, warps};
use engine::core::geometry::boxed;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::prop::{Footprint, PropDef};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::soundscape::SoundOver;
use engine::systems::area::{
    AreaModule, AreaPlace, LaidModule, Life, LifeKind, LifeShare, sixteenth,
};
use engine::systems::build::{Floor, WallRun};
use engine::systems::movement::field;
use engine::systems::npc::NpcId;
use engine::systems::way::Way;
use ui::egui;
use ui::egui::Stroke as EStroke;
use ui::egui::emath::GuiRounding as _;
use ui::words;

use crate::doc::SceneEdit;
use crate::names::Naming;
use crate::project::IdPaths;

/// How many pixels across a shape's box must be on the screen before the shape is drawn.
const SHAPE_PIXELS: f32 = 12.0;
const DOT_PIXELS: f32 = 3.0;

/// Where `module` takes room on the map; a copy by what its saved group brings, when known.
pub fn bounds(module: &AreaModule, copy_bounds: Option<Rect<Meters>>) -> Option<Rect<Meters>> {
    match module {
        AreaModule::Thing(thing) => Some(cell_rect(thing.at)),
        AreaModule::Group(copy) => copy_bounds.or_else(|| Some(cell_rect(copy.at))),
        AreaModule::Life(Life { at: Some(at), .. }) => Some(cell_rect(*at)),
        AreaModule::Life(life) => {
            (!life.outline.is_empty()).then(|| Rect::from_points(life.outline.iter().copied()))
        }
        AreaModule::Place(place) => place.bounds(),
        AreaModule::Building(building) => Some(building.bounds()),
        AreaModule::Floor(Floor {
            outline: points, ..
        })
        | AreaModule::Wall(WallRun { points, .. })
        | AreaModule::Way(Way { points, .. }) => Some(Rect::from_points(points.iter().copied())),
    }
}

/// The ground a module placed in an area covers on the map: none for what lies everywhere or
/// nowhere.
pub fn laid_bounds(module: &LaidModule) -> Option<Rect<Meters>> {
    match module {
        LaidModule::Object(object) => Some(object.shape.bounds()),
        LaidModule::Prop(prop) => Some(cell_rect(prop.at)),
        LaidModule::Strewn(strewn) => Some(strewn.bounds()),
        LaidModule::Light(light) => Some(cell_rect(light.at)),
        LaidModule::Fog(fog) => Some(fog.over.bounds()),
        LaidModule::Spawner(spawner) => spawner.within.bounds(),
        LaidModule::Population(lives) => lives.within.bounds(),
        LaidModule::Resident(resident) => Some(cell_rect(resident.at)),
        LaidModule::Does(_) | LaidModule::Rounds(_) => None,
        LaidModule::Region(region) => {
            Some(Rect::from_points(region.borders.iter().flatten().copied()))
        }
        LaidModule::Safe(safe) => Some(safe.bounds),
        LaidModule::Heard(heard) => match &heard.over {
            SoundOver::Outline(outline) => Some(Rect::from_points(outline.iter().copied())),
            SoundOver::WholeArea => None,
        },
        LaidModule::Building(building) => Some(building.bounds()),
        LaidModule::Floor(Floor {
            outline: points, ..
        })
        | LaidModule::Wall(WallRun { points, .. })
        | LaidModule::Way(Way { points, .. }) => Some(Rect::from_points(points.iter().copied())),
        LaidModule::Climb(climb) => Some(Rect::from_points([climb.foot, climb.top])),
    }
}

/// The creature that stands at the spot of `life`: none for a life of many, or of what is
/// harvested.
pub fn standing(life: &Life) -> Option<(NpcId, Pos<Meters>)> {
    match life.who.as_slice() {
        [
            LifeShare {
                what: Some(LifeKind::Npc(npc)),
                ..
            },
        ] => Some((*npc, life.at?)),
        _ => None,
    }
}

pub(crate) fn cell_rect(at: Pos<Meters>) -> Rect<Meters> {
    Rect::new(at - Offset::new(0.5, 0.5), Size::splat(1.0))
}

/// Sizes the box of `module` `w` by `h`, snapped to sixteenths of a metre, when it has one.
pub fn resize(module: &mut AreaModule, w: f64, h: f64) {
    let size = Size::new(sixteenth(w.max(0.0625)), sixteenth(h.max(0.0625)));
    if let Some(outline) = boxed_outline(module)
        && let Some(held) = boxed(outline)
    {
        *outline = box_outline(Rect::new(held.origin, size));
    }
}

pub(crate) fn has_size(module: &AreaModule) -> bool {
    match module {
        AreaModule::Life(life) => boxed(&life.outline).is_some(),
        AreaModule::Place(place) => {
            matches!(place.outlines.as_slice(), [only] if boxed(only).is_some())
        }
        _ => false,
    }
}

/// Turns `module` a quarter turn, clockwise or counter, when it has a way to face: a copy of a
/// saved group, a thing, a building or one who stands somewhere.
pub fn turn(module: &mut AreaModule, clockwise: bool) {
    let quarter = Degrees(if clockwise { 90.0 } else { -90.0 });
    let turned = |yaw: Degrees| Degrees((yaw.0 + quarter.0).rem_euclid(360.0));
    match module {
        AreaModule::Group(copy) => copy.turn = turned(copy.turn),
        AreaModule::Thing(thing) => thing.turn = turned(thing.turn),
        AreaModule::Building(building) => building.turn = turned(building.turn),
        AreaModule::Life(life) if life.at.is_some() => life.facing = turned(life.facing),
        _ => {}
    }
}

/// What a module reads as wherever it is listed or told of: the name given to it, else the name
/// players read of what it is made of.
pub fn label(module: &AreaModule, paths: &impl IdPaths, names: &impl Naming) -> String {
    let name = module.name().map(str::to_owned);
    name.unwrap_or_else(|| kind_label(module, paths, names))
}

/// The same of a node: a group of them by its name alone.
pub(crate) fn node_label(node: &SceneNode, paths: &impl IdPaths, names: &impl Naming) -> String {
    match node {
        SceneNode::Group(group) => (group.name.clone()).unwrap_or_else(|| "Group".to_owned()),
        SceneNode::Module(module) => label(module, paths, names),
    }
}

/// What `module` is of: a thing its prop, a copy its saved group, a life who lives there, each by
/// the name players read; what is of nothing by what it is.
pub(crate) fn kind_label(module: &AreaModule, paths: &impl IdPaths, names: &impl Naming) -> String {
    let named = |path: Option<&str>| names.called(path.unwrap_or_default());
    match module {
        AreaModule::Thing(thing) => match thing.prop {
            Some(prop) => named(paths.path_of(prop)),
            None => "Spot to click".to_owned(),
        },
        AreaModule::Life(life) => life_names(life, paths, names),
        AreaModule::Place(_) if warps::is_warp(module, paths) => "Warp".to_owned(),
        AreaModule::Place(place) => what_a_place_is(place).to_owned(),
        AreaModule::Group(copy) => named(paths.path_of(copy.based_on)),
        AreaModule::Wall(run) => named(paths.path_of(run.wall)),
        AreaModule::Floor(floor) => named(paths.path_of(floor.floor)),
        AreaModule::Way(way) => named(paths.path_of(way.way)),
        AreaModule::Building(building) => named(paths.path_of(building.building)),
    }
}

/// What a place without a name goes by: what it was laid to be.
fn what_a_place_is(place: &AreaPlace) -> &'static str {
    match ReadyCard::of(place) {
        ReadyCard::PlaceName => "Place",
        card => card.title(),
    }
}

/// What the nodes of `scene` at `pointers` are in a sentence: one by its name, several counted,
/// by their kind where they are all of one.
pub(crate) fn nodes_label(
    scene: &SceneEdit,
    pointers: &[String],
    paths: &impl IdPaths,
    names: &impl Naming,
) -> Option<String> {
    let nodes: Vec<&SceneNode> = pointers
        .iter()
        .map(|pointer| nodes::node(scene, pointer))
        .collect::<Option<_>>()?;
    Some(counted_label(&nodes, paths, names))
}

pub(crate) fn counted_label(
    nodes: &[&SceneNode],
    paths: &impl IdPaths,
    names: &impl Naming,
) -> String {
    if let [one] = nodes {
        return node_label(one, paths, names);
    }
    let kind = |node: &SceneNode| match node {
        SceneNode::Group(_) => "group".to_owned(),
        SceneNode::Module(module) => module.kind().tag().replace('_', " "),
    };
    let first = nodes.first().map(|node| kind(node));
    let of_one = first.filter(|first| nodes.iter().all(|node| kind(node) == *first));
    words::counted(nodes.len(), of_one.as_deref().unwrap_or("thing"))
}

/// Who lives by `life` and its rounds, each once.
fn life_names(life: &Life, paths: &impl IdPaths, names: &impl Naming) -> String {
    let mut who: Vec<String> = Vec::new();
    for what in life.shares().filter_map(|(_, share)| share.what) {
        let path = match what {
            LifeKind::Npc(npc) => paths.path_of(npc),
            LifeKind::Prop(prop) => paths.path_of(prop),
        };
        let name = names.called(path.unwrap_or_default());
        if !who.contains(&name) {
            who.push(name);
        }
    }
    who.join(" · ")
}

/// The one outline of `module` that a size may be given to where it is a box.
fn boxed_outline(module: &mut AreaModule) -> Option<&mut Vec<Pos<Meters>>> {
    match module {
        AreaModule::Life(life) => Some(&mut life.outline),
        AreaModule::Place(place) => match place.outlines.as_mut_slice() {
            [only] => Some(only),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a shape `across` pixels wide on the screen is big enough there to draw as it lies on
/// the terrain, rather than as one of the [`Dots`].
pub(crate) fn shows_shape(across: f32) -> bool {
    across >= SHAPE_PIXELS
}

/// Shapes too small on the screen to make out, each a dot where it lies, and as many as lie on
/// one dot's spot a single dot of their colour, so however many there are, no more are drawn than
/// the screen has room for.
#[derive(Default)]
pub(crate) struct Dots(HashSet<(i32, i32, [u8; 4])>);

impl Dots {
    /// Puts a dot at `at` in `mesh`, on the pixels of a screen of `pixels_per_point`.
    pub(crate) fn add(
        &mut self,
        mesh: &mut egui::Mesh,
        at: egui::Pos2,
        color: egui::Color32,
        pixels_per_point: f32,
    ) {
        let spot = (
            (at.x / DOT_PIXELS).floor() as i32,
            (at.y / DOT_PIXELS).floor() as i32,
            color.to_array(),
        );
        if self.0.insert(spot) {
            let dot = egui::Rect::from_center_size(at, egui::Vec2::splat(DOT_PIXELS));
            mesh.add_colored_rect(dot.round_to_pixels(pixels_per_point), color);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

/// A prop's footprint on the ground and, outside it, the outline walkers keep clear
/// of; a stake where the prop takes no ground.
pub(crate) fn draw_footprint(
    painter: &egui::Painter,
    canvas: &AreaCanvas,
    footprint: &Footprint,
    at: Pos<Meters>,
    yaw: Degrees,
    scale: f32,
    stroke: EStroke,
) {
    for line in footprint_lines(footprint, (at, yaw, scale), canvas.area().bodies.radius) {
        let points = if line.kind.closes() {
            canvas.closed(&line.points)
        } else {
            canvas.polyline(&line.points)
        };
        line.kind.draw(painter, points, stroke);
    }
}

/// What a module is marked with where it shows large enough: its lines on the ground, and the bulb
/// of one that is only a light, by how high it is over where it stands.
#[derive(Clone, Default, PartialEq)]
pub(super) struct MarkShape {
    pub lines: Vec<ShapeLine>,
    pub bulb: Option<(Pos<Meters>, Meters)>,
}

#[derive(Clone, PartialEq)]
pub(super) struct ShapeLine {
    pub points: Vec<Pos<Meters>>,
    pub kind: LineKind,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum LineKind {
    Open,
    /// Back to its start.
    Closed,
    /// Back to its start and fainter than the rest, in dashes this many pixels long and as far
    /// apart.
    Dashed(f32),
}

impl LineKind {
    /// Whether the line leads back to its start.
    pub fn closes(self) -> bool {
        !matches!(self, LineKind::Open)
    }

    /// The ink of the line of what is marked in `color`.
    pub fn inked(self, color: egui::Color32) -> egui::Color32 {
        match self {
            LineKind::Open | LineKind::Closed => color,
            LineKind::Dashed(_) => ui::ink::wash(color, 0.5),
        }
    }

    /// Draws the line that shows through `points`, its start among them again where it leads back
    /// there.
    pub fn draw(self, painter: &egui::Painter, points: Vec<egui::Pos2>, stroke: EStroke) {
        match self {
            LineKind::Open | LineKind::Closed => {
                painter.add(egui::Shape::line(points, stroke));
            }
            LineKind::Dashed(dash) => {
                let faint = EStroke::new(1.0, self.inked(stroke.color));
                ui::paint::dashed_line(painter, &points, faint, dash, dash);
            }
        }
    }
}

impl MarkShape {
    /// The shape of `module`, which takes `bounds` and stands as `prop`, on ground walked by bodies
    /// of `radius`.
    pub fn of(
        module: &AreaModule,
        bounds: Rect<Meters>,
        prop: Option<&PropDef>,
        radius: Meters,
    ) -> MarkShape {
        let closed = |points| ShapeLine {
            points,
            kind: LineKind::Closed,
        };
        let lines = match module {
            AreaModule::Thing(thing) => match prop {
                Some(def) if def.model.is_some() => {
                    footprint_lines(&def.footprint, (thing.at, thing.turn, thing.scale), radius)
                }
                Some(PropDef {
                    light: Some(light), ..
                }) => {
                    let reach = ShapeLine {
                        points: ring(thing.at, light.radius.0),
                        kind: LineKind::Dashed(6.0),
                    };
                    return MarkShape {
                        lines: vec![reach],
                        bulb: Some((thing.at, light.height)),
                    };
                }
                _ => vec![closed(ring(thing.at, 0.25))],
            },
            AreaModule::Place(place) => place.outlines.iter().cloned().map(closed).collect(),
            AreaModule::Life(life) if let Some((_, at)) = standing(life) => {
                vec![closed(ring(at, 0.35)), heading(at, life.facing, 0.7)]
            }
            _ => vec![closed(ring(bounds.center(), 0.35))],
        };
        MarkShape { lines, bulb: None }
    }
}

fn footprint_lines(
    footprint: &Footprint,
    (at, yaw, scale): (Pos<Meters>, Degrees, f32),
    radius: Meters,
) -> Vec<ShapeLine> {
    let outlines = footprint.outlines(at, yaw, scale);
    let mut lines = Vec::new();
    if outlines.is_empty() {
        lines.push(ShapeLine {
            points: ring(at, 0.25),
            kind: LineKind::Closed,
        });
    }
    for points in outlines.into_iter().filter(|outline| outline.len() >= 3) {
        let kept = field::kept_clear(&points, radius);
        lines.push(ShapeLine {
            points,
            kind: LineKind::Closed,
        });
        if !kept.is_empty() {
            lines.push(ShapeLine {
                points: kept,
                kind: LineKind::Dashed(4.0),
            });
        }
    }
    lines.push(heading(at, yaw, 0.5));
    lines
}

/// The line that shows which way something at `at` turned by `yaw` faces.
fn heading(at: Pos<Meters>, yaw: Degrees, long: f64) -> ShapeLine {
    ShapeLine {
        points: vec![at, at + yaw.rotate(Offset::new(0.0, -long))],
        kind: LineKind::Open,
    }
}

/// The points round a circle on the ground, close enough together to show round.
pub(super) fn ring(center: Pos<Meters>, radius: f64) -> Vec<Pos<Meters>> {
    let segments = ((radius * 8.0).ceil() as usize).clamp(16, 96);
    let along = |step: usize| std::f64::consts::TAU * step as f64 / segments as f64;
    (0..segments)
        .map(|step| {
            let (sin, cos) = along(step).sin_cos();
            center + Offset::new(radius * cos, radius * sin)
        })
        .collect()
}
