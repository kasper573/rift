use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use engine::core::content::{ContentFile, table_of};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use engine::systems::area::group::GroupDef;

use super::AreaCameraState;
use super::files::{FileBytes, FileChange, FileStamp, hash};
use super::scene_files::scene_file;
use super::scene_versions::SceneVersion;
use crate::doc::history::SceneStep;
use crate::moves::PathMove;
use crate::tabs::EditorPage;

pub const MAX_STEPS: usize = 1000;
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// One step of the history: the files it wrote, as they were before it and after it, and the
/// scenes it changed, as the changes that take it back or make it again.
#[derive(Clone)]
pub struct EditStep {
    /// What the edit is called where it was made, which an edit that joins it goes by.
    pub label: String,
    /// What the step did, in words.
    pub words: String,
    pub before: Vec<FileChange>,
    pub after: Vec<FileAfter>,
    pub scenes: Vec<SceneStep>,
    /// Where it took what moved.
    pub moves: Vec<PathMove>,
    /// Whether it left things without what they named.
    pub leaves_out: bool,
    /// The page in front as it was made, by its paths before it.
    pub page: Option<EditorPage>,
    pub selection: RowSelection,
    pub camera: Option<AreaCameraState>,
    pub at: SystemTime,
    pub version: StepVersion,
}

/// Which step of the history a step is, and which it is of those it was as edits joined it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StepVersion {
    pub step: u64,
    pub joined: u64,
}

impl StepVersion {
    pub(crate) fn new() -> StepVersion {
        let step = next_number();
        StepVersion { step, joined: step }
    }

    fn join(&mut self) {
        self.joined = next_number();
    }
}

/// A file as a step left it.
#[derive(Clone)]
pub struct FileAfter {
    pub file: String,
    pub held: HeldAfter,
    /// The entry it held the same as, while the session that wrote it lasts.
    pub same_as: Option<FileStamp>,
}

#[derive(Clone)]
pub enum HeldAfter {
    /// Its bytes, none where the step took it away.
    Bytes(Option<FileBytes>),
    /// The hash of its bytes, all that is kept of them once their session is over.
    Hash(Option<String>),
}

impl FileAfter {
    pub(crate) fn of(change: FileChange) -> FileAfter {
        FileAfter {
            file: change.file,
            held: HeldAfter::Bytes(change.bytes),
            same_as: change.same_as,
        }
    }

    /// The hash of the file's bytes, none where the step took it away.
    pub(crate) fn hash(&self) -> Option<String> {
        match &self.held {
            HeldAfter::Bytes(bytes) => bytes.as_ref().map(|bytes| hash(bytes)),
            HeldAfter::Hash(hash) => hash.clone(),
        }
    }

    /// The bytes the step left the file with, while the session that wrote them lasts.
    pub(crate) fn bytes(&self) -> Option<&FileBytes> {
        match &self.held {
            HeldAfter::Bytes(bytes) => bytes.as_ref(),
            HeldAfter::Hash(_) => None,
        }
    }

    fn weight(&self) -> usize {
        match &self.held {
            HeldAfter::Bytes(Some(bytes)) => bytes.made().map_or(0, |bytes| bytes.len()),
            _ => 0,
        }
    }
}

/// What a later edit brings to a step it joins.
pub(crate) struct LaterEdit<'a> {
    pub after: Vec<FileChange>,
    pub before: &'a [FileChange],
    pub scenes: Vec<SceneStep>,
}

impl EditStep {
    /// Where taking the step back takes what it moved.
    pub(crate) fn moves_back(&self) -> Vec<PathMove> {
        let back = |step: &PathMove| PathMove::new(&step.to, &step.from);
        self.moves.iter().rev().map(back).collect()
    }

    /// Every file the step wrote.
    pub(crate) fn files(&self) -> impl Iterator<Item = String> {
        let scenes = self.scenes.iter().map(|scene| scene_file(&scene.bundle));
        (self.after.iter().map(|after| after.file.clone())).chain(scenes)
    }

    /// What the step wrote files whole with, while the session that wrote them lasts.
    pub(crate) fn written(&self) -> Vec<FileChange> {
        let written = self.after.iter().filter_map(|after| match &after.held {
            HeldAfter::Bytes(bytes) => Some(FileChange {
                file: after.file.clone(),
                bytes: bytes.clone(),
                same_as: after.same_as,
            }),
            HeldAfter::Hash(_) => None,
        });
        written.collect()
    }

    /// Whether the step wrote any of `files`.
    pub(crate) fn touches(&self, files: &BTreeSet<String>) -> bool {
        self.after.iter().any(|after| files.contains(&after.file))
            || self
                .scenes
                .iter()
                .any(|scene| files.contains(&scene_file(&scene.bundle)))
    }

    /// Whether `later` can join this step: each scene it changes among the paths this step
    /// changed it among.
    fn joins(&self, later: &LaterEdit) -> bool {
        self.scenes
            .iter()
            .all(|known| later.scenes.iter().all(|scene| known.joins(scene)))
    }

    /// Takes `later` into the step: for a file it didn't touch, keeping what it was before.
    fn fold(&mut self, later: LaterEdit) {
        let LaterEdit {
            after,
            before,
            scenes,
        } = later;
        for scene in scenes {
            match self
                .scenes
                .iter_mut()
                .find(|known| known.bundle == scene.bundle)
            {
                Some(known) => known.fold(scene),
                None => self.scenes.push(scene),
            }
        }
        for change in after {
            match self
                .after
                .iter_mut()
                .find(|known| known.file == change.file)
            {
                Some(known) => *known = FileAfter::of(change),
                None => {
                    if let Some(was) = before.iter().find(|was| was.file == change.file) {
                        self.before.push(was.clone());
                    }
                    self.after.push(FileAfter::of(change));
                }
            }
        }
        self.at = SystemTime::now();
        self.version.join();
    }

    /// About how many bytes the step holds.
    fn weight(&self) -> usize {
        let before: usize = self
            .before
            .iter()
            .filter_map(|change| change.bytes.as_ref()?.made())
            .map(|bytes| bytes.len())
            .sum();
        let after: usize = self.after.iter().map(FileAfter::weight).sum();
        before + after + self.scenes.iter().map(SceneStep::weight).sum::<usize>()
    }
}

pub const GAME: &str = "game";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowSelection {
    pub table: String,
    pub keys: Vec<String>,
    pub parts: Vec<String>,
    /// The piece picked of the only part's outlines, none while all of it is.
    piece: Option<PickedPiece>,
    /// The version of their scene the parts are told by where they stood in, where they are nodes.
    of: Option<SceneVersion>,
}

/// One of the outlines of a place, told from the others by what it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PickedPiece {
    index: usize,
    outline: Vec<Pos<Meters>>,
    /// How many outlines the place had.
    among: usize,
}

impl PickedPiece {
    pub fn of(outlines: &[Vec<Pos<Meters>>], index: usize) -> Option<PickedPiece> {
        Some(PickedPiece {
            index,
            outline: outlines.get(index)?.clone(),
            among: outlines.len(),
        })
    }

    /// The piece among the `outlines` its place has now, none where it is gone.
    fn follow(&self, outlines: &[Vec<Pos<Meters>>]) -> Option<PickedPiece> {
        let stands = outlines.get(self.index) == Some(&self.outline);
        let moved = || outlines.iter().position(|outline| *outline == self.outline);
        let reshaped = || (outlines.len() == self.among).then_some(self.index);
        let index = if stands {
            self.index
        } else {
            moved().or_else(reshaped)?
        };
        PickedPiece::of(outlines, index)
    }
}

impl RowSelection {
    pub fn rows(table: &str, keys: Vec<String>) -> RowSelection {
        RowSelection {
            table: table.to_owned(),
            keys,
            ..RowSelection::default()
        }
    }

    pub fn row(table: &str, key: &str) -> RowSelection {
        RowSelection::rows(table, vec![key.to_owned()])
    }

    /// Parts of the thing at `key` that are no nodes of a scene.
    pub fn parts(table: &str, key: &str, parts: Vec<String>) -> RowSelection {
        RowSelection {
            parts,
            ..RowSelection::row(table, key)
        }
    }

    /// The nodes at `nodes` of the scene of `bundle` in its version `of`.
    pub fn nodes(bundle: &str, nodes: Vec<String>, of: SceneVersion) -> RowSelection {
        RowSelection {
            parts: nodes,
            of: Some(of),
            ..RowSelection::row(table_of(bundle).unwrap_or_default(), bundle)
        }
    }

    /// The version of their scene the nodes selected are told by where they stood in.
    pub(crate) fn of(&self) -> Option<SceneVersion> {
        self.of
    }

    /// The nodes where `follow` says they stand in the version `now` of their scene.
    pub(crate) fn followed(
        &mut self,
        now: SceneVersion,
        follow: impl Fn(&String) -> Option<String>,
    ) {
        self.parts = self.parts.iter().filter_map(follow).collect();
        self.of = Some(now);
    }

    /// Picks `piece` of the only part, all of it while none.
    pub(crate) fn pick_piece(&mut self, piece: Option<PickedPiece>) {
        self.piece = piece;
    }

    /// Keeps the piece picked of the only part where that has it still, among what `outlines` gives.
    pub(crate) fn follow_piece<'o>(
        &mut self,
        outlines: impl FnOnce(&str) -> Option<&'o [Vec<Pos<Meters>>]>,
    ) {
        let piece = self.piece.take();
        self.piece = piece.and_then(|piece| match self.parts.as_slice() {
            [part] => piece.follow(outlines(part)?),
            _ => None,
        });
    }

    /// The piece picked of the only part selected.
    pub(crate) fn piece(&self) -> Option<usize> {
        let piece = self.piece.as_ref().filter(|_| self.parts.len() == 1);
        piece.map(|piece| piece.index)
    }

    /// The area or the saved group whose parts are selected.
    pub(crate) fn scene(&self) -> Option<&str> {
        let [bundle] = self.keys.as_slice() else {
            return None;
        };
        matches!(table_of(bundle), Some(AreaDef::TABLE | GroupDef::TABLE)).then_some(bundle)
    }

    pub fn game() -> RowSelection {
        RowSelection::row(GAME, GAME)
    }
}

#[derive(Clone, Default)]
pub struct EditHistory {
    steps: Vec<Arc<EditStep>>,
    applied: usize,
    /// Which change the steps that stand are at.
    revision: u64,
}

impl EditHistory {
    /// The history of a game opened on `steps`, which all stand.
    pub(crate) fn of(steps: Vec<EditStep>) -> EditHistory {
        EditHistory {
            applied: steps.len(),
            steps: steps.into_iter().map(Arc::new).collect(),
            revision: next_number(),
        }
    }

    pub(crate) fn push(&mut self, step: EditStep) {
        self.stand(Arc::new(step));
    }

    /// The step undo takes back next.
    pub(crate) fn undo_step(&self) -> Option<&EditStep> {
        let at = self.applied.checked_sub(1)?;
        self.steps.get(at).map(Arc::as_ref)
    }

    /// The step redo makes again next.
    pub(crate) fn redo_step(&self) -> Option<&EditStep> {
        self.steps.get(self.applied).map(Arc::as_ref)
    }

    /// Takes in that the last step that stands was taken back, `step` making it again.
    pub(crate) fn undone(&mut self, step: EditStep) {
        self.applied -= 1;
        self.steps[self.applied] = Arc::new(step);
        self.revision = next_number();
    }

    /// Takes in that the step after those that stand was made again, `step` taking it back.
    pub(crate) fn redone(&mut self, step: EditStep) {
        self.steps[self.applied] = Arc::new(step);
        self.applied += 1;
        self.revision = next_number();
    }

    pub fn steps(&self) -> &[Arc<EditStep>] {
        &self.steps
    }

    pub fn applied(&self) -> usize {
        self.applied
    }

    /// The steps that stand, the first made first.
    pub(crate) fn standing(&self) -> &[Arc<EditStep>] {
        &self.steps[..self.applied]
    }

    /// The steps that stand here and not in `other`, or not as they are here, the first made first.
    pub(crate) fn since(&self, other: &EditHistory) -> Vec<&Arc<EditStep>> {
        let there: HashSet<StepVersion> =
            (other.standing().iter()).map(|step| step.version).collect();
        let steps = self.standing().iter();
        steps
            .filter(|step| !there.contains(&step.version))
            .collect()
    }

    /// The steps undone that can be made again, the first made first.
    pub(crate) fn undone_steps(&self) -> Vec<Arc<EditStep>> {
        self.steps[self.applied..].to_vec()
    }

    /// Where going from the steps that stand here to those that stand in `other` takes what they
    /// moved, in the order they are gone over.
    pub(crate) fn moves_to(&self, other: &EditHistory) -> Vec<Vec<PathMove>> {
        let back = self
            .since(other)
            .into_iter()
            .rev()
            .map(|step| step.moves_back());
        let on = other.since(self).into_iter();
        back.chain(on.map(|step| step.moves.clone())).collect()
    }

    /// Has `step`, which the files hold already, stand after those that do.
    pub(crate) fn stand(&mut self, step: Arc<EditStep>) {
        self.steps.truncate(self.applied);
        self.steps.push(step);
        self.applied = self.steps.len();
        self.revision = next_number();
        self.trim();
    }

    /// Has the steps `undone`, each taken back, be those redo makes next.
    pub(crate) fn offer(&mut self, undone: Vec<Arc<EditStep>>) {
        self.steps.truncate(self.applied);
        self.steps.extend(undone);
        self.revision = next_number();
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Lets go of what can't be gone back over once `files` hold what no step made of them: the
    /// last step that wrote one of them and every step before it, and those undone from the first
    /// that did.
    pub(crate) fn forget(&mut self, files: &BTreeSet<String>) {
        if let Some(at) = self.steps[self.applied..]
            .iter()
            .position(|step| step.touches(files))
        {
            self.steps.truncate(self.applied + at);
        }
        if let Some(at) = self.standing().iter().rposition(|step| step.touches(files)) {
            self.drop_first(at + 1);
        }
    }

    /// Lets go of every step that stands, where the last of them can't be taken back.
    pub(crate) fn forget_standing(&mut self) {
        self.drop_first(self.applied);
    }

    /// Lets go of every step that was undone, where the first of them can't be made again.
    pub(crate) fn forget_undone(&mut self) {
        self.steps.truncate(self.applied);
    }

    fn drop_first(&mut self, count: usize) {
        self.steps.drain(..count);
        self.applied -= count;
        self.revision = next_number();
    }

    /// Folds `later` into the last step when it carries the same label, was made within the last
    /// second and nothing was undone since; files the step didn't touch keep `before` to undo to.
    pub(crate) fn merge_into_last(&mut self, label: &str, later: LaterEdit) -> bool {
        self.fold_into_last(label, later, |last| {
            let since = last.at.elapsed();
            since.is_ok_and(|since| since.as_secs_f32() < 1.0)
        })
    }

    /// Folds `later` into the last step when it is labelled `step` and nothing was undone since,
    /// relabelling it; files the step didn't touch keep `before` to undo to.
    pub(crate) fn amend_last(&mut self, step: &str, label: &str, later: LaterEdit) -> bool {
        let amended = self.fold_into_last(step, later, |_| true);
        if amended && let Some(last) = self.steps.last_mut() {
            Arc::make_mut(last).label = label.to_owned();
        }
        amended
    }

    /// Has the last step that stands say what it did in `words`.
    pub(crate) fn told(&mut self, words: String) {
        if let Some(at) = self.applied.checked_sub(1) {
            Arc::make_mut(&mut self.steps[at]).words = words;
        }
    }

    fn fold_into_last(
        &mut self,
        label: &str,
        later: LaterEdit,
        may: impl FnOnce(&EditStep) -> bool,
    ) -> bool {
        if self.applied != self.steps.len() {
            return false;
        }
        let Some(last) = self.steps.last_mut() else {
            return false;
        };
        if last.label != label || !may(last) || !last.joins(&later) {
            return false;
        }
        Arc::make_mut(last).fold(later);
        self.revision = next_number();
        true
    }

    fn trim(&mut self) {
        let mut bytes: usize = self.steps.iter().map(|step| step.weight()).sum();
        let mut over = 0;
        while self.steps.len() - over > MAX_STEPS
            || (bytes > MAX_BYTES && self.steps.len() - over > 1)
        {
            bytes -= self.steps[over].weight();
            over += 1;
        }
        if over > 0 {
            self.drop_first(over);
        }
    }
}

/// A number no step or history has had before.
fn next_number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
