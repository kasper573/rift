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

fn segments(shape: &Shape) -> usize {
    match shape {
        Shape::Vec(shapes) => shapes.iter().map(segments).sum(),
        Shape::LineSegment { .. } => 1,
        _ => 0,
    }
}
