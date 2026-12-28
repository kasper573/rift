//! What names what among the files. An act notes what it did to a scene and leaves what that names to
//! the job that brings the game along; one that goes by the names itself before that job is done has
//! them read where it stands.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, PoisonError};

use engine::core::content::{Content, FolderReader, WholeRow, fields_file};
use engine::systems;

use super::files::{FileStamp, FilesStep};
use super::scene_files::{self, SceneChange, keeps_area_scene, scene_file, scene_kept_in};
use super::scene_versions::{NodesLed, NodesSince, SceneSide, SceneVersion};
use super::{LeftFiles, Project, ProjectFiles};
use crate::doc::NodesChanged;
use crate::pools::drop_in_background;
use crate::usages::ContentUsages;

/// What a folder holds, and what names what in it.
#[derive(Clone)]
pub(super) struct NamedFiles {
    pub files: ProjectFiles,
    pub usages: Arc<ContentUsages>,
}

/// A change done to a scene, which version of its file it leads from, the step the files were at
/// before it, and the files after it, which the bundle it leaves is of.
#[derive(Clone)]
pub(super) struct SceneDone {
    change: Arc<SceneChange>,
    from: Option<FileStamp>,
    was: FilesStep,
    files: ProjectFiles,
}

impl NamedFiles {
    /// These as `files` hold them, which `reader` reads. A scene only the changes `done` led to is told
    /// by what it named and what was changed in it, as reading all of it again tells.
    pub fn followed(
        &self,
        reader: &FolderReader,
        files: &ProjectFiles,
        done: &[SceneDone],
    ) -> NamedFiles {
        let mut usages = Cow::Borrowed(&*self.usages);
        let mut scenes = HashSet::new();
        for (file, changes) in led_there(done, &self.files, files) {
            let stamp = files.stamp_of(&file);
            let told = changes
                .iter()
                .try_fold(usages.as_ref().clone(), |named, done| {
                    named.after_scene(reader, &done.change, stamp)
                });
            if let Some(told) = told {
                scenes.insert(file);
                usages = Cow::Owned(told);
            }
        }
        let changed = files.changed_since(&self.files);
        let changed = changed.iter().filter(|file| !scenes.contains(*file));
        if let Some(read) = usages.following(reader, files, changed) {
            usages = Cow::Owned(read);
        }
        NamedFiles {
            files: files.clone(),
            usages: match usages {
                Cow::Borrowed(_) => self.usages.clone(),
                Cow::Owned(usages) => Arc::new(usages),
            },
        }
    }
}

impl Project {
    /// What names what as the files stand, for an act that changes whatever names a thing: `usages` is
    /// what the views show, which a job brings along once an act is done.
    pub(crate) fn usages_now(&self) -> Arc<ContentUsages> {
        if self.named.revision() == self.files.revision() {
            return self.usages.clone();
        }
        let mut read = (self.named_now.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(read) = &*read
            && read.files.revision() == self.files.revision()
        {
            return read.usages.clone();
        }
        let from = self.latest_named(read.take());
        let now = from.followed(&self.reader(), &self.files, &self.scenes_done);
        read.insert(now).usages.clone()
    }

    /// What names what among the latest files that was read for.
    pub(super) fn named_files(&self) -> NamedFiles {
        let read = self.named_now.lock();
        self.latest_named(read.unwrap_or_else(PoisonError::into_inner).clone())
    }

    fn latest_named(&self, read_now: Option<NamedFiles>) -> NamedFiles {
        let later = read_now.filter(|read| read.files.step() > self.named.step());
        later.unwrap_or_else(|| NamedFiles {
            files: self.named.clone(),
            usages: self.usages.clone(),
        })
    }

    /// Notes that each of `scenes` was done to its scene, which led from what the files `were` hold to
    /// how they stand, but for those of the files `written_whole`, and keeps each as the read of its
    /// bundle, so no view reads again what was just made.
    pub(super) fn note_scenes(
        &mut self,
        scenes: Vec<SceneChange>,
        were: &ProjectFiles,
        written_whole: &HashSet<String>,
    ) {
        let scenes: Vec<Arc<SceneChange>> = scenes.into_iter().map(Arc::new).collect();
        self.typed.keep_scenes(&self.files, &scenes);
        for change in scenes {
            let file = scene_file(&change.bundle);
            let version = |files: &ProjectFiles| files.scene_version(&change.bundle);
            if let Some((was, now)) = version(were).zip(version(&self.files)) {
                let nodes = Arc::new(change.changes.nodes());
                self.scene_versions.led(was, now, NodesLed::Edited(nodes));
            }
            if written_whole.contains(&file) {
                continue;
            }
            self.scenes_done.push(SceneDone {
                from: were.stamp_of(&file),
                was: were.step(),
                files: self.files.clone(),
                change,
            });
        }
    }

    /// What reads the files as they stand, taking what they hold still from all that was read of them
    /// already: what an act is worked out and checked with, so that it reads what it touches alone.
    pub(crate) fn holding_reader(&self) -> FolderReader {
        self.typed.tell_scenes(&self.files, || self.usages_now());
        self.typed.holding_reader(&self.files)
    }

    /// Has `left` hold each of `scenes`, among the rows `standing` reads of the files as they stand,
    /// as its change leaves it, so nothing reads it from its file.
    pub(super) fn hold_scenes(
        &self,
        standing: &FolderReader,
        left: &mut LeftFiles,
        scenes: &[SceneChange],
    ) {
        let changed = left.files.changed_since(&self.files);
        for scene in scenes.iter().filter(|scene| !scene.changes.is_empty()) {
            let reader = &left.reader;
            let names = || {
                let before = standing.held().read(standing, &scene.bundle)?.names;
                let after = self.usages_now().after_scene(reader, scene, None)?;
                scene_files::scene_names(&before, scene, &after)
            };
            let Some(names) = names() else {
                continue;
            };
            let whole = WholeRow {
                read: scene_files::scene_read(scene),
                names: Arc::new(names),
            };
            let file = scene_file(&scene.bundle);
            let others = changed.iter().filter(|changed| **changed != file);
            let others: Vec<String> = others.cloned().collect();
            let held = (reader.held()).with_edited((standing, reader), whole, &others);
            left.reader = Arc::new(reader.holding(held));
        }
    }

    /// What was done to the nodes of `bundle`'s scene since it was of the version `was`.
    pub fn nodes_since(&self, bundle: &str, was: SceneVersion) -> NodesSince {
        let now = self.files.scene_version(bundle);
        now.map_or(NodesSince::Unknown, |now| self.nodes_between(was, now))
    }

    /// What was done to the nodes of a scene from its version `was` to its version `now`.
    pub fn nodes_between(&self, was: SceneVersion, now: SceneVersion) -> NodesSince {
        self.scene_versions.between(was, now)
    }

    /// Whether it is still to be told of `bundle`'s scene which of its nodes are which of those it
    /// held.
    pub(crate) fn matches_nodes(&self, bundle: &str) -> bool {
        self.scene_versions.is_matching(bundle)
    }

    /// Whether which nodes of `bundle`'s scene are which of those it held is being found just now.
    pub(crate) fn is_matching_nodes(&self, bundle: &str) -> bool {
        self.scene_versions.is_under_way(bundle)
    }

    /// Whether which nodes of any scene are which of those it held is being found just now.
    pub(crate) fn is_matching_any(&self) -> bool {
        self.scene_versions.any_under_way()
    }

    /// Waits until what is being found of which nodes are which is.
    pub(crate) fn finish_matching(&mut self) {
        self.scene_versions.finish_matching(&self.work);
    }

    /// The scenes `files` change that `told` says nothing of, each by its bundle, with the version it
    /// is of and what reads it so.
    pub(super) fn written_otherwise<'f>(
        &self,
        files: impl IntoIterator<Item = &'f str>,
        told: &[SceneChange],
    ) -> Vec<(String, SceneSide)> {
        let is_told = |bundle: &str| {
            let mut told = told.iter();
            told.any(|change| change.bundle == bundle && !change.changes.is_empty())
        };
        let scenes = files.into_iter().filter_map(scene_kept_in);
        let sides = scenes
            .filter(|bundle| !is_told(bundle))
            .filter_map(|bundle| {
                let side = SceneSide {
                    version: self.files.scene_version(bundle)?,
                    reader: Arc::new(self.holding_reader()),
                };
                Some((bundle.to_owned(), side))
            });
        sides.collect()
    }

    /// Finds which nodes of each of `scenes`, as they were, are which now, where nothing tells.
    pub(super) fn match_scenes(&mut self, scenes: Vec<(String, SceneSide)>) {
        for (bundle, was) in scenes {
            let Some(version) = self.files.scene_version(&bundle) else {
                continue;
            };
            if let NodesSince::Unknown = self.nodes_between(was.version, version) {
                let reader = Arc::new(self.holding_reader());
                let now = SceneSide { version, reader };
                (self.scene_versions).match_nodes(&self.work, &bundle, was, now);
            }
        }
    }

    /// The nodes of `bundle`'s scene changed since the files were at `was`, where the latest edit is
    /// all that was done to them since.
    pub(crate) fn nodes_changed(&self, bundle: &str, was: FilesStep) -> Option<NodesChanged> {
        let last = self
            .scenes_done
            .iter()
            .rfind(|done| done.change.bundle == bundle)?;
        let is_all = last.was == was && last.files.step() == self.files.step();
        is_all.then(|| last.change.changes.nodes())
    }

    /// Goes by `named` from here on. What was last done to each scene stays, for the views that have
    /// yet to draw it.
    pub(super) fn name_as(&mut self, named: NamedFiles) {
        let step = named.files.step();
        let mut later: HashSet<String> = HashSet::new();
        let done = std::mem::take(&mut self.scenes_done).into_iter().rev();
        self.scenes_done = done
            .filter(|done| later.insert(done.change.bundle.clone()) || done.files.step() > step)
            .collect();
        self.scenes_done.reverse();
        let replaced = (
            std::mem::replace(&mut self.usages, named.usages),
            std::mem::replace(&mut self.named, named.files),
        );
        drop_in_background(replaced);
    }
}

/// The rows of the areas that only the changes `done` lead to from what `content` holds, the game of
/// the files `were` but for those left `behind`, to how `files`, which `reader` reads, hold them: each
/// as the last of them left it, with what it names, as `named` tells of its scene.
pub(super) fn scene_rows(
    reader: &FolderReader,
    (content, behind): (&Content, &BTreeSet<String>),
    (were, files): (&ProjectFiles, &ProjectFiles),
    done: &[SceneDone],
    named: &ContentUsages,
) -> Vec<WholeRow> {
    let changed = files.changed_since(were);
    let naming: Vec<&String> = (changed.iter())
        .filter(|file| systems::registry().names_content(file))
        .collect();
    let reads = |bundle: &String, file: &String| reader.read_from(file).contains(bundle);
    let rows = led_there(done, were, files).into_iter();
    let rows = rows.filter_map(|(file, changes)| {
        let last = *changes.last()?;
        let bundle = &last.change.bundle;
        if behind.contains(&file) || behind.contains(&fields_file(bundle)) {
            return None;
        }
        // The last change left the rest of the bundle as it stood by then.
        let since = files.changed_since(&last.files);
        let names_otherwise = |other: &&String| **other != file && reads(bundle, other);
        if naming.iter().any(names_otherwise) || since.iter().any(|other| reads(bundle, other)) {
            return None;
        }
        let mut names = content.row_names(bundle)?;
        for done in changes {
            names = Arc::new(scene_files::scene_names(&names, &done.change, named)?);
        }
        Some(WholeRow {
            read: scene_files::scene_read(&last.change),
            names,
        })
    });
    rows.collect()
}

/// The changes among `done`, of those done since `were`, that lead each area's scene from what it
/// holds to what `files` does, in turn, by its file: only of those nothing else led there.
fn led_there<'d>(
    done: &'d [SceneDone],
    were: &ProjectFiles,
    files: &ProjectFiles,
) -> BTreeMap<String, Vec<&'d SceneDone>> {
    let mut led: BTreeMap<String, (Option<FileStamp>, Vec<&SceneDone>)> = BTreeMap::new();
    let since = (done.iter()).filter(|done| done.files.step() > were.step());
    for done in since {
        let file = scene_file(&done.change.bundle);
        if !keeps_area_scene(&file) {
            continue;
        }
        let stood = were.stamp_of(&file);
        let (stands, changes) = (led.entry(file.clone())).or_insert_with(|| (stood, Vec::new()));
        if *stands == done.from {
            *stands = done.files.stamp_of(&file);
            changes.push(done);
        }
    }
    let there = led
        .into_iter()
        .filter(|(file, (stands, changes))| !changes.is_empty() && files.stamp_of(file) == *stands);
    there.map(|(file, (_, changes))| (file, changes)).collect()
}
