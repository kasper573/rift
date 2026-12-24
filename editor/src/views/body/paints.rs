//! *Paints*: the colours a body is painted in, the last of them on top, and the fields of the one
//! that is open.

use engine::core::content::ContentFile;
use engine::core::content::locate::escape;
use engine::core::math::Rgb;
use engine::systems::actor::body::{BodyDef, BodyPaint, ChosenByPlayers};
use engine::systems::actor::skeleton::TintName;
use ui::egui::{self, Color32, Sense, Ui, Vec2};
use ui::list_row::{self, ListRow, RowAct};
use ui::{controls, face};

use super::clothes::{edited, named};
use super::page::{heading, standing, told, with_page};
use crate::app::Editor;
use crate::forms::lists::{ListEdit, row_keys};
use crate::names::in_words;
use crate::project::ContentEdit;
use crate::shown::{self, ShownList, ShownListRow};

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, body: &BodyDef) {
    if body.paints.is_empty() {
        return;
    }
    heading(
        editor,
        ui,
        "Paints",
        "Each is laid over the ones before it.",
    );
    let open = editor.views.body.views.view(key).paint.clone();
    let list = ui.id().with(("paints of", key));
    let mut rows = Vec::new();
    let mut removed = None;
    let mut moved = None;
    let mut told_rows = Vec::new();
    let count = body.paints.len();
    let under = paints_under(editor, key);
    for (index, (paint, of)) in body.paints.iter().enumerate() {
        let called = if of.label.is_empty() {
            in_words(paint.as_str())
        } else {
            of.label.clone()
        };
        let row = ListRow {
            list,
            index,
            name: &called,
            ordered: index >= under && count - under > 1,
            copies: false,
            kept: None,
        };
        let shown = row.show(ui, |ui| {
            ui.horizontal(|ui| {
                let [r, g, b] = of.colour.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(34.0, 16.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, 2.0, Color32::from_rgb(r, g, b));
                if ui
                    .selectable_label(open.as_ref() == Some(paint), &called)
                    .clicked()
                {
                    let next = (open.as_ref() != Some(paint)).then(|| paint.clone());
                    editor.views.body.views.view_mut(key).paint = next;
                }
                if of.mask.is_none() {
                    ui.label(face::small_faint("no mask"));
                }
            });
        });
        let keyed = shown.keys.then(|| row_keys(ui, list, index, count));
        match keyed.flatten() {
            Some(ListEdit::Move(from, to)) => moved = Some((from, to)),
            Some(ListEdit::Remove(_)) => removed = Some(paint.clone()),
            Some(ListEdit::Below(_)) => {
                editor.views.body.views.view_mut(key).paint = Some(paint.clone());
            }
            Some(ListEdit::Copy(_)) | None => {}
        }
        if shown.act == Some(RowAct::Remove) {
            removed = Some(paint.clone());
        }
        told_rows.push(ShownListRow {
            pointer: format!("/paints/{}", escape(paint.as_str())),
            said: called.clone(),
            rect: shown.rect.intersect(ui.clip_rect()),
            open: Some(open.as_ref() == Some(paint)),
            marked: list_row::marked(ui, list) == Some(index),
            marks: shown.marks,
            step: None,
        });
        rows.push((index, shown.rect));
        if open.as_ref() == Some(paint) {
            fields(editor, ui, key, paint, of);
        }
    }
    with_page(editor, ui, key, |ui, cx| {
        for ((paint, of), (_, rect)) in body.paints.iter().zip(&rows) {
            let pointer = format!("/paints/{}", escape(paint.as_str()));
            let stands = standing(cx, &pointer, true);
            let [r, g, b] = of.colour.0;
            let said = format!("#{r:02x}{g:02x}{b:02x}");
            told(ui, cx, (paint.as_str(), &pointer), &stands, said, *rect);
        }
    });
    shown::list(
        ui.ctx(),
        ShownList {
            pointer: "/paints".to_owned(),
            heading: "Paints".to_owned(),
            rows: told_rows,
            add: None,
        },
    );
    if let Some((from, to)) = moved.or_else(|| controls::dropped_row(ui, list, &rows))
        && move_paint(editor, key, from, to)
    {
        list_row::focus(ui, list, to);
    }
    if let Some(paint) = removed {
        remove_paint(editor, key, &paint);
    }
    let taken = |name: &str| {
        let taken = body.paints.contains_key(&TintName::new(name));
        taken.then_some("It has a paint of that name.")
    };
    if let Some(name) = named(ui, "Paint", taken) {
        add_paint(editor, key, &name);
    }
    ui.add_space(8.0);
}

/// How many of the paints of the body at `key` are those of the body it is based on, which lie
/// under its own in the order they have there.
fn paints_under(editor: &Editor, key: &str) -> usize {
    let base = editor.reader().and_then(|reader| {
        let bodies = reader.scope().files_named(BodyDef::TABLE)?;
        Some(bodies.base_of(key)?.to_owned())
    });
    let base = base.and_then(|base| editor.read_so_far::<BodyDef>(&base));
    base.map_or(0, |base| base.paints.len())
}

/// Has the paint at `from` of the body at `key` laid as the one at `to` is.
pub fn move_paint(editor: &mut Editor, key: &str, from: usize, to: usize) -> bool {
    let under = paints_under(editor, key);
    if from.min(to) < under {
        editor
            .warn("The paints of the body it is based on lie under its own, in their order there");
        return false;
    }
    let edit = ContentEdit::new(format!("Order {}'s paints", editor.name_of(key)));
    editor.change(edit, key, |body: &mut BodyDef| {
        if from.max(to) < body.paints.len() {
            body.paints.move_index(from, to);
        }
        Ok(())
    })
}

/// Gives the body at `key` a paint called `name`, laid over the others.
pub fn add_paint(editor: &mut Editor, key: &str, name: &str) -> bool {
    let edit = ContentEdit::new(format!("Give {} a paint", editor.name_of(key)));
    let paint = TintName::new(name);
    let added = editor.change(edit, key, |body: &mut BodyDef| {
        let fresh = BodyPaint {
            label: String::new(),
            colour: PLAIN,
            metal: false,
            mask: None,
            swatches: Vec::new(),
        };
        body.paints.entry(paint.clone()).or_insert(fresh);
        Ok(())
    });
    if added && editor.views.body.views.contains(key) {
        editor.views.body.views.view_mut(key).paint = Some(paint);
    }
    added
}

/// Takes `paint` off the body at `key`, with what players choose of it.
pub fn remove_paint(editor: &mut Editor, key: &str, paint: &TintName) -> bool {
    let edit = ContentEdit::new(format!("Take a paint off {}", editor.name_of(key)));
    editor.change(edit, key, |body: &mut BodyDef| {
        body.paints.shift_remove(paint);
        body.players_choose
            .retain(|chosen| *chosen != ChosenByPlayers::Paint(paint.clone()));
        for group in body.wardrobe.values_mut() {
            for piece in group.pieces.values_mut() {
                piece.masks.remove(paint);
            }
        }
        Ok(())
    })
}

/// The colour a new paint lies in until one is chosen.
const PLAIN: Rgb = Rgb([128, 128, 128]);

fn fields(editor: &mut Editor, ui: &mut Ui, key: &str, paint: &TintName, held: &BodyPaint) {
    let at = format!("/paints/{}", escape(paint.as_str()));
    let changed = egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        edited(editor, ui, key, (&at, &["paints"]), held, &[])
    });
    if let Some(changed) = changed.inner {
        let edit = ContentEdit::new(format!("Change a paint of {}", editor.name_of(key)));
        editor.change(edit, key, |body: &mut BodyDef| {
            body.paints.insert(paint.clone(), changed);
            Ok(())
        });
    }
}
