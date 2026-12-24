use std::time::{Duration, Instant};

use editor::app::Editor;
use editor::shown::{self, ShownStage};
use editor::views::area::draw::{DrawShape, Gesture};
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::show::ShowTick;
use editor::views::area::{nodes, view_key};
use engine::core::ground::{GroundSize, Heightfield};
use engine::core::math::Pos;
use engine::core::units::{HourOfDay, Meters};
use engine::systems::area::AreaModuleKind;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, box_footprint, path};
use ui::egui;

use crate::support::{self, Frames, area};

/// What a driver learns of a stage through the probe: the handles of what is selected, the pins,
/// what Show paints, the hour looked at, how much is hidden, what lies under the pointer with the
/// line that says it, what Ctrl would take away, and the water a liquid in hand would lay.
#[test]
fn a_driver_reads_what_a_stage_shows_and_what_a_gesture_would_do_through_the_probe() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let barrel = Armed::File(path("prop", "barrel"));
    let lays = [
        (
            Armed::Ready(ReadyCard::Trigger),
            DrawShape::Patch,
            Pos::new(8.0, 8.0),
        ),
        (
            Armed::File(path("way", "lane")),
            DrawShape::Line,
            Pos::new(8.0, 20.0),
        ),
        (barrel.clone(), DrawShape::Spot, Pos::new(20.0, 8.0)),
        (barrel.clone(), DrawShape::Spot, Pos::new(24.0, 8.0)),
    ];
    for (card, shape, at) in &lays {
        assert!(
            support::lay(
                &mut editor,
                &area(),
                card,
                |_| {},
                &Gesture::click(*shape, *at)
            ),
            "{card:?}: {}",
            support::told(&editor)
        );
    }
    editor.views.area.ensure_view(&area()).drawing.disarm();
    let of_kind = |editor: &Editor, kind: AreaModuleKind| -> Vec<String> {
        nodes::modules(&support::scene(editor, &area()))
            .iter()
            .filter(|module| module.module.kind() == kind)
            .map(|module| module.pointer.clone())
            .collect()
    };
    let places = of_kind(&editor, AreaModuleKind::Place);
    let ways = of_kind(&editor, AreaModuleKind::Way);
    let things = of_kind(&editor, AreaModuleKind::Thing);
    assert_eq!((places.len(), ways.len(), things.len()), (1, 1, 2));

    let stage = probed(&mut frames, &mut editor, Vec::new());
    assert!(
        stage
            .pins
            .iter()
            .any(|(name, _)| name == "The game's start"),
        "the pins on the stage, by name: {:?}",
        stage.pins
    );
    assert!(
        stage.handles.is_empty(),
        "nothing selected has no handles: {:?}",
        stage.handles
    );
    assert_eq!((stage.ticks.len(), stage.hour, stage.hidden), (0, None, 0));

    let handles = |frames: &mut Frames, editor: &mut Editor, selected: &[String]| -> Vec<String> {
        nodes::select(editor, &area(), selected.to_vec());
        let stage = probed(frames, editor, Vec::new());
        stage
            .handles
            .into_iter()
            .map(|handle| handle.moves)
            .collect()
    };
    let named = |handles: &[String], begins: &str| {
        handles
            .iter()
            .filter(|name| name.starts_with(begins))
            .count()
    };
    let of_place = handles(&mut frames, &mut editor, &places);
    assert!(
        named(&of_place, "corner ") > 0 && named(&of_place, "side ") > 0,
        "a place selected has corners and sides: {of_place:?}"
    );
    let of_way = handles(&mut frames, &mut editor, &ways);
    assert!(
        of_way.contains(&"point 1".to_owned()) && named(&of_way, "point ") >= 2,
        "a way selected has its ends: {of_way:?}"
    );
    let of_things = handles(&mut frames, &mut editor, &things);
    assert_eq!(
        named(&of_things, "name "),
        2,
        "each thing selected bears its name: {of_things:?}"
    );

    nodes::select(&mut editor, &area(), Vec::new());
    editor
        .views
        .area
        .view_mut(&view_key(&area()))
        .show
        .insert(ShowTick::Heights);
    editor.views.area.day.show_at(HourOfDay(21.0));
    let stage = probed(&mut frames, &mut editor, Vec::new());
    assert_eq!(stage.ticks, ["Heights"], "what Show paints");
    assert_eq!(stage.hour, Some(21.0), "the hour looked at");

    let (thing, on_screen) = (stage.marks.iter())
        .find(|(row, _)| things.contains(row))
        .cloned()
        .expect("a thing of the scene shows on the stage");
    let over = vec![egui::Event::PointerMoved(on_screen)];
    let stage = probed(&mut frames, &mut editor, over.clone());
    assert_eq!(
        stage.picked.as_ref(),
        Some(&thing),
        "what a click at the pointer picks"
    );
    assert!(stage.pointer.is_some(), "the ground under the pointer");
    assert!(
        !stage.readout.is_empty(),
        "the line under the stage says what the pointer is over"
    );

    editor.views.area.ensure_view(&area()).drawing.arm(barrel);
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let taking = vec![
        egui::Event::ModifiersChanged(ctrl),
        egui::Event::PointerMoved(on_screen),
    ];
    let stage = probed(&mut frames, &mut editor, taking);
    assert!(stage.drawing.takes_away, "Ctrl held takes away");
    assert_eq!(
        stage.drawing.takes,
        [thing],
        "what Ctrl would take away, by its scene row"
    );

    let pond = Armed::File(path("liquid", POND));
    editor.views.area.ensure_view(&area()).drawing.arm(pond);
    let over_the_hollow = vec![
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        egui::Event::PointerMoved(on_screen),
    ];
    let mut stage = probed(&mut frames, &mut editor, over_the_hollow);
    let began = Instant::now();
    let spread =
        |stage: &ShownStage| (stage.drawing.water).filter(|(_, deepest)| *deepest > Meters(0.0));
    while spread(&stage).is_none() {
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "a liquid held over a hollow says the water it would lay once it has spread: {:?}, {:?}",
            stage.drawing.water,
            stage.drawing.tip
        );
        stage = probed(&mut frames, &mut editor, Vec::new());
    }
    let (level, deepest) = spread(&stage).expect("the water of the ghost");
    assert!(
        (level.0 - deepest.0 - HOLLOW_FLOOR.0).abs() < 0.01,
        "the level it would stand at, and how deep over the hollow's floor: {level:?}, {deepest:?}"
    );
}

/// How low the ground lies in the hollow the things of the field stand in.
const HOLLOW_FLOOR: Meters = Meters(-2.0);

/// Draws the area's view with `events` as a probe asks about it, and once more, since the stage
/// tells of a gesture what the frame before worked out: what the stage told last.
fn probed(frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>) -> ShownStage {
    let key = view_key(&area());
    let mut told = None;
    let mut draw = |frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            ui::panel::column(ui, "scene", ui::panel::Side::Left, |ui| {
                editor::views::area::left(editor, ui, &area());
            });
            editor::views::area::show(editor, ui, &area());
            told = shown::pass(ui.ctx()).stage;
        });
    };
    draw(frames, editor, events);
    while editor.views.area.view(&key).making_doc() {
        std::thread::yield_now();
        draw(frames, editor, Vec::new());
    }
    draw(frames, editor, Vec::new());
    told.expect("the stage tells a probe what it shows")
}

/// A field with a thing and a way to lay on it, a liquid to lay in the hollow its things come to
/// stand in, and the game's start in it.
fn field() -> Game {
    let size = GroundSize {
        width: 32,
        height: 32,
    };
    let hollowed = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        let at = Heightfield::sample_pos(column, row);
        let in_the_hollow = (17.0..27.0).contains(&at.x) && (5.0..11.0).contains(&at.y);
        if in_the_hollow {
            HOLLOW_FLOOR
        } else {
            Meters(0.0)
        }
    });
    Game::new()
        .area(support::AREA, &Map::open(32, 32), json!([]))
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .pond()
        .ground(support::AREA, &hollowed)
        .prop("barrel", box_footprint(1.0, 1.0))
        .row(
            "way",
            "lane",
            json!({
                "width": 2.0,
                "terrain": path("terrain", testkit::TURF),
                "steepest": 8.0,
                "shoulder": 1.0,
            }),
        )
}
