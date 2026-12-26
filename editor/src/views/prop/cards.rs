//! The cards a prop's page begins with: what another program changed of its model, how the model is
//! set right, what draws each of its materials, and the outline nobody walks inside.

use std::collections::BTreeSet;

use engine::core::content::files::without_extension;
use engine::core::content::gltf::GltfInfo;
use engine::core::content::media::GltfInfos;
use engine::core::content::{ContentFile, locate};
use engine::field;
use engine::systems::area::prop::{MAX_PROP_MATERIALS, MAX_PROP_TRIANGLES, PropDef};
use ui::egui::Ui;
use ui::link::{self, LinkPress};
use ui::{chip, controls, face, menu, panel, theme, words};

use super::{OutlineAct, doubt, outline_act};
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx};
use crate::import::elsewhere;
use crate::moves::file_name;
use crate::names::title_of_file;
use crate::project::ContentEdit;
use crate::row_form;
use crate::schema;
use crate::tabs::file_title;
use crate::views::returned::{self, ThingModel, card, picked_model};

const OWN_LOOK: &str = "the model's own look";

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let model = super::model_file(key);
    if row.model.is_some() {
        returned::cards(editor, ui, &model, None);
    }
    model_card(editor, ui, key, row);
    if row.model.is_some() {
        materials_card(editor, ui, key, row);
    }
    outline_card(editor, ui, key, row);
}

/// The card of the model that the prop at `key` can't be without, and lacks.
pub(super) fn lacks_model(editor: &mut Editor, ui: &mut Ui, key: &str) {
    choose_model(editor, ui, key, ("needed: take one from a file", None));
}

fn choose_model(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (from, measured): (&str, Option<&GltfInfo>),
) {
    card(editor, ui, "Model", |editor, ui| {
        panel::subtitled(ui, "Model", from);
        if let Some(info) = measured {
            measures(ui, info);
        }
        if controls::button(ui, "Choose a model…").clicked() {
            browse(editor, key);
        }
    });
}

fn model_card(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let path = super::model_file(key);
    let whose = row.model.as_ref().map(|model| model.path().to_string());
    let content = (editor.project.as_ref()).and_then(|project| project.content.as_ref());
    let measured = content
        .zip(whose.as_ref())
        .and_then(|(content, whose)| content.built::<GltfInfos>().0.get(whose).cloned());
    if whose.as_ref() != Some(&path) {
        let from = whose.map_or("none: it is only what else it has".to_owned(), |whose| {
            format!(
                "from {}",
                title_of_file(without_extension(&whose).unwrap_or(&whose))
            )
        });
        choose_model(editor, ui, key, (&from, measured.as_ref()));
        return;
    }
    let geometry = super::geometry(editor, key);
    let glowing = editor.views.prop.views.view(key).glowing;
    let changed = returned::is_put_away(editor, &path);
    let mut act = None;
    let mut opened = None;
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
        if let Some(geometry) = &geometry {
            opened = pictures(editor, ui, &path, &geometry.pictures);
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
            let own = ThingModel {
                path: path.clone(),
                is: "Its model".to_owned(),
            };
            returned::edit_button(editor, ui, &[own]);
        });
    });
    if fitted.is_some()
        && let Some(fit) = fit
    {
        super::set_right(editor, key, fit);
    }
    match act {
        Some(ModelAct::Replace) => browse(editor, key),
        Some(ModelAct::ShowFile) => elsewhere::show_file(editor, &path),
        Some(ModelAct::ShowChanges) => editor.views.returned.open_again(&[path]),
        Some(ModelAct::Glow) => {
            let view = editor.views.prop.views.view_mut(key);
            view.glowing = !glowing;
        }
        None => {}
    }
    if let Some((path, press)) = opened {
        editor.follow(press, |editor| editor.open_media(&path));
    }
}

/// The pictures the model at `model` draws with, and how many other files each serves: the one
/// clicked, to open.
fn pictures(
    editor: &Editor,
    ui: &mut Ui,
    model: &str,
    drawn: &[String],
) -> Option<(String, LinkPress)> {
    let project = editor.project.as_ref().filter(|_| !drawn.is_empty())?;
    let mut opened = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(face::small(if drawn.len() == 1 {
            "Picture"
        } else {
            "Pictures"
        }));
        for picture in drawn {
            if let Some(press) = link::pressed(&controls::link(ui, file_name(picture))) {
                opened = Some((picture.clone(), press));
            }
            let others: BTreeSet<&str> = (project.usages.of_media(picture).iter())
                .map(|usage| usage.file.as_str())
                .filter(|file| *file != model)
                .collect();
            ui.label(face::small_faint(match others.len() {
                0 => "only here".to_owned(),
                1 => "also in 1 other file".to_owned(),
                many => format!("also in {many} other files"),
            }));
        }
    });
    opened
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

fn outline_card(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef) {
    let drawing = editor.views.prop.views.view(key).drawing.is_some();
    let fitted = super::walker(editor)
        .filter(|_| !row.footprint.is_none())
        .is_some_and(|tall| super::is_fitted(editor, key, &row.footprint, tall));
    let asks = !fitted && doubt::asks(editor, key, &row.footprint);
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
        if asks {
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
