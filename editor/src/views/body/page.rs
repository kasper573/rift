//! What a body's page draws of its own over its other fields: what it plays, its clothes and its
//! paints.

use engine::core::content::ContentFile;
use engine::systems::actor::body::BodyDef;
use ui::egui::{Rect, Ui, Vec2};
use ui::{face, sheet};

use super::{clothes, files, paints, plays, swap};
use crate::app::Editor;
use crate::forms::{FormAction, FormCx, PageHeading, Standing, tell_shown};
use crate::row_form;
use crate::views::sheet as import_sheet;

/// The fields of `body` the parts here draw, and the views beside the page. Clothes and paints are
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

/// Draws the parts of the page of the body at `key`: nothing where it can't be read whole, so its
/// form says what it lacks.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    if engine::systems::registry().default_of(key).is_some() {
        return;
    }
    let Some(Ok(body)) = editor.read::<BodyDef>(key) else {
        return;
    };
    super::ensure_view(editor, key);
    import_sheet::show(editor, ui, key);
    files::cards(editor, ui, &body);
    swap::show(editor, ui, key, &body);
    plays::show(editor, ui, key, &body);
    ui.add_space(8.0);
    clothes::show(editor, ui, key, &body);
    paints::show(editor, ui, key, &body);
}

/// The heading of a part of the page, which the page's legend leads to.
pub(super) fn heading(editor: &mut Editor, ui: &mut Ui, title: &str, about: &str) {
    let top = ui.cursor().min;
    sheet::section(ui, title);
    editor.form.headings.push(PageHeading {
        title: title.to_owned(),
        rect: Rect::from_min_size(top, Vec2::new(1.0, 1.0)),
    });
    if !about.is_empty() {
        ui.label(face::small_faint(about));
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
