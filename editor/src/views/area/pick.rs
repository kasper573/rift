use engine::core::math::Pos;
use engine::core::units::Meters;

use super::AreaFrame;
use crate::app::{BottomTab, Editor};
use crate::views::sound;

pub fn listen(editor: &mut Editor, frame: &AreaFrame, ground: Pos<Meters>) {
    let Some(area) = frame.area_id() else {
        return;
    };
    let sky = super::shown_sky(editor, frame);
    sound::listen(editor, &frame.content, area, ground, &sky);
    editor.bottom_tab = BottomTab::Listen;
}
