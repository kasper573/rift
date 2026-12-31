//! The play of what the thing on a page does: round after round,
//! the node it is at lit in the script and what is said shown as the game would show it.

use std::collections::HashMap;

use engine::core::content::{ContentFile, fields_file, table_of};
use engine::core::script::{Behaviour, NEXT, RoutineDef, Scripts, WrittenNode, written_nodes};
use engine::field;
use engine::systems::area::prop::PropDef;
use engine::systems::item::ItemDef;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use serde_json::Value;
use ui::egui::{Id, Rect, Sense, Ui, Vec2};
use ui::{form, sheet};

use super::script::{node_at, node_of};
use crate::app::Editor;
use crate::forms::PageHeading;
use crate::row_form::preview;
use crate::shown;
use crate::stage;
use crate::views::options;
use crate::views::stage as view_stage;
use crate::views::steps::run::{self, NodeWalk, RunOwner, RunSetup, StepsRun};

/// Whether what a thing of `table` does is played in the preview beside its page.
fn has_preview_beside(table: &str) -> bool {
    preview::is_shown(table) || [ItemDef::TABLE, PropDef::TABLE].contains(&table)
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

/// The rows that say what the preview of the thing of `table` at `key` shows: one of what it
/// `shows` at rest, each by its name, or one of the things it does played out, and then what that
/// starts from.
pub(crate) fn rows<T: Clone + PartialEq>(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    rests: &[(T, String)],
    shows: &mut T,
) {
    let played = Played::of(editor, ui, table, key);
    let Some(owner) = played.as_ref().and_then(Played::owner) else {
        if rests.len() > 1 {
            options::pick(ui, options::SHOWS, rests, shows);
        }
        return;
    };
    let mut setup = run::setup_of(editor, owner);
    let rested = rests
        .iter()
        .map(|(rest, name)| (Shown::Rest(rest.clone()), name.clone()));
    let events = run::events_of(editor, owner, None).into_iter();
    let events = events.map(|event| (Shown::Event(event.name), event.title));
    let offered: Vec<(Shown<T>, String)> = rested.chain(events).collect();
    let mut picked = match &setup.event {
        Some(event) => Shown::Event(event.clone()),
        None => Shown::Rest(shows.clone()),
    };
    if offered.len() > 1 {
        options::pick(ui, options::SHOWS, &offered, &mut picked);
    }
    match picked {
        Shown::Rest(rest) => {
            *shows = rest;
            setup.event = None;
        }
        Shown::Event(event) => {
            setup.event = Some(event);
            run::starts_from(editor, ui, (AS, owner), &mut setup);
        }
    }
    editor.views.steps.set_setup(owner, setup);
}

/// The rows that say what the scene of the thing of `table` at `key`, which plays out all it does,
/// starts from.
pub(crate) fn starts(editor: &mut Editor, ui: &mut Ui, (table, key): (&str, &str)) {
    let owner = editor
        .loaded()
        .and_then(|content| run::owner_row(&content, table, key, ""));
    if let Some(owner) = owner {
        let mut setup = run::setup_of(editor, &owner);
        run::starts_from(editor, ui, (ON, &owner), &mut setup);
        editor.views.steps.set_setup(&owner, setup);
    }
}

/// What the preview of a thing that also does something shows.
#[derive(Clone, PartialEq)]
enum Shown<T> {
    Rest(T),
    Event(String),
}

const ON: &str = "On";
const AS: &str = "As";

/// Whether a thing of `table` is shown doing all it does, by a scene of its own.
fn is_shown_doing(table: &str) -> bool {
    [StatusEffectDef::TABLE, SkillDef::TABLE].contains(&table)
}

/// The play the preview of the thing of `table` at `key` shows in place of the thing at rest.
fn playing(editor: &Editor, ui: &Ui, (table, key): (&str, &str)) -> Option<(RunOwner, RunSetup)> {
    if is_shown_doing(table) {
        return None;
    }
    let played = Played::of(editor, ui, table, key)?;
    let owner = played.owner()?;
    let setup = run::setup_of(editor, owner);
    setup.event.is_some().then(|| (owner.clone(), setup))
}

/// Whether the thing of `table` at `key` does anything its preview could play.
pub(crate) fn does_anything(editor: &Editor, ui: &Ui, table: &str, key: &str) -> bool {
    let played = Played::of(editor, ui, table, key);
    played.is_some_and(|played| played.owner().is_some())
}

/// Whether the preview of the thing of `table` at `key` shows it doing something.
pub(crate) fn is_playing(editor: &Editor, ui: &Ui, table: &str, key: &str) -> bool {
    playing(editor, ui, (table, key)).is_some()
}

/// Draws the play of the thing of `table` at `key` over `size` where its preview shows one, and
/// `at_rest` otherwise.
pub(crate) fn seen(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    size: Vec2,
    at_rest: impl FnOnce(&mut Editor, &mut Ui),
) {
    match playing(editor, ui, (table, key)) {
        Some((owner, setup)) => play(editor, ui, key, (&owner, &setup), size),
        None => at_rest(editor, ui),
    }
}

fn play(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (owner, setup): (&RunOwner, &RunSetup),
    size: Vec2,
) {
    let paused = editor.views.toggles.is_paused(key);
    if let Err(why) = run::keep_on(editor, ui, (owner, setup), paused) {
        view_stage::impossible(ui, size, &why);
    } else if !stage::show_play(editor, ui, owner, size) {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        view_stage::placeholder(&ui.painter_at(rect), rect, "Loading the game…");
    }
}

/// What the play the preview of the thing at `key` shows says, under its rows, and how far it has
/// come, told to the diagram of its script.
pub(crate) fn words(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let played = Played::of(editor, ui, table, key);
    let Some(owner) = played.as_ref().and_then(Played::owner) else {
        come_to(ui, key, None);
        return;
    };
    if is_shown_doing(table) {
        let to = stage::live_of(editor, owner.row).and_then(|live| {
            let content = editor.loaded()?;
            let at = live
                .traced
                .node_in(&content, owner.row, Some(&owner.file))?;
            let walks = live.traced.walks_in(&owner.file).cloned().collect();
            Some(PlayedTo { at, walks })
        });
        come_to(ui, key, to);
        return;
    }
    if is_playing(editor, ui, table, key) {
        run::words(editor, ui, owner);
        tell(editor, ui, key, (owner, None));
    } else {
        come_to(ui, key, None);
    }
}

/// Plays the thing of `table` at `key` as the last part of its page, where it does anything and its
/// kind has no preview beside the page. A routine is played on one of the things that share it.
pub(crate) fn at_end_of_page(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if has_preview_beside(table) {
        return;
    }
    let Some(played) = Played::of(editor, ui, table, key) else {
        come_to(ui, key, None);
        return;
    };
    let top = ui.cursor().min;
    sheet::section(ui, PREVIEW);
    editor.form.headings.push(PageHeading {
        title: PREVIEW.to_owned(),
        rect: Rect::from_min_max(top, ui.min_rect().max),
    });
    let Some(owner) = played.owner() else {
        form::hint(
            ui,
            "Nothing shares this routine yet, so there is nothing to play it on.",
        );
        come_to(ui, key, None);
        return;
    };
    let shared = played.shared.as_deref();
    let events = run::events_of(editor, owner, shared).into_iter();
    let events: Vec<(String, String)> = events.map(|event| (event.name, event.title)).collect();
    let mut setup = run::setup_of(editor, owner);
    let known = |event: &String| events.iter().any(|(name, _)| name == event);
    let event = setup.event.filter(known);
    let Some(mut event) = event.or_else(|| Some(events.first()?.0.clone())) else {
        come_to(ui, key, None);
        return;
    };
    setup.event = Some(event.clone());
    let wide = ui.available_width().min(WIDEST);
    play(
        editor,
        ui,
        key,
        (owner, &setup),
        Vec2::new(wide, wide * 0.6),
    );
    options::play_or_pause(editor, ui, key, true);
    if shared.is_some() {
        let users: Vec<(usize, String)> = (played.users.iter().enumerate())
            .map(|(at, user)| (at, user.label.clone()))
            .collect();
        let mut at = played.at;
        options::pick(ui, ON, &users, &mut at);
        if at != played.at {
            let file = played.users[at].file.clone();
            ui.data_mut(|data| data.insert_temp(on_id(key), file));
        }
    }
    if events.len() > 1 {
        options::pick(ui, options::SHOWS, &events, &mut event);
    }
    setup.event = Some(event);
    run::starts_from(editor, ui, (AS, owner), &mut setup);
    editor.views.steps.set_setup(owner, setup);
    options::lights(editor, ui);
    run::words(editor, ui, owner);
    tell(editor, ui, key, (owner, shared));
}

/// Tells how far the play of `owner` has come through the file of the thing at `key`, or through the
/// one `shared`.
fn tell(editor: &Editor, ui: &Ui, key: &str, (owner, shared): (&RunOwner, Option<&str>)) {
    let laid = editor
        .project
        .as_ref()
        .and_then(|project| project.laid_json(key));
    let file = shared.unwrap_or(&owner.file);
    let to = editor.views.steps.run_of(owner).and_then(|play| {
        let at = at_node(file, play, laid.as_deref())?;
        let mut walks: Vec<NodeWalk> = play.traced().walks_in(file).cloned().collect();
        // A box of several lines is come to once, whichever of them is on show.
        let last = play.node_in(Some(file))?;
        if let Some(talks) = walks.iter_mut().rfind(|walk| walk.at == last) {
            talks.go_to(at.clone());
        }
        Some(PlayedTo { at, walks })
    });
    come_to(ui, key, to);
}

fn come_to(ui: &Ui, key: &str, to: Option<PlayedTo>) {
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
