//! What stands by itself under a scenery's root for the things near the view: a lamp for each of
//! its lights, and for each prop that acts of its own accord what it acts through. Each is held
//! with all it was stood as, so whatever of that changes, it is stood as it has come to be.

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

use super::follow_sky;
use super::told::written;
use crate::core::ground::HeightReads;
use crate::core::math::Rng;
use crate::core::render::RenderOrigin;
use crate::core::render::world::gpu::arena::Housed;
use crate::core::render::world::lights::Lamp;
use crate::core::units::Meters;
use crate::systems::area::{Area, PointLightDef, reads};

/// All that a thing standing by itself is stood as.
pub(super) trait StandsAlone: PartialEq {
    /// Where it stands under its scenery's root, told from `origin`.
    fn place(&self, origin: &RenderOrigin) -> Transform;

    /// Whether it differs from `was` in how high it stands alone.
    fn only_raised_from(&self, was: &Self) -> bool;
}

/// What stands for the things of a kind, by their places among the area's.
pub(super) struct StoodAlone<T> {
    standing: HashMap<usize, (T, Entity)>,
    /// Those standing as they did before what they stand on changed, until it is read.
    outdated: HashSet<usize>,
}

impl<T> Default for StoodAlone<T> {
    fn default() -> StoodAlone<T> {
        StoodAlone {
            standing: HashMap::default(),
            outdated: HashSet::default(),
        }
    }
}

/// A thing of an area near a view, by its place among the area's.
pub(super) struct Near<T> {
    pub index: usize,
    pub stands: T,
    /// Whether it is near enough to stand where it doesn't yet, or only to stand on.
    pub begins: bool,
}

impl<T: StandsAlone> StoodAlone<T> {
    pub(super) fn holds(&self, index: usize) -> bool {
        self.standing.contains_key(&index)
    }

    /// What `tell` tells of each, by its place among the area's.
    pub(super) fn each<Told>(&self, tell: impl Fn(&T) -> Told) -> Vec<(usize, Told)> {
        let told = self
            .standing
            .iter()
            .map(|(index, (stands, _))| (*index, tell(stands)));
        told.collect()
    }

    pub(super) fn places(&self) -> Vec<usize> {
        self.standing.keys().copied().collect()
    }

    /// Has each that `otherwise` tells of, by its place, stood again once what it stands on is
    /// read.
    pub(super) fn outdate(&mut self, otherwise: impl Fn(usize) -> bool) {
        let standing = self.standing.keys().copied();
        self.outdated
            .extend(standing.filter(|index| otherwise(*index)));
    }

    /// Those to stand again, by their places.
    pub(super) fn outdated(&self) -> Vec<usize> {
        self.outdated.iter().copied().collect()
    }

    pub(super) fn keep(&mut self, world: &mut World, kept: &HashSet<usize>) {
        for (_, (_, entity)) in (self.standing).extract_if(|index, _| !kept.contains(index)) {
            world.despawn(entity);
        }
        self.outdated.retain(|index| kept.contains(index));
    }

    /// Has the thing at `index` stand as `stands` tells, in place of how it stood, `stand` standing
    /// it where it has to be stood anew.
    pub(super) fn stand(
        &mut self,
        world: &mut World,
        (index, stands): (usize, T),
        stand: impl FnMut(&mut World, &T) -> Entity,
    ) {
        let stood = self.standing.remove(&index);
        self.outdated.remove(&index);
        self.settle(world, (index, stands, stood), stand);
    }

    /// Has the things of another area stand in place of those that stood: what stood alike stands
    /// on, whatever its place among them has come to be, and `stand` stands the others.
    pub(super) fn take_in(
        &mut self,
        world: &mut World,
        near: Vec<Near<T>>,
        mut stand: impl FnMut(&mut World, &T) -> Entity,
    ) {
        let mut before = std::mem::take(&mut self.standing);
        self.outdated.clear();
        for Near {
            index,
            stands,
            begins,
        } in near
        {
            let alike = |was: &T| *was == stands || stands.only_raised_from(was);
            let at = if before.get(&index).is_some_and(|(was, _)| alike(was)) {
                Some(index)
            } else {
                (before.iter())
                    .find(|(_, (was, _))| alike(was))
                    .map(|(at, _)| *at)
            };
            let stood = at.and_then(|at| before.remove(&at));
            if begins || stood.is_some() {
                self.settle(world, (index, stands, stood), &mut stand);
            }
        }
        for (_, gone) in before.into_values() {
            world.despawn(gone);
        }
    }

    fn settle(
        &mut self,
        world: &mut World,
        (index, stands, stood): (usize, T, Option<(T, Entity)>),
        mut stand: impl FnMut(&mut World, &T) -> Entity,
    ) {
        let entity = match stood {
            Some((was, entity)) if was == stands => entity,
            Some((was, entity)) if stands.only_raised_from(&was) => {
                let place = stands.place(world.resource::<RenderOrigin>());
                world.entity_mut(entity).insert(place);
                entity
            }
            stood => {
                if let Some((_, gone)) = stood {
                    world.despawn(gone);
                }
                stand(world, &stands)
            }
        };
        self.standing.insert(index, (stands, entity));
    }
}

/// A light as it stands: over the ground `ground` high, in the part of a building `housed` tells.
#[derive(PartialEq)]
pub(super) struct LightStands {
    light: PointLightDef,
    ground: Meters,
    housed: Housed,
}

impl LightStands {
    pub(super) fn of(area: &Area, heights: HeightReads<'_>, index: usize) -> LightStands {
        let light = &area.lights[index];
        LightStands {
            ground: heights.height_at(light.at),
            housed: reads::housing(&area.stood_on, heights, (light.at, light.height)),
            light: light.clone(),
        }
    }

    pub(super) fn told(&self) -> String {
        let LightStands {
            light,
            ground,
            housed,
        } = self;
        format!("{} over {ground:?} {housed:?}", written(light))
    }

    /// Lights it under `root`, its flicker as far into its wave as `rng` draws.
    pub(super) fn stand(&self, world: &mut World, root: Entity, rng: &mut Rng) -> Entity {
        let light = &self.light;
        let phase = rng.rand_float() * std::f32::consts::TAU;
        let place = self.place(world.resource::<RenderOrigin>());
        let lamp = Lamp {
            color: light.color.color(),
            intensity: light.intensity,
            radius: light.radius,
            flicker: light.flicker,
            shadows_from: None,
            aura: None,
        }
        .spawn(world, phase);
        world.entity_mut(lamp).insert((place, ChildOf(root)));
        follow_sky(world, lamp, light.when.as_ref());
        if self.housed != Housed::NOWHERE {
            world.entity_mut(lamp).insert(self.housed);
        }
        lamp
    }
}

impl StandsAlone for LightStands {
    fn place(&self, origin: &RenderOrigin) -> Transform {
        let light = &self.light;
        Transform::from_translation(origin.world_point(light.at, self.ground + light.height))
    }

    fn only_raised_from(&self, was: &LightStands) -> bool {
        self.light == was.light && self.housed == was.housed
    }
}
