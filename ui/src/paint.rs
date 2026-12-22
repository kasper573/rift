//! Shapes painted straight onto a painter: dashes, hatching, washes and lines that measure.

use egui::emath::GuiRounding;
use egui::epaint::{Mesh, Vertex};
use egui::{
    Align2, Color32, Context, FontId, Painter, Pos2, Rect, Shape, Stroke, TextureId, Ui, Vec2,
};

use crate::{glyph, ink, theme};

/// A copy of text drawn under it, `offset` points away, in `color`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextShadow {
    pub offset: Vec2,
    pub color: Color32,
}

/// A line through `points` in dashes of `dash` with `gap` between, laid only where it crosses
/// what `painter` shows: a line running far past the view, as one seen across the ground toward
/// the horizon does, costs what of it shows.
pub fn dashed_line(painter: &Painter, points: &[Pos2], stroke: Stroke, dash: f32, gap: f32) {
    let shown = painter.clip_rect().expand(stroke.width + dash + gap);
    let mut run: Vec<Pos2> = Vec::new();
    let lay = |run: &mut Vec<Pos2>| {
        if run.len() >= 2 {
            painter.add(Shape::dashed_line(run, stroke, dash, gap));
        }
        run.clear();
    };
    for pair in points.windows(2) {
        match clipped(pair[0], pair[1], shown) {
            Some((from, to)) => {
                if run.last() != Some(&from) {
                    lay(&mut run);
                    run.push(from);
                }
                run.push(to);
            }
            None => lay(&mut run),
        }
    }
    lay(&mut run);
}

/// A ring `radius` round `center` in dots: how a view marks what was worked out for it rather
/// than drawn.
pub fn dotted_ring(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    let steps = ((radius * std::f32::consts::TAU / DOT_STEP).ceil() as usize).max(8);
    let ring: Vec<Pos2> = (0..=steps)
        .map(|step| {
            let turn = step as f32 / steps as f32 * std::f32::consts::TAU;
            center + Vec2::angled(turn) * radius
        })
        .collect();
    painter.add(Shape::dashed_line(
        &ring,
        stroke,
        DOT_STEP / 2.0,
        DOT_STEP / 2.0,
    ));
}

/// A line through `points` in dots, as [`dotted_ring`] draws a ring.
pub fn dotted_line(painter: &Painter, points: &[Pos2], stroke: Stroke) {
    dashed_line(painter, points, stroke, DOT_STEP / 2.0, DOT_STEP / 2.0);
}

/// How far apart the dots of a dotted line lie.
const DOT_STEP: f32 = 5.0;

/// The edge of `rect` in dashes of `dash` with `gap` between, laid inside it on whole pixels.
pub fn dashed_rect(painter: &Painter, rect: Rect, stroke: Stroke, dash: f32, gap: f32) {
    let rect = rect.round_to_pixels(painter.pixels_per_point());
    let mut mesh = Mesh::default();
    let mut along = |from: Pos2, direction: Vec2, length: f32, thickness: Vec2| {
        let mut at = 0.0;
        while at < length {
            let piece = dash.min(length - at);
            let start = from + direction * at;
            mesh.add_colored_rect(
                Rect::from_two_pos(start, start + direction * piece + thickness),
                stroke.color,
            );
            at += dash + gap;
        }
    };
    let (width, height, thick) = (rect.width(), rect.height(), stroke.width);
    along(rect.left_top(), Vec2::X, width, Vec2::Y * thick);
    along(
        rect.left_bottom() - Vec2::Y * thick,
        Vec2::X,
        width,
        Vec2::Y * thick,
    );
    along(rect.left_top(), Vec2::Y, height, Vec2::X * thick);
    along(
        rect.right_top() - Vec2::X * thick,
        Vec2::Y,
        height,
        Vec2::X * thick,
    );
    painter.add(Shape::mesh(mesh));
}

/// `rect` filled with the colours `color_at` gives its width, 0 at its left to 1 at its right.
pub fn band(rect: Rect, color_at: impl Fn(f32) -> Color32) -> Shape {
    let columns = (rect.width() / BAND_COLUMN).ceil().max(1.0) as u32;
    let mut mesh = Mesh::default();
    for column in 0..=columns {
        let along = column as f32 / columns as f32;
        let x = rect.left() + rect.width() * along;
        let color = color_at(along);
        mesh.colored_vertex(Pos2::new(x, rect.top()), color);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), color);
        if column > 0 {
            let at = (column - 1) * 2;
            mesh.add_triangle(at, at + 1, at + 2);
            mesh.add_triangle(at + 1, at + 2, at + 3);
        }
    }
    Shape::mesh(mesh)
}

const BAND_COLUMN: f32 = 2.0;

/// `rect` filled with `color`, clear at its top and solid at its bottom, easing between: what
/// text set straight over the world is laid on so it reads over any picture.
pub fn fade_up(rect: Rect, color: Color32) -> Shape {
    let mut mesh = Mesh::default();
    for step in 0..=FADE_STEPS {
        let along = step as f32 / FADE_STEPS as f32;
        let y = rect.top() + rect.height() * along;
        let eased = along * along * (3.0 - 2.0 * along);
        let color = color.gamma_multiply(eased);
        mesh.colored_vertex(Pos2::new(rect.left(), y), color);
        mesh.colored_vertex(Pos2::new(rect.right(), y), color);
        if step > 0 {
            let at = (step - 1) * 2;
            mesh.add_triangle(at, at + 1, at + 2);
            mesh.add_triangle(at + 1, at + 2, at + 3);
        }
    }
    Shape::mesh(mesh)
}

const FADE_STEPS: u32 = 16;

/// The edge of `rect`, `width` wide inside it, shaded from the first colour at its top to the
/// second at its bottom.
pub fn gradient_edge(painter: &Painter, rect: Rect, width: f32, [top, bottom]: [Color32; 2]) {
    let inner = rect.shrink(width);
    let share = (width / rect.height()).clamp(0.0, 0.5);
    let under_top = top.lerp_to_gamma(bottom, share);
    let over_bottom = top.lerp_to_gamma(bottom, 1.0 - share);
    let mut mesh = Mesh::default();
    for (corner, color) in [
        (rect.left_top(), top),
        (rect.right_top(), top),
        (rect.right_bottom(), bottom),
        (rect.left_bottom(), bottom),
        (inner.left_top(), under_top),
        (inner.right_top(), under_top),
        (inner.right_bottom(), over_bottom),
        (inner.left_bottom(), over_bottom),
    ] {
        mesh.colored_vertex(corner, color);
    }
    for side in 0..4 {
        let next = (side + 1) % 4;
        mesh.add_triangle(side, next, side + 4);
        mesh.add_triangle(next, next + 4, side + 4);
    }
    painter.add(Shape::mesh(mesh));
}

/// `rect` washed in `color` and hatched over in it, the lines further apart the larger `scale`.
pub fn hatched(painter: &Painter, rect: Rect, color: Color32, scale: f32) {
    painter.rect_filled(
        rect,
        0.0,
        ink::wash(color, f32::from(color.a()) / 255.0 / 3.0),
    );
    glyph::hatch_every(painter, rect, color, (scale / 2.0).clamp(3.0, 12.0));
}

/// `rect` washed in `color` and ruled over in it across.
pub fn striped(painter: &Painter, rect: Rect, color: Color32) {
    painter.rect_filled(rect, 0.0, ink::wash(color, 0.2));
    let step = (rect.height() / 4.0).max(3.0);
    let stroke = Stroke::new(1.0, color);
    let mut y = rect.min.y + step / 2.0;
    while y < rect.max.y {
        painter.hline(rect.x_range(), y, stroke);
        y += step;
    }
}

/// Dots every `step` across `rect`, one on `origin`, so a canvas's dots move with what is on it.
pub fn dot_grid(painter: &Painter, rect: Rect, origin: Pos2, step: f32, color: Color32) {
    let first = |origin: f32, min: f32| origin + ((min - origin) / step).floor() * step;
    let mut y = first(origin.y, rect.min.y);
    while y <= rect.max.y {
        let mut x = first(origin.x, rect.min.x);
        while x <= rect.max.x {
            painter.circle_filled(Pos2::new(x, y), 1.0, color);
            x += step;
        }
        y += step;
    }
}

/// The wash under a row the pointer is on or that is picked.
/// Makes an ink print of a picture of four bytes a pixel, red, green, blue and how opaque: ink
/// where it was dark and bare paper where it was light, whatever its colours. Its tones are
/// stretched from its darkest to its lightest first, so a dim picture prints as firmly as a
/// bright one.
pub fn print(pixels: &mut [u8]) {
    let shade = |pixel: &[u8; 4]| {
        let lit = 0.2126 * f32::from(pixel[0])
            + 0.7152 * f32::from(pixel[1])
            + 0.0722 * f32::from(pixel[2]);
        let opaque = f32::from(pixel[3]) / 255.0;
        (255.0 - (255.0 - lit) * opaque).round() as u8
    };
    let pixels = pixels.as_chunks_mut::<4>().0;
    let mut counts = [0usize; 256];
    for pixel in pixels.iter() {
        counts[usize::from(shade(pixel))] += 1;
    }
    let reached = |share: f32| {
        let wanted = (pixels.len() as f32 * share) as usize;
        let mut passed = 0;
        counts
            .iter()
            .position(|count| {
                passed += count;
                passed > wanted
            })
            .unwrap_or(255) as f32
    };
    let (darkest, lightest) = (reached(PRINT_CLIPPED), reached(1.0 - PRINT_CLIPPED));
    let range = (lightest - darkest).max(1.0);
    let [red, green, blue, _] = ink::INK.to_array();
    for pixel in pixels {
        let dark = 1.0 - ((f32::from(shade(pixel)) - darkest) / range).clamp(0.0, 1.0);
        let inked = dark * dark * (3.0 - 2.0 * dark) * PRINT_DEPTH;
        *pixel = [red, green, blue, (inked * 255.0).round() as u8];
    }
}

const PRINT_CLIPPED: f32 = 0.02;
const PRINT_DEPTH: f32 = 0.9;

const FADE_CELLS: usize = 24;

/// The part `uv` of a picture drawn over `rect`, as opaque at each point as `opacity` says of
/// where the point lies in the rect, from its top left at (0, 0) to its bottom right at (1, 1):
/// a picture that fades into what lies under it.
pub fn faded_image(
    painter: &Painter,
    texture: TextureId,
    rect: Rect,
    uv: Rect,
    opacity: impl Fn(Vec2) -> f32,
) {
    let stride = FADE_CELLS + 1;
    let mut mesh = Mesh::with_texture(texture);
    for index in 0..stride * stride {
        let at = Vec2::new(
            (index % stride) as f32 / FADE_CELLS as f32,
            (index / stride) as f32 / FADE_CELLS as f32,
        );
        mesh.vertices.push(Vertex {
            pos: rect.min + rect.size() * at,
            uv: uv.min + uv.size() * at,
            color: Color32::WHITE.gamma_multiply(opacity(at).clamp(0.0, 1.0)),
        });
    }
    let stride = stride as u32;
    let cells = FADE_CELLS as u32;
    mesh.indices = (0..cells)
        .flat_map(|row| (0..cells).map(move |column| row * stride + column))
        .flat_map(|a| [a, a + 1, a + stride, a + 1, a + stride + 1, a + stride])
        .collect();
    painter.add(Shape::mesh(mesh));
}

/// The tint that lays a picture `share` of the way over what is drawn under it: at a half, half
/// the light of each, so one laid over a picture like it shows as either does. The renderer
/// blends in linear light, where a white scaled the way egui scales a colour, in gamma space,
/// adds less of the picture than it takes away of what lies under it.
pub fn laid_over(share: f32) -> Color32 {
    let share = share.clamp(0.0, 1.0);
    let lit = egui::ecolor::gamma_u8_from_linear_f32(share);
    Color32::from_rgba_premultiplied(
        lit,
        lit,
        lit,
        egui::ecolor::linear_u8_from_linear_f32(share),
    )
}

pub fn row_wash(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, 3.0, theme::ACCENT_SOFT);
}

/// A thin track the width of `size` filled to `share` of it in `color`, as long as something has
/// left.
pub fn progress_line(ui: &mut Ui, size: Vec2, share: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let y = rect.center().y;
    let painter = ui.painter();
    painter.hline(rect.x_range(), y, Stroke::new(1.0, ink::ink_wash(0.4)));
    painter.hline(
        rect.min.x..=rect.min.x + rect.width() * share.clamp(0.0, 1.0),
        y,
        Stroke::new(size.y, color),
    );
}

pub fn ticked_bar(painter: &Painter, rect: Rect, share: f32, color: Color32, parts: u32) {
    painter.rect_filled(rect, 2.0, ink::ink_wash(0.2));
    let filled = Rect::from_min_max(
        rect.min,
        Pos2::new(
            rect.min.x + rect.width() * share.clamp(0.0, 1.0),
            rect.max.y,
        ),
    );
    painter.rect_filled(filled, 2.0, color);
    for part in 1..parts {
        let x = rect.min.x + rect.width() * part as f32 / parts as f32;
        painter.vline(x, rect.y_range(), Stroke::new(1.0, ink::ink_wash(0.5)));
    }
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, ink::INK2),
        egui::StrokeKind::Inside,
    );
}

/// The size `text` lays out to on one line in `font`.
pub fn text_size(gui: &Context, text: &str, font: FontId) -> Vec2 {
    gui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
            .size()
    })
}

/// `text` on one line `anchor`ed at `at`, cut short with an ellipsis past `width`.
pub fn text_within(
    painter: &Painter,
    at: Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    ink: Color32,
    width: f32,
) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(at, galley.size());
    painter.galley(rect.min, galley, ink);
    rect
}

/// The part of the segment from `from` to `to` inside `rect`, if any of it is.
fn clipped(from: Pos2, to: Pos2, rect: Rect) -> Option<(Pos2, Pos2)> {
    if !(from.x.is_finite() && from.y.is_finite() && to.x.is_finite() && to.y.is_finite()) {
        return None;
    }
    let way = to - from;
    let (mut enter, mut leave) = (0.0f32, 1.0f32);
    for (step, low, high) in [
        (way.x, rect.min.x - from.x, rect.max.x - from.x),
        (way.y, rect.min.y - from.y, rect.max.y - from.y),
    ] {
        if step == 0.0 {
            if low > 0.0 || high < 0.0 {
                return None;
            }
            continue;
        }
        let (a, b) = (low / step, high / step);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    let start = if enter > 0.0 {
        from + way * enter
    } else {
        from
    };
    let end = if leave < 1.0 { from + way * leave } else { to };
    (enter <= leave).then_some((start, end))
}

/// `color` washed over `rect` everywhere but inside the convex hull round `hole`: what lies
/// round a thing dimmed so the thing stands out. The whole of `rect` when the hull is no shape
/// or its middle lies off `rect`.
pub fn wash_outside(rect: Rect, hole: &[Pos2], color: Color32) -> Shape {
    let hull = convex_hull(hole);
    let Some(middle) = (hull.len() >= 3)
        .then(|| hull.iter().fold(Vec2::ZERO, |sum, at| sum + at.to_vec2()) / hull.len() as f32)
    else {
        return Shape::rect_filled(rect, 0.0, color);
    };
    let middle = middle.to_pos2();
    if !rect.contains(middle) {
        return Shape::rect_filled(rect, 0.0, color);
    }
    let angle = |at: Pos2| (at.y - middle.y).atan2(at.x - middle.x);
    let mut ring: Vec<Pos2> = hull;
    ring.sort_by(|a, b| angle(*a).total_cmp(&angle(*b)));
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let to_edge = |through: Pos2| {
        let along = through - middle;
        let reach = |from: f32, to_low: f32, to_high: f32, by: f32| {
            if by > 0.0 {
                (to_high - from) / by
            } else if by < 0.0 {
                (to_low - from) / by
            } else {
                f32::INFINITY
            }
        };
        let far = reach(middle.x, rect.left(), rect.right(), along.x).min(reach(
            middle.y,
            rect.top(),
            rect.bottom(),
            along.y,
        ));
        middle + along * far
    };
    let mut mesh = Mesh::default();
    for at in 0..ring.len() {
        let (a, b) = (ring[at], ring[(at + 1) % ring.len()]);
        let (from, to) = (angle(a), angle(b));
        let turned = |theta: f32| (theta - from).rem_euclid(std::f32::consts::TAU);
        let span = turned(to);
        let mut between: Vec<Pos2> = corners
            .into_iter()
            .filter(|corner| turned(angle(*corner)) < span)
            .collect();
        between.sort_by(|x, y| turned(angle(*x)).total_cmp(&turned(angle(*y))));
        let polygon: Vec<Pos2> = std::iter::once(a)
            .chain(std::iter::once(to_edge(a)))
            .chain(between)
            .chain([to_edge(b), b])
            .collect();
        let first = mesh.vertices.len() as u32;
        for corner in &polygon {
            mesh.colored_vertex(*corner, color);
        }
        for next in 1..polygon.len() as u32 - 1 {
            mesh.add_triangle(first, first + next, first + next + 1);
        }
    }
    Shape::mesh(mesh)
}

/// The convex hull round `points`, its corners in turn.
fn convex_hull(points: &[Pos2]) -> Vec<Pos2> {
    let mut sorted: Vec<Pos2> = points.to_vec();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    sorted.dedup();
    if sorted.len() < 3 {
        return sorted;
    }
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a - o).x * (b - o).y - (a - o).y * (b - o).x;
    let mut hull: Vec<Pos2> = Vec::with_capacity(sorted.len() * 2);
    for pass in [sorted.clone(), sorted.into_iter().rev().collect()] {
        let start = hull.len();
        for at in pass {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], at) <= 0.0
            {
                hull.pop();
            }
            hull.push(at);
        }
        hull.pop();
    }
    hull
}
