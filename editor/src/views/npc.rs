//! The NPC view: its page, which begins with its look, and beside it the NPC as it stands in the
//! world.

use engine::core::babble::Voice;
use engine::core::content::ContentFile;
use engine::field;
use engine::systems::npc::{NpcDef, NpcSkill};
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::egui::{Sense, Ui};
use ui::glyph::Mark;
use ui::input::InputField;
use ui::{controls, face, link, sheet};

use super::sound::SpokenLine;
use super::{letters, look};
use crate::app::Editor;
use crate::forms::{self, FormCx, ListEdit};
use crate::row_form;
use crate::tabs::EditorPage;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, NpcDef::TABLE, key);
    look::shown_beside::<NpcDef>(editor, ui, key, |editor, ui, npc| {
        spoken(editor, ui, key, npc.voice.as_ref());
    });
}

/// The basic attack of a creature, as its page tells it: the first of its skills that can be one.
struct BasicAttack {
    /// The skills that can be it, by their places.
    marked: Vec<usize>,
    /// The place and the file of the skill of the row asked about.
    index: usize,
    skill: String,
}

impl BasicAttack {
    /// What the row at `path` of the page has to do with it: nothing where it is no skill of a
    /// creature.
    fn of_row(cx: &FormCx, path: &str) -> Option<BasicAttack> {
        let skills = field!(NpcDef, skills);
        let index: usize = path.strip_prefix(skills)?.strip_prefix('/')?.parse().ok()?;
        if cx.row_table.as_deref() != Some(NpcDef::TABLE) {
            return None;
        }
        let laid = cx.project.laid_json(cx.row_key.as_deref()?)?;
        let rows = laid.pointer(skills)?.as_array()?;
        let named = |row: &Value| Some(row.pointer(field!(NpcSkill, skill))?.as_str()?.to_owned());
        let can_be = |row: &Value| {
            let skill = named(row).and_then(|skill| cx.project.read::<SkillDef>(&skill).ok());
            skill.is_some_and(|skill| skill.basic_attack)
        };
        let marked = rows.iter().enumerate().filter(|(_, row)| can_be(row));
        Some(BasicAttack {
            marked: marked.map(|(at, _)| at).collect(),
            index,
            skill: named(rows.get(index)?)?,
        })
    }

    fn is_it(&self) -> bool {
        self.marked.first() == Some(&self.index)
    }
}

/// What stands at the right of the line of the row at `path`: that the skill of it is the basic
/// attack of its creature.
pub(crate) fn note_of(cx: &FormCx, path: &str) -> Option<&'static str> {
    let attack = BasicAttack::of_row(cx, path)?;
    attack.is_it().then_some("Basic attack")
}

/// In the open row at `path` of a creature's skills, the dot that makes the skill its basic attack,
/// which moves the row above the others that can be it.
pub(crate) fn picks_basic_attack(ui: &mut Ui, cx: &mut FormCx, path: &str) -> Option<ListEdit> {
    let attack = BasicAttack::of_row(cx, path)?;
    let can_be = attack.marked.contains(&attack.index);
    let mut picked = false;
    ui.horizontal_wrapped(|ui| {
        let mut label = forms::label_column(ui, cx.room);
        let label = label.label(face::secondary("Is basic attack"));
        let named = can_be && label.interact(Sense::click()).clicked();
        let radio = ui.add_enabled_ui(can_be, |ui| {
            controls::radio(ui, "Is basic attack", attack.is_it())
        });
        picked = (named || radio.inner.clicked()) && !attack.is_it();
        if !can_be {
            let name = forms::name_in(cx.project, SkillDef::TABLE, &attack.skill);
            let said = format!("{name} can't be used as basic attack.");
            ui.label(face::small_faint(said));
        }
    });
    let first = *attack.marked.first()?;
    picked.then_some(ListEdit::Move(attack.index, first))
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
        ui::field::refusal(ui, &lacks);
    }
    if let Some(press) = link::pressed(&controls::faded(ui, "Open its letters")) {
        editor.follow(press, |editor| {
            editor.open_page(EditorPage::Letters { folder })
        });
    }
    ui.add_space(12.0);
}
