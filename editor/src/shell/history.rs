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
use crate::project::files::{content_of, fields_in};
use crate::project::history::{EditStep, HeldAfter};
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
    let mut jump = None;
    sheet::section(ui, "What was done");
    if project.history.steps().is_empty() {
        ui.label(theme::muted("Nothing yet"));
        return;
    }
    egui::ScrollArea::vertical()
        .max_height(TALLEST)
        .show(ui, |ui| {
            let steps = project.history.steps().iter().enumerate();
            for (index, step) in steps.rev() {
                let number = index + 1;
                let line = StepLine {
                    words: &step.words,
                    at: Some(step.at),
                    done: number <= applied,
                    next: number == applied,
                };
                let response = line.show(ui);
                if response.on_hover_ui(|ui| step_card(ui, step)).clicked() {
                    jump = Some(number);
                }
            }
            let before = StepLine {
                words: "Before all of these",
                at: None,
                done: true,
                next: false,
            };
            if before.show(ui).clicked() {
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
    words: &'a str,
    at: Option<SystemTime>,
    done: bool,
    /// Whether it is the step undo takes back next.
    next: bool,
}

impl StepLine<'_> {
    fn show(&self, ui: &mut Ui) -> egui::Response {
        let (mark, ink, state) = match (self.next, self.done) {
            (true, _) => (Mark::Undo, theme::TEXT, ", undone next"),
            (_, true) => (Mark::Dot, theme::TEXT, ""),
            (_, false) => (Mark::Redo, theme::FAINT, ", undone"),
        };
        let mut detail = Vec::new();
        if self.next {
            detail.push("undo".to_owned());
        }
        if let Some(at) = self.at {
            let since = UnixMillis::from(SystemTime::now()).since(at.into());
            detail.push(words::ago(since.0));
        }
        let button = egui::Button::selectable(
            self.next,
            (
                mark.text(12.0).color(theme::MUTED),
                face::body(self.words).color(ink),
            ),
        )
        .right_text(face::small_faint(detail.join(" · ")))
        .truncate()
        .min_size(egui::vec2(ui.available_width(), controls::CONTROL_HEIGHT));
        let response = ui.add(button);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                self.next,
                format!("{}{state}", self.words),
            )
        });
        response
    }
}

fn step_card(ui: &mut Ui, step: &EditStep) {
    ui.label(theme::strong(&step.words));
    for change in &step.after {
        let before = step.before.iter().find(|b| b.file == change.file);
        ui.horizontal(|ui| {
            let name = content_of(&change.file)
                .map(|(_, key)| shown_path(key).to_owned())
                .unwrap_or_else(|| change.file.clone());
            ui.label(face::small(name));
            let said = match (before.and_then(|b| b.bytes.as_ref()), &change.held) {
                (None, _) => "new file".to_owned(),
                (_, HeldAfter::Bytes(None) | HeldAfter::Hash(None)) => "removed".to_owned(),
                (Some(before), HeldAfter::Bytes(Some(after))) => {
                    touched(&change.file, before, after)
                }
                (Some(_), HeldAfter::Hash(Some(_))) => String::new(),
            };
            ui.label(face::small_faint(said));
        });
    }
    for scene in &step.scenes {
        ui.label(face::small(shown_path(&scene.bundle)));
    }
    ui.label(face::small_faint(format!("Restores {}", restores(step))));
}

fn touched(file: &str, before: &FileBytes, after: &FileBytes) -> String {
    let parse = |bytes: &FileBytes| fields_in(file, bytes);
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
