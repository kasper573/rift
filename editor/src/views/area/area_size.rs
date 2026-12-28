//! The size of an area: its ground grows and is cut at the right and the bottom, so nothing on it
//! moves. A size that would cut something off waits for a confirmation, its new edge drawn on the
//! stage.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::{Content, ContentScope, FolderReader, rescoped};
use engine::core::ground::{self, GroundSize};
use engine::core::math::{Pos, Rect};
use engine::core::units::Meters;
use engine::core::work::WorkStep;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{self, AreaDef, AreaId, AreaModule, PlacedModule};
use ui::egui::{self, Color32, Stroke};
use ui::theme;

use super::placement;
use super::{AreaFrame, area_fields, draw, heights, nodes, shapes, view_key};
use crate::app::Editor;
use crate::doc::{SceneChanges, SceneEdit};
use crate::kept_answer::KeptAnswer;
use crate::keymap::EditorKey;
use crate::pools::PooledWork;

static COUNTING: PooledWork =
    PooledWork::awaited("Counting what a size cuts off", WorkStep::Preparing);

/// How many things a size cuts off the scene of a snapshot, by when that was made.
pub(super) type CutsOff = KeptAnswer<(u64, GroundSize), usize>;

/// Gives the area at `bundle` the ground of `size`: at once where that only grows it. A smaller size
/// waits until what it cuts off is counted, and for [`confirm_cut`] where that is anything.
pub fn resize(editor: &mut Editor, bundle: &str, size: GroundSize) {
    let size = GroundSize {
        width: size.width.clamp(ground::MIN_SIDE, ground::MAX_SIDE),
        height: size.height.clamp(ground::MIN_SIDE, ground::MAX_SIDE),
    };
    drop_cut(editor, bundle);
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    if size == area.size {
        return;
    }
    if size.width >= area.size.width && size.height >= area.size.height {
        write(editor, bundle, &area, size, &[]);
    } else {
        editor.views.area.view_mut(&view_key(bundle)).panel.cut = Some(size);
    }
}

/// Takes the size that waits: the ground is cut and what no longer lies wholly on it goes with it.
pub fn confirm_cut(editor: &mut Editor, bundle: &str) {
    editor.views.area.ensure_view(bundle);
    let view = editor.views.area.view_mut(&view_key(bundle));
    let Some(size) = view.panel.cut.take() else {
        return;
    };
    if let Some(area) = area_fields::read(editor, bundle) {
        let gone = cut_off(editor, bundle, size);
        write(editor, bundle, &area, size, &gone);
    }
}

pub fn drop_cut(editor: &mut Editor, bundle: &str) {
    editor.views.area.ensure_view(bundle);
    editor.views.area.view_mut(&view_key(bundle)).panel.cut = None;
}

/// The nodes of the things that would not lie wholly on ground of `size`, of the scene as its files
/// stand.
pub fn cut_off(editor: &Editor, bundle: &str, size: GroundSize) -> Vec<String> {
    let found = || {
        let (content, reader) = (editor.staged()?, editor.reader()?);
        let scene = nodes::bundle_of(editor, bundle)?;
        let area = content.by_path::<AreaDef>(bundle)?;
        let copies = if editor.project.as_ref()?.holds(bundle) {
            let laid = area::laid(&content, area);
            let modules: Vec<&PlacedModule> = laid.iter().collect();
            let covers =
                (modules.chunk_by(|a, b| a.key.node == b.key.node)).filter_map(|of_node| {
                    let covers = placement::covered(of_node.iter().copied())?;
                    Some((laid.origin_of(of_node[0]).to_string(), covers))
                });
            covers.collect()
        } else {
            covered(scene.nodes(), &content, area, &reader)
        };
        let copies = |copy: &str| copies.get(copy).copied();
        Some(outside(size, scene.nodes(), copies, (&content, &reader)))
    };
    found().unwrap_or_default()
}

/// Draws the edge the waiting size would cut along and how much it cuts off, once that is counted.
/// One that cuts nothing off is taken then.
pub(super) fn draw_cut(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let Some(size) = editor.views.area.view(view_key).panel.cut else {
        return;
    };
    let kept = &mut editor.views.area.view_mut(view_key).panel.cuts_off;
    let counted = kept.keep_up((frame.made, size), |_, _| {
        let snapshot = frame.snapshot.clone();
        COUNTING.work_out(&editor.work, move |_| {
            let read = (&snapshot.content, snapshot.reader.as_ref());
            outside(
                size,
                snapshot.nodes(),
                |copy| snapshot.covered_by(copy),
                read,
            )
            .len()
        })
    });
    let Some(counted) = counted.filter(|counted| counted.question.1 == size) else {
        return;
    };
    let count = counted.answer;
    if count == 0 {
        let files = editor.project.as_ref().map(|project| project.files.step());
        // An edit since may have laid something there, which the count of that will tell.
        if counted.question.0 == frame.made && files == Some(frame.step) {
            drop_cut(editor, &frame.bundle);
            if let Some(area) = area_fields::read(editor, &frame.bundle) {
                write(editor, &frame.bundle, &area, size, &[]);
            }
        }
        return;
    }
    let ground = size.bounds();
    let corner = Pos::new(ground.max_x(), ground.max_y());
    let edge = frame.canvas.polyline(&[
        Pos::new(ground.max_x(), ground.min_y()),
        corner,
        Pos::new(ground.min_x(), ground.max_y()),
    ]);
    painter.extend(egui::Shape::dashed_line(
        &edge,
        Stroke::new(2.0, theme::DANGER),
        10.0,
        6.0,
    ));
    let things = if count == 1 { "thing" } else { "things" };
    let words = format!("Cuts off {count} {things}");
    (frame.labels).chip(frame.canvas.to_screen(corner), words, Color32::WHITE);
}

/// Goes on with the waiting size on the confirm key and drops it on the cancel key: whether either
/// was taken.
pub(super) fn cut_keys(editor: &mut Editor, input: &egui::InputState, view_key: &str) -> bool {
    let view = editor.views.area.view(view_key);
    if view.panel.cut.is_none() {
        return false;
    }
    let bundle = view.bundle.clone();
    if EditorKey::Confirm.pressed(input) {
        confirm_cut(editor, &bundle);
    } else if EditorKey::Cancel.pressed(input) {
        drop_cut(editor, &bundle);
    } else {
        return false;
    }
    true
}

/// What each copy of a saved group in `scene` covers, whatever scene of `area` the content holds.
fn covered(
    scene: &[SceneNode],
    content: &Content,
    area: AreaId,
    reader: &FolderReader,
) -> HashMap<String, Rect<Meters>> {
    let Some(stands) = area::loaded(content, area) else {
        return HashMap::new();
    };
    let to = ContentScope::of(content);
    let bounds = |module: &AreaModule| {
        let copy = SceneNode::module(rescoped(module, reader.scope(), &to).ok()?);
        let laid = stands
            .at_hand()
            .laid_in_hand(content, std::slice::from_ref(&copy));
        placement::covered(&laid)
    };
    let mut covered = HashMap::new();
    nodes::walk(scene, &mut |pointer, node| {
        let copy = (node.as_module()).filter(|module| matches!(module, AreaModule::Group(_)));
        if let Some(bounds) = copy.and_then(bounds) {
            covered.insert(pointer.to_owned(), bounds);
        }
    });
    covered
}

/// Which nodes of `scene` don't lie wholly on ground of `size`, a copy in it covering what `copies`
/// gives.
fn outside(
    size: GroundSize,
    scene: &[SceneNode],
    copies: impl Fn(&str) -> Option<Rect<Meters>>,
    (content, reader): (&Content, &FolderReader),
) -> Vec<String> {
    let ground = size.bounds();
    let mut outside = Vec::new();
    nodes::walk(scene, &mut |pointer, node| {
        let Some(module) = node.as_module() else {
            return;
        };
        let bounds =
            footprint(content, reader, module).or_else(|| shapes::bounds(module, copies(pointer)));
        if bounds.is_some_and(|bounds| !holds(ground, bounds)) {
            outside.push(pointer.to_owned());
        }
    });
    outside
}

/// The ground a thing's prop covers.
fn footprint(
    content: &Content,
    reader: &FolderReader,
    module: &AreaModule,
) -> Option<Rect<Meters>> {
    let AreaModule::Thing(thing) = module else {
        return None;
    };
    draw::loaded(content, reader, thing.prop?)?
        .footprint
        .bounds(thing.at, thing.turn, thing.scale)
}

fn holds(ground: Rect<Meters>, bounds: Rect<Meters>) -> bool {
    bounds.max_x() <= ground.max_x() && bounds.max_y() <= ground.max_y()
}

fn write(editor: &mut Editor, bundle: &str, area: &AreaDef, size: GroundSize, gone: &[String]) {
    let mut resized = area.resized(size);
    let mut changes = SceneChanges::default();
    if !gone.is_empty()
        && let Some(reader) = editor.reader()
    {
        let mut scene: Vec<SceneNode> = resized.scene.to_vec();
        let mut edit = SceneEdit::new(&mut scene);
        nodes::SceneTree::new(&mut edit).remove(gone);
        changes = edit.finish(reader.scope());
        resized.scene = Arc::new(scene);
    }
    let ground = size.bounds();
    (resized.left_out).retain(|at| at.x <= ground.max_x() && at.y <= ground.max_y());
    let label = format!(
        "Resize {} to {} × {}",
        editor.name_of(bundle),
        size.width,
        size.height
    );
    if let Err(why) = heights::write_ground(editor, &label, bundle, (area, resized), changes) {
        editor.warn(why);
    }
}
