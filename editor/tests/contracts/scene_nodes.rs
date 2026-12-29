use bevy::math::{DVec3, Vec3};
use editor::app::Editor;
use editor::import::sheet::SheetPlace;
use editor::project::watch::FolderChange;
use editor::project::{Project, RowSelection};
use editor::schema::SchemaShapes;
use editor::tabs::EditorPage;
use editor::{import, row_form};
use std::collections::{BTreeMap, BTreeSet};

use editor::views::area::camera::AreaCanvas;
use editor::views::area::draw::{self, CardInHand, DrawShape, Gesture, GoesInto};
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::reuse::save_for_reuse;
use editor::views::area::warps::LeadsTo;
use editor::views::area::{
    AreaAction, AreaSnapshot, Inside, PickedInside, automatic, nodes, run_action, view_key,
};
use engine::core::content::{Content, ContentFile, Said};
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{MeterSize, Meters, Storey};
use engine::systems::area::group::{GroupDef, OwnOfCopy};
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::steps::WhenEntered;
use engine::systems::area::{self, AreaDef, AreaModule, AreaModuleKind};
use engine::systems::build;
use serde_json::{Value, json};
use strum::VariantArray;
use testkit::{Game, HEIGHTS, Map, TURF, box_footprint, boxes_glb, chain, path};
use ui::egui;

use crate::support::{self, Frames, area};

#[test]
fn every_kind_of_scene_module_has_a_shape_to_add_it_from() {
    let shapes = SchemaShapes::load();
    let offered: Vec<String> = shapes
        .scene_variants()
        .iter()
        .map(|variant| variant.tag.clone())
        .collect();

    for kind in AreaModuleKind::VARIANTS {
        assert!(
            offered.iter().any(|tag| tag == kind.tag()),
            "{}",
            kind.tag()
        );
    }
}

/// Every row of the gesture table, a case a tool for a click, a drag, Shift and Ctrl: what the
/// gesture lays in the area's scene, or takes from it, as the game takes it.
#[test]
fn a_card_laid_on_the_stage_lands_in_the_area_as_its_tool_lays_each_gesture() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let size = GroundSize {
        width: 64,
        height: 64,
    };
    let pond = LiquidSurface::from_fn(size, HEIGHTS, |column, row| {
        let at = Heightfield::sample_pos(column, row);
        let in_it = (26.0..32.0).contains(&at.x) && (20.0..26.0).contains(&at.y);
        if in_it { Meters(0.5) } else { HEIGHTS.lowest }
    });
    let mut editor = support::open(town().liquid(support::AREA, &pond), &scratch);
    let at = |x: f64, y: f64| Pos::new(x, y);
    let file = |table: &str, name: &str| Armed::File(path(table, name));
    let click = Gesture::click;
    let drag = Gesture::drag;
    let (spot, line, patch) = (DrawShape::Spot, DrawShape::Line, DrawShape::Patch);
    let barrel = file("prop", "barrel");
    let wolf = file("npc", "wolf");
    let wall = file("wall", "plain");
    let lane = file("way", "lane");
    let slab = file("floor", "slab");
    let house = file("building", "house");
    let pew = file("group", "pew");
    let trigger = Armed::Ready(ReadyCard::Trigger);
    let cases: Vec<(&str, &Armed, Gesture, Lays)> = vec![
        (
            "a thing clicked",
            &barrel,
            click(spot, at(4.0, 4.0)),
            Lays::One(Thing),
        ),
        (
            "a thing dragged",
            &barrel,
            drag(spot, at(8.0, 4.0), at(8.0, 9.0)),
            Lays::One(Thing),
        ),
        (
            "a thing taken",
            &barrel,
            click(spot, at(4.0, 4.0)).taking_away(),
            Lays::Takes(Thing),
        ),
        (
            "a life clicked",
            &wolf,
            click(spot, at(4.0, 14.0)),
            Lays::One(Life),
        ),
        (
            "a life dragged",
            &wolf,
            drag(patch, at(10.0, 12.0), at(18.0, 18.0)),
            Lays::One(Life),
        ),
        (
            "a life's box joined to theirs",
            &wolf,
            drag(patch, at(16.0, 14.0), at(22.0, 20.0)).adding(),
            Lays::Grows(Life),
        ),
        (
            "a box cut from a life's",
            &wolf,
            drag(patch, at(20.0, 12.0), at(24.0, 22.0)).taking_away(),
            Lays::Shrinks(Life),
        ),
        (
            "a life's box dragged past the ground's edge",
            &wolf,
            drag(patch, at(56.0, 24.0), at(70.0, 30.0)),
            Lays::One(Life),
        ),
        (
            "a wall clicked",
            &wall,
            click(line, at(30.0, 4.0)),
            Lays::One(Wall),
        ),
        (
            "a wall dragged",
            &wall,
            drag(line, at(26.0, 8.0), at(38.0, 8.0)),
            Lays::One(Wall),
        ),
        (
            "a wall gone on from",
            &wall,
            drag(line, at(38.0, 8.0), at(38.0, 14.0)).adding(),
            Lays::Grows(Wall),
        ),
        (
            "a stretch of a wall taken",
            &wall,
            drag(line, at(30.0, 8.0), at(34.0, 8.0)).taking_away(),
            Lays::One(Wall),
        ),
        (
            "a way clicked",
            &lane,
            click(line, at(8.0, 28.0)),
            Lays::One(Way),
        ),
        (
            "a way dragged",
            &lane,
            Gesture::through(line, vec![at(4.0, 34.0), at(12.0, 34.0), at(20.0, 36.0)]),
            Lays::One(Way),
        ),
        (
            "a way gone on from",
            &lane,
            Gesture::through(line, vec![at(20.0, 36.0), at(28.0, 36.0)]).adding(),
            Lays::Grows(Way),
        ),
        (
            "a stretch of a way taken",
            &lane,
            Gesture::through(line, vec![at(10.0, 34.0), at(14.0, 34.4)]).taking_away(),
            Lays::One(Way),
        ),
        (
            "a floor clicked",
            &slab,
            click(patch, at(44.0, 6.0)),
            Lays::One(Floor),
        ),
        (
            "a floor dragged",
            &slab,
            drag(patch, at(40.0, 12.0), at(46.0, 16.0)),
            Lays::One(Floor),
        ),
        (
            "a box joined to a floor",
            &slab,
            drag(patch, at(44.0, 14.0), at(50.0, 20.0)).adding(),
            Lays::Grows(Floor),
        ),
        (
            "a box cut from a floor",
            &slab,
            drag(patch, at(48.0, 18.0), at(52.0, 22.0)).taking_away(),
            Lays::Shrinks(Floor),
        ),
        (
            "a place clicked",
            &trigger,
            click(patch, at(6.0, 44.0)),
            Lays::One(Place),
        ),
        (
            "a place dragged",
            &trigger,
            drag(patch, at(12.0, 42.0), at(18.0, 46.0)),
            Lays::One(Place),
        ),
        (
            "a piece added to a place",
            &trigger,
            drag(patch, at(16.0, 44.0), at(22.0, 50.0)).adding(),
            Lays::Grows(Place),
        ),
        (
            "a box cut from a place",
            &trigger,
            drag(patch, at(20.0, 48.0), at(24.0, 52.0)).taking_away(),
            Lays::Shrinks(Place),
        ),
        (
            "a place clicked at the ground's edge",
            &trigger,
            click(patch, at(63.5, 34.0)),
            Lays::One(Place),
        ),
        (
            "a building clicked",
            &house,
            click(patch, at(40.0, 40.0)),
            Lays::One(Building),
        ),
        (
            "a building taken",
            &house,
            click(patch, at(40.0, 40.0)).taking_away(),
            Lays::Takes(Building),
        ),
        (
            "a building dragged",
            &house,
            drag(patch, at(34.0, 34.0), at(46.0, 46.0)),
            Lays::One(Building),
        ),
        (
            "a wing added to a building",
            &house,
            drag(patch, at(44.0, 38.0), at(54.0, 44.0)).adding(),
            Lays::Grows(Building),
        ),
        (
            "a group clicked",
            &pew,
            click(spot, at(56.0, 6.0)),
            Lays::One(Group),
        ),
        (
            "a group dragged",
            &pew,
            drag(spot, at(56.0, 12.0), at(60.0, 12.0)),
            Lays::One(Group),
        ),
        (
            "a group taken",
            &pew,
            click(spot, at(56.5, 6.5)).taking_away(),
            Lays::Takes(Group),
        ),
    ];
    for (says, card, gesture, lays) in cases {
        row(&mut editor, says, card, &|_| {}, &gesture, lays);
    }

    let pack = json!({ "type": "life", "waves": { "rounds": [
        { "who": [{ "what": path("npc", "wolf") }], "count": 3 },
    ] } });
    let reader = editor.reader().expect("a reader");
    let pack: AreaModule = reader.from_json(&pack).expect("a life in rounds");
    let in_rounds = |set: &mut draw::CardSet| {
        set.notches = 4;
        set.next = Some(pack.clone());
    };
    let box_of_theirs = drag(patch, at(46.0, 28.0), at(54.0, 34.0));
    let says = "a life in rounds dragged";
    row(
        &mut editor,
        says,
        &wolf,
        &in_rounds,
        &box_of_theirs,
        Lays::One(Life),
    );
    let laid = support::scene(&editor, &area());
    let Some(AreaModule::Life(laid)) = laid.last().and_then(SceneNode::as_module) else {
        panic!("{says}: a life is laid last");
    };
    assert!(
        laid.count.is_none() && laid.waves.is_some() && laid.outline.len() == 4,
        "each round says how many it brings"
    );

    let again = click(spot, at(8.0, 14.0));
    assert!(
        !support::lay(&mut editor, &area(), &wolf, |_| {}, &again),
        "one who lives here already is not laid a second time"
    );
    assert!(
        support::told(&editor).contains("already lives in this area"),
        "the stage says why: {}",
        support::told(&editor)
    );

    let stood = support::scene(&editor, &area()).len();
    for (what, gesture, why) in [
        (
            "a house over a house",
            drag(patch, at(30.0, 30.0), at(42.0, 40.0)),
            "Can't stand on",
        ),
        (
            "a wing over a floor",
            drag(patch, at(44.0, 16.0), at(48.0, 36.0)).adding(),
            "Can't stand on",
        ),
        (
            "a house over a street",
            drag(patch, at(16.0, 30.0), at(28.0, 40.0)),
            "Can't stand on",
        ),
        (
            "a house in a pond",
            drag(patch, at(24.0, 19.0), at(36.0, 28.0)),
            "Can't stand in",
        ),
    ] {
        assert!(
            !support::lay(&mut editor, &area(), &house, |_| {}, &gesture),
            "{what} is not laid"
        );
        let told = support::told(&editor);
        assert!(told.contains(why), "{what}: the ghost says why: {told}");
    }
    assert_eq!(support::scene(&editor, &area()).len(), stood);

    let openings = |editor: &Editor| -> usize {
        nodes::modules(&support::scene(editor, &area()))
            .iter()
            .map(|module| match &module.module {
                AreaModule::Building(building) => building
                    .storeys
                    .iter()
                    .map(|storey| storey.openings.len())
                    .sum(),
                _ => 0,
            })
            .sum()
    };
    let set_in = file("prop", "door");
    let in_the_open = click(spot, at(4.0, 60.0));
    assert!(!support::lay(
        &mut editor,
        &area(),
        &set_in,
        |_| {},
        &in_the_open
    ));
    assert!(
        support::told(&editor).ends_with("needs a wall"),
        "{}",
        support::told(&editor)
    );
    let (set, in_the_wall) = (openings(&editor), click(spot, at(34.0, 44.0)));
    assert!(support::lay(
        &mut editor,
        &area(),
        &set_in,
        |_| {},
        &in_the_wall
    ));
    assert_eq!(
        openings(&editor),
        set + 1,
        "a door is set in the wall under the pointer"
    );
    assert!(support::lay(
        &mut editor,
        &area(),
        &set_in,
        |_| {},
        &in_the_wall.clone().taking_away()
    ));
    assert_eq!(openings(&editor), set, "Ctrl takes the door there");

    let scatter = Armed::Ready(ReadyCard::Scatter);
    let strewn = engine::systems::area::prop::Scatter {
        props: vec![
            editor
                .reader()
                .expect("a game")
                .id_of(&path("prop", "barrel"))
                .expect("the prop"),
        ],
        per_square_meter: 0.5,
        size: Default::default(),
        wading: None,
        seed: 0,
    };
    let barrels = |set: &mut draw::CardSet| {
        set.next = Some(AreaModule::Place(area::AreaPlace {
            scatter: Some(strewn.clone()),
            ..Default::default()
        }));
    };
    let strewn_box = drag(patch, at(4.0, 52.0), at(12.0, 60.0));
    assert!(!support::lay(
        &mut editor,
        &area(),
        &scatter,
        |_| {},
        &strewn_box
    ));
    assert_eq!(support::told(&editor), "Say what is strewn");
    let scatters = [
        ("a scatter dragged", strewn_box, Lays::One(Place)),
        (
            "a piece added to a scatter",
            drag(patch, at(10.0, 56.0), at(16.0, 62.0)).adding(),
            Lays::Grows(Place),
        ),
        (
            "a box cut from a scatter",
            drag(patch, at(14.0, 60.0), at(18.0, 63.0)).taking_away(),
            Lays::Shrinks(Place),
        ),
    ];
    for (says, gesture, lays) in scatters {
        row(&mut editor, says, &scatter, &barrels, &gesture, lays);
    }

    let camp = Armed::AreaGroup {
        area: area(),
        name: "Camp".to_owned(),
    };
    row(
        &mut editor,
        "a group of an area clicked",
        &camp,
        &|_| {},
        &click(spot, at(24.0, 56.0)),
        Lays::One(Thing),
    );
    row(
        &mut editor,
        "a group of an area taken",
        &camp,
        &|_| {},
        &click(spot, at(24.0, 56.0)).taking_away(),
        Lays::Takes(Thing),
    );

    let files_before = on_disk(&mut editor, &scratch);
    for x in [48.0, 56.0] {
        let boxed = drag(patch, at(x, 50.0), at(x + 4.0, 54.0));
        assert!(
            support::lay(&mut editor, &area(), &trigger, |_| {}, &boxed),
            "a trigger laid: {}",
            support::told(&editor)
        );
        assert_eq!(
            support::refused(&mut editor),
            None,
            "the game takes a trigger as it is laid"
        );
    }
    let answers = nodes::modules(&support::scene(&editor, &area()))
        .iter()
        .filter(|module| match &module.module {
            AreaModule::Place(place) => {
                let script = place.script.as_ref();
                let mut triggers = script.into_iter().flat_map(|script| script.triggers());
                triggers.any(|(_, trigger)| trigger.downcast_ref::<WhenEntered>().is_some())
            }
            _ => false,
        })
        .count();
    assert!(answers >= 2, "each trigger answers when someone enters");
    editor.undo();
    editor.undo();
    assert_eq!(
        on_disk(&mut editor, &scratch),
        files_before,
        "each trigger is one undo"
    );

    let den = file("group", "den");
    let files_before = on_disk(&mut editor, &scratch);
    let drawn = Rect::from_points([at(40.0, 56.0), at(46.0, 62.0)]);
    row(
        &mut editor,
        "a copy drawn of a group that holds one life",
        &den,
        &|_| {},
        &drag(patch, drawn.min(), drawn.max()),
        Lays::One(Group),
    );
    let content = support::content(&mut editor);
    let here = content.by_path::<AreaDef>(&area()).expect("the area loads");
    let live_in: Vec<Rect<Meters>> = area::placed(content, here)
        .iter()
        .filter(|placed| !placed.chain.is_empty())
        .filter_map(|placed| match &placed.module {
            area::LaidModule::Spawner(spawner) => spawner.within.bounds(),
            area::LaidModule::Population(lives) => lives.within.bounds(),
            _ => None,
        })
        .collect();
    assert_eq!(
        live_in,
        [drawn],
        "the copy's life lives in the box drawn, not at its file's spot"
    );
    editor.undo();
    assert_eq!(
        on_disk(&mut editor, &scratch),
        files_before,
        "the copy and the name its part took in the group's file are one undo"
    );

    let warp = Armed::Ready(ReadyCard::Warp);
    let scene_before = support::scene(&editor, &area()).len();
    let files_before = on_disk(&mut editor, &scratch);
    let leads = |set: &mut draw::CardSet| {
        set.warp.leads_to = Some(LeadsTo::NewArea("Cellar".to_owned()));
    };
    assert!(
        !support::lay(
            &mut editor,
            &area(),
            &warp,
            |_| {},
            &click(spot, at(60.0, 40.0))
        ),
        "a warp that leads nowhere is not laid"
    );
    assert!(support::lay(
        &mut editor,
        &area(),
        &warp,
        leads,
        &click(spot, at(60.0, 40.0))
    ));
    assert_eq!(support::refused(&mut editor), None);
    let cellar = path("area", "cellar");
    assert_eq!(
        support::scene(&editor, &area()).len(),
        scene_before + 1,
        "this end of the warp"
    );
    let steps = &editor.project.as_ref().expect("a project").history;
    assert_eq!(
        steps.steps().last().expect("a step").words,
        "Warp to Cellar laid",
        "the step tells the warp by its name"
    );
    assert!(
        !support::scene(&editor, &cellar).is_empty(),
        "the other end, in the area made for it"
    );
    for (from, to) in [(area(), cellar.clone()), (cellar.clone(), area())] {
        let arrives = support::warp_of(&editor, &from)
            .1
            .expect("the warp says where it leads");
        let (way_back, _) = support::warp_of(&editor, &to);
        assert!(
            way_back
                .iter()
                .all(|warp| !engine::core::geometry::inside_outline(warp, arrives)),
            "who comes through from {from} stands outside the warp back, at {arrives:?}"
        );
    }
    let files_with_the_warp = on_disk(&mut editor, &scratch);
    assert!(
        support::written_as_the_game_writes_it(&mut editor, "a warp to a new area") > 0,
        "the area made for the warp holds files the game writes"
    );
    editor.undo();
    assert_eq!(
        differing(&on_disk(&mut editor, &scratch), &files_before),
        Vec::<std::path::PathBuf>::new(),
        "a warp with its other end and the area made for it is one undo"
    );
    editor.redo();
    editor.views.area.ensure_view(&cellar);
    let mut beyond = Frames::new(egui::vec2(1400.0, 900.0));
    support::come(&editor.work.clone(), "the game with the area", || {
        if !editor.project.as_ref().expect("a project").loading() {
            return Some(());
        }
        let drawn = support::area_frames(&mut beyond, &mut editor, &cellar, Vec::new());
        assert!(
            !drawn.any(|text| text.contains("doesn't load")),
            "an area just made is on its way until the game has loaded with it: {drawn:?}"
        );
        editor.project.as_mut().expect("a project").poll();
        None
    });
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(
        differing(&on_disk(&mut editor, &scratch), &files_with_the_warp),
        Vec::<std::path::PathBuf>::new(),
        "and done again it stands as it was laid, both ends and the area"
    );

    let on_the_warp = click(spot, at(60.0, 40.0));
    let to_the_attic = |set: &mut draw::CardSet| {
        set.warp.leads_to = Some(LeadsTo::NewArea("Attic".to_owned()));
    };
    support::lay(&mut editor, &area(), &warp, to_the_attic, &on_the_warp);
    let why = support::refused(&mut editor).expect("the game refuses a warp laid on a warp");
    assert!(
        why.contains("overlap"),
        "the loader's reason is told: {why}"
    );
    assert_eq!(
        differing(&on_disk(&mut editor, &scratch), &files_with_the_warp),
        Vec::<std::path::PathBuf>::new(),
        "what the game refuses is taken back, with nothing of it written"
    );

    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    let group = vec![format!("/{scene_before}")];
    editor.views.area.ensure_view(&area()).drawing.disarm();
    editor.select_nodes(&area(), group);
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(
        drawn.rect("Go through").is_some(),
        "the group a warp stands in offers the way through it: {drawn:?}"
    );
}

/// A life told in the panel to live in an outline gets a box round where it stood, as far as
/// the ground reaches, which the game takes.
#[test]
fn a_life_given_an_outline_in_the_panel_lives_in_a_box_that_ends_at_the_grounds_edge() {
    let scene = json!([
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 2.0, "y": 6.0 } }
    ]);
    let game =
        support::game()
            .npc("wolf", 10.0, json!({}))
            .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    for press in ["One, here", "In this outline"] {
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        for events in support::click(drawn.at(press)) {
            support::area_frames(&mut frames, &mut editor, &area(), events);
        }
    }

    assert_eq!(
        support::refused(&mut editor),
        None,
        "the game takes the box"
    );
    let scene = support::scene(&editor, &area());
    let Some(AreaModule::Life(life)) = scene[0].as_module() else {
        panic!("the life stays a life");
    };
    assert_eq!(
        Rect::from_points(life.outline.iter().copied()),
        Rect::new(Pos::new(-0.5, 1.0), Size::new(7.5, 6.5)),
        "ten metres round where it stood, cut where the ground ends"
    );
}

/// Every row of the table of joining and cutting outlines, for what holds many outlines (a
/// place) and what holds one (a floor, a life).
#[test]
fn joining_and_cutting_an_outline_does_what_its_kind_can_hold() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(town(), &scratch);
    let cards = [
        (Place, Armed::Ready(ReadyCard::Trigger), 0.0),
        (Floor, Armed::File(path("floor", "slab")), 20.0),
        (Life, Armed::File(path("npc", "wolf")), 40.0),
    ];
    for (kind, card, y) in cards {
        let boxed = |x: f64, top: f64, to_x: f64, bottom: f64| {
            Gesture::drag(
                DrawShape::Patch,
                Pos::new(x, y + top),
                Pos::new(to_x, y + bottom),
            )
        };
        let count = |editor: &Editor| kinds(editor).get(&kind).copied().unwrap_or(0);
        let pieces = |editor: &Editor| -> usize {
            nodes::modules(&support::scene(editor, &area()))
                .iter()
                .map(|module| match &module.module {
                    AreaModule::Place(place) if kind == Place => place.outlines.len(),
                    _ => 0,
                })
                .sum()
        };
        let lay = |editor: &mut Editor, gesture: Gesture, adds_to: Option<String>| {
            let shown = support::shown(editor, &area());
            let adds_to = adds_to.map(|node| shown.held(&node));
            let laid = support::lay(
                editor,
                &area(),
                &card,
                |set| set.adds_to = adds_to,
                &gesture,
            );
            (laid, support::told(editor))
        };
        assert!(
            lay(&mut editor, boxed(2.0, 2.0, 14.0, 14.0), None).0,
            "{kind:?}"
        );
        let own = nodes::modules(&support::scene(&editor, &area()))
            .iter()
            .find(|module| module.module.kind() == kind)
            .map(|module| module.pointer.clone());

        let before = reaches(&mut editor)[&kind];
        assert!(
            lay(&mut editor, boxed(12.0, 6.0, 18.0, 10.0).adding(), None).0,
            "{kind:?}"
        );
        assert!(
            reaches(&mut editor)[&kind] > before,
            "{kind:?}: a box that lies over it is joined"
        );
        assert_eq!(
            (count(&editor), pieces(&editor)),
            (1, usize::from(kind == Place)),
            "{kind:?}"
        );

        let before = reaches(&mut editor)[&kind];
        assert!(
            lay(&mut editor, boxed(18.0, 6.0, 22.0, 10.0).adding(), None).0,
            "{kind:?}"
        );
        assert!(
            reaches(&mut editor)[&kind] > before,
            "{kind:?}: a box along its edge is taken in"
        );
        assert_eq!(
            (count(&editor), pieces(&editor)),
            (1, if kind == Place { 2 } else { 0 }),
            "{kind:?}: a place holds it as a piece of its own"
        );

        let (laid, told) = lay(&mut editor, boxed(30.0, 2.0, 34.0, 6.0).adding(), own);
        match kind {
            Place => assert_eq!((laid, pieces(&editor)), (true, 3), "a piece of its own"),
            Floor => assert_eq!((laid, told.as_str()), (false, "Doesn't touch the floor")),
            _ => assert_eq!(
                (laid, told.as_str()),
                (false, "Doesn't touch the ground there is")
            ),
        }

        let (laid, told) = lay(&mut editor, boxed(6.0, 6.0, 8.0, 8.0).taking_away(), None);
        assert_eq!(
            (laid, told.as_str()),
            (false, "Would leave a hole. Cut in from an edge"),
            "{kind:?}"
        );

        let (laid, told) = lay(&mut editor, boxed(4.0, 0.0, 5.0, 16.0).taking_away(), None);
        match kind {
            Place => assert_eq!(
                (laid, pieces(&editor)),
                (true, 4),
                "more pieces of the same place"
            ),
            Floor => assert_eq!((laid, count(&editor)), (true, 2), "a floor each"),
            _ => assert_eq!(
                (laid, told.as_str()),
                (false, "Would split the ground in two")
            ),
        }

        assert!(
            lay(&mut editor, boxed(0.0, 0.0, 40.0, 16.0).taking_away(), None).0,
            "{kind:?}"
        );
        assert_eq!(
            count(&editor),
            0,
            "{kind:?}: a cut that takes all of it takes it away"
        );
    }
}

/// Every file of the game as it lies on disk once all that was done is written.
fn on_disk(
    editor: &mut Editor,
    scratch: &tempfile::TempDir,
) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    support::written(editor);
    support::bytes_under(&scratch.path().join("game"))
}

/// The files that one of two readings of a folder holds otherwise than the other, or alone.
fn differing(
    read: &BTreeMap<std::path::PathBuf, Vec<u8>>,
    other: &BTreeMap<std::path::PathBuf, Vec<u8>>,
) -> Vec<std::path::PathBuf> {
    (read.keys().chain(other.keys()))
        .filter(|file| read.get(*file) != other.get(*file))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Lays `gesture` with `card` in hand as `set`, and holds the scene to what the row says it
/// lays, with nothing selected after it.
fn row(
    editor: &mut Editor,
    says: &str,
    card: &Armed,
    set: &dyn Fn(&mut draw::CardSet),
    gesture: &Gesture,
    lays: Lays,
) {
    let before = kinds(editor);
    let reach = reaches(editor);
    assert!(
        support::lay(editor, &area(), card, set, gesture),
        "{says}: {}",
        support::told(editor)
    );
    assert_eq!(support::refused(editor), None, "{says}");
    let (after, reached) = (kinds(editor), reaches(editor));
    let count =
        |held: &BTreeMap<AreaModuleKind, usize>, kind| held.get(&kind).copied().unwrap_or(0);
    let (kind, by, grows) = match lays {
        Lays::One(kind) => (kind, 1, None),
        Lays::Takes(kind) => (kind, -1, None),
        Lays::Grows(kind) => (kind, 0, Some(true)),
        Lays::Shrinks(kind) => (kind, 0, Some(false)),
    };
    assert_eq!(
        count(&after, kind) as i64 - count(&before, kind) as i64,
        by,
        "{says}: {kind:?} in the scene"
    );
    if let Some(grows) = grows {
        let (was, is) = (reach[&kind], reached[&kind]);
        assert!(
            if grows { is > was } else { is < was },
            "{says}: covered {was} m², now {is}"
        );
    }
    assert!(
        editor.selection.parts.is_empty(),
        "{says}: nothing is selected after laying"
    );
}

/// What a row of the gesture table does to the scene: one more of a kind, one fewer, or one of
/// them covering more ground or less.
enum Lays {
    One(AreaModuleKind),
    Takes(AreaModuleKind),
    Grows(AreaModuleKind),
    Shrinks(AreaModuleKind),
}

use AreaModuleKind::{Building, Floor, Group, Life, Place, Thing, Wall, Way};

/// How many modules of each kind the area's scene holds.
fn kinds(editor: &Editor) -> BTreeMap<AreaModuleKind, usize> {
    let scene = support::scene(editor, &area());
    let mut kinds = BTreeMap::new();
    for module in nodes::modules(&scene) {
        *kinds.entry(module.module.kind()).or_default() += 1;
    }
    kinds
}

/// How much ground the modules of each kind cover, by the boxes round them, and for the lines
/// how far they run.
fn reaches(editor: &mut Editor) -> BTreeMap<AreaModuleKind, f64> {
    let snapshot = support::shown(editor, &area());
    let mut reaches = BTreeMap::new();
    for module in snapshot.doc.modules() {
        let covered = match module.module {
            AreaModule::Wall(run) => length(&run.points),
            AreaModule::Way(way) => length(&way.points),
            AreaModule::Place(place) => place.outlines.iter().map(|outline| ground(outline)).sum(),
            AreaModule::Life(life) => ground(&life.outline),
            AreaModule::Floor(floor) => ground(&floor.outline),
            _ => snapshot
                .module_bounds(module.pointer)
                .map_or(0.0, |bounds| bounds.area()),
        };
        *reaches.entry(module.module.kind()).or_default() += covered;
    }
    reaches
}

fn length(points: &[Pos<Meters>]) -> f64 {
    points
        .windows(2)
        .map(|pair| pair[0].distance_to(pair[1]))
        .sum()
}

fn ground(outline: &[Pos<Meters>]) -> f64 {
    let around = outline.iter().zip(outline.iter().cycle().skip(1));
    (around.map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0).abs()
}

/// A game with one of every kind a card lays, on a field wide enough for each.
fn town() -> Game {
    let stone = json!({ "tile": 2.0, "drawn_by": { "shader": path("shader", "stone") } });
    let pew = json!([
        { "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 0.5, "y": 0.5 } }
    ]);
    let camp = json!([{ "type": "group", "name": "Camp", "children": [
        { "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 60.5, "y": 60.5 } }
    ] }]);
    Game::new()
        .area(support::AREA, &Map::open(64, 64), camp)
        .hero(support::AREA, 1.0, 1.0)
        .edit_default("area", |area| {
            area["terrains"] = json!({ "0": path("terrain", TURF) });
        })
        .engine_rows()
        .whole()
        .npc("wolf", 20.0, json!({}))
        .shader_on("stone", engine::systems::area::stages::PROP)
        .prop("barrel", box_footprint(1.0, 1.0))
        .prop_of(
            "door",
            testkit::box_glb(Vec3::new(1.0, 2.0, 0.1), "wood", [0.5, 0.5, 0.5, 1.0]),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .row("material", "stone", stone)
        .row(
            "wall",
            "plain",
            json!({ "thick": 0.3, "height": 3.0, "made_of": path("material", "stone") }),
        )
        .row("floor", "slab", json!({ "made_of": path("material", "stone") }))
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
        .row(
            "building",
            "house",
            json!({
                "door": path("prop", "door"),
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "roof": { "shape": "flat", "material": path("material", "stone") },
                "windows": null,
                "stairs": {
                    "made_of": path("material", "stone"),
                    "rise": 0.2,
                    "going": 0.25,
                    "width": 1.0,
                },
            }),
        )
        .group("pew", pew)
        .group(
            "den",
            json!([{ "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 0.0, "y": 0.0 } }]),
        )
}

#[test]
fn a_saved_group_is_never_laid_inside_itself() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let pew = path("group", "pew");
    let pews = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } }
    ]);
    let game = Game::new()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .hero(support::AREA, 10.0, 10.0)
        .engine_rows()
        .whole()
        .prop("plank", box_footprint(1.0, 1.0))
        .group("pew", pews);
    let mut editor = open(game, &scratch);
    let armed = Armed::File(pew.clone());
    for (bundle, laid) in [(area(), true), (pew.clone(), false)] {
        let placed = |editor: &Editor| nodes::modules(&support::scene(editor, &bundle)).len();
        let before = placed(&editor);
        let gesture = Gesture::click(DrawShape::Spot, Pos::new(1.0, 1.0));
        support::lay(&mut editor, &bundle, &armed, |_| {}, &gesture);
        assert_eq!(
            placed(&editor),
            before + usize::from(laid),
            "a pew is laid in {bundle} only when it doesn't hold itself there"
        );
    }
}

/// A place is picked at its edge alone: the ground inside it stays the ground, for what stands
/// there and for a box drawn over it.
#[test]
fn a_place_is_picked_at_its_edge_and_not_by_the_ground_inside_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let quay = json!([{
        "type": "place",
        "name": "quay",
        "safe": true,
        "outlines": [testkit::box_border([2.0, 2.0, 3.0, 3.0])],
    }]);
    let game = support::game().area(support::AREA, &Map::open(8, 8), quay);
    let mut editor = support::open(game, &scratch);
    let snapshot = support::shown(&mut editor, &area());
    assert_eq!(
        snapshot.hit(Pos::new(3.5, 3.5)),
        None,
        "the ground inside a place picks nothing"
    );
    assert_eq!(
        snapshot.hit(Pos::new(2.2, 3.5)).as_deref(),
        Some("/0"),
        "its edge picks the place"
    );

    let widened = nodes::change_scene(&mut editor, &area(), |scene| {
        nodes::restructure(scene, |tree| {
            tree.append(vec![SceneNode::group(Default::default())])
        });
        Some("Add a folder".to_owned())
    });
    assert!(widened);
    let snapshot = AreaSnapshot::for_bundle(&mut editor, &area()).expect("a scene");
    assert_eq!(
        snapshot.hit(Pos::new(2.2, 3.5)).as_deref(),
        Some("/0"),
        "and still does on the frame something else of the scene changes"
    );
}

/// Inside a building a click picks what is set where it lands: the door in the middle of a wall,
/// though that wall's own handle stands on it, and the room on its floor.
#[test]
fn inside_a_building_a_click_picks_the_door_in_a_wall_and_the_room_on_its_floor() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(town(), &scratch);
    let house = Armed::File(path("building", "house"));
    let stands = Gesture::click(DrawShape::Patch, Pos::new(30.0, 30.0));
    assert!(support::lay(&mut editor, &area(), &house, |_| {}, &stands));
    editor.views.area.ensure_view(&area()).drawing.disarm();
    let laid = nodes::modules(&support::scene(&editor, &area()));
    let (row, building) = laid
        .iter()
        .find_map(|placed| match &placed.module {
            AreaModule::Building(building) => Some((placed.pointer.clone(), building.clone())),
            _ => None,
        })
        .expect("the house");
    let door = (building.storeys[0].openings.first()).expect("a house is laid with its door");
    let door = building.place(door.at.meters());
    let inward = (building.at - door) / door.distance_to(building.at);
    let by_the_door = door + inward * 0.2;

    editor.select_nodes(&area(), vec![row]);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    for events in support::click(panel.at("Go inside")) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let spots = vec![by_the_door, building.at];
    let stage = support::stage_told(&mut frames, &mut editor, &area(), spots, Vec::new());
    let [door, floor] = [0, 1].map(|spot| stage.spots[spot].expect("the house shows on the stage"));
    for (what, at, section) in [
        ("the door in the middle of a wall", door, "Door or window"),
        ("the floor", floor, "Room"),
    ] {
        for events in support::click(at) {
            support::area_frames(&mut frames, &mut editor, &area(), events);
        }
        let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        assert!(
            panel.rect(section).is_some(),
            "a click on {what} shows {section}: {panel:?}"
        );
    }

    let mut click = |editor: &mut Editor, text: &str| {
        let panel = support::area_frames(&mut frames, editor, &area(), Vec::new());
        let at = match text {
            "Add" => panel.following("Open sides", text),
            _ => panel.at(text),
        };
        for events in support::click(at) {
            support::area_frames(&mut frames, editor, &area(), events);
        }
        assert_eq!(support::refused(editor), None, "{text}");
        support::shown(editor, &area());
        support::area_frames(&mut frames, editor, &area(), Vec::new())
    };
    let ground = |editor: &Editor| {
        let laid = nodes::modules(&support::scene(editor, &area()));
        laid.iter().find_map(|placed| match &placed.module {
            AreaModule::Building(building) => Some(building.storeys[0].clone()),
            _ => None,
        })
    };
    click(&mut editor, "Add");
    let panel = click(&mut editor, "A floor of its own");
    let floored = ground(&editor).expect("the house").floors.len();
    assert_eq!(floored, 1, "the room has a floor of its own: {panel:?}");
    click(&mut editor, "Add");
    let panel = click(&mut editor, "Partition wall");
    let walls = ground(&editor).expect("the house").partitions.len();
    assert_eq!(walls, 1, "a wall stands in the room");
    assert!(
        panel.rect("Partition wall").is_some() && panel.rect("Room").is_none(),
        "and is what the panel shows: {panel:?}"
    );
}

/// A script a copy says of its own takes no more of what its group changes there, and the copy's
/// panel says so where it says one.
#[test]
fn a_copy_tells_that_its_script_stands_alone() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let waits = |seconds: u32| {
        chain(
            json!({ "when_used": {} }),
            json!([{ "wait": { "seconds": seconds } }]),
        )
    };
    let wheel = json!({
        "type": "thing",
        "name": "wheel",
        "at": { "x": 0.5, "y": 0.5 },
        "use": {},
        "script": waits(1),
    });
    let copy = |y: f32, own: Value| json!({ "type": "group", "based_on": path("group", "cart"), "at": { "x": 2.0, "y": y }, "own": { "wheel": own } });
    let game = support::game()
        .group("cart", json!([wheel]))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([
                copy(1.0, json!({ "script": waits(2) })),
                copy(3.0, json!({ "turn": 90.0 })),
            ]);
        });
    let mut editor = open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    support::shown(&mut editor, &area());
    let mut window = support::Window::tall();
    for (node, alone) in [("/0", true), ("/1", false)] {
        editor.select_nodes(&area(), vec![node.to_owned()]);
        let at = window.frame(&mut editor, Vec::new()).at("wheel");
        let drawn = window.click_at(&mut editor, at, egui::PointerButton::Primary);
        let told = drawn.any(|text| text == "This script stands alone");
        assert_eq!(told, alone, "{node}: {drawn:?}");
    }
}

/// On an upper storey the stage's ground is the floor worked on: a point of the building shows on
/// that floor, and the pointer there is over that point and no other.
#[test]
fn upstairs_in_a_building_the_pointer_is_over_the_floor_worked_on() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(town(), &scratch);
    let house = Armed::File(path("building", "house"));
    let stands = Gesture::click(DrawShape::Patch, Pos::new(30.0, 30.0));
    assert!(support::lay(&mut editor, &area(), &house, |_| {}, &stands));
    editor.views.area.ensure_view(&area()).drawing.disarm();
    let laid = nodes::modules(&support::scene(&editor, &area()));
    let (row, building) = laid
        .iter()
        .find_map(|placed| match &placed.module {
            AreaModule::Building(building) => Some((placed.pointer.clone(), building.clone())),
            _ => None,
        })
        .expect("the house");
    assert_eq!(building.storeys.len(), 2, "it is laid with an upper storey");

    editor.select_nodes(&area(), vec![row]);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    for events in support::click(panel.at("Go inside")) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let point = building.at + Offset::new(0.5, 0.5);
    let mut told = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::stage_told(&mut frames, editor, &area(), vec![point], events)
    };
    for storey in [Storey::GROUND, Storey(1)] {
        let inside = &mut editor.views.area.view_mut(&view_key(&area())).inside;
        inside.as_mut().expect("the stage is inside").storey = storey;
        let stage = told(&mut editor, Vec::new());
        let shows = stage.spots[0].expect("the point shows on the stage");
        let asked = editor.views.area.viewports.asked().last().expect("asked");
        let area = &asked.picture.area;
        let foot = area.whole(testkit::off()).height_at(point, storey);
        let canvas = AreaCanvas::new(stage.rect, asked.camera, area.clone());
        let on_floor = canvas.point_at(DVec3::new(point.x, foot.0, point.y));
        assert!(
            shows.distance(on_floor) < 2.0,
            "the point shows on the floor of {storey:?}: {shows:?} against {on_floor:?}"
        );
        told(&mut editor, vec![egui::Event::PointerMoved(shows)]);
        let over = told(&mut editor, Vec::new()).pointer;
        let over = over.expect("the pointer is over the floor");
        assert!(
            over.distance_to(point) < 0.1,
            "the pointer is over the point it shows on {storey:?}: {over:?}"
        );
    }
}

/// A card can be in hand before the game holds its thing: a model let go of over the stage, or a
/// prop made a moment ago and put in the world from its page, while the stage still shows the area
/// as it stood before. The card waits for the game that holds its thing and then lays it; it is
/// put down, with the line that says so, only once the game has loaded without its file.
#[test]
fn a_card_in_hand_waits_for_the_game_that_holds_its_thing() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let picked = tempfile::tempdir().expect("picked");
    let game = support::game().default_file("prop", json!({ "shadow": true, "stands": "ground" }));
    let mut editor = support::open(game, &scratch);
    let area = support::area();
    let key = view_key(&area);
    editor.open_row(AreaDef::TABLE, &area);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    support::area_frames(&mut frames, &mut editor, &area, Vec::new());
    let props = |editor: &Editor| -> BTreeSet<String> {
        let reader = editor.reader().expect("a game");
        reader.paths_of::<PropDef>().iter().cloned().collect()
    };
    let brought_in = |editor: &mut Editor, name: &str| -> String {
        let before = props(editor);
        let model = picked.path().join(name);
        let one_box = [(Vec3::ZERO, Vec3::splat(1.0))];
        std::fs::write(&model, boxes_glb(&one_box, "glass", [1.0; 4])).expect("picked");
        import::begin(editor, SheetPlace::Folder(String::new()), vec![model]);
        editor.finish_busy();
        let made = props(editor).difference(&before).next().cloned();
        made.expect("the model came in as a prop")
    };
    let in_hand = |editor: &Editor| editor.views.area.view(&key).drawing.armed().cloned();
    let things = |editor: &Editor| {
        let placed = nodes::modules(&support::scene(editor, &area));
        let things = placed
            .iter()
            .filter(|placed| placed.module.kind() == AreaModuleKind::Thing);
        things.count()
    };
    let mut waits_then_lays = |editor: &mut Editor, prop: &str, at: Pos<Meters>, how: &str| {
        support::area_frames(&mut frames, editor, &area, Vec::new());
        let card = Some(Armed::File(prop.to_owned()));
        assert_eq!(in_hand(editor), card, "{how}: {}", support::told(editor));
        support::settled(editor);
        support::area_frames(&mut frames, editor, &area, Vec::new());
        assert_eq!(in_hand(editor), card, "{how}: {}", support::told(editor));
        let laid = things(editor);
        let click = Gesture::click(DrawShape::Spot, at);
        assert!(
            support::lay_held(editor, &area, &click),
            "{how}: {}",
            support::told(editor)
        );
        assert_eq!(support::refused(editor), None, "{how}");
        assert_eq!(things(editor), laid + 1, "{how}: it stands in the area");
    };

    let lantern = brought_in(&mut editor, "Hand Lantern.glb");
    waits_then_lays(
        &mut editor,
        &lantern,
        Pos::new(4.0, 4.0),
        "a model let go of over the stage",
    );

    editor.open_row(PropDef::TABLE, &lantern);
    let garden = brought_in(&mut editor, "Garden Lantern.glb");
    let mut pages = Frames::new(egui::vec2(1400.0, 900.0));
    let mut page = |editor: &mut Editor, events: Vec<egui::Event>| {
        pages.run(events, |ui| {
            row_form::show_row(editor, ui, PropDef::TABLE, &garden)
        })
    };
    let button = page(&mut editor, Vec::new()).at("Put it in the world");
    for events in support::click(button) {
        page(&mut editor, events);
    }
    waits_then_lays(
        &mut editor,
        &garden,
        Pos::new(2.0, 2.0),
        "a prop put in the world before the game has loaded with it",
    );

    let spare = brought_in(&mut editor, "Spare Lantern.glb");
    support::settled(&mut editor);
    support::delete(&mut editor, vec![spare]);
    support::settled(&mut editor);
    support::shown(&mut editor, &area);
    support::area_frames(&mut frames, &mut editor, &area, Vec::new());
    assert_eq!(in_hand(&editor), None, "a card whose file is gone");
    let told = support::told(&editor);
    assert!(
        told.ends_with("no longer loads, so its card is put down"),
        "{told}"
    );
}

/// A gesture that leaves the game with a flaw is laid, as one step, and its flaw is to look at as
/// soon as the gesture's own load ends.
#[test]
fn a_gesture_that_brings_a_flaw_is_laid_and_its_flaw_is_warned_of_at_once() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let stood = json!([
        {
            "type": "place",
            "name": "haven",
            "safe": true,
            "outlines": [testkit::box_border([8.0, 8.0, 16.0, 16.0])],
        },
        { "type": "thing", "prop": path("prop", "stall"), "at": { "x": 4.0, "y": 24.0 } },
    ]);
    let lane = json!({
        "width": 2.0,
        "terrain": path("terrain", TURF),
        "steepest": 8.0,
        "shoulder": 1.0,
    });
    let game = support::game()
        .area(support::AREA, &Map::open(32, 32), stood)
        .npc("wolf", 20.0, json!({}))
        .prop("stall", box_footprint(4.0, 2.0))
        .row("way", "lane", lane);
    let mut editor = support::open(game, &scratch);
    let wolf = Armed::File(path("npc", "wolf"));
    let lane = Armed::File(path("way", "lane"));
    let boxed = Gesture::drag(DrawShape::Patch, Pos::new(12.0, 12.0), Pos::new(16.0, 16.0));
    let through = Gesture::drag(DrawShape::Line, Pos::new(4.0, 20.0), Pos::new(4.0, 28.0));
    let laid = |editor: &Editor| support::scene(editor, &area()).len();
    let flaws = |editor: &mut Editor| -> Vec<&'static str> {
        let found = &support::settled(editor).flaws;
        found.iter().map(|flaw| flaw.problem.rule).collect()
    };
    let looked_at = |editor: &mut Editor| -> Vec<String> {
        let found = editor::findings::warnings(editor);
        found.into_iter().map(|found| found.thing).collect()
    };
    let stood = laid(&editor);

    for (what, card, gesture, rule) in [
        (
            "wolves boxed on safe ground",
            &wolf,
            boxed,
            "no ground to spawn on",
        ),
        (
            "a way through a stall with no room past it",
            &lane,
            through,
            "a way something closes",
        ),
    ] {
        assert!(
            support::lay(&mut editor, &area(), card, |_| {}, &gesture),
            "{what} is laid: {}",
            support::told(&editor)
        );
        assert_eq!(support::refused(&mut editor), None, "{what}");
        assert_eq!(laid(&editor), stood + 1, "{what} stays");
        assert!(
            flaws(&mut editor).contains(&rule),
            "{what}: its flaw is found by the gesture's own load"
        );
        assert!(
            looked_at(&mut editor).contains(&area()),
            "{what} is to look at"
        );
        editor.undo();
        assert_eq!(laid(&editor), stood, "{what} is one step");
        assert!(
            !flaws(&mut editor).contains(&rule),
            "{what} undone, its flaw is gone"
        );
        assert!(
            !looked_at(&mut editor).contains(&area()),
            "{what} undone, the area is no longer to look at"
        );
    }
}

/// A warp is told of as one players can't see until something by it marks it, at both its ends,
/// and a mark that covers the ground it is entered by is a flaw to look at as soon as it is laid.
#[test]
fn a_warp_is_warned_of_while_nothing_marks_it_or_its_mark_covers_its_ground() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = town()
        .prop("arch", json!([]))
        .prop("boulder", box_footprint(2.6, 1.6));
    let mut editor = support::open(game, &scratch);
    let warp = Armed::Ready(ReadyCard::Warp);
    let cellar = path("area", "cellar");
    let click = Gesture::click(DrawShape::Spot, Pos::new(32.0, 32.0));
    for (mark, unseen, covered) in [
        (None, true, false),
        (Some("arch"), false, false),
        (Some("boulder"), false, true),
    ] {
        let set = |set: &mut draw::CardSet| {
            set.warp.leads_to = Some(LeadsTo::NewArea("Cellar".to_owned()));
            set.warp.marked_by = mark.map(|mark| path("prop", mark));
        };
        assert!(
            support::lay(&mut editor, &area(), &warp, set, &click),
            "{mark:?}: {}",
            support::told(&editor)
        );
        assert_eq!(support::refused(&mut editor), None, "{mark:?} is laid");
        let project = support::settled(&mut editor);
        let ends_unseen = (project.hints.iter())
            .filter(|hint| hint.problem.to_string().contains("can't see"))
            .count();
        assert_eq!(ends_unseen, if unseen { 2 } else { 0 }, "{mark:?}");
        let found_covered =
            (project.flaws.iter()).any(|flaw| flaw.problem.rule == "warp object has no ground");
        assert_eq!(found_covered, covered, "{mark:?}: {:?}", project.flaws);
        let looked_at: Vec<String> = (editor::findings::warnings(&mut editor).into_iter())
            .map(|found| found.thing)
            .collect();
        for end in [area(), cellar.clone()] {
            assert_eq!(
                looked_at.contains(&end),
                unseen || covered,
                "{mark:?}: {end} among {looked_at:?}"
            );
        }
        editor.undo();
        support::settled(&mut editor);
    }
}

/// What a card lays goes to the end of the group *Goes into* names, else to the end of the area:
/// the order of what stands there is kept, and a new copy takes its group's name numbered past
/// its siblings.
#[test]
fn what_is_laid_goes_to_the_end_of_the_group_the_card_names_or_of_the_area() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let snapshot = support::shown(&mut editor, &area());
    assert_eq!(
        snapshot.module_bounds("/0/children/1"),
        Some(Rect::new(Pos::new(2.0, 4.0), Size::new(2.0, 1.0))),
        "a copy covers on the map what it brings"
    );
    assert_eq!(
        snapshot.hit(Pos::new(3.5, 4.5)).as_deref(),
        Some("/0/children/1")
    );

    let pew = Armed::File(path("group", "pew"));
    let pews = GoesInto::Group(snapshot.held("/0"));
    let into_pews = |set: &mut draw::CardSet| set.goes_into = Some(pews.clone());
    let held = support::scene(&editor, &area())[0].children().len();
    for at in [Pos::new(5.0, 1.0), Pos::new(5.0, 6.0)] {
        let click = Gesture::click(DrawShape::Spot, at);
        assert!(support::lay(&mut editor, &area(), &pew, into_pews, &click));
    }
    let scene = support::scene(&editor, &area());
    let name = |pointer: &str| nodes::node(&scene, pointer).and_then(SceneNode::name);
    assert_eq!(scene.len(), 1, "nothing is laid beside the group");
    assert_eq!(scene[0].children().len(), held + 2);
    assert_eq!(
        (
            name(&format!("/0/children/{held}")),
            name(&format!("/0/children/{}", held + 1))
        ),
        (Some("Pew (2)"), Some("Pew (3)")),
        "each goes last in the group, named past its siblings"
    );
    assert!(
        editor.selection.parts.is_empty(),
        "nothing is selected after laying"
    );

    let click = Gesture::click(DrawShape::Spot, Pos::new(5.0, 3.0));
    assert!(support::lay(&mut editor, &area(), &pew, |_| {}, &click));
    let scene = support::scene(&editor, &area());
    assert_eq!(
        scene.len(),
        2,
        "without a group named, the area takes it, last"
    );
    assert!(!nodes::is_group(&scene[1]));

    let nothing = GoesInto::Group(support::shown(&mut editor, &area()).held("/7"));
    let gone = |set: &mut draw::CardSet| set.goes_into = Some(nothing);
    let click = Gesture::click(DrawShape::Spot, Pos::new(2.0, 6.0));
    assert!(support::lay(&mut editor, &area(), &pew, gone, &click));
    assert_eq!(
        support::scene(&editor, &area()).len(),
        3,
        "a group that is gone leaves what is laid to the area"
    );
}

/// The stage follows the files, not the load that checks them: a group just saved is laid while the
/// game still loads, and its copy is found on the stage by all it brings.
#[test]
fn a_group_just_saved_is_laid_and_picked_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let snapshot = support::shown(&mut editor, &area());
    save_for_reuse(&mut editor, &snapshot, "Pews").expect("the pews are saved");
    let loading = |editor: &Editor| editor.project.as_ref().is_some_and(Project::loading);

    let snapshot = support::shown(&mut editor, &area());
    let card = Armed::File(path("group", "pews"));
    let CardInHand::Lays(kind) = CardInHand::of(&editor, &card, &snapshot) else {
        panic!("its card is taken in hand at once");
    };
    let click = Gesture::click(DrawShape::Spot, Pos::new(6.0, 5.0));
    editor
        .views
        .area
        .ensure_view(&area())
        .drawing
        .arm(card.clone());
    assert!(
        support::lay_on(&mut editor, &snapshot, &card, &kind, &click),
        "{}",
        support::told(&editor)
    );
    let snapshot = support::shown(&mut editor, &area());
    assert!(loading(&editor), "the game has yet to load with either");
    let copy = format!("/{}", support::scene(&editor, &area()).len() - 1);
    let covers = snapshot
        .module_bounds(&copy)
        .expect("the copy lies on the map");
    assert!(
        covers.size.width > 1.5 && covers.size.height > 1.5,
        "it covers what it brings: {covers:?}"
    );
    let corner = covers.min() + Offset::new(0.25, 0.25);
    assert_eq!(snapshot.hit(corner), Some(copy), "and is picked by it");
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn saving_a_group_for_reuse_leaves_one_copy_and_the_area_as_it_was() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let before = shown(support::content(&mut editor));

    editor.select_nodes(&area(), vec!["/0".to_owned()]);
    let snapshot = support::shown(&mut editor, &area());
    save_for_reuse(&mut editor, &snapshot, "Pews").expect("the pews are saved");

    let made = path("group", "pews");
    let scene = support::scene(&editor, &area());
    let reader = editor.reader().expect("a reader");
    let copy = nodes::copy_of(&scene[0]).expect("a copy");
    assert_eq!(copy.name.as_deref(), Some("Pews"));
    assert_eq!(reader.path_of(copy.based_on), Some(made.as_str()));
    assert_eq!(editor.selection.parts, ["/0"]);
    let content = support::content(&mut editor);
    let saved = content
        .by_path::<GroupDef>(&made)
        .expect("the saved group loads");
    let kinds: Vec<&str> = nodes::modules(&saved.get(content).children)
        .iter()
        .map(|module| module.module.kind().tag())
        .collect();
    assert_eq!(kinds, ["group", "group"]);
    assert_eq!(shown(content), before);

    editor.undo();
    let content = support::content(&mut editor);
    assert!(content.by_path::<GroupDef>(&made).is_none());
    assert!(nodes::is_group(&support::scene(&editor, &area())[0]));
}

#[test]
fn a_copy_made_to_stand_alone_is_a_group_of_what_it_brought_and_the_area_as_it_was() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = open(chapel(), &scratch);
    let before = shown(support::content(&mut editor));

    let snapshot = support::shown(&mut editor, &area());
    run_action(
        &mut editor,
        &snapshot,
        AreaAction::Unpack("/0/children/1".to_owned()),
    );

    let scene = support::scene(&editor, &area());
    let unpacked = nodes::node(&scene, "/0/children/1").expect("the group");
    assert!(nodes::is_group(unpacked));
    assert_eq!(unpacked.name(), Some("pew (1)"));
    let unpacked: Vec<Option<&AreaModule>> = unpacked
        .children()
        .iter()
        .map(SceneNode::as_module)
        .collect();
    assert!(matches!(
        unpacked[..],
        [Some(AreaModule::Thing(_)), Some(AreaModule::Thing(_))]
    ));
    assert_eq!(shown(support::content(&mut editor)), before);
}

/// What a copy says of its own put into its group is had by every copy but one that says something
/// else there itself, and a thing renamed in the group keeps what each copy says of it.
#[test]
fn a_change_for_every_copy_leaves_what_another_says_and_a_new_name_is_followed() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let copy = |y: f32, own: Value| json!({ "type": "group", "based_on": path("group", "cart"), "at": { "x": 2.0, "y": y }, "own": own });
    let wheel = json!({ "type": "thing", "name": "wheel", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } });
    let cart_in_a_train = json!({ "type": "group", "name": "first", "based_on": path("group", "cart"), "at": { "x": 1.0, "y": 1.0 } });
    let train = json!({ "type": "group", "based_on": path("group", "train"), "at": { "x": 2.0, "y": 2.0 }, "own": { "first": { "own": { "wheel": { "turn": 45.0 } } } } });
    let game = support::game()
        .group("train", json!([cart_in_a_train]))
        .area("yard", &Map::open(8, 8), json!([train]))
        .prop("plank", box_footprint(1.0, 1.0))
        .group("cart", json!([wheel]))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([
                copy(1.0, json!({ "wheel": { "turn": 30.0 } })),
                copy(3.0, json!({ "wheel": { "turn": 90.0 } })),
                copy(5.0, json!({})),
            ]);
        });
    let mut editor = open(game, &scratch);
    let turned = |editor: &mut Editor| {
        let content = support::content(editor);
        let id = content.by_path::<AreaDef>(&area()).expect("the area");
        let loaded = area::load(content, id);
        let mut turned: Vec<(f64, f32)> = loaded
            .props_within(loaded.size.bounds())
            .iter()
            .map(|prop| (prop.at.y, prop.yaw.0))
            .collect();
        turned.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        turned
    };

    let snapshot = support::shown(&mut editor, &area());
    let every = AreaAction::ChangeForEveryCopy("/0".to_owned());
    run_action(&mut editor, &snapshot, every);
    let changed = [(1.5, 30.0), (3.5, 90.0), (5.5, 30.0)];
    assert_eq!(turned(&mut editor), changed);
    let scene = support::scene(&editor, &area());
    assert!(
        nodes::copy_of(&scene[0]).expect("a copy").own.is_empty(),
        "it follows the group from there"
    );

    let cart = path("group", "cart");
    assert!(nodes::change_scene(&mut editor, &cart, |scene| {
        scene.rename("/0", Some("hub".to_owned()))?;
        Some("Rename".to_owned())
    }));
    assert_eq!(turned(&mut editor), changed, "under the new name");
    let scene = support::scene(&editor, &area());
    let says = &nodes::copy_of(&scene[1]).expect("a copy").own;
    assert_eq!(says.keys().collect::<Vec<_>>(), ["hub"]);
    let yard = support::scene(&editor, &path("area", "yard"));
    let Some(Said::Differs(first)) = nodes::copy_of(&yard[0]).expect("a copy").own.get("first")
    else {
        panic!("the copy says something of the cart in its train");
    };
    let first = OwnOfCopy::read(first).ok().expect("what it says reads");
    assert_eq!(
        first.own.keys().collect::<Vec<_>>(),
        ["hub"],
        "in a copy within a copy too"
    );
}

/// A chapel: a group of two pews, copies of a saved group of two planks side by side.
fn chapel() -> Game {
    let pew = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 0.5, "y": 0.5 } },
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 1.5, "y": 0.5 } }
    ]);
    support::game()
        .prop("plank", box_footprint(1.0, 1.0))
        .group("pew", pew)
        .edit_scene(support::AREA, |scene| {
            let pews = json!({ "type": "group", "name": "Pews", "children": [
                { "type": "group", "name": "pew", "based_on": path("group", "pew"), "at": { "x": 2.0, "y": 2.0 } },
                { "type": "group", "name": "pew (1)", "based_on": path("group", "pew"), "at": { "x": 2.0, "y": 4.0 } }
            ] });
            scene.as_array_mut().expect("a scene").push(pews);
        })
}

/// What an area shows of its props, wherever in its scene each piece comes from.
fn shown(content: &Content) -> Vec<String> {
    let id = content.by_path::<AreaDef>(&area()).expect("the area");
    let area = area::load(content, id);
    let mut shown: Vec<String> = area
        .props_within(area.size.bounds())
        .iter()
        .map(|prop| {
            format!(
                "{} at {:?} turned {:?}",
                prop.prop.path(content),
                prop.at,
                prop.yaw
            )
        })
        .collect();
    shown.sort();
    shown
}

fn open(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(game, scratch);
    editor.select(RowSelection::row(AreaDef::TABLE, &area()));
    editor
}

/// The house of [`town`] at the middle of its ground, on the storeys `storeys`, below `others`.
fn housed(storeys: Value, others: Value) -> Game {
    let house = json!({
        "type": "building",
        "name": "Mill",
        "building": path("building", "house"),
        "at": { "x": 30.0, "y": 30.0 },
        "storeys": storeys,
    });
    town().edit_scene(support::AREA, |scene| {
        *scene = others;
        scene.as_array_mut().expect("a scene").push(house);
    })
}

/// The house of a scene, with where it is written.
fn house_of(editor: &Editor) -> Option<(String, build::Building)> {
    let laid = nodes::modules(&support::scene(editor, &area()));
    laid.into_iter().find_map(|placed| match placed.module {
        AreaModule::Building(building) => Some((placed.pointer, building)),
        _ => None,
    })
}

/// Goes inside the only house of the scene, on its lowest storey, with `card` in hand.
fn inside_with(editor: &mut Editor, card: Option<&Armed>) {
    let (house, _) = house_of(editor).expect("the house");
    let building = support::shown(editor, &area()).held(&house);
    let view = editor.views.area.ensure_view(&area());
    view.inside = Some(Inside {
        building,
        storey: Storey::GROUND,
        picked: None,
    });
    if let Some(card) = card {
        view.drawing.arm(card.clone());
    }
}

/// What is picked inside a house is what the delete key takes, and a second press never goes on
/// to the house around it.
#[test]
fn delete_inside_a_house_takes_the_part_picked_and_never_the_house() {
    let storeys = json!([{
        "rooms": [
            [[-8, -6], [0, -6], [0, 6], [-8, 6]],
            [[0, -6], [8, -6], [8, 6], [0, 6]],
        ],
        "openings": [{ "at": [-4, 6] }],
        "partitions": [{ "from": [2, 0], "to": [6, 0] }],
    }]);
    let held = |editor: &Editor| {
        let (_, house) = house_of(editor).expect("the house stands");
        let ground = &house.storeys[0];
        let counts = [&ground.rooms.len(), &ground.openings.len()].map(|count| *count);
        (counts, ground.partitions.len())
    };
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(housed(storeys, json!([])), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    for (picked, at, left) in [
        ("the door", Pos::new(28.0, 33.0), ([2, 0], 1)),
        ("the inner wall", Pos::new(32.0, 30.0), ([2, 1], 0)),
        ("the room with the door", Pos::new(28.0, 30.0), ([1, 0], 1)),
    ] {
        inside_with(&mut editor, None);
        let mut told = |editor: &mut Editor, events: Vec<egui::Event>| {
            support::stage_told(&mut frames, editor, &area(), vec![at], events)
        };
        let shows = told(&mut editor, Vec::new()).spots[0].expect("it shows");
        for events in support::click(shows) {
            told(&mut editor, events);
        }
        for press in 1..=2 {
            let delete = support::key(egui::Key::Delete, egui::Modifiers::NONE);
            told(&mut editor, delete);
            assert_eq!(support::refused(&mut editor), None, "{picked}");
            assert_eq!(held(&editor), left, "{picked}, pressed {press} times");
        }
        editor.undo();
        support::shown(&mut editor, &area());
        assert_eq!(held(&editor), ([2, 1], 1), "{picked} is one step to undo");
    }
}

/// Ctrl takes a stretch out of an inner wall as it does out of a fence, and what is left of the
/// wall stands either side.
#[test]
fn a_stretch_is_taken_out_of_an_inner_wall() {
    let storeys = json!([{
        "rooms": [[[-8, -6], [8, -6], [8, 6], [-8, 6]]],
        "partitions": [{ "from": [-6, 0], "to": [6, 0] }],
    }]);
    let wall = Armed::File(path("wall", "plain"));
    let on_it = |x: f64| Pos::new(x, 30.0);
    for (gesture, left) in [
        (
            Gesture::drag(DrawShape::Line, on_it(29.5), on_it(30.5)),
            vec![(-6, -3), (3, 6)],
        ),
        (Gesture::click(DrawShape::Line, on_it(33.0)), vec![(-6, 4)]),
        (
            Gesture::drag(DrawShape::Line, on_it(27.0), on_it(33.0)),
            Vec::new(),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = support::open(housed(storeys.clone(), json!([])), &scratch);
        inside_with(&mut editor, Some(&wall));
        assert!(support::lay_held(
            &mut editor,
            &area(),
            &gesture.taking_away()
        ));
        assert_eq!(support::refused(&mut editor), None);
        let (_, house) = house_of(&editor).expect("the house");
        let stands: Vec<(i32, i32)> = (house.storeys[0].partitions.iter())
            .map(|wall| (wall.from.0, wall.to.0))
            .collect();
        assert_eq!(stands, left);
    }
}

/// A house gives up its top storey with what stands on it, and the step says how much that is.
#[test]
fn a_storey_taken_off_a_house_goes_with_what_stands_on_it() {
    let rooms = json!([{ "rooms": [[[-8, -6], [8, -6], [8, 6], [-8, 6]]] }, {}]);
    let barrel = |x: f64, storey: u8| {
        json!({
            "type": "thing", "prop": path("prop", "barrel"),
            "at": { "x": x, "y": 30.5 }, "storey": storey,
        })
    };
    let barrels = json!([
        barrel(28.5, 1),
        barrel(31.5, 1),
        barrel(28.5, 0),
        barrel(45.5, 0),
        { "type": "group", "based_on": path("group", "shelf"), "at": { "x": 30.0, "y": 28.0 } },
        { "type": "group", "based_on": path("group", "pew"), "at": { "x": 30.0, "y": 28.0 } },
    ]);
    let upstairs = json!([{
        "type": "thing", "prop": path("prop", "barrel"),
        "at": { "x": 0.5, "y": 0.5 }, "storey": 1,
    }]);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let game = housed(rooms, barrels).group("shelf", upstairs);
    let mut editor = support::open(game, &scratch);
    let copies = |editor: &Editor| {
        let laid = nodes::modules(&support::scene(editor, &area()));
        let copy = |placed: &&nodes::SceneModule| matches!(placed.module, AreaModule::Group(_));
        laid.iter().filter(copy).count()
    };
    let standing = |editor: &Editor| -> (usize, Vec<u8>) {
        let laid = nodes::modules(&support::scene(editor, &area()));
        let things = laid.iter().filter_map(|placed| match &placed.module {
            AreaModule::Thing(thing) => Some(thing.storey.0),
            _ => None,
        });
        let (_, house) = house_of(editor).expect("the house");
        (house.storeys.len(), things.collect())
    };
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let mut told = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::stage_told(
            &mut frames,
            editor,
            &area(),
            vec![Pos::new(50.0, 50.0)],
            events,
        )
    };
    let clear = told(&mut editor, Vec::new()).spots[0].expect("the ground shows");
    told(&mut editor, vec![egui::Event::PointerMoved(clear)]);
    let (row, _) = house_of(&editor).expect("the house");
    editor.select_nodes(&area(), vec![row]);
    let less = support::key(egui::Key::Minus, egui::Modifiers::NONE);
    told(&mut editor, less);
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(standing(&editor), (1, vec![0, 0]));
    assert_eq!(copies(&editor), 1, "the copy that stands upstairs goes too");
    let history = &editor.project.as_ref().expect("a project").history;
    let step = history.steps().last().expect("a step").words.clone();
    let with = "the top storey taken off, with the 3 things on it";
    assert!(step.ends_with(with), "{step}");
    let (row, _) = house_of(&editor).expect("the house");
    assert_eq!(editor.selection.parts, [row], "the house stays selected");
    editor.undo();
    support::shown(&mut editor, &area());
    assert_eq!(standing(&editor), (2, vec![1, 1, 0, 0]), "all in one step");
    assert_eq!(copies(&editor), 2);
}

/// Steps begin on the storey the button went down on, and end on the one gone on to while it was
/// held.
#[test]
fn a_ladder_leads_from_the_storey_it_was_pressed_on_to_the_one_it_was_let_go_on() {
    let rooms = json!([{ "rooms": [[[-20, -20], [20, -20], [20, 20], [-20, 20]]] }, {}]);
    let game = housed(rooms, json!([]))
        .plays("hero", json!({ "climb": "attack" }))
        .prop("rung", json!([]))
        .row(
            "way",
            "ladder",
            json!({
                "width": 0.6,
                "terrain": null,
                "steepest": 8.0,
                "shoulder": 1.0,
                "steps": {
                    "made_of": path("prop", "rung"),
                    "apart": 1.0,
                    "climbed": { "move": "climb", "pace": 0.5 },
                },
            }),
        );
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    inside_with(&mut editor, Some(&Armed::File(path("way", "ladder"))));
    let (foot, top) = (Pos::new(28.0, 24.0), Pos::new(34.0, 24.0));
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let mut told = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::stage_told(&mut frames, editor, &area(), vec![foot, top], events)
    };
    let shows = told(&mut editor, Vec::new()).spots[0].expect("the foot shows");
    let [over, press, _] = support::click(shows);
    told(&mut editor, over);
    told(&mut editor, press);
    let up = support::key(egui::Key::PageUp, egui::Modifiers::NONE);
    told(&mut editor, up);
    let upstairs = told(&mut editor, Vec::new()).spots[1].expect("the top shows");
    let [there, _, release] = support::click(upstairs);
    told(&mut editor, there);
    told(&mut editor, release);
    assert_eq!(support::refused(&mut editor), None);
    let laid = nodes::modules(&support::scene(&editor, &area()));
    let ladder = laid.iter().find_map(|placed| match &placed.module {
        AreaModule::Way(way) => Some((way.points.clone(), way.storeys)),
        _ => None,
    });
    let (points, storeys) = ladder.expect("the ladder is laid");
    assert_eq!(storeys, [Storey::GROUND, Storey(1)]);
    assert_eq!(points, [foot, top]);
}

/// A prop that a fence or a scatter stands is picked by a click on it, and the fence or the scatter by
/// one on its line clear of them. The panel of the fence puts back one left out.
#[test]
fn a_prop_of_a_fence_or_a_scatter_is_left_out_and_put_back() {
    let fence = json!({
        "type": "wall",
        "wall": path("wall", "fence"),
        "points": [{ "x": 20.0, "y": 20.0 }, { "x": 30.0, "y": 20.0 }],
    });
    let corners = [(20.0, 19.5), (30.0, 19.5), (30.0, 20.5), (20.0, 20.5)];
    let outline: Vec<Value> = (corners.iter())
        .map(|(x, y)| json!({ "x": x, "y": y }))
        .collect();
    let scatter = json!({
        "type": "place",
        "outlines": [outline],
        "scatter": { "props": [path("prop", "rail")], "per_square_meter": 1.0, "size": [1.0, 1.0] },
    });
    for (kind, written) in [("fence", fence), ("scatter", scatter)] {
        let game = town()
            .prop("rail", json!([]))
            .row(
                "wall",
                "fence",
                json!({ "made_of": path("prop", "rail"), "apart": 2.0, "height": 1.0, "thick": 0.1 }),
            )
            .edit_scene(support::AREA, |scene| *scene = json!([written]));
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = support::open(game, &scratch);
        let stands = support::shown(&mut editor, &area());
        let standing = |shown: &AreaSnapshot| -> Vec<Pos<Meters>> {
            let around = Rect::new(Pos::new(18.0, 14.0), Size::new(14.0, 12.0));
            (automatic::worked_within(shown, around).iter())
                .map(|worked| worked.laid.middle())
                .collect()
        };
        let mut props = standing(&stands);
        props.sort_by(|a, b| a.x.total_cmp(&b.x));
        let count = props.len();
        assert!(count > 1, "{kind}: {props:?}");
        let gap = (props.windows(2))
            .max_by(|a, b| a[0].distance_to(a[1]).total_cmp(&b[0].distance_to(b[1])))
            .map(|two| two[0].lerp(two[1], 0.5))
            .expect("two props");
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let around = Rect::new(Pos::new(18.0, 14.0), Size::new(14.0, 12.0));
        let view = editor.views.area.view_mut(&view_key(&area()));
        view.camera.frame(around);
        let mut click = |editor: &mut Editor, at: Pos<Meters>, then: Vec<egui::Event>| {
            let stage = support::stage_told(&mut frames, editor, &area(), vec![at], Vec::new());
            for events in support::click(stage.spots[0].expect("it shows")) {
                support::stage_told(&mut frames, editor, &area(), Vec::new(), events);
            }
            support::stage_told(&mut frames, editor, &area(), Vec::new(), then);
            support::shown(editor, &area());
            support::area_frames(&mut frames, editor, &area(), Vec::new())
        };
        click(&mut editor, gap, Vec::new());
        assert_eq!(editor.selection.parts, ["/0"], "{kind}: clear of its props");
        let delete = support::key(egui::Key::Delete, egui::Modifiers::NONE);
        let panel = click(&mut editor, props[1], delete);
        let laid = nodes::modules(&support::scene(&editor, &area()));
        let left_out = match laid.first().map(|placed| placed.module.clone()) {
            Some(AreaModule::Wall(fence)) => fence.left_out.len(),
            Some(AreaModule::Place(place)) => place.left_out.len(),
            _ => panic!("the {kind} stands"),
        };
        assert_eq!(left_out, 1, "{kind}");
        assert!(
            kind == "scatter" || panel.any(|text| text == "1 left out · Put back"),
            "{kind}: {panel:?}"
        );
        support::settled(&mut editor);
        let worked = support::shown(&mut editor, &area());
        let left = standing(&worked).len();
        assert_eq!(left, count - 1, "{kind}: one is gone from the stage");
    }
}

/// What a scatter strews is made things of its own before the picture has caught up with what was done
/// to the scene last: those it strews, though the picture has another where it lies now.
#[test]
fn a_scatter_is_made_the_things_it_strews_while_the_picture_catches_up() {
    let corners = [(20.0, 20.0), (30.0, 20.0), (30.0, 30.0), (20.0, 30.0)];
    let outline: Vec<Value> = (corners.iter())
        .map(|(x, y)| json!({ "x": x, "y": y }))
        .collect();
    let strewn = |prop: &str| {
        json!({
            "type": "place",
            "outlines": [outline],
            "scatter": { "props": [path("prop", prop)], "per_square_meter": 0.2 },
        })
    };
    let game = town()
        .prop("rail", box_footprint(0.5, 0.5))
        .edit_scene(support::AREA, |scene| {
            *scene = json!([strewn("barrel"), strewn("rail")]);
        });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    support::shown(&mut editor, &area());
    let removed = nodes::change_scene(&mut editor, &area(), |scene| {
        nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
        Some("barrels taken away".to_owned())
    });
    assert!(removed, "{}", support::told(&editor));
    let shown = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area shows");
    run_action(
        &mut editor,
        &shown,
        AreaAction::MakeSeparate("/0".to_owned()),
    );
    let project = support::settled(&mut editor);
    let content = project.content.clone().expect("it loads");
    let laid = nodes::modules(&support::scene(&editor, &area()));
    let props: BTreeSet<&str> = (laid.iter())
        .filter_map(|laid| match &laid.module {
            AreaModule::Thing(thing) => Some(thing.prop?.path(&content)),
            _ => None,
        })
        .collect();
    assert_eq!(props, BTreeSet::from([path("prop", "rail").as_str()]));
    assert_eq!(
        editor.selection.parts,
        ["/0"],
        "the group of them is selected"
    );
}

/// The stage stays inside its house and on the room picked there, whatever else of the scene goes,
/// comes back or goes again.
#[test]
fn the_stage_stays_inside_its_house_as_the_scene_around_it_changes() {
    let house = |name: &str, x: f64| {
        json!({
            "type": "building",
            "name": name,
            "building": path("building", "house"),
            "at": { "x": x, "y": 30.0 },
            "storeys": [{ "rooms": [[[-8, -6], [8, -6], [8, 6], [-8, 6]]] }],
        })
    };
    let barrel = json!({
        "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 50.5, "y": 50.5 },
    });
    let game = town().edit_scene(support::AREA, |scene| {
        *scene = json!([barrel, house("Mill", 12.0), house("Barn", 44.0)]);
    });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    editor.select_nodes(&area(), vec!["/1".to_owned()]);
    let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    for events in support::click(panel.at("Go inside")) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let floor = vec![Pos::new(12.0, 30.0)];
    let stage = support::stage_told(&mut frames, &mut editor, &area(), floor, Vec::new());
    for events in support::click(stage.spots[0].expect("the floor shows")) {
        support::area_frames(&mut frames, &mut editor, &area(), events);
    }
    let taken_away: fn(&mut Editor) = |editor| {
        let removed = nodes::change_scene(editor, &area(), |scene| {
            nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
            Some("barrel taken away".to_owned())
        });
        assert!(removed, "the barrel goes");
    };
    let acts = ["the barrel taken away", "it comes back", "it goes again"];
    let make: [fn(&mut Editor); 3] = [taken_away, Editor::undo, Editor::redo];
    for (act, make) in acts.into_iter().zip(make) {
        make(&mut editor);
        for caught_up in [false, true] {
            if caught_up {
                support::shown(&mut editor, &area());
            }
            let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
            assert!(
                drawn.any(|text| text.starts_with("Inside: Mill")),
                "{act}: {drawn:?}"
            );
            let view = editor.views.area.view(&view_key(&area()));
            let picked = view.picked_inside();
            assert!(
                matches!(picked, Some(PickedInside::Room(room)) if room.place() == 0),
                "{act}: the room stays picked, {picked:?}"
            );
        }
    }
}

/// Leaving out a post of a fence picked on the stage changes that fence alone, whatever became of the
/// scene since it was picked.
#[test]
fn a_post_picked_is_left_out_of_its_own_fence_alone() {
    let fence = |y: f64| {
        json!({
            "type": "wall",
            "wall": path("wall", "fence"),
            "points": [{ "x": 20.0, "y": y }, { "x": 30.0, "y": y }],
        })
    };
    let barrel = json!({
        "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 50.5, "y": 50.5 },
    });
    let fences = [fence(20.0), fence(40.0)];
    let [picked, other] = fences.clone();
    let before = json!([barrel, picked, other]);
    let left_out = |editor: &Editor| -> Vec<usize> {
        let laid = nodes::modules(&support::scene(editor, &area()));
        let fences = laid.iter().filter_map(|placed| match &placed.module {
            AreaModule::Wall(fence) => Some(fence.left_out.len()),
            _ => None,
        });
        fences.collect()
    };
    for (change, picks_first, expected) in [
        ("the barrel's deletion taken back", false, vec![1, 0]),
        ("the barrel gone by another program", true, vec![1, 0]),
    ] {
        let game = town()
            .prop("rail", json!([]))
            .row(
                "wall",
                "fence",
                json!({ "made_of": path("prop", "rail"), "apart": 2.0, "height": 1.0, "thick": 0.1 }),
            )
            .edit_scene(support::AREA, |scene| *scene = before.clone());
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let mut editor = support::open(game, &scratch);
        if !picks_first {
            nodes::change_scene(&mut editor, &area(), |scene| {
                nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
                Some("barrel taken away".to_owned())
            });
        }
        let shown = support::shown(&mut editor, &area());
        let around = Rect::new(Pos::new(18.0, 14.0), Size::new(14.0, 12.0));
        let post = automatic::worked_within(&shown, around)
            .into_iter()
            .nth(1)
            .expect("the fence has posts");
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        editor
            .views
            .area
            .view_mut(&view_key(&area()))
            .camera
            .frame(around);
        let at = vec![post.laid.middle()];
        let stage = support::stage_told(&mut frames, &mut editor, &area(), at, Vec::new());
        for events in support::click(stage.spots[0].expect("the post shows")) {
            support::stage_told(&mut frames, &mut editor, &area(), Vec::new(), events);
        }
        let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        assert!(panel.rect("Leave it out").is_some(), "{change}: {panel:?}");

        if picks_first {
            written_outside(&mut editor, &json!(fences));
        } else {
            editor.undo();
        }
        support::shown(&mut editor, &area());
        let panel = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        if let Some(leave) = panel.rect("Leave it out") {
            for events in support::click(leave.center()) {
                support::area_frames(&mut frames, &mut editor, &area(), events);
            }
        }
        assert_eq!(left_out(&editor), expected, "{change}: {panel:?}");
    }
}

/// What a card in hand was set to lay in goes on being that group and that place, whatever changes the
/// scene before the next one is laid.
#[test]
fn a_card_lays_in_the_group_and_adds_to_the_place_it_was_set_to_as_the_scene_changes() {
    let group = |name: &str| json!({ "type": "group", "name": name, "children": [] });
    let place = |name: &str, x: f64| {
        let corners = [(x, 40.0), (x + 4.0, 40.0), (x + 4.0, 44.0), (x, 44.0)];
        json!({
            "type": "place", "name": name, "safe": true,
            "outlines": [corners.map(|(x, y)| json!({ "x": x, "y": y }))],
        })
    };
    let barrel = json!({
        "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 50.5, "y": 50.5 },
    });
    let scene = json!([
        barrel,
        group("Market"),
        group("Harbour"),
        place("quay", 10.0),
        place("pier", 30.0),
    ]);
    let holds = |editor: &Editor| -> Vec<(String, usize)> {
        let scene = support::scene(editor, &area());
        let held = scene.iter().filter_map(|node| {
            let holds = match node {
                SceneNode::Group(group) => group.children.len(),
                SceneNode::Module(module) => match module.as_ref() {
                    AreaModule::Place(place) => place.outlines.len(),
                    _ => return None,
                },
            };
            Some((node.name()?.to_owned(), holds))
        });
        held.collect()
    };
    let into = Gesture::click(DrawShape::Spot, Pos::new(8.5, 8.5));
    let onto = Gesture {
        adds: true,
        ..Gesture::click(DrawShape::Patch, Pos::new(20.0, 20.0))
    };
    for (card, gesture, expected) in [
        (Armed::File(path("prop", "barrel")), into, [1, 0, 1, 1]),
        (Armed::Ready(ReadyCard::Trigger), onto, [0, 0, 2, 1]),
    ] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let game = town().edit_scene(support::AREA, |stood| *stood = scene.clone());
        let mut editor = support::open(game, &scratch);
        let shown = support::shown(&mut editor, &area());
        let drawing = &mut editor.views.area.ensure_view(&area()).drawing;
        drawing.arm(card.clone());
        drawing.set.goes_into = Some(GoesInto::Group(shown.held("/1")));
        drawing.set.adds_to = Some(shown.held("/3"));
        nodes::change_scene(&mut editor, &area(), |scene| {
            nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
            Some("barrel taken away".to_owned())
        });

        let laid = support::lay_held(&mut editor, &area(), &gesture);

        assert!(laid, "{card:?}: {}", support::told(&editor));
        let names = ["Market", "Harbour", "quay", "pier"].map(str::to_owned);
        let expected: Vec<(String, usize)> = names.into_iter().zip(expected).collect();
        assert_eq!(holds(&editor), expected, "{card:?}");
    }
}

/// A corner dragged as another program writes the scene moves the corner of its own fence or none:
/// nothing else in the scene that program wrote is changed.
#[test]
fn a_corner_let_go_of_as_another_program_writes_the_scene_changes_its_own_fence_alone() {
    let fence = |y: f64| {
        json!({
            "type": "wall",
            "wall": path("wall", "plain"),
            "points": [{ "x": 20.0, "y": y }, { "x": 30.0, "y": y }],
        })
    };
    let before = json!([fence(20.0), fence(40.0)]);
    let after = json!([fence(50.0), fence(20.0), fence(40.0)]);
    for read_by_then in [false, true] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let game = town().edit_scene(support::AREA, |scene| *scene = before.clone());
        let mut editor = support::open(game, &scratch);
        editor.select_nodes(&area(), vec!["/0".to_owned()]);
        let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
        let ends = vec![Pos::new(30.0, 20.0), Pos::new(34.0, 24.0)];
        let stage = support::stage_told(&mut frames, &mut editor, &area(), ends, Vec::new());
        let [from, to] = [stage.spots[0], stage.spots[1]].map(|at| at.expect("the end shows"));
        let [drag @ .., release] = support::drag(from, to);
        for events in drag {
            support::area_frames(&mut frames, &mut editor, &area(), events);
        }

        written_outside(&mut editor, &after);
        if read_by_then {
            support::shown(&mut editor, &area());
        }
        support::frame_by_now(&mut frames, &mut editor, &area(), release);
        support::shown(&mut editor, &area());

        let ends: Vec<Vec<(f64, f64)>> = nodes::modules(&support::scene(&editor, &area()))
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Wall(run) => Some(run.points.iter().map(|at| (at.x, at.y)).collect()),
                _ => None,
            })
            .collect();
        let whole = |y: f64| vec![(20.0, y), (30.0, y)];
        let moved = vec![(20.0, 20.0), (34.0, 24.0)];
        assert!(
            ends == [whole(50.0), whole(20.0), whole(40.0)]
                || ends == [whole(50.0), moved, whole(40.0)],
            "read by then: {read_by_then}, {ends:?}"
        );
    }
}

/// Another program writes `scene` for the scene of the area `editor` has open.
fn written_outside(editor: &mut Editor, scene: &Value) {
    let file = format!("{}/scene.json", area());
    let project = editor.project.as_mut().expect("a project");
    let written = serde_json::to_vec_pretty(scene).expect("written");
    std::fs::write(project.root.join(&file), written).expect("saved");
    project.outside_changes(FolderChange::Files(vec![file]));
}
