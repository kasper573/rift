use editor::app::Editor;
use editor::shown::ShownStage;
use editor::tabs::EditorPage;
use editor::views::area::camera::{LENS, OrbitCamera};
use editor::views::area::view_key;
use engine::core::ground::{GroundSize, Heightfield, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use engine::systems::area::AreaModule;
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, box_footprint, path};
use ui::egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};

use crate::support::{self, Frames, area};

struct Stage {
    _scratch: tempfile::TempDir,
    editor: Editor,
    frames: Frames,
    held: Modifiers,
}

impl Stage {
    fn of(scene: Value) -> Stage {
        Stage::on(Game::new().area(support::AREA, &Map::open(32, 32), scene))
    }

    fn on(game: Game) -> Stage {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let game = game
            .hero(support::AREA, 1.0, 1.0)
            .engine_rows()
            .whole()
            .prop("barrel", box_footprint(1.0, 1.0));
        let mut editor = support::open(game, &scratch);
        editor.open_page(EditorPage::Area { key: area() });
        let mut stage = Stage {
            _scratch: scratch,
            editor,
            frames: Frames::new(vec2(1600.0, 900.0)),
            held: Modifiers::NONE,
        };
        stage.told(Vec::new(), Vec::new());
        stage
    }

    fn told(&mut self, spots: Vec<Pos<Meters>>, events: Vec<Event>) -> ShownStage {
        support::stage_told(&mut self.frames, &mut self.editor, &area(), spots, events)
    }

    fn does(&mut self, events: Vec<Event>) -> ShownStage {
        self.told(Vec::new(), events)
    }

    fn holds(&mut self, held: Modifiers) {
        self.held = held;
        self.does(vec![Event::ModifiersChanged(held)]);
    }

    fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
        self.does(vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: self.held,
            },
        ]);
    }

    fn drag(&mut self, button: PointerButton, from: Pos2, to: Pos2) {
        self.does(vec![Event::PointerMoved(from)]);
        self.button(from, button, true);
        self.does(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        self.does(vec![Event::PointerMoved(to)]);
        self.button(to, button, false);
        support::settled(&mut self.editor);
        self.does(Vec::new());
    }

    fn key(&mut self, key: Key, pressed: bool) {
        self.does(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: self.held,
        }]);
    }

    fn tap(&mut self, key: Key) {
        self.key(key, true);
        self.key(key, false);
        support::settled(&mut self.editor);
    }

    fn spot(&mut self, at: Pos<Meters>) -> Pos2 {
        self.told(vec![at], Vec::new()).spots[0].expect("the ground shows")
    }

    fn handle(&mut self, moves: &str) -> Pos2 {
        let stage = self.does(Vec::new());
        let handle = stage.handles.iter().find(|handle| handle.moves == moves);
        handle
            .unwrap_or_else(|| panic!("{moves} among {:?}", stage.handles))
            .at
    }

    fn eye(&mut self) -> [f64; 3] {
        let snapshot = support::shown(&mut self.editor, &area());
        let heights = snapshot.area().heights.at_hand();
        let camera = self.editor.views.area.view(&view_key(&area())).camera;
        let (at, over) = camera.eye(heights);
        [at.x, over.0, at.y]
    }

    fn camera(&self) -> OrbitCamera {
        self.editor.views.area.view(&view_key(&area())).camera
    }

    fn stood(&mut self) -> (Pos<Meters>, Meters) {
        let snapshot = support::shown(&mut self.editor, &area());
        self.camera().eye(snapshot.area().heights.at_hand())
    }

    /// Stands the camera at `from`, so high of the world, looking `down` so many degrees toward
    /// `target`, the pointer over the stage.
    fn stands(&mut self, (from, high): (Pos<Meters>, Meters), (target, down): (Pos<Meters>, f64)) {
        let snapshot = support::shown(&mut self.editor, &area());
        let heights = snapshot.area().heights.at_hand();
        let over = |at: Pos<Meters>, height: f64| Meters(height - heights.height_at(at).0);
        let high = high.0.max(heights.height_at(from).0 + high.0.min(1.0));
        let seen = high - from.distance_to(target) * down.to_radians().tan();
        let camera = OrbitCamera::looking_through(
            heights,
            (from, over(from, high)),
            (target, over(target, seen)),
            LENS,
        );
        let view = self.editor.views.area.view_mut(&view_key(&area()));
        view.camera = camera;
        self.does(vec![Event::PointerMoved(pos2(1000.0, 450.0))]);
    }

    /// How far the eye goes, east, up and south of the world, in each of so many frames.
    fn goes(&mut self, frames: usize) -> Vec<[f64; 3]> {
        let mut stood = self.world_eye();
        (0..frames)
            .map(|_| {
                self.does(Vec::new());
                let now = self.world_eye();
                let went = [now[0] - stood[0], now[1] - stood[1], now[2] - stood[2]];
                stood = now;
                went
            })
            .collect()
    }

    fn world_eye(&mut self) -> [f64; 3] {
        let (at, over) = self.stood();
        let snapshot = support::shown(&mut self.editor, &area());
        [
            at.x,
            snapshot.area().heights.at_hand().height_at(at).0 + over.0,
            at.y,
        ]
    }

    fn thing(&self) -> (Pos<Meters>, Degrees, f32) {
        let scene = support::scene(&self.editor, &area());
        match scene[0].as_module() {
            Some(AreaModule::Thing(thing)) => (thing.at, thing.turn, thing.scale),
            _ => panic!("the scene begins with something else than a thing"),
        }
    }
}

fn barrel(x: f64, y: f64) -> Value {
    json!({ "type": "thing", "prop": path("prop", "barrel"), "at": { "x": x, "y": y } })
}

fn far(a: [f64; 3], b: [f64; 3]) -> f64 {
    let squares = (0..3).map(|axis| (a[axis] - b[axis]).powi(2));
    squares.sum::<f64>().sqrt()
}

#[test]
fn the_camera_looks_around_flies_and_orbits_as_in_other_editors() {
    let mut stage = Stage::of(json!([]));
    let camera = |stage: &Stage| stage.editor.views.area.view(&view_key(&area())).camera;
    let middle = pos2(1000.0, 450.0);
    let stood = stage.eye();
    let before = camera(&stage);

    stage.drag(PointerButton::Secondary, middle, middle + vec2(200.0, 0.0));
    assert!(
        far(stage.eye(), stood) < 0.01,
        "looking around moves nothing"
    );
    let looks = camera(&stage);
    assert!(looks.yaw.0 < before.yaw.0, "it looks to the right");

    stage.button(middle, PointerButton::Secondary, true);
    stage.key(Key::W, true);
    for _ in 0..10 {
        stage.does(Vec::new());
    }
    stage.key(Key::W, false);
    stage.button(middle, PointerButton::Secondary, false);
    let flown = stage.eye();
    assert!(far(flown, stood) > 0.5, "{stood:?} to {flown:?}");
    assert!(flown[1] < stood[1], "ahead is down where it looks down");
    let menu = support::area_frames(&mut stage.frames, &mut stage.editor, &area(), Vec::new());
    assert!(menu.seen("Go to").is_none(), "flying opens no menu");
    stage.drag(PointerButton::Secondary, middle + vec2(200.0, 0.0), middle);

    stage.button(middle, PointerButton::Secondary, true);
    stage.button(middle, PointerButton::Secondary, false);
    let menu = support::area_frames(&mut stage.frames, &mut stage.editor, &area(), Vec::new());
    assert!(menu.seen("Go to").is_some(), "a click still does");
    stage.tap(Key::Escape);

    let (target, distance) = (camera(&stage).target, camera(&stage).distance);
    stage.holds(Modifiers::ALT);
    stage.drag(PointerButton::Primary, middle, middle + vec2(200.0, 0.0));
    stage.holds(Modifiers::NONE);
    let orbited = camera(&stage);
    assert_eq!((orbited.target, orbited.distance), (target, distance));
    assert!(far(stage.eye(), flown) > 0.5, "an orbit goes round");
}

/// The arrows carry the camera level over the ground, up the way it faces and across it, wherever it
/// looks: as fast looking down as at the horizon, and as fast over a hill as over the valley it
/// left, for as long as they are held.
#[test]
fn the_arrows_carry_the_camera_level_and_as_fast_wherever_it_looks() {
    let size = GroundSize {
        width: 256,
        height: 256,
    };
    let hills = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        let along = |sample: u32| f64::from(sample) / f64::from(SAMPLES_PER_METER) / 9.0;
        Meters(8.0 * along(column).sin() * along(row).sin())
    });
    let game = Game::new().area(support::AREA, &Map::open(256, 256), json!([]));
    let mut stage = Stage::on(game.ground(support::AREA, &hills));
    let from = Pos::new(128.0, 128.0);
    let mut paces = Vec::new();
    for turned in [0.0_f64, 63.0, 170.0, 281.0] {
        for (down, off) in [(85.0_f64, 3.0), (55.0, 20.0), (12.0, 60.0), (-25.0, 40.0)] {
            for (keys, across, ahead) in [
                (&[Key::ArrowUp][..], 0.0, 1.0),
                (&[Key::ArrowLeft][..], -1.0, 0.0),
                (&[Key::ArrowDown, Key::ArrowRight][..], 1.0, -1.0),
            ] {
                let way = turned.to_radians().sin_cos();
                let target = Pos::new(from.x - way.0 * off, from.y - way.1 * off);
                stage.stands((from, Meters(40.0)), (target, down));
                let looked = stage.camera();
                keys.iter().for_each(|key| stage.key(*key, true));
                let steps = stage.goes(4);
                keys.iter().for_each(|key| stage.key(*key, false));
                let looks = stage.camera();
                let told = format!("{keys:?} turned {turned}, {down} down: {steps:?}");
                assert!((looks.yaw.0 - looked.yaw.0).abs() < 1e-4, "{told}");
                assert!((looks.pitch.0 - looked.pitch.0).abs() < 1e-4, "{told}");
                let (sin, cos) = f64::from(looks.yaw.0).sin_cos();
                for [east, up, south] in steps {
                    let length = east.hypot(south);
                    paces.push(length);
                    let wanted = f64::hypot(across, ahead);
                    let went = [east * cos - south * sin, -east * sin - south * cos];
                    assert!((went[0] / length - across / wanted).abs() < 1e-4, "{told}");
                    assert!((went[1] / length - ahead / wanted).abs() < 1e-4, "{told}");
                    assert!(up.abs() < 1e-4, "level: {told}");
                }
            }
        }
    }
    let (least, most) = (paces.iter()).fold((f64::MAX, 0.0_f64), |(least, most), &pace| {
        (least.min(pace), most.max(pace))
    });
    assert!(least > 0.0 && most - least < 1e-4, "{least} to {most}");

    stage.stands((from, Meters(1.0)), (Pos::new(128.0, 100.0), 5.0));
    stage.key(Key::ArrowUp, true);
    let over_hills = stage.goes(40);
    stage.key(Key::ArrowUp, false);
    let far: f64 = over_hills.iter().map(|step| step[0].hypot(step[2])).sum();
    let even = far / over_hills.len() as f64;
    for step in &over_hills {
        assert!(
            (step[0].hypot(step[2]) - even).abs() < 1e-4,
            "{over_hills:?}"
        );
    }
    let (_, over) = stage.stood();
    assert!(over.0 > 0.0, "clear of the hills it came over");
    let kept = stage
        .frames
        .focused()
        .expect("the stage keeps the keyboard");
    assert!(kept.contains(pos2(1000.0, 450.0)), "{kept:?}");
}

#[test]
fn each_tool_puts_a_gizmo_over_the_selection_that_does_what_it_is_for() {
    let mut stage = Stage::of(json!([barrel(16.0, 16.0)]));
    stage.editor.select_nodes(&area(), vec!["/0".to_owned()]);
    stage.does(vec![Event::PointerMoved(pos2(1000.0, 450.0))]);

    stage.tap(Key::W);
    let (from, there) = (stage.handle("move east"), Pos::new(20.0, 20.0));
    let middle = stage.spot(Pos::new(16.0, 16.0));
    let to = stage.spot(there) + (from - middle);
    stage.drag(PointerButton::Primary, from, to);
    let (at, _, _) = stage.thing();
    assert!(at.x > 17.0, "it went east: {at:?}");
    assert_eq!(at.y, 16.0, "and nowhere else");
    assert_eq!((at.x * 2.0).fract(), 0.0, "by the snap");

    stage.tap(Key::E);
    let ring = stage.handle("turn");
    let about = stage.spot(at);
    stage.drag(PointerButton::Primary, ring, about + (ring - about).rot90());
    let (_, turn, _) = stage.thing();
    assert_ne!(turn, Degrees(0.0));
    assert_eq!(turn.0 % 15.0, 0.0, "{turn:?}");

    stage.tap(Key::R);
    let knob = stage.handle("scale");
    stage.drag(PointerButton::Primary, knob, knob + vec2(96.0, 0.0));
    let (_, _, scale) = stage.thing();
    assert!((scale - 2.0).abs() < 0.01, "{scale}");

    stage.tap(Key::Q);
    let handles = stage.does(Vec::new()).handles;
    assert!(!handles.iter().any(|handle| handle.moves == "scale"));
}

#[test]
fn a_tap_of_the_snapping_key_turns_it_off_until_the_next_and_the_key_held_only_for_as_long() {
    let mut stage = Stage::of(json!([barrel(16.0, 16.0)]));
    let moved = |stage: &mut Stage| {
        let (at, _, _) = stage.thing();
        let from = stage.spot(at);
        let to = stage.spot(Pos::new(at.x + 1.19, at.y));
        stage.drag(PointerButton::Primary, from, to);
        let (now, _, _) = stage.thing();
        assert_ne!(now, at);
        ((now.x - at.x) * 2.0).fract() == 0.0
    };
    assert!(moved(&mut stage), "it snaps at first");
    stage.tap(Key::X);
    assert!(!moved(&mut stage));
    stage.key(Key::X, true);
    assert!(moved(&mut stage));
    stage.key(Key::X, false);
    assert!(!moved(&mut stage));
}

#[test]
fn a_box_takes_out_what_ctrl_is_held_over_and_a_list_picks_what_lies_under_another() {
    let yard = json!({
        "type": "place",
        "name": "yard",
        "safe": true,
        "outlines": [[
            { "x": 12.0, "y": 12.0 },
            { "x": 20.0, "y": 12.0 },
            { "x": 20.0, "y": 20.0 },
            { "x": 12.0, "y": 20.0 }
        ]],
    });
    let mut stage = Stage::of(json!([barrel(16.0, 16.0), barrel(24.0, 16.0), yard]));
    let every = ["/0", "/1"].map(str::to_owned).to_vec();
    stage.editor.select_nodes(&area(), every);
    let (from, to) = (
        stage.spot(Pos::new(22.5, 14.0)),
        stage.spot(Pos::new(26.0, 18.0)),
    );
    stage.holds(Modifiers::COMMAND);
    stage.drag(PointerButton::Primary, from, to);
    assert_eq!(stage.editor.selection.parts, ["/0"]);

    let over = stage.spot(Pos::new(16.0, 16.0));
    stage.button(over, PointerButton::Secondary, true);
    stage.button(over, PointerButton::Secondary, false);
    stage.holds(Modifiers::NONE);
    let list = support::area_frames(&mut stage.frames, &mut stage.editor, &area(), Vec::new());
    let yard = list.at("yard");
    for events in support::click(yard) {
        stage.does(events);
    }
    assert_eq!(stage.editor.selection.parts, ["/2"]);
}
