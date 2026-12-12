use std::collections::HashSet;

use super::camera::AreaCanvas;
use engine::core::audio::soundscape::SoundscapeShape;
use engine::core::content::name_of;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::prop::Footprint;
use engine::systems::area::prop::Scatter;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, ObjectShape, sixteenth};
use engine::systems::build::{Floor, WallRun};
use engine::systems::liquid::LiquidLaid;
use engine::systems::movement::field;
use engine::systems::spawner::Spawns;
use engine::systems::way::Way;
use ui::egui;
use ui::egui::Stroke as EStroke;

use crate::project::IdPaths;

/// How many pixels across a shape's box must be on the screen before the shape is drawn.
const SHAPE_PIXELS: f32 = 12.0;
const DOT_PIXELS: f32 = 3.0;

/// Where `module` takes room on the map; a placement by what its blueprint brings, when known.
pub fn bounds(module: &AreaModule, placement_bounds: Option<Rect<Meters>>) -> Option<Rect<Meters>> {
    match module {
        AreaModule::Object(object) => Some(object.shape.bounds()),
        AreaModule::SafeZone(zone) => Some(zone.rect),
        AreaModule::Fog(bank) => Some(bank.rect),
        AreaModule::Soundscape(soundscape) => Some(soundscape.shape.bounds()),
        AreaModule::Prop(prop) => Some(cell_rect(prop.at)),
        AreaModule::Scatter(scatter) => Some(scatter.region),
        AreaModule::Light(light) => Some(cell_rect(light.at)),
        AreaModule::Blueprint(placement) => {
            placement_bounds.or_else(|| Some(cell_rect(placement.at)))
        }
        AreaModule::Spawner(spawner) => spawner.within,
        AreaModule::Habitat(habitat) => habitat.within,
        AreaModule::Resident(resident) => Some(cell_rect(resident.at)),
        AreaModule::Script(_) => None,
        AreaModule::CharacterPlace(place) => Some(cell_rect(place.at)),
        AreaModule::Overlook(overlook) => Some(cell_rect(overlook.eye)),
        AreaModule::Building(building) => Some(cell_rect(building.at)),
        AreaModule::Liquid(LiquidLaid::Body { at, .. }) => Some(cell_rect(*at)),
        AreaModule::Liquid(
            LiquidLaid::Path { points, .. } | LiquidLaid::Dry { outline: points },
        )
        | AreaModule::Floor(Floor {
            outline: points, ..
        })
        | AreaModule::Wall(WallRun { points, .. })
        | AreaModule::Way(Way { points, .. }) => Some(Rect::from_points(points.iter().copied())),
        AreaModule::Climb(climb) => Some(Rect::from_points([climb.foot, climb.top])),
        AreaModule::Region(region) => {
            let mut points = region.border.iter().copied();
            let first = points.next()?;
            Some(points.fold(Rect::new(first, Size::zero()), |rect, at| {
                rect.union(&Rect::new(at, Size::zero()))
            }))
        }
    }
}

pub(crate) fn is_ellipse(module: &AreaModule) -> bool {
    matches!(
        module,
        AreaModule::Soundscape(soundscape) if matches!(soundscape.shape, SoundscapeShape::Ellipse(_))
    )
}

pub(crate) fn is_point(module: &AreaModule) -> bool {
    match module {
        AreaModule::Object(object) => matches!(object.shape, ObjectShape::Point(_)),
        AreaModule::Resident(_)
        | AreaModule::Prop(_)
        | AreaModule::Light(_)
        | AreaModule::CharacterPlace(_)
        | AreaModule::Overlook(_) => true,
        _ => false,
    }
}

pub(crate) fn cell_rect(at: Pos<Meters>) -> Rect<Meters> {
    Rect::new(at - Offset::new(0.5, 0.5), Size::splat(1.0))
}

/// Sizes the box of `module` `w` by `h`, snapped to sixteenths of a metre, when it has one.
pub fn resize(module: &mut AreaModule, w: f64, h: f64) {
    let size = Size::new(sixteenth(w.max(0.0625)), sixteenth(h.max(0.0625)));
    if let Some(rect) = sized_rect(module) {
        rect.size = size;
    }
}

pub(crate) fn has_size(module: &AreaModule) -> bool {
    match module {
        AreaModule::Object(object) => matches!(object.shape, ObjectShape::Rect(_)),
        AreaModule::Soundscape(_)
        | AreaModule::SafeZone(_)
        | AreaModule::Fog(_)
        | AreaModule::Scatter(_) => true,
        AreaModule::Spawner(spawner) => spawner.within.is_some(),
        AreaModule::Habitat(habitat) => habitat.within.is_some(),
        _ => false,
    }
}

/// Turns `module` a quarter turn, clockwise or counter, when it has a way to face: a placement, a
/// prop, an object or a resident.
pub fn turn(module: &mut AreaModule, clockwise: bool) {
    let quarter = Degrees(if clockwise { 90.0 } else { -90.0 });
    let turned = |yaw: Degrees| Degrees((yaw.0 + quarter.0).rem_euclid(360.0));
    match module {
        AreaModule::Blueprint(placement) => placement.yaw = turned(placement.yaw),
        AreaModule::Prop(prop) => prop.yaw = turned(prop.yaw),
        AreaModule::Object(object) => object.yaw = turned(object.yaw),
        AreaModule::Resident(resident) => resident.facing = turned(resident.facing),
        _ => {}
    }
}

/// What a module is, said by what it names.
pub fn label(module: &AreaModule, paths: &impl IdPaths) -> String {
    let named = |path: Option<&str>| name_of(path.unwrap_or_default()).to_owned();
    match module {
        AreaModule::Object(object) => object
            .name
            .as_ref()
            .map_or("object".to_owned(), |name| format!("object {name}")),
        AreaModule::Blueprint(placement) => {
            format!("{} placement", named(paths.path_of(placement.blueprint)))
        }
        AreaModule::Spawner(spawner) => {
            format!(
                "{} × {}",
                spawned_names(spawner.shares().map(|share| share.what), paths),
                spawner.most_at_once()
            )
        }
        AreaModule::Habitat(habitat) => format!(
            "{} habitat",
            spawned_names(habitat.spawns.iter().map(|share| share.what), paths)
        ),
        AreaModule::Resident(resident) => {
            format!("resident {}", named(paths.path_of(resident.npc)))
        }
        AreaModule::Prop(prop) => format!("prop {}", named(paths.path_of(prop.prop))),
        AreaModule::Scatter(scatter) => format!("scatter of {}", scatter_names(scatter, paths)),
        AreaModule::Script(script) => format!("script {}", named(paths.path_of(script.script))),
        AreaModule::Region(region) => format!("region {}", region.name),
        other => other.kind().tag().replace('_', " "),
    }
}

/// What a node reads as in a scene graph: its label, or what the module is: a placement its
/// blueprint, a resident its npc, a prop its file.
pub(crate) fn node_label(node: &SceneNode, paths: &impl IdPaths) -> String {
    if let Some(label) = node.label() {
        return label.to_owned();
    }
    let named = |path: Option<&str>| name_of(path.unwrap_or_default()).to_owned();
    let module = match node {
        SceneNode::Folder(_) => return "folder".to_owned(),
        SceneNode::Module(module) => &module.module,
    };
    match module {
        AreaModule::Object(object) => object.name.clone().unwrap_or_else(|| "object".to_owned()),
        AreaModule::Resident(resident) => named(paths.path_of(resident.npc)),
        AreaModule::Spawner(spawner) => {
            spawned_names(spawner.shares().map(|share| share.what), paths)
        }
        AreaModule::Habitat(habitat) => {
            spawned_names(habitat.spawns.iter().map(|share| share.what), paths)
        }
        AreaModule::Prop(prop) => named(paths.path_of(prop.prop)),
        AreaModule::Scatter(scatter) => scatter_names(scatter, paths),
        AreaModule::Script(script) => named(paths.path_of(script.script)),
        AreaModule::Blueprint(placement) => named(paths.path_of(placement.blueprint)),
        other => other.kind().tag().replace('_', " "),
    }
}

/// What a module node's row says after its name: where a warp leads, how many a spawner keeps,
/// where a point stands, or how big a shape is.
pub(crate) fn node_detail(module: &AreaModule, paths: &impl IdPaths) -> String {
    if let AreaModule::Object(object) = module
        && let Some((area, _)) = super::warps::warp_destinations(object, paths)
            .into_iter()
            .next()
    {
        return format!("→ {}", name_of(&area));
    }
    let size = |rect: Rect<Meters>| {
        format!(
            "{} × {}",
            crate::forms::metres(rect.size.width),
            crate::forms::metres(rect.size.height)
        )
    };
    let point = |at: Pos<Meters>| {
        format!(
            "{}, {}",
            crate::forms::metres(at.x),
            crate::forms::metres(at.y)
        )
    };
    match module {
        AreaModule::Spawner(spawner) => format!("× {}", spawner.most_at_once()),
        AreaModule::Habitat(habitat) => format!("{} per km²", habitat.per_square_km.0),
        AreaModule::Resident(resident) => point(resident.at),
        AreaModule::Prop(prop) => point(prop.at),
        AreaModule::Light(light) => point(light.at),
        AreaModule::Scatter(scatter) => format!("× {}", scatter.count()),
        AreaModule::Object(object) if is_point(module) => point(object.shape.bounds().center()),
        AreaModule::Blueprint(_) | AreaModule::Script(_) => String::new(),
        _ => bounds(module, None).map(size).unwrap_or_default(),
    }
}

fn spawned_names(spawns: impl Iterator<Item = Spawns>, paths: &impl IdPaths) -> String {
    let mut names: Vec<String> = spawns
        .map(|what| match what {
            Spawns::Npc { npc } => name_of(paths.path_of(npc).unwrap_or_default()).to_owned(),
            Spawns::Resource { resource } => {
                name_of(paths.path_of(resource).unwrap_or_default()).to_owned()
            }
        })
        .collect();
    let mut seen = Vec::new();
    names.retain(|name| {
        let first = !seen.contains(name);
        seen.push(name.clone());
        first
    });
    names.join(" · ")
}

fn scatter_names(scatter: &Scatter, paths: &impl IdPaths) -> String {
    let names: Vec<String> = scatter
        .props
        .iter()
        .map(|prop| name_of(paths.path_of(*prop).unwrap_or_default()).to_owned())
        .collect();
    match names.as_slice() {
        [] => "nothing".to_owned(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

fn sized_rect(module: &mut AreaModule) -> Option<&mut Rect<Meters>> {
    match module {
        AreaModule::Object(object) => match &mut object.shape {
            ObjectShape::Rect(rect) => Some(rect),
            ObjectShape::Point(_) => None,
        },
        AreaModule::Soundscape(soundscape) => match &mut soundscape.shape {
            SoundscapeShape::Rect(rect) | SoundscapeShape::Ellipse(rect) => Some(rect),
        },
        AreaModule::SafeZone(zone) => Some(&mut zone.rect),
        AreaModule::Fog(bank) => Some(&mut bank.rect),
        AreaModule::Scatter(scatter) => Some(&mut scatter.region),
        AreaModule::Spawner(spawner) => spawner.within.as_mut(),
        AreaModule::Habitat(habitat) => habitat.within.as_mut(),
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
    pub(crate) fn add(&mut self, painter: &egui::Painter, at: egui::Pos2, color: egui::Color32) {
        let spot = (
            (at.x / DOT_PIXELS).floor() as i32,
            (at.y / DOT_PIXELS).floor() as i32,
            color.to_array(),
        );
        if self.0.insert(spot) {
            painter.rect_filled(
                egui::Rect::from_center_size(at, egui::Vec2::splat(DOT_PIXELS)),
                0.0,
                color,
            );
        }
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
    let outlines = footprint.outlines(at, yaw, scale);
    if outlines.is_empty() {
        painter.add(egui::Shape::closed_line(canvas.circle(at, 0.25), stroke));
    }
    let clear = EStroke::new(1.0, ui::ink::wash(stroke.color, 0.5));
    for outline in outlines.iter().filter(|outline| outline.len() >= 3) {
        painter.add(egui::Shape::closed_line(canvas.closed(outline), stroke));
        let kept = field::kept_clear(outline, canvas.area().bodies.radius);
        if !kept.is_empty() {
            ui::paint::dashed_line(painter, &canvas.closed(&kept), clear, 4.0, 4.0);
        }
    }
    let heading = at + yaw.rotate(engine::core::math::Offset::new(0.0, -0.5));
    painter.add(egui::Shape::line(canvas.polyline(&[at, heading]), stroke));
}
