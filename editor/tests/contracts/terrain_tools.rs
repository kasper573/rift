use std::sync::Arc;

use editor::app::Editor;
use editor::project::watch::FolderChange;
use editor::tabs::{EditorPage, page_in_front};
use editor::views::area::brush::{
    Brush, HeldStroke, LARGEST_RADIUS, PaintMask, PlayedOn, SculptMode, Stroke, StrokeKind, commit,
};
use editor::views::area::draw::{self, DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Kind};
use editor::views::area::liquid::{Flood, OpenSides};
use editor::views::area::{catalogue, contours, nodes, view_key};
use engine::core::ground::{GroundHeight, GroundSize, Heightfield, LiquidSurface, Relief, TileKey};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use engine::core::work::Work;
use engine::systems::area::{AreaDef, AreaModule, TerrainDef};
use engine::systems::liquid::LiquidDef;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, box_footprint, path};
use ui::egui;

use crate::support::{self, Frames, Window, area};

const STONE: &str = "stone";

fn wide_open() -> Game {
    support::game().area(support::AREA, &Map::open(32, 32), json!([]))
}

fn game_with_a_stone() -> Game {
    support::game().prop(STONE, box_footprint(1.0, 1.0))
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
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Raise),
    )
    .expect("a sculpt stroke");
    laid(&mut stroke, &Brush::default(), at, 0.2);
    commit(&mut editor, &area(), stroke);
    let project = support::settled(&mut editor);
    let step = project.history.steps().last().expect("a step");
    let written: Vec<&String> = step.after.iter().map(|after| &after.file).collect();
    assert!(
        step.scenes.is_empty()
            && !written.is_empty()
            && written.iter().all(|file| file.ends_with(".png")),
        "a stroke writes only the maps of the ground it shapes, never the scene: {written:?}"
    );
    let raised = terrain(&editor);
    assert!(
        raised.heights.whole(testkit::off()).height_at(at)
            > before.heights.whole(testkit::off()).height_at(at) + Meters(0.1),
        "the ground under the brush rose"
    );
    assert_eq!(
        raised
            .heights
            .whole(testkit::off())
            .height_at(Pos::new(0.5, 0.5)),
        before
            .heights
            .whole(testkit::off())
            .height_at(Pos::new(0.5, 0.5)),
        "the ground beyond the brush keeps its height"
    );

    let mut lowered = Stroke::begin(
        &Work::default(),
        &raised,
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Level),
    )
    .expect("a sculpt stroke");
    laid(&mut lowered, &Brush::default(), Pos::new(0.5, 0.5), 0.01);
    laid(&mut lowered, &Brush::default(), at, 60.0);
    commit(&mut editor, &area(), lowered);
    support::settled(&mut editor);
    assert!(
        terrain(&editor)
            .heights
            .whole(testkit::off())
            .height_at(at)
            .0
            .abs()
            < 0.05,
        "a long level stroke pulls the ground to the height where it began"
    );
    editor.undo();
    support::settled(&mut editor);
    assert!(
        terrain(&editor).heights.whole(testkit::off()).height_at(at) > Meters(0.1),
        "undoing one stroke brings the hill back"
    );

    let high = before.relief.highest.0 + 5.0;
    shaped_to(&mut editor, at, SculptMode::Raise, 2.0);
    for (mode, stop, reaches, why) in [
        (SculptMode::Raise, 3.0, 3.0, "rising stops at it from below"),
        (
            SculptMode::Raise,
            1.0,
            3.0,
            "ground past it is not pulled down",
        ),
        (
            SculptMode::Lower,
            1.0,
            1.0,
            "sinking stops at it from above",
        ),
        (
            SculptMode::Lower,
            2.0,
            1.0,
            "ground past it is not pulled up",
        ),
    ] {
        assert_eq!(
            height(&shaped_to(&mut editor, at, mode, stop), at),
            Meters(reaches),
            "{why}"
        );
    }

    let narrow = terrain(&editor);
    let tall = shaped_to(&mut editor, at, SculptMode::Raise, high);
    assert!(
        height(&tall, at) == Meters(high) && tall.relief.highest >= Meters(high),
        "a stroke past the area's height limits widens them: {:?}",
        tall.relief
    );
    editor.undo();
    support::settled(&mut editor);
    let undone = terrain(&editor);
    assert_eq!(
        (undone.relief, height(&undone, at)),
        (narrow.relief, height(&narrow, at)),
        "one undo brings back the ground and the limits together"
    );

    let brush = Brush {
        radius: LARGEST_RADIUS,
        soft_edge: false,
        stops_at: Some(Meters(-1.0)),
        ..Brush::default()
    };
    let mut wide = Stroke::begin(
        &Work::default(),
        &undone,
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Lower),
    )
    .expect("a sculpt stroke");
    laid(&mut wide, &brush, at, 10_000.0);
    commit(&mut editor, &area(), wide);
    support::settled(&mut editor);
    let sunk = terrain(&editor);
    for corner in [Pos::new(0.0, 0.0), at, Pos::new(8.0, 8.0)] {
        assert_eq!(
            height(&sunk, corner),
            Meters(-1.0),
            "a ring wider than the area shapes all of it, at {corner:?}"
        );
    }
}

/// Where most of a world lies as high as its limit, each stroke raises the limit all of it was made
/// within, and lands all the same.
#[test]
fn strokes_past_the_limit_of_ground_as_wide_as_a_world_each_land() {
    let world = GroundSize {
        width: 10_000_000,
        height: 10_000_000,
    };
    let relief = Relief {
        detail: 200,
        roughness: 25,
        ..HEIGHTS
    };
    let mut heights = Heightfield::flat(world, relief);
    heights.put_level(heights.top(), |_, _| Some(GroundHeight::of(relief.highest)));
    let game = Game::new()
        .area_of_size(support::AREA, world, &Map::open(8, 8), json!([]))
        .ground(support::AREA, &heights)
        .edit("area", support::AREA, |area| {
            area["made"] = json!({ "detail": relief.detail, "roughness": relief.roughness });
        })
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let brush = Brush {
        radius: Meters(6.0),
        ..Brush::default()
    };
    for at in [40.0, 80.0, 120.0].map(|along| Pos::new(along, 40.0)) {
        let raise = StrokeKind::Sculpt(SculptMode::Raise);
        let on = played_on(&mut editor);
        let mut stroke =
            Stroke::begin(&Work::default(), &terrain(&editor), on, raise).expect("a stroke");
        for _ in 0..6 {
            laid(&mut stroke, &brush, at, 0.5);
            draw_round(&stroke.shown.heights, at);
        }
        commit(&mut editor, &area(), stroke);
        support::settled(&mut editor);
        let written = terrain(&editor);
        assert!(
            height(&written, at) > relief.highest && written.relief.highest > relief.highest,
            "the stroke at {at:?} lands past the limit the ground had: {:?}",
            written.relief
        );
    }
}

/// Reads `heights` at each of its levels round `at`, as a view drawing the ground from there does.
fn draw_round(heights: &Heightfield, at: Pos<Meters>) {
    for level in 0..=heights.top() {
        let along = |at: f64| (at / TileKey::spacing(level).0) as i64 - 256;
        heights
            .whole(testkit::off())
            .block_kept(level, (along(at.x), along(at.y)), 512, 512);
    }
}

/// The area once a long stroke at `at`, stopping at `stop`, is written: of a brush whose sheer
/// rim stays clear of where the game starts, which must stay ground to walk on.
fn shaped_to(editor: &mut Editor, at: Pos<Meters>, mode: SculptMode, stop: f64) -> AreaDef {
    let brush = Brush {
        radius: Meters(2.0),
        stops_at: Some(Meters(stop)),
        ..Brush::default()
    };
    let what = StrokeKind::Sculpt(mode);
    let mut stroke = Stroke::begin(&Work::default(), &terrain(editor), played_on(editor), what)
        .expect("a sculpt stroke");
    laid(&mut stroke, &brush, at, 10_000.0);
    let shown = stroke.shown.heights.whole(testkit::off()).height_at(at);
    commit(editor, &area(), stroke);
    assert_eq!(
        support::refused(editor),
        None,
        "the game loads with the stroke"
    );
    let written = terrain(editor);
    assert_eq!(
        height(&written, at),
        shown,
        "the files hold the ground the stroke showed"
    );
    written
}

fn height(area: &AreaDef, at: Pos<Meters>) -> Meters {
    area.heights.whole(testkit::off()).height_at(at)
}

#[test]
fn strokes_made_one_right_after_another_each_land_as_a_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let key = view_key(&area());
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    editor.views.area.view_mut(&key).drawing.arm(Armed::Shape);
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
    support::come(&editor.work.clone(), "the strokes laid", || {
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        (!editor.views.area.view(&key).laying()).then_some(())
    });
    support::settled(&mut editor);
    assert_eq!(
        steps(&editor),
        before + 2,
        "every stroke lands, each a step of its own"
    );
}

/// A stroke is the button's that began it: whatever comes between it and the button let go, what
/// the brush painted is written as one step, which undo takes back.
#[test]
fn a_stroke_lands_whatever_comes_between_it_and_the_button_let_go() {
    type Between = fn(&mut Editor, &mut Window, egui::Pos2);
    let cases: [(&str, Between, bool); 3] = [
        (
            "the other button pressed",
            |editor, window, at| {
                for pressed in [true, false] {
                    window.pass(editor, button(at, egui::PointerButton::Secondary, pressed));
                }
            },
            true,
        ),
        (
            "another page opened",
            |editor, window, _| {
                editor.open_page(EditorPage::Help);
                window.pass(editor, Vec::new());
            },
            false,
        ),
        (
            "another card taken up",
            |editor, _, _| {
                let stone = Armed::File(path("prop", STONE));
                catalogue::arm(editor, &view_key(&area()), stone);
            },
            false,
        ),
    ];
    for (what, between, paints_on) in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(wide_open().prop(STONE, box_footprint(1.0, 1.0)), &scratch);
        editor.open_path(&area());
        let mut window = Window::new(1600.0);
        let stage = window.told(&mut editor).stage.expect("the stage is told");
        let from = stage.rect.center();
        let to = from + egui::vec2(200.0, 0.0);
        let mut ground_at = |editor: &mut Editor, at| {
            window.frame(editor, vec![egui::Event::PointerMoved(at)]);
            let stage = window.told(editor).stage.expect("the stage is told");
            stage.pointer.expect("the pointer is over the ground")
        };
        let [began, ended] = [from, to].map(|at| ground_at(&mut editor, at));
        let flat = [began, ended].map(|at| height(&terrain(&editor), at));
        let steps = |editor: &Editor| editor.project.as_ref().map(|open| open.history.applied());
        let before = steps(&editor).expect("a project");

        let near = raise_from(&mut editor, &mut window, from);
        between(&mut editor, &mut window, near);
        window.pass(&mut editor, vec![egui::Event::PointerMoved(to)]);
        window.pass(&mut editor, Vec::new());
        let_go(&mut editor, &mut window, to);
        assert_eq!(steps(&editor), Some(before + 1), "{what}: one step");
        let painted = terrain(&editor);
        assert!(
            height(&painted, began) > flat[0],
            "{what}: what was painted is written"
        );
        assert_eq!(
            height(&painted, ended) > flat[1],
            paints_on,
            "{what}: the brush goes on only while the stroke is still its button's"
        );

        editor.undo();
        support::settled(&mut editor);
        assert_eq!(steps(&editor), Some(before), "{what}: one step back");
        assert_eq!(
            [began, ended].map(|at| height(&terrain(&editor), at)),
            flat,
            "{what}: the ground is as it was"
        );
        assert_eq!(
            page_in_front(&editor),
            Some(EditorPage::Area { key: area() }),
            "{what}: undo leads to where it was painted"
        );
    }
}

/// Going back over a stroke laid once its page was left selects what was selected there, wherever
/// that stands by then.
#[test]
fn undoing_a_stroke_laid_out_of_sight_selects_what_was_selected_on_its_page() {
    let scratch = tempfile::tempdir().expect("scratch");
    let stones = [5.0, 25.0].map(
        |x| json!({ "type": "thing", "prop": path("prop", STONE), "at": { "x": x, "y": 28.0 } }),
    );
    let game = support::game().prop(STONE, box_footprint(1.0, 1.0)).area(
        support::AREA,
        &Map::open(32, 32),
        json!(stones),
    );
    let mut editor = support::open(game, &scratch);
    editor.open_path(&area());
    let mut window = Window::new(1600.0);
    let stage = window.told(&mut editor).stage.expect("the stage is told");
    raise_from(&mut editor, &mut window, stage.rect.center());
    editor.select_nodes(&area(), vec!["/1".to_owned()]);

    editor.open_page(EditorPage::Help);
    let removed = nodes::change_scene(&mut editor, &area(), |scene| {
        nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
        Some("Take the first away".to_owned())
    });
    assert!(removed, "{}", support::told(&editor));
    let_go(&mut editor, &mut window, stage.rect.center());
    let last = |editor: &Editor| {
        let steps = editor.project.as_ref().expect("a project").history.steps();
        steps.last().expect("a step").label.clone()
    };
    assert_ne!(last(&editor), "Take the first away", "the stroke is laid");

    editor.undo();
    support::settled(&mut editor);
    assert_eq!(
        page_in_front(&editor),
        Some(EditorPage::Area { key: area() })
    );
    assert_eq!(
        editor.selection.parts,
        ["/0"],
        "the stone selected is the first now"
    );
}

/// A game closed right after a stroke holds it when it is opened again.
#[test]
fn a_stroke_still_being_laid_as_the_game_closes_is_written_first() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(wide_open(), &scratch);
    editor.open_path(&area());
    let mut window = Window::new(1600.0);
    let hill = Pos::new(16.0, 16.0);
    let flat = height(&terrain(&editor), hill);
    let game = support::game_name(&scratch.path().join("game"));
    window.click(&mut editor, &game);
    let close = window
        .frame(&mut editor, Vec::new())
        .leftmost("Close this game");
    let mut raises = HeldStroke::new(StrokeKind::Sculpt(SculptMode::Raise));
    raises.dab(&Brush::default(), hill, 0.5);
    raises.end();
    let view = editor.views.area.view_mut(&view_key(&area()));
    view.held_strokes.push_back(raises);
    for events in support::click(close) {
        window.pass(&mut editor, events);
    }
    support::come(&editor.work.clone(), "the game closed", || {
        window.pass(&mut editor, Vec::new());
        editor.poll_project();
        editor.poll_busy();
        editor.project.is_none().then_some(())
    });
    let reopened = support::reopen(&scratch);
    assert!(height(&terrain(&reopened), hill) > flat);
}

/// Undone while the brush is still on it, a stroke is what is taken back, whole, and not the step
/// before it; redone, it lies again.
#[test]
fn undo_in_the_middle_of_a_stroke_takes_that_stroke_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(wide_open(), &scratch);
    let mut window = Window::new(1600.0);
    let far = Pos::new(3.0, 3.0);
    raise_a_step(&mut editor, far);
    let (stage, middle) = stage_middle(&mut editor, &mut window);
    let before = [far, middle].map(|at| height(&terrain(&editor), at));
    let steps = |editor: &Editor| editor.project.as_ref().map(|open| open.history.applied());

    let near = raise_from(&mut editor, &mut window, stage);
    editor.undo();
    let to = near + egui::vec2(12.0, 0.0);
    window.pass(&mut editor, vec![egui::Event::PointerMoved(to)]);
    let_go(&mut editor, &mut window, to);
    assert_eq!(steps(&editor), Some(1), "the step before it stands");
    let now = [far, middle].map(|at| height(&terrain(&editor), at));
    assert_eq!(now, before);

    editor.redo();
    support::settled(&mut editor);
    assert_eq!(steps(&editor), Some(2));
    assert!(height(&terrain(&editor), middle) > before[1]);
}

/// What another program saves of the ground while the brush is on it stays: the stroke writes what
/// it painted over it, and nothing else.
#[test]
fn a_stroke_lands_on_the_ground_the_files_hold_by_the_time_it_is_written() {
    let far = Pos::new(3.0, 3.0);
    for is_saved in [true, false] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(wide_open(), &scratch);
        let mut window = Window::new(1600.0);
        let flat = height(&terrain(&editor), far);
        raise_a_step(&mut editor, far);
        let raised = height(&terrain(&editor), far);
        let project = editor.project.as_ref().expect("a project");
        let step = project.history.steps().last().expect("a step");
        let tiles = step
            .after
            .iter()
            .filter(|after| after.file.ends_with(".png"));
        let saved: Vec<_> = tiles
            .map(|tile| (tile.file.clone(), project.files.get(&tile.file)))
            .collect();
        if is_saved {
            editor.undo();
        }
        support::written(&mut editor);
        let (stage, middle) = stage_middle(&mut editor, &mut window);
        let below = height(&terrain(&editor), middle);

        let near = raise_from(&mut editor, &mut window, stage);
        window.pass(&mut editor, Vec::new());
        for (file, bytes) in &saved {
            let on_disk = scratch.path().join("game").join(file);
            if is_saved {
                std::fs::create_dir_all(on_disk.parent().expect("a folder")).expect("made");
                std::fs::write(on_disk, bytes.as_ref().expect("its bytes")).expect("saved");
            } else {
                std::fs::remove_file(on_disk).expect("removed");
            }
        }
        let changed = saved.iter().map(|(file, _)| file.clone()).collect();
        let project = editor.project.as_mut().expect("a project");
        project.outside_changes(FolderChange::Files(changed));
        window.pass(&mut editor, Vec::new());
        let_go(&mut editor, &mut window, near);

        let theirs = if is_saved { raised } else { flat };
        let now = terrain(&editor);
        assert_eq!(height(&now, far), theirs, "saved: {is_saved}");
        assert!(height(&now, middle) > below, "saved: {is_saved}");
        support::written(&mut editor);
        editor.undo();
        support::settled(&mut editor);
        let now = [far, middle].map(|at| height(&terrain(&editor), at));
        assert_eq!(now, [theirs, below], "saved: {is_saved}: one step back");
    }
}

/// Raises the ground at `at` by a stroke of its own.
fn raise_a_step(editor: &mut Editor, at: Pos<Meters>) {
    let raise = StrokeKind::Sculpt(SculptMode::Raise);
    let on = played_on(editor);
    let mut stroke =
        Stroke::begin(&Work::default(), &terrain(editor), on, raise).expect("a stroke");
    laid(&mut stroke, &Brush::default(), at, 0.5);
    commit(editor, &area(), stroke);
    support::settled(editor);
}

/// The middle of the stage of the area's page, and the ground there.
fn stage_middle(editor: &mut Editor, window: &mut Window) -> (egui::Pos2, Pos<Meters>) {
    editor.open_path(&area());
    let stage = window.told(editor).stage.expect("the stage is told");
    let middle = stage.rect.center();
    window.frame(editor, vec![egui::Event::PointerMoved(middle)]);
    let stage = window.told(editor).stage.expect("the stage is told");
    let ground = stage.pointer.expect("the pointer is over the ground");
    (middle, ground)
}

/// Begins to raise the ground at `from` by hand: where the pointer is then, its button down.
fn raise_from(editor: &mut Editor, window: &mut Window, from: egui::Pos2) -> egui::Pos2 {
    catalogue::arm(editor, &view_key(&area()), Armed::Shape);
    let near = from + egui::vec2(12.0, 0.0);
    window.pass(editor, vec![egui::Event::PointerMoved(from)]);
    window.pass(editor, button(from, egui::PointerButton::Primary, true));
    window.pass(editor, vec![egui::Event::PointerMoved(near)]);
    near
}

/// Lets go of the button at `at`, and has all that was painted with it reach the files.
fn let_go(editor: &mut Editor, window: &mut Window, at: egui::Pos2) {
    window.pass(editor, button(at, egui::PointerButton::Primary, false));
    support::come(&editor.work.clone(), "the stroke laid", || {
        window.pass(editor, Vec::new());
        let view = editor.views.area.view(&view_key(&area()));
        (!view.laying()).then_some(())
    });
    support::settled(editor);
}

fn button(at: egui::Pos2, button: egui::PointerButton, pressed: bool) -> Vec<egui::Event> {
    vec![egui::Event::PointerButton {
        pos: at,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }]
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
    let sandy = support::game().liquid(support::AREA, &pond).row(
        "terrain",
        "sand",
        json!({
            "color": [200, 180, 120, 255],
            "footstep": path("sound", testkit::STEP),
        }),
    );
    let mut editor = support::open(sandy, &scratch);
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
        soft_edge: false,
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
        let mut stroke = Stroke::begin(&Work::default(), &before, played_on(&mut editor), masked)
            .expect("room for a terrain");
        laid(&mut stroke, &wide, middle, 0.1);
        commit(&mut editor, &area(), stroke);
        support::settled(&mut editor);
        let after = terrain(&editor);
        for at in painted {
            assert_eq!(
                after.terrains.get(after.paint.whole(testkit::off()).at(at)),
                Some(rock),
                "{mask:?}: rock lies at {at:?}, numbered among the area's terrains"
            );
        }
        for at in kept {
            assert_eq!(
                after.paint.whole(testkit::off()).at(at),
                before.paint.whole(testkit::off()).at(at),
                "{mask:?}: the ground at {at:?} the brush stays off keeps its terrain"
            );
        }
        editor.undo();
        support::settled(&mut editor);
    }

    let painted = |editor: &mut Editor, what: StrokeKind, dab: &dyn Fn(&mut HeldStroke)| {
        let mut held = HeldStroke::new(what);
        dab(&mut held);
        held.end();
        let mut stroke = held
            .begin(&Work::default(), &terrain(editor), played_on(editor), None)
            .expect("room for a terrain");
        support::come(&stroke.work.clone(), "the stroke whole", || {
            stroke.lay();
            stroke.is_whole().then_some(())
        });
        commit(editor, &area(), stroke);
        support::settled(editor);
        terrain(editor)
    };
    let rock_at = |area: &AreaDef, at: Pos<Meters>| {
        area.terrains.get(area.paint.whole(testkit::off()).at(at)) == Some(rock)
    };
    let anywhere = StrokeKind::Paint {
        terrain: rock,
        mask: PaintMask::Anywhere,
    };
    let filled = painted(&mut editor, anywhere, &|held| {
        held.fill(
            &wide,
            vec![
                Pos::new(1.0, 1.0),
                Pos::new(3.0, 1.0),
                Pos::new(3.0, 3.0),
                Pos::new(1.0, 3.0),
            ],
        );
    });
    assert!(
        rock_at(&filled, Pos::new(1.25, 1.25))
            && rock_at(&filled, Pos::new(2.75, 2.75))
            && !rock_at(&filled, Pos::new(3.5, 2.0))
            && !rock_at(&filled, Pos::new(2.0, 0.5)),
        "a fill paints all of its outline and nothing past it"
    );
    let sand = editor
        .reader()
        .expect("a reader")
        .id_of::<TerrainDef>(&path("terrain", "sand"))
        .expect("sand is a terrain");
    let pressed_on = painted(
        &mut editor,
        StrokeKind::Paint {
            terrain: sand,
            mask: PaintMask::Pressed,
        },
        &|held| held.dab(&wide, Pos::new(2.0, 2.0), 0.1),
    );
    let sand_at = |at: Pos<Meters>| {
        pressed_on
            .terrains
            .get(pressed_on.paint.whole(testkit::off()).at(at))
            == Some(sand)
    };
    assert!(
        sand_at(Pos::new(2.0, 2.0))
            && sand_at(Pos::new(1.25, 1.25))
            && !sand_at(Pos::new(3.5, 2.0))
            && !sand_at(Pos::new(2.0, 4.0)),
        "what the press lands on keeps the stroke to the terrain its first dab lay on"
    );
    let taken_off = painted(
        &mut editor,
        StrokeKind::Unpaint {
            mask: PaintMask::Anywhere,
        },
        &|held| held.dab(&wide, Pos::new(2.0, 2.0), 0.1),
    );
    assert_eq!(
        taken_off.paint.whole(testkit::off()).at(Pos::new(2.0, 2.0)),
        before.paint.whole(testkit::off()).at(Pos::new(2.0, 2.0)),
        "Ctrl takes the hand paint off, and the ground shows what lay there before it"
    );

    // Ground level to the west of the middle, rising as steeply as it runs to the east of it.
    let scratch = tempfile::tempdir().expect("scratch");
    let ramp = Heightfield::from_fn(
        GroundSize {
            width: 8,
            height: 8,
        },
        HEIGHTS,
        |column, _| Meters(f64::from(column.saturating_sub(8)) * 0.5),
    );
    let mut editor = support::open(
        support::game().tiles(support::AREA, engine::systems::area::HEIGHT, &ramp),
        &scratch,
    );
    let mut stroke = Stroke::begin(
        &Work::default(),
        &terrain(&editor),
        played_on(&mut editor),
        anywhere,
    )
    .expect("room for a terrain");
    let steep = Brush {
        steeper_than: Some(Degrees(30.0)),
        ..wide
    };
    laid(&mut stroke, &steep, middle, 0.1);
    commit(&mut editor, &area(), stroke);
    support::settled(&mut editor);
    let sloped = terrain(&editor);
    assert!(
        rock_at(&sloped, Pos::new(6.0, 4.0)) && !rock_at(&sloped, Pos::new(2.0, 4.0)),
        "only steeper than keeps the stroke off the gentler ground"
    );

    // A brush wide enough to lay its paint coarse, and a narrow one that takes some of it off.
    let scratch = tempfile::tempdir().expect("scratch");
    let broad = Game::new()
        .area(support::AREA, &Map::open(256, 256), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole();
    let mut editor = support::open(broad, &scratch);
    let (spot, away) = (Pos::new(128.0, 128.0), Pos::new(150.0, 128.0));
    let own = terrain(&editor).paint.whole(testkit::off()).at(spot);
    let coarse = Brush {
        radius: Meters(100.0),
        ..wide
    };
    painted(&mut editor, anywhere, &|held| held.dab(&coarse, spot, 0.1));
    let stripped = painted(
        &mut editor,
        StrokeKind::Unpaint {
            mask: PaintMask::Anywhere,
        },
        &|held| held.dab(&wide, spot, 0.1),
    );
    assert!(
        stripped.paint.whole(testkit::off()).at(spot) == own && rock_at(&stripped, away),
        "Ctrl takes off paint however coarse it was laid, and only under the brush"
    );

    // The scene lays two terrains of its own, setts and then sand, and a stroke paints sand.
    let scratch = tempfile::tempdir().expect("scratch");
    let yard = |name: &str, x: f64| {
        json!({
            "type": "floor", "floor": path("floor", name), "height": 0.0,
            "outline": [[x, 6.0], [x + 1.0, 6.0], [x + 1.0, 7.0], [x, 7.0]],
        })
    };
    let yards = ["setts", "sand"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.row(
                "terrain",
                name,
                json!({
                    "color": [120, 120, 120, 255],
                    "footstep": path("sound", testkit::STEP),
                }),
            )
            .row("floor", name, json!({ "made_of": path("terrain", name) }))
        });
    let yards = yards.edit_scene(support::AREA, |scene| {
        *scene = json!([yard("setts", 1.0), yard("sand", 4.0)]);
    });
    let mut editor = support::open(yards, &scratch);
    let sand = editor
        .reader()
        .expect("a reader")
        .id_of::<TerrainDef>(&path("terrain", "sand"))
        .expect("sand is a terrain");
    let on = played_on(&mut editor);
    let mut stroke = Stroke::begin(
        &Work::default(),
        &terrain(&editor),
        on.clone(),
        StrokeKind::Paint {
            terrain: sand,
            mask: PaintMask::Anywhere,
        },
    )
    .expect("room for a terrain");
    laid(&mut stroke, &wide, middle, 0.1);
    support::come(&stroke.work.clone(), "the dab laid", || {
        stroke.lay().then_some(())
    });
    let shown = stroke.terrain();
    assert_eq!(
        shown.terrains[usize::from(shown.ground.paint.whole(testkit::off()).at(middle))],
        path("terrain", "sand"),
        "a stroke shows the terrain it paints where it paints it"
    );
    commit(&mut editor, &area(), stroke);
    support::settled(&mut editor);
    let held = terrain(&editor).terrains.in_order();
    let reader = editor.reader().expect("a reader");
    assert_eq!(
        held,
        [testkit::TURF, testkit::ROCK, "sand"]
            .map(|name| reader.id_of(&path("terrain", name)).expect("a terrain")),
        "and gives the area no other terrain, though its scene lays more"
    );
}

#[test]
fn an_armed_liquid_shows_the_basin_to_its_rim_and_a_click_lays_a_body_of_it_as_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().pond(), &scratch);
    let (middle, beyond) = (Pos::new(4.0, 4.0), Pos::new(0.5, 0.5));
    let flat = terrain(&editor);
    let mut dug = Stroke::begin(
        &Work::default(),
        &flat,
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Lower),
    )
    .expect("a stroke");
    let small = Brush {
        radius: Meters(2.0),
        ..Brush::default()
    };
    laid(&mut dug, &small, middle, 0.1);
    commit(&mut editor, &area(), dug);
    support::settled(&mut editor);
    let basin = terrain(&editor);
    let pond_path = path("liquid", POND);
    let pond = editor
        .reader()
        .expect("a reader")
        .id_of::<LiquidDef>(&pond_path)
        .expect("the pond is a liquid");
    let level = Meters(-0.1);
    let mut flooded = |from: Pos<Meters>| {
        let work = Work::default();
        let mut flood = Flood::begin(&work, &basin, played_on(&mut editor), from, pond, level)
            .expect("room for a liquid");
        support::come(&work, "the flood whole", || flood.spread().then_some(()));
        flood
    };
    assert_eq!(
        flooded(beyond).flooded(),
        0.0,
        "ground that stands above the level has nothing to flood"
    );
    let flood = flooded(middle);
    assert!(
        flood.flooded() > 1.0 && flood.open == OpenSides::default(),
        "the shore shown fills the basin and stops at its rim, short of the area's edges"
    );

    let armed = Armed::File(pond_path);
    let click = |at: Pos<Meters>| Gesture::click(DrawShape::Patch, at);
    let lying = |editor: &mut Editor, at: Pos<Meters>| {
        let snapshot = support::shown(editor, &area());
        snapshot
            .area()
            .whole(testkit::off())
            .lying_at(at)
            .map(|lying| lying.depth)
    };
    let lay = |editor: &mut Editor, gesture: Gesture, notches: i32| {
        pour(editor, &armed, &gesture, notches)
    };
    lay(&mut editor, click(middle), -3);
    let poured = terrain(&editor);
    assert!(
        poured
            .liquids
            .get(poured.liquid_map.whole(testkit::off()).at(middle))
            == Some(pond)
            && nodes::modules(&support::scene(&editor, &area())).is_empty(),
        "a click of an armed liquid lays it on the area's own ground, and nothing in its scene"
    );
    assert!(
        lying(&mut editor, middle).is_some_and(|depth| depth > Meters(0.1)),
        "liquid stands in the basin"
    );
    assert_eq!(
        lying(&mut editor, beyond),
        None,
        "the ground beyond the rim stays dry"
    );
    assert_eq!(
        catalogue::hotbar(&editor).slot(0),
        Some(&armed),
        "the kind laid is kept on the hotbar"
    );
    lay(&mut editor, click(middle).taking_away(), -3);
    assert_eq!(
        lying(&mut editor, middle),
        None,
        "the same click with Ctrl held takes the body away"
    );
    editor.undo();
    support::settled(&mut editor);
    assert!(
        lying(&mut editor, middle).is_some(),
        "undoing brings the body back as one step"
    );
    let mut beside = Stroke::begin(
        &Work::default(),
        &terrain(&editor),
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Raise),
    )
    .expect("a stroke");
    laid(&mut beside, &small, beyond, 0.1);
    let shown = &beside.shown;
    assert!(
        shown.heights.whole(testkit::off()).height_at(beyond)
            > basin.heights.whole(testkit::off()).height_at(beyond)
            && shown
                .liquid
                .whole(testkit::off())
                .depth_at(shown.heights.whole(testkit::off()), middle)
                > Meters(0.1),
        "a stroke shows the ground as it is played: raised under the brush, with the body \
         laid still standing in the basin"
    );

    let scratch = tempfile::tempdir().expect("scratch");
    let wide = GroundSize {
        width: 2200,
        height: 2200,
    };
    let game = Game::new()
        .area_of_size(support::AREA, wide, &Map::open(8, 8), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .pond();
    let mut editor = support::open(game, &scratch);
    let (crater, flank, plain) = (
        Pos::new(1100.0, 1100.0),
        Pos::new(1105.0, 1100.0),
        Pos::new(1160.0, 1100.0),
    );
    for (mode, radius, seconds) in [
        (SculptMode::Raise, 12.0, 0.4),
        (SculptMode::Lower, 3.0, 0.2),
    ] {
        let mut stroke = Stroke::begin(
            &Work::default(),
            &terrain(&editor),
            played_on(&mut editor),
            StrokeKind::Sculpt(mode),
        )
        .expect("a stroke");
        let brush = Brush {
            radius: Meters(radius),
            ..Brush::default()
        };
        laid(&mut stroke, &brush, crater, seconds);
        commit(&mut editor, &area(), stroke);
        support::settled(&mut editor);
    }
    lay(&mut editor, click(flank), 0);
    assert_eq!(
        (
            lying(&mut editor, flank),
            editor.messages.newest().map(|told| told.text.as_str())
        ),
        (
            None,
            Some("The ground holds no liquid here: it would run east")
        ),
        "a click on a slope is refused, saying which way the liquid would run"
    );
    lay(&mut editor, click(crater), 40);
    assert!(
        lying(&mut editor, crater).is_some() && lying(&mut editor, plain).is_none(),
        "on ground wider than a body reaches, the level stops at the hollow's rim however far \
         over the ground the card asks for"
    );
    assert_eq!(
        editor.project.as_ref().expect("a project").flaws.len(),
        0,
        "the body laid holds within its reach"
    );
}

/// A river drawn over a hillside is cut into it, runs only downhill whatever the ground does under
/// the line, and is one step to undo: the ground, the liquid and what liquid it is come back
/// together.
#[test]
fn a_river_drawn_over_the_ground_falls_all_the_way_and_is_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let size = GroundSize {
        width: 64,
        height: 24,
    };
    let bumpy = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        let x = column as f32 / 2.0;
        Meters(f64::from(6.0 - x * 0.06 + (x * 0.7).sin() * 0.25))
    });
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 24), json!([]))
        .tiles(support::AREA, engine::systems::area::HEIGHT, &bumpy)
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .pond();
    let mut editor = support::open(game, &scratch);
    let before = terrain(&editor);
    let along = vec![Pos::new(8.0, 12.0), Pos::new(56.0, 12.0)];
    let gesture = Gesture::through(DrawShape::Line, along);
    pour(&mut editor, &Armed::File(path("liquid", POND)), &gesture, 0);
    let run = terrain(&editor);
    let surface: Vec<Meters> = (10..=54)
        .map(|x| {
            let at = Pos::new(f64::from(x), 12.0);
            run.liquid
                .whole(testkit::off())
                .surface_over(run.heights.whole(testkit::off()), at)
                .unwrap_or_else(|| panic!("the river runs at {at:?}"))
        })
        .collect();
    assert!(
        surface.windows(2).all(|pair| pair[1].0 <= pair[0].0 + 1e-3),
        "the river never rises on its way down: {surface:?}"
    );

    let wet = |area: &AreaDef, x: f64| {
        (0..=48).any(|step| {
            let at = Pos::new(x, f64::from(step) * 0.5);
            area.liquid
                .whole(testkit::off())
                .surface_over(area.heights.whole(testkit::off()), at)
                .is_some()
        })
    };
    for (strip, along) in [
        (
            "down its middle",
            vec![Pos::new(22.0, 12.0), Pos::new(42.0, 12.0)],
        ),
        (
            "off its middle, bowed as a hand draws",
            vec![
                Pos::new(22.0, 10.3),
                Pos::new(32.0, 9.4),
                Pos::new(42.0, 10.3),
            ],
        ),
    ] {
        let gesture = Gesture::through(DrawShape::Line, along).taking_away();
        pour(&mut editor, &Armed::File(path("liquid", POND)), &gesture, 0);
        let dried = terrain(&editor);
        assert!(
            (24..=40).all(|x| wet(&run, f64::from(x)) && !wet(&dried, f64::from(x))),
            "{strip}: a stretch dried has no liquid left, over its banks either"
        );
        assert!(
            wet(&dried, 12.0) && wet(&dried, 52.0),
            "{strip}: the rest runs on"
        );
        editor.undo();
        support::settled(&mut editor);
    }

    editor.undo();
    support::settled(&mut editor);
    let undone = terrain(&editor);
    let ground = |area: &AreaDef| {
        (8..=56)
            .map(|x| {
                let at = Pos::new(f64::from(x), 12.0);
                let depth = area
                    .liquid
                    .whole(testkit::off())
                    .depth_at(area.heights.whole(testkit::off()), at);
                (
                    area.heights.whole(testkit::off()).height_at(at),
                    depth,
                    area.liquid_map.whole(testkit::off()).at(at),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ground(&undone),
        ground(&before),
        "one undo takes the bed, the river and what it is of away together"
    );
}

/// However soon after a stroke's end the next press comes, it is heard: undo takes back that very
/// stroke, whether it is still being laid or was just written, and another click begins another.
#[test]
fn what_is_pressed_right_as_a_stroke_ends_is_done_as_if_it_had_landed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    editor.open_path(&area());
    let mut window = Window::new(1600.0);
    window.frame(&mut editor, Vec::new());
    let arm = |editor: &mut Editor| {
        let view = editor.views.area.view_mut(&view_key(&area()));
        view.drawing.arm(Armed::Shape);
    };
    let steps = |editor: &Editor| {
        let project = editor.project.as_ref().expect("a project");
        project.history.applied()
    };
    let ground = |area: &AreaDef| {
        let (columns, rows) = area.heights.samples();
        let samples = (0..rows).flat_map(move |row| (0..columns).map(move |column| (column, row)));
        let height = |(column, row)| area.heights.whole(testkit::off()).sample(column, row);
        samples.map(height).collect::<Vec<_>>()
    };
    let shown = |editor: &Editor| {
        let content = editor.project.as_ref().and_then(|project| project.staged());
        let content = content.expect("the game loads");
        let id = content
            .by_path::<AreaDef>(&area())
            .expect("it holds the area");
        ground(id.get(&content))
    };
    let laid = |editor: &mut Editor, window: &mut Window| {
        support::come(&editor.work.clone(), "the strokes laid", || {
            window.pass(editor, Vec::new());
            let view = editor.views.area.view(&view_key(&area()));
            (!view.laying()).then_some(())
        });
        support::settled(editor);
        window.frame(editor, Vec::new());
    };
    let middle = egui::pos2(800.0, 450.0);
    let click = |editor: &mut Editor, window: &mut Window, at: egui::Pos2| {
        for events in support::click(at) {
            window.pass(editor, events);
        }
    };
    arm(&mut editor);
    click(&mut editor, &mut window, middle);
    laid(&mut editor, &mut window);
    let first = ground(&terrain(&editor));
    let before = steps(&editor);
    assert_eq!(before, 1, "a click shapes the ground");

    for after in 0..8 {
        arm(&mut editor);
        click(&mut editor, &mut window, middle);
        for _ in 0..after {
            window.pass(&mut editor, Vec::new());
        }
        window.pass(
            &mut editor,
            support::key(egui::Key::Z, egui::Modifiers::COMMAND),
        );
        window.pass(
            &mut editor,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        );
        laid(&mut editor, &mut window);
        assert_eq!(
            steps(&editor),
            before,
            "undone {after} frames after its end"
        );
        assert!(
            ground(&terrain(&editor)) == first,
            "the ground as before it, {after} frames after its end"
        );
        assert!(
            shown(&editor) == first,
            "the stage over the ground as before it, {after} frames after its end"
        );
    }
    for after in 0..8 {
        let before = steps(&editor);
        arm(&mut editor);
        click(&mut editor, &mut window, middle);
        for _ in 0..after {
            window.pass(&mut editor, Vec::new());
        }
        click(&mut editor, &mut window, middle + egui::vec2(60.0, 0.0));
        laid(&mut editor, &mut window);
        assert_eq!(
            steps(&editor),
            before + 2,
            "another click {after} frames after it"
        );
        editor.undo();
        editor.undo();
        laid(&mut editor, &mut window);
    }
}

/// What is taken back while strokes are still being laid is the one begun last of those that stay, in
/// whichever area it is, and never one begun after that was asked.
#[test]
fn undo_takes_back_the_stroke_begun_last_of_those_still_being_laid() {
    #[derive(Clone, Copy)]
    enum Does {
        Raises(usize),
        Undo,
        Redo,
    }
    use Does::{Raises, Redo, Undo};
    let [here, there] = [area(), path("area", "beyond")];
    let near = Pos::new(8.0, 8.0);
    let far = Pos::new(24.0, 24.0);
    let spots = [(&here, near), (&there, near), (&here, far)];
    let acts: [(&[Does], [bool; 3]); 8] = [
        (&[Raises(0), Raises(1), Undo], [true, false, false]),
        (&[Raises(1), Raises(0), Undo], [false, true, false]),
        (&[Raises(0), Raises(1), Undo, Undo], [false, false, false]),
        (
            &[Raises(0), Raises(1), Undo, Undo, Redo],
            [true, false, false],
        ),
        (
            &[Raises(1), Raises(0), Undo, Undo, Redo],
            [false, true, false],
        ),
        (&[Raises(0), Undo, Raises(1)], [false, true, false]),
        (&[Raises(1), Undo, Raises(0)], [true, false, false]),
        (&[Raises(0), Undo, Raises(2)], [false, false, true]),
    ];
    for (nth, (does, stay)) in acts.into_iter().enumerate() {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = wide_open().area("beyond", &Map::open(32, 32), json!([]));
        let mut editor = support::open(game, &scratch);
        let mut window = Window::new(1600.0);
        for bundle in [&there, &here] {
            editor.open_path(bundle);
            window.frame(&mut editor, Vec::new());
        }
        let stands = |editor: &Editor| {
            spots.map(|(bundle, at)| {
                let read = editor.read::<AreaDef>(bundle).expect("it is in the game");
                height(&read.expect("it reads"), at)
            })
        };
        let flat = stands(&editor);
        for act in does {
            match *act {
                Raises(spot) => {
                    let (bundle, at) = spots[spot];
                    let mut raises = HeldStroke::new(StrokeKind::Sculpt(SculptMode::Raise));
                    raises.dab(&Brush::default(), at, 0.5);
                    raises.end();
                    let view = editor.views.area.view_mut(&view_key(bundle));
                    view.held_strokes.push_back(raises);
                }
                Undo => editor.undo(),
                Redo => editor.redo(),
            }
        }
        support::come(&editor.work.clone(), "the strokes laid", || {
            window.pass(&mut editor, Vec::new());
            let laying = |bundle| editor.views.area.view(&view_key(bundle)).laying();
            (!laying(&here) && !laying(&there)).then_some(())
        });
        support::settled(&mut editor);
        let now = stands(&editor);
        let raised = [0, 1, 2].map(|spot| now[spot] > flat[spot]);
        assert_eq!(raised, stay, "case {nth}");
    }
}

/// A box drawn on the stage begins on the ground where the button went down, though the drag is
/// known only once the pointer has gone some way from there.
#[test]
fn a_drag_on_the_stage_counts_from_where_the_button_went_down() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = Game::new()
        .area(support::AREA, &Map::open(512, 512), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .row("floor", "yard", json!({}))
        .engine_rows()
        .whole();
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 900.0));
    let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::area_frames(&mut frames, editor, &area(), events);
    };
    show(&mut editor, Vec::new());
    catalogue::arm(
        &mut editor,
        &view_key(&area()),
        Armed::File(path("floor", "yard")),
    );
    let pressed = egui::pos2(1000.0, 450.0);
    show(&mut editor, vec![egui::Event::PointerMoved(pressed)]);
    let under = editor
        .views
        .area
        .hover
        .as_ref()
        .expect("the pointer is over the area")
        .ground;
    let mut drag = |editor: &mut Editor,
                    button: egui::PointerButton,
                    from: egui::Pos2,
                    step: egui::Vec2,
                    steps: usize| {
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        show(
            editor,
            vec![egui::Event::PointerMoved(from), press(from, true)],
        );
        for moved in 1..=steps {
            show(
                editor,
                vec![egui::Event::PointerMoved(from + step * moved as f32)],
            );
        }
        show(editor, vec![press(from + step * steps as f32, false)]);
        support::come(&editor.work.clone(), "what it lays laid", || {
            show(editor, Vec::new());
            let view = editor.views.area.view(&view_key(&area()));
            (!view.laying()).then_some(())
        });
    };
    drag(
        &mut editor,
        egui::PointerButton::Primary,
        pressed,
        egui::vec2(12.0, 6.0),
        8,
    );
    support::settled(&mut editor);
    let snapped = Pos::new((under.x * 2.0).round() / 2.0, (under.y * 2.0).round() / 2.0);
    let outlines: Vec<Vec<Pos<Meters>>> = nodes::modules(&support::scene(&editor, &area()))
        .iter()
        .filter_map(|node| match &node.module {
            AreaModule::Floor(floor) => Some(floor.outline.clone()),
            _ => None,
        })
        .collect();
    assert!(
        outlines.len() == 1 && outlines[0].contains(&snapped),
        "the yard has a corner where the button went down, {snapped:?}: {outlines:?}"
    );

    let target = |editor: &Editor| editor.views.area.view(&view_key(&area())).camera.target;
    let mut carried = |editor: &mut Editor, drags: usize| {
        let before = target(editor);
        // A hand moves the pointer a few pixels a frame, so a drag is known some way into it.
        for _ in 0..drags {
            drag(
                editor,
                egui::PointerButton::Middle,
                egui::pos2(800.0, 450.0),
                egui::vec2(2.0, 0.0),
                48 / drags,
            );
        }
        target(editor).distance_to(before)
    };
    let (once, twice) = (carried(&mut editor, 1), carried(&mut editor, 2));
    assert!(
        once > 0.0 && (once - twice).abs() < once * 0.01,
        "a pan carries the view by the whole drag, in one or in two halves: {once:?}, {twice:?}"
    );
}

#[test]
fn an_armed_prop_is_put_and_aimed_by_one_gesture_and_taken_away_with_ctrl() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game_with_a_stone(), &scratch);
    let armed = Armed::File(path("prop", STONE));
    let at = Pos::new(3.0, 3.5);
    let lay = |editor: &mut Editor, gesture: Gesture| {
        let snapshot = support::shown(editor, &area());
        let kind = Kind::of(&armed, &snapshot.reader).expect("the stone is a kind");
        draw::lay(
            editor,
            &view_key(&area()),
            &snapshot,
            &armed,
            &kind,
            &gesture,
        );
        support::settled(editor);
    };
    let stones = |editor: &Editor| -> Vec<(Pos<Meters>, Degrees)> {
        nodes::modules(&support::scene(editor, &area()))
            .iter()
            .filter_map(|node| match &node.module {
                AreaModule::Thing(thing) => Some((thing.at, thing.turn)),
                _ => None,
            })
            .collect()
    };
    lay(
        &mut editor,
        Gesture::drag(DrawShape::Spot, at, Pos::new(5.0, 3.5)),
    );
    let [(stood, yaw)] = stones(&editor)[..] else {
        panic!("one stone stands: {:?}", stones(&editor));
    };
    assert_eq!(stood, at, "the stone stands where the press began");
    assert_ne!(
        yaw,
        Degrees(0.0),
        "and faces the way the drag went, east of where it began"
    );
    let click = |at| Gesture::click(DrawShape::Spot, at).taking_away();
    lay(&mut editor, click(Pos::new(6.5, 6.5)));
    assert_eq!(
        stones(&editor).len(),
        1,
        "Ctrl takes nothing away where none of the kind stands"
    );
    lay(&mut editor, click(at));
    assert!(
        stones(&editor).is_empty(),
        "Ctrl with a click on the stone takes it away"
    );
}

#[test]
fn contours_follow_the_whole_metres_of_a_hill() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(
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
        played_on(&mut editor),
        StrokeKind::Sculpt(SculptMode::Raise),
    )
    .expect("a sculpt stroke");
    laid(&mut stroke, &Brush::default(), at, 8.0);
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

/// Lays `armed` by `gesture` as the view does with its card stepped `notches` from its amount,
/// frame by frame, until what it pours lies on the ground.
fn pour(editor: &mut Editor, armed: &Armed, gesture: &Gesture, notches: i32) {
    let key = view_key(&area());
    let snapshot = support::shown(editor, &area());
    let kind = Kind::of(armed, &snapshot.reader).expect("the liquid is a kind");
    let view = editor.views.area.views.view_or_default(&key);
    view.drawing.set.notches = notches;
    support::lay_on(editor, &snapshot, armed, &kind, gesture);
    let held = std::mem::take(&mut editor.views.area.view_mut(&key).held_strokes);
    // An open view reads its area beside its frames, which nothing draws here.
    editor.views.area.close();
    for held in held {
        let mut stroke = held
            .begin(&Work::default(), &terrain(editor), played_on(editor), None)
            .expect("room for a liquid");
        support::come(&stroke.work.clone(), "the stroke whole", || {
            stroke.lay();
            stroke.is_whole().then_some(())
        });
        if stroke.refused().is_none() {
            commit(editor, &area(), stroke);
        }
    }
    support::settled(editor);
}

/// What a stroke on the area is played on, as the editor shows the area now.
fn played_on(editor: &mut Editor) -> Arc<PlayedOn> {
    let snapshot = support::shown(editor, &area());
    Arc::new(PlayedOn::of(&snapshot).expect("the area is loaded"))
}

/// Dabs `stroke` with `brush` at `at` for `seconds`, waiting until the ground under it is read
/// and the dab laid.
fn laid(stroke: &mut Stroke, brush: &Brush, at: Pos<Meters>, seconds: f32) {
    stroke.dab(brush, at, seconds);
    support::come(&stroke.work.clone(), "the dab laid", || {
        stroke.lay().then_some(())
    });
}
