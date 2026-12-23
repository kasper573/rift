//! The fields of a scene's or a script's module a variable can fill: a chip where one does, and the
//! menu that makes one, uses one or goes back to a fixed value.

use std::collections::HashMap;

use engine::core::script::VariableType;
use ui::controls::{self, Pill};
use ui::egui::{self, Ui};
use ui::{menu, theme};

use super::FormCx;

#[derive(Default)]
pub struct FormHoles {
    pub fields: HashMap<String, FieldHole>,
    pub variables: Vec<(String, VariableType)>,
    pub requests: Vec<HoleRequest>,
}

#[derive(Clone)]
pub enum FieldHole {
    Filled(String),
    Open(VariableType),
}

pub enum HoleRequest {
    Make { field: String, kind: VariableType },
    Use { field: String, name: String },
    Fix { field: String, name: String },
}

/// What `field` holds in place of a value, when a variable may fill it.
pub(super) fn hole_at(cx: &FormCx, path: &str) -> Option<FieldHole> {
    cx.holes.as_ref()?.fields.get(path).cloned()
}

pub(super) fn variable_chip(ui: &mut Ui, name: &str) -> egui::Response {
    controls::pressable(ui, |ui| {
        controls::pill(ui, &format!("◇ {name}"), Pill::Tyrian)
    })
    .response
}

pub(super) fn hole_chip(ui: &mut Ui, cx: &mut FormCx, path: &str, name: &str) {
    let kind = cx
        .holes
        .as_ref()
        .and_then(|holes| holes.variables.iter().find(|(n, _)| n == name))
        .map(|(_, kind)| *kind);
    ui.horizontal(|ui| {
        let chip = variable_chip(ui, name)
            .on_hover_text("Filled by the variable at each placement; click to change");
        ui.label(theme::muted(kind.map_or("", VariableType::name)).size(12.5));
        egui::Popup::from_toggle_button_response(&chip)
            .id(ui.id().with(("hole", path)))
            .show(|ui| {
                let fitting: Vec<String> = cx
                    .holes
                    .as_ref()
                    .map(|holes| {
                        holes
                            .variables
                            .iter()
                            .filter(|(other, k)| other != name && Some(*k) == kind)
                            .map(|(other, _)| other.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                for other in fitting {
                    if menu::entry(ui, format!("Use variable {other}")).clicked() {
                        request(
                            cx,
                            HoleRequest::Use {
                                field: path.to_owned(),
                                name: other,
                            },
                        );
                        ui.close();
                    }
                }
                if menu::entry(ui, "Use a fixed value")
                    .on_hover_text("The same for every placement")
                    .clicked()
                {
                    request(
                        cx,
                        HoleRequest::Fix {
                            field: path.to_owned(),
                            name: name.to_owned(),
                        },
                    );
                    ui.close();
                }
            });
    });
}

pub(super) fn hole_menu(ui: &mut Ui, cx: &mut FormCx, path: &str, kind: VariableType) {
    let button = ui
        .add(egui::Button::new(theme::muted("◇")).frame(false))
        .on_hover_text("Make this field a variable, or fill it from one");
    egui::Popup::from_toggle_button_response(&button)
        .id(ui.id().with(("hole", path)))
        .width(260.0)
        .show(|ui| {
            ui.label(
                theme::faint(format!("{} · {}", field_name(path), kind.name()))
                    .monospace()
                    .size(11.5),
            );
            if menu::entry(ui, "Make variable")
                .on_hover_text(
                    "A new one of this type, without a default; every placement keeps its value",
                )
                .clicked()
            {
                request(
                    cx,
                    HoleRequest::Make {
                        field: path.to_owned(),
                        kind,
                    },
                );
                ui.close();
            }
            let fitting: Vec<String> = cx
                .holes
                .as_ref()
                .map(|holes| {
                    holes
                        .variables
                        .iter()
                        .filter(|(_, k)| *k == kind)
                        .map(|(name, _)| name.clone())
                        .collect()
                })
                .unwrap_or_default();
            if fitting.is_empty() {
                ui.add_enabled_ui(false, |ui| {
                    let _ = menu::entry(
                        ui,
                        format!("Use variable · no {} variable yet", kind.name()),
                    );
                });
            }
            for name in fitting {
                if menu::entry(ui, format!("Use variable {name}")).clicked() {
                    request(
                        cx,
                        HoleRequest::Use {
                            field: path.to_owned(),
                            name,
                        },
                    );
                    ui.close();
                }
            }
        });
}

fn request(cx: &mut FormCx, request: HoleRequest) {
    if let Some(holes) = cx.holes.as_mut() {
        holes.requests.push(request);
    }
}

fn field_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
