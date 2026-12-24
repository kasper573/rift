use bevy::math::Vec3;
use editor::app::Editor;
use editor::project::ContentEdit;
use editor::shown;
use engine::core::units::HourOfDay;
use engine::systems::area::sky;
use engine::systems::area::{AreaModule, TimeOfDay, TimeOfDayName};
use engine::systems::npc::NpcDef;
use serde_json::json;
use testkit::{Game, Map, path};
use ui::egui;

use crate::support;
use crate::support::Frames;

#[test]
fn a_time_of_day_renamed_or_taken_away_is_carried_into_everything_that_names_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game_with_a_day(), &scratch);
    assert_eq!(named(&editor), ["Night", "Night"]);
    assert_eq!(told_there(&mut editor), "Day, Dusk");

    let renamed = retime(&mut editor, |times| {
        times[2].name = TimeOfDayName("Dark".to_owned());
    });
    assert_eq!(renamed, 2, "the baker's absence and the wolves' share");
    assert_eq!(named(&editor), ["Dark", "Dark"]);

    retime(&mut editor, |times| {
        times.remove(2);
    });
    assert_eq!(
        named(&editor),
        ["Dusk", "Dusk"],
        "what followed a time taken away follows the one before it"
    );
    assert_eq!(told_there(&mut editor), "Day");
}

/// The stage stands everything that is there at the hour it is looked at, in the light of that
/// hour, whatever a thing does in the game: what is used and what is there only at times beside
/// the rest. While no hour is chosen it is noon.
#[test]
fn the_stage_shows_what_is_used_and_what_is_there_at_the_hour_looked_at() {
    let thing = |prop: &str, x: f64| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": x, "y": 24.0 } });
    let mut chest = thing("chest", 8.0);
    chest["use"] = json!({});
    chest["scale"] = json!(2.0);
    let mut lantern = thing("lantern", 12.0);
    lantern["when"] = json!({ "type": "during", "time": "Night" });
    let block = || testkit::box_glb(Vec3::splat(2.0), "wood", [0.5, 0.4, 0.3, 1.0]);
    let game = game_with_a_day()
        .prop_of("chest", block(), json!({}))
        .prop_of("lantern", block(), json!({}))
        .edit_scene(support::AREA, |scene| {
            let scene = scene.as_array_mut().expect("a scene of nodes");
            scene.extend([chest, lantern]);
        });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1200.0, 800.0));
    let mut stood = |editor: &mut Editor| {
        support::area_frames(&mut frames, editor, &support::area(), Vec::new());
        let asked = editor.views.area.viewports.asked();
        let asked = asked.last().expect("the stage is asked for its picture");
        let props = asked.stood.iter().map(|stood| {
            let prop = stood.prop.path(&asked.content).to_owned();
            (prop, stood.place.scale.x)
        });
        (asked.hour, props.collect::<Vec<_>>())
    };
    let (chest, lantern) = (path("prop", "chest"), path("prop", "lantern"));

    let by_day = (Some(HourOfDay::NOON), vec![(chest.clone(), 2.0)]);
    assert_eq!(stood(&mut editor), by_day);

    let night = HourOfDay(22.0);
    editor.views.area.day.show_at(night);
    let by_night = (Some(night), vec![(chest, 2.0), (lantern, 1.0)]);
    assert_eq!(stood(&mut editor), by_night);
}

/// Changes the times of day in the game's settings as `change` does, carried into what names
/// them; how many places that changed.
fn retime(editor: &mut Editor, change: impl FnOnce(&mut Vec<TimeOfDay>)) -> usize {
    let project = editor.project.as_ref().expect("a project");
    let mut settings = (*project.settings().expect("the settings read")).clone();
    let cycle = settings.daylight.as_mut().expect("the game has a day");
    let before = cycle.times.clone();
    change(&mut cycle.times);
    let after = cycle.times.clone();
    let mut edit = ContentEdit::new("Edit the game");
    edit.write_settings(project, &settings)
        .expect("the settings write");
    let places = editor::day::carry_names(project, &mut edit, &before, &after);
    assert!(editor.apply(edit), "the game still loads once retimed");
    support::settled(editor);
    places
}

/// The times of day the area's list has beside the baker, as a probe is told them.
fn told_there(editor: &mut Editor) -> String {
    let mut frames = Frames::new(egui::vec2(1200.0, 800.0));
    support::area_frames(&mut frames, editor, &support::area(), Vec::new());
    let mut trees = Vec::new();
    frames.run(Vec::new(), |ui| {
        shown::begin(ui.ctx(), true, Vec::new());
        editor::views::area::left(editor, ui, &support::area());
        trees = shown::pass(ui.ctx()).trees;
    });
    let mut rows = trees.into_iter().flat_map(|tree| tree.rows);
    let there = rows.find(|row| row.name.eq_ignore_ascii_case("baker"));
    there.expect("a row for the baker").detail
}

/// The time of day the baker is away for, and the one the wolves come out in.
fn named(editor: &Editor) -> [String; 2] {
    let project = editor.project.as_ref().expect("a project");
    let baker = project
        .read::<NpcDef>(&path("npc", "baker"))
        .expect("the baker reads");
    let away = baker.away[0].time.0.clone();
    let scene = support::scene(editor, &support::area());
    let wolves = editor::views::area::nodes::modules(&scene);
    let AreaModule::Life(wolves) = &wolves[0].module else {
        panic!("the wolves live in the area");
    };
    let when = wolves.who[0]
        .when
        .as_ref()
        .expect("the wolves follow the sky");
    let content = project.content.as_ref().expect("the game is loaded");
    let when = when.lowered(content).expect("a condition of the sky");
    let out = sky::times(&when)[0].0.clone();
    [away, out]
}

fn game_with_a_day() -> Game {
    let time = |name: &str, from: f32| json!({ "name": name, "from": from, "eases": 0.0, "color": [0, 0, 0], "icon": "icons/time.png" });
    Game::new()
        .area(
            support::AREA,
            &Map::open(30, 30),
            json!([{
                "type": "life",
                "who": [{ "what": path("npc", "wolf"), "when": { "type": "during", "time": "Night" } }],
                "outline": [
                    { "x": 5.0, "y": 5.0 },
                    { "x": 15.0, "y": 5.0 },
                    { "x": 15.0, "y": 15.0 },
                    { "x": 5.0, "y": 15.0 }
                ],
                "count": 2,
                "respawn": 30.0,
            }, {
                "type": "life",
                "who": [{ "what": path("npc", "baker") }],
                "at": { "x": 20.0, "y": 20.0 },
            }]),
        )
        .hero(support::AREA, 1.0, 1.0)
        .asset("icons/time.png", testkit::png(1, 1))
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": 12.0,
                "times": [time("Day", 6.0), time("Dusk", 18.0), time("Night", 21.0)],
            });
        })
        .npc("wolf", 20.0, json!({}))
        .npc(
            "baker",
            40.0,
            json!({ "away": [{ "time": "Night" }] }),
        )
        .engine_rows()
        .whole()
}
