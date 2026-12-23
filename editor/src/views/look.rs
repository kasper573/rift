//! The model editor in the editor's views: a look edited option by option, each choice pictured on
//! the editor's own stage, and the look a file states, its own or a model preset's.

use bevy::prelude::*;
use engine::core::content::{Content, ContentFile, ContentScope, FolderReader, rescoped, table_of};
use engine::systems::actor::look::LookFraming;
use engine::systems::actor::model::ModelDef;
use engine::systems::actor::model_editor::{LookPictures, ModelEditor, ModelEditorCx};
use engine::systems::actor::part::ModelPartDef;
use engine::systems::actor::portrait::ActorPortraits;
use engine::systems::actor::preset::{LookSource, ModelPresetDef, PresetLook};
use engine::systems::actor::skeleton::SkeletonDef;
use engine::systems::actor::{Appearance, BodyMaterialDef};
use ui::egui::{self, Ui};
use ui::{controls, ends, face, form, menu, theme};

use super::ViewMap;
use crate::app::Editor;
use crate::project::Project;
use crate::project::files::{ProjectFiles, content_holding};
use crate::tabs::shown_path;

/// The model editors open, by the file each edits, and the pictures of their choices.
#[derive(Default)]
pub struct LookViews {
    editors: ViewMap<ModelEditor>,
    pictures: StagePictures,
    shown: Option<Shown>,
}

/// Edits `look`, a look of the loaded `content`, in the model editor of the file at `key`; says
/// whether it changed. A look that isn't `editable` is shown as it is.
pub(crate) fn edit(
    ui: &mut Ui,
    looks: &mut LookViews,
    content: &Content,
    key: &str,
    look: &mut Appearance,
    editable: bool,
) -> bool {
    let LookViews {
        editors, pictures, ..
    } = looks;
    let editor = editors.view_or_insert_with(key, || ModelEditor::new(look, None));
    let cx = ModelEditorCx {
        content,
        pictures,
        only: &[],
        randomize_key: None,
        randomize_pressed: false,
    };
    ui.add_enabled_ui(editable, |ui| editor.show(ui, cx, look))
        .inner
}

/// Edits the look a file at `key` states: a header naming the preset it wears or offering one,
/// over the model editor. Says whether `source` changed.
pub(crate) fn source(
    ui: &mut Ui,
    looks: &mut LookViews,
    project: &Project,
    reader: &FolderReader,
    key: &str,
    source: &mut LookSource,
) -> bool {
    let mut changed = false;
    let presets = reader.paths_of::<ModelPresetDef>();
    let preset_look = |path: &str| {
        project
            .read::<ModelPresetDef>(path)
            .ok()
            .map(|preset| preset.0.clone())
    };
    ui.horizontal(|ui| {
        if let LookSource::Preset(PresetLook { preset }) = source {
            let path = reader.path_of(*preset).unwrap_or_default().to_owned();
            ui.label(theme::muted("wears the preset").size(13.0));
            ui.label(face::mono(shown_path(&path)).size(13.0));
            if controls::button(ui, "Make own")
                .on_hover_text("Copy the preset's look into this file, to change it here")
                .clicked()
                && let Some(look) = preset_look(&path)
            {
                *source = LookSource::Own(look);
                changed = true;
            }
        }
        ends::show(
            ui,
            &mut (),
            |(), _| {},
            |(), ui| {
                menu::button(ui, "Start from preset…", |ui| {
                    for path in presets {
                        if menu::entry(ui, face::mono(shown_path(path)).size(12.5)).clicked()
                            && let Some(look) = preset_look(path)
                        {
                            *source = LookSource::Own(look);
                            changed = true;
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Fill the look from a preset, to change it here");
                menu::button(ui, "Use preset…", |ui| {
                    for path in presets {
                        if menu::entry(ui, face::mono(shown_path(path)).size(12.5)).clicked()
                            && let Some(preset) = reader.id_of::<ModelPresetDef>(path)
                        {
                            *source = LookSource::Preset(PresetLook { preset });
                            changed = true;
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Wear a preset's look, as the preset changes");
            },
        );
    });
    ui.add_space(6.0);
    let Some(content) = &project.content else {
        form::hint(ui, "The look shows once the game loads.");
        return changed;
    };
    let worn = match source {
        LookSource::Own(look) => Some(look.clone()),
        LookSource::Preset(PresetLook { preset }) => reader.path_of(*preset).and_then(preset_look),
    };
    let loaded = ContentScope::of(content);
    let shown = worn
        .ok_or_else(|| "its preset doesn't read".to_owned())
        .and_then(|look| rescoped(&look, reader.scope(), &loaded));
    let mut shown = match shown {
        Ok(shown) => shown,
        Err(error) => {
            form::hint(ui, &format!("The look shows once it reads: {error}"));
            return changed;
        }
    };
    let editable = matches!(source, LookSource::Own(_));
    if edit(ui, looks, content, key, &mut shown, editable)
        && editable
        && let Ok(look) = rescoped(&shown, &loaded, reader.scope())
    {
        *source = LookSource::Own(look);
        changed = true;
    }
    changed
}

/// Asks the stage for the pictures the model editors wanted, and keeps the ones taken. When a file
/// a picture is drawn from changes, the pictures are taken again, and the editors' looks are read
/// in the game as it loaded.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let Editor { project, views, .. } = editor;
    let Some((project, content)) = project
        .as_ref()
        .and_then(|project| Some((project, project.content.as_ref()?)))
    else {
        return;
    };
    let looks = &mut views.look;
    let now = Shown {
        generation: project.generation,
        files: project.files.clone(),
        scope: ContentScope::of(content),
    };
    match looks.shown.take() {
        Some(shown) if shown.generation == now.generation => looks.shown = Some(shown),
        Some(shown)
            if !project
                .files
                .changed_since(&shown.files)
                .iter()
                .any(|file| pictured(file)) =>
        {
            looks.shown = Some(now);
        }
        before => {
            if let Some(before) = before {
                looks.editors.retain(|editor| {
                    rescoped(editor.opened(), &before.scope, &now.scope)
                        .map(|opened| editor.reopen(&opened))
                        .is_ok()
                });
            }
            looks.shown = Some(now);
            looks.pictures = StagePictures::default();
            ActorPortraits::forget(world);
        }
    }
    let Some(mut portraits) = world.get_resource_mut::<ActorPortraits>() else {
        return;
    };
    let pictures = &mut looks.pictures;
    for (look, framing) in std::mem::take(&mut pictures.wanted) {
        portraits.ask_framed(&look, framing);
        if let Some(texture) = portraits.framed(&look, framing) {
            pictures.taken.push(((look, framing), texture));
        }
    }
}

/// The game the editors' looks and pictures are of: its files, and the ids it gave them.
struct Shown {
    generation: u64,
    files: ProjectFiles,
    scope: ContentScope,
}

/// Whether a picture of a look may be drawn from `file`: a skeleton, a model, a part, a material,
/// or media.
fn pictured(file: &str) -> bool {
    content_holding(file)
        .and_then(table_of)
        .is_none_or(|table| {
            [
                SkeletonDef::TABLE,
                ModelDef::TABLE,
                ModelPartDef::TABLE,
                BodyMaterialDef::TABLE,
            ]
            .contains(&table)
        })
}

/// The pictures the model editors asked for this frame, and those taken.
#[derive(Default)]
struct StagePictures {
    wanted: Vec<(Appearance, LookFraming)>,
    taken: Vec<((Appearance, LookFraming), egui::TextureId)>,
}

impl LookPictures for StagePictures {
    fn picture(&mut self, look: &Appearance, framing: LookFraming) -> Option<egui::TextureId> {
        let sitter = (look.clone(), framing);
        if let Some((_, texture)) = self.taken.iter().find(|(of, _)| *of == sitter) {
            return Some(*texture);
        }
        if !self.wanted.contains(&sitter) {
            self.wanted.push(sitter);
        }
        None
    }
}
