//! What was done to the game, step by step, under the arrow beside undo: a press on a step goes
//! back to it, or on to it again.

use std::time::SystemTime;

use engine::core::content::MODULES;
use engine::core::time::UnixMillis;
use serde_json::Value;
use ui::controls;
use ui::egui::{self, Ui};
use ui::face;
use ui::glyph::Mark;
use ui::sheet;
use ui::theme;
use ui::words;

use crate::app::Editor;
use crate::project::FileBytes;
use crate::project::files::content_of;
use crate::project::history::EditStep;
use crate::tabs::shown_path;

pub(super) const WIDTH: f32 = 420.0;
const TALLEST: f32 = 460.0;

pub(crate) fn steps_either_way(editor: &Editor) -> (usize, usize) {
    editor.project.as_ref().map_or((0, 0), |project| {
        let applied = project.history.applied();
        (applied, project.history.steps().len() - applied)
    })
}

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    let Some(project) = &editor.project else {
        return;
    };
    let applied = project.history.applied();
    let saved = project.history.saved();
    let mut jump = None;
    sheet::section(ui, "What was done");
    egui::ScrollArea::vertical()
        .max_height(TALLEST)
        .show(ui, |ui| {
            let steps = project.history.steps().iter().enumerate();
            for (index, step) in steps.rev() {
                let number = index + 1;
                let line = StepLine {
                    label: &step.label,
                    at: Some(step.at),
                    done: number <= applied,
                    current: number == applied,
                    saved: saved == Some(number),
                };
                let response = line.show(ui);
                if response.on_hover_ui(|ui| step_card(ui, step)).clicked() {
                    jump = Some(number);
                }
            }
            let opened = StepLine {
                label: "The game as it was opened",
                at: None,
                done: true,
                current: applied == 0,
                saved: saved == Some(0),
            };
            if opened.show(ui).clicked() {
                jump = Some(0);
            }
        });
    let went = jump.and_then(|step| {
        let project = editor.project.as_mut()?;
        project.jump(step)
    });
    if let Some(went) = went {
        editor.return_to(went);
    }
}

struct StepLine<'a> {
    label: &'a str,
    at: Option<SystemTime>,
    done: bool,
    current: bool,
    saved: bool,
}

impl StepLine<'_> {
    fn show(&self, ui: &mut Ui) -> egui::Response {
        let ink = if self.done { theme::TEXT } else { theme::FAINT };
        let mark = if self.current {
            Mark::Arrow
        } else {
            mark_of(self.label)
        };
        let mut detail = String::new();
        if self.saved {
            detail.push_str("saved  ");
        }
        if let Some(at) = self.at {
            detail.push_str(&words::clock(UnixMillis::from(at).0, true));
        }
        let button = egui::Button::selectable(
            self.current,
            (
                mark.text(12.0).color(theme::MUTED),
                face::body(self.label).color(ink),
            ),
        )
        .right_text(face::small_faint(detail))
        .truncate()
        .min_size(egui::vec2(ui.available_width(), controls::CONTROL_HEIGHT));
        let response = ui.add(button);
        let state = match (self.current, self.done) {
            (true, _) => ", the game now",
            (_, true) => "",
            (_, false) => ", undone",
        };
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                self.current,
                format!("{}{state}", self.label),
            )
        });
        response
    }
}

fn mark_of(label: &str) -> Mark {
    let verb = label.split_whitespace().next().unwrap_or("").to_lowercase();
    match verb.as_str() {
        "move" | "drag" | "place" | "stamp" | "resize" => Mark::Move,
        "delete" | "remove" | "erase" | "clear" => Mark::Cross,
        "paint" | "fill" => Mark::Paint,
        "set" | "edit" | "change" | "toggle" | "link" | "unlink" => Mark::Edit,
        "add" | "new" | "duplicate" | "paste" | "make" | "import" => Mark::Plus,
        "rename" => Mark::Tag,
        "open" | "recover" => Mark::File,
        _ => Mark::Dot,
    }
}

fn step_card(ui: &mut Ui, step: &EditStep) {
    ui.label(theme::strong(&step.label));
    for change in &step.after {
        let before = step.before.iter().find(|b| b.file == change.file);
        ui.horizontal(|ui| {
            let name = content_of(&change.file)
                .map(|(_, key)| shown_path(key).to_owned())
                .unwrap_or_else(|| change.file.clone());
            ui.label(face::small(name));
            ui.label(face::small_faint(touched(
                before.and_then(|b| b.bytes.as_ref()),
                change.bytes.as_ref(),
            )));
        });
    }
    ui.label(face::small_faint(format!("Restores {}", restores(step))));
}

fn touched(before: Option<&FileBytes>, after: Option<&FileBytes>) -> String {
    let parse = |bytes: Option<&FileBytes>| {
        bytes.and_then(|b| serde_json::from_slice::<Value>(&b[..]).ok())
    };
    match (before, after) {
        (None, Some(_)) => return "new file".to_owned(),
        (Some(_), None) => return "removed".to_owned(),
        _ => {}
    }
    let (Some(before), Some(after)) = (parse(before), parse(after)) else {
        return "the grid".to_owned();
    };
    let (Some(before), Some(after)) = (before.as_object(), after.as_object()) else {
        return "the row".to_owned();
    };
    let modules = |value: &serde_json::Map<String, Value>| {
        value
            .get(MODULES)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (old_modules, new_modules) = (modules(before), modules(after));
    let changed_modules = (0..old_modules.len().max(new_modules.len()))
        .filter(|i| old_modules.get(*i) != new_modules.get(*i))
        .count();
    let changed_fields = before
        .iter()
        .filter(|(k, v)| *k != MODULES && after.get(*k) != Some(v))
        .count()
        + after
            .keys()
            .filter(|k| *k != MODULES && !before.contains_key(*k))
            .count();
    let mut parts = Vec::new();
    if changed_modules > 0 {
        parts.push(format!(
            "{changed_modules} module{}",
            words::plural(changed_modules)
        ));
    }
    if changed_fields > 0 {
        parts.push(format!(
            "{changed_fields} field{}",
            words::plural(changed_fields)
        ));
    }
    if parts.is_empty() {
        "the row".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn restores(step: &EditStep) -> String {
    let mut parts = vec!["the files as they were".to_owned()];
    if !step.selection.keys.is_empty() {
        parts.push("the selection".to_owned());
    }
    if let Some(camera) = &step.camera {
        parts.push(format!("the camera on {}", camera.bundle));
    }
    words::join_and(&parts)
}
