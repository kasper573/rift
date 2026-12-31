//! Panels and the cards inside them: a card of related fields and its heading, the body a panel
//! clips to, the hairline between panels and the resizable column of a sidebar.

use std::hash::Hash;
use std::ops::RangeInclusive;

use egui::{
    Align, CursorIcon, Id, Key, Layout, Pos2, Rect, Response, Sense, Stroke, Ui, UiBuilder, Vec2,
};

use crate::controls;
use crate::face;
use crate::face::TextRole;
use crate::glyph::Mark;
use crate::{ink, sheet, space, theme};

/// The frame of a card, picked out when it is `selected`.
pub fn tile(selected: bool) -> egui::Frame {
    let (fill, border) = card_ink(selected);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 8))
}

/// A card of a list the player picks one of, filling `rect`, under the pointer or `lit`, and
/// picked out by a thicker edge and a bar down its left when `selected`, so the pick never rests
/// on colour alone. What the card shows is laid over it.
pub fn choice_card(ui: &mut Ui, rect: Rect, id: Id, selected: bool, lit: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let lit = lit || response.hovered();
    let fill = if selected {
        ink::LIGHT
    } else if lit {
        ink::ink_wash(0.05)
    } else {
        ink::ink_wash(0.02)
    };
    let edge = if selected {
        Stroke::new(2.5, ink::INK)
    } else {
        Stroke::new(1.0, ink::ink_wash(0.3))
    };
    let painter = ui.painter();
    painter.rect(rect, RADIUS, fill, edge, egui::StrokeKind::Inside);
    if selected {
        let bar = Rect::from_min_size(
            rect.min + Vec2::new(2.5, 8.0),
            Vec2::new(4.0, rect.height() - 16.0),
        );
        painter.rect_filled(bar, 2.0, ink::OCHRE);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A place in a list of cards the player may fill, filling `rect`: a dashed outline round
/// `label`, lit under the pointer or when `lit`.
pub fn open_card(ui: &mut Ui, rect: Rect, id: Id, label: &str, lit: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let lit = lit || response.hovered();
    let painter = ui.painter();
    if lit {
        painter.rect_filled(rect, RADIUS, ink::ink_wash(0.05));
    }
    crate::paint::dashed_rect(
        painter,
        rect,
        Stroke::new(1.0, ink::ink_wash(0.4)),
        5.0,
        4.0,
    );
    let mark = Rect::from_center_size(
        Pos2::new(rect.min.x + 22.0, rect.center().y),
        Vec2::splat(10.0),
    );
    Mark::Plus.paint(painter, mark, ink::INK2);
    painter.text(
        Pos2::new(mark.max.x + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        face::Face::Book.id(16.0),
        ink::INK2,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A tile across the width available, picked out when it is `selected`.
pub fn tile_across<R>(
    ui: &mut Ui,
    selected: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    tile(selected).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    })
}

/// A tile under its `name`.
pub fn titled_tile<R>(
    ui: &mut Ui,
    selected: bool,
    name: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    tile_across(ui, selected, |ui| {
        title(ui, name);
        space::under_heading(ui);
        add(ui)
    })
}

/// A card's heading: its title, a subtitle at the right and a menu behind its more mark.
pub fn header(ui: &mut Ui, title: &str, subtitle: &str, menu: impl FnOnce(&mut Ui)) -> Response {
    header_with(ui, |ui| titled(ui, title), subtitle, menu)
}

/// A card's heading whose title is drawn by `title`, for one that is more than a name.
pub fn header_with(
    ui: &mut Ui,
    title: impl FnOnce(&mut Ui),
    subtitle: &str,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    heading(ui, title, subtitle, |ui| {
        ui.menu_button(Mark::More.text(16.0).color(theme::FAINT), menu);
    })
}

pub fn title(ui: &mut Ui, title: &str) -> Response {
    heading(ui, |ui| titled(ui, title), "", |_| {})
}

/// A card's heading with a subtitle at its right and nothing behind it.
pub fn subtitled(ui: &mut Ui, title: &str, subtitle: &str) -> Response {
    heading(ui, |ui| titled(ui, title), subtitle, |_| {})
}

/// A card's heading with a subtitle at its right and `actions` behind it.
pub fn subtitled_with(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    actions: impl FnOnce(&mut Ui),
) -> Response {
    heading(ui, |ui| titled(ui, title), subtitle, actions)
}

/// A box sunk into a panel, holding a list or text that is read rather than typed into.
pub fn well() -> egui::Frame {
    crate::input::frame().inner_margin(8.0)
}

/// Text to read or copy as it is, such as a path or a report.
pub fn code_block(ui: &mut Ui, text: &str) {
    well().show(ui, |ui| {
        ui.add(egui::Label::new(face::mono(text).size(12.5)).selectable(true));
    });
}

/// The body of a panel filling `rect`, top down and clipped to it.
pub fn body<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut body = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    body.set_clip_rect(rect.intersect(ui.clip_rect()));
    let inner = add(&mut body);
    // Only `rect` is taken, so what overflows it for a frame, such as a scroll bar appearing,
    // never widens a resizable panel the body sits in.
    ui.advance_cursor_after_rect(rect);
    inner
}

/// Draws `add` while it is in view. Out of view it only takes the room it took when last drawn at
/// this width, as what a long list or form holds out of sight would otherwise cost every frame.
/// `id` names the place it is drawn at, and `version` is another once something else may be drawn
/// there. While a popup is open everything is drawn, as is what the keyboard is in or may come to,
/// since both are lost once their widget goes undrawn.
pub fn in_view<R>(
    ui: &mut Ui,
    (id, version): (Id, u64),
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let drawn_as = (version, ui.available_width());
    let last = ui.data(|data| data.get_temp::<((u64, f32), Rect, Option<f32>)>(id));
    if let Some((last_as, last, held)) = last
        && last_as == drawn_as
        && !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, last.size()))
        && !crate::menu::any_open(ui.ctx())
        && !keys_may_reach(ui, last)
    {
        let room = ui.allocate_response(last.size(), Sense::hover());
        if let Some(held) = held {
            space::hold(ui, held);
        }
        return egui::InnerResponse::new(None, room);
    }
    let drawn = ui.scope(add);
    let held = space::held(ui);
    ui.data_mut(|data| data.insert_temp(id, (drawn_as, drawn.response.rect, held)));
    egui::InnerResponse::new(Some(drawn.inner), drawn.response)
}

/// Whether the keyboard is in what was last drawn in `rect`, or may come to it in this pass: a key
/// moves it, or it was given to something the pass before didn't draw.
fn keys_may_reach(ui: &Ui, rect: Rect) -> bool {
    let moves = |input: &egui::InputState| MOVES.iter().any(|&key| input.key_pressed(key));
    if ui.input(moves) {
        return true;
    }
    let Some(focused) = ui.memory(|memory| memory.focused()) else {
        return false;
    };
    let drawn = ui
        .ctx()
        .viewport(|viewport| viewport.prev_pass.widgets.get(focused).map(|at| at.rect));
    drawn.is_none_or(|drawn| rect.expand(1.0).contains_rect(drawn))
}

/// The keys that move the keyboard from one widget to another.
const MOVES: [Key; 5] = [
    Key::Tab,
    Key::ArrowUp,
    Key::ArrowDown,
    Key::ArrowLeft,
    Key::ArrowRight,
];

/// The body of a panel filling the room left in it, top down and clipped to it.
pub fn rest<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let rect = ui.available_rect_before_wrap();
    body(ui, rect, add)
}

/// The room left in a panel parted in two side by side, the first `width` wide, with the hairline
/// between them drawn: each to fill with `body`.
pub fn split(ui: &Ui, width: f32) -> [Rect; 2] {
    let rect = ui.available_rect_before_wrap();
    let width = width.min(rect.width());
    let left = Rect::from_min_size(rect.min, Vec2::new(width, rect.height()));
    let right = Rect::from_min_max(egui::pos2(left.right() + SPLIT_GAP, rect.top()), rect.max);
    divide(
        ui,
        left.expand2(Vec2::new(SPLIT_GAP / 2.0, 0.0)),
        Edge::Right,
    );
    [left, right]
}

const SPLIT_GAP: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Left, Edge::Bottom, Edge::Right, Edge::Top];

    /// The edge a panel along this one shares with the rest of the room.
    pub fn inner(self) -> Edge {
        match self {
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Edge::Top => "Dock at the top",
            Edge::Bottom => "Dock at the bottom",
            Edge::Left => "Dock at the left",
            Edge::Right => "Dock at the right",
        }
    }
}

/// A button for each edge of the room a panel can stand along, that it is `at` lit: where each
/// stands.
pub fn dock_buttons(ui: &mut Ui, at: &mut Edge) -> [(Edge, Rect); 4] {
    Edge::ALL.map(|edge| {
        let size = egui::Vec2::splat(controls::CONTROL_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let lit = *at == edge;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), lit, edge.name())
        });
        let color = if lit { ink::RUBRIC } else { ink::INK2 };
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, controls::RADIUS, ink::ink_wash(0.08));
        }
        let room = Rect::from_center_size(rect.center(), egui::vec2(16.0, 13.0));
        painter.rect_stroke(room, 2.0, Stroke::new(1.2, color), egui::StrokeKind::Inside);
        let (across, down) = (room.width() * DOCKED_SHARE, room.height() * DOCKED_SHARE);
        let docked = match edge {
            Edge::Top => room.with_max_y(room.top() + down),
            Edge::Bottom => room.with_min_y(room.bottom() - down),
            Edge::Left => room.with_max_x(room.left() + across),
            Edge::Right => room.with_min_x(room.right() - across),
        };
        painter.rect_filled(docked, 2.0, color);
        if response.has_focus() {
            controls::focus_ring(painter, rect, controls::RADIUS);
        }
        let response = response.on_hover_text(edge.name());
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *at = edge;
        }
        (edge, rect)
    })
}

/// How much of the room the picture of a docked panel takes.
const DOCKED_SHARE: f32 = 0.4;

/// The hairline at a panel's `edge`, parting it from the one beside it.
pub fn divide(ui: &Ui, panel: Rect, edge: Edge) {
    let stroke = Stroke::new(1.0, ink::ink_wash(0.35));
    let painter = ui.painter();
    match edge {
        Edge::Top => painter.hline(panel.x_range(), panel.top() + 0.5, stroke),
        Edge::Bottom => painter.hline(panel.x_range(), panel.bottom() - 0.5, stroke),
        Edge::Left => painter.vline(panel.left() + 0.5, panel.y_range(), stroke),
        Edge::Right => painter.vline(panel.right() - 0.5, panel.y_range(), stroke),
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// A panel along the `side` of the room left whose inner edge the pointer pulls, `size` deep until
/// it is pulled and always within `range`. The edge is no stop for the keys, which can't pull it.
pub fn resizable<R>(
    ui: &mut Ui,
    id: Id,
    side: Edge,
    size: f32,
    range: RangeInclusive<f32>,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let room = ui.available_rect_before_wrap();
    let pulled: Option<f32> = ui.data(|data| data.get_temp(id));
    let within = |size: f32| size.min(*range.end()).max(*range.start());
    let size = within(pulled.unwrap_or(size));
    let panel = match side {
        Edge::Top => egui::Panel::top(id),
        Edge::Bottom => egui::Panel::bottom(id),
        Edge::Left => egui::Panel::left(id),
        Edge::Right => egui::Panel::right(id),
    };
    let shown = panel
        .exact_size(size)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(ui, add);
    let rect = shown.response.rect;
    let (edge, cursor) = match side {
        Edge::Top => (rect.with_min_y(rect.bottom()), CursorIcon::ResizeVertical),
        Edge::Bottom => (rect.with_max_y(rect.top()), CursorIcon::ResizeVertical),
        Edge::Left => (rect.with_min_x(rect.right()), CursorIcon::ResizeHorizontal),
        Edge::Right => (rect.with_max_x(rect.left()), CursorIcon::ResizeHorizontal),
    };
    let reach = ui.style().interaction.resize_grab_radius_side;
    let grip = ui.interact(edge.expand(reach), id.with("edge"), Sense::DRAG);
    if let Some(at) = grip.interact_pointer_pos().filter(|_| grip.dragged()) {
        let size = within(match side {
            Edge::Top => at.y - room.top(),
            Edge::Bottom => room.bottom() - at.y,
            Edge::Left => at.x - room.left(),
            Edge::Right => room.right() - at.x,
        });
        ui.data_mut(|data| data.insert_temp(id, size));
        ui.ctx().request_repaint();
    }
    if grip.hovered() || grip.dragged() {
        let stroke = ui.visuals().widgets.hovered.fg_stroke;
        ui.painter()
            .line_segment([edge.left_top(), edge.right_bottom()], stroke);
    }
    grip.on_hover_and_drag_cursor(cursor);
    shown
}

/// A resizable column on one `side` of its window, its inner edge drawn.
pub fn column(ui: &mut Ui, id: impl Hash + std::fmt::Debug, side: Side, add: impl FnOnce(&mut Ui)) {
    let id = egui::Id::new(("column", id));
    let (edge, divider) = match side {
        Side::Left => (Edge::Left, Edge::Right),
        Side::Right => (Edge::Right, Edge::Left),
    };
    let column = resizable(ui, id, edge, 360.0, 260.0..=720.0, |ui| rest(ui, add));
    divide(ui, column.response.rect, divider);
    // What stands beside a column may want more room than is left, and would draw over it.
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}

/// The page of what a view shows, down the left of it: resizable, and to begin with the larger
/// share of the room.
pub fn page_column(ui: &mut Ui, id: impl Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui)) {
    let room = ui.available_width();
    let widest = (room - LEAST_BESIDE).max(LEAST_PAGE);
    let column = resizable(
        ui,
        egui::Id::new(("column", id)),
        Edge::Left,
        room * PAGE_SHARE,
        LEAST_PAGE..=widest,
        |ui| rest(ui, add),
    );
    divide(ui, column.response.rect, Edge::Right);
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}

/// Lays out with `add` what of a page has all the room but for what stands beside the page, which
/// keeps no more than it needs.
pub fn whole_column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let room = ui.available_width();
    let widest = (room - LEAST_BESIDE).max(LEAST_PAGE);
    let column = resizable(
        ui,
        egui::Id::new("whole column"),
        Edge::Left,
        room - BESIDE_WHOLE,
        LEAST_PAGE..=widest,
        |ui| rest(ui, add),
    );
    divide(ui, column.response.rect, Edge::Right);
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}

const BESIDE_WHOLE: f32 = 350.0;
const PAGE_SHARE: f32 = 0.62;
const LEAST_PAGE: f32 = 420.0;
// A card shows whole beside a page, whatever the window: its margins and a scrollbar stand round it.
const LEAST_BESIDE: f32 = crate::card::WIDTH + 40.0;

/// What is told of the thing a view shows, along the foot of it: a resizable band whose `body`
/// works on `state`.
pub fn told_below<S>(ui: &mut Ui, state: &mut S, id: &str, body: impl FnOnce(&mut S, &mut Ui)) {
    let room = ui.available_height();
    let band = resizable(
        ui,
        egui::Id::new(("told below", id)),
        Edge::Bottom,
        room * 0.4,
        60.0..=(room * 0.7).max(60.0),
        |ui| rest(ui, |ui| scrolled(ui, |ui| body(state, ui))),
    );
    divide(ui, band.response.rect, Edge::Top);
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}

/// What a column holds, scrolling when it outgrows it.
pub fn scrolled(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    scrolled_to_edges(ui, |ui| {
        egui::Frame::new().inner_margin(PADDING).show(ui, |ui| {
            space::starts(ui);
            add(ui);
        });
    });
}

/// What fills the room there is to its edges, scrolling when it outgrows it. What it holds is as
/// wide with the bar as without: a picture that is taller the wider it is would else outgrow the
/// room only while the bar is away, and come and go with it for ever.
pub fn scrolled_to_edges(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let room = ui.available_width() - ui.spacing().scroll.allocated_width();
    egui::ScrollArea::vertical()
        .id_salt("column")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(room);
            add(ui);
        });
}

/// The cross that closes a window, at `rect`.
pub fn close_button(ui: &mut Ui, id: Id, rect: Rect, said: &str) -> Response {
    let response = ui.interact(rect, id.with("close"), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), said));
    sheet::cross(ui.painter(), rect, response.hovered());
    response
}

/// Which corner a resize grip sits in: the bottom right unless there is no room to pull there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GripCorner {
    BottomRight,
    TopRight,
}

/// The grip in a window's curled corner that resizes it, which a screen reader calls `name`.
pub fn corner_grip(ui: &mut Ui, id: Id, curl: Rect, name: &str) -> Response {
    let response = ui
        .interact(curl, id.with("grip"), Sense::drag())
        .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ResizeHandle, ui.is_enabled(), name)
    });
    response
}

/// A grip in a slip's `at` corner that resizes it, hatched to show where to take hold.
pub fn grip(ui: &mut Ui, id: Id, name: &str, slip: Rect, at: GripCorner) -> Response {
    let size = GRIP;
    let (corner, cursor) = match at {
        GripCorner::BottomRight => (
            Rect::from_min_max(slip.max - Vec2::splat(size), slip.max),
            egui::CursorIcon::ResizeNwSe,
        ),
        GripCorner::TopRight => (
            Rect::from_min_max(
                Pos2::new(slip.max.x - size, slip.min.y),
                Pos2::new(slip.max.x, slip.min.y + size),
            ),
            egui::CursorIcon::ResizeNeSw,
        ),
    };
    let response = ui
        .interact(corner, id.with("grip"), Sense::drag())
        .on_hover_cursor(cursor);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ResizeHandle, ui.is_enabled(), name)
    });
    let color = if response.hovered() || response.dragged() {
        ink::INK
    } else {
        ink::INK3
    };
    let (tip, down) = match at {
        GripCorner::BottomRight => (corner.max - Vec2::splat(3.0), -1.0),
        GripCorner::TopRight => (corner.right_top() + Vec2::new(-3.0, 3.0), 1.0),
    };
    let mut reach = 3.0;
    while reach <= size - 3.0 {
        ui.painter().line_segment(
            [
                tip - Vec2::new(reach, 0.0),
                tip + Vec2::new(0.0, down * reach),
            ],
            Stroke::new(1.0, color),
        );
        reach += 4.0;
    }
    response
}

/// The room between a column's edge and what it holds.
pub const PADDING: egui::Margin = egui::Margin::symmetric(10, 8);

const RADIUS: f32 = 4.0;
const GRIP: f32 = 14.0;

fn card_ink(selected: bool) -> (egui::Color32, egui::Color32) {
    if selected {
        (theme::ACCENT_SOFT, theme::ACCENT)
    } else {
        (theme::INPUT, theme::BORDER)
    }
}

fn titled(ui: &mut Ui, title: &str) {
    ui.add(
        egui::Label::new(theme::strong(title).monospace())
            .truncate()
            .show_tooltip_when_elided(false),
    );
}

/// A card's heading: `trailing` and the subtitle at its right, the title in the room they leave.
fn heading(
    ui: &mut Ui,
    title: impl FnOnce(&mut Ui),
    subtitle: &str,
    trailing: impl FnOnce(&mut Ui),
) -> Response {
    controls::pressable(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(ui.spacing().interact_size.y);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                trailing(ui);
                if !subtitle.is_empty() {
                    ui.label(TextRole::Band.widget_text(subtitle, theme::MUTED));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), title);
            });
        })
    })
    .response
}

/// A view's right panel: the inspector of what is selected inside it. A resizable column on the
/// right of its window, whose `body` works on `state`.
pub fn inspector<S>(ui: &mut Ui, state: &mut S, id: &str, body: impl FnOnce(&mut S, &mut Ui)) {
    column(ui, ("inspector", id), Side::Right, |ui| {
        sheet::tabs(
            ui,
            sheet::TabSize::Sub,
            &[sheet::Tab::new((), "Inspector")],
            &mut (),
            ui.available_width(),
        );
        scrolled(ui, |ui| body(state, ui));
    });
}

/// The row a view works on, laid out on the left of its window.
pub fn left_scrolled(ui: &mut Ui, id: &str, body: impl FnOnce(&mut Ui)) {
    column(ui, ("left scrolled", id), Side::Left, |ui| {
        scrolled(ui, body)
    });
}
