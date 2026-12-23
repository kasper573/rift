//! The cards a prop's page begins with: what another program changed of its model, how the model is
//! set right, what draws each of its materials, and the outline nobody walks inside.

use engine::core::content::files::without_extension;
use engine::core::content::gltf::{self, GltfInfo};
use engine::core::content::media::GltfInfos;
use engine::core::content::{ContentFile, locate};
use engine::field;
use engine::systems::area::prop::{MAX_PROP_MATERIALS, MAX_PROP_TRIANGLES, PropDef};
use ui::egui::{self, Ui};
use ui::glyph::Mark;
use ui::{chip, controls, face, menu, panel, theme, words};

use super::{OutlineAct, outline_act};
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx, PageHeading};
use crate::import::repair::ModelPart;
use crate::import::{programs, returning};
use crate::names::title_of_file;
use crate::project::ContentEdit;
use crate::row_form;
use crate::rows;
use crate::schema;
use crate::tabs::file_title;

const OWN_LOOK: &str = "the model's own look";

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let model = super::model_file(key);
    let unsigned = row.model.is_some() && saved_elsewhere(editor, ui, &model);
    model_card(editor, ui, key, row);
    if row.model.is_some() {
        materials_card(editor, ui, key, row);
    }
    outline_card(editor, ui, key, row, unsigned);
}

/// What is to be looked at of the file `model` after another program saved it: what changed, or
/// that nobody here knows. Whether it isn't taken in yet.
pub(crate) fn saved_elsewhere(editor: &mut Editor, ui: &mut Ui, model: &str) -> bool {
    let bytes = (editor.project.as_ref()).and_then(|project| project.files.get(model));
    let unsigned = bytes.is_some_and(|bytes| !gltf::is_signed(&bytes));
    if editor.views.prop.returned.contains_key(model) {
        what_changed(editor, ui, model);
    } else if unsigned {
        nobody_knows(editor, ui, model);
    }
    unsigned
}

fn card(editor: &mut Editor, ui: &mut Ui, title: &str, body: impl FnOnce(&mut Editor, &mut Ui)) {
    let shown = panel::tile_across(ui, false, |ui| body(editor, ui));
    editor.form.headings.push(PageHeading {
        title: title.to_owned(),
        rect: shown.response.rect,
    });
    ui.add_space(8.0);
}

/// The model another program saved, which no version kept on this computer can be compared with.
fn nobody_knows(editor: &mut Editor, ui: &mut Ui, model: &str) {
    card(
        editor,
        ui,
        "Another program saved this model",
        |editor, ui| {
            panel::title(ui, "Another program saved this model");
            ui.add(
                egui::Label::new(
                    "The game folder is new on this computer, so there is no earlier copy here to \
                 compare it with.",
                )
                .wrap(),
            );
            ui.add_space(4.0);
            let mut done = Ok(());
            ui.horizontal_wrapped(|ui| {
                let choose = controls::marked_primary(ui, Mark::FolderOpen, "Choose the old file…")
                    .on_hover_text("Compares the two and lists what changed.");
                if choose.clicked()
                    && let Some(old) = picked_model("The model as it was")
                {
                    done = returning::compare_with(editor, model, &old);
                }
                let take = controls::marked(ui, Mark::Check, "Take it as it is")
                    .on_hover_text("Keeps this model exactly.");
                if take.clicked() {
                    done = returning::take_as_it_is(editor, model);
                }
            });
            if let Err(reason) = done {
                editor.warn(reason);
            }
        },
    );
}

fn what_changed(editor: &mut Editor, ui: &mut Ui, model: &str) {
    let returned = &editor.views.prop.returned[model];
    if returned.put_away {
        return;
    }
    let lines: Vec<(ModelPart, String, bool)> = (returned.repaired.changes.iter())
        .map(|change| {
            let kept = returned.repaired.kept.contains(&change.part);
            (change.part.clone(), change.says.clone(), kept)
        })
        .collect();
    let mut put_away = false;
    let mut chosen = None;
    card(editor, ui, "What changed", |_, ui| {
        ui.horizontal(|ui| {
            panel::title(ui, "What changed");
            put_away = controls::remove(ui, "Put the list away").clicked();
        });
        if lines.is_empty() {
            ui.label(theme::muted("Nothing that shows"));
        }
        for (part, says, kept) in &lines {
            ui.horizontal_wrapped(|ui| {
                ui.label(says);
                let keep = chip::mode(ui, "Keep as it was", *kept);
                let take = chip::mode(ui, "Take the new one", !*kept);
                if keep.clicked() && !kept {
                    chosen = Some((part.clone(), true));
                }
                if take.clicked() && *kept {
                    chosen = Some((part.clone(), false));
                }
            });
        }
    });
    if put_away && let Some(returned) = editor.views.prop.returned.get_mut(model) {
        returned.put_away = true;
    }
    if let Some((part, as_it_was)) = chosen
        && let Err(reason) = returning::choose(editor, model, &part, as_it_was)
    {
        editor.warn(reason);
    }
}

fn model_card(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let path = super::model_file(key);
    let whose = row.model.as_ref().map(|model| model.path().to_string());
    let content = (editor.project.as_ref()).and_then(|project| project.content.as_ref());
    let measured = content
        .zip(whose.as_ref())
        .and_then(|(content, whose)| content.built::<GltfInfos>().0.get(whose).cloned());
    if whose.as_ref() != Some(&path) {
        card(editor, ui, "Model", |editor, ui| {
            let from = whose.map_or("none: it is only what else it has".to_owned(), |whose| {
                format!(
                    "from {}",
                    title_of_file(without_extension(&whose).unwrap_or(&whose))
                )
            });
            panel::subtitled(ui, "Model", &from);
            if let Some(info) = &measured {
                measures(ui, info);
            }
            if controls::button(ui, "Choose a model…").clicked() {
                browse(editor, key);
            }
        });
        return;
    }
    let geometry = super::geometry(editor, key);
    let glowing = editor.views.prop.views.view(key).glowing;
    let changed = (editor.views.prop.returned.get(&path)).is_some_and(|known| known.put_away);
    let mut act = None;
    let mut fit = geometry.as_ref().map(|geometry| geometry.fit);
    let mut fitted = FormChange::default();
    card(editor, ui, "Model", |editor, ui| {
        panel::header(ui, "Model", "", |ui| {
            for (label, of) in [
                ("Replace…", ModelAct::Replace),
                ("Show file", ModelAct::ShowFile),
            ] {
                if menu::entry(ui, label).clicked() {
                    act = Some(of);
                    ui.close();
                }
            }
            if changed && menu::entry(ui, "What changed").clicked() {
                act = Some(ModelAct::ShowChanges);
                ui.close();
            }
        });
        match measured {
            Some(info) => measures(ui, &info),
            None => {
                ui.label(theme::muted("measuring…"));
            }
        }
        ui.add_space(4.0);
        if let Some(fit) = &mut fit {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = editor;
            let Some(project) = project.as_ref() else {
                return;
            };
            let mut actions = Vec::new();
            let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
                .page_of(key, ui.available_width());
            fitted = forms::of_type(ui, &mut cx, fit, "/model");
        }
        ui.horizontal_wrapped(|ui| {
            if chip::mode(ui, "Make it glow", glowing)
                .on_hover_text("Click the pieces of the model that give off light, Esc to end.")
                .clicked()
            {
                act = Some(ModelAct::Glow);
            }
            if controls::button(ui, "Edit in your 3D program").clicked() {
                act = Some(ModelAct::Edit);
            }
        });
    });
    if fitted.is_some()
        && let Some(fit) = fit
    {
        super::set_right(editor, key, fit);
    }
    match act {
        Some(ModelAct::Replace) => browse(editor, key),
        Some(ModelAct::ShowFile) => show_file(editor, &path),
        Some(ModelAct::ShowChanges) => {
            if let Some(returned) = editor.views.prop.returned.get_mut(&path) {
                returned.put_away = false;
            }
        }
        Some(ModelAct::Glow) => {
            let view = editor.views.prop.views.view_mut(key);
            view.glowing = !glowing;
        }
        Some(ModelAct::Edit) => edit_elsewhere(editor, &path),
        None => {}
    }
}

/// How big the model `info` is of is, and how heavy.
fn measures(ui: &mut Ui, info: &GltfInfo) {
    let size = info.bounds.max - info.bounds.min;
    let said = format!(
        "{:.2} × {:.2} m, {:.2} m high · {}",
        size.x,
        size.z,
        size.y,
        words::counted(info.triangles, "triangle")
    );
    let heavy = info.triangles > MAX_PROP_TRIANGLES || info.materials.len() > MAX_PROP_MATERIALS;
    let ink = if heavy { theme::DANGER } else { theme::MUTED };
    ui.label(face::small(&said).color(ink));
}

enum ModelAct {
    Replace,
    ShowFile,
    ShowChanges,
    Glow,
    Edit,
}

/// Opens the model `path` in the 3D program of its user, or shows where it lies when none opens.
fn edit_elsewhere(editor: &mut Editor, path: &str) {
    let Some(project) = &mut editor.project else {
        return;
    };
    if let Err(refusal) = project.write_out() {
        editor.warn(format!("{}: {}", refusal.file, refusal.reason));
        return;
    }
    let file = project.root.join(path);
    let picked = editor.settings.programs.model.clone();
    match programs::open(&editor.user, picked.as_deref(), &file) {
        Ok(program) => editor.tell(format!(
            "Opening it in {program} · export it there and it is here"
        )),
        Err(reason) => {
            editor.warn(format!("{reason} · the model's folder is open instead"));
            show_file(editor, path);
        }
    }
}

fn show_file(editor: &Editor, path: &str) {
    if let Some(project) = &editor.project
        && let Some(folder) = project.root.join(path).parent()
    {
        // Whatever shows folders on this computer says itself why it can't.
        let _ = opener::open(folder);
    }
}

fn materials_card(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let Some(geometry) = super::geometry(editor, key) else {
        return;
    };
    let root = editor.shapes.shape_of(PropDef::TABLE);
    let Some(mut value) = editor.fields_json(key) else {
        return;
    };
    let pointer = field!(PropDef, materials);
    let name = pointer.trim_start_matches('/');
    let field = schema::property(root, name);
    let schema::SchemaKind::Map(values) = schema::kind(root, schema::non_null(root, field)) else {
        return;
    };
    let mut changed = FormChange::default();
    let mut actions = Vec::new();
    card(editor, ui, "Materials", |editor, ui| {
        panel::subtitled(ui, "Materials", "by the names in the model");
        ui.add_space(4.0);
        let Editor {
            project,
            form,
            shapes,
            ..
        } = editor;
        let Some(project) = project.as_ref() else {
            return;
        };
        let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
            .editing(PropDef::TABLE, Some(key))
            .page_of(key, ui.available_width());
        let held = value
            .pointer_mut(pointer)
            .and_then(serde_json::Value::as_object_mut)
            .map(std::mem::take);
        let mut held = held.unwrap_or_default();
        let gone = (row.materials.keys()).filter(|name| !geometry.materials.contains(name));
        for material in geometry.materials.iter().chain(gone) {
            let at = format!("{pointer}/{}", locate::escape(material));
            changed |= forms::entry_of(
                ui,
                &mut cx,
                values,
                (material, material),
                OWN_LOOK,
                &mut held,
                &at,
            );
            let same_name = row.materials.get(material).is_some_and(|drawn_by| {
                let reader = project.reader();
                let title = reader.path_of(*drawn_by).map(file_title);
                title.is_some_and(|title| title.eq_ignore_ascii_case(material))
            });
            if same_name {
                ui.label(face::small_faint("proposed, the names match"));
            }
        }
        if let Some(fields) = value.as_object_mut() {
            fields.insert(name.to_owned(), held.into());
        }
    });
    if let Some(label) = changed.label(&editor.name_of(key)) {
        let mut edit = ContentEdit::new(label);
        if let Some(project) = editor.project.as_ref() {
            edit.write_laid(project, key, &value);
            editor.apply(edit);
        }
    }
    for action in actions {
        row_form::act(editor, action, PropDef::TABLE, key);
    }
}

fn outline_card(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef, unknown: bool) {
    let drawing = editor.views.prop.views.view(key).drawing.is_some();
    let fitted = super::walker(editor)
        .filter(|_| !row.footprint.is_none())
        .is_some_and(|tall| super::is_fitted(editor, key, &row.footprint, tall));
    let mut act = None;
    card(editor, ui, "Outline", |editor, ui| {
        panel::subtitled(ui, "Outline", &super::footprint::describe(&row.footprint));
        ui.add_space(4.0);
        let shown = ui.horizontal_wrapped(|ui| {
            act = outline_act(ui, row, drawing, fitted);
        });
        let pointer = field!(PropDef, footprint);
        editor
            .form
            .landing
            .drawn(ui, key, pointer, shown.response.rect);
        if unknown && !row.footprint.is_none() {
            controls::notice(ui, "The outline may not fit this model any more");
        }
    });
    match act {
        Some(OutlineAct::Fit) => {
            super::fit_to_mesh(editor, key);
        }
        Some(OutlineAct::Draw) => {
            let view = editor.views.prop.views.view_mut(key);
            view.drawing = (!drawing).then(Vec::new);
        }
        Some(OutlineAct::None) => {
            super::shape(editor, key, Default::default());
        }
        None => {}
    }
}

fn picked_model(title: &str) -> Option<std::path::PathBuf> {
    let dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter("glTF binary", &["glb"]);
    rows::picked_files(dialog)?.into_iter().next()
}

fn browse(editor: &mut Editor, key: &str) {
    let Some(path) = picked_model("The new model") else {
        return;
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            super::replace_model(editor, key, bytes);
        }
        Err(error) => editor.warn(format!("{}: {error}", path.display())),
    }
}
