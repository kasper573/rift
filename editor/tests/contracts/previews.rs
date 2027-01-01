//! What stands beside a page to show the thing it is of: on ground of its own, whatever the world
//! of the game is, played out by the game's own mechanics over and over; and who stands in for the
//! characters that wait behind character select.

use std::collections::HashSet;

use bevy::app::PluginsState;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy::time::TimeUpdateStrategy;
use bevy::winit::{WinitPlugin, WinitSettings};
use editor::app::{Editor, EditorLaunch, EditorPlugin};
use editor::project::watch::FolderChange;
use editor::stage::live::{LiveShown, LiveWorld};
use editor::stage::{PlayedAs, Scenario};
use editor::tabs::EditorPage;
use editor::views::area::viewport::{Request, ViewClouds};
use editor::views::steps::run::RunSetup;
use engine::core::assets::SyncedAssetReader;
use engine::core::audio::playback::SfxPlugin;
use engine::core::audio::soundscape::SoundscapePlugin;
use engine::core::babble::BabblePlugin;
use engine::core::content::{Content, ContentFile};
use engine::core::math::Rng;
use engine::core::render::world::WorldScenePlugin;
use engine::core::render::world::body::Body;
use engine::core::render::{WorldPlace, facing_rotation};
use engine::core::stage::StagePlugin;
use engine::core::text::StyledTextPlugin;
use engine::core::time::UnixMillis;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::render::{TextMaterial, VfxMaterialsPlugin};
use engine::core::work::{Work, wait_for};
use engine::systems::actor::BodyDef;
use engine::systems::actor::mirror::MirrorPlugin;
use engine::systems::actor::portrait::PortraitPlugin;
use engine::systems::area::AreaDef;
use engine::systems::area::practice::with_practice_ground;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scenery::SceneryPlugin;
use engine::systems::budgets::VideoBudgetPlugin;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::skill::{SkillDef, SkillId};
use engine::systems::status::{StatusEffectDef, StatusEffectId};
use serde_json::{Value, json};
use testkit::{Game, chain, path};

use ui::egui::{self, Key};

use crate::page::TallPage;
use crate::support;

const FRAME: Seconds = Seconds(0.05);
const START: UnixMillis = UnixMillis(1_000_000);
/// Long enough for a status to be put on, held and taken off again twice.
const SHOWN_TWICE: Seconds = Seconds(9.8);

/// What `scenario` shows frame by frame for `lasts`, and why the game refused it, where it did.
fn played(
    content: &Content,
    scenario: Scenario,
    lasts: Seconds,
) -> (Vec<LiveShown>, Option<String>) {
    let mut live = LiveWorld::build(content, &scenario, (0, START)).expect("the scene is set");
    let frames = (lasts.0 / FRAME.0) as usize;
    let mut now = START;
    let shown = (0..frames)
        .map(|_| {
            now = now.after(FRAME);
            live.play(content, (now, Vec2::ZERO))
                .expect("the scene is set again");
            live.shown()
        })
        .collect();
    (shown, live.refused)
}

fn used(skill: SkillId) -> Scenario {
    let setup = RunSetup::default();
    Scenario::Skill { skill, setup }
}

fn game() -> Game {
    support::game()
        .asset("icons/skill.png", testkit::png(1, 1))
        .asset("icons/halo.png", testkit::png(1, 1))
        .status(
            "blessed",
            json!({ "name": "Blessed", "icon": "icons/halo.png", "kind": "buff", "pop_colour": [255, 255, 255] }),
        )
}

/// How many times `held` turns from not so to so.
fn begins(held: impl Iterator<Item = bool>) -> usize {
    let held: Vec<bool> = std::iter::once(false).chain(held).collect();
    held.windows(2).filter(|two| !two[0] && two[1]).count()
}

/// A status's page shows it put on, held and taken off again, over and over, on the body picked,
/// told over its bearer's head as in play.
#[test]
fn a_status_is_put_on_and_taken_off_over_and_over() {
    let content = wait_for(|off| with_practice_ground(&game().load(), off));
    let effect: StatusEffectId = (content
        .by_path::<StatusEffectDef>(&path("status_effect", "blessed")))
    .expect("the status");
    let body = content
        .by_path::<BodyDef>(&path("body", "hero"))
        .expect("a body");
    let setup = RunSetup {
        played_as: PlayedAs::Body(path("body", "hero")),
        ..RunSetup::default()
    };
    let scenario = Scenario::Status { effect, setup };
    let (shown, refused) = played(&content, scenario, SHOWN_TWICE);
    assert_eq!(refused, None);
    let holds = |shown: &LiveShown| shown.statuses.contains(&effect);
    assert_eq!(begins(shown.iter().map(holds)), 2, "put on again once off");
    assert!(
        shown
            .iter()
            .all(|shown| shown.actors.len() == 1 && shown.actors[0].now.appearance.body == body),
        "one bearer, in the body picked"
    );
    let put_on = shown.iter().position(holds).expect("put on");
    assert!(
        shown[put_on..].iter().any(|shown| !shown.pops.is_empty()),
        "told over its bearer"
    );
}

/// A status that does something can be played too, and whoever is picked to bear it is who both
/// its preview and that play are about: its page asks for them once.
#[test]
fn who_bears_a_status_is_asked_once() {
    let harms =
        json!([{ "damage": { "type": "none", "amount": 1.0, "who": { "type": "bearer" } } }]);
    let burning = json!({
        "name": "Burning", "icon": "icons/halo.png", "kind": "debuff",
        "script": chain(json!({ "every": { "seconds": 0.5 } }), harms),
    });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game().status("burning", burning), &scratch);
    let of = EditorPage::for_row(StatusEffectDef::TABLE, &path("status_effect", "burning"));
    let mut page = TallPage::of(&mut editor, of);
    let asked =
        |page: &TallPage, name: &str| page.drawn.0.iter().filter(|(text, _)| text == name).count();
    assert_eq!(asked(&page, "a new character"), 1);
    let hero = editor.name_of(&path("body", "hero"));
    page.click_on(&mut editor, "a new character");
    page.click(&mut editor, page.drawn.choice(&hero));
    assert_eq!(
        (asked(&page, "a new character"), asked(&page, &hero)),
        (0, 1)
    );
}

/// Every thing shown in 3D stands under a weather of the game's own, picked of the spells that come
/// where players begin: rain where that spell rains, under clouds that let it fall, for the scripts
/// a preview plays as for the eye. The arrows move its camera, pointed at or clicked, though
/// something else had the keyboard.
#[test]
fn every_preview_rains_as_its_weather_does_and_moves_its_camera_by_the_arrows() {
    let game = game()
        .prop("barrel", testkit::box_footprint(1.0, 1.0))
        .npc("wolf", 10.0, json!({}))
        .pond()
        .rain(support::AREA)
        .air(support::AREA, 10.0, 0.0)
        .edit("weather", support::AREA, |weather| {
            weather["spells"] = json!([
                { "name": "Clear" },
                { "name": "Downpour", "clouds": 1.0, "water": 1.0, "rain": 0.8 },
                { "name": "Blizzard", "clouds": 1.0, "water": 1.0, "rain": 0.8,
                  "only_where": { "warmth": [null, -5.0] } },
            ]);
        });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    editor.views.now = Some(START);
    for (table, name) in [
        (StatusEffectDef::TABLE, "blessed"),
        (NpcDef::TABLE, "wolf"),
        (BodyDef::TABLE, "hero"),
        (PropDef::TABLE, "barrel"),
        (LiquidDef::TABLE, testkit::POND),
    ] {
        let of = EditorPage::for_row(table, &path(table, name));
        let mut page = TallPage::of(&mut editor, of);
        assert_eq!(seen(&editor).weather.rain, 0.0, "{name}: clear at first");
        page.click_on(&mut editor, "Clear");
        assert!(page.drawn.rect("Blizzard").is_none(), "never so cold there");
        page.click(&mut editor, page.drawn.choice("Downpour"));
        let shown = seen(&editor);
        assert_eq!(shown.weather.rain, 0.8, "{name}");
        assert!(shown.picture.area.weather.rain.is_some(), "{name} can rain");
        assert_eq!(shown.clouds, ViewClouds::Sought, "{name}");

        let stage = page.waiting().center();
        for clicked in [false, true] {
            if clicked {
                page.click_on(&mut editor, "Preview");
                page.click(&mut editor, stage);
            }
            for (key, along) in [(Key::ArrowUp, 1.0), (Key::ArrowDown, -1.0)] {
                let stood = seen(&editor).camera;
                page.run(&mut editor, vec![egui::Event::PointerMoved(stage)]);
                page.hold(&mut editor, key, true);
                for _ in 0..3 {
                    page.run(&mut editor, Vec::new());
                }
                page.hold(&mut editor, key, false);
                let went = seen(&editor).camera.target - stood.target;
                let (sin, cos) = f64::from(stood.yaw.0).sin_cos();
                let ahead = -went.x * sin - went.y * cos;
                assert!(ahead * along > 0.1, "{name} clicked {clicked}: {went:?}");
            }
        }
        page.click_on(&mut editor, "Downpour");
        page.click(&mut editor, page.drawn.choice("Clear"));
    }
}

/// The stage of the preview drawn last, rather than one that looks straight down on an outline.
fn seen(editor: &Editor) -> &Request {
    let mut asked = editor.views.area.viewports.asked().iter().rev();
    asked
        .find(|asked| asked.clouds == ViewClouds::Sought && asked.camera.pitch.0 < 1.5)
        .expect("a stage")
}

#[test]
fn what_players_read_of_a_skill_stands_after_all_that_works_its_preview() {
    let does =
        json!([{ "damage": { "type": "none", "amount": 1.0, "who": testkit::told("target") } }]);
    let skill = json!({
        "name": "Trick", "icon": "icons/skill.png", "points": [1],
        "target": "enemy", "range": 6.0,
        "script": chain(json!({ "when_used": {} }), does),
    });
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game().row("skill", "trick", skill), &scratch);
    let of = EditorPage::for_row(SkillDef::TABLE, &path("skill", "trick"));
    let page = TallPage::of(&mut editor, of);
    let down = ["Preview", "Pause", "Players will read"];
    let down = down.map(|part| page.drawn.at(part).y);
    assert!(down.is_sorted(), "{down:?}");
}

/// A skill's page shows a use of it over and over, by someone who has it and on whoever it is
/// for, its marks on the ground while it is aimed and what it does to each of them told over their
/// head, as in play; one that is never used shows someone at rest.
#[test]
fn a_skill_is_aimed_and_used_on_whom_it_is_for_over_and_over() {
    let hurts = |whom: &str| json!([{ "damage": { "type": "none", "amount": 1.0, "who": testkit::told(whom) } }]);
    let bless = |whom: Value| json!([{ "apply": { "status": path("status_effect", "blessed"), "who": whom, "for": 1.0 } }]);
    let heals = |whom: &str| json!([{ "heal": { "amount": 5.0, "who": testkit::told(whom) } }]);
    let user = json!({ "type": "user" });
    let cone = json!({ "cone": { "angle": 90.0, "length": 4.0 } });
    let circle = json!({ "circle": { "radius": 2.0 } });
    let cases = [
        (
            "one foe",
            json!({ "target": "enemy", "range": 6.0 }),
            hurts("target"),
            (2, 1, true),
        ),
        (
            "one friend",
            json!({ "target": "ally", "range": 6.0 }),
            bless(testkit::told("target")),
            (2, 1, true),
        ),
        (
            "one foe, with a bow",
            json!({ "target": "enemy", "range": 6.0, "wielding": [path("categories", "bow")] }),
            hurts("target"),
            (2, 1, true),
        ),
        (
            "foes in a circle",
            json!({ "target": "enemy", "range": 8.0, "area": circle }),
            hurts("targets"),
            (4, 3, true),
        ),
        (
            "foes round the user",
            json!({ "target": "enemy", "area": cone, "area_from": "self" }),
            hurts("targets"),
            (4, 3, true),
        ),
        (
            "friends in a circle",
            json!({ "target": "ally", "range": 8.0, "area": circle }),
            heals("targets"),
            (4, 3, true),
        ),
        (
            "the user alone",
            json!({ "target": "self" }),
            bless(user),
            (1, 1, false),
        ),
    ];
    for (what, fields, does, (stand, told, marked)) in cases {
        let mut skill = json!({
            "name": "Trick", "icon": "icons/skill.png", "points": [1], "cooldown": 30.0,
            "script": chain(json!({ "when_used": {} }), does),
        });
        for (field, value) in fields.as_object().expect("fields") {
            skill[field] = value.clone();
        }
        let bow = json!({ "category": path("categories", "bow") });
        let game = game().equipment_category("bow").equipment("longbow", bow);
        let content =
            wait_for(|off| with_practice_ground(&game.row("skill", "trick", skill).load(), off));
        let skill = content
            .by_path::<SkillDef>(&path("skill", "trick"))
            .expect("the skill");
        let (shown, refused) = played(&content, used(skill), Seconds(12.0));
        assert_eq!(refused, None, "{what}");
        let last = shown.last().expect("a frame");
        assert_eq!(last.actors.len(), stand, "{what}: those there");
        let told_at_once = |shown: &LiveShown| {
            let over: HashSet<Entity> = (shown.pops.iter())
                .filter_map(|pop| pop.told.actor)
                .collect();
            over.len()
        };
        let most = shown.iter().map(told_at_once).max();
        assert_eq!(most, Some(told), "{what}: those it is told over");
        let aimed = begins(shown.iter().map(|shown| !shown.effects.is_empty()));
        assert_eq!(aimed > 1, marked, "{what}: marks {aimed} times");
    }

    let known = json!({ "name": "Trick", "icon": "icons/skill.png", "points": [1] });
    let content =
        wait_for(|off| with_practice_ground(&game().row("skill", "trick", known).load(), off));
    let skill = content
        .by_path::<SkillDef>(&path("skill", "trick"))
        .expect("the skill");
    let (shown, refused) = played(&content, used(skill), Seconds(4.0));
    assert_eq!(refused, None);
    let still = |shown: &LiveShown| shown.effects.is_empty() && shown.pops.is_empty();
    assert!(
        shown.iter().all(still),
        "nothing goes on of what is only known"
    );
}

fn leaping(range: f64) -> (Content, SkillId) {
    let leap = json!({
        "name": "Leap", "icon": "icons/skill.png", "points": [1], "cooldown": 30.0,
        "target": "enemy", "range": range, "area": { "circle": { "radius": 1.0 } },
        "script": chain(json!({ "when_used": {} }), json!([
            { "move": { "to": { "type": "aim" }, "by": { "air": { "seconds": 0.4, "arc": 1.0 } } } },
            { "apply": {
                "status": path("status_effect", "blessed"), "who": { "type": "user" }, "for": 3.0,
            } },
        ])),
    });
    let game = game().row("skill", "leap", leap).load();
    let content = wait_for(|off| with_practice_ground(&game, off));
    let skill = content.by_path::<SkillDef>(&path("skill", "leap"));
    (content, skill.expect("the skill"))
}

#[test]
fn every_round_of_a_skill_is_shown_as_the_first() {
    for range in [4.0, 12.0] {
        let (content, skill) = leaping(range);
        let (shown, refused) = played(&content, used(skill), Seconds(24.0));
        assert_eq!(refused, None);
        let aims = |shown: &LiveShown| !shown.effects.is_empty();
        let begun: Vec<usize> = (1..shown.len())
            .filter(|at| aims(&shown[*at]) && !aims(&shown[at - 1]))
            .collect();
        assert!(begun.len() > 3, "{range} m: {begun:?}");
        let took: Vec<usize> = begun.windows(2).map(|two| two[1] - two[0]).collect();
        assert!(
            took.iter().all(|round| round.abs_diff(took[0]) <= 1),
            "{range} m: rounds of {took:?} frames"
        );
        for at in &begun {
            let mut stood = shown[*at].actors.iter().map(|actor| actor.now.position.pos);
            let user = stood.next().expect("a user");
            let away = stood.map(|foe| user.distance_to(foe)).fold(0.0, f64::max);
            assert!(
                away > range * 0.7 && away < range + 1.0,
                "{range} m: {away} m off in the round begun at frame {at}"
            );
        }
    }
}

/// A paused preview stands as it was, however long, and goes on from there.
#[test]
fn a_paused_preview_goes_on_from_where_it_stood() {
    let (content, skill) = leaping(4.0);
    let mut live = LiveWorld::build(&content, &used(skill), (0, START)).expect("the scene is set");
    let stood = |live: &mut LiveWorld| {
        let shown = live.shown();
        let actors = shown.actors.iter();
        let stood: Vec<_> = actors.map(|actor| actor.now.position.pos).collect();
        (stood, shown.effects.len())
    };
    let aimed_at = |live: &mut LiveWorld, mut now: UnixMillis| loop {
        now = now.after(FRAME);
        live.play(&content, (now, Vec2::ZERO)).expect("it goes on");
        if !live.shown().effects.is_empty() {
            return now;
        }
    };
    let now = aimed_at(&mut live, START);
    let before = stood(&mut live);
    let later = now.after(Seconds(60.0));
    live.hold(later);
    assert_eq!(stood(&mut live), before);
    live.play(&content, (later.after(FRAME), Vec2::ZERO))
        .expect("it goes on");
    let (after, aims) = stood(&mut live);
    assert_eq!(aims, before.1, "still in the same round");
    let far = (before.0.iter().zip(&after)).map(|(before, after)| before.distance_to(*after));
    assert!(far.fold(0.0, f64::max) < 1.0);
}

/// How large a picture of a damage type is drawn, then drawn anew, so that each is told from the
/// words beside it and from the other.
const PICTURES: [(u32, u32); 2] = [(160, 160), (144, 144)];

/// The page of a status that burns its bearer and makes it immune shows each blow come to nothing as
/// the game does, over the bearer: the word for it, and before the word the picture of the damage
/// type, as its file holds it by now.
#[test]
fn a_blow_that_comes_to_nothing_on_the_page_of_a_status_shows_what_it_was_of() {
    const FLAME: &str = "icons/flame.png";
    let [drawn, drawn_anew] = PICTURES;
    let burns = json!([{ "damage": {
        "type": path("damage_types", "fire"), "amount": 1.0, "who": { "type": "bearer" },
    } }]);
    let game = game()
        .asset(FLAME, testkit::png(drawn.0, drawn.1))
        .row(
            "damage_types",
            "fire",
            json!({ "name": "Fire", "icon": FLAME }),
        )
        .status(
            "ember",
            json!({
                "name": "Ember", "icon": "icons/halo.png", "kind": "buff",
                "pop_colour": [255, 255, 255],
                "while_active": [{ "resist": { "by": "immune" } }],
                "script": chain(json!({ "every": { "seconds": 0.5 } }), burns),
            }),
        );
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    let mut app = windowless(&scratch);
    let ember = path("status_effect", "ember");
    app.world_mut()
        .resource_mut::<Editor>()
        .open_row(StatusEffectDef::TABLE, &ember);
    shows_picture(&mut app, drawn);

    let anew = testkit::png(drawn_anew.0, drawn_anew.1);
    std::fs::write(folder.join(FLAME), anew).expect("the picture is drawn anew");
    let mut editor = app.world_mut().resource_mut::<Editor>();
    let project = editor.project.as_mut().expect("a project");
    let taken = project.outside_changes(FolderChange::Files(vec![FLAME.to_owned()]));
    assert_eq!(taken, [FLAME]);
    shows_picture(&mut app, drawn_anew);
}

/// A creature's page shows it in what it wears now without a break: the rig it stands on plays on
/// as it was, and what it wore is drawn until what it puts on is.
#[test]
fn a_creature_whose_look_changes_on_its_page_goes_on_in_its_clip_and_never_undressed() {
    let game = support::game_from(Game::new().npc("guard", 10.0, json!({})).pieces(
        "guard",
        "torso",
        &["shirt", "coat"],
    ))
    .edit("npc", "guard", |guard| {
        guard["look"]["wears"] = json!(["shirt"]);
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    let mut app = windowless(&scratch);
    let guard = path("npc", "guard");
    app.world_mut()
        .resource_mut::<Editor>()
        .open_row(NpcDef::TABLE, &guard);

    /// The models drawn on the body whose clip plays on `rig`, or on the one that plays a clip
    /// where none is named, with the rig it plays on.
    fn drawn(app: &mut App, rig: Option<Entity>) -> Option<(Entity, Vec<String>)> {
        let world = app.world_mut();
        let mut bodies = world.query::<(Entity, &Body)>();
        let (stood, on) = bodies.iter(world).find_map(|(stood, body)| {
            let on = body.player()?;
            let player = world.get::<AnimationPlayer>(on)?;
            let asked = rig.map_or(player.playing_animations().next().is_some(), |rig| {
                rig == on
            });
            asked.then_some((stood, on))
        })?;
        let mut skins = world.query::<(&WorldAssetRoot, &ChildOf, &Visibility)>();
        let files = skins
            .iter(world)
            .filter(|(_, of, shown)| of.parent() == stood && **shown != Visibility::Hidden)
            .filter_map(|(skin, ..)| Some(skin.0.path()?.path().to_string_lossy().into_owned()))
            .collect();
        Some((on, files))
    }
    let wears = |drawn: &[String], piece: &str| drawn.iter().any(|file| file.contains(piece));
    testkit::until(&mut app, |app| {
        drawn(app, None).is_some_and(|(_, drawn)| wears(&drawn, "shirt"))
    });
    let (rig, _) = drawn(&mut app, None).expect("the guard stands in its shirt");

    let file = folder.join(&guard);
    let mut fields: Value =
        serde_json::from_slice(&std::fs::read(&file).expect("the guard's file")).expect("JSON");
    fields["look"]["wears"] = json!(["coat"]);
    std::fs::write(&file, serde_json::to_vec(&fields).expect("JSON")).expect("the look changes");
    let mut editor = app.world_mut().resource_mut::<Editor>();
    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![guard.clone()]));

    for frames in 1.. {
        assert!(frames < 2_000, "the coat was never drawn");
        app.update();
        let Some((_, drawn)) = drawn(&mut app, Some(rig)) else {
            panic!(
                "the rig the guard's clip played on is gone {frames} frames after its look \
                 changed: a rig stood anew is at rest until its clip plays on it"
            );
        };
        assert!(
            wears(&drawn, "shirt") != wears(&drawn, "coat"),
            "{frames} frames after its look changed the guard is drawn in {drawn:?}, not in \
             its shirt until it is in its coat"
        );
        if wears(&drawn, "coat") {
            break;
        }
        std::thread::yield_now();
    }
}

/// The editor on the game `scratch` holds, drawing for no window and with no graphics card.
fn windowless(scratch: &tempfile::TempDir) -> App {
    let editor = support::start(scratch);
    let files = SyncedAssetReader::default();
    let mut app = App::new();
    app.insert_resource(files.clone())
        .insert_resource(Rng::from_entropy())
        .insert_resource(editor.work.clone())
        .insert_resource(editor)
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f32(FRAME.0),
        ))
        .init_resource::<WinitSettings>();
    files.register(&mut app);
    app.add_plugins(
        DefaultPlugins
            .set(RenderPlugin {
                render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                    backends: None,
                    ..default()
                })),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<LogPlugin>(),
    )
    .add_plugins((SfxPlugin, SoundscapePlugin, StyledTextPlugin, BabblePlugin))
    .add_plugins((WorldScenePlugin, VfxMaterialsPlugin, SceneryPlugin))
    .add_plugins((StagePlugin, PortraitPlugin, MirrorPlugin))
    .add_plugins(VideoBudgetPlugin(editor::budget::editor))
    .add_plugins(EditorPlugin {
        launch: EditorLaunch::default(),
    });
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    app
}

/// Steps `app` until a picture `size` large stands over what a view shows. What the view plays goes
/// on by the steps alone, and those taken while anything is under way don't count: the picture may
/// be what is loading.
fn shows_picture(app: &mut App, size: (u32, u32)) {
    let work = app.world().resource::<Work>().clone();
    let mut played = Seconds(0.0);
    while !stands_over_a_view(app, size) {
        if work.at_rest().is_some() {
            played.0 += FRAME.0;
        } else {
            std::thread::yield_now();
        }
        assert!(
            played.0 < SHOWN_TWICE.0,
            "{size:?} never stood there, with nothing under way that may bring it"
        );
        app.update();
    }
}

fn stands_over_a_view(app: &mut App, size: (u32, u32)) -> bool {
    let world = app.world_mut();
    let mut pieces = world.query::<(&MeshMaterial2d<TextMaterial>, &Visibility)>();
    let shown: Vec<_> = (pieces.iter(world))
        .filter(|(_, visibility)| **visibility != Visibility::Hidden)
        .map(|(material, _)| material.0.clone())
        .collect();
    let (materials, images) = (
        world.resource::<Assets<TextMaterial>>(),
        world.resource::<Assets<Image>>(),
    );
    (shown.iter())
        .filter_map(|material| images.get(&materials.get(material)?.image))
        .any(|image| (image.width(), image.height()) == size)
}

/// Behind character select a body picked under the slots stands in each of them, as high off the
/// ground as it keeps and turned as the slot says, until it is taken away again.
#[test]
fn a_body_picked_under_the_slots_of_character_select_waits_in_each_of_them() {
    const KEPT_AT: f32 = 1.5;
    let hovering = game().edit("body", "hero", |hero| {
        hero["hovers"] = json!({ "height": KEPT_AT, "eases": 0.5 });
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(hovering, &scratch);
    let select = path("area", testkit::CHARACTER_SELECT_AREA);
    let area = editor.read::<AreaDef>(&select).and_then(Result::ok);
    let slots = area
        .and_then(|area| area.overlook.clone())
        .expect("slots")
        .slots;
    let mut page = TallPage::of(&mut editor, EditorPage::for_row(AreaDef::TABLE, &select));
    let cast = |editor: &Editor| {
        let asked = editor.views.area.viewports.asked();
        asked.last().expect("the area is shown").cast.clone()
    };
    assert_eq!(cast(&editor).len(), 0, "nobody waits yet");

    page.click_on(&mut editor, "Preview character");
    let hero = page.drawn.choice(&editor.name_of(&path("body", "hero")));
    page.click(&mut editor, hero);
    let waiting = cast(&editor);
    assert_eq!(waiting.len(), slots.len());
    for (stood, slot) in waiting.iter().zip(&slots) {
        let at = WorldPlace {
            rotation: facing_rotation(slot.facing.radians()),
            ..WorldPlace::at(slot.at, Meters(f64::from(KEPT_AT)))
        };
        assert_eq!(stood.place, at);
    }

    let name = editor.name_of(&path("body", "hero"));
    let cross = ui::glyph::Mark::Cross.text(1.0).text().to_owned();
    page.click(&mut editor, page.drawn.following(&name, &cross));
    assert_eq!(cast(&editor).len(), 0, "only the slots again");
}
