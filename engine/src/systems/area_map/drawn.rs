//! The maps' pictures as the game client draws them (see [`super::survey`]): each square drawn the
//! first time it is looked at and kept in the derived store under its key, so it is drawn again
//! only once what it shows changed. Drawing a square needs the plan from above of every prop it
//! shows, which each prop's impostor gives once its model is on the GPU.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::gltf::Gltf;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::pictures::{MAP_PICTURE_PIXELS, Pixels};
use super::survey::{PropPlans, Survey};
use crate::core::assets;
use crate::core::content::Content;
use crate::core::derived::{self, DerivedKey};
use crate::core::render::world::gpu::arena::PropModels;
use crate::core::render::world::gpu::impostor::{
    AtlasKey, ImpostorStore, PlanAsked, PlanFromAbove,
};
use crate::systems::area::prop::Footprint;
use crate::systems::area::scenery;
use crate::systems::area::{self, AreaId, PropId};

/// What a picture of a square was drawn from: the files of everything it shows, its square, the
/// map detail and the style the maps are drawn in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct MapTileKey(pub String);

/// The plans from above of the props an area's map shows, on their way: each prop's model loading,
/// its impostor read or baked, or come.
pub(super) struct Planning {
    wanted: HashMap<PropId, Plan>,
}

/// Where a prop's plan from above is: its model loading, its impostor read or baked, or come.
/// None comes for a prop whose model doesn't load.
enum Plan {
    Loading(Handle<Gltf>),
    /// The model is held until its impostor has come, so it stays on the GPU to be baked from.
    Dressed {
        _model: Handle<Gltf>,
        key: AtlasKey,
    },
    Come(Arc<PlanFromAbove>),
    Missing,
}

impl Planning {
    /// Sets the plans of the props `area` shows on their way.
    pub fn begin(world: &mut World, content: &Content, area: AreaId) -> Planning {
        let mut wanted = HashMap::new();
        for prop in drawn_props(content, area) {
            let model = assets::model(
                world.resource::<AssetServer>(),
                prop.get(content).model.path(),
            );
            world.resource_mut::<PropModels>().want(&model);
            wanted.insert(prop, Plan::Loading(model));
        }
        Planning { wanted }
    }

    /// Every prop's plan once each has come or is known never to come; until then each is moved
    /// on its way.
    pub fn advance(&mut self, world: &mut World, content: &Content) -> Option<PropPlans> {
        for (prop, plan) in self.wanted.iter_mut() {
            if let Plan::Loading(model) = plan {
                let failed = world
                    .resource::<AssetServer>()
                    .get_load_state(model.id())
                    .is_some_and(|state| state.is_failed());
                *plan = if failed {
                    Plan::Missing
                } else {
                    match scenery::impostor_of(world, content, *prop, model) {
                        Some(key) => Plan::Dressed {
                            _model: model.clone(),
                            key,
                        },
                        None => continue,
                    }
                };
            }
            if let Plan::Dressed { key, .. } = plan {
                match world.resource_mut::<ImpostorStore>().plan_from_above(*key) {
                    PlanAsked::Coming => {}
                    PlanAsked::Come(come) => *plan = Plan::Come(come),
                    PlanAsked::Missing => *plan = Plan::Missing,
                }
            }
        }
        self.wanted
            .values()
            .all(|plan| matches!(plan, Plan::Come(_) | Plan::Missing))
            .then(|| {
                self.wanted
                    .iter()
                    .filter_map(|(prop, plan)| match plan {
                        Plan::Come(plan) => Some((*prop, plan.clone())),
                        _ => None,
                    })
                    .collect()
            })
    }
}

/// The picture of `tile` as `survey` draws it: as the derived store keeps it under the square's
/// key, or drawn and kept there. None where its ground doesn't read.
pub(super) fn picture(survey: &Survey, tile: super::pictures::MapTile) -> Option<Pixels> {
    let key = survey.key(tile);
    let kept = DerivedKey::of(KIND, [key.0.as_bytes()]);
    let store = derived::store();
    if let Some(pixels) = store
        .and_then(|store| store.read(&kept))
        .and_then(|bytes| decode(&bytes))
    {
        return Some(pixels);
    }
    let pixels = survey
        .draw(tile)
        .inspect_err(|problem| warn!("Couldn't draw the map's square {tile:?}: {problem}"))
        .ok()?;
    if let Some(store) = store {
        store.write(&kept, &encode(&pixels));
    }
    Some(pixels)
}

/// Sees that the derived store keeps the picture of `tile` as `survey` draws it, drawing it where
/// it doesn't yet, so whoever shows the square later reads it. Whether it is kept: not where it
/// doesn't draw, nor in a program that keeps no store.
pub(super) fn keep(survey: &Survey, tile: super::pictures::MapTile) -> bool {
    let Some(store) = derived::store() else {
        return false;
    };
    let kept = DerivedKey::of(KIND, [survey.key(tile).0.as_bytes()]);
    if store.read(&kept).is_some() {
        return true;
    }
    match survey.draw(tile) {
        Ok(pixels) => {
            store.write(&kept, &encode(&pixels));
            true
        }
        Err(problem) => {
            warn!("Couldn't draw the map's square {tile:?}: {problem}");
            false
        }
    }
}

/// What the derived store keeps a picture of a square as.
const KIND: &str = "map-square";

/// The props whose plans the map of `area` of `content` draws: those that take up ground.
fn drawn_props(content: &Content, area: AreaId) -> Vec<PropId> {
    let mut props: Vec<PropId> = area::loaded(content, area)
        .into_iter()
        .flat_map(|area| {
            area.prop_kinds
                .iter()
                .copied()
                .chain(area.stood.iter().map(|placed| placed.prop))
        })
        .filter(|prop| !matches!(prop.get(content).footprint, Footprint::None))
        .collect();
    props.sort_unstable();
    props.dedup();
    props
}

/// `pixels`, a picture of a square, as the derived store keeps it.
pub(super) fn encode(pixels: &[u8]) -> Arc<[u8]> {
    let rgb: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[red, green, blue, _]| [*red, *green, *blue])
        .collect();
    let side = MAP_PICTURE_PIXELS;
    Arc::from(&*webp::Encoder::from_rgb(&rgb, side, side).encode(PICTURE_QUALITY))
}

/// The pixels of the picture of a square kept as `bytes`, every one opaque; none where they
/// aren't one.
pub(super) fn decode(bytes: &[u8]) -> Option<Pixels> {
    let picture = webp::Decoder::new(bytes).decode()?;
    let side = MAP_PICTURE_PIXELS;
    if picture.width() != side || picture.height() != side {
        return None;
    }
    let channels = if picture.is_alpha() { 4 } else { 3 };
    Some(
        picture
            .chunks_exact(channels)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], u8::MAX])
            .collect(),
    )
}

/// How finely a picture is kept, on WebP's scale to 100: past this, a picture takes more room
/// without looking any different.
const PICTURE_QUALITY: f32 = 80.0;
