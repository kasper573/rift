use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy_app::App;
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;
use crate::core::content::{Content, ContentProblem, Loading, serial};
use crate::core::geometry::inside_outline;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::par;
use crate::core::script::condition::CompiledCondition;
use crate::core::script::owner_site;
use crate::core::script::{
    Behaviour, EventDef, EventKind, Expr, Instances, Owner, OwnerRow, ReachDef, RunnerKind,
    ScriptEvent, Scripts, Vocabulary,
};
use crate::core::spatial::SpatialIndex;
use crate::core::tick::{Cached, Planner};
use crate::core::units::{Degrees, Meters, StoreyPos};
use crate::systems::WorldArea;
use crate::systems::actor::Name as ActorName;
use crate::systems::area::AreaDef;
use crate::systems::area::LaidModule;
use crate::systems::area::Place;
use crate::systems::area::PropId;
use crate::systems::area::group::CopyKey;
use crate::systems::area::meant;
use crate::systems::area::prop::{PropDef, PropLight, PropPlacement};
use crate::systems::area::{self, AreaId, AreaTag};
use crate::systems::area::{OBJECT_RUNNER, Started, warp};
use crate::systems::interact::{Interactive, ThingUse, UseMarks};
use crate::systems::movement::Position;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::npc::Npc;
use crate::systems::npc::NpcId;
use crate::systems::player::PlayedBy;
use crate::systems::status::{ActiveAspects, Statuses};
use crate::systems::visibility::Presence;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate_once::<AreaObject>();
}

/// A thing of an area with something of its own to it: a use, something it does, or hours it is
/// there.
#[derive(Clone, PartialEq, Serialize)]
pub struct ObjectDef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How it is used and what is read over it.
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub used: Option<ThingUse>,
    pub shape: ObjectShape,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<PropId>,
    /// How far its look is turned, as a placed prop's is.
    #[serde(skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    #[serde(skip_serializing_if = "serial::is_one_f32")]
    pub scale: f32,
    /// How far its foot stands from the ground.
    #[serde(skip_serializing_if = "Meters::is_zero")]
    pub rise: Meters,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<Expr>,
    /// What it does: what it says itself, or what its look does.
    #[serde(skip_serializing_if = "Behaviour::is_empty")]
    pub behaviour: Behaviour,
    /// Whether it says that itself, rather than doing what its look does.
    #[serde(skip)]
    pub does_its_own: bool,
}

impl ObjectDef {
    /// One that only does `behaviour` over `shape`.
    pub fn over(shape: ObjectShape, behaviour: Behaviour) -> ObjectDef {
        ObjectDef {
            name: None,
            used: None,
            shape,
            look: None,
            yaw: Degrees(0.0),
            scale: 1.0,
            rise: Meters(0.0),
            shown: None,
            behaviour,
            does_its_own: true,
        }
    }

    /// What players read over it.
    pub fn title(&self) -> Option<&str> {
        self.used.as_ref()?.title.as_deref()
    }

    /// The prop it looks like, where it stands.
    pub fn looks(&self) -> Option<PropPlacement> {
        Some(PropPlacement {
            prop: self.look?,
            at: self.shape.center(),
            yaw: self.yaw,
            scale: self.scale,
            rise: self.rise,
        })
    }

    /// The object standing as the prop it looks like, which keeps the ground under it as that
    /// prop placed there would. An object shown only to some stands as none: the ground is
    /// everyone's alike.
    pub fn standing(&self) -> Option<PropPlacement> {
        self.looks().filter(|_| self.shown.is_none())
    }

    pub fn display_name(&self, index: u32) -> String {
        self.name
            .clone()
            .or_else(|| self.title().map(str::to_owned))
            .unwrap_or_else(|| format!("object {index}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectShape {
    Point(Pos<Meters>),
    Rect(Rect<Meters>),
    /// Everywhere within any of its rings of points, as what a place does runs.
    Outlines(Arc<[Vec<Pos<Meters>>]>),
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ShapeRow {
    #[schemars(transform = SchemaMark::Pos.with(true))]
    Point { x: f64, y: f64 },
    #[schemars(transform = SchemaMark::Rect.with(true))]
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Outlines {
        #[schemars(with = "Vec<Vec<serial::PosRow>>")]
        #[serde(
            serialize_with = "serial::parts",
            deserialize_with = "serial::parts_from"
        )]
        outlines: Vec<Vec<Pos<Meters>>>,
    },
}

/// The wire form: externally tagged, so a binary format needs no self-description to read it.
#[derive(Serialize, Deserialize)]
enum ShapeWire {
    Point(f64, f64),
    Rect(f64, f64, f64, f64),
    Outlines(Vec<Vec<(f64, f64)>>),
}

impl Serialize for ObjectShape {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return ShapeRow::from(self.clone()).serialize(serializer);
        }
        match self {
            ObjectShape::Point(point) => ShapeWire::Point(point.x, point.y),
            ObjectShape::Rect(rect) => ShapeWire::Rect(
                rect.origin.x,
                rect.origin.y,
                rect.size.width,
                rect.size.height,
            ),
            ObjectShape::Outlines(outlines) => ShapeWire::Outlines(
                (outlines.iter())
                    .map(|outline| outline.iter().map(|at| (at.x, at.y)).collect())
                    .collect(),
            ),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ObjectShape {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ObjectShape, D::Error> {
        if deserializer.is_human_readable() {
            return ShapeRow::deserialize(deserializer).map(ObjectShape::from);
        }
        Ok(match ShapeWire::deserialize(deserializer)? {
            ShapeWire::Point(x, y) => ObjectShape::Point(Pos::new(x, y)),
            ShapeWire::Rect(x, y, w, h) => {
                ObjectShape::Rect(Rect::new(Pos::new(x, y), Size::new(w, h)))
            }
            ShapeWire::Outlines(outlines) => ObjectShape::Outlines(
                (outlines.into_iter())
                    .map(|outline| outline.into_iter().map(|(x, y)| Pos::new(x, y)).collect())
                    .collect(),
            ),
        })
    }
}

impl JsonSchema for ObjectShape {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ObjectShape")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        ShapeRow::json_schema(generator)
    }

    fn inline_schema() -> bool {
        true
    }
}

impl From<ShapeRow> for ObjectShape {
    fn from(row: ShapeRow) -> ObjectShape {
        match row {
            ShapeRow::Point { x, y } => ObjectShape::Point(Pos::new(x, y)),
            ShapeRow::Rect { x, y, w, h } => {
                ObjectShape::Rect(Rect::new(Pos::new(x, y), Size::new(w, h)))
            }
            ShapeRow::Outlines { outlines } => ObjectShape::Outlines(outlines.into()),
        }
    }
}

impl From<ObjectShape> for ShapeRow {
    fn from(shape: ObjectShape) -> ShapeRow {
        match shape {
            ObjectShape::Point(point) => ShapeRow::Point {
                x: point.x,
                y: point.y,
            },
            ObjectShape::Rect(rect) => ShapeRow::Rect {
                x: rect.origin.x,
                y: rect.origin.y,
                w: rect.size.width,
                h: rect.size.height,
            },
            ObjectShape::Outlines(outlines) => ShapeRow::Outlines {
                outlines: outlines.to_vec(),
            },
        }
    }
}

impl ObjectShape {
    /// Whether `at` stands on the object: within the square metre around a point, or in a rect.
    pub fn covers(&self, at: Pos<Meters>) -> bool {
        match self {
            ObjectShape::Point(point) => {
                (at.x - point.x).abs() <= 0.5 && (at.y - point.y).abs() <= 0.5
            }
            ObjectShape::Rect(rect) => rect.contains(at),
            ObjectShape::Outlines(outlines) => {
                outlines.iter().any(|outline| inside_outline(outline, at))
            }
        }
    }

    pub fn origin(&self) -> Pos<Meters> {
        match self {
            ObjectShape::Point(point) => *point,
            ObjectShape::Rect(rect) => rect.origin,
            ObjectShape::Outlines(_) => self.bounds().origin,
        }
    }

    pub fn center(&self) -> Pos<Meters> {
        match self {
            ObjectShape::Point(point) => *point,
            ObjectShape::Rect(rect) => rect.center(),
            ObjectShape::Outlines(_) => self.bounds().center(),
        }
    }

    pub fn bounds(&self) -> Rect<Meters> {
        match self {
            ObjectShape::Point(point) => {
                Rect::new(*point - Offset::new(0.5, 0.5), Size::new(1.0, 1.0))
            }
            ObjectShape::Rect(rect) => *rect,
            ObjectShape::Outlines(outlines) => {
                Rect::from_points(outlines.iter().flatten().copied())
            }
        }
    }

    pub fn overlaps(&self, other: &ObjectShape) -> bool {
        let a = self.bounds();
        let b = other.bounds();
        a.origin.x < b.origin.x + b.size.width
            && b.origin.x < a.origin.x + a.size.width
            && a.origin.y < b.origin.y + b.size.height
            && b.origin.y < a.origin.y + a.size.height
    }
}

/// An object standing in an area. `index` is its place among the modules of the area's scene;
/// one a script spawned has none.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AreaObject {
    pub index: Option<u32>,
    pub name: Option<String>,
    pub title: Option<String>,
    /// Whether its title hangs over it on a plate.
    pub nameplate: bool,
    pub shape: ObjectShape,
    pub look: Option<String>,
    /// How far its look is turned, as a placed prop's is.
    pub yaw: Degrees,
    /// How many times its look's own size it is.
    pub scale: f32,
    /// How far its foot stands from the ground.
    pub rise: Meters,
    pub warp: Option<Place>,
}

impl AreaObject {
    /// How it stands as its look, with the light that shines from it, where the area
    /// `shown` can't light and sound it as it does what always stands in it: one a step stood, or one there only for some.
    pub(super) fn of_its_own(
        &self,
        content: &Content,
        shown: AreaId,
    ) -> Option<(PropPlacement, Option<PropLight>)> {
        let prop = content.by_path::<PropDef>(self.look.as_deref()?)?;
        let light = match self.index {
            None => prop.get(content).light.clone(),
            Some(index) => {
                let placed = area::placed(content, shown).get(index as usize)?;
                match &placed.module {
                    LaidModule::Object(object) if object.shown.is_some() => placed.light.clone(),
                    _ => return None,
                }
            }
        };
        let stands = PropPlacement {
            prop,
            at: self.shape.center(),
            yaw: self.yaw,
            scale: self.scale,
            rise: self.rise,
        };
        Some((stands, light))
    }
}

#[derive(Component, Default, Clone, PartialEq)]
pub struct ObjectContact {
    inside: Vec<Entity>,
    standing: Vec<Entity>,
}

/// The objects of the area's scene standing in the world, by their place among its modules.
#[derive(Resource, Default)]
pub struct PlacedObjects(HashMap<u32, Entity>);

/// Stands the object the area's scene places at `index` among its modules.
pub fn spawn_placed(world: &mut World, index: u32) {
    let zone = world.resource::<WorldArea>().0;
    let content = world.resource::<Content>().clone();
    let placed = &area::placed(&content, zone)[index as usize];
    let LaidModule::Object(object) = &placed.module else {
        return;
    };
    let standing = AreaObject {
        index: Some(index),
        name: object.name.clone(),
        title: object.title().map(str::to_owned),
        nameplate: object.used.as_ref().is_some_and(|used| used.plate),
        shape: object.shape.clone(),
        look: object.look.map(|look| look.path(&content).to_owned()),
        yaw: object.yaw,
        scale: object.scale,
        rise: object.rise,
        warp: None,
    };
    let owner = OwnerRow::of_object(zone, placed.key);
    let stood = stand(world, standing, owner, object.used.as_ref());
    if let Some(shown) = &object.shown {
        world
            .entity_mut(stood)
            .insert(Presence::When(CompiledCondition::new(&content, shown)));
    }
    world.resource_mut::<PlacedObjects>().0.insert(index, stood);
}

/// Takes the object the area's scene places at `index` among its modules out of the world,
/// where it stands still.
pub fn remove_placed(world: &mut World, index: u32) {
    let stood = world.resource_mut::<PlacedObjects>().0.remove(&index);
    if let Some(object) = stood.filter(|object| world.get_entity(*object).is_ok()) {
        remove(world, object);
    }
}

/// Stands an object in the area this world serves, running the scripts of `row` and used as `used`
/// says, or as those scripts do without: one of the area's scene, or one a script spawned.
pub fn stand(
    world: &mut World,
    object: AreaObject,
    row: OwnerRow,
    used: Option<&ThingUse>,
) -> Entity {
    let zone = world.resource::<WorldArea>().0;
    let scripts = world.resource::<Scripts>().clone();
    let procedures = scripts.of(row).to_vec();
    let content = world.resource::<Content>();
    let interactive = match used {
        Some(used) => used.answered(content, &procedures),
        None if row.kind == NPC_RUNNER => Interactive::of(content, &procedures),
        None => None,
    };
    let warp = warp::warp_by(&scripts, row);
    // A warp is seen though nothing stands there, so a player's client knows where stepping
    // takes them somewhere.
    let seen =
        object.look.is_some() || object.title.is_some() || interactive.is_some() || warp.is_some();
    let title = object.title.clone();
    let mut entity = world.spawn((
        Position::at(match &object.shape {
            ObjectShape::Point(point) => *point,
            shape => {
                let bounds = shape.bounds();
                Pos::new(
                    bounds.origin.x + bounds.size.width / 2.0 - 0.5,
                    bounds.origin.y + bounds.size.height - 1.0,
                )
            }
        }),
        AreaTag { area: zone },
        AreaObject { warp, ..object },
        Statuses::default(),
        ActiveAspects::default(),
    ));
    if seen {
        entity.insert(bevy_replication::Replicated);
    }
    if let Some(title) = title {
        entity.insert(ActorName { name: title });
    }
    if let Some(interactive) = interactive {
        entity.insert(interactive);
    }
    if let Some(used) = used.filter(|used| !used.marks.is_empty()) {
        entity.insert(UseMarks(used.marks.clone()));
    }
    let id = entity.id();
    let owner = Owner::Entity(OBJECT_RUNNER, id);
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures);
    instances.raise(owner, EventKind::of::<Started>(), None, Vec::new(), |_| {
        true
    });
    id
}

/// Takes an object out of the world, its scripts with it.
pub fn remove(world: &mut World, object: Entity) {
    world
        .resource_mut::<Instances>()
        .remove_owner(Owner::Entity(OBJECT_RUNNER, object));
    world.despawn(object);
}

/// The object `asker` means by `name` in `area`: the one of its own copy of a saved group, else the
/// area's own, else one of any copy.
pub fn named(world: &World, area: AreaId, name: &str, asker: Option<Entity>) -> Option<Entity> {
    let within = meant::own_copy(world, asker, |module| meant::is_thing(module, name));
    world
        .iter_entities()
        .filter(|entity| {
            entity.get::<AreaTag>().is_some_and(|tag| tag.area == area)
                && entity
                    .get::<AreaObject>()
                    .is_some_and(|object| object.name.as_deref() == Some(name))
        })
        .map(|entity| (entity.id(), meant::brought_by(world, entity.id())))
        .filter(|(_, copy)| within.is_none() || *copy == within)
        .min_by_key(|(_, copy)| copy.is_some())
        .map(|(entity, _)| entity)
}

/// Whether `actor` stands in the object `asker` means by `name`.
pub fn inside(world: &World, actor: Entity, name: &str, asker: Option<Entity>) -> bool {
    let Some(tag) = world.get::<AreaTag>(actor) else {
        return false;
    };
    let Some(at) = world.get::<Position>(actor) else {
        return false;
    };
    named(world, tag.area, name, asker)
        .and_then(|object| world.get::<AreaObject>(object))
        .is_some_and(|object| object.shape.covers(at.pos))
}

pub fn shape_of(world: &World, object: Entity) -> Option<ObjectShape> {
    world
        .get::<AreaObject>(object)
        .map(|object| object.shape.clone())
}

/// Tells every object and every npc watching for it who stepped onto it, into it or out of it,
/// on each replication tick: where every actor stands against the objects is found on every
/// core from the world as the tick found it, then raised in the order the actors were found.
#[derive(Default)]
pub struct TrackUnderfoot {
    actors: Cached<(Entity, &'static Position, &'static AreaTag), Actors>,
    objects: Cached<(Entity, &'static AreaObject, &'static AreaTag), ()>,
    watchers: Vec<Watcher>,
    placed: Vec<Placed>,
    crossings: Vec<FootingChange>,
}

/// Players and npcs: whatever stands on objects.
type Actors = Or<(With<PlayedBy>, With<Npc>)>;

impl Planner for TrackUnderfoot {
    fn prepare(&mut self, world: &mut World) {
        self.actors.ready(world);
        self.objects.ready(world);
    }

    fn plan(&mut self, world: &World) {
        self.crossings.clear();
        if !crate::systems::replication_tick(world) {
            return;
        }
        self.watchers = watchers(world);
        let instances = world.resource::<Instances>();
        let crossing: HashSet<Entity> = [EventKind::of::<Entered>(), EventKind::of::<Left>()]
            .iter()
            .flat_map(|kind| instances.owners_answering(*kind))
            .filter_map(|owner| match owner {
                Owner::Entity(OBJECT_RUNNER, object) => Some(*object),
                _ => None,
            })
            .collect();
        let watchers = &self.watchers;
        let watched = |object: &AreaObject, area: AreaId| {
            watchers.iter().any(|watcher| {
                watcher.area == area && object.name.as_ref() == Some(&watcher.object)
            })
        };
        self.placed = self
            .objects
            .query(world)
            .iter()
            .filter(|(entity, object, tag)| crossing.contains(entity) || watched(object, tag.area))
            .map(|(entity, object, tag)| Placed {
                entity,
                name: object.name.clone(),
                shape: object.shape.clone(),
                area: tag.area,
            })
            .collect();
        if self.placed.is_empty() {
            return;
        }
        let placed = &self.placed;
        let mut filed = SpatialIndex::new(OBJECT_CELL);
        filed.refile(placed.iter().map(|object| object.shape.bounds()));
        let positions: Vec<(Entity, Pos<Meters>, AreaId)> = self
            .actors
            .query(world)
            .iter()
            .map(|(entity, at, tag)| (entity, at.pos, tag.area))
            .collect();
        self.crossings = positions
            .par_iter()
            .with_min_len(par::grain(world, positions.len()))
            .filter_map(|&(actor, at, area_id)| {
                let mut now: Vec<Entity> = filed
                    .within(Rect::new(at, Size::zero()))
                    .map(|index| &placed[index])
                    .filter(|object| object.area == area_id && object.shape.covers(at))
                    .filter(|object| {
                        crate::systems::visibility::present(world, object.entity, actor)
                    })
                    .map(|object| object.entity)
                    .collect();
                now.sort_unstable();
                let before = world.get::<ObjectContact>(actor);
                let (stood, inside): (&[Entity], &[Entity]) =
                    before.map_or((&[], &[]), |before| (&before.standing, &before.inside));
                let standing = standing_on(world, actor, stood, &now);
                (now != inside || standing != stood).then_some(FootingChange {
                    actor,
                    is_npc: world.get::<Npc>(actor).is_some(),
                    now,
                    standing,
                })
            })
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for crossing in self.crossings.drain(..) {
            let FootingChange {
                actor,
                is_npc,
                now,
                standing,
            } = crossing;
            let before = world
                .get::<ObjectContact>(actor)
                .cloned()
                .unwrap_or_default();
            let (stood, stepped) = (EventKind::of::<StoodOn>(), EventKind::of::<SteppedOff>());
            let turns = [
                (&standing, &before.standing, stood),
                (&before.standing, &standing, stepped),
            ];
            for (there, not_there, kind) in turns {
                for object in there.iter().filter(|object| !not_there.contains(object)) {
                    let (placed, watchers) = (&self.placed, &self.watchers);
                    raise_standing(world, placed, watchers, kind, *object, actor, is_npc);
                }
            }
            for object in now.iter().filter(|object| !before.inside.contains(object)) {
                raise_crossing(world, *object, EventKind::of::<Entered>(), actor, is_npc);
            }
            for object in before.inside.iter().filter(|object| !now.contains(object)) {
                raise_crossing(world, *object, EventKind::of::<Left>(), actor, is_npc);
            }
            world.entity_mut(actor).insert(ObjectContact {
                inside: now,
                standing,
            });
        }
    }
}

/// The cells the tracked objects are filed by: about an object's size, so an actor's spot reaches
/// few.
const OBJECT_CELL: Meters = Meters(8.0);

/// Where an actor stands this tick, found to differ from where it stood.
struct FootingChange {
    actor: Entity,
    is_npc: bool,
    now: Vec<Entity>,
    standing: Vec<Entity>,
}

fn standing_on(
    world: &World,
    actor: Entity,
    standing: &[Entity],
    inside: &[Entity],
) -> Vec<Entity> {
    if crate::systems::movement::moving(world, actor) {
        standing
            .iter()
            .copied()
            .filter(|object| inside.contains(object))
            .collect()
    } else {
        inside.to_vec()
    }
}

struct Placed {
    entity: Entity,
    name: Option<String>,
    shape: ObjectShape,
    area: AreaId,
}

struct Watcher {
    npc: Entity,
    area: AreaId,
    object: String,
    /// The copy of a saved group it watches the object of, where its own holds one so named.
    within: Option<CopyKey>,
    /// Which of the two it watches for: someone coming to stand there, or stepping off.
    kind: EventKind,
}

fn watchers(world: &World) -> Vec<Watcher> {
    let instances = world.resource::<Instances>();
    let mut watchers = Vec::new();
    for kind in [EventKind::of::<StoodOn>(), EventKind::of::<SteppedOff>()] {
        for owner in instances.owners_answering(kind) {
            let Owner::Entity(NPC_RUNNER, npc) = *owner else {
                continue;
            };
            let Some(area) = world.get::<AreaTag>(npc).map(|tag| tag.area) else {
                continue;
            };
            for event in instances.entries(*owner, kind) {
                if let Some((_, object)) = watched(event) {
                    watchers.push(Watcher {
                        npc,
                        area,
                        object: object.to_owned(),
                        within: meant::own_copy(world, Some(npc), |module| {
                            meant::is_thing(module, object)
                        }),
                        kind,
                    });
                }
            }
        }
    }
    watchers
}

/// Whom an npc's event of a stand concerns, and the object it names.
fn watched(event: &ScriptEvent) -> Option<(Who, &str)> {
    let stood = event
        .downcast_ref::<StoodOn>()
        .map(|stood| (stood.by, stood.object.as_str()));
    let stepped = || {
        event
            .downcast_ref::<SteppedOff>()
            .map(|stepped| (stepped.by, stepped.object.as_str()))
    };
    stood.or_else(stepped)
}

fn raise_standing(
    world: &mut World,
    placed: &[Placed],
    watchers: &[Watcher],
    kind: EventKind,
    object: Entity,
    actor: Entity,
    is_npc: bool,
) {
    let Some(stood) = placed.iter().find(|placed| placed.entity == object) else {
        return;
    };
    let Some(name) = stood.name.clone() else {
        return;
    };
    let copy = meant::brought_by(world, object);
    let mut instances = world.resource_mut::<Instances>();
    for watcher in watchers
        .iter()
        .filter(|watcher| {
            watcher.kind == kind && watcher.area == stood.area && watcher.object == name
        })
        .filter(|watcher| watcher.within.is_none() || watcher.within == copy)
    {
        let name = name.clone();
        instances.raise(
            Owner::Entity(NPC_RUNNER, watcher.npc),
            kind,
            Some(actor),
            Vec::new(),
            move |event| {
                watched(event).is_some_and(|(by, object)| object == name && by.admits(is_npc))
            },
        );
    }
}

fn raise_crossing(world: &mut World, object: Entity, kind: EventKind, actor: Entity, is_npc: bool) {
    world.resource_mut::<Instances>().raise(
        Owner::Entity(OBJECT_RUNNER, object),
        kind,
        Some(actor),
        Vec::new(),
        move |event| {
            event
                .downcast_ref::<Entered>()
                .map(|crossed| crossed.by)
                .or_else(|| event.downcast_ref::<Left>().map(|crossed| crossed.by))
                .is_some_and(|by| by.admits(is_npc))
        },
    );
}

/// Whom a crossing or a stand concerns.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Characters,
    Npcs,
    Anyone,
}

impl Who {
    pub fn admits(self, is_npc: bool) -> bool {
        match self {
            Who::Characters => !is_npc,
            Who::Npcs => is_npc,
            Who::Anyone => true,
        }
    }
}

const CROSSED: &[RunnerKind] = &[OBJECT_RUNNER, super::AREA_RUNNER];

/// Someone walked into an object's shape, or the area's.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Entered {
    pub by: Who,
}

/// Someone walked out of an object's shape, or the area's.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Left {
    pub by: Who,
}

/// Someone stands on the object named `object`: an npc's script watches it.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct StoodOn {
    pub by: Who,
    pub object: String,
}

/// Someone who stood on the object named `object` stepped off it: an npc watches it.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct SteppedOff {
    pub by: Who,
    pub object: String,
}

impl EventDef for Entered {
    fn owners(&self) -> &'static [RunnerKind] {
        CROSSED
    }
}

impl EventDef for Left {
    fn owners(&self) -> &'static [RunnerKind] {
        CROSSED
    }
}

impl EventDef for StoodOn {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
}

impl EventDef for SteppedOff {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .event::<Entered>("entered")
        .event::<Left>("left")
        .event::<StoodOn>("stood_on")
        .event::<SteppedOff>("stepped_off");
}

/// What may go to the place of a name, or put something there.
#[derive(Clone, Debug, PartialEq)]
pub struct NamesPlace(pub String);

impl ReachDef for NamesPlace {}

/// Where the place `asker` means by `name` stands in the area this world runs.
pub fn stands(world: &World, name: &str, asker: Option<Entity>) -> Option<(AreaId, StoreyPos)> {
    let area = world.resource::<WorldArea>().0;
    let place = named(world, area, name, asker)?;
    let middle = shape_of(world, place)?.center();
    let storey = crate::systems::movement::storey(world, place);
    Some((area, StoreyPos::new(middle, storey)))
}

/// Every place a creature watches or names must stand in each area the creature lives in, and
/// one an area or what stands in it names, in that area.
pub fn check_named(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    let stood = scripts.hearing::<StoodOn>().into_iter();
    let stood = stood.map(|heard| (heard.row, heard.label, heard.event.object.clone()));
    let stepped = scripts.hearing::<SteppedOff>().into_iter();
    let stepped = stepped.map(|heard| (heard.row, heard.label, heard.event.object.clone()));
    let named = scripts.reaching::<NamesPlace>().into_iter();
    let named = named.map(|reached| (reached.row, reached.label, reached.reach.0));
    for (row, label, place) in stood.chain(stepped).chain(named) {
        for area in lived_in(&content, row) {
            let modules = area::placed(&content, area);
            if area::objects(modules).any(|(_, placed)| placed.name.as_deref() == Some(&place)) {
                continue;
            }
            let site = owner_site(&content, row);
            let lacks = format!("{} has no place {place}", area.get(&content).name);
            loading.json_error(
                &site.file,
                &site.pointer(&content),
                ContentProblem::new(
                    "no such place",
                    format!("{lacks}, and {label} is there"),
                    "a place of that name that does something or shows a sign, in every area it is in",
                ),
            );
        }
    }
}

/// The areas whatever `row` is does things in: those a creature lives in, or the one an area or
/// what stands in it is.
fn lived_in(content: &Content, row: OwnerRow) -> Vec<AreaId> {
    if row.kind == NPC_RUNNER {
        let npc: NpcId = row.id();
        let lives = |area: &AreaId| area::npcs(area::laid(content, *area)).any(|one| one == npc);
        content.ids::<AreaDef>().filter(lives).collect()
    } else if row.kind == OBJECT_RUNNER || row.kind == area::AREA_RUNNER {
        vec![row.id()]
    } else {
        Vec::new()
    }
}
