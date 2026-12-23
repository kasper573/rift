//! The NPC view: the NPC's look in the model editor beside the NPC as it stands in the world, and
//! the rest of the NPC in its form.

use engine::core::babble::Voice;
use engine::core::content::ContentFile;
use engine::field;
use engine::systems::npc::NpcDef;
use serde_json::Value;
use ui::egui::{Pos2, Ui};
use ui::field::Beside;
use ui::glyph::Mark;
use ui::input::InputField;
use ui::{controls, panel, sheet};

use super::sound::SpokenLine;
use super::{letters, look};
use crate::app::Editor;
use crate::forms::{self, FormCx, Standing};
use crate::project::ContentEdit;
use crate::row_form;
use crate::schema;
use crate::tabs::file_title;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, NpcDef::TABLE, key);
    let (Some(npc), Some(reader)) = (
        super::read_beside::<NpcDef>(editor, ui, key),
        editor.reader(),
    ) else {
        return;
    };
    let mut npc = (*npc).clone();
    let mut changed = false;
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        row_form::preview::show(editor, ui, NpcDef::TABLE, key);
        ui.add_space(12.0);
        spoken(editor, ui, key, npc.voice.as_ref());
        let top = ui.cursor().min;
        sheet::section(ui, "Look");
        tell_look(editor, ui, key, top);
        let Editor { project, views, .. } = &mut *editor;
        let project = project.as_ref().expect("a project");
        changed = look::source(
            ui,
            &mut views.look,
            project,
            &reader,
            key,
            &mut npc.appearance,
        );
    });
    if changed {
        let label = format!("Edit the look of {}", file_title(key));
        editor.write_content_as(ContentEdit::new(label).merging(), key, &npc);
    }
}

/// Tells a probe of the look, which its page draws beside its fields.
fn tell_look(editor: &mut Editor, ui: &Ui, key: &str, top: Pos2) {
    let path = field!(NpcDef, appearance);
    let look = path.trim_start_matches('/');
    let shapes = editor.shapes;
    let root = shapes.shape_of(NpcDef::TABLE);
    let Editor { project, form, .. } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return;
    };
    let laid = project.laid_json(key);
    let held = laid.as_ref().and_then(|laid| laid.get(look));
    let held = held.unwrap_or(&Value::Null);
    let mut actions = Vec::new();
    let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
        .editing(NpcDef::TABLE, Some(key))
        .page_of(key, ui.available_width());
    let stands = forms::standing_of(&cx, look, held, path).unwrap_or(Standing::Set { off: false });
    let value = forms::worded(&cx, schema::property(root, look), held);
    let told = ("Look", &stands, path);
    forms::tell_field(ui, &mut cx, told, value, top, Beside::default());
}

/// What the npc sounds like: a line it speaks, again with every change of its voice, and the
/// letters it speaks with.
fn spoken(editor: &mut Editor, ui: &mut Ui, key: &str, voice: Option<&Voice>) {
    if letters::spoken_by(editor, key).is_none() {
        return;
    }
    if let Some(voice) = voice {
        sheet::section(ui, "Voice");
        let sound = &mut editor.views.sound;
        let mut speaks = false;
        ui.horizontal(|ui| {
            if sound.speaking() {
                sound.stop_speaking |= controls::marked(ui, Mark::Stop, "Stop").clicked();
            } else {
                speaks = controls::marked(ui, Mark::Play, "Speak a line").clicked();
            }
            InputField::new(&mut sound.line).show(ui);
        });
        let known = sound.voice_of.replace((key.to_owned(), voice.clone()));
        speaks |= known.is_some_and(|(of, was)| of == key && was != *voice);
        if speaks {
            sound.speak = Some(SpokenLine {
                voice: voice.clone(),
                text: sound.line.clone(),
            });
        }
    }
    letters::show(editor, ui, key);
    ui.add_space(12.0);
}
