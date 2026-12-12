use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::TerrainId;
use crate::core::content::RowCheck;
use crate::core::ground::{Air, MadeTerrainRule, MadeTerrains, PaintNames, Ways};
use crate::core::math::Within;
use crate::core::units::{Celsius, Degrees, Meters};

/// A terrain made ground takes where the land and the air over it lie so, as the made heights
/// carve the land finer than any file of it says: bare rock on the steep sides of the gullies
/// they cut, snow above the line the air freezes at.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MadeTerrain {
    pub terrain: TerrainId,
    /// The terrains it lies over; any where it names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<TerrainId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope: Option<Within<Degrees>>,
    /// How warm the air over the ground lies, by the area's air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmth: Option<Within<Celsius>>,
    /// A network of ways it lies along and nowhere else: a path worn through the land.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<Ways>,
    /// How far from the liquid's edge it lies, on dry ground, and nowhere farther: a strand along
    /// the shores, as narrow as the shore's own ground however coarse the paint it lies over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shore: Option<Meters>,
    /// Whether it lies only where the liquid stands over the ground, or only out of it; anywhere
    /// without: a lake's bed, as close to its edge as the ground under the liquid lies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_liquid: Option<bool>,
}

/// How wide a way may be, how far apart its junctions lie, and how far it may wander.
const NARROWEST_WAY: Meters = Meters(1.0);
const WIDEST_WAY: Meters = Meters(32.0);
const CLOSEST_JUNCTIONS: Meters = Meters(64.0);
const FARTHEST_JUNCTIONS: Meters = Meters(100_000.0);
/// How wide a strand may lie along the liquid's edge.
const NARROWEST_SHORE: Meters = Meters(1.0);
const WIDEST_SHORE: Meters = Meters(500.0);

/// Refuses a rule naming a terrain the area doesn't list, or bounding a warmth where the area has
/// no air to tell one.
pub(super) fn check(
    made: &[MadeTerrain],
    terrains: &[TerrainId],
    air: Option<Air>,
    cx: &mut RowCheck,
) {
    for (index, rule) in made.iter().enumerate() {
        let pointer = format!("/made_terrains/{index}");
        for (named, at) in std::iter::once((rule.terrain, format!("{pointer}/terrain"))).chain(
            rule.over
                .iter()
                .enumerate()
                .map(|(over, &terrain)| (terrain, format!("{pointer}/over/{over}"))),
        ) {
            if !terrains.contains(&named) {
                cx.error(
                    at,
                    "names a terrain the area doesn't list",
                    "a terrain missing from /terrains",
                    "one of the area's terrains",
                );
            }
        }
        if let Some(way) = &rule.way {
            cx.range(
                format!("{pointer}/way/across"),
                way.across.0,
                CLOSEST_JUNCTIONS.0,
                FARTHEST_JUNCTIONS.0,
                "m",
            );
            cx.range(
                format!("{pointer}/way/width"),
                way.width.0,
                NARROWEST_WAY.0,
                WIDEST_WAY.0,
                "m",
            );
            cx.range(
                format!("{pointer}/way/wander"),
                way.wander.0,
                0.0,
                way.across.0 / 4.0,
                "m, at most a quarter of the way between junctions,",
            );
            cx.range(
                format!("{pointer}/way/share"),
                way.share,
                0.0,
                1.0,
                "of the links",
            );
        }
        if let Some(shore) = rule.shore {
            cx.range(
                format!("{pointer}/shore"),
                shore.0,
                NARROWEST_SHORE.0,
                WIDEST_SHORE.0,
                "m",
            );
        }
        if rule.warmth.is_some() && air.is_none() {
            cx.error(
                format!("{pointer}/warmth"),
                "bounds a warmth the area can't tell",
                "no /climate/air",
                "an air in the area's climate",
            );
        }
    }
}

/// The rules `made` lays an area's made paint by, naming its terrains by their place in
/// `terrains`; rules naming a terrain it doesn't list are left out, as the check refuses them.
pub(super) fn rules(
    made: &[MadeTerrain],
    terrains: &[TerrainId],
    air: Option<Air>,
) -> MadeTerrains {
    let index = |terrain: &TerrainId| {
        terrains
            .iter()
            .position(|listed| listed == terrain)
            .and_then(|at| u8::try_from(at).ok())
    };
    let rules = made
        .iter()
        .filter_map(|rule| {
            let over: Option<Vec<u8>> = rule.over.iter().map(index).collect();
            Some(MadeTerrainRule {
                terrain: index(&rule.terrain)?,
                over: PaintNames::of(&over?),
                slope: rule.slope,
                warmth: rule.warmth,
                way: rule.way,
                shore: rule.shore,
                under_liquid: rule.under_liquid,
            })
        })
        .collect();
    MadeTerrains::new(rules, air)
}
