//! What lives in an area. A population is a file: what it is made of and in what shares, what
//! ground it lives on, how thickly, and how soon one that fell comes back. An area lays it as a
//! lair, over a patch or over all its ground. Laid by a count, it is kept stocked as a spawner's
//! is. Laid by its thickness, it lives across the land however far the land reaches: each chunk
//! of ground the world comes to hold is lived on by as many as the thickness gives the share of
//! the chunk it lives on, and they go with the ground they stand on once the world lets it go, so
//! a land costs only what its characters are near.

use std::collections::BTreeSet;

use bevy_ecs::lifecycle::HookContext;
use bevy_ecs::prelude::*;
use bevy_ecs::world::DeferredWorld;
use bevy_platform::collections::HashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::chunk::{CHUNK_SIDE, Chunk};
use crate::core::content::{
    Content, ContentFile, ContentId, NamedContent, RowCheck, SchemaMark, serial,
};
use crate::core::geometry::inside_outline;
use crate::core::math::{Pos, Rect, Rng, Size};
use crate::core::time;
use crate::core::units::{Meters, PerSquareKm, Seconds, Storey};
use crate::systems::area::sky::{self, SkyCondition};
use crate::systems::area::{self, Area, AreaId, TerrainId, Wild};
use crate::systems::liquid::LiquidId;
use crate::systems::npc::{self, Npc, NpcId, Roams};
use crate::systems::resource::{self, ResourceAfloat, ResourceId};
use crate::systems::spawner::{self, Watching};
use crate::systems::{WorldArea, combat, held_ground, stat};

pub type PopulationId = ContentId<PopulationDef>;

/// How many corners the outline of a patch a population lives on may have.
pub const MAX_PATCH_POINTS: usize = 64;
/// How far from its spot a lair may reach.
pub const WIDEST_LAIR: Meters = Meters(512.0);
/// How many a lair or a counted patch keeps at the most.
pub const MOST_COUNTED: u32 = 512;

/// What lives somewhere: each of it one of `spawns`, drawn by weight among those out under the
/// sky; on the ground `lives_on` says, or any it can stand on; `per_square_km` of it to a square
/// kilometre of that ground wherever an area lays it by its thickness; and one that fell back
/// after `respawn`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PopulationDef {
    /// The population's name.
    pub name: String,
    /// What the population is made of.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub spawns: Vec<SpawnShare>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("any ground it can stand on"))]
    pub lives_on: Option<LivesOn>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub per_square_km: PerSquareKm,
    /// How long the place of one that fell stays empty. Without one it is lived on again only
    /// once its ground is come to anew, and a spawner's is never filled again.
    #[schemars(transform = SchemaMark::Blank.with("on the next visit"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn: Option<Seconds>,
}

/// The ground a population lives on.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LivesOn {
    /// Dry ground of these terrains, as an area's paint names them.
    Terrains(Vec<TerrainId>),
    /// Afloat on these liquids, as only resources lie.
    Liquids(Vec<LiquidId>),
}

/// One kind of what a population is made of, as likely as its weight among the others.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpawnShare {
    #[serde(flatten)]
    pub what: Spawns,
    /// How common it is compared with the others.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub weight: u32,
    /// The sky it is out under, its weight counting for as much as the condition holds; always
    /// without one. What stands of it once it holds no longer leaves at once, but for what is in
    /// combat, which leaves once its fight is over.
    #[schemars(transform = SchemaMark::Blank.with("under any sky"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<SkyCondition>,
}

impl SpawnShare {
    pub fn of(what: Spawns) -> SpawnShare {
        SpawnShare {
            what,
            weight: 1,
            when: None,
        }
    }
}

#[derive(JsonSchema, Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Spawns {
    /// A kind of npc.
    Npc {
        /// The npc that lives here.
        npc: NpcId,
    },
    /// A kind of resource.
    Resource {
        /// The resource that lies here.
        resource: ResourceId,
    },
}

impl Spawns {
    pub fn path(self, content: &Content) -> &str {
        match self {
            Spawns::Npc { npc } => npc.path(content),
            Spawns::Resource { resource } => resource.path(content),
        }
    }
}

/// Which of a population's shares, by its place among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareAt(pub u32);

impl ShareAt {
    pub fn of(self, population: &PopulationDef) -> &SpawnShare {
        &population.spawns[self.0 as usize]
    }
}

impl NamedContent for PopulationDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for PopulationDef {
    const TABLE: &'static str = "population";

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.at_least("/spawns", self.spawns.len(), 1, "things to spawn");
        cx.at_least("/per_square_km", self.per_square_km.0, 0.0, "per km²");
        let afloat = match &self.lives_on {
            Some(LivesOn::Terrains(terrains)) => {
                cx.at_least("/lives_on/terrains", terrains.len(), 1, "terrains");
                false
            }
            Some(LivesOn::Liquids(liquids)) => {
                cx.at_least("/lives_on/liquids", liquids.len(), 1, "liquids");
                true
            }
            None => false,
        };
        for (index, share) in self.spawns.iter().enumerate() {
            cx.at_least(format!("/spawns/{index}/weight"), share.weight, 1, "shares");
            if afloat && matches!(share.what, Spawns::Npc { .. }) {
                cx.error(
                    format!("/spawns/{index}"),
                    "walks on liquid",
                    "an npc in a population that lives on liquid",
                    "resources alone on liquid: an npc walks the ground",
                );
            }
            if self.spawns[..index]
                .iter()
                .any(|other| other.what == share.what)
            {
                cx.error(
                    format!("/spawns/{index}"),
                    "listed twice",
                    "the same thing on two lines",
                    "each thing once, with its whole share",
                );
            }
        }
        match self.respawn {
            Some(respawn) => cx.at_least("/respawn", respawn.0, 0.0, "seconds"),
            None if self.follows_sky() => cx.error(
                "/respawn",
                "needs a respawn",
                "a share that follows the sky, and no respawn",
                "a respawn, over which it turns from one share to the next",
            ),
            None => {}
        }
    }
}

impl PopulationDef {
    pub fn npcs(&self) -> impl Iterator<Item = NpcId> + '_ {
        self.spawns.iter().filter_map(|share| match share.what {
            Spawns::Npc { npc } => Some(npc),
            Spawns::Resource { .. } => None,
        })
    }

    pub fn resources(&self) -> impl Iterator<Item = ResourceId> + '_ {
        self.spawns.iter().filter_map(|share| match share.what {
            Spawns::Resource { resource } => Some(resource),
            Spawns::Npc { .. } => None,
        })
    }

    /// Whether what it is made of keeps out of the safe regions, as wild npcs do.
    pub fn keeps_wild(&self) -> bool {
        self.npcs().next().is_some()
    }

    /// Whether it lies afloat on liquid.
    pub fn afloat(&self) -> bool {
        matches!(self.lives_on, Some(LivesOn::Liquids(_)))
    }

    /// Whether any of what it is made of comes and goes with the sky.
    pub fn follows_sky(&self) -> bool {
        self.spawns.iter().any(|share| share.when.is_some())
    }

    /// Every condition of the sky a share of it follows, with where in the file it is written.
    pub fn whens(&self) -> impl Iterator<Item = (String, &SkyCondition)> {
        self.spawns.iter().enumerate().filter_map(|(index, share)| {
            Some((format!("/spawns/{index}/when"), share.when.as_ref()?))
        })
    }

    /// The files it is made of, as a problem names them.
    pub fn named(&self, content: &Content) -> String {
        let mut paths: Vec<&str> = Vec::new();
        for path in self.spawns.iter().map(|share| share.what.path(content)) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths.join(", ")
    }

    /// The ground it lives on, as a problem names it.
    pub fn ground_named(&self, content: &Content) -> String {
        match &self.lives_on {
            Some(LivesOn::Terrains(terrains)) => terrains
                .iter()
                .map(|terrain| terrain.path(content))
                .collect::<Vec<_>>()
                .join(", "),
            Some(LivesOn::Liquids(liquids)) => liquids
                .iter()
                .map(|liquid| liquid.path(content))
                .collect::<Vec<_>>()
                .join(", "),
            None => "ground it can stand on".to_owned(),
        }
    }

    /// Which of its shares comes to live, each as likely as its weight times how much of it
    /// `holds`; none while nothing of any holds.
    pub fn draw(&self, rng: &mut Rng, holds: impl Fn(&SpawnShare) -> f32) -> Option<ShareAt> {
        let odds: Vec<f32> = self
            .spawns
            .iter()
            .map(|share| share.weight as f32 * holds(share))
            .collect();
        let total: f32 = odds.iter().sum();
        if total <= 0.0 {
            return None;
        }
        let mut drawn = rng.rand_float() * total;
        let last = odds.iter().rposition(|&odds| odds > 0.0)?;
        let at = odds[..last]
            .iter()
            .position(|&odds| {
                let within = drawn < odds;
                drawn -= odds;
                within
            })
            .unwrap_or(last);
        Some(ShareAt(at as u32))
    }

    /// Whether one of it may be put down at `at` of `area`, where the terrain `terrain` of the
    /// area's lies: on what it lives on, within `ground`, and in the building the ground was laid
    /// in, or in none when it was laid under the open sky.
    fn lives_at(&self, area: &Area, ground: &LivedGround, at: Pos<Meters>, terrain: u8) -> bool {
        if !ground.holds(at) {
            return false;
        }
        let housed = area
            .building_at(at, Storey::GROUND)
            .map(|(building, _)| building);
        if housed != ground.home(area) {
            return false;
        }
        match &self.lives_on {
            None => true,
            Some(LivesOn::Terrains(terrains)) => area
                .terrains
                .get(usize::from(terrain))
                .is_some_and(|terrain| terrains.contains(terrain)),
            Some(LivesOn::Liquids(liquids)) => area
                .lying_at(at)
                .is_some_and(|lying| liquids.contains(&lying.liquid)),
        }
    }

    /// Whether one of it may be put down at `at` of `area`, as [`Self::lives_at`] tells with the
    /// terrain read there.
    pub fn suits(&self, area: &Area, ground: &LivedGround, at: Pos<Meters>) -> bool {
        self.lives_at(area, ground, at, area.laid().at(at))
    }
}

/// A population living in an area.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "as", rename_all = "snake_case", deny_unknown_fields)]
pub enum Lives {
    /// A lair: `count` of the population kept within `within` of a spot.
    Lair {
        population: PopulationId,
        #[schemars(with = "serial::PosRow")]
        #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
        at: Pos<Meters>,
        #[schemars(transform = SchemaMark::Count.with(true))]
        count: u32,
        within: Meters,
    },
    /// A patch: as many as the population's thickness gives the ground it lives on inside the
    /// outline, or `count` of them kept there.
    Patch {
        population: PopulationId,
        #[schemars(with = "Vec<serial::PosRow>")]
        #[serde(
            serialize_with = "serial::points",
            deserialize_with = "serial::points_from"
        )]
        outline: Vec<Pos<Meters>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(transform = SchemaMark::Count.with(true))]
        count: Option<u32>,
    },
    /// All the area's ground, wherever what the population lives on lies, by its thickness.
    Everywhere { population: PopulationId },
}

impl Lives {
    pub fn population(&self) -> PopulationId {
        match self {
            Lives::Lair { population, .. }
            | Lives::Patch { population, .. }
            | Lives::Everywhere { population } => *population,
        }
    }

    /// How many it keeps, when it lives by a count and not by its population's thickness.
    pub fn count(&self) -> Option<u32> {
        match self {
            Lives::Lair { count, .. } => Some(*count),
            Lives::Patch { count, .. } => *count,
            Lives::Everywhere { .. } => None,
        }
    }

    /// Where on the ground it stands: a lair's spot, the middle of a patch; none for one over
    /// all the area's ground.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            Lives::Lair { at, .. } => Some(*at),
            Lives::Patch { outline, .. } => {
                Some(Rect::from_points(outline.iter().copied()).center())
            }
            Lives::Everywhere { .. } => None,
        }
    }

    /// The points that place it on the ground.
    pub fn points_mut(&mut self) -> &mut [Pos<Meters>] {
        match self {
            Lives::Lair { at, .. } => std::slice::from_mut(at),
            Lives::Patch { outline, .. } => outline,
            Lives::Everywhere { .. } => &mut [],
        }
    }

    /// The ground it lives on in an area whose ground spans `area`.
    pub fn ground(&self, area: Rect<Meters>) -> LivedGround {
        match self {
            Lives::Lair { at, within, .. } => LivedGround {
                bounds: Rect::from_points([*at]).inflate(within.0, within.0),
                shape: LivedShape::Round {
                    at: *at,
                    within: *within,
                },
            },
            Lives::Patch { outline, .. } => LivedGround {
                bounds: Rect::from_points(outline.iter().copied()),
                shape: LivedShape::Outline(outline.clone()),
            },
            Lives::Everywhere { .. } => LivedGround::all(area),
        }
    }

    /// Holds it to what only its population's file tells, in an area painted with `terrains`:
    /// one laid by its thickness needs a thickness to live by, and one that lives on terrains
    /// needs the area to paint one of them.
    pub fn check_laid(
        &self,
        content: &Content,
        terrains: &[TerrainId],
        pointer: &str,
        cx: &mut RowCheck,
    ) {
        let population = self.population().get(content);
        if self.count().is_none() && population.per_square_km.0 <= 0.0 {
            cx.error(
                format!("{pointer}/population"),
                "no thickness to live by",
                format!("{} lives 0 to a km²", self.population().path(content)),
                "a population with a thickness, or a count of it to keep here",
            );
        }
        if let Some(LivesOn::Terrains(lived)) = &population.lives_on
            && !lived.iter().any(|terrain| terrains.contains(terrain))
        {
            cx.error(
                format!("{pointer}/population"),
                "lives on terrains the area doesn't paint",
                population.ground_named(content),
                "a population that lives on one of the terrains the area's paint names",
            );
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            Lives::Lair { count, within, .. } => {
                cx.range(
                    format!("{pointer}/count"),
                    *count,
                    1,
                    MOST_COUNTED,
                    "to live",
                );
                cx.range(
                    format!("{pointer}/within"),
                    within.0,
                    0.5,
                    WIDEST_LAIR.0,
                    "m",
                );
            }
            Lives::Patch { outline, count, .. } => {
                cx.count(
                    format!("{pointer}/outline"),
                    outline.len(),
                    3,
                    MAX_PATCH_POINTS,
                    "corners",
                );
                if let Some(count) = count {
                    cx.range(
                        format!("{pointer}/count"),
                        *count,
                        1,
                        MOST_COUNTED,
                        "to live",
                    );
                }
            }
            Lives::Everywhere { .. } => {}
        }
    }
}

/// The ground a population was laid on in an area.
#[derive(Clone, Debug, PartialEq)]
pub struct LivedGround {
    pub bounds: Rect<Meters>,
    shape: LivedShape,
}

#[derive(Clone, Debug, PartialEq)]
enum LivedShape {
    /// All of its bounds.
    All,
    Outline(Vec<Pos<Meters>>),
    Round {
        at: Pos<Meters>,
        within: Meters,
    },
}

impl LivedGround {
    /// All the ground of `bounds`.
    pub fn all(bounds: Rect<Meters>) -> LivedGround {
        LivedGround {
            bounds,
            shape: LivedShape::All,
        }
    }

    pub fn holds(&self, at: Pos<Meters>) -> bool {
        match &self.shape {
            LivedShape::All => self.bounds.contains(at),
            LivedShape::Outline(outline) => self.bounds.contains(at) && inside_outline(outline, at),
            LivedShape::Round { at: middle, within } => middle.distance_to(at) <= within.0,
        }
    }

    /// The spot it was laid at: a lair's own, or the middle of its corners.
    pub fn middle(&self) -> Pos<Meters> {
        match &self.shape {
            LivedShape::All => self.bounds.center(),
            LivedShape::Outline(outline) => {
                let sum = outline
                    .iter()
                    .fold(Pos::<Meters>::origin().to_vector(), |sum, point| {
                        sum + point.to_vector()
                    });
                Pos::origin() + sum / outline.len().max(1) as f64
            }
            LivedShape::Round { at, .. } => *at,
        }
    }

    /// The building of `area` it was laid in, by its place among the area's: none for ground laid
    /// under the open sky, or over more than a building holds.
    fn home(&self, area: &Area) -> Option<u32> {
        let housed = |at: Pos<Meters>| {
            area.building_at(at, Storey::GROUND)
                .map(|(building, _)| building)
        };
        match &self.shape {
            LivedShape::All => None,
            LivedShape::Round { at, .. } => housed(*at),
            LivedShape::Outline(outline) => {
                let home = housed(*outline.first()?)?;
                outline
                    .iter()
                    .all(|&corner| housed(corner) == Some(home))
                    .then_some(home)
            }
        }
    }

    /// How finely a chunk's ground is looked at for the share of it a population lives on.
    fn looks(&self) -> u32 {
        match self.shape {
            LivedShape::All => 2,
            _ => 4,
        }
    }
}

/// A population as an area lays it by its thickness: its module's place among the area's, and
/// the ground laid for it.
#[derive(Clone, Debug, PartialEq)]
pub struct ThickPopulation {
    pub module: u32,
    pub population: PopulationId,
    pub ground: LivedGround,
}

/// Who lives on each chunk of ground the world holds, and on the chunks let go that some who
/// live there have strayed from onto ground still held.
#[derive(Resource, Default)]
pub struct Inhabitants {
    chunks: HashMap<Chunk, Lived>,
    /// The chunks let go that some still live on.
    leaving: BTreeSet<Chunk>,
    /// The empty places of chunks still held, each to be lived on once its wait is over.
    empty: BTreeSet<(Chunk, u32)>,
    /// Each condition of the sky a share of those living on held ground follows, once, with
    /// whether anything of it held when the places were last seen to.
    followed: Vec<(SkyCondition, bool)>,
    /// Whether something stayed for its fight to end when the sky last turned.
    unsettled: bool,
    /// Whether places may be due that no tick has had lived on yet: ground came to be held, or
    /// the last tick had more of them than a tick sees to.
    owing: bool,
}

impl Inhabitants {
    /// How many live on the chunk at `at`.
    pub fn on(&self, at: Chunk) -> usize {
        self.chunks.get(&at).map_or(0, |lived| {
            lived
                .places
                .iter()
                .filter(|place| matches!(place.state, Dwelling::Lives { .. }))
                .count()
        })
    }
}

/// On whatever lives on a chunk of a population laid by its thickness; removing it leaves its
/// place empty.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable, on_remove = vacate)]
pub struct Inhabits {
    pub chunk: Chunk,
    pub place: u32,
}

/// What a chunk's ground offers the populations an area lays by their thickness as the world
/// comes to hold it: each with ground there, that ground, and the share of it the population
/// lives on. Reading the ground for it is work that never waits on a tick, so it is done beside
/// one, as the chunk's ground is held.
pub struct LivedOnChunk(Vec<Offered>);

struct Offered {
    /// The population's module, by its place among the area's.
    lives: u32,
    ground: Rect<Meters>,
    share: f32,
}

/// What `chunk`'s ground offers the populations the area `area_id` lays by their thickness, read
/// of its laid paint: each point it is looked at read once, however many populations look there.
pub fn ground_of(content: &Content, area_id: AreaId, chunk: Chunk) -> LivedOnChunk {
    let area = area::load(content, area_id);
    let Some(chunk_ground) = chunk.rect().intersection(&area.ground_size().bounds()) else {
        return LivedOnChunk(Vec::new());
    };
    let mut looked: Vec<(Rect<Meters>, u32, Vec<Look>)> = Vec::new();
    let offered = area
        .thick_populations()
        .filter_map(|laid| {
            let ground = laid.ground.bounds.intersection(&chunk_ground)?;
            let across = laid.ground.looks();
            let looks = match looked
                .iter()
                .find(|(at, finely, _)| *at == ground && *finely == across)
            {
                Some((_, _, looks)) => looks,
                None => {
                    looked.push((ground, across, looks(area, ground, across)));
                    &looked[looked.len() - 1].2
                }
            };
            let population = laid.population.get(content);
            let lived = looks
                .iter()
                .filter(|look| population.lives_at(area, &laid.ground, look.at, look.terrain))
                .count();
            (lived > 0).then_some(Offered {
                lives: laid.module,
                ground,
                share: lived as f32 / looks.len() as f32,
            })
        })
        .collect();
    LivedOnChunk(offered)
}

/// Has the populations the world's area lays by their thickness live on `chunk`, which the
/// world has come to hold: as many of each as its thickness draws for what the chunk's `ground`
/// offers it, or, where some who strayed from it live on, in every place left empty.
pub fn hold(world: &mut World, chunk: Chunk, ground: LivedOnChunk) {
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    if inhabitants.leaving.remove(&chunk) {
        let empty: Vec<u32> = inhabitants.chunks[&chunk]
            .places
            .iter()
            .enumerate()
            .filter(|(_, place)| !matches!(place.state, Dwelling::Lives { .. }))
            .map(|(place, _)| place as u32)
            .collect();
        for place in empty {
            inhabitants.vacate(chunk, place);
        }
        return;
    }
    if inhabitants.chunks.contains_key(&chunk) {
        return;
    }
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let mut places = Vec::new();
    let mut followed: Vec<&SkyCondition> = Vec::new();
    for offered in ground.0 {
        let Some(laid) = area.thick_population(offered.lives) else {
            continue;
        };
        let population = laid.population.get(&content);
        let count = world.resource_scope(|_, mut rng: Mut<Rng>| {
            count_on(population, offered.ground, offered.share, &mut rng)
        });
        if count > 0 {
            followed.extend(
                population
                    .spawns
                    .iter()
                    .filter_map(|share| share.when.as_ref()),
            );
        }
        places.extend((0..count).map(|_| Place {
            lives: offered.lives,
            ground: offered.ground,
            state: Dwelling::Vacant,
        }));
    }
    if places.is_empty() {
        return;
    }
    let pack = npc::next_pack(world);
    let count = places.len() as u32;
    let held: Vec<bool> = followed.iter().map(|when| holds(world, when)).collect();
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    for (when, held) in followed.into_iter().zip(held) {
        if !inhabitants.followed.iter().any(|(known, _)| known == when) {
            inhabitants.followed.push((when.clone(), held));
        }
    }
    inhabitants.chunks.insert(chunk, Lived { pack, places });
    inhabitants
        .empty
        .extend((0..count).map(|place| (chunk, place)));
    inhabitants.owing = true;
}

/// Has the populations keep nothing for `chunk`, which the world has let go, but the places of
/// those who strayed from it onto ground still held, until that ground goes too.
pub fn let_go(world: &mut World, chunk: Chunk) {
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    let Some(lived) = inhabitants.chunks.get(&chunk) else {
        return;
    };
    let count = lived.places.len() as u32;
    let lived_on = lived.lived_on();
    for place in 0..count {
        inhabitants.empty.remove(&(chunk, place));
    }
    if lived_on {
        inhabitants.leaving.insert(chunk);
    } else {
        inhabitants.chunks.remove(&chunk);
    }
}

/// Takes `body`, which stands on ground the world has let go, out of the world. One that is
/// alive did not fall: where the chunk it lives on is still held, its place is lived on again
/// at once.
pub fn release(world: &mut World, body: Entity) {
    let Some(&Inhabits { chunk, place }) = world.get::<Inhabits>(body) else {
        return;
    };
    let fell = stat::is_dead(world, body);
    leave(world, body);
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    if !fell && !inhabitants.leaving.contains(&chunk) {
        inhabitants.vacate(chunk, place);
    }
}

/// Whether places may be due that no tick has had lived on yet.
pub fn owes(world: &World) -> bool {
    world.resource::<Inhabitants>().owing
}

/// Whether a place of `chunk` waits to be lived on as soon as may be: what an arrival in sight
/// of it waits for.
pub fn owes_on(world: &World, chunk: Chunk) -> bool {
    let inhabitants = world.resource::<Inhabitants>();
    inhabitants
        .empty
        .range((chunk, 0)..=(chunk, u32::MAX))
        .any(|(_, place)| {
            matches!(
                inhabitants.chunks[&chunk].places[*place as usize].state,
                Dwelling::Vacant
            )
        })
}

/// Has every place that is due lived on, however many: what a world whose ground is held at
/// once asks for.
pub fn fill_owed(world: &mut World) {
    let mut characters: Watching = world.query_filtered();
    settle_in(world, &mut characters, usize::MAX);
}

/// Once the sky has turned for those living on the chunks held, takes away what is out under it
/// no longer and looks again at the places nothing was out for; then has the empty places lived
/// on once their wait is over, as many as the tick's share of that work allows: at once on
/// ground the world came to hold, after the population's respawn where one fell.
pub fn tend(world: &mut World, characters: &mut Watching) {
    if world.resource::<Inhabitants>().turned(world) {
        turn(world);
    }
    let most = held_ground::work_a_tick(world, SETTLED_A_TICK);
    settle_in(world, characters, most);
}

/// How much of `share` is out under the world's sky, 0 to 1.
pub(super) fn out(world: &World, share: &SpawnShare) -> f32 {
    sky::share(world, share.when.as_ref())
}

/// The most places a tick has lived on where few characters stand, so ground coming to be held
/// never makes a tick long.
const SETTLED_A_TICK: usize = 8;

/// How many of `population` are drawn to live on `ground`, of which it lives on `share`: the
/// whole ones, and one more as likely as what is left over.
fn count_on(population: &PopulationDef, ground: Rect<Meters>, share: f32, rng: &mut Rng) -> u32 {
    let square_km = ground.width() * ground.height() / 1_000_000.0;
    let expected = f64::from(population.per_square_km.0) * square_km * f64::from(share);
    let whole = expected.floor();
    whole as u32 + u32::from(f64::from(rng.rand_float()) < expected - whole)
}

/// Sees to the places of the chunks held now that the sky has turned: what is out under it no
/// longer leaves, each once it is out of combat, its place to be lived on again within its
/// population's respawn; and a place nothing was out for is looked at again.
fn turn(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let inhabitants = world.resource::<Inhabitants>();
    let mut over: Vec<(Entity, Chunk, u32, Seconds)> = Vec::new();
    let mut idle: Vec<(Chunk, u32, Seconds)> = Vec::new();
    for (chunk, lived) in &inhabitants.chunks {
        if inhabitants.leaving.contains(chunk) {
            continue;
        }
        for (place, kept) in lived.places.iter().enumerate() {
            let Some(laid) = area.thick_population(kept.lives) else {
                continue;
            };
            let population = laid.population.get(&content);
            let Some(respawn) = population.respawn else {
                continue;
            };
            match kept.state {
                Dwelling::Lives { share, stands }
                    if out(world, share.of(population)) <= 0.0 && !stat::is_dead(world, stands) =>
                {
                    over.push((stands, *chunk, place as u32, respawn));
                }
                Dwelling::Idle
                    if population
                        .spawns
                        .iter()
                        .any(|share| out(world, share) > 0.0) =>
                {
                    idle.push((*chunk, place as u32, respawn));
                }
                _ => {}
            }
        }
    }
    let held: Vec<bool> = inhabitants
        .followed
        .iter()
        .map(|(when, _)| holds(world, when))
        .collect();
    let now = time::uptime(world);
    let mut settled = true;
    let mut eased: Vec<(Chunk, u32, Seconds)> = idle;
    for (stands, chunk, place, respawn) in over {
        if combat::in_combat(world, stands) {
            settled = false;
            continue;
        }
        leave(world, stands);
        eased.push((chunk, place, respawn));
    }
    for (chunk, place, respawn) in eased {
        // It comes back over its respawn and never at a stroke, so a land turns from one share
        // to the next as its creatures would.
        let waited = Seconds(world.resource_mut::<Rng>().rand_float() * respawn.0);
        let mut inhabitants = world.resource_mut::<Inhabitants>();
        if let Some(kept) = inhabitants
            .chunks
            .get_mut(&chunk)
            .and_then(|lived| lived.places.get_mut(place as usize))
        {
            kept.state = Dwelling::Fell {
                since: now - waited,
            };
            inhabitants.empty.insert((chunk, place));
        }
    }
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    for ((_, was), held) in inhabitants.followed.iter_mut().zip(held) {
        *was = held;
    }
    inhabitants.unsettled = !settled;
}

fn settle_in(world: &mut World, characters: &mut Watching, most: usize) {
    let inhabitants = world.resource::<Inhabitants>();
    if inhabitants.empty.is_empty() {
        if inhabitants.owing {
            world.resource_mut::<Inhabitants>().owing = false;
        }
        return;
    }
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    let area = area::load(&content, area_id);
    let now = time::uptime(world);
    let mut due: Vec<(Chunk, u32)> = Vec::new();
    let mut owing = false;
    for &(chunk, place) in &inhabitants.empty {
        let lived = &inhabitants.chunks[&chunk].places[place as usize];
        let Some(laid) = area.thick_population(lived.lives) else {
            continue;
        };
        let is_due = match (lived.state, laid.population.get(&content).respawn) {
            (Dwelling::Vacant, _) => true,
            (Dwelling::Fell { since }, Some(respawn)) => now - since >= respawn,
            _ => false,
        };
        if !is_due {
            continue;
        }
        if due.len() == most {
            owing = true;
            break;
        }
        due.push((chunk, place));
    }
    if inhabitants.owing != owing {
        world.resource_mut::<Inhabitants>().owing = owing;
    }
    if due.is_empty() {
        return;
    }
    let watching: Vec<Pos<Meters>> = characters.iter(world).map(|at| at.pos).collect();
    for (chunk, place) in due {
        world
            .resource_mut::<Inhabitants>()
            .empty
            .remove(&(chunk, place));
        live(world, &content, area, chunk, place, &watching);
    }
}

struct Lived {
    pack: npc::Pack,
    places: Vec<Place>,
}

impl Lived {
    fn lived_on(&self) -> bool {
        self.places
            .iter()
            .any(|place| matches!(place.state, Dwelling::Lives { .. }))
    }
}

struct Place {
    /// The population it is a place of, as its module's index among the area's.
    lives: u32,
    /// The ground of the chunk the population holds, which what lives there is put down on.
    ground: Rect<Meters>,
    state: Dwelling,
}

#[derive(Clone, Copy)]
enum Dwelling {
    /// Lived on by `stands`, drawn from `share` of its population.
    Lives { share: ShareAt, stands: Entity },
    /// Empty since who lived there fell.
    Fell { since: Seconds },
    /// Empty, to be lived on as soon as may be: on ground the world came to hold, or left by
    /// one that went with ground let go.
    Vacant,
    /// Empty, as nothing of its population is out under the sky.
    Idle,
}

impl Inhabitants {
    /// Leaves the place empty, to be lived on again at once, where its chunk is held.
    fn vacate(&mut self, chunk: Chunk, place: u32) {
        let Some(lived) = self
            .chunks
            .get_mut(&chunk)
            .and_then(|lived| lived.places.get_mut(place as usize))
        else {
            return;
        };
        lived.state = Dwelling::Vacant;
        self.empty.insert((chunk, place));
        self.owing = true;
    }

    /// Whether the sky has turned for those living on the chunks held since their places were
    /// last seen to, or that left something to see to.
    fn turned(&self, world: &World) -> bool {
        self.unsettled
            || self
                .followed
                .iter()
                .any(|(when, held)| holds(world, when) != *held)
    }
}

/// Has one of its population live in the place `place` of `chunk`, somewhere on what it lives
/// on there; it stays empty where nothing of that can be stood on, and idle while nothing of
/// the population is out under the sky. What lives there roams the chunks around its own.
fn live(
    world: &mut World,
    content: &Content,
    area: &Area,
    chunk: Chunk,
    place: u32,
    watching: &[Pos<Meters>],
) {
    let area_id = world.resource::<WorldArea>().0;
    let Some(lived) = world.resource::<Inhabitants>().chunks.get(&chunk) else {
        return;
    };
    let pack = lived.pack;
    let Place { lives, ground, .. } = lived.places[place as usize];
    let Some(laid) = area.thick_population(lives) else {
        return;
    };
    let population = laid.population.get(content);
    let drawn = world.resource_scope(|world, mut rng: Mut<Rng>| {
        population.draw(&mut rng, |share| out(world, share))
    });
    let Some(share) = drawn else {
        set(world, chunk, place, Dwelling::Idle);
        return;
    };
    let what = share.of(population).what;
    let suits = |world: &World, at: Pos<Meters>| {
        population.suits(area, &laid.ground, at)
            && match what {
                Spawns::Resource { resource } => resource::room_at(world, resource, at, area_id),
                Spawns::Npc { .. } => true,
            }
    };
    let walk = if population.afloat() {
        area.standing_liquid()
            .expect("an area that lays a population on liquid keeps a field of its liquid")
    } else {
        area.walk_for(matches!(what, Spawns::Npc { .. }), false)
    };
    let Some(at) =
        spawner::free_point(world, area_id, ground, watching, &suits, &|_, rng, fits| {
            walk.random_point_within(rng, ground, fits)
        })
    else {
        return;
    };
    let stands = match what {
        Spawns::Npc { npc } => {
            let around = chunk.rect().inflate(CHUNK_SIDE.0, CHUNK_SIDE.0);
            let roams = laid.ground.bounds.intersection(&around).unwrap_or(around);
            let entity = npc::spawn(world, npc, at, area_id, Some(pack));
            world.entity_mut(entity).insert((Wild, Roams(roams)));
            entity
        }
        Spawns::Resource { resource } => {
            let entity = resource::spawn(world, resource, at, area_id);
            if population.afloat() {
                world.entity_mut(entity).insert(ResourceAfloat);
            }
            entity
        }
    };
    world.entity_mut(stands).insert(Inhabits { chunk, place });
    spawner::file(world, stands);
    set(world, chunk, place, Dwelling::Lives { share, stands });
}

fn set(world: &mut World, chunk: Chunk, place: u32, state: Dwelling) {
    if let Some(kept) = world
        .resource_mut::<Inhabitants>()
        .chunks
        .get_mut(&chunk)
        .and_then(|lived| lived.places.get_mut(place as usize))
    {
        kept.state = state;
    }
}

/// Takes `body` out of the world, as what lives of a population goes.
fn leave(world: &mut World, body: Entity) {
    match world.get::<Npc>(body) {
        Some(_) => npc::despawn(world, body),
        None => {
            world.despawn(body);
        }
    }
}

/// Whether anything of what follows `when` is out under the world's sky.
fn holds(world: &World, when: &SkyCondition) -> bool {
    sky::share(world, Some(when)) > 0.0
}

/// A point of a chunk's ground looked at, with the terrain that lies there.
struct Look {
    at: Pos<Meters>,
    terrain: u8,
}

/// The points `ground` is looked at for the share of it a population lives on: `across` of them
/// across and down, each at the middle of its part.
fn looks(area: &Area, ground: Rect<Meters>, across: u32) -> Vec<Look> {
    let step: Size<Meters> = Size::new(
        ground.width() / f64::from(across),
        ground.height() / f64::from(across),
    );
    (0..across)
        .flat_map(|row| (0..across).map(move |column| (column, row)))
        .map(|(column, row)| {
            let at = Pos::new(
                ground.origin.x + (f64::from(column) + 0.5) * step.width,
                ground.origin.y + (f64::from(row) + 0.5) * step.height,
            );
            Look {
                at,
                terrain: area.laid().at(at),
            }
        })
        .collect()
}

fn vacate(mut world: DeferredWorld, context: HookContext) {
    let Inhabits { chunk, place } = *world
        .get::<Inhabits>(context.entity)
        .expect("the component being removed");
    let since = time::uptime(&world);
    let Some(mut inhabitants) = world.get_resource_mut::<Inhabitants>() else {
        return;
    };
    let Some(lived) = inhabitants.chunks.get_mut(&chunk) else {
        return;
    };
    let Some(state) = lived.places.get_mut(place as usize) else {
        return;
    };
    state.state = Dwelling::Fell { since };
    let lived_on = lived.lived_on();
    if !inhabitants.leaving.contains(&chunk) {
        inhabitants.empty.insert((chunk, place));
    } else if !lived_on {
        inhabitants.leaving.remove(&chunk);
        inhabitants.chunks.remove(&chunk);
    }
}
