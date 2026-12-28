//! What the editor tells of the game as a whole: what its things are called, what texts can name,
//! what reaches what, how much is wrong. All of it takes going through the game, so it is worked
//! out off the frame, from one state of the game at a time, and a frame reads what was worked out
//! last.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::content::{Content, FolderReader, LoadError, LoadReport};
use engine::core::jobs::Handoff;
use engine::core::work::{OffFrame, Work, WorkStep, WorkTask};

use crate::does::FightRoutines;
use crate::findings::{self, CountedFindings, ListedProblems};
use crate::meant::KindReaches;
use crate::mentions::Mentions;
use crate::names::{self, NamesTaken};
use crate::pools::PooledWork;
use crate::project::{Project, ProjectFiles};
use crate::rules::RowsByName;
use crate::usages::ContentUsages;

static TELLING: PooledWork =
    PooledWork::awaited("Reading the names of the game", WorkStep::Loading);

/// The game in one state of it, as a job can take it along.
#[derive(Clone)]
pub(crate) struct GameState {
    pub content: Option<Content>,
    pub files: ProjectFiles,
    pub reader: Arc<FolderReader>,
    pub usages: Arc<ContentUsages>,
    pub found: FoundInGame,
}

/// What loads found of the game.
#[derive(Clone)]
pub(crate) struct FoundInGame {
    pub report: Option<Arc<LoadReport>>,
    pub gaps: Arc<[LoadError]>,
    pub flaws: Arc<[LoadError]>,
    pub warnings: Arc<[LoadError]>,
    pub hints: Arc<[LoadError]>,
}

/// What is told of the whole game, as it was in one state of it.
#[derive(Default)]
pub(crate) struct GameOverview {
    /// The names players read, by the path of the file that carries each.
    pub names: Arc<HashMap<String, String>>,
    /// The things that could have a name and don't.
    pub nameless: Arc<HashSet<String>>,
    pub taken: NamesTaken,
    pub rows: RowsByName,
    pub mentions: Mentions,
    pub reaches: KindReaches,
    pub findings: CountedFindings,
    pub listed: Arc<ListedProblems>,
    pub fights: FightRoutines,
}

/// What was last told of the whole game, and what is being worked out of the game as it is now.
#[derive(Default)]
pub(crate) struct KeptOverview(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    told: Arc<GameOverview>,
    of: Option<StateOfGame>,
    under_way: Option<(StateOfGame, WorkTask<GameOverview>)>,
}

/// Which state of the game something was worked out of.
#[derive(Clone)]
struct StateOfGame {
    generation: u64,
    revision: u64,
    found: FoundInGame,
}

impl KeptOverview {
    /// What is told of the whole game of `project`, as it was last worked out. What it has come to
    /// since is worked out next, once what was begun has been taken in and the views draw the game
    /// so.
    pub fn told(&self, project: &Project) -> Arc<GameOverview> {
        self.taken(project, Handoff::AsDone)
    }

    /// Works out here what is told of the game as it is now.
    pub fn work_out(&self, project: &Project, off: &OffFrame) {
        let of = StateOfGame::of(project);
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let told = GameOverview::of(&GameState::of(project), &kept.told, off);
        *kept = Kept {
            told: Arc::new(told),
            of: Some(of),
            under_way: None,
        };
    }

    /// Waits until what is told of the game is of the game as it is now, which the views draw by now.
    pub fn finish(&self, project: &Project) {
        while self.is_behind(project) {
            self.taken(project, Handoff::NextFrame);
        }
    }

    fn taken(&self, project: &Project, handoff: Handoff) -> Arc<GameOverview> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, task)) = kept.under_way.take() {
            match handoff.take(task) {
                Ok(told) => {
                    kept.told = Arc::new(told);
                    kept.of = Some(of);
                }
                Err(task) => kept.under_way = Some((of, task)),
            }
        }
        let now = StateOfGame::of(project);
        let is_told = kept.of.as_ref().is_some_and(|of| of.is(&now));
        if kept.under_way.is_none() && !is_told && !project.following() {
            let begun = begin(&project.work, GameState::of(project), kept.told.clone());
            kept.under_way = Some((now, begun));
        }
        kept.told.clone()
    }

    pub fn is_behind(&self, project: &Project) -> bool {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        !(kept.of.as_ref()).is_some_and(|of| of.is(&StateOfGame::of(project)))
    }
}

impl GameState {
    pub fn of(project: &Project) -> GameState {
        GameState {
            content: project.content.clone(),
            files: project.files.clone(),
            reader: project.reader(),
            usages: project.usages.clone(),
            found: FoundInGame::of(project),
        }
    }
}

impl FoundInGame {
    pub fn of(project: &Project) -> FoundInGame {
        FoundInGame {
            report: project.report.clone(),
            gaps: project.gaps.clone(),
            flaws: project.flaws.clone(),
            warnings: project.warnings.clone(),
            hints: project.hints.clone(),
        }
    }

    fn is(&self, other: &FoundInGame) -> bool {
        let report = match (&self.report, &other.report) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (one, other) => one.is_none() && other.is_none(),
        };
        let lists = [
            (&self.gaps, &other.gaps),
            (&self.flaws, &other.flaws),
            (&self.warnings, &other.warnings),
            (&self.hints, &other.hints),
        ];
        report && lists.iter().all(|(one, other)| Arc::ptr_eq(one, other))
    }
}

impl StateOfGame {
    fn of(project: &Project) -> StateOfGame {
        StateOfGame {
            generation: project.generation,
            revision: project.files.revision(),
            found: FoundInGame::of(project),
        }
    }

    fn is(&self, other: &StateOfGame) -> bool {
        (self.generation, self.revision) == (other.generation, other.revision)
            && self.found.is(&other.found)
    }
}

fn begin(work: &Work, game: GameState, last: Arc<GameOverview>) -> WorkTask<GameOverview> {
    TELLING.work_out(work, move |off| GameOverview::of(&game, &last, off))
}

impl GameOverview {
    /// What is told of `game`, what stays as `last` told it being that still.
    fn of(game: &GameState, last: &GameOverview, off: &OffFrame) -> GameOverview {
        let (names, nameless) = names::shown_in(game, off);
        let names = if names == *last.names {
            last.names.clone()
        } else {
            Arc::new(names)
        };
        let nameless = if nameless == *last.nameless {
            last.nameless.clone()
        } else {
            Arc::new(nameless)
        };
        GameOverview {
            taken: NamesTaken::of((&names, &nameless), &game.files, off),
            names,
            nameless,
            rows: RowsByName::of(&game.reader, &game.files, off),
            mentions: Mentions::of(&game.reader, off),
            reaches: (game.content.as_ref())
                .map(|content| KindReaches::of(content, off))
                .unwrap_or_default(),
            findings: findings::counted(game, off),
            listed: Arc::new(findings::listed(game, off)),
            fights: FightRoutines::of(game, off),
        }
    }
}
