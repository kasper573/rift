use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use kira::sound::streaming::StreamingSoundHandle;
use kira::sound::{FromFileError, PlaybackState};
use kira::{Easing, Panning, StartTime, Tween};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::assets::SOUNDS;
use crate::core::audio::loader::SoundTrack;
use crate::core::audio::mix::AudioCategory;
use crate::core::audio::output::AudioOutput;
use crate::core::audio::playback::{Hush, Listener, PositionalAudio};
use crate::core::audio::{Hearing, decibels};
use crate::core::content::AudioRef;
use crate::core::geometry::inside_outline;
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{Meters, Seconds};
use crate::core::work::Work;

pub struct SoundscapePlugin;

impl Plugin for SoundscapePlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.init_resource::<Soundscape>()
            .init_resource::<SoundscapeMixer>()
            .add_systems(
                Update,
                (
                    restart_clock.run_if(resource_changed::<Soundscape>),
                    mix.run_if(resource_exists::<Hearing>),
                )
                    .chain(),
            );
    }
}

#[derive(Resource, Default)]
pub struct Soundscape(pub Vec<SoundscapeZone>);

#[derive(Clone, Debug, PartialEq)]
pub struct SoundscapeZone {
    pub shape: SoundscapeShape,
    /// How far from its shape it is heard, fading out as it goes.
    pub reach: Meters,
    /// Whether its tracks take on each channel only the power that zones which don't give way
    /// leave of it.
    pub gives_way: bool,
    pub layers: Vec<SoundscapeLayer>,
}

/// The ground a zone sounds all over.
#[derive(Clone, Debug, PartialEq)]
pub enum SoundscapeShape {
    Rect(Rect<Meters>),
    /// The ground inside a closed ring of points.
    Outline(Arc<[Pos<Meters>]>),
}

/// What sounds: only sounds of one source ever share a channel.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub struct SoundSource(pub u32);

/// What a sound is to the rest that sounds with it: those of one source on one layer give way to
/// each other. Music follows the player's music volume, the others that of the surroundings.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum SoundLayer {
    /// Music, which follows the player's volume for music.
    Music,
    /// What lies under everything else: wind, surf, a wood's rustle.
    #[default]
    Background,
    /// What lives there: birdsong, crickets, a crowd.
    Life,
    /// What stands out now and then: a creak, a drip.
    Detail,
    /// What comes from one spot: a fire, a mill.
    Spot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SoundscapeChannel {
    pub source: SoundSource,
    pub layer: SoundLayer,
}

/// A track a zone plays on a channel. Tracks on one channel share its power among them.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundscapeLayer {
    pub channel: SoundscapeChannel,
    /// How much of the track is there, 0 none to 1 all of it: the share of the power its zone
    /// gives it that it takes. A track with none is not played.
    pub share: f32,
    pub src: AudioRef,
    pub volume: f32,
    pub pan: f32,
    pub category: AudioCategory,
}

#[derive(Resource, Default)]
pub struct SoundscapeMixer {
    clock_start: Duration,
    /// Every track the soundscape plays somewhere.
    tracks: HashSet<AudioRef>,
    /// The files of the tracks heard now, each held while a zone that plays it is heard.
    sources: HashMap<AudioRef, Handle<SoundTrack>>,
    voices: Vec<SoundscapeVoice>,
    refused: Option<Vec<WantedLayer>>,
}

pub struct SoundscapeVoice {
    pub channel: SoundscapeChannel,
    pub category: AudioCategory,
    pub src: AudioRef,
    playing: StreamingSoundHandle<FromFileError>,
    share: f32,
    volume: f32,
    pan: f32,
    applied: Option<(f32, f32)>,
}

impl SoundscapeZone {
    pub fn heard_from(&self, at: Pos<Meters>, hearing: &Hearing) -> Option<PositionalAudio> {
        let heard = PositionalAudio::of(
            at,
            self.shape.nearest(at),
            Size::splat(self.reach.0),
            hearing.wide,
        );
        heard.audible().then_some(heard)
    }
}

impl SoundscapeShape {
    pub fn bounds(&self) -> Rect<Meters> {
        match self {
            SoundscapeShape::Rect(bounds) => *bounds,
            SoundscapeShape::Outline(ring) => Rect::from_points(ring.iter().copied()),
        }
    }

    /// The point of the shape nearest `at`: `at` itself inside it.
    pub fn nearest(&self, at: Pos<Meters>) -> Pos<Meters> {
        match self {
            SoundscapeShape::Rect(bounds) => at.clamp(bounds.min(), bounds.max()),
            SoundscapeShape::Outline(ring) if inside_outline(ring, at) => at,
            SoundscapeShape::Outline(ring) => (0..ring.len())
                .map(|index| nearest_on(ring[index], ring[(index + 1) % ring.len()], at))
                .min_by(|a, b| a.distance_to(at).total_cmp(&b.distance_to(at)))
                .unwrap_or(at),
        }
    }
}

impl SoundscapeMixer {
    pub fn voices(&self) -> &[SoundscapeVoice] {
        &self.voices
    }
}

impl SoundscapeVoice {
    pub fn heard(&self) -> f32 {
        self.applied.map_or(0.0, |(amplitude, _)| amplitude)
    }

    fn level(&self) -> f32 {
        // Distinct tracks share a channel by power, so a crossfade between them holds its loudness.
        self.share.sqrt() * self.volume
    }

    fn plays(&self, layer: &WantedLayer) -> bool {
        self.channel == layer.channel && self.src == layer.src
    }

    fn approach(&mut self, wanted: Option<&WantedLayer>, elapsed: Seconds, glide: Seconds) {
        let step = elapsed.ratio(glide);
        self.share = toward(self.share, wanted.map_or(0.0, |wanted| wanted.share), step);
        if let Some(wanted) = wanted {
            self.volume = toward(self.volume, wanted.volume, step);
            self.pan = toward(self.pan, wanted.pan, 2.0 * step);
        }
    }

    fn apply(&mut self, elapsed: Seconds) {
        let mixed = (self.level(), self.pan);
        if self.applied == Some(mixed) {
            return;
        }
        let tween = Tween {
            start_time: StartTime::Immediate,
            duration: elapsed.into(),
            easing: Easing::Linear,
        };
        self.playing.set_volume(decibels(mixed.0), tween);
        self.playing.set_panning(Panning(mixed.1), tween);
        self.applied = Some(mixed);
    }
}

#[derive(Clone, PartialEq)]
struct WantedLayer {
    channel: SoundscapeChannel,
    category: AudioCategory,
    src: AudioRef,
    share: f32,
    volume: f32,
    pan: f32,
}

impl WantedLayer {
    fn blend(&mut self, share: f32, layer: &SoundscapeLayer, pan: f32) {
        let weight = share / (self.share + share);
        self.volume += (layer.volume - self.volume) * weight;
        self.pan += (pan - self.pan) * weight;
        self.share += share;
    }
}

/// Starts the tracks' shared clock anew when the soundscape plays other tracks than it did.
fn restart_clock(
    soundscape: Res<Soundscape>,
    time: Res<Time<Real>>,
    mut mixer: ResMut<SoundscapeMixer>,
) {
    let tracks: HashSet<AudioRef> = soundscape
        .0
        .iter()
        .flat_map(|zone| &zone.layers)
        .map(|layer| layer.src.clone())
        .collect();
    if tracks == mixer.tracks {
        return;
    }
    mixer.clock_start = time.elapsed();
    mixer.sources.retain(|src, _| tracks.contains(src));
    mixer.tracks = tracks;
}

fn mix(
    soundscape: Res<Soundscape>,
    (listener, hush): (Res<Listener>, Res<Hush>),
    hearing: Res<Hearing>,
    time: Res<Time<Real>>,
    (work, assets, tracks): (Res<Work>, Res<AssetServer>, Res<Assets<SoundTrack>>),
    output: Option<NonSendMut<AudioOutput>>,
    mut mixer: ResMut<SoundscapeMixer>,
) {
    let Some(mut output) = output else {
        return;
    };
    let mixer = &mut *mixer;
    let wanted = listener.0.map_or_else(Vec::new, |at| {
        wanted_layers(&soundscape, (at, &hush), &hearing)
    });
    mixer
        .sources
        .retain(|src, _| wanted.iter().any(|layer| layer.src == *src));
    for layer in &wanted {
        if !mixer.sources.contains_key(&layer.src) {
            mixer.sources.insert(
                layer.src.clone(),
                work.load(&assets, &SOUNDS, layer.src.path()),
            );
        }
    }
    let clock = time.elapsed().saturating_sub(mixer.clock_start);
    let elapsed = Seconds(time.delta_secs());
    if mixer
        .refused
        .as_ref()
        .is_some_and(|refused| *refused != wanted)
    {
        mixer.refused = None;
    }
    mixer.voices.retain_mut(|voice| {
        let playing = wanted.iter().find(|layer| voice.plays(layer));
        voice.approach(playing, elapsed, hearing.glide);
        if voice.playing.state() == PlaybackState::Stopped {
            let error = voice.playing.pop_error().map(|error| error.to_string());
            warn!("soundscape voice {} stopped: {error:?}", voice.src.as_str());
            mixer.refused = Some(wanted.clone());
            return false;
        }
        if playing.is_none() && voice.share <= 0.0 {
            voice.playing.stop(Tween::default());
            return false;
        }
        voice.apply(elapsed);
        true
    });
    if mixer.refused.is_some() {
        return;
    }
    for layer in &wanted {
        if mixer.voices.iter().any(|voice| voice.plays(layer)) {
            continue;
        }
        let Some(track) = mixer
            .sources
            .get(&layer.src)
            .and_then(|source| tracks.get(source))
        else {
            continue;
        };
        let stream = match track.stream() {
            Ok(stream) => stream,
            Err(error) => {
                warn!(
                    "soundscape track {} unreadable: {error}",
                    layer.src.as_str()
                );
                mixer.refused = Some(wanted.clone());
                return;
            }
        };
        // Unheard tracks are virtual: one starts where it would be had it played all along.
        let at = clock.as_secs_f64() % f64::from(track.lasts.0).max(f64::EPSILON);
        let sound = stream
            .loop_region(..)
            .start_position(at)
            .volume(decibels(0.0))
            .panning(Panning(layer.pan));
        let Some(playing) = output.play(layer.category, sound) else {
            mixer.refused = Some(wanted.clone());
            return;
        };
        mixer.voices.push(SoundscapeVoice {
            channel: layer.channel,
            category: layer.category,
            src: layer.src.clone(),
            playing,
            share: 0.0,
            volume: layer.volume,
            pan: layer.pan,
            applied: None,
        });
    }
}

fn wanted_layers(
    soundscape: &Soundscape,
    (at, hush): (Pos<Meters>, &Hush),
    hearing: &Hearing,
) -> Vec<WantedLayer> {
    let mut wanted: Vec<WantedLayer> = Vec::new();
    let mut taken: BTreeMap<SoundscapeChannel, f32> = BTreeMap::new();
    let (giving_way, holding): (Vec<_>, Vec<_>) =
        soundscape.0.iter().partition(|zone| zone.gives_way);
    for zone in holding.into_iter().chain(giving_way) {
        let Some(heard) = zone
            .heard_from(at, hearing)
            .map(|heard| heard.hushed(hush.heard_over(zone.shape.bounds())))
            .filter(|heard| heard.audible())
        else {
            continue;
        };
        for layer in &zone.layers {
            let channel = layer.channel;
            let left = if zone.gives_way {
                (1.0 - taken.get(&channel).copied().unwrap_or(0.0)).max(0.0)
            } else {
                1.0
            };
            let power = heard.proximity * heard.proximity * layer.share * left;
            if power <= 0.0 {
                continue;
            }
            if !zone.gives_way {
                *taken.entry(channel).or_default() += power;
            }
            let pan = (layer.pan + heard.pan).clamp(-1.0, 1.0);
            match wanted
                .iter_mut()
                .find(|wanted| wanted.channel == channel && wanted.src == layer.src)
            {
                Some(wanted) => wanted.blend(power, layer, pan),
                None => wanted.push(WantedLayer {
                    channel,
                    category: layer.category,
                    src: layer.src.clone(),
                    share: power,
                    volume: layer.volume,
                    pan,
                }),
            }
        }
    }
    // A channel carries one track at full power, so tracks heard on it at once split that power.
    let mut channel_power: BTreeMap<SoundscapeChannel, f32> = BTreeMap::new();
    for layer in &wanted {
        *channel_power.entry(layer.channel).or_default() += layer.share;
    }
    for layer in &mut wanted {
        layer.share /= channel_power[&layer.channel].max(1.0);
    }
    wanted
}

/// The point of the stretch between `from` and `to` nearest `at`.
fn nearest_on(from: Pos<Meters>, to: Pos<Meters>, at: Pos<Meters>) -> Pos<Meters> {
    let along = to - from;
    let length = along.square_length();
    if length <= 0.0 {
        return from;
    }
    from + along * ((at - from).dot(along) / length).clamp(0.0, 1.0)
}

fn toward(from: f32, to: f32, step: f32) -> f32 {
    from + (to - from).clamp(-step, step)
}
