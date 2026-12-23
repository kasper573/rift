//! What the ground sounds like round the listener: each terrain's sounds as loud as the share of
//! the ground near the listener the terrain covers.

use crate::core::audio::soundscape::{SoundscapeShape, SoundscapeZone};
use crate::core::content::Content;
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;
use crate::systems::area::Area;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::soundscape::GROUND;

/// The terrains heard round a place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroundHeard(pub Vec<TerrainHeard>);

/// A terrain heard by its sounds of one `reach`: its index among its area's terrains and the
/// share of the ground within that reach that it covers, in steps of a sixteenth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainHeard {
    pub terrain: usize,
    pub reach: Meters,
    pub share: f32,
}

/// The terrains of `area` heard at `at`: those with sounds that cover any of the ground within
/// their sounds' reach.
pub fn ground_heard(area: &Area, content: &Content, at: Pos<Meters>) -> GroundHeard {
    let mut read: Vec<(Meters, Vec<f32>)> = Vec::new();
    let mut heard: Vec<TerrainHeard> = Vec::new();
    for (index, terrain) in area.terrains.iter().enumerate() {
        for sound in &terrain.get(content).sounds {
            let known = |heard: &TerrainHeard| heard.terrain == index && heard.reach == sound.reach;
            if heard.iter().any(known) {
                continue;
            }
            let shares = match read.iter().position(|(reach, _)| *reach == sound.reach) {
                Some(at) => &read[at].1,
                None => {
                    read.push((sound.reach, area.ground_shares(at, sound.reach)));
                    &read[read.len() - 1].1
                }
            };
            let share = (shares[index] * SHARE_STEPS).round() / SHARE_STEPS;
            if share > 0.0 {
                heard.push(TerrainHeard {
                    terrain: index,
                    reach: sound.reach,
                    share,
                });
            }
        }
    }
    GroundHeard(heard)
}

/// The zone a terrain of `area` that is `heard` sounds in, everywhere over it, its sounds of that
/// reach taking the share of their layers' power that it covers of the ground round the listener,
/// each as much there as `share` says of its `when`.
pub fn ground_zone(
    area: &Area,
    content: &Content,
    heard: &TerrainHeard,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Option<SoundscapeZone> {
    let terrain = area.terrains.get(heard.terrain)?.get(content);
    Some(SoundscapeZone {
        shape: SoundscapeShape::Rect(Rect::from_size(area.size)),
        reach: Meters(1.0),
        gives_way: false,
        layers: (terrain.sounds.iter())
            .filter(|sound| sound.reach == heard.reach)
            .map(|sound| sound.layer(GROUND, heard.share * share(sound.when.as_ref())))
            .collect(),
    })
}

const SHARE_STEPS: f32 = 16.0;
