//! How long a game takes to be ready where it is loaded, as whoever waits on it waits, each held to
//! its gate: the bench's own load of it, a server until it takes players, `rift check` on a copy of
//! the game it never checked (over the game's authored bytes), again with nothing changed and
//! again after one file changed, `rift ask` until it answers its first question, and then each kind
//! of question `rift ask` answers, already running. Each is timed as a process of its own, started
//! from the binaries folder `rift` is in.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bevy::tasks::block_on;
use engine::core::content::store::ContentStore;
use engine::core::content::sync::{ContentSource, SyncPolicy, SyncStatus, sync};
use engine::core::os::{FetchFailure, Http};
use engine::core::timeline::{self, Timeline};
use futures_util::future::BoxFuture;

use engine::core::content::{Content, ContentScope, SETTINGS_FILE, with_content};
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::GameSettings;
use engine::systems::probe::ProbeGameQuestion;

use super::gates::{self, Gate, GateResult};
use super::report::LoadTiming;
use crate::binaries::{self, GAME_SERVER};
use crate::server::{Freeing, GameServer, bench_config};

/// Every load timed, in the order they ran, with `content` the game as the bench loaded it in
/// `loaded` seconds, and what each came to against its gate.
pub fn run(
    game: &Path,
    content: &Content,
    loaded: f64,
) -> Result<(Vec<LoadTiming>, Vec<GateResult>), String> {
    let mut timings = vec![LoadTiming {
        stretches: timeline::told().stretches,
        ..timing("content", loaded)
    }];
    let mut gated = vec![gates::CONTENT_LOAD.judge(loaded)];

    let began = Instant::now();
    let server = GameServer::start(&binaries::beside(GAME_SERVER), Freeing::AtOnce, |run| {
        bench_config(game, run)
    });
    let booted = began.elapsed().as_secs_f64();
    timings.push(LoadTiming {
        memory: Some(server.memory()),
        stretches: server.started.stretches.clone(),
        ..timing("server-boot", booted)
    });
    gated.push(gates::SERVER_BOOT.judge(booted));
    drop(server);

    let copy = tempfile::tempdir().map_err(|error| format!("a folder to check in: {error}"))?;
    copy_folder(game, copy.path())?;
    let authored = authored_bytes(copy.path());
    let derived = tempfile::tempdir()
        .map_err(|error| format!("a folder for rift's derived data: {error}"))?;
    let check = |folder: &Path| check(folder, derived.path());
    let cold = check(copy.path())?;
    gated.push(gates::CHECK_COLD.judge(megabytes(authored) / cold.seconds.max(f64::EPSILON)));
    timings.push(cold.named("check"));
    let unchanged = check(copy.path())?;
    gated.push(gates::CHECK_UNCHANGED.judge(unchanged.seconds));
    timings.push(unchanged.named("check-again"));
    touch_largest(copy.path())?;
    let one_edit = check(copy.path())?;
    gated.push(gates::CHECK_ONE_EDIT.judge(one_edit.seconds));
    timings.push(one_edit.named("check-one-edit"));

    let (whole, after_edit) = synced(copy.path())?;
    gated.push(gates::FULL_SYNC.judge(whole as f64 - authored as f64));
    gated.push(gates::DELTA_SYNC.judge(after_edit as f64));

    let mut ask = Ask::start(game)?;
    ask.time(&question(content, &ProbeGameQuestion::Game)?)?;
    let first = ask.began.elapsed().as_secs_f64();
    timings.push(timing("ask", first));
    gated.push(gates::ASK_COLD.judge(first));
    for WarmQuestions {
        kind,
        gate,
        questions,
    } in warm_questions(content)?
    {
        let mut times = Vec::with_capacity(questions.len());
        for asked in &questions {
            times.push(ask.time(asked)? * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        let p99 = super::nearest_rank(&times, 0.99);
        gated.push(gate.judge_named(format!("ask: p99 {kind}"), p99));
    }
    ask.end();

    for timing in &timings {
        println!("[load-bench] {:<14} {:>7.2} s", timing.name, timing.seconds);
    }
    Ok((timings, gated))
}

/// What a client downloads of the game at `folder`: the whole game into a store that holds none
/// of it, every file it streams read once, and then, into the same store, what it downloads beyond
/// the changed file after one of the game's rows changed.
fn synced(folder: &Path) -> Result<(u64, u64), String> {
    let store = tempfile::tempdir().map_err(|error| format!("a store to sync into: {error}"))?;
    let store = ContentStore::new(store.path().to_path_buf());
    let whole = sync_from(folder, &store, true)?;
    let changed = folder.join(CHANGED_ROW);
    let mut row = std::fs::read(&changed).map_err(|error| format!("{CHANGED_ROW}: {error}"))?;
    row.push(b'\n');
    std::fs::write(&changed, &row).map_err(|error| format!("{CHANGED_ROW}: {error}"))?;
    let after_edit = sync_from(folder, &store, false)?;
    Ok((whole, after_edit.saturating_sub(row.len() as u64)))
}

/// The row whose change a sync after an edit downloads: the game's settings, which every game has.
const CHANGED_ROW: &str = SETTINGS_FILE;

/// The bytes a client downloads into `store` from a server on the game at `folder`, every file the
/// server streams among them where `streamed` says.
fn sync_from(folder: &Path, store: &ContentStore, streamed: bool) -> Result<u64, String> {
    let server = GameServer::start(&binaries::beside(GAME_SERVER), Freeing::AtOnce, |run| {
        bench_config(folder, run)
    });
    let source = Arc::new(Counted {
        http: Http::default(),
        base: server.http_url(),
        bytes: Arc::new(AtomicU64::new(0)),
    });
    let synced = block_on(sync(
        source.clone(),
        store,
        engine::core::content::version::build(),
        SyncPolicy::default(),
        SyncStatus::default(),
    ))
    .map_err(|error| format!("the sync: {error:?}"))?;
    if streamed {
        let paths: Vec<String> = synced.assets.paths().map(str::to_owned).collect();
        for path in paths {
            synced.assets.read(&path);
        }
    }
    Ok(source.bytes.load(Ordering::Relaxed))
}

/// The server's content as a client fetches it, every byte that arrives counted.
struct Counted {
    http: Http,
    base: String,
    bytes: Arc<AtomicU64>,
}

impl ContentSource for Counted {
    fn get(&self, path: &str) -> BoxFuture<'static, Result<Vec<u8>, FetchFailure>> {
        let fetched = self.http.get(format!("{}{path}", self.base));
        let bytes = self.bytes.clone();
        Box::pin(async move {
            let body = fetched.await?;
            bytes.fetch_add(body.len() as u64, Ordering::Relaxed);
            Ok(body)
        })
    }
}

fn timing(name: &str, seconds: f64) -> LoadTiming {
    LoadTiming {
        name: name.to_owned(),
        seconds,
        memory: None,
        stretches: Vec::new(),
    }
}

/// How long a `rift check` took, as whoever ran it waited, and what it says it spent that on.
struct Checked {
    seconds: f64,
    timeline: Timeline,
}

impl Checked {
    fn named(self, name: &str) -> LoadTiming {
        LoadTiming {
            stretches: self.timeline.stretches,
            ..timing(name, self.seconds)
        }
    }
}

/// `rift check` over the game at `folder`, keeping what it derives in `derived`.
fn check(folder: &Path, derived: &Path) -> Result<Checked, String> {
    let timings = tempfile::NamedTempFile::new()
        .map_err(|error| format!("a file for rift check's timings: {error}"))?;
    let began = Instant::now();
    let status = Command::new(rift())
        .arg("--derived")
        .arg(derived)
        .arg("check")
        .arg(folder)
        .arg("--timings")
        .arg(timings.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("rift check: {error}"))?;
    let seconds = began.elapsed().as_secs_f64();
    if !status.success() {
        return Err(format!("rift check failed on the game with {status}"));
    }
    let told =
        std::fs::read(timings.path()).map_err(|error| format!("rift check's timings: {error}"))?;
    let timeline =
        serde_json::from_slice(&told).map_err(|error| format!("rift check's timings: {error}"))?;
    Ok(Checked { seconds, timeline })
}

/// A `rift ask` on a game, asked one question at a time.
struct Ask {
    process: std::process::Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    began: Instant,
}

impl Ask {
    fn start(game: &Path) -> Result<Ask, String> {
        let began = Instant::now();
        let mut process = Command::new(rift())
            .arg("ask")
            .arg(game)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("rift ask: {error}"))?;
        let stdin = process.stdin.take().expect("rift ask's stdin");
        let stdout = BufReader::new(process.stdout.take().expect("rift ask's stdout"));
        Ok(Ask {
            process,
            stdin,
            stdout,
            began,
        })
    }

    /// Seconds from asking `question` until its answer came.
    fn time(&mut self, question: &str) -> Result<f64, String> {
        let asked = Instant::now();
        writeln!(self.stdin, "{question}").map_err(|error| format!("rift ask: {error}"))?;
        let mut answer = String::new();
        self.stdout
            .read_line(&mut answer)
            .map_err(|error| format!("rift ask: {error}"))?;
        if answer.is_empty() {
            return Err(format!("rift ask answered nothing to {question}"));
        }
        Ok(asked.elapsed().as_secs_f64())
    }

    fn end(mut self) {
        drop(self.stdin);
        let _ = self.process.wait();
    }
}

/// How many questions of each kind are timed.
const ASKED: usize = 100;
/// Questions of each kind `rift ask` answers about the ground around the game's initial spawn, as
/// far from it as a walk may be headed, each kind by its name.
/// The questions of one kind a warm `rift ask` is timed on, and the gate their slowest
/// hundredth is held to.
struct WarmQuestions {
    kind: &'static str,
    gate: Gate,
    questions: Vec<String>,
}

fn warm_questions(content: &Content) -> Result<Vec<WarmQuestions>, String> {
    let settings = content.built::<GameSettings>();
    let (area, from) = (settings.initial_spawn.area, settings.initial_spawn.at);
    let within = settings.walk_destination_radius.0;
    let points: Vec<Pos<Meters>> = (0..ASKED)
        .map(|index| {
            let turn = index as f64 * GOLDEN_TURN;
            let reach = within * ((index + 1) as f64 / ASKED as f64).sqrt();
            from + Offset::new(reach * turn.cos(), reach * turn.sin())
        })
        .collect();
    let kinds: [AskedKind; 8] = [
        ("walkable", gates::ASK_WARM, &|at| {
            ProbeGameQuestion::Walkable {
                area,
                riding: None,
                at,
            }
        }),
        ("nearest", gates::ASK_WARM, &|at| {
            ProbeGameQuestion::Nearest {
                area,
                riding: None,
                at,
            }
        }),
        ("connects", gates::ASK_CONNECTS, &|to| {
            ProbeGameQuestion::Connects {
                area,
                riding: None,
                from,
                to,
            }
        }),
        ("route", gates::ASK_WARM, &|to| ProbeGameQuestion::Route {
            area,
            riding: None,
            from,
            to,
        }),
        ("reachable near", gates::ASK_WARM, &|goal| {
            ProbeGameQuestion::ReachableNear {
                area,
                riding: None,
                from,
                goal,
                spacing: Meters(1.0),
            }
        }),
        ("safe", gates::ASK_WARM, &|at| ProbeGameQuestion::Safe {
            area,
            at,
        }),
        ("pictured", gates::ASK_WARM, &|at| {
            ProbeGameQuestion::Pictured { area, at }
        }),
        ("liquid", gates::ASK_WARM, &|at| ProbeGameQuestion::Liquid {
            area,
            at,
        }),
    ];
    let mut asked = Vec::new();
    for (kind, gate, of) in kinds {
        let questions = points
            .iter()
            .map(|&at| question(content, &of(at)))
            .collect::<Result<Vec<String>, String>>()?;
        asked.push(WarmQuestions {
            kind,
            gate,
            questions,
        });
    }
    let game = question(content, &ProbeGameQuestion::Game)?;
    asked.push(WarmQuestions {
        kind: "game",
        gate: gates::ASK_WARM,
        questions: vec![game; ASKED / 10],
    });
    Ok(asked)
}

/// The turn between points laid on a sunflower's spiral, spreading them evenly over a disc.
const GOLDEN_TURN: f64 = 2.399_963_229_728_653;

fn question(content: &Content, question: &ProbeGameQuestion) -> Result<String, String> {
    with_content(ContentScope::of(content), || {
        serde_json::to_string(question)
    })
    .0
    .map_err(|error| error.to_string())
}

/// The bytes of every file of the game at `folder`: all of it authored, as a game holds nothing
/// worked out from the rest.
fn authored_bytes(folder: &Path) -> u64 {
    walkdir::WalkDir::new(folder)
        .into_iter()
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Writes the largest file of the game at `folder` again as it is: one file changed, as far as
/// anything that checks the game by its files' times can tell, without changing the game.
fn touch_largest(folder: &Path) -> Result<(), String> {
    let largest = walkdir::WalkDir::new(folder)
        .into_iter()
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .max_by_key(|entry| entry.metadata().map_or(0, |metadata| metadata.len()))
        .ok_or("an empty game")?;
    let bytes = std::fs::read(largest.path()).map_err(|error| error.to_string())?;
    std::fs::write(largest.path(), bytes).map_err(|error| error.to_string())
}

pub fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    for entry in walkdir::WalkDir::new(from).into_iter().flatten() {
        let relative = entry
            .path()
            .strip_prefix(from)
            .map_err(|error| error.to_string())?;
        let target = to.join(relative);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target).map_err(|error| error.to_string())?;
        } else if entry.file_type().is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn rift() -> std::path::PathBuf {
    std::env::current_exe().expect("rift's own path")
}

/// A kind of question `rift ask` answers, by its name, and the question it asks at a point.
type AskedKind<'a> = (
    &'static str,
    Gate,
    &'a dyn Fn(Pos<Meters>) -> ProbeGameQuestion,
);
