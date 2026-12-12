//! How a kind of prop is seen from above and from afar: its look and its plan from above, and the
//! atlas its impostor is drawn from. All of it comes from the kind's baked atlas, so it is worked
//! out once and kept in the derived store: whatever only needs to know how a kind looks (what it
//! hides of the ground, how a map draws it) reads it there, and loads no model and bakes nothing.

use std::sync::Arc;

use bevy::color::{ColorToComponents, LinearRgba};
use bevy::math::Vec2;
use serde::{Deserialize, Serialize};

use super::impostor::{AtlasKey, LookFromAbove, PlanFromAbove};
use crate::core::derived::{self, DerivedKey};
use crate::core::units::Meters;

/// A kind of prop as it is seen from above and from afar.
#[derive(Clone, Debug, PartialEq)]
pub struct KindSeenFromAbove {
    pub look: LookFromAbove,
    pub plan: Arc<PlanFromAbove>,
    pub atlas: AtlasKey,
}

impl KindSeenFromAbove {
    /// What the derived store keeps under `key`, if it keeps it. Reads a file: call it off the
    /// frame.
    pub fn kept(key: &DerivedKey) -> Option<KindSeenFromAbove> {
        let bytes = derived::store()?.read(key)?;
        let kept: Kept = postcard::from_bytes(&bytes).ok()?;
        Some(KindSeenFromAbove {
            look: LookFromAbove {
                color: LinearRgba::from_f32_array(kept.look_color),
                cover: kept.look_cover,
                lit: kept.look_lit,
            },
            plan: Arc::new(PlanFromAbove {
                middle: Vec2::from_array(kept.plan_middle),
                reach: kept.plan_reach,
                cover: kept.plan_cover,
                color: LinearRgba::from_f32_array(kept.plan_color),
            }),
            atlas: AtlasKey::from_bytes(kept.atlas),
        })
    }

    /// Keeps it under `key` in the derived store. Writes a file: call it off the frame.
    pub fn keep(&self, key: &DerivedKey) {
        let Some(store) = derived::store() else {
            return;
        };
        let kept = Kept {
            look_color: self.look.color.to_f32_array(),
            look_cover: self.look.cover,
            look_lit: self.look.lit,
            plan_middle: self.plan.middle.to_array(),
            plan_reach: self.plan.reach,
            plan_cover: self.plan.cover.clone(),
            plan_color: self.plan.color.to_f32_array(),
            atlas: *self.atlas.as_bytes(),
        };
        if let Ok(bytes) = postcard::to_allocvec(&kept) {
            store.write(key, &bytes);
        }
    }
}

/// A kind seen from above as the derived store keeps it.
#[derive(Serialize, Deserialize)]
struct Kept {
    look_color: [f32; 4],
    look_cover: f32,
    look_lit: f32,
    plan_middle: [f32; 2],
    plan_reach: Meters,
    plan_cover: Vec<f32>,
    plan_color: [f32; 4],
    atlas: [u8; blake3::OUT_LEN],
}
