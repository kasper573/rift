//! What an area's patches strew and its terrains grow, worked out of the ground and of what stands
//! on it: a patch's props with the scene, and what the ground grows a chunk at a time as somebody
//! looks there.

use std::sync::{Arc, PoisonError};

use super::cleared::{GrownOn, StrewClearing};
use super::grounds::Lying;
use super::laid_scene::{AreaModules, ModuleKey};
use super::scenery::expand::SceneryChunk;
use super::stand::{GrownProp, PaintBlock, Stands, StandsOn};
use super::stood_things::{PropSource, own_module};
use super::{Area, Flattened, LaidModule, PropPlacement, automatic, scenery};
use crate::core::aged::Kept;
use crate::core::ground::{AirWarmth, GroundHeight, LaidGround, LiquidLevel, MadeTerrains};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{
    Asking, Laying, LazyPart, PartKey, SceneField, SceneList, ScenePart, SceneSetting, Untold,
};
use crate::core::units::{Bytes, MeterSize, Meters};
use crate::core::work::OffFrame;

/// The ground an area's terrains grow on, as it is played.
#[derive(PartialEq)]
pub(super) struct GrownUpon {
    size: Size<Meters>,
    paint: Lying<u8>,
    heights: Lying<GroundHeight>,
    liquid: Lying<LiquidLevel>,
    warmth: Lying<AirWarmth>,
    made: MadeTerrains,
    /// The places it leaves out the prop it grows nearest each. Which props those are, what is cleared
    /// tells.
    pub skips: Untold<Vec<Pos<Meters>>>,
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
        let chunks = self.skips.0.iter().flat_map(|&skip| {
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
        automatic::nearest_pieces(&self.skips.0, grown.iter().copied())
            .into_iter()
            .map(|index| grown[index])
            .collect()
    }
}

impl SceneField<AreaModules> for GrownUpon {
    fn after(_: Option<&GrownUpon>, laying: &Laying<AreaModules>) -> GrownUpon {
        let given = laying.given();
        let ground = &given.ground;
        GrownUpon {
            size: ground.size.meters(),
            paint: Lying::of(&ground.paint, given),
            heights: Lying::of(&ground.heights, given),
            liquid: Lying::of(&ground.liquid, given),
            warmth: Lying::of(&ground.warmth, given),
            made: ground.made_terrains.clone(),
            skips: Untold(ground.left_out.clone()),
        }
    }

    fn apart(&self, was: &GrownUpon) -> Vec<Rect<Meters>> {
        if self.size != was.size || self.made != was.made {
            return vec![self.size.bounds(), was.size.bounds()];
        }
        [
            self.paint.apart(&was.paint),
            self.heights.apart(&was.heights),
            self.liquid.apart(&was.liquid),
            self.warmth.apart(&was.warmth),
        ]
        .concat()
    }
}

impl SceneSetting<AreaModules> for Stands {
    fn of(laying: &Laying<AreaModules>) -> Stands {
        Stands::of(laying.content(), &laying.given().ground.terrains)
    }
}

impl SceneList<AreaModules> for Stands {
    type Listed = StandsOn;

    fn listed(&self) -> &[StandsOn] {
        self.on_each()
    }
}

/// Whether any of the area's terrains grows anything.
#[derive(PartialEq)]
pub(super) struct GrowsAnything(bool);

impl SceneSetting<AreaModules> for GrowsAnything {
    fn of(laying: &Laying<AreaModules>) -> GrowsAnything {
        GrowsAnything(!laying.setting::<Stands>().is_empty())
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

    fn middle(chunk: SceneryChunk) -> Pos<Meters> {
        chunk.bounds(Size::zero().bounds()).center()
    }

    fn of(chunk: SceneryChunk, asking: &Asking<AreaModules>) -> GrownChunk {
        let mut grown = GrownChunk { props: Vec::new() };
        let GrowsAnything(true) = asking.setting() else {
            return grown;
        };
        let lies = chunk.bounds(Size::zero().bounds());
        let upon = asking.field::<GrownUpon>(scenery::as_wide_as_read(lies));
        let ground = upon.size.bounds();
        let paint = PaintBlock::under(upon.laid(), ground, chunk);
        for stands in paint
            .slots()
            .filter_map(|slot| asking.listed::<Stands>(slot))
        {
            let reach = stands.reach().0;
            let within = scenery::as_wide_as_read(lies.inflate(reach, reach));
            let upon = asking.field::<GrownUpon>(within).whole(asking.off());
            let clearing = asking.field::<StrewClearing>(within);
            let grows = stands.props_in((&paint, upon), clearing, ground, chunk);
            grown.props.extend(grows);
        }
        grown
    }
}
