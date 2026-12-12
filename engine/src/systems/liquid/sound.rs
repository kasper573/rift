//! What the liquids sound like round the listener: each liquid's sounds from where it lies
//! nearest, still or running.

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::soundscape::{
    SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::Content;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::Meters;
use crate::systems::area::Area;
use crate::systems::liquid::LiquidId;

/// The channel the liquids' sounds share, apart from every channel content numbers.
pub const LIQUID_CHANNEL: SoundscapeChannel = SoundscapeChannel(u32::MAX - 1);

/// A liquid heard from a place: lying still or running at the spot of it nearest the place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidHeard {
    pub liquid: LiquidId,
    pub running: bool,
    pub nearest: Pos<Meters>,
}

/// The liquids of `area` heard at `at`: each that sounds and lies within its sounds' reach, by
/// the nearest spot it lies still at and the nearest it runs at. The ground is looked at on
/// spots that lie the same wherever the listener stands, so a liquid is heard from the same
/// spot until another lies nearer.
pub fn liquids_heard(area: &Area, content: &Content, at: Pos<Meters>) -> Vec<LiquidHeard> {
    let sounding: Vec<_> = (area.liquids.iter())
        .filter_map(|&liquid| Some((liquid, liquid.get(content).sounds.as_ref()?)))
        .collect();
    let Some(farthest) = (sounding.iter().map(|(_, sounds)| sounds.reach.0)).reduce(f64::max)
    else {
        return Vec::new();
    };
    let step = farthest / f64::from(LOOKS_OUT);
    let middle = Pos::new((at.x / step).round() * step, (at.y / step).round() * step);
    let looks = (-LOOKS_OUT..=LOOKS_OUT).flat_map(|row| {
        (-LOOKS_OUT..=LOOKS_OUT).map(move |column| {
            middle + Offset::new(f64::from(column) * step, f64::from(row) * step)
        })
    });
    let mut heard: Vec<LiquidHeard> = Vec::new();
    // Whoever stands in a liquid hears it from where they stand, however the spots lie.
    for spot in std::iter::once(at).chain(looks) {
        let apart = spot.distance_to(at);
        let Some(lying) = area.lying_at(spot) else {
            continue;
        };
        let Some((liquid, sounds)) = sounding.iter().find(|(liquid, _)| *liquid == lying.liquid)
        else {
            continue;
        };
        if apart > sounds.reach.0 {
            continue;
        }
        let running = sounds.running.is_some() && area.flow_at(content, spot).is_some();
        if !running && sounds.still.is_none() {
            continue;
        }
        let known =
            (heard.iter_mut()).find(|known| known.liquid == *liquid && known.running == running);
        match known {
            Some(known) if apart < known.nearest.distance_to(at) => known.nearest = spot,
            Some(_) => {}
            None => heard.push(LiquidHeard {
                liquid: *liquid,
                running,
                nearest: spot,
            }),
        }
    }
    heard
}

/// The zones the liquids `heard` sound in: each from the spot it is heard from, fading out over
/// its sounds' reach.
pub fn liquid_zones(content: &Content, heard: &[LiquidHeard]) -> Vec<SoundscapeZone> {
    heard
        .iter()
        .filter_map(|heard| {
            let sounds = heard.liquid.get(content).sounds.as_ref()?;
            let src = if heard.running {
                sounds.running.as_ref()?
            } else {
                sounds.still.as_ref()?
            };
            Some(SoundscapeZone {
                shape: SoundscapeShape::Rect(Rect::new(heard.nearest, Size::zero())),
                reach: sounds.reach,
                layers: vec![SoundscapeLayer {
                    channel: LIQUID_CHANNEL,
                    share: 1.0,
                    src: src.clone(),
                    volume: 1.0,
                    pan: 0.0,
                    category: AudioCategory::Ambience,
                }],
            })
        })
        .collect()
}

/// How many spots out from the listener, each way, the ground is looked at for liquid.
const LOOKS_OUT: i32 = 12;
