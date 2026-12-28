use bevy::math::proj::perspective_infinite_reverse;
use bevy::math::{Vec2, Vec3};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowResolution};
use engine::core::content::{Content, ContentScope, with_content};
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface, SAMPLES_PER_METER};
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::sample::{GpuReport, RenderReport};
use engine::core::render::{CameraPreferences, CameraRig, GroundHeights, RenderOrigin, Shot};
use engine::core::units::{Bytes, MeterSize, Meters, Millis, Radians, Seconds, Storey, StoreyPos};
use engine::core::work::wait_for;
use engine::systems::area::terrain::TerrainId;
use engine::systems::area::{self, AreaDef};
use engine::systems::held_ground;
use engine::systems::input::claims::{self, ClickClaim};
use engine::systems::item::plates::PointedItem;
use engine::systems::player::ClientId;
use engine::systems::player::session::{MyCharacter, MyClient};
use engine::systems::probe::{
    FrameSample, FrameSamples, GameAnswers, HITCH, MissingParts, ProbeFrames, ProbeGame,
    ProbeGameQuestion, ProbeLiquid, ProbeStanding, ProbeSystem, ProbeView, STANDING_ASKED_AT_MOST,
    interface_elements, show,
};
use engine::systems::skill::aim::Aiming;
use serde::de::DeserializeOwned;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, Sim, path};
use ui::egui;

#[test]
fn a_driver_finds_the_games_things_through_the_probe() {
    let content = Game::new()
        .area(
            "yard",
            &Map::of(&[
                "..........",
                "..........",
                "....##....",
                "....##....",
                "..........",
                "..........",
            ]),
            json!([
                { "type": "life", "who": [{ "what": path("npc", "keeper") }], "at": { "x": 1.5, "y": 1.5 } },
                { "type": "thing", "prop": path("prop", "crate"), "at": { "x": 7.0, "y": 4.5 }, "scale": 2.0 },
            ]),
        )
        .prop("crate", json!([]))
        .hero("yard", 8.0, 1.0)
        .sword()
        .npc("keeper", 40.0, json!({}))
        .liquid(
            "yard",
            &LiquidSurface::from_fn(
                GroundSize {
                    width: 10,
                    height: 8,
                },
                HEIGHTS,
                |column, _| Meters(if column >= 18 { 0.5 } else { 0.0 }),
            ),
        )
        .engine_rows()
        .load();
    let area = content
        .by_path::<AreaDef>(&path("area", "yard"))
        .expect("the yard");

    let game: ProbeGame = ask(&content, &ProbeGameQuestion::Game);
    assert_eq!(game.initial_spawn.at, Pos::new(8.0, 1.0));
    let yard = game
        .areas
        .iter()
        .find(|shown| shown.area == area)
        .expect("the yard");
    let keeper = &yard.residents[0];
    assert_eq!(keeper.npc.path(&content), path("npc", "keeper"));
    assert_eq!(keeper.at, Pos::new(1.5, 1.5));
    let npc = game
        .npcs
        .iter()
        .find(|npc| npc.npc == keeper.npc)
        .expect("the keeper among the npcs");
    assert_eq!(npc.name, "keeper");
    let sword = game
        .items
        .iter()
        .find(|item| item.item.path(&content) == path("item", "sword"))
        .expect("the sword among the items");
    assert_eq!(
        sword.stance.map(|stance| stance.path(&content).to_owned()),
        Some(path("stances", "sword"))
    );
    assert!(game.skills.iter().any(|skill| skill.name == "Strike"));
    assert!(game.spacing > Meters(0.0));
    assert_eq!(
        (game.walk_destination_radius, game.walk_distance_cap),
        (Meters(100.0), Meters(200.0)),
        "the walk limits as the game sets them"
    );

    let walkable: Vec<bool> = ask(
        &content,
        &ProbeGameQuestion::Batch {
            questions: [Pos::new(1.5, 1.5), Pos::new(4.5, 2.5)]
                .map(|at| ProbeGameQuestion::Walkable {
                    area,
                    riding: None,
                    at,
                })
                .to_vec(),
        },
    );
    assert_eq!(walkable, [true, false]);
    let route: Option<Vec<Pos<Meters>>> = ask(
        &content,
        &ProbeGameQuestion::Route {
            area,
            riding: None,
            from: Pos::new(2.0, 3.0),
            to: Pos::new(8.0, 3.0),
        },
    );
    let corners = route.expect("a way around the wall");
    assert_eq!(corners.last(), Some(&Pos::new(8.0, 3.0)));
    assert!(corners.len() > 1, "the way bends around the wall");

    let [dry, wet]: [ProbeLiquid; 2] = [Pos::new(1.5, 1.5), Pos::new(9.5, 3.0)]
        .map(|at| ask(&content, &ProbeGameQuestion::Liquid { area, at }));
    assert_eq!(
        (dry.liquid, dry.surface, dry.depth),
        (None, None, Meters(0.0))
    );
    assert_eq!(
        wet.liquid.map(|liquid| liquid.path(&content).to_owned()),
        Some(path("liquid", POND))
    );
    let surface = wet.surface.expect("a surface where the pond lies");
    assert!((surface.0 - wet.ground.0 - 0.5).abs() < 0.01 && (wet.depth.0 - 0.5).abs() < 0.01);

    let painted: Vec<Option<String>> = [Pos::new(1.5, 1.5), Pos::new(4.5, 2.5)]
        .map(|at| {
            let terrain: Option<TerrainId> =
                ask(&content, &ProbeGameQuestion::Terrain { area, at });
            terrain.map(|terrain| terrain.path(&content).to_owned())
        })
        .to_vec();
    assert_eq!(
        painted,
        [
            Some(path("terrain", testkit::TURF)),
            Some(path("terrain", testkit::ROCK))
        ]
    );

    let standing = |origin: Pos<Meters>, side: f64| -> Option<Vec<ProbeStanding>> {
        let within = Rect::new(origin, Size::new(side, side));
        ask(&content, &ProbeGameQuestion::Standing { area, within })
    };
    let stood = standing(Pos::new(6.0, 4.0), 2.0).expect("an answer for a few metres of ground");
    assert_eq!(
        stood
            .iter()
            .map(|stood| (stood.prop.path(&content).to_owned(), stood.at, stood.scale))
            .collect::<Vec<_>>(),
        [(path("prop", "crate"), Pos::new(7.0, 4.5), 2.0)]
    );
    assert_eq!(standing(Pos::new(0.0, 0.0), 2.0), Some(Vec::new()));
    let too_wide = f64::from(STANDING_ASKED_AT_MOST.0).sqrt() * 1000.0 + 1.0;
    assert_eq!(standing(Pos::new(0.0, 0.0), too_wide), None);
}

fn ask<Answer: DeserializeOwned>(content: &Content, question: &ProbeGameQuestion) -> Answer {
    let line = wait_for(|off| GameAnswers::default().answer(content, question, off));
    with_content(ContentScope::of(content), || serde_json::from_str(&line))
        .0
        .unwrap_or_else(|error| panic!("an unreadable answer {line}: {error}"))
}

#[test]
fn a_driver_finds_in_the_window_only_what_lies_before_the_camera() {
    let eye = Vec3::new(0.0, 2.0, 0.0);
    let north = Vec3::new(0.0, 0.0, -10.0);
    let window = Size::new(1280.0, 720.0);
    let lens = perspective_infinite_reverse(1.0, window.width / window.height, 0.1);
    let camera = Transform::from_translation(eye).looking_at(north, Vec3::Y);
    let view = ProbeView {
        view_proj: lens * camera.to_matrix().inverse(),
        origin: Pos::new(0.0, 0.0),
        viewport: Rect::new(Pos::new(0.0, 0.0), window),
        yaw: Radians(0.0),
        pitch: Radians(0.0),
        zoom: 0,
        home: false,
    };
    let ahead = view
        .window_point(Pos::new(0.0, -10.0), Meters(0.0))
        .expect("the ground it looks at");
    assert!((ahead.x - window.width / 2.0).abs() < 1.0, "{ahead:?}");
    assert!((ahead.y - window.height / 2.0).abs() < 1.0, "{ahead:?}");
    for (at, height, where_it_lies) in [
        (Pos::new(0.0, 10.0), Meters(0.0), "behind the camera"),
        (Pos::new(3.0, 0.0), Meters(2.0), "beside the camera"),
    ] {
        assert_eq!(view.window_point(at, height), None, "{where_it_lies}");
    }
}

#[test]
fn a_driver_finds_the_words_of_a_moved_and_zoomed_view_where_they_show() {
    let gui = egui::Context::default();
    gui.enable_accesskit();
    let to_screen = egui::emath::TSTransform::new(egui::vec2(90.0, 40.0), 0.5);
    let mut laid = egui::Rect::NOTHING;
    let drawn = gui.run_ui(egui::RawInput::default(), |ui| {
        let canvas = egui::LayerId::new(ui.layer_id().order, egui::Id::new("canvas"));
        ui.ctx().set_sublayer(ui.layer_id(), canvas);
        ui.ctx().set_transform_layer(canvas, to_screen);
        let mut view = ui.new_child(egui::UiBuilder::new().layer_id(canvas));
        laid = view.label("the old bridge").rect;
    });
    let tree = drawn
        .platform_output
        .accesskit_update
        .expect("the words as they are drawn");
    let found = interface_elements(&gui, &tree, |_| false);
    let [words] = found.as_slice() else {
        panic!("one label is drawn: {found:?}");
    };
    let shows = to_screen * laid;
    assert_eq!(
        (words.rect.origin.x, words.rect.origin.y),
        (shows.min.x, shows.min.y),
        "{words:?}"
    );
    assert_eq!(words.rect.size.width, shows.width(), "{words:?}");
}

#[test]
fn a_driver_clicks_the_ground_where_the_probe_shows_it_and_finds_what_the_eye_cannot_reach_shown_nowhere()
 {
    const RIDGE: std::ops::Range<f32> = 14.0..16.0;
    let size = GroundSize {
        width: 30,
        height: 10,
    };
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        let east = column as f32 / SAMPLES_PER_METER as f32;
        Meters(if RIDGE.contains(&east) { 4.0 } else { 0.0 })
    });
    let content = Game::new()
        .area(
            "valley",
            &Map::of(&[
                "..............................",
                "..............................",
                "..............................",
                "..............................",
                "..............................",
                "..............................",
                "........#.....................",
                "..............................",
                "..............................",
                "..............................",
            ]),
            json!([{
                "type": "floor", "floor": path("floor", "slab"), "height": 1.0, "storey": 1,
                "outline": [[5.0, 3.0], [8.0, 3.0], [8.0, 4.4], [5.0, 4.4]],
            }]),
        )
        .ground("valley", &heights)
        .hero("valley", 1.0, 5.0)
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({ "drawn_by": { "shader": path("shader", "stone") }, "footstep": path("sound", "creak") }),
        )
        .sfx("creak")
        .row(
            "floor",
            "slab",
            json!({
                "made_of": path("material", "stone"),
}),
        )
        .load();
    let mut sim = Sim::new(content);
    sim.serve("valley");
    let player = sim.join(1);
    sim.world.insert_resource(MyClient(Some(ClientId(1))));
    sim.world.insert_resource(MyCharacter(Some(player)));
    sim.world.init_resource::<Aiming>();
    sim.world.init_resource::<PointedItem>();
    sim.world.init_resource::<RenderOrigin>();
    let valley = area::shared(sim.content(), sim.id::<AreaDef>("valley")).clone();
    valley.heights.warm(valley.size.bounds());
    valley.liquid.warm(valley.size.bounds());
    sim.world.insert_resource(GroundHeights {
        heights: valley.heights.clone(),
        liquid: valley.liquid.clone(),
        stood: valley.stood_on().clone(),
        bounds: valley.size.bounds(),
    });
    let mut rig = CameraRig::new(testkit::look().camera);
    rig.stage(Some(Shot {
        eye: Vec3::new(2.0, 2.5, 5.0),
        target: Vec3::new(12.0, 0.0, 5.0),
    }));
    for _ in 0..600 {
        rig.ease(Seconds(1.0 / 60.0), &CameraPreferences::default());
    }
    sim.world.insert_resource(rig);
    sim.world.spawn((
        Window {
            resolution: WindowResolution::new(1280, 720),
            ..default()
        },
        PrimaryWindow,
    ));

    sim.add((held_ground::hold_ground_around_me, claims::reach_pointer));
    sim.tick();
    sim.tick();

    let before_the_ridge = StoreyPos::ground(Pos::new(9.0, 5.0));
    let on_the_floor = StoreyPos::new(Pos::new(6.5, 3.7), Storey(1));
    let spots = [
        before_the_ridge,
        StoreyPos::ground(Pos::new(22.0, 5.0)),
        StoreyPos::ground(Pos::new(8.5, 6.5)),
        StoreyPos::ground(Pos::new(0.5, 5.0)),
        StoreyPos::ground(Pos::new(3.0, 0.2)),
        on_the_floor,
        StoreyPos::new(Pos::new(7.5, 5.0), Storey(1)),
    ];
    let [before, hidden, blocked, behind, beside, floored, unfloored] =
        show(&mut sim.world, &spots)
            .try_into()
            .expect("an answer for each spot");
    assert_eq!(hidden, None, "ground the ridge hides from the eye");
    assert_eq!(blocked, None, "ground nobody walks on");
    assert_eq!(behind, None, "ground behind the camera");
    assert_eq!(beside, None, "ground beside the camera, out of the window");
    assert_eq!(unfloored, None, "a storey with no floor there");
    let before = before.expect("open ground before the ridge");
    assert!(
        before.lands.storey == before_the_ridge.storey
            && before.lands.pos.distance_to(before_the_ridge.pos) <= before.span.0,
        "{before:?}"
    );
    let floored = floored.expect("a floor over the ground in sight");
    assert!(
        floored.lands.storey == on_the_floor.storey
            && floored.lands.pos.distance_to(on_the_floor.pos) <= floored.span.0,
        "a spot on a floor shows where a click lands on that floor: {floored:?}"
    );
    let mut window = sim
        .world
        .query_filtered::<&mut Window, With<PrimaryWindow>>()
        .single_mut(&mut sim.world)
        .expect("the window");
    window.set_cursor_position(Some(Vec2::new(before.at.x, before.at.y)));
    assert_eq!(
        claims::claim(&mut sim.world),
        ClickClaim::Walk {
            at: before.lands.pos,
            storey: before.lands.storey,
        },
        "the pointer resting where the probe shows the spot walks the player where it said"
    );
}

#[test]
fn a_driver_reads_the_frames_on_from_the_last_it_saw_and_is_told_what_the_ring_let_go() {
    let mut frames = FrameSamples::new(4, 0);
    for frame in 1..=6 {
        frames.push(sample(frame, Millis(10.0)), Vec::new());
    }
    let read = frames.since(0);
    assert_eq!(seen(&read), [3, 4, 5, 6]);
    assert_eq!(read.dropped, 2);
    let read = frames.since(4);
    assert_eq!(seen(&read), [5, 6]);
    assert_eq!(read.dropped, 0);
    assert!(frames.since(6).samples.is_empty());

    frames.drawn(&RenderReport {
        frame: 5,
        cpu_render_ms: Millis(3.0),
        draws: 7,
        instances: 70,
        upload_bytes: Bytes(1024),
    });
    frames.timed(&GpuReport {
        frame: 5,
        gpu_ms: Millis(4.0),
        passes: vec![("main_opaque_pass_3d".to_owned(), Millis(4.0))],
        props_drawn: Some(120),
        props_coarser: Some(14),
        props_cast: None,
    });
    let read = frames.since(4);
    assert_eq!(read.samples[0].cpu_render_ms, Some(Millis(3.0)));
    assert_eq!(read.samples[0].draws, 7);
    assert_eq!(read.samples[0].upload_bytes, Bytes(1024));
    assert_eq!(read.samples[0].gpu_ms, Some(Millis(4.0)));
    assert_eq!(read.samples[0].props_drawn, Some(120));
    assert_eq!(
        (read.samples[0].missing, read.samples[0].missing_parts.drawn),
        (14, 14),
        "the props a frame drew coarser are missing from that frame, whenever the count lands"
    );
    assert_eq!(read.samples[1].missing, 0);
    assert_eq!(read.samples[1].cpu_render_ms, None);
    assert_eq!(read.samples[1].gpu_ms, None);
    let timed: Vec<(u32, &str)> = read
        .passes
        .iter()
        .flat_map(|frame| {
            frame
                .passes
                .iter()
                .map(|pass| (frame.frame, pass.name.as_str()))
        })
        .collect();
    assert_eq!(
        timed,
        [(5, "main_opaque_pass_3d")],
        "the GPU's passes are told for the frame they timed"
    );
    assert!(frames.since(5).passes.is_empty());

    let mut trailed = FrameSamples::new(8, 2);
    for frame in 1..=5 {
        trailed.push(sample(frame, Millis(10.0)), Vec::new());
    }
    assert_eq!(
        seen(&trailed.since(0)),
        [1, 2, 3],
        "a frame is read once what trails it has had time to land"
    );
}

#[test]
fn a_slow_frame_keeps_the_gpus_time_by_pass_and_the_systems_it_waited_on() {
    let mut frames = FrameSamples::new(64, 0);
    for frame in 1..=40 {
        let dt = match frame {
            17 => 60.0,
            30 => 25.0,
            _ => 10.0,
        };
        let systems = if frame == 16 {
            vec![ProbeSystem {
                name: "stream_scenery".to_owned(),
                ms: Millis(45.0),
            }]
        } else {
            Vec::new()
        };
        frames.push(sample(frame, Millis(dt)), systems);
    }
    frames.timed(&GpuReport {
        frame: 17,
        gpu_ms: Millis(50.0),
        passes: vec![("shadows".to_owned(), Millis(50.0))],
        props_drawn: None,
        props_coarser: None,
        props_cast: None,
    });
    let read = frames.since(0);
    let slow: Vec<u32> = read.slow.iter().map(|slow| slow.frame).collect();
    assert_eq!(
        slow,
        [17, 30],
        "every frame over {HITCH:?} is kept, and only those"
    );
    assert_eq!(read.slow[0].passes[0].name, "shadows");
    assert_eq!(read.slow[0].passes[0].gpu_ms, Millis(50.0));
    assert_eq!(
        read.slow[0].systems[0].name, "stream_scenery",
        "a frame's time measures the work of the frame before it"
    );
    let later: Vec<u32> = frames
        .since(20)
        .slow
        .iter()
        .map(|slow| slow.frame)
        .collect();
    assert_eq!(
        later,
        [30],
        "a driver reads the slow frames on from the last it saw"
    );
}

fn sample(frame: u32, dt_ms: Millis) -> FrameSample {
    FrameSample {
        frame,
        dt_ms,
        cpu_main_ms: Millis(1.0),
        cpu_render_ms: None,
        gpu_ms: None,
        props_drawn: None,
        props_cast: None,
        missing: 0,
        missing_parts: MissingParts::default(),
        stale: 0,
        draws: 0,
        instances: 0,
        entities: 0,
        visible_chunks: 0,
        upload_bytes: Bytes(0),
        vfx_writes: 0,
        posed: 0,
        plans: 0,
    }
}

fn seen(frames: &ProbeFrames) -> Vec<u32> {
    frames.samples.iter().map(|sample| sample.frame).collect()
}
