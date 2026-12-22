//! How areas, their objects and their placed blueprints own scripts, and what scripts may do with
//! places.

use std::collections::HashSet;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::query;
use super::recheck::AreasRechecked;
use super::scene::scene_file;
use super::{AreaDef, AreaId, AreaModule, AreaObject};
use crate::core::content::{Content, ContentProblem, Loading, SchemaMark};
use crate::core::math::{Pos, Rect, Size};
use crate::core::script::{
    Bind, EventDef, EventKind, Instances, Owner, OwnerRow, PlaceDef, ReachDef, RunnerKind,
    RunnerSpec, ScriptSite, Scripts, Vocabulary, owner_label, owner_site,
};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Storey};
use crate::systems::WorldArea;
use crate::systems::area_instance::EntersInstance;
use crate::systems::npc::{NPC_RUNNER, Npc};

pub const AREA_RUNNER: RunnerKind = RunnerKind::new("area");
pub const OBJECT_RUNNER: RunnerKind = RunnerKind::new("object");
pub const BLUEPRINT_RUNNER: RunnerKind = RunnerKind::new("blueprint");

/// The owners something is placed as: they start as the ground they stand on is reached.
pub const PLACED_RUNNERS: &[RunnerKind] = &[
    OBJECT_RUNNER,
    super::spawnable::SPAWNABLE_RUNNER,
    NPC_RUNNER,
    AREA_RUNNER,
    BLUEPRINT_RUNNER,
];

/// The start of a world, or of what is placed in it: raised once, as the owner begins.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct Started {}

impl EventDef for Started {
    fn owners(&self) -> &'static [RunnerKind] {
        PLACED_RUNNERS
    }

    fn has_subject(&self) -> bool {
        false
    }

    fn begins(&self) -> bool {
        true
    }
}

/// A place in the game: a point of an area.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq)]
#[schemars(from = "PlaceRow", into = "PlaceRow", inline)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Place {
    pub area: AreaId,
    pub at: Pos<Meters>,
    /// The storey of the area the point is on: the ground's, or a floor laid over it.
    pub storey: Storey,
}

impl Place {
    /// A point of an area on the ground's own storey.
    pub fn ground(area: AreaId, at: Pos<Meters>) -> Place {
        Place::on(area, StoreyPos::ground(at))
    }

    pub fn on(area: AreaId, at: StoreyPos) -> Place {
        Place {
            area,
            at: at.pos,
            storey: at.storey,
        }
    }

    /// Where in its area the place is, and on which storey.
    pub fn stands(&self) -> StoreyPos {
        StoreyPos::new(self.at, self.storey)
    }
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(inline, transform = SchemaMark::Place.with(true))]
struct PlaceRow {
    area: AreaId,
    x: f64,
    y: f64,
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    storey: Storey,
}

/// The wire form: every field written, as a binary format reads none it isn't given.
#[derive(Serialize, Deserialize)]
struct PlaceWire(AreaId, f64, f64, Storey);

impl Serialize for Place {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            PlaceRow::from(*self).serialize(serializer)
        } else {
            PlaceWire(self.area, self.at.x, self.at.y, self.storey).serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for Place {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Place, D::Error> {
        if deserializer.is_human_readable() {
            return PlaceRow::deserialize(deserializer).map(Place::from);
        }
        let PlaceWire(area, x, y, storey) = PlaceWire::deserialize(deserializer)?;
        Ok(Place {
            area,
            at: Pos::new(x, y),
            storey,
        })
    }
}

impl From<PlaceRow> for Place {
    fn from(row: PlaceRow) -> Place {
        Place {
            area: row.area,
            at: Pos::new(row.x, row.y),
            storey: row.storey,
        }
    }
}

impl From<Place> for PlaceRow {
    fn from(place: Place) -> PlaceRow {
        PlaceRow {
            area: place.area,
            x: place.at.x,
            y: place.at.y,
            storey: place.storey,
        }
    }
}

impl PlaceDef for Place {
    fn point_in(&self, world: &World) -> Option<StoreyPos> {
        (world.resource::<WorldArea>().0 == self.area)
            .then_some(StoreyPos::new(self.at, self.storey))
    }
}

/// A script that may send someone to a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Warps(pub Place);

impl ReachDef for Warps {}

impl OwnerRow {
    pub fn of_area(area: AreaId) -> OwnerRow {
        OwnerRow {
            kind: AREA_RUNNER,
            row: area.raw(),
            object: None,
        }
    }

    pub fn of_object(area: AreaId, index: u32) -> OwnerRow {
        OwnerRow {
            kind: OBJECT_RUNNER,
            row: area.raw(),
            object: Some(index),
        }
    }

    pub fn of_placement(area: AreaId, ordinal: u32) -> OwnerRow {
        OwnerRow {
            kind: BLUEPRINT_RUNNER,
            row: area.raw(),
            object: Some(ordinal),
        }
    }
}

/// Registers the owners of the area's scripts, and what scripts say of places.
pub fn scripting(vocabulary: &mut Vocabulary) {
    query::scripting(vocabulary);
    vocabulary
        .runner(AREA_RUNNER, RunnerSpec::at(area_site, area_name))
        .runner(OBJECT_RUNNER, RunnerSpec::at(area_site, area_name))
        .runner(BLUEPRINT_RUNNER, RunnerSpec::at(blueprint_site, area_name))
        .event::<Started>("started")
        .place::<Place>()
        .binder(bind);
    super::object::scripting(vocabulary);
    super::warp::scripting(vocabulary);
    super::transition::scripting(vocabulary);
    super::spawnable::scripting(vocabulary);
    super::sky::script(vocabulary);
    super::vfx::scripting(vocabulary);
}

/// The owner of the scripts of the area this world serves.
pub fn area_owner(world: &World) -> Owner {
    Owner::Row(AREA_RUNNER, world.resource::<WorldArea>().0.raw())
}

/// The owner a script's subject is, when it is an npc or an object.
pub fn owner_of(world: &World, entity: Entity) -> Option<Owner> {
    if world.get::<Npc>(entity).is_some() {
        return Some(Owner::Entity(NPC_RUNNER, entity));
    }
    if world.get::<AreaObject>(entity).is_some() {
        return Some(Owner::Entity(OBJECT_RUNNER, entity));
    }
    None
}

/// Starts the scripts of the area this world serves.
pub fn spawn_area(world: &mut World) {
    let scripts = world.resource::<Scripts>().clone();
    let area = world.resource::<WorldArea>().0;
    let owner = Owner::Row(AREA_RUNNER, area.raw());
    let Some(procedures) = scripts.0.get(&OwnerRow::of_area(area)) else {
        return;
    };
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures.clone());
    instances.raise(owner, EventKind::of::<Started>(), None, Vec::new(), |_| {
        true
    });
}

/// Starts the scripts of the blueprint placed at `placement` among the area's: each placement
/// owns its scripts, and they start as the ground it stands on comes to be held.
pub fn spawn_placed(world: &mut World, placement: u32) {
    let scripts = world.resource::<Scripts>().clone();
    let area = world.resource::<WorldArea>().0;
    let procedures = scripts.of(OwnerRow::of_placement(area, placement));
    if procedures.is_empty() {
        return;
    }
    let owner = Owner::Row(BLUEPRINT_RUNNER, placement);
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures.to_vec());
    instances.raise(owner, EventKind::of::<Started>(), None, Vec::new(), |_| {
        true
    });
}

/// Ends the scripts of the blueprint placed at `placement` among the area's, as the ground it
/// stands on is let go.
pub fn remove_placed(world: &mut World, placement: u32) {
    world
        .resource_mut::<Instances>()
        .remove_owner(Owner::Row(BLUEPRINT_RUNNER, placement));
}

/// Checks that every place a script may send someone to is somewhere they can stand: each place
/// the earlier thorough load passed only where its area differs within reach of it.
pub fn check_places(loading: &mut Loading) {
    if !loading.thorough() {
        return;
    }
    let content = loading.content();
    let passed = PlacesPassed::of(loading, &content);
    let scripts = content.built::<Scripts>();
    let mut places = Vec::new();
    for reached in scripts.reaching::<Warps>() {
        places.push((reached.row, reached.label, "warps to", reached.reach.0));
    }
    for reached in scripts.reaching::<EntersInstance>() {
        places.push((
            reached.row,
            reached.label,
            "enters an instance at",
            reached.reach.to,
        ));
        places.push((
            reached.row,
            reached.label,
            "returns to",
            reached.reach.return_to,
        ));
    }
    for (row, label, does, place) in places {
        if !passed
            .as_ref()
            .is_some_and(|passed| passed.holds(&content, place))
        {
            report(loading, &content, (row, label), does, place);
        }
    }
}

fn report(
    loading: &mut Loading,
    content: &Content,
    (row, label): (OwnerRow, &str),
    does: &str,
    place: Place,
) {
    if let Err(problem) = super::check_place(content, place) {
        let site = owner_site(content, row);
        loading.json_error(
            &site.file,
            &site.pointer,
            ContentProblem::new(
                problem.rule,
                format!("{label} {does} {}", problem.found),
                problem.expected,
            )
            .near(problem.nearest),
        );
    }
}

/// The places scripts sent someone to in the content an earlier thorough load passed, each of
/// them then somewhere they could stand, by its area's path and its point.
struct PlacesPassed {
    places: HashSet<(String, [u64; 2])>,
}

impl PlacesPassed {
    fn of(loading: &Loading, content: &Content) -> Option<PlacesPassed> {
        let earlier = loading.passed_earlier()?;
        content.try_built::<AreasRechecked>()?;
        let scripts = earlier.try_built::<Scripts>()?;
        let warps = scripts
            .reaching::<Warps>()
            .into_iter()
            .map(|reached| reached.reach.0);
        let instances = scripts
            .reaching::<EntersInstance>()
            .into_iter()
            .flat_map(|reached| [reached.reach.to, reached.reach.return_to]);
        Some(PlacesPassed {
            places: warps
                .chain(instances)
                .map(|place| written(earlier, place))
                .collect(),
        })
    }

    /// Whether `place` passed then and its area is the same within reach of it now.
    fn holds(&self, content: &Content, place: Place) -> bool {
        let Some(area) = super::loaded(content, place.area) else {
            return false;
        };
        let near = Rect::new(place.at, Size::zero());
        self.places.contains(&written(content, place))
            && !content
                .built::<AreasRechecked>()
                .of(place.area)
                .reaches(near, super::walk_reach(area))
    }
}

fn written(content: &Content, place: Place) -> (String, [u64; 2]) {
    (
        place.area.path(content).to_owned(),
        [place.at.x.to_bits(), place.at.y.to_bits()],
    )
}

fn area_site(content: &Content, row: OwnerRow) -> ScriptSite {
    let area: AreaId = row.id();
    match row.object {
        Some(index) => {
            let (file, pointer) = super::placed(content, area)[index as usize].site(content, area);
            ScriptSite { file, pointer }
        }
        None => ScriptSite {
            file: scene_file(area.path(content)),
            pointer: String::new(),
        },
    }
}

fn area_name(content: &Content, row: OwnerRow) -> Option<String> {
    let area: AreaId = row.id();
    Some(area.get(content).name.clone())
}

fn blueprint_site(content: &Content, row: OwnerRow) -> ScriptSite {
    let area: AreaId = row.id();
    let placement = row
        .object
        .and_then(|ordinal| super::placements(content, area).get(ordinal as usize));
    ScriptSite {
        file: placement.map_or_else(String::new, |placement| {
            scene_file(placement.blueprint.path(content))
        }),
        pointer: String::new(),
    }
}

fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind) {
    for (id, _) in loading.rows::<AreaDef>(content) {
        let key = id.path(content);
        let placed = super::placed(content, id);
        let scene = scene_file(key);
        let own = placed
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Script(script) => Some((
                    ScriptSite {
                        file: scene.clone(),
                        pointer: placed.origin.clone(),
                    },
                    script,
                )),
                _ => None,
            })
            .collect();
        bind.bind(content, OwnerRow::of_area(id), owner_label(key, None), own);
        for (index, object) in super::objects(placed) {
            let name = object
                .name
                .as_deref()
                .or(object.title.as_deref())
                .unwrap_or("object");
            let (file, pointer) = placed[index as usize].site(content, id);
            let modules = object
                .scripts
                .iter()
                .enumerate()
                .map(|(at, module)| {
                    (
                        ScriptSite {
                            file: file.clone(),
                            pointer: format!("{pointer}/scripts/{at}"),
                        },
                        module,
                    )
                })
                .collect();
            bind.bind(
                content,
                OwnerRow::of_object(id, index),
                owner_label(key, Some(name)),
                modules,
            );
        }
        for (ordinal, placement) in super::placements(content, id).iter().enumerate() {
            let blueprint = placement.blueprint.path(content);
            let modules = placement
                .scripts
                .iter()
                .map(|(pointer, module)| {
                    (
                        ScriptSite {
                            file: scene_file(blueprint),
                            pointer: pointer.clone(),
                        },
                        module,
                    )
                })
                .collect();
            bind.bind(
                content,
                OwnerRow::of_placement(id, ordinal as u32),
                owner_label(blueprint, Some(&format!("{key} {ordinal}"))),
                modules,
            );
        }
    }
}
