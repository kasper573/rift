//! Costs that follow the scene and never the area: each test sets the same local scene in a small
//! area and far out in one over a million times larger, and holds what the same reads cost to the
//! same.

use bevy::prelude::{Dir3, Ray3d, Vec3};
use engine::core::ground::{
    GroundHeight, GroundHeld, GroundSize, Heightfield, SAMPLES_PER_METER, TILE_PIXELS,
};
use engine::core::math::Pos;
use engine::core::render::RenderOrigin;
use engine::core::render::camera::ground_hit;
use engine::core::units::Meters;
use engine::systems::area;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, path};

/// How far out in the larger area each scene is set: whole small areas from its corner, so the
/// scene lies on the levels of both alike.
const FAR: u32 = SMALL * 100_000;
const SMALL: u32 = 4096;
const LARGE: u32 = 1 << 30;

#[test]
fn ground_read_the_same_way_costs_the_same_however_large_its_area_and_far_out_the_scene() {
    let cost = |side: u32, far: u32| -> (u8, GroundHeld) {
        let size = GroundSize {
            width: side,
            height: side,
        };
        let from = far * SAMPLES_PER_METER;
        let mut laid = Heightfield::new(size, HEIGHTS);
        // A hill said sample by sample, and a ridge said three levels up beside it.
        laid.set_samples((from + 700, from + 700), 300, 300, |column, row| {
            Some(Meters(f64::from((column + row) % 40) * 0.1))
        });
        for column in 40..60 {
            laid.put_on(3, (from >> 3) + column, (from >> 3) + 150, {
                GroundHeight::of(Meters(12.0))
            });
        }
        let content = Game::new()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .ground("field", &laid)
            .hero("field", 1.0, 1.0)
            .load_to_play();
        let field = content
            .by_path::<area::AreaDef>(&path("area", "field"))
            .expect("the area loads");
        let heights = &area::load(&content, field).heights;
        let corner = f64::from(far);
        heights.window(0, (i64::from(from) + 600, i64::from(from) + 600), 500, 500);
        for step in 0..400 {
            heights.height_at(Pos::new(corner + 150.0 + f64::from(step), corner + 600.0));
        }
        let above = Pos::new(corner + 300.0, corner + 300.0);
        let origin = RenderOrigin::around(above);
        let heading = Dir3::new(Vec3::new(0.6, -0.3, 0.7)).expect("a heading");
        let ray = Ray3d::new(origin.world_point(above, Meters(60.0)), heading);
        ground_hit(heights, size.bounds(), origin.ray(ray)).expect("the ray lands");
        (heights.top(), heights.held())
    };
    let (small_top, small) = cost(SMALL, 0);
    let (large_top, large) = cost(LARGE, FAR);
    let levels = usize::from(large_top - small_top);
    assert_eq!(
        large.blocks, small.blocks,
        "the same reads work out the same blocks of ground"
    );
    assert_eq!(
        large.tiles,
        small.tiles + levels,
        "and read the same tiles, and one more over the scene for each level more"
    );
    let tile = u64::from(TILE_PIXELS + 1).pow(2) * size_of::<GroundHeight>() as u64;
    assert!(
        large.bytes.0 <= small.bytes.0 + levels as u64 * tile,
        "keeping {} bytes where the small area keeps {}",
        large.bytes.0,
        small.bytes.0
    );
}
