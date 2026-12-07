//! What the ground sounds like round the listener: each terrain's sounds as loud as the share of
//! the ground near the listener the terrain covers.

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::soundscape::{
    SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::Content;
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;
use crate::systems::area::Area;

/// The terrains heard round a place, each by its index among its area's terrains with the share
/// of the ground within its sounds' reach that it covers, in steps of a sixteenth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroundHeard(pub Vec<(usize, f32)>);

/// The terrains of `area` heard at `at`: those with sounds that cover any of the ground within
/// their sounds' reach.
pub fn ground_heard(area: &Area, content: &Content, at: Pos<Meters>) -> GroundHeard {
    let mut read: Vec<(Meters, Vec<f32>)> = Vec::new();
    let mut heard = Vec::new();
    for (index, terrain) in area.terrains.iter().enumerate() {
        let Some(sounds) = &terrain.get(content).sounds else {
            continue;
        };
        let shares = match read.iter().position(|(reach, _)| *reach == sounds.reach) {
            Some(at) => &read[at].1,
            None => {
                read.push((sounds.reach, area.ground_shares(at, sounds.reach)));
                &read[read.len() - 1].1
            }
        };
        let share = (shares[index] * SHARE_STEPS).round() / SHARE_STEPS;
        if share > 0.0 {
            heard.push((index, share));
        }
    }
    GroundHeard(heard)
}

/// The zones the ground `heard` in `area` sounds in, everywhere over it, each terrain's sounds
/// taking the share of their channels' power that the terrain covers.
pub fn ground_zones(area: &Area, content: &Content, heard: &GroundHeard) -> Vec<SoundscapeZone> {
    heard
        .0
        .iter()
        .filter_map(|(index, share)| {
            let sounds = area.terrains.get(*index)?.get(content).sounds.as_ref()?;
            Some(SoundscapeZone {
                shape: SoundscapeShape::Rect(Rect::from_size(area.size)),
                reach: Meters(1.0),
                layers: sounds
                    .channels
                    .iter()
                    .map(|sound| SoundscapeLayer {
                        channel: SoundscapeChannel(sound.channel),
                        share: *share,
                        src: sound.file.clone(),
                        volume: sound.volume,
                        pan: 0.0,
                        category: AudioCategory::Ambience,
                    })
                    .collect(),
            })
        })
        .collect()
}

const SHARE_STEPS: f32 = 16.0;
