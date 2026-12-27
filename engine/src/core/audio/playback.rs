use std::collections::HashMap;
use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::math::DVec2;
use bevy::prelude::*;
use kira::sound::PlaybackState;
use kira::sound::static_sound::StaticSoundHandle;
use kira::{Panning, StartTime, Tween};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Hearing;
use crate::core::assets::SOUNDS;
use crate::core::audio::decibels;
use crate::core::audio::loader::{ClipLoader, SoundClip, SoundTrack, TrackLoader};
use crate::core::audio::mix::{AudioCategory, AudioMix};
use crate::core::audio::output::AudioOutput;
use crate::core::budget::{Held, Pool};
use crate::core::content::{AssetKind, AudioRef};
use crate::core::content::{
    Bundle, Content, ContentFile, ContentId, ContentProblem, FileShape, FileWriter, Loading,
    PartSpec, Parts, RowCheck,
};
use crate::core::geometry::TurnedBox;
use crate::core::math::{Pos, Rect, Rng, Size};
use crate::core::units::{Meters, PlaybackRate, Seconds};
use crate::core::work::Work;

pub struct SfxPlugin;

impl Plugin for SfxPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        AudioOutput::plugin(app);
        app.init_asset::<SoundClip>()
            .init_asset::<SoundTrack>()
            .register_asset_loader(ClipLoader)
            .register_asset_loader(TrackLoader)
            .init_resource::<Listener>()
            .init_resource::<Hush>()
            .init_resource::<AudioMix>()
            .init_resource::<Catalog>()
            .init_resource::<Played>()
            .init_resource::<Sounding>()
            .init_resource::<VoiceClips>()
            .init_resource::<SoundClips>()
            .init_resource::<Waiting>()
            .add_message::<PlaySfx>()
            .add_message::<PlayClip>()
            .add_message::<HushVoice>()
            .add_systems(
                Update,
                (
                    load.run_if(resource_exists_and_changed::<Content>),
                    play_waiting,
                    mix.run_if(resource_exists::<Hearing>),
                    hush,
                    play_clips.run_if(resource_exists::<Hearing>),
                    let_clips_go,
                )
                    .chain(),
            );
    }
}

pub type SfxId = ContentId<SfxDef>;

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SfxDef {
    #[serde(skip)]
    pub file: AudioRef,
    /// How long the clip plays.
    #[serde(skip)]
    pub lasts: Seconds,
    /// How loud it plays: 1 is as it was recorded.
    pub volume: SfxScalar,
    /// How high it plays: 1 is as it was recorded.
    pub pitch: SfxScalar,
}

impl ContentFile for SfxDef {
    const TABLE: &'static str = "sound";
    const SHAPE: FileShape = FileShape::Media(AssetKind::Audio);
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        self.volume.check("/volume", check);
        self.pitch.check("/pitch", check);
    }
}

impl Bundle for SfxDef {
    const PARTS: &'static [PartSpec] = &[];

    fn read_parts(&mut self, parts: &mut Parts) {
        if let Some(clip) = parts.media(Self::SHAPE) {
            self.file = AudioRef::new(parts.path(&clip));
            self.lasts = parts.sound_length(&clip).unwrap_or_default();
        }
    }

    fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
        Ok(())
    }
}

/// Tells of every clip almost named as a sound, such as a copy a file manager made: no sound
/// plays it.
pub fn check_copies(loading: &mut Loading) {
    let copies: Vec<(String, String)> = loading
        .listing()
        .media
        .iter()
        .filter_map(|file| {
            let name = file.rsplit('/').next()?;
            let (sound, rest) = name.split_once('.')?;
            let almost =
                rest.starts_with(SfxDef::TABLE) && AssetKind::of(name)? == AssetKind::Audio;
            almost.then(|| (file.to_string(), format!("{sound}.{}", SfxDef::TABLE)))
        })
        .collect();
    for (file, sound) in copies {
        let found = format!("looks like a copy of {sound}; the game doesn't read it");
        let expected = "a name of its own, or gone";
        loading.file_warning(file, ContentProblem::new("almost a sound", found, expected));
    }
}

/// How many times as loud or as high a sound plays.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(untagged)]
pub enum SfxScalar {
    #[schemars(title = "Always the same")]
    Fixed(f32),
    /// The least and the most, drawn between each time it plays.
    #[schemars(title = "Drawn between two")]
    Random([f32; 2]),
}

#[derive(Resource, Default)]
pub struct Listener(pub Option<Pos<Meters>>);

/// What the listener hears hushed: none while they stand under the open sky.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct Hush(pub Option<HushedRooms>);

/// The rooms a listener stands in, which hush all that sounds from outside them: it is heard
/// `heard` as loud as it sounds, 0 not at all to 1 as under the open sky. What sounds inside
/// them is heard as it sounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HushedRooms {
    pub rooms: TurnedBox,
    pub heard: f32,
}

impl Hush {
    /// How loud what sounds from `at` is heard, as a share of how loud it sounds.
    pub fn heard_from(&self, at: Pos<Meters>) -> f32 {
        self.0
            .filter(|hushed| !hushed.rooms.holds(at))
            .map_or(1.0, |hushed| hushed.heard)
    }

    /// How loud what sounds all over `over` is heard, as a share of how loud it sounds: hushed
    /// unless all of it lies in the listener's rooms.
    pub fn heard_over(&self, over: Rect<Meters>) -> f32 {
        self.0
            .filter(|hushed| !hushed.rooms.holds_all(over))
            .map_or(1.0, |hushed| hushed.heard)
    }

    /// How loud what sounds from far off is heard, as a share of how loud it sounds.
    pub fn heard_afar(&self) -> f32 {
        self.0.map_or(1.0, |hushed| hushed.heard)
    }
}

#[derive(Message)]
pub struct PlaySfx {
    pub id: SfxId,
    pub place: SfxPlace,
}

/// A clip to sound at `due` on the app's clock (`Time::elapsed`): asked for ahead of its moment,
/// it starts on that moment whatever the frame rate, since the audio engine holds it until then.
#[derive(Message)]
pub struct PlayClip {
    pub clip: AudioRef,
    pub category: AudioCategory,
    pub place: SfxPlace,
    pub tune: SfxTune,
    pub due: Duration,
}

/// Silences the voice, clips sounding and clips due alike, so a line cut short stops at once.
#[derive(Message)]
pub struct HushVoice;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SfxTune {
    pub pitch: PlaybackRate,
    pub volume: f32,
}

/// Where a sound is heard from: a point of the world, fading out past the hearing's reach; far
/// off `toward` a point, as loud as `loudness` says, 0 silent to 1 as loud as the clip plays,
/// as thunder rolls in from miles away; or the interface, from nowhere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SfxPlace {
    World(Pos<Meters>),
    Afar { toward: Pos<Meters>, loudness: f32 },
    Interface,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionalAudio {
    pub proximity: f32,
    pub pan: f32,
}

impl Default for SfxScalar {
    fn default() -> SfxScalar {
        SfxScalar::Fixed(1.0)
    }
}

impl SfxScalar {
    pub fn resolve(self, rng: &mut Rng) -> f32 {
        match self {
            SfxScalar::Fixed(value) => value,
            SfxScalar::Random([least, most]) => least + rng.rand_float() * (most - least),
        }
    }

    fn check(self, pointer: &str, check: &mut RowCheck) {
        match self {
            SfxScalar::Fixed(times) => check.at_least(pointer, times, 0.0, "times"),
            SfxScalar::Random([least, most]) => {
                check.at_least(format!("{pointer}/0"), least, 0.0, "times");
                if least > most {
                    check.error(
                        pointer,
                        "least above most",
                        format!("{least} to {most}"),
                        "the least first, then the most",
                    );
                }
            }
        }
    }
}

impl PositionalAudio {
    pub const CENTERED: PositionalAudio = PositionalAudio {
        proximity: 1.0,
        pan: 0.0,
    };

    /// A sound at `source` as heard at `listener`, fading out `reach` away each way and panned
    /// fully aside `across` away.
    pub fn of(
        listener: Pos<Meters>,
        source: Pos<Meters>,
        reach: Size<Meters>,
        across: Meters,
    ) -> PositionalAudio {
        let offset = source - listener;
        let dx = offset.x.abs() / reach.width;
        let dy = offset.y.abs() / reach.height;
        PositionalAudio {
            proximity: (1.0 - dx.max(dy)).clamp(0.0, 1.0) as f32,
            pan: (offset.x / across.0).clamp(-1.0, 1.0) as f32,
        }
    }

    pub fn audible(self) -> bool {
        self.proximity > 0.0
    }

    /// The same sound heard `heard` as loud.
    pub fn hushed(self, heard: f32) -> PositionalAudio {
        PositionalAudio {
            proximity: self.proximity * heard,
            ..self
        }
    }
}

/// Asks for an sfx as a `PlaySfx` message does, and counts it as sounding from this moment, so
/// whoever asked sees it sound before the mixer has reached the request.
pub fn play(world: &mut World, request: PlaySfx) {
    let now = Seconds(world.resource::<Time>().elapsed_secs());
    world
        .resource_mut::<Sounding>()
        .0
        .entry(request.id)
        .or_default()
        .push(Voice {
            playing: None,
            asked: now,
        });
    world.write_message(request);
}

/// Whether an sfx asked for still sounds.
pub fn is_sounding(world: &mut World, id: SfxId) -> bool {
    let now = Seconds(world.resource::<Time>().elapsed_secs());
    let mut sounding = world.resource_mut::<Sounding>();
    sounding.settle(now);
    sounding.0.contains_key(&id)
}

/// Every sfx that still sounds, one for each of its instances.
pub fn sounding(world: &World) -> Vec<SfxId> {
    let now = Seconds(world.resource::<Time>().elapsed_secs());
    world
        .resource::<Sounding>()
        .0
        .iter()
        .flat_map(|(id, voices)| {
            voices
                .iter()
                .filter(move |voice| voice.sounds(now))
                .map(|_| *id)
        })
        .collect()
}

/// Stops every instance of an sfx still sounding.
pub fn stop(world: &mut World, id: SfxId) {
    let voices = world
        .resource_mut::<Sounding>()
        .0
        .remove(&id)
        .unwrap_or_default();
    for mut playing in voices.into_iter().filter_map(|voice| voice.playing) {
        playing.stop(Tween::default());
    }
}

/// The sfx still sounding, by row: each instance played from a `PlaySfx`, from the moment it is
/// asked for until it has ended.
#[derive(Resource, Default)]
struct Sounding(HashMap<SfxId, Vec<Voice>>);

/// One asked-for sound, and the sound once the mixer has started it.
struct Voice {
    playing: Option<StaticSoundHandle>,
    asked: Seconds,
}

impl Voice {
    fn sounds(&self, now: Seconds) -> bool {
        match &self.playing {
            Some(playing) => playing.state() != PlaybackState::Stopped,
            None => now - self.asked < STARTS_WITHIN,
        }
    }
}

/// How long an instance may stay unheard of after it was asked for, while its clip loads, before
/// it counts as never having played.
const STARTS_WITHIN: Seconds = Seconds(2.0);

impl Sounding {
    fn settle(&mut self, now: Seconds) {
        for voices in self.0.values_mut() {
            voices.retain(|voice| voice.sounds(now));
        }
        self.0.retain(|_, voices| !voices.is_empty());
    }

    /// Hands the mixer's sound to the oldest ask for `id` still waiting for one, else records a
    /// sound no ask preceded.
    fn begun(&mut self, id: SfxId, playing: StaticSoundHandle, now: Seconds) {
        let voices = self.0.entry(id).or_default();
        match voices.iter_mut().find(|voice| voice.playing.is_none()) {
            Some(asked) => asked.playing = Some(playing),
            None => voices.push(Voice {
                playing: Some(playing),
                asked: now,
            }),
        }
    }
}

/// The clips decoded, by the name of what holds them.
pub static SOUND_CLIPS: Pool = Pool::new("sound clips", Held::Memory);

/// The clips asked for, each decoded from when it is first asked for and held while it is among
/// those asked for most recently: past what the program may hold of them the one asked for
/// longest ago is let go, to be decoded again when it is next asked for.
#[derive(Resource, Default)]
pub struct SoundClips {
    held: HashMap<AudioRef, HeldClip>,
    asks: u64,
}

struct HeldClip {
    handle: Handle<SoundClip>,
    asked: u64,
}

impl SoundClips {
    /// The clip of `file`, on its way from now if it wasn't held.
    pub fn ask(&mut self, work: &Work, assets: &AssetServer, file: &AudioRef) -> Handle<SoundClip> {
        self.asks += 1;
        let asked = self.asks;
        let held = self.held.entry(file.clone()).or_insert_with(|| HeldClip {
            handle: work.load(assets, &SOUNDS, file.path()),
            asked,
        });
        held.asked = asked;
        held.handle.clone()
    }

    /// Has `file` be the clip `handle`, whose sound no file holds.
    pub fn hold(&mut self, file: AudioRef, handle: Handle<SoundClip>) {
        self.asks += 1;
        let asked = self.asks;
        self.held.insert(file, HeldClip { handle, asked });
    }
}

fn let_clips_go(
    mut held: ResMut<SoundClips>,
    clips: Res<Assets<SoundClip>>,
    mut decoded: MessageReader<AssetEvent<SoundClip>>,
) {
    if decoded.read().count() == 0 && !held.is_changed() {
        return;
    }
    let bytes = |clip: &HeldClip| clips.get(&clip.handle).map_or(0, SoundClip::bytes);
    let mut holds: u64 = held.held.values().map(bytes).sum();
    // The clip asked for last stays, however large: let go, it would be decoded again at once.
    while held.held.len() > 1 && SOUND_CLIPS.most().is_some_and(|most| holds > most.0) {
        let oldest = held
            .held
            .iter()
            .min_by_key(|(_, clip)| clip.asked)
            .map(|(file, _)| file.clone());
        let Some(gone) = oldest.and_then(|file| held.held.remove(&file)) else {
            break;
        };
        holds -= bytes(&gone);
    }
    SOUND_CLIPS.holds(holds);
}

#[derive(Resource, Default)]
struct Catalog(Vec<Sound>);

struct Sound {
    file: AudioRef,
    volume: SfxScalar,
    pitch: SfxScalar,
}

/// A clip asked to sound at `due`, an sfx's or one handed over as it is.
struct DueClip {
    sfx: Option<SfxId>,
    clip: Handle<SoundClip>,
    category: AudioCategory,
    tune: SfxTune,
    pan: f32,
    due: Duration,
}

/// The clips asked to sound that are still being decoded: each sounds once it is, unless that is
/// more than [`LATE_AT_MOST`] past its moment.
#[derive(Resource, Default)]
struct Waiting(Vec<DueClip>);

/// How long past its moment a clip may still start: later than that it would be heard apart from
/// what it sounds for.
const LATE_AT_MOST: Duration = Duration::from_millis(200);

#[derive(Resource, Default)]
struct Played(HashMap<SfxId, Seconds>);

#[derive(Clone)]
struct Cue {
    proximity: f32,
    pan: f32,
    file: AudioRef,
    volume: SfxScalar,
    pitch: SfxScalar,
}

fn load(content: Res<Content>, mut catalog: ResMut<Catalog>) {
    let table = content.table::<SfxDef>();
    catalog.0 = table
        .ids()
        .map(|id| {
            let def = table.row(id);
            Sound {
                file: def.file.clone(),
                volume: def.volume,
                pitch: def.pitch,
            }
        })
        .collect();
}

fn play_waiting(mut speakers: Speakers) {
    if speakers.waiting.0.is_empty() {
        return;
    }
    let now = speakers.time.elapsed();
    for due in std::mem::take(&mut speakers.waiting.0) {
        if now <= due.due + LATE_AT_MOST {
            speakers.start(due);
        }
    }
}

fn mix(
    mut requests: MessageReader<PlaySfx>,
    (listener, hush): (Res<Listener>, Res<Hush>),
    hearing: Res<Hearing>,
    mut speakers: Speakers,
    catalog: Res<Catalog>,
    mut played: ResMut<Played>,
    mut rng: ResMut<Rng>,
) {
    let clock = speakers.now();
    let mut frame: HashMap<SfxId, Cue> = HashMap::new();
    for req in requests.read() {
        let Some(sound) = catalog.0.get(req.id.index()) else {
            continue;
        };
        let Some(PositionalAudio { proximity, pan }) =
            heard_at(req.place, (listener.0, &hush), &hearing)
        else {
            continue;
        };
        let cue = Cue {
            proximity,
            pan,
            file: sound.file.clone(),
            volume: sound.volume,
            pitch: sound.pitch,
        };
        let slot = frame.entry(req.id).or_insert_with(|| cue.clone());
        if cue.proximity > slot.proximity {
            *slot = cue;
        }
    }
    for (id, cue) in frame {
        if !ready(&mut played.0, id, clock, hearing.repeats_after) {
            continue;
        }
        let tune = SfxTune {
            pitch: PlaybackRate(cue.pitch.resolve(&mut rng)),
            volume: cue.volume.resolve(&mut rng) * cue.proximity,
        };
        let clip = speakers
            .held
            .ask(&speakers.work, &speakers.assets, &cue.file);
        let due = speakers.time.elapsed();
        speakers.start(DueClip {
            sfx: Some(id),
            clip,
            category: AudioCategory::Effects,
            tune,
            pan: cue.pan,
            due,
        });
    }
}

fn hush(
    mut hushes: MessageReader<HushVoice>,
    mut voices: ResMut<VoiceClips>,
    mut waiting: ResMut<Waiting>,
) {
    if hushes.read().next().is_some() {
        for mut clip in voices.0.drain(..) {
            clip.stop(Tween::default());
        }
        waiting.0.retain(|due| due.category != AudioCategory::Voice);
    }
}

fn play_clips(
    mut clips: MessageReader<PlayClip>,
    (listener, hush): (Res<Listener>, Res<Hush>),
    hearing: Res<Hearing>,
    mut speakers: Speakers,
) {
    for clip in clips.read() {
        let Some(PositionalAudio { proximity, pan }) =
            heard_at(clip.place, (listener.0, &hush), &hearing)
        else {
            continue;
        };
        let tune = SfxTune {
            volume: clip.tune.volume * proximity,
            ..clip.tune
        };
        let held = speakers
            .held
            .ask(&speakers.work, &speakers.assets, &clip.clip);
        speakers.start(DueClip {
            sfx: None,
            clip: held,
            category: clip.category,
            tune,
            pan,
            due: clip.due,
        });
    }
}

/// The voice's clips sounding and due, so the voice can be hushed as one.
#[derive(Resource, Default)]
struct VoiceClips(Vec<StaticSoundHandle>);

impl VoiceClips {
    fn keep(&mut self, clip: StaticSoundHandle) {
        self.0.retain(|clip| clip.state() != PlaybackState::Stopped);
        self.0.push(clip);
    }
}

#[derive(SystemParam)]
struct Speakers<'w> {
    output: Option<NonSendMut<'w, AudioOutput>>,
    audio_mix: Res<'w, AudioMix>,
    time: Res<'w, Time>,
    sounding: ResMut<'w, Sounding>,
    voices: ResMut<'w, VoiceClips>,
    clips: Res<'w, Assets<SoundClip>>,
    held: ResMut<'w, SoundClips>,
    waiting: ResMut<'w, Waiting>,
    work: Res<'w, Work>,
    assets: Res<'w, AssetServer>,
}

impl Speakers<'_> {
    fn now(&self) -> Seconds {
        Seconds(self.time.elapsed_secs())
    }

    /// Starts `due` on its category's track at its moment, or has it wait while its clip is
    /// still being decoded; nothing when it would be silent or there is no sound device.
    fn start(&mut self, due: DueClip) {
        if due.tune.volume * self.audio_mix.gain(due.category) <= 0.0 {
            return;
        }
        let Some(clip) = self.clips.get(&due.clip) else {
            self.waiting.0.push(due);
            return;
        };
        let delay = due.due.saturating_sub(self.time.elapsed());
        let start = if delay.is_zero() {
            StartTime::Immediate
        } else {
            StartTime::Delayed(delay)
        };
        let sound = clip
            .0
            .clone()
            .volume(decibels(due.tune.volume))
            .playback_rate(f64::from(due.tune.pitch.0))
            .panning(Panning(due.pan))
            .start_time(start);
        let Some(playing) = self
            .output
            .as_mut()
            .and_then(|output| output.play(due.category, sound))
        else {
            return;
        };
        match due.sfx {
            Some(id) => {
                let now = self.now();
                self.sounding.begun(id, playing, now);
            }
            None if due.category == AudioCategory::Voice => self.voices.keep(playing),
            None => {}
        }
    }
}

fn heard_at(
    place: SfxPlace,
    (listener, hush): (Option<Pos<Meters>>, &Hush),
    hearing: &Hearing,
) -> Option<PositionalAudio> {
    let heard = match (place, listener) {
        (SfxPlace::Interface, _) => PositionalAudio::CENTERED,
        (SfxPlace::World(at), Some(listener)) => PositionalAudio::of(
            listener,
            at,
            Size::new(hearing.wide.0, hearing.deep.0),
            hearing.wide,
        )
        .hushed(hush.heard_from(at)),
        (SfxPlace::Afar { toward, loudness }, listener) => {
            let offset = listener.map_or(DVec2::ZERO, |listener| {
                DVec2::new(toward.x - listener.x, toward.y - listener.y)
            });
            PositionalAudio {
                proximity: loudness.clamp(0.0, 1.0),
                pan: offset.normalize_or_zero().x as f32,
            }
            .hushed(hush.heard_afar())
        }
        (SfxPlace::World(_), None) => return None,
    };
    heard.audible().then_some(heard)
}

fn ready(
    played: &mut HashMap<SfxId, Seconds>,
    id: SfxId,
    clock: Seconds,
    repeats_after: Seconds,
) -> bool {
    if played
        .get(&id)
        .is_some_and(|&last| clock - last < repeats_after)
    {
        return false;
    }
    played.insert(id, clock);
    true
}
