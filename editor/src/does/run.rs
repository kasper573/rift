//! The play of what the thing on a page does: started by a key or a press, gone through a step at
//! a time, the node it is at lit in the script and what is said shown as the game would show it.

use std::collections::HashMap;

use engine::core::content::{ContentFile, fields_file, table_of};
use engine::core::script::{Behaviour, NEXT, RoutineDef, Scripts, WrittenNode, written_nodes};
use engine::field;
use serde_json::Value;
use ui::egui::{Id, Rect, Ui};
use ui::{controls, form, sheet};

use super::script::{node_at, node_of};
use crate::app::Editor;
use crate::forms::PageHeading;
use crate::keymap::EditorKey;
use crate::row_form::preview;
use crate::shown;
use crate::views::steps::run::{self, NodeWalk, RunOwner, StepsRun};
use crate::views::steps::session::PlayAsk;

/// Where the play of a page stands: under what shows the thing, on a page that has such a
/// preview beside it, and else as the last part of the page itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerPlace {
    UnderPreview,
    EndOfPage,
}

impl PlayerPlace {
    fn of(table: &str) -> PlayerPlace {
        if preview::is_shown(table) {
            PlayerPlace::UnderPreview
        } else {
            PlayerPlace::EndOfPage
        }
    }
}

/// How far a play of a thing has come, its nodes told as pointers into its file.
#[derive(Clone)]
pub(crate) struct PlayedTo {
    pub at: String,
    pub walks: Vec<NodeWalk>,
}

/// How far the play of the thing at `key` has come, while one is on.
pub(crate) fn played_to(ui: &Ui, key: &str) -> Option<PlayedTo> {
    ui.data(|data| data.get_temp(running_id(key)))
}

/// What plays the thing of `table` at `key`, drawn at `place` where the page of its kind has it
/// there: nothing for a thing that does nothing yet. A routine is played on one of the things
/// that share it, picked at the head of its preview.
pub(crate) fn player(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str, place: PlayerPlace) {
    if place != PlayerPlace::of(table) {
        return;
    }
    let content = editor
        .project
        .as_ref()
        .and_then(|project| project.content.clone());
    let played = content.as_ref().and_then(|content| {
        let owns = |table: &str, key: &str| {
            let owner = run::owner_row(content, table, key, "")?;
            (!content.built::<Scripts>().of(owner.row).is_empty()).then_some(owner)
        };
        if table != RoutineDef::TABLE {
            return Some((vec![owns(table, key)?], None));
        }
        let project = editor.project.as_ref()?;
        let mut users: Vec<RunOwner> = Vec::new();
        for usage in project.usages.of_content(key) {
            let user = table_of(&usage.file).and_then(|table| owns(table, &usage.file));
            users.extend(user.filter(|user| !users.contains(user)));
        }
        Some((users, Some(fields_file(key))))
    });
    let Some((users, shared)) = played else {
        ui.data_mut(|data| data.remove::<PlayedTo>(running_id(key)));
        return;
    };
    if place == PlayerPlace::EndOfPage {
        let top = ui.cursor().min;
        sheet::section(ui, PREVIEW);
        editor.form.headings.push(PageHeading {
            title: PREVIEW.to_owned(),
            rect: Rect::from_min_max(top, ui.min_rect().max),
        });
    }
    let on_id = Id::new(("played on", key));
    let on: Option<String> = ui.data(|data| data.get_temp(on_id));
    let at_hand = users
        .iter()
        .position(|user| Some(&user.file) == on.as_ref());
    let Some(owner) = users.get(at_hand.unwrap_or(0)) else {
        form::hint(
            ui,
            "Nothing shares this routine yet, so there is nothing to play it on.",
        );
        ui.data_mut(|data| data.remove::<PlayedTo>(running_id(key)));
        return;
    };
    if shared.is_some() {
        form::kv(ui, "On", |ui| {
            controls::combo(("played on", key))
                .selected_text(owner.label.as_str())
                .show_ui(ui, |ui| {
                    for user in &users {
                        if ui.selectable_label(user == owner, &user.label).clicked() {
                            ui.data_mut(|data| data.insert_temp(on_id, user.file.clone()));
                        }
                    }
                });
        });
    }
    if ui.input_mut(|input| EditorKey::TryIt.consume(input)) {
        let pass = ui.ctx().cumulative_pass_nr();
        editor.views.steps.ask(owner, PlayAsk::PlayOrStop, pass);
        // The keys leave the box that had them, so what is typed in it is written and played.
        if let Some(caret) = ui.memory(|memory| memory.focused()) {
            ui.data_mut(|data| data.insert_temp(caret_id(), caret));
            ui.memory_mut(|memory| memory.surrender_focus(caret));
        }
    }
    run::panel(editor, ui, owner, shared.as_deref());
    let play = editor.views.steps.run_of(owner);
    let talks = play.is_some_and(|play| play.conversation.is_some());
    if !talks
        && !editor.views.steps.asked_of(owner)
        && let Some(caret) = ui.data(|data| data.get_temp::<Id>(caret_id()))
    {
        ui.data_mut(|data| data.remove::<Id>(caret_id()));
        ui.memory_mut(|memory| memory.request_focus(caret));
    }
    let laid = editor
        .project
        .as_ref()
        .and_then(|project| project.laid_json(key));
    let file = shared.as_deref().unwrap_or(&owner.file);
    let to = play.and_then(|play| {
        let at = at_node(file, play, laid.as_deref())?;
        let mut walks: Vec<NodeWalk> = play.walks_in(file).cloned().collect();
        // A box of several lines is come to once, whichever of them is on show.
        let last = play.node_in(Some(file))?;
        if let Some(talks) = walks.iter_mut().rfind(|walk| walk.at == last) {
            talks.go_to(at.clone());
        }
        Some(PlayedTo { at, walks })
    });
    let at = to.as_ref().map(|to| to.at.clone());
    shown::player(ui.ctx(), |player| player.at = at);
    ui.data_mut(|data| match to {
        Some(to) => {
            data.insert_temp(running_id(key), to);
        }
        None => {
            data.remove::<PlayedTo>(running_id(key));
        }
    });
}

/// What the part of a page that plays it is called, as the room beside a page that shows its
/// thing is.
const PREVIEW: &str = "Preview";

fn running_id(key: &str) -> Id {
    Id::new(("does running", key))
}

/// Where the keys were before a play took them.
fn caret_id() -> Id {
    Id::new("caret before a play")
}

/// The node of `file`, which says what is played, the `play` is at: that of the step it came to
/// last, and in a conversation that of the line on show, which its box may hold with the lines
/// said before it.
fn at_node(file: &str, play: &StepsRun, laid: Option<&Value>) -> Option<String> {
    if !play.plays() {
        return None;
    }
    let last = play.node_in(Some(file))?;
    let on_show = || {
        let (line, _) = play.line_on_show()?;
        let (thing, first) = node_of(&last)?;
        let script = laid?.pointer(&format!("{thing}{}", field!(Behaviour, script)))?;
        let nodes: HashMap<&str, WrittenNode> = written_nodes(script).collect();
        let said = (0..line).try_fold(first.as_str(), |at, _| nodes.get(at)?.to(NEXT))?;
        Some(node_at(thing, said))
    };
    on_show().or_else(|| Some(last.clone()))
}
