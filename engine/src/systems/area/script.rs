//! How areas and their objects own scripts, and what scripts may do with
//! places.

use std::collections::{BTreeMap, HashSet};

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::group::SceneOf;
use super::prop::{self, PropDef, PropId};
use super::query;
use super::recheck::AreasRechecked;
use super::scene::scene_file;
use super::{AreaDef, AreaId, AreaObject, LaidModule};
use crate::core::content::{Content, ContentProblem, Loading, SchemaMark, fields_file};
use crate::core::math::{Pos, Rect, Size};
use crate::core::script::{
    Behaving, Behaviour, Bind, EventDef, EventKind, Facts, Instances, Owner, OwnerRow, PlaceDef,
    ReachDef, RunnerKind, RunnerSpec, ScriptSite, Scripts, Vocabulary, owner_label, owner_site,
};
use crate::core::script::{DialogueCamera, Me};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Storey};
use crate::systems::WorldArea;
use crate::systems::area_instance::EntersInstance;
use crate::systems::npc::{NPC_RUNNER, Npc};
use crate::systems::spawner::SpawnerAt;

pub const AREA_RUNNER: RunnerKind = RunnerKind::new("area");
/// Runs the scripts of a thing: one an area places, or a prop a script stood in the world, whose
/// row is then the prop itself.
pub const OBJECT_RUNNER: RunnerKind = RunnerKind::new("object");

/// The owners something is placed as: they start as the ground they stand on is reached.
pub const PLACED_RUNNERS: &[RunnerKind] = &[OBJECT_RUNNER, NPC_RUNNER, AREA_RUNNER];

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
}

/// Registers the owners of the area's scripts, and what scripts say of places.
pub fn scripting(vocabulary: &mut Vocabulary) {
    super::steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .runner(AREA_RUNNER, RunnerSpec::at(area_site, area_name))
        .runner(
            OBJECT_RUNNER,
            RunnerSpec::at(object_site, object_name)
                .acting_as(Me::Owner)
                .seen_from(DialogueCamera::Participants),
        )
        .event::<Started>("started")
        .place::<Place>();
    // Before the area's things, which do what their props do unless a prop's steps failed.
    super::prop::scripting(vocabulary);
    vocabulary.binder(bind);
    super::object::scripting(vocabulary);
    super::warp::scripting(vocabulary);
    super::transition::scripting(vocabulary);
    super::spawned::scripting(vocabulary);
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
            let (file, pointer) =
                super::placed(content, area)[index as usize].site(content, SceneOf::Area(area));
            ScriptSite { file, pointer }
        }
        None => ScriptSite {
            file: scene_file(area.path(content)),
            pointer: String::new(),
        },
    }
}

fn object_site(content: &Content, row: OwnerRow) -> ScriptSite {
    match row.object {
        Some(_) => area_site(content, row),
        None => prop::does_site(content, row),
    }
}

fn object_name(content: &Content, row: OwnerRow) -> Option<String> {
    match row.object {
        Some(_) => area_name(content, row),
        None => row.id::<PropDef>().get(content).title().map(str::to_owned),
    }
}

fn area_name(content: &Content, row: OwnerRow) -> Option<String> {
    let area: AreaId = row.id();
    Some(area.get(content).name.clone())
}

fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind) {
    let sound_props: HashSet<PropId> = (loading.rows::<PropDef>(content).into_iter())
        .map(|(prop, _)| prop)
        .collect();
    for (id, _) in loading.rows::<AreaDef>(content) {
        let key = id.path(content);
        let placed = super::placed(content, id);
        let whole_area = |site: ScriptSite| Behaving {
            content,
            row: OwnerRow::of_area(id),
            site,
            label: owner_label(key, None),
            identity: id.identity(content).to_owned(),
            inputs: BTreeMap::new(),
            facts: Facts::default(),
        };
        for (index, laid) in placed.iter().enumerate() {
            let (file, pointer) = laid.site(content, SceneOf::Area(id));
            match &laid.module {
                LaidModule::Does(behaviour) => {
                    bind.behave(&whole_area(ScriptSite { file, pointer }), behaviour);
                }
                LaidModule::Rounds(rounds) => {
                    let life = SpawnerAt(index as u32 - 1);
                    for (round, steps) in rounds.iter().enumerate() {
                        let site = ScriptSite {
                            file: file.clone(),
                            pointer: format!("{pointer}/waves/rounds/{round}"),
                        };
                        let does = steps.headings(life, round as u32 + 1);
                        let behaviour = Behaviour {
                            does,
                            ..Behaviour::default()
                        };
                        bind.behave(&whole_area(site), &behaviour);
                    }
                }
                LaidModule::Object(object) => {
                    let name = object
                        .name
                        .as_deref()
                        .or(object.title())
                        .unwrap_or("object");
                    let look = object.look.filter(|_| !object.does_its_own);
                    // What a prop says wrongly is told of the prop, once.
                    if look.is_some_and(|prop| !sound_props.contains(&prop)) {
                        continue;
                    }
                    let called = object.name.as_deref().unwrap_or(&laid.origin);
                    let behaving = Behaving {
                        content,
                        row: OwnerRow::of_object(id, index as u32),
                        site: match look {
                            Some(prop) => ScriptSite {
                                file: fields_file(prop.path(content)),
                                pointer: String::new(),
                            },
                            None => ScriptSite { file, pointer },
                        },
                        label: owner_label(key, Some(name)),
                        identity: format!("{}#{called}", id.identity(content)),
                        inputs: BTreeMap::new(),
                        facts: Facts::default(),
                    };
                    bind.behave(&behaving, &object.behaviour);
                }
                _ => {}
            }
        }
    }
}
