use editor::app::Editor;
use editor::project::RowSelection;
use editor::views::area::scene_tree;
use engine::core::content::ContentFile;
use engine::core::math::Rgb;
use engine::core::units::Degrees;
use engine::systems::area::{AreaDef, AreaModule};
use engine::systems::spawner::Schedule;
use serde_json::json;
use testkit::{Map, chain, path};
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Frames, area};

#[test]
fn the_panel_of_what_is_selected_calls_its_fields_by_the_designers_words() {
    let waiting = json!({
        "waits": true,
        "rounds": [{ "who": [{ "what": path("npc", "wolf") }], "count": 1 }],
    });
    let scene = json!([
        {
            "type": "thing",
            "at": { "x": 2.0, "y": 2.0 },
            "turn": 90.0,
            "lift": 0.5,
            "use": { "title": "Bell", "verb": "read" }
        },
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 4.0, "y": 4.0 } },
        {
            "type": "place",
            "name": "quay",
            "shows_name": "border",
            "safe": true,
            "outlines": [testkit::box_border([1.0, 1.0, 3.0, 3.0])]
        },
        {
            "type": "place",
            "script": chain(json!({ "when_started": {} }), json!([
                { "wake": { "life": "pack" } },
            ]))
        },
        { "type": "life", "name": "pack", "waves": waiting.clone() },
        { "type": "life", "name": "strays", "waves": waiting }
    ]);
    let game =
        support::game()
            .npc("wolf", 10.0, json!({}))
            .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());

    let cases: [(&str, &[&str], &[&str]); 5] = [
        (
            "/0",
            &["Facing", "Size", "Height off the floor", "Can be used"],
            &["Turn", "Scale", "Lift", "Use", "Prop", "Storey"],
        ),
        (
            "/1",
            &["One, here", "Once gone", "Facing", "Creature"],
            &["Respawn", "More", "Count", "At", "Outline"],
        ),
        (
            "/2",
            &["Name", "Shown as", "a border", "Safe ground"],
            &["Shows name", "Safe", "More", "Outlines"],
        ),
        (
            "/4",
            &[
                "Woken by",
                "Trigger · When it starts →",
                "Waits to be woken",
            ],
            &["Nothing wakes this yet"],
        ),
        ("/5", &["Nothing wakes this yet"], &["Woken by"]),
    ];
    for (node, words, never) in cases {
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![node.to_owned()]);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        for word in words {
            assert!(drawn.rect(word).is_some(), "{node} says {word}: {drawn:?}");
        }
        for word in never {
            assert!(
                drawn.rect(word).is_none(),
                "{node} never says {word}: {drawn:?}"
            );
        }
    }
}

/// What happens as a round begins and once it is cleared is offered until it is there, and stands
/// under its heading from then on; a round more is there at a press, before it says who comes.
#[test]
fn a_round_says_who_comes_and_the_rounds_how_they_follow_each_other() {
    let scene = json!([{
        "type": "life",
        "name": "pack",
        "waves": {
            "rounds": [{
                "who": [{ "what": path("npc", "wolf") }],
            }],
        },
    }]);
    let game =
        support::game()
            .npc("wolf", 10.0, json!({}))
            .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frame =
        |events: Vec<egui::Event>| support::area_frames(&mut frames, &mut editor, &area(), events);
    frame(Vec::new());
    let mut drawn = frame(Vec::new());
    assert!(
        drawn.rect("1 × wolf").is_some(),
        "a folded round says who and how many: {drawn:?}"
    );
    for events in support::click(drawn.at("Round")) {
        frame(events);
    }
    drawn = frame(Vec::new());
    assert!(
        drawn.rect("nobody yet").is_some(),
        "a new round says nobody is in it: {drawn:?}"
    );
    for press in ["Round 2", "Creature"] {
        for events in support::click(drawn.at(press)) {
            frame(events);
        }
        drawn = frame(Vec::new());
    }
    assert!(
        drawn.rect("1 × wolf").is_some() && drawn.rect("share").is_none(),
        "nobody joins before it is said who: {drawn:?}"
    );
    frame(support::key(Key::Escape, Modifiers::NONE));
    drawn = frame(Vec::new());
    for press in [
        "until a step wakes it",
        "In order",
        "At random",
        "again and again",
    ] {
        for events in support::click(drawn.at(press)) {
            frame(events);
        }
        frame(Vec::new());
        drawn = frame(Vec::new());
    }
    let scene = support::scene(&editor, &area());
    let Some(AreaModule::Life(life)) = scene[0].as_module() else {
        panic!("a life");
    };
    let waves = life.waves.as_ref().expect("its rounds");
    let rounds = waves.rounds.len();
    assert_eq!(rounds, 2, "a new round is kept while nobody is in it");
    assert_eq!(
        (waves.waits, waves.order, waves.again),
        (true, Schedule::Random, true),
        "each is set where the panel says it"
    );
}

/// Creatures that live by one life stand side by side by their names, as many in a line as find room.
/// They come equally often until they are told to come by a share, each then having one of its own.
#[test]
fn creatures_of_one_life_stand_side_by_side_and_have_shares_once_they_come_by_them() {
    let one = |name: &str| json!({ "what": path("npc", name) });
    let scene = json!([{
        "type": "life",
        "who": [one("wolf"), one("bat"), one("crow")],
        "count": 3,
        "outline": [[2.0, 2.0], [6.0, 2.0], [6.0, 6.0]],
    }]);
    let game = ["wolf", "bat", "crow"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.npc(name, 10.0, json!({}))
        })
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frame =
        |events: Vec<egui::Event>| support::area_frames(&mut frames, &mut editor, &area(), events);
    frame(Vec::new());
    let mut drawn = frame(Vec::new());
    let [wolf, bat] = ["wolf", "bat"].map(|name| drawn.at(name));
    assert!(
        wolf.y == bat.y && wolf.x < bat.x,
        "one beside the other: {drawn:?}"
    );
    assert!(drawn.rect("share").is_none(), "none has a share: {drawn:?}");
    for press in ["equally often", "by share"] {
        for events in support::click(drawn.at(press)) {
            frame(events);
        }
        frame(Vec::new());
        drawn = frame(Vec::new());
    }
    assert!(drawn.rect("share").is_some(), "each has its own: {drawn:?}");
}

/// Things of different kinds selected together show what all of them have, and an edit reaches each.
#[test]
fn what_different_kinds_share_is_edited_as_one() {
    let scene = json!([
        { "type": "thing", "at": { "x": 2.0, "y": 2.0 }, "turn": 90.0, "scale": 2.0, "use": {} },
        { "type": "group", "based_on": path("group", "stall"), "at": { "x": 5.0, "y": 5.0 } },
    ]);
    let post = json!([{ "type": "thing", "at": { "x": 0.0, "y": 0.0 }, "use": {} }]);
    let game = support::game()
        .group("stall", post)
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    let both = vec!["/0".to_owned(), "/1".to_owned()];
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), both);
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::area_frames(&mut frames, editor, &area(), events)
    };
    frame(&mut editor, Vec::new());
    let drawn = frame(&mut editor, Vec::new());
    assert!(
        drawn.rect("mixed").is_some(),
        "they face two ways: {drawn:?}"
    );
    assert!(drawn.rect("Size").is_none(), "a group has none: {drawn:?}");
    for events in support::click(drawn.following("Facing", "mixed")) {
        frame(&mut editor, events);
    }
    frame(
        &mut editor,
        support::key(egui::Key::A, egui::Modifiers::COMMAND),
    );
    let let_go = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
    frame(&mut editor, vec![let_go]);
    frame(&mut editor, vec![egui::Event::Text("45".to_owned())]);
    frame(
        &mut editor,
        support::key(egui::Key::Enter, egui::Modifiers::NONE),
    );
    assert_eq!(support::refused(&mut editor), None);
    let scene = support::scene(&editor, &area());
    let (Some(AreaModule::Thing(thing)), Some(AreaModule::Group(copy))) =
        (scene[0].as_module(), scene[1].as_module())
    else {
        panic!("the scene holds a thing and a copy");
    };
    let turned = (thing.turn, copy.turn);
    assert_eq!(
        turned,
        (Degrees(45.0), Degrees(45.0)),
        "{}",
        support::told(&editor)
    );
    assert_eq!(thing.scale, 2.0, "what they don't share stays");
}

#[test]
fn a_place_of_any_shape_takes_fog() {
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let slope = json!([corner(1.0, 1.0), corner(6.0, 1.0), corner(1.0, 6.0)]);
    let scene = json!([{ "type": "place", "safe": true, "outlines": [slope] }]);
    let game = support::game().area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frame =
        |events: Vec<egui::Event>| support::area_frames(&mut frames, &mut editor, &area(), events);
    frame(Vec::new());
    let opener = frame(Vec::new()).nth("Add", 0);
    for events in support::click(opener) {
        frame(events);
    }
    frame(vec![egui::Event::Text("Fog".to_owned())]);
    let offered = frame(Vec::new()).choice("Fog");
    for events in support::click(offered) {
        frame(events);
    }
    assert_eq!(support::refused(&mut editor), None);
    let scene = support::scene(&editor, &area());
    let Some(AreaModule::Place(place)) = scene[0].as_module() else {
        panic!("the scene holds the place");
    };
    assert!(place.fog.is_some());
}

/// What is added to a thing whose kind has none of it is whole at once: the game takes it as it
/// stands, and nothing on the panel says the kind has it. A condition is none until one
/// is typed on its line, so the thing stays where it is.
#[test]
fn what_a_kind_has_none_of_is_whole_when_added_and_a_condition_waits_until_it_is_typed() {
    let scene =
        json!([{ "type": "thing", "prop": path("prop", "crate"), "at": { "x": 4.0, "y": 4.0 } }]);
    let game = support::game()
        .prop("crate", testkit::box_footprint(1.0, 1.0))
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::area_frames(&mut frames, editor, &area(), events)
    };
    let add = |frame: &mut dyn FnMut(&mut Editor, Vec<egui::Event>) -> support::Drawn,
               editor: &mut Editor,
               part: &str| {
        frame(editor, Vec::new());
        let opener = frame(editor, Vec::new()).nth("Add", 0);
        for events in support::click(opener) {
            frame(editor, events);
        }
        frame(editor, vec![egui::Event::Text(part.to_owned())]);
        let offered = frame(editor, Vec::new()).choice(part);
        for events in support::click(offered) {
            frame(editor, events);
        }
        frame(editor, Vec::new())
    };
    let thing = |editor: &Editor| match support::scene(editor, &area())[0].as_module() {
        Some(AreaModule::Thing(thing)) => thing.clone(),
        _ => panic!("the scene holds the one thing"),
    };

    let drawn = add(&mut frame, &mut editor, "Only there when");
    let line = drawn.rect("always there");
    let line = line.unwrap_or_else(|| panic!("a line that says what holds without one: {drawn:?}"));
    assert!(
        thing(&editor).when.is_none(),
        "nothing is written of it yet"
    );
    for events in support::click(line.center()) {
        frame(&mut editor, events);
    }
    frame(
        &mut editor,
        vec![egui::Event::Text("level >= 2".to_owned())],
    );
    frame(&mut editor, support::key(Key::Enter, Modifiers::NONE));
    let written = serde_json::to_value(thing(&editor).when).ok();
    let level = json!({ "type": "level" });
    let typed = json!({ "type": ">=", "a": level, "b": 2 });
    assert_eq!(written, Some(typed), "what was typed is written");

    for part in ["Light", "Can be used"] {
        let drawn = add(&mut frame, &mut editor, part);
        assert_eq!(support::refused(&mut editor), None, "{part}");
        let project = support::settled(&mut editor);
        assert!(project.gaps.is_empty(), "{part} lacks {:?}", project.gaps);
        assert!(
            !drawn.any(|text| text.starts_with("as its kind")),
            "{part}: its kind has none: {drawn:?}"
        );
    }
    let laid = thing(&editor);
    assert!(laid.used.is_some());
    let content = support::settled(&mut editor).content.clone();
    let light = laid.light(&content.expect("the game loads"));
    let color = light.expect("the light reads").map(|light| light.color);
    assert_eq!(color, Some(Rgb::WHITE), "it lights what it falls on");
}

/// What stands in an area goes by the name players read wherever the page names it: on its row,
/// and in the step that takes it away.
#[test]
fn what_is_placed_goes_by_the_name_players_read_on_its_row_and_in_its_step() {
    let scene = json!([
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 4.0, "y": 4.0 } }
    ]);
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .edit("npc", "wolf", |wolf| wolf["name"] = json!("Grey stalker"))
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(drawn.rect("Grey stalker").is_some(), "its row: {drawn:?}");

    let snapshot = support::shown(&mut editor, &area());
    scene_tree::delete_rows(&mut editor, &snapshot, &["/0".to_owned()]);
    let steps = &editor.project.as_ref().expect("a project").history;
    assert_eq!(
        steps.steps().last().expect("a step").words,
        "Grey stalker deleted"
    );
}
