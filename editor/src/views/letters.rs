//! The letters a creature speaks with: a box for each, holding its clip or one proposed for it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use engine::core::babble::{LETTERS, Voice};
use engine::core::content::{AssetKind, AudioRef, ClipFolder, ContentFile, parent_of};
use engine::field;
use engine::systems::npc::NpcDef;
use serde_json::Value;
use ui::egui::{self, Color32, Key, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::input::InputField;
use ui::{controls, face, field, sheet, theme};

use super::sound::AskedClip;
use crate::app::Editor;
use crate::project::{ContentEdit, FileBytes};
use crate::tabs::file_title;

/// A clip brought in for a letter, in the game only once it is accepted.
#[derive(Clone)]
pub struct ProposedClip {
    /// The file it came as.
    pub name: String,
    ext: String,
    bytes: FileBytes,
}

#[derive(Default)]
pub struct LettersView {
    /// What was brought in for the letters of each creature.
    proposed: HashMap<String, BTreeMap<char, ProposedClip>>,
    /// The name typed for letters that have no folder yet.
    names: HashMap<String, String>,
    marked: Option<char>,
}

/// Which letter each of the clips called `names` is for: the one its name says, else the next one
/// of `free` in the order of the names. A clip no letter is left for goes without.
pub fn letters_of(names: &[String], free: &[char]) -> Vec<Option<char>> {
    let mut taken: Vec<char> = Vec::new();
    let mut found: Vec<Option<char>> = names
        .iter()
        .map(|name| {
            let letter = said_by(name).filter(|letter| !taken.contains(letter))?;
            taken.push(letter);
            Some(letter)
        })
        .collect();
    let mut left = free.iter().filter(|letter| !taken.contains(letter));
    let mut unnamed: Vec<usize> = (0..names.len())
        .filter(|&index| found[index].is_none())
        .collect();
    unnamed.sort_by_key(|&index| &names[index]);
    for index in unnamed {
        found[index] = left.next().copied();
    }
    found
}

/// The letter a file name is, or has set apart from everything else in it.
fn said_by(name: &str) -> Option<char> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut alone = stem
        .split(|letter: char| !letter.is_alphanumeric())
        .filter_map(|part| {
            let mut letters = part.chars();
            let first = letters.next()?.to_ascii_lowercase();
            (letters.next().is_none() && LETTERS.contains(first)).then_some(first)
        });
    let only = alone.next()?;
    alone.next().is_none().then_some(only)
}

/// The folder of the letters the creature at `key` speaks with, empty while it has a voice and no
/// letters: none for what has no voice.
pub(crate) fn spoken_by(editor: &Editor, key: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    if engine::core::content::table_of(key) != Some(NpcDef::TABLE) {
        return None;
    }
    let laid = project.laid_json(key)?;
    let letters = format!("{}{}", field!(NpcDef, voice), field!(Voice, letters));
    if let Some(named) = laid.pointer(&letters).filter(|named| !named.is_null()) {
        let folder = project.reader().from_json::<ClipFolder>(named).ok()?;
        return Some(folder.path().to_owned());
    }
    let own = project
        .files
        .json(&engine::core::content::fields_file(key))?;
    own.pointer(field!(NpcDef, voice)).map(|_| String::new())
}

/// Proposes the clips in the files `sources` for the letters of the creature at `key`.
pub(crate) fn take(editor: &mut Editor, key: &str, sources: &[PathBuf]) {
    let mut brought = Vec::new();
    for source in sources {
        match read(source) {
            Ok(clip) => brought.push(clip),
            Err(why) => editor.warn(why),
        }
    }
    let held = clips_of(editor, key);
    let view = &mut editor.views.letters;
    let proposed = view.proposed.entry(key.to_owned()).or_default();
    let free: Vec<char> = LETTERS
        .chars()
        .filter(|letter| !held.contains_key(letter) && !proposed.contains_key(letter))
        .collect();
    let names: Vec<String> = brought.iter().map(|clip| clip.name.clone()).collect();
    for (clip, letter) in brought.into_iter().zip(letters_of(&names, &free)) {
        if let Some(letter) = letter {
            proposed.insert(letter, clip);
        }
    }
}

fn read(source: &Path) -> Result<ProposedClip, String> {
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .filter(|ext| AssetKind::Audio.extensions().contains(&ext.as_str()))
        .ok_or_else(|| format!("{name}: a letter's clip is a FLAC or a WAV"))?;
    let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
    engine::core::content::sound::decode(&bytes).map_err(|error| format!("{name}: {error}"))?;
    Ok(ProposedClip {
        name: name.into_owned(),
        ext,
        bytes: FileBytes::from(bytes),
    })
}

/// The clip of each letter the creature at `key` has one for.
fn clips_of(editor: &Editor, key: &str) -> BTreeMap<char, String> {
    let folder = spoken_by(editor, key).filter(|folder| !folder.is_empty());
    let (Some(folder), Some(project)) = (folder, &editor.project) else {
        return BTreeMap::new();
    };
    let known = AssetKind::Audio.extensions().iter();
    known
        .flat_map(|ext| {
            LETTERS
                .chars()
                .map(move |letter| (letter, format!("{letter}.{ext}")))
        })
        .map(|(letter, file)| (letter, format!("{folder}/{file}")))
        .filter(|(_, file)| project.files.contains(file))
        .collect()
}

/// Something asked of the boxes.
enum BoxAct {
    Hear(char),
    Choose(char),
    Accept(Vec<char>),
    Refuse(char),
    Move { from: char, to: char },
    Empty(char),
}

/// The clip a box holds, dragged to another.
#[derive(Clone, Copy)]
struct CarriedLetter(char);

const BOX: Vec2 = Vec2::new(84.0, 84.0);

/// The boxes of the creature at `key`, and what fills them.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(folder) = spoken_by(editor, key) else {
        return;
    };
    let held = clips_of(editor, key);
    let proposed = editor.views.letters.proposed.get(key).cloned();
    let proposed = proposed.unwrap_or_default();
    let mut choose = false;
    let mut act = None;
    let called = match folder.rsplit('/').next() {
        Some(name) if !name.is_empty() => file_title(name).to_owned(),
        _ => "New".to_owned(),
    };
    sheet::section_with(ui, &format!("{called} · Letters"), |ui| {
        if !proposed.is_empty() {
            let all = format!("Accept all {}", proposed.len());
            if controls::marked_primary(ui, Mark::Check, all).clicked() {
                act = Some(BoxAct::Accept(proposed.keys().copied().collect()));
            }
        }
        choose = controls::marked(ui, Mark::Folder, "Choose clips…").clicked();
    });
    if folder.is_empty() {
        let name = editor.views.letters.names.entry(key.to_owned());
        let name = name.or_insert_with(|| file_title(key).to_owned());
        ui.horizontal(|ui| {
            ui.label("Letters named");
            InputField::new(name).width(160.0).show(ui);
        });
    }
    if !proposed.is_empty() {
        ui.label(face::small_faint(format!(
            "{} came in. A box marked ? holds a proposal.",
            ui::words::counted(proposed.len(), "clip")
        )));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for letter in LETTERS.chars() {
            let shown = LetterBox {
                letter,
                clip: held.get(&letter).map(String::as_str),
                proposed: proposed.get(&letter),
                marked: editor.views.letters.marked == Some(letter),
            };
            if let Some(asked) = shown.show(ui) {
                act = Some(asked);
            }
        }
    });
    let missing: Vec<String> = LETTERS
        .chars()
        .filter(|letter| !held.contains_key(letter))
        .map(String::from)
        .collect();
    if let [before @ .., last] = missing.as_slice() {
        let all = match before {
            [] => last.clone(),
            before => format!("{} and {last}", before.join(", ")),
        };
        field::refusal(ui, &format!("Needs a clip for {all}"));
    }
    if choose
        && let Some(sources) = crate::rows::picked_files(
            rfd::FileDialog::new()
                .set_title("The clips of the letters")
                .add_filter("sound", AssetKind::Audio.extensions()),
        )
    {
        take(editor, key, &sources);
    }
    if let Some(act) = act {
        settle(editor, key, &held, act);
    }
}

struct LetterBox<'a> {
    letter: char,
    clip: Option<&'a str>,
    proposed: Option<&'a ProposedClip>,
    marked: bool,
}

impl LetterBox<'_> {
    fn show(&self, ui: &mut Ui) -> Option<BoxAct> {
        let (rect, response) = ui.allocate_exact_size(BOX, Sense::click_and_drag());
        let holds = self.clip.is_some() || self.proposed.is_some();
        let said = match (self.proposed, self.clip) {
            (Some(proposed), _) => proposed.name.clone(),
            (None, Some(clip)) => clip.rsplit('/').next().unwrap_or(clip).to_owned(),
            (None, None) => "no clip".to_owned(),
        };
        response.widget_info(|| {
            let what = format!("{}: {said}", self.letter);
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, self.marked, what)
        });
        let painter = ui.painter_at(rect);
        let look = controls::SlotLook {
            hovered: response.hovered(),
            ..controls::SlotLook::default()
        };
        controls::slot_frame(&painter, rect, look);
        if self.marked {
            controls::focus_ring(&painter, rect.shrink(1.0), 3.0);
        }
        let mark = if holds { Mark::Play } else { Mark::Plus };
        let ink = if holds { theme::ACCENT } else { theme::MUTED };
        let place = Rect::from_center_size(rect.center() - Vec2::new(0.0, 14.0), Vec2::splat(20.0));
        mark.paint(&painter, place, ink);
        for (words, below, colour) in [
            (self.letter.to_string(), 14.0, theme::TEXT),
            (said, 30.0, theme::MUTED),
        ] {
            let font = face::TextRole::Small.font_id();
            let within = Rect::from_center_size(
                rect.center() + Vec2::new(0.0, below),
                Vec2::new(BOX.x - 8.0, 16.0),
            );
            let mut job = egui::text::LayoutJob::simple_singleline(words, font, colour);
            job.wrap = egui::text::TextWrapping::truncate_at_width(within.width());
            job.halign = egui::Align::Center;
            let galley = painter.layout_job(job);
            painter.galley(within.center_top(), galley, Color32::PLACEHOLDER);
        }
        let mut act = None;
        if self.proposed.is_some() {
            let badge = Rect::from_center_size(
                rect.right_top() + Vec2::new(-12.0, 12.0),
                Vec2::splat(14.0),
            );
            painter.circle_filled(badge.center(), 8.0, theme::ACCENT);
            let font = face::TextRole::Small.font_id();
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "?",
                font,
                theme::RAISED,
            );
            if ui.rect_contains_pointer(rect) {
                let corner =
                    Rect::from_min_size(rect.min + Vec2::splat(4.0), Vec2::new(44.0, 18.0));
                let mut over = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(corner)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if glyph::button(&mut over, Mark::Check, 12.0, theme::TEXT, "Accept").clicked() {
                    act = Some(BoxAct::Accept(vec![self.letter]));
                }
                if glyph::button(&mut over, Mark::Cross, 12.0, theme::TEXT, "Refuse").clicked() {
                    act = Some(BoxAct::Refuse(self.letter));
                }
            }
        }
        if holds {
            response.dnd_set_drag_payload(CarriedLetter(self.letter));
        }
        if let Some(carried) = response.dnd_release_payload::<CarriedLetter>()
            && carried.0 != self.letter
        {
            act = Some(BoxAct::Move {
                from: carried.0,
                to: self.letter,
            });
        }
        if response.clicked() && act.is_none() {
            act = Some(if holds {
                BoxAct::Hear(self.letter)
            } else {
                BoxAct::Choose(self.letter)
            });
        }
        let deletes =
            self.marked && response.has_focus() && ui.input(|i| i.key_pressed(Key::Delete));
        if deletes && holds {
            act = Some(BoxAct::Empty(self.letter));
        }
        act
    }
}

fn settle(editor: &mut Editor, key: &str, held: &BTreeMap<char, String>, act: BoxAct) {
    let proposed = editor
        .views
        .letters
        .proposed
        .entry(key.to_owned())
        .or_default();
    match act {
        BoxAct::Hear(letter) => {
            let clip = match proposed.get(&letter) {
                Some(proposed) => AskedClip::Brought(proposed.name.clone(), proposed.bytes.clone()),
                None => match held.get(&letter) {
                    Some(clip) => AskedClip::Held(clip.clone()),
                    None => return,
                },
            };
            editor.views.letters.marked = Some(letter);
            editor.views.sound.hear(clip);
        }
        BoxAct::Choose(letter) => {
            let picked = rfd::FileDialog::new()
                .set_title(format!("The clip of the letter {letter}"))
                .add_filter("sound", AssetKind::Audio.extensions())
                .pick_file();
            match picked.map(|source| read(&source)) {
                Some(Ok(clip)) => {
                    proposed.insert(letter, clip);
                    accept(editor, key, held, &[letter]);
                }
                Some(Err(why)) => editor.warn(why),
                None => {}
            }
        }
        BoxAct::Accept(letters) => accept(editor, key, held, &letters),
        BoxAct::Refuse(letter) => {
            proposed.remove(&letter);
        }
        BoxAct::Move { from, to } => {
            let carried = proposed.remove(&from);
            let there = proposed.remove(&to);
            if let Some(clip) = carried {
                proposed.insert(to, clip);
                if let Some(clip) = there {
                    proposed.insert(from, clip);
                }
                return;
            }
            swap(editor, held, from, to);
        }
        BoxAct::Empty(letter) => {
            if proposed.remove(&letter).is_none()
                && let Some(clip) = held.get(&letter)
            {
                let mut edit = ContentEdit::new(format!("Empty the letter {letter}"));
                edit.remove(clip.clone());
                editor.apply(edit);
            }
        }
    }
}

/// Puts the clips proposed for `letters` into the game, making their folder where there is none.
fn accept(editor: &mut Editor, key: &str, held: &BTreeMap<char, String>, letters: &[char]) {
    let Some(folder) = spoken_by(editor, key) else {
        return;
    };
    let called = editor.name_of(key);
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let proposed = editor.views.letters.proposed.get(key);
    let taken: Vec<(char, ProposedClip)> = letters
        .iter()
        .filter_map(|letter| Some((*letter, proposed?.get(letter)?.clone())))
        .collect();
    let mut edit = ContentEdit::new(match taken.as_slice() {
        [(letter, _)] => format!("Give {called} the letter {letter}"),
        many => format!("Give {called} {} letters", many.len()),
    });
    let place = if folder.is_empty() {
        let name = editor
            .views
            .letters
            .names
            .get(key)
            .cloned()
            .unwrap_or(called);
        let place = format!(
            "{}/{}",
            beside_other_letters(editor),
            crate::rows::name_from(&name)
        );
        if project
            .files
            .paths_under(&format!("{place}/"))
            .next()
            .is_some()
        {
            editor.warn(format!(
                "{place} is there already: give the letters another name"
            ));
            return;
        }
        place
    } else {
        folder.clone()
    };
    let mut clips = Vec::new();
    for (letter, clip) in &taken {
        if let Some(known) = held.get(letter) {
            edit.remove(known.clone());
        }
        let file = format!("{place}/{letter}.{}", clip.ext);
        clips.push(AudioRef::new(file.clone()));
        edit.write(file, clip.bytes.clone());
    }
    if folder.is_empty() {
        let (Some(mut laid), Ok(named)) = (
            editor.fields_json(key),
            project.reader().to_json(&ClipFolder::of(place, clips)),
        ) else {
            return;
        };
        let voice = laid.pointer_mut(field!(NpcDef, voice));
        let Some(Value::Object(voice)) = voice else {
            return;
        };
        voice.insert(field!(Voice, letters)[1..].to_owned(), named);
        edit.write_laid(project, key, &laid);
    }
    match editor.try_apply(edit) {
        Ok(()) => {
            let proposed = editor.views.letters.proposed.entry(key.to_owned());
            let proposed = proposed.or_default();
            for (letter, _) in taken {
                proposed.remove(&letter);
            }
        }
        Err(why) => editor.warn(why),
    }
}

/// Where the letters of the game's other creatures stand.
fn beside_other_letters(editor: &Editor) -> String {
    let creatures = editor
        .project
        .iter()
        .flat_map(|project| project.files.paths_of(NpcDef::TABLE));
    let folder = creatures
        .filter_map(|path| spoken_by(editor, &path))
        .find(|folder| !folder.is_empty());
    match folder {
        Some(folder) => parent_of(&folder).to_owned(),
        None => "sfx".to_owned(),
    }
}

/// Has each of two letters take the other's clip.
fn swap(editor: &mut Editor, held: &BTreeMap<char, String>, from: char, to: char) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let mut edit = ContentEdit::new(format!("Move the clip of {from} to {to}"));
    let both = [(from, to), (to, from)];
    let moved: Vec<(String, FileBytes)> = both
        .iter()
        .filter_map(|(from, to)| {
            let clip = held.get(from)?;
            let ext = clip.rsplit_once('.')?.1;
            let file = format!("{}/{to}.{ext}", parent_of(clip));
            Some((file, project.files.get(clip)?))
        })
        .collect();
    for (letter, _) in both {
        if let Some(clip) = held.get(&letter) {
            edit.remove(clip.clone());
        }
    }
    for (file, bytes) in moved {
        edit.write(file, bytes);
    }
    editor.apply(edit);
}
