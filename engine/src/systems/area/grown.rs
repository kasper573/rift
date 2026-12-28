//! What an area's patches strew and its terrains grow, worked out of the ground and of what stands
//! on it: a patch's props with the scene, and what the ground grows a chunk at a time as somebody
//! looks there.

use std::sync::{Arc, PoisonError};

use super::cleared::{GrownOn, StrewClearing};
use super::laid_scene::{AreaModules, ModuleKey};
use super::scenery::expand::SceneryChunk;
use super::stand::{GrownProp, Stands};
use super::stood_things::{PropSource, own_module, reads_apart};
use super::{Area, Flattened, LaidModule, PropPlacement, TerrainId, automatic, scenery};
use crate::core::aged::Kept;
use crate::core::content::FileHashes;
use crate::core::ground::{
    Heightfield, LaidGround, LiquidSurface, MadeTerrains, PaintMap, WarmthMap,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, Laying, LazyPart, PartKey, SceneField, ScenePart, SceneSetting};
use crate::core::units::{Bytes, MeterSize, Meters};
use crate::core::work::OffFrame;

/// The ground an area's terrains grow on, as it is played.
#[derive(Clone)]
pub(super) struct GrownUpon {
    pub hashes: Arc<FileHashes>,
    pub size: Size<Meters>,
    pub terrains: Vec<TerrainId>,
    pub paint: PaintMap,
    pub heights: Heightfield,
    pub liquid: LiquidSurface,
    pub warmth: WarmthMap,
    pub made: MadeTerrains,
    /// The places it leaves out the prop it grows nearest each.
    pub skips: Vec<Pos<Meters>>,
}

/// A prop a patch strews.
#[derive(PartialEq)]
pub struct StrewnProp(pub PropPlacement);

/// What an area's terrains grow in a chunk of its ground.
#[derive(PartialEq)]
pub struct GrownChunk {
    pub props: Vec<GrownProp>,
}

impl Area {
    /// The stands of its terrains.
    pub fn stands(&self) -> &Stands {
        self.parts.setting()
    }

    /// The props its terrains grow in `chunk`, each with the share its site draws.
    pub fn grown_in(&self, chunk: SceneryChunk, off: &OffFrame) -> Arc<GrownChunk> {
        self.parts.at(chunk, off)
    }

    /// The props its terrains grow in `chunk`, where they are at hand: noted as missed otherwise, as
    /// ground is.
    pub fn grown_at_hand(&self, chunk: SceneryChunk) -> Option<Arc<GrownChunk>> {
        let grown = self.parts.at_hand(chunk);
        if grown.is_none() {
            let missed = self.grown_missed.lock();
            missed.unwrap_or_else(PoisonError::into_inner).insert(chunk);
        }
        grown
    }

    /// The props its patches strew within `rect`, each with the patch's key, in the scene's order.
    pub fn strewn_within(
        &self,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = (ModuleKey, &PropPlacement)> {
        let near = self.parts.near::<StrewnProp>(rect).into_iter();
        near.map(|(PartKey { node, .. }, strewn)| (node, &strewn.0))
    }
}

impl GrownUpon {
    fn laid(&self) -> LaidGround<'_> {
        LaidGround {
            paint: &self.paint,
            heights: &self.heights,
            warmth: &self.warmth,
            liquid: &self.liquid,
            made: &self.made,
        }
    }

    fn whole<'a>(&'a self, off: &'a OffFrame) -> GrownOn<'a> {
        (self.heights.whole(off), self.liquid.whole(off))
    }

    /// Where the prop of `stands` nearest each of the skips stands, among those `clearing` lets grow.
    pub fn places_left_out(
        &self,
        stands: &Stands,
        clearing: &StrewClearing,
        off: &OffFrame,
    ) -> Vec<Pos<Meters>> {
        let ground = self.size.bounds();
        let reach = automatic::SKIP_REACH.0;
        let chunks = self.skips.iter().flat_map(|&skip| {
            let around = Rect::new(skip, Size::zero()).inflate(reach, reach);
            SceneryChunk::within(ground, around).iter()
        });
        let mut chunks: Vec<SceneryChunk> = chunks.collect();
        chunks.sort_unstable();
        chunks.dedup();
        let grown = chunks
            .into_iter()
            .flat_map(|chunk| stands.props_in((self.laid(), off), clearing, ground, chunk));
        let grown: Vec<Pos<Meters>> = grown.map(|grown| grown.placed.at).collect();
        automatic::nearest_pieces(&self.skips, grown.iter().copied())
            .into_iter()
            .map(|index| grown[index])
            .collect()
    }
}

impl SceneField<AreaModules> for GrownUpon {
    fn after(_: Option<&GrownUpon>, laying: &Laying<AreaModules>) -> GrownUpon {
        laying.given::<GrownUpon>().clone()
    }

    fn apart(&self, was: &GrownUpon) -> Vec<Rect<Meters>> {
        if self.size != was.size || self.made != was.made {
            return vec![self.size.bounds(), was.size.bounds()];
        }
        let files = (&*was.hashes, &*self.hashes);
        let mut apart = reads_apart(files, (&was.paint, &self.paint));
        apart.extend(reads_apart(files, (&was.heights, &self.heights)));
        apart.extend(reads_apart(files, (&was.liquid, &self.liquid)));
        apart.extend(reads_apart(files, (&was.warmth, &self.warmth)));
        apart
    }
}

impl SceneSetting<AreaModules> for Stands {
    fn of(laying: &Laying<AreaModules>) -> Stands {
        Stands::of(laying.content(), &laying.given::<GrownUpon>().terrains)
    }
}

impl ScenePart<AreaModules> for StrewnProp {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StrewnProp> {
        let LaidModule::Strewn(strewn) = &own_module(asking).module else {
            return Vec::new();
        };
        let source = asking.own::<PropSource>().first();
        let reach = source.map_or(0.0, |source| source.strewn_reach().0);
        let read = scenery::as_wide_as_read(strewn.bounds().inflate(reach, reach));
        let on = asking.field::<GrownUpon>(read).whole(asking.off());
        let clearing = asking.field::<StrewClearing>(read);
        let strewn = strewn.expand(asking.content(), clearing, on);
        strewn.map(StrewnProp).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::new(self.0.at, Size::zero()))
    }
}

impl Kept for GrownChunk {
    fn bytes(&self) -> Bytes {
        Bytes((size_of::<GrownChunk>() + self.props.capacity() * size_of::<GrownProp>()) as u64)
    }
}

impl LazyPart<AreaModules> for GrownChunk {
    type At = SceneryChunk;

    fn of(chunk: SceneryChunk, asking: &Asking<AreaModules>) -> GrownChunk {
        let stands = asking.setting::<Stands>();
        let reach = stands.reach().0;
        let within = chunk.bounds(Size::zero().bounds()).inflate(reach, reach);
        let within = scenery::as_wide_as_read(within);
        let upon = asking.field::<GrownUpon>(within);
        let clearing = asking.field::<StrewClearing>(within);
        let ground = (upon.laid(), asking.off());
        GrownChunk {
            props: stands.props_in(ground, clearing, upon.size.bounds(), chunk),
        }
    }
}
