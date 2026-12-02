//! How long a game takes to be ready where it is loaded, as whoever waits on it waits: a server
//! until it takes players, `rift check` until it has checked the game, twice over as a designer
//! checks again after an edit, and `rift ask` until it answers its first question. Each is timed
//! as a process of its own, started from the binaries folder `rift` is in.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use engine::core::content::Content;
use engine::systems::probe::ProbeGameQuestion;

use super::report::LoadTiming;
use crate::binaries::{self, GAME_SERVER};
use crate::server::{Freeing, GameServer, bench_config};

/// Every load timed, in the order they ran, with `content` the game as the bench loaded it in
/// `loaded` seconds.
pub fn run(game: &Path, content: &Content, loaded: f64) -> Result<Vec<LoadTiming>, String> {
    let mut timings = vec![LoadTiming {
        name: "content".to_owned(),
        seconds: loaded,
        memory: None,
    }];
    let began = Instant::now();
    let server = GameServer::start(&binaries::beside(GAME_SERVER), Freeing::AtOnce, |run| {
        bench_config(game, run)
    });
    timings.push(LoadTiming {
        name: "server-boot".to_owned(),
        seconds: began.elapsed().as_secs_f64(),
        memory: Some(server.memory()),
    });
    drop(server);
    for name in ["check", "check-again"] {
        let began = Instant::now();
        let status = Command::new(rift())
            .arg("check")
            .arg(game)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| format!("rift check: {error}"))?;
        if !status.success() {
            return Err(format!("rift check failed on the game with {status}"));
        }
        timings.push(LoadTiming {
            name: name.to_owned(),
            seconds: began.elapsed().as_secs_f64(),
            memory: None,
        });
    }
    timings.push(LoadTiming {
        name: "ask".to_owned(),
        seconds: first_answer(game, content)?,
        memory: None,
    });
    for timing in &timings {
        println!("[load-bench] {:<14} {:>7.2} s", timing.name, timing.seconds);
    }
    Ok(timings)
}

/// Seconds from starting `rift ask` on the game until it answers what the game is.
fn first_answer(game: &Path, content: &Content) -> Result<f64, String> {
    let question = engine::core::content::with_content(
        engine::core::content::ContentScope::of(content),
        || serde_json::to_string(&ProbeGameQuestion::Game),
    )
    .0
    .map_err(|error| error.to_string())?;
    let began = Instant::now();
    let mut ask = Command::new(rift())
        .arg("ask")
        .arg(game)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("rift ask: {error}"))?;
    let mut stdin = ask.stdin.take().expect("rift ask's stdin");
    writeln!(stdin, "{question}").map_err(|error| format!("rift ask: {error}"))?;
    let mut answer = String::new();
    BufReader::new(ask.stdout.take().expect("rift ask's stdout"))
        .read_line(&mut answer)
        .map_err(|error| format!("rift ask: {error}"))?;
    let seconds = began.elapsed().as_secs_f64();
    drop(stdin);
    let _ = ask.wait();
    if answer.is_empty() {
        return Err("rift ask answered nothing".to_owned());
    }
    Ok(seconds)
}

fn rift() -> std::path::PathBuf {
    std::env::current_exe().expect("rift's own path")
}
