//! The kinds of part an area is made of, in the order they are made: one may ask only for those
//! before it. What a feature works out of an area's modules is a kind of its own here.

use std::sync::LazyLock;

use super::SafeGround;
use super::cleared::{ClearedGround, StrewClearing};
use super::enlivened::{Enlivens, SpannedGround};
use super::grown::{GrownChunk, GrownUpon, StrewnProp};
use super::laid_over::LaidOver;
use super::laid_scene::AreaModules;
use super::snap::{RestedOn, SnapSurfaces};
use super::soundscape::SoundingProp;
use super::stand::Stands;
use super::stood_things::{
    ActingProp, BuildingOrder, CutSource, IsBuilding, PropSource, StoodGate, StoodHouse,
    StoodLight, StoodModule, StoodObject, StoodPiece, StoodUpon, StoodWorks, TakenGround,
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
        .part::<StoodPiece>()
        .part::<PropSource>()
        .part::<StoodObject>()
        .part::<StoodLight>()
        .part::<SoundingProp>()
        .part::<RestedOn>()
        .field::<SnapSurfaces>()
        .part::<StoodGate>()
        .part::<CutSource>()
        .part::<ClearedGround>()
        .field::<GrownUpon>()
        .setting::<Stands>()
        .field::<StrewClearing>()
        .part::<StrewnProp>()
        .part::<ActingProp>()
        .part::<TakenGround>()
        .lazy::<GrownChunk>()
});
