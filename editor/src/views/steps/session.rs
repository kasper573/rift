use std::collections::HashMap;

use super::run::{RunOwner, RunSetup, StepsRun};

#[derive(Default)]
pub struct StepsViews {
    pub run: Option<StepsRun>,
    setups: HashMap<RunOwner, RunSetup>,
    /// The last play the game would not begin.
    pub(super) refused: Option<RefusedPlay>,
}

/// A play the game would not begin, by what it was to begin from, and why.
pub(super) struct RefusedPlay {
    pub from: (RunOwner, u64, RunSetup),
    pub why: String,
}

impl StepsViews {
    pub(crate) fn run_of(&self, owner: &RunOwner) -> Option<&StepsRun> {
        self.run.as_ref().filter(|run| run.of == *owner)
    }

    pub(crate) fn run_of_mut(&mut self, owner: &RunOwner) -> Option<&mut StepsRun> {
        self.run.as_mut().filter(|run| run.of == *owner)
    }

    pub(super) fn setup_of(&self, owner: &RunOwner) -> RunSetup {
        self.setups.get(owner).cloned().unwrap_or_default()
    }

    pub(crate) fn set_setup(&mut self, owner: &RunOwner, setup: RunSetup) {
        self.setups.insert(owner.clone(), setup);
    }

    pub fn close(&mut self) {
        self.run = None;
        self.setups.clear();
        self.refused = None;
    }
}
