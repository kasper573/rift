mod clips;
pub mod files;
mod following;
mod gltfs;
pub mod history;
mod index;
pub mod journal;
pub mod kept;
pub mod lent;
pub mod lock;
mod naming;
mod pictured;
pub mod save;
pub(crate) mod scene_files;
mod scene_versions;
mod stated;
mod step_words;
mod typed;
pub mod watch;

use self::history::{FileAfter, HeldAfter, LaterEdit, StepVersion};
pub use clips::clip_of;
pub use files::{
    FileBytes, FileChange, FileStamp, FilesHeld, FilesStep, LaterHash, OnDisk, ProjectFiles, hash,
    json_bytes,
};
pub use gltfs::GltfCache;
pub use history::{EditHistory, EditStep, RowSelection};
pub use kept::KeptModels;
pub(crate) use kept::size_of;
use lent::LentModels;
pub use pictured::{PicturedScene, SceneShown, ScenesShown};
pub use scene_files::SceneChange;
pub(crate) use scene_files::{file_pointer, keeps_area_scene, scene_file, scene_kept_in};
use scene_versions::SceneVersions;
pub(crate) use scene_versions::{NodesFound, SceneFrom};
pub use scene_versions::{NodesLed, NodesSince, SceneVersion};
pub(crate) use stated::StatedFile;
pub use typed::IdPaths;

use rayon::prelude::*;
use std::any::Any;
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use engine::core::content::ErrorPlace::WholeFile;
use engine::core::content::check::RowError;
use engine::core::content::files::with_fields;
use engine::core::content::sync::AssetCopies;
use engine::core::content::{
    BundlePartLists, CheckedFiles, Content, ContentFile, ContentFolder, ContentId, ContentProblem,
    FieldsFile, FileHashes, FolderReader, LoadError, LoadPurpose, LoadReport, LoadWarnings,
    MISSING_FILE, MadeBefore, NEEDED, RULES_FILE, ReadSoFar, RuleLists, RuleRows, SETTINGS,
    SETTINGS_FILE, SpareDefault, Unreadable, Weight, WholeRow, WrittenFiles, fields_file,
    identified, parent_of, table_of,
};
use engine::core::content::{gltf, media};
use engine::core::jobs::Handoff;
use engine::core::par;
use engine::core::timeline;
use engine::core::vfx::CompiledVfxShaders;
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep};
use engine::systems::area::{self, AreaDef, AreaId, AreaWork};
use engine::systems::probe::EditorSaved;
use engine::systems::{self, GameSettings};

use self::clips::HeldClips;
use self::files::{DecodedSize, JudgedFiles, content_holding, content_of};
use self::following::{BringingTask, CatchingUpTask};
use self::journal::{HistoryKeeper, HistoryRead};
use self::naming::{NamedFiles, SceneDone};
use self::pictured::PicturedScenes;
use self::save::{HistoryKept, WriteRefusal, Writing, WritingDone};
use self::stated::StatedNodes;
use self::watch::FolderChange;
use crate::busy::Progress;
use crate::doc::SceneChanges;
use crate::doc::history::{SceneOps, SceneStep};
use crate::inbox::ChannelInbox;
use crate::landing::PagePlace;
use crate::meant::KindReach;
use crate::moves::PathMove;
use crate::names::title_of_file;
use crate::overview::{GameOverview, KeptOverview};
use crate::pools::{PooledWork, drop_in_background};
use crate::rules;
use crate::scene_places::ScenePlaces;
use crate::schema::SchemaShapes;
use crate::tabs::EditorPage;
use crate::unused::UnusedContent;
use crate::usages::{ContentUsage, ContentUsages, PathUses, is_model};
use crate::views::area::nodes::SceneBundle;
use ui::words;

#[derive(Clone, Debug, Default)]
pub struct ContentEdit {
    pub label: String,
    pub changes: Vec<FileChange>,
    /// The scenes it changes, each as its bundle reads after it: written to their files only once
    /// something reads them.
    pub scenes: Vec<SceneChange>,
    /// The nodes of areas' scenes it states anew, by area: among the files it leaves, which can
    /// call what they name otherwise.
    nodes: BTreeMap<String, StatedNodes>,
    pub merge: bool,
    /// The label of the last step this edit joins, taking its own label, when that step is still
    /// the last one made.
    pub amends: Option<String>,
    /// Where it takes what moves.
    pub moves: Vec<PathMove>,
    /// Whether it leaves things without what they named, so that it is judged by itself.
    pub leaves_out: bool,
    /// The files it holds as they are to be: those the game's own writer made, and one put back
    /// as it last was. Every other file the game writes as JSON is laid out as that writer does
    /// when the edit is prepared, so that whatever an act puts into a file, the file reads as the
    /// game writes it.
    as_is: BTreeSet<String>,
}

impl ContentEdit {
    pub fn new(label: impl Into<String>) -> ContentEdit {
        ContentEdit {
            label: label.into(),
            changes: Vec::new(),
            scenes: Vec::new(),
            nodes: BTreeMap::new(),
            merge: false,
            amends: None,
            moves: Vec::new(),
            leaves_out: false,
            as_is: BTreeSet::new(),
        }
    }

    /// Changes the scene of the bundle at `bundle` as `changes` did, leaving it as `scene` holds
    /// it, its ids among `reader`'s paths; or says why it doesn't write.
    pub fn change_scene(
        &mut self,
        reader: &FolderReader,
        bundle: &str,
        scene: SceneBundle,
        changes: SceneChanges,
    ) -> Result<&mut ContentEdit, String> {
        let change = SceneChange::of(reader, bundle, scene, changes)?;
        self.scenes.retain(|known| known.bundle != bundle);
        self.scenes.push(change);
        Ok(self)
    }

    pub fn merging(mut self) -> ContentEdit {
        self.merge = true;
        self
    }

    pub(crate) fn amending(mut self, step: &str) -> ContentEdit {
        self.amends = Some(step.to_owned());
        self
    }

    /// Writes `file` with what `bytes` hold: where it is a file the game writes, as JSON or as the
    /// fields code opens with, laid out as the game writes it once the edit is prepared.
    pub fn write(&mut self, file: impl Into<String>, bytes: FileBytes) -> &mut ContentEdit {
        self.put(file.into(), Some(bytes))
    }

    /// Writes `file` with the very `bytes` given: those the game's own writer made, those the file
    /// held before, for one put back as it was, or the text of a file as its designer types it.
    pub(crate) fn write_as_is(&mut self, file: String, bytes: FileBytes) -> &mut ContentEdit {
        self.write(file.clone(), bytes);
        self.as_is.insert(file);
        self
    }

    /// Takes in `files`, the files of a thing as the game's own writer made them.
    pub(crate) fn take_written(&mut self, files: WrittenFiles) -> &mut ContentEdit {
        for (file, bytes) in files.files {
            self.write_as_is(file, FileBytes::from(bytes));
        }
        for file in files.removed {
            self.remove(file);
        }
        self
    }

    /// Takes in `settings`, the game's settings file as the game's own writer made it.
    pub(crate) fn take_written_settings(
        &mut self,
        settings: BTreeMap<String, Vec<u8>>,
    ) -> &mut ContentEdit {
        for (file, bytes) in settings {
            self.write_as_is(file, FileBytes::from(bytes));
        }
        self
    }

    pub(crate) fn write_json(
        &mut self,
        file: impl Into<String>,
        value: &serde_json::Value,
    ) -> &mut ContentEdit {
        self.write(file, json_bytes(value))
    }

    /// Has `update` change all that `file` states: nothing where it gives none. The scene of an area
    /// is changed node by node instead, by [`ContentEdit::update_at_places`].
    pub fn update_json(
        &mut self,
        files: &ProjectFiles,
        file: &str,
        update: impl FnOnce(&mut serde_json::Value) -> Option<()>,
    ) -> Option<()> {
        if keeps_area_scene(file) {
            debug_assert!(false, "{file} is read and written whole");
            return None;
        }
        let mut json = self.pending_json(files, file)?;
        update(&mut json)?;
        self.write_fields(files, file, &json);
        Some(())
    }

    /// Has `update` change the rows of `table` that `file` lists, the rules or a file that keeps a
    /// list of them: nothing where it gives none.
    pub(crate) fn update_rows(
        &mut self,
        files: &ProjectFiles,
        file: &str,
        table: &str,
        update: impl FnOnce(&mut RuleRows) -> Option<()>,
    ) -> Option<()> {
        if file == RULES_FILE {
            return self.update_rules(files, |rules| rules.change(table, update));
        }
        self.update_json(files, file, |lists| {
            let lists = lists.as_object_mut()?;
            let list = lists.get(table).cloned();
            let mut rows =
                RuleRows::of_json(list.unwrap_or_else(|| serde_json::Value::Array(Vec::new())))?;
            update(&mut rows)?;
            lists.insert(table.to_owned(), rows.to_json());
            Some(())
        })
    }

    /// Has `update` change the game's rules: nothing where it gives none, or where their file
    /// doesn't read.
    pub(crate) fn update_rules(
        &mut self,
        files: &ProjectFiles,
        update: impl FnOnce(&mut RuleLists) -> Option<()>,
    ) -> Option<()> {
        let mut rules = (*self.pending_rules(files)?).clone();
        update(&mut rules)?;
        self.write(RULES_FILE, FileBytes::of_rules(Arc::new(rules)));
        Some(())
    }

    /// The game's rules once this edit is applied, where their file reads.
    fn pending_rules(&self, files: &ProjectFiles) -> Option<Arc<RuleLists>> {
        let written = self.changes.iter().find(|change| change.file == RULES_FILE);
        let rules = match written {
            Some(change) => change.bytes.as_ref()?.rules().clone(),
            None => files.rules(),
        };
        rules.reads().then_some(rules)
    }

    /// Changes the value at `pointer` in the content file `file` as a `T`, its ids among
    /// `project`'s paths: a value the usages of another file found there, in a row of any type, or
    /// one a form shows there that the file takes from what is under it. The rest of the row is
    /// kept as it stands, and the edit is checked whole when it is applied.
    pub(crate) fn update_at<T: serde::Serialize + serde::de::DeserializeOwned>(
        &mut self,
        project: &Project,
        file: &str,
        pointer: &str,
        change: impl FnOnce(&mut T),
    ) -> Result<(), String> {
        let reader = project.reader();
        let mut stated = self
            .stated(project, file, [pointer])
            .ok_or_else(|| format!("{} doesn't read", title_of_file(file)))?;
        let under = match stated.json.pointer(pointer) {
            Some(_) => None,
            None => laid_path(file).and_then(|path| Some((path, project.laid_json(path)?))),
        };
        let mut laid = under.as_ref().map(|(_, laid)| (**laid).clone());
        let json = laid.as_mut().unwrap_or(&mut stated.json);
        let at = json
            .pointer_mut(pointer)
            .ok_or_else(|| format!("{pointer} is gone from {}", title_of_file(file)))?;
        let mut value: T = reader.from_json(at)?;
        change(&mut value);
        *at = reader.to_json(&value)?;
        match under.zip(laid) {
            Some(((path, _), laid)) => self.write_laid(project, path, &laid),
            None => self.state(project, file, stated),
        };
        Ok(())
    }

    /// The file as it stands once this edit is applied, or `None` when the edit removes it.
    fn pending_json(&self, files: &ProjectFiles, file: &str) -> Option<serde_json::Value> {
        match self.changes.iter().find(|change| change.file == file) {
            Some(FileChange {
                bytes: Some(bytes), ..
            }) => files::fields_in(file, bytes),
            Some(FileChange { bytes: None, .. }) => None,
            None => files.json_owned(file),
        }
    }

    /// The file's bytes once this edit is applied, or `None` when it has none by then.
    pub(crate) fn pending_bytes(&self, files: &ProjectFiles, file: &str) -> Option<FileBytes> {
        match self.changes.iter().find(|change| change.file == file) {
            Some(change) => change.bytes.clone(),
            None => files.get(file),
        }
    }

    /// Writes `fields`, those of the content file at `path` or of the settings laid over what is
    /// under them: the file states what it stated and what `fields` changed.
    pub(crate) fn write_laid(
        &mut self,
        project: &Project,
        path: &str,
        fields: &serde_json::Value,
    ) -> &mut ContentEdit {
        let table = match path {
            SETTINGS_FILE => SETTINGS,
            path => table_of(path).unwrap_or_default(),
        };
        let own = systems::registry().own_fields(table, fields.clone());
        match project.reader().stating(path, &own) {
            Some(stated) => self.hold(path, stated),
            None => self.write_fields(&project.files, &fields_file(path), fields),
        }
    }

    /// Writes `value` as the fields `file` holds, whatever else it holds staying as it is.
    pub(crate) fn write_fields(
        &mut self,
        files: &ProjectFiles,
        file: &str,
        value: &serde_json::Value,
    ) -> &mut ContentEdit {
        let held = self.pending_bytes(files, file);
        let text = held.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let fields = json_bytes(value);
        let stated = with_fields(file, &text.unwrap_or_default(), &fields);
        // Whether a file that states nothing goes is known once the whole edit is laid out.
        self.write(file.to_owned(), stated.map_or(fields, FileBytes::from))
    }

    /// Has the file of the thing at `path` hold what `stated` says, or be gone.
    pub(crate) fn hold(&mut self, path: &str, stated: FieldsFile) -> &mut ContentEdit {
        match stated {
            FieldsFile::Holds(bytes) => self.write(fields_file(path), FileBytes::from(bytes)),
            FieldsFile::Gone => self.remove(fields_file(path)),
        }
    }

    /// Writes `row` as the content file at `path`: its fields, and the parts its type writes.
    pub fn write_content<Row: ContentFile>(
        &mut self,
        project: &Project,
        path: &str,
        row: &Row,
    ) -> Result<&mut ContentEdit, String> {
        self.write_content_in(&project.reader(), path, row)
    }

    /// Writes `row`, a change of the content file at `path` as [`Project::read_so_far`] read it:
    /// what that left out of it stands in the file still.
    pub(crate) fn write_changed<Row: ContentFile>(
        &mut self,
        project: &Project,
        path: &str,
        row: &Row,
    ) -> Result<&mut ContentEdit, String> {
        let Some(read) = project.unfinished::<Row>(path) else {
            return self.write_content(project, path, row);
        };
        let files = read
            .write(row)
            .map_err(|error| format!("{} does not write: {error}", title_of_file(path)))?;
        Ok(self.take_written(files))
    }

    /// Writes `row` as the content file at `path`, its ids those of `reader`'s paths.
    pub(crate) fn write_content_in<Row: ContentFile>(
        &mut self,
        reader: &FolderReader,
        path: &str,
        row: &Row,
    ) -> Result<&mut ContentEdit, String> {
        let files = reader
            .write(path, row)
            .map_err(|error| format!("{} does not write: {error}", title_of_file(path)))?;
        Ok(self.take_written(files))
    }

    /// Writes the fields of `area`, the one at `path` as [`Project::read_so_far`] read it: what
    /// that left out of it stands in the file still, its parts stay as they stand, and its row is
    /// kept as read.
    pub fn write_area_fields(
        &mut self,
        project: &Project,
        path: &str,
        area: Arc<AreaDef>,
    ) -> Result<&mut ContentEdit, String> {
        let reader = project.reader();
        let (file, bytes) = area_fields(project, path, &area)?;
        self.write_as_is(file, FileBytes::from(bytes));
        self.change_scene(
            &reader,
            path,
            SceneBundle::Area(area),
            SceneChanges::default(),
        )
    }

    /// Writes what `area` holds otherwise than `before`, the one at `path` as
    /// [`Project::read_so_far`] read it: its fields and the files of its ground that differ, its scene
    /// as `scene` changed it. A file that stays costs nothing, and one of the ground is encoded once
    /// something reads it.
    pub(crate) fn write_area(
        &mut self,
        project: &Project,
        path: &str,
        (before, area): (&AreaDef, Arc<AreaDef>),
        scene: SceneChanges,
    ) -> Result<&mut ContentEdit, String> {
        let changed = area.ground_files_changed(before, path);
        let changed =
            changed.map_err(|error| format!("{} does not write: {error}", title_of_file(path)))?;
        for file in changed {
            match file.encode {
                Some(encode) => self.write_as_is(file.path, FileBytes::later(encode)),
                None => self.remove(file.path),
            };
        }
        let (_, stated) = area_fields(project, path, before)?;
        let (file, bytes) = area_fields(project, path, &area)?;
        if bytes != stated {
            self.write_as_is(file, FileBytes::from(bytes));
        }
        self.change_scene(&project.reader(), path, SceneBundle::Area(area), scene)
    }

    pub fn write_settings(
        &mut self,
        project: &Project,
        settings: &GameSettings,
    ) -> Result<&mut ContentEdit, String> {
        let files = project
            .reader()
            .write_settings(settings)
            .map_err(|error| format!("the settings do not write: {error}"))?;
        Ok(self.take_written_settings(files))
    }

    pub fn remove(&mut self, file: impl Into<String>) -> &mut ContentEdit {
        self.put(file.into(), None)
    }

    fn put(&mut self, file: String, bytes: Option<FileBytes>) -> &mut ContentEdit {
        if let Some(area) = scene_kept_in(&file) {
            self.nodes.remove(area);
        }
        self.as_is.remove(&file);
        self.changes.retain(|change| change.file != file);
        self.changes.push(FileChange::new(file, bytes));
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditRefusal {
    pub file: String,
    pub pointer: String,
    pub problem: ContentProblem,
    pub errors: usize,
}

impl EditRefusal {
    pub fn of(report: &LoadReport) -> EditRefusal {
        EditRefusal::of_errors(&report.errors)
    }

    fn of_errors(errors: &[LoadError]) -> EditRefusal {
        let refusing = || {
            let refused = |error: &&LoadError| error.problem.weight == Weight::Refused;
            errors.iter().filter(refused)
        };
        // Where all that is left is what an edit may leave lacking, the settings lack something.
        let first = refusing()
            .next()
            .or(errors.iter().find(|error| !left_to_state(error)))
            .or(errors.first())
            .cloned()
            .unwrap_or(LoadError {
                file: String::new(),
                at: WholeFile,
                problem: ContentProblem::new("not loaded", "", "a folder that loads"),
            });
        EditRefusal {
            pointer: first.at.pointer().to_owned(),
            file: first.file,
            problem: first.problem,
            errors: refusing().count(),
        }
    }

    pub fn sentence(&self) -> String {
        let mut text = self.problem.to_string();
        if self.errors > 1 {
            text.push_str(&format!(" · {} errors in all", self.errors));
        }
        text
    }

    pub fn place(&self) -> String {
        problem_place(&self.file, &self.pointer)
    }
}

/// Where in the folder a problem is: its file, and the JSON pointer within it when it has one.
pub(crate) fn problem_place(file: &str, pointer: &str) -> String {
    if pointer.is_empty() {
        file.to_owned()
    } else {
        format!("{file} at {pointer}")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditViewpoint {
    pub page: Option<EditorPage>,
    pub selection: RowSelection,
    pub camera: Option<AreaCameraState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AreaCameraState {
    /// The area or saved group bundle the camera looks at.
    pub bundle: String,
    pub camera: crate::views::area::camera::OrbitCamera,
}

/// What going back over steps of the history did, or making them again.
pub struct AppliedStep {
    pub viewpoint: EditViewpoint,
    pub label: String,
    /// The things and other files the last of them changed.
    pub touched: Vec<String>,
    /// Where in each file of values the last of them changed something first.
    pub changed: Vec<PagePlace>,
    /// Where each of them took what moved, in the order they were gone over.
    pub moves: Vec<Vec<PathMove>>,
}

impl RefusedEdit {
    /// What was selected as the first of the edits was made.
    pub(crate) fn selected(&self) -> Option<&RowSelection> {
        let first = self.edits.front()?;
        let (_, after) = self.after(0);
        Some(&after.since(&first.history).first()?.selection)
    }

    /// The step refused, where it was judged by itself.
    pub(crate) fn judged_alone(&self) -> Option<&Arc<EditStep>> {
        let first = self
            .edits
            .front()
            .filter(|first| first.judged == Judged::Alone)?;
        let (_, after) = self.after(0);
        after.since(&first.history).into_iter().next()
    }

    /// The files and the history as the edits at `at` among those taken back left them.
    fn after(&self, at: usize) -> (&ProjectFiles, &EditHistory) {
        let next = self.edits.get(at + 1);
        next.map_or((&self.files, &self.history), |next| {
            (&next.files, &next.history)
        })
    }

    /// Where taking them back took what they moved, in the order they were gone over.
    pub(crate) fn moves(&self, project: &Project) -> Vec<Vec<PathMove>> {
        self.history.moves_to(&project.history)
    }
}

impl AppliedStep {
    fn of(step: &EditStep) -> AppliedStep {
        let scenes = step.scenes.iter().map(|scene| scene.bundle.clone());
        let written = step.before.iter().map(|change| {
            let thing = content_of(&change.file).map(|(_, path)| path);
            thing.unwrap_or(&change.file).to_owned()
        });
        AppliedStep {
            viewpoint: EditViewpoint {
                page: step.page.clone(),
                selection: step.selection.clone(),
                camera: step.camera.clone(),
            },
            label: step.words.clone(),
            touched: scenes.chain(written).collect(),
            changed: Vec::new(),
            moves: Vec::new(),
        }
    }

    pub(crate) fn undone(step: &EditStep) -> AppliedStep {
        AppliedStep {
            moves: vec![step.moves_back()],
            ..AppliedStep::of(step)
        }
    }

    fn redone(step: &EditStep) -> AppliedStep {
        let mut applied = AppliedStep::of(step);
        let moved = |path: &str| step.moves.iter().find_map(|step| step.moved(path));
        for key in &mut applied.viewpoint.selection.keys {
            if let Some(to) = moved(key) {
                *key = to;
            }
        }
        if let Some(page) = &mut applied.viewpoint.page
            && let Some(to) = page.moved(moved)
        {
            *page = to;
        }
        applied.moves.push(step.moves.clone());
        applied
    }

    /// This after `earlier`, gone over just before it.
    fn after(mut self, earlier: Option<AppliedStep>) -> AppliedStep {
        if let Some(earlier) = earlier {
            self.moves.splice(0..0, earlier.moves);
        }
        self
    }
}

pub struct Project {
    pub root: PathBuf,
    /// The places in scenes the editor keeps, by the versions they are of.
    pub(crate) scene_places: ScenePlaces,
    scene_versions: SceneVersions,
    /// Where the work on the game off the frame is counted.
    pub work: Work,
    pub files: ProjectFiles,
    /// The game as its files held it at [`Project::content_step`]: what every view draws. A load only
    /// judges it.
    pub content: Option<Content>,
    /// That content with the ground of stages laid in it.
    staged: Option<Content>,
    pub report: Option<Arc<LoadReport>>,
    /// What is wrong with the game as the last load that held it to every rule found it,
    /// which it loads with.
    pub flaws: Arc<[LoadError]>,
    /// What the last load that held the game to every rule warns of: what it costs or leaves
    /// unseen, which stops nothing.
    pub warnings: Arc<[LoadError]>,
    /// What the editor itself finds worth a look in the game as that load found it, which no
    /// rule of the game's holds it to: a warp players can't see, an area with no way back.
    pub hints: Arc<[LoadError]>,
    /// The models another program saved that aren't taken in yet: the game plays with them as they
    /// are.
    pub unfinished: Arc<[LoadError]>,
    /// What things of the game still lack that only they can state: the game can be worked on
    /// without them, and not played.
    pub gaps: Arc<[LoadError]>,
    pub history: EditHistory,
    /// What names what among the files, as the views show it: brought along with the game they draw.
    pub usages: Arc<ContentUsages>,
    /// What named what among the files loaded last.
    loaded_usages: Arc<ContentUsages>,
    pub unused: Arc<UnusedContent>,
    pub shapes: &'static LazyLock<SchemaShapes>,
    pub read_only: Option<String>,
    pub last_load: Option<Duration>,
    pub last_usages: Option<Duration>,
    /// Counts whatever becomes known of the game: what is worked out from anything the project
    /// tells of it stands while this does.
    pub generation: u64,
    /// Counts what the content in hand comes to hold: what is drawn from it alone stands while
    /// this does, though a load tells more of the same game.
    pub content_generation: u64,
    /// The files that held the same bytes as another when the content was loaded.
    pub asset_copies: Arc<AssetCopies>,
    clips: Arc<HeldClips>,
    /// What is yet to be told of clips no copy can be kept of.
    clips_unheld: Option<String>,
    pub outside_rewrote: usize,
    /// The paths references name that were moved away on disk, while the folder doesn't load.
    pub moved_outside: Vec<MovedOutside>,
    typed: typed::TypedFiles,
    overview: KeptOverview,
    /// The content loaded last, which the next load starts from.
    loaded: Option<Content>,
    /// The files it was loaded from.
    loaded_from: Option<ProjectFiles>,
    /// The files the content in hand holds the game of, but for those left `behind`.
    followed: Option<ProjectFiles>,
    /// What bringing the areas in sight to the files last took, and the step of the files it brought
    /// them to.
    area_work: Option<(FilesStep, AreaWork)>,
    /// The files that hold something else than the content in hand does: those of a thing that
    /// doesn't read whole, or can't be built, as they stand.
    behind: BTreeSet<String>,
    /// The scenes the views show, and their pictures of the content in hand.
    scenes_shown: ScenesShown,
    pictured: PicturedScenes,
    /// The job bringing the game to the files, and that working out what isn't in sight after it.
    bringing: Option<BringingTask>,
    catching_up: Option<CatchingUpTask>,
    /// Whether the game is to be brought there from the content loaded last, rather than from the
    /// one in hand.
    from_loaded: bool,
    /// The files the usages in hand are of, and what was done to scenes since.
    named: ProjectFiles,
    scenes_done: Vec<SceneDone>,
    /// What names what among files no job has brought the usages to yet, where an act went by it.
    named_now: Mutex<Option<NamedFiles>>,
    loading: Option<ChannelInbox<LoadEnded>>,
    /// The revision of the files the load under way is of.
    judging: u64,
    /// The edits no load has vouched for yet, those each load judges together after those the one
    /// before it does.
    unverified: VecDeque<Unverified>,
    checked: Option<Checked>,
    refused: VecDeque<RefusedEdit>,
    /// The revision of the files whose load to be worked on is being held to every rule, while
    /// it is.
    verifying: Option<u64>,
    /// The files being written to disk, off the frame.
    writing: Option<ChannelInbox<WritingDone>>,
    /// Why the last write failed, until one goes through.
    not_written: Option<NotWritten>,
    /// The files found changed on disk as they were to be written, until they are read again.
    moved_on: BTreeSet<String>,
    /// The files the editor wrote that the folder's watch hasn't told of yet.
    wrote: BTreeSet<String>,
    /// Whether the disk is being read, so what is on it must stay as it is read.
    reading_disk: bool,
    /// The versions kept of the game's models, where this editor is the one that keeps them.
    pub kept_models: Option<KeptModels>,
    /// The files of clips lent to another program, where this editor takes them back.
    pub lent_models: Option<LentModels>,
    /// The models looked over for those another program saved while the editor was closed.
    looked_over: Option<ChannelInbox<Vec<String>>>,
    /// What keeps the history on disk, where this editor is the one that may.
    keeper: Option<Arc<Mutex<HistoryKeeper>>>,
    /// Which change of the history the history file holds.
    history_kept: u64,
}

// An edit is adopted at once and its content loaded on a thread, so the interface never waits on
// a load. An edit to a folder that loaded is checked up front only in the files it touches; the
// load then vouches for the rules across files, and an edit it finds problems in is taken back.
// Files that don't load for anything else, such as a change on disk, are kept as they are, with
// the load's report beside the last content that did load. The files are written to disk only once
// a load has vouched for the edits in them, so an edit taken back was never on disk.
// An edit that leaves things without what they named is judged by itself, on the files as it left
// them, whatever was done since: what a load finds wrong there is then its doing alone.

/// A write that failed, and when it is tried again: soon, or as soon as the files change.
struct NotWritten {
    refusal: WriteRefusal,
    at: Instant,
    files: u64,
}

/// Edits one load judges together, so the editor never waits on one: the first edit's label, and
/// how the folder stood before them.
struct Unverified {
    label: String,
    files: ProjectFiles,
    history: EditHistory,
    /// What was wrong with the folder, where it didn't load.
    report: Option<Arc<LoadReport>>,
    judged: Judged,
}

/// What a load that finds something wrong says of the edits it judges.
#[derive(Clone, Copy, PartialEq)]
enum Judged {
    /// Nothing: they are what stood already, still to be loaded.
    Found,
    /// That they are refused, where the folder loaded before them. In one that didn't, they stand
    /// whatever they leave wrong.
    Together,
    /// That the one edit they are is refused, where it is wrong otherwise than before it.
    Alone,
}

impl Unverified {
    /// What of `report`, on the folder as the edits left it, refuses them.
    fn refused_by(&self, report: &LoadReport) -> Vec<LoadError> {
        let stands = match self.judged {
            Judged::Found => true,
            Judged::Together => self.report.is_some(),
            Judged::Alone => false,
        };
        if stands {
            return Vec::new();
        }
        let known = self.report.iter().flat_map(|report| &report.errors);
        let known: HashSet<ErrorKey> = known.map(error_key).collect();
        let introduced = report.errors.iter();
        (introduced
            .filter(|error| !known.contains(&error_key(error)))
            .cloned())
        .collect()
    }
}

impl Judged {
    /// How an edit that `leaves_out` what things named, or doesn't, is judged.
    fn of(leaves_out: bool) -> Judged {
        if leaves_out {
            Judged::Alone
        } else {
            Judged::Together
        }
    }
}

/// `label` with the edits after it told of, `steps` in all.
fn with_later(label: &str, steps: usize) -> String {
    match steps.saturating_sub(1) {
        0 => label.to_owned(),
        1 => format!("{label} and the edit after it"),
        later => format!("{label} and the {later} edits after it"),
    }
}

/// The problems the files an edit touched have as it left them, which the next edit to the same
/// files starts from.
struct Checked {
    revision: u64,
    touched: Vec<String>,
    errors: Vec<LoadError>,
}

/// An edit taken back because the folder didn't load after it, with those made after it.
pub struct RefusedEdit {
    pub label: String,
    pub refusal: EditRefusal,
    /// All that was taken back, as it was to be judged: the edits refused, then those made after.
    edits: VecDeque<Unverified>,
    /// The files and the history as they were with it, and what named what among them.
    files: ProjectFiles,
    history: EditHistory,
    usages: Arc<ContentUsages>,
}

/// What of the steps made after a refused edit doesn't fit the game without it.
pub(crate) struct UnfitSteps {
    /// Those that went back, the first made first.
    pub(crate) went_back: Vec<Arc<EditStep>>,
    /// Those undone by then, which can't be made again.
    pub(crate) lost: Vec<Arc<EditStep>>,
}

struct Loaded {
    content: Content,
    /// The revision of the files the content was loaded from.
    revision: u64,
    /// The files the content was loaded from.
    files: ProjectFiles,
    usages: Arc<ContentUsages>,
    unused: Arc<UnusedContent>,
    took: Duration,
    usages_took: Duration,
    /// The files it loaded from, when it held them to every rule.
    judged: Option<Arc<JudgedFiles>>,
    /// What it found wrong that the game loads with, when it held the files to every rule.
    flaws: Option<Arc<[LoadError]>>,
    /// What it warns of, when it held the files to every rule.
    warnings: Option<Arc<[LoadError]>>,
    /// What the editor finds worth a look besides, when it held the files to every rule.
    hints: Option<Arc<[LoadError]>>,
    unfinished: Arc<[LoadError]>,
    gaps: Arc<[LoadError]>,
    asset_copies: Arc<AssetCopies>,
    /// What the clips of its sounds hold, when it held the files to every rule.
    clips: Option<Arc<HeldClips>>,
}

/// The problems a load found in one file, by JSON pointer (an empty pointer for the file as a
/// whole).
pub(crate) fn errors_in(report: &LoadReport, file: &str) -> Vec<(String, String)> {
    report
        .errors
        .iter()
        .filter(|error| error.file == file)
        .map(|error| (error.at.pointer().to_owned(), error.problem.to_string()))
        .collect()
}

impl Project {
    /// The game folder at `root` open to work on, its files listed and loaded, each step told to
    /// `progress`. What is set aside of them while it is open lies in the folder at `aside`.
    pub fn open(
        (root, aside): (&Path, &Path),
        (shapes, work): (&'static LazyLock<SchemaShapes>, Work),
        progress: &Progress,
        off: &OffFrame,
    ) -> Result<Project, String> {
        if !root.join(SETTINGS_FILE).is_file() {
            return Err(format!("No {SETTINGS_FILE} in this folder"));
        }
        // Every form drawn of the folder reads the shapes, and playing it asks for the content's
        // version: worked out beside the load, each on a thread of its own, so that no frame
        // waits on them and the load keeps its workers.
        let shapes_made = work.thread(&READYING_FORMS, move |_| {
            LazyLock::force(shapes);
        });
        let version_made = work.thread(&READYING_FORMS, |_| {
            crate::app::content_version();
        });
        let opened = Project::load_folder((root, aside), (shapes, work), progress, off);
        for made in [shapes_made, version_made] {
            if let Err(panic) = made.join() {
                std::panic::resume_unwind(panic);
            }
        }
        opened
    }

    fn load_folder(
        (root, aside): (&Path, &Path),
        (shapes, work): (&'static LazyLock<SchemaShapes>, Work),
        progress: &Progress,
        off: &OffFrame,
    ) -> Result<Project, String> {
        save::clean_leftovers(root);
        progress.doing("Listing the folder's files", None);
        let files = timeline::time("editor: files listed", || {
            ProjectFiles::open(root, &|listed| progress.done(listed))
        })
        .map_err(|error| error.to_string())?;
        progress.doing("Loading the game", None);
        let mut project = Project {
            scene_places: ScenePlaces::default(),
            scene_versions: SceneVersions::default(),
            work,
            root: root.to_path_buf(),
            loaded: None,
            loaded_from: None,
            followed: None,
            area_work: None,
            behind: BTreeSet::new(),
            scenes_shown: ScenesShown::new(),
            pictured: PicturedScenes::default(),
            bringing: None,
            catching_up: None,
            from_loaded: false,
            named: files.clone(),
            scenes_done: Vec::new(),
            named_now: Mutex::default(),
            loading: None,
            judging: 0,
            files,
            content: None,
            staged: None,
            report: None,
            flaws: Arc::default(),
            warnings: Arc::default(),
            hints: Arc::default(),
            unfinished: Arc::default(),
            gaps: Arc::default(),
            history: EditHistory::default(),
            usages: Arc::default(),
            loaded_usages: Arc::default(),
            unused: Arc::default(),
            shapes,
            read_only: None,
            last_load: None,
            last_usages: None,
            generation: 0,
            content_generation: 0,
            asset_copies: Arc::default(),
            clips: Arc::new(HeldClips::none_in(aside)),
            clips_unheld: None,
            outside_rewrote: 0,
            moved_outside: Vec::new(),
            typed: typed::TypedFiles::default(),
            overview: KeptOverview::default(),
            unverified: VecDeque::new(),
            checked: None,
            refused: VecDeque::new(),
            verifying: None,
            writing: None,
            not_written: None,
            moved_on: BTreeSet::new(),
            wrote: BTreeSet::new(),
            reading_disk: false,
            kept_models: None,
            lent_models: None,
            looked_over: None,
            keeper: None,
            history_kept: 0,
        };
        project.open_load(off);
        project.follow_here(off);
        project.overview.work_out(&project, off);
        Ok(project)
    }

    /// The content file at `path` as the game reads it, as the files stand now, or the errors that
    /// keep it from reading.
    pub fn read<Row: ContentFile>(&self, path: &str) -> Result<Arc<Row>, Arc<Unreadable>> {
        self.typed.read(&self.files, path)
    }

    /// The content file at `path` as far as it stands: as [`Project::read`] reads it, or where it
    /// lacks a value, without the least in it that holds what lacks.
    pub fn read_so_far<Row: ContentFile>(&self, path: &str) -> Option<Arc<Row>> {
        match self.read(path) {
            Ok(row) => Some(row),
            Err(_) => {
                let read = self.typed.read_so_far::<Row>(&self.files, path)?;
                Some(read.row.clone())
            }
        }
    }

    /// The content file at `path` read as far as it stands, where it lacks a value: what writes a
    /// change of it with what it lacks left as it is.
    pub(crate) fn unfinished<Row: ContentFile>(&self, path: &str) -> Option<Arc<ReadSoFar<Row>>> {
        // Asked of the file rather than of a read: the row an edit kept is one without the gaps.
        let laid = self.reader().laid(path)?;
        if laid.gaps.is_empty() {
            return None;
        }
        self.typed.read_so_far(&self.files, path)
    }

    /// The content file at `path` as [`Project::read`] reads it, once a read in the background has
    /// made it: none until then.
    pub fn read_soon<Row: ContentFile>(
        &self,
        path: &str,
    ) -> Option<Result<Arc<Row>, Arc<Unreadable>>> {
        self.typed.read_soon(&self.work, &self.files, path)
    }

    /// The content file `id` names among the files as they stand now, when it reads.
    pub(crate) fn read_id<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<Arc<Row>> {
        self.read(self.reader().path_of(id)?).ok()
    }

    /// What files name each content of `table` by, in order: the path of its file, or the word of
    /// its row in the rules.
    pub(crate) fn names_of(&self, table: &str) -> Vec<String> {
        self.keys_of(table).to_vec()
    }

    /// Those of [`Self::names_of`], shared by all who ask while none comes or goes.
    pub(crate) fn keys_of(&self, table: &str) -> Arc<Vec<String>> {
        let reader = self.reader();
        let named = reader.scope().files_named(table);
        named.map_or_else(Arc::default, |names| names.paths().clone())
    }

    /// The game's settings as the game reads them, as the files stand now.
    pub fn settings(&self) -> Result<Arc<GameSettings>, Arc<Unreadable>> {
        self.typed.settings(&self.files)
    }

    /// The fields of the content file at `path`, or of the settings, as they stand laid over what is
    /// under them, or as the file alone states them where they don't lay.
    pub fn laid_json(&self, path: &str) -> Option<Arc<serde_json::Value>> {
        self.typed
            .laid_json(&self.files, path)
            .or_else(|| self.files.json(&fields_file(path)))
    }

    /// The value at `pointer` of the fields of the content file at `path`, laid as [`Self::laid_json`]
    /// lays them: there however little else of the file reads.
    pub(crate) fn laid_value<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        pointer: &str,
    ) -> Option<T> {
        let laid = self.laid_json(path)?;
        self.reader().from_json(laid.pointer(pointer)?).ok()
    }

    /// What reads the files as they stand now: the paths their references are ids among.
    pub fn reader(&self) -> Arc<FolderReader> {
        self.typed.reader(&self.files)
    }

    /// What reads the files as they would stand after `edit`: how an edit names a file it makes.
    pub(crate) fn reader_after(&self, edit: &ContentEdit) -> FolderReader {
        self.reader_of(&self.files.with(&edit.changes))
    }

    /// What reads `files`, the project's files as an edit would leave them.
    fn reader_of(&self, files: &ProjectFiles) -> FolderReader {
        read_on((&self.reader(), &self.files), files)
    }

    /// What reads the game as it is now as a server does, on any thread: the game a play starts
    /// on, or what keeps it from being played.
    pub(crate) fn playable(&self) -> PlayableCheck {
        PlayableCheck(self.files.clone())
    }

    pub fn loads(&self) -> bool {
        self.report.is_none() && self.content.is_some()
    }

    /// Whether the files loaded with nothing lacking, and stand as they did.
    fn whole(&self) -> bool {
        self.loads() && !self.loading() && self.gaps.is_empty()
    }

    /// Whether the files as read from disk stopped loading, as opposed to an edit made here, for
    /// more than files moved away from what names them, which the editor can point there.
    pub fn broken_on_disk(&self) -> bool {
        self.report.is_some() && self.outside_rewrote > 0 && !self.moves_explain_report()
    }

    /// Whether every problem of the load is a reference to a file moved away on disk.
    fn moves_explain_report(&self) -> bool {
        let Some(report) = &self.report else {
            return false;
        };
        let naming: BTreeSet<&str> = self
            .moved_outside
            .iter()
            .flat_map(|step| {
                self.usages
                    .of_content(&step.from)
                    .files()
                    .chain(self.usages.of_media(&step.from).files())
            })
            .collect();
        !naming.is_empty()
            && report.errors.iter().all(|error| {
                error.problem.rule == MISSING_FILE && naming.contains(error.file.as_str())
            })
    }

    /// Loads the files as they stand to be worked on at once, trusting them as play does, and holds
    /// them to every rule meanwhile: the problems found come in as they would from any load, while
    /// the content worked on stays the one already loaded. A game something is wrong with opens
    /// without the things it is wrong with, so they can be mended here.
    fn open_load(&mut self, off: &OffFrame) {
        self.loading = None;
        let opening = (LoadPurpose::Play, Beside::NoView);
        let reader = self.reader();
        let read = |how: Read| {
            let before = (MadeBefore::default(), &*self.clips);
            let read_from = (&self.files, &*reader);
            Loaded::of(read_from, opening, None, before, how, off)
        };
        match read(Read::Whole) {
            Ok(loaded) => {
                self.report = None;
                self.gaps = loaded.gaps.clone();
                self.unfinished = loaded.unfinished.clone();
                self.install(loaded);
                self.verifying = Some(self.files.revision());
                self.begin_load();
            }
            Err(report) => {
                let around = read(Read::AroundFaults);
                self.report = Some(Arc::new(report));
                if let Ok(loaded) = around {
                    self.gaps = loaded.gaps.clone();
                    self.unfinished = loaded.unfinished.clone();
                    self.install(loaded);
                    self.begin_load();
                }
            }
        }
    }

    /// Loads the files as they stand afresh, held to every rule, in place of any load under way:
    /// for taking in what changed on disk. What it finds comes in as from any load, and the edits
    /// still to be judged are judged by it.
    pub fn reload(&mut self) {
        self.verifying = None;
        self.loading = None;
        self.begin_load();
    }

    /// Whether what there is to look at was found, which opening the folder leaves for later.
    pub(crate) fn knows_flaws(&self) -> bool {
        self.verifying.is_none()
    }

    /// Whether an adopted edit's content is still loading.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// What `file` held when the game last loaded, where it reads differently now.
    pub(crate) fn last_loaded(&self, file: &str) -> Option<FileBytes> {
        let loaded = self.loaded_usages.held_in(file)?;
        let now = self.files.get(file);
        now.is_none_or(|now| now[..] != loaded[..])
            .then(|| loaded.clone())
    }

    /// Whether the content in hand holds what the file at `path` does.
    pub(crate) fn content_holds(&self, path: &str) -> bool {
        let followed = self.followed.as_ref();
        !self.behind.contains(path)
            && followed.is_some_and(|files| files.stamp_of(path) == self.files.stamp_of(path))
    }

    /// Whether the content in hand holds the thing at `path` as its files stand.
    pub(crate) fn holds(&self, path: &str) -> bool {
        let of_it = |file: &String| file == path || content_holding(file) == Some(path);
        let since = (self.followed.as_ref()).map(|followed| self.files.changed_since(followed));
        !self.behind.iter().any(of_it) && !since.iter().flatten().any(of_it)
    }

    /// What every file of `bundle` holds.
    pub(crate) fn files_held(&self, bundle: &str) -> FilesHeld {
        let files = self.files.files_of(bundle).into_iter();
        let held = files.map(|file| {
            let same_as = self.files.same_as(&file);
            (file, same_as)
        });
        FilesHeld(held.collect())
    }

    /// Takes in a load that finished, saying whether one did, and the files that were written, and
    /// has those written that the loads vouch for and disk doesn't hold yet.
    pub fn poll(&mut self) -> bool {
        let loaded = self.poll_load();
        (self.scene_versions).poll_matching(&self.work, Handoff::AsDone);
        self.poll_writing();
        loaded
    }

    /// Takes in a load that finished, saying whether one did. Content that loaded is swapped in;
    /// a report on files that did not is kept, unless newer files are already waiting to be
    /// loaded, which then get their own say.
    fn poll_load(&mut self) -> bool {
        let Some(loading) = self.loading.as_ref() else {
            return false;
        };
        let outcome = match loading.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.loading = None;
                return false;
            }
        };
        self.loading = None;
        self.take(outcome);
        true
    }

    /// Waits out every pending load, so what is asked of the content is what loaded.
    pub fn settle(&mut self) {
        self.finish_loads();
        self.scene_versions.finish_matching(&self.work);
        self.finish_following();
        self.overview.finish(self);
    }

    fn finish_loads(&mut self) {
        while self.loading.is_some() {
            let outcome = self.loading.take().and_then(|loading| loading.recv());
            if let Some(outcome) = outcome {
                self.take(outcome);
            }
        }
    }

    fn take(&mut self, ended: LoadEnded) {
        let (outcome, judges) = match ended {
            Ok(Err(report)) if report.is_of_files_gone() => (Err(report), false),
            Ok(outcome) => (outcome, true),
            Err(broke) => (Err(broken_off(&self.files, broke)), false),
        };
        if let Ok(Loaded {
            judged: Some(judged),
            ..
        }) = &outcome
        {
            drop_in_background(self.files.judged(judged.clone()));
        }
        let current = self.judging == self.files.revision();
        let judged = self.judging == self.judged().revision();
        let verified = self.verifying.take() == Some(self.files.revision()) && current;
        if let Ok(loaded) = &outcome {
            self.gaps = self.gaps_since(loaded, current);
        }
        match outcome {
            Ok(loaded) if verified => {
                self.report = None;
                self.take_found(&loaded);
                self.keep_rows(&loaded);
                // The next load holds to the rules what an edit reaches of what this one held to them.
                let opened = self.loaded.replace(loaded.content.clone());
                self.generation += 1;
                drop_in_background((opened, loaded));
            }
            Ok(loaded) => {
                if judged {
                    self.vouched_for(None);
                }
                self.report = None;
                self.take_found(&loaded);
                self.install(loaded);
            }
            Err(_) if !judged => {}
            Err(report) if judges => self.judge(Arc::new(report), current),
            // It says nothing of the edits, so they stand: they are never lost to it, nor kept waiting.
            Err(report) => {
                let report = Arc::new(report);
                if current {
                    self.report = Some(report.clone());
                }
                self.vouched_for(Some(report));
            }
        }
        if !current || !self.unverified.is_empty() {
            self.begin_load();
        }
    }

    /// The files the next load is of: as the edits it judges left them.
    fn judged(&self) -> &ProjectFiles {
        let next = self.unverified.get(1);
        next.map_or(&self.files, |next| &next.files)
    }

    /// Has the edits a load judged stand, what is wrong with the folder after them told by `report`.
    fn vouched_for(&mut self, report: Option<Arc<LoadReport>>) {
        self.unverified.pop_front();
        if let Some(next) = self.unverified.front_mut() {
            next.report = report;
        }
    }

    /// Judges the edits a load found `report` after: takes them back with all made since, where it
    /// refuses them. `current` tells whether none were.
    fn judge(&mut self, report: Arc<LoadReport>, current: bool) {
        let first = self.unverified.front();
        let refused = first.map_or_else(Vec::new, |first| first.refused_by(&report));
        if refused.is_empty() {
            if current {
                self.report = Some(report.clone());
            }
            self.vouched_for(Some(report));
            return;
        }
        let edits = std::mem::take(&mut self.unverified);
        let Some(first) = edits.front() else {
            return;
        };
        let steps = self.history.since(&first.history);
        let (files, history) = (first.files.put_back(), first.history.clone());
        let known = first.report.clone();
        let usages = self.usages_now();
        let taken_back = RefusedEdit {
            label: with_later(
                steps.first().map_or(&first.label, |step| &step.label),
                steps.len(),
            ),
            refusal: EditRefusal::of_errors(&refused),
            edits,
            files: std::mem::replace(&mut self.files, files),
            history: std::mem::replace(&mut self.history, history),
            usages,
        };
        self.refused.push_back(taken_back);
        self.report = known;
        self.name_as_loaded();
        self.hold_loaded();
        self.begin_load();
    }

    /// Has the next change of the files be judged as `judged` says, by the load that judges the
    /// changes before it where it goes with them. Gives whether one of its own is to.
    fn judge_next(&mut self, label: &str, judged: Judged) -> bool {
        let last = self.unverified.back();
        let joins = judged == Judged::Together
            && last.map_or_else(|| !self.loads(), |last| last.judged == Judged::Together);
        if joins {
            return false;
        }
        let before = |judged| Unverified {
            label: label.to_owned(),
            files: self.files.clone(),
            history: self.history.clone(),
            report: self.report.clone(),
            judged,
        };
        let found = judged == Judged::Alone && last.is_none() && self.loading();
        let found = found.then(|| before(Judged::Found));
        let next = before(judged);
        self.unverified.extend(found);
        self.unverified.push_back(next);
        true
    }

    /// What things lack as `loaded` found it, but for the files edited since it began, where it
    /// isn't of the `current` ones: what those lack is told by what the edits did to them.
    fn gaps_since(&self, loaded: &Loaded, current: bool) -> Arc<[LoadError]> {
        if current {
            return loaded.gaps.clone();
        }
        let edited: HashSet<String> =
            (self.files.changed_since(&loaded.files).into_iter()).collect();
        let found = (loaded.gaps.iter()).filter(|gap| !edited.contains(&gap.file));
        let since = self.gaps.iter().filter(|gap| edited.contains(&gap.file));
        found.chain(since).cloned().collect()
    }

    /// Takes what `loaded` found of the game, where it held it to every rule.
    fn take_found(&mut self, loaded: &Loaded) {
        if let Some(flaws) = &loaded.flaws {
            self.flaws = flaws.clone();
        }
        if let Some(warnings) = &loaded.warnings {
            self.warnings = warnings.clone();
        }
        if let Some(hints) = &loaded.hints {
            self.hints = hints.clone();
        }
        if let Some(clips) = &loaded.clips {
            if let Some(told) = clips.told_since(&self.clips) {
                self.clips_unheld = Some(told);
            }
            self.clips = clips.clone();
        }
    }

    /// What there is to tell, once, of clips no copy can be kept of.
    pub fn take_clips_unheld(&mut self) -> Option<String> {
        self.clips_unheld.take()
    }

    /// The edit a load took back, once: what the folder didn't load for after it.
    pub fn take_refused(&mut self) -> Option<RefusedEdit> {
        self.refused.pop_front()
    }

    /// Waits for the load to vouch for the edits made since the last, so what is written or taken
    /// from disk is files that load.
    fn settle_unverified(&mut self) {
        if !self.unverified.is_empty() {
            self.finish_loads();
        }
    }

    /// Applies `edit` as [`Project::prepare`], [`PreparedEdit::check`] and [`Project::commit`] do,
    /// here and now.
    pub fn apply(
        &mut self,
        edit: ContentEdit,
        viewpoint: EditViewpoint,
    ) -> Result<(), Box<EditRefusal>> {
        match self.prepare(edit)? {
            Some(prepared) => self.commit(prepared.check(), viewpoint),
            None => Ok(()),
        }
    }

    /// Refuses `scene` when a node it made or changed breaks a rule a module keeps alone that the
    /// last load didn't already find there. What it still lacks is left for its maker to give later,
    /// and what the rest of the folder makes of it, the load after the edit finds.
    fn check_scene(&self, scene: &SceneChange) -> Result<(), Box<EditRefusal>> {
        let file = scene_file(&scene.bundle);
        let known: HashSet<(&str, &str)> = self
            .report
            .iter()
            .flat_map(|report| report.errors.iter())
            .filter(|error| error.file == file)
            .map(|error| (error.at.pointer(), error.problem.rule))
            .collect();
        let introduced: Vec<RowError> = scene_files::problems(scene)
            .into_iter()
            .filter(|error| !error.problem.weight.is_lacking())
            .filter(|error| !known.contains(&(error.pointer.as_str(), error.problem.rule)))
            .collect();
        match introduced.first() {
            None => Ok(()),
            Some(first) => Err(Box::new(EditRefusal {
                file,
                pointer: first.pointer.clone(),
                problem: first.problem.clone(),
                errors: introduced.len(),
            })),
        }
    }

    /// `edit` worked out against the files as they stand, ready to be checked on any thread: none
    /// when it changes nothing.
    pub fn prepare(&self, mut edit: ContentEdit) -> Result<Option<PreparedEdit>, Box<EditRefusal>> {
        if let Some(reason) = &self.read_only {
            return Err(Box::new(EditRefusal {
                file: String::new(),
                pointer: String::new(),
                problem: ContentProblem::new(
                    "read-only",
                    reason.clone(),
                    "a folder this editor may write",
                ),
                errors: 1,
            }));
        }
        let standing = Arc::new(self.holding_reader());
        let mut left = LeftFiles {
            files: self.files.clone(),
            reader: standing.clone(),
        };
        self.take_stated(&mut edit, &mut left);
        let ContentEdit {
            label,
            changes,
            scenes,
            nodes: _,
            merge,
            amends,
            moves,
            leaves_out,
            as_is,
        } = edit;
        let mut changes = changes;
        self.lay_out(&mut changes, &as_is, &mut left);
        let mut changes: Vec<FileChange> = changes
            .into_iter()
            .filter(
                |change| match (&change.bytes, self.files.get(&change.file)) {
                    (Some(new), Some(_)) if change.file == RULES_FILE && new.made().is_none() => {
                        let held = self.files.rules();
                        !held.laid_out() || !new.rules().alike(&held)
                    }
                    // What is only made once it is read is written because it changed.
                    (Some(new), Some(old)) => new.made().is_none() || new[..] != old[..],
                    (None, None) => false,
                    _ => true,
                },
            )
            .collect();
        if changes.is_empty() && scenes.iter().all(|scene| scene.changes.is_empty()) {
            return Ok(None);
        }
        for scene in &scenes {
            self.check_scene(scene)?;
        }
        let written = changes.iter().map(|change| change.file.clone());
        let scene_files = scenes.iter().map(|scene| scene_file(&scene.bundle));
        for file in written.chain(scene_files) {
            if save::leads_outside(&self.root, &file) {
                return Err(Box::new(EditRefusal {
                    problem: ContentProblem::new(
                        "leads out of the game",
                        &file,
                        "a file in the game's own folder",
                    ),
                    file,
                    pointer: String::new(),
                    errors: 1,
                }));
            }
        }
        self.identify_made(&mut changes, &mut left);
        let filled = self.filled_folders(&changes);
        changes.extend((filled.into_iter()).map(|entry| FileChange::new(entry, None)));
        let mut touched: BTreeSet<String> = changes.iter().map(|c| c.file.clone()).collect();
        // The game decodes only the media its content names, so a media file is checked through
        // whatever names it, and whatever named a file removed must do without it.
        for change in &changes {
            let usages = || self.usages_now();
            let named_by =
                |naming: PathUses| -> Vec<String> { naming.files().map(str::to_owned).collect() };
            touched.extend(match content_holding(&change.file) {
                Some(content) if change.bytes.is_none() => named_by(usages().of_content(content)),
                Some(_) => continue,
                None => named_by(usages().of_media(&change.file)),
            });
        }
        // What a scene names is read as the change to it is made.
        for scene in scenes.iter().filter(|scene| !scene.changes.is_empty()) {
            touched.remove(&scene_file(&scene.bundle));
        }
        let touched: Vec<String> = touched.into_iter().collect();
        // Files that loaded whole and haven't changed since have no errors an edit may keep.
        let clean = self.whole();
        let known = match &self.checked {
            _ if clean => Known::Found(HashSet::new()),
            Some(checked)
                if checked.revision == self.files.revision() && checked.touched == touched =>
            {
                Known::Found(checked.errors.iter().map(error_key).collect())
            }
            _ => Known::Unchecked(standing.clone()),
        };
        let mut next = self.files.with(&changes);
        for scene in scenes.iter().filter(|scene| !scene.changes.is_empty()) {
            scene_files::put_scene(&mut next, scene, None);
        }
        left.become_those(&next);
        if !touched.is_empty() {
            self.hold_scenes(&standing, &mut left, &scenes);
        }
        Ok(Some(PreparedEdit {
            label,
            merge,
            amends,
            moves,
            leaves_out,
            from: self.files.revision(),
            next_reader: left.reader,
            next,
            changes,
            scenes,
            told: self.told_of(&touched),
            touched,
            known,
        }))
    }

    /// Whether any of `files` is told to have problems.
    fn told_of(&self, files: &[String]) -> bool {
        let refused = self.report.iter().flat_map(|report| &report.errors);
        let mut told = refused.chain(self.gaps.iter());
        told.any(|error| files.contains(&error.file))
    }

    /// Has each file `changes` write that the game writes, as JSON or as the fields code opens
    /// with, written as the game writes it, and gone where the game keeps none, but for those of
    /// `as_is`. A file that doesn't read whole stays as it is until it does.
    fn lay_out(&self, changes: &mut [FileChange], as_is: &BTreeSet<String>, left: &mut LeftFiles) {
        let laid = |change: &FileChange| {
            change.bytes.is_some()
                && (change.file.ends_with(".json") || files::holds_fields(&change.file))
                && !as_is.contains(&change.file)
        };
        if !changes.iter().any(laid) {
            return;
        }
        left.become_those(&self.files.with(changes));
        for change in changes.iter_mut().filter(|change| laid(change)) {
            if change.file == RULES_FILE {
                let written = left.reader.rules_as_written().map(Arc::new);
                change.bytes = written.map(FileBytes::of_rules).or(change.bytes.take());
                continue;
            }
            match left.reader.as_written(&change.file) {
                Some(FieldsFile::Holds(bytes)) => change.bytes = Some(FileBytes::from(bytes)),
                Some(FieldsFile::Gone) => change.bytes = None,
                None => {}
            }
        }
    }

    /// Gives each content file `changes` makes an identity of its own where the one it has is
    /// another file's: a file made where another was made, or copied with what it goes by. What a
    /// player holds of the other file stays that file.
    fn identify_made(&self, changes: &mut [FileChange], left: &mut LeftFiles) {
        let made: Vec<(usize, String)> = changes
            .iter()
            .enumerate()
            .filter(|(_, change)| change.bytes.is_some() && !self.files.contains(&change.file))
            .filter_map(|(at, change)| {
                let (table, path) = content_of(&change.file)?;
                let named = systems::registry().saved(table) && fields_file(path) == change.file;
                named.then(|| (at, path.to_owned()))
            })
            .collect();
        if made.is_empty() {
            return;
        }
        left.become_those(&self.files.with(changes));
        // One that states what it goes by moved here with it, so one that states nothing yields.
        let (stating, silent): (Vec<_>, Vec<_>) = made
            .into_iter()
            .partition(|(_, path)| left.reader.scope().identity_at(path) != Some(path.as_str()));
        for (at, path) in silent.into_iter().chain(stating) {
            let named = table_of(&path);
            let Some(names) = named.and_then(|table| left.reader.scope().files_named(table)) else {
                continue;
            };
            if names.sharing(&path).is_empty() {
                continue;
            }
            let identity = names.free_identity(&path);
            let change = &mut changes[at];
            let Some(bytes) = change
                .bytes
                .as_ref()
                .and_then(|bytes| identified(bytes, &path, &identity))
            else {
                continue;
            };
            change.bytes = Some(FileBytes::from(bytes));
            left.become_those(&self.files.with(changes));
        }
    }

    /// Takes in `checked`, unless it brings problems into the files it touches that they did not
    /// have before: what refuses an edit, so the editor never writes content the game would
    /// refuse. An edit prepared against files that have changed since is checked again here.
    pub fn commit(
        &mut self,
        checked: CheckedEdit,
        viewpoint: EditViewpoint,
    ) -> Result<(), Box<EditRefusal>> {
        if checked.from != self.files.revision() {
            let laid = checked.changes.iter().map(|change| change.file.clone());
            let edit = ContentEdit {
                label: checked.label,
                as_is: laid.collect(),
                changes: checked.changes,
                scenes: checked.scenes,
                nodes: BTreeMap::new(),
                merge: checked.merge,
                amends: checked.amends,
                moves: checked.moves,
                leaves_out: checked.leaves_out,
            };
            return match self.prepare(edit)? {
                Some(prepared) => self.commit(prepared.check(), viewpoint),
                None => Ok(()),
            };
        }
        if let Some(refusal) = checked.refusal() {
            return Err(refusal);
        }
        let CheckedEdit {
            label,
            merge,
            amends,
            moves,
            leaves_out,
            next,
            next_reader,
            mut changes,
            scenes,
            checked,
            read,
            problems,
            ..
        } = checked;
        // A scene file the edit also writes whole is that file change's to hold, as the edit
        // leaves it: taking the edit back then leaves the file as it stood, or no file.
        let written_whole: HashSet<String> = scenes
            .iter()
            .filter(|scene| !scene.changes.is_empty())
            .map(|scene| scene_file(&scene.bundle))
            .filter(|file| changes.iter().any(|change| &change.file == file))
            .collect();
        for change in &mut changes {
            if written_whole.contains(&change.file) {
                change.bytes = next.get(&change.file);
            }
        }
        self.checked = checked;
        let before: Vec<FileChange> = changes
            .iter()
            .map(|change| FileChange::back_to(&self.files, &change.file))
            .collect();
        self.judge_next(&label, Judged::of(leaves_out));
        let scene_steps: Vec<SceneStep> = scenes
            .iter()
            .filter(|scene| !scene.changes.is_empty())
            .filter(|scene| !written_whole.contains(&scene_file(&scene.bundle)))
            .map(|scene| {
                let file = scene_file(&scene.bundle);
                let written_alike = self.files.writes_alike(&file);
                SceneStep {
                    bundle: scene.bundle.clone(),
                    ops: SceneOps::Held {
                        ops: scene.changes.undo.clone(),
                        scope: scene.scope.clone(),
                    },
                    before: self.files.same_as(&file),
                    after: next.same_as(&file),
                    before_hash: self.files.later_hash(&file),
                    after_hash: next.later_hash(&file),
                    original: (!written_alike).then(|| self.files.get(&file)).flatten(),
                }
            })
            .collect();
        let were = self.files.clone();
        self.adopt((next, next_reader), problems, &scenes);
        for change in &mut changes {
            change.same_as = self.files.same_as(&change.file);
        }
        self.typed.keep(&self.files, read);
        self.note_scenes(scenes, &were, &written_whole);
        let later = || LaterEdit {
            after: changes.clone(),
            before: &before,
            scenes: scene_steps.clone(),
        };
        let amended = amends
            .as_deref()
            .is_some_and(|step| self.history.amend_last(step, &label, later()));
        let merged = amended || (merge && self.history.merge_into_last(&label, later()));
        if !merged {
            self.history.push(EditStep {
                words: String::new(),
                label,
                before,
                after: changes.into_iter().map(FileAfter::of).collect(),
                scenes: scene_steps,
                moves,
                leaves_out,
                page: viewpoint.page,
                selection: viewpoint.selection,
                camera: viewpoint.camera,
                at: SystemTime::now(),
                version: StepVersion::new(),
            });
        }
        if let Some(step) = self.history.undo_step() {
            let words = step_words::of(self, step);
            self.history.told(words);
        }
        Ok(())
    }

    /// Takes the last step that stands back. A step that can't be taken back any more, its scene
    /// or its place not what they were, is let go of, and those before it with it.
    pub fn undo(&mut self) -> Option<AppliedStep> {
        let mut step = self.history.undo_step()?.clone();
        let mut applied = AppliedStep::undone(&step);
        for after in &mut step.after {
            if let HeldAfter::Hash(_) = after.held {
                *after = FileAfter::of(FileChange::back_to(&self.files, &after.file));
            }
        }
        let changes = step.before.clone();
        applied.changed = self.places_apart(&changes);
        if self
            .revisit(&changes, &mut step.scenes, StepSide::Before)
            .is_none()
        {
            self.history.forget_standing();
            return None;
        }
        self.history.undone(step);
        while let [_, .., last] = self.unverified.make_contiguous()
            && self.history.since(&last.history).is_empty()
        {
            self.unverified.pop_back();
        }
        Some(applied)
    }

    /// Has what was done since the edits refused stand as it was made, after what was done since
    /// they were taken back: each step whose files hold what they held as it was made and name
    /// nothing that went, and that took nothing away that is named again. Steps that share a file
    /// stand or go back together.
    pub(crate) fn stand_since(&mut self, refused: &RefusedEdit) -> UnfitSteps {
        let (left, before) = refused.after(0);
        let mut apart = self.files.apart_from(left);
        let mut stand: Vec<_> = refused.history.since(before).into_iter().cloned().collect();
        let mut went_back = Vec::new();
        let ours = self.usages_now();
        let mut now = loop {
            while let Some(at) = stand.iter().position(|step| step.touches(&apart)) {
                let gone = stand.remove(at);
                apart.extend(gone.files());
                went_back.push(gone);
            }
            let kept: BTreeSet<String> = stand.iter().flat_map(|step| step.files()).collect();
            let mut files = self.files.clone();
            for file in &kept {
                files.hold_as(file, &refused.files);
            }
            let usages = Arc::new(ours.with_those_of(&kept, &refused.usages));
            let now = NamedFiles { files, usages };
            let unmet = self.unmet(&kept, (&refused.files, &self.files), &now);
            if unmet.is_empty() {
                break now;
            }
            apart.extend(unmet);
        };
        for (at, edits) in refused.edits.iter().enumerate().skip(1) {
            let (files, history) = refused.after(at);
            let mut made = history.since(&edits.history);
            made.retain(|step| stand.iter().any(|stands| stands.version == step.version));
            let Some(first) = made.first() else {
                continue;
            };
            self.judge_next(&first.label, edits.judged);
            for file in made.iter().flat_map(|step| step.files()) {
                self.files.hold_as(&file, files);
            }
            for step in made {
                self.history.stand(step.clone());
            }
        }
        self.name_as(NamedFiles {
            files: self.files.clone(),
            usages: now.usages.clone(),
        });
        let apart = now.files.apart_from(&refused.files);
        let mut undone = refused.history.undone_steps();
        let mut theirs = refused.files.clone();
        let fits = undone.iter().take_while(|step| {
            !step.touches(&apart) && self.fits_again(step, &mut theirs, &mut now)
        });
        let lost = undone.split_off(fits.count());
        self.history.offer(undone);
        self.hold_loaded();
        self.begin_load();
        went_back.sort_by_key(|step| step.version);
        UnfitSteps { went_back, lost }
    }

    /// Whether `step`, one undone in the folder that held `theirs`, can be made again in the one that
    /// holds `now`, as a step made there stands here: each is then the folder with it made again.
    fn fits_again(&self, step: &EditStep, theirs: &mut ProjectFiles, now: &mut NamedFiles) -> bool {
        let written = step.written();
        let files = now.files.with(&written);
        let changed = files.changed_since(&now.files);
        let reader = self.reader_of(&files);
        let next = now.followed(&reader, &files, &[]);
        let made = theirs.with(&written);
        let mut scenes = step.scenes.iter();
        let fits = scenes.all(|scene| scene_files::ops_among(&scene.ops, reader.scope()).is_some())
            && (self.unmet(&changed.into_iter().collect(), (&made, &now.files), &next)).is_empty();
        (*theirs, *now) = (made, next);
        fits
    }

    /// The files among those `kept` as `theirs` has them that can't be with the rest as `ours` has
    /// them, which `now` holds together: those that name what isn't there, and those that held what
    /// others name still.
    fn unmet(
        &self,
        kept: &BTreeSet<String>,
        (theirs, ours): (&ProjectFiles, &ProjectFiles),
        now: &NamedFiles,
    ) -> BTreeSet<String> {
        let lost = self.gone(theirs, &now.files);
        let taken = self.gone(ours, &now.files);
        let mut unmet = BTreeSet::new();
        let naming = |path| [now.usages.of_content(path), now.usages.of_media(path)];
        for file in lost
            .keys()
            .flat_map(|path| naming(path))
            .flat_map(|places| places.files())
        {
            if kept.contains(file) {
                unmet.insert(file.to_owned());
            }
        }
        for (path, held) in &taken {
            let mut files = naming(path).into_iter().flat_map(|places| places.files());
            if files.any(|file| !kept.contains(file)) {
                unmet.extend(held.iter().cloned());
            }
        }
        unmet
    }

    /// The files that held what is there no more, by its path: a thing, a file or a folder among
    /// `before` and not among `files`.
    fn gone(&self, before: &ProjectFiles, files: &ProjectFiles) -> BTreeMap<String, Vec<String>> {
        let rows = |files: &ProjectFiles| -> BTreeMap<String, String> {
            let reader = self.reader_of(files);
            let tables = systems::registry().table_names().into_iter();
            let rows = tables
                .filter(|table| rules::lists(table))
                .flat_map(|table| {
                    let named = reader.scope().files_named(table);
                    let words = reader.scope().paths_named(table).iter();
                    words.filter_map(move |word| {
                        let listed = named?.listed_at(named?.id_at(word)?)?;
                        Some((rules::path_of(table, word), listed.file.clone()))
                    })
                });
            rows.collect()
        };
        let changed = files.changed_since(before);
        let part_of = changed.iter().flat_map(|file| files::held_by(file));
        let mut gone: BTreeMap<String, Vec<String>> = part_of
            .filter(|path| rules::row_of(path).is_none() && files.files_of(path).is_empty())
            .map(|path| (path.to_owned(), before.files_of(path)))
            .filter(|(_, held)| !held.is_empty())
            .collect();
        if changed.iter().any(|file| rules::keeps_rows(file)) {
            let there = rows(files);
            let were = rows(before).into_iter();
            let lost = were.filter(|(row, _)| !there.contains_key(row));
            gone.extend(lost.map(|(row, list)| (row, vec![list])));
        }
        gone
    }

    pub(crate) fn redo(&mut self) -> Option<AppliedStep> {
        let mut step = self.history.redo_step()?.clone();
        let mut applied = AppliedStep::redone(&step);
        let changes = step.written();
        applied.changed = self.places_apart(&changes);
        let by_itself = self.judge_next(&step.label, Judged::of(step.leaves_out));
        if self
            .revisit(&changes, &mut step.scenes, StepSide::After)
            .is_none()
        {
            if by_itself {
                self.unverified.pop_back();
            }
            self.history.forget_undone();
            return None;
        }
        self.history.redone(step);
        Some(applied)
    }

    /// Where each file of values first holds something else once `changes` are written: a scene's
    /// things aside, which its view selects.
    fn places_apart(&self, changes: &[FileChange]) -> Vec<PagePlace> {
        let read = |bytes: &FileBytes| serde_json::from_slice::<serde_json::Value>(bytes).ok();
        let place = |change: &FileChange| {
            let file = &change.file;
            let holds_values = file.ends_with(".json")
                && content_holding(file).is_none_or(|thing| *file != scene_file(thing));
            if !holds_values {
                return None;
            }
            let (was, now) = (self.files.get(file)?, change.bytes.as_ref()?);
            Some(PagePlace {
                pointer: step_words::first_apart(&read(&was)?, &read(now)?)?,
                file: file.clone(),
            })
        };
        changes.iter().filter_map(place).collect()
    }

    pub fn jump(&mut self, index: usize) -> Option<AppliedStep> {
        let mut last = None;
        while self.history.applied() > index {
            let Some(applied) = self.undo() else {
                break;
            };
            last = Some(applied.after(last));
        }
        while self.history.applied() < index {
            let Some(applied) = self.redo() else {
                break;
            };
            last = Some(applied.after(last));
        }
        last
    }

    /// Brings the files to `side` of a step: `changes` written, and each scene of `scenes` changed
    /// by its changes, which then hold those that take this back. Nothing changes when a scene's
    /// changes can't be made, or a file would be written outside the game's folder.
    fn revisit(
        &mut self,
        changes: &[FileChange],
        scenes: &mut [SceneStep],
        side: StepSide,
    ) -> Option<()> {
        let files = changes.iter().map(|change| change.file.clone());
        let scene_files = scenes.iter().map(|scene| scene_file(&scene.bundle));
        if files
            .chain(scene_files)
            .any(|file| save::leads_outside(&self.root, &file))
        {
            return None;
        }
        let mut next = self.files.with(changes);
        let standing = Arc::new(self.holding_reader());
        let mut left = LeftFiles {
            files: self.files.clone(),
            reader: standing.clone(),
        };
        left.become_those(&next);
        // A scene meets its changes among the paths of both sides: what it held may name a file
        // the step takes away, and what the changes put in it a file the step makes.
        let made_files: Vec<FileChange> = changes
            .iter()
            .filter(|change| change.bytes.is_some())
            .cloned()
            .collect();
        let reader = self.reader_of(&self.files.with(&made_files));
        let mut made = Vec::new();
        for scene in scenes.iter_mut() {
            let file = scene_file(&scene.bundle);
            let usages = LazyCell::new(|| self.usages_now());
            let read = crate::views::area::nodes::bundle_in(self, &scene.bundle)?;
            let named = || Some(&**usages);
            let read = scene_files::read_among(read, &file, named, (&standing, &reader))?;
            let ops = scene_files::ops_among(&scene.ops, reader.scope())?;
            let mut nodes = read.nodes().to_vec();
            let changes = SceneChanges::made(&mut nodes, ops).ok()?;
            let changed = SceneChange::of(&reader, &scene.bundle, read.with_nodes(nodes), changes);
            let changed = changed.ok()?;
            let read = {
                let after = LazyCell::new(|| usages.after_scene(&reader, &changed, None));
                let scene = changed.scene.clone();
                let named = || after.as_ref();
                scene_files::read_among(scene, &file, named, (&reader, &left.reader))?
            };
            let changed =
                SceneChange::of(&left.reader, &scene.bundle, read, changed.changes).ok()?;
            let stood = self.files.same_as(&file);
            let same_as = match side {
                StepSide::Before => scene.before,
                StepSide::After => scene.after,
            };
            match &scene.original {
                Some(original) if side == StepSide::Before => {
                    next.restore(file.clone(), original.clone(), same_as);
                }
                _ => {
                    scene_files::put_scene(&mut next, &changed, same_as);
                }
            }
            let stands = next.same_as(&file);
            (scene.before, scene.after) = match side {
                StepSide::Before => (stands, stood),
                StepSide::After => (stood, stands),
            };
            made.push((scene, changed));
        }
        let mut kept = Vec::new();
        for (scene, changed) in made {
            scene.ops = SceneOps::Held {
                ops: changed.changes.undo.clone(),
                scope: reader.scope().clone(),
            };
            kept.push(changed);
        }
        // What a scene names was read as the change to it was made.
        let scene_files: HashSet<String> = (kept.iter())
            .map(|scene| scene_file(&scene.bundle))
            .collect();
        let mut touched: Vec<String> = next.changed_since(&self.files);
        touched.retain(|file| !scene_files.contains(file));
        left.become_those(&next);
        if !touched.is_empty() {
            self.hold_scenes(&standing, &mut left, &kept);
        }
        let reader = left.reader;
        let problems = if checks_within((&reader, &next), &touched, CHECKED_ON_THE_FRAME) {
            let before = problems_of(&standing, &touched);
            ProblemsChanged::between(&before, &reader.check(&touched).errors)
        } else {
            ProblemsChanged::default()
        };
        let were = self.files.clone();
        self.adopt((next, reader), problems, &kept);
        self.note_scenes(kept, &were, &HashSet::new());
        Some(())
    }

    /// Takes `next` for the files, which `reader` reads, with what that does to their `problems`
    /// until a load tells anew.
    fn adopt(
        &mut self,
        (next, reader): (ProjectFiles, Arc<FolderReader>),
        problems: ProblemsChanged,
        scenes: &[SceneChange],
    ) {
        let ProblemsChanged {
            mut mended,
            lacking,
        } = problems;
        // What one file lacks by another's word is found by a load alone, yet a value given is
        // there at once.
        let edited: HashSet<String> = next.changed_since(&self.files).into_iter().collect();
        let given = (self.gaps.iter())
            .filter(|gap| edited.contains(&gap.file) && gap.problem.weight == Weight::Gap)
            .filter(|gap| states(&next, gap) && !states(&self.files, gap));
        mended.extend(given.map(error_key));
        let rewritten = self.written_otherwise(edited.iter().map(String::as_str), scenes);
        self.files = next;
        self.typed.read_by(&self.files, reader);
        self.match_scenes(rewritten);
        let stands = |error: &&LoadError| !mended.contains(&error_key(error));
        let gaps = self.gaps.iter().filter(&stands).cloned();
        self.gaps = gaps.chain(lacking).collect();
        if let Some(report) = &mut self.report {
            Arc::make_mut(report).errors.retain(|error| stands(&error));
        }
        self.begin_load();
    }

    /// The step of the files that the content in hand holds: whatever shows an act by itself lets go
    /// of it once this has come to the step that made it.
    pub fn content_step(&self) -> Option<FilesStep> {
        self.followed.as_ref().map(ProjectFiles::step)
    }

    /// What the job that last brought the areas in sight to an edit had each kind of their parts and of
    /// their scenes' maps make again, and the step of the files it brought them to, which may take in several edits.
    pub fn area_work(&self) -> Option<(FilesStep, &AreaWork)> {
        self.area_work.as_ref().map(|(step, work)| (*step, work))
    }

    /// The files the content in hand is made of, or those there are while there is none.
    pub fn content_files(&self) -> &ProjectFiles {
        self.followed.as_ref().unwrap_or(&self.files)
    }

    /// Has the views draw the game loaded last, brought to the files from there.
    fn hold_loaded(&mut self) {
        self.from_loaded = true;
    }

    /// Goes by what named what among the files loaded last.
    fn name_as_loaded(&mut self) {
        if let Some(files) = self.loaded_from.clone() {
            let usages = self.loaded_usages.clone();
            self.name_as(NamedFiles { files, usages });
        }
    }

    /// The content in hand with the practice ground every stage stands on: every id of the one
    /// stands for the same in the other.
    pub fn staged(&self) -> Option<Content> {
        self.staged.clone()
    }

    /// Every place that names the thing or the file at `path` from outside it: what is counted
    /// as using it, wherever that is told.
    pub(crate) fn places_naming(&self, path: &str) -> Vec<ContentUsage> {
        self.usages.outside_of(path, &self.files).collect()
    }

    /// What reaches the thing at `path` by its kind and names it nowhere.
    pub(crate) fn reached_by_kind(&self, path: &str) -> Vec<KindReach> {
        self.overview().reaches.at(path).to_vec()
    }

    /// What is told of the game as a whole, as it was last worked out.
    pub(crate) fn overview(&self) -> Arc<GameOverview> {
        self.overview.told(self)
    }

    /// Whether the game has come to something since that was worked out.
    pub(crate) fn overview_is_behind(&self) -> bool {
        self.overview.is_behind(self)
    }

    /// How many places use the thing or the file at `path`: those that name it, and those that
    /// reach it by its kind.
    pub(crate) fn uses_of(&self, path: &str) -> usize {
        self.places_naming(path).len() + self.reached_by_kind(path).len()
    }

    fn begin_load(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let files = self.judged().clone();
        self.judging = files.revision();
        let (last, unused, clips) = (
            self.loaded_usages.clone(),
            self.unused.clone(),
            self.clips.clone(),
        );
        let (reader, were) = (self.reader(), self.files.clone());
        let (loaded, held) = (self.loaded.clone(), self.content.clone());
        let (sender, receiver) = mpsc::channel();
        self.loading = Some(ChannelInbox::new(receiver));
        CHECKING.thread(&self.work, move |off| {
            let load = || {
                reader.read_rules_ahead();
                let reader = read_on((&reader, &were), &files);
                let before = MadeBefore {
                    loaded,
                    held,
                    ids: Some(reader.scope().paths_only()),
                };
                Loaded::of(
                    (&files, &reader),
                    (LoadPurpose::Check, Beside::Views),
                    Some((&last, &unused)),
                    (before, &clips),
                    Read::Whole,
                    off,
                )
            };
            let ended = catch_unwind(AssertUnwindSafe(load));
            let _ = sender.send(ended);
        });
    }

    fn install(&mut self, loaded: Loaded) {
        self.keep_rows(&loaded);
        self.moved_outside.clear();
        self.last_load = Some(loaded.took);
        self.last_usages = Some(loaded.usages_took);
        let replaced = (
            std::mem::replace(&mut self.loaded_usages, loaded.usages),
            std::mem::replace(&mut self.unused, loaded.unused),
            self.loaded.replace(loaded.content),
            self.loaded_from.replace(loaded.files),
        );
        drop_in_background(replaced);
        self.asset_copies = loaded.asset_copies;
        self.generation += 1;
        // What stands in for a thing that lacks a value, and whether the thing still lacks it, can
        // rest on what only a whole load holds the game to, so the load has the last word on it.
        if self.content.is_none() {
            self.name_as_loaded();
        }
        let either = [&self.loaded, &self.content];
        let stands_in = either.into_iter().flatten().any(Content::stands_in);
        if self.content.is_none() || stands_in || !self.behind.is_empty() {
            self.hold_loaded();
        }
    }

    /// Has the reads of the files take their rows from the content `loaded` holds, when it was
    /// loaded from the files as they stand, so no view reads again what a load just read. Where
    /// something stands in for a thing the content holds others in its place, which are no reads
    /// of the files.
    fn keep_rows(&self, loaded: &Loaded) {
        if loaded.revision == self.files.revision() && !loaded.content.stands_in() {
            self.typed
                .loaded(&self.files, &loaded.files, loaded.content.clone());
        }
    }

    /// Takes up the history `read` from disk, and keeps it there from here on. Answers the file it
    /// was to be read from where that holds no history, to be set aside.
    pub fn take_history(&mut self, read: HistoryRead) -> Option<PathBuf> {
        let HistoryRead {
            steps,
            keeper,
            broken,
        } = read;
        let aside = broken.then(|| keeper.file().to_path_buf());
        self.history = EditHistory::of(steps);
        self.history_kept = self.history.revision();
        self.keeper = Some(Arc::new(Mutex::new(keeper)));
        aside
    }

    /// Keeps the versions of the game's models in `kept` from here on, those that stand now in the
    /// background.
    pub(crate) fn keep_models(&mut self, kept: KeptModels) {
        self.kept_models = Some(kept.clone());
        let (files, usages) = (self.files.clone(), self.usages_now());
        let steps = self.history.steps().iter();
        let named = steps.flat_map(|step| {
            let before = step.before.iter().map(|before| before.file.clone());
            before.chain(step.after.iter().map(|after| after.file.clone()))
        });
        let named: BTreeSet<String> = named.collect();
        // An edit made while they are looked over keeps versions too, which no other program saved
        // over.
        let known = kept.paths();
        let (sender, receiver) = mpsc::channel();
        self.looked_over = Some(ChannelInbox::new(receiver));
        self.work.thread(&KEEPING_MODELS, move |_| {
            let _ = sender.send(kept.look_over(&files, &usages, &named, &known));
        });
    }

    /// The models found saved by another program while the editor was closed, once they are looked
    /// over: each is then a step of the history, which takes it back.
    pub(crate) fn take_looked_over(&mut self) -> Vec<String> {
        let looked_over = self.looked_over.as_ref().map(ChannelInbox::try_recv);
        let Some(Ok(found)) = looked_over else {
            return Vec::new();
        };
        self.looked_over = None;
        let (saved, _) = self.saved_over(&found.iter().cloned().collect());
        self.saved_outside(saved);
        found
    }

    /// Whether every edit is on disk.
    pub fn saved(&self) -> EditorSaved {
        if self.read_only.is_some() {
            EditorSaved::ReadOnly
        } else if self.not_written.is_some() {
            EditorSaved::NotSaved
        } else if !self.unverified.is_empty() || self.writing.is_some() || self.to_write() {
            EditorSaved::Saving
        } else {
            EditorSaved::Saved
        }
    }

    /// Why the edits are not on disk, while a write fails.
    pub fn not_written(&self) -> Option<&WriteRefusal> {
        self.not_written.as_ref().map(|failed| &failed.refusal)
    }

    /// Why something done to the game is not on disk, where it can't be for now.
    pub fn unwritten(&self) -> Option<WriteRefusal> {
        let moved_on = self.moved_on.first().map(|file| WriteRefusal {
            file: file.clone(),
            reason: "another program changed it".to_owned(),
        });
        self.not_written().cloned().or(moved_on)
    }

    /// Whether the disk holds everything done to the game, or can't for now.
    pub(crate) fn written_out(&self) -> bool {
        let writing = self.saved() == EditorSaved::Saving;
        let judged = !self.loading() && self.refused.is_empty();
        judged && !self.writing() && (!writing || self.unwritten().is_some())
    }

    /// Whether the disk lacks anything of the files, or of the history.
    fn to_write(&self) -> bool {
        self.files.changed().next().is_some() || self.history_to_keep()
    }

    fn history_to_keep(&self) -> bool {
        self.keeper.is_some() && self.history_kept != self.history.revision()
    }

    fn poll_writing(&mut self) {
        if let Some(writing) = &self.writing {
            match writing.try_recv() {
                Ok(done) => {
                    self.writing = None;
                    self.take_written(done);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.writing = None,
            }
        }
        let again = self.not_written.as_ref().is_none_or(|failed| {
            failed.files != self.files.revision() || failed.at.elapsed() >= WRITE_AGAIN_AFTER
        });
        let settled = !self.loading() && !self.reading_disk && self.moved_on.is_empty();
        if settled && again && self.read_only.is_none() && self.to_write() {
            self.begin_writing();
        }
    }

    fn begin_writing(&mut self) {
        let history = self
            .keeper
            .clone()
            .filter(|_| self.history_to_keep())
            .map(|keeper| HistoryKept {
                keeper,
                steps: self.history.standing().to_vec(),
                reader: self.reader(),
                revision: self.history.revision(),
            });
        let writing = Writing {
            root: self.root.clone(),
            files: self.files.clone(),
            history,
            models: (self.kept_models.clone()).map(|models| (models, self.usages.clone())),
        };
        let (sender, receiver) = mpsc::channel();
        self.writing = Some(ChannelInbox::new(receiver));
        self.work.thread(&WRITING, move |_| {
            let _ = sender.send(writing.run());
        });
    }

    fn take_written(&mut self, done: WritingDone) {
        for wrote in &done.written {
            if self.files.looks_otherwise(&wrote.path, wrote.now) {
                self.wrote.insert(wrote.path.clone());
            }
            self.files.written(wrote);
            for before in &mut self.unverified {
                before.files.written(wrote);
            }
        }
        if let Some(kept) = done.kept {
            self.history_kept = kept;
        }
        self.moved_on = done.moved_on;
        self.not_written = done.refused.map(|refusal| NotWritten {
            refusal,
            at: Instant::now(),
            files: self.files.revision(),
        });
    }

    /// Waits until the disk holds everything the loads vouch for, or says why it can't.
    pub fn write_out(&mut self) -> Result<(), WriteRefusal> {
        loop {
            self.finish_loads();
            if let Some(done) = self.writing.take().and_then(|writing| writing.recv()) {
                self.take_written(done);
                if let Some(refusal) = self.unwritten() {
                    return Err(refusal);
                }
            }
            if self.read_only.is_some() || !self.to_write() {
                return Ok(());
            }
            self.begin_writing();
        }
    }

    /// Whether the files being written, or found changed on disk as they were to be, keep the disk
    /// from being read or from being let go of.
    pub(crate) fn writing(&self) -> bool {
        self.writing.is_some()
    }

    /// Whether files were found changed on disk as they were to be written.
    pub(crate) fn finds_disk_changed(&self) -> bool {
        !self.moved_on.is_empty()
    }

    /// Takes in what changed on disk as [`Project::take_outside`] does, waiting for every step:
    /// the edits made since the last load to be vouched for, the disk to be read, and the folder
    /// to load again.
    pub fn outside_changes(&mut self, change: FolderChange) -> Vec<String> {
        self.settle_unverified();
        if let Some(done) = self.writing.take().and_then(|writing| writing.recv()) {
            self.take_written(done);
        }
        let read = self.reading_disk(change).read(&Progress::default());
        let taken = self.take_outside(read);
        if self.loading() {
            self.settle();
        }
        if !taken.is_empty() {
            self.reloaded_outside(taken.len());
        }
        taken
    }

    /// What of `change` the editor doesn't know of: none when all of it is what it wrote itself, so
    /// its own writing never has whoever works in it wait.
    pub fn unknown_of(&mut self, change: FolderChange) -> Option<FolderChange> {
        let FolderChange::Files(paths) = change else {
            return Some(change);
        };
        let mut unknown = held_by(&self.root, &self.files, paths);
        unknown.retain(|path| {
            let own = self.wrote.remove(path);
            let now = OnDisk::at(&self.root.join(path));
            let same_file = matches!(now, Some(OnDisk::File(_)));
            self.files.looks_otherwise(path, now) || (same_file && !own)
        });
        (!unknown.is_empty()).then_some(FolderChange::Files(unknown))
    }

    /// What reads how the files `change` may touch stand on disk now, on any thread, once the
    /// edits made since the last load are vouched for and nothing is being written;
    /// [`Project::take_outside`] takes it in, and nothing is written until then.
    pub fn reading_disk(&mut self, change: FolderChange) -> DiskReading {
        self.reading_disk = true;
        let found = std::mem::take(&mut self.moved_on);
        let change = match change {
            FolderChange::Files(paths) => {
                FolderChange::Files(paths.into_iter().chain(found).collect())
            }
            FolderChange::Unknown => FolderChange::Unknown,
        };
        DiskReading {
            root: self.root.clone(),
            files: self.files.clone(),
            change,
        }
    }

    /// Takes in what changed on disk, as the disk has it, whatever the editor holds: answers the
    /// files that hold something else than they did. What wrote them last can't be gone back over
    /// any more, nor anything before it, and the folder loads again; once that load is in,
    /// [`Project::reloaded_outside`] says how it went.
    pub fn take_outside(&mut self, read: DiskRead) -> Vec<String> {
        // An edit refused later would put back what the folder held before the change on disk.
        debug_assert!(self.unverified.is_empty(), "every edit is judged by now");
        self.reading_disk = false;
        let mut taken = BTreeSet::new();
        let changed = (read.changes.iter()).filter(|change| !change.alike);
        let scenes = self.written_otherwise(changed.map(|change| change.path.as_str()), &[]);
        for change in read.changes {
            match change.now {
                Some(OnDisk::File(now)) if change.alike => {
                    self.files.touched_on_disk(&change.path, now);
                }
                now => {
                    self.files.take_from_disk(&change.path, now);
                    taken.insert(change.path);
                }
            }
        }
        self.match_scenes(scenes);
        if !taken.is_empty() {
            let (saved, rest) = self.saved_over(&taken);
            self.history.forget(&rest);
            self.saved_outside(saved);
        }
        let of_files_gone = |report: &Arc<LoadReport>| report.is_of_files_gone();
        // A file may be back as it was, which is no change, and be what the last load missed.
        if !taken.is_empty() || self.report.as_ref().is_some_and(of_files_gone) {
            self.reload();
        }
        taken.into_iter().collect()
    }

    /// The models and clips among `taken` another program saved over what the editor still has a copy
    /// of, each as it was and as it is, and the rest of `taken`.
    fn saved_over(
        &self,
        taken: &BTreeSet<String>,
    ) -> (Vec<(FileChange, FileAfter)>, BTreeSet<String>) {
        let usages = self.usages_now();
        let mut saved = Vec::new();
        let mut rest = BTreeSet::new();
        for file in taken {
            let model = kept::is_used(&usages, file);
            let kept = self.kept_models.as_ref().filter(|_| model);
            let was = match kept {
                Some(kept) => kept.of(file).map(FileBytes::from),
                None => self.clips.get(file),
            };
            let both = was.zip(self.files.get(file));
            let unfinished = both.filter(|(_, now)| !model || !gltf::is_signed(now));
            let Some((was, now)) = unfinished else {
                rest.insert(file.clone());
                continue;
            };
            let was = FileChange::new(file.clone(), Some(was));
            let now = FileChange {
                same_as: self.files.same_as(file),
                ..FileChange::new(file.clone(), Some(now))
            };
            saved.push((was, FileAfter::of(now)));
        }
        (saved, rest)
    }

    /// Makes what another program saved over models and clips steps of the history, which take it
    /// back: each model its own, and the clips one.
    fn saved_outside(&mut self, saved: Vec<(FileChange, FileAfter)>) {
        let (models, clips): (Vec<_>, Vec<_>) =
            saved.into_iter().partition(|(was, _)| is_model(&was.file));
        for model in models {
            self.saved_step(saved_label(&model.0.file), vec![model]);
        }
        let called = match clips.as_slice() {
            [] => return,
            [(one, _)] => {
                let thing = content_holding(&one.file).unwrap_or(&one.file);
                title_of_file(thing)
            }
            many => words::counted(many.len(), "clip"),
        };
        self.saved_step(format!("Save {called} in another program"), clips);
    }

    fn saved_step(&mut self, label: String, saved: Vec<(FileChange, FileAfter)>) {
        let (before, after): (Vec<_>, Vec<_>) = saved.into_iter().unzip();
        let step = EditStep {
            label,
            words: String::new(),
            before,
            after,
            scenes: Vec::new(),
            moves: Vec::new(),
            leaves_out: false,
            page: None,
            selection: RowSelection::default(),
            camera: None,
            at: SystemTime::now(),
            version: StepVersion::new(),
        };
        let words = step_words::of(self, &step);
        self.history.push(step);
        self.history.told(words);
    }

    /// The entries keeping folders that were empty and that `changes` put something in: a folder
    /// is kept by its entry only while nothing else is in it, as the disk shows it.
    fn filled_folders(&self, changes: &[FileChange]) -> BTreeSet<String> {
        let mut filled = BTreeSet::new();
        for change in changes.iter().filter(|change| change.bytes.is_some()) {
            let mut folder = parent_of(change.file.trim_end_matches('/'));
            while !folder.is_empty() {
                let entry = files::folder_entry(folder);
                if self.files.contains(&entry) && !changes.iter().any(|change| change.file == entry)
                {
                    filled.insert(entry);
                }
                folder = parent_of(folder);
            }
        }
        filled
    }

    /// Notes how the load after files were rewritten from outside went, once it is in: if it
    /// failed, `rewrote` says how many files the failure came in with.
    pub fn reloaded_outside(&mut self, rewrote: usize) {
        self.outside_rewrote = if self.report.is_some() { rewrote } else { 0 };
        self.moved_outside = match self.report {
            Some(_) => moved_outside(&self.usages_now(), &self.files),
            None => Vec::new(),
        };
    }
}

/// What the step that takes in the model `file` another program saved is labelled.
pub(crate) fn saved_label(file: &str) -> String {
    let thing = content_holding(file).unwrap_or(file);
    format!("Save {} in another program", title_of_file(thing))
}

/// What a load runs beside: the views of the game drawn meanwhile, or none yet, as a folder opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Beside {
    NoView,
    Views,
}

/// How much is read of a game something is wrong with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// Nothing: it is told what is wrong with it.
    Whole,
    /// All but the things something is wrong with, and what names them.
    AroundFaults,
}

impl Loaded {
    /// The files, which `reader` reads, loaded for `purpose`, and the usages they hold, worked out
    /// side by side: anew only in the files `last` didn't read as they stand, and taking in what was
    /// worked out `before` that still holds alike. What is unused is `last`'s while the files name
    /// what they named.
    fn of(
        (files, reader): (&ProjectFiles, &FolderReader),
        (purpose, beside): (LoadPurpose, Beside),
        last: Option<(&ContentUsages, &Arc<UnusedContent>)>,
        (before, clips): (MadeBefore, &HeldClips),
        read: Read,
        off: &OffFrame,
    ) -> Result<Loaded, LoadReport> {
        let began = Instant::now();
        let (loaded, (usages, usages_took)) = rayon::join(
            || load_for(files, purpose, before, read, off),
            || {
                let started = Instant::now();
                (
                    Arc::new(ContentUsages::build(
                        reader,
                        files,
                        last.map(|(usages, _)| usages),
                    )),
                    started.elapsed(),
                )
            },
        );
        let (content, took) = loaded?;
        timeline::note(
            format!("editor: content loaded to {purpose:?}"),
            began,
            took,
        );
        timeline::note("editor: usages built".to_owned(), began, usages_took);
        let unused = match last {
            Some((before, unused)) if usages.name_as(before) => unused.clone(),
            _ => Arc::new(timeline::time("editor: unused content found", || {
                UnusedContent::find(files, &usages)
            })),
        };
        let told_of = content.as_files_hold();
        let gaps: Arc<[LoadError]> = content.gaps().into();
        let whole = content.flaws().is_empty() && gaps.is_empty();
        let judged = (purpose == LoadPurpose::Check).then(|| {
            timeline::time("editor: judged files kept", || {
                let held = (content.hashes_held(), content.built::<BundlePartLists>());
                Arc::new(JudgedFiles::of(files, held, whole))
            })
        });
        let asset_copies = timeline::time("editor: copies found", || {
            Arc::new(AssetCopies::in_folder(files, content.built::<FileHashes>()))
        });
        let read_for_views = || {
            rayon::join(
                || timeline::time("editor: area tops read", || read_area_tops(&content)),
                || content.built::<CompiledVfxShaders>().read(),
            );
        };
        match beside {
            // With no view of the game to draw yet, there are no frames for the workers to slow.
            Beside::NoView => par::on_every_thread(read_for_views),
            Beside::Views => read_for_views(),
        }
        Ok(Loaded {
            clips: (purpose == LoadPurpose::Check).then(|| HeldClips::of(files, clips)),
            flaws: (purpose == LoadPurpose::Check).then(|| content.flaws().into()),
            warnings: (purpose == LoadPurpose::Check)
                .then(|| told_of.built::<LoadWarnings>().0.as_slice().into()),
            hints: (purpose == LoadPurpose::Check)
                .then(|| crate::views::area::problems::warp_hints(told_of).into()),
            unfinished: unfinished_models(told_of),
            gaps,
            judged,
            asset_copies,
            content,
            revision: files.revision(),
            files: files.clone(),
            usages,
            unused,
            took,
            usages_took,
        })
    }
}

/// The rule a model another program saved breaks until it is taken in.
pub(crate) const UNFINISHED: &str = "unfinished model";

fn unfinished_models(content: &Content) -> Arc<[LoadError]> {
    let models = content.built::<media::GltfInfos>().0.iter();
    let unfinished = models.filter(|(_, info)| !info.signed);
    let mut unfinished: Vec<LoadError> = unfinished
        .map(|(path, _)| LoadError {
            file: path.clone(),
            at: WholeFile,
            problem: ContentProblem {
                rule: UNFINISHED,
                found: "a model saved by another program".to_owned(),
                expected: "one that was taken in".to_owned(),
                nearest: None,
                spot: None,
                weight: Weight::Flaw,
            },
        })
        .collect();
    unfinished.sort_by(|one, other| one.file.cmp(&other.file));
    unfinished.into()
}

/// Reads the top tiles of every area's grounds into memory, as the game does before it shows an
/// area, so no view of one works out on a frame what the files under them say.
fn read_area_tops(content: &Content) {
    let ids: Vec<AreaId> = content.ids::<AreaDef>().collect();
    ids.into_par_iter()
        .filter_map(|id| area::loaded(content, id))
        .for_each(|area| area.read_tops());
}

/// A path the folder's references name that is gone from disk, and the one file of the same
/// name and type now found elsewhere in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedOutside {
    pub from: String,
    pub to: String,
    pub references: usize,
}

/// Every path named at the last load that is gone now, with where a file of its name and type is.
fn moved_outside(usages: &ContentUsages, files: &ProjectFiles) -> Vec<MovedOutside> {
    let index = files.index();
    let name = |path: &str| crate::moves::file_name(path).to_owned();
    let found = |from: &str, candidates: Vec<&str>| {
        let mut same = candidates
            .into_iter()
            .filter(|path| name(path) == name(from));
        match (same.next(), same.next()) {
            (Some(only), None) => Some(only.to_owned()),
            _ => None,
        }
    };
    let content = usages.content().filter_map(|(from, uses)| {
        let table = table_of(from)?;
        if index.is_content(from) {
            return None;
        }
        let to = found(from, index.paths_of(table).collect())?;
        Some(MovedOutside {
            from: from.to_owned(),
            to,
            references: uses.len(),
        })
    });
    let media = usages.media().filter_map(|(from, uses)| {
        if index.media.contains(from) {
            return None;
        }
        let to = found(from, index.media.iter().map(String::as_str).collect())?;
        Some(MovedOutside {
            from: from.to_owned(),
            to,
            references: uses.len(),
        })
    });
    let mut moved: Vec<MovedOutside> = content.chain(media).collect();
    moved.sort_by(|a, b| a.from.cmp(&b.from));
    moved
}

/// The files an edit leaves as far as it is worked out, and what reads them: the folder is listed
/// again only as paths come or go, however many steps working it out takes.
struct LeftFiles {
    files: ProjectFiles,
    reader: Arc<FolderReader>,
}

impl LeftFiles {
    fn become_those(&mut self, files: &ProjectFiles) {
        self.reader = Arc::new(read_on((&self.reader, &self.files), files));
        self.files = files.clone();
    }
}

/// What reads `files`, which `reader` read as they were: the ids it gives files stand for them still.
fn read_on((reader, were): (&FolderReader, &ProjectFiles), files: &ProjectFiles) -> FolderReader {
    reader.reading(Arc::new(files.clone()), &files.changed_since(were))
}

/// An edit worked out against the files as they stand, to be checked on any thread.
pub struct PreparedEdit {
    label: String,
    merge: bool,
    amends: Option<String>,
    moves: Vec<PathMove>,
    leaves_out: bool,
    /// The revision of the files it was worked out against.
    from: u64,
    next: ProjectFiles,
    next_reader: Arc<FolderReader>,
    changes: Vec<FileChange>,
    scenes: Vec<SceneChange>,
    /// The files whose problems the edit may change.
    touched: Vec<String>,
    known: Known,
    /// Whether the touched files are told to have problems.
    told: bool,
}

/// The problems the touched files have as they stand: found already, or to be found by reading
/// them.
enum Known {
    Found(HashSet<ErrorKey>),
    Unchecked(Arc<FolderReader>),
}

/// An edit and what checking the files after it found.
pub struct CheckedEdit {
    label: String,
    merge: bool,
    amends: Option<String>,
    moves: Vec<PathMove>,
    leaves_out: bool,
    from: u64,
    next: ProjectFiles,
    next_reader: Arc<FolderReader>,
    changes: Vec<FileChange>,
    scenes: Vec<SceneChange>,
    /// The problems it brings into the files it touches that they did not have before.
    introduced: Vec<LoadError>,
    /// What checking the files it touches found, when they were checked.
    checked: Option<Checked>,
    /// The content among the touched files that reads whole after it.
    read: Vec<WholeRow>,
    problems: ProblemsChanged,
}

/// What new files do to the problems the files before them are told to have, as reading the files
/// that differ tells: what they are told to have otherwise is what the last load found.
#[derive(Default)]
struct ProblemsChanged {
    mended: HashSet<ErrorKey>,
    /// What their things lack that they didn't.
    lacking: Vec<LoadError>,
}

impl ProblemsChanged {
    /// Those between files with the problems `before` and files with those `after`.
    fn between(before: &HashSet<ErrorKey>, after: &[LoadError]) -> ProblemsChanged {
        let standing: HashSet<ErrorKey> = after.iter().map(error_key).collect();
        let new = |error: &&LoadError| {
            error.problem.weight == Weight::Gap
                && left_to_state(error)
                && !before.contains(&error_key(error))
        };
        ProblemsChanged {
            mended: before.difference(&standing).cloned().collect(),
            lacking: after.iter().filter(new).cloned().collect(),
        }
    }
}

impl CheckedEdit {
    /// What refuses it, where its check found it to break something.
    pub(crate) fn refusal(&self) -> Option<Box<EditRefusal>> {
        let breaks = !self.introduced.is_empty();
        breaks.then(|| Box::new(EditRefusal::of_errors(&self.introduced)))
    }

    /// The files it writes.
    pub(crate) fn writes(&self) -> impl Iterator<Item = String> + '_ {
        let whole = self.changes.iter().map(|change| change.file.clone());
        whole.chain(self.scenes.iter().map(|scene| scene_file(&scene.bundle)))
    }
}

impl PreparedEdit {
    /// Whether its check may be waited for within a frame.
    pub fn checks_on_the_frame(&self) -> bool {
        let after = (&*self.next_reader, &self.next);
        checks_within(after, &self.touched, CHECKED_ON_THE_FRAME)
    }

    /// The edit taken as it is, for the load after it to vouch for.
    pub fn unchecked(self) -> CheckedEdit {
        CheckedEdit {
            label: self.label,
            merge: self.merge,
            amends: self.amends,
            leaves_out: self.leaves_out,
            moves: self.moves,
            from: self.from,
            checked: None,
            next: self.next,
            next_reader: self.next_reader,
            changes: self.changes,
            scenes: self.scenes,
            introduced: Vec::new(),
            read: Vec::new(),
            problems: ProblemsChanged::default(),
        }
    }

    /// Checks the files the edit touches after it, and as they stand where that finds problems,
    /// to tell those the edit introduces.
    pub fn check(self) -> CheckedEdit {
        let CheckedFiles { errors, read } = self.next_reader.check(&self.touched);
        let known = match self.known {
            // Neither has the edit brought problems, nor can it have mended any.
            _ if errors.is_empty() && !self.told => HashSet::new(),
            Known::Found(known) => known,
            Known::Unchecked(reader) => problems_of(&reader, &self.touched),
        };
        let introduced = errors
            .iter()
            .filter(|error| !left_to_state(error) && !known.contains(&error_key(error)))
            .cloned()
            .collect();
        let problems = ProblemsChanged::between(&known, &errors);
        CheckedEdit {
            label: self.label,
            merge: self.merge,
            amends: self.amends,
            leaves_out: self.leaves_out,
            moves: self.moves,
            from: self.from,
            checked: Some(Checked {
                revision: self.next.revision(),
                touched: self.touched,
                errors,
            }),
            next: self.next,
            next_reader: self.next_reader,
            changes: self.changes,
            scenes: self.scenes,
            introduced,
            read,
            problems,
        }
    }
}

/// The most bytes of content a check decodes on the frame: an edit whose check decodes more is taken
/// at once, and the load after it vouches for it.
const CHECKED_ON_THE_FRAME: usize = 64 << 10;

/// Whether checking `touched` of `files` decodes no more than `budget` bytes of content: what it
/// costs. Checking a part of a bundle reads the bundle whole, as the game does, however small the
/// part, and what others are laid over reads all of them; an image's cost is its pixels, not its
/// file.
fn checks_within(
    (reader, files): (&FolderReader, &ProjectFiles),
    touched: &[String],
    budget: usize,
) -> bool {
    let mut read: BTreeSet<String> = touched.iter().cloned().collect();
    let holding: BTreeSet<String> = touched
        .iter()
        .flat_map(|file| reader.read_from(file))
        .collect();
    for content in holding {
        read.extend(files.files_of(&content));
    }
    let mut decoded = 0;
    for file in &read {
        if file == RULES_FILE {
            decoded += reader.rules_to_read();
            continue;
        }
        match files.decoded_size(file) {
            DecodedSize::Known(size) => decoded += size,
            DecodedSize::NotMade if touched.contains(file) => return false,
            DecodedSize::NotMade => decoded += files.get(file).map_or(0, |bytes| bytes.len()),
        }
        if decoded > budget {
            return false;
        }
    }
    true
}

/// The file that keeps the fields of the area at `path`, and what it holds as `area` has them.
fn area_fields(project: &Project, path: &str, area: &AreaDef) -> Result<(String, Vec<u8>), String> {
    let written = match project.unfinished::<AreaDef>(path) {
        Some(read) => read.write_fields(area),
        None => project.reader().write_fields(path, area),
    };
    written.map_err(|error| format!("{} does not write: {error}", title_of_file(path)))
}

fn problems_of(reader: &FolderReader, files: &[String]) -> HashSet<ErrorKey> {
    reader.check(files).errors.iter().map(error_key).collect()
}

/// The path of the content, or of the settings, whose fields `file` keeps: none for the parts of a
/// bundle beside them.
fn laid_path(file: &str) -> Option<&str> {
    match file {
        SETTINGS_FILE => Some(file),
        file => content_holding(file).filter(|path| fields_file(path) == file),
    }
}

/// The files as they stand, to be loaded as a play-test would.
pub(crate) struct PlayableCheck(ProjectFiles);

impl PlayableCheck {
    /// The game as a server loads it to be played, or what keeps it from being.
    pub(crate) fn run(self, off: &OffFrame) -> Result<Content, LoadReport> {
        let folder = Arc::new(self.0);
        systems::load_content(folder, "it can't be played yet", LoadPurpose::Play, off)
    }
}

/// The side of a step the files are brought to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepSide {
    Before,
    After,
}

/// The files a change on disk may touch, to be read as they stand there now.
pub struct DiskReading {
    root: PathBuf,
    files: ProjectFiles,
    change: FolderChange,
}

/// How the files a change on disk touched stand there, against the files as the editor holds them.
pub struct DiskRead {
    changes: Vec<DiskChange>,
}

/// A file that stands on disk otherwise than the editor knew it to: `now` as it stands, and
/// whether it still holds what the editor knew it to hold.
struct DiskChange {
    path: String,
    now: Option<OnDisk>,
    alike: bool,
}

impl DiskReading {
    pub fn read(self, progress: &Progress) -> DiskRead {
        let DiskReading {
            root,
            files,
            change,
        } = self;
        let look = |path: String, now: Option<OnDisk>, may_look_alike: bool| {
            let otherwise = files.looks_otherwise(&path, now);
            if !otherwise && !may_look_alike {
                return None;
            }
            let alike = holds_alike(&root, &files, &path);
            let now = match now {
                Some(file @ OnDisk::File(_)) if !otherwise && !alike => {
                    std::fs::read(root.join(&path))
                        .ok()
                        .map(|bytes| file.written_anew(&bytes))
                }
                now => now,
            };
            let holds = matches!(now, Some(OnDisk::File(_)));
            (otherwise || (holds && !alike)).then_some(DiskChange { path, now, alike })
        };
        let changes = match change {
            FolderChange::Files(paths) => {
                let paths = held_by(&root, &files, paths).into_iter();
                let looked = paths.filter_map(|path| {
                    let now = OnDisk::at(&root.join(&path));
                    look(path, now, true)
                });
                looked.collect()
            }
            FolderChange::Unknown => {
                progress.doing("Listing the folder's files", None);
                let listed: BTreeMap<String, OnDisk> =
                    files::list(&root, &|listed| progress.done(listed))
                        .map(|listed| listed.into_iter().collect())
                        .unwrap_or_default();
                let mut all: BTreeSet<String> = listed.keys().cloned().collect();
                all.extend(files.on_disk_under("").cloned());
                let all: Vec<String> = all.into_iter().collect();
                progress.doing("Reading the folder's files", Some(all.len()));
                let looked = all.into_par_iter().filter_map(|path| {
                    let now = listed.get(&path).copied();
                    // What was never read can't be held as it was.
                    let was_read = match files.on_disk(&path) {
                        Some(OnDisk::File(was)) => files.known_hash(&path, was).is_some(),
                        _ => false,
                    };
                    let looked = look(path, now, was_read);
                    progress.one_more();
                    looked
                });
                looked.collect()
            }
        };
        DiskRead { changes }
    }
}

/// Every file and kept folder a change to `paths` may touch: each path itself and, for a folder or
/// a bundle, everything it holds on disk and held before.
fn held_by(root: &Path, files: &ProjectFiles, paths: Vec<String>) -> Vec<String> {
    let mut held: BTreeSet<String> = BTreeSet::new();
    for path in paths {
        let path = path.trim_end_matches('/').to_owned();
        let inside = files::folder_entry(&path);
        held.extend(files.paths_under(&inside).cloned());
        held.extend(files.on_disk_under(&inside).cloned());
        let on_disk = root.join(&path);
        if on_disk.is_dir() {
            let walked = files::list(&on_disk, &|_| {}).unwrap_or_default();
            held.extend(
                walked
                    .into_iter()
                    .map(|(file, _)| format!("{inside}{file}")),
            );
            if files::empty_folder(&on_disk).unwrap_or(false) {
                held.insert(inside);
            }
        } else {
            held.insert(path);
        }
    }
    held.into_iter().collect()
}

/// Whether the file at `path` holds on disk what it held when the editor last looked.
fn holds_alike(root: &Path, files: &ProjectFiles, path: &str) -> bool {
    let Some(OnDisk::File(was)) = files.on_disk(path) else {
        return false;
    };
    files.known_hash(path, was).is_some_and(|known| {
        std::fs::read(root.join(path)).is_ok_and(|bytes| hash(&bytes) == known)
    })
}

static CHECKING: PooledWork = PooledWork::behind("Checking the game", WorkStep::Loading);
static KEEPING_MODELS: WorkKind = WorkKind::new("Keeping the models", WorkStep::Refining);
static WRITING: WorkKind = WorkKind::new("Writing files", WorkStep::Refining);
/// How long a write the disk refused waits before it is tried again.
const WRITE_AGAIN_AFTER: Duration = Duration::from_secs(2);
static READYING_FORMS: WorkKind = WorkKind::new("Readying the forms", WorkStep::Loading);

/// What a report says came of a load that refuses the folder.
const NOT_LOADED: &str = "the folder did not load";

/// What states the values the game's own default files lack.
const SPARE: SpareDefault = crate::templates::starters_default;

/// How a load beside the views ended: with what it made or refused, or by breaking off.
type LoadEnded = std::thread::Result<Result<Loaded, LoadReport>>;

/// What is told of a load of `files` that broke off as `broke` says, of the game as a whole.
fn broken_off(files: &ProjectFiles, broke: Box<dyn Any + Send>) -> LoadReport {
    let said = (broke.downcast_ref::<String>().map(String::as_str))
        .or_else(|| broke.downcast_ref::<&str>().copied());
    let error = LoadError {
        file: SETTINGS_FILE.to_owned(),
        at: WholeFile,
        problem: ContentProblem::new(
            "check broke off",
            said.unwrap_or("for no reason it gave"),
            "a check of the game that comes to its end",
        ),
    };
    let build = engine::core::content::version::build();
    LoadReport::new(
        ContentFolder::name(files),
        build,
        "",
        NOT_LOADED,
        vec![error],
    )
}

pub fn load(files: &ProjectFiles, off: &OffFrame) -> Result<(Content, Duration), LoadReport> {
    let before = MadeBefore::default();
    load_for(files, LoadPurpose::Check, before, Read::Whole, off)
}

/// The files loaded for `purpose`, and how long it took.
fn load_for(
    files: &ProjectFiles,
    purpose: LoadPurpose,
    before: MadeBefore,
    read: Read,
    off: &OffFrame,
) -> Result<(Content, Duration), LoadReport> {
    let started = Instant::now();
    let folder = Arc::new(files.clone());
    let loaded = match read {
        Read::Whole => systems::load_making(folder, NOT_LOADED, purpose, before, SPARE, off),
        Read::AroundFaults => systems::load_around(folder, NOT_LOADED, purpose, SPARE, off),
    };
    loaded.map(|content| (content, started.elapsed()))
}

/// Whether `error` is a value or a file its thing still lacks that nothing else can give: an edit
/// may leave one, for its maker to give later. The settings lack none, since nothing reads without them.
fn left_to_state(error: &LoadError) -> bool {
    [NEEDED, MISSING_FILE].contains(&error.problem.rule)
        && error.problem.weight.is_lacking()
        && error.file != SETTINGS_FILE
}

/// Whether a value stands in `files` where `gap` is.
fn states(files: &ProjectFiles, gap: &LoadError) -> bool {
    let stated = files.json(&gap.file);
    let value = stated
        .as_ref()
        .and_then(|file| file.pointer(gap.at.pointer()));
    value.is_some_and(|value| !value.is_null())
}

/// What tells a problem apart: its file, the rule it breaks, and where in the file.
pub(crate) type ErrorKey = (String, &'static str, String);

/// What tells two reports of a problem apart, wherever in its file the problem moved to.
pub(crate) fn error_key(error: &LoadError) -> ErrorKey {
    (
        error.file.clone(),
        error.problem.rule,
        error.at.pointer().to_owned(),
    )
}
