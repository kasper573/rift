//! Wildlife that lives across the land wherever its terrains are painted, however far the land
//! reaches: each chunk of ground the world comes to hold is lived on by as many as the habitat's
//! density gives the share of the chunk its terrains cover, and they go with the ground they
//! stand on once the world lets it go, so a land costs only what its characters are near.

use std::collections::BTreeSet;

use bevy_ecs::lifecycle::HookContext;
use bevy_ecs::prelude::*;
use bevy_ecs::world::DeferredWorld;
use bevy_platform::collections::HashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::chunk::{CHUNK_SIDE, Chunk};
use crate::core::content::{Content, RowCheck, SchemaMark, serial};
use crate::core::math::{Pos, Rect, Rng, Size};
use crate::core::time;
use crate::core::units::{Meters, PerSquareKm, Seconds};
use crate::systems::area::{self, Area, AreaId, AreaModule, TerrainId, Wild};
use crate::systems::npc::{self, Npc, Roams};
use crate::systems::resource;
use crate::systems::spawner::{self, Spawns, Watching};
use crate::systems::{WorldArea, held_ground, stat};

/// Wildlife that lives on its terrains within its bounds, or the whole area without them: on a
/// square kilometre painted wholly with them live `per_square_km` of it, each drawn from its
/// shares by weight, on less ground as many fewer.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Habitat {
    pub spawns: Vec<HabitatShare>,
    /// The terrains it lives on, as the area's paint names them.
    pub terrains: Vec<TerrainId>,
    pub per_square_km: PerSquareKm,
    /// How long the place of one that fell stays empty while a character is near. Without one,
    /// it is lived on again only once the ground is come to anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn: Option<Seconds>,
    #[schemars(with = "Option<serial::RectRow>")]
    #[serde(
        default,
        serialize_with = "serial::opt_rect",
        deserialize_with = "serial::opt_rect_from",
        skip_serializing_if = "Option::is_none"
    )]
    pub within: Option<Rect<Meters>>,
}

/// One kind of what lives in a habitat, as likely as its weight among the others.
#[derive(JsonSchema, Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct HabitatShare {
    #[serde(flatten)]
    pub what: Spawns,
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub weight: u32,
}

impl Habitat {
    pub fn npcs(&self) -> impl Iterator<Item = npc::NpcId> + '_ {
        self.spawns.iter().filter_map(|share| match share.what {
            Spawns::Npc { npc } => Some(npc),
            Spawns::Resource { .. } => None,
        })
    }

    pub fn resources(&self) -> impl Iterator<Item = resource::ResourceId> + '_ {
        self.spawns.iter().filter_map(|share| match share.what {
            Spawns::Resource { resource } => Some(resource),
            Spawns::Npc { .. } => None,
        })
    }

    /// The files it spawns, as a problem names them.
    pub fn named(&self, content: &Content) -> String {
        let mut paths: Vec<&str> = Vec::new();
        for path in self.spawns.iter().map(|share| share.what.path(content)) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths.join(", ")
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/spawns"), self.spawns.len(), 1, "kinds");
        cx.at_least(
            format!("{pointer}/terrains"),
            self.terrains.len(),
            1,
            "terrains",
        );
        cx.at_least(
            format!("{pointer}/per_square_km"),
            self.per_square_km.0,
            0.0,
            "per km²",
        );
        for (index, share) in self.spawns.iter().enumerate() {
            cx.at_least(
                format!("{pointer}/spawns/{index}/weight"),
                share.weight,
                1,
                "weight",
            );
        }
        if let Some(respawn) = self.respawn {
            cx.at_least(format!("{pointer}/respawn"), respawn.0, 0.0, "seconds");
        }
    }

    /// Holds the habitat to living only on terrains its area's paint names, `terrains`.
    pub fn check_terrains(&self, pointer: &str, terrains: &[TerrainId], cx: &mut RowCheck) {
        for (index, terrain) in self.terrains.iter().enumerate() {
            if !terrains.contains(terrain) {
                cx.error(
                    format!("{pointer}/terrains/{index}"),
                    "a terrain the area doesn't paint",
                    "a terrain missing from the area's terrains",
                    "one of the terrains the area's paint names",
                );
            }
        }
    }

    /// How many are drawn to live on `ground`, its share painted with the habitat's terrains as
    /// `painted` says: the whole ones, and one more as likely as what is left over.
    fn count_on(&self, ground: Rect<Meters>, painted: f32, rng: &mut Rng) -> u32 {
        let square_km = ground.width() * ground.height() / 1_000_000.0;
        let expected = f64::from(self.per_square_km.0) * square_km * f64::from(painted);
        let whole = expected.floor();
        whole as u32 + u32::from(f64::from(rng.rand_float()) < expected - whole)
    }

    /// One of its shares, each as likely as its weight.
    fn draw(&self, rng: &mut Rng) -> Option<Spawns> {
        let total: u32 = self.spawns.iter().map(|share| share.weight).sum();
        let mut drawn = (rng.rand_float() * total as f32) as u32;
        self.spawns.iter().find_map(|share| {
            if drawn < share.weight {
                Some(share.what)
            } else {
                drawn -= share.weight;
                None
            }
        })
    }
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
                .filter(|place| matches!(place.state, Dwelling::Lives))
                .count()
        })
    }
}

/// On whatever lives on a chunk of a habitat; removing it leaves its place empty.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable, on_remove = vacate)]
pub struct Inhabits {
    pub chunk: Chunk,
    pub place: u32,
}

/// What a chunk's ground offers the area's habitats as the world comes to hold it: each habitat
/// with ground there, that ground, and the share of it the habitat's terrains cover. Reading
/// the paint for it is work that never waits on a tick, so it is done beside one, as the
/// chunk's ground is held.
pub struct HabitatGround(Vec<Offered>);

struct Offered {
    habitat: u32,
    ground: Rect<Meters>,
    painted: f32,
}

/// What `chunk`'s ground offers the habitats of the area `area_id`, read of its laid paint: each
/// point it is looked at read once, however many habitats look there.
pub fn ground_of(content: &Content, area_id: AreaId, chunk: Chunk) -> HabitatGround {
    let area = area::load(content, area_id);
    let placed = area::placed(content, area_id);
    let Some(chunk_ground) = chunk.rect().intersection(&area.ground_size().bounds()) else {
        return HabitatGround(Vec::new());
    };
    let mut looked: Vec<(Rect<Meters>, Vec<u8>)> = Vec::new();
    let offered = area
        .habitats()
        .filter_map(|index| {
            let AreaModule::Habitat(habitat) = &placed[index as usize].module else {
                return None;
            };
            let ground = habitat.within.map_or(Some(chunk_ground), |within| {
                within.intersection(&chunk_ground)
            })?;
            let terrains = match looked.iter().find(|(at, _)| *at == ground) {
                Some((_, terrains)) => terrains,
                None => {
                    looked.push((ground, looks(area, ground)));
                    &looked[looked.len() - 1].1
                }
            };
            let painted = painted_share(area, habitat, terrains);
            (painted > 0.0).then_some(Offered {
                habitat: index,
                ground,
                painted,
            })
        })
        .collect();
    HabitatGround(offered)
}

/// Has the habitats of the world's area live on `chunk`, which the world has come to hold: as
/// many of each as its density draws for what the chunk's `ground` offers it, or, where some who
/// strayed from it live on, in every place left empty.
pub fn hold(world: &mut World, chunk: Chunk, ground: HabitatGround) {
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    if inhabitants.leaving.remove(&chunk) {
        let empty: Vec<u32> = inhabitants.chunks[&chunk]
            .places
            .iter()
            .enumerate()
            .filter(|(_, place)| !matches!(place.state, Dwelling::Lives))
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
    let placed = area::placed(&content, world.resource::<WorldArea>().0);
    let mut places = Vec::new();
    for offered in ground.0 {
        let AreaModule::Habitat(habitat) = &placed[offered.habitat as usize].module else {
            continue;
        };
        let count = world.resource_scope(|_, mut rng: Mut<Rng>| {
            habitat.count_on(offered.ground, offered.painted, &mut rng)
        });
        places.extend((0..count).map(|_| Place {
            habitat: offered.habitat,
            ground: offered.ground,
            state: Dwelling::Vacant,
        }));
    }
    if places.is_empty() {
        return;
    }
    let pack = npc::next_pack(world);
    let count = places.len() as u32;
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    inhabitants.chunks.insert(chunk, Lived { pack, places });
    inhabitants
        .empty
        .extend((0..count).map(|place| (chunk, place)));
    inhabitants.owing = true;
}

/// Has the habitats keep nothing for `chunk`, which the world has let go, but the places of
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
    match world.get::<Npc>(body) {
        Some(_) => npc::despawn(world, body),
        None => {
            world.despawn(body);
        }
    }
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

/// Has the empty places of the chunks held lived on once their wait is over, as many as the
/// tick's share of that work allows: at once on ground the world came to hold, after the
/// habitat's respawn where one fell.
pub fn tend(world: &mut World, characters: &mut Watching) {
    let most = held_ground::work_a_tick(world, SETTLED_A_TICK);
    settle_in(world, characters, most);
}

/// The most places a tick has lived on where few characters stand, so ground coming to be held
/// never makes a tick long.
const SETTLED_A_TICK: usize = 8;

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
    let placed = area::placed(&content, area_id);
    let now = time::uptime(world);
    let mut due: Vec<(Chunk, u32)> = Vec::new();
    let mut owing = false;
    for &(chunk, place) in &inhabitants.empty {
        let lived = &inhabitants.chunks[&chunk].places[place as usize];
        let AreaModule::Habitat(habitat) = &placed[lived.habitat as usize].module else {
            continue;
        };
        let is_due = match (lived.state, habitat.respawn) {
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
            .any(|place| matches!(place.state, Dwelling::Lives))
    }
}

struct Place {
    /// The habitat it is a place of, as its module's index among the area's.
    habitat: u32,
    /// The ground of the chunk the habitat holds, which what lives there is put down on.
    ground: Rect<Meters>,
    state: Dwelling,
}

#[derive(Clone, Copy)]
enum Dwelling {
    Lives,
    /// Empty since who lived there fell.
    Fell {
        since: Seconds,
    },
    /// Empty, to be lived on as soon as may be: on ground the world came to hold, or left by
    /// one that went with ground let go.
    Vacant,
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
}

/// How finely a chunk's paint is looked at for the share of it a habitat's terrains cover.
const PAINT_LOOKS: u32 = 2;

/// Has one of its habitat live in the place `place` of `chunk`, somewhere on its terrains
/// there; it stays empty where none of them is walkable. What lives there roams the chunks
/// around its own.
fn live(
    world: &mut World,
    content: &Content,
    area: &Area,
    chunk: Chunk,
    place: u32,
    watching: &[Pos<Meters>],
) {
    let area_id = world.resource::<WorldArea>().0;
    let placed = area::placed(content, area_id);
    let Some(lived) = world.resource::<Inhabitants>().chunks.get(&chunk) else {
        return;
    };
    let pack = lived.pack;
    let Place {
        habitat: index,
        ground,
        ..
    } = lived.places[place as usize];
    let AreaModule::Habitat(habitat) = &placed[index as usize].module else {
        return;
    };
    let Some(what) = world.resource_scope(|_, mut rng: Mut<Rng>| habitat.draw(&mut rng)) else {
        return;
    };
    let suits = |world: &World, at: Pos<Meters>| {
        lives_on(area, habitat, at)
            && match what {
                Spawns::Resource { resource } => resource::room_at(world, resource, at, area_id),
                Spawns::Npc { .. } => true,
            }
    };
    let wild = matches!(what, Spawns::Npc { .. });
    let walk = area.walk_for(wild, false);
    let Some(at) =
        spawner::free_point(world, area_id, ground, watching, &suits, &|_, rng, fits| {
            walk.random_point_within(rng, ground, fits)
        })
    else {
        return;
    };
    let lives = match what {
        Spawns::Npc { npc } => {
            let around = chunk.rect().inflate(CHUNK_SIDE.0, CHUNK_SIDE.0);
            let roams = habitat
                .within
                .and_then(|within| within.intersection(&around))
                .unwrap_or(around);
            let entity = npc::spawn(world, npc, at, area_id, Some(pack));
            world.entity_mut(entity).insert((Wild, Roams(roams)));
            entity
        }
        Spawns::Resource { resource } => resource::spawn(world, resource, at, area_id),
    };
    world.entity_mut(lives).insert(Inhabits { chunk, place });
    spawner::file(world, lives);
    if let Some(lived) = world.resource_mut::<Inhabitants>().chunks.get_mut(&chunk) {
        lived.places[place as usize].state = Dwelling::Lives;
    }
}

/// The terrains `ground` is looked at for a habitat's share of it: [`PAINT_LOOKS`] across and
/// down, each at the middle of its part.
fn looks(area: &Area, ground: Rect<Meters>) -> Vec<u8> {
    let step: Size<Meters> = Size::new(
        ground.width() / f64::from(PAINT_LOOKS),
        ground.height() / f64::from(PAINT_LOOKS),
    );
    (0..PAINT_LOOKS)
        .flat_map(|row| (0..PAINT_LOOKS).map(move |column| (column, row)))
        .map(|(column, row)| {
            area.laid().at(Pos::new(
                ground.origin.x + (f64::from(column) + 0.5) * step.width,
                ground.origin.y + (f64::from(row) + 0.5) * step.height,
            ))
        })
        .collect()
}

/// How much of the ground looked at as `looks` is painted with the habitat's terrains, 0 to 1.
fn painted_share(area: &Area, habitat: &Habitat, looks: &[u8]) -> f32 {
    let painted = looks
        .iter()
        .filter(|&&terrain| is_lived_on(area, habitat, terrain))
        .count();
    painted as f32 / looks.len() as f32
}

fn is_lived_on(area: &Area, habitat: &Habitat, terrain: u8) -> bool {
    area.terrains
        .get(usize::from(terrain))
        .is_some_and(|terrain| habitat.terrains.contains(terrain))
}

fn lives_on(area: &Area, habitat: &Habitat, at: Pos<Meters>) -> bool {
    is_lived_on(area, habitat, area.laid().at(at))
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
