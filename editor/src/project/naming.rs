//! What names what among the files. An act notes what it did to a scene and leaves what that names to
//! the job that brings the game along; one that goes by the names itself before that job is done has
//! them read where it stands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError};

use engine::core::content::{Content, FolderReader, Reference, RowNames, WholeRow, fields_file};

use super::files::{FileStamp, FilesStep};
use super::scene_files::{self, SceneChange, keeps_area_scene, scene_file};
use super::{Project, ProjectFiles, drop_in_background};
use crate::usages::ContentUsages;

/// What a folder holds, and what names what in it.
#[derive(Clone)]
pub(super) struct NamedFiles {
    pub files: ProjectFiles,
    pub usages: Arc<ContentUsages>,
}

/// A change done to a scene, which versions of its file it leads from and to, and the step that did it.
#[derive(Clone)]
pub(super) struct SceneDone {
    change: Arc<SceneChange>,
    from: Option<FileStamp>,
    to: Option<FileStamp>,
    step: FilesStep,
}

/// What each scene names, by its file.
pub(super) type ScenesNaming = BTreeMap<String, Arc<[Reference]>>;

impl NamedFiles {
    /// These as `files` hold them, which `reader` reads, and what the scenes only the changes `done`
    /// led to name: told by what each named and what was changed in it, as reading all of it again
    /// tells.
    pub fn followed(
        &self,
        reader: &FolderReader,
        files: &ProjectFiles,
        done: &[SceneDone],
    ) -> (NamedFiles, ScenesNaming) {
        let mut scenes = ScenesNaming::new();
        for (file, changes) in led_there(done, &self.files, files) {
            let mut named: Arc<[Reference]> = self.usages.of_file(&file).into();
            let told = changes.iter().try_for_each(|change| {
                named = scene_files::scene_references(reader, &named, change)?.into();
                Some(())
            });
            scenes.extend(told.map(|()| (file, named)));
        }
        let changed = files.changed_since(&self.files);
        let told = |file: &str| scenes.get(file).cloned();
        let usages = self.usages.following(reader, files, &changed, told);
        let named = NamedFiles {
            files: files.clone(),
            usages: usages.map_or_else(|| self.usages.clone(), Arc::new),
        };
        (named, scenes)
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
        let (now, _) = from.followed(&self.reader(), &self.files, &self.scenes_done);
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
    /// how they stand, and keeps it as the read of its bundle, so no view reads again what was just
    /// made.
    pub(super) fn note_scenes(&mut self, scenes: Vec<SceneChange>, were: &ProjectFiles) {
        let rows = scenes
            .iter()
            .map(|scene| (scene_files::scene_read(scene), None));
        self.typed.keep(&self.files, rows);
        for change in scenes {
            let file = scene_file(&change.bundle);
            self.scenes_done.push(SceneDone {
                from: were.stamp_of(&file),
                to: self.files.stamp_of(&file),
                step: self.files.step(),
                change: Arc::new(change),
            });
        }
    }

    /// Goes by `named` from here on.
    pub(super) fn name_as(&mut self, named: NamedFiles) {
        let step = named.files.step();
        self.scenes_done.retain(|done| done.step > step);
        let replaced = (
            std::mem::replace(&mut self.usages, named.usages),
            std::mem::replace(&mut self.named, named.files),
        );
        drop_in_background(replaced);
    }
}

/// The rows of the areas that only the changes `done` lead to from what `content` holds, the game of
/// the files `were` but for those left `behind`, to how `files` hold them: each as the last of them
/// left it, with what it names, its scene naming `scenes`.
pub(super) fn scene_rows(
    (content, behind): (&Content, &BTreeSet<String>),
    (were, files): (&ProjectFiles, &ProjectFiles),
    done: &[SceneDone],
    scenes: &ScenesNaming,
) -> Vec<WholeRow> {
    let rows = led_there(done, were, files).into_iter();
    let rows = rows.filter_map(|(file, changes)| {
        let last = *changes.last()?;
        let rest = fields_file(&last.bundle);
        let is_behind = behind.contains(&file) || behind.contains(&rest);
        if is_behind || files.stamp_of(&rest) != were.stamp_of(&rest) {
            return None;
        }
        let now = scenes.get(&file)?;
        let mut names = RowNames::clone(content.row_names(&last.bundle)?.as_ref());
        for change in changes {
            names = scene_files::scene_names(&names, change, now)?;
        }
        Some(WholeRow {
            read: scene_files::scene_read(last),
            names: Arc::new(names),
        })
    });
    rows.collect()
}

/// The changes among `done` that lead each area's scene from what `were` holds to what `files` does,
/// in turn, by its file: only of those nothing else led there.
fn led_there<'d>(
    done: &'d [SceneDone],
    were: &ProjectFiles,
    files: &ProjectFiles,
) -> BTreeMap<String, Vec<&'d SceneChange>> {
    let mut led: BTreeMap<String, (Option<FileStamp>, Vec<&SceneChange>)> = BTreeMap::new();
    for SceneDone {
        change, from, to, ..
    } in done
    {
        let file = scene_file(&change.bundle);
        if !keeps_area_scene(&file) {
            continue;
        }
        let stood = were.stamp_of(&file);
        let (stands, changes) = led.entry(file).or_insert_with(|| (stood, Vec::new()));
        if *stands == *from {
            changes.push(change);
            *stands = *to;
        }
    }
    let there = led
        .into_iter()
        .filter(|(file, (stands, changes))| !changes.is_empty() && files.stamp_of(file) == *stands);
    there.map(|(file, (_, changes))| (file, changes)).collect()
}
