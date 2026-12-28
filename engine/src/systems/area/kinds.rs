//! The kinds of part an area is made of, in the order they are made: one may ask only for those
//! before it. What a feature works out of an area's modules is a kind of its own here, and what it
//! holds them to is one among those an area is judged by.

use super::SafeGround;
use super::broken::{
    Breaks, Judged, ListedTerrains, LivesHere, LivesOnPaint, LivesOnce, MadeRight, OnItsGround,
    RegionsApart, StoodWarps, Thorough, WarpsApart, WrittenClimb,
};
use super::budget::{BlocksCounted, BlocksOver, OnBlock, WithinBudget};
use super::cleared::{ClearedGround, StrewClearing};
use super::enlivened::{Enlivens, SpannedGround};
use super::grounded::{
    FindsFooting, FloorsDry, HasEntrances, InTheWay, LaidWhole, LedOut, LivesSomewhere, StartsAt,
    WaysOpen,
};
use super::grounds::{
    FileHeights, FlooredHeights, GoingBodies, GroundEnds, LiquidsAfoot, LyingLiquids,
    LyingTerrains, PlayedHeights, PlayedLiquid, PlayedLiquidMap, PlayedPaint, SteepestWalk,
    WalkedTerrains,
};
use super::grown::{GrownChunk, GrownSkips, GrowsAnything, StrewnProp};
use super::laid_over::LaidOver;
use super::laid_scene::AreaModules;
use super::laid_things::{
    BlockedGround, ClimbLaid, FloorsLaid, FootedModule, HouseFoot, LaidFloor, RunningWay,
    StoodDeck, StoodFloor, StoodUpon, StoodWork, WayLaid,
};
use super::regions::{NamedRegion, RegionWithin, StoodRegion, StoodRegions};
use super::snap::RestedOn;
use super::soundscape::SoundingProp;
use super::stand::Stands;
use super::stood_things::{
    ActingProp, CutSource, PropSource, StoodGate, StoodHouse, StoodLight, StoodModule, StoodObject,
    StoodPiece, TakenGround,
};
use super::storey::{AreaBuilding, AreaClimb, SightWall};
use super::tiles_said::{GroundBreaks, TilesSaid};
use super::walk::LongestWalk;
use crate::part_kinds;
use crate::systems::build::LaidFault;
use crate::systems::movement::field::{WalkChunk, WalkPasses};

part_kinds! {
    pub(super) static KINDS: AreaModules {
        field FileHeights,
        field FlooredHeights,
        field PlayedHeights,
        field PlayedLiquid,
        field PlayedLiquidMap,
        list LiquidsAfoot,
        field PlayedPaint,
        list WalkedTerrains,
        setting SteepestWalk,
        field GroundEnds,
        setting GoingBodies,
        setting LongestWalk,
        part FootedModule,
        part HouseFoot,
        part RunningWay,
        part WayLaid,
        part StoodDeck,
        part LaidFloor,
        field FloorsLaid,
        part ClimbLaid,
        part StoodFloor,
        field StoodUpon,
        part StoodModule,
        setting SpannedGround,
        part Enlivens,
        part SafeGround,
        part LaidOver,
        part StoodHouse,
        part StoodWork,
        part SightWall,
        part BlockedGround,
        part AreaBuilding,
        part AreaClimb,
        part LaidFault,
        part StoodPiece,
        part PropSource,
        part StoodObject,
        part StoodLight,
        part SoundingProp,
        part RestedOn,
        part StoodGate,
        part CutSource,
        part ClearedGround,
        setting GrownSkips,
        list Stands,
        setting GrowsAnything,
        field StrewClearing,
        part StrewnProp,
        part ActingProp,
        part TakenGround,
        lazy GrownChunk,
        lazy WalkChunk,
        lazy WalkPasses,
        part NamedRegion,
        part RegionWithin,
        part StoodRegion,
        field StoodRegions,
    }
    judged {
        setting Judged,
        setting Thorough,
        field TilesSaid,
        setting GroundBreaks,
        part LivesHere,
        part WrittenClimb,
        part Breaks<MadeRight>,
        part Breaks<RegionsApart>,
        part Breaks<OnItsGround>,
        part Breaks<LivesOnce>,
        list ListedTerrains,
        part Breaks<LivesOnPaint>,
        field StoodWarps,
        part Breaks<WarpsApart>,
        setting StartsAt,
        setting HasEntrances,
        list LyingTerrains,
        list LyingLiquids,
        part Breaks<LaidWhole>,
        part Breaks<FindsFooting>,
        part Breaks<LivesSomewhere>,
        part Breaks<FloorsDry>,
        part InTheWay,
        part Breaks<WaysOpen>,
        part Breaks<LedOut>,
        part OnBlock,
        field BlocksCounted,
        field BlocksOver,
        part Breaks<WithinBudget>,
    }
}
