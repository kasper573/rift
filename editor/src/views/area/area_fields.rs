//! The area's own fields, shown in the inspector while nothing is selected and no kind is
//! armed: its name, the weather it names and its light, and under More what else it states, the
//! ground it lies on and the terrains its paint lays.

use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::core::ground::Air;
use engine::systems::area::{AreaDef, MadeGround, Overlook, TerrainDef};
use engine::systems::area_instance::AreaInstanceRules;
use engine::systems::area_map::pictures::MapDetail;
use engine::systems::mount::MountsAllowed;
use engine::systems::region::AreaInside;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui::{self, Color32, Ui};
use ui::{form, paint, panel, sheet, theme};

use super::nodes::SceneBundle;
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx};
use crate::{picker, row_form};

pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view(view_key);
    let bundle = view.bundle.clone();
    if engine::core::content::table_of(&bundle) != Some(AreaDef::TABLE) {
        form::nothing_selected(
            ui,
            "Select nodes in the scene or on the stage, or arm a kind in the catalogue, to see \
             them here.",
        );
        return;
    }
    let Some(Ok(area)) = editor.read::<AreaDef>(&bundle) else {
        ui.label(theme::muted("This area doesn't load; Problems says why.").size(12.5));
        return;
    };
    let mut edited = (*area).clone();
    let mut actions = Vec::new();
    let mut changed = FormChange::default();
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
            form::kv(ui, "weather", |ui| {
                if picker::content(ui, &mut cx, &mut edited.weather, "/weather") {
                    changed = FormChange::at("/weather");
                }
            });
            form::kv(ui, "walks up to", |ui| {
                changed |= forms::of_type(ui, &mut cx, &mut edited.steepest_walk, "/steepest_walk");
            });
        });
        ui.add_space(8.0);
        sheet::section(ui, "Light");
        panel::tile_across(ui, false, |ui| {
            changed |= forms::of_type(ui, &mut cx, &mut edited.light, "/light");
        });
        ui.add_space(8.0);
        ui.collapsing("More", |ui| {
            panel::tile_across(ui, false, |ui| {
                let mut stated = Stated::of(&edited);
                let changing = forms::of_type(ui, &mut cx, &mut stated, "");
                if changing.is_some() {
                    stated.set(&mut edited);
                    changed |= changing;
                }
            });
            ui.add_space(8.0);
            sheet::section(ui, "Ground");
            panel::tile_across(ui, false, |ui| {
                changed |= forms::of_type(ui, &mut cx, &mut edited.relief, "/relief");
                form::hint(
                    ui,
                    "How low and how high the ground and its liquid may reach, which shaping \
                     never passes.",
                );
            });
            ui.add_space(8.0);
            sheet::section(ui, "Terrains");
            panel::tile_across(ui, false, |ui| {
                for (number, terrain) in &mut edited.terrains.0 {
                    let path = format!("/terrains/{number}");
                    let def = project
                        .reader()
                        .path_of(*terrain)
                        .and_then(|key| project.read::<TerrainDef>(key).ok());
                    form::kv(ui, if *number == 0 { "ground" } else { "" }, |ui| {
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
}

/// What an area states now and then: each field as the area has it, set and taken away by itself.
#[derive(JsonSchema, Serialize, Deserialize)]
struct Stated {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    air: Option<Air>,
    #[serde(default)]
    mounts: MountsAllowed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inside: Option<AreaInside>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private: Option<AreaInstanceRules>,
    map_detail: MapDetail,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overlook: Option<Overlook>,
    #[serde(default)]
    made: MadeGround,
}

impl Stated {
    fn of(area: &AreaDef) -> Stated {
        Stated {
            air: area.air,
            mounts: area.mounts.clone(),
            inside: area.inside.clone(),
            private: area.private.clone(),
            map_detail: area.map_detail,
            overlook: area.overlook.clone(),
            made: area.made.clone(),
        }
    }

    fn set(self, area: &mut AreaDef) {
        area.air = self.air;
        area.mounts = self.mounts;
        area.inside = self.inside;
        area.private = self.private;
        area.map_detail = self.map_detail;
        area.overlook = self.overlook;
        area.made = self.made;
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
    if def.blocks {
        paint::hatched(ui.painter(), rect, ui::ink::wash(theme::TEXT, 0.4), 8.0);
    }
}
