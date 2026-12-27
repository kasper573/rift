//! What the acts of a designer leave wrong with other things: told on the line as the game loads
//! with them, as nothing on the page of the act shows it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use engine::core::content::LoadError;

use crate::app::Editor;
use crate::deletion::Deletion;
use crate::findings::{self, Finding, Weighs, wrong_in_the_world};
use crate::messages::MessagePlace;
use crate::project::{CheckedEdit, Project, error_key};
use crate::views::area::problems::Problem;

/// The acts the game has yet to load with.
pub(crate) struct UnseenActs {
    /// The files they write, whose own pages say what those lack.
    written: BTreeSet<String>,
    /// Those of them that weren't there before: what is new is still being made.
    made: BTreeSet<String>,
    /// What was lacking before them, where that was known.
    lacked: Option<Arc<[LoadError]>>,
    /// What was wrong in the world the files make before them, where that was known.
    flawed: Option<Vec<(LoadError, Weighs)>>,
    /// The one of them that deleted things, which writes the files of others.
    deletion: Option<Deletion>,
}

impl UnseenActs {
    /// Those of `earlier` with the one `edit` is, about to be made in `project`.
    pub fn with(earlier: Option<UnseenActs>, project: &Project, edit: &CheckedEdit) -> UnseenActs {
        let mut acts = earlier.unwrap_or_else(|| UnseenActs {
            written: BTreeSet::new(),
            made: BTreeSet::new(),
            // While a load is under way, what the files lack across one another is as it was
            // before the last edits.
            lacked: (!project.loading()).then(|| project.gaps.clone()),
            flawed: project.knows_flaws().then(|| wrong_in_the_world(project)),
            deletion: None,
        });
        for file in edit.writes() {
            if !project.files.contains(&file) {
                acts.made.insert(file.clone());
            }
            acts.written.insert(file);
        }
        acts
    }

    /// Takes the last of the acts as `deletion`, made while the game was told to lack `lacked`.
    pub fn deleted(&mut self, deletion: Deletion, lacked: Arc<[LoadError]>) {
        self.deletion = Some(deletion);
        self.lacked.get_or_insert(lacked);
    }

    /// Those of `gaps` the acts brought to files whose pages they weren't made on.
    fn lacking<'e>(&self, gaps: &'e [LoadError]) -> Vec<&'e LoadError> {
        let Some(before) = &self.lacked else {
            return Vec::new();
        };
        let known: HashSet<_> = before.iter().map(error_key).collect();
        let elsewhere = |gap: &&LoadError| match self.deletion {
            Some(_) => !self.made.contains(&gap.file),
            None => !self.written.contains(&gap.file),
        };
        gaps.iter()
            .filter(|gap| !known.contains(&error_key(gap)))
            .filter(elsewhere)
            .collect()
    }

    /// Those of `flaws` the acts brought, to the files they wrote too: what stands in a scene
    /// shows nothing of being cut off. A flaw known at another place of its file has moved with
    /// what was put before it.
    fn flawed(&self, flaws: Vec<(LoadError, Weighs)>) -> Vec<(LoadError, Weighs)> {
        let Some(before) = &self.flawed else {
            return Vec::new();
        };
        let known: HashSet<_> = before.iter().map(|(flaw, _)| error_key(flaw)).collect();
        let standing: HashSet<_> = flaws.iter().map(|(flaw, _)| error_key(flaw)).collect();
        let gone = before
            .iter()
            .map(|(flaw, _)| flaw)
            .filter(|flaw| !standing.contains(&error_key(flaw)));
        let mut moved: Vec<_> = gone.map(said_of).collect();
        let mut brought = Vec::new();
        for (flaw, weighs) in flaws {
            if known.contains(&error_key(&flaw)) || self.made.contains(&flaw.file) {
                continue;
            }
            match moved.iter().position(|said| *said == said_of(&flaw)) {
                Some(at) => {
                    moved.swap_remove(at);
                }
                None => brought.push((flaw, weighs)),
            }
        }
        brought
    }
}

/// What `error` says of its file, wherever in it.
fn said_of(error: &LoadError) -> (&str, &'static str, &str) {
    (&error.file, error.problem.rule, &error.problem.found)
}

impl Editor {
    /// Tells what the last acts left wrong, whatever page they were made on, once the game has loaded
    /// with them: the problems they brought to other things, or else what they left wrong in the
    /// world. What is merely unused or odd since needs nobody's attention.
    pub(crate) fn tell_left_wrong(&mut self) {
        let Some(project) = self.project.as_ref().filter(|project| !project.loading()) else {
            return;
        };
        let Some(acts) = self.unseen_acts.take().filter(|_| project.loads()) else {
            return;
        };
        let mut left: BTreeMap<String, Vec<&LoadError>> = BTreeMap::new();
        for gap in acts.lacking(&project.gaps) {
            let thing = findings::thing_of(project, gap, Weighs::Problem);
            left.entry(thing).or_default().push(gap);
        }
        if left.is_empty() {
            let brought = acts.flawed(wrong_in_the_world(project));
            self.tell_left_flawed(brought, acts.deletion);
            return;
        }
        let unreached = match left.values().next() {
            Some(gaps) if left.len() == 1 && findings::all_unreached(gaps) => {
                Some(gaps.iter().map(|gap| ((*gap).clone(), Weighs::Problem)))
            }
            _ => None,
        };
        let unreached = unreached.map(Iterator::collect::<Vec<_>>);
        let left: Vec<LeftLacking> = left
            .into_iter()
            .map(|(thing, gaps)| LeftLacking::of(project, thing, &gaps))
            .collect();
        if let Some(unreached) = unreached {
            let found = findings::findings(self, unreached);
            let text = found.first().map(Finding::brought).unwrap_or_default();
            let places = found.into_iter().map(place_of).collect();
            self.tell_left(text, places, acts.deletion);
            return;
        }
        let (now, since) = match &acts.deletion {
            Some(deletion) => ("", format!(" since {}", deletion.sentence())),
            None => ("now ", String::new()),
        };
        let text = match left.as_slice() {
            [one] => {
                let base = one.base.as_deref();
                let based = base.map_or_else(String::new, |base| {
                    format!("is based on {} and ", self.name_of(base))
                });
                let name = self.name_of(&one.thing);
                format!("{name} {based}{now}needs {}{since}", one.needs)
            }
            several => format!("{} other things {now}have problems{since}", several.len()),
        };
        let places = left
            .into_iter()
            .map(|one| MessagePlace {
                name: self.name_of(&one.thing),
                said: format!("needs {}", one.needs),
                file: one.thing,
                node: one.node,
            })
            .collect();
        self.tell_left(text, places, acts.deletion);
    }

    fn tell_left_flawed(&mut self, flaws: Vec<(LoadError, Weighs)>, deletion: Option<Deletion>) {
        let found = findings::findings(self, flaws);
        let text = match found.as_slice() {
            [] => return,
            [one] => one.brought(),
            several => format!("This change brought warnings to {} things", several.len()),
        };
        self.tell_left(text, found.into_iter().map(place_of).collect(), deletion);
    }
}

fn place_of(found: Finding) -> MessagePlace {
    MessagePlace {
        file: found.thing,
        name: found.name,
        said: found.said,
        node: found.first.node,
    }
}

struct LeftLacking {
    thing: String,
    base: Option<String>,
    needs: String,
    /// The first in its scene that needs one.
    node: Option<String>,
}

impl LeftLacking {
    fn of(project: &Project, thing: String, gaps: &[&LoadError]) -> LeftLacking {
        let needs = findings::needs_where(project, &thing, gaps);
        LeftLacking {
            base: findings::base_of(project, &thing),
            needs,
            node: gaps.iter().find_map(|gap| Problem::of(gap).node),
            thing,
        }
    }
}
