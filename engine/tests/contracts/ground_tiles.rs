use engine::core::ground::{GROUND_TILES, GroundSize, Heightfield};
use engine::core::math::Pos;
use engine::core::units::{Bytes, GROUND_ORIGIN, Meters};
use engine::systems::area::{self, AreaDef};
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, path};

#[test]
fn the_grounds_a_process_reads_keep_no_more_of_their_tiles_than_the_pool_may_however_many_there_are()
 {
    let size = GroundSize {
        width: 2048,
        height: 2048,
    };
    let fields: Vec<String> = (0..8).map(|field| format!("field{field}")).collect();
    let content = (fields.iter().zip(1u32..))
        .fold(Game::new(), |game, (name, slope)| {
            let heights = Heightfield::from_fn(size, HEIGHTS, |column, row| {
                Meters(f64::from((column * slope + row) % 1500) * 0.01)
            });
            (game.area_of_size(name, size, &Map::open(1, 1), json!([]))).ground(name, &heights)
        })
        .hero("field0", 1.0, 1.0)
        .load_to_play();
    let grounds: Vec<&Heightfield> = (fields.iter())
        .map(|name| {
            let id = (content.by_path::<AreaDef>(&path("area", name))).expect("the field loads");
            &area::load(&content, id).heights
        })
        .collect();

    GROUND_TILES.bound(Bytes(1));
    for ground in &grounds {
        ground
            .whole(testkit::off())
            .height_at(Pos::new(GROUND_ORIGIN.x + 700.0, GROUND_ORIGIN.y + 300.0));
    }
    let kept: Vec<usize> = grounds.iter().map(|ground| ground.held().tiles).collect();
    GROUND_TILES.bound(Bytes(0));

    assert_eq!(
        kept,
        vec![0; fields.len()],
        "a ground nobody reads any longer keeps tiles past what the pool may hold"
    );
}
