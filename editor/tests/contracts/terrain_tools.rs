use std::time::{Duration, Instant};

use editor::app::Editor;
use editor::views::area::brush::{Brush, PaintMask, SculptMode, Stroke, StrokeKind, commit};
use editor::views::area::liquid::{Flood, FloodRefused, OpenSides};
use editor::views::area::{AreaSnapshot, AreaTool, contours, nodes, place, scatter, view_key};
use engine::core::ground::{GroundSize, LiquidSurface, TileKey};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Degrees, Meters};
use engine::core::work::Work;
use engine::systems::area::{AreaDef, AreaModule, TerrainDef};
use engine::systems::liquid::LiquidDef;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, path};
use ui::egui;

use crate::support::{self, Frames, area};

const STONE: &str = "stone";

fn game_with_a_stone() -> Game {
    support::game().prop(STONE, json!({ "type": "box", "width": 1.0, "depth": 1.0 }))
}

/// The area as its files hold it.
fn terrain(editor: &editor::app::Editor) -> AreaDef {
    editor
        .read::<AreaDef>(&area())
        .expect("the area is in the project")
        .expect("the area reads")
        .as_ref()
        .clone()
}

#[test]
fn a_sculpt_stroke_lands_in_the_height_map() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let at = Pos::new(4.0, 4.0);
    let before = terrain(&editor);
    let mut stroke = Stroke::begin(
        &Work::default(),
        &before,
        StrokeKind::Sculpt(SculptMode::Raise),
    )
    .expect("a sculpt stroke");
    laid(&mut stroke, &Brush::default(), at, 0.2, Meters(0.0));
    commit(&mut editor, &area(), stroke);
    support::settled(&mut editor);
    let written = editor.project.as_ref().expect("a project").files.unsaved();
    assert!(
        !written.is_empty() && written.iter().all(|file| file.ends_with(".png")),
        "a stroke writes only the maps of the ground it shapes, never the scene: {written:?}"
    );
    let raised = terrain(&editor);
    assert!(
        raised.heights.height_at(at) > before.heights.height_at(at) + Meters(0.1),
        "the ground under the brush rose"
    );
    assert_eq!(
        raised.heights.height_at(Pos::new(0.5, 0.5)),
        before.heights.height_at(Pos::new(0.5, 0.5)),
        "the ground beyond the brush keeps its height"
    );

    let mut lowered = Stroke::begin(
        &Work::default(),
        &raised,
        StrokeKind::Sculpt(SculptMode::Level),
    )
    .expect("a sculpt stroke");
    laid(&mut lowered, &Brush::default(), at, 60.0, Meters(0.0));
    commit(&mut editor, &area(), lowered);
    support::settled(&mut editor);
    assert!(
        terrain(&editor).heights.height_at(at).0.abs() < 0.05,
        "a long level stroke pulls the ground back to the level"
    );
    editor.undo();
    assert!(
        terrain(&editor).heights.height_at(at) > Meters(0.1),
        "undoing one stroke brings the hill back"
    );
}

#[test]
fn strokes_made_one_right_after_another_each_land_as_a_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let key = view_key(&area());
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    editor.views.area.view_mut(&key).tool = AreaTool::Sculpt;
    let steps = |editor: &Editor| {
        editor
            .project
            .as_ref()
            .expect("a project")
            .history
            .applied()
    };
    let before = steps(&editor);
    // Each click comes on the frame after the one before, while the stroke before it is still
    // being laid and the area read again, as a quick hand makes them.
    let clicks = [egui::pos2(760.0, 450.0), egui::pos2(840.0, 450.0)];
    for events in clicks.into_iter().flat_map(support::click) {
        frames.run(events, |ui| {
            editor::views::area::show(&mut editor, ui, &area())
        });
    }
    while editor.views.area.view(&key).laying() {
        std::thread::yield_now();
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    }
    support::settled(&mut editor);
    assert_eq!(
        steps(&editor),
        before + 2,
        "every stroke lands, each a step of its own"
    );
}

#[test]
fn a_paint_stroke_lands_in_the_paint_map_on_the_ground_its_mask_lets_it() {
    let pond = LiquidSurface::from_fn(
        GroundSize {
            width: 8,
            height: 8,
        },
        HEIGHTS,
        |column, _| Meters(if column >= 8 { 0.5 } else { 0.0 }),
    );
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().liquid(support::AREA, &pond), &scratch);
    let before = terrain(&editor);
    let rock = editor
        .reader()
        .expect("a reader")
        .id_of::<TerrainDef>(&path("terrain", testkit::ROCK))
        .expect("rock is a terrain");
    let (middle, wet, dry, beyond) = (
        Pos::new(4.0, 4.0),
        Pos::new(6.0, 4.0),
        Pos::new(2.0, 4.0),
        Pos::new(0.5, 0.5),
    );
    let wide = Brush {
        falloff: 0.0,
        ..Brush::default()
    };
    for (mask, painted, kept) in [
        (PaintMask::Anywhere, vec![wet, dry], vec![beyond]),
        (PaintMask::UnderLiquid, vec![wet], vec![dry, beyond]),
        (PaintMask::DryGround, vec![dry], vec![wet, beyond]),
    ] {
        let masked = StrokeKind::Paint {
            terrain: rock,
            mask,
        };
        let mut stroke =
            Stroke::begin(&Work::default(), &before, masked).expect("room for a terrain");
        laid(&mut stroke, &wide, middle, 0.1, Meters(0.0));
        commit(&mut editor, &area(), stroke);
        support::settled(&mut editor);
        let after = terrain(&editor);
        for at in painted {
            assert_eq!(
                after.terrains[usize::from(after.paint.at(at))],
                rock,
                "{mask:?}: rock lies at {at:?}, listed among the area's terrains"
            );
        }
        for at in kept {
            assert_eq!(
                after.paint.at(at),
                before.paint.at(at),
                "{mask:?}: the ground at {at:?} the brush stays off keeps its terrain"
            );
        }
        editor.undo();
        support::settled(&mut editor);
    }
}

#[test]
fn a_flood_fills_a_basin_to_its_rim_and_is_undone_as_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().pond(), &scratch);
    let (middle, beyond) = (Pos::new(4.0, 4.0), Pos::new(0.5, 0.5));
    let flat = terrain(&editor);
    let mut dug = Stroke::begin(
        &Work::default(),
        &flat,
        StrokeKind::Sculpt(SculptMode::Lower),
    )
    .expect("a stroke");
    let small = Brush {
        radius: Meters(2.0),
        ..Brush::default()
    };
    laid(&mut dug, &small, middle, 0.1, Meters(0.0));
    commit(&mut editor, &area(), dug);
    support::settled(&mut editor);
    let basin = terrain(&editor);
    let pond = editor
        .reader()
        .expect("a reader")
        .id_of::<LiquidDef>(&path("liquid", POND))
        .expect("the pond is a liquid");
    let level = Meters(-0.1);
    assert_eq!(
        Flood::begin(&Work::default(), &basin, beyond, pond, Some(level)).err(),
        Some(FloodRefused::AboveTheLevel {
            ground: Meters(0.0)
        }),
        "ground that stands above the level has nothing to flood"
    );
    let mut flood = Flood::begin(&Work::default(), &basin, middle, pond, Some(level))
        .expect("a basin to flood");
    let began = Instant::now();
    while !flood.spread() {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "a flood left to spread stands whole"
        );
        std::thread::yield_now();
    }
    assert!(
        flood.flooded() > 1.0 && flood.open == OpenSides::default(),
        "the flood fills the basin and stops at its rim, short of the area's edges"
    );
    commit(&mut editor, &area(), flood.stroke);
    support::settled(&mut editor);
    let flooded = terrain(&editor);
    assert!(
        flooded.liquid.depth_at(&flooded.heights, middle) > Meters(0.1),
        "liquid stands in the basin"
    );
    assert_eq!(
        flooded.liquid.depth_at(&flooded.heights, beyond),
        Meters(0.0),
        "the ground beyond the rim stays dry"
    );
    assert_eq!(flooded.liquids, [pond], "the area names the liquid laid");
    assert!(
        Flood::begin(&Work::default(), &flooded, middle, pond, Some(level)).is_err(),
        "liquid already standing at the level takes no more"
    );
    editor.undo();
    let undone = terrain(&editor);
    assert_eq!(
        undone.liquid.depth_at(&undone.heights, middle),
        Meters(0.0),
        "undoing the flood leaves the basin dry"
    );
    assert!(undone.liquids.is_empty(), "and the area names no liquid");
}

#[test]
fn placing_and_scattering_a_prop_land_as_modules() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game_with_a_stone(), &scratch);
    let stone = path("prop", STONE);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area opens");
    place::place_prop(
        &mut editor,
        &snapshot,
        &stone,
        Pos::new(3.0, 3.5),
        Degrees(45.0),
    );
    let region = Rect::new(Pos::new(4.0, 4.0), Size::new(3.0, 2.0));
    scatter::scatter(&mut editor, &snapshot, &stone, region);
    editor.finish_busy();
    let modules = nodes::modules(&support::scene(&editor, &area()));
    let placed: Vec<&AreaModule> = modules.iter().map(|node| node.module()).collect();
    assert!(placed.iter().any(|module| matches!(
        module,
        AreaModule::Prop(prop) if prop.at == Pos::new(3.0, 3.5) && prop.yaw == Degrees(45.0)
    )));
    assert!(placed.iter().any(|module| matches!(
        module,
        AreaModule::Scatter(scatter) if scatter.region == region
    )));
}

#[test]
fn contours_follow_the_whole_metres_of_a_hill() {
    let scratch = tempfile::tempdir().expect("scratch");
    let editor = support::open(
        Game::new()
            .area(support::AREA, &Map::open(16, 16), json!([]))
            .hero(support::AREA, 1.0, 1.0)
            .engine_rows()
            .whole(),
        &scratch,
    );
    let flat = terrain(&editor);
    let tile = TileKey {
        level: 0,
        column: 0,
        row: 0,
    };
    let flat_contours = contours::trace_tile(&flat.heights, &flat.liquid, tile);
    assert!(flat_contours.heights.is_empty() && flat_contours.depths.is_empty());
    let at = Pos::new(8.0, 8.0);
    let mut stroke = Stroke::begin(
        &Work::default(),
        &flat,
        StrokeKind::Sculpt(SculptMode::Raise),
    )
    .expect("a sculpt stroke");
    laid(&mut stroke, &Brush::default(), at, 8.0, Meters(0.0));
    let traced = contours::trace_tile(&stroke.heights, &stroke.liquid, tile).heights;
    let heights: Vec<f64> = traced.iter().map(|contour| contour.level.0).collect();
    assert!(
        heights.contains(&1.0),
        "a hill crosses the metre: {heights:?}"
    );
    assert!(
        traced.iter().all(|contour| !contour.segments.is_empty()),
        "every contour has a line"
    );
}

/// Dabs `stroke` with `brush` at `at` for `seconds`, waiting until the ground under it is read
/// and the dab laid.
fn laid(stroke: &mut Stroke, brush: &Brush, at: Pos<Meters>, seconds: f32, level: Meters) {
    stroke.dab(brush, at, seconds, level);
    while !stroke.lay() {
        std::thread::yield_now();
    }
}
