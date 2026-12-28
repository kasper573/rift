//! What the files of an open bundle hold beyond the scene its view stands: worked out beside the
//! job that brings the whole game to them, and shown over the scene until that stands it, so an
//! edit shows without waiting for all that follows from it.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use bevy::tasks::futures::check_ready;
use engine::core::content::{Content, ContentScope, FolderReader, rescoped};
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::{
    InHand, LaidModule, ModuleKey, ModulesChanged, Picture, Pictured, PlacedModule, SceneNode,
};

use super::brush::{self, PlayedOn};
use super::nodes::SceneBundle;
use super::viewport::StrokeTerrain;
use super::{AreaFrame, AreaSnapshot, WrittenStroke};
use crate::app::Editor;
use crate::doc::SceneDoc;
use crate::project::FilesStep;

static SHOWING_AHEAD: WorkKind = WorkKind::new("Showing the edit", WorkStep::Standing);

/// What the view of an open bundle shows of its files over the scene it stands.
#[derive(Default)]
pub struct Ahead {
    /// The bundle as its files read, by the change that made it so, from the one the scene the
    /// view stands is of on.
    read: VecDeque<Read>,
    /// The scenes the view was given to stand, from the one it stands on.
    pictures: VecDeque<Stood>,
    working: Option<WorkTask<Shown>>,
    /// The change what is worked out last is of, with that of the scene it is over.
    begun: Option<(FilesStep, FilesStep)>,
    /// The change a stroke wrote, whose ground the stroke shows itself.
    stroked: Option<FilesStep>,
    /// The latest worked out over each of `pictures`.
    shown: Vec<Shown>,
}

#[derive(Clone)]
struct Read {
    step: FilesStep,
    doc: Arc<SceneDoc>,
    reader: Arc<FolderReader>,
}

#[derive(Clone)]
pub(super) struct Stood {
    step: FilesStep,
    pictured: Pictured,
    content: Content,
    picture: Arc<Picture>,
}

/// What the files at a change hold otherwise than the scene stood.
pub(super) struct Shown {
    pub step: FilesStep,
    /// The change of the scene it is shown over.
    pub over: FilesStep,
    /// The content its ids are of.
    pub content: Content,
    /// The ground, where the scene's own is another.
    pub ground: Option<StrokeTerrain>,
    is_ground_known: bool,
    pub stands: InHand,
    /// The nodes of the scene that are gone, or that it stands in place of.
    pub stands_for: Arc<HashSet<String>>,
    /// Whether that is all there is to see of the change.
    pub whole: bool,
}

impl Ahead {
    pub(super) fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// Whether what the latest change holds is yet to be shown.
    pub(super) fn is_coming(&self) -> bool {
        let Some(now) = self.read.back().map(|read| read.step) else {
            return false;
        };
        let stood = self.pictures.back().is_some_and(|stood| stood.step >= now);
        let shown = self.shown.iter().any(|shown| shown.step == now);
        !stood && !shown && self.stroked != Some(now)
    }

    fn take_in(&mut self, frame: &AreaFrame, files: FilesStep, stands: Option<FilesStep>) {
        let is_known = |read: &Read| read.doc.bundle().same(frame.doc.bundle());
        if !frame.behind && !self.read.back().is_some_and(is_known) {
            self.read.push_back(Read {
                step: files,
                doc: frame.doc.clone(),
                reader: frame.reader.clone(),
            });
        }
        if (self.pictures.back()).is_none_or(|stood| stood.step != frame.step) {
            self.pictures.push_back(Stood::of(frame));
        }
        let Some(stands) = stands else {
            return;
        };
        while self.read.get(1).is_some_and(|next| next.step <= stands) {
            self.read.pop_front();
        }
        while (self.pictures.get(1)).is_some_and(|next| next.step <= stands) {
            self.pictures.pop_front();
        }
        let over = |shown: &Shown| self.pictures.iter().any(|stood| stood.step == shown.over);
        let latest = self.shown.iter().map(|shown| shown.step).max();
        self.shown
            .retain(|shown| shown.step > stands && (over(shown) || Some(shown.step) == latest));
    }

    /// Begins on the latest change, once what is worked out is, over the scene that stands and then
    /// over the one to stand after it, where either holds none of it.
    fn begin(&mut self, work: &Work) {
        let Some(now) = self.read.back() else {
            return;
        };
        if self.working.is_some() || self.stroked == Some(now.step) {
            return;
        }
        let is_known = |stood: &Stood| {
            self.begun == Some((now.step, stood.step))
                || (self.shown.iter())
                    .any(|shown| (shown.step, shown.over) == (now.step, stood.step))
        };
        let lacking = (self.pictures.iter())
            .find(|stood| stood.step < now.step && !is_known(stood))
            .and_then(|stood| {
                let was = self.read.iter().rfind(|read| read.step <= stood.step)?;
                Some((was, stood))
            });
        let Some((was, stood)) = lacking else {
            return;
        };
        self.begun = Some((now.step, stood.step));
        let (was, now, stood) = (was.clone(), now.clone(), stood.clone());
        self.working = Some(work.spawn(
            &SHOWING_AHEAD,
            off_frame(move |off| stood.shown(&was, &now, off)),
        ));
    }
}

/// Follows the files of the bundle `frame` is of ahead of the scene its view stands.
pub(super) fn follow(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let files = project.files.step();
    let shown = editor.views.area.viewports.shown_step(view_key);
    let stands = shown.and_then(|shown| shown.scene);
    let work = editor.work.clone();
    let view = editor.views.area.view_mut(view_key);
    view.ahead.take_in(frame, files, stands);
    // The ground of a stroke is shown already, by the stroke itself.
    if let Some(written) = view.written.as_ref().map(|written| written.step)
        && (view.ahead.read.back()).is_some_and(|read| read.step == written)
    {
        view.ahead.stroked = Some(written);
    }
    if let Some(shown) = view.ahead.working.as_mut().and_then(check_ready) {
        view.ahead.working = None;
        let is_new = |than: Option<FilesStep>| than.is_none_or(|than| than < shown.step);
        if is_new(stands) {
            let written = view.written.as_ref().map(|written| written.step);
            let is_later = written.is_none_or(|step| step < shown.step);
            match shown.ground.clone() {
                Some(terrain) if is_later => {
                    view.written = Some(WrittenStroke {
                        terrain,
                        step: shown.step,
                        is_all: false,
                    });
                }
                // The scene's own ground is the files' again.
                None if is_later && shown.is_ground_known && stands == Some(shown.over) => {
                    view.written = None;
                }
                _ => {}
            }
            view.ahead.shown.retain(|older| older.over != shown.over);
            view.ahead.shown.push(shown);
        }
    }
    static OFF: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("AHEAD_OFF").is_some());
    if !*OFF {
        view.ahead.begin(&work);
    }
}

impl Stood {
    fn of(frame: &AreaSnapshot) -> Stood {
        Stood {
            step: frame.step,
            pictured: frame.pictured,
            content: frame.content.clone(),
            picture: frame.picture.clone(),
        }
    }

    /// What `now` holds otherwise than `was`, which this is the picture of.
    fn shown(&self, was: &Read, now: &Read, off: &OffFrame) -> Shown {
        let changed = now.doc.changed_from(&now.reader, &was.doc, &was.reader);
        let area = self.picture.area.whole(off);
        let to = ContentScope::of(&self.content);
        let come: Vec<SceneNode> = (changed.come.iter())
            .filter_map(|module| rescoped(module.module, now.reader.scope(), &to).ok())
            .map(SceneNode::module)
            .collect();
        let laid = area.laid_in_hand(&self.content, &come);
        let placed = &self.picture.placed;
        let goes = |one: &&PlacedModule| changed.gone.contains(&**placed.origin_of(one));
        let gone: Vec<&PlacedModule> = placed.iter().filter(goes).collect();
        let shapes = |placed: &PlacedModule| {
            matches!(
                placed.module,
                LaidModule::Floor(_) | LaidModule::Way(_) | LaidModule::Building(_)
            )
        };
        let shaped = laid.iter().chain(gone.iter().copied()).any(shapes);
        let (ground, is_ground_known) = match now.doc.bundle() {
            SceneBundle::Area(area) => {
                let gone: Vec<ModuleKey> = gone.iter().map(|placed| placed.key).collect();
                let changed = ModulesChanged {
                    gone: &gone,
                    come: Some(&laid),
                };
                let on = PlayedOn::over(self, &now.reader);
                let ground =
                    on.map(|on| brush::ground_ahead(area, Arc::new(on), changed, shaped, off));
                match ground {
                    Some(Some(ground)) => (ground, true),
                    _ => (None, false),
                }
            }
            SceneBundle::Group(_) => (None, !shaped),
        };
        // What a building is dressed with grows round it once it stands.
        let shows = |placed: &PlacedModule| {
            placed.dressing.is_some()
                || matches!(
                    placed.module,
                    LaidModule::Object(_)
                        | LaidModule::Prop(_)
                        | LaidModule::Building(_)
                        | LaidModule::Wall(_)
                        | LaidModule::Floor(_)
                        | LaidModule::Way(_)
                )
        };
        Shown {
            step: now.step,
            over: self.step,
            whole: is_ground_known
                && come.len() == changed.come.len()
                && laid.iter().chain(gone).all(shows),
            stands: area.stands_in_hand(&self.content, self.picture.placed.iter(), &laid),
            stands_for: Arc::new(changed.gone.iter().map(|node| (*node).to_owned()).collect()),
            content: self.content.clone(),
            ground,
            is_ground_known,
        }
    }

    pub(super) fn pictured(&self) -> (Pictured, &Content, &Arc<Picture>) {
        (self.pictured, &self.content, &self.picture)
    }
}
