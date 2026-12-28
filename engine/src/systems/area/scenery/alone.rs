//! What stands by itself under a scenery's root for the things near the view: a lamp for each of
//! its lights, and for each prop that acts of its own accord what it acts through. Each is held
//! with all it was stood as, so whatever of that changes, it is stood as it has come to be.

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

use super::told::written;
use super::{AreaPart, follow_sky};
use crate::core::ground::{HeightReads, HousedIn};
use crate::core::math::Rng;
use crate::core::render::RenderOrigin;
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

/// What stands for the things of a kind, by the parts of the area they are.
pub(super) struct StoodAlone<T> {
    standing: HashMap<AreaPart, (T, Entity)>,
    /// Those standing as they did before what they stand on changed, until it is read.
    outdated: HashSet<AreaPart>,
}

impl<T> Default for StoodAlone<T> {
    fn default() -> StoodAlone<T> {
        StoodAlone {
            standing: HashMap::default(),
            outdated: HashSet::default(),
        }
    }
}

/// A thing of an area near a view.
pub(super) struct Near<T> {
    pub part: AreaPart,
    pub stands: T,
    /// Whether it is near enough to stand where it doesn't yet, or only to stand on.
    pub begins: bool,
}

impl<T: StandsAlone> StoodAlone<T> {
    pub(super) fn holds(&self, part: AreaPart) -> bool {
        self.standing.contains_key(&part)
    }

    /// What `tell` tells of each.
    pub(super) fn each<Told>(&self, tell: impl Fn(&T) -> Told) -> Vec<Told> {
        let standing = self.standing.values();
        standing.map(|(stands, _)| tell(stands)).collect()
    }

    pub(super) fn parts(&self) -> Vec<AreaPart> {
        self.standing.keys().copied().collect()
    }

    /// Has each that `otherwise` tells of stood again once what it stands on is read.
    pub(super) fn outdate(&mut self, otherwise: impl Fn(AreaPart) -> bool) {
        let standing = self.standing.keys().copied();
        self.outdated
            .extend(standing.filter(|part| otherwise(*part)));
    }

    /// Those to stand again.
    pub(super) fn outdated(&self) -> Vec<AreaPart> {
        self.outdated.iter().copied().collect()
    }

    pub(super) fn keep(&mut self, world: &mut World, kept: &HashSet<AreaPart>) {
        for (_, (_, entity)) in (self.standing).extract_if(|part, _| !kept.contains(part)) {
            world.despawn(entity);
        }
        self.outdated.retain(|part| kept.contains(part));
    }

    /// Has the thing that is `part` stand as `stands` tells, in place of how it stood, `stand` standing
    /// it where it has to be stood anew.
    pub(super) fn stand(
        &mut self,
        world: &mut World,
        (part, stands): (AreaPart, T),
        stand: impl FnMut(&mut World, &T) -> Entity,
    ) {
        let stood = self.standing.remove(&part);
        self.outdated.remove(&part);
        self.settle(world, (part, stands, stood), stand);
    }

    /// Has the things of another area stand in place of those that stood: what stood alike stands
    /// on, whichever part it has come to be, and `stand` stands the others.
    pub(super) fn take_in(
        &mut self,
        world: &mut World,
        near: Vec<Near<T>>,
        mut stand: impl FnMut(&mut World, &T) -> Entity,
    ) {
        let mut before = std::mem::take(&mut self.standing);
        self.outdated.clear();
        for Near {
            part,
            stands,
            begins,
        } in near
        {
            let alike = |was: &T| *was == stands || stands.only_raised_from(was);
            let same = if before.get(&part).is_some_and(|(was, _)| alike(was)) {
                Some(part)
            } else {
                (before.iter())
                    .find(|(_, (was, _))| alike(was))
                    .map(|(same, _)| *same)
            };
            let stood = same.and_then(|same| before.remove(&same));
            if begins || stood.is_some() {
                self.settle(world, (part, stands, stood), &mut stand);
            }
        }
        for (_, gone) in before.into_values() {
            world.despawn(gone);
        }
    }

    fn settle(
        &mut self,
        world: &mut World,
        (part, stands, stood): (AreaPart, T, Option<(T, Entity)>),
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
        self.standing.insert(part, (stands, entity));
    }
}

/// A light as it stands: over the ground `ground` high, in the part of a building `housed` tells.
#[derive(PartialEq)]
pub(super) struct LightStands {
    light: PointLightDef,
    ground: Meters,
    housed: Option<HousedIn>,
}

impl LightStands {
    pub(super) fn of(area: &Area, heights: HeightReads<'_>, light: &PointLightDef) -> LightStands {
        LightStands {
            ground: heights.height_at(light.at),
            housed: reads::housing(area.stood_on(), heights, (light.at, light.height)),
            light: light.clone(),
        }
    }

    pub(super) fn told(&self, area: &Area) -> String {
        let LightStands {
            light,
            ground,
            housed,
        } = self;
        let housed = area.told_housed(*housed);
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
        if let Some(housed) = self.housed {
            world.entity_mut(lamp).insert(housed);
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
