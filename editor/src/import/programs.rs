//! Opening a model in the 3D program of whoever edits it, its export set up to write over the
//! game's file. How each program is started is data, a folder for each: the editor brings its own,
//! and its user's folder holds more. Never a game's folder, since a game is content from somebody
//! else and may not start programs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use include_dir::{Dir, include_dir};
use serde::Deserialize;

use crate::user::UserFolder;

static SHIPPED: Dir = include_dir!("$CARGO_MANIFEST_DIR/programs");

/// The file of a program's folder that says how it is started.
const SETUP: &str = "program.json";
/// The arguments that stand for the script beside the setup, and for the model.
const SCRIPT: &str = "{script}";
const MODEL: &str = "{model}";

/// How a 3D program is found and started.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramSetup {
    title: String,
    find: ProgramFind,
    /// The script beside this file it is started with.
    #[serde(default)]
    script: Option<String>,
    arguments: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramFind {
    /// What it goes by on the path.
    names: Vec<String>,
    /// Where else it may lie.
    #[serde(default)]
    places: Vec<PathBuf>,
}

/// A program found on this computer.
struct FoundProgram {
    file: PathBuf,
    title: String,
    arguments: Vec<String>,
    script: Option<PathBuf>,
}

/// A 3D program that models can be edited in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownProgram {
    pub title: String,
    pub file: PathBuf,
}

/// Every program found on this computer, the one that opens models where none is picked first; or
/// why what says how they are started doesn't read.
pub fn every_found(user: &UserFolder) -> Result<Vec<KnownProgram>, String> {
    let known = known_programs(user)?.into_iter();
    let found = known.filter_map(|(setup, _)| {
        Some(KnownProgram {
            file: lies_at(&setup)?,
            title: setup.title,
        })
    });
    let mut every: Vec<KnownProgram> = Vec::new();
    for program in found {
        if every.iter().all(|other| other.file != program.file) {
            every.push(program);
        }
    }
    Ok(every)
}

/// What the program `file` is called: by its setup where one knows it, else by its file.
pub fn title_of(user: &UserFolder, file: &Path) -> String {
    let known = known_programs(user).unwrap_or_default();
    let setup = known.into_iter().find(|(setup, _)| goes_by(setup, file));
    setup.map_or_else(|| goes_as(file).to_owned(), |(setup, _)| setup.title)
}

/// Opens `model` in the program `picked` in the settings, else in the first one found, and answers
/// what it is called; or why nothing started.
pub fn open(user: &UserFolder, picked: Option<&Path>, model: &Path) -> Result<String, String> {
    let known = known_programs(user)?;
    let program = match picked {
        Some(picked) => {
            let setup = known.into_iter().find(|(setup, _)| goes_by(setup, picked));
            match setup {
                Some((setup, folder)) => found(setup, &folder, picked.to_path_buf()),
                None => FoundProgram {
                    file: picked.to_path_buf(),
                    title: goes_as(picked).to_owned(),
                    arguments: vec![MODEL.to_owned()],
                    script: None,
                },
            }
        }
        None => known
            .into_iter()
            .find_map(|(setup, folder)| Some(found(setup.clone(), &folder, lies_at(&setup)?)))
            .ok_or("No 3D program was found on this computer")?,
    };
    let mut command = Command::new(&program.file);
    for argument in &program.arguments {
        match (argument.as_str(), &program.script) {
            (MODEL, _) => command.arg(model),
            (SCRIPT, Some(script)) => command.arg(script),
            (plain, _) => command.arg(plain),
        };
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{} didn't start: {error}", program.title))?;
    Ok(program.title)
}

fn found(setup: ProgramSetup, folder: &Path, file: PathBuf) -> FoundProgram {
    FoundProgram {
        file,
        script: setup.script.map(|script| folder.join(script)),
        title: setup.title,
        arguments: setup.arguments,
    }
}

/// The programs the user's folder knows, then those the editor brings, each with the folder its
/// script lies in.
fn known_programs(user: &UserFolder) -> Result<Vec<(ProgramSetup, PathBuf)>, String> {
    let shipped = user.shipped_programs_dir();
    std::fs::create_dir_all(&shipped)
        .and_then(|()| SHIPPED.extract(&shipped))
        .map_err(|error| format!("{}: {error}", shipped.display()))?;
    let mut known = Vec::new();
    for root in [user.programs_dir(), shipped] {
        let folders = std::fs::read_dir(&root).into_iter().flatten().flatten();
        let mut folders: Vec<PathBuf> = folders.map(|entry| entry.path()).collect();
        folders.sort();
        for folder in folders {
            let setup = folder.join(SETUP);
            let Ok(text) = std::fs::read(&setup) else {
                continue;
            };
            let read = serde_json::from_slice(&text)
                .map_err(|error| format!("{}: {error}", setup.display()))?;
            known.push((read, folder));
        }
    }
    Ok(known)
}

fn lies_at(setup: &ProgramSetup) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // One that isn't whole is looked for where the editor was started, which may be a game's folder.
    let folders = std::env::split_paths(&path).filter(|folder| folder.is_absolute());
    let folders: Vec<PathBuf> = folders.collect();
    let on_the_path = (setup.find.names.iter()).flat_map(|name| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        folders.iter().map(move |folder| folder.join(&file))
    });
    on_the_path
        .chain(setup.find.places.iter().cloned())
        .find(|file| file.is_file())
}

fn goes_by(setup: &ProgramSetup, file: &Path) -> bool {
    let name = goes_as(file);
    let mut names = setup.find.names.iter();
    names.any(|known| known.eq_ignore_ascii_case(name))
}

fn goes_as(file: &Path) -> &str {
    file.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
}
