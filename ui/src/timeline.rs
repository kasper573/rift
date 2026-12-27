//! Things laid along a length of time, one on a row: bars that start and end, or keys at moments,
//! under one playhead. A bar is moved by its middle and stretched by its ends, a key is dragged, and
//! a click anywhere on the track moves the playhead.

use egui::{
    Align2, CursorIcon, EventFilter, Id, Key, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};

use crate::controls;
use crate::face::TextRole;
use crate::glyph::Mark;
use crate::{ink, theme};

pub struct Timeline<'a> {
    pub id: Id,
    /// How long it is, in seconds.
    pub lasts: f32,
    pub playhead: f32,
    pub rows: &'a [TimelineRow<'a>],
}

pub struct TimelineRow<'a> {
    pub name: &'a str,
    pub mark: Mark,
    pub open: bool,
    /// Whether it is seen, for one that can be hidden.
    pub seen: Option<bool>,
    pub holds: TimelineHolds<'a>,
}

#[derive(Clone, Copy)]
pub enum TimelineHolds<'a> {
    Bar {
        from: f32,
        to: f32,
        said: &'a str,
    },
    /// Keys at their moments, each with what it says beside it.
    Keys(&'a [(f32, String)]),
}

/// What was done on a timeline, told once it is let go of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimelineAct {
    Seek(f32),
    Open(usize),
    /// Shows a hidden row, or hides a seen one.
    Turn(usize),
    Bar {
        row: usize,
        from: f32,
        to: f32,
    },
    Key {
        row: usize,
        key: usize,
        at: f32,
    },
}

pub struct TimelineShown {
    pub rect: Rect,
    pub playhead: Rect,
    pub rows: Vec<TimelineRowShown>,
    pub act: Option<TimelineAct>,
    /// Whether one of its rows has the keyboard.
    pub focused: bool,
}

pub struct TimelineRowShown {
    pub name: Rect,
    pub eye: Option<Rect>,
    pub bar: Option<Rect>,
    pub keys: Vec<Rect>,
}

/// The least a bar is stretched to, and what a drag lands on.
const SHORTEST: f32 = 0.05;
const STEP: f32 = 0.01;

impl Timeline<'_> {
    pub fn show(self, ui: &mut Ui) -> TimelineShown {
        let eyes = self.rows.iter().any(|row| row.seen.is_some());
        let size = Vec2::new(
            ui.available_width(),
            RULER + ROW * self.rows.len().max(1) as f32,
        );
        let (whole, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut rect = whole;
        if eyes {
            rect.min.x += EYES;
        }
        let track = Rect::from_min_max(
            Pos2::new(rect.left() + NAMES, rect.top()),
            Pos2::new(rect.right() - PAD, rect.bottom()),
        );
        let lasts = self.lasts.max(SHORTEST);
        let x_of = |at: f32| track.left() + at / lasts * track.width();
        let time_at = |x: f32| ((x - track.left()) / track.width() * lasts).clamp(0.0, lasts);
        let painter = ui.painter_at(whole.expand(2.0));
        painter.rect_stroke(
            rect,
            controls::RADIUS,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        let step = tick(lasts, track.width());
        let mut at = 0.0;
        while at <= lasts + 1e-4 {
            let x = x_of(at);
            painter.vline(
                x,
                (rect.top() + RULER)..=rect.bottom(),
                Stroke::new(1.0, ink::ink_wash(0.06)),
            );
            painter.text(
                Pos2::new(x, rect.top() + RULER / 2.0),
                Align2::CENTER_CENTER,
                format!("{}s", rounded(at, 100.0)),
                TextRole::Small.font_id(),
                ink::INK3,
            );
            at += step;
        }

        let mut act = None;
        let ruler = Rect::from_min_max(
            Pos2::new(track.left(), rect.top()),
            Pos2::new(track.right(), rect.top() + RULER),
        );
        let ruled = ui.interact(ruler, self.id.with("ruler"), Sense::click_and_drag());
        if let Some(at) = ruled.interact_pointer_pos() {
            act = Some(TimelineAct::Seek(snapped(time_at(at.x))));
        }

        let mut focused = false;
        let mut shown = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            let top = rect.top() + RULER + ROW * index as f32;
            let line = Rect::from_min_max(
                Pos2::new(rect.left(), top),
                Pos2::new(rect.right(), top + ROW),
            );
            painter.hline(line.x_range(), top, Stroke::new(1.0, theme::BORDER));
            let mut eye = None;
            if let Some(seen) = row.seen {
                let at = Rect::from_center_size(
                    Pos2::new(whole.left() + EYES / 2.0 - 3.0, line.center().y),
                    Vec2::splat(20.0),
                );
                let turned = ui.interact(at, self.id.with(("eye", index)), Sense::click());
                let said = if seen { "Hide" } else { "Show" };
                turned.widget_info(|| {
                    let said = format!("{said} {} in this preview", row.name);
                    WidgetInfo::labeled(WidgetType::Button, true, said)
                });
                let mark = if seen { Mark::Eye } else { Mark::EyeSlash };
                let color = if turned.hovered() || !seen {
                    ink::INK
                } else {
                    ink::INK3
                };
                mark.paint(&painter, at.shrink(2.0), color);
                if turned.clicked() {
                    act = Some(TimelineAct::Turn(index));
                }
                eye = Some(at);
            }
            let name = Rect::from_min_max(line.min, Pos2::new(track.left() - 8.0, line.bottom()));
            let named = self.named(ui, index, row, name);
            focused |= named.has_focus();
            if named.clicked() {
                act = Some(TimelineAct::Open(index));
            }
            if named.has_focus() {
                let step = ui.input(|input| {
                    i32::from(input.key_pressed(Key::ArrowDown))
                        - i32::from(input.key_pressed(Key::ArrowUp))
                });
                let next = index.saturating_add_signed(step as isize);
                if step != 0 && next < self.rows.len() && next != index {
                    act = Some(TimelineAct::Open(next));
                    ui.memory_mut(|memory| memory.request_focus(self.name_id(next)));
                }
            }
            let along = Rect::from_x_y_ranges(track.x_range(), line.y_range());
            let clicked = ui.interact(along, self.id.with(("track", index)), Sense::click());
            if let Some(at) = clicked.interact_pointer_pos().filter(|_| clicked.clicked()) {
                act = Some(TimelineAct::Seek(snapped(time_at(at.x))));
            }
            let mut told = TimelineRowShown {
                name,
                eye,
                bar: None,
                keys: Vec::new(),
            };
            let dim = if row.seen == Some(false) { 0.35 } else { 1.0 };
            match row.holds {
                TimelineHolds::Bar { from, to, said } => {
                    let held = self.held(ui, index).unwrap_or(Held {
                        by: Grip::Middle,
                        grabbed: 0.0,
                        from,
                        to,
                    });
                    let bar = Rect::from_x_y_ranges(
                        x_of(held.from)..=x_of(held.to).max(x_of(held.from) + 4.0),
                        (line.top() + 5.0)..=(line.bottom() - 5.0),
                    );
                    let dragged = ui.interact(
                        bar.expand2(Vec2::new(ENDS / 2.0, 0.0)),
                        self.id.with(("bar", index)),
                        Sense::click_and_drag(),
                    );
                    dragged.widget_info(|| {
                        let said = format!("{}, {from} s to {to} s", row.name);
                        WidgetInfo::labeled(WidgetType::Other, true, said)
                    });
                    self.drag_bar(
                        ui,
                        (index, &dragged, bar),
                        (from, to),
                        lasts,
                        &time_at,
                        &mut act,
                    );
                    let edge = if row.open { ink::RUBRIC } else { ink::INK2 };
                    painter.rect(
                        bar,
                        3.0,
                        ink::wash(ink::HONEY2, 0.55 * dim),
                        Stroke::new(if row.open { 2.0 } else { 1.0 }, edge.gamma_multiply(dim)),
                        StrokeKind::Inside,
                    );
                    painter.with_clip_rect(bar).text(
                        Pos2::new(bar.left() + 7.0, bar.center().y),
                        Align2::LEFT_CENTER,
                        said,
                        TextRole::Small.font_id(),
                        ink::INK.gamma_multiply(dim),
                    );
                    told.bar = Some(bar);
                }
                TimelineHolds::Keys(keys) => {
                    for (key, (at, said)) in keys.iter().enumerate() {
                        let id = self.id.with(("key", index, key));
                        let held: Option<f32> = ui.data(|data| data.get_temp(id));
                        let center = Pos2::new(x_of(held.unwrap_or(*at)), line.center().y);
                        let spot = Rect::from_center_size(center, Vec2::splat(16.0));
                        let dragged = ui
                            .interact(spot, id, Sense::click_and_drag())
                            .on_hover_cursor(CursorIcon::ResizeHorizontal);
                        dragged.widget_info(|| {
                            let said = format!("Key at {at} s: {said}");
                            WidgetInfo::labeled(WidgetType::Other, true, said)
                        });
                        let low = key.checked_sub(1).map_or(0.0, |before| keys[before].0);
                        let high = keys.get(key + 1).map_or(lasts, |after| after.0);
                        if let Some(pointer) = dragged.interact_pointer_pos()
                            && dragged.dragged()
                        {
                            let at = snapped(time_at(pointer.x)).clamp(low, high);
                            ui.data_mut(|data| data.insert_temp(id, at));
                        }
                        if dragged.drag_stopped() {
                            let at = ui.data_mut(|data| data.remove_temp::<f32>(id));
                            act = at.map(|at| TimelineAct::Key {
                                row: index,
                                key,
                                at,
                            });
                        } else if dragged.clicked() {
                            act = Some(TimelineAct::Seek(*at));
                        }
                        let lit = dragged.hovered() || dragged.dragged();
                        let ink = if lit { ink::RUBRIC } else { ink::INK };
                        painter.add(Shape::convex_polygon(
                            diamond(center, 6.0),
                            ink,
                            Stroke::NONE,
                        ));
                        if !said.is_empty() {
                            let next = keys.get(key + 1).map_or(rect.right(), |next| x_of(next.0));
                            let room = Rect::from_x_y_ranges(
                                (center.x + 10.0)..=(next - 10.0).max(center.x + 10.0),
                                line.y_range(),
                            );
                            painter.with_clip_rect(room).text(
                                Pos2::new(room.left(), center.y),
                                Align2::LEFT_CENTER,
                                said,
                                TextRole::Small.font_id(),
                                ink::INK2,
                            );
                        }
                        told.keys.push(spot);
                    }
                }
            }
            shown.push(told);
        }
        let x = x_of(self.playhead.clamp(0.0, lasts));
        painter.vline(
            x,
            (rect.top() + RULER / 2.0)..=rect.bottom(),
            Stroke::new(1.5, ink::INK),
        );
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(x - 5.0, rect.top() + 1.0),
                Pos2::new(x + 5.0, rect.top() + 1.0),
                Pos2::new(x, rect.top() + 9.0),
            ],
            ink::RUBRIC,
            Stroke::NONE,
        ));
        TimelineShown {
            rect,
            playhead: Rect::from_x_y_ranges((x - 5.0)..=(x + 5.0), rect.y_range()),
            rows: shown,
            act,
            focused,
        }
    }

    fn name_id(&self, row: usize) -> Id {
        self.id.with(("name", row))
    }

    fn named(&self, ui: &Ui, index: usize, row: &TimelineRow, rect: Rect) -> Response {
        let response = ui.interact(rect, self.name_id(index), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, true, row.open, row.name)
        });
        if response.has_focus() {
            let filter = EventFilter {
                vertical_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        }
        let painter = ui.painter_at(rect.expand(2.0));
        let marks = controls::RowMarked {
            hovered: response.hovered(),
            selected: row.open,
            focused: response.has_focus(),
        };
        painter.add(controls::row_marks(rect.shrink(1.0), marks));
        let mark = Rect::from_center_size(
            Pos2::new(rect.left() + 17.0, rect.center().y),
            Vec2::splat(16.0),
        );
        row.mark.paint(&painter, mark, ink::INK2);
        painter.with_clip_rect(rect).text(
            Pos2::new(mark.right() + 7.0, rect.center().y),
            Align2::LEFT_CENTER,
            row.name,
            TextRole::Body.font_id(),
            ink::INK,
        );
        response
    }

    fn held(&self, ui: &Ui, row: usize) -> Option<Held> {
        ui.data(|data| data.get_temp(self.id.with(("held", row))))
    }

    fn drag_bar(
        &self,
        ui: &Ui,
        (row, response, bar): (usize, &Response, Rect),
        (from, to): (f32, f32),
        lasts: f32,
        time_at: &impl Fn(f32) -> f32,
        act: &mut Option<TimelineAct>,
    ) {
        let grip_at = |x: f32| {
            let ends = ENDS.min(bar.width() / 3.0);
            if x <= bar.left() + ends {
                Grip::Start
            } else if x >= bar.right() - ends {
                Grip::End
            } else {
                Grip::Middle
            }
        };
        if let Some(at) = response.hover_pos() {
            ui.set_cursor_icon(match grip_at(at.x) {
                Grip::Middle => CursorIcon::Grab,
                Grip::Start | Grip::End => CursorIcon::ResizeHorizontal,
            });
        }
        let id = self.id.with(("held", row));
        if response.drag_started()
            && let Some(at) = ui.input(|input| input.pointer.press_origin())
        {
            let held = Held {
                by: grip_at(at.x),
                grabbed: time_at(at.x) - from,
                from,
                to,
            };
            ui.data_mut(|data| data.insert_temp(id, held));
        }
        if let Some(pointer) = response
            .interact_pointer_pos()
            .filter(|_| response.dragged())
            && let Some(mut held) = self.held(ui, row)
        {
            let at = time_at(pointer.x);
            match held.by {
                Grip::Start => held.from = snapped(at).clamp(0.0, (to - SHORTEST).max(0.0)),
                Grip::End => {
                    held.to = snapped(at).clamp(from + SHORTEST, lasts.max(from + SHORTEST))
                }
                Grip::Middle => {
                    let long = to - from;
                    held.from = snapped(at - held.grabbed).clamp(0.0, (lasts - long).max(0.0));
                    held.to = held.from + long;
                }
            }
            ui.data_mut(|data| data.insert_temp(id, held));
        }
        if response.drag_stopped() {
            let held = ui.data_mut(|data| data.remove_temp::<Held>(id));
            *act = held
                .filter(|held| held.from != from || held.to != to)
                .map(|held| TimelineAct::Bar {
                    row,
                    from: held.from,
                    to: held.to,
                });
        } else if response.clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            *act = Some(TimelineAct::Seek(snapped(time_at(at.x))));
        }
    }
}

/// One possible run of things over a length of time, a kind on a row: stretches that follow one
/// another, or marks at moments, under one playhead. Nothing on it is edited: a click anywhere on
/// it moves the playhead, and while it has the keys the arrows step.
pub struct TimelineRun<'a> {
    pub id: Id,
    /// How long it is, in seconds. Its ruler counts minutes.
    pub lasts: f32,
    pub playhead: f32,
    pub rows: &'a [RunRow<'a>],
    /// What a screen reader calls it.
    pub said: &'a str,
}

pub struct RunRow<'a> {
    pub name: &'a str,
    pub holds: RunHolds<'a>,
}

pub enum RunHolds<'a> {
    Spans(&'a [RunSpan]),
    /// The moments something happens at.
    Marks(&'a [f32]),
}

/// A stretch of a run, saying what holds over it.
#[derive(Clone, Debug, PartialEq)]
pub struct RunSpan {
    pub from: f32,
    pub to: f32,
    pub said: String,
    /// Whether it is told apart from the others, as the stretch of what is chosen is.
    pub lit: bool,
}

pub struct RunShown {
    pub rect: Rect,
    pub playhead: Rect,
    pub rows: Vec<RunRowShown>,
    /// The moment the playhead was put at.
    pub seek: Option<f32>,
    /// How many steps the arrows took while it had the keys, back or on.
    pub stepped: i32,
    pub focused: bool,
}

pub struct RunRowShown {
    pub name: Rect,
    /// Where each of its stretches or marks is drawn, in their order.
    pub marks: Vec<Rect>,
}

impl TimelineRun<'_> {
    pub fn show(self, ui: &mut Ui) -> RunShown {
        let size = Vec2::new(
            ui.available_width(),
            RULER + ROW * self.rows.len().max(1) as f32,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, self.said));
        let track = Rect::from_min_max(
            Pos2::new(rect.left() + RUN_NAMES, rect.top()),
            Pos2::new(rect.right() - PAD, rect.bottom()),
        );
        let lasts = self.lasts.max(1.0);
        let x_of = |at: f32| track.left() + at / lasts * track.width();
        let painter = ui.painter_at(rect.expand(2.0));
        painter.rect_stroke(
            rect,
            controls::RADIUS,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        let step = minutes_tick(lasts, track.width());
        let mut at = 0.0;
        while at <= lasts + 1e-3 {
            let x = x_of(at);
            painter.vline(
                x,
                (rect.top() + RULER)..=rect.bottom(),
                Stroke::new(1.0, ink::ink_wash(0.06)),
            );
            painter.text(
                Pos2::new(x, rect.top() + RULER / 2.0),
                Align2::CENTER_CENTER,
                format!("{}min", rounded(at / 60.0, 10.0)),
                TextRole::Small.font_id(),
                ink::INK3,
            );
            at += step;
        }
        let mut shown = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            let top = rect.top() + RULER + ROW * index as f32;
            let line = Rect::from_min_max(
                Pos2::new(rect.left(), top),
                Pos2::new(rect.right(), top + ROW),
            );
            painter.hline(line.x_range(), top, Stroke::new(1.0, theme::BORDER));
            let name = Rect::from_min_max(line.min, Pos2::new(track.left() - 8.0, line.bottom()));
            painter.with_clip_rect(name).text(
                Pos2::new(name.left() + 10.0, name.center().y),
                Align2::LEFT_CENTER,
                row.name,
                TextRole::Body.font_id(),
                ink::INK,
            );
            let marks = match &row.holds {
                RunHolds::Spans(spans) => (spans.iter())
                    .map(|span| {
                        let bar = Rect::from_x_y_ranges(
                            x_of(span.from.max(0.0))..=x_of(span.to.min(lasts)),
                            (line.top() + 5.0)..=(line.bottom() - 5.0),
                        );
                        let edge = if span.lit { ink::RUBRIC } else { ink::INK2 };
                        painter.with_clip_rect(track.expand(1.0)).rect(
                            bar,
                            3.0,
                            ink::wash(ink::HONEY2, 0.55),
                            Stroke::new(if span.lit { 2.0 } else { 1.0 }, edge),
                            StrokeKind::Inside,
                        );
                        painter.with_clip_rect(bar.intersect(track)).text(
                            Pos2::new(bar.left() + 7.0, bar.center().y),
                            Align2::LEFT_CENTER,
                            &span.said,
                            TextRole::Small.font_id(),
                            ink::INK,
                        );
                        bar
                    })
                    .collect(),
                RunHolds::Marks(moments) => (moments.iter())
                    .map(|at| {
                        let center = Pos2::new(x_of(*at), line.center().y);
                        painter.add(Shape::convex_polygon(
                            diamond(center, 5.0),
                            ink::RUBRIC,
                            Stroke::NONE,
                        ));
                        Rect::from_center_size(center, Vec2::splat(12.0))
                    })
                    .collect(),
            };
            shown.push(RunRowShown { name, marks });
        }
        let x = x_of(self.playhead.clamp(0.0, lasts));
        painter.vline(
            x,
            (rect.top() + RULER / 2.0)..=rect.bottom(),
            Stroke::new(1.5, ink::INK),
        );
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(x - 5.0, rect.top() + 1.0),
                Pos2::new(x + 5.0, rect.top() + 1.0),
                Pos2::new(x, rect.top() + 9.0),
            ],
            ink::RUBRIC,
            Stroke::NONE,
        ));
        if response.clicked() {
            response.request_focus();
        }
        let seek = (response.interact_pointer_pos())
            .filter(|at| track.x_range().contains(at.x))
            .map(|at| ((at.x - track.left()) / track.width() * lasts).clamp(0.0, lasts));
        let mut stepped = 0;
        if response.has_focus() {
            let filter = EventFilter {
                horizontal_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
            stepped = ui.input_mut(|input| {
                i32::from(input.consume_key(egui::Modifiers::NONE, Key::ArrowRight))
                    - i32::from(input.consume_key(egui::Modifiers::NONE, Key::ArrowLeft))
            });
            controls::focus_ring(&painter, rect, controls::RADIUS);
        }
        RunShown {
            rect,
            playhead: Rect::from_x_y_ranges((x - 5.0)..=(x + 5.0), rect.y_range()),
            rows: shown,
            seek,
            stepped,
            focused: response.has_focus(),
        }
    }
}

/// How far apart, in seconds, the marks of a ruler that counts minutes are, over `lasts` drawn
/// `width` wide.
fn minutes_tick(lasts: f32, width: f32) -> f32 {
    const MINUTES: [f32; 10] = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 360.0];
    let fits = |minutes: &&f32| **minutes * 60.0 / lasts * width >= APART;
    MINUTES
        .iter()
        .find(fits)
        .map_or(lasts, |minutes| minutes * 60.0)
}

const RUN_NAMES: f32 = 96.0;
const RULER: f32 = 24.0;
const ROW: f32 = 32.0;
const NAMES: f32 = 130.0;
const EYES: f32 = 26.0;
const PAD: f32 = 12.0;
/// How near an end of a bar a press takes that end rather than the whole.
const ENDS: f32 = 8.0;
/// The least room between two marks of the ruler.
const APART: f32 = 60.0;

#[derive(Clone, Copy, Default)]
enum Grip {
    Start,
    #[default]
    Middle,
    End,
}

/// A bar while it is dragged: by what, how far into it, and where that has brought it.
#[derive(Clone, Copy, Default)]
struct Held {
    by: Grip,
    grabbed: f32,
    from: f32,
    to: f32,
}

fn snapped(at: f32) -> f32 {
    rounded(at, 1.0 / STEP)
}

fn rounded(value: f32, steps: f32) -> f32 {
    (value * steps).round() / steps
}

/// How far apart the ruler's marks are, over `lasts` drawn `width` wide.
fn tick(lasts: f32, width: f32) -> f32 {
    const STEPS: [f32; 12] = [
        0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0,
    ];
    let fits = |step: &&f32| **step / lasts * width >= APART;
    STEPS.iter().find(fits).copied().unwrap_or(lasts)
}

fn diamond(center: Pos2, reach: f32) -> Vec<Pos2> {
    [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]
        .map(|(x, y)| center + Vec2::new(x, y) * reach)
        .to_vec()
}
