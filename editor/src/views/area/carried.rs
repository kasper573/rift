//! What a drag on the stage carries along, standing in the scene wherever the drag has it: all a
//! drag lays on its way is the one step, and none is left of a drag let go of.

use std::sync::Arc;

use engine::core::content::{ContentScope, rescoped};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use engine::systems::area::{Area, AreaModule};

use super::select::{selected_nodes, snapped_delta};
use super::{AreaDrag, AreaFrame, AreaSnapshot, gizmo, handles, nodes, shapes, tools};
use crate::app::Editor;
use crate::doc::HeldNode;

/// The modules a drag took hold of, and what it has laid of them.
pub struct Carried {
    modules: Vec<CarriedModule>,
    /// What the ids of the modules as they were are among.
    scope: ContentScope,
    /// The scene as it stood. What is carried may shape the ground, and over the ground it makes
    /// the pointer would move it, and it the ground.
    area: Arc<Area>,
    /// Which part of the module alone is picked.
    piece: Option<usize>,
    laid: Option<LaidByDrag>,
    /// Whether it is on its way into the scene, once it is told where that stands.
    is_coming: bool,
    /// Where the drag let go of it, and the scene it was let go over.
    left: Option<(DraggedTo, AreaSnapshot)>,
}

struct CarriedModule {
    node: HeldNode,
    was: AreaModule,
}

struct LaidByDrag {
    to: DraggedTo,
    /// The step the drag made, by its number and what it is called.
    step: u64,
    label: String,
}

/// Where a drag has what it carries.
#[derive(Clone, Copy, PartialEq)]
enum DraggedTo {
    By {
        dx: f64,
        dy: f64,
    },
    Reshaped {
        handle: handles::Handle,
        from: Pos<Meters>,
        to: Pos<Meters>,
        fine: bool,
    },
    Turned {
        by: Degrees,
    },
    Scaled {
        by: f32,
        fine: bool,
    },
}

impl DraggedTo {
    fn is_nowhere(self) -> bool {
        match self {
            DraggedTo::By { dx, dy } => (dx, dy) == (0.0, 0.0),
            DraggedTo::Turned { by } => by == Degrees(0.0),
            DraggedTo::Scaled { by, .. } => by == 1.0,
            DraggedTo::Reshaped { .. } => false,
        }
    }

    /// `was` as the drag leaves it; why not, where it can't be dragged there.
    fn leaves(self, was: &AreaModule, piece: Option<usize>) -> Result<AreaModule, String> {
        match self {
            DraggedTo::By { dx, dy } => {
                let mut moved = was.clone();
                moved.shift(dx, dy);
                Ok(moved)
            }
            DraggedTo::Reshaped {
                handle,
                from,
                to,
                fine,
            } => handles::dragged((was, piece), handle, from, to, fine),
            DraggedTo::Turned { by } => {
                let mut turned = was.clone();
                gizmo::turn(&mut turned, by);
                Ok(turned)
            }
            DraggedTo::Scaled { by, fine } => {
                let mut scaled = was.clone();
                gizmo::scale(&mut scaled, by, fine);
                Ok(scaled)
            }
        }
    }
}

impl Carried {
    /// The module a drag of a handle reshapes, as it was.
    pub(super) fn reshaped(&self) -> Option<(&AreaModule, Option<usize>)> {
        let [module] = self.modules.as_slice() else {
            return None;
        };
        Some((&module.was, self.piece))
    }
}

/// Stands what the drag in hand carries where the pointer has it now, once the scene as it was
/// laid last is on the stage.
pub(super) fn follow(editor: &mut Editor, view_key: &str, frame: &AreaFrame, fine: bool) {
    take_hold(editor, view_key, frame);
    let Some(to) = dragged_to(editor, view_key, frame, fine) else {
        return;
    };
    let view = editor.views.area.view(view_key);
    let stands = (view.carried.as_ref()).is_none_or(|carried| {
        carried.is_coming
            || match &carried.laid {
                Some(laid) => laid.to == to,
                None => to.is_nowhere(),
            }
    });
    if stands {
        return;
    }
    if frame.behind || !super::holds(editor, &frame.bundle) {
        frame.response.ctx.request_repaint();
        return;
    }
    // Where it can't be dragged it stays as it last could, and the handle says why.
    let _ = lay(editor, view_key, frame, to);
}

/// Leaves what the drag carried where the pointer let go of it.
pub(super) fn finish(editor: &mut Editor, view_key: &str, frame: &AreaFrame, fine: bool) {
    take_hold(editor, view_key, frame);
    let to = dragged_to(editor, view_key, frame, fine);
    let view = editor.views.area.view_mut(view_key);
    view.drag = None;
    if let Some(carried) = &mut view.carried {
        carried.left = to.map(|to| (to, frame.snapshot.clone()));
    }
    settle(editor, view_key);
}

/// Leaves what a drag of the view that is over carried where it was let go of, or takes it back
/// where it was dropped on the way: once what is on its way into the scene has come there.
pub(super) fn settle(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    if view.drag.is_some() {
        return;
    }
    let Some(carried) = view.carried.take_if(|carried| !carried.is_coming) else {
        return;
    };
    match &carried.left {
        Some((to, shown)) if !to.is_nowhere() => {
            if carried.laid.as_ref().is_some_and(|laid| laid.to == *to) {
                return;
            }
            let (to, shown) = (*to, shown.clone());
            view.carried = Some(carried);
            if let Err(why) = lay(editor, view_key, &shown, to) {
                editor.views.area.view_mut(view_key).carried = None;
                editor.warn(why);
            }
        }
        _ => put_back(editor, carried),
    }
}

fn put_back(editor: &mut Editor, carried: Carried) {
    if let Some(laid) = carried.laid
        && tools::last_step(editor).is_some_and(|last| last.step == laid.step)
    {
        editor.take_back_step();
    }
}

/// Keeps what the drag in hand carries as it stands, once the drag moves.
fn take_hold(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    if view.carried.is_some() {
        return;
    }
    let held: Vec<HeldNode> = match &view.drag {
        Some(
            AreaDrag::Move { moved: true, .. } | AreaDrag::Turn { .. } | AreaDrag::Scale { .. },
        ) => (selected_nodes(editor, frame).iter())
            .map(|node| frame.held(node))
            .collect(),
        Some(AreaDrag::Handle { node, .. }) => vec![node.clone()],
        _ => return,
    };
    let modules = held.into_iter().filter_map(|node| {
        let was = frame.module(&frame.place_of(editor, &node)?)?.clone();
        Some(CarriedModule { node, was })
    });
    let carried = Carried {
        modules: modules.collect(),
        scope: frame.reader.scope().clone(),
        area: frame.canvas.area().clone(),
        piece: editor.selection.piece(),
        laid: None,
        is_coming: false,
        left: None,
    };
    editor.views.area.view_mut(view_key).carried = Some(carried);
}

fn dragged_to(editor: &Editor, view_key: &str, frame: &AreaFrame, fine: bool) -> Option<DraggedTo> {
    let view = editor.views.area.view(view_key);
    if let Some(AreaDrag::Scale { from, .. }) = &view.drag {
        let at = (frame.response.ctx).input(|i| i.pointer.interact_pos())?;
        return Some(DraggedTo::Scaled {
            by: gizmo::scaled_by(at - *from),
            fine,
        });
    }
    let to = carried_ground(editor, view_key, frame)?;
    match view.drag.as_ref()? {
        AreaDrag::Move {
            from,
            moved: true,
            along,
        } => {
            let by = snapped_delta(*from, to, fine);
            let (dx, dy) = along.map_or(by, |axis| axis.keep(by));
            Some(DraggedTo::By { dx, dy })
        }
        AreaDrag::Turn { about, from } => Some(DraggedTo::Turned {
            by: gizmo::turned_by(*about, *from, to, fine),
        }),
        AreaDrag::Handle { handle, from, .. } => Some(DraggedTo::Reshaped {
            handle: *handle,
            from: *from,
            to,
            fine,
        }),
        _ => None,
    }
}

/// The ground under the pointer as it lay when the drag took hold.
pub(super) fn carried_ground(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> Option<Pos<Meters>> {
    let Some(carried) = &editor.views.area.view(view_key).carried else {
        return frame.drag_ground();
    };
    let at = frame.response.ctx.input(|i| i.pointer.interact_pos())?;
    frame.canvas.over(carried.area.clone()).to_ground(at)
}

/// Has the scene `shown` hold what is carried as dragged `to`; why not, where it can't be dragged
/// there.
fn lay(
    editor: &mut Editor,
    view_key: &str,
    shown: &AreaSnapshot,
    to: DraggedTo,
) -> Result<(), String> {
    let Some(carried) = &mut editor.views.area.view_mut(view_key).carried else {
        return Ok(());
    };
    let left: Vec<AreaModule> = (carried.modules.iter())
        .map(|module| to.leaves(&module.was, carried.piece))
        .collect::<Result<_, String>>()?;
    carried.is_coming = true;
    let version = (carried.modules.first()).map_or(shown.version, |module| module.node.version());
    let (view_key, bundle) = (view_key.to_owned(), shown.bundle.clone());
    let shown = shown.clone();
    editor.once_told(&bundle, version, move |editor| {
        let view = editor.views.area.view_mut(&view_key);
        let Some(mut carried) = view.carried.take() else {
            return;
        };
        carried.is_coming = false;
        let carried = lay_modules(editor, &shown, carried, left, to);
        // Left there, it is done with, whether or not the scene could hold it.
        if (carried.left.as_ref()).is_some_and(|(left_at, _)| *left_at == to) {
            return;
        }
        editor.views.area.view_mut(&view_key).carried = Some(carried);
        settle(editor, &view_key);
    });
    Ok(())
}

fn lay_modules(
    editor: &mut Editor,
    shown: &AreaSnapshot,
    mut carried: Carried,
    left: Vec<AreaModule>,
    to: DraggedTo,
) -> Carried {
    let stand: Result<Vec<String>, _> = (carried.modules.iter())
        .map(|module| editor.stands(&module.node))
        .collect();
    let stand = match stand {
        Ok(stand) => stand,
        Err(why) => {
            editor.warn(why);
            return carried;
        }
    };
    let Some(reader) = editor.reader() else {
        return carried;
    };
    let left: Result<Vec<AreaModule>, _> = (left.iter())
        .map(|module| rescoped(module, &carried.scope, reader.scope()))
        .collect();
    let Ok(left) = left else {
        return carried;
    };
    let edit = nodes::scene_edit(editor, &shown.bundle, |scene| {
        for (node, module) in stand.iter().zip(left) {
            *scene.module_mut(node)? = module;
        }
        let done = match to {
            DraggedTo::By { .. } => "moved",
            DraggedTo::Turned { .. } => "turned",
            DraggedTo::Scaled { .. } => "scaled",
            DraggedTo::Reshaped { .. } => {
                let module = scene.module_mut(stand.first()?)?;
                return Some(format!("Reshape {}", shown.label(module)));
            }
        };
        let what = shapes::nodes_label(scene, &stand, reader.as_ref(), shown.names.as_ref())?;
        Some(format!("{what} {done}"))
    });
    let Some(mut edit) = edit else {
        return carried;
    };
    let label = edit.label.clone();
    let is_last = |step: u64| tools::last_step(editor).is_some_and(|last| last.step == step);
    if let Some(laid) = carried.laid.as_ref().filter(|laid| is_last(laid.step)) {
        edit = edit.amending(&laid.label);
    }
    if !editor.apply(edit) {
        return carried;
    }
    let version =
        (editor.project.as_ref()).and_then(|project| project.files.scene_version(&shown.bundle));
    if let Some(version) = version {
        for (module, node) in carried.modules.iter_mut().zip(stand) {
            module.node = HeldNode::new(&shown.bundle, node, version);
        }
        let mut views = editor.views.area.views.values_mut();
        let view = views.find(|view| view.bundle == shown.bundle);
        // What the drag did to it itself doesn't end the drag.
        if let Some(AreaDrag::Handle { node, .. }) = view.and_then(|view| view.drag.as_mut())
            && let [module] = carried.modules.as_slice()
        {
            *node = module.node.clone();
        }
    }
    if let Some(last) = tools::last_step(editor) {
        carried.laid = Some(LaidByDrag {
            to,
            step: last.step,
            label,
        });
    }
    carried
}
