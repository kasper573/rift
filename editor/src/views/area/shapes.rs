use std::collections::HashSet;

use super::camera::AreaCanvas;
use super::draw::box_outline;
use super::nodes;
use engine::core::content::name_of;
use engine::core::geometry::boxed;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::prop::Footprint;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::soundscape::SoundOver;
use engine::systems::area::{AreaModule, LaidModule, Life, LifeKind, LifeShare, sixteenth};
use engine::systems::build::{Floor, WallRun};
use engine::systems::movement::field;
use engine::systems::npc::NpcId;
use engine::systems::way::Way;
use ui::egui;
use ui::egui::Stroke as EStroke;
use ui::words;

use crate::doc::SceneEdit;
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
        AreaModule::Script(_) => None,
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
        LaidModule::Fog(fog) => Some(fog.rect),
        LaidModule::Spawner(spawner) => spawner.within.bounds(),
        LaidModule::Population(lives) => lives.within.bounds(),
        LaidModule::Resident(resident) => Some(cell_rect(resident.at)),
        LaidModule::Script(_) => None,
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
                what: LifeKind::Npc(npc),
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

/// What a module is, said by its name or by what it names.
pub fn label(module: &AreaModule, paths: &impl IdPaths) -> String {
    let named = |path: Option<&str>| name_of(path.unwrap_or_default()).to_owned();
    let name = module.name().map(str::to_owned);
    match module {
        AreaModule::Life(life) => format!("{} living", life_names(life, paths)),
        AreaModule::Script(script) => format!("script {}", named(paths.path_of(script.script))),
        AreaModule::Place(_) => match name {
            Some(name) => format!("place {name}"),
            None => "place".to_owned(),
        },
        AreaModule::Group(copy) => {
            let group = named(paths.path_of(copy.based_on));
            name.unwrap_or_else(|| format!("copy of {group}"))
        }
        module => name.unwrap_or_else(|| kind_label(module, paths)),
    }
}

/// What a node reads as in a scene graph: its name, or what the module is of.
pub(crate) fn node_label(node: &SceneNode, paths: &impl IdPaths) -> String {
    if let Some(name) = node.name() {
        return name.to_owned();
    }
    match node {
        SceneNode::Group(_) => "group".to_owned(),
        SceneNode::Module(module) => kind_label(module, paths),
    }
}

/// What `module` is of: a thing its prop, a copy its saved group, a life who lives there.
fn kind_label(module: &AreaModule, paths: &impl IdPaths) -> String {
    let named = |path: Option<&str>| name_of(path.unwrap_or_default()).to_owned();
    match module {
        AreaModule::Thing(thing) => match thing.prop {
            Some(prop) => named(paths.path_of(prop)),
            None => "spot to click".to_owned(),
        },
        AreaModule::Life(life) => life_names(life, paths),
        AreaModule::Place(_) => "place".to_owned(),
        AreaModule::Script(script) => named(paths.path_of(script.script)),
        AreaModule::Group(copy) => named(paths.path_of(copy.based_on)),
        AreaModule::Wall(run) => named(paths.path_of(run.wall)),
        AreaModule::Floor(floor) => named(paths.path_of(floor.floor)),
        AreaModule::Way(way) => named(paths.path_of(way.way)),
        AreaModule::Building(building) => named(paths.path_of(building.building)),
    }
}

/// What the nodes of `scene` at `pointers` are in a sentence: one by its name, several counted,
/// by their kind where they are all of one.
pub(crate) fn nodes_label(
    scene: &SceneEdit,
    pointers: &[String],
    paths: &impl IdPaths,
) -> Option<String> {
    let nodes: Vec<&SceneNode> = pointers
        .iter()
        .map(|pointer| nodes::node(scene, pointer))
        .collect::<Option<_>>()?;
    Some(counted_label(&nodes, paths))
}

pub(crate) fn counted_label(nodes: &[&SceneNode], paths: &impl IdPaths) -> String {
    if let [one] = nodes {
        return node_label(one, paths);
    }
    let kind = |node: &SceneNode| match node {
        SceneNode::Group(_) => "group".to_owned(),
        SceneNode::Module(module) => module.kind().tag().replace('_', " "),
    };
    let first = nodes.first().map(|node| kind(node));
    let of_one = first.filter(|first| nodes.iter().all(|node| kind(node) == *first));
    words::counted(nodes.len(), of_one.as_deref().unwrap_or("thing"))
}

/// What a module node's row says after its name: where a warp leads, how many live somewhere,
/// where a point stands, or how big a shape is.
pub(crate) fn node_detail(module: &AreaModule, paths: &impl IdPaths) -> String {
    if let AreaModule::Thing(thing) = module
        && let Some((area, _)) = super::warps::warp_destinations(&thing.scripts, paths)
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
        AreaModule::Life(Life { at: Some(at), .. }) => point(*at),
        AreaModule::Life(Life {
            waves: Some(waves), ..
        }) => format!(
            "{} round{}",
            waves.rounds.len(),
            ui::words::plural(waves.rounds.len())
        ),
        AreaModule::Life(life) => match (life.count, life.per_square_km) {
            (Some(count), _) => format!("× {count}"),
            (None, Some(thick)) => format!("{} a km²", crate::forms::metres(f64::from(thick.0))),
            (None, None) => String::new(),
        },
        AreaModule::Thing(thing) => point(thing.at),
        AreaModule::Place(place) if place.outlines.is_empty() => "the whole area".to_owned(),
        AreaModule::Group(_) | AreaModule::Script(_) => String::new(),
        _ => bounds(module, None).map(size).unwrap_or_default(),
    }
}

/// Who lives by `life` and its rounds, each once.
fn life_names(life: &Life, paths: &impl IdPaths) -> String {
    let mut names: Vec<String> = Vec::new();
    for (_, share) in life.shares() {
        let path = match share.what {
            LifeKind::Npc(npc) => paths.path_of(npc),
            LifeKind::Prop(prop) => paths.path_of(prop),
        };
        let name = name_of(path.unwrap_or_default()).to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(" · ")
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
