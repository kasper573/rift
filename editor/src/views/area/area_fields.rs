//! The area's own fields, shown in the inspector while nothing is selected and no kind is
//! armed: its name, the climate and the lighting it names, the land it is raised from, and
//! under More the ground it lies on and the terrains its paint lays.

use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::systems::area::landform::{AreaLand, LandDef};
use engine::systems::area::{AreaDef, TerrainDef, Walk};
use engine::systems::region::naming::LandNamesDef;
use ui::egui::{self, Color32, Ui};
use ui::{controls, form, paint, panel, sheet, theme};

use super::land::LandWorkKind;
use super::nodes::SceneBundle;
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx};
use crate::{picker, row_form};

pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view(view_key);
    let bundle = view.bundle.clone();
    let working = view
        .land_work
        .as_ref()
        .map(|work| (work.kind, work.began.elapsed().as_secs_f32()));
    if engine::core::content::table_of(&bundle) != Some(AreaDef::TABLE) {
        form::nothing_selected(
            ui,
            "Select nodes in the scene or on the stage, or arm a kind in the catalogue, to see \
             them here.",
        );
        return;
    }
    let Some(Ok(area)) = editor.read::<AreaDef>(&bundle) else {
        ui.label(theme::muted("This area doesn't load; Output says why.").size(12.5));
        return;
    };
    let took = editor.settings.raises_took.get(&bundle).copied();
    let mut edited = (*area).clone();
    let mut actions = Vec::new();
    let mut changed = FormChange::default();
    let (mut raise, mut name, mut cancel) = (false, false, false);
    {
        let Editor {
            project,
            form,
            shapes,
            ..
        } = editor;
        let Some(project) = project.as_ref() else {
            return;
        };
        let mut cx = FormCx::schemaless(project, shapes, form, &mut actions)
            .editing(AreaDef::TABLE, Some(&bundle));
        sheet::section(ui, "The area");
        panel::tile_across(ui, false, |ui| {
            form::kv(ui, "name", |ui| {
                changed |= forms::of_type(ui, &mut cx, &mut edited.name, "/name");
            });
            form::kv(ui, "climate", |ui| {
                if picker::content(ui, &mut cx, &mut edited.climate, "/climate") {
                    changed = FormChange::at("/climate");
                }
            });
            form::kv(ui, "lighting", |ui| {
                if picker::content(ui, &mut cx, &mut edited.lighting, "/lighting") {
                    changed = FormChange::at("/lighting");
                }
            });
            form::kv(ui, "walks up to", |ui| {
                changed |= forms::of_type(ui, &mut cx, &mut edited.max_slope, "/max_slope");
            });
            match &mut edited.land {
                Some(AreaLand { recipe, seed }) => {
                    form::kv(ui, "land", |ui| {
                        if picker::content(ui, &mut cx, recipe, "/land/recipe") {
                            changed = FormChange::at("/land/recipe");
                        }
                    });
                    form::kv(ui, "seed", |ui| {
                        changed |= forms::of_type(ui, &mut cx, seed, "/land/seed");
                        if controls::button(ui, "Roll")
                            .on_hover_text("draws another seed: another land of the same recipe")
                            .clicked()
                        {
                            *seed = RandomState::new().hash_one(*seed) as u32;
                            changed = FormChange::at("/land/seed");
                        }
                    });
                    match working {
                        Some((kind, elapsed)) => {
                            ui.horizontal(|ui| {
                                ui.label(theme::muted(work_said(kind, elapsed, took)));
                                cancel = controls::button(ui, "Cancel").clicked();
                            });
                        }
                        None => {
                            ui.horizontal(|ui| {
                                raise = controls::button(ui, "Raise the land").clicked();
                                if let Some(took) = took {
                                    ui.label(
                                        theme::muted(format!("about {} s", took.ceil())).size(12.5),
                                    );
                                }
                            });
                            form::hint(
                                ui,
                                "Raising lays the ground, its liquids and its life anew from the \
                                 recipe and the seed, as one step to undo.",
                            );
                        }
                    }
                }
                None => form::hint(
                    ui,
                    &format!(
                        "No land recipe is named: arm a {} on the Land shelf and click the stage \
                         to raise the land it makes.",
                        LandDef::TABLE
                    ),
                ),
            }
            match &mut edited.names {
                Some(names) => {
                    form::kv(ui, "land names", |ui| {
                        if picker::content(ui, &mut cx, names, "/names") {
                            changed = FormChange::at("/names");
                        }
                    });
                    if working.is_none() {
                        name = controls::button(ui, "Name the land").clicked();
                        form::hint(
                            ui,
                            "Naming draws the regions the file lays out from the land as it \
                             lies now, in place of those drawn before, as one step to undo. A \
                             region moved out of their folder is yours, and is left as it is.",
                        );
                    }
                }
                None => form::hint(
                    ui,
                    &format!(
                        "No land names are named: arm a {} on the Places shelf and click the \
                         stage to draw the regions it lays out.",
                        LandNamesDef::TABLE
                    ),
                ),
            }
        });
        ui.add_space(8.0);
        ui.collapsing("More", |ui| {
            sheet::section(ui, "Ground");
            panel::tile_across(ui, false, |ui| {
                changed |= forms::of_type(ui, &mut cx, &mut edited.relief, "/relief");
                form::hint(
                    ui,
                    "How low and how high the ground and its liquid may reach, which shaping \
                     never passes, and how rugged the land is made where nothing shaped it.",
                );
            });
            ui.add_space(8.0);
            sheet::section(ui, "Terrains");
            panel::tile_across(ui, false, |ui| {
                for (index, terrain) in edited.terrains.iter_mut().enumerate() {
                    let path = format!("/terrains/{index}");
                    let def = project
                        .reader()
                        .path_of(*terrain)
                        .and_then(|key| project.read::<TerrainDef>(key).ok());
                    form::kv(ui, if index == 0 { "ground" } else { "" }, |ui| {
                        swatch(ui, def.as_deref());
                        if picker::content(ui, &mut cx, terrain, &path) {
                            changed = FormChange::at(&path);
                        }
                        if let Some(silt) = def
                            .as_deref()
                            .map(|def| def.silt)
                            .filter(|&silt| silt > 0.0)
                        {
                            ui::chip::plain(ui, format!("silts {silt}")).on_hover_text(
                                "how much of itself this terrain gives the liquid over it",
                            );
                        }
                    });
                }
            });
            form::hint(
                ui,
                "The first terrain lies wherever nothing is painted. A terrain joins the list \
                 the first time it is painted; picking another file here lays it wherever this \
                 one lies.",
            );
        });
    }
    for action in actions {
        row_form::act(editor, action, AreaDef::TABLE, &bundle);
    }
    if let Some(label) = changed.label(&bundle) {
        editor.write_fields(&label, &bundle, SceneBundle::Area(Arc::new(edited)));
    }
    if cancel && let Some(work) = &editor.views.area.view(view_key).land_work {
        work.cancel();
    }
    if raise {
        super::land::raise_view(editor, view_key);
    }
    if name {
        super::land::name_view(editor, view_key);
    }
}

/// How far work on the land has come, a raise against how long the last one of the area took.
fn work_said(kind: LandWorkKind, elapsed: f32, took: Option<f32>) -> String {
    match took {
        Some(took) if kind == LandWorkKind::Raise && took > elapsed => format!(
            "{} · {} s of about {} s",
            kind.says(),
            elapsed.floor(),
            took.ceil()
        ),
        _ => format!("{} · {} s", kind.says(), elapsed.floor()),
    }
}

/// The colour a terrain is painted in on the map, hatched where nobody walks on it.
fn swatch(ui: &mut Ui, def: Option<&TerrainDef>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 14.0), egui::Sense::hover());
    let Some(def) = def else {
        ui.painter().rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.0, theme::MUTED),
            egui::StrokeKind::Inside,
        );
        return;
    };
    let [r, g, b, _] = def.color.0.to_be_bytes();
    ui.painter()
        .rect_filled(rect, 3.0, Color32::from_rgb(r, g, b));
    if def.walk == Walk::Blocks {
        paint::hatched(ui.painter(), rect, ui::ink::wash(theme::TEXT, 0.4), 8.0);
    }
}
