use std::collections::HashMap;

use super::run::{RunOwner, RunSetup, StepsRun};

/// What a designer asks of the play of a thing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayAsk {
    /// Plays it, or stops it while it plays.
    PlayOrStop,
    Step,
    Restart,
}

#[derive(Default)]
pub struct StepsViews {
    pub run: Option<StepsRun>,
    setups: HashMap<RunOwner, RunSetup>,
    asked: Option<Asked>,
}

struct Asked {
    of: RunOwner,
    ask: PlayAsk,
    /// The pass of the window it was asked in.
    at: u64,
    /// The last pass the player it was asked of was drawn in.
    seen: u64,
}

impl StepsViews {
    pub(crate) fn run_of(&self, owner: &RunOwner) -> Option<&StepsRun> {
        self.run.as_ref().filter(|run| run.of == *owner)
    }

    pub(crate) fn run_of_mut(&mut self, owner: &RunOwner) -> Option<&mut StepsRun> {
        self.run.as_mut().filter(|run| run.of == *owner)
    }

    pub(crate) fn setup_of(&self, owner: &RunOwner) -> RunSetup {
        self.setups.get(owner).cloned().unwrap_or_default()
    }

    pub(crate) fn set_setup(&mut self, owner: &RunOwner, setup: RunSetup) {
        self.setups.insert(owner.clone(), setup);
    }

    /// Asks `ask` of the play of `owner`, in the `pass` the window is drawn in.
    pub(crate) fn ask(&mut self, owner: &RunOwner, ask: PlayAsk, pass: u64) {
        self.asked = Some(Asked {
            of: owner.clone(),
            ask,
            at: pass,
            seen: pass,
        });
    }

    /// What was asked of the play of `owner` and is to be done in this `pass`, once the game is
    /// `ready` to be played. What was asked on a page that was left since is forgotten.
    pub(crate) fn take_asked(
        &mut self,
        owner: &RunOwner,
        pass: u64,
        ready: bool,
    ) -> Option<PlayAsk> {
        let asked = self.asked.as_mut().filter(|asked| asked.of == *owner)?;
        if pass > asked.seen + 1 {
            self.asked = None;
            return None;
        }
        asked.seen = pass;
        // What is being typed is written as its box loses the keys, a pass after the press: the
        // play waits for that, and for the game to load with it.
        if !ready || asked.at == pass {
            return None;
        }
        self.asked.take().map(|asked| asked.ask)
    }

    /// Whether something asked of the play of `owner` is still to be done.
    pub(crate) fn asked_of(&self, owner: &RunOwner) -> bool {
        self.asked.as_ref().is_some_and(|asked| asked.of == *owner)
    }

    pub(crate) fn forget_asked(&mut self) {
        self.asked = None;
    }

    pub fn close(&mut self) {
        self.run = None;
        self.setups.clear();
        self.asked = None;
    }
}
