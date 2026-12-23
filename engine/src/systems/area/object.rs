use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy_app::App;
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;
use crate::core::content::{Content, ContentProblem, Loading, RowCheck, serial};
use crate::core::geometry::inside_outline;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::par;
use crate::core::script::condition::CompiledCondition;
use crate::core::script::owner_site;
use crate::core::script::{
    EventDef, EventKind, Expr, Instances, Owner, OwnerRow, RunnerKind, ScriptModule, Scripts,
    Vocabulary,
};
use crate::core::spatial::SpatialIndex;
use crate::core::tick::{Cached, Planner};
use crate::core::units::{Degrees, Meters};
use crate::systems::WorldArea;
use crate::systems::actor::Name as ActorName;
use crate::systems::area::AreaDef;
use crate::systems::area::LaidModule;
use crate::systems::area::Place;
use crate::systems::area::PropId;
use crate::systems::area::prop::PropPlacement;
use crate::systems::area::{self, AreaId, AreaTag};
use crate::systems::area::{OBJECT_RUNNER, Started, warp};
use crate::systems::interact::Interactive;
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

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct ObjectDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub title: Option<String>,
    /// Whether its title hangs over it on a plate, as a resource's name does.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nameplate: bool,
    pub shape: ObjectShape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<PropId>,
    /// How far its look is turned, as a placed prop's is.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<Expr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptModule>,
}

impl ObjectDef {
    /// The object standing as the prop it looks like, which keeps the ground under it as that
    /// prop placed at the object's middle, turned as the object is, would. An object shown only to some stands as none: the
    /// ground is everyone's alike.
    pub fn standing(&self) -> Option<PropPlacement> {
        let look = self.look.filter(|_| self.shown.is_none())?;
        Some(PropPlacement {
            prop: look,
            at: self.shape.center(),
            yaw: self.yaw,
            scale: 1.0,
            rise: Meters(0.0),
        })
    }

    pub(super) fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if let (ObjectShape::Outlines(_), Some(_)) = (&self.shape, &self.look) {
            cx.error(
                format!("{pointer}/shape"),
                "a look over outlines",
                "a prop and no one spot for it",
                "a point or a rect for what stands as a prop",
            );
        }
    }

    pub fn display_name(&self, index: u32) -> String {
        self.name
            .clone()
            .or_else(|| self.title.clone())
            .unwrap_or_else(|| format!("object {index}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectShape {
    Point(Pos<Meters>),
    Rect(Rect<Meters>),
    /// Everywhere within any of its rings of points, as a place's scripts run.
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

    /// The shape with each point of it where `lands` says it lands.
    pub(super) fn landed(&self, lands: impl Fn(Pos<Meters>) -> Pos<Meters>) -> ObjectShape {
        match self {
            ObjectShape::Point(at) => ObjectShape::Point(lands(*at)),
            ObjectShape::Rect(rect) => {
                ObjectShape::Rect(Rect::from_points([lands(rect.min()), lands(rect.max())]))
            }
            ObjectShape::Outlines(outlines) => ObjectShape::Outlines(
                (outlines.iter())
                    .map(|outline| outline.iter().map(|&at| lands(at)).collect())
                    .collect(),
            ),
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
    pub warp: Option<Place>,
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
    let LaidModule::Object(object) = &area::placed(&content, zone)[index as usize].module else {
        return;
    };
    let standing = AreaObject {
        index: Some(index),
        name: object.name.clone(),
        title: object.title.clone(),
        nameplate: object.nameplate,
        shape: object.shape.clone(),
        look: object.look.map(|look| look.path(&content).to_owned()),
        yaw: object.yaw,
        warp: None,
    };
    let stood = stand(world, standing, OwnerRow::of_object(zone, index));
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

/// Stands an object in the area this world serves, running the scripts of `row`: one of the
/// area's scene, or one a script spawned.
pub fn stand(world: &mut World, object: AreaObject, row: OwnerRow) -> Entity {
    let zone = world.resource::<WorldArea>().0;
    let scripts = world.resource::<Scripts>().clone();
    let procedures = scripts.of(row).to_vec();
    let interactive = Interactive::of(&procedures);
    let warp = warp::doorway(&scripts, row);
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

pub fn named(world: &World, area: AreaId, name: &str) -> Option<Entity> {
    world.iter_entities().find_map(|entity| {
        let object = entity.get::<AreaObject>()?;
        let tag = entity.get::<AreaTag>()?;
        (tag.area == area && object.name.as_deref() == Some(name)).then_some(entity.id())
    })
}

pub fn inside(world: &World, actor: Entity, name: &str) -> bool {
    let Some(tag) = world.get::<AreaTag>(actor) else {
        return false;
    };
    let Some(at) = world.get::<Position>(actor) else {
        return false;
    };
    named(world, tag.area, name)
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
                watcher.area == area && Some(&watcher.object) == object.name.as_ref()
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
            for object in standing
                .iter()
                .filter(|object| !before.standing.contains(object))
            {
                raise_standing(world, &self.placed, &self.watchers, *object, actor, is_npc);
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
}

fn watchers(world: &World) -> Vec<Watcher> {
    let instances = world.resource::<Instances>();
    let mut watchers = Vec::new();
    for owner in instances.owners_answering(EventKind::of::<StoodOn>()) {
        let Owner::Entity(NPC_RUNNER, npc) = *owner else {
            continue;
        };
        let Some(area) = world.get::<AreaTag>(npc).map(|tag| tag.area) else {
            continue;
        };
        for event in instances.entries(*owner, EventKind::of::<StoodOn>()) {
            if let Some(StoodOn { object, .. }) = event.downcast_ref::<StoodOn>() {
                watchers.push(Watcher {
                    npc,
                    area,
                    object: object.clone(),
                });
            }
        }
    }
    watchers
}

fn raise_standing(
    world: &mut World,
    placed: &[Placed],
    watchers: &[Watcher],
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
    let mut instances = world.resource_mut::<Instances>();
    for watcher in watchers
        .iter()
        .filter(|watcher| watcher.area == stood.area && watcher.object == name)
    {
        let name = name.clone();
        instances.raise(
            Owner::Entity(NPC_RUNNER, watcher.npc),
            EventKind::of::<StoodOn>(),
            Some(actor),
            Vec::new(),
            move |event| {
                event
                    .downcast_ref::<StoodOn>()
                    .is_some_and(|stood| stood.object == name && stood.by.admits(is_npc))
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

const CROSSED: &[RunnerKind] = &[
    OBJECT_RUNNER,
    super::spawnable::SPAWNABLE_RUNNER,
    super::AREA_RUNNER,
];

/// Someone walked into an object's shape, or the area's.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
pub struct Entered {
    pub by: Who,
}

/// Someone walked out of an object's shape, or the area's.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
pub struct Left {
    pub by: Who,
}

/// Someone stands on the object named `object`: an npc's script watches it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
pub struct StoodOn {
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

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .event::<Entered>("entered")
        .event::<Left>("left")
        .event::<StoodOn>("stood_on");
}

/// Every object an npc's script watches a stand on must be one in an area the npc is placed in.
pub fn check_watched(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    for heard in scripts.hearing::<StoodOn>() {
        if heard.row.kind != NPC_RUNNER {
            continue;
        }
        let npc: NpcId = heard.row.id();
        let object = heard.event.object.as_str();
        let placed = content.ids::<AreaDef>().any(|area| {
            let modules = area::placed(&content, area);
            area::npcs(modules).any(|placed| placed == npc)
                && area::objects(modules).any(|(_, placed)| placed.name.as_deref() == Some(object))
        });
        if !placed {
            let site = owner_site(&content, heard.row);
            loading.json_error(
                &site.file,
                &site.pointer,
                ContentProblem::new(
                    "watched object not here",
                    format!("{} watches {object}", heard.label),
                    "an object of that name in an area the npc is placed in",
                ),
            );
        }
    }
}
