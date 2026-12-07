use engine::core::audio::soundscape::SoundscapeChannel;
use engine::core::ground::{GroundSize, PaintMap, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::GROUND_ORIGIN;
use engine::systems::area::{self, AreaDef, ground_sound};
use serde_json::json;
use testkit::{Game, Map, path};

const WIDE: u32 = 400;
const DEEP: u32 = 64;
const MOSS_FROM: f64 = 200.0;
const REACH: f64 = 20.0;
const WIND: &str = "sound/wind.wav";

#[test]
fn a_terrain_is_heard_where_it_lies_as_loud_as_the_ground_near_the_listener_it_covers() {
    let paint = PaintMap::from_fn(
        GroundSize {
            width: WIDE,
            height: DEEP,
        },
        |column, _| u8::from(f64::from(column / SAMPLES_PER_METER) >= MOSS_FROM) * 2,
    );
    let content = Game::new()
        .terrains()
        .file(WIND, testkit::wav())
        .row(
            "terrain",
            "moss",
            json!({
                "name": "Moss",
                "color": [70, 110, 60, 255],
                "surface": path("surface", testkit::TURF),
                "sounds": { "reach": REACH, "channels": [{ "channel": 7, "file": WIND, "volume": 0.5 }] },
                "walk": "walkable",
            }),
        )
        .area("wilds", &Map::open(WIDE as usize, DEEP as usize), json!([]))
        .edit("area", "wilds", |row| {
            row["terrains"] = json!([
                path("terrain", testkit::TURF),
                path("terrain", testkit::ROCK),
                path("terrain", "moss"),
            ]);
        })
        .tiles("wilds", area::PAINT, &paint)
        .hero("wilds", 4.0, 32.0)
        .load();
    let wilds = content
        .by_path::<AreaDef>(&path("area", "wilds"))
        .expect("the wilds");
    let area = area::load(&content, wilds);
    let heard = |x: f64| {
        let at = Pos::new(GROUND_ORIGIN.x + x, GROUND_ORIGIN.y + 32.0);
        let zones = ground_sound::ground_zones(
            area,
            &content,
            &ground_sound::ground_heard(area, &content, at),
        );
        let layers: Vec<_> = zones.iter().flat_map(|zone| &zone.layers).collect();
        assert!(
            layers
                .iter()
                .all(|layer| layer.channel == SoundscapeChannel(7)
                    && layer.src.as_str() == WIND
                    && layer.volume == 0.5),
            "only the moss's wind, on its channel at its volume: {layers:?}"
        );
        layers.iter().map(|layer| layer.share).sum::<f32>()
    };

    assert_eq!(
        heard(MOSS_FROM - REACH - 2.0),
        0.0,
        "out of reach of the moss"
    );
    assert_eq!(heard(MOSS_FROM + REACH + 2.0), 1.0, "all round on the moss");
    let edge = heard(MOSS_FROM);
    assert!(
        (0.4..=0.6).contains(&edge),
        "half heard on the line between turf and moss: {edge}"
    );
    let steps: Vec<f32> = (0..=8)
        .map(|step| heard(MOSS_FROM - REACH + f64::from(step) * REACH / 4.0))
        .collect();
    assert!(
        steps.windows(2).all(|pair| pair[0] <= pair[1]),
        "louder the nearer the listener stands to the moss: {steps:?}"
    );
}
