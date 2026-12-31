use ui::egui::{Color32, Context, Pos2, RawInput, Rect, Shape, Stroke, Vec2};

/// A dashed line running far past the view, as a line across the ground toward the horizon
/// does, is dashed where it shows and nowhere else, so it costs what of it shows however far it
/// runs.
#[test]
fn a_dashed_line_running_far_past_the_view_is_dashed_only_where_it_shows() {
    let ctx = Context::default();
    let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
    let input = RawInput {
        screen_rect: Some(view),
        ..RawInput::default()
    };
    let (dash, gap) = (4.0, 3.0);
    let mut output = ctx.run_ui(input, |ui| {
        ui::paint::dashed_line(
            ui.painter(),
            &[
                Pos2::new(-1.0e9, 150.0),
                Pos2::new(1.0e9, 150.0),
                Pos2::new(1.0e9, 1.0e9),
            ],
            Stroke::new(1.0, Color32::WHITE),
            dash,
            gap,
        );
    });
    output.textures_delta.clear();
    let dashes: usize = output
        .shapes
        .iter()
        .map(|clipped| segments(&clipped.shape))
        .sum();
    let across = (view.width() / (dash + gap)) as usize;
    assert!(
        (across / 2..across * 2).contains(&dashes),
        "{dashes} dashes, where {across} cross the view"
    );
}

/// What lies round a thing is dimmed evenly and the thing itself never, wherever the view cuts
/// it off.
#[test]
fn what_is_washed_outside_a_shape_is_everything_but_the_shape() {
    let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
    let half = |across: f32, down: f32| Vec2::new(across, down);
    for (middle, size) in [
        (view.center(), half(120.0, 90.0)),
        (Pos2::new(390.0, 280.0), half(150.0, 120.0)),
        (Pos2::new(-60.0, 150.0), half(140.0, 100.0)),
        (view.center(), half(1000.0, 1000.0)),
        (Pos2::new(900.0, 150.0), half(60.0, 60.0)),
    ] {
        let within = |at: Pos2| {
            let off = at - middle;
            off.x.abs() / size.x + off.y.abs() / size.y
        };
        let corners = [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y].map(|way| middle + way * size);
        let washed = ui::paint::wash_outside(view, &corners, Color32::BLACK);
        for across in 0..20 {
            for down in 0..15 {
                let at = Pos2::ZERO
                    + Vec2::new(across as f32, down as f32) * 20.0
                    + Vec2::new(9.3, 11.7);
                let share = within(at);
                if (share - 1.0).abs() < 0.01 {
                    continue;
                }
                assert_eq!(
                    layers(&washed, at),
                    usize::from(share > 1.0),
                    "at {at:?}, round a shape at {middle:?} reaching {size:?}"
                );
            }
        }
    }
}

/// How many times `shape` paints the point `at`.
fn layers(shape: &Shape, at: Pos2) -> usize {
    match shape {
        Shape::Rect(rect) => usize::from(rect.rect.contains(at)),
        Shape::Mesh(mesh) => (mesh.indices.chunks(3))
            .filter(|corners| {
                let [a, b, c] = [0, 1, 2].map(|nth| mesh.vertices[corners[nth] as usize].pos);
                let side = |from: Pos2, to: Pos2| (to - from).rot90().dot(at - from) > 0.0;
                side(a, b) == side(b, c) && side(b, c) == side(c, a)
            })
            .count(),
        _ => 0,
    }
}

fn segments(shape: &Shape) -> usize {
    match shape {
        Shape::Vec(shapes) => shapes.iter().map(segments).sum(),
        Shape::LineSegment { .. } => 1,
        _ => 0,
    }
}
