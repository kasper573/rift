use std::time::Duration;

use bevy::math::UVec2;
use editor::app::Editor;
use editor::shown::{self, ShownCatalogue, ShownStage};
use editor::views::area::draw::{DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Narrowing, ReadyCard, Shelf};
use editor::views::area::render_sync::StagePick;
use editor::views::area::show::ShowTick;
use editor::views::area::{nodes, view_key};
use engine::core::ground::{GroundSize, Heightfield};
use engine::core::math::Pos;
use engine::core::render::camera::facing_rotation;
use engine::core::units::{Degrees, HourOfDay, Meters};
use engine::core::work::WorkStep;
use engine::systems::area::{AreaModule, AreaModuleKind};
use serde_json::{Value, json};
use strum::VariantArray;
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

    let (_, start) = (stage.pins.iter())
        .find(|(name, _)| name == "The game's start")
        .cloned()
        .expect("the pin of the game's start");
    for events in support::click(start) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let named = panel
        .0
        .iter()
        .filter(|(text, _)| text == "The game's start");
    assert_eq!(named.count(), 2, "a pin clicked has the panel: {panel:?}");
    editor.select_nodes(&area(), things.clone());
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let named = panel
        .0
        .iter()
        .filter(|(text, _)| text == "The game's start");
    assert_eq!(
        named.count(),
        1,
        "what is selected in the scene takes the panel from the pin: {panel:?}"
    );
    editor.select_nodes(&area(), Vec::new());

    let handles = |frames: &mut Frames, editor: &mut Editor, selected: &[String]| -> Vec<String> {
        editor.select_nodes(&area(), selected.to_vec());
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

    editor.select_nodes(&area(), Vec::new());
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

    let wolf = Armed::File(path("npc", "wolf"));
    editor.views.area.ensure_view(&area()).drawing.arm(wolf);
    let hovering = vec![
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        egui::Event::PointerMoved(on_screen),
    ];
    probed(&mut frames, &mut editor, hovering);
    let asked = editor.views.area.viewports.asked().last().expect("asked");
    assert_eq!(
        asked.cast.len(),
        1,
        "a creature in hand stands at the pointer"
    );

    let pond = Armed::File(path("liquid", POND));
    editor.views.area.ensure_view(&area()).drawing.arm(pond);
    let over_the_hollow = vec![
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        egui::Event::PointerMoved(on_screen),
    ];
    let mut events = over_the_hollow;
    let awaited = "the water a liquid held over a hollow would lay";
    let (level, deepest) = support::come(&editor.work.clone(), awaited, || {
        let stage = probed(&mut frames, &mut editor, std::mem::take(&mut events));
        (stage.drawing.water).filter(|(_, deepest)| *deepest > Meters(0.0))
    });
    assert!(
        (level.0 - deepest.0 - HOLLOW_FLOOR.0).abs() < 0.01,
        "the level it would stand at, and how deep over the hollow's floor: {level:?}, {deepest:?}"
    );
}

/// Who is laid in an area stands on its stage as they will stand in the game, the one at a spot
/// facing as it is set and those of an outline within it, from near by and from as far off as
/// the things beside them are drawn.
#[test]
fn creatures_laid_in_an_area_stand_on_its_stage_near_and_far() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let spot = Pos::new(8.0, 20.0);
    let who = json!([{ "what": path("npc", "wolf") }]);
    let game = field().edit_scene(support::AREA, |scene| {
        *scene = json!([
            {
                "type": "life",
                "who": who,
                "at": { "x": spot.x, "y": spot.y },
                "facing": 90.0,
            },
            {
                "type": "life",
                "who": who,
                "count": 3,
                "outline": testkit::box_border([18.0, 18.0, 8.0, 8.0]),
            },
        ]);
    });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    for away in [Meters(30.0), Meters(150.0)] {
        let camera = &mut editor.views.area.ensure_view(&area()).camera;
        camera.target = Pos::new(16.0, 16.0);
        camera.distance = away;
        let awaited = format!("all four on the stage from {away:?} off");
        let cast = support::come(&editor.work.clone(), &awaited, || {
            probed(&mut frames, &mut editor, Vec::new());
            let asked = editor.views.area.viewports.asked().last().expect("asked");
            (asked.cast.len() == 4).then(|| asked.cast.clone())
        });
        let (one, many): (Vec<_>, Vec<_>) =
            (cast.iter().map(|stands| stands.place)).partition(|place| place.at == spot);
        assert_eq!(one.len(), 1, "one stands at its spot from {away:?} off");
        assert_eq!(
            one[0].rotation,
            facing_rotation(Degrees(90.0).radians()),
            "it faces as it is set"
        );
        assert!(
            (many.iter()).all(|place| {
                (18.0..=26.0).contains(&place.at.x) && (18.0..=26.0).contains(&place.at.y)
            }),
            "the others stand within their outline: {many:?}"
        );
    }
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
    editor.select_nodes(&area(), vec![format!("/{by_the_side}")]);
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

/// The strip over a stage keeps to its room however much it says: the button that looks straight
/// down stands whole at its end, and what is said of any length gives way.
#[test]
fn the_strip_over_a_stage_stands_whole_however_narrow_the_stage_is() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let bundle = area();
    editor.views.area.ensure_view(&bundle);
    support::shown(&mut editor, &bundle);
    let ticks = ShowTick::VARIANTS.iter().copied();
    let view = editor.views.area.view_mut(&view_key(&bundle));
    view.show.extend(ticks);
    view.listens = true;
    for width in [1400.0, 900.0, 800.0, 720.0] {
        let mut frames = Frames::new(egui::vec2(width, 700.0));
        let mut told = Default::default();
        support::settle(&mut editor, |editor| {
            frames.run(Vec::new(), |ui| {
                shown::begin(ui.ctx(), true, Vec::new());
                editor::views::area::show(editor, ui, &bundle);
                told = shown::pass(ui.ctx());
            });
        });
        let room = told.stage.expect("the stage is told of").rect.x_range();
        let strip = told.stage_strip.expect("the strip is told of").controls;
        let mut end = room.min;
        let mut along: Vec<_> = strip.iter().collect();
        along.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
        for control in &along {
            let across = control.rect.x_range();
            assert!(
                across.min >= end - 0.5 && across.max <= room.max + 0.5,
                "{} stands in its own room at {width}: {across:?} after {end} in {room:?}",
                control.name
            );
            end = across.max;
        }
        assert_eq!(along.last().expect("a control").name, "From above");
    }
}

/// The key that goes to the search of the cards marks what it held, so that what is typed next is
/// searched for alone.
/// Where the ground about the stage is walked is told in the time that ground takes, however far
/// the area reaches past it.
#[test]
fn a_vast_area_tells_of_the_ground_about_its_stage() {
    let walled = |row: usize| match row {
        0 | 1 => ".".repeat(18),
        2 | 17 => format!("..{}", "#".repeat(16)),
        _ => format!("..#{}#", ".".repeat(14)),
    };
    let walled: Vec<String> = (0..18).map(walled).collect();
    let walled = Map::of(&walled.iter().map(String::as_str).collect::<Vec<_>>());
    let size = GroundSize {
        width: 1_000_000,
        height: 1_000_000,
    };
    let game = support::game().area_of_size(support::AREA, size, &walled, json!([]));
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let view = editor.views.area.ensure_view(&area());
    view.camera.look_at(Pos::new(10.0, 10.0));
    view.set_shown(ShowTick::Walk, true);
    let said = support::come(&editor.work.clone(), "how the ground is joined", || {
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let mut texts = drawn.0.into_iter().map(|(text, _)| text);
        texts.find(|text| text.contains("not joined"))
    });
    assert_eq!(said, "2 parts not joined", "the walled ground and the rest");
}

/// Every part of the ground no walk joins is told, however many there are.
#[test]
fn an_area_of_many_rooms_tells_every_part_that_isnt_joined() {
    let (across, down) = (5, 4);
    let wall = "#".repeat(across * 4);
    let rooms = "...#".repeat(across);
    let rows: Vec<&str> = (0..down * 4)
        .map(|row| if row % 4 == 3 { &*wall } else { &*rooms })
        .collect();
    let game = support::game().area(support::AREA, &Map::of(&rows), json!([]));
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open_as_is(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let view = editor.views.area.ensure_view(&area());
    view.set_shown(ShowTick::Walk, true);
    let said = support::come(&editor.work.clone(), "how the ground is joined", || {
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let mut texts = drawn.0.into_iter().map(|(text, _)| text);
        texts.find(|text| text.contains("not joined"))
    });
    assert_eq!(said, format!("{} parts not joined", across * down));
}

#[test]
fn the_key_of_the_search_has_what_is_typed_replace_the_words_it_held() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let stage = probed(&mut frames, &mut editor, Vec::new()).rect;
    let over_the_stage = vec![egui::Event::PointerMoved(stage.center())];
    support::area_frames(&mut frames, &mut editor, &area(), over_the_stage);
    let search = |editor: &mut Editor| {
        let view = editor.views.area.view_mut(&view_key(&area()));
        view.catalogue.search.clone()
    };
    for typed in ["barrel", "lane"] {
        let slash = support::key(egui::Key::Slash, egui::Modifiers::NONE);
        support::area_frames(&mut frames, &mut editor, &area(), slash);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let text = vec![egui::Event::Text(typed.to_owned())];
        support::area_frames(&mut frames, &mut editor, &area(), text);
        assert_eq!(search(&mut editor), typed);
        let done = support::key(egui::Key::Enter, egui::Modifiers::NONE);
        support::area_frames(&mut frames, &mut editor, &area(), done);
    }
}

/// Listing cards goes through the whole game, so the cards that stand stay until those asked for are
/// listed, and a search confirmed before that picks up the first card it finds then.
#[test]
fn a_shelf_shows_the_cards_in_sight_and_keeps_them_until_others_are_listed() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let crates = (0..60).map(|index| format!("crate_{index:02}"));
    let game = crates.fold(field(), |game, name| {
        game.prop(&name, box_footprint(1.0, 1.0))
    });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let shelf = &mut editor.views.area.ensure_view(&area()).catalogue.shelf;
    *shelf = Shelf::Things;
    support::shown(&mut editor, &area());
    let names = |shown: &ShownCatalogue| -> Vec<String> {
        shown.cards.iter().map(|card| card.name.clone()).collect()
    };
    let stood = support::settle(&mut editor, |editor| {
        catalogue(&mut frames, editor, Vec::new())
    });
    assert!(
        (5..30).contains(&stood.cards.len()),
        "those in sight: {:?}",
        names(&stood)
    );

    let stage = probed(&mut frames, &mut editor, Vec::new()).rect;
    catalogue(&mut frames, &mut editor, Vec::new());
    let hold = editor.work.hold(|kind| kind.step == WorkStep::Preparing);
    let pressed = |key| support::key(key, egui::Modifiers::NONE);
    for events in [
        vec![egui::Event::PointerMoved(stage.center())],
        pressed(egui::Key::Slash),
        Vec::new(),
        vec![egui::Event::Text("crate 07".to_owned())],
        pressed(egui::Key::Enter),
    ] {
        let shown = catalogue(&mut frames, &mut editor, events);
        assert_eq!(names(&shown), names(&stood), "none is listed yet");
    }
    let armed = |editor: &Editor| {
        let view = editor.views.area.view(&view_key(&area()));
        view.drawing.armed().cloned()
    };
    assert_eq!(armed(&editor), None);
    drop(hold);
    let found = support::settle(&mut editor, |editor| {
        catalogue(&mut frames, editor, Vec::new())
    });
    assert_eq!(names(&found), ["Crate 07"]);
    let found = Armed::File(path("prop", "crate_07"));
    assert_eq!(armed(&editor), Some(found));
}

#[test]
fn a_slot_of_the_hotbar_holds_what_is_put_there_until_it_is_cleared() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    editor.views.area.ensure_view(&area()).catalogue.shelf = Shelf::Things;
    support::shown(&mut editor, &area());
    let shown = support::settle(&mut editor, |editor| {
        catalogue(&mut frames, editor, Vec::new())
    });
    let held = |shown: &ShownCatalogue| -> Vec<(u8, String)> {
        let slots = shown.hotbar.iter();
        slots
            .filter_map(|slot| Some((slot.digit, slot.kind.clone()?)))
            .collect()
    };
    let slot = |digit: usize| shown.hotbar[digit - 1].rect.center();
    let [card, other] = [&shown.cards[0], &shown.cards[1]];
    let mut works = |editor: &mut Editor, events: &[Vec<egui::Event>]| {
        let mut told = catalogue(&mut frames, editor, Vec::new());
        for events in events {
            told = catalogue(&mut frames, editor, events.clone());
        }
        catalogue(&mut frames, editor, Vec::new());
        support::settled(editor);
        told
    };

    works(&mut editor, &support::click(other.rect.center()));
    let stage = works(&mut editor, &[]);
    assert_eq!(held(&stage), [], "what is picked up goes nowhere by itself");
    let dragged = support::drag(card.rect.center(), slot(2));
    works(&mut editor, &dragged);
    let over_the_stage = egui::Event::PointerMoved(egui::pos2(700.0, 300.0));
    let ctrl_4 = support::key(egui::Key::Num4, egui::Modifiers::COMMAND);
    works(&mut editor, &[vec![over_the_stage], ctrl_4]);
    let let_go = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
    let put = works(&mut editor, &[vec![let_go]]);
    let both = [(2, card.kind.clone()), (4, other.kind.clone())];
    assert_eq!(held(&put), both);

    let press = |pressed| egui::Event::PointerButton {
        pos: slot(2),
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let over = egui::Event::PointerMoved(slot(2));
    works(
        &mut editor,
        &[vec![over], vec![press(true)], vec![press(false)]],
    );
    let menu = frames.run(Vec::new(), |ui| {
        editor::views::area::show(&mut editor, ui, &area());
    });
    for events in support::click(menu.at("Clear")) {
        catalogue(&mut frames, &mut editor, events);
    }
    let cleared = catalogue(&mut frames, &mut editor, Vec::new());
    assert_eq!(held(&cleared), both[1..]);
}

#[test]
fn the_wheel_turns_what_is_being_placed_while_alt_is_held() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let stage = probed(&mut frames, &mut editor, Vec::new()).rect;
    let key = view_key(&area());
    let barrel = Armed::File(path("prop", "barrel"));
    editor::views::area::catalogue::arm(&mut editor, &key, barrel);
    let mut scrolls = |editor: &mut Editor, held: egui::Modifiers, by: f32| {
        let notch = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, by),
            modifiers: held,
            phase: egui::TouchPhase::Move,
        };
        let over = egui::Event::PointerMoved(stage.center());
        let holds = egui::Event::ModifiersChanged(held);
        support::area_frames(&mut frames, editor, &area(), vec![over, holds]);
        support::area_frames(&mut frames, editor, &area(), vec![notch]);
        for _ in 0..20 {
            support::area_frames(&mut frames, editor, &area(), Vec::new());
        }
        let view = editor.views.area.view(&key);
        (view.drawing.set.turn, view.camera.distance)
    };
    let (straight, seen_from) = scrolls(&mut editor, egui::Modifiers::NONE, 1.0);
    assert_eq!(straight, Degrees(0.0));
    let turned = scrolls(&mut editor, egui::Modifiers::ALT, -1.0);
    assert_eq!(turned, (Degrees(15.0), seen_from), "and the camera stays");
    let (still, closer) = scrolls(&mut editor, egui::Modifiers::NONE, 1.0);
    assert_eq!(still, Degrees(15.0));
    assert_ne!(closer, seen_from);
}

/// The list that narrows a shelf says a folder as the lists say a group: by its name in words.
#[test]
fn a_shelf_narrows_by_the_names_of_groups() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = field().prop("old_woods/stump", testkit::box_footprint(1.0, 1.0));
    let mut editor = support::open(game, &scratch);
    let stump = path("prop", "old_woods/stump");
    let (folder, _) = stump.rsplit_once('/').expect("it lies in a folder");
    let view = editor.views.area.ensure_view(&area());
    view.catalogue.shelf = Shelf::Things;
    view.catalogue.narrowing = Narrowing::Folder(folder.to_owned());
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(drawn.rect("Old woods").is_some(), "{drawn:?}");
}

/// A pin is taken by a drag as by a click, though a handle of what is selected stands on it.
#[test]
fn a_pin_under_a_handle_of_what_is_selected_is_the_one_dragged() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let round_the_start = json!([{
        "type": "place",
        "name": "gate",
        "safe": true,
        "outlines": [[corner(8.0, 10.0), corner(12.0, 10.0), corner(12.0, 14.0), corner(8.0, 14.0)]],
    }]);
    let game = field()
        .edit_scene(support::AREA, |scene| *scene = round_the_start)
        .hero(support::AREA, 10.0, 10.0);
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let to = Pos::new(4.0, 6.0);
    let spots = vec![Pos::new(10.0, 10.0), to];
    let stage = support::come(&editor.work.clone(), "a pin on the stage", || {
        let spots = spots.clone();
        let stage = support::stage_told(&mut frames, &mut editor, &area(), spots, Vec::new());
        (!stage.pins.is_empty()).then_some(stage)
    });
    let [on_the_pin, there] = [0, 1].map(|spot| stage.spots[spot].expect("the field shows"));
    assert!(
        (stage.handles.iter()).any(|handle| handle.at.distance(on_the_pin) < 8.0),
        "a handle of the place stands on the pin: {:?}",
        stage.handles
    );
    let corners = |editor: &Editor| match support::scene(editor, &area())[0].as_module() {
        Some(AreaModule::Place(place)) => place.outlines.clone(),
        _ => panic!("the scene holds the one place"),
    };
    let stood = corners(&editor);
    for events in support::drag(on_the_pin, there) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    assert_eq!(support::refused(&mut editor), None);
    let settings = support::settled(&mut editor).settings().expect("settings");
    assert!(
        settings.start.at.distance_to(to) < 1.0,
        "the game begins where the pin was dragged: {:?}",
        settings.start.at
    );
    assert_eq!(corners(&editor), stood, "the place keeps its shape");
}

/// What is dragged on the stage stands in the scene where the pointer has it, all the way there: a
/// place taken by its edge as a whole, by a corner that corner alone. Let go of it is one step to
/// undo, and `Esc` on the way puts it back.
#[test]
fn what_is_dragged_stands_where_the_pointer_has_it_and_is_one_step_to_undo() {
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let gate = json!([{
        "type": "place",
        "name": "gate",
        "safe": true,
        "outlines": [[corner(8.0, 10.0), corner(14.0, 10.0), corner(14.0, 16.0), corner(8.0, 16.0)]],
    }]);
    let moved = [(10.0, 12.0), (16.0, 12.0), (16.0, 18.0), (10.0, 18.0)];
    let reshaped = [(6.0, 8.0), (14.0, 10.0), (14.0, 16.0), (8.0, 16.0)];
    for (what, from, to, leaves) in [
        ("its edge", Pos::new(9.5, 10.0), Pos::new(11.5, 12.0), moved),
        (
            "a corner",
            Pos::new(8.0, 10.0),
            Pos::new(6.0, 8.0),
            reshaped,
        ),
    ] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let game = field().edit_scene(support::AREA, |scene| *scene = gate.clone());
        let mut editor = support::open(game, &scratch);
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        editor.select_nodes(&area(), vec!["/0".to_owned()]);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let halfway = Pos::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        let spots = vec![from, halfway, to];
        let stage = support::stage_told(&mut frames, &mut editor, &area(), spots, Vec::new());
        let [at, halfway, there] = [0, 1, 2].map(|spot| stage.spots[spot].expect("it shows"));
        let outline = |editor: &Editor| match support::scene(editor, &area())[0].as_module() {
            Some(AreaModule::Place(place)) => place.outlines[0].clone(),
            _ => panic!("the scene holds the one place"),
        };
        let stood = outline(&editor);
        let leaves = leaves.map(|(x, y)| Pos::new(x, y));
        let near = |outline: &[Pos<Meters>]| {
            let mut pairs = outline.iter().zip(&leaves);
            pairs.all(|(corner, wanted)| corner.distance_to(*wanted) < 0.3)
        };
        for lets_go in [false, true] {
            let [over, press, _] = support::click(at);
            let moves = [halfway, there].map(|at| vec![egui::Event::PointerMoved(at)]);
            for events in [over, press].into_iter().chain(moves) {
                support::area_frames(&mut frames, &mut editor, &area(), events);
            }
            support::come(&editor.work.clone(), "what is dragged where it is", || {
                support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
                near(&outline(&editor)).then_some(())
            });
            if !lets_go {
                let escape = support::key(egui::Key::Escape, egui::Modifiers::NONE);
                support::area_frames(&mut frames, &mut editor, &area(), escape);
                support::come(&editor.work.clone(), "what was dragged put back", || {
                    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
                    (outline(&editor) == stood).then_some(())
                });
            }
            let [_, _, release] = support::click(there);
            support::area_frames(&mut frames, &mut editor, &area(), release);
            support::settled(&mut editor);
            support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
            let stands = outline(&editor);
            assert_eq!(near(&stands), lets_go, "by {what}: {stands:?}");
        }
        assert_eq!(support::refused(&mut editor), None);
        editor.undo();
        assert_eq!(outline(&editor), stood, "by {what}: one step");
    }
}

/// A place of several pieces is taken away a piece at a time by its edge, and whole by its name. The
/// piece that is gone is picked no more, however it went: the key takes what is left then.
#[test]
fn delete_takes_the_piece_whose_edge_was_clicked_and_the_whole_place_by_its_name() {
    let boxed = |x: f64, y: f64, to_x: f64, to_y: f64| {
        let corners = [(x, y), (to_x, y), (to_x, to_y), (x, to_y)];
        json!(corners.map(|(x, y)| json!({ "x": x, "y": y })))
    };
    let (quay, pier) = (boxed(4.0, 6.0, 10.0, 14.0), boxed(10.0, 9.0, 15.0, 11.0));
    let shed = boxed(18.0, 20.0, 22.0, 24.0);
    let left = vec![quay.clone(), shed.clone()];
    for (by_its_edge, left) in [(true, left), (false, Vec::new())] {
        let place = json!([{
            "type": "place", "name": "quay", "safe": true, "outlines": [pier, quay, shed],
        }]);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let game = field().edit_scene(support::AREA, |scene| *scene = place);
        let mut editor = support::open(game, &scratch);
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let on_its_edge = vec![Pos::new(13.0, 11.0)];
        let stage = support::stage_told(&mut frames, &mut editor, &area(), on_its_edge, Vec::new());
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let at = if by_its_edge {
            stage.spots[0].expect("the pier shows")
        } else {
            drawn.leftmost("quay")
        };
        for events in support::click(at) {
            support::area_frames(&mut frames, &mut editor, &area(), events);
        }
        assert_eq!(editor.selection.parts, ["/0"], "by its edge: {by_its_edge}");
        let delete = support::key(egui::Key::Delete, egui::Modifiers::NONE);
        support::area_frames(&mut frames, &mut editor, &area(), delete.clone());
        assert_eq!(support::refused(&mut editor), None);
        let file = scratch.path().join("game").join(area()).join("scene.json");
        let outlines = |editor: &mut Editor| {
            support::written(editor);
            let scene = std::fs::read(&file).expect("the scene is on disk");
            let scene: Vec<Value> = serde_json::from_slice(&scene).expect("it reads");
            let place = scene.first();
            place.map_or(json!([]), |place| place["outlines"].clone())
        };
        assert_eq!(
            outlines(&mut editor),
            json!(left),
            "by its edge: {by_its_edge}"
        );

        editor.undo();
        editor.redo();
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        support::area_frames(&mut frames, &mut editor, &area(), delete);
        assert_eq!(
            outlines(&mut editor),
            json!([]),
            "by its edge: {by_its_edge}"
        );
    }
}

/// A click on a stage takes what is under it, whenever what is worked out beside the frames is done:
/// before the button goes down, while it is, or after it was let go. Until there is a stage, a click
/// where it will be changes nothing.
#[test]
fn a_click_takes_what_is_under_it_whenever_the_stage_is_worked_out() {
    let boxed = |x: f64, y: f64, to_x: f64, to_y: f64| {
        let corners = [(x, y), (to_x, y), (to_x, to_y), (x, to_y)];
        json!([corners.map(|(x, y)| json!({ "x": x, "y": y }))])
    };
    let scene = json!([
        { "type": "place", "name": "quay", "safe": true, "outlines": boxed(4.0, 6.0, 10.0, 14.0) },
        { "type": "place", "name": "pier", "safe": true, "outlines": boxed(18.0, 20.0, 22.0, 24.0) },
    ]);
    let opened = |scratch: &tempfile::TempDir| {
        let game = field().edit_scene(support::AREA, |stood| *stood = scene.clone());
        support::open(game, scratch)
    };
    let on_the_quay = {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        let edge = vec![Pos::new(7.0, 14.0)];
        let mut editor = opened(&scratch);
        let stage = support::stage_told(&mut frames, &mut editor, &area(), edge, Vec::new());
        stage.spots[0].expect("the quay shows")
    };
    for held in [WorkStep::Standing, WorkStep::Refining] {
        for worked_out_by in 0..4 {
            let case = format!("{held:?} worked out before frame {worked_out_by} of the click");
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let mut editor = opened(&scratch);
            let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
            editor.select_nodes(&area(), vec!["/1".to_owned()]);
            let mut hold = Some(editor.work.hold(move |kind| kind.step == held));
            let draw = |frames: &mut Frames, editor: &mut Editor, events| {
                support::frame_by_now(frames, editor, &area(), events)
            };
            let mut there = draw(&mut frames, &mut editor, Vec::new());
            if held == WorkStep::Refining {
                there = support::come(&editor.work.clone(), "a stage", || {
                    draw(&mut frames, &mut editor, Vec::new()).then_some(true)
                });
            }
            let mut pressed_on_it = false;
            let events = support::click(on_the_quay);
            for (at, events) in events.into_iter().chain([Vec::new()]).enumerate() {
                if at == worked_out_by {
                    hold = None;
                    support::rested(&editor.work);
                }
                if at == 1 {
                    pressed_on_it = there;
                }
                there = draw(&mut frames, &mut editor, events);
            }
            assert!(hold.is_none(), "the work was let go");
            let taken = if pressed_on_it { "/0" } else { "/1" };
            assert_eq!(editor.selection.parts, [taken], "{case}");
            support::pictured(&mut editor, &area());
            frames.pass(Duration::from_secs(1));
            for events in support::click(on_the_quay) {
                draw(&mut frames, &mut editor, events);
            }
            assert_eq!(editor.selection.parts, ["/0"], "{case}, clicked after");
        }
    }
}

/// A click on a prop the picture shows takes what stands it, though the scene was edited since the
/// picture was drawn.
#[test]
fn a_click_on_a_prop_shown_takes_what_stands_it_though_the_scene_changed_since() {
    let barrel = |x: f64| json!({ "type": "thing", "prop": path("prop", "barrel"), "at": { "x": x, "y": 8.5 } });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = field().edit_scene(support::AREA, |scene| {
        *scene = json!([barrel(2.5), barrel(6.5), barrel(10.5)]);
    });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let bare = vec![Pos::new(20.0, 24.0)];
    let stage = support::stage_told(&mut frames, &mut editor, &area(), bare, Vec::new());
    let at = stage.spots[0].expect("the ground shows");
    let shown = support::shown(&mut editor, &area());
    let within = at - stage.rect.min;
    let found = StagePick {
        at: UVec2::new(within.x as u32, within.y as u32),
        node: Some(shown.held("/1")),
    };
    (editor.views.area.viewports).found(&view_key(&area()), Some(found));

    nodes::change_scene(&mut editor, &area(), |scene| {
        nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
        Some("a barrel taken away".to_owned())
    });
    for events in support::click(at) {
        support::frame_by_now(&mut frames, &mut editor, &area(), events);
    }

    let taken = support::scene(&editor, &area());
    let [node] = editor.selection.parts.as_slice() else {
        panic!("one is selected: {:?}", editor.selection.parts);
    };
    let Some(AreaModule::Thing(thing)) =
        nodes::node(&taken, node).and_then(|node| node.as_module())
    else {
        panic!("a thing is selected: {node}");
    };
    assert_eq!(thing.at, Pos::new(6.5, 8.5), "{node} is selected");
}

/// The outline something lives in is drawn as it is, a corner taken out of it gone from the line
/// too, and its name on the stage takes hold of the whole of it.
#[test]
fn an_outline_is_drawn_through_its_own_corners_and_moves_by_its_name() {
    let corners = [(6.0, 8.0), (14.0, 8.0), (14.0, 14.0), (6.0, 14.0)];
    let outline = json!(corners.map(|(x, y)| json!({ "x": x, "y": y })));
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = field().edit_scene(support::AREA, |scene| {
        *scene = json!([{
            "type": "life", "who": [{ "what": path("npc", "wolf") }], "count": 1,
            "outline": outline,
        }]);
    });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let lives_in = |editor: &Editor| match support::scene(editor, &area())[0].as_module() {
        Some(AreaModule::Life(life)) => life.outline.clone(),
        _ => panic!("the scene holds the one life"),
    };
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let first = vec![Pos::new(6.0, 8.0)];
    let stage = support::stage_told(&mut frames, &mut editor, &area(), first, Vec::new());
    for events in support::click(stage.spots[0].expect("the corner shows")) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let delete = support::key(egui::Key::Delete, egui::Modifiers::NONE);
    support::area_frames(&mut frames, &mut editor, &area(), delete);
    assert_eq!(support::refused(&mut editor), None);
    let left = lives_in(&editor);
    assert_eq!(left.len(), 3, "a corner went: {left:?}");

    let apart = |line: &[bevy::math::DVec3]| {
        let on_it = |at: &bevy::math::DVec3| {
            let at = Pos::<Meters>::new(at.x, at.z);
            (0..left.len()).any(|side| {
                let (from, to) = (left[side], left[(side + 1) % left.len()]);
                (from.distance_to(at) + at.distance_to(to) - from.distance_to(to)).abs() < 1e-6
            })
        };
        line.iter().filter(|at| !on_it(at)).count()
    };
    let awaited = "a line drawn through the three corners alone";
    support::come(&editor.work.clone(), awaited, || {
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let [scene, _] = editor.views.area.view(&view_key(&area())).outlines.sets();
        matches!(&*scene.lines.runs, [line] if apart(&line.points) == 0).then_some(())
    });

    let stage = probed(&mut frames, &mut editor, Vec::new());
    let name = (stage.handles.iter())
        .find(|handle| handle.moves.starts_with("name "))
        .expect("what is selected bears its name");
    let to = name.at + egui::vec2(60.0, 40.0);
    for events in support::drag(name.at, to) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    assert_eq!(support::refused(&mut editor), None);
    let moved = lives_in(&editor);
    let by = moved[0] - left[0];
    assert!(by.length() > 0.5, "the outline moved: {moved:?}");
    for (was, is) in left.iter().zip(&moved) {
        assert!((*was + by).distance_to(*is) < 1e-6, "as one: {moved:?}");
    }
    assert_eq!(editor.selection.parts, ["/0"], "and stays selected");
}

/// What a liquid in hand would fill shows under the pointer, never over a stretch just dried or
/// once the pointer has left the stage, and it doesn't keep the card from being put down.
#[test]
fn dried_ground_shows_dry_and_the_card_of_a_liquid_is_put_down_while_it_shows_what_it_would_fill() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let (middle, beside) = (IN_THE_HOLLOW, Pos::new(19.0, 8.0));
    fill_the_hollow(&mut frames, &mut editor);
    let stage = support::stage_told(
        &mut frames,
        &mut editor,
        &area(),
        vec![middle, beside],
        Vec::new(),
    );
    let [middle, beside] = [0, 1].map(|spot| stage.spots[spot].expect("the hollow shows"));
    let fills = |editor: &Editor| {
        let view = editor.views.area.view(&view_key(&area()));
        view.liquid.shown().is_some()
    };
    let held = |editor: &Editor| {
        let view = editor.views.area.view(&view_key(&area()));
        view.drawing.armed().is_some()
    };
    let ctrl = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
    let press = |pressed| egui::Event::PointerButton {
        pos: middle,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: ctrl,
    };
    for events in [
        vec![egui::Event::PointerMoved(middle)],
        vec![egui::Event::ModifiersChanged(ctrl), press(true)],
        vec![egui::Event::ModifiersChanged(ctrl), press(false)],
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    ] {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    support::come(&editor.work.clone(), "the hollow dry", || {
        let dry = !hollow_is_wet(&mut editor);
        if !dry {
            support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        }
        dry.then_some(())
    });
    support::settle(&mut editor, |editor| {
        support::area_frames(&mut frames, editor, &area(), Vec::new());
        assert!(!fills(editor), "and shows dry while the pointer rests");
    });

    let show = |frames: &mut Frames, editor: &mut Editor, at: egui::Pos2| {
        let moved = vec![egui::Event::PointerMoved(at)];
        support::area_frames(frames, editor, &area(), moved);
        support::come(&editor.work.clone(), "the fill shown", || {
            let shows = fills(editor);
            if !shows {
                support::area_frames(frames, editor, &area(), Vec::new());
            }
            shows.then_some(())
        });
    };
    show(&mut frames, &mut editor, beside);
    let away = vec![egui::Event::PointerGone];
    support::area_frames(&mut frames, &mut editor, &area(), away);
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(
        !fills(&editor),
        "nothing shows filled with no pointer over it"
    );

    show(&mut frames, &mut editor, middle);
    assert!(held(&editor));
    let escape = support::key(egui::Key::Escape, egui::Modifiers::NONE);
    support::area_frames(&mut frames, &mut editor, &area(), escape);
    assert!(!held(&editor), "one press puts the card down");
}

/// The key that frames a row of the ground goes by the row picked, wherever the pointer rests.
#[test]
fn a_picked_row_of_the_ground_is_framed_from_the_list_and_from_the_stage() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(field(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    fill_the_hollow(&mut frames, &mut editor);
    let key = view_key(&area());
    let view = editor.views.area.view_mut(&key);
    view.drawing.disarm();
    view.scene.tree.set_open(["#ground".to_owned()], true);
    let name = editor.name_of(&path("liquid", POND));
    let row = support::come(&editor.work.clone(), "the ground measured", || {
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        // Its card goes by the same name, right of the list.
        let shares = (drawn.0.iter()).filter(|(text, _)| text.ends_with(" %"));
        (shares.count() > 1).then(|| drawn.leftmost(&name))
    });
    let stage = support::stage_told(
        &mut frames,
        &mut editor,
        &area(),
        vec![Pos::new(4.0, 24.0)],
        Vec::new(),
    );
    let on_the_stage = stage.spots[0].expect("the field shows");
    let start = editor.views.area.view(&key).camera;
    let framed = |frames: &mut Frames, editor: &mut Editor, at: egui::Pos2| {
        editor.views.area.view_mut(&key).camera = start;
        let over = vec![egui::Event::PointerMoved(at)];
        support::area_frames(frames, editor, &area(), over);
        let frame = support::key(egui::Key::F, egui::Modifiers::NONE);
        support::area_frames(frames, editor, &area(), frame);
        editor.views.area.view(&key).camera.target
    };
    let whole = framed(&mut frames, &mut editor, on_the_stage);
    for events in support::click(row) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let from_the_list = framed(&mut frames, &mut editor, row);
    assert_ne!(
        from_the_list, whole,
        "the camera goes to where the pond lies"
    );
    let from_the_stage = framed(&mut frames, &mut editor, on_the_stage);
    assert_eq!(from_the_stage, from_the_list);
}

const IN_THE_HOLLOW: Pos<Meters> = Pos::new(22.0, 8.0);

/// Lays the pond in the hollow of the field, its card left in hand.
fn fill_the_hollow(frames: &mut Frames, editor: &mut Editor) {
    let pond = Armed::File(path("liquid", POND));
    let click = Gesture::click(DrawShape::Patch, IN_THE_HOLLOW);
    assert!(support::lay(editor, &area(), &pond, |_| {}, &click));
    support::come(&editor.work.clone(), "the pond laid", || {
        let wet = hollow_is_wet(editor);
        if !wet {
            support::area_frames(frames, editor, &area(), Vec::new());
        }
        wet.then_some(())
    });
}

fn hollow_is_wet(editor: &mut Editor) -> bool {
    support::settled(editor);
    let read = editor.read::<engine::systems::area::AreaDef>(&area());
    let ground = read.expect("a project").expect("the field reads");
    ground
        .liquid
        .whole(testkit::off())
        .depth_at(ground.heights.whole(testkit::off()), IN_THE_HOLLOW)
        > Meters(0.0)
}

/// How low the ground lies in the hollow the things of the field stand in.
const HOLLOW_FLOOR: Meters = Meters(-2.0);

/// Draws a frame of the view with `events`: what the catalogue under its stage told a probe.
fn catalogue(frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>) -> ShownCatalogue {
    let mut told = None;
    frames.run(events, |ui| {
        shown::begin(ui.ctx(), true, Vec::new());
        editor::views::area::show(editor, ui, &area());
        told = shown::pass(ui.ctx()).catalogue;
    });
    told.expect("a catalogue under the stage")
}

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
        .npc("wolf", 10.0, json!({}))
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
