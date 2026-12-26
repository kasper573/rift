use bevy::asset::AssetPlugin;
use bevy::light::Atmosphere;
use bevy::prelude::*;
use bevy::transform::{TransformPlugin, TransformSystems};
use engine::core::geometry::{GroundPiece, corners};
use engine::core::math::{Pos, Rect};
use engine::core::render::world::SIGHT_LENGTHS;
use engine::core::render::world::air::{FlatAir, FlatAirPlugin};
use engine::core::render::world::haze::{HazeBank, HazeBox, HazeShape, HazeSight};
use engine::core::units::Meters;

const FOV: f32 = std::f32::consts::FRAC_PI_3;
const ASPECT: f32 = 16.0 / 9.0;
const EYE: Vec3 = Vec3::new(0.0, 10.0, 0.0);

/// A camera looks through the haze its rays cross and no other: a bank lying where it looks, as
/// far as its rays run before they meet the lowest ground, and none behind it, beside it or past
/// where they have all met the ground. Looking level its rays never meet the ground, and looking
/// straight down they run every way round it.
#[test]
fn a_camera_looks_through_the_haze_its_rays_cross_and_no_other() {
    let ahead = Vec3::NEG_Z;
    let down_ahead = Vec3::new(0.0, -1.0, -1.0);
    let cases = [
        ("ahead", down_ahead, (-5.0, -30.0), (5.0, -20.0), true),
        ("round the eye", down_ahead, (-2.0, -2.0), (2.0, 2.0), true),
        ("behind", down_ahead, (-5.0, 20.0), (5.0, 30.0), false),
        ("beside", down_ahead, (20.0, 0.0), (30.0, 10.0), false),
        (
            "past the rays' reach",
            down_ahead,
            (-5.0, -80.0),
            (5.0, -70.0),
            false,
        ),
        (
            "far ahead, looking level",
            ahead,
            (-5.0, -5000.0),
            (5.0, -4990.0),
            true,
        ),
        (
            "behind, looking level",
            ahead,
            (-5.0, 20.0),
            (5.0, 30.0),
            false,
        ),
        (
            "behind, looking down",
            Vec3::NEG_Y,
            (-3.0, 3.0),
            (3.0, 8.0),
            true,
        ),
        (
            "far off, looking down",
            Vec3::NEG_Y,
            (-5.0, 30.0),
            (5.0, 40.0),
            false,
        ),
    ];
    for (what, looking, low, high, crossed) in cases {
        let up = if looking == Vec3::NEG_Y {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let eye = GlobalTransform::from(Transform::from_translation(EYE).looking_to(looking, up));
        let lens = bevy::math::proj::perspective_infinite_reverse(FOV, ASPECT, 0.1);
        let sight = HazeSight::of(lens, &eye, 0.0);
        assert_eq!(
            sight.crosses(Vec2::from(low), Vec2::from(high)),
            crossed,
            "a bank {what}"
        );
    }

    // A bank a hundred metres across each way from its middle, seen a hundred metres through
    // its thickest air, a third of it left ten metres up.
    let over = |outlines: &[Vec<Pos<Meters>>], edge: f32| {
        let pieces = GroundPiece::covered_by(outlines);
        let [piece] = pieces.as_slice() else {
            panic!("ground of one piece");
        };
        let corner = |at: Pos<Meters>| Vec2::new(at.x as f32, at.y as f32);
        HazeBank {
            within: HazeBox {
                low: corner(piece.bounds().min()),
                high: corner(piece.bounds().max()),
                floor: 0.0,
                fall: 10.0,
                thickest: SIGHT_LENGTHS / 100.0,
                edge,
                glow: Vec3::ZERO,
            },
            shape: HazeShape::of(piece),
        }
    };
    let from_to = |low: (f64, f64), high: (f64, f64)| {
        let ends = [Pos::new(low.0, low.1), Pos::new(high.0, high.1)];
        corners(Rect::from_points(ends)).to_vec()
    };
    let whole = from_to((-100.0, -100.0), (100.0, 100.0));
    let bank = over(std::slice::from_ref(&whole), 0.0);
    let level = bank.crossed(Vec3::ZERO, Vec3::X * 100.0);
    assert!(
        (level - SIGHT_LENGTHS).abs() < 0.01,
        "an eye inside sees its sight, level through the thickest air: {level}"
    );
    let climbing = bank.crossed(Vec3::ZERO, Vec3::new(80.0, 60.0, 0.0));
    assert!(
        climbing < level / 3.0,
        "and farther along a line that climbs: {climbing}"
    );
    let above = Vec3::Y * 80.0;
    let across = bank.crossed(above, above + Vec3::X * 100.0);
    let down = bank.crossed(above, Vec3::X * 60.0);
    assert!(
        across < 0.01 && down > 0.3 && down < level,
        "an eye above looks through none of it at a hilltop across, and through all of it \
         down onto its floor: {across}, {down}"
    );
    let beside = Vec3::X * 150.0;
    assert_eq!(
        (
            bank.crossed(beside, beside + Vec3::Z * 100.0),
            bank.crossed(beside, beside + Vec3::X * 100.0)
        ),
        (0.0, 0.0),
        "an eye beside it looks through none of it past it"
    );
    let into = bank.crossed(beside, Vec3::ZERO);
    assert!(
        (into - SIGHT_LENGTHS).abs() < 0.01,
        "and through what lies between it and what it looks at inside: {into}"
    );
    let soft = over(&[whole], 50.0);
    assert!(
        soft.crossed(beside, Vec3::X * 90.0) < bank.crossed(beside, Vec3::X * 90.0) / 5.0,
        "a bank thins out toward its sides"
    );

    // A bank bent round a corner, of two boxes laid side by side, its sides soft.
    let bent = over(
        &[
            from_to((-100.0, -100.0), (0.0, 100.0)),
            from_to((0.0, -100.0), (100.0, 0.0)),
        ],
        20.0,
    );
    let past_the_bend = bent.crossed(Vec3::new(30.0, 0.0, 90.0), Vec3::new(90.0, 0.0, 30.0));
    assert_eq!(
        past_the_bend, 0.0,
        "a line over the ground the bank bends round crosses none of it"
    );
    let through = bent.crossed(Vec3::new(-50.0, 0.0, -50.0), Vec3::new(50.0, 0.0, -50.0));
    assert!(
        (through - SIGHT_LENGTHS).abs() < 0.01,
        "and no gap shows where the pieces it is made of meet: {through}"
    );
}

/// The air an eye sees through is worked out round where it stands in the frame it is drawn, not
/// where it stood a frame before: the camera working it out stands with the eye, and the round
/// air it is worked out over stands centred under the eye, in every frame the eye moves, however
/// late in the frame the eye is placed and whatever they hang from. A step behind, a far eye
/// tilting over the world sees it through the air of another place, from the air's side: hazed
/// white, or with its liquids mirroring a dark sky. An eye drawn back far over the air's top has
/// its air worked out from within the air, under it, where the sky shows.
#[test]
fn the_air_is_worked_out_where_the_eye_stands_in_every_frame_it_moves() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        TransformPlugin,
        FlatAirPlugin,
    ))
    .init_resource::<EyePlaced>()
    .add_systems(PostUpdate, place_eye.before(TransformSystems::Propagate));
    let world = app.world_mut();
    let root = world.spawn(Transform::from_xyz(-4.0e6, 0.0, -4.0e6)).id();
    let atmosphere = Atmosphere::earth(Handle::default());
    let (floor, top) = (atmosphere.inner_radius, atmosphere.outer_radius);
    let deep = Vec3::new(0.0, -floor, 0.0);
    let worker = world.spawn((Transform::default(), ChildOf(root))).id();
    let round = world
        .spawn((Transform::from_translation(deep), atmosphere, ChildOf(root)))
        .id();
    world.spawn((
        Transform::default(),
        FlatAir {
            from: worker,
            air: round,
        },
        Eye,
    ));
    for stands in [
        Vec3::new(2880.0, 1.6e7, 1.1e7),
        Vec3::new(-3.3e5, 1.6e7, 1.2e7),
        Vec3::new(-6.8e5, 1.59e7, 1.21e7),
        Vec3::new(-6.8e5, 40.0, 1.21e7),
    ] {
        app.world_mut().resource_mut::<EyePlaced>().0 = stands;
        app.update();
        let at = |entity: Entity| {
            app.world()
                .get::<GlobalTransform>(entity)
                .expect("placed")
                .translation()
        };
        let (worked_at, centred) = (at(worker), at(round));
        assert!(
            worked_at.xz().distance(stands.xz()) < 1.0
                && if stands.y < NEAR_GROUND {
                    (worked_at.y - stands.y).abs() < 1.0
                } else {
                    worked_at.y > 0.0 && worked_at.y < top - floor
                },
            "the eye stands at {stands} and its air is worked out at {worked_at}"
        );
        assert!(
            centred.xz().distance(stands.xz()) <= AIR_CENTRED && centred.y == deep.y,
            "the eye stands at {stands} and the air it is worked out over is centred at {centred}"
        );
    }
}

/// How far along the ground from under the eye the air may stand centred.
const AIR_CENTRED: f32 = 256.0;
/// How high an eye near the ground stands at the most.
const NEAR_GROUND: f32 = 100.0;

#[derive(Component)]
struct Eye;

#[derive(Resource, Default)]
struct EyePlaced(Vec3);

fn place_eye(placed: Res<EyePlaced>, mut eyes: Query<&mut Transform, With<Eye>>) {
    for mut eye in &mut eyes {
        eye.translation = placed.0;
    }
}
