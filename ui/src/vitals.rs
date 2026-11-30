//! Bars of a vital such as health or mana: a fill as full as what is held, a shield of polished
//! silver laid after it, and the trail of what was just lost, which holds a moment and then
//! drains, so a blow reads as a bite out of the bar. A bar never jumps on a gain: it fills in.
//! Bars lie in black, and a plate's in a gilded frame with a diamond for the level, every edge on
//! whole pixels so outlines, rims and fills meet where they are drawn.

use egui::emath::GuiRounding;
use egui::{Color32, Context, CornerRadius, Id, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};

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

/// How a bar is coloured: what it holds, the trail of a loss of it or its shield, and the bands of
/// its shield from top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct BarLook {
    pub fill: Shade,
    pub lost: Shade,
    pub shield: Vec<Band>,
}

/// A colour a shield passes through, `at` its share of the way from its top edge to its bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub at: f32,
    pub color: Color32,
}

/// Marks rising from a bar's lower edge, one for every `every` it holds halfway up, and every
/// `bold`th of them across its whole height.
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
        let since_loss = if total < before - SETTLED {
            0.0
        } else {
            self.since_loss + frame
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
            since_loss,
        }
    }

    fn settled(&self, held: Held) -> bool {
        self.now == held.now && self.shield == held.shield && self.trail <= self.now + self.shield
    }
}

/// Paints `shown` across `rect`: its black trough, its fill from the left, its shield after it,
/// the trail of a loss after that, and `ticks` where it has them.
pub fn paint(painter: &Painter, rect: Rect, shown: &Shown, look: &BarLook, ticks: Option<Ticks>) {
    painter.rect_filled(rect, CornerRadius::ZERO, TROUGH);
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
    shaded(painter, span(total_to, trail_to), look.lost);
    shaded(painter, span(rect.min.x, held_to), look.fill);
    silver(painter, span(held_to, total_to), &look.shield);
    if let Some(ticks) = ticks {
        marks(painter, rect, whole, ticks);
    }
}

/// Lays bars in a black outline over `rect`, on whole pixels, returning where the bars go.
pub fn outlined(painter: &Painter, rect: Rect, gilding: &Gilding) -> Rect {
    let rect = rect.round_to_pixels(painter.pixels_per_point());
    painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
    rect.shrink(gilding.line)
}

/// The widths a plate's frame is drawn in at its size, each on whole pixels: the black lines
/// round its gold and between its bars, and the gold rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gilding {
    pub line: f32,
    pub rim: f32,
}

impl Gilding {
    /// The frame's widths `scale` times their size, as `painter` draws them.
    pub fn at(painter: &Painter, scale: f32) -> Gilding {
        Gilding::of(painter.pixels_per_point(), scale)
    }

    /// The frame's widths `scale` times their size, at `pixels` to the point.
    pub fn of(pixels: f32, scale: f32) -> Gilding {
        let whole = |points: f32| (points * scale * pixels).round().max(1.0) / pixels;
        Gilding {
            line: whole(LINE),
            rim: whole(RIM),
        }
    }

    /// How far in from a frame's edge its bars lie.
    pub fn edge(&self) -> f32 {
        2.0 * self.line + self.rim
    }

    /// The gilded frame over `block`, which lies on whole pixels: a black outline, the gold rim,
    /// and a black lining round the bars. Where `bars_from` is given, the bars and their lining
    /// begin there, the gold before it whole. Returns where the bars go.
    pub fn frame(&self, painter: &Painter, block: Rect, bars_from: Option<f32>) -> Rect {
        painter.rect_filled(block, CornerRadius::ZERO, Color32::BLACK);
        let rim = block.shrink(self.line);
        shaded(
            painter,
            rim,
            Shade {
                top: GOLD_LIGHT,
                bottom: GOLD_DARK,
            },
        );
        let mut lining = rim.shrink(self.rim);
        if let Some(from) = bars_from {
            lining.min.x = lining.min.x.max(from - self.line);
        }
        painter.rect_filled(lining, CornerRadius::ZERO, Color32::BLACK);
        lining.shrink(self.line)
    }

    /// A diamond reaching `half` from `center` each way, outlined as the frame is, black, gold and
    /// black, round `fill`.
    pub fn diamond(&self, painter: &Painter, center: Pos2, half: f32, fill: Color32) {
        // Each layer is set in along the diamond's slanted edges, where a step of one point across
        // them takes √2 points off its reach.
        let slant = std::f32::consts::SQRT_2;
        let layers = [
            (0.0, Color32::BLACK),
            (self.line, GOLD),
            (self.line + self.rim, Color32::BLACK),
            (self.edge(), fill),
        ];
        for (inset, color) in layers {
            let reach = half - inset * slant;
            let points = vec![
                Pos2::new(center.x, center.y - reach),
                Pos2::new(center.x + reach, center.y),
                Pos2::new(center.x, center.y + reach),
                Pos2::new(center.x - reach, center.y),
            ];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
    }
}

/// A shield's length of polished silver: banded like a curved plate catching the light, gleams
/// slanting across it, and a bright line along its top.
fn silver(painter: &Painter, rect: Rect, bands: &[Band]) {
    if rect.width() <= 0.0 || bands.is_empty() {
        return;
    }
    let mut mesh = Mesh::default();
    for band in bands {
        let y = rect.min.y + rect.height() * band.at;
        mesh.colored_vertex(Pos2::new(rect.min.x, y), band.color);
        mesh.colored_vertex(Pos2::new(rect.max.x, y), band.color);
    }
    for band in 0..bands.len() as u32 - 1 {
        let k = band * 2;
        mesh.add_triangle(k, k + 1, k + 3);
        mesh.add_triangle(k, k + 3, k + 2);
    }
    painter.add(mesh);
    let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let lean = rect.height() * GLEAM_LEAN;
    let mut at = rect.min.x + rect.width().min(GLEAM_EVERY) * GLEAM_FIRST;
    while at < rect.max.x + lean {
        gleam(&clipped, rect, at, lean, rect.height() * GLEAM_WIDE, GLEAM);
        gleam(
            &clipped,
            rect,
            at + rect.height() * GLINT_AFTER,
            lean,
            rect.height() * GLINT_WIDE,
            GLINT,
        );
        at += GLEAM_EVERY;
    }
    let line = one_point(painter.pixels_per_point());
    let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), line));
    painter.rect_filled(top, CornerRadius::ZERO, Color32::WHITE);
}

/// A slanted band of light `width` wide across `rect`, its top edge at `at`.
fn gleam(painter: &Painter, rect: Rect, at: f32, lean: f32, width: f32, alpha: u8) {
    let soft = Color32::from_white_alpha(0);
    let lit = Color32::from_white_alpha(alpha);
    let mut mesh = Mesh::default();
    for (offset, color) in [(-width, soft), (0.0, lit), (width, soft)] {
        mesh.colored_vertex(Pos2::new(at + offset, rect.min.y), color);
        mesh.colored_vertex(Pos2::new(at + offset - lean, rect.max.y), color);
    }
    for k in [0, 2] {
        mesh.add_triangle(k, k + 2, k + 1);
        mesh.add_triangle(k + 1, k + 2, k + 3);
    }
    painter.add(mesh);
}

/// Black marks rising from `rect`'s lower edge, or only the bold ones where the others would
/// crowd, and none where even those would.
fn marks(painter: &Painter, rect: Rect, whole: f32, ticks: Ticks) {
    let apart = |every: f32| rect.width() * every / whole;
    let bold_every = ticks.every * ticks.bold.max(1) as f32;
    let every = if ticks.every > 0.0 && apart(ticks.every) >= MARKS_APART {
        ticks.every
    } else if ticks.bold > 0 && apart(bold_every) >= MARKS_APART {
        bold_every
    } else {
        return;
    };
    let pixels = painter.pixels_per_point();
    let width = one_point(pixels);
    let half = (rect.height() / 2.0).round_to_pixels(pixels);
    let mut count = 1;
    while every * (count as f32) < whole {
        let mark = every * count as f32;
        let x = (rect.min.x + rect.width() * mark / whole).round_to_pixels(pixels);
        let bold = ((mark / ticks.every).round() as u32).is_multiple_of(ticks.bold);
        let reach = if bold { rect.height() } else { half };
        let line = Rect::from_min_max(
            Pos2::new(x, rect.max.y - reach),
            Pos2::new(x + width, rect.max.y),
        );
        painter.rect_filled(line, CornerRadius::ZERO, Color32::BLACK);
        count += 1;
    }
}

/// A line a point wide, on whole pixels.
fn one_point(pixels: f32) -> f32 {
    pixels.round().max(1.0) / pixels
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
/// The empty length of a bar.
const TROUGH: Color32 = Color32::from_rgb(0x0E, 0x0C, 0x0B);
/// The frame's widths in points at its own size.
const LINE: f32 = 1.0;
const RIM: f32 = 2.0;
/// The gold of a plate's frame, shaded from its top to its bottom, and of its diamond's rim.
const GOLD_LIGHT: Color32 = Color32::from_rgb(0xF0, 0xD3, 0x86);
const GOLD: Color32 = Color32::from_rgb(0xD9, 0xB2, 0x5F);
const GOLD_DARK: Color32 = Color32::from_rgb(0x7A, 0x5A, 0x22);
/// How few points apart marks may stand before only the bold ones are drawn.
const MARKS_APART: f32 = 3.0;
/// The gleams across a shield: how far apart they stand, where the first stands along a short
/// shield, how far they slant and how wide and bright they are, each with a narrow glint after it,
/// all of the shield's height.
const GLEAM_EVERY: f32 = 72.0;
const GLEAM_FIRST: f32 = 0.35;
const GLEAM_LEAN: f32 = 0.8;
const GLEAM_WIDE: f32 = 0.55;
const GLEAM: u8 = 90;
const GLINT_AFTER: f32 = 0.75;
const GLINT_WIDE: f32 = 0.16;
const GLINT: u8 = 70;
