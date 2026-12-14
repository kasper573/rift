//! Liquid frozen over: a liquid that freezes lies as the liquid it freezes into wherever the air
//! over its surface is colder than it freezes at, so the liquid map as played names the frozen
//! liquid there, worked out from the map its files hold, the liquid's surface and the air. And
//! what stands on a liquid walked on as ground is: its surface, where one lies.

use std::sync::Arc;

use super::laid::Air;
use super::worked::{TileWorker, WorkedFrom};
use super::{
    Heightfield, Level, LiquidMap, LiquidSurface, SaidTiles, TILE_PIXELS, TileKey, WarmthMap,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Celsius, GROUND_ORIGIN, Meters};

/// Which of a ground's liquids freeze, by their index in its list: each colder than its first
/// lies as the liquid at its second, under `air`.
#[derive(Clone, Debug, PartialEq)]
pub struct FreezingLiquids {
    pub freezes: Vec<Option<(Celsius, u8)>>,
    pub air: Air,
}

/// Which of a ground's liquids are walked on as ground is, by their index in its liquid map, and
/// which lies where.
#[derive(Clone, Debug)]
pub struct WalkedLiquids {
    map: LiquidMap,
    walked: Arc<[bool]>,
}

impl WalkedLiquids {
    /// The liquids of `map` that `walked` marks: none where it marks none.
    pub fn of(map: &LiquidMap, walked: Vec<bool>) -> Option<WalkedLiquids> {
        walked.contains(&true).then(|| WalkedLiquids {
            map: map.clone(),
            walked: walked.into(),
        })
    }

    /// How high what a body stands on at `at` lies: the surface of a liquid walked on where one
    /// stands over the ground there, and the ground everywhere else.
    pub fn stood_at(
        walked: Option<&WalkedLiquids>,
        heights: &Heightfield,
        surface: &LiquidSurface,
        at: Pos<Meters>,
    ) -> Meters {
        let ground = heights.height_at(at);
        let Some(walked) = walked else {
            return ground;
        };
        match surface.surface_over(heights, at) {
            Some(level) if walked.lies_at(at) => level,
            _ => ground,
        }
    }

    fn lies_at(&self, at: Pos<Meters>) -> bool {
        self.walked
            .get(usize::from(self.map.at(at)))
            .is_some_and(|walked| *walked)
    }
}

/// `map` as it lies under the air: each pixel naming a liquid that freezes names what it freezes
/// into where the air over `surface` is cold enough. The map itself where nothing freezes.
pub fn frozen_over(
    map: &LiquidMap,
    surface: &LiquidSurface,
    warmth: &WarmthMap,
    freezing: FreezingLiquids,
) -> LiquidMap {
    if freezing.freezes.iter().all(Option::is_none) {
        return map.clone();
    }
    let said = (surface.said_tiles(), warmth.said_tiles());
    let tiles: Vec<(TileKey, Option<WorkedFrom>)> = map
        .sources()
        .into_iter()
        .chain(surface.sources())
        .map(|key| {
            let near = key.rect(map.size());
            (key, worked_from((&said.0, &said.1), near, &freezing))
        })
        .collect();
    map.worked(
        tiles,
        Arc::new(Frozen {
            map: map.clone(),
            surface: surface.clone(),
            warmth: warmth.clone(),
            freezing,
        }),
    )
}

struct Frozen {
    map: LiquidMap,
    surface: LiquidSurface,
    warmth: WarmthMap,
    freezing: FreezingLiquids,
}

impl TileWorker<u8> for Frozen {
    fn work_out(&self, key: TileKey, mut said: Vec<u8>) -> Vec<u8> {
        let Ok(named) = self.map.tile_values(key) else {
            return said;
        };
        let spacing = TileKey::spacing(key.level);
        let (last_column, last_row) = self.surface.last_at(key.level);
        let (mut surface, mut warmth) = (self.surface.reader(), self.warmth.reader());
        for (index, (said, &named)) in said.iter_mut().zip(named.iter()).enumerate() {
            let Some(&Some((below, into))) = self.freezing.freezes.get(usize::from(named)) else {
                continue;
            };
            let column = key.column * TILE_PIXELS + index as u32 % TILE_PIXELS;
            let row = key.row * TILE_PIXELS + index as u32 / TILE_PIXELS;
            let level = surface.value_at(key.level, column.min(last_column), row.min(last_row));
            let Some(level) = level.height() else {
                continue;
            };
            let at = Pos::new(
                GROUND_ORIGIN.x + (f64::from(column) + 0.5) * spacing.0,
                GROUND_ORIGIN.y + (f64::from(row) + 0.5) * spacing.0,
            );
            let air = self
                .freezing
                .air
                .warmth(warmth.warmth_at(at, spacing), level);
            if air < below {
                *said = into;
            }
        }
        said
    }
}

/// What tells what the map is frozen by `near` a tile from anything else.
fn worked_from(
    (surface, warmth): (&SaidTiles, &SaidTiles),
    near: Rect<Meters>,
    freezing: &FreezingLiquids,
) -> Option<WorkedFrom> {
    let mut hasher = blake3::Hasher::new();
    let kept = surface.version_within(near)?.tell(&mut hasher);
    let kept = warmth.version_within(near)?.tell(&mut hasher) && kept;
    hasher.update(&freezing.air.warmth.0.to_le_bytes());
    hasher.update(&freezing.air.lapse.0.to_le_bytes());
    for freezes in &freezing.freezes {
        match freezes {
            Some((below, into)) => {
                hasher.update(&[1, *into]);
                hasher.update(&below.0.to_le_bytes());
            }
            None => {
                hasher.update(&[0]);
            }
        }
    }
    Some(WorkedFrom::told(&hasher, kept))
}
