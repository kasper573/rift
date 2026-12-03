use engine::core::math::{Pos, Rect, Size};
use engine::core::units::Meters;
use engine::systems::area_map::{MapReaches, sheet_span};
use ui::egui::Vec2;

#[test]
fn the_full_map_zooms_out_in_the_games_steps_until_it_shows_the_whole_area() {
    let reaches = MapReaches(vec![Meters(16.0), Meters(32.0), Meters(64.0)]);
    let sheet = Vec2::new(900.0, 450.0);
    for side in [40.0, 500.0, 10_000_000.0] {
        let area = Rect::new(Pos::new(0.0, 0.0), Size::new(side, side));
        let steps = reaches.steps_over(area, sheet);
        let whole = *steps.last().expect("a step");
        let widest = sheet_span(whole, sheet);
        assert!(
            widest.width >= side * 0.999 && widest.height >= side * 0.999,
            "the widest step shows the whole {side} m area: {widest:?}"
        );
        assert!(
            (widest.width - side).abs() < side * 1e-6 || (widest.height - side).abs() < side * 1e-6,
            "the whole {side} m area fills the sheet one way at its widest: {widest:?}"
        );
        let games: Vec<Meters> = reaches
            .0
            .iter()
            .copied()
            .filter(|reach| reach.0 < whole.0)
            .collect();
        assert!(
            steps.starts_with(&games),
            "the map zooms through the game's own reaches first"
        );
        for pair in steps.windows(2) {
            assert!(
                pair[1].0 > pair[0].0 && pair[1].0 / pair[0].0 <= 2.0 + 1e-9,
                "no step over the {side} m area jumps further than the game's own: {steps:?}"
            );
        }
    }
}
