//! The NPC view: the NPC as it stands in the world and its look in the model editor, beside the rest
//! of the NPC in its form.

use engine::core::babble::Voice;
use engine::core::content::ContentFile;
use engine::systems::npc::NpcDef;
use ui::egui::Ui;
use ui::glyph::Mark;
use ui::input::InputField;
use ui::{controls, field, sheet};

use super::sound::SpokenLine;
use super::{letters, look};
use crate::app::Editor;
use crate::row_form;
use crate::tabs::EditorPage;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, NpcDef::TABLE, key);
    look::beside::<NpcDef>(editor, ui, key, |editor, ui, npc| {
        spoken(editor, ui, key, npc.voice.as_ref());
    });
}

/// What the npc sounds like: a line it speaks, again with every change of its voice, and what the
/// letters it speaks with still lack.
fn spoken(editor: &mut Editor, ui: &mut Ui, key: &str, voice: Option<&Voice>) {
    let Some(folder) = letters::spoken_by(editor, key) else {
        return;
    };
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
                speaker: key.to_owned(),
                voice: voice.clone(),
                text: sound.line.clone(),
            });
        }
    }
    if let Some(lacks) = letters::lacks(editor, &folder) {
        field::refusal(ui, &lacks);
    }
    if controls::faded(ui, "Open its letters").clicked() {
        editor.open_page(EditorPage::Letters { folder });
    }
    ui.add_space(12.0);
}
