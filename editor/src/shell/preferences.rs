//! The editor settings page: how the editor itself reads, draws and finds the game's programs.

use engine::core::render::video;
use ui::egui::Ui;
use ui::float::Hinted;
use ui::{controls, sheet};

use super::resize_text;
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::play;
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
        play::programs(editor, ui);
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
    let mut frame_rate = editor.settings.frame_rate;
    video::controls(ui, &mut video);
    controls::form(ui, "frame rate", |ui| {
        controls::toggle(ui, "Frame rate", &mut frame_rate)
            .hinted("Shows how many frames are drawn a second");
        ui.end_row();
    });
    if (video, frame_rate) != (editor.settings.video, editor.settings.frame_rate) {
        editor.settings.video = video;
        editor.settings.frame_rate = frame_rate;
        editor.save_settings();
    }
}
