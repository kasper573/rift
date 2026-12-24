//! The editor settings page: how the editor itself reads and draws.

use std::path::PathBuf;
use std::time::Duration;

use engine::core::render::video;

use ui::egui::{self, Ui};
use ui::float::Hinted;
use ui::{controls, face, form, menu, sheet};

use super::resize_text;
use crate::app::Editor;
use crate::import::programs::{self, KnownProgram};
use crate::keymap::EditorKey;
use crate::project::size_of;
use crate::rows;
use crate::user::TextSize;

const WIDTH: f32 = 620.0;
const GAP: f32 = 8.0;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    ui.scope(|ui| {
        ui.set_max_width(WIDTH);
        reading(editor, ui);
        ui.add_space(GAP);
        picture(editor, ui);
        ui.add_space(GAP);
        models(editor, ui);
    });
}

fn reading(editor: &mut Editor, ui: &mut Ui) {
    sheet::section(ui, "Reading");
    let mut still = editor.settings.less_motion;
    controls::form(ui, "reading", |ui| {
        ui.label("Text size");
        ui.horizontal(|ui| {
            let size = editor.settings.text_size;
            for (label, steps, key, may) in [
                ("Smaller", -1, EditorKey::Smaller, size > TextSize::SMALLEST),
                ("Larger", 1, EditorKey::Larger, size < TextSize::LARGEST),
            ] {
                if controls::keyed(ui, label, Some(&key.cap()), may).clicked() {
                    resize_text(editor, steps);
                }
            }
            ui.label(format!("{:.0} %", size.0 * 100.0));
        });
        ui.end_row();
        controls::toggle(ui, "Less motion", &mut still).hinted("Nothing flashes, slides or fades");
        ui.end_row();
    });
    if still != editor.settings.less_motion {
        editor.settings.less_motion = still;
        editor.save_settings();
    }
}

fn picture(editor: &mut Editor, ui: &mut Ui) {
    sheet::section(ui, "Picture");
    let mut video = editor.settings.video;
    video::controls(ui, &mut video);
    if video != editor.settings.video {
        editor.settings.video = video;
        editor.save_settings();
    }
}

/// What this computer holds for models: the programs found on it, and the versions kept of those
/// the games have.
#[derive(Clone)]
struct ModelsHere {
    programs: Result<Vec<KnownProgram>, String>,
    picked: Option<(PathBuf, String)>,
    kept: u64,
    looked: f64,
}

/// How long what was found on this computer is shown before it is looked for again.
const LOOKED_FOR: Duration = Duration::from_secs(2);

/// The 3D program models are edited in, and what is kept to repair them from.
fn models(editor: &mut Editor, ui: &mut Ui) {
    sheet::section(ui, "Models");
    let here = models_here(editor, ui);
    let mut picked = editor.settings.programs.model.clone();
    let mut cleared = false;
    controls::form(ui, "models", |ui| {
        ui.label("3D program");
        ui.vertical(|ui| program(ui, &here, &mut picked));
        ui.end_row();
        ui.label("Earlier versions");
        ui.horizontal(|ui| {
            ui.label(format!("{:.1} MB", here.kept as f64 / 1e6));
            cleared = controls::button_if(ui, here.kept > 0, "Clear")
                .on_hover_text(
                    "What another program saves over a model is then asked about, until the \
                     editor has kept that model again",
                )
                .clicked();
            ui.label(face::small_faint(
                "kept of each model, to repair from what another program loses",
            ));
        });
        ui.end_row();
    });
    let changed = picked != editor.settings.programs.model;
    if changed {
        editor.settings.programs.model = picked;
        editor.save_settings();
    }
    if cleared && let Err(error) = editor.user.forget_models() {
        editor.warn(format!("The earlier versions stay: {error}"));
    }
    if changed || cleared {
        ui.data_mut(|data| data.remove::<ModelsHere>(looked_id(ui)));
    }
}

fn program(ui: &mut Ui, here: &ModelsHere, picked: &mut Option<PathBuf>) {
    let found = match &here.programs {
        Ok(found) => found.as_slice(),
        Err(reason) => {
            form::error_line(ui, Some(reason));
            &[]
        }
    };
    let first = match found.first() {
        Some(first) => format!("{}, found on this computer", first.title),
        None => "None found on this computer".to_owned(),
    };
    let shown = match &here.picked {
        Some((file, title)) if Some(file) == picked.as_ref() => title.clone(),
        _ => first.clone(),
    };
    controls::combo("program for models")
        .named("3D program")
        .selected_text(shown)
        .width(260.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(picked, None, first);
            for program in found {
                let file = Some(program.file.clone());
                ui.selectable_value(picked, file, &program.title)
                    .on_hover_text(program.file.display().to_string());
            }
            if menu::entry(ui, "Choose a program…").clicked() {
                let dialog = rfd::FileDialog::new().set_title("The 3D program");
                let file = rows::picked_files(dialog).and_then(|files| files.into_iter().next());
                *picked = file.or(picked.take());
            }
        });
    match picked {
        Some(file) if !file.is_file() => {
            form::error_line(ui, Some("It isn't there any more, so nothing opens"));
        }
        Some(file) => {
            ui.label(face::small_faint(file.display().to_string()));
        }
        None if found.is_empty() => form::hint(
            ui,
            "Without one, a model's folder opens instead, to open the file from.",
        ),
        None => {}
    }
}

fn looked_id(ui: &Ui) -> egui::Id {
    ui.id().with("models on this computer")
}

fn models_here(editor: &Editor, ui: &Ui) -> ModelsHere {
    let now = ui.input(|input| input.time);
    let id = looked_id(ui);
    let known: Option<ModelsHere> = ui.data(|data| data.get_temp(id));
    if let Some(known) = known.filter(|known| now - known.looked < LOOKED_FOR.as_secs_f64()) {
        return known;
    }
    let picked = editor.settings.programs.model.clone();
    let here = ModelsHere {
        programs: programs::every_found(&editor.user),
        picked: picked.map(|file| (file.clone(), programs::title_of(&editor.user, &file))),
        kept: size_of(&editor.user.every_model_dir()),
        looked: now,
    };
    ui.data_mut(|data| data.insert_temp(id, here.clone()));
    here
}
