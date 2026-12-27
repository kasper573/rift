//! Liquid frozen over: a liquid that freezes lies as the liquid it freezes into wherever the air
//! over its surface is colder than it freezes at, so the liquid map as played names the frozen
//! liquid there, worked out from the map its files hold, the liquid's surface and the air. And
//! what stands on a liquid walked on as ground is: its surface, where one lies.

use std::any::Any;
use std::sync::Arc;

use super::laid::Air;
use super::worked::{TileWindow, TileWorker, WorkedFrom};
use super::{
    GroundReads, HeightReads, Level, LiquidMap, LiquidReads, LiquidSurface, SaidTiles, TILE_PIXELS,
    TileKey, WarmthMap,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Celsius, Meters};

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
        heights: HeightReads<'_>,
        surface: LiquidReads<'_>,
        at: Pos<Meters>,
    ) -> Meters {
        let ground = heights.height_at(at);
        let Some(walked) = walked else {
            return ground;
        };
        match surface.surface_over(heights, at) {
            Some(level) if walked.lies_at(surface.beside(&walked.map), at) => level,
            _ => ground,
        }
    }

    fn lies_at(&self, map: GroundReads<'_, u8>, at: Pos<Meters>) -> bool {
        self.walked
            .get(usize::from(map.at(at)))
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
    fn work_out(&self, key: TileKey, mut said: Vec<u8>, window: &TileWindow) -> Vec<u8> {
        let Ok(surface) = self.surface.tile_values(key) else {
            return said;
        };
        let (last_column, last_row) = self.surface.last_at(key.level);
        let sample = |index: usize| {
            let column = (index as u32 % TILE_PIXELS).min(last_column - key.column * TILE_PIXELS);
            let row = (index as u32 / TILE_PIXELS).min(last_row - key.row * TILE_PIXELS);
            surface[(row * (TILE_PIXELS + 1) + column) as usize]
        };
        if window
            .places(TILE_PIXELS)
            .all(|index| sample(index).is_dry())
        {
            return said;
        }
        let warmth = (self.warmth.is_said()).then(|| self.warmth.tile_values(key));
        let (Ok(named), Ok(warmth)) = (self.map.tile_values(key), warmth.transpose()) else {
            return said;
        };
        for index in window.places(TILE_PIXELS) {
            let named = usize::from(named[index]);
            let Some(&Some((below, into))) = self.freezing.freezes.get(named) else {
                continue;
            };
            let Some(level) = sample(index).height() else {
                continue;
            };
            let at_zero = (warmth.as_ref()).and_then(|warmth| warmth[index].celsius());
            if self.freezing.air.warmth(at_zero, level) < below {
                said[index] = into;
            }
        }
        said
    }

    fn says_all(&self) -> bool {
        false
    }

    fn reach(&self) -> Vec<Rect<Meters>> {
        vec![self.map.size().bounds()]
    }

    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>> {
        let before = before.downcast_ref::<Frozen>()?;
        if self.freezing != before.freezing {
            return Some(TileWorker::reach(self));
        }
        let mut under = self.surface.differing(&before.surface);
        under.extend(self.warmth.differing(&before.warmth));
        Some(under)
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
