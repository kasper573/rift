use std::time::{Duration, Instant};

use editor::app::Editor;
use editor::shown::ShownStage;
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

    let begins = "Where a new character begins. Drag the pin to move it.";
    let (_, start) = (stage.pins.iter())
        .find(|(name, _)| name == "The game's start")
        .cloned()
        .expect("the pin of the game's start");
    for events in support::click(start) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(
        panel.rect(begins).is_some(),
        "a pin clicked has the panel: {panel:?}"
    );
    nodes::select(&mut editor, &area(), things.clone());
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(
        panel.rect(begins).is_none(),
        "what is selected in the scene takes the panel from the pin: {panel:?}"
    );
    nodes::select(&mut editor, &area(), Vec::new());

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

/// What is said over and under a stage keeps to its room however narrow the stage is: a label
/// begun near the stage's side stands whole inside it, and the line about the pointer ends before
/// what is typed of the selection.
#[test]
fn the_words_of_a_narrow_stage_keep_to_their_room() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let name = "The barrel that stands by the eastern gate";
    let row: Vec<Pos<Meters>> = (17..32)
        .map(|east| Pos::new(f64::from(east), 16.0))
        .collect();
    let game = field().edit_scene(support::AREA, |scene| {
        let barrels = row.iter().map(|at| {
            json!({
                "type": "thing",
                "name": name,
                "prop": path("prop", "barrel"),
                "at": { "x": at.x, "y": at.y },
            })
        });
        *scene = barrels.collect();
    });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1000.0, 700.0));
    let mut asked = row.clone();
    asked.push(Pos::new(12.0, 16.0));
    let stage = support::stage_told(&mut frames, &mut editor, &area(), asked, Vec::new());
    let over = stage.spots[row.len()].expect("the west of the field shows");
    let shown = (stage.spots[..row.len()].iter())
        .take_while(|spot| spot.is_some())
        .count();
    let by_the_side = shown
        .checked_sub(2)
        .expect("the stage shows the barrels of the row up to its side");
    nodes::select(&mut editor, &area(), vec![format!("/{by_the_side}")]);
    let pointed = vec![egui::Event::PointerMoved(over)];
    support::area_frames(&mut frames, &mut editor, &area(), pointed);
    let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());

    let tag = (drawn.0.iter())
        .find(|(text, rect)| text == name && stage.rect.contains(rect.left_top()))
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| panic!("what is selected bears its name on the stage: {drawn:?}"));
    assert!(
        tag.right() <= stage.rect.right(),
        "the name stands whole inside the stage: {tag:?} in {:?}",
        stage.rect
    );
    let below = |rect: &egui::Rect| {
        let across = stage.rect.x_range().contains(rect.center().x);
        across && rect.top() >= stage.rect.bottom() && rect.top() < stage.rect.bottom() + 24.0
    };
    let line: Vec<&(String, egui::Rect)> =
        (drawn.0.iter()).filter(|(_, rect)| below(rect)).collect();
    assert!(
        line.iter().any(|(text, _)| text == name),
        "the readout names what is selected: {line:?}"
    );
    for (nth, (text, rect)) in line.iter().enumerate() {
        for (other, taken) in &line[nth + 1..] {
            assert!(
                !rect.intersects(*taken),
                "{text:?} is drawn over {other:?} in the readout"
            );
        }
    }
}

/// How low the ground lies in the hollow the things of the field stand in.
const HOLLOW_FLOOR: Meters = Meters(-2.0);

/// What the stage of the area tells a probe once `events` are drawn.
fn probed(frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>) -> ShownStage {
    support::stage_told(frames, editor, &area(), Vec::new(), events)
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
