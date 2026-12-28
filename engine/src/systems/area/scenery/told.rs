//! What a scenery holds that whoever reads it goes by, told piece by piece: beside what it has the
//! world draw, which tells itself. Told by what each thing is called, so two sceneries of one area
//! are told alike whatever contents they stand it from.

use std::hash::{DefaultHasher, Hash, Hasher};

use bevy::prelude::*;
use serde::Serialize;

use super::{Scenery, Stood, Streaming, Streams};
use crate::core::content::{Content, ContentFile, ContentId, ContentScope, with_content};
use crate::core::ground::{GroundReads, GroundValue};
use crate::core::work::OffFrame;
use crate::systems::area::Area;

/// What `scenery` holds: nothing for one that stands no more.
pub fn told(world: &World, scenery: Scenery, off: &OffFrame) -> Vec<String> {
    let streams = world.resource::<Streams>();
    let Some(held) = streams.0.get(&scenery.root) else {
        return Vec::new();
    };
    with_content(ContentScope::of(&held.content), || held.told(off)).0
}

impl Streaming {
    fn told(&self, off: &OffFrame) -> Vec<String> {
        let Streaming {
            content,
            heights,
            paint,
            liquid,
            liquid_map,
            laid_over,
            aside,
            terrains,
            // Told by what the ground is drawn in.
            looks: _,
            places: _,
            liquids,
            mirrored,
            instances,
            // Told by which building each number stands for.
            numbers: _,
            resting,
            shortfalls,
            stood,
            // What it stood from, which all else follows.
            area,
            // What grows on the ground as it is told.
            grown: _,
            // Handed to the world to draw as they come to be.
            terrain: _,
            covers: _,
            grass: _,
            // Where the view and the work for it have got to.
            work: _,
            sight: _,
            seen: _,
            planning: _,
            plan: _,
            whole: _,
            stood_at: _,
            shown: _,
            shown_at: _,
            view: _,
            loading: _,
            worked_out: _,
            reading_missed: _,
            restanding: _,
        } = self;
        let mut told = vec![
            format!("the ground lies {:x}", digest(heights.whole(off))),
            format!("is painted {:x}", digest(paint.whole(off))),
            format!("is flooded {:x}", digest(liquid.whole(off))),
            format!("by {:x}", digest(liquid_map.whole(off))),
            format!("over the area's own: {}", laid_over.is_some()),
            format!("undrawn: {:?}", aside.nodes),
            format!("of {:?}", paths(content, terrains)),
            format!("and {:?}", paths(content, liquids)),
            format!("mirroring a sky: {}", mirrored.is_some()),
            format!("{resting:?}"),
            format!("{shortfalls:?}"),
        ];
        told.extend(stood.told(area));
        told.extend(instances.told(content, area));
        told
    }
}

impl Stood {
    fn told(&self, area: &Area) -> Vec<String> {
        let Stood { lights, acting } = self;
        let lights = lights.each(|light| light.told(area));
        let acting = acting.each(|acts| acts.told(area));
        [("light", lights), ("acting", acting)]
            .into_iter()
            .flat_map(|(what, stands)| {
                stands
                    .into_iter()
                    .map(move |told| format!("{what}: {told}"))
            })
            .collect()
    }
}

/// The things `ids` name, by their paths in `content`.
fn paths<'c, Row: ContentFile>(content: &'c Content, ids: &[ContentId<Row>]) -> Vec<&'c str> {
    ids.iter().map(|id| id.path(content)).collect()
}

/// `value` as a file of the content being told of would hold it.
pub(super) fn written(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| error.to_string())
}

/// All that `ground` holds, as a number that differs where any of it does.
fn digest<T: GroundValue + Hash>(ground: GroundReads<'_, T>) -> u64 {
    let (columns, rows) = ground.grid().size().paint_pixels();
    let mut hasher = DefaultHasher::new();
    let held = ground.block_kept(0, (0, 0), columns + 1, rows + 1);
    held.hash(&mut hasher);
    hasher.finish()
}
