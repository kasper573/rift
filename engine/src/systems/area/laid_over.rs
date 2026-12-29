//! What the places of an area's scene lay over their ground: safety, fog and sounds.

use std::sync::Arc;

use super::grounds::{PlayedHeights, PlayedLiquid};
use super::laid_scene::AreaModules;
use super::stood_things::own_module;
use super::{Area, Flattened, LaidFog, LaidModule, LaidSoundscape, SafeGround};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, ScenePart};
use crate::core::units::Meters;

impl Area {
    /// Whether `at` lies on ground the wild keep out of.
    pub fn safe(&self, at: Pos<Meters>) -> bool {
        let mut near = self.safe_grounds(Rect::new(at, Size::zero()));
        near.any(|ground| ground.holds(at))
    }

    /// The ground of its places that are safe, as far as any of it reaches into `within`.
    pub fn safe_grounds(&self, within: Rect<Meters>) -> impl Iterator<Item = &SafeGround> {
        let near = self.parts.near::<SafeGround>(within).into_iter();
        near.map(|(_, ground)| ground)
    }

    pub fn fogs(&self) -> impl Iterator<Item = &LaidFog> {
        let every = self.parts.every::<LaidOver>().into_iter();
        every.filter_map(|(_, over)| match over {
            LaidOver::Fog(fog) => Some(fog.as_ref()),
            _ => None,
        })
    }

    /// The sounds its places carry, each over its place's ground.
    pub fn soundscapes(&self) -> impl Iterator<Item = &LaidSoundscape> {
        let every = self.parts.every::<LaidOver>().into_iter();
        every.filter_map(|(_, over)| match over {
            LaidOver::Heard(sounds) => Some(sounds),
            _ => None,
        })
    }
}

impl ScenePart<AreaModules> for SafeGround {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<SafeGround> {
        match &own_module(asking).module {
            LaidModule::Safe(ground) => vec![ground.clone()],
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.bounds)
    }
}

/// What a module lays over the ground for whoever sees and hears it.
#[derive(PartialEq)]
pub(super) enum LaidOver {
    Fog(Box<LaidFog>),
    Heard(LaidSoundscape),
}

impl ScenePart<AreaModules> for LaidOver {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<LaidOver> {
        let over = match &own_module(asking).module {
            LaidModule::Fog(bank) => {
                let heights = asking.field::<PlayedHeights>(bank.reads());
                let liquid = asking.field::<PlayedLiquid>(bank.reads());
                let off = asking.off();
                let laid = (bank.clone()).laid(heights.whole(off), liquid.whole(off));
                LaidOver::Fog(Box::new(laid))
            }
            LaidModule::Heard(heard) => LaidOver::Heard(heard.clone()),
            _ => return Vec::new(),
        };
        vec![over]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        match self {
            LaidOver::Fog(fog) => Some(fog.bank.over.bounds()),
            LaidOver::Heard(_) => None,
        }
    }
}
