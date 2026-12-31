//! What the client and editor benches measure of the frames they watch, at each of the video
//! settings they are watched at, against the criteria every scenario must meet: a frame rate no
//! scenario's mean may fall below, higher for a scenario that asks less of the machine, a share of
//! the time outside arrivals that may pass in frames slower than a display shows, a stall no frame
//! may reach but those allowed, how long the view may show anything it takes in missing, and how
//! long it may take to stand after it moves somewhere new.

use std::collections::{BTreeMap, BTreeSet};

use editor::app::{DrawnPass, EditsFollowed, EditsShown};
use editor::project::FilesStep;
use editor::views::area::viewport::ShownStep;
use engine::core::parts::KindWork;
use engine::core::units::{Bytes, Millis, Seconds};
use engine::systems::probe::{
    FrameSample, MissingParts, ProbeFramePasses, ProbeMeasures, ProbeSlowFrame,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::gates::{self, Gate};
use super::scenario::Target;
use crate::render::VideoPreset;

/// The frame rate a client confined to a few cores must hold: what a display shows.
const CONFINED: Fps = Fps(60.0);

impl VideoPreset {
    /// The frame rate no scenario's mean may fall below at these settings.
    pub fn floor(self) -> Fps {
        match self {
            VideoPreset::Highest => Fps(60.0),
            VideoPreset::Lowest => Fps(90.0),
        }
    }
}

/// Frames a second.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Fps(pub f64);

impl Fps {
    pub fn period(self) -> Millis {
        Millis((1000.0 / self.0.max(f64::EPSILON)) as f32)
    }

    fn of(time: Millis) -> Fps {
        Fps(1000.0 / f64::from(time.0.max(f32::EPSILON)))
    }
}

/// How much a scenario asks of the machine, and so how far above the floor it must stay: a busy
/// scene has only the floor to meet, a typical and a light one must leave headroom over it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Busy,
    Typical,
    Light,
}

impl Class {
    fn headroom(self, video: VideoPreset) -> Option<Fps> {
        match (self, video) {
            (Class::Busy, _) => None,
            (Class::Typical, VideoPreset::Highest) => Some(Fps(100.0)),
            (Class::Typical, VideoPreset::Lowest) => Some(Fps(200.0)),
            (Class::Light, VideoPreset::Highest) => Some(Fps(150.0)),
            (Class::Light, VideoPreset::Lowest) => Some(Fps(200.0)),
        }
    }
}

/// What a scenario's frames must meet at its video settings, and an opening's, drawn while its
/// view still fills.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
pub struct Criteria {
    /// The frame rate the mean over the measured window must reach.
    pub floor: Fps,
    /// The frame rate the frames outside arrivals must hold for all but `slow_share` of their
    /// time: an arrival is judged by how long it takes and by its stalls alone.
    pub smooth: Fps,
    /// The share of the time outside arrivals that may pass in frames slower than `smooth`.
    pub slow_share: f64,
    /// How long no frame may take, `stalls` aside.
    pub stall: Millis,
    /// How many frames may take longer than `stall`.
    pub stalls: u32,
    /// How long no frame at all may take, those `stalls` allows among them.
    pub freeze: Millis,
    /// How long the view may show anything it takes in missing, the frames between a move to a
    /// new place and the area standing there aside.
    pub missing: Seconds,
    /// How long the area may take to stand after the view moves somewhere new.
    pub arrival: Seconds,
}

impl Criteria {
    /// What a scenario of `class` must meet at `video`, on the `target` it plays on: a player's
    /// view is held to more than a designer's, which may stall once, show a little missing and
    /// take longer to arrive.
    pub fn of(class: Class, video: VideoPreset, target: Target) -> Criteria {
        let stall = Millis(50.0);
        let shared = Criteria {
            floor: class.headroom(video).unwrap_or(video.floor()),
            smooth: video.floor(),
            slow_share: 0.01,
            stall,
            stalls: 0,
            freeze: stall,
            missing: Seconds(0.0),
            arrival: Seconds(gates::ARRIVAL.most() as f32),
        };
        match target {
            Target::Client => shared,
            Target::Editor => Criteria {
                stalls: 1,
                freeze: Millis(100.0),
                missing: Seconds(0.25),
                arrival: Seconds(gates::EDITOR_ARRIVAL.most() as f32),
                ..shared
            },
        }
    }

    /// What a client's scenario must meet at `video` on a machine confined to a few cores: the
    /// rate a display shows, whatever its class, and longer to arrive.
    pub fn confined(video: VideoPreset) -> Criteria {
        Criteria {
            floor: CONFINED,
            smooth: CONFINED,
            arrival: Seconds(gates::CONFINED_ARRIVAL.most() as f32),
            ..Criteria::of(Class::Busy, video, Target::Client)
        }
    }

    /// What an opening must meet: an arrival from the program's start, judged as one by its
    /// stalls and by standing within `opening`, whatever its view shows and however fast while it
    /// still arrives.
    pub fn opening(video: VideoPreset, target: Target, opening: Gate) -> Criteria {
        Criteria {
            slow_share: 1.0,
            missing: Seconds(f32::MAX),
            arrival: Seconds(opening.most() as f32),
            ..Criteria::of(Class::Busy, video, target)
        }
    }

    /// Everything `stats` fall short of, each said in a line.
    pub fn failures(&self, stats: &FrameStats) -> Vec<String> {
        let mut broken = Vec::new();
        let framed = stats.frames > 0;
        if framed && stats.mean.0 < self.floor.0 {
            broken.push(format!(
                "mean {:.0} fps under the floor of {:.0}",
                stats.mean.0, self.floor.0
            ));
        }
        if stats.slow_share > self.slow_share {
            broken.push(format!(
                "{:.2}% of the time outside arrivals in frames slower than {:.1} ms (at most {:.2}%)",
                stats.slow_share * 100.0,
                self.smooth.period().0,
                self.slow_share * 100.0
            ));
        }
        if self.freeze.0 > self.stall.0 && stats.worst.0 > self.freeze.0 {
            broken.push(format!(
                "a frame took {:.1} ms (at most {:.0})",
                stats.worst.0, self.freeze.0
            ));
        }
        if stats.stalls > self.stalls {
            let waited_on = stats
                .worst_frame
                .as_ref()
                .and_then(|frame| frame.systems.first())
                .map(|system| {
                    format!(
                        ", its longest system {} ({:.1} ms)",
                        system.name, system.ms.0
                    )
                })
                .unwrap_or_default();
            broken.push(format!(
                "{} frames stalled past {:.0} ms (at most {}), the worst {:.1} ms{waited_on}",
                stats.stalls, self.stall.0, self.stalls, stats.worst.0
            ));
        }
        if let Some(slowest) = stats.slowest_arrival
            && slowest.0 > self.arrival.0
        {
            broken.push(format!(
                "the slowest arrival took {:.2} s (at most {:.2})",
                slowest.0, self.arrival.0
            ));
        }
        broken.extend(EditTimes::failures(&stats.edits));
        broken.extend(stats.dabs.as_ref().and_then(DabTimes::failure));
        if stats.missing.0 > self.missing.0 {
            broken.push(format!(
                "the view's scenery missing for {:.2} s over {} frames (at most {:.2} s)",
                stats.missing.0, stats.missing_frames, self.missing.0
            ));
        }
        broken
    }
}

/// The frames of a scenario's measured window, as the probe reported them.
#[derive(Clone, Debug, Default)]
pub struct Window {
    samples: Vec<FrameSample>,
    slow: Vec<ProbeSlowFrame>,
    /// The GPU's time by pass over each frame it came back for.
    timed: Vec<ProbeFramePasses>,
    /// What the editor drew over each frame, by frame, where the editor logged it.
    passes: Vec<(u32, DrawnPass)>,
    /// The frames from each move of the view to a new place, the player's or the camera's, until
    /// the area stood there: the view takes in what is still standing then, and is timed for it
    /// rather than faulted.
    arrivals: Vec<(u32, u32)>,
    /// The frames through which the view crossed ground faster than any of it can be held to stand:
    /// what it takes in then is told of once it stops.
    crossings: Vec<(u32, u32)>,
    /// What the program measured of itself over the window, as it stood at its end.
    measures: Option<ProbeMeasures>,
}

/// How many of a window's systems the report keeps, the longest first: enough for all of them,
/// so what a frame spends on its many small systems is told whole.
const SYSTEMS_KEPT: usize = 2000;
/// How many of the labels the GPU holds anything under the report keeps, the largest first.
const GPU_LABELS_KEPT: usize = 60;

/// How many frames after a frame the time it took is told: a frame's clock is the one the render
/// world, a frame behind it, read as it handed over the frame before.
const TOLD_AFTER: u32 = 2;

impl Window {
    pub fn extend(&mut self, samples: impl IntoIterator<Item = FrameSample>) {
        self.samples.extend(samples);
    }

    /// Notes the area standing at frame `stood` after the view moved to a new place at frame
    /// `since`.
    pub fn arrived(&mut self, since: u32, stood: u32) {
        self.arrivals.push((since, stood));
    }

    /// Notes the view crossing ground too fast to be held to show it, from frame `since` to `until`.
    pub fn crossed(&mut self, since: u32, until: u32) {
        self.crossings.push((since, until));
    }

    /// How long into each arrival each part of the scenery was still missing.
    fn arrival_parts(&self) -> Vec<ArrivalParts> {
        let parts = self.arrivals.iter().map(|&(since, stood)| {
            let mut passed = 0.0;
            let mut last = ArrivalParts::default();
            let within = |sample: &&FrameSample| sample.frame > since && sample.frame <= stood;
            for sample in self.samples.iter().filter(within) {
                passed += sample.dt_ms.0 / 1000.0;
                last.missing_at(&sample.missing_parts, Seconds(passed));
            }
            last
        });
        parts.collect()
    }

    /// How long each arrival took, by the frames from the move until the area stood.
    fn arrival_times(&self) -> Vec<Seconds> {
        self.arrivals
            .iter()
            .map(|&(since, stood)| {
                let ms: f32 = self
                    .samples
                    .iter()
                    .filter(|sample| sample.frame > since && sample.frame <= stood)
                    .map(|sample| sample.dt_ms.0)
                    .sum();
                Seconds(ms / 1000.0)
            })
            .collect()
    }

    /// How long each edit made on the window's frames took to be seen, and to settle. An act is
    /// timed from the frame the editor began to work it out on.
    fn edit_times(&self) -> Vec<EditTimes> {
        let told: Vec<(u32, EditsShown)> = (self.passes.iter())
            .filter_map(|(frame, pass)| Some((*frame, pass.edits?)))
            .collect();
        let followed: Vec<&EditsFollowed> = (self.passes.iter())
            .filter_map(|(_, pass)| pass.follows.as_ref())
            .collect();
        let holds =
            |step: Option<FilesStep>, made: FilesStep| step.is_some_and(|step| step >= made);
        let (Some(first), Some(last)) = (self.samples.first(), self.samples.last()) else {
            return Vec::new();
        };
        let changes = (1..told.len()).filter(|&at| told[at].1.made != told[at - 1].1.made);
        changes
            .filter_map(|at| {
                let made = told[at].1.made;
                let worked = told[..at].iter().rev();
                let began = at - worked.take_while(|(_, edits)| edits.working).count();
                let act = told[began].0;
                if act < first.frame || act >= last.frame {
                    return None;
                }
                let shown = told[at..].iter().position(|(_, edits)| {
                    let shows = &edits.shows;
                    [shows.scene, shows.stroke]
                        .into_iter()
                        .any(|step| holds(step, made))
                });
                let shown = shown.map(|after| at + after);
                // Of a stroke shown all the while the act itself is what is seen.
                let drawn_live = shown.is_some_and(|shown| {
                    told[began..shown]
                        .iter()
                        .all(|(_, edits)| edits.shows.stroking)
                });
                let settled =
                    (told[at..].iter()).find(|(_, edits)| edits.settled && edits.made >= made);
                Some(EditTimes {
                    act,
                    seen: match shown {
                        Some(_) if drawn_live => Some(self.took(act, act)),
                        Some(shown) => Some(self.took(act, told[shown].0)),
                        None => None,
                    },
                    settled: settled.map(|&(frame, _)| self.took(act, frame)),
                    overtaken: settled.is_some_and(|(_, edits)| edits.made > made),
                    work: (followed.iter().find(|followed| followed.to >= made))
                        .map(|followed| followed.work.clone())
                        .unwrap_or_default(),
                })
            })
            .collect()
    }

    /// How long each dab of a brush took from the hand until the view drew the ground with it.
    fn dab_times(&self) -> Option<DabTimes> {
        let shown: Vec<(u32, ShownStep)> = (self.passes.iter())
            .filter_map(|(frame, pass)| Some((*frame, pass.edits?.shows)))
            .collect();
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        let mut latest = None;
        let mut took = Vec::new();
        for (at, (frame, shows)) in shown.iter().enumerate() {
            let Some(dab) = shows
                .dabbed
                .filter(|dab| latest.is_none_or(|last| *dab > last))
            else {
                continue;
            };
            latest = Some(dab);
            if !(first.frame..last.frame).contains(frame) {
                continue;
            }
            // A scene that stands the stroke shows every dab of it.
            let drawn = shown[at..].iter().find(|(_, shows)| {
                shows.dab.is_some_and(|drawn| drawn >= dab)
                    || (shows.dabbed.is_none() && !shows.stroked)
            });
            took.push(drawn.map(|&(drawn, _)| self.took(*frame, drawn)));
        }
        DabTimes::of(took)
    }

    /// How long the frames from `act` to `then` took, both among them.
    fn took(&self, act: u32, then: u32) -> Seconds {
        let frames = act + TOLD_AFTER..=then + TOLD_AFTER;
        let within = (self.samples.iter()).filter(|sample| frames.contains(&sample.frame));
        Seconds(within.map(|sample| sample.dt_ms.0).sum::<f32>() / 1000.0)
    }

    fn arriving(&self, frame: u32) -> bool {
        self.arrivals
            .iter()
            .any(|&(since, stood)| (since..=stood).contains(&frame))
    }

    fn crossing(&self, frame: u32) -> bool {
        let mut crossings = self.crossings.iter();
        crossings.any(|&(since, until)| (since..=until).contains(&frame))
    }

    /// The slow frames the probe kept with their passes and the systems they waited on.
    pub fn note_slow(&mut self, slow: &[ProbeSlowFrame]) {
        for frame in slow {
            if !self.slow.iter().any(|kept| kept.frame == frame.frame) {
                self.slow.push(frame.clone());
            }
        }
    }

    /// The GPU's time by pass over the frames it came back for.
    pub fn note_timed(&mut self, timed: impl IntoIterator<Item = ProbeFramePasses>) {
        self.timed.extend(timed);
    }

    /// The editor's passes over its frames, as its frame log tells them.
    pub fn note_passes(&mut self, passes: impl IntoIterator<Item = (u32, DrawnPass)>) {
        self.passes.extend(passes);
    }

    /// What the program measured of itself over the window, as it stood at its end, its timeline
    /// from the stretch `since` on: those it noted while the window was measured.
    pub fn note_measures(&mut self, mut measures: ProbeMeasures, since: usize) {
        let stretches = &mut measures.timeline.stretches;
        stretches.drain(..since.min(stretches.len()));
        self.measures = Some(measures);
    }

    /// What the program measured of itself over the window, as the report keeps it: its longest
    /// systems and the labels the GPU holds the most under.
    pub fn measures(self) -> Option<ProbeMeasures> {
        let mut measures = self.measures?;
        measures.systems.truncate(SYSTEMS_KEPT);
        measures.gpu.truncate(GPU_LABELS_KEPT);
        Some(measures)
    }

    pub fn first_frame(&self) -> Option<u32> {
        self.samples.first().map(|sample| sample.frame)
    }

    /// The window without its first `frames` frames, which warm the scene up.
    pub fn after_warm_up(&self, frames: u32) -> Window {
        let Some(first) = self.first_frame() else {
            return Window::default();
        };
        let kept = self
            .samples
            .iter()
            .filter(|sample| sample.frame >= first + frames)
            .cloned()
            .collect();
        Window {
            samples: kept,
            slow: self.slow.clone(),
            timed: self.timed.clone(),
            passes: self.passes.clone(),
            arrivals: self.arrivals.clone(),
            crossings: self.crossings.clone(),
            measures: self.measures.clone(),
        }
    }

    fn interface(&self, first: u32, last: u32) -> Option<InterfaceTimes> {
        let passes: Vec<&DrawnPass> = self
            .passes
            .iter()
            .filter(|(frame, _)| (first..=last).contains(frame))
            .map(|(_, pass)| pass)
            .collect();
        let overlay_worst = passes
            .iter()
            .map(|pass| pass.overlay_ms.0)
            .reduce(f32::max)?;
        Some(InterfaceTimes {
            ui: median(passes.iter().map(|pass| pass.ui_ms))?,
            tree: median(passes.iter().map(|pass| pass.tree_ms))?,
            overlay: median(passes.iter().map(|pass| pass.overlay_ms))?,
            overlay_worst: Millis(overlay_worst),
        })
    }

    /// The window's frames measured against `criteria`, or nothing of an empty window.
    /// The window's frames measured against `criteria`, with `opening`, where the window is an
    /// opening, how long the program took from its start until the area stood.
    pub fn stats(&self, criteria: &Criteria, opening: Option<Seconds>) -> Option<FrameStats> {
        let arrivals: Vec<Seconds> = opening.into_iter().chain(self.arrival_times()).collect();
        if self.samples.is_empty() {
            // An opening whose every frame passed under the veil is judged by its time alone.
            return opening.map(|_| FrameStats::arrived(arrivals));
        }
        let mut times: Vec<f32> = self.samples.iter().map(|sample| sample.dt_ms.0).collect();
        times.sort_by(f32::total_cmp);
        let count = times.len();
        let lasted: f32 = times.iter().sum();
        let at = |share: f64| super::nearest_rank(&times, share);
        let low_count = (count / 100).max(1);
        let low_mean = times[count - low_count..].iter().sum::<f32>() / low_count as f32;
        let period = criteria.smooth.period();
        let (mut outside, mut slow, mut missing) = (0.0f32, 0.0f32, 0.0f32);
        for sample in &self.samples {
            if self.arriving(sample.frame) {
                continue;
            }
            outside += sample.dt_ms.0;
            if sample.dt_ms.0 > period.0 {
                slow += sample.dt_ms.0;
            }
            if sample.missing > 0 && !self.crossing(sample.frame) {
                missing += sample.dt_ms.0;
            }
        }
        let stalls = times
            .iter()
            .filter(|&&time| time > criteria.stall.0)
            .count();
        let first = self.samples.first().map_or(0, |sample| sample.frame);
        let last = self.samples.last().map_or(0, |sample| sample.frame);
        let slow_frames: Vec<&ProbeSlowFrame> = self
            .slow
            .iter()
            .filter(|frame| frame.frame >= first && frame.frame <= last)
            .collect();
        let mut stalled: Vec<ProbeSlowFrame> = slow_frames
            .iter()
            .filter(|frame| frame.dt_ms.0 > criteria.stall.0)
            .map(|&frame| frame.clone())
            .collect();
        stalled.sort_by_key(|frame| frame.frame);
        let worst = slow_frames
            .iter()
            .max_by(|a, b| a.dt_ms.0.total_cmp(&b.dt_ms.0))
            .map(|&frame| frame.clone());
        let in_window = |timed: &&ProbeFramePasses| timed.frame >= first && timed.frame <= last;
        let passes = pass_summaries(self.timed.iter().filter(in_window));
        let slow_numbers: BTreeSet<u32> = self
            .samples
            .iter()
            .filter(|sample| sample.dt_ms.0 > period.0)
            .map(|sample| sample.frame)
            .collect();
        let slow_passes = pass_summaries(
            self.timed
                .iter()
                .filter(in_window)
                .filter(|timed| slow_numbers.contains(&timed.frame)),
        );
        let slow_systems = system_summaries(
            slow_frames
                .iter()
                .copied()
                .filter(|frame| frame.dt_ms.0 > period.0),
        );
        let took: BTreeMap<u32, Millis> = (self.samples.iter())
            .map(|sample| (sample.frame, sample.dt_ms))
            .collect();
        let trace = (self.samples.iter())
            .filter_map(|sample| Some((sample, *took.get(&(sample.frame + TOLD_AFTER))?)))
            .map(|(sample, ms)| FrameTrace {
                frame: sample.frame,
                ms,
                cpu_main: sample.cpu_main_ms,
                cpu_render: sample.cpu_render_ms,
                gpu: sample.gpu_ms,
                props_drawn: sample.props_drawn,
                missing: sample.missing,
                missing_parts: sample.missing_parts,
                upload_bytes: sample.upload_bytes,
            })
            .collect();
        Some(FrameStats {
            trace,
            frames: count as u32,
            seconds: f64::from(lasted) / 1000.0,
            mean: Fps(count as f64 / f64::from(lasted.max(f32::EPSILON)) * 1000.0),
            p50: Millis(at(0.5)),
            p95: Millis(at(0.95)),
            p99: Millis(at(0.99)),
            p999: Millis(at(0.999)),
            low: Fps::of(Millis(low_mean)),
            worst: Millis(times[count - 1]),
            slow_share: f64::from(slow) / f64::from(outside.max(f32::EPSILON)),
            missing: Seconds(missing / 1000.0),
            stalls: stalls as u32,
            slowest_arrival: arrivals.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)),
            arrivals,
            arrival_parts: self.arrival_parts(),
            edits: self.edit_times(),
            dabs: self.dab_times(),
            missing_frames: self
                .samples
                .iter()
                .filter(|sample| sample.missing > 0)
                .filter(|sample| !self.arriving(sample.frame) && !self.crossing(sample.frame))
                .count() as u32,
            stale_frames: self
                .samples
                .iter()
                .filter(|sample| sample.stale > 0)
                .count() as u32,
            cpu_main: median(self.samples.iter().map(|sample| sample.cpu_main_ms)),
            cpu_render: median(
                self.samples
                    .iter()
                    .filter_map(|sample| sample.cpu_render_ms),
            ),
            gpu: median(self.samples.iter().filter_map(|sample| sample.gpu_ms)),
            draws: median_u32(self.samples.iter().map(|sample| sample.draws)),
            instances: median_u32(self.samples.iter().map(|sample| sample.instances)),
            props_drawn: median_u32(self.samples.iter().filter_map(|sample| sample.props_drawn)),
            props_cast: median_u32(self.samples.iter().filter_map(|sample| sample.props_cast)),
            upload_bytes: median_u64(self.samples.iter().map(|sample| sample.upload_bytes.0))
                .map(Bytes),
            vfx_writes: median_u32(self.samples.iter().map(|sample| sample.vfx_writes)),
            posed: median_u32(self.samples.iter().map(|sample| sample.posed)),
            plans: Some(self.samples.iter().map(|sample| sample.plans).sum()),
            interface: self.interface(first, last),
            worst_frame: worst,
            stalled_frames: stalled,
            passes,
            slow_passes,
            slow_systems,
        })
    }
}

/// What a window of frames measured, as the report reads it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FrameStats {
    pub frames: u32,
    pub seconds: f64,
    pub mean: Fps,
    pub p50: Millis,
    pub p95: Millis,
    pub p99: Millis,
    pub p999: Millis,
    /// The mean frame rate of the slowest hundredth of the frames.
    pub low: Fps,
    pub worst: Millis,
    /// The share of the time outside arrivals that passed in frames slower than the criteria's
    /// smooth rate.
    pub slow_share: f64,
    /// Frames slower than the stall the criteria allow.
    pub stalls: u32,
    /// How long the area took to stand after each move of the view to a new place, the opening's
    /// from the program's start.
    pub arrivals: Vec<Seconds>,
    pub slowest_arrival: Option<Seconds>,
    /// How long into each of the view's moves to a new place each part of the scenery there was
    /// missing.
    #[serde(default)]
    pub arrival_parts: Vec<ArrivalParts>,
    /// How long each edit made in the editor took to be seen and to settle, in order.
    #[serde(default)]
    pub edits: Vec<EditTimes>,
    /// How long the dabs of its brushes took to be drawn: none where none was made.
    #[serde(default)]
    pub dabs: Option<DabTimes>,
    /// Frames outside arrivals that showed anything the view takes in missing, and how long they
    /// showed it for.
    pub missing_frames: u32,
    pub missing: Seconds,
    /// Frames that showed anything the view takes in as it stood before an edit.
    pub stale_frames: u32,
    pub cpu_main: Option<Millis>,
    pub cpu_render: Option<Millis>,
    pub gpu: Option<Millis>,
    pub draws: Option<u32>,
    pub instances: Option<u32>,
    /// The prop instances the GPU drew a frame, where its views culled any.
    pub props_drawn: Option<u32>,
    /// The prop instances the GPU drew a frame into its light views, where they culled any.
    #[serde(default)]
    pub props_cast: Option<u32>,
    /// What a frame commonly sent the GPU, and how many vfx materials it painted anew and bodies it
    /// posed: the work it did for what changed on screen.
    pub upload_bytes: Option<Bytes>,
    pub vfx_writes: Option<u32>,
    pub posed: Option<u32>,
    /// How many times the scenery planned anew over the window, where the report counted it.
    pub plans: Option<u32>,
    /// How long the editor took over its interface on the window's frames, where it told.
    pub interface: Option<InterfaceTimes>,
    /// The slowest of the window's slow frames, with the GPU's passes and the systems it waited
    /// on.
    pub worst_frame: Option<ProbeSlowFrame>,
    /// Every frame of the window slower than the stall the criteria allow, in order, each with
    /// the GPU's passes and the systems it waited on, as far as the probe kept them.
    pub stalled_frames: Vec<ProbeSlowFrame>,
    /// The GPU's passes over the window's frames, the costliest first: each pass's median and
    /// longest time, and how many of the frames timed it.
    pub passes: Vec<PassSummary>,
    /// The GPU's passes over the window's frames slower than the floor's period alone, as
    /// `passes` summarises them: set beside `passes`, what makes the slow frames slow.
    pub slow_passes: Vec<PassSummary>,
    /// The systems the window's slow frames waited on, as far as the probe kept them, those the
    /// slow frames waited on longest in all first: what makes the slow frames slow on the CPU.
    pub slow_systems: Vec<SystemSummary>,
    /// Every frame of the window in order, for the course of a scenario's frame times: where its
    /// slow frames fall, and what the main world, the render world and the GPU took on each.
    pub trace: Vec<FrameTrace>,
}

impl FrameStats {
    /// A window with no frames, of the view's arrivals alone.
    fn arrived(arrivals: Vec<Seconds>) -> FrameStats {
        FrameStats {
            frames: 0,
            seconds: 0.0,
            mean: Fps(0.0),
            p50: Millis(0.0),
            p95: Millis(0.0),
            p99: Millis(0.0),
            p999: Millis(0.0),
            low: Fps(0.0),
            worst: Millis(0.0),
            slow_share: 0.0,
            stalls: 0,
            slowest_arrival: arrivals.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)),
            arrivals,
            arrival_parts: Vec::new(),
            edits: Vec::new(),
            dabs: None,
            missing_frames: 0,
            missing: Seconds(0.0),
            stale_frames: 0,
            cpu_main: None,
            cpu_render: None,
            gpu: None,
            draws: None,
            instances: None,
            props_drawn: None,
            props_cast: None,
            upload_bytes: None,
            vfx_writes: None,
            posed: None,
            plans: None,
            interface: None,
            worst_frame: None,
            stalled_frames: Vec::new(),
            passes: Vec::new(),
            slow_passes: Vec::new(),
            slow_systems: Vec::new(),
            trace: Vec::new(),
        }
    }
}

/// How long into an arrival each part of the scenery the view takes in was last missing: nothing for
/// one that stood throughout.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq)]
pub struct ArrivalParts {
    pub ground: Seconds,
    pub props: Seconds,
    pub copies: Seconds,
    pub far: Seconds,
    pub canopy: Seconds,
    pub grass: Seconds,
    pub drawn: Seconds,
}

impl ArrivalParts {
    fn named(&mut self) -> [(&'static str, &mut Seconds); 7] {
        [
            ("ground", &mut self.ground),
            ("props", &mut self.props),
            ("copies", &mut self.copies),
            ("far", &mut self.far),
            ("canopy", &mut self.canopy),
            ("grass", &mut self.grass),
            ("drawn", &mut self.drawn),
        ]
    }

    fn missing_at(&mut self, missing: &MissingParts, at: Seconds) {
        let MissingParts {
            ground,
            props,
            copies,
            far,
            canopy,
            grass,
            drawn,
        } = *missing;
        let counts = [ground, props, copies, far, canopy, grass, drawn];
        for ((_, last), count) in self.named().into_iter().zip(counts) {
            if count > 0 {
                *last = at;
            }
        }
    }

    /// How long each of `arrivals` took, and each part of them, as lines of the log read them.
    pub fn summary(arrivals: &[ArrivalParts], took: &[Seconds]) -> Option<String> {
        let line = |name: &str, times: &mut dyn Iterator<Item = Seconds>| {
            let times: Vec<String> = times.map(|time| format!("{:>5.2}", time.0)).collect();
            format!("{name:<7}{} s", times.join(" "))
        };
        let mut lines = vec![line("stood", &mut took.iter().copied())];
        for (nth, (name, _)) in (arrivals.first().copied()?.named().into_iter()).enumerate() {
            let mut times = arrivals.iter().map(|parts| *{ *parts }.named()[nth].1);
            if times.clone().any(|time| time.0 > 0.0) {
                lines.push(line(name, &mut times));
            }
        }
        Some(format!(
            "arrivals, each after the last:\n    {}",
            lines.join("\n    ")
        ))
    }
}

/// A system over the slow frames of a window: its median and longest time over those that named
/// it among what they waited on, and how many did.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct SystemSummary {
    pub name: String,
    pub median: Millis,
    pub worst: Millis,
    pub frames: u32,
}

/// A pass of the GPU over a window's frames: its median and longest time, and how many of the
/// frames timed it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct PassSummary {
    pub name: String,
    pub median: Millis,
    pub worst: Millis,
    pub frames: u32,
}

/// How long the editor took over its interface, frame by frame: the median of the whole
/// interface, of its trees and of the stage's overlays, and the slowest overlays of any frame.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct InterfaceTimes {
    pub ui: Millis,
    pub tree: Millis,
    pub overlay: Millis,
    pub overlay_worst: Millis,
}

/// How long an edit took from the act: until the view showed the thing edited, and until all that
/// follows from it stood, was drawn and was judged. None of what never came.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct EditTimes {
    /// The frame of the act.
    pub act: u32,
    pub seen: Option<Seconds>,
    pub settled: Option<Seconds>,
    /// Whether another act came before all that follows from it had settled: the wait for that is
    /// then the later act's.
    pub overtaken: bool,
    /// What each kind of part of the areas in sight took to follow it, with whatever acts they
    /// followed along with it.
    #[serde(default)]
    pub work: BTreeMap<String, KindWork>,
}

impl EditTimes {
    /// The longest of `times`: none where one never came, or there are none.
    fn slowest(times: impl Iterator<Item = Option<Seconds>>) -> Option<Seconds> {
        let all: Option<Vec<Seconds>> = times.collect();
        all?.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// What `edits` fall short of, each said in a line.
    fn failures(edits: &[EditTimes]) -> Vec<String> {
        if edits.is_empty() {
            return Vec::new();
        }
        let mut broken = Vec::new();
        let (seen, settled) = EditTimes::both(edits);
        match seen {
            None => broken.push("an edit was never seen".to_owned()),
            Some(seen) if f64::from(seen.0) * 1000.0 > gates::EDIT_SEEN.most() => {
                broken.push(format!(
                    "an edit took {:.0} ms to be seen (at most {:.0})",
                    seen.0 * 1000.0,
                    gates::EDIT_SEEN.most()
                ));
            }
            Some(_) => {}
        }
        match settled {
            None => broken.push("an edit never settled".to_owned()),
            Some(settled) if f64::from(settled.0) > gates::EDIT_SETTLED.most() => {
                broken.push(format!(
                    "an edit took {:.2} s to settle (at most {:.2})",
                    settled.0,
                    gates::EDIT_SETTLED.most()
                ));
            }
            Some(_) => {}
        }
        broken
    }

    /// The longest any of `edits` took to be seen, and any no other act came after to settle.
    fn both(edits: &[EditTimes]) -> (Option<Seconds>, Option<Seconds>) {
        (
            EditTimes::slowest(edits.iter().map(|edit| edit.seen)),
            EditTimes::slowest(
                (edits.iter().filter(|edit| !edit.overtaken)).map(|edit| edit.settled),
            ),
        )
    }

    /// The kind of part an edit of `edits` had most made again of, and what it took it.
    fn most_made(edits: &[EditTimes]) -> Option<(&str, KindWork)> {
        (edits.iter().flat_map(|edit| &edit.work))
            .map(|(kind, work)| (kind.as_str(), *work))
            .max_by_key(|(_, work)| work.made)
            .filter(|(_, work)| work.made > 0)
    }

    /// `edits` as a line of the log reads them: none where nothing was edited.
    pub fn summary(edits: &[EditTimes]) -> Option<String> {
        if edits.is_empty() {
            return None;
        }
        let said = |time: Option<Seconds>| {
            time.map_or("never".to_owned(), |time| {
                format!("{:.0} ms", time.0 * 1000.0)
            })
        };
        let (seen, settled) = EditTimes::both(edits);
        let made = EditTimes::most_made(edits).map_or(String::new(), |(kind, work)| {
            format!(
                ", the most made again {} of {} ({kind})",
                work.made, work.nodes
            )
        });
        Some(format!(
            "{} edits, the slowest seen in {} and settled in {}{made}",
            edits.len(),
            said(seen),
            said(settled)
        ))
    }
}

/// How long the dabs of a brush took, each from the frame the hand made it on until the view drew
/// the ground with it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
pub struct DabTimes {
    pub dabs: u32,
    pub median: Seconds,
    pub p95: Seconds,
    /// None where one was never drawn.
    pub slowest: Option<Seconds>,
}

impl DabTimes {
    fn of(took: Vec<Option<Seconds>>) -> Option<DabTimes> {
        let mut times: Vec<f32> = took.iter().flatten().map(|time| time.0).collect();
        times.sort_by(f32::total_cmp);
        let longest = Seconds(*times.last()?);
        Some(DabTimes {
            dabs: took.len() as u32,
            median: Seconds(super::nearest_rank(&times, 0.5)),
            p95: Seconds(super::nearest_rank(&times, 0.95)),
            slowest: took.iter().all(Option::is_some).then_some(longest),
        })
    }

    fn failure(&self) -> Option<String> {
        let most = gates::EDIT_SEEN.most();
        match self.slowest {
            None => Some("a dab of a brush was never drawn".to_owned()),
            Some(slowest) => (f64::from(slowest.0) * 1000.0 > most).then(|| {
                format!(
                    "a dab of a brush took {:.0} ms to be drawn (at most {most:.0})",
                    slowest.0 * 1000.0
                )
            }),
        }
    }

    /// The times as a line of the log reads them.
    pub fn summary(&self) -> String {
        let ms = |time: Seconds| format!("{:.0} ms", time.0 * 1000.0);
        format!(
            "{} dabs, each drawn in {}, {} at the 95th percentile and {} at the slowest",
            self.dabs,
            ms(self.median),
            ms(self.p95),
            self.slowest.map_or("never".to_owned(), ms)
        )
    }
}

impl FrameStats {
    /// The mean, the 1% low and the slowest frame, as a line of the log reads them.
    pub fn summary(&self) -> String {
        format!(
            "mean {:>5.0}  1% low {:>5.0} fps  p99 {:>5.1}  worst {:>6.1} ms  {} frames",
            self.mean.0, self.low.0, self.p99.0, self.worst.0, self.frames
        )
    }
}

fn median(values: impl Iterator<Item = Millis>) -> Option<Millis> {
    let mut values: Vec<f32> = values.map(|value| value.0).collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f32::total_cmp);
    Some(Millis(values[values.len() / 2]))
}

fn median_u32(values: impl Iterator<Item = u32>) -> Option<u32> {
    median_u64(values.map(u64::from)).map(|value| value as u32)
}

fn median_u64(values: impl Iterator<Item = u64>) -> Option<u64> {
    let mut values: Vec<u64> = values.collect();
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    Some(values[values.len() / 2])
}

/// A frame of a scenario's window: how long it took, and how long the main world, the render world
/// and the GPU each took on it, where known.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FrameTrace {
    pub frame: u32,
    pub ms: Millis,
    pub cpu_main: Millis,
    pub cpu_render: Option<Millis>,
    pub gpu: Option<Millis>,
    pub props_drawn: Option<u32>,
    /// What the view took in that stood coarser than wanted, or not yet.
    pub missing: u32,
    pub missing_parts: MissingParts,
    /// What the frame wrote to the GPU for the world.
    pub upload_bytes: Bytes,
}

/// Each pass of the GPU over `frames`, the costliest first.
fn system_summaries<'a>(frames: impl Iterator<Item = &'a ProbeSlowFrame>) -> Vec<SystemSummary> {
    let mut by_system: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
    for frame in frames {
        for system in &frame.systems {
            by_system
                .entry(system.name.as_str())
                .or_default()
                .push(system.ms.0);
        }
    }
    let mut systems: Vec<(f32, SystemSummary)> = by_system
        .into_iter()
        .map(|(name, mut times)| {
            times.sort_by(f32::total_cmp);
            let summary = SystemSummary {
                name: name.to_owned(),
                median: Millis(times[times.len() / 2]),
                worst: Millis(times[times.len() - 1]),
                frames: times.len() as u32,
            };
            (times.iter().sum(), summary)
        })
        .collect();
    systems.sort_by(|a, b| b.0.total_cmp(&a.0));
    systems.into_iter().map(|(_, summary)| summary).collect()
}

fn pass_summaries<'a>(frames: impl Iterator<Item = &'a ProbeFramePasses>) -> Vec<PassSummary> {
    let mut by_pass: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
    for frame in frames {
        for pass in &frame.passes {
            by_pass
                .entry(pass.name.as_str())
                .or_default()
                .push(pass.gpu_ms.0);
        }
    }
    let mut passes: Vec<PassSummary> = by_pass
        .into_iter()
        .map(|(name, mut times)| {
            times.sort_by(f32::total_cmp);
            PassSummary {
                name: name.to_owned(),
                median: Millis(times[times.len() / 2]),
                worst: Millis(times[times.len() - 1]),
                frames: times.len() as u32,
            }
        })
        .collect();
    passes.sort_by(|a, b| b.median.0.total_cmp(&a.median.0));
    passes
}
