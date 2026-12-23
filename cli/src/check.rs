use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use engine::core::content::files::fields_file;
use engine::core::content::{
    Content, FileHash, FileVersion, LoadPurpose, LoadWarnings, version, write,
};
use engine::core::derived::{self, DerivedKey, DerivedStore};
use engine::core::timeline;
use engine::core::vfx;
use engine::systems::actor::model::{ActorModel, ModelDef};
use engine::systems::actor::skeleton::{SkeletonDef, SkeletonId};
use engine::systems::actor::stance;
use engine::systems::item::ItemDef;
use engine::systems::{GameSettings, registry};
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::folder;

/// Exits with an error when the game folder isn't whole: it must load as a game, and every file of
/// a kind the editor writes must read exactly as the editor writes it, so saving the game in the
/// editor changes only what was edited.
pub fn run(game: &Path, timings: Option<&Path>) {
    let checked = timeline::time("check: files listed", || CheckedWhole::of(game));
    let kept = timeline::time("check: earlier check looked up", || {
        checked.as_ref().and_then(CheckedWhole::kept)
    });
    let again = kept.is_some();
    let (warnings, problems) = match kept {
        Some(warnings) => (warnings, Vec::new()),
        None => problems(game),
    };
    for warning in &warnings {
        println!("warning: {warning}");
    }
    if problems.is_empty() {
        if let Some(checked) = checked.filter(|_| !again) {
            timeline::time("check: check kept", || checked.keep(&warnings));
        }
        println!(
            "{}: loads whole, every file as the editor writes it",
            game.display()
        );
        tell(timings);
        return;
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    eprintln!("\n{}: {} problem(s)", game.display(), problems.len());
    tell(timings);
    std::process::exit(1);
}

/// Rewrites every file of the game that doesn't read as the editor writes it, as the editor writes
/// it: what each holds stays, only its layout changes.
pub fn format(game: &Path) {
    let content =
        folder::load(game, "format", LoadPurpose::Play).unwrap_or_else(|report| panic!("{report}"));
    let rewritten = as_the_editor_writes(game, content);
    for file in &rewritten.differing {
        fs::write(game.join(file), rewritten.editors(file)).expect("a rewritten file of the game");
    }
    println!(
        "{}: {} file(s) rewritten as the editor writes them",
        game.display(),
        rewritten.differing.len()
    );
}

/// Writes what the check spent its time on to `timings`, where it was asked to.
fn tell(timings: Option<&Path>) {
    if let Some(timings) = timings {
        let told = serde_json::to_vec_pretty(&timeline::told()).expect("a timeline serializes");
        fs::write(timings, told).expect("write the check's timings");
    }
}

/// The loader's warnings about the game at `game`, the designer's to accept, and every problem
/// it has.
fn problems(game: &Path) -> (Vec<String>, Vec<String>) {
    let mut out = Vec::new();
    let loaded = timeline::time("check: game loaded", || {
        folder::load(game, "check", LoadPurpose::Check).and_then(Content::held)
    });
    let content = match loaded {
        Ok(content) => content,
        Err(report) => {
            out.push(format!("does not load:\n{report}"));
            return (Vec::new(), out);
        }
    };
    let warnings = content
        .built::<LoadWarnings>()
        .0
        .iter()
        .map(ToString::to_string)
        .collect();
    timeline::time("check: bodies", || check_bodies(&content, &mut out));
    timeline::time("check: shaders", || check_shaders(&content, &mut out));
    let rewritten = as_the_editor_writes(game, content);
    for file in &rewritten.unwritten {
        out.push(format!("{file}: a file the editor never writes"));
    }
    for file in &rewritten.differing {
        let ours = fs::read(game.join(file)).expect("a file of the game");
        out.push(format!(
            "{file}: not as the editor writes it, {}",
            first_difference(
                &String::from_utf8_lossy(&ours),
                &String::from_utf8_lossy(&rewritten.editors(file))
            )
        ));
    }
    (warnings, out)
}

/// Every shader that doesn't compile as the client compiles it, in a pass it draws in.
fn check_shaders(content: &Content, out: &mut Vec<String>) {
    for failed in vfx::compile::uncompiled(content, content.built::<GameSettings>().look) {
        out.push(format!(
            "{}: does not compile in its {} pass: {}",
            fields_file(failed.shader.path(content)),
            failed.pass,
            failed.message
        ));
    }
}

/// The game as the editor writes it, beside the game as it is.
struct Rewritten {
    scratch: tempfile::TempDir,
    /// Files of the kinds the editor writes that it doesn't write.
    unwritten: Vec<String>,
    /// Files the editor writes otherwise than the game has them.
    differing: Vec<String>,
}

impl Rewritten {
    fn editors(&self, file: &str) -> Vec<u8> {
        fs::read(self.scratch.path().join(file)).expect("a written file")
    }
}

fn as_the_editor_writes(game: &Path, content: Content) -> Rewritten {
    let scratch = tempfile::tempdir().expect("a scratch folder to write the game into");
    let writer = timeline::time("check: written as the editor writes", || {
        write(registry(), content, scratch.path()).expect("write the game to the scratch folder")
    });
    let written: BTreeSet<String> = writer.written().iter().cloned().collect();
    let shipped = timeline::time("check: written kinds listed", || written_kinds(game));
    let differing = timeline::time("check: written files compared", || {
        written
            .intersection(&shipped)
            .filter(|file| {
                fs::read(game.join(file)).expect("a file of the game")
                    != fs::read(scratch.path().join(file)).expect("a written file")
            })
            .cloned()
            .collect()
    });
    Rewritten {
        unwritten: shipped.difference(&written).cloned().collect(),
        differing,
        scratch,
    }
}

/// What a game's bodies must be beyond what loads: every skeleton worn by a model, and a set on the
/// character's skeleton for every stance an item names, so no weapon falls back to the base set.
fn check_bodies(content: &Content, out: &mut Vec<String>) {
    let worn: BTreeSet<SkeletonId> = content
        .table::<ModelDef>()
        .rows()
        .map(|model| model.skeleton)
        .collect();
    for skeleton in content.table::<SkeletonDef>().ids() {
        if !worn.contains(&skeleton) {
            out.push(format!(
                "{}: no model wears this skeleton",
                skeleton.path(content)
            ));
        }
    }
    let first = content.built::<GameSettings>().player.first_class();
    let look = first.get(content).look.resolve(content);
    let body = ActorModel::get(content, look.model).skeleton();
    for item in content.table::<ItemDef>().ids() {
        let Some(stance) = stance::of_item(content, item) else {
            continue;
        };
        if body.def.set(stance).is_none() {
            out.push(format!(
                "{}: its stance {} has no set on the character's skeleton",
                item.path(content),
                stance.path(content)
            ));
        }
    }
}

/// Every file of the kinds the editor writes.
fn written_kinds(folder: &Path) -> BTreeSet<String> {
    WalkDir::new(folder)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let relative = entry.path().strip_prefix(folder).unwrap_or(entry.path());
            relative.to_string_lossy().replace('\\', "/")
        })
        .filter(|file| registry().writes(file))
        .collect()
}

fn first_difference(ours: &str, editors: &str) -> String {
    let mut ours_lines = ours.lines();
    let mut editors_lines = editors.lines();
    for line in 1.. {
        match (ours_lines.next(), editors_lines.next()) {
            (Some(a), Some(b)) if a == b => continue,
            (None, None) => break,
            (a, b) => {
                return format!(
                    "from line {line}: it has `{}` where the editor writes `{}`",
                    a.unwrap_or("the end"),
                    b.unwrap_or("the end")
                );
            }
        }
    }
    "in its line endings".to_owned()
}

/// A note in the derived store that this build checked the game in a folder whole and found no
/// problem, named by every file the folder holds as it is on disk, and another named by what each
/// holds: a check of the same folder with nothing changed, or only written again as it was, says
/// what that one said without loading the game again.
struct CheckedWhole {
    store: &'static DerivedStore,
    folder: PathBuf,
    files: Vec<String>,
    by_version: DerivedKey,
    by_bytes: OnceLock<Option<DerivedKey>>,
}

impl CheckedWhole {
    /// The notes for the game at `game` as it is now, where this program keeps a derived store.
    fn of(game: &Path) -> Option<CheckedWhole> {
        let store = derived::store()?;
        let mut files: Vec<(String, FileVersion)> = WalkDir::new(game)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .filter_map(|entry| {
                let relative = entry.path().strip_prefix(game).ok()?;
                let version = FileVersion::on_disk(&entry.metadata().ok()?);
                Some((relative.to_string_lossy().replace('\\', "/"), version))
            })
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let folder = game.canonicalize().ok()?;
        let by_version = named(
            "checked game",
            &folder,
            files
                .iter()
                .flat_map(|(file, version)| [file.as_bytes(), version.0.as_bytes()]),
        );
        Some(CheckedWhole {
            store,
            folder,
            files: files.into_iter().map(|(file, _)| file).collect(),
            by_version,
            by_bytes: OnceLock::new(),
        })
    }

    /// The warnings the check that left either note printed, where it left one.
    fn kept(&self) -> Option<Vec<String>> {
        let bytes = self.store.read(&self.by_version).or_else(|| {
            let bytes = self.store.read(self.by_bytes()?)?;
            self.store.write(&self.by_version, &bytes);
            Some(bytes)
        })?;
        serde_json::from_slice(&bytes).ok()
    }

    fn keep(&self, warnings: &[String]) {
        if let Ok(bytes) = serde_json::to_vec(warnings) {
            self.store.write(&self.by_version, &bytes);
            if let Some(by_bytes) = self.by_bytes() {
                self.store.write(by_bytes, &bytes);
            }
        }
    }

    /// The name of the note by what each file holds, none where a file can't be read.
    fn by_bytes(&self) -> Option<&DerivedKey> {
        self.by_bytes
            .get_or_init(|| {
                let hashes: Vec<String> = self
                    .files
                    .par_iter()
                    .map(|file| Some(FileHash::of(&fs::read(self.folder.join(file)).ok()?).hash))
                    .collect::<Option<_>>()?;
                Some(named(
                    "checked game holding",
                    &self.folder,
                    self.files
                        .iter()
                        .zip(&hashes)
                        .flat_map(|(file, hash)| [file.as_bytes(), hash.as_bytes()]),
                ))
            })
            .as_ref()
    }
}

/// The name of a note of `kind` about the game in `folder`, told by `files`.
fn named<'a>(kind: &str, folder: &'a Path, files: impl Iterator<Item = &'a [u8]>) -> DerivedKey {
    let named: Vec<&[u8]> = [
        version::build().as_bytes(),
        folder.as_os_str().as_encoded_bytes(),
    ]
    .into_iter()
    .chain(files)
    .collect();
    DerivedKey::of(kind, named)
}
