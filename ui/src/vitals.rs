//! Bars of a vital such as health or mana: a fill as full as what is held, a shield laid after
//! it, and the trail of what was just lost, which holds a moment and then drains, so a blow reads
//! as a bite out of the bar. A bar never jumps on a gain: it fills in.

use egui::{Color32, Context, Id, Mesh, Painter, Pos2, Rect, Stroke};

/// What a bar holds: `now` of the `most` it can, and a `shield` laid after it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub now: f32,
    pub most: f32,
    pub shield: f32,
}

/// Two colours a part of a bar is shaded in, from its top edge to its bottom one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub top: Color32,
    pub bottom: Color32,
}

/// How a bar is coloured: what it holds, its shield, and the trail of a loss, which is the
/// shield's own when only shield was lost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarLook {
    pub fill: Shade,
    pub lost: Shade,
    pub shield: Shade,
    pub shield_lost: Shade,
}

/// Marks across a bar, one for every `every` it holds, and every `bold`th of them across its
/// whole height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ticks {
    pub every: f32,
    pub bold: u32,
}

/// A bar as it is drawn this frame, nearing what it holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub now: f32,
    pub most: f32,
    pub shield: f32,
    /// How far the trail of a loss reaches: past what the bar holds while a loss drains.
    pub trail: f32,
    /// Whether the trail is of shield alone.
    pub shield_lost: bool,
    /// Seconds since the bar last lost any, which its trail holds for before it drains.
    since_loss: f32,
}

impl Shown {
    /// The bar kept under `id`, a frame nearer to `held`.
    pub fn ease(gui: &Context, id: Id, held: Held) -> Shown {
        let frame = gui.input(|input| input.stable_dt);
        let id = id.with("vital bar");
        let was: Option<Shown> = gui.data(|data| data.get_temp(id));
        let shown = match was {
            Some(was) => was.toward(held, frame),
            None => Shown {
                now: held.now,
                most: held.most,
                shield: held.shield,
                trail: held.now + held.shield,
                shield_lost: false,
                since_loss: f32::INFINITY,
            },
        };
        gui.data_mut(|data| data.insert_temp(id, shown));
        if !shown.settled(held) {
            gui.request_repaint();
        }
        shown
    }

    /// What the bar's width stands for: the most it holds, or more while a shield or a trail
    /// reaches past it.
    pub fn whole(&self) -> f32 {
        self.most.max(self.trail).max(self.now + self.shield)
    }

    fn toward(self, held: Held, frame: f32) -> Shown {
        let near = 1.0 - (-frame / FILL_SECONDS).exp();
        let nearer = |shown: f32, held: f32| {
            if held < shown || (held - shown).abs() < SETTLED {
                held
            } else {
                shown + (held - shown) * near
            }
        };
        let now = nearer(self.now, held.now);
        let shield = nearer(self.shield, held.shield);
        let before = self.now + self.shield;
        let total = now + shield;
        let health_lost = now < self.now - SETTLED;
        let (since_loss, shield_lost) = if total < before - SETTLED {
            let fresh = self.since_loss > TRAIL_HOLDS || self.trail <= before + SETTLED;
            (0.0, !health_lost && (fresh || self.shield_lost))
        } else {
            (self.since_loss + frame, self.shield_lost)
        };
        let mut trail = self.trail.max(before);
        if since_loss > TRAIL_HOLDS {
            trail += (total - trail) * (1.0 - (-frame / TRAIL_DRAINS).exp());
        }
        if trail - total < SETTLED {
            trail = total;
        }
        Shown {
            now,
            most: held.most,
            shield,
            trail: trail.max(total),
            shield_lost,
            since_loss,
        }
    }

    fn settled(&self, held: Held) -> bool {
        self.now == held.now && self.shield == held.shield && self.trail <= self.now + self.shield
    }
}

/// Paints `shown` across `rect`: its fill from the left, its shield after it, the trail of a loss
/// after that, and over what it holds, `ticks` where it has them and a sheen along its top.
pub fn paint(painter: &Painter, rect: Rect, shown: &Shown, look: &BarLook, ticks: Option<Ticks>) {
    let whole = shown.whole();
    if whole <= 0.0 {
        return;
    }
    let at = |amount: f32| rect.min.x + rect.width() * (amount / whole).clamp(0.0, 1.0);
    let span = |from: f32, to: f32| {
        Rect::from_min_max(Pos2::new(from, rect.min.y), Pos2::new(to, rect.max.y))
    };
    let (held_to, total_to, trail_to) =
        (at(shown.now), at(shown.now + shown.shield), at(shown.trail));
    let lost = if shown.shield_lost {
        look.shield_lost
    } else {
        look.lost
    };
    shaded(painter, span(total_to, trail_to), lost);
    shaded(painter, span(rect.min.x, held_to), look.fill);
    shaded(painter, span(held_to, total_to), look.shield);
    if let Some(ticks) = ticks.filter(|ticks| ticks.every > 0.0) {
        let mut count = 1;
        let mut mark = ticks.every;
        while mark < whole {
            let x = at(mark).round() + 0.5;
            if x < total_to {
                let bold = ticks.bold > 0 && count % ticks.bold == 0;
                let reach = if bold {
                    rect.max.y
                } else {
                    rect.min.y + rect.height() * TICK_REACH
                };
                let tone = Color32::from_black_alpha(if bold { BOLD_TICK } else { TICK });
                painter.line_segment(
                    [Pos2::new(x, rect.min.y), Pos2::new(x, reach)],
                    Stroke::new(1.0, tone),
                );
            }
            count += 1;
            mark = ticks.every * count as f32;
        }
    }
    painter.line_segment(
        [
            Pos2::new(rect.min.x, rect.min.y + 0.5),
            Pos2::new(total_to, rect.min.y + 0.5),
        ],
        Stroke::new(1.0, Color32::from_white_alpha(SHEEN)),
    );
}

/// The bright edge where a bar's fill ends, as a large bar shows it.
pub fn edge(painter: &Painter, rect: Rect, shown: &Shown) {
    let whole = shown.whole();
    if whole <= 0.0 {
        return;
    }
    let x = rect.min.x + rect.width() * ((shown.now + shown.shield) / whole).clamp(0.0, 1.0);
    if x <= rect.min.x + EDGE || x >= rect.max.x - EDGE {
        return;
    }
    painter.line_segment(
        [
            Pos2::new(x - EDGE / 2.0, rect.min.y),
            Pos2::new(x - EDGE / 2.0, rect.max.y),
        ],
        Stroke::new(EDGE, Color32::from_white_alpha(EDGE_ALPHA)),
    );
}

fn shaded(painter: &Painter, rect: Rect, shade: Shade) {
    if rect.width() <= 0.0 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), shade.top);
    mesh.colored_vertex(rect.right_top(), shade.top);
    mesh.colored_vertex(rect.right_bottom(), shade.bottom);
    mesh.colored_vertex(rect.left_bottom(), shade.bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

/// Seconds a loss's trail holds before it drains, and how quickly it drains and a gain fills in.
const TRAIL_HOLDS: f32 = 0.45;
const TRAIL_DRAINS: f32 = 0.1;
const FILL_SECONDS: f32 = 0.09;
/// How near what a bar shows is to what it holds when it stands at it.
const SETTLED: f32 = 0.01;
/// How far down a bar a mark that is not bold reaches, of its height.
const TICK_REACH: f32 = 0.6;
const TICK: u8 = 150;
const BOLD_TICK: u8 = 200;
const SHEEN: u8 = 60;
const EDGE: f32 = 2.0;
const EDGE_ALPHA: u8 = 140;
