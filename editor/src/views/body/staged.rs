//! The joints of a body where they stand on a stage this frame, for what is drawn over it to hang
//! on, and the keys of the clips that pose them.

use std::sync::Arc;

use bevy::math::{Mat4, Vec3};
use engine::core::content::gltf::{self, ClipKeys, NodeTree, Rest, TreeNode};
use engine::core::render::world::rig_clip;
use engine::core::units::Meters;
use ui::egui::{Pos2, Rect, Response};

use super::PosedClip;
use crate::app::Editor;
use crate::project::{GltfCache, ProjectFiles};
use crate::views::area::camera::AreaCanvas;
use crate::views::area::viewport::StageClip;

/// A stage drawn this frame, and every joint of the body on it as it stands.
pub struct Staged {
    pub rect: Rect,
    pub response: Response,
    pub canvas: AreaCanvas,
    /// Every node of the rig as it stands, in the rig's own frame.
    worlds: Vec<(String, Mat4)>,
    /// How the rig's frame stands in the scene.
    placed: Mat4,
}

impl Staged {
    /// How the joint `name` stands, in the rig's frame.
    pub fn joint(&self, name: &str) -> Option<Mat4> {
        self.worlds
            .iter()
            .find(|(joint, _)| joint == name)
            .map(|(_, world)| *world)
    }

    /// Where `at`, a point in the rig's frame, shows on the screen.
    pub fn project(&self, at: Vec3) -> Pos2 {
        project(&self.canvas, self.placed.transform_point3(at))
    }

    /// How a frame in the rig stands in the scene.
    pub fn in_scene(&self, frame: Mat4) -> Mat4 {
        self.placed * frame
    }
}

/// `rig` on the stage's picture, standing `pose` (at rest without one) as `placed` stands its frame
/// in the scene.
pub(crate) fn place(
    rect: Rect,
    response: Response,
    canvas: AreaCanvas,
    rig: &NodeTree,
    pose: Option<&[Rest]>,
    placed: Mat4,
) -> Staged {
    let worlds = posed_worlds(rig, pose);
    let worlds = rig
        .nodes
        .iter()
        .zip(worlds)
        .map(|(node, world)| (node.name.clone(), world))
        .collect();
    Staged {
        rect,
        response,
        canvas,
        worlds,
        placed,
    }
}

/// Where `at`, a point in the scene, shows on `canvas`.
pub(crate) fn project(canvas: &AreaCanvas, at: Vec3) -> Pos2 {
    let ground = canvas.origin().ground_pos(at);
    let lift = f64::from(at.y) - canvas.area().heights.at_hand().height_at(ground).0;
    canvas.lifted(ground, Meters(lift))
}

/// Every node of `tree` in the scene, standing `pose`, or at rest without one.
pub(crate) fn posed_worlds(tree: &NodeTree, pose: Option<&[Rest]>) -> Vec<Mat4> {
    match pose {
        None => tree.worlds(),
        Some(pose) => NodeTree {
            nodes: tree
                .nodes
                .iter()
                .zip(pose)
                .map(|(node, rest)| TreeNode {
                    rest: *rest,
                    ..node.clone()
                })
                .collect(),
        }
        .worlds(),
    }
}

/// How `rig` stands `at` seconds into `clip`, as the game plays it there.
pub(crate) fn pose_of(
    editor: &mut Editor,
    rig: &Arc<NodeTree>,
    clip: &StageClip,
    at: f32,
) -> Option<Vec<Rest>> {
    let keys = rig_keys(editor, rig, clip)?;
    Some(keys.pose(rig, at))
}

/// The keys `clip` plays on `rig`, made once and kept while the rig stands.
pub(crate) fn rig_keys(
    editor: &mut Editor,
    rig: &Arc<NodeTree>,
    clip: &StageClip,
) -> Option<Arc<ClipKeys>> {
    let Editor { project, views, .. } = editor;
    let files = &project.as_ref()?.files;
    let gltfs = &mut views.gltfs;
    let views = &mut views.body;
    let key = (
        Arc::as_ptr(rig) as usize,
        (clip.file.clone(), clip.animation, clip.pairs.clone()),
    );
    views
        .posed
        .retain(|_, posed| Arc::strong_count(&posed.rig) > 1);
    if let Some(posed) = views.posed.get(&key) {
        return posed.keys.clone();
    }
    if views.posed.len() > MAX_POSED {
        views.posed.clear();
    }
    let keys = made_keys(files, gltfs, rig, clip).map(Arc::new);
    views.posed.insert(
        key,
        PosedClip {
            rig: rig.clone(),
            keys: keys.clone(),
        },
    );
    keys
}

/// The most clips kept posed at once.
pub(crate) const MAX_POSED: usize = 64;

pub(crate) fn made_keys(
    files: &ProjectFiles,
    gltfs: &mut GltfCache,
    rig: &Arc<NodeTree>,
    clip: &StageClip,
) -> Option<ClipKeys> {
    let info = gltfs.info(files, &clip.file)?;
    let keys = gltf::clip_keys(&files.get(&clip.file)?, clip.animation).ok()?;
    let make = rig_clip::maker(rig.clone(), clip.pairs.clone());
    Some(make(&info.tree, &keys))
}
