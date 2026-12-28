//! What of an area's scene comes to life as the world comes to hold its ground.

use std::ops::Range;
use std::sync::Arc;

use super::grounds::PlayedHeights;
use super::laid_scene::{AreaModules, ModuleKey};
use super::stood_things::own_module;
use super::{Area, Flattened, LaidModule, PlacedModule};
use crate::core::chunk::Chunk;
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, Laying, PartKey, PartTally, ScenePart, SceneSetting};
use crate::core::units::Meters;
use crate::systems::population::ThickPopulation;
use crate::systems::spawner::Stocked;

impl Area {
    /// The objects and residents of the area's scene anchored in `chunk`, by their places among its
    /// placed modules, in order: what comes to life as the chunk comes to be held.
    pub fn modules_in(&self, chunk: Chunk) -> Vec<u32> {
        self.enlivening(chunk.rect(), |brought| match brought {
            Enlivens::Itself(at) => (Chunk::at(*at) == chunk).then_some(()),
            _ => None,
        })
        .map(|(module, ())| module)
        .collect()
    }

    /// The spawners of the area's scene that spawn on ground of `chunk`, by their places among its
    /// placed modules, in order.
    pub fn spawners_reaching(&self, chunk: Chunk) -> Vec<u32> {
        self.enlivening(chunk.rect(), Enlivens::stocked)
            .filter(|(_, stocked)| chunk.share_of(stocked.ground.bounds) > 0.0)
            .map(|(module, _)| module)
            .collect()
    }

    /// What the `module`th of the area's placed modules keeps stocked by a count, where it
    /// keeps anything so: a spawner, or a population laid as a counted patch.
    pub fn stocked(&self, module: u32) -> Option<&Stocked> {
        self.enlivened_by(module)?.stocked()
    }

    /// Everything the area's scene keeps stocked by a count, each with its place among the
    /// placed modules, in their order.
    pub fn all_stocked(&self) -> impl Iterator<Item = (u32, &Stocked)> {
        let every = self.parts.every::<Enlivens>().into_iter();
        every.filter_map(|(by, brought)| Some((self.place_of(by.node)?, brought.stocked()?)))
    }

    /// Whether the area's scene lays any population by its thickness.
    pub fn lays_thickly(&self) -> bool {
        self.parts.summed::<LaysThickly>().next().is_some()
    }

    /// The populations the area's scene lays by their thickness on any of `ground`, each with its
    /// place among the placed modules, in their order.
    pub fn thick_populations(
        &self,
        ground: Rect<Meters>,
    ) -> impl Iterator<Item = (u32, &ThickPopulation)> {
        self.enlivening(ground, Enlivens::thick)
    }

    /// The population the `module`th of the area's placed modules lays by its thickness.
    pub fn thick_population(&self, module: u32) -> Option<&ThickPopulation> {
        self.enlivened_by(module)?.thick()
    }

    /// The place of a module among the area's placed modules.
    pub fn place_of(&self, module: ModuleKey) -> Option<u32> {
        let ranked = |module: ModuleKey| (self.parts.rank(module), module);
        let placed = |placed: &PlacedModule| ranked(placed.key);
        let place = self.placed.binary_search_by_key(&ranked(module), placed);
        Some(place.ok()? as u32)
    }

    /// What the `module`th of the area's placed modules goes by.
    pub fn key_of(&self, module: u32) -> Option<ModuleKey> {
        Some(self.placed.get(module as usize)?.key)
    }

    /// The path of the node in the area's scene that is `module` or brings it.
    pub fn origin_of(&self, module: ModuleKey) -> Option<&str> {
        let placed = self.placed.get(self.place_of(module)? as usize)?;
        Some(&placed.origin)
    }

    /// The modules that the node at the path `node` in the area's scene is or brings, in their order.
    pub fn modules_of(&self, node: &str) -> impl Iterator<Item = ModuleKey> {
        let places = self.by_origin.places_of(node, &self.placed).iter();
        places.filter_map(|&place| self.key_of(place))
    }

    /// The places among the area's placed modules of those that are or are brought by the node at
    /// `path` in its scene, in order.
    pub fn placed_by(&self, path: &str) -> Range<u32> {
        // What a scene lays stands in the order of its nodes.
        let to_node = |placed: &PlacedModule| steps(&placed.origin).cmp(steps(path));
        let from = (self.placed).partition_point(|placed| to_node(placed).is_lt());
        let brought = (self.placed[from..]).partition_point(|placed| to_node(placed).is_eq());
        from as u32..(from + brought) as u32
    }

    fn enlivened_by(&self, module: u32) -> Option<&Enlivens> {
        self.parts.brought::<Enlivens>(self.key_of(module)?).first()
    }

    fn enlivening<'a, T>(
        &'a self,
        ground: Rect<Meters>,
        what: impl Fn(&'a Enlivens) -> Option<T>,
    ) -> impl Iterator<Item = (u32, T)> {
        let near = self.parts.near::<Enlivens>(ground).into_iter();
        near.filter_map(move |(by, brought)| Some((self.place_of(by.node)?, what(brought)?)))
    }
}

/// The place among its siblings of each node on the way to that at `path` in a scene.
fn steps(path: &str) -> impl Iterator<Item = u32> {
    path.split('/').filter_map(|step| step.parse().ok())
}

/// The places of an area's placed modules, in the order of the paths of the nodes that are or bring
/// them.
pub(super) struct ByOrigin(Vec<u32>);

impl ByOrigin {
    pub fn of(placed: &[PlacedModule]) -> ByOrigin {
        let mut places: Vec<u32> = (0..placed.len() as u32).collect();
        places.sort_by_key(|&place| &placed[place as usize].origin);
        ByOrigin(places)
    }

    fn places_of(&self, node: &str, placed: &[PlacedModule]) -> &[u32] {
        let origin = |place: &u32| &*placed[*place as usize].origin;
        let from = self.0.partition_point(|place| origin(place) < node);
        let of = &self.0[from..];
        &of[..of.partition_point(|place| origin(place) == node)]
    }
}

/// What a module brings to life on the ground it lies on.
#[derive(Debug, PartialEq)]
pub(super) enum Enlivens {
    /// An object or a resident, anchored where it is.
    Itself(Pos<Meters>),
    Stocked(Stocked),
    Thick(ThickPopulation),
}

impl Enlivens {
    fn stocked(&self) -> Option<&Stocked> {
        match self {
            Enlivens::Stocked(stocked) => Some(stocked),
            _ => None,
        }
    }

    fn thick(&self) -> Option<&ThickPopulation> {
        match self {
            Enlivens::Thick(lives) => Some(lives),
            _ => None,
        }
    }
}

impl ScenePart<AreaModules> for Enlivens {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<Enlivens> {
        let module = &own_module(asking).module;
        let brought = match module {
            LaidModule::Object(object) => Some(Enlivens::Itself(object.shape.center())),
            LaidModule::Resident(resident) => Some(Enlivens::Itself(resident.at)),
            LaidModule::Spawner(_) | LaidModule::Population(_) => {
                let ground = || asking.setting::<SpannedGround>().0;
                let stocked = Stocked::of(module, ground).map(Enlivens::Stocked);
                stocked.or_else(|| match module {
                    LaidModule::Population(lives) => Some(Enlivens::Thick(ThickPopulation {
                        population: lives.population.clone(),
                        ground: lives.within.ground(ground),
                    })),
                    _ => None,
                })
            }
            _ => None,
        };
        brought.into_iter().collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(match self {
            Enlivens::Itself(at) => Rect::new(*at, Size::zero()),
            Enlivens::Stocked(stocked) => stocked.ground.bounds,
            Enlivens::Thick(lives) => lives.ground.bounds,
        })
    }

    fn tally(&self, _: PartKey<ModuleKey>, tally: &mut PartTally) {
        if let Enlivens::Thick(_) = self {
            tally.add(LaysThickly);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct LaysThickly;

/// The ground the area spans, for who takes in all of it.
#[derive(PartialEq)]
pub(super) struct SpannedGround(Rect<Meters>);

impl SceneSetting<AreaModules> for SpannedGround {
    fn of(laying: &Laying<AreaModules, Self>) -> SpannedGround {
        SpannedGround(laying.field::<PlayedHeights>().size().bounds())
    }
}
