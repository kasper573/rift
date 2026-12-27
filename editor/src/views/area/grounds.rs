//! The grounds an area's strokes began on and left, kept by what its files held then: a stroke
//! taken back or made again shows its ground at once, as it did while it was drawn, with nothing
//! read or worked out a second time.

use std::collections::VecDeque;

use engine::core::units::Bytes;

use super::viewport::StrokeTerrain;
use super::{AreaFrame, WrittenStroke};
use crate::app::Editor;
use crate::project::{FilesHeld, FilesStep};

#[derive(Default)]
pub(super) struct StrokedGrounds {
    /// The latest last.
    kept: VecDeque<StrokedGround>,
    /// The change of the files a ground was last sought for.
    sought: Option<FilesStep>,
}

struct StrokedGround {
    files: FilesHeld,
    terrain: StrokeTerrain,
    bytes: Bytes,
}

/// How much memory the grounds kept for an area's strokes may hold.
const MOST_KEPT: Bytes = Bytes(256 * 1024 * 1024);

impl StrokedGrounds {
    /// Keeps `terrain`, the ground as it is played while the area's files hold `files`, letting go
    /// of the oldest kept where they come to more than may be.
    pub(super) fn keep(&mut self, files: FilesHeld, terrain: StrokeTerrain, bytes: Bytes) {
        let known = self.kept.iter().position(|kept| kept.files == files);
        let mut gone: Vec<StrokedGround> = known
            .and_then(|known| self.kept.remove(known))
            .into_iter()
            .collect();
        self.kept.push_back(StrokedGround {
            files,
            terrain,
            bytes,
        });
        let mut held: u64 = self.kept.iter().map(|kept| kept.bytes.0).sum();
        while held > MOST_KEPT.0
            && let Some(oldest) = self.kept.pop_front()
        {
            held -= oldest.bytes.0;
            gone.push(oldest);
        }
        crate::project::drop_in_background(gone);
    }
}

/// Has the view show the ground a stroke began on or left, where the files of the area `frame` is
/// of hold again what they did then and the content is yet to follow them.
pub(super) fn show_again(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let now = project.files.step();
    let view = editor.views.area.view_mut(view_key);
    if view.grounds.sought == Some(now) || project.holds(&frame.bundle) {
        return;
    }
    view.grounds.sought = Some(now);
    let files = project.files_held(&frame.bundle);
    let known = view.grounds.kept.iter().find(|kept| kept.files == files);
    if let Some(known) = known {
        view.written = Some(WrittenStroke {
            terrain: known.terrain.clone(),
            step: Some(now),
            is_all: true,
        });
    }
}
