//! Sounds a game lays as a file of its own, which the regions of its areas carry: a town's
//! murmur, a wood's music.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::soundscape::{
    SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::{AudioRef, Content, ContentFile, ContentId, Nearby, RowCheck, serial};
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::sky::SkyCondition;

pub type SoundscapeId = ContentId<SoundscapeDef>;

/// How near and how far past the border of the region that carries it a soundscape may fade
/// out.
pub const NEAREST_HEARD: Meters = Meters(0.5);
pub const FARTHEST_HEARD: Meters = Meters(64.0);

/// Sounds played together, each on a channel, wherever a region that carries them is heard.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundscapeDef {
    pub name: String,
    pub channels: Vec<SoundChannel>,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundChannel {
    pub channel: u32,
    pub file: AudioRef,
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub pan: f32,
    #[serde(default, skip_serializing_if = "is_ambience")]
    pub category: AudioCategory,
    /// How much of the sound is there under the sky, taking that share of its channel's power;
    /// all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<SkyCondition>,
}

impl ContentFile for SoundscapeDef {
    const TABLE: &'static str = "soundscape";

    fn fresh(near: &Nearby) -> Result<SoundscapeDef, String> {
        Ok(SoundscapeDef {
            name: near.name(),
            channels: vec![SoundChannel {
                channel: 1,
                file: near.audio()?,
                volume: 1.0,
                pan: 0.0,
                category: AudioCategory::Ambience,
                when: None,
            }],
        })
    }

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
