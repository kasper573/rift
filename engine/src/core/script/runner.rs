use std::fmt;

use super::vocabulary::Vocabulary;
use crate::core::content::{Content, NamedContent, fields_file};

use super::{DialogueCamera, EventDef, EventKind, OwnerRow, ScriptSite, Stands};
use crate::core::content::ContentFile;

/// What kind of thing owns a script, which decides the events raised for it and the effects it
/// may use. The mechanic that owns scripts declares its kind and registers it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunnerKind(&'static str);

/// What a registered kind of owner is.
#[derive(Clone, Copy)]
pub struct RunnerSpec {
    /// Whether a world of the game starts running its scripts as it begins, rather than when
    /// something places the owner.
    pub starts_with_world: bool,
    /// Where in the game's files the owner's scripts are written.
    pub site: fn(&Content, OwnerRow) -> ScriptSite,
    /// Which one of the things its row lays an owner is, counted in the order they are laid in.
    pub laid_at: fn(&Content, OwnerRow) -> Option<usize>,
    /// What the file the owner's scripts run in is called, where it has a name of its own.
    pub name: fn(&Content, OwnerRow) -> Option<String>,
    /// Who it is to those its script runs about.
    pub stands: Stands,
    /// How its talks and the cards it shows are seen, unless a line says otherwise.
    pub camera: DialogueCamera,
    /// The event that begins the state its rows last for, where it has one.
    pub lasts_from: Option<fn() -> EventKind>,
    /// Whether it is there again to read what it keeps for good.
    pub remembers: bool,
    /// Whether its lines are said beside what its listener has open, as a talk of its own would
    /// take the place of that.
    pub remarks: bool,
}

impl RunnerSpec {
    /// An owner that is placed in the world, and is written wherever `site` says.
    pub fn at(
        site: fn(&Content, OwnerRow) -> ScriptSite,
        name: fn(&Content, OwnerRow) -> Option<String>,
    ) -> RunnerSpec {
        RunnerSpec {
            starts_with_world: false,
            site,
            laid_at: |_, row| row.object.map(|laid| laid.0 as usize),
            name,
            stands: Stands::Nowhere,
            camera: DialogueCamera::default(),
            lasts_from: None,
            remembers: true,
            remarks: false,
        }
    }

    /// The owner that is a file of `Row`, which names itself.
    pub fn named_row<Row: ContentFile + NamedContent>() -> RunnerSpec {
        RunnerSpec::at(row_site::<Row>, |content, row| {
            Some(row.id::<Row>().get(content).shown_name().to_owned())
        })
    }

    /// The owner that is a file of `Row`, which has no name of its own.
    pub fn unnamed_row<Row: ContentFile>() -> RunnerSpec {
        RunnerSpec::at(row_site::<Row>, |_, _| None)
    }

    /// Owners laid by their row, which `laid_at` counts.
    pub fn counted_by(mut self, laid_at: fn(&Content, OwnerRow) -> Option<usize>) -> RunnerSpec {
        self.laid_at = laid_at;
        self
    }

    pub fn standing(mut self, stands: Stands) -> RunnerSpec {
        self.stands = stands;
        self
    }

    /// An owner whose talks are seen from `camera`.
    pub fn seen_from(mut self, camera: DialogueCamera) -> RunnerSpec {
        self.camera = camera;
        self
    }

    /// An owner with a state its rows last for, which the event `E` begins.
    pub fn lasting_from<E: EventDef>(mut self) -> RunnerSpec {
        self.lasts_from = Some(EventKind::of::<E>);
        self
    }

    /// An owner that is another each time it does something.
    pub fn forgetting(mut self) -> RunnerSpec {
        self.remembers = false;
        self
    }

    /// An owner whose lines are said beside what its listener has open.
    pub fn remarking(mut self) -> RunnerSpec {
        self.remarks = true;
        self
    }

    /// An owner whose scripts start as a world of the game begins.
    pub fn starting_with_world(mut self) -> RunnerSpec {
        self.starts_with_world = true;
        self
    }
}

fn row_site<Row: ContentFile>(content: &Content, row: OwnerRow) -> ScriptSite {
    ScriptSite::of_file(fields_file(row.id::<Row>().path(content)))
}

impl RunnerKind {
    /// The owner of a script any other may run.
    pub const ANY: RunnerKind = RunnerKind("any");

    pub const fn new(name: &'static str) -> RunnerKind {
        RunnerKind(name)
    }

    pub fn name(self) -> &'static str {
        self.0
    }

    /// The kind of owner registered under `name`.
    pub fn named(name: &str) -> Option<RunnerKind> {
        Vocabulary::get().runner_named(name)
    }
}

impl fmt::Debug for RunnerKind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0)
    }
}
