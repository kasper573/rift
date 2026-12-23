//! Sounds a game lays as a file of its own, which the regions of its areas carry: a town's
//! murmur, a wood's music; and everything an area sounds like for a listener in it.

use crate::core::content::SchemaMark;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::soundscape::{
    SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::{
    AudioRef, Content, ContentFile, ContentId, NamedContent, RowCheck, serial,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;
use crate::systems::area::Area;
use crate::systems::area::ground_sound::{self, GroundHeard};
use crate::systems::area::prop::PropId;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::terrain::TerrainId;
use crate::systems::liquid::sound::{self, LiquidHeard};

pub type SoundscapeId = ContentId<SoundscapeDef>;

/// How near and how far past the border of the region that carries it a soundscape may fade
/// out.
pub const NEAREST_HEARD: Meters = Meters(0.5);
pub const FARTHEST_HEARD: Meters = Meters(64.0);

/// Sounds played together, each on a channel, wherever a region that carries them is heard.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundscapeDef {
    /// What the soundscape is called.
    pub name: String,
    /// The sounds played together.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub channels: Vec<SoundChannel>,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundChannel {
    /// The channel it plays on. Sounds that share one take each other's place.
    pub channel: u32,
    /// The sound that plays.
    pub file: AudioRef,
    /// How loud it plays.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
    /// Where it sounds, from -1 left to 1 right.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub pan: f32,
    /// Which of the player's volume settings it follows.
    #[schemars(extend("default" = AudioCategory::default()))]
    #[serde(default, skip_serializing_if = "is_ambience")]
    pub category: AudioCategory,
    /// How much of the sound is there under the sky, taking that share of its channel's power;
    /// all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

impl NamedContent for SoundscapeDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for SoundscapeDef {
    const TABLE: &'static str = "soundscape";

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.count("/channels", self.channels.len(), 1, 16, "channels");
        for (index, channel) in self.channels.iter().enumerate() {
            let at = format!("/channels/{index}");
            cx.range(
                format!("{at}/channel"),
                channel.channel,
                1,
                16,
                "a channel number",
            );
            cx.range(format!("{at}/volume"), channel.volume, 0.0, 4.0, "volume");
            cx.range(format!("{at}/pan"), channel.pan, -1.0, 1.0, "pan");
            if self.channels[..index]
                .iter()
                .any(|other| other.channel == channel.channel && other.file == channel.file)
            {
                cx.error(
                    format!("{at}/file"),
                    "duplicate name",
                    format!(
                        "{} twice on channel {}",
                        channel.file.as_str(),
                        channel.channel
                    ),
                    "each sound once per channel of a soundscape",
                );
            }
        }
    }
}

impl SoundscapeDef {
    /// Every condition of the sky a sound of it follows, with where in the file it is written.
    pub fn whens(&self) -> impl Iterator<Item = (String, &SkyCondition)> {
        self.channels
            .iter()
            .enumerate()
            .filter_map(|(index, channel)| {
                Some((format!("/channels/{index}/when"), channel.when.as_ref()?))
            })
    }
}

/// A soundscape as a region of an area carries it: heard all over the ground within `border`,
/// and fading out over `reach` past it.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidSoundscape {
    pub soundscape: SoundscapeId,
    pub border: Arc<[Pos<Meters>]>,
    pub reach: Meters,
}

impl LaidSoundscape {
    /// The zone it sounds in, each of its sounds as much there as `share` says of its `when`.
    pub fn zone(
        &self,
        content: &Content,
        share: impl Fn(Option<&SkyCondition>) -> f32,
    ) -> SoundscapeZone {
        SoundscapeZone {
            shape: SoundscapeShape::Outline(self.border.clone()),
            reach: self.reach,
            layers: self
                .soundscape
                .get(content)
                .channels
                .iter()
                .map(|channel| SoundscapeLayer {
                    channel: SoundscapeChannel(channel.channel),
                    share: share(channel.when.as_ref()),
                    src: channel.file.clone(),
                    volume: channel.volume,
                    pan: channel.pan,
                    category: channel.category,
                })
                .collect(),
        }
    }
}

fn is_ambience(category: &AudioCategory) -> bool {
    *category == AudioCategory::Ambience
}

/// The channel the sounds of props share, apart from every channel content numbers.
pub const PROP_CHANNEL: SoundscapeChannel = SoundscapeChannel(u32::MAX);

/// What is heard round a place of an area's ground and its liquids: read once for as long as
/// the listener stays where they were read for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeardAround {
    pub ground: GroundHeard,
    pub liquids: Vec<LiquidHeard>,
}

impl HeardAround {
    pub fn of(area: &Area, content: &Content, at: Pos<Meters>) -> HeardAround {
        HeardAround {
            ground: ground_sound::ground_heard(area, content, at),
            liquids: sound::liquids_heard(area, content, at),
        }
    }
}

/// Every zone `area` sounds in for a listener who hears `around` of its ground and liquids, but
/// for its rain and snow, each sound that follows the sky as much there as `share` says of its
/// `when`.
pub fn zones(
    area: &Area,
    content: &Content,
    around: &HeardAround,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Vec<SoundscapeZone> {
    sourced_zones(area, content, around, share)
        .into_iter()
        .map(|(_, zone)| zone)
        .collect()
}

/// What makes a zone of an area sound.
#[derive(Clone, Debug, PartialEq)]
pub enum ZoneSource {
    /// A region that carries a soundscape.
    Region {
        soundscape: SoundscapeId,
        border: Arc<[Pos<Meters>]>,
    },
    /// A prop whose kind sounds, where it stands.
    Prop { prop: PropId, at: Pos<Meters> },
    /// A liquid, from the spot of it nearest the listener.
    Liquid(LiquidHeard),
    /// A terrain, by the share of the ground round the listener it covers.
    Ground { terrain: TerrainId, share: f32 },
}

/// [`zones`], each with what makes it sound: the soundscapes its regions carry, the props heard
/// round them, its liquids from where they lie nearest and the ground round the listener.
pub fn sourced_zones(
    area: &Area,
    content: &Content,
    around: &HeardAround,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Vec<(ZoneSource, SoundscapeZone)> {
    let regions = (area.soundscapes.iter()).map(|soundscape| {
        let source = ZoneSource::Region {
            soundscape: soundscape.soundscape,
            border: soundscape.border.clone(),
        };
        (source, soundscape.zone(content, &share))
    });
    let props = area.sounding.iter().filter_map(|placed| {
        let sound = placed.prop.get(content).sound.as_ref()?;
        let zone = SoundscapeZone {
            shape: SoundscapeShape::Rect(Rect::new(placed.at, Size::zero())),
            reach: sound.reach,
            layers: vec![SoundscapeLayer {
                channel: PROP_CHANNEL,
                share: share(sound.when.as_ref()),
                src: sound.file.clone(),
                volume: sound.volume,
                pan: 0.0,
                category: AudioCategory::Ambience,
            }],
        };
        let source = ZoneSource::Prop {
            prop: placed.prop,
            at: placed.at,
        };
        Some((source, zone))
    });
    let liquids = around.liquids.iter().filter_map(|heard| {
        Some((
            ZoneSource::Liquid(*heard),
            sound::liquid_zone(content, heard)?,
        ))
    });
    let ground = around.ground.0.iter().filter_map(|&(index, share)| {
        let source = ZoneSource::Ground {
            terrain: *area.terrains.get(index)?,
            share,
        };
        Some((
            source,
            ground_sound::ground_zone(area, content, index, share)?,
        ))
    });
    regions.chain(props).chain(liquids).chain(ground).collect()
}
