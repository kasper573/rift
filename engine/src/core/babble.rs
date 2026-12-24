use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::playback::{HushVoice, PlayClip, SfxPlace, SfxTune};
use crate::core::content::{ClipFolder, RowCheck, SchemaMark, laid_as_group};
use crate::core::math::Rng;
use crate::core::text::{
    StyledLine, TextPiece, TextVoice, Typewriter, TypewriterReveal, TypingPace,
    advance_typewriters, reveal_times,
};
use crate::core::units::{Hertz, PlaybackRate, Seconds};

pub const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";
const VOWELS: [char; 5] = ['a', 'e', 'i', 'o', 'u'];

/// How every babbling voice of the game speaks a line: its pauses, how a sentence's ending bends
/// its last word, how a shout and a whisper change it, and how many pitches its letters are
/// spoken on across a voice's range.
#[derive(JsonSchema, Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Speech {
    /// How long a voice pauses.
    pub gaps: SpeechGaps,
    /// How far a question's last word climbs by its end.
    pub question_rise: Semitones,
    /// How far a statement's last word sinks by its end.
    pub statement_fall: Semitones,
    /// How a sentence that ends in an exclamation mark is spoken.
    pub exclaimed: VoiceShift,
    pub shout: VoiceShift,
    pub whisper: VoiceShift,
    /// How many pitches the letters are spoken on, across a voice's range.
    pub pitches: u32,
}

/// The pauses after a word, a clause and a sentence.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SpeechGaps {
    /// The pause after a word.
    pub word: Seconds,
    /// The pause after a comma or the like.
    pub clause: Seconds,
    /// The pause after a sentence.
    pub sentence: Seconds,
}

/// How a way of speaking moves a voice: how much higher, and how much louder.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct VoiceShift {
    /// How far the voice rises; below zero it sinks.
    pub lift: Semitones,
    /// How many times as loud it is.
    pub loudness: f32,
}

/// How somebody speaks: a line is spoken letter by letter, one clip for each. It has a voice
/// once it has letters.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = laid_as_group)]
pub struct Voice {
    /// The folder with a clip for each letter: a.wav to z.wav, or .flac.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub letters: ClipFolder,
    /// How high the voice is: 1 is as its letters were recorded, and higher is a smaller voice.
    pub pitch: PlaybackRate,
    /// How far its letters wander up and down round that pitch.
    pub range: Semitones,
    /// How many letters it speaks in a second.
    pub pace: Hertz,
    /// How loud its letters play: 1 is as they were recorded.
    pub volume: f32,
}

impl Voice {
    /// Refuses, under `pointer`, a loudness no voice has, and letters that aren't one clip for each.
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        check.range(
            format!("{pointer}/volume"),
            self.volume,
            0.0,
            4.0,
            "a volume",
        );
        let letters = &self.letters;
        let at = format!("{pointer}/letters");
        let mut spoken: Vec<&str> = Vec::new();
        for (name, clip) in letters.clips() {
            if name.len() != 1 || !LETTERS.contains(name) {
                check.error(
                    &at,
                    "babble letter",
                    clip.as_str(),
                    "only clips named by one letter, a to z",
                );
            } else if spoken.contains(&name) {
                check.error(
                    &at,
                    "two files for one",
                    format!("two clips for {name} in {}", letters.path()),
                    "one of them",
                );
            } else {
                spoken.push(name);
            }
        }
        let missing: Vec<String> = LETTERS
            .chars()
            .map(String::from)
            .filter(|letter| !spoken.contains(&letter.as_str()))
            .collect();
        // A folder that isn't there is told where it is named.
        if let ([_, ..], [before @ .., last]) = (spoken.as_slice(), missing.as_slice()) {
            let lacking = match before {
                [] => last.clone(),
                before => format!("{} and {last}", before.join(", ")),
            };
            check.short(
                &at,
                format!("no clip for {lacking}"),
                "a clip for every letter, a to z",
            );
        }
    }
}

#[derive(
    JsonSchema, Clone, Copy, Debug, PartialEq, PartialOrd, derive_more::Add, Serialize, Deserialize,
)]
pub struct Semitones(pub f32);

/// A line somebody speaks aloud as it types out.
#[derive(Component, Clone, Debug)]
pub struct Babbling {
    pub voice: Voice,
    pub place: SfxPlace,
    pub rank: BabbleRank,
}

/// The voice that babbles when several speak at once: the foremost one, else the highest rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BabbleRank {
    Ranked(u32),
    Foremost,
}

pub struct BabblePlugin;

impl Plugin for BabblePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            babble
                .run_if(resource_exists::<TypingPace>)
                .run_if(resource_exists::<Speech>)
                .after(advance_typewriters),
        );
    }
}

/// A line is voiced whole the moment it starts: every letter that will sound is handed to the
/// audio engine at once, each timed to its reveal moment on the line's own clock, so a line
/// babbles the same way every time it is spoken, whatever the frame rate. A line cut short before
/// its last letter is due is hushed.
#[derive(Default)]
struct Mouth {
    speaker: Option<Entity>,
    ends_at: Duration,
}

/// How lines are delivered: the pace they type at and how voices speak them.
#[derive(SystemParam)]
struct Delivery<'w> {
    pace: Res<'w, TypingPace>,
    speech: Res<'w, Speech>,
}

#[derive(SystemParam)]
struct VoiceQueue<'w> {
    sounds: MessageWriter<'w, PlayClip>,
    hushes: MessageWriter<'w, HushVoice>,
}

fn babble(
    mut revealed: MessageReader<TypewriterReveal>,
    typing: Query<(Entity, &Babbling, &Typewriter, &StyledLine)>,
    delivery: Delivery,
    time: Res<Time>,
    mut mouth: Local<Mouth>,
    mut queue: VoiceQueue,
) {
    let heard = typing
        .iter()
        .filter(|(_, _, typewriter, _)| !typewriter.is_finished())
        .max_by_key(|(entity, babbling, ..)| (babbling.rank, mouth.speaker == Some(*entity)));
    if let Some(speaker) = mouth.speaker
        && heard.is_none_or(|(entity, ..)| entity != speaker)
    {
        if time.elapsed() < mouth.ends_at {
            queue.hushes.write(HushVoice);
        }
        mouth.speaker = None;
    }
    let Some((speaker, babbling, typewriter, text)) = heard else {
        return;
    };
    if mouth.speaker == Some(speaker) {
        return;
    }
    let moments = reveal_times(&text.pieces, *delivery.pace);
    let first_shown = revealed
        .read()
        .filter(|reveal| reveal.entity == speaker)
        .map(|reveal| reveal.index)
        .min()
        .and_then(|index| moments.get(index).copied());
    let voice = &babbling.voice;
    let now = time.elapsed();
    let mut ends_at = now;
    let mut busy_until = first_shown.unwrap_or(typewriter.elapsed());
    for (index, moment) in moments.iter().copied().enumerate() {
        if moment < busy_until {
            continue;
        }
        let Some(syllable) = Syllable::at(text, index, &delivery.speech) else {
            continue;
        };
        let Some(letter) = syllable.letter else {
            busy_until = moment + Duration::from_secs_f32(syllable.pause.0);
            continue;
        };
        busy_until = moment + voice.pace.period();
        let Some(clip) = voice.letters.clip(letter.encode_utf8(&mut [0; 4])) else {
            continue;
        };
        ends_at = now + moment.saturating_sub(typewriter.elapsed());
        queue.sounds.write(PlayClip {
            clip: clip.clone(),
            category: AudioCategory::Voice,
            place: babbling.place,
            tune: SfxTune {
                pitch: voice.pitch_for(&syllable),
                volume: voice.volume * syllable.loudness,
            },
            due: ends_at,
        });
    }
    *mouth = Mouth {
        speaker: Some(speaker),
        ends_at,
    };
}

impl Voice {
    fn pitch_for(&self, syllable: &Syllable) -> PlaybackRate {
        let step = Semitones(self.range.0 * syllable.step);
        PlaybackRate(self.pitch.0 * (step + syllable.intonation).ratio())
    }
}

impl Semitones {
    fn ratio(self) -> f32 {
        2f32.powf(self.0 / 12.0)
    }
}

struct Syllable {
    letter: Option<char>,
    pause: Seconds,
    step: f32,
    intonation: Semitones,
    loudness: f32,
}

#[derive(Clone, Copy)]
struct Spoken {
    glyph: Glyph,
    voice: Option<TextVoice>,
}

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Char(char),
    Input,
}

impl Glyph {
    fn in_word(self) -> bool {
        match self {
            Glyph::Char(ch) => ch.is_alphanumeric(),
            Glyph::Input => true,
        }
    }

    fn ends_sentence(self) -> bool {
        matches!(self, Glyph::Char('.' | '!' | '?'))
    }
}

impl Syllable {
    fn at(text: &StyledLine, index: usize, speech: &Speech) -> Option<Syllable> {
        let spoken = spoken(text);
        let here = *spoken.get(index)?;
        let word_start = spoken[..index]
            .iter()
            .rposition(|earlier| !earlier.glyph.in_word())
            .map_or(0, |gap| gap + 1);
        let sentence_end = spoken[index..]
            .iter()
            .position(|later| later.glyph.ends_sentence())
            .map(|offset| index + offset);
        let ending = sentence_end.map(|end| spoken[end].glyph);
        let last_word = sentence_end.is_some_and(|end| {
            spoken[index..end]
                .iter()
                .all(|between| between.glyph.in_word())
        });
        let word_length = spoken[word_start..]
            .iter()
            .take_while(|later| later.glyph.in_word())
            .count()
            .max(1);
        let through_word = (index - word_start + 1) as f32 / word_length as f32;
        let mut intonation = match (ending, last_word) {
            (Some(Glyph::Char('?')), true) => Semitones(speech.question_rise.0 * through_word),
            (Some(Glyph::Char('!')), _) => speech.exclaimed.lift,
            (Some(Glyph::Char('.')), true) => Semitones(speech.statement_fall.0 * through_word),
            _ => Semitones(0.0),
        };
        let mut loudness = match ending {
            Some(Glyph::Char('!')) => speech.exclaimed.loudness,
            _ => 1.0,
        };
        match here.voice {
            Some(TextVoice::Shout) => {
                intonation = intonation + speech.shout.lift;
                loudness *= speech.shout.loudness;
            }
            Some(TextVoice::Whisper) => {
                intonation = intonation + speech.whisper.lift;
                loudness *= speech.whisper.loudness;
            }
            None => {}
        }
        let letter = letter_of(here.glyph);
        Some(Syllable {
            letter,
            pause: pause_after(here.glyph, speech.gaps),
            step: letter.map_or(0.0, |letter| {
                step(letter, index - word_start, speech.pitches)
            }),
            intonation,
            loudness,
        })
    }
}

fn spoken(text: &StyledLine) -> Vec<Spoken> {
    text.pieces
        .iter()
        .flat_map(|piece| match piece {
            TextPiece::Span(span) => span
                .text
                .chars()
                .map(|ch| Spoken {
                    glyph: Glyph::Char(ch),
                    voice: span.voice,
                })
                .collect(),
            TextPiece::Key(_) => vec![Spoken {
                glyph: Glyph::Input,
                voice: None,
            }],
            TextPiece::Image(_) => vec![Spoken {
                glyph: Glyph::Char(' '),
                voice: None,
            }],
            TextPiece::Pause(_)
            | TextPiece::LinkStart { .. }
            | TextPiece::LinkEnd
            | TextPiece::HintStart(_)
            | TextPiece::HintEnd
            | TextPiece::TypingStart
            | TextPiece::TypingEnd
            | TextPiece::Room(_) => Vec::new(),
        })
        .collect()
}

fn letter_of(glyph: Glyph) -> Option<char> {
    let Glyph::Char(ch) = glyph else {
        return Some(VOWELS[0]);
    };
    if ch.is_ascii_alphabetic() {
        return Some(ch.to_ascii_lowercase());
    }
    if let Some(digit) = ch.to_digit(10) {
        return Some(VOWELS[digit as usize % VOWELS.len()]);
    }
    ch.is_alphanumeric().then_some(VOWELS[0])
}

fn pause_after(glyph: Glyph, gaps: SpeechGaps) -> Seconds {
    match glyph {
        Glyph::Char('.' | '!' | '?') => gaps.sentence,
        Glyph::Char(',' | ';' | ':' | '-' | '\u{2014}') => gaps.clause,
        _ => gaps.word,
    }
}

/// Where in a voice's range a letter falls, from -1 to 1, on one of `pitches` pitches.
fn step(letter: char, place_in_word: usize, pitches: u32) -> f32 {
    let seed = (u64::from(letter) << 32) | place_in_word as u64;
    let notch = Rng::new(seed).rand_range(0..pitches);
    notch as f32 / ((pitches - 1) as f32 / 2.0) - 1.0
}
