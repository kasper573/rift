//! What an area's patches strew and its terrains grow, worked out of the ground and of what stands
//! on it: a patch's props with the scene, and what the ground grows a chunk at a time as somebody
//! looks there.

use std::sync::{Arc, PoisonError};

use super::cleared::{GrownOn, StrewClearing};
use super::grounds::{PlayedHeights, PlayedLiquid, PlayedPaint};
use super::laid_scene::{AreaModules, ModuleKey};
use super::scenery::expand::SceneryChunk;
use super::stand::{GrownProp, PaintBlock, Stands, StandsOn};
use super::stood_things::{PropSource, own_module};
use super::{Area, Flattened, LaidModule, PropPlacement, automatic, scenery};
use crate::core::aged::Kept;
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{
    Asking, KindOf, Laying, LazyPart, PartKey, SceneList, ScenePart, SceneSetting,
};
use crate::core::units::{Bytes, MeterSize, Meters};
use crate::core::work::OffFrame;

/// The places an area leaves out the prop it grows nearest each.
#[derive(PartialEq)]
pub(super) struct GrownSkips(pub Vec<Pos<Meters>>);

impl SceneSetting<AreaModules> for GrownSkips {
    fn of(laying: &Laying<AreaModules, Self>) -> GrownSkips {
        GrownSkips(laying.given().ground.left_out.clone())
    }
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

impl PlayedPaint {
    /// Where the prop of `stands` nearest each of `skips` stands, among those `clearing` lets grow.
    pub fn places_left_out(
        &self,
        (stands, skips): (&Stands, &GrownSkips),
        clearing: &StrewClearing,
        off: &OffFrame,
    ) -> Vec<Pos<Meters>> {
        let ground = self.bounds();
        let reach = automatic::SKIP_REACH.0;
        let chunks = skips.0.iter().flat_map(|&skip| {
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
        automatic::nearest_pieces(&skips.0, grown.iter().copied())
            .into_iter()
            .map(|index| grown[index])
            .collect()
    }
}

impl SceneSetting<AreaModules> for Stands {
    fn of(laying: &Laying<AreaModules, Self>) -> Stands {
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
    fn of(laying: &Laying<AreaModules, Self>) -> GrowsAnything {
        GrowsAnything(!laying.setting::<Stands>().is_empty())
    }
}

impl ScenePart<AreaModules> for StrewnProp {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<StrewnProp> {
        let LaidModule::Strewn(strewn) = &own_module(asking).module else {
            return Vec::new();
        };
        let source = asking.own::<PropSource>().first();
        let reach = source.map_or(0.0, |source| source.strewn_reach().0);
        let read = scenery::as_wide_as_read(strewn.bounds().inflate(reach, reach));
        let on = grown_on(asking, read);
        let clearing = asking.field::<StrewClearing>(read);
        let strewn = strewn.expand(asking.content(), clearing, on);
        strewn.map(StrewnProp).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::new(self.0.at, Size::zero()))
    }
}

/// The heights and the liquid within `read`, whatever the ground there is painted with.
fn grown_on<'q>(
    asking: &'q Asking<'_, AreaModules, impl KindOf<AreaModules>>,
    read: Rect<Meters>,
) -> GrownOn<'q> {
    let heights = asking.field::<PlayedHeights>(read);
    let liquid = asking.field::<PlayedLiquid>(read);
    (heights.whole(asking.off()), liquid.whole(asking.off()))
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

    fn of(chunk: SceneryChunk, asking: &Asking<AreaModules, Self>) -> GrownChunk {
        let mut grown = GrownChunk { props: Vec::new() };
        let GrowsAnything(true) = asking.setting() else {
            return grown;
        };
        let lies = chunk.bounds(Size::zero().bounds());
        let painted = asking.field::<PlayedPaint>(scenery::as_wide_as_read(lies));
        let ground = painted.bounds();
        let paint = PaintBlock::under(painted.laid().whole(asking.off()), ground, chunk);
        for stands in paint
            .slots()
            .filter_map(|slot| asking.listed::<Stands>(slot))
        {
            let reach = stands.reach().0;
            let within = scenery::as_wide_as_read(lies.inflate(reach, reach));
            let upon = grown_on(asking, within);
            let clearing = asking.field::<StrewClearing>(within);
            let grows = stands.props_in((&paint, upon), clearing, ground, chunk);
            grown.props.extend(grows);
        }
        grown
    }
}
