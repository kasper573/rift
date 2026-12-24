//! A group of controls that is one stop of the Tab key: Tab goes from group to group, and the
//! arrows go on inside one.

use std::fmt::Debug;
use std::hash::Hash;

use egui::{Context, Event, FocusDirection, Id, InputState, Key, LayerId, Memory, Popup, Rect, Ui};

use crate::keys;

/// Draws `body` as one stop of the Tab key. Tab and Shift+Tab pass over all of it, it is entered at
/// the control last used in it, or at its first, and ↑ and ↓ step through its controls in the
/// order they are drawn in. Those two keys are the group's, so it holds only controls with no use
/// for them: boxes of one line, sliders, buttons and dropdowns, whose open menu keeps its arrows.
pub fn group<R>(ui: &mut Ui, salt: impl Hash + Debug, body: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.id().with(("tab stop", salt));
    let ends = Ends {
        first: id.with("first"),
        last: id.with("last"),
        layer: ui.layer_id(),
    };
    let ctx = ui.ctx().clone();
    let was: Option<Stop> = ctx.data(|data| data.get_temp(id));
    let held = was.and_then(|was| in_hand(&ctx).filter(|&at| ends.hold(&ctx, was.rect, at)));
    let entered_at = was.and_then(|was| was.at.filter(|&at| ends.hold(&ctx, was.rect, at)));
    let asked = held.and_then(|member| Some((member, ctx.input(asked_by)?)));
    let steps = !Popup::is_any_open(&ctx);
    let mut leaves = false;
    let mut stepped_down_from = None;
    let mut fell_in = false;
    ctx.memory_mut(|memory| {
        match asked {
            // Whether Tab moves on from the control in hand is egui's to say, by the keys that
            // control keeps: the group's first end, given the focus for a moment, answers as the
            // control would have.
            Some((member, Asked::On)) => {
                memory.request_focus(ends.first);
                ends.reach(memory, ends.first);
                leaves = !memory.has_focus(ends.first);
                if leaves {
                    ends.reach(memory, ends.last);
                } else {
                    memory.request_focus(member);
                }
            }
            Some((member, Asked::Down)) if steps => {
                memory.move_focus(FocusDirection::Next);
                stepped_down_from = Some(member);
            }
            Some((_, Asked::Up)) if steps => memory.move_focus(FocusDirection::Previous),
            _ => {}
        }
        ends.reach(memory, ends.first);
        if memory.has_focus(ends.first) {
            memory.move_focus(FocusDirection::None);
            match entered_at {
                Some(at) => memory.request_focus(at),
                None => {
                    memory.surrender_focus(ends.first);
                    memory.move_focus(FocusDirection::Next);
                    fell_in = true;
                }
            }
        }
    });
    let drawn = ui.scope(body);
    let rect = drawn.response.rect;
    let back_at = stepped_down_from.or(entered_at.filter(|&at| ends.hold(&ctx, rect, at)));
    ctx.memory_mut(|memory| {
        ends.reach(memory, ends.last);
        if !memory.has_focus(ends.last) {
            return;
        }
        match (leaves || fell_in, back_at) {
            (true, _) => {
                memory.move_focus(FocusDirection::Next);
                ends.reach(memory, ends.last);
            }
            (false, Some(at)) => memory.request_focus(at),
            (false, None) => memory.request_focus(ends.first),
        }
    });
    let at = in_hand(&ctx)
        .filter(|&at| ends.hold(&ctx, rect, at))
        .or(was.and_then(|was| was.at));
    ctx.data_mut(|data| data.insert_temp(id, Stop { rect, at }));
    drawn.inner
}

/// A group as it was drawn last: where it stood, and the control of it last in hand.
#[derive(Clone, Copy)]
struct Stop {
    rect: Rect,
    at: Option<Id>,
}

/// The two ends of a group, which take the focus as controls do without being any: what comes into
/// the group lands on one, and what leaves it is handed on from one.
#[derive(Clone, Copy)]
struct Ends {
    first: Id,
    last: Id,
    layer: LayerId,
}

impl Ends {
    /// Whether `widget` is a control of the group, which stands at `rect`.
    fn hold(self, ctx: &Context, rect: Rect, widget: Id) -> bool {
        widget != self.first
            && widget != self.last
            && keys::drawn(ctx, widget).is_some_and(|drawn| {
                drawn.layer_id == self.layer && rect.contains(drawn.rect.center())
            })
    }

    /// Has the walk of the focus come by `end`, as it comes by a control.
    fn reach(self, memory: &mut Memory, end: Id) {
        memory.interested_in_focus(end, self.layer);
    }
}

enum Asked {
    On,
    Down,
    Up,
}

fn asked_by(input: &InputState) -> Option<Asked> {
    let asks = |event: &Event| match event {
        Event::Key {
            key: Key::Tab,
            pressed: true,
            ..
        } => Some(Asked::On),
        Event::Key {
            key: Key::ArrowDown,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.any() => Some(Asked::Down),
        Event::Key {
            key: Key::ArrowUp,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.any() => Some(Asked::Up),
        _ => None,
    };
    input.events.iter().filter_map(asks).next_back()
}

fn in_hand(ctx: &Context) -> Option<Id> {
    ctx.memory(|memory| memory.focused())
}
