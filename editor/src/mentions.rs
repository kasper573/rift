//! Naming the game's things in the texts a designer types. A file holds a reference where a text
//! names a thing; a box shows the thing's name between braces there, and offers every thing by name
//! once a brace is typed.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use engine::core::content::{FolderReader, ThingRef, references_in, table_of, with_references};
use engine::core::work::OffFrame;
use engine::systems::registry;
use serde_json::Value;
use ui::egui::{Id, Response, Ui};
use ui::going_on::{GoingOn, Way, WayListed, Ways, caret_in};

use crate::app::Editor;
use crate::lists;
use crate::names::title_of_file;
use crate::project::Project;
use crate::rules;

/// Something a text can name.
#[derive(Clone, Debug, PartialEq)]
pub struct Mentionable {
    /// What a box shows between braces for it, which stands for nothing else.
    pub label: String,
    /// What it is, in words: *npc*, *place in Greywater*.
    pub kind: String,
    /// What players read in its place.
    pub reads: String,
    pub thing: ThingRef,
}

/// Every thing a text can name, as the files of one state of the game call it.
#[derive(Default)]
pub(crate) struct Mentions {
    all: Arc<Vec<Mentionable>>,
    by_label: HashMap<String, usize>,
    by_thing: HashMap<ThingRef, usize>,
}

/// Every thing a text can name, sorted by label.
pub fn things(project: &Project) -> Arc<Vec<Mentionable>> {
    project.overview().mentions.all.clone()
}

/// What players read where a text names `thing`: its path where the game has no such thing.
pub fn read_as(project: &Project, thing: &ThingRef) -> String {
    let overview = project.overview();
    let known = &overview.mentions;
    let at = known.by_thing.get(thing);
    at.map_or_else(|| thing.to_string(), |at| known.all[*at].reads.clone())
}

/// What `thing` can be named as: its own name, and each form of it that it states.
pub fn forms(project: &Project, thing: &ThingRef) -> Vec<Mentionable> {
    let overview = project.overview();
    let known = &overview.mentions;
    let forms = known.all.iter();
    let forms =
        forms.filter(|form| form.thing.path == thing.path && form.thing.place == thing.place);
    forms.cloned().collect()
}

/// The thing a box shows as `label` between braces.
pub fn labelled(project: &Project, label: &str) -> Option<ThingRef> {
    let overview = project.overview();
    let known = &overview.mentions;
    let at = known.by_label.get(&label.trim().to_lowercase())?;
    Some(known.all[*at].thing.clone())
}

/// `written`, a text as a file has it, as a box shows it. A reference to nothing stays as it is
/// written.
pub fn shown(project: &Project, written: &str) -> String {
    if references_in(written).is_empty() {
        return written.to_owned();
    }
    with_references(written, |thing| braced_label(project, thing))
}

/// What a box shows for a text's reference to `thing`: none where the game has no such thing. One
/// come by since the things were last gathered goes by its name alone.
pub(crate) fn braced_label(project: &Project, thing: &ThingRef) -> Option<String> {
    let overview = project.overview();
    let known = &overview.mentions;
    match known.by_thing.get(thing) {
        Some(at) => Some(braced(&known.all[*at].label)),
        None if project.overview_is_behind() && rules::is_there(project, &thing.path) => {
            let read = project.reader().scope().read_text(&thing.written());
            Some(braced(&read.replace(['{', '}'], "")))
        }
        None => None,
    }
}

/// `typed`, a text as a box shows it, as a file is to have it where it had `held` before: braces
/// that stood there as themselves stay so.
pub fn written(project: &Project, typed: &str, held: &str) -> String {
    if !typed.contains('{') {
        return typed.to_owned();
    }
    let overview = project.overview();
    let known = &overview.mentions;
    let mut text = String::with_capacity(typed.len());
    let mut rest = typed;
    while let Some(opens) = rest.find('{') {
        text.push_str(&rest[..opens]);
        rest = &rest[opens..];
        let named = rest.find('}').and_then(|closes| {
            let stretch = &rest[..=closes];
            let label = stretch[1..closes].trim().to_lowercase();
            let at = known.by_label.get(&label)?;
            (!held.contains(stretch)).then_some((stretch.len(), &known.all[*at].thing))
        });
        match named {
            Some((length, thing)) => {
                text.push_str(&thing.written());
                rest = &rest[length..];
            }
            None => {
                text.push('{');
                rest = &rest[1..];
            }
        }
    }
    text.push_str(rest);
    text
}

/// `typed`, a name as a box shows it, as players would read it.
pub(crate) fn read(project: &Project, typed: &str) -> String {
    let written = written(project, typed, "");
    project.reader().scope().read_text(&written)
}

/// The name of the thing at `path`, a content file or a row of the rules, as its file has it: none
/// for a kind without one.
pub(crate) fn written_name(project: &Project, path: &str) -> Option<String> {
    let name = match rules::row_of(path) {
        Some((table, word)) => {
            let row = rules::row_in(project, table, word)?;
            row.get(registry().name_field(table)?).cloned()
        }
        None => {
            let field = registry().name_field(table_of(path)?)?;
            project.laid_json(path)?.get(field).cloned()
        }
    };
    name.as_ref().and_then(Value::as_str).map(str::to_owned)
}

/// What the thing at `path` is called as the box its name is typed in shows it.
pub(crate) fn typed_name(editor: &mut Editor, path: &str) -> String {
    let project = editor.project.as_ref();
    let named = project.and_then(|project| {
        let written = written_name(project, path).filter(|name| !name.trim().is_empty())?;
        Some(shown(project, &written))
    });
    named.unwrap_or_else(|| editor.name_of(path))
}

/// What a brace opened and followed by `begun` can name, each typing it whole: the things whose
/// label or words begin with it first.
pub fn ways(project: &Project, begun: &str) -> Vec<Way> {
    let begun = begun.trim_start().to_lowercase();
    let overview = project.overview();
    let known = &overview.mentions;
    let mut found: Vec<(bool, &Mentionable)> = Vec::new();
    for thing in known.all.iter() {
        let (label, reads) = (thing.label.to_lowercase(), thing.reads.to_lowercase());
        let begins = label.starts_with(&begun) || reads.starts_with(&begun);
        if begins || label.contains(&begun) || reads.contains(&begun) {
            found.push((!begins, thing));
        }
    }
    found.sort_by_key(|(within, _)| *within);
    let found = found.into_iter().take(OFFERED);
    found
        .map(|(_, thing)| Way {
            listed: WayListed::Words(thing.label.clone()),
            means: thing.kind.clone(),
            types: braced(&thing.label),
        })
        .collect()
}

/// Draws the box `id`, which holds `draft`, by `show`, and has a brace typed in it offer the
/// things it can name. `show` is told whether the key that moves on is the list's.
pub(crate) fn offering(
    ui: &mut Ui,
    project: &Project,
    id: Id,
    draft: &mut String,
    show: impl FnOnce(&mut Ui, &mut String, bool) -> Response,
) -> Response {
    let going_on = GoingOn::begin(ui, id);
    let response = show(ui, draft, going_on.holds_keys());
    let caret = caret_in(ui, id, draft);
    let begun = draft[..caret].rfind('{');
    let begun = begun.filter(|at| response.has_focus() && !draft[*at..caret].contains(['}', '\n']));
    let ways = begun.map_or_else(Ways::default, |at| Ways {
        stretch: at..caret,
        heading: String::new(),
        ways: ways(project, &draft[at + 1..caret]),
    });
    going_on.end(ui, &response, draft, &ways);
    response
}

/// More than a designer would look through before typing another letter.
const OFFERED: usize = 60;

fn braced(label: &str) -> String {
    format!("{{{label}}}")
}

impl Mentions {
    pub fn of(reader: &FolderReader, _: &OffFrame) -> Mentions {
        let named = reader.scope().nameable();
        let wholes: HashMap<&str, &str> = (named.iter())
            .filter(|(thing, _)| *thing == thing.whole())
            .map(|(thing, read)| (thing.path.as_str(), read.as_str()))
            .collect();
        let whole = |thing: &ThingRef| wholes.get(thing.path.as_str()).copied().unwrap_or_default();
        let mut all: Vec<Mentionable> = (named.iter())
            .map(|(thing, read)| {
                let one = rules::table_of_thing(&thing.path).map(lists::one_of_kind);
                let one = one.unwrap_or_default();
                let (called, kind) = match (&thing.place, &thing.form) {
                    (Some(_), _) => (read.clone(), format!("place in {}", whole(thing))),
                    (_, Some(form)) => (format!("{}, {form}", whole(thing)), format!("“{read}”")),
                    _ => (read.clone(), one),
                };
                Mentionable {
                    label: called.replace(['{', '}'], ""),
                    kind,
                    reads: read.clone(),
                    thing: thing.clone(),
                }
            })
            .collect();
        tell_apart(&mut all, |thing| match thing.thing.form {
            Some(_) => rules::table_of_thing(&thing.thing.path).map(lists::one_of_kind),
            None => Some(thing.kind.clone()),
        });
        tell_apart(&mut all, |thing| {
            let named = thing.thing.known_as()?.1;
            Some(title_of_file(named))
        });
        tell_apart(&mut all, |thing| Some(thing.thing.path.clone()));
        all.sort_by_cached_key(|thing| thing.label.to_lowercase());
        let labels = all.iter().enumerate();
        Mentions {
            by_label: labels
                .clone()
                .map(|(at, thing)| (thing.label.to_lowercase(), at))
                .collect(),
            by_thing: labels
                .map(|(at, thing)| (thing.thing.clone(), at))
                .collect(),
            all: Arc::new(all),
        }
    }
}

/// Adds what `by` tells of each thing whose label others have too.
fn tell_apart(all: &mut [Mentionable], by: impl Fn(&Mentionable) -> Option<String>) {
    let mut alike: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (at, thing) in all.iter().enumerate() {
        alike
            .entry(thing.label.to_lowercase())
            .or_default()
            .push(at);
    }
    for at in alike
        .into_values()
        .filter(|alike| alike.len() > 1)
        .flatten()
    {
        if let Some(told) = by(&all[at]) {
            all[at].label = format!("{} ({told})", all[at].label);
        }
    }
}
