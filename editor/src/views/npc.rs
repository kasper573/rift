//! The NPC view: the NPC as it stands in the world and its look in the model editor, beside the rest
//! of the NPC in its form.

use engine::core::babble::Voice;
use engine::core::content::ContentFile;
use engine::systems::npc::NpcDef;
use ui::egui::Ui;
use ui::glyph::Mark;
use ui::input::InputField;
use ui::{controls, sheet};

use super::sound::SpokenLine;
use super::{letters, look};
use crate::app::Editor;
use crate::row_form;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, NpcDef::TABLE, key);
    look::beside::<NpcDef>(editor, ui, key, |editor, ui, npc| {
        spoken(editor, ui, key, npc.voice.as_ref());
    });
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
