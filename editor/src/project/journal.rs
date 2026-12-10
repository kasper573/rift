use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use engine::core::time::UnixMillis;
use serde::{Deserialize, Serialize};

use super::files::{FileBytes, FileChange, FileStamp, ProjectFiles, SceneCame};
use super::scene_files;
use crate::doc::ops::NodePath;
use crate::user::UserFolder;

const EVERY: Duration = Duration::from_secs(3);

/// How many bytes the journal grows to before it is begun anew, each unsaved file in it whole once:
/// what keeps a long session's journal, which otherwise only grows, bounded.
const KEPT_BYTES: u64 = 256 * 1024 * 1024;

/// Where the unsaved files of a folder are kept as they are edited, so a session that ends without
/// saving them can bring them back. It only grows by what changed since it was last written to: a
/// scene by the changes made to it, however large it is, while they are kept
/// ([`ProjectFiles::came_since`]), and any other file whole. It is written on a thread of its own,
/// in the order asked, so keeping it never holds up a frame.
pub struct RecoveryJournal {
    last: Option<Instant>,
    /// Which change of the files the journal was last asked to keep.
    kept: Option<JournalRevision>,
    /// What the journal holds each unsaved file as: the entry it is the same as, none for a file
    /// taken away.
    journaled: HashMap<String, Option<FileStamp>>,
    /// How many bytes the journal holds on disk.
    length: Arc<AtomicU64>,
    writer: Option<(Sender<JournalWork>, JoinHandle<()>)>,
}

/// A change of the files and of what the editor knows of the disk, as [`RecoveryJournal::due`]
/// tells them apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct JournalRevision {
    pub files: u64,
    pub disk: u64,
}

/// What the journal is of: the build and content version that wrote it, and the folder.
pub struct JournalHead {
    pub build: String,
    pub content_version: String,
    pub folder: PathBuf,
}

enum JournalWork {
    /// Records to add, to a journal begun anew when `anew`.
    Add {
        anew: bool,
        records: Box<dyn FnOnce() -> Vec<JournalRecord> + Send>,
    },
    Clear,
}

/// What a journal holds once it is read: the unsaved files as the session last kept them.
#[derive(Serialize, Deserialize)]
pub struct RecoveryJournalData {
    pub build: String,
    pub content_version: String,
    pub folder: PathBuf,
    pub written: UnixMillis,
    pub files: Vec<RecoveryJournalFile>,
}

/// An unsaved file as the journal keeps it: written whole, then its scene changed by `scene`; or,
/// with nothing written, the file on disk changed by `scene`, or taken away when `scene` holds no
/// changes. `base` is the hash of the file on disk it was edited from.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RecoveryJournalFile {
    pub path: String,
    pub base: Option<String>,
    pub bytes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene: Vec<JournalOp>,
}

/// A change made to a scene, as the journal keeps it: a node as its scene file writes it.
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
    SetHead {
        at: NodePath,
        label: Option<String>,
        hidden: bool,
        locked: bool,
    },
}

/// One line of the journal.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum JournalRecord {
    Began {
        build: String,
        content_version: String,
        folder: PathBuf,
        written: UnixMillis,
    },
    File(RecoveryJournalFile),
    /// Changes made to the scene file at `path`, over the file `over` names.
    Scene {
        path: String,
        over: Over,
        ops: Vec<JournalOp>,
    },
    /// The file at `path` stands on disk as it is edited: nothing of it is unsaved.
    Saved {
        path: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum Over {
    /// The file on disk, of the hash `base` when there is one.
    Disk { base: Option<String> },
    /// The file as the journal last held it.
    Journaled,
}

/// What the journal is to add of an unsaved file.
enum Plan {
    Whole(String),
    Scene {
        path: String,
        over_disk: bool,
        came: Vec<Arc<SceneCame>>,
    },
    Saved(String),
}

impl RecoveryJournal {
    pub fn for_folder(user: &UserFolder, folder: &Path) -> RecoveryJournal {
        let _ = std::fs::create_dir_all(user.journal_dir());
        let (sender, work) = mpsc::channel();
        let written = file_for(user, folder);
        let length = Arc::new(AtomicU64::new(0));
        let told = length.clone();
        let writer = engine::core::work::service(move || {
            for work in work {
                match work {
                    JournalWork::Add { anew, records } => {
                        let held = add_records(&written, anew, &records());
                        told.store(held, Ordering::Relaxed);
                    }
                    JournalWork::Clear => {
                        let _ = std::fs::remove_file(&written);
                        told.store(0, Ordering::Relaxed);
                    }
                }
            }
        });
        RecoveryJournal {
            last: None,
            kept: None,
            journaled: HashMap::new(),
            length,
            writer: Some((sender, writer)),
        }
    }

    /// Whether the journal is due to keep the files as they stand at `revision`: they changed
    /// since it last kept them, and it hasn't kept them for a while.
    pub fn due(&self, revision: JournalRevision) -> bool {
        self.kept != Some(revision) && self.last.is_none_or(|last| last.elapsed() >= EVERY)
    }

    /// Keeps `unsaved`, the files of `files` that differ from disk, as they stand at `revision`:
    /// adds to the journal only what changed since it last kept them.
    pub fn keep(
        &mut self,
        revision: JournalRevision,
        files: &ProjectFiles,
        unsaved: &[String],
        head: JournalHead,
    ) {
        if unsaved.is_empty() {
            self.clear();
            return;
        }
        self.kept = Some(revision);
        let anew = self.journaled.is_empty() || self.length.load(Ordering::Relaxed) > KEPT_BYTES;
        if anew {
            self.journaled.clear();
        }
        let still: HashSet<&str> = unsaved.iter().map(String::as_str).collect();
        let mut plans: Vec<Plan> = self
            .journaled
            .keys()
            .filter(|path| !still.contains(path.as_str()))
            .map(|path| Plan::Saved(path.clone()))
            .collect();
        self.journaled
            .retain(|path, _| still.contains(path.as_str()));
        for path in unsaved {
            let now = files.same_as(path);
            let was = self.journaled.insert(path.clone(), now);
            if was == Some(now) {
                continue;
            }
            let came = match was {
                Some(Some(was)) => files.came_since(path, was).map(|came| (false, came)),
                Some(None) => None,
                None => files
                    .saved_as(path)
                    .and_then(|disk| files.came_since(path, disk))
                    .map(|came| (true, came)),
            };
            plans.push(match came {
                Some((over_disk, came)) => Plan::Scene {
                    path: path.clone(),
                    over_disk,
                    came,
                },
                None => Plan::Whole(path.clone()),
            });
        }
        let files = files.clone();
        self.send(JournalWork::Add {
            anew,
            records: Box::new(move || {
                let mut records = Vec::new();
                if anew {
                    records.push(JournalRecord::Began {
                        build: head.build,
                        content_version: head.content_version,
                        folder: head.folder,
                        written: SystemTime::now().into(),
                    });
                }
                records.extend(plans.into_iter().map(|plan| record_of(&files, plan)));
                records
            }),
        });
    }

    /// Writes the journal anew, holding the files `data` makes, as they stand at `revision`.
    pub fn write(
        &mut self,
        revision: JournalRevision,
        data: impl FnOnce() -> RecoveryJournalData + Send + 'static,
    ) {
        self.kept = Some(revision);
        self.journaled.clear();
        self.send(JournalWork::Add {
            anew: true,
            records: Box::new(move || {
                let data = data();
                std::iter::once(JournalRecord::Began {
                    build: data.build,
                    content_version: data.content_version,
                    folder: data.folder,
                    written: data.written,
                })
                .chain(data.files.into_iter().map(JournalRecord::File))
                .collect()
            }),
        });
    }

    pub fn clear(&mut self) {
        self.kept = None;
        self.journaled.clear();
        self.send(JournalWork::Clear);
    }

    fn send(&mut self, work: JournalWork) {
        self.last = Some(Instant::now());
        if let Some((sender, _)) = &self.writer {
            let _ = sender.send(work);
        }
    }

    pub fn recover(user: &UserFolder, folder: &Path) -> Option<RecoveryJournalData> {
        RecoveryJournal::read(&file_for(user, folder))
    }

    /// The journal at `file`, as far as it was written whole: a line cut short where its session
    /// ended mid-write ends it.
    pub fn read(file: &Path) -> Option<RecoveryJournalData> {
        let mut data: Option<RecoveryJournalData> = None;
        let mut files: BTreeMap<String, RecoveryJournalFile> = BTreeMap::new();
        for line in BufReader::new(File::open(file).ok()?).lines() {
            let Some(record) = line
                .ok()
                .and_then(|line| serde_json::from_str::<JournalRecord>(&line).ok())
            else {
                break;
            };
            match record {
                JournalRecord::Began {
                    build,
                    content_version,
                    folder,
                    written,
                } => {
                    files.clear();
                    data = Some(RecoveryJournalData {
                        build,
                        content_version,
                        folder,
                        written,
                        files: Vec::new(),
                    });
                }
                JournalRecord::File(file) => {
                    files.insert(file.path.clone(), file);
                }
                JournalRecord::Scene { path, over, ops } => match over {
                    Over::Disk { base } => {
                        files.insert(
                            path.clone(),
                            RecoveryJournalFile {
                                path,
                                base,
                                bytes: None,
                                scene: ops,
                            },
                        );
                    }
                    Over::Journaled => match files.get_mut(&path) {
                        Some(file) => file.scene.extend(ops),
                        None => break,
                    },
                },
                JournalRecord::Saved { path } => {
                    files.remove(&path);
                }
            }
        }
        let mut data = data?;
        data.files = files.into_values().collect();
        Some(data)
    }

    /// Moves the folder's journal out of the way of the next one, keeping it beside it. Gives
    /// where it went.
    pub(crate) fn set_aside(user: &UserFolder, folder: &Path) -> Option<PathBuf> {
        let file = file_for(user, folder);
        let aside = file.with_extension("json.old");
        std::fs::rename(&file, &aside).ok().map(|()| aside)
    }
}

impl RecoveryJournalFile {
    pub fn of(path: &str, base: Option<&str>, bytes: Option<&FileBytes>) -> RecoveryJournalFile {
        RecoveryJournalFile {
            path: path.to_owned(),
            base: base.map(str::to_owned),
            bytes: bytes.map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes)),
            scene: Vec::new(),
        }
    }

    /// Whether the file is taken away.
    pub fn removed(&self) -> bool {
        self.bytes.is_none() && self.scene.is_empty()
    }

    /// Whether the file on disk is no longer the one the journaled bytes were edited from, given
    /// the hash of the one there now.
    pub(crate) fn changed_on_disk(&self, now: Option<&str>) -> bool {
        self.base.as_deref() != now
    }

    /// The file written whole, or taken away, as the journal keeps it before any change to its
    /// scene: none where the journal keeps only changes to the file on disk.
    pub(crate) fn whole(&self) -> Option<FileChange> {
        let bytes = match &self.bytes {
            Some(text) => Some(FileBytes::from(
                base64::engine::general_purpose::STANDARD
                    .decode(text)
                    .ok()?,
            )),
            None if self.scene.is_empty() => None,
            None => return None,
        };
        Some(FileChange {
            file: self.path.clone(),
            bytes,
        })
    }
}

// What was asked of the journal is on disk once it is let go of.
impl Drop for RecoveryJournal {
    fn drop(&mut self) {
        if let Some((sender, writer)) = self.writer.take() {
            drop(sender);
            let _ = writer.join();
        }
    }
}

/// The record that keeps what `plan` says of `files`: a scene's changes as its scene file writes
/// their nodes, or the file whole where they don't write.
fn record_of(files: &ProjectFiles, plan: Plan) -> JournalRecord {
    let whole = |path: String| {
        JournalRecord::File(RecoveryJournalFile::of(
            &path,
            files.disk_hash(&path).as_deref(),
            files.get(&path).as_ref(),
        ))
    };
    match plan {
        Plan::Whole(path) => whole(path),
        Plan::Saved(path) => JournalRecord::Saved { path },
        Plan::Scene {
            path,
            over_disk,
            came,
        } => {
            let ops: Option<Vec<JournalOp>> = came
                .iter()
                .map(|came| scene_files::journal_ops(&came.ops, &came.scope))
                .collect::<Option<Vec<_>>>()
                .map(|ops| ops.into_iter().flatten().collect());
            match ops {
                Some(ops) => JournalRecord::Scene {
                    over: if over_disk {
                        Over::Disk {
                            base: files.disk_hash(&path),
                        }
                    } else {
                        Over::Journaled
                    },
                    path,
                    ops,
                },
                None => whole(path),
            }
        }
    }
}

/// Adds `records` to the journal at `file`, begun anew when `anew`; answers how many bytes it
/// holds after.
fn add_records(file: &Path, anew: bool, records: &[JournalRecord]) -> u64 {
    let opened = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(anew)
        .append(!anew)
        .open(file);
    if let Ok(opened) = opened {
        let mut out = BufWriter::new(opened);
        for record in records {
            if let Ok(line) = serde_json::to_string(record) {
                let _ = writeln!(out, "{line}");
            }
        }
        let _ = out.flush();
    }
    std::fs::metadata(file).map_or(0, |metadata| metadata.len())
}

fn file_for(user: &UserFolder, folder: &Path) -> PathBuf {
    user.journal_dir()
        .join(format!("{}.json", UserFolder::folder_key(folder)))
}
