use engine::core::content::LoadReport;

use crate::Game;

impl Game {
    /// What the loader says of a game it refuses.
    pub fn refused(self) -> LoadReport {
        match self.try_load() {
            Ok(_) => panic!("the game loads"),
            Err(report) => report,
        }
    }
}

/// The rules a game breaks, in the order the loader tells of them.
pub fn rules(report: &LoadReport) -> Vec<&'static str> {
    let errors = report.errors.iter();
    errors.map(|error| error.problem.rule).collect()
}

/// The rules `file` breaks.
pub fn rules_in(report: &LoadReport, file: &str) -> Vec<&'static str> {
    let errors = report.errors.iter().filter(|error| error.file == file);
    errors.map(|error| error.problem.rule).collect()
}
