//! The kinds of part an area is made of, in the order they are made: one may ask only for those
//! before it. What a feature works out of an area's modules is a kind of its own here.

use std::sync::LazyLock;

use super::SafeGround;
use super::enlivened::{Enlivens, SpannedGround};
use super::laid_over::LaidOver;
use super::laid_scene::AreaModules;
use super::snap::{RestedOn, SnapSurfaces};
use super::soundscape::SoundingProp;
use super::stood_things::{
    BuildingOrder, CutSource, IsBuilding, PropSource, StoodGate, StoodHouse, StoodLight,
    StoodModule, StoodObject, StoodUpon, StoodWorks, TakenGround,
};
use crate::core::parts::PartKinds;

pub(super) static KINDS: LazyLock<PartKinds<AreaModules>> = LazyLock::new(|| {
    PartKinds::default()
        .field::<StoodUpon>()
        .field::<StoodWorks>()
        .part::<StoodModule>()
        .setting::<SpannedGround>()
        .part::<Enlivens>()
        .part::<SafeGround>()
        .part::<LaidOver>()
        .part::<IsBuilding>()
        .setting::<BuildingOrder>()
        .part::<StoodHouse>()
        .part::<PropSource>()
        .part::<StoodObject>()
        .part::<StoodLight>()
        .part::<SoundingProp>()
        .part::<RestedOn>()
        .field::<SnapSurfaces>()
        .part::<StoodGate>()
        .part::<CutSource>()
        .part::<TakenGround>()
});
