//! The undo history on disk: a file of the user's for each game, one step a line, the first made
//! first. A line holds what takes its step back, so what was done outlives the session it was done
//! in.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use engine::core::content::{FolderReader, SETTINGS_FILE, table_of};
use engine::core::time::UnixMillis;
use serde::{Deserialize, Serialize};

use super::files::{FileBytes, FileChange, LaterHash, ProjectFiles, content_of};
use super::history::{
    EditStep, FileAfter, HeldAfter, MAX_BYTES, MAX_STEPS, RowSelection, StepVersion,
};
use super::save::{WriteRefusal, leads_outside, write_whole};
use super::scene_files::{self, scene_file, scene_kept_in};
use crate::doc::history::{SceneOps, SceneStep};
use crate::doc::ops::NodePath;
use crate::moves::PathMove;
use crate::tabs::EditorPage;

/// How much of the history file may be lines let go of before it is written again without them:
/// what keeps an edit from writing the whole of a long history again.
const LET_GO_BYTES: u64 = 8 * 1024 * 1024;

/// One line of the history file: a step, by what takes it back.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryLine {
    label: String,
    at: UnixMillis,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<HistoryFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scene: Vec<HistoryScene>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moves: Vec<PathMove>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<EditorPage>,
}

/// A file a step wrote: its bytes before it, none where it wasn't there, and the hash of its bytes
/// after it, none where the step took it away.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryFile {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<String>,
}

/// A scene file a step changed: the changes that take that back, and the hash of its bytes before
/// the step and after it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryScene {
    path: String,
    before: String,
    after: String,
    ops: Vec<JournalOp>,
}

/// A change made to a scene, as the history file keeps it: a node as its scene file writes it.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum JournalOp {
    Insert {
        at: NodePath,
        node: serde_json::Value,
    },
    Remove {
        at: NodePath,
    },
    Lift {
        at: NodePath,
        held: u32,
    },
    Land {
        at: NodePath,
        held: u32,
    },
    Replace {
        at: NodePath,
        node: serde_json::Value,
    },
    Rename {
        at: NodePath,
        name: Option<String>,
    },
}

/// What a history file held as its game was opened: the steps the game's files still read as the
/// last of left them.
pub struct HistoryRead {
    pub(super) steps: Vec<EditStep>,
    pub(super) keeper: HistoryKeeper,
    /// Whether the file is none this editor wrote, or was cut short.
    pub(super) broken: bool,
}

impl HistoryRead {
    /// Reads the history kept at `file` of the game whose files are `files`.
    pub fn of(file: PathBuf, root: &Path, files: &ProjectFiles) -> HistoryRead {
        let mut keeper = HistoryKeeper::at(file);
        let text = match std::fs::read(&keeper.file) {
            Ok(text) => text,
            Err(error) => {
                return HistoryRead {
                    steps: Vec::new(),
                    broken: error.kind() != ErrorKind::NotFound,
                    keeper,
                };
            }
        };
        let Some(lines) = lines_of(&text, root) else {
            return HistoryRead {
                steps: Vec::new(),
                broken: true,
                keeper,
            };
        };
        let offered = offered(&lines, |path| files.hash_of(path));
        let let_go = lines.len() - offered;
        keeper.let_go = lines[..let_go].iter().map(|line| line.bytes).sum();
        let mut steps = Vec::new();
        for line in lines.into_iter().skip(let_go) {
            let bytes = line.bytes;
            let step = line.step();
            keeper.lines.push_back(KeptLine {
                version: step.version,
                bytes,
            });
            steps.push(step);
        }
        HistoryRead {
            steps,
            keeper,
            broken: false,
        }
    }
}

/// How many of the last of `lines` can be gone back over, `now` telling the hash of a file as it
/// stands: each while every file it names reads as the step left it, or as the step after it that
/// wrote it found it.
fn offered(lines: &[LineRead], now: impl Fn(&str) -> Option<String>) -> usize {
    let mut found: HashMap<&str, Option<String>> = HashMap::new();
    for (count, read) in lines.iter().rev().take(MAX_STEPS).enumerate() {
        let line = &read.line;
        let left = line
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.after.clone()))
            .chain(
                (line.scene.iter()).map(|scene| (scene.path.as_str(), Some(scene.after.clone()))),
            );
        for (path, after) in left {
            if *found.entry(path).or_insert_with(|| now(path)) != after {
                return count;
            }
        }
        for (file, before) in line.files.iter().zip(&read.before) {
            let before = before.as_ref().map(|bytes| super::files::hash(bytes));
            found.insert(&file.path, before);
        }
        for scene in &line.scene {
            found.insert(&scene.path, Some(scene.before.clone()));
        }
    }
    lines.len().min(MAX_STEPS)
}

struct LineRead {
    line: HistoryLine,
    /// The bytes of each of the line's files before the step.
    before: Vec<Option<FileBytes>>,
    bytes: u64,
}

/// The lines `text` holds, none when any is no line of a history of the game at `root`: one that
/// names a file outside the game is none, whoever wrote it.
fn lines_of(text: &[u8], root: &Path) -> Option<Vec<LineRead>> {
    let mut lines = Vec::new();
    for written in text.split_inclusive(|byte| *byte == b'\n') {
        let line: HistoryLine = serde_json::from_slice(written.strip_suffix(b"\n")?).ok()?;
        let named = (line.files.iter().map(|file| &file.path))
            .chain(line.scene.iter().map(|scene| &scene.path));
        for path in named {
            if leads_outside(root, path) {
                return None;
            }
        }
        if line
            .scene
            .iter()
            .any(|scene| scene_kept_in(&scene.path).is_none())
        {
            return None;
        }
        let before = line
            .files
            .iter()
            .map(|file| match &file.before {
                Some(text) => STANDARD.decode(text).ok().map(|bytes| Some(bytes.into())),
                None => Some(None),
            })
            .collect::<Option<Vec<Option<FileBytes>>>>()?;
        lines.push(LineRead {
            line,
            before,
            bytes: written.len() as u64,
        });
    }
    Some(lines)
}

impl LineRead {
    fn step(self) -> EditStep {
        let LineRead { line, before, .. } = self;
        let selection = line
            .files
            .iter()
            .map(|file| file.path.as_str())
            .chain(
                line.scene
                    .iter()
                    .filter_map(|scene| scene_kept_in(&scene.path)),
            )
            .find_map(selecting)
            .unwrap_or_default();
        let (before, after) = line
            .files
            .into_iter()
            .zip(before)
            .map(|(file, bytes)| {
                let was = FileChange {
                    file: file.path.clone(),
                    bytes,
                };
                let after = FileAfter {
                    file: file.path,
                    held: HeldAfter::Hash(file.after),
                };
                (was, after)
            })
            .unzip();
        let scenes = line
            .scene
            .into_iter()
            .filter_map(|scene| {
                Some(SceneStep {
                    bundle: scene_kept_in(&scene.path)?.to_owned(),
                    ops: SceneOps::Kept(scene.ops),
                    before: None,
                    after: None,
                    before_hash: LaterHash::known(Some(scene.before)),
                    after_hash: LaterHash::known(Some(scene.after)),
                    original: None,
                })
            })
            .collect();
        EditStep {
            label: line.label.clone(),
            words: line.label,
            before,
            after,
            scenes,
            moves: line.moves,
            leaves_out: false,
            page: line.page,
            selection,
            camera: None,
            at: SystemTime::UNIX_EPOCH + Duration::from_millis(line.at.0),
            version: StepVersion::new(),
        }
    }
}

/// What taking back a step that wrote `file` selects.
fn selecting(file: &str) -> Option<RowSelection> {
    if file == SETTINGS_FILE {
        return Some(RowSelection::game());
    }
    let (table, path) = content_of(file).or_else(|| Some((table_of(file)?, file)))?;
    Some(RowSelection::row(table, path))
}

/// Keeps the history file of an open game holding the steps that stand, each edit writing only what
/// it adds.
pub struct HistoryKeeper {
    file: PathBuf,
    /// The lines the file holds, after those let go of at its start.
    lines: VecDeque<KeptLine>,
    let_go: u64,
}

struct KeptLine {
    version: StepVersion,
    bytes: u64,
}

impl HistoryKeeper {
    pub fn at(file: PathBuf) -> HistoryKeeper {
        HistoryKeeper {
            file,
            lines: VecDeque::new(),
            let_go: 0,
        }
    }

    pub(super) fn file(&self) -> &Path {
        &self.file
    }

    /// Has the file hold `steps`: the lines of steps that no longer stand are cut off its end, and
    /// those of steps made since are added. A step no line can hold ends what can be gone back
    /// over, so nothing before it is kept either.
    pub(super) fn keep(
        &mut self,
        steps: &[Arc<EditStep>],
        files: &ProjectFiles,
        reader: &FolderReader,
    ) -> Result<(), WriteRefusal> {
        let kept = self.kept_of(steps);
        let mut added = Vec::new();
        for step in &steps[kept..] {
            match line_of(step, files, reader) {
                Some(line) => {
                    self.lines.push_back(KeptLine {
                        version: step.version,
                        bytes: line.len() as u64,
                    });
                    added.extend(line);
                }
                None => {
                    self.lines.clear();
                    self.let_go = 0;
                    added.clear();
                }
            }
        }
        let held = self.held() + self.let_go;
        while self.lines.len() > MAX_STEPS
            || (self.held() > MAX_BYTES as u64 && self.lines.len() > 1)
        {
            if let Some(line) = self.lines.pop_front() {
                self.let_go += line.bytes;
            }
        }
        self.write(held - added.len() as u64, &added)
            .map_err(|error| {
                // What the file holds is not known, so the next write starts it over.
                self.lines.clear();
                self.let_go = 0;
                WriteRefusal {
                    file: self.file.display().to_string(),
                    reason: error.to_string(),
                }
            })
    }

    /// Lets go of the lines of steps that are not of `steps` any more; answers how many of `steps`
    /// the file holds the lines of then, those before its first counted among them.
    fn kept_of(&mut self, steps: &[Arc<EditStep>]) -> usize {
        let first = steps.first().map(|step| step.version);
        while let Some(line) = self.lines.front()
            && Some(line.version) != first
            && !steps.iter().any(|step| step.version == line.version)
        {
            self.let_go += line.bytes;
            self.lines.pop_front();
        }
        let from = self
            .lines
            .front()
            .and_then(|line| steps.iter().position(|step| step.version == line.version));
        let Some(from) = from else {
            self.let_go = 0;
            return 0;
        };
        let alike = self
            .lines
            .iter()
            .zip(&steps[from..])
            .take_while(|(line, step)| line.version == step.version)
            .count();
        self.lines.truncate(alike);
        from + alike
    }

    fn held(&self) -> u64 {
        self.lines.iter().map(|line| line.bytes).sum()
    }

    /// Puts `added` after the first `at` bytes of the file, in place of the rest.
    fn write(&mut self, at: u64, added: &[u8]) -> std::io::Result<()> {
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.file)?;
        file.set_len(at)?;
        file.seek(SeekFrom::Start(at))?;
        file.write_all(added)?;
        file.sync_data()?;
        if self.let_go > LET_GO_BYTES {
            let mut held = Vec::new();
            let mut file = File::open(&self.file)?;
            file.seek(SeekFrom::Start(self.let_go))?;
            file.read_to_end(&mut held)?;
            write_whole(&self.file, &held.into())?;
            self.let_go = 0;
        }
        Ok(())
    }
}

/// The line that keeps `step`, with the newline that ends it: none when it can't be kept.
fn line_of(step: &EditStep, files: &ProjectFiles, reader: &FolderReader) -> Option<Vec<u8>> {
    let mut kept = Vec::new();
    for was in &step.before {
        let after = step.after.iter().find(|after| after.file == was.file)?;
        kept.push(HistoryFile {
            path: was.file.clone(),
            before: was.bytes.as_ref().map(|bytes| STANDARD.encode(bytes)),
            after: after.hash(),
        });
    }
    let mut scenes = Vec::new();
    for scene in &step.scenes {
        let path = scene_file(&scene.bundle);
        let (before, after) = (scene.before_hash.get()?, scene.after_hash.get()?);
        match &scene.original {
            Some(original)
                if !scene_files::writes_alike(files, reader, &scene.bundle, original) =>
            {
                kept.push(HistoryFile {
                    path,
                    before: Some(STANDARD.encode(original)),
                    after: Some(after),
                });
            }
            _ => scenes.push(HistoryScene {
                path,
                before,
                after,
                ops: match &scene.ops {
                    SceneOps::Held { ops, scope } => scene_files::journal_ops(ops, scope)?,
                    SceneOps::Kept(ops) => ops.clone(),
                },
            }),
        }
    }
    // A step holding a file both whole and by its scene's changes tells of no order between them.
    let mut named = HashSet::new();
    let once = (kept.iter().map(|file| file.path.as_str()))
        .chain(scenes.iter().map(|scene| scene.path.as_str()))
        .all(|path| named.insert(path));
    if !once {
        return None;
    }
    let line = HistoryLine {
        label: step.words.clone(),
        at: step.at.into(),
        files: kept,
        scene: scenes,
        moves: step.moves.clone(),
        page: step.page.clone(),
    };
    let mut line = serde_json::to_vec(&line).ok()?;
    line.push(b'\n');
    Some(line)
}
