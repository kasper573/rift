//! The words a body swaps in the names it takes from the one it is based on.

use engine::core::content::ContentFile;
use engine::systems::actor::body::BodyDef;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Id, Ui};
use ui::input::InputField;
use ui::{controls, face, form, input, list_row, menu, space};

use super::page::{standing, told, with_page};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::project::ContentEdit;

const WORD: f32 = 130.0;

/// Draws whose clips and pieces the body at `key` has and which words of their names it swaps:
/// nothing for one based on no other.
pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, body: &BodyDef) {
    let Some(base) = base_of(editor, key) else {
        return;
    };
    let base = editor.name_of(&base);
    let top = ui.cursor().min;
    let mut gone = None;
    if !body.swap.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Its clips and pieces are {base}'s with"));
            for (from, to) in &body.swap {
                ui.label(face::mono(format!("{from} → {to}")).size(13.0));
                if controls::remove(ui, &format!("Swap {from} no more")).clicked() {
                    gone = Some(from.clone());
                }
            }
        });
    }
    let added = adder(ui, body);
    let shown = ui.min_rect();
    with_page(editor, ui, key, |ui, cx| {
        let stands = standing(cx, "/swap", !body.swap.is_empty());
        let pairs = body.swap.iter().map(|(from, to)| format!("{from} → {to}"));
        let said = pairs.collect::<Vec<_>>().join(", ");
        let rect = egui::Rect::from_min_max(top, egui::pos2(shown.max.x, ui.cursor().min.y));
        told(
            ui,
            cx,
            ("Swap words in names", "/swap"),
            &stands,
            said,
            rect,
        );
    });
    if let Some(from) = gone {
        set_swap(editor, key, &from, None);
    }
    if let Some((from, to)) = added {
        set_swap(editor, key, &from, Some(&to));
    }
    space::group(ui);
}

/// Has the body at `key` read `from` as `to` in every name it takes from its base, or as it is.
pub fn set_swap(editor: &mut Editor, key: &str, from: &str, to: Option<&str>) -> bool {
    let edit = ContentEdit::new(format!("Swap words in {}'s names", editor.name_of(key)));
    editor.change(edit, key, |body: &mut BodyDef| {
        match to {
            Some(to) => body.swap.insert(from.to_owned(), to.to_owned()),
            None => body.swap.remove(from),
        };
        Ok(())
    })
}

fn base_of(editor: &Editor, key: &str) -> Option<String> {
    let reader = editor.reader()?;
    let bodies = reader.scope().files_named(BodyDef::TABLE)?;
    bodies.base_of(key).map(str::to_owned)
}

/// The button that has one more word swapped, and the pair typed under it.
fn adder(ui: &mut Ui, body: &BodyDef) -> Option<(String, String)> {
    let adder = list_row::adder(ui, true, "Swap words in names");
    let (from_id, to_id) = (adder.id.with("from"), adder.id.with("to"));
    let popup = egui::Popup::menu(&adder)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let afresh = menu::opened_afresh(ui, from_id);
            if afresh {
                clear_draft(ui, from_id);
                clear_draft(ui, to_id);
            }
            let (from, to) = ui
                .horizontal(|ui| {
                    let from = word(ui, from_id, "In its names", afresh);
                    ui.label("→");
                    (from, word(ui, to_id, "Here", false))
                })
                .inner;
            let taken = body.swap.contains_key(&from);
            if taken {
                form::hint(ui, "It swaps that word already.");
            }
            let ready = !from.is_empty() && !to.is_empty() && !taken;
            let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
            if (controls::button_if(ui, ready, "Swap").clicked() || confirmed) && ready {
                ui.close();
                return Some((from, to));
            }
            None
        });
    popup.and_then(|popup| popup.inner)
}

fn word(ui: &mut Ui, id: Id, hint: &str, first: bool) -> String {
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let field = InputField::new(&mut typed).hint(hint).width(WORD);
    let field = menu::typed_in(ui, |ui| field.show(ui));
    if field.changed() {
        set_draft(ui, id, &typed);
    }
    if first {
        input::default_focus(ui, &field);
    }
    typed.trim().to_owned()
}
