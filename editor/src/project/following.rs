//! The game the views draw is brought to its files off the frame. An act changes the files, which is
//! all its frame pays for; a job works out the whole of what they make the game, and a frame swaps
//! that in once it is done. One job is under way at a time, always finished and always shown; what
//! was done meanwhile the next takes up together.

use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::content::{Content, FolderReader, Followed, WholeRow};
use engine::core::jobs::Handoff;
use engine::core::timeline;
use engine::core::work::{OffFrame, WorkKind, WorkStep, WorkTask};
use engine::systems::area::practice::with_practice_ground;
use engine::systems::area::{self, AreaDef, AreaId};
use rayon::prelude::*;

use super::files::content_holding;
use super::pictured::{PicturedScenes, ScenesShown};
use super::{Project, ProjectFiles, SPARE, awaited, drop_in_background};

static FOLLOWING: WorkKind = WorkKind::new("Taking in the edit", WorkStep::Standing);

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
    /// The game, with its content laid out with the practice ground every stage stands on: every id
    /// of the one stands for the same in the other. None where the one in hand is of the files.
    game: Option<(GameHeld, Content)>,
    pictured: PicturedScenes,
}

/// What the views draw next is worked out from.
struct Bringing {
    from: BroughtFrom,
    scenes: ScenesShown,
}

enum BroughtFrom {
    /// A game some files have changed since.
    Before(Box<GameBefore>),
    /// The game in hand, which is of the files: its content with the practice ground, and the
    /// pictures made of that.
    InHand(Content, PicturedScenes),
}

struct GameBefore {
    held: GameHeld,
    /// The content the views draw until then.
    drawn: Option<Content>,
    files: ProjectFiles,
    /// The files that hold something else than the content does.
    changed: Vec<String>,
    reader: Arc<FolderReader>,
    /// The rows of the files that were read already.
    read: Vec<WholeRow>,
}

impl Project {
    /// Has the game in hand brought to the files as they stand, by a job begun once all that is
    /// done this frame is done, or once the job under way is.
    pub(super) fn bring(&mut self) {
        self.to_bring = true;
    }

    /// Takes in what a job has worked out, where one is done, and begins the next where it is due.
    pub(crate) fn poll_bringing(&mut self) {
        self.take_brought(Handoff::AsDone);
        self.begin_bringing();
    }

    /// Waits until the game in hand is what the files as they stand make it.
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

    /// Whether the game in hand is yet to be brought to the files, or to have the scenes the views
    /// show pictured.
    pub fn following(&self) -> bool {
        self.to_bring || self.bringing.is_some()
    }

    fn begin_bringing(&mut self) {
        if self.bringing.is_none()
            && let Some(bringing) = self.next_bringing()
        {
            let brought = move |off: &OffFrame| bringing.brought(off);
            self.bringing = Some(self.work.work_out_on(awaited(), &FOLLOWING, brought));
        }
    }

    fn next_bringing(&mut self) -> Option<Bringing> {
        if !std::mem::take(&mut self.to_bring) {
            return None;
        }
        Some(Bringing {
            from: self.brought_from()?,
            scenes: self.scenes_shown.clone(),
        })
    }

    /// What the views draw next is worked out from: nothing where they draw all of it already.
    fn brought_from(&mut self) -> Option<BroughtFrom> {
        let from_loaded = std::mem::take(&mut self.from_loaded);
        let held = if from_loaded {
            self.game_loaded()
        } else {
            self.game_held()
        }?;
        let mut changed = self.files.changed_since(&held.files);
        changed.extend(held.behind.iter().cloned());
        if changed.is_empty() && !from_loaded {
            self.followed = Some(self.files.clone());
            let lacks = !self.pictured.hold(&self.scenes_shown);
            let staged = self.staged.clone().filter(|_| lacks)?;
            return Some(BroughtFrom::InHand(staged, self.pictured.clone()));
        }
        let reader = self.reader();
        let things = changed.iter().flat_map(|file| reader.read_from(file));
        let read = self.typed.held(&self.files, &things.collect());
        Some(BroughtFrom::Before(Box::new(GameBefore {
            held,
            drawn: self.content.clone(),
            files: self.files.clone(),
            changed,
            reader,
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
        let GameBrought { game, pictured } = brought;
        drop_in_background(std::mem::replace(&mut self.pictured, pictured));
        let Some((held, staged)) = game else {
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
        }
        let replaced = (
            self.content.replace(content),
            self.staged.replace(staged),
            self.followed.replace(files),
        );
        drop_in_background(replaced);
        self.behind = behind;
        self.content_generation += 1;
        self.generation += 1;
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

impl Bringing {
    fn brought(self, off: &OffFrame) -> GameBrought {
        let (game, staged, known) = match self.from {
            BroughtFrom::Before(before) => {
                let held = before.followed(off);
                let staged = with_practice_ground(&held.content, off);
                (Some(held), staged, PicturedScenes::default())
            }
            BroughtFrom::InHand(staged, known) => (None, staged, known),
        };
        GameBrought {
            pictured: known.of(&staged, self.scenes, off),
            game: game.map(|held| (held, staged)),
        }
    }
}

impl GameBefore {
    fn followed(self, off: &OffFrame) -> GameHeld {
        let GameBefore {
            held,
            drawn,
            files,
            changed,
            reader,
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
        if let Some(drawn) = drawn {
            stand_as_before(&drawn, &content);
        }
        GameHeld {
            content,
            files,
            from_loaded: held.from_loaded,
            behind,
        }
    }
}

/// Has every area that `was` had standing stand in `content` too, so no view that asks for one works
/// it out.
fn stand_as_before(was: &Content, content: &Content) {
    let ids: Vec<AreaId> = content.ids::<AreaDef>().collect();
    let stood = |id: &AreaId| {
        let before = was.by_path::<AreaDef>(id.path(content));
        before.is_some_and(|before| area::has_stood(was, before))
    };
    ids.into_par_iter().filter(stood).for_each(|id| {
        area::loaded(content, id);
    });
}
