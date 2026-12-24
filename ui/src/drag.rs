//! What a press takes hold of, and what a drag carries from one widget to another.

use egui::{Context, DragAndDrop, PointerButton, Pos2, Response};

/// What the press under way on `response`, or the one that ended this frame, went down on, as
/// `at` tells what lies at a point. Asked every frame, as only the frame of the press itself can
/// tell: a drag is told from a click once the pointer has moved or waited a while, and by then the
/// pointer has left a small handle behind, or a handle that moves has left the pointer.
pub fn pressed_on<T: Clone + Send + Sync + 'static>(
    response: &Response,
    at: impl FnOnce(Pos2) -> Option<T>,
) -> Option<T> {
    let id = response.id.with("pressed on");
    let gui = &response.ctx;
    let held = response.is_pointer_button_down_on();
    let pressed = gui.input(|input| {
        let pressed = held && input.pointer.button_pressed(PointerButton::Primary);
        pressed.then(|| input.pointer.press_origin()).flatten()
    });
    if let Some(pressed) = pressed {
        let taken = at(pressed);
        gui.data_mut(|data| match taken {
            Some(taken) => _ = data.insert_temp(id, taken),
            None => data.remove::<T>(id),
        });
    } else if !(held || response.clicked() || response.drag_stopped()) {
        gui.data_mut(|data| data.remove::<T>(id));
    }
    gui.data(|data| data.get_temp(id))
}

/// Which of `handles`, each with where it stands, is the nearest within `reach` of `pointer`.
pub fn nearest<T>(
    handles: impl IntoIterator<Item = (T, Pos2)>,
    pointer: Pos2,
    reach: f32,
) -> Option<T> {
    let handles = handles.into_iter();
    let near = handles.map(|(handle, at)| (handle, at.distance(pointer)));
    let near = near.filter(|(_, distance)| *distance <= reach);
    let nearest = near.min_by(|(_, a), (_, b)| a.total_cmp(b));
    nearest.map(|(handle, _)| handle)
}

pub fn carry<T: Send + Sync + 'static>(gui: &Context, carried: T) {
    DragAndDrop::set_payload(gui, carried);
}

pub fn carried<T: Clone + Send + Sync + 'static>(gui: &Context) -> Option<T> {
    DragAndDrop::payload::<T>(gui).map(|carried| (*carried).clone())
}

/// What was let go of over the widget this frame, if anything; taking it leaves nothing for
/// whatever else lies under the pointer.
pub fn dropped<T: Clone + Send + Sync + 'static>(response: &Response) -> Option<T> {
    let carried = (*response.dnd_release_payload::<T>()?).clone();
    DragAndDrop::clear_payload(&response.ctx);
    Some(carried)
}
