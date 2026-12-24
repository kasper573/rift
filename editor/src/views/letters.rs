//! A set of letters, which voices speak with: a folder with a clip for each, and its page, a box for
//! each holding its clip or one proposed for it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use engine::core::babble::{LETTERS, Voice};
use engine::core::content::files::{NAME_RULE, valid_name};
use engine::core::content::{AssetKind, ClipFolder, ContentFile, parent_of};
use engine::field;
use engine::systems::npc::NpcDef;
use serde_json::Value;
use ui::egui::{self, Color32, Key, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::{controls, face, field, theme};

use super::sound::AskedClip;
use crate::app::Editor;
use crate::moves::free_path;
use crate::names::title_of_file;
use crate::naming;
use crate::project::files::folder_entry;
use crate::project::{ContentEdit, FileBytes, Project};
use crate::tabs::EditorPage;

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
    /// What was brought in for each set, by its folder.
    proposed: HashMap<String, BTreeMap<char, ProposedClip>>,
    marked: Option<char>,
}

impl LettersView {
    /// Has what was brought in for a set go where `moved` says its folder went.
    pub(crate) fn follow(&mut self, moved: impl Fn(&str) -> Option<String>) {
        let sets = std::mem::take(&mut self.proposed).into_iter();
        self.proposed = sets
            .map(|(folder, clips)| (moved(&folder).unwrap_or(folder), clips))
            .collect();
    }
}

/// The folder of every set of letters: each that a voice names, and each that holds nothing but
/// clips named by one letter.
pub(crate) fn sets(project: &Project) -> BTreeSet<String> {
    let index = project.files.index();
    let named = project.usages.media().map(|(path, _)| path);
    let named = named.filter(|path| index.folders.contains(*path));
    index.letters().chain(named).map(str::to_owned).collect()
}

/// Makes an empty set of letters called `name`, or after the thing at `key` where that is empty,
/// for the voice whose letters stand at `pointer` of that thing. Its page opens, with its name to
/// be typed where none was.
pub(crate) fn make(
    editor: &mut Editor,
    key: &str,
    pointer: &str,
    name: &str,
) -> Result<(), String> {
    let called = match name {
        "" => editor.name_of(key),
        name => name.to_owned(),
    };
    let mut laid = editor.fields_json(key).ok_or("the thing doesn't read")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let stem = crate::rows::name_from(&called);
    if !valid_name(&stem) {
        return Err(format!(
            "Letters can't go by that name: it takes {NAME_RULE}"
        ));
    }
    let folder = free_path(&project.files, &beside_other_letters(project), &stem, &[]);
    let (voice, field) = pointer.rsplit_once('/').unwrap_or(("", pointer));
    let voice = laid.pointer_mut(voice).and_then(Value::as_object_mut);
    let voice = voice.ok_or("it has no voice")?;
    voice.insert(field.to_owned(), Value::String(folder.clone()));
    let mut edit = ContentEdit::new(format!("New letters {}", title_of_file(&folder)));
    edit.write(folder_entry(&folder), FileBytes::from([]));
    edit.write_laid(project, key, &laid);
    editor.try_apply(edit)?;
    editor.open_page(EditorPage::Letters {
        folder: folder.clone(),
    });
    if name.is_empty() {
        naming::begin(editor, &folder);
    }
    Ok(())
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

/// The folder of the letters the creature at `key` speaks with, for one that has any.
pub(crate) fn spoken_by(editor: &Editor, key: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    if engine::core::content::table_of(key) != Some(NpcDef::TABLE) {
        return None;
    }
    let laid = project.laid_json(key)?;
    let letters = format!("{}{}", field!(NpcDef, voice), field!(Voice, letters));
    let named = laid.pointer(&letters).filter(|named| !named.is_null())?;
    let folder = project.reader().from_json::<ClipFolder>(named).ok()?;
    Some(folder.path().to_owned()).filter(|folder| !folder.is_empty())
}

/// Proposes the clips in the files `sources` for the letters of the set in `folder`.
pub(crate) fn take(editor: &mut Editor, folder: &str, sources: &[PathBuf]) {
    let mut brought = Vec::new();
    for source in sources {
        match read(source) {
            Ok(clip) => brought.push(clip),
            Err(why) => editor.warn(why),
        }
    }
    let held = clips_of(editor, folder);
    let view = &mut editor.views.letters;
    let proposed = view.proposed.entry(folder.to_owned()).or_default();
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

/// The clip of each letter the set in `folder` has one for.
fn clips_of(editor: &Editor, folder: &str) -> BTreeMap<char, String> {
    let Some(project) = &editor.project else {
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

/// What the set in `folder` still lacks, as whoever makes it is told.
pub(crate) fn lacks(editor: &Editor, folder: &str) -> Option<String> {
    let held = clips_of(editor, folder);
    let missing = LETTERS.chars().filter(|letter| !held.contains_key(letter));
    let missing: Vec<String> = missing.map(String::from).collect();
    let (all, them) = match missing.as_slice() {
        [] => return None,
        [one] => (one.clone(), "it"),
        [before @ .., last] => (format!("{} and {last}", before.join(", ")), "them"),
    };
    let all = if missing.len() == LETTERS.len() {
        "every letter, a to z".to_owned()
    } else {
        all
    };
    let starts = "The game doesn't start until it has";
    Some(format!("Needs a clip for {all}. {starts} {them}."))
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
/// The marks that take or refuse a clip offered for a letter, and what they stand on in the corner
/// of its box.
const ANSWER: f32 = 16.0;
const ANSWERS: Vec2 = Vec2::new(52.0, 26.0);

/// The page of the set in `folder`: its boxes, and what fills them.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, folder: &str) {
    let held = clips_of(editor, folder);
    let proposed = editor.views.letters.proposed.get(folder).cloned();
    let proposed = proposed.unwrap_or_default();
    let mut choose = false;
    let mut act = None;
    if let Some(lacks) = lacks(editor, folder) {
        field::refusal(ui, &lacks);
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        choose = controls::marked(ui, Mark::Folder, "Choose clips…").clicked();
        if !proposed.is_empty() {
            let all = format!("Accept all {}", proposed.len());
            if controls::marked_primary(ui, Mark::Check, all).clicked() {
                act = Some(BoxAct::Accept(proposed.keys().copied().collect()));
            }
        }
    });
    ui.label(face::small_faint(if proposed.is_empty() {
        "Each file goes to the letter its name says. Drag a clip to another box to move it."
            .to_owned()
    } else {
        format!(
            "{} came in. A box marked ? holds a proposal.",
            ui::words::counted(proposed.len(), "clip")
        )
    }));
    ui.add_space(4.0);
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
    if choose
        && let Some(sources) = crate::rows::picked_files(
            rfd::FileDialog::new()
                .set_title("The clips of the letters")
                .add_filter("sound", AssetKind::Audio.extensions()),
        )
    {
        take(editor, folder, &sources);
    }
    if let Some(act) = act {
        settle(editor, folder, &held, act);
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
                let band = Rect::from_min_size(rect.min + Vec2::splat(3.0), ANSWERS);
                painter.rect_filled(band, 3.0, theme::RAISED);
                let edge = egui::Stroke::new(1.0, theme::BORDER);
                painter.rect_stroke(band, 3.0, edge, egui::StrokeKind::Inside);
                let mut over = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(band)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                over.spacing_mut().item_spacing.x = 0.0;
                if glyph::button(&mut over, Mark::Check, ANSWER, theme::OK, "Accept").clicked() {
                    act = Some(BoxAct::Accept(vec![self.letter]));
                }
                if glyph::button(&mut over, Mark::Cross, ANSWER, theme::DANGER, "Refuse").clicked()
                {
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

fn settle(editor: &mut Editor, folder: &str, held: &BTreeMap<char, String>, act: BoxAct) {
    let proposed = editor
        .views
        .letters
        .proposed
        .entry(folder.to_owned())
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
                    accept(editor, folder, held, &[letter]);
                }
                Some(Err(why)) => editor.warn(why),
                None => {}
            }
        }
        BoxAct::Accept(letters) => accept(editor, folder, held, &letters),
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

/// Puts the clips proposed for `letters` into the set in `folder`.
fn accept(editor: &mut Editor, folder: &str, held: &BTreeMap<char, String>, letters: &[char]) {
    let set = title_of_file(folder);
    let proposed = editor.views.letters.proposed.get(folder);
    let taken: Vec<(char, ProposedClip)> = letters
        .iter()
        .filter_map(|letter| Some((*letter, proposed?.get(letter)?.clone())))
        .collect();
    let mut edit = ContentEdit::new(match taken.as_slice() {
        [(letter, _)] => format!("Give {set} the letter {letter}"),
        many => format!("Give {set} {} letters", many.len()),
    });
    for (letter, clip) in &taken {
        if let Some(known) = held.get(letter) {
            edit.remove(known.clone());
        }
        edit.write(
            format!("{folder}/{letter}.{}", clip.ext),
            clip.bytes.clone(),
        );
    }
    match editor.try_apply(edit) {
        Ok(()) => {
            let proposed = editor.views.letters.proposed.entry(folder.to_owned());
            let proposed = proposed.or_default();
            for (letter, _) in taken {
                proposed.remove(&letter);
            }
        }
        Err(why) => editor.warn(why),
    }
}

/// Where the sets of letters stand that the game has, and a first one goes.
fn beside_other_letters(project: &Project) -> String {
    match sets(project).first() {
        Some(folder) => parent_of(folder).to_owned(),
        None => "letters".to_owned(),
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
