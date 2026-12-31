//! The play log: what the server, the client and the editor said while the game was played.

use ui::controls;
use ui::egui::{self, RichText, Ui};
use ui::{space, theme, words};

use crate::app::Editor;
use crate::play;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if controls::button(ui, "Copy").clicked() {
            ui.ctx().copy_text(editor.output.text());
        }
        if controls::button(ui, "Save to a file…").clicked() {
            play::save_output(editor);
        }
        if controls::button(ui, "Clear").clicked() {
            editor.output.lines.clear();
        }
        ui.label(theme::faint(words::counted(editor.output.lines.len(), "line")).size(13.0));
    });
    space::group(ui);
    let lines = &editor.output.lines;
    egui::ScrollArea::both()
        .stick_to_bottom(true)
        .show_rows(ui, ROW, lines.len(), |ui, rows| {
            for line in &lines[rows] {
                let bad = alarming(&line.text);
                ui.horizontal(|ui| {
                    ui.set_height(ROW);
                    ui.add_sized(
                        egui::vec2(104.0, ROW),
                        egui::Label::new(
                            RichText::new(format!("{}:", line.tag))
                                .monospace()
                                .size(12.5)
                                .color(if bad { theme::DANGER } else { theme::MUTED }),
                        ),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&line.text)
                                .monospace()
                                .size(12.5)
                                .color(if bad { theme::DANGER } else { theme::TEXT }),
                        )
                        .extend()
                        .selectable(true),
                    );
                });
            }
        });
}

const ROW: f32 = 18.0;

fn alarming(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("error")
        || lower.contains("panicked")
        || lower.contains("refused")
        || lower.contains("failed")
        || lower.contains("stopped:")
        || (lower.contains("exited with code")
            && !lower.ends_with("code 0)")
            && !lower.ends_with("code 0"))
}
