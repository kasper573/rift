//! The play of what the thing on a page does: started by a key or a press, gone through a step at
//! a time, the node it is at lit in the script and what is said shown as the game would show it.

use std::collections::HashMap;

use engine::core::content::{ContentFile, fields_file, table_of};
use engine::core::script::{Behaviour, NEXT, RoutineDef, Scripts, WrittenNode, written_nodes};
use engine::field;
use engine::systems::area::prop::PropDef;
use engine::systems::item::ItemDef;
use serde_json::Value;
use ui::egui::{self, Id, Rect, Ui, Vec2};
use ui::{controls, form, sheet, space};

use super::script::{node_at, node_of};
use crate::app::Editor;
use crate::forms::PageHeading;
use crate::keymap::EditorKey;
use crate::row_form::preview;
use crate::shown;
use crate::stage;
use crate::views::steps::run::{self, NodeWalk, RunOwner, RunSetup, StepsRun};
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
        if preview::is_shown(table) || [ItemDef::TABLE, PropDef::TABLE].contains(&table) {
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

/// Who the thing at a page is played as, where it does anything.
pub(crate) struct Played {
    /// What can be played of it: itself, or for a routine each of the things that share it.
    users: Vec<RunOwner>,
    at: usize,
    /// The file it shares with those.
    shared: Option<String>,
}

impl Played {
    /// How the thing of `table` at `key` is played, where it does anything.
    fn of(editor: &Editor, ui: &Ui, table: &str, key: &str) -> Option<Played> {
        let project = editor.project.as_ref()?;
        let content = project.content.as_ref()?;
        let owns = |table: &str, key: &str| {
            let owner = run::owner_row(content, table, key, "")?;
            (!content.built::<Scripts>().of(owner.row).is_empty()).then_some(owner)
        };
        if table != RoutineDef::TABLE {
            return Some(Played {
                users: vec![owns(table, key)?],
                at: 0,
                shared: None,
            });
        }
        let mut users: Vec<RunOwner> = Vec::new();
        for file in project.usages.of_content(key).files() {
            let user = table_of(file).and_then(|table| owns(table, file));
            users.extend(user.filter(|user| !users.contains(user)));
        }
        let on: Option<String> = ui.data(|data| data.get_temp(on_id(key)));
        let at = (users.iter()).position(|user| Some(&user.file) == on.as_ref());
        Some(Played {
            users,
            at: at.unwrap_or(0),
            shared: Some(fields_file(key)),
        })
    }

    fn owner(&self) -> Option<&RunOwner> {
        self.users.get(self.at)
    }
}

/// What the play of the thing of `table` at `key` starts from, where it can be played.
pub(crate) fn setup_of(editor: &Editor, ui: &Ui, table: &str, key: &str) -> Option<RunSetup> {
    let played = Played::of(editor, ui, table, key)?;
    Some(editor.views.steps.setup_of(played.owner()?))
}

/// Draws the play of the thing of `table` at `key` over `size` where one goes on, and `at_rest`
/// otherwise.
pub(crate) fn seen(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    size: Vec2,
    at_rest: impl FnOnce(&mut Editor, &mut Ui),
) {
    let played = Played::of(editor, ui, table, key);
    let owner = played.as_ref().and_then(Played::owner);
    if !owner.is_some_and(|owner| stage::show_play(editor, ui, owner, size)) {
        at_rest(editor, ui);
    }
}

/// What plays the thing of `table` at `key`, drawn at `place` where the page of its kind has it
/// there: nothing for a thing that does nothing yet. A routine is played on one of the things
/// that share it, picked at the head of its preview.
pub(crate) fn player(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str, place: PlayerPlace) {
    if place != PlayerPlace::of(table) {
        return;
    }
    let Some(played) = Played::of(editor, ui, table, key) else {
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
    if place == PlayerPlace::UnderPreview {
        space::group(ui);
    }
    let Some(owner) = played.owner() else {
        form::hint(
            ui,
            "Nothing shares this routine yet, so there is nothing to play it on.",
        );
        ui.data_mut(|data| data.remove::<PlayedTo>(running_id(key)));
        return;
    };
    let shared = &played.shared;
    if place == PlayerPlace::EndOfPage {
        let wide = ui.available_width().min(WIDEST);
        stage::show_play(editor, ui, owner, Vec2::new(wide, wide * 0.6));
    }
    if shared.is_some() {
        form::kv(ui, "On", |ui| {
            controls::combo(("played on", key))
                .selected_text(owner.label.as_str())
                .show_ui(ui, |ui| {
                    for user in &played.users {
                        if ui.selectable_label(user == owner, &user.label).clicked() {
                            ui.data_mut(|data| data.insert_temp(on_id(key), user.file.clone()));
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

/// The player of the thing of `table` at `key` at the foot of the room beside its page, where it does
/// anything, the rest of the room left for what shows it.
pub(crate) fn player_at_foot(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if Played::of(editor, ui, table, key).is_none() {
        return;
    }
    let tallest = ui.available_height() * MOST_OF_ROOM;
    egui::Panel::bottom("player at foot")
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
        .show(ui, |ui| {
            let within = egui::ScrollArea::vertical().max_height(tallest);
            within.show(ui, |ui| {
                player(editor, ui, table, key, PlayerPlace::UnderPreview);
            });
        });
}

/// How much of the room beside a page its player takes at most.
const MOST_OF_ROOM: f32 = 0.5;

/// What the part of a page that plays it is called, as the room beside a page that shows its
/// thing is.
const PREVIEW: &str = "Preview";

/// The widest a play is drawn on the page itself.
const WIDEST: f32 = 560.0;

/// Where it is kept which of the things that share the routine at `key` it is played on.
fn on_id(key: &str) -> Id {
    Id::new(("played on", key))
}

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
