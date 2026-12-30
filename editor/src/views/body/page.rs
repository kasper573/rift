//! What a body's page draws of its own over its other fields: what it plays, its pieces and its
//! paints.

use engine::core::content::ContentFile;
use engine::systems::actor::body::BodyDef;
use ui::egui::{Rect, Ui};

use super::{files, paints, pieces, plays, swap};
use crate::app::Editor;
use crate::forms::{FormAction, FormCx, Standing, tell_shown};
use crate::row_form::{self, DrawsPart};

/// The fields of `body` the parts here draw, and the views beside the page. Pieces and paints are
/// parts to add until it has some.
pub(crate) fn apart(body: &BodyDef) -> Vec<&'static str> {
    let mut apart = vec!["hitbox", "plays", "stances", "marks", "swap"];
    if !body.wardrobe.is_empty() {
        apart.extend(["wardrobe", "wears"]);
    }
    if !body.paints.is_empty() {
        apart.push("paints");
    }
    apart
}

/// What the views here draw of the page of the body at `key`, each in the place of a field, as far
/// as the body stands: nothing where nothing of it reads, so its form says what it lacks.
pub(crate) fn parts(editor: &mut Editor, key: &str) -> Vec<(&'static str, DrawsPart)> {
    let Some(body) = editor.read_so_far::<BodyDef>(key) else {
        return Vec::new();
    };
    super::ensure_view(editor, key);
    let mut parts: Vec<(&str, DrawsPart)> = vec![
        ("swap", |editor, ui, key| {
            with_body(editor, ui, key, |editor, ui, body| {
                files::cards(editor, ui, body);
                swap::show(editor, ui, key, body);
            });
        }),
        ("plays", |editor, ui, key| {
            with_body(editor, ui, key, |editor, ui, body| {
                plays::show(editor, ui, key, body)
            });
        }),
    ];
    if !body.wardrobe.is_empty() {
        parts.push(("wears", |editor, ui, key| {
            with_body(editor, ui, key, |editor, ui, body| {
                pieces::show(editor, ui, key, body)
            });
        }));
    }
    if !body.paints.is_empty() {
        parts.push(("paints", |editor, ui, key| {
            with_body(editor, ui, key, |editor, ui, body| {
                paints::show(editor, ui, key, body)
            });
        }));
    }
    parts
}

fn with_body(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    draw: impl FnOnce(&mut Editor, &mut Ui, &BodyDef),
) {
    if let Some(body) = editor.read_so_far::<BodyDef>(key) {
        draw(editor, ui, &body);
    }
}

/// Draws with `add` in the form of the page of the body at `key`.
pub(super) fn with_page<R>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    add: impl FnOnce(&mut Ui, &mut FormCx) -> R,
) -> Option<R> {
    let shapes = editor.shapes;
    let root = shapes.shape_of(BodyDef::TABLE);
    let mut actions = Vec::new();
    let shown = {
        let Editor { project, form, .. } = &mut *editor;
        let project = project.as_ref()?;
        let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
            .editing(BodyDef::TABLE, Some(key))
            .page_of(key, ui.available_width());
        add(ui, &mut cx)
    };
    for action in actions {
        row_form::act(editor, action, BodyDef::TABLE, key);
    }
    Some(shown)
}

/// Has the body at `key` say nothing at `pointer`, so what it is based on shows there again.
pub(super) fn back_to_inherited(editor: &mut Editor, key: &str, pointer: &str) {
    let pointer = pointer.to_owned();
    row_form::act(
        editor,
        FormAction::BackToInherited { pointer },
        BodyDef::TABLE,
        key,
    );
}

/// Tells the landing and a probe of what stands at `pointer` of the body, drawn in `rect`.
pub(super) fn told(
    ui: &Ui,
    cx: &mut FormCx,
    (label, pointer): (&str, &str),
    stands: &Standing,
    value: String,
    rect: Rect,
) {
    tell_shown(ui, cx, (label, stands, pointer), Some(value), rect);
}

/// How the value at `pointer` stands, where the body `says` something there.
pub(super) fn standing(cx: &FormCx, pointer: &str, says: bool) -> Standing {
    match (&cx.laid, says) {
        (Some(laid), _) => laid.standing_at(pointer, says),
        (None, true) => Standing::Set { off: true },
        (None, false) => Standing::Empty,
    }
}
