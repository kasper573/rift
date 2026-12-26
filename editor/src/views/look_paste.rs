//! Copying what somebody looks like and pasting it on others: all of it with its body, its pieces
//! and colours on the body there is, or as what one body shows of something worn.

use engine::core::content::{ContentFile, table_of};
use engine::field;
use engine::systems::actor::skeleton::{PieceGroupKey, PieceKey};
use engine::systems::actor::{BodyDef, LookDef, LookRow};
use engine::systems::class::ClassDef;
use engine::systems::item::{ItemDef, Wear};
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;
use serde_json::Value;
use ui::egui::{self, Response, Ui};
use ui::{controls, menu};

use super::spreadsheet;
use crate::app::Editor;
use crate::clipboard::Clipboard;
use crate::forms::name_of_thing;
use crate::project::Project;
use crate::shown::{self, ShownLookPaste};

/// A look copied off the thing `from`, whole: with all it takes from a shared look.
#[derive(Clone)]
pub struct LookClip {
    pub from: String,
    /// What it says where text is pasted.
    pub text: String,
    pub(super) look: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PastedOn {
    /// The body the look was copied with.
    ItsBody,
    /// The body each thing it is pasted on has.
    TheOwnBody,
    /// What the body at this path shows of something worn.
    WornBy(String),
}

/// Copies the look of the thing at `key`, and gives what it says as text.
pub fn copy(editor: &mut Editor, key: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    let copied = look_of(project, key).and_then(|look| {
        let look = whole(project, &look)?;
        Some(LookClip {
            from: key.to_owned(),
            text: said(project, &look)?,
            look: project.reader().to_json(&look).ok()?,
        })
    });
    let name = editor.name_of(key);
    let Some(clip) = copied else {
        editor.warn(format!("{name} has no look to copy"));
        return None;
    };
    let text = clip.text.clone();
    take(editor, Clipboard::Look(clip));
    editor.tell(format!("{name}'s look copied"));
    Some(text)
}

/// Takes `copied` as what was copied last, with nothing answered for it yet.
pub(super) fn take(editor: &mut Editor, copied: Clipboard) {
    editor.views.paste_answers.clear();
    editor.clipboard = Some(copied);
}

/// Pastes the look copied last on each of the things of `table` at `keys`. Where a body lacks a
/// piece nothing was answered for yet, each is asked about first.
pub fn paste(editor: &mut Editor, table: &str, keys: &[String], on: &PastedOn) {
    let Some(Clipboard::Look(clip)) = editor.clipboard.clone() else {
        editor.warn("No look was copied");
        return;
    };
    if let Err(reason) = spreadsheet::paste_look(editor, table, keys, &clip, on) {
        editor.warn(reason);
    }
}

/// Where the things of `table` state how they look, by its pointer.
pub(super) fn look_field(table: &str) -> Option<&'static str> {
    match table {
        NpcDef::TABLE => Some(field!(NpcDef, look)),
        ClassDef::TABLE => Some(field!(ClassDef, look)),
        TestCharacterDef::TABLE => Some(field!(TestCharacterDef, look)),
        _ => None,
    }
}

/// How the thing at `key` looks, by its own look or by its class's.
fn look_of(project: &Project, key: &str) -> Option<LookDef> {
    let laid = project.laid_json(key)?;
    let own = laid.pointer(look_field(table_of(key)?)?);
    if let Some(own) = own.filter(|own| !own.is_null()) {
        return project.reader().from_json(own).ok();
    }
    let character = project.read::<TestCharacterDef>(key).ok()?;
    let first = || project.settings().ok()?.player.classes.first().copied();
    let class = project.read_id::<ClassDef>(character.class.or_else(first)?)?;
    Some(class.look.clone())
}

/// The path of the body the thing at `key` has.
pub(super) fn own_body(project: &Project, key: &str) -> Option<String> {
    body_in(project, &whole(project, &look_of(project, key)?)?)
}

/// The path of the body `look` names.
pub(super) fn body_in(project: &Project, look: &LookDef) -> Option<String> {
    Some(project.reader().path_of(look.body?)?.to_owned())
}

/// `look` with all it takes from the shared one it is based on stated by itself.
pub(super) fn whole(project: &Project, look: &LookDef) -> Option<LookDef> {
    let over = look.based_on.and_then(|id| project.read_id::<LookRow>(id));
    let laid = look.over(over.as_ref().map(|row| &row.look))?;
    Some(LookDef {
        based_on: None,
        body: Some(laid.body),
        wears: (!laid.wears.is_empty()).then_some(laid.wears),
        colours: laid.colours,
        size: laid.size,
    })
}

/// The body of `look` and the pieces on it, by their names.
pub(super) fn said(project: &Project, look: &LookDef) -> Option<String> {
    let look = whole(project, look)?;
    let body = name_of_thing(project, &body_in(project, &look)?);
    Some(match look.wears {
        Some(wears) => format!("{body} · {}", listed(&wears)),
        None => body,
    })
}

/// What a body shows of something worn that has `look` for it: the names of its pieces.
pub(super) fn said_worn(project: &Project, look: &LookDef) -> Option<String> {
    let wears = whole(project, look)?.wears;
    Some(wears.map_or_else(|| "no pieces".to_owned(), |wears| listed(&wears)))
}

fn listed(wears: &[PieceKey]) -> String {
    let names: Vec<&str> = wears.iter().map(PieceKey::as_str).collect();
    names.join(", ")
}

/// The pieces of `look` that the body at `body` lacks, each with the group it hangs in on the body
/// the look is of.
pub(super) fn missing(
    project: &Project,
    look: &Value,
    body: &str,
) -> Vec<(PieceKey, Option<PieceGroupKey>)> {
    let asked = || {
        let look: LookDef = project.reader().from_json(look).ok()?;
        let of = project.read_id::<BodyDef>(look.body?)?;
        let on = project.read::<BodyDef>(body).ok()?;
        let lacks = |piece: &PieceKey| !on.pieces().any(|(_, known, _)| known == piece);
        let wears = look.wears.unwrap_or_default().into_iter();
        let lacked = wears.filter(lacks).map(|piece| {
            let group = of.pieces().find(|(_, known, _)| **known == piece);
            let group = group.map(|(group, ..)| group.clone());
            (piece, group)
        });
        Some(lacked.collect())
    };
    asked().unwrap_or_default()
}

/// The pieces of the body at `body` that can stand for one of `group`.
pub(super) fn standing_for(
    project: &Project,
    body: &str,
    group: Option<&PieceGroupKey>,
) -> Vec<PieceKey> {
    let Ok(body) = project.read::<BodyDef>(body) else {
        return Vec::new();
    };
    let pieces = body.pieces();
    let pieces = pieces.filter(|(of, ..)| group.is_none_or(|group| group == *of));
    pieces.map(|(_, key, _)| key.clone()).collect()
}

/// `look` on the body at `body`: `instead` says what is worn for each piece that body lacks, and
/// the colours of paints it hasn't are left out.
pub(super) fn fitted(
    project: &Project,
    look: &Value,
    body: &str,
    instead: impl Fn(&PieceKey) -> Option<PieceKey>,
) -> Result<Value, String> {
    let reader = project.reader();
    let mut look: LookDef = reader.from_json(look)?;
    let lacked = missing(project, &reader.to_json(&look)?, body);
    let on = project.read::<BodyDef>(body);
    let on = on.map_err(|_| format!("{} doesn't read", name_of_thing(project, body)))?;
    let mut wears: Vec<PieceKey> = Vec::new();
    for piece in look.wears.take().unwrap_or_default() {
        let lacks = lacked.iter().any(|(lacked, _)| *lacked == piece);
        let piece = if lacks { instead(&piece) } else { Some(piece) };
        wears.extend(piece.filter(|piece| !wears.contains(piece)));
    }
    look.wears = (!wears.is_empty()).then_some(wears);
    look.body = reader.id_of::<BodyDef>(body);
    let paints = &on.paints;
    look.colours.0.retain(|paint, _| paints.contains_key(paint));
    reader.to_json(&look)
}

/// The bodies that wear things, by their paths.
pub(super) fn wearers(project: &Project) -> Vec<String> {
    let bodies = project.reader().paths_of::<BodyDef>().to_vec();
    let wears = |path: &String| {
        let body = project.read::<BodyDef>(path);
        body.is_ok_and(|body| !body.slots.is_empty())
    };
    bodies.into_iter().filter(wears).collect()
}

/// The buttons that copy the look of the thing at `key`, of `table`, and paste another there.
pub(super) fn buttons(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let copies = controls::button(ui, "Copy").on_hover_text("Copy the whole look");
    let keys = [key.to_owned()];
    let pasted = paste_button(editor, ui, "Paste", table, &keys);
    shown::look_paste(
        ui.ctx(),
        ShownLookPaste {
            copy: copies.rect,
            paste: pasted.rect,
        },
    );
    if copies.clicked()
        && let Some(text) = copy(editor, key)
    {
        ui.ctx().copy_text(text);
    }
}

/// The button that pastes the look copied last on all the things of `table` at `keys`, where they
/// are such as have a look.
pub(crate) fn paste_on_all(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    keys: &[String],
) -> Option<egui::Rect> {
    let looks = look_field(table).is_some() || table == ItemDef::TABLE && are_worn(editor, keys);
    looks.then(|| paste_button(editor, ui, "Paste look", table, keys).rect)
}

fn are_worn(editor: &Editor, keys: &[String]) -> bool {
    let content = editor.project.as_ref().and_then(|p| p.content.as_ref());
    content.is_some_and(|content| {
        keys.iter().all(|key| {
            let item = content.by_path::<ItemDef>(key);
            let wear = item.and_then(|item| item.get(content).wear(content));
            matches!(wear, Some(Wear::Worn { .. }))
        })
    })
}

fn paste_button(
    editor: &mut Editor,
    ui: &mut Ui,
    called: &str,
    table: &str,
    keys: &[String],
) -> Response {
    let places = places(editor, table, keys);
    let mut picked = None;
    let button = match places.as_slice() {
        [] | [_] => {
            let button = controls::button_if(ui, !places.is_empty(), called);
            if button.clicked() {
                picked = places.into_iter().next().map(|(_, on)| on);
            }
            button
        }
        places => {
            let button = controls::dropdown(ui, called);
            egui::Popup::menu(&button).show(|ui| {
                for (words, on) in places {
                    if menu::entry(ui, words).clicked() {
                        picked = Some(on.clone());
                        ui.close();
                    }
                }
            });
            button
        }
    };
    if let Some(on) = picked {
        paste(editor, table, keys, &on);
    }
    button
}

/// The ways the look copied last can be pasted on the things of `table` at `keys`, each by what it
/// is called.
fn places(editor: &Editor, table: &str, keys: &[String]) -> Vec<(String, PastedOn)> {
    let (Some(Clipboard::Look(clip)), Some(project)) = (&editor.clipboard, &editor.project) else {
        return Vec::new();
    };
    if look_field(table).is_none() {
        let worn = wearers(project).into_iter();
        let worn = worn.map(|body| {
            let words = format!("As {} wears it", name_of_thing(project, &body));
            (words, PastedOn::WornBy(body))
        });
        return worn.collect();
    }
    let Ok(look) = project.reader().from_json::<LookDef>(&clip.look) else {
        return Vec::new();
    };
    let its = body_in(project, &look);
    let other = keys.iter().any(|key| {
        let own = own_body(project, key);
        own.is_some() && own != its
    });
    let mut places = vec![("With its body".to_owned(), PastedOn::ItsBody)];
    if other {
        let words = if keys.len() == 1 {
            "On the body it has"
        } else {
            "On the body each has"
        };
        places.push((words.to_owned(), PastedOn::TheOwnBody));
    }
    places
}
