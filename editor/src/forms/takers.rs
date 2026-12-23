//! Who takes a row added to a list of a thing others are based on.

use engine::core::content::based::Layer;
use engine::core::content::table_of;
use ui::egui::Ui;
use ui::{face, words};

use super::{FormCx, name_of_thing};
use crate::project::Project;

/// The row added last, which says who takes it until another is, or its list changes otherwise.
pub(super) struct AddedRow {
    thing: String,
    pointer: String,
    /// What it says, known once the row stands in its file: nothing where no other thing takes it.
    said: Option<Option<String>>,
}

impl FormCx<'_> {
    /// Has the row at `pointer`, being added now, say who takes it.
    pub(crate) fn row_added(&mut self, pointer: String) {
        self.state.added = self.row_key.as_ref().map(|thing| AddedRow {
            thing: thing.clone(),
            pointer,
            said: None,
        });
    }

    pub(crate) fn rows_changed(&mut self) {
        self.state.added = None;
    }

    /// Says under the row at `pointer`, where it is the one added last, who takes it.
    pub(crate) fn say_takers(&mut self, ui: &mut Ui, pointer: &str) {
        let project = self.project;
        let Some(added) = &mut self.state.added else {
            return;
        };
        if added.pointer != pointer || self.row_key.as_ref() != Some(&added.thing) {
            return;
        }
        let stands = || {
            let laid = project.laid_json(&added.thing);
            laid.is_some_and(|laid| laid.pointer(pointer).is_some())
        };
        if added.said.is_none() && stands() {
            added.said = Some(takers_of(project, &added.thing, pointer));
        }
        if let Some(Some(said)) = &added.said {
            ui.label(face::small_faint(said));
        }
    }
}

/// Which of the things based on the one at `thing` take the row at `pointer` with the list it is
/// in, and which have a list of their own.
fn takers_of(project: &Project, thing: &str, pointer: &str) -> Option<String> {
    let reader = project.reader();
    let files = reader.scope().files_named(table_of(thing)?)?;
    let list = pointer.rsplit_once('/').map_or("", |(list, _)| list);
    let (mut own, mut taking) = (Vec::new(), Vec::new());
    for path in files.based_on(thing) {
        let Some(laid) = reader.laid(path) else {
            continue;
        };
        let name = name_of_thing(project, path);
        match laid.from.of(list) {
            Layer::Own => own.push(name),
            _ => taking.push(name),
        }
    }
    let takes = |names: &[String]| {
        let verb = if names.len() == 1 { "takes" } else { "take" };
        format!("{} {verb} this row too.", words::join_and(names))
    };
    let keeps = |names: &[String]| {
        let own = match names.len() {
            1 => "has a list of its own",
            _ => "have lists of their own",
        };
        format!("{} {own}.", words::join_and(names))
    };
    let said: Vec<String> = [
        (!taking.is_empty()).then(|| takes(&taking)),
        (!own.is_empty()).then(|| keeps(&own)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!said.is_empty()).then(|| said.join(" "))
}
