//! The maps' pictures as the game client draws them (see [`super::survey`]): each square drawn the
//! first time it is looked at and kept in the derived store under its key, so it is drawn again
//! only once what it shows changed. Drawing a square needs the plan from above of every prop it
//! shows, which the kinds of prop are known by ([`PropKinds`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::pictures::{MAP_PICTURE_PIXELS, Pixels};
use super::survey::{PropPlans, Survey};
use crate::core::content::Content;
use crate::core::derived::{self, DerivedKey};
use crate::core::render::world::gpu::impostor::PlanFromAbove;
use crate::core::work::OffFrame;
use crate::systems::area::scenery::{PropKindAsked, PropKinds};
use crate::systems::area::{self, AreaId, PropId, StoodObject};

/// What a picture of a square was drawn from: the files of everything it shows, its square, the
/// map detail and the style the maps are drawn in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct MapTileKey(pub String);

/// The plans from above of the props an area's map shows, on their way: each asked about under
/// the key its kind is kept by until it has come, so the maps load no model themselves.
pub(super) struct Planning {
    wanted: HashMap<PropId, Plan>,
    pub began: Instant,
}

/// Where a prop's plan from above is: asked about, come, or never to come, for a prop nothing
/// sees from above.
enum Plan {
    Asked(DerivedKey),
    Come(Arc<PlanFromAbove>),
    Missing,
}

impl Planning {
    /// Sets the plans of the props `area` shows on their way.
    pub fn begin(content: &Content, area: AreaId) -> Planning {
        Planning {
            wanted: drawn_props(content, area)
                .into_iter()
                .map(|prop| (prop, Plan::Asked(PropKinds::key(content, prop))))
                .collect(),
            began: Instant::now(),
        }
    }

    /// Asks again about every plan still coming; whether every one has come or is known never
    /// to come.
    pub fn advance(&mut self, world: &mut World, content: &Content) -> bool {
        let work = world.resource::<crate::core::work::Work>().clone();
        let mut kinds = world.resource_mut::<PropKinds>();
        for (prop, plan) in self.wanted.iter_mut() {
            if let Plan::Asked(key) = plan {
                match kinds.ask(&work, (key, content, *prop)) {
                    PropKindAsked::Coming => {}
                    PropKindAsked::Seen(seen) => *plan = Plan::Come(seen.plan.clone()),
                    PropKindAsked::Unseen => *plan = Plan::Missing,
                }
            }
        }
        self.wanted
            .values()
            .all(|plan| matches!(plan, Plan::Come(_) | Plan::Missing))
    }

    /// The plans come so far, and the props whose plans are still coming.
    pub fn so_far(&self) -> (PropPlans, HashSet<PropId>) {
        let plans = self
            .wanted
            .iter()
            .filter_map(|(prop, plan)| match plan {
                Plan::Come(plan) => Some((*prop, plan.clone())),
                _ => None,
            })
            .collect();
        let coming = self
            .wanted
            .iter()
            .filter(|(_, plan)| matches!(plan, Plan::Asked(_)))
            .map(|(prop, _)| *prop)
            .collect();
        (plans, coming)
    }
}

/// The picture of `tile` as `survey` draws it: as the derived store keeps it under the square's
/// key, or drawn and kept there unless the survey is provisional; and whether it is the picture
/// the whole survey draws. None where its ground doesn't read.
pub(super) fn picture(
    survey: &Survey,
    tile: super::pictures::MapTile,
    off: &OffFrame,
) -> Option<(Pixels, bool)> {
    let key = survey.key(tile);
    let kept = DerivedKey::of(KIND, [key.0.as_bytes()]);
    let store = derived::store();
    if let Some(pixels) = store
        .and_then(|store| store.read(&kept))
        .and_then(|bytes| decode(&bytes))
    {
        return Some((pixels, true));
    }
    let pixels = survey
        .draw(tile, off)
        .inspect_err(|problem| warn!("Couldn't draw the map's square {tile:?}: {problem}"))
        .ok()?;
    let whole = !survey.provisional();
    if whole && let Some(store) = store {
        store.write(&kept, &encode(&pixels));
    }
    Some((pixels, whole))
}

/// Sees that the derived store keeps the picture of `tile` as `survey` draws it, drawing it where
/// it doesn't yet, so whoever shows the square later reads it. Whether it is kept: not where it
/// doesn't draw, nor in a program that keeps no store.
pub(super) fn keep(survey: &Survey, tile: super::pictures::MapTile, off: &OffFrame) -> bool {
    let Some(store) = derived::store() else {
        return false;
    };
    let kept = DerivedKey::of(KIND, [survey.key(tile).0.as_bytes()]);
    if store.read(&kept).is_some() {
        return true;
    }
    match survey.draw(tile, off) {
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
            let objects = area.parts.every::<StoodObject>().into_iter();
            let mut kinds = area.prop_kinds();
            kinds.extend(objects.map(|(_, object)| object.placed.prop));
            kinds
        })
        .filter(|prop| !prop.get(content).footprint.is_none())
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
