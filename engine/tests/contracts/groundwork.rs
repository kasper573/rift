use engine::core::ground::{GroundSize, Groundwork, Groundworks, Heightfield};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use testkit::HEIGHTS;

const SIZE: GroundSize = GroundSize {
    width: 64,
    height: 32,
};
/// Where the ground steps up, and by how much.
const STEP_AT: f64 = 32.0;
const STEP: f64 = 3.0;

/// Ground lying level but for a step up across its middle.
fn stepped() -> Heightfield {
    Heightfield::from_fn(SIZE, HEIGHTS, |column, _| {
        Meters(if f64::from(column) / 2.0 - 0.5 >= STEP_AT {
            STEP
        } else {
            0.0
        })
    })
}

/// The ground as played is its files with the groundwork laid on it worked in. A grade runs no
/// steeper along its path than it may, cutting and filling the ground under it by as much each,
/// lies flat across its width, and comes back to the ground as it lay over its shoulders. Of
/// two levels that overlap, the one laid later holds where both reach.
#[test]
fn groundwork_grades_the_ground_along_a_path_and_levels_it_inside_an_outline() {
    let files = stepped();
    let (width, shoulder, steepest) = (4.0, 3.0, 10.0_f32);
    let graded = Groundworks::over(
        &files,
        &[Groundwork::Grade {
            path: vec![Pos::new(4.0, 16.0), Pos::new(60.0, 16.0)],
            width: Meters(width),
            shoulder: Meters(shoulder),
            steepest: Degrees(steepest),
        }],
    )
    .expect("groundwork to work in")
    .heights();
    let rises = f64::from(steepest).to_radians().tan();
    let lies = |x: f64, y: f64| graded.whole(testkit::off()).height_at(Pos::new(x, y)).0;
    for x in (4..60).map(f64::from) {
        let climbs = (lies(x + 1.0, 16.0) - lies(x, 16.0)).abs();
        assert!(
            climbs <= rises + 0.002,
            "the way climbs {climbs} m over the metre from {x}, of {rises} m at the most"
        );
        for off in [-width / 2.0 + 0.5, width / 2.0 - 0.5] {
            assert!(
                (lies(x, 16.0 + off) - lies(x, 16.0)).abs() <= 0.002,
                "the way lies flat across its width at {x}"
            );
        }
        let past = 16.0 + width / 2.0 + shoulder + 1.0;
        assert_eq!(
            graded.whole(testkit::off()).height_at(Pos::new(x, past)),
            files.whole(testkit::off()).height_at(Pos::new(x, past)),
            "past its shoulders the ground lies as its files hold it"
        );
    }
    let (under, over) = (lies(STEP_AT - 6.0, 16.0), lies(STEP_AT + 6.0, 16.0));
    assert!(
        under > 0.2 && over < STEP - 0.2 && (under - (STEP - over)).abs() <= 0.1,
        "the step is filled under it by as much as it is cut over it: {under} m and {over} m"
    );

    let level = |from: f64, to: f64, height: f64, drops: bool| Groundwork::Level {
        outline: vec![
            Pos::new(from, 8.0),
            Pos::new(to, 8.0),
            Pos::new(to, 24.0),
            Pos::new(from, 24.0),
        ],
        height: Meters(height),
        skirt: Meters(2.0),
        drops,
    };
    let square = |from: f64, to: f64, height: f64| level(from, to, height, false);
    let levelled = Groundworks::over(&files, &[square(8.0, 24.0, 1.0), square(16.0, 30.0, 2.0)])
        .expect("groundwork to work in")
        .heights();
    assert_eq!(
        [12.0, 20.0, 28.0].map(|x| levelled.whole(testkit::off()).height_at(Pos::new(x, 16.0))),
        [Meters(1.0), Meters(2.0), Meters(2.0)],
        "each level holds its own ground, and the one laid later the ground both reach"
    );
    let raised = Groundworks::over(&files, &[level(8.0, 24.0, 2.0, true)])
        .expect("groundwork to work in")
        .heights();
    assert_eq!(
        [(8.0, 16.0), (24.0, 16.0), (16.0, 8.0), (16.0, 24.0)]
            .map(|(x, y)| raised.whole(testkit::off()).height_at(Pos::new(x, y))),
        [Meters(2.0); 4],
        "the ground on the outline of a level over lower ground lies at its height, on every \
         side alike"
    );
}
