//! The game the views draw is brought to its files off the frame. An act changes the files, which is
//! all its frame pays for; a job works out the whole of what they make the game, and a frame swaps
//! that in once it is done. One job is under way at a time, always finished and always shown; what
//! was done meanwhile the next takes up together. It waits for no more than what is in sight: how the
//! other areas an edit reaches stand, and the scenes of pages behind others, are worked out after it.

use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::content::{Content, FolderReader, Followed, WholeRow};
use engine::core::jobs::Handoff;
use engine::core::timeline;
use engine::core::work::{OffFrame, WorkStep, WorkTask};
use engine::systems::area::practice::with_practice_ground;
use engine::systems::area::{self, AreaDef, AreaId, AreaWork};

use super::files::content_holding;
use super::naming::{NamedFiles, SceneDone, scene_rows};
use super::pictured::{FilesOfGame, PicturedScenes, SceneToPicture};
use super::scene_files::scene_file;
use super::{Project, ProjectFiles, SPARE, SceneVersion};
use crate::pools::{PooledWork, drop_in_background};

static FOLLOWING: PooledWork = PooledWork::awaited("Taking in the edit", WorkStep::Standing);
static CATCHING_UP: PooledWork = PooledWork::behind("Standing the other areas", WorkStep::Refining);

/// The content of the game with the files it holds the game of.
#[derive(Clone)]
pub(super) struct GameHeld {
    pub content: Content,
    pub files: ProjectFiles,
    /// Whether it was brought to them from the content loaded last.
    pub from_loaded: bool,
    /// The files among them that hold something else than the content does: those of a thing that
    /// doesn't read whole, or can't be built, as they stand.
    pub behind: BTreeSet<String>,
}

/// What the views draw next, all of it worked out.
pub(super) struct GameBrought {
    named: NamedFiles,
    /// The game, with its content laid out with the practice ground every stage stands on: every id
    /// of the one stands for the same in the other. None where the one in hand is of the files.
    game: Option<(GameHeld, Content)>,
    /// The scenes in sight that weren't pictured of it yet.
    pictured: PicturedScenes,
    /// What it took the areas in sight to stand.
    area_work: AreaWork,
}

/// What the views draw next is worked out from.
struct Bringing {
    named: NamedFiles,
    files: ProjectFiles,
    reader: Arc<FolderReader>,
    scenes_done: Vec<SceneDone>,
    /// None where no load made a game yet.
    from: Option<BroughtFrom>,
    scenes: Vec<SceneToPicture>,
}

enum BroughtFrom {
    /// A game some files have changed since.
    Before(Box<GameBefore>),
    /// The game in hand, which is of the files but for those it holds otherwise: its content with the
    /// practice ground.
    InHand(Content, BTreeSet<String>),
}

struct GameBefore {
    held: GameHeld,
    /// The files that hold something else than the content does.
    changed: Vec<String>,
    /// The rows of the files that were read already.
    read: Vec<WholeRow>,
}

impl Project {
    /// Takes in what a job has worked out, where one is done, and begins the next where it is due.
    pub(crate) fn poll_bringing(&mut self) {
        self.take_brought(Handoff::AsDone);
        self.begin_bringing();
        self.take_caught_up();
        self.begin_catching_up();
    }

    /// Waits until the game in hand is what the files as they stand make it, and what is in sight is
    /// pictured of it.
    pub fn finish_following(&mut self) {
        self.begin_bringing();
        while self.take_brought(Handoff::NextFrame) {
            self.begin_bringing();
        }
    }

    /// Works out here what the files as they stand make the game in hand.
    pub(super) fn follow_here(&mut self, off: &OffFrame) {
        while let Some(bringing) = self.next_bringing() {
            self.hold(bringing.brought(off));
        }
    }

    /// Whether the game in hand is yet to be brought to the files, or to have the scenes in sight
    /// pictured.
    pub fn following(&self) -> bool {
        self.bringing.is_some() || self.is_behind()
    }

    fn is_behind(&self) -> bool {
        let is_of = |held: &ProjectFiles| held.revision() == self.files.revision();
        self.from_loaded
            || !is_of(&self.named)
            || self.followed.as_ref().is_some_and(|held| !is_of(held))
            || (self.staged.is_some() && self.unpictured_in_sight().next().is_some())
    }

    fn begin_bringing(&mut self) {
        if self.bringing.is_none()
            && let Some(bringing) = self.next_bringing()
        {
            let brought = move |off: &OffFrame| bringing.brought(off);
            self.bringing = Some(FOLLOWING.work_out(&self.work, brought));
        }
    }

    fn next_bringing(&mut self) -> Option<Bringing> {
        if !self.is_behind() {
            return None;
        }
        let from = self.brought_from();
        let scenes = match &from {
            None => Vec::new(),
            Some(BroughtFrom::InHand(..)) => self.to_picture(self.unpictured_in_sight()),
            Some(BroughtFrom::Before(_)) => {
                self.to_picture(self.scenes_shown.iter().filter(|(_, shown)| shown.in_sight))
            }
        };
        let named = self.named_files();
        if matches!(from, None | Some(BroughtFrom::InHand(..)))
            && scenes.is_empty()
            && self.files.changed_since(&named.files).is_empty()
        {
            self.name_as(NamedFiles {
                files: self.files.clone(),
                ..named
            });
            return None;
        }
        Some(Bringing {
            named,
            files: self.files.clone(),
            reader: self.reader(),
            scenes_done: self.scenes_done.clone(),
            from,
            scenes,
        })
    }

    /// What the views draw next is worked out from: none where no load made a game yet.
    fn brought_from(&mut self) -> Option<BroughtFrom> {
        let from_loaded = std::mem::take(&mut self.from_loaded);
        let held = if from_loaded {
            self.game_loaded()
        } else {
            self.game_held()
        }?;
        let mut changed = self.files.changed_since(&held.files);
        if changed.is_empty() && !from_loaded {
            self.followed = Some(self.files.clone());
            let staged = self.staged.clone()?;
            return Some(BroughtFrom::InHand(staged, self.behind.clone()));
        }
        changed.extend(held.behind.iter().cloned());
        let reader = self.reader();
        let things = changed.iter().flat_map(|file| reader.read_from(file));
        let read = self.typed.held(&self.files, &things.collect());
        Some(BroughtFrom::Before(Box::new(GameBefore {
            held,
            changed,
            read,
        })))
    }

    fn take_brought(&mut self, handoff: Handoff) -> bool {
        let Some(task) = self.bringing.take() else {
            return false;
        };
        match handoff.take(task) {
            Ok(brought) => {
                self.hold(brought);
                true
            }
            Err(task) => {
                self.bringing = Some(task);
                false
            }
        }
    }

    /// Has the views draw `brought` from this frame on.
    fn hold(&mut self, brought: GameBrought) {
        let GameBrought {
            named,
            game,
            pictured,
            area_work,
        } = brought;
        self.name_as(named);
        let Some((held, staged)) = game else {
            self.pictured.take_in(pictured, &self.scenes_shown);
            return;
        };
        let GameHeld {
            content,
            files,
            from_loaded,
            behind,
        } = held;
        // A load has the last word on what following leaves open, one that was done first too.
        let loaded = self.loaded_from.as_ref();
        if !from_loaded
            && (content.stands_in() || !behind.is_empty())
            && loaded.is_some_and(|loaded| loaded.step() >= files.step())
        {
            self.hold_loaded();
        }
        if behind.is_empty() && !content.stands_in() {
            self.typed.loaded(&self.files, &files, content.clone());
            self.typed.pictured(&self.files, pictured.bundles());
        }
        self.area_work = Some((files.step(), area_work));
        let replaced = (
            self.content.replace(content),
            self.staged.replace(staged),
            self.followed.replace(files),
            std::mem::replace(&mut self.pictured, pictured),
        );
        drop_in_background(replaced);
        self.behind = behind;
        self.content_generation += 1;
        self.generation += 1;
    }

    fn take_caught_up(&mut self) {
        let Some(task) = self.catching_up.take() else {
            return;
        };
        match Handoff::AsDone.take(task) {
            Ok(CaughtUp { of, game, pictured }) => {
                // What was brought in hand since is caught up with by itself.
                if self.staged.as_ref().is_some_and(|staged| staged.is(&of)) {
                    let (content, staged) = game;
                    drop_in_background((
                        self.content.replace(content),
                        self.staged.replace(staged),
                    ));
                    self.pictured.take_in(pictured, &self.scenes_shown);
                }
            }
            Err(task) => self.catching_up = Some(task),
        }
    }

    /// Has what no view in sight waits for worked out of the game in hand, once nothing in sight waits.
    fn begin_catching_up(&mut self) {
        if self.catching_up.is_some() || self.following() {
            return;
        }
        let Some((held, staged)) = self.game_held().zip(self.staged.clone()) else {
            return;
        };
        let content = held.content;
        let areas: Vec<AreaId> = area::behind(&content).collect();
        let scenes = self.to_picture(self.unpictured());
        if areas.is_empty() && scenes.is_empty() {
            return;
        }
        let caught_up = move |off: &OffFrame| {
            let content = area::standing_again(&content, &areas, off);
            let of = staged;
            let staged = with_practice_ground(&content, off);
            CaughtUp {
                pictured: PicturedScenes::of(
                    &staged,
                    FilesOfGame {
                        files: &held.files,
                        behind: &held.behind,
                    },
                    scenes,
                    off,
                ),
                game: (content, staged),
                of,
            }
        };
        let task = CATCHING_UP.work_out(&self.work, caught_up);
        self.catching_up = Some(task);
    }

    /// The version of the scene of `bundle` the content in hand holds, where that is known.
    pub(crate) fn scene_in_hand(&self, bundle: &str) -> Option<SceneVersion> {
        let is_behind = self.behind.contains(&scene_file(bundle));
        (self.followed.as_ref().filter(|_| !is_behind))?.scene_version(bundle)
    }

    fn game_held(&self) -> Option<GameHeld> {
        Some(GameHeld {
            content: self.content.clone()?,
            files: self.followed.clone()?,
            from_loaded: false,
            behind: self.behind.clone(),
        })
    }

    fn game_loaded(&self) -> Option<GameHeld> {
        Some(GameHeld {
            content: self.loaded.clone()?,
            files: self.loaded_from.clone()?,
            from_loaded: true,
            behind: BTreeSet::new(),
        })
    }
}

/// What the views draw next being worked out, until a frame takes it in.
pub(super) type BringingTask = WorkTask<GameBrought>;

/// The game in hand with all of it standing, and the scenes of pages behind others pictured of it.
pub(super) struct CaughtUp {
    /// The content in hand it was worked out of, with the practice ground.
    of: Content,
    game: (Content, Content),
    pictured: PicturedScenes,
}

pub(super) type CatchingUpTask = WorkTask<CaughtUp>;

impl Bringing {
    fn brought(self, off: &OffFrame) -> GameBrought {
        let Bringing {
            named,
            files,
            reader,
            scenes_done,
            from,
            scenes,
        } = self;
        let named = named.followed(&reader, &files, &scenes_done);
        let mut area_work = AreaWork::default();
        let (held, staged, in_hand) = match from {
            Some(BroughtFrom::Before(mut before)) => {
                let was = before.held.content.clone();
                let held = &before.held;
                let game = (&held.content, &held.behind);
                let rows = scene_rows(
                    &reader,
                    game,
                    (&held.files, &files),
                    &scenes_done,
                    &named.usages,
                );
                before.read.extend(rows);
                let mut held = before.followed(&reader, files.clone(), off);
                let in_sight = scenes.iter();
                let in_sight =
                    in_sight.filter_map(|scene| held.content.by_path::<AreaDef>(&scene.bundle));
                let in_sight: Vec<AreaId> = in_sight.collect();
                held.content = area::standing_again(&held.content, &in_sight, off);
                area_work = area::work_since(&held.content, &was, &in_sight);
                let staged = with_practice_ground(&held.content, off);
                (Some(held), staged, BTreeSet::new())
            }
            Some(BroughtFrom::InHand(staged, behind)) => (None, staged, behind),
            None => {
                return GameBrought {
                    named,
                    game: None,
                    pictured: PicturedScenes::default(),
                    area_work,
                };
            }
        };
        let of = FilesOfGame {
            files: &files,
            behind: held.as_ref().map_or(&in_hand, |held| &held.behind),
        };
        let pictured = PicturedScenes::of(&staged, of, scenes, off);
        area_work.extend(pictured.work());
        GameBrought {
            named,
            pictured,
            game: held.map(|held| (held, staged)),
            area_work,
        }
    }
}

impl GameBefore {
    fn followed(self, reader: &FolderReader, files: ProjectFiles, off: &OffFrame) -> GameHeld {
        let GameBefore {
            held,
            changed,
            read,
        } = self;
        let (content, behind) = if changed.is_empty() {
            (held.content, held.behind)
        } else {
            let Followed { content, left } =
                timeline::time("editor: content follows its files", || {
                    let before = &held.content;
                    reader.following(before, &changed, read, SPARE, off)
                });
            let is_left = |file: &String| {
                let thing = content_holding(file).unwrap_or(file);
                left.iter().any(|left| left == thing)
            };
            (content, changed.into_iter().filter(is_left).collect())
        };
        GameHeld {
            content,
            files,
            from_loaded: held.from_loaded,
            behind,
        }
    }
}
