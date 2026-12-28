//! How areas and their objects own scripts, and what scripts may do with
//! places.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use bevy_ecs::prelude::*;
use imbl::OrdMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::group::SceneOf;
use super::prop::{self, PropDef};
use super::query;
use super::recheck::AreasRechecked;
use super::scene::scene_file;
use super::{AreaDef, AreaId, AreaObject, ModuleKey, PlacedModule, SceneNodeKey};
use crate::core::content::{
    BuiltOfRows, Content, ContentFile, ContentProblem, Loading, SchemaMark,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::script::{DialogueCamera, Stands};
use crate::core::script::{
    EventDef, EventKind, Instances, LaidKey, Owner, OwnerRow, PlaceDef, ReachDef, RunnerKind,
    RunnerSpec, ScriptSite, Scripts, Vocabulary, owner_site,
};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::WorldArea;
use crate::systems::area_instance::EntersInstance;
use crate::systems::npc::{NPC_RUNNER, Npc};

pub const AREA_RUNNER: RunnerKind = RunnerKind::new("area");
/// Runs the scripts of a thing: one an area places, or a prop a script stood in the world, whose
/// row is then the prop itself.
pub const OBJECT_RUNNER: RunnerKind = RunnerKind::new("object");

/// The owners something is placed as: they start as the ground they stand on is reached.
pub const PLACED_RUNNERS: &[RunnerKind] = &[OBJECT_RUNNER, NPC_RUNNER, AREA_RUNNER];

/// The start of a world, or of what is placed in it: raised once, as the owner begins.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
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
            table: AreaDef::TABLE,
            row: area.raw(),
            object: None,
        }
    }

    /// The module of `area` that goes by `key`, which does something of its own.
    pub fn of_module(area: AreaId, key: ModuleKey) -> OwnerRow {
        OwnerRow {
            object: Some(key.as_laid()),
            ..OwnerRow::of_area(area)
        }
    }

    /// The thing of `area` that goes by `key`.
    pub fn of_object(area: AreaId, key: ModuleKey) -> OwnerRow {
        OwnerRow {
            kind: OBJECT_RUNNER,
            ..OwnerRow::of_module(area, key)
        }
    }
}

impl ModuleKey {
    /// The module as a thing its area lays.
    pub fn as_laid(self) -> LaidKey {
        LaidKey(u64::from(self.node.0) << 32 | u64::from(self.nth))
    }

    pub fn of_laid(laid: LaidKey) -> ModuleKey {
        ModuleKey {
            node: SceneNodeKey((laid.0 >> 32) as u32),
            nth: laid.0 as u32,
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
                .counted_by(laid_at)
                .standing(Stands::AsItself)
                .seen_from(DialogueCamera::Participants),
        )
        .event::<Started>("started")
        .place::<Place>();
    // Before the area's things, which do what their props do unless a prop's script failed.
    super::prop::scripting(vocabulary);
    vocabulary.binder_of_laid::<AreaDef>(super::said::bind);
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
    let procedures = scripts.of(OwnerRow::of_area(area)).to_vec();
    if procedures.is_empty() {
        return;
    }
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures);
    instances.raise(owner, EventKind::of::<Started>(), None, Vec::new(), |_| {
        true
    });
}

/// A place a script may send someone to.
#[derive(Clone, Debug, PartialEq)]
pub struct SentTo {
    pub by: OwnerRow,
    /// What the script is called, and what it does to send them there.
    pub label: String,
    pub does: &'static str,
    pub at: StoreyPos,
}

/// Every place the game's scripts may send someone to, by the area it is in and the owner that does.
#[derive(Clone, Default)]
pub(super) struct PlacesSentTo(OrdMap<AreaId, OrdMap<OwnerRow, Arc<[SentTo]>>>);

impl BuiltOfRows for PlacesSentTo {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let areas = content.ids::<AreaDef>().map(|area| {
            let sent = sent_among(self, content, area).into_iter();
            let sent = sent.map(|sent| format!("{} {} {:?}", sent.label, sent.does, sent.at));
            let sent: Vec<String> = sent.collect();
            (area.path(content).to_owned(), sent.join(", "))
        });
        areas.collect()
    }
}

/// Finds the places scripts may send someone to, anew only of the scripts that are otherwise than in
/// what the content follows.
pub fn find_places(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    let nothing = Scripts::default();
    let followed = loading.followed();
    let was = followed.and_then(|was| Some((was.try_built::<PlacesSentTo>()?, was.try_built()?)));
    let (mut places, was) = match was {
        Some((places, scripts)) => (places.clone(), scripts),
        None => (PlacesSentTo::default(), &nothing),
    };
    let otherwise = scripts.otherwise(was);
    for &owner in &otherwise {
        for (area, _) in sent_by(was, owner) {
            if let Some(owners) = places.0.get_mut(&area) {
                owners.remove(&owner);
                if owners.is_empty() {
                    places.0.remove(&area);
                }
            }
        }
    }
    for owner in otherwise {
        for (area, sent) in sent_by(scripts, owner) {
            places.0.entry(area).or_default().insert(owner, sent.into());
        }
    }
    loading.built(places);
}

/// Every place in `area` a script may send someone to, in an order that holds whatever the ids.
pub fn sent_to(content: &Content, area: AreaId) -> Arc<[SentTo]> {
    let places = content.try_built::<PlacesSentTo>();
    let sent = places.map_or_else(Vec::new, |places| sent_among(places, content, area));
    sent.into()
}

fn sent_among(places: &PlacesSentTo, content: &Content, area: AreaId) -> Vec<SentTo> {
    let owners = places.0.get(&area).into_iter().flatten();
    let mut sent: Vec<(String, &SentTo)> = owners
        .flat_map(|(owner, sent)| {
            let told = owner.told(content);
            sent.iter().map(move |sent| (told.clone(), sent))
        })
        .collect();
    // Of one owner they stay as its script comes to them.
    sent.sort_by(|(a, _), (b, _)| a.cmp(b));
    sent.into_iter().map(|(_, sent)| sent.clone()).collect()
}

/// Where the scripts of `owner` may send someone, by the area.
fn sent_by(scripts: &Scripts, owner: OwnerRow) -> BTreeMap<AreaId, Vec<SentTo>> {
    let may_do = scripts.may_do(owner);
    let label = scripts.of(owner).first();
    let label = label.map_or_else(String::new, |procedure| procedure.label.clone());
    let warps = may_do.reaching::<Warps>();
    let warps = warps.map(|warps| ("warps to", warps.0));
    let instances = may_do.reaching::<EntersInstance>().flat_map(|enters| {
        [
            ("enters an instance at", enters.to),
            ("returns to", enters.return_to),
        ]
    });
    let mut sent: BTreeMap<AreaId, Vec<SentTo>> = BTreeMap::new();
    for (does, place) in warps.chain(instances) {
        sent.entry(place.area).or_default().push(SentTo {
            by: owner,
            label: label.clone(),
            does,
            at: place.stands(),
        });
    }
    sent
}

/// Checks that every place a script may send someone to is somewhere they can stand: each place
/// the earlier thorough load passed only where its area differs within reach of it.
pub fn check_places(loading: &mut Loading, off: &OffFrame) {
    if !loading.thorough() {
        return;
    }
    let content = loading.content();
    let passed = PlacesPassed::of(loading, &content);
    for area in content.ids::<AreaDef>() {
        for sent in sent_to(&content, area).iter() {
            let place = Place::on(area, sent.at);
            let has_passed = passed.as_ref();
            if !has_passed.is_some_and(|passed| passed.holds(&content, place)) {
                report(loading, &content, (sent, place), off);
            }
        }
    }
}

fn report(
    loading: &mut Loading,
    content: &Content,
    (sent, place): (&SentTo, Place),
    off: &OffFrame,
) {
    let SentTo {
        by, label, does, ..
    } = sent;
    if let Err(problem) = super::check_place(content, place, Some(off)) {
        let site = owner_site(content, *by);
        loading.json_error(
            &site.file,
            &site.pointer(content),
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
        let places = earlier.ids::<AreaDef>().flat_map(|area| {
            let sent = sent_to(earlier, area);
            let sent = sent.iter().map(|sent| Place::on(area, sent.at));
            sent.map(|place| written(earlier, place))
                .collect::<Vec<_>>()
        });
        Some(PlacesPassed {
            places: places.collect(),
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
    match owned(content, row) {
        Some((_, module)) => {
            let (file, pointer) = module.site(content, SceneOf::Area(area));
            ScriptSite::at(file, pointer)
        }
        None => ScriptSite::of_file(scene_file(area.path(content))),
    }
}

/// The module that `row` stands for where it is a thing its area lays, and its place among them.
pub fn owned(content: &Content, row: OwnerRow) -> Option<(usize, &PlacedModule)> {
    let key = ModuleKey::of_laid(row.object?);
    let index = super::module_index(content, row.id(), key)?;
    Some((index, super::laid(content, row.id()).get(index)?))
}

fn laid_at(content: &Content, row: OwnerRow) -> Option<usize> {
    owned(content, row).map(|(index, _)| index)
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
    Some(area.get(content).name.to_string())
}
