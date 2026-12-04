//! Wildlife that lives across the land wherever its terrains are painted, however far the land
//! reaches: each tile of ground a character comes near is lived on by as many as the habitat's
//! density gives the share of the tile its terrains cover, and they leave once no character is
//! near and none of them is in a fight, so a land costs only what its characters are near.

use std::collections::BTreeSet;

use bevy_ecs::lifecycle::HookContext;
use bevy_ecs::prelude::*;
use bevy_ecs::world::DeferredWorld;
use bevy_platform::collections::HashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, RowCheck, SchemaMark, serial};
use crate::core::ground::TileAt;
use crate::core::math::{Pos, Rect, Rng, Size};
use crate::core::time;
use crate::core::units::{Meters, PerSquareKm, Seconds};
use crate::systems::area::{self, Area, AreaModule, TerrainId, Wild};
use crate::systems::movement::Position;
use crate::systems::npc::{self, Npc, Roams};
use crate::systems::player::PlayedBy;
use crate::systems::resource;
use crate::systems::spawner::{self, Spawns};
use crate::systems::{WorldArea, combat};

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

/// Who lives on each tile of ground the world holds, and on the tiles let go where some are
/// still in a fight.
#[derive(Resource, Default)]
pub struct Inhabitants {
    tiles: HashMap<TileAt, Lived>,
    /// The tiles let go that some still live on.
    leaving: BTreeSet<TileAt>,
    /// The places that fell, of tiles still held, to be lived on again once their wait is over.
    fallen: BTreeSet<(TileAt, u32)>,
}

impl Inhabitants {
    /// How many live on the tile at `at`.
    pub fn on(&self, at: TileAt) -> usize {
        self.tiles.get(&at).map_or(0, |lived| {
            lived
                .places
                .iter()
                .filter(|place| matches!(place.state, Dwelling::Lives(_)))
                .count()
        })
    }
}

/// On whatever lives on a tile of a habitat; removing it leaves its place empty.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable, on_remove = vacate)]
pub struct Inhabits {
    pub tile: TileAt,
    pub place: u32,
}

/// Has the habitats of the world's area live on every tile of `held` they don't live on yet, and
/// begins letting go of every other tile they live on.
pub fn follow_ground(world: &mut World, held: &BTreeSet<TileAt>) {
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    if area::load(&content, area_id).habitats().next().is_none() {
        return;
    }
    let inhabitants = world.resource::<Inhabitants>();
    let let_go: Vec<TileAt> = inhabitants
        .tiles
        .keys()
        .filter(|tile| !held.contains(tile) && !inhabitants.leaving.contains(tile))
        .copied()
        .collect();
    let arrived: Vec<TileAt> = held
        .iter()
        .filter(|tile| !inhabitants.tiles.contains_key(*tile) || inhabitants.leaving.contains(tile))
        .copied()
        .collect();
    let mut inhabitants = world.resource_mut::<Inhabitants>();
    for tile in let_go {
        inhabitants.leaving.insert(tile);
        inhabitants.fallen.retain(|(fallen, _)| *fallen != tile);
    }
    for tile in arrived {
        if world.resource_mut::<Inhabitants>().leaving.remove(&tile) {
            come_back(world, &content, tile);
        } else {
            settle(world, &content, tile);
        }
    }
    leave(world);
}

/// Lets go of what lives on tiles let go, but for those in a fight, and has every place that fell
/// on a tile still held lived on again once its wait is over.
pub fn tend(world: &mut World, characters: &mut QueryState<&'static Position, With<PlayedBy>>) {
    let inhabitants = world.resource::<Inhabitants>();
    if !inhabitants.leaving.is_empty() {
        leave(world);
    }
    if world.resource::<Inhabitants>().fallen.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    let area = area::load(&content, area_id);
    let placed = area::placed(&content, area_id);
    let now = time::uptime(world);
    let inhabitants = world.resource::<Inhabitants>();
    let due: Vec<(TileAt, u32)> = inhabitants
        .fallen
        .iter()
        .filter(|(tile, place)| {
            let place = &inhabitants.tiles[tile].places[*place as usize];
            let AreaModule::Habitat(habitat) = &placed[place.habitat as usize].module else {
                return false;
            };
            match (place.state, habitat.respawn) {
                (Dwelling::Fell { since }, Some(respawn)) => now - since >= respawn,
                _ => false,
            }
        })
        .copied()
        .collect();
    if due.is_empty() {
        return;
    }
    let watching: Vec<Pos<Meters>> = characters.iter(world).map(|at| at.pos).collect();
    for (tile, place) in due {
        world
            .resource_mut::<Inhabitants>()
            .fallen
            .remove(&(tile, place));
        live(world, &content, area, tile, place, &watching);
    }
}

struct Lived {
    pack: npc::Pack,
    places: Vec<Place>,
}

struct Place {
    /// The habitat it is a place of, as its module's index among the area's.
    habitat: u32,
    /// The ground of the tile the habitat holds, which what lives there roams.
    ground: Rect<Meters>,
    state: Dwelling,
}

#[derive(Clone, Copy)]
enum Dwelling {
    Lives(Entity),
    Fell { since: Seconds },
}

/// How finely a tile's paint is looked at for the share of it a habitat's terrains cover.
const PAINT_LOOKS: u32 = 16;

/// Draws how many of each habitat of the area live on the tile at `tile`, and has each of them
/// live there.
fn settle(world: &mut World, content: &Content, tile: TileAt) {
    let area_id = world.resource::<WorldArea>().0;
    let area = area::load(content, area_id);
    let placed = area::placed(content, area_id);
    let tile_ground = tile.rect(area.ground_size());
    let mut places = Vec::new();
    for index in area.habitats() {
        let AreaModule::Habitat(habitat) = &placed[index as usize].module else {
            continue;
        };
        let Some(ground) = habitat.within.map_or(Some(tile_ground), |within| {
            within.intersection(&tile_ground)
        }) else {
            continue;
        };
        let painted = painted_share(area, habitat, ground);
        if painted <= 0.0 {
            continue;
        }
        let count = world
            .resource_scope(|_, mut rng: Mut<Rng>| habitat.count_on(ground, painted, &mut rng));
        places.extend((0..count).map(|_| Place {
            habitat: index,
            ground,
            state: Dwelling::Fell {
                since: Seconds(0.0),
            },
        }));
    }
    // A tile nothing lives on is settled all the same, so it isn't looked at again each time
    // the ground held changes.
    let pack = npc::next_pack(world);
    let count = places.len() as u32;
    world
        .resource_mut::<Inhabitants>()
        .tiles
        .insert(tile, Lived { pack, places });
    for place in 0..count {
        live(world, content, area, tile, place, &[]);
    }
}

/// Has every empty place of the tile at `tile`, which was being let go, lived on again: the ground
/// is come to anew.
fn come_back(world: &mut World, content: &Content, tile: TileAt) {
    let area = area::load(content, world.resource::<WorldArea>().0);
    let empty: Vec<u32> = world.resource::<Inhabitants>().tiles[&tile]
        .places
        .iter()
        .enumerate()
        .filter(|(_, place)| matches!(place.state, Dwelling::Fell { .. }))
        .map(|(index, _)| index as u32)
        .collect();
    for place in empty {
        live(world, content, area, tile, place, &[]);
    }
}

/// Has one of its habitat live in the place `place` of the tile at `tile`, somewhere on its
/// terrains; it stays empty where none of them is walkable.
fn live(
    world: &mut World,
    content: &Content,
    area: &Area,
    tile: TileAt,
    place: u32,
    watching: &[Pos<Meters>],
) {
    let area_id = world.resource::<WorldArea>().0;
    let placed = area::placed(content, area_id);
    let Some(lived) = world.resource::<Inhabitants>().tiles.get(&tile) else {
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
    let suits = |at: Pos<Meters>| lives_on(area, habitat, at);
    let wild = matches!(what, Spawns::Npc { .. });
    let walk = area.walk_for(wild, false);
    let Some(at) = spawner::free_point(world, &walk, area_id, Some(ground), watching, &suits)
    else {
        return;
    };
    let lives = match what {
        Spawns::Npc { npc } => {
            let entity = npc::spawn(world, npc, at, area_id, Some(pack));
            world.entity_mut(entity).insert((Wild, Roams(ground)));
            entity
        }
        Spawns::Resource { resource } => resource::spawn(world, resource, at, area_id),
    };
    world.entity_mut(lives).insert(Inhabits { tile, place });
    if let Some(lived) = world.resource_mut::<Inhabitants>().tiles.get_mut(&tile) {
        lived.places[place as usize].state = Dwelling::Lives(lives);
    }
}

/// Lets go of what lives on the tiles let go, but for those in a fight, and of every tile nothing
/// lives on any more.
fn leave(world: &mut World) {
    let leaving: Vec<TileAt> = world
        .resource::<Inhabitants>()
        .leaving
        .iter()
        .copied()
        .collect();
    for tile in leaving {
        let living: Vec<Entity> = world.resource::<Inhabitants>().tiles[&tile]
            .places
            .iter()
            .filter_map(|place| match place.state {
                Dwelling::Lives(entity) => Some(entity),
                Dwelling::Fell { .. } => None,
            })
            .collect();
        let mut stays = false;
        for entity in living {
            if combat::in_combat(world, entity) {
                stays = true;
                continue;
            }
            match world.get::<Npc>(entity) {
                Some(_) => npc::despawn(world, entity),
                None => {
                    world.despawn(entity);
                }
            }
        }
        if !stays {
            let mut inhabitants = world.resource_mut::<Inhabitants>();
            inhabitants.leaving.remove(&tile);
            inhabitants.tiles.remove(&tile);
        }
    }
}

/// How much of `ground` is painted with the habitat's terrains, 0 to 1.
fn painted_share(area: &Area, habitat: &Habitat, ground: Rect<Meters>) -> f32 {
    let step: Size<Meters> = Size::new(
        ground.width() / f64::from(PAINT_LOOKS),
        ground.height() / f64::from(PAINT_LOOKS),
    );
    let mut painted = 0;
    for row in 0..PAINT_LOOKS {
        for column in 0..PAINT_LOOKS {
            let at = Pos::new(
                ground.origin.x + (f64::from(column) + 0.5) * step.width,
                ground.origin.y + (f64::from(row) + 0.5) * step.height,
            );
            painted += u32::from(lives_on(area, habitat, at));
        }
    }
    painted as f32 / (PAINT_LOOKS * PAINT_LOOKS) as f32
}

fn lives_on(area: &Area, habitat: &Habitat, at: Pos<Meters>) -> bool {
    area.terrains
        .get(usize::from(area.laid().at(at)))
        .is_some_and(|terrain| habitat.terrains.contains(terrain))
}

fn vacate(mut world: DeferredWorld, context: HookContext) {
    let Inhabits { tile, place } = *world
        .get::<Inhabits>(context.entity)
        .expect("the component being removed");
    let since = time::uptime(&world);
    let Some(mut inhabitants) = world.get_resource_mut::<Inhabitants>() else {
        return;
    };
    let held = !inhabitants.leaving.contains(&tile);
    let Some(lived) = inhabitants.tiles.get_mut(&tile) else {
        return;
    };
    let Some(state) = lived.places.get_mut(place as usize) else {
        return;
    };
    state.state = Dwelling::Fell { since };
    if held {
        inhabitants.fallen.insert((tile, place));
    }
}
