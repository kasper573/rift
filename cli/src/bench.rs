mod desktop;
mod driver;
mod editor;
mod frames;
mod gates;
mod hands;
mod load;
mod market;
mod memory;
mod places;
mod play;
mod playtest;
mod replay;
mod report;
mod scenario;
mod scenarios;
mod sim;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use engine::core::content::Content;
use engine::core::math::{Pos, Size};
use engine::core::units::{Bytes, Meters, Millis, Seconds, WindowPx};
use engine::systems::area::{self, LaidModule};
use engine::systems::{GameSettings, TICK_HZ};

use crate::loadtest::Pool;
use crate::render::{VideoFilter, VideoPreset};
use crate::search::{Search, budget_ms, verdict};
use driver::Driver;
use frames::{ArrivalParts, Class, Criteria, EditTimes, Fps, Window};
use hands::Failure;
use replay::Replay;
use report::{
    BenchReport, KilobytesPerSecond, Resolution, RoleCount, ScenarioResult, Screen, ServerRun,
    TickStats, Verdict,
};
use scenario::{Scenario, Target};
use scenarios::ScenarioSlots;
use scenarios::client::OPENING;
use sim::{Bench, load};

// Must exceed the budget crossover (and the probe that overshoots it) but stay within RAM: the bench
// holds every area world in memory at once (~3 MiB each with clients), so this caps peak use near
// ~15 GiB. The search stops at the budget crossover well before here anyway.
const MAX_AREAS: usize = 5000;
const MEASURE: usize = 200;

/// A part of the bench on a game.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum BenchPart {
    /// The server's capacity.
    Server,
    /// The game client's frame rate through its scenarios.
    Client,
    /// The editor's frame rate through its scenarios.
    Editor,
    /// Whether the client and the server hold their memory level as a player plays.
    Memory,
    /// How long the game takes to be ready where it is loaded: the server, `rift check` and
    /// `rift ask`.
    Load,
}

/// How a bench is asked for.
pub struct BenchArgs {
    pub game: Option<PathBuf>,
    pub spread: bool,
    /// The areas the server is measured at, rather than [`AREAS`].
    pub areas: Option<usize>,
    /// Finds the most areas the server ticks within its budget, rather than measuring one load.
    pub capacity: bool,
    pub only: Vec<BenchPart>,
    /// Only the scenarios whose names match, `*` standing for anything.
    pub scenario: Option<String>,
    /// The game's scenarios file, `bench/scenarios.json` in its folder unless given.
    pub scenarios: Option<PathBuf>,
    /// The video presets to run at.
    pub video: VideoFilter,
    /// How many times each scenario runs, or the server is measured at `areas`.
    pub repeat: u32,
    pub report: PathBuf,
    pub compare: Option<PathBuf>,
    /// The adapter the run must be on, refused on any other.
    pub adapter: Option<String>,
    /// One short scenario per target, proving the harness alone, without criteria.
    pub smoke: bool,
    /// Has the client and the editor time every run of their systems through each scenario.
    pub systems: bool,
    /// Judges the client as on a machine confined to a few cores, which whoever starts the
    /// bench confines it to.
    pub confined: bool,
    /// Plays the game out for this many ticks and tells what each came to, rather than measuring.
    pub replay: Option<usize>,
    /// What the replay's worlds are seeded with, each in turn, rather than the bench's own seed.
    pub seeds: Vec<u64>,
    /// The areas replayed, by their paths in the game folder, rather than the initial spawn's.
    pub replayed_areas: Vec<String>,
    /// Where the replay is written, rather than to stdout.
    pub replay_out: Option<PathBuf>,
}

/// The server bench on the crowd, or on `game` followed by the client, editor and memory benches,
/// or only the parts named. The exit code: 0 when everything passed, 1 when a scenario fell short
/// of its criteria or the comparison got worse, 2 when a scenario could not be played through, 3
/// when a process died.
pub fn run(args: &BenchArgs) -> Result<i32, String> {
    let runs = |part| args.only.is_empty() || args.only.contains(&part);
    let layout = if args.spread {
        sim::Layout::Distributed
    } else {
        sim::Layout::Congested
    };
    let Some(game) = args.game.as_deref() else {
        if args.only.iter().any(|&part| part != BenchPart::Server) {
            return Err("the client, editor and memory benches play a game: name one".to_owned());
        }
        let mut report = BenchReport::new(None);
        for ground in [Ground::Close, Ground::Wide] {
            let folder = tempfile::tempdir().expect("a folder to write the crowd into");
            ground.game().write_to(folder.path());
            server(&load(folder.path()), layout, ground, args, &mut report);
        }
        return finish(Some(report), args);
    };
    let began = Instant::now();
    let content = load(game);
    if let Some(ticks) = args.replay {
        let replay = Replay {
            ticks,
            seeds: &args.seeds,
            areas: &args.replayed_areas,
            out: args.replay_out.as_deref(),
        };
        return replay::run(&content, &replay).map(|()| 0);
    }
    let loaded = began.elapsed().as_secs_f64();
    let mut report: Option<BenchReport> = None;
    if runs(BenchPart::Server) {
        server(
            &content,
            layout,
            Ground::Close,
            args,
            report.get_or_insert_with(|| BenchReport::new(Some(game))),
        );
    }
    let videos = args.video.presets();
    let steps = args.report.with_extension(STEPS_LOG);
    if runs(BenchPart::Client) {
        client(game, &content, args, &videos, &mut report)?;
    }
    if runs(BenchPart::Editor) {
        let slots = ScenarioSlots::of(&slots_file(game, args), &content)?;
        editor::run(game, &content, &slots, args, &videos, &steps, &mut report)?;
    }
    if runs(BenchPart::Load) {
        let (loads, gated) = load::run(game, &content, loaded)?;
        let report = report.get_or_insert_with(|| BenchReport::new(Some(game)));
        report.loads = loads;
        for result in gated {
            report.gate(result);
        }
    }
    if runs(BenchPart::Memory) {
        let slots = ScenarioSlots::of(&slots_file(game, args), &content)?;
        let gated = memory::run(game, &content, &slots.journey)?;
        let report = report.get_or_insert_with(|| BenchReport::new(Some(game)));
        for result in gated {
            report.gate(result);
        }
    }
    finish(report, args)
}

/// Writes `report` where `args` asks, and holds it against the earlier report `args` names: the
/// exit code the run ends with.
fn finish(report: Option<BenchReport>, args: &BenchArgs) -> Result<i32, String> {
    let Some(report) = report else {
        return Ok(0);
    };
    report.write(&args.report)?;
    println!("[bench] report written to {}", args.report.display());
    let mut exit = report.overall.exit_code();
    if let Some(before) = &args.compare {
        let before = BenchReport::read(before)?;
        let comparison = report.compare(&before);
        for row in &comparison.rows {
            println!("[bench] {row}");
        }
        if comparison.worse.is_empty() {
            println!(
                "[bench] nothing got worse against build {}",
                before.engine_build
            );
        } else {
            for worse in &comparison.worse {
                println!("[bench] WORSE {worse}");
            }
            exit = exit.max(1);
        }
    }
    Ok(exit)
}

/// Every client scenario at each of `videos`, on a client of its own per preset, restarted when
/// one dies.
fn client(
    game: &Path,
    content: &Content,
    args: &BenchArgs,
    videos: &[VideoPreset],
    report: &mut Option<BenchReport>,
) -> Result<(), String> {
    let slots = ScenarioSlots::of(&slots_file(game, args), content)?;
    let scenarios: Vec<Scenario> = scenarios::client::catalogue(&slots, content, args.smoke)
        .into_iter()
        .filter(|scenario| {
            args.scenario
                .as_deref()
                .is_none_or(|only| named_by(only, &scenario.name))
        })
        .collect();
    let wanted = |name: &str| {
        !args.smoke
            && args
                .scenario
                .as_deref()
                .is_none_or(|only| named_by(only, name))
    };
    let desktop = wanted(DESKTOP);
    let opening = wanted(OPENING);
    if scenarios.is_empty() && !desktop && !opening {
        println!("[client-bench] no scenario to run");
        return Ok(());
    }
    let steps = args.report.with_extension(STEPS_LOG);
    let _ = std::fs::remove_file(&steps);
    warn_of_load();
    if desktop {
        desktop_check(game, args, &steps, report)?;
    }
    if scenarios.is_empty() && !opening {
        return Ok(());
    }
    let profiles = tempfile::tempdir().expect("a folder for the clients' profiles");
    for &video in videos {
        let mut profile = profiles.path().join(video.name());
        let start = |profile: &Path| {
            Driver::start(
                game,
                content,
                slots.character,
                video,
                profile,
                &steps,
                args.systems,
            )
            .map_err(|failure| failure_text(&failure))
        };
        let mut driver = None;
        let mut openings = Vec::new();
        if opening {
            for run in 0..args.repeat.max(1) {
                profile = profiles.path().join(format!("{}-{run}", video.name()));
                drop(driver.take());
                let mut started = start(&profile)?;
                let opened = started.opened();
                openings.push(result_of(
                    OPENING,
                    Target::Client,
                    Class::Busy,
                    video,
                    &Criteria::opening(video, Target::Client, gates::OPENING),
                    opened.map(|(window, opening)| (window, Some(opening))),
                    args.smoke,
                ));
                driver = Some(started);
            }
            drop(driver.take());
            let mut again = start(&profile)?;
            match again.opened() {
                Ok((_, opening)) => println!(
                    "[client-bench] {:<8} {OPENING} again on the same profile in {:.2} s",
                    video.name(),
                    opening.0
                ),
                Err(failure) => println!(
                    "[client-bench] {:<8} {OPENING} again on the same profile failed: {}",
                    video.name(),
                    failure_text(&failure)
                ),
            }
            driver = Some(again);
        }
        let mut driver = match driver {
            Some(driver) => driver,
            None => start(&profile)?,
        };
        let report = client_report(report, &mut driver, game, args)?;
        if !openings.is_empty() {
            let result = median_run(openings);
            print_result(&result);
            report.add(result);
        }
        let mut peak = driver::Held::default();
        for scenario in &scenarios {
            let result = measure(
                &mut driver,
                scenario,
                video,
                args,
                &Restart {
                    game,
                    content,
                    slots: &slots,
                    profile: &profile,
                    steps: &steps,
                },
            );
            print_result(&result);
            report.add(result);
            if let Ok(held) = driver.memory() {
                peak.client = peak.client.max(held.client);
                peak.gpu = peak.gpu.max(held.gpu);
            }
            if driver_dead(&mut driver) {
                driver.end();
                driver = start(&profile)?;
            }
        }
        let preset = |gate: gates::Gate, held: Bytes| {
            gate.judge_named(
                format!("{} ({})", gate.name, video.name()),
                held.megabytes(),
            )
        };
        report.gate(preset(gates::client_memory(video), peak.client));
        report.gate(preset(gates::client_gpu_memory(video), peak.gpu));
    }
    Ok(())
}

/// The game's scenarios file: the one `args` name, else the game's own.
fn slots_file(game: &Path, args: &BenchArgs) -> PathBuf {
    args.scenarios
        .clone()
        .unwrap_or_else(|| game.join(scenarios::SLOTS_FILE))
}

/// Whether the bench's desktop lets the client draw as fast as it can: the emptiest view of the
/// engine's own new game, which draws far faster than a desktop refreshes whatever the game
/// benched costs to draw, played at the lowest settings. A mean under [`DESKTOP_FLOOR`] fails the
/// harness, as the desktop then holds the frames and every scenario measures it, not the engine.
fn desktop_check(
    game: &Path,
    args: &BenchArgs,
    steps: &Path,
    report: &mut Option<BenchReport>,
) -> Result<(), String> {
    let folder = tempfile::tempdir().expect("a folder for the desktop check's game");
    let checked = folder.path().join("game");
    ::editor::templates::new_game(DESKTOP, &checked, &::editor::busy::Progress::default())?;
    let content = load(&checked);
    let slots = ScenarioSlots::of(&checked.join(scenarios::SLOTS_FILE), &content)?;
    let home = slots
        .home
        .ok_or("the engine's new game has nowhere to stand")?;
    let scenario = Scenario {
        name: DESKTOP.to_owned(),
        ..scenarios::client::empty_view(&slots, home)
    };
    let video = VideoPreset::Lowest;
    let profile = folder.path().join("profile");
    let mut driver = Driver::start(
        &checked,
        &content,
        slots.character,
        video,
        &profile,
        steps,
        false,
    )
    .map_err(|failure| failure_text(&failure))?;
    let report = client_report(report, &mut driver, game, args)?;
    let restart = Restart {
        game: &checked,
        content: &content,
        slots: &slots,
        profile: &profile,
        steps,
    };
    let mut result = measure(&mut driver, &scenario, video, args, &restart);
    if let Some(stats) = &result.stats
        && stats.mean.0 < DESKTOP_FLOOR.0
    {
        result.verdict = Verdict::Harness;
        result.failures.push(format!(
            "harness: the desktop lets the client draw the engine's emptiest view at only {:.0} fps ({:.0} expected): its compositor holds the frames",
            stats.mean.0, DESKTOP_FLOOR.0
        ));
    }
    print_result(&result);
    report.add(result);
    Ok(())
}

/// The name the desktop check is reported by.
const DESKTOP: &str = "desktop";
/// What the engine's emptiest view must exceed at the lowest settings for the desktop to count
/// as letting the client draw as fast as it can.
const DESKTOP_FLOOR: Fps = Fps(300.0);

/// The report, opened when it isn't yet and holding the adapter and screen the first app the
/// bench drives draws on; refused when an app draws on another adapter than the bench was asked
/// for.
fn report_of<'a>(
    report: &'a mut Option<BenchReport>,
    adapter: String,
    screen: Size<WindowPx>,
    game: &Path,
    args: &BenchArgs,
) -> Result<&'a mut BenchReport, String> {
    if let Some(wanted) = &args.adapter
        && wanted != &adapter
    {
        return Err(format!(
            "the bench draws on {adapter}, not the {wanted} it was asked for"
        ));
    }
    let report = report.get_or_insert_with(|| BenchReport::new(Some(game)));
    report.screen.get_or_insert(Screen {
        adapter,
        resolution: Resolution {
            width: screen.width as u32,
            height: screen.height as u32,
        },
    });
    Ok(report)
}

/// The report, opened on the adapter and screen `driver`'s client draws on.
fn client_report<'a>(
    report: &'a mut Option<BenchReport>,
    driver: &mut Driver,
    game: &Path,
    args: &BenchArgs,
) -> Result<&'a mut BenchReport, String> {
    let adapter = driver
        .adapter()
        .map_err(|failure| failure_text(&failure))?
        .unwrap_or_default();
    let screen = driver.screen().map_err(|failure| failure_text(&failure))?;
    report_of(report, adapter, screen, game, args)
}

fn driver_dead(driver: &mut Driver) -> bool {
    driver.adapter().is_err()
}

/// A loaded machine measures the load, not the engine: said once, and kept in the report.
fn warn_of_load() {
    let Ok(load) = sysinfo::System::load_average() else {
        return;
    };
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    if load.one > cores as f64 * BUSY_SHARE {
        println!(
            "[bench] WARNING the machine's load average is {:.1} over {cores} cores: the frames measure its load too",
            load.one
        );
    }
}

/// The share of the cores a load average may reach before the machine counts as busy.
const BUSY_SHARE: f64 = 0.5;

/// Other players held on the server while a scenario plays, each answering it from a thread of
/// their own, gone when dropped.
struct Crowd {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Crowd {
    /// `count` players joined to the server at `http_url`, walking about `around`; refused when
    /// fewer got in.
    fn join(http_url: String, count: u32, around: Pos<Meters>) -> Result<Crowd, Failure> {
        let stop = Arc::new(AtomicBool::new(false));
        let (joined, report) = mpsc::channel();
        let thread = engine::core::work::service({
            let stop = Arc::clone(&stop);
            move || {
                let mut pool = Pool::open(&http_url, count as usize);
                while !stop.load(Ordering::Relaxed) {
                    let _ = joined.send(pool.connected());
                    pool.walk_about(around, CROWD_SLICE);
                }
            }
        });
        let crowd = Crowd {
            stop,
            thread: Some(thread),
        };
        let since = Instant::now();
        let mut connected = 0;
        while connected < count as usize {
            connected = report
                .recv_timeout(JOIN_WITHIN)
                .map_err(|_| Failure::Harness("the players never joined".to_owned()))?;
            if since.elapsed() > JOIN_WITHIN {
                return Err(Failure::Harness(format!(
                    "only {connected} of {count} players joined the server within {} s",
                    JOIN_WITHIN.as_secs()
                )));
            }
        }
        Ok(crowd)
    }
}

impl Drop for Crowd {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const CROWD_SLICE: Duration = Duration::from_millis(250);
/// How long the players have to join before the scenario gives up on them.
const JOIN_WITHIN: Duration = Duration::from_secs(60);

/// What starting a client over takes, when one dies mid-scenario.
struct Restart<'a> {
    game: &'a Path,
    content: &'a Content,
    slots: &'a ScenarioSlots,
    profile: &'a Path,
    steps: &'a Path,
}

/// The extension the log of every step the client was put through takes, beside the report.
const STEPS_LOG: &str = "steps.log";

/// The scenario run `repeat` times, the median run by its mean kept, with how far the others
/// strayed from it.
fn measure(
    driver: &mut Driver,
    scenario: &Scenario,
    video: VideoPreset,
    args: &BenchArgs,
    restart: &Restart,
) -> ScenarioResult {
    let criteria = if args.confined {
        Criteria::confined(video)
    } else {
        Criteria::of(scenario.class, video, Target::Client)
    };
    let mut results = Vec::new();
    for run in 0..args.repeat.max(1) {
        let started = Instant::now();
        let outcome = match scenario.players {
            0 => driver.run(scenario),
            players => {
                let spawn = restart.content.built::<GameSettings>().start;
                Crowd::join(driver.server_url(), players, spawn.at)
            }
            .and_then(|crowd| {
                let measured = driver.run(scenario);
                drop(crowd);
                measured
            }),
        };
        let result = result_of(
            &scenario.name,
            scenario.target,
            scenario.class,
            video,
            &criteria,
            outcome.map(|window| (window, None)),
            args.smoke,
        );
        println!(
            "[client-bench] {:<8} {:<24} run {} of {} in {:.0} s",
            video.name(),
            scenario.name,
            run + 1,
            args.repeat.max(1),
            started.elapsed().as_secs_f64()
        );
        let crashed = result.verdict == Verdict::Crashed;
        results.push(result);
        if crashed && run + 1 < args.repeat.max(1) {
            driver.end();
            match Driver::start(
                restart.game,
                restart.content,
                restart.slots.character,
                video,
                restart.profile,
                restart.steps,
                args.systems,
            ) {
                Ok(fresh) => *driver = fresh,
                Err(failure) => {
                    results.push(ScenarioResult {
                        name: scenario.name.clone(),
                        target: scenario.target,
                        class: scenario.class,
                        video,
                        verdict: Verdict::Crashed,
                        failures: vec![failure_text(&failure)],
                        stats: None,
                        runs: 1,
                        mean_spread: None,
                        measures: None,
                    });
                    break;
                }
            }
        }
    }
    median_run(results)
}

/// What a run of a scenario came to: its frames measured against `criteria`, with how long the
/// program took to stand from its start where the run is an opening, or why it could not be
/// played through.
fn result_of(
    name: &str,
    target: Target,
    class: Class,
    video: VideoPreset,
    criteria: &Criteria,
    outcome: Result<(Window, Option<Seconds>), Failure>,
    smoke: bool,
) -> ScenarioResult {
    match outcome {
        Ok((window, opening)) => {
            let stats = window.stats(criteria, opening);
            let failures = match (&stats, smoke) {
                (Some(stats), false) => criteria.failures(stats),
                (None, _) => vec!["no frames were measured".to_owned()],
                (Some(_), true) => Vec::new(),
            };
            ScenarioResult {
                name: name.to_owned(),
                target,
                class,
                video,
                verdict: if failures.is_empty() {
                    Verdict::Passed
                } else {
                    Verdict::Criteria
                },
                failures,
                stats,
                runs: 1,
                mean_spread: None,
                measures: window.measures(),
            }
        }
        Err(failure) => ScenarioResult {
            name: name.to_owned(),
            target,
            class,
            video,
            verdict: match failure {
                Failure::Harness(_) => Verdict::Harness,
                Failure::Crashed(_) => Verdict::Crashed,
            },
            failures: vec![failure_text(&failure)],
            stats: None,
            runs: 1,
            mean_spread: None,
            measures: None,
        },
    }
}

/// Of several runs, the one whose mean is the median, noting how far the others strayed; a run
/// that failed outright outranks the rest, since the scenario did not complete every time.
fn median_run(mut results: Vec<ScenarioResult>) -> ScenarioResult {
    let runs = results.len() as u32;
    if let Some(index) = results
        .iter()
        .position(|result| result.verdict.exit_code() >= Verdict::Harness.exit_code())
    {
        let mut failed = results.swap_remove(index);
        failed.runs = runs;
        return failed;
    }
    let means: Vec<f64> = results
        .iter()
        .map(|result| result.stats.as_ref().map_or(0.0, |stats| stats.mean.0))
        .collect();
    let mut order: Vec<usize> = (0..results.len()).collect();
    order.sort_by(|&a, &b| means[a].total_cmp(&means[b]));
    let median = order[order.len() / 2];
    let spread = means
        .iter()
        .map(|mean| ((mean - means[median]) / means[median].max(f64::EPSILON)).abs())
        .fold(0.0, f64::max);
    let mut kept = results.swap_remove(median);
    kept.runs = runs;
    kept.mean_spread = (runs > 1).then_some(spread);
    kept
}

fn print_result(result: &ScenarioResult) {
    let stats = result
        .stats
        .as_ref()
        .map_or_else(|| "no frames".to_owned(), |stats| stats.summary());
    println!(
        "[{}-bench] {:<8} {:<24} {:<8} {stats}",
        match result.target {
            Target::Client => "client",
            Target::Editor => "editor",
        },
        result.video.name(),
        result.name,
        format!("{:?}", result.verdict).to_lowercase()
    );
    let edits = result.stats.as_ref().map(|stats| &stats.edits[..]);
    if let Some(edits) = edits.and_then(EditTimes::summary) {
        println!("[bench]   {edits}");
    }
    let arrivals = (result.stats.as_ref())
        .and_then(|stats| ArrivalParts::summary(&stats.arrival_parts, &stats.arrivals));
    if let Some(arrivals) = arrivals {
        println!("[bench]   {arrivals}");
    }
    if let Some(dabs) = result.stats.as_ref().and_then(|stats| stats.dabs) {
        println!("[bench]   {}", dabs.summary());
    }
    for failure in &result.failures {
        println!("[bench]   {failure}");
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Harness(why) => format!("harness: {why}"),
        Failure::Crashed(why) => format!("crashed: {why}"),
    }
}

/// The server part, into `report`: the server's ticks at a fixed load, `--areas` or [`AREAS`],
/// held to the tick's gates and what it sends each player; or with `--capacity` the most areas it
/// ticks within its budget, held to the least it must.
/// Which ground the server bench plays its crowd on.
#[derive(Clone, Copy, PartialEq)]
enum Ground {
    /// The crowd's own area, or the game's.
    Close,
    /// The crowd in a corner of an area as wide as a continent.
    Wide,
}

impl Ground {
    fn game(self) -> testkit::Game {
        match self {
            Ground::Close => testkit::crowd(),
            Ground::Wide => testkit::wide_crowd(),
        }
    }

    fn named(self, layout: sim::Layout) -> String {
        match self {
            Ground::Close => layout.as_ref().to_owned(),
            Ground::Wide => format!("{}, wide", layout.as_ref()),
        }
    }
}

fn server(
    content: &Content,
    layout: sim::Layout,
    ground: Ground,
    args: &BenchArgs,
    report: &mut BenchReport,
) {
    if !args.capacity {
        let areas = args.areas.unwrap_or(AREAS);
        let run = server_at(content, layout, areas, args.repeat.max(1));
        let named = |gate: gates::Gate, measured: f64| {
            gate.judge_named(
                format!("{} ({})", gate.name, ground.named(layout)),
                measured,
            )
        };
        report.gate(named(gates::SERVER_MEAN_TICK, f64::from(run.tick.mean.0)));
        report.gate(named(gates::SERVER_P99_TICK, f64::from(run.tick.p99.0)));
        report.gate(named(gates::SERVER_WORST_TICK, f64::from(run.tick.max.0)));
        report.gate(named(gates::SERVER_BYTES_PER_PLAYER, run.sent_per_player.0));
        match ground {
            Ground::Close => report.server = Some(run),
            Ground::Wide => report.server_wide = Some(run),
        }
        return;
    }
    println!(
        "[bench] finding the highest A sustained within the {:.1}ms budget ({} players)...",
        budget_ms(),
        layout.as_ref()
    );

    let mut search = Search::up_to(MAX_AREAS);
    let mut best: Option<(usize, Point)> = None;
    let mut next = Some(1usize);
    while let Some(areas) = next {
        let p = point(areas, layout, content);
        let mean = p.full.mean;
        println!(
            "[bench]   A={areas:<4} mean={mean:6.2}ms  {}",
            verdict(mean)
        );
        next = search.next_after(areas, mean);
        if search
            .sustained()
            .is_some_and(|(highest, _)| highest == areas)
        {
            best = Some((areas, p));
        }
    }

    let best_sustained = best
        .as_ref()
        .map(|(areas, point)| (*areas, point.full.mean));
    let (areas, r) = best.unwrap_or_else(|| (1, point(1, layout, content)));
    let npcs = npcs_per_area(content) * areas;
    let players = sim::PLAYERS_PER_AREA * areas;
    println!("\n[bench] areas,npcs,players,mean_ms,p50_ms,p99_ms,max_ms,sim_ms,repl_ms");
    println!(
        "[bench] RESULT {},{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}",
        areas,
        npcs,
        players,
        r.full.mean,
        r.full.p50,
        r.full.p99,
        r.full.max,
        r.sim,
        r.repl(),
    );
    r.market.print();
    println!(
        "[bench] capacity: {} isolated areas = {} NPCs + {} players sustained at {:.1}ms/tick (budget {:.1}ms)",
        areas,
        npcs,
        players,
        r.full.mean,
        budget_ms(),
    );
    let sustained = best_sustained.map_or(0, |(areas, _)| areas);
    report.gate(gates::SERVER_CAPACITY.judge_named(
        format!("{} ({})", gates::SERVER_CAPACITY.name, ground.named(layout)),
        sustained as f64,
    ));
}

/// The areas the server part measures unless asked for another load: a busy server's players,
/// every role among them, measured in a few seconds.
const AREAS: usize = 100;

/// The server at `areas`, measured `repeat` times from a fresh start each, and the run with the
/// median mean tick.
fn server_at(content: &Content, layout: sim::Layout, areas: usize, repeat: u32) -> ServerRun {
    let players = sim::PLAYERS_PER_AREA * areas;
    let npcs = npcs_per_area(content) * areas;
    let roles: Vec<RoleCount> = play::Role::ALL
        .iter()
        .map(|&role| RoleCount {
            role: role.name().to_owned(),
            players: (0..sim::PLAYERS_PER_AREA)
                .filter(|&index| play::Role::of(index) == role)
                .count()
                * areas,
        })
        .collect();
    let mix: Vec<String> = roles
        .iter()
        .map(|count| format!("{} {}", count.players, count.role))
        .collect();
    println!(
        "[bench] measuring {areas} areas {repeat} times: {players} {} players ({}) and {npcs} NPCs...",
        layout.as_ref(),
        mix.join(", "),
    );
    let mut runs: Vec<Point> = (0..repeat)
        .map(|run| {
            let point = point(areas, layout, content);
            println!(
                "[bench]   run {}: mean={:6.2}ms sim={:6.2}ms repl={:6.2}ms",
                run + 1,
                point.full.mean,
                point.sim,
                point.repl()
            );
            point
        })
        .collect();
    runs.sort_by(|one, other| one.full.mean.total_cmp(&other.full.mean));
    let median = &runs[runs.len() / 2];
    let spread = runs[runs.len() - 1].full.mean - runs[0].full.mean;
    println!("\n[bench] areas,mean_ms,p50_ms,p99_ms,max_ms,sim_ms,repl_ms,spread_ms");
    println!(
        "[bench] AT {areas},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{spread:.3}",
        median.full.mean,
        median.full.p50,
        median.full.p99,
        median.full.max,
        median.sim,
        median.repl(),
    );
    median.market.print();
    println!(
        "[bench] as the run ended: {} players walking, {} in a conversation",
        median.walking, median.talking
    );
    assert!(
        median.walking > 0 && median.talking > 0,
        "the players play their roles, or the ticks measure an idle world"
    );
    println!(
        "[bench] as the run ended: {} npcs standing, {} of everything walking",
        median.alive.0, median.alive.1
    );
    let pools = engine::core::budget::pools();
    for pool in &pools {
        let most = pool
            .most
            .map_or(String::new(), |most| format!(" of {:.0}", most.megabytes()));
        println!(
            "[bench] pool {}: {:.1} MB held, {:.1} at most{most}",
            pool.name,
            pool.held.megabytes(),
            pool.peak.megabytes(),
        );
    }
    let ms = |value: f64| Millis(value as f32);
    ServerRun {
        areas,
        players,
        npcs,
        roles,
        tick: TickStats {
            mean: ms(median.full.mean),
            p50: ms(median.full.p50),
            p99: ms(median.full.p99),
            max: ms(median.full.max),
        },
        simulation: ms(median.sim),
        replication: ms(median.repl()),
        sent_per_player: KilobytesPerSecond(
            median.full.sent as f64 / players.max(1) as f64 / 1024.0 / MEASURED_SECONDS,
        ),
        runs: repeat,
        spread: ms(spread),
        pools,
    }
}

/// How long the measured ticks last in the game's time.
const MEASURED_SECONDS: f64 = MEASURE as f64 / TICK_HZ.0 as f64;

struct Point {
    full: Timings,
    sim: f64,
    market: Market,
    /// How many players were walking, and how many talking, as the run ended.
    walking: usize,
    talking: usize,
    /// How many npcs stood in the worlds, and how many of everything walked, as the run ended.
    alive: (usize, usize),
}

/// The market over a run: how many listings it held at the end, and what its traders asked of
/// it a second.
struct Market {
    listings: usize,
    searches: f64,
    new_listings: f64,
    purchases: f64,
}

impl Market {
    fn of(bench: &Bench) -> Market {
        let (listings, asks, ticks) = bench.market();
        let seconds = ticks.max(1) as f64 / f64::from(TICK_HZ.0);
        Market {
            listings,
            searches: asks.searches as f64 / seconds,
            new_listings: asks.listings as f64 / seconds,
            purchases: asks.purchases as f64 / seconds,
        }
    }

    fn print(&self) {
        println!(
            "[bench] market: {} listings up; a second, {:.1} searches, {:.1} new listings, {:.1} purchases",
            self.listings, self.searches, self.new_listings, self.purchases
        );
    }
}

impl Point {
    /// What the clients add to a tick: replicating the world to them.
    fn repl(&self) -> f64 {
        (self.full.mean - self.sim).max(0.0)
    }
}

struct Timings {
    mean: f64,
    p50: f64,
    p99: f64,
    max: f64,
    /// The bytes sent to every client over the measured ticks.
    sent: usize,
}

fn point(areas: usize, layout: sim::Layout, content: &Content) -> Point {
    let mut bench = Bench::new(areas, layout, content);
    let sim = measure_ticks(&mut bench).mean;
    bench.connect();
    let full = measure_ticks(&mut bench);
    let (walking, talking) = bench.playing();
    let alive = bench.alive();
    Point {
        full,
        sim,
        market: Market::of(&bench),
        walking,
        talking,
        alive,
    }
}

fn measure_ticks(bench: &mut Bench) -> Timings {
    sim::warm_up(bench, |bench| {
        step(bench);
    });
    let mut samples = Vec::with_capacity(MEASURE);
    let mut sent = 0;
    for _ in 0..MEASURE {
        // Each player decides what to do on a machine of its own: the server's tick is what it
        // does with what they ask, and what it sends them back.
        let clock = bench.play();
        let started = Instant::now();
        bench.tick(None, clock);
        sent += bench.send_out();
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    Timings {
        mean: samples.iter().sum::<f64>() / n as f64,
        p50: samples[n / 2],
        p99: nearest_rank(&samples, 0.99),
        max: samples[n - 1],
        sent,
    }
}

/// Advances every world one tick across all cores — the same parallel area fan-out the real server
/// uses, so the benchmark's capacity reflects the threaded server: the bytes it sent its clients.
fn step(bench: &mut Bench) -> usize {
    let clock = bench.play();
    bench.tick(None, clock);
    bench.send_out()
}

fn npcs_per_area(content: &Content) -> usize {
    let area = content.built::<GameSettings>().start.area;
    area::modules(content, area)
        .map(|module| match module {
            LaidModule::Spawner(spawner) => spawner.most_at_once() as usize,
            LaidModule::Resident(_) => 1,
            _ => 0,
        })
        .sum()
}

/// The JSON Schema of the report a bench writes.
pub fn schema() -> String {
    report::schema()
}

/// Whether `name` is one `pattern` asks for, where `*` stands for any run of characters and `?`
/// for one.
fn named_by(pattern: &str, name: &str) -> bool {
    fn go(pattern: &[u8], name: &[u8]) -> bool {
        match (pattern.first(), name.first()) {
            (None, None) => true,
            (None, Some(_)) => false,
            (Some(b'*'), _) => {
                go(&pattern[1..], name) || (!name.is_empty() && go(pattern, &name[1..]))
            }
            (Some(b'?'), Some(_)) => go(&pattern[1..], &name[1..]),
            (Some(p), Some(t)) => p == t && go(&pattern[1..], &name[1..]),
            (Some(_), None) => false,
        }
    }
    go(pattern.as_bytes(), name.as_bytes())
}

/// The share `share` of the measurements `sorted`, sorted from the least, by the nearest rank: the
/// least that at least that share lie at or under, so the 99th hundredth of a hundred is the second
/// slowest, not the slowest alone.
fn nearest_rank<T: Copy>(sorted: &[T], share: f64) -> T {
    let rank = (sorted.len() as f64 * share).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}
