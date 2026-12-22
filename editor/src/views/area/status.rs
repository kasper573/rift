use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::area::AreaDef;
use engine::systems::area::{self, Area, Pictured};
use engine::systems::region::Whereabouts;
use ui::words;

use super::{AreaFrame, placement};
use crate::app::Editor;
use crate::forms;
use crate::keymap::EditorKey;
use crate::tabs::file_title;
use engine::systems::area::landform::LandStage;

pub(super) fn status_bar(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let mut left: Vec<String> = Vec::new();
    if matches!(frame.pictured, Pictured::Area(_)) {
        let size = frame.size();
        left.push(format!("{} × {} m", size.width, size.height));
    }
    if let Some(place) = frame.in_place.last() {
        let parts = part_count(frame, &place.blueprint);
        let picked = placement::selected_in_place(editor, &place.blueprint).len();
        let title = file_title(&place.blueprint);
        match picked {
            0 => left.push(format!("{title} · {parts} parts")),
            picked => left.push(format!("{title} · {picked} of {parts} parts selected")),
        }
        left.push(format!(
            "double-click a part to open it · {} goes up one level",
            EditorKey::Cancel.name()
        ));
    } else if let Pictured::Blueprint(_) = frame.pictured {
        let blueprint = &frame.bundle;
        let parts = part_count(frame, blueprint);
        left.push(format!(
            "{} · {parts} part{}",
            file_title(blueprint),
            words::plural(parts)
        ));
        left.push(
            placement::placement_count(&frame.content, blueprint)
                .trim_end_matches('.')
                .to_lowercase(),
        );
    }
    if let Some(said) = frame.flags.said() {
        let name = match frame.doc.bundle() {
            super::nodes::SceneBundle::Area(area) => area.name.clone(),
            super::nodes::SceneBundle::Blueprint(_) => file_title(&frame.bundle).to_owned(),
        };
        left.push(format!("{said} in {name}"));
    }
    if let Some(ground) = frame.pointer_ground {
        left.push(format!(
            "{}, {} m",
            forms::metres(ground.x),
            forms::metres(ground.y)
        ));
        if frame.in_map(ground) {
            left.extend(view.ground_told.of(
                &editor.work,
                frame.canvas.area(),
                &frame.content,
                ground,
            ));
            editor.status.place = frame
                .content
                .by_path::<AreaDef>(&frame.bundle)
                .map(|area| Whereabouts::at(&frame.content, area, ground).shown(&frame.content));
        }
    }
    if let Some(skipped) = &view.skipped {
        left.push(skipped.clone());
    }
    if let Some(generating) = &editor.views.area.generating {
        let (stage, at) = generating.stage();
        left.push(format!(
            "Generating the land of {} · {} · step {} of {}",
            file_title(&generating.from.bundle),
            super::land::stage_said(stage),
            at + 1,
            LandStage::ALL.len()
        ));
    }
    let camera = view.camera;
    editor.status.right.push(format!(
        "{} m away · yaw {}° · pitch {}°",
        camera.distance.0.round(),
        camera.yaw.0.to_degrees().rem_euclid(360.0).round(),
        camera.pitch.0.to_degrees().round()
    ));
    if !left.is_empty() {
        editor.status.left.append(&mut left);
    }
}

/// What the status bar tells of the ground under the pointer, asked beside the frames: the first
/// ask about a stretch of ground works out where bodies walk on it and reads its ground from the
/// files, which no frame waits for. The bar tells what was last answered until the next answer
/// comes.
#[derive(Default)]
pub struct GroundTold {
    answered: Arc<Mutex<Option<(GroundAsked, String)>>>,
    asking: Arc<AtomicBool>,
}

/// A point of an area's ground, as one load of the area read it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GroundAsked {
    area: usize,
    at: (u64, u64),
}

impl GroundTold {
    fn of(
        &self,
        work: &Work,
        area: &Arc<Area>,
        content: &Content,
        ground: Pos<Meters>,
    ) -> Option<String> {
        let asked = GroundAsked {
            area: Arc::as_ptr(area) as usize,
            at: (ground.x.to_bits(), ground.y.to_bits()),
        };
        let answered = self
            .answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let answers = answered.as_ref().is_some_and(|(of, _)| *of == asked);
        if !answers && !self.asking.swap(true, Ordering::AcqRel) {
            let (area, content) = (area.clone(), content.clone());
            let (answer, asking) = (self.answered.clone(), self.asking.clone());
            work.spawn(&TELLING, async move {
                let told = told_of(&area, &content, ground);
                *answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((asked, told));
                asking.store(false, Ordering::Release);
            })
            .detach();
        }
        answered.map(|(_, told)| told)
    }
}

static TELLING: WorkKind =
    WorkKind::new("Telling the ground under the pointer", WorkStep::Refining);

fn told_of(area: &Area, content: &Content, ground: Pos<Meters>) -> String {
    let mut what = if area.walk().walkable(ground) {
        "walkable".to_owned()
    } else {
        "blocked".to_owned()
    };
    let index = usize::from(area.laid().at(ground)).min(area.terrains.len() - 1);
    let terrain = area.terrains[index].get(content);
    what.push_str(&format!(" · {}", terrain.name));
    let height = area.heights.height_at(ground).0;
    if height.abs() >= 0.05 {
        what.push_str(&format!(" · {height:+.1} m"));
    }
    if let Some(surface) = area.footstep_at(ground) {
        what.push_str(&format!(" · {}", file_title(surface.path(content))));
    }
    what
}

fn part_count(frame: &AreaFrame, blueprint: &str) -> usize {
    frame
        .content
        .by_path::<area::blueprint::BlueprintDef>(blueprint)
        .map_or(0, |id| {
            super::nodes::modules(&id.get(&frame.content).scene).len()
        })
}
