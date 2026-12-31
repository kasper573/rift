//! Plays the editor's scenarios on the editor as a designer works it: opened on the game with an
//! area on view, every input sent through the X server and confirmed through
//! the editor's probe before the next, its targets found in what the probe reports of the trees,
//! the stage and the interface. The frames come from the editor's own clock, read from the probe's
//! ring every few seconds, so the pace of the input only paces the script.

use std::fs::File;
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use editor::app::{DrawnPass, FrameRecord};
use editor::scenes::SceneStep;
use editor::user::{EditorSettings, UserFolder};
use editor::views::area::camera::OrbitCamera;
use engine::core::content::Content;
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Bytes, Meters, Millis, Seconds, WindowPx};
use engine::systems::GameSettings;
use engine::systems::input::map::KeyModifiers;
use engine::systems::launch::ProbeDriver;
use engine::systems::probe::{
    EditorFrameQuestion, EditorSaved, EditorScenery, EditorSnapshot, EditorStage,
    EditorStageGlance, EditorTrees, ProbeFrames, ProbeGlance, ProbeInputSeen, ProbeMeasures,
    ProbeUiElement,
};
use serde::de::DeserializeOwned;
use tempfile::TempDir;

use super::desktop::BenchDesktop;
use super::driver::Held;
use super::frames::{Class, Criteria, Window};
use super::gates;
use super::hands::{self, BUDGET, Driven, FAST_FRAMES, Failure};
use super::report::BenchReport;
use super::scenario::{Scenario, Target};
use super::scenarios::ScenarioSlots;
use super::scenarios::editor::{EditorScenario, OPENING};
use super::{BenchArgs, failure_text, median_run, print_result, report_of, result_of};
use crate::binaries::{self, EDITOR};
use crate::render::VideoPreset;
use crate::server::{LOCALHOST, resident};

/// Every editor scenario whose name `args` asks for, at each of `videos`, on an editor of its own
/// per preset, started over when one dies: the overviews on the area of the home place `slots`
/// name, the spin from the view they name, the rest on the area the game starts in. The opening is
/// measured on every editor started for it, as it is what starting one does.
pub fn run(
    game: &Path,
    content: &Content,
    slots: &ScenarioSlots,
    args: &BenchArgs,
    videos: &[VideoPreset],
    steps: &Path,
    report: &mut Option<BenchReport>,
) -> Result<(), String> {
    let wanted = |name: &str| {
        args.scenario
            .as_deref()
            .is_none_or(|only| super::named_by(only, name))
    };
    let scenarios: Vec<EditorScenario> = super::scenarios::editor::catalogue(content)
        .into_iter()
        .filter(|scenario| wanted(scenario.name))
        .collect();
    let home = slots.home.ok_or("the scenarios have no home place")?;
    let spin = slots
        .spin
        .ok_or("the scenarios have no view to spin from")?;
    let spun = SceneStep::Camera {
        at: Some(spin.at.at),
        distance: spin.distance,
        yaw: Some(spin.yaw),
        pitch: Some(spin.pitch),
    };
    let elsewhere: Vec<Elsewhere> = [
        (
            home.area,
            vec![],
            super::scenarios::editor::overview_catalogue(),
        ),
        (
            spin.at.area,
            vec![spun],
            super::scenarios::editor::spin_catalogue(),
        ),
    ]
    .into_iter()
    .map(|(area, then, scenarios)| Elsewhere {
        area: area.path(content).to_owned(),
        then,
        scenarios: (scenarios.into_iter())
            .filter(|scenario| wanted(scenario.name))
            .collect(),
    })
    .filter(|elsewhere| !elsewhere.scenarios.is_empty())
    .collect();
    let opening = wanted(OPENING);
    let saving = wanted(SAVE) && !args.smoke;
    if scenarios.is_empty() && elsewhere.is_empty() && !opening && !saving {
        println!("[editor-bench] no scenario to run");
        return Ok(());
    }
    let spawn = content.built::<GameSettings>().start;
    let area = spawn.area.path(content).to_owned();
    let worked = worked_round(spawn.at);
    let start = |video| EditorDriver::start(game, &area, &worked, video, steps, args.systems);
    let editing = opening || !scenarios.is_empty() || !elsewhere.is_empty();
    for &video in videos.iter().filter(|_| editing) {
        let mut openings = Vec::new();
        let mut driver = None;
        for _ in 0..if opening { args.repeat.max(1) } else { 1 } {
            drop(driver.take());
            let mut started = start(video).map_err(|failure| failure_text(&failure))?;
            let opened = started.opened();
            openings.push(result_of(
                OPENING,
                Target::Editor,
                Class::Busy,
                video,
                &Criteria {
                    stalls: gates::EDITOR_OPENING_STALLS,
                    freeze: Millis(f32::MAX),
                    ..Criteria::opening(video, Target::Editor, gates::EDITOR_OPENING)
                },
                opened.map(|(window, opening)| (window, Some(opening))),
                args.smoke,
            ));
            driver = Some(started);
        }
        let mut driver = driver.expect("an editor started");
        let report = report_of(
            report,
            driver.adapter().map_err(|failure| failure_text(&failure))?,
            driver.screen().map_err(|failure| failure_text(&failure))?,
            game,
            args,
        )?;
        if opening {
            let result = median_run(openings);
            print_result(&result);
            report.add(result);
        }
        let mut peak = driver.memory().unwrap_or_default();
        play(
            &mut driver,
            &scenarios,
            video,
            args,
            report,
            &start,
            &mut peak,
        )?;
        for Elsewhere {
            area,
            then,
            scenarios,
        } in &elsewhere
        {
            let start = |video| EditorDriver::start(game, area, then, video, steps, args.systems);
            driver.end();
            driver = start(video).map_err(|failure| failure_text(&failure))?;
            driver.opened().map_err(|failure| failure_text(&failure))?;
            play(
                &mut driver,
                scenarios,
                video,
                args,
                report,
                &start,
                &mut peak,
            )?;
        }
        let preset = |gate: gates::Gate, held: Bytes| {
            gate.judge_named(
                format!("{} ({})", gate.name, video.name()),
                held.megabytes(),
            )
        };
        report.gate(preset(gates::editor_memory(video), peak.client));
        report.gate(preset(gates::editor_gpu_memory(video), peak.gpu));
    }
    if saving {
        save(game, content, &area, &worked, steps, args, report)?;
    }
    Ok(())
}

/// Scenarios of an area of their own, and what is done as it opens before they are played.
struct Elsewhere {
    area: String,
    then: Vec<SceneStep>,
    scenarios: Vec<EditorScenario>,
}

/// How much ground round where the game starts the stage frames as the editor opens for the
/// scenarios: the neighbourhood a designer works over at once.
const WORKED_ACROSS: Meters = Meters(10_000.0);

/// The view the scenarios open on: the ground round `start`, [`WORKED_ACROSS`] of it in frame.
fn worked_round(start: Pos<Meters>) -> Vec<SceneStep> {
    let half = WORKED_ACROSS.0 / 2.0;
    let around = Rect::new(
        Pos::new(start.x - half, start.y - half),
        Size::new(WORKED_ACROSS.0, WORKED_ACROSS.0),
    );
    vec![SceneStep::Camera {
        at: Some(start),
        distance: OrbitCamera::framing_distance(around),
        yaw: None,
        pitch: None,
    }]
}

/// What the save of an edit is timed by.
const SAVE: &str = "editor-save";
/// The scenario whose edit the save writes.
const SAVED_EDIT: &str = "editor-place";

/// Gates how long an edit takes to be on disk once it is made: the edits of [`SAVED_EDIT`] made in
/// an editor opened on `area` of `game` and stood as `worked` has it, the last of them timed.
fn save(
    game: &Path,
    content: &Content,
    area: &str,
    worked: &[SceneStep],
    steps: &Path,
    args: &BenchArgs,
    report: &mut Option<BenchReport>,
) -> Result<(), String> {
    let edit = super::scenarios::editor::catalogue(content)
        .into_iter()
        .find(|scenario| scenario.name == SAVED_EDIT)
        .ok_or_else(|| format!("no {SAVED_EDIT} scenario to save the edit of"))?;
    let mut driver = EditorDriver::start(game, area, worked, VideoPreset::Lowest, steps, false)
        .map_err(|failure| failure_text(&failure))?;
    let saved = (|| {
        driver.opened()?;
        (edit.setup)(&mut driver)?;
        (edit.script)(&mut driver)?;
        let made = Instant::now();
        hands::wait_for(&mut driver, "the edit to be saved", BUDGET, |snapshot| {
            let bar = snapshot.top_bar.as_ref()?;
            (bar.saved == EditorSaved::Saved && !snapshot.busy).then_some(())
        })?;
        Ok(Seconds(made.elapsed().as_secs_f32()))
    })();
    let report = report_of(
        report,
        driver.adapter().map_err(|failure| failure_text(&failure))?,
        driver.screen().map_err(|failure| failure_text(&failure))?,
        game,
        args,
    )?;
    driver.end();
    let saved = saved.map_err(|failure: Failure| failure_text(&failure))?;
    report.gate(gates::EDITOR_SAVE.judge(f64::from(saved.0)));
    Ok(())
}

/// Plays each of `scenarios` as many times as `args` asks, every run on an editor of its own as
/// `start` opens it, so no run starts where another left the editor: `driver`, freshly opened,
/// takes the first. What every editor held at its most is kept in `peak`.
fn play(
    driver: &mut EditorDriver,
    scenarios: &[EditorScenario],
    video: VideoPreset,
    args: &BenchArgs,
    report: &mut BenchReport,
    start: &dyn Fn(VideoPreset) -> Result<EditorDriver, Failure>,
    peak: &mut Held,
) -> Result<(), String> {
    let mut fresh = true;
    for scenario in scenarios {
        let criteria = Criteria::of(scenario.class, video, Target::Editor);
        let mut runs = Vec::new();
        for run in 0..args.repeat.max(1) {
            if !fresh {
                driver.end();
                *driver = start(video).map_err(|failure| failure_text(&failure))?;
                driver.opened().map_err(|failure| failure_text(&failure))?;
            }
            fresh = false;
            let began = Instant::now();
            let measured = driver.measure(scenario);
            runs.push(result_of(
                scenario.name,
                Target::Editor,
                scenario.class,
                video,
                &criteria,
                measured.map(|window| (window, None)),
                args.smoke,
            ));
            println!(
                "[editor-bench] {:<8} {:<24} run {} of {} in {:.0} s",
                video.name(),
                scenario.name,
                run + 1,
                args.repeat.max(1),
                began.elapsed().as_secs_f64()
            );
            if let Ok(held) = driver.memory() {
                peak.client = peak.client.max(held.client);
                peak.gpu = peak.gpu.max(held.gpu);
            }
        }
        let result = median_run(runs);
        print_result(&result);
        report.add(result);
    }
    Ok(())
}

/// An editor on a copy of the game, played through its window.
pub struct EditorDriver {
    editor: Child,
    probe: ProbeDriver,
    desktop: BenchDesktop,
    folder: TempDir,
    seen: ProbeInputSeen,
    cursor: Option<Pos<WindowPx>>,
    last_click: Option<Pos<WindowPx>>,
    frame: u32,
    measuring: Option<Measuring>,
    steps: File,
    launched: Instant,
    /// Whether the editor times every run of its systems through what is measured.
    systems: bool,
}

impl EditorDriver {
    /// The editor opened on a copy of `game` of its own, as it writes every edit to the folder it
    /// is on: the game stays as it was, and no editor finds what another did to it. It shows `area`
    /// with `then` played after, as `video` asks, on a desktop of its own, every step it is put
    /// through noted in the log at `steps`.
    /// Its frames count from its first, for [`EditorDriver::opened`]. It times every run of its
    /// systems through what is measured where `systems` asks, which costs the frames measured.
    pub fn start(
        game: &Path,
        area: &str,
        then: &[SceneStep],
        video: VideoPreset,
        steps: &Path,
        systems: bool,
    ) -> Result<EditorDriver, Failure> {
        let folder = tempfile::tempdir().expect("a folder for the editor's game, settings and log");
        let copy = folder.path().join(GAME_COPY);
        super::load::copy_folder(game, &copy).map_err(Failure::Harness)?;
        let user = folder.path().join("user");
        UserFolder::at(user.clone()).save_settings(&EditorSettings {
            video: video.preferences(),
            ..EditorSettings::default()
        });
        let desktop = BenchDesktop::open(folder.path());
        let listener = TcpListener::bind((LOCALHOST, 0)).expect("a probe port");
        let log = File::create(folder.path().join(EDITOR_LOG)).expect("an editor log");
        let launched = Instant::now();
        let mut editor = Command::new(binaries::beside(EDITOR))
            .arg(&copy)
            .arg("--scene")
            .arg(
                serde_json::to_string(
                    &[vec![SceneStep::Area(area.to_owned())], then.to_vec()].concat(),
                )
                .expect("a serializable scene"),
            )
            .arg("--user-folder")
            .arg(&user)
            .arg("--frame-log")
            .arg(folder.path().join(FRAME_LOG))
            .arg("--probe")
            .arg(
                listener
                    .local_addr()
                    .expect("a bound probe port")
                    .to_string(),
            )
            .envs(desktop.env())
            .stdout(log.try_clone().expect("a second handle on the editor log"))
            .stderr(log)
            .spawn()
            .map_err(|error| Failure::Crashed(format!("the editor doesn't run: {error}")))?;
        let probe = match ProbeDriver::accept(&listener, &mut editor, LONG) {
            Ok(probe) => probe,
            Err(problem) => {
                let _ = editor.kill();
                let _ = editor.wait();
                return Err(Failure::Crashed(format!(
                    "{problem}; its log is {}",
                    folder.path().join(EDITOR_LOG).display()
                )));
            }
        };
        desktop.seat(editor.id());
        let steps = File::options()
            .append(true)
            .create(true)
            .open(steps)
            .map_err(|error| Failure::Harness(format!("{}: {error}", steps.display())))?;
        let mut driver = EditorDriver {
            editor,
            probe,
            desktop,
            folder,
            seen: ProbeInputSeen::default(),
            cursor: None,
            last_click: None,
            frame: 0,
            measuring: Some(Measuring::since(0)),
            steps,
            launched,
            systems,
        };
        if systems {
            driver.measures(true)?;
        }
        Ok(driver)
    }

    /// What the editor measured of itself since it was last asked, every run of its systems
    /// timed from now on where `systems` asks.
    fn measures(&mut self, systems: bool) -> Result<ProbeMeasures, Failure> {
        self.ask(&EditorFrameQuestion::Measures { systems })
    }

    /// The frames from the editor's first until the area it opened on stands whole in view, and
    /// how long the editor took from its start until then.
    pub fn opened(&mut self) -> Result<(Window, Seconds), Failure> {
        self.note(&format!("=== {OPENING}"));
        let outcome = hands::wait_for(self, "the area to stand in view", LONG, |snapshot| {
            (snapshot.stage.is_some() && snapshot.scenery == EditorScenery::Stood && !snapshot.busy)
                .then_some(())
        });
        let opening = Seconds(self.launched.elapsed().as_secs_f32());
        let measured = self.read_frames(true);
        let mut measuring = self.measuring.take().expect("measuring the opening");
        outcome?;
        measured?;
        measuring.window.note_measures(self.measures(false)?, 0);
        Ok((measuring.window, opening))
    }

    /// Sets `scenario` up once the editor is idle and plays its script, measuring the script's
    /// frames. What the scenario leaves behind stays: each is played on an editor of its own.
    pub fn measure(&mut self, scenario: &EditorScenario) -> Result<Window, Failure> {
        let before = hands::wait_for(self, "the editor to be idle", LONG, |snapshot| {
            (!snapshot.checking && !snapshot.busy).then(|| snapshot.clone())
        })?;
        let stands = before.stage.as_ref().map_or_else(
            || "no stage".to_owned(),
            |stage| {
                format!(
                    "the stage at {:.1}, {:.1} from {:.1} m, {} marks",
                    stage.target.x,
                    stage.target.y,
                    stage.distance.0,
                    stage.marks.len()
                )
            },
        );
        self.note(&format!("=== {}: {stands}", scenario.name));
        let played = (scenario.setup)(self).and_then(|()| {
            let noted = self.measures(self.systems)?.timeline.stretches.len();
            let start = self.snapshot()?.frame;
            self.measuring = Some(Measuring::since(start));
            let began = Instant::now();
            let outcome = loop {
                if let Err(failure) = (scenario.script)(self) {
                    break Err(failure);
                }
                if let Err(failure) = self.read_frames(true) {
                    break Err(failure);
                }
                if began.elapsed().as_secs_f32() >= Scenario::LEAST.0 {
                    break Ok(());
                }
            };
            let outcome = outcome.and_then(|()| self.edits_settled(start));
            let mut measuring = self.measuring.take().expect("measuring");
            measuring.window.note_passes(self.logged_passes());
            outcome?;
            let mut window = measuring.window.after_warm_up(Scenario::WARM_UP);
            window.note_measures(self.measures(false)?, noted);
            Ok(window)
        });
        played.map_err(|failure| self.told(failure))
    }

    /// Waits until nothing is left to follow from the edits made since frame `start`, so the last
    /// is timed whole.
    fn edits_settled(&mut self, start: u32) -> Result<(), Failure> {
        let since = Instant::now();
        let asked = self.snapshot()?.frame;
        loop {
            let mut edits = (self.logged_passes().into_iter())
                .filter(|(frame, _)| *frame >= start)
                .map(|(frame, pass)| (frame, pass.edits));
            let first = edits.next().and_then(|(_, first)| first);
            let last = edits.next_back();
            if let Some((frame, last)) = last
                && frame >= asked
            {
                let edited = last.map(|last| last.made) != first.map(|first| first.made);
                if !edited || last.is_none_or(|last| last.settled) {
                    return self.read_frames(true);
                }
            }
            if since.elapsed() >= LONG {
                return Err(Failure::Harness(
                    "gave up waiting for the last edit to settle".to_owned(),
                ));
            }
            std::thread::sleep(LOOKS_EVERY);
            self.read_frames(false)?;
        }
    }

    /// `failure` with what the editor last said, when the scenario found the editor not doing
    /// what it asked: the editor says why it refuses an edit.
    fn told(&self, failure: Failure) -> Failure {
        match failure {
            Failure::Harness(said) => {
                Failure::Harness(format!("{said}; its log ends:\n{}", self.log_tail()))
            }
            crashed => crashed,
        }
    }

    /// What the editor drew over each frame it has logged so far.
    fn logged_passes(&self) -> Vec<(u32, DrawnPass)> {
        let log = std::fs::read_to_string(self.folder.path().join(FRAME_LOG)).unwrap_or_default();
        log.lines()
            .filter_map(|line| serde_json::from_str::<FrameRecord>(line).ok())
            .map(|record| (record.sample.frame, record.pass))
            .collect()
    }

    /// What the editor holds in memory and on the GPU.
    pub fn memory(&mut self) -> Result<Held, Failure> {
        Ok(Held {
            client: resident(self.editor.id()),
            gpu: self.snapshot()?.gpu_memory,
        })
    }

    pub fn adapter(&mut self) -> Result<String, Failure> {
        Ok(self.snapshot()?.adapter.unwrap_or_default())
    }

    pub fn screen(&mut self) -> Result<Size<WindowPx>, Failure> {
        self.snapshot()?
            .screen
            .ok_or_else(|| Failure::Harness("the editor reports no screen".to_owned()))
    }

    /// What the editor shows in a frame after asking, with the frames read when they are due.
    pub fn snapshot(&mut self) -> Result<EditorSnapshot, Failure> {
        self.read_frames(false)?;
        let snapshot: EditorSnapshot = self.ask(&EditorFrameQuestion::Snapshot)?;
        self.seen = snapshot.input.seen;
        self.cursor = snapshot.input.cursor;
        self.frame = snapshot.frame;
        Ok(snapshot)
    }

    /// A glance at the editor a frame after asking, with the frames read when they are due.
    pub fn glance(&mut self) -> Result<ProbeGlance, Failure> {
        self.read_frames(false)?;
        let glance: ProbeGlance = self.ask(&EditorFrameQuestion::Glance)?;
        self.seen = glance.input.seen;
        self.cursor = glance.input.cursor;
        self.frame = glance.frame;
        Ok(glance)
    }

    /// The trees the editor draws, with the rows each shows.
    pub fn trees(&mut self) -> Result<EditorTrees, Failure> {
        self.read_frames(false)?;
        self.ask(&EditorFrameQuestion::TreeRows)
    }

    /// The snapshot once the interface has stopped changing over a couple of snapshots.
    pub fn settled(&mut self) -> Result<EditorSnapshot, Failure> {
        let mut last: Option<Vec<ProbeUiElement>> = None;
        hands::wait_for(self, "the interface to settle", BUDGET, move |snapshot| {
            let same = last.as_ref() == Some(&snapshot.ui);
            last = Some(snapshot.ui.clone());
            (same && !snapshot.busy).then(|| snapshot.clone())
        })
    }

    /// A glance at the stage a frame after asking, with the frames read when they are due.
    pub fn stage_glance(&mut self) -> Result<EditorStageGlance, Failure> {
        self.read_frames(false)?;
        let glance: EditorStageGlance = self.ask(&EditorFrameQuestion::Stage)?;
        self.seen = glance.input.seen;
        self.cursor = glance.input.cursor;
        self.frame = glance.frame;
        Ok(glance)
    }

    /// The glance once every view's scenery stands whole.
    pub fn stood(&mut self) -> Result<EditorStageGlance, Failure> {
        self.stage_for("the scenery to stand", LONG, |glance| {
            (glance.scenery == EditorScenery::Stood).then(|| glance.clone())
        })
    }

    /// The glance once every view's scenery stands whole after the view was taken somewhere new:
    /// the frames from `since` until then take in what still stands, timed rather than faulted,
    /// as on an arrival. `since` is a frame glanced at before the input that takes the view
    /// there is sent, as the view leaves on the frame the input lands, which the editor only
    /// tells of afterwards.
    pub fn arrived(&mut self, since: u32) -> Result<EditorStageGlance, Failure> {
        let stood = self.stood()?;
        self.read_frames(true)?;
        if let Some(measuring) = self.measuring.as_mut() {
            measuring.window.arrived(since, stood.frame);
        }
        Ok(stood)
    }

    /// Does `crosses`, through which the view crosses more ground than can stand on the way, and waits
    /// for the scenery to stand whole where it stops.
    pub fn crosses(
        &mut self,
        crosses: impl FnOnce(&mut EditorDriver) -> Result<(), Failure>,
    ) -> Result<EditorStageGlance, Failure> {
        let since = self.stage_glance()?.frame;
        crosses(self)?;
        let stopped = self.stage_glance()?.frame;
        if let Some(measuring) = self.measuring.as_mut() {
            measuring.window.crossed(since, stopped);
        }
        self.arrived(stopped)
    }

    /// The stage in view.
    pub fn stage(&mut self) -> Result<EditorStage, Failure> {
        self.snapshot()?
            .stage
            .ok_or_else(|| Failure::Harness("the editor shows no stage".to_owned()))
    }

    /// Flicks the wheel `lines` over the stage, a leap of the view from one place to another far
    /// from it, and the stage once its camera has come to rest there with its scenery standing:
    /// the frames until then take in what still stands, timed rather than faulted, as on an
    /// arrival.
    pub fn leap(&mut self, lines: i32) -> Result<EditorStage, Failure> {
        let since = self.stage_glance()?.frame;
        hands::wheel(self, lines)?;
        let stage = self.stage_at_rest()?;
        self.note(&format!("the stage rests {:.1} m off", stage.distance.0));
        let stood = self.stage_for("the scenery to stand after the leap", LONG, |glance| {
            (glance.scenery == EditorScenery::Stood).then_some(glance.frame)
        })?;
        self.read_frames(true)?;
        if let Some(measuring) = self.measuring.as_mut() {
            measuring.window.arrived(since, stood);
        }
        Ok(stage)
    }

    /// The stage once its camera has come to rest, as it does a little after the input moving it.
    pub fn stage_at_rest(&mut self) -> Result<EditorStage, Failure> {
        let mut last: Option<EditorStage> = None;
        let mut still = 0;
        self.stage_for("the camera to come to rest", BUDGET, |glance| {
            let stage = glance.stage.clone()?;
            let same = last.as_ref().is_some_and(|last| {
                last.yaw == stage.yaw
                    && last.pitch == stage.pitch
                    && last.distance == stage.distance
                    && last.target == stage.target
            });
            still = if same { still + 1 } else { 0 };
            last = Some(stage.clone());
            (still >= REST_GLANCES).then_some(stage)
        })
    }

    /// Glances at the stage until a glance is `found`, giving up as [`hands::wait_for`] does: a
    /// wait on the stage alone leaves the frames it waits through free of the interface a
    /// snapshot reads.
    fn stage_for<T>(
        &mut self,
        what: &str,
        budget: Duration,
        mut found: impl FnMut(&EditorStageGlance) -> Option<T>,
    ) -> Result<T, Failure> {
        let since = Instant::now();
        let first = self.frame;
        loop {
            let glance = self.stage_glance()?;
            if let Some(done) = found(&glance) {
                return Ok(done);
            }
            if since.elapsed() >= budget && self.frame.saturating_sub(first) >= FAST_FRAMES {
                return Err(Failure::Harness(format!("gave up waiting for {what}")));
            }
        }
    }

    /// Presses `key` with `held` down, as a shortcut is pressed.
    pub fn shortcut(&mut self, held: KeyModifiers, key: &str) -> Result<ProbeGlance, Failure> {
        let mut landed = None;
        hands::hold(self, &held, |driver| {
            landed = Some(hands::key(driver, key)?);
            Ok(())
        })?;
        landed.ok_or_else(|| Failure::Harness(format!("the shortcut {key} never landed")))
    }

    /// Undoes the latest edit, as Ctrl Z does.
    pub fn undo(&mut self) -> Result<(), Failure> {
        let before = self.snapshot()?.undoable;
        if before == 0 {
            return Err(Failure::Harness("there was no edit to undo".to_owned()));
        }
        self.shortcut(CTRL, "z")?;
        hands::wait_for(self, "the edit to be undone", BUDGET, |snapshot| {
            (snapshot.undoable < before).then_some(())
        })
    }

    /// Whether an edit came of the input just sent and held, once the editor has made and checked
    /// it: `before` edits stood undoable before the input.
    pub fn edited_since(&mut self, before: usize) -> Result<bool, Failure> {
        let edited = self.undoable_once_checked()? > before;
        let snapshot = self.snapshot()?;
        let said = snapshot.line.map_or_else(String::new, |line| line.text);
        let made = if edited { "an edit" } else { "no edit" };
        self.note(&format!("{made}; the editor's line reads: {said:?}"));
        Ok(edited)
    }

    /// How many edits stand undoable once the editor has drawn a few frames after the input just
    /// sent and held, and checked the folder loads with what came of it.
    pub fn undoable_once_checked(&mut self) -> Result<usize, Failure> {
        hands::frames(self, EDIT_SETTLE)?;
        let mut under_way = Vec::new();
        hands::wait_for(
            self,
            "the editor to make and check the edit",
            BUDGET,
            |snapshot| {
                under_way = [
                    (snapshot.checking, "checking"),
                    (snapshot.busy, "busy"),
                    (snapshot.laying, "laying"),
                ]
                .into_iter()
                .filter_map(|(on, what)| on.then_some(what))
                .collect();
                under_way.is_empty().then_some(snapshot.undoable)
            },
        )
        .map_err(|failure| match failure {
            Failure::Harness(said) => {
                Failure::Harness(format!("{said}, still {}", under_way.join(" and ")))
            }
            failure => failure,
        })
    }

    /// Ends the editor, as the driver ends it once dropped: before another starts, so the two
    /// never draw at once.
    pub fn end(&mut self) {
        let _ = self.editor.kill();
        let _ = self.editor.wait();
    }

    /// How the editor exited, once it has.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.editor.try_wait().ok().flatten()
    }

    fn ask<Answer: DeserializeOwned>(
        &mut self,
        question: &EditorFrameQuestion,
    ) -> Result<Answer, Failure> {
        let answer = match self.probe.ask(question) {
            Ok(answer) => answer,
            Err(problem) => return Err(self.died_or(problem)),
        };
        serde_json::from_str(&answer).map_err(|error| {
            Failure::Harness(format!("an unreadable answer to {question:?}: {error}"))
        })
    }

    /// Reads the frames drawn since the last read into the measured window, when one is open and
    /// a read is due, or `now`.
    fn read_frames(&mut self, now: bool) -> Result<(), Failure> {
        let Some(measuring) = &self.measuring else {
            return Ok(());
        };
        if !now && measuring.last_read.elapsed() < READ_EVERY {
            return Ok(());
        }
        let since = measuring.since;
        let frames: ProbeFrames = self.ask(&EditorFrameQuestion::Frames { since })?;
        let measuring = self.measuring.as_mut().expect("measuring");
        measuring.last_read = Instant::now();
        if frames.dropped > 0 {
            return Err(Failure::Harness(format!(
                "the probe's ring of frames wrapped: {} frames dropped before they were read",
                frames.dropped
            )));
        }
        if let Some(last) = frames.samples.last() {
            measuring.since = last.frame;
            self.frame = self.frame.max(last.frame);
        }
        measuring.window.note_slow(&frames.slow);
        measuring.window.note_timed(frames.passes);
        measuring.window.extend(frames.samples);
        Ok(())
    }

    fn died_or(&mut self, problem: String) -> Failure {
        match self.exited() {
            Some(status) => Failure::Crashed(format!(
                "the editor exited with {status}; its log ends:\n{}",
                self.log_tail()
            )),
            None => Failure::Harness(format!("{problem}; its log ends:\n{}", self.log_tail())),
        }
    }

    fn log_tail(&self) -> String {
        let log = std::fs::read_to_string(self.folder.path().join(EDITOR_LOG)).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        lines[lines.len().saturating_sub(LOG_TAIL)..].join("\n")
    }
}

impl Driven for EditorDriver {
    type Snapshot = EditorSnapshot;

    fn snapshot(&mut self) -> Result<EditorSnapshot, Failure> {
        EditorDriver::snapshot(self)
    }

    fn glance(&mut self) -> Result<ProbeGlance, Failure> {
        EditorDriver::glance(self)
    }

    fn seen(&self) -> ProbeInputSeen {
        self.seen
    }

    fn cursor(&self) -> Option<Pos<WindowPx>> {
        self.cursor
    }

    fn frame(&self) -> u32 {
        self.frame
    }

    fn display(&self) -> &str {
        self.desktop.display()
    }

    fn note(&mut self, step: &str) {
        let _ = writeln!(self.steps, "editor frame {}: {step}", self.frame);
    }

    fn last_click(&mut self) -> &mut Option<Pos<WindowPx>> {
        &mut self.last_click
    }
}

impl Drop for EditorDriver {
    fn drop(&mut self) {
        self.end();
    }
}

pub const CTRL: KeyModifiers = KeyModifiers {
    ctrl: true,
    shift: false,
    alt: false,
    super_key: false,
};
/// The measured window being filled: the frames read so far and where the next read starts.
struct Measuring {
    window: Window,
    since: u32,
    last_read: Instant,
}

impl Measuring {
    fn since(frame: u32) -> Measuring {
        Measuring {
            window: Window::default(),
            since: frame,
            last_read: Instant::now(),
        }
    }
}

/// The copy of the game an editor works on, in the folder of what is kept for it.
const GAME_COPY: &str = "game";
const EDITOR_LOG: &str = "editor.log";
const FRAME_LOG: &str = "frames.jsonl";
const LOG_TAIL: usize = 40;
/// How long the editor has to come up, and to open the game and stand its area.
const LONG: Duration = Duration::from_secs(300);
/// How often the last edit is looked at while it settles.
const LOOKS_EVERY: Duration = Duration::from_millis(100);
/// How often the probe's ring of frames is read while measuring: well within what it holds at
/// any frame rate the editor reaches.
const READ_EVERY: Duration = Duration::from_secs(2);
/// Glances in a row the camera must hold still in to count as at rest.
const REST_GLANCES: u32 = 4;
/// Frames an input has to have its edit show in the history.
const EDIT_SETTLE: u32 = 6;
