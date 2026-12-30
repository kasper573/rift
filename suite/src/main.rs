//! Builds the test binaries `cargo test` would run with the arguments given, then runs them all at
//! once, as cargo would one after another: each from its package's folder, each line it prints shown
//! as it comes under the binary's name, so a run cut short tells how far each came. Fails if the
//! build or any binary fails.

use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::thread;

use cargo_metadata::Message;

fn main() -> ExitCode {
    let cargo_args: Vec<String> = std::env::args().skip(1).collect();
    let Some(binaries) = built(&cargo_args) else {
        return ExitCode::FAILURE;
    };
    let ran: Vec<(TestBinary, io::Result<ExitStatus>)> = thread::scope(|scope| {
        let running: Vec<_> = binaries
            .into_iter()
            .map(|binary| {
                scope.spawn(move || {
                    let ended = binary.run();
                    (binary, ended)
                })
            })
            .collect();
        running
            .into_iter()
            .map(|run| run.join().expect("a test binary's runner thread"))
            .collect()
    });
    let failed: Vec<String> = ran
        .into_iter()
        .filter_map(|(binary, ended)| match ended {
            Ok(status) if status.success() => None,
            Ok(status) => Some(format!("{}: {status}", binary.name)),
            Err(error) => Some(format!("{} didn't run: {error}", binary.name)),
        })
        .collect();
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        eprintln!("test binaries failed:");
        for told in failed {
            eprintln!("  {told}");
        }
        ExitCode::FAILURE
    }
}

struct TestBinary {
    /// Its package and its target, as `engine/content`.
    name: String,
    executable: PathBuf,
    folder: PathBuf,
}

impl TestBinary {
    /// Runs the binary to its end, showing what it prints meanwhile.
    fn run(&self) -> io::Result<ExitStatus> {
        let mut running = Command::new(&self.executable)
            .current_dir(&self.folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (stdout, stderr) = (running.stdout.take(), running.stderr.take());
        thread::scope(|scope| {
            scope.spawn(|| stdout.map(|printed| self.show(printed)));
            scope.spawn(|| stderr.map(|printed| self.show(printed)));
        });
        running.wait()
    }

    fn show(&self, printed: impl Read) {
        for line in BufReader::new(printed).split(b'\n').map_while(Result::ok) {
            println!("{}: {}", self.name, String::from_utf8_lossy(&line));
        }
    }
}

/// The test binaries of a `cargo test` with `cargo_args`, built; none if the build fails.
fn built(cargo_args: &[String]) -> Option<Vec<TestBinary>> {
    let mut build = Command::new("cargo")
        .arg("test")
        .args(cargo_args)
        .args(["--no-run", "--message-format=json-render-diagnostics"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("cargo starts");
    let messages = BufReader::new(build.stdout.take().expect("cargo's output"));
    let binaries = Message::parse_stream(messages)
        .filter_map(|message| match message.expect("a message from cargo") {
            Message::CompilerArtifact(artifact) if artifact.profile.test => {
                let executable = artifact.executable?;
                let folder = artifact.manifest_path.parent()?;
                Some(TestBinary {
                    name: format!("{}/{}", folder.file_name()?, artifact.target.name),
                    executable: executable.into(),
                    folder: folder.into(),
                })
            }
            _ => None,
        })
        .collect();
    build
        .wait()
        .expect("cargo finishes")
        .success()
        .then_some(binaries)
}
