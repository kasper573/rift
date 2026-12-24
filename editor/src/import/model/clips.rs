//! The clips a model carries: which of them another program changed, and which it only wrote anew.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::math::{Quat, Vec3};
use engine::core::units::Seconds;
use gltf::json;
use gltf::json::accessor::{ComponentType, Type};
use gltf::json::animation::{Interpolation, Property};
use gltf::json::validation::Checked;

use super::{Model, le, parts_of};

/// What came of a clip in another version of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipChange {
    /// Its keys are the same.
    Same,
    /// It moves everything as it did, by other keys.
    WrittenAnew,
    Changed,
}

/// How far what a clip moves may be from where it was at one of the keys for the clip to be the one
/// it was.
const MOVED: f32 = 0.001;
const TURNED: f32 = 0.5;
/// How much of its end a clip may lose or gain by being written anew: a frame of film.
const FRAME: f32 = 1.0 / 24.0;

/// What of a joint a track of a clip moves.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Moves {
    Shift,
    Turn,
    Size,
}

/// How a turn goes from one key to the next. The game turns by the same angle all along; a program
/// that keeps a turn as four numbers takes each straight across, which a wide turn shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TurnedBy {
    Arc,
    Chord,
}

/// How a clip moves one thing of one joint: the times of its keys, and what each holds.
#[derive(PartialEq)]
struct Track {
    times: Vec<f32>,
    values: Vec<Vec<f32>>,
    between: Interpolation,
}

type Tracks = BTreeMap<(String, Moves), Track>;

impl Model {
    /// The names of the clips, in the order of the file.
    pub fn clips(&self) -> Vec<String> {
        let clips = self.root.animations.iter();
        clips
            .map(|clip| clip.name.clone().unwrap_or_default())
            .collect()
    }

    pub fn clip_length(&self, name: &str) -> Option<Seconds> {
        let tracks = self.tracks(self.clip_named(name)?)?;
        Some(Seconds(length_of(&tracks)))
    }

    /// What came of the clip `name` of `was` in this model: none where either lacks it.
    pub fn clip_change(&self, was: &Model, name: &str) -> Option<ClipChange> {
        let before = was.tracks(was.clip_named(name)?);
        let now = self.tracks(self.clip_named(name)?);
        let (Some(before), Some(now)) = (before, now) else {
            return Some(ClipChange::Changed);
        };
        Some(if before == now {
            ClipChange::Same
        } else if self.moves_alike(was, &before, &now) {
            ClipChange::WrittenAnew
        } else {
            ClipChange::Changed
        })
    }

    /// Takes the clip `name` as `other` has it, its keys byte for byte: gone where `other` lacks it.
    pub fn take_clip(&mut self, other: &Model, name: &str) {
        let here = self.clip_named(name);
        let Some(there) = other.clip_named(name) else {
            if let Some(here) = here {
                self.root.animations.remove(here);
            }
            return;
        };
        let mut taken = other.root.animations[there].clone();
        let mut adopted: HashMap<usize, json::Index<json::Accessor>> = HashMap::new();
        for sampler in &mut taken.samplers {
            for accessor in [&mut sampler.input, &mut sampler.output] {
                let held = adopted.entry(accessor.value());
                *accessor = *held.or_insert_with(|| self.adopted(other, *accessor));
            }
        }
        taken.channels.retain_mut(|channel| {
            let named = other.root.nodes[channel.target.node.value()].name.as_ref();
            let here = named.and_then(|name| {
                let mut nodes = self.root.nodes.iter();
                nodes.position(|node| node.name.as_ref() == Some(name))
            });
            if let Some(here) = here {
                channel.target.node = json::Index::new(here as u32);
            }
            here.is_some()
        });
        match here {
            Some(here) => self.root.animations[here] = taken,
            None => self.root.animations.push(taken),
        }
    }

    /// Gives each clip that moves everything as it does in `was` its keys there again: another
    /// program writes every clip anew, those nobody touched too.
    pub fn take_clips_alike(&mut self, was: &Model) {
        for name in was.clips() {
            if self.clip_change(was, &name) == Some(ClipChange::WrittenAnew) {
                self.take_clip(was, &name);
            }
        }
    }

    /// Has no clip hold any of `points` where it rests, so that wherever one stands is where the
    /// clips have it. A clip that would end sooner without is left alone.
    pub fn let_go_of(&mut self, points: &BTreeSet<String>) {
        for clip in 0..self.root.animations.len() {
            let Some(tracks) = self.tracks(clip) else {
                continue;
            };
            let (held, rest): (Tracks, Tracks) =
                (tracks.into_iter()).partition(|((joint, _), _)| points.contains(joint));
            if held.is_empty() || length_of(&held) > length_of(&rest) {
                continue;
            }
            let nodes = &self.root.nodes;
            self.root.animations[clip].channels.retain(|channel| {
                let node = &nodes[channel.target.node.value()];
                node.name.as_ref().is_none_or(|name| !points.contains(name))
            });
        }
    }

    /// The names of the joints some clip takes from where they rest.
    pub(super) fn moved_by_clips(&self) -> BTreeSet<String> {
        let mut moved = BTreeSet::new();
        for clip in 0..self.root.animations.len() {
            for ((joint, moves), track) in self.tracks(clip).into_iter().flatten() {
                let rest = self.rest_of(&joint, moves);
                if rest.is_none_or(|rest| !track.stays_at(moves, &rest)) {
                    moved.insert(joint);
                }
            }
        }
        moved
    }

    /// Has the clip `name` last `length`, its keys spread as they were.
    pub fn stretch_clip(&mut self, name: &str, length: Seconds) {
        let (Some(clip), Some(was)) = (self.clip_named(name), self.clip_length(name)) else {
            return;
        };
        if was.0 <= 0.0 {
            return;
        }
        let by = length.0 / was.0;
        for sampler in 0..self.root.animations[clip].samplers.len() {
            let input = self.root.animations[clip].samplers[sampler].input;
            let Some(times) = self.floats::<1>(input) else {
                continue;
            };
            let times: Vec<f32> = times.iter().map(|[time]| time * by).collect();
            let bytes: Vec<u8> = times.iter().flat_map(le).collect();
            let bound = |time: Option<&f32>| serde_json::json!([time.copied().unwrap_or_default()]);
            let bounds = Some((bound(times.first()), bound(times.last())));
            let kind = (ComponentType::F32, Type::Scalar);
            let written = self.push_data(&bytes, times.len(), kind, (bounds, false));
            self.root.animations[clip].samplers[sampler].input = written;
        }
    }

    fn clip_named(&self, name: &str) -> Option<usize> {
        let mut clips = self.root.animations.iter();
        clips.position(|clip| clip.name.as_deref().unwrap_or_default() == name)
    }

    /// Whether `now`, a clip of this model, moves every joint as `before` does in `was`, within the
    /// time both run.
    fn moves_alike(&self, was: &Model, before: &Tracks, now: &Tracks) -> bool {
        let (length, now_length) = (length_of(before), length_of(now));
        if (length - now_length).abs() > FRAME {
            return false;
        }
        let shared = length.min(now_length);
        // What a clip leaves alone rests: a model that comes back rests as it did once it is
        // repaired, so where it rested meanwhile says nothing of the clip.
        let rests = |((joint, moves), track): (&(String, Moves), &Track)| {
            let rest = was.rest_of(joint, *moves);
            rest.is_none_or(|rest| track.stays_at(*moves, &rest))
        };
        before.iter().all(|(at, track)| match now.get(at) {
            // A clip whose keys fell between the frames of the other program comes back with none
            // of them, but with a key on every frame, each on the way the clip went.
            Some(other) => {
                track.lies_on(other, at.1, shared)
                    || other.keyed_each_frame() && other.lies_on(track, at.1, shared)
            }
            None => rests((at, track)),
        }) && now
            .iter()
            .filter(|(at, _)| !before.contains_key(at))
            .all(rests)
    }

    fn rest_of(&self, joint: &str, moves: Moves) -> Option<Vec<f32>> {
        let mut nodes = self.root.nodes.iter();
        let node = nodes.position(|node| node.name.as_deref() == Some(joint))?;
        let (turn, size, at) = parts_of(&self.root.nodes[node]);
        Some(match moves {
            Moves::Shift => (at * self.units()[node]).to_array().to_vec(),
            Moves::Turn => turn.to_array().to_vec(),
            Moves::Size => size.to_array().to_vec(),
        })
    }

    /// How many metres each node's place under its parent counts in: a rig is laid out in units of
    /// its own.
    fn units(&self) -> Vec<f32> {
        let worlds = self.worlds();
        let above = self.parents().into_iter();
        above
            .map(|parent| parent.map_or(1.0, |parent| worlds[parent].determinant().abs().cbrt()))
            .collect()
    }

    /// How a clip moves each joint, in metres, or nothing where its data isn't read here.
    fn tracks(&self, clip: usize) -> Option<Tracks> {
        let clip = &self.root.animations[clip];
        let units = self.units();
        let mut tracks = Tracks::new();
        for channel in &clip.channels {
            let moves = match channel.target.path {
                Checked::Valid(Property::Translation) => Moves::Shift,
                Checked::Valid(Property::Rotation) => Moves::Turn,
                Checked::Valid(Property::Scale) => Moves::Size,
                _ => continue,
            };
            let Some(joint) = self.root.nodes[channel.target.node.value()].name.clone() else {
                continue;
            };
            let sampler = clip.samplers.get(channel.sampler.value())?;
            let times = self.floats::<1>(sampler.input)?;
            let metres = units[channel.target.node.value()];
            let values: Vec<Vec<f32>> = match moves {
                Moves::Shift => {
                    let shifts = self.floats::<3>(sampler.output)?.into_iter();
                    let shifts = shifts.map(|at| at.map(|part| part * metres));
                    shifts.map(Vec::from).collect()
                }
                Moves::Turn => {
                    let turns = self.floats::<4>(sampler.output)?.into_iter();
                    turns.map(Vec::from).collect()
                }
                Moves::Size => {
                    let sizes = self.floats::<3>(sampler.output)?.into_iter();
                    sizes.map(Vec::from).collect()
                }
            };
            let track = Track {
                times: times.into_iter().map(|[time]| time).collect(),
                values,
                between: match sampler.interpolation {
                    Checked::Valid(between) => between,
                    Checked::Invalid => Interpolation::Linear,
                },
            };
            let held = track.times.len() * track.parts_a_key();
            if held == 0 || held != track.values.len() {
                return None;
            }
            tracks.insert((joint, moves), track);
        }
        Some(tracks)
    }
}

impl Track {
    /// How many values a key holds: a curve has a way in and a way out beside its value.
    fn parts_a_key(&self) -> usize {
        match self.between {
            Interpolation::CubicSpline => 3,
            Interpolation::Linear | Interpolation::Step => 1,
        }
    }

    fn value(&self, key: usize) -> &[f32] {
        let parts = self.parts_a_key();
        &self.values[key * parts + parts / 2]
    }

    /// Whether each of its keys until `shared` holds what `other` does at that time.
    fn lies_on(&self, other: &Track, moves: Moves, shared: f32) -> bool {
        let mut keys = self.times.iter().enumerate();
        keys.all(|(key, time)| {
            *time > shared
                || [TurnedBy::Arc, TurnedBy::Chord].iter().any(|by| {
                    let there = other.at(*time, moves, *by);
                    there.is_some_and(|there| alike(moves, self.value(key), &there))
                })
        })
    }

    fn stays_at(&self, moves: Moves, rest: &[f32]) -> bool {
        (0..self.times.len()).all(|key| alike(moves, self.value(key), rest))
    }

    fn keyed_each_frame(&self) -> bool {
        let mut spans = self.times.windows(2);
        self.times.len() > 1 && spans.all(|span| span[1] - span[0] <= FRAME * 1.01)
    }

    fn at(&self, time: f32, moves: Moves, by: TurnedBy) -> Option<Vec<f32>> {
        let next = self.times.partition_point(|key| *key <= time);
        let Some(key) = next.checked_sub(1) else {
            return Some(self.value(0).to_vec());
        };
        if next == self.times.len() || self.between == Interpolation::Step {
            return Some(self.value(key).to_vec());
        }
        let spans = self.times[next] - self.times[key];
        let share = (time - self.times[key]) / spans;
        let (from, to) = (self.value(key), self.value(next));
        if self.between == Interpolation::CubicSpline {
            let (out, into) = (&self.values[key * 3 + 2], &self.values[next * 3]);
            let (square, cube) = (share * share, share * share * share);
            let parts = (0..from.len()).map(|part| {
                (2.0 * cube - 3.0 * square + 1.0) * from[part]
                    + spans * (cube - 2.0 * square + share) * out[part]
                    + (3.0 * square - 2.0 * cube) * to[part]
                    + spans * (cube - square) * into[part]
            });
            return Some(parts.collect());
        }
        if moves == Moves::Turn {
            let (from, to) = (turn_of(from)?, turn_of(to)?);
            let between = match by {
                TurnedBy::Arc => from.slerp(to, share),
                TurnedBy::Chord => from.lerp(to, share),
            };
            return Some(between.to_array().to_vec());
        }
        let parts = from.iter().zip(to);
        Some(parts.map(|(from, to)| from + (to - from) * share).collect())
    }
}

fn length_of(tracks: &Tracks) -> f32 {
    let ends = tracks.values().filter_map(|track| track.times.last());
    ends.copied().fold(0.0, f32::max)
}

fn alike(moves: Moves, one: &[f32], other: &[f32]) -> bool {
    if moves == Moves::Turn {
        let turns = turn_of(one).zip(turn_of(other));
        return turns.is_some_and(|(one, other)| one.angle_between(other).to_degrees() <= TURNED);
    }
    let point = |of: &[f32]| Vec3::from_slice(of);
    point(one).distance(point(other)) <= MOVED
}

fn turn_of(parts: &[f32]) -> Option<Quat> {
    let turn = Quat::from_slice(parts);
    (turn.length_squared() > 0.0).then(|| turn.normalize())
}
