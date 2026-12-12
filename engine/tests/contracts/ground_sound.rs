use engine::core::audio::soundscape::SoundscapeChannel;
use engine::core::ground::{GroundSize, LiquidSurface, PaintMap, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::systems::GameSettings;
use engine::systems::area::soundscape::{self, HeardAround, PROP_CHANNEL};
use engine::systems::area::{self, AreaDef, ground_sound};
use engine::systems::liquid::sound::LIQUID_CHANNEL;
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, path};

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

/// A lake over the east of a meadow and a forge in its west are heard without a sound being
/// placed for either: the lake from the spot of its shore nearest the listener, the forge from
/// where it stands, each louder the nearer the listener comes and not at all past its reach.
#[test]
fn a_liquid_is_heard_from_its_nearest_shore_and_a_prop_from_where_it_stands() {
    const SHORE: f64 = 60.0;
    const LAPS: &str = "sound/laps.wav";
    const HAMMER: &str = "sound/hammer.wav";
    const FORGE: Pos<Meters> = Pos::new(10.0, 20.0);
    let size = GroundSize {
        width: 100,
        height: 40,
    };
    let lake = LiquidSurface::from_fn(size, HEIGHTS, |column, _| {
        Meters(if f64::from(column) / 2.0 >= SHORE {
            1.0
        } else {
            0.0
        })
    });
    let content = Game::new()
        .file(LAPS, testkit::wav())
        .file(HAMMER, testkit::wav())
        .prop("forge", json!({ "type": "none" }))
        .edit("prop", "forge", |forge| {
            forge["sound"] = json!({ "file": HAMMER, "volume": 0.7, "reach": 8.0 });
        })
        .area(
            "meadow",
            &Map::open(100, 40),
            json!([{ "type": "prop", "prop": path("prop", "forge"), "at": { "x": FORGE.x, "y": FORGE.y } }]),
        )
        .liquid("meadow", &lake)
        .edit("liquid", POND, |pond| {
            pond["sounds"] = json!({ "still": LAPS, "reach": 16.0 });
        })
        .hero("meadow", 4.0, 20.0)
        .load();
    let meadow = content
        .by_path::<AreaDef>(&path("area", "meadow"))
        .expect("the meadow");
    let area = area::load(&content, meadow);
    let hearing = content.built::<GameSettings>().hearing;
    let heard = |at: Pos<Meters>, channel: SoundscapeChannel| -> Option<(String, f32, f32)> {
        let around = HeardAround::of(area, &content, at);
        soundscape::zones(area, &content, &around, |_| 1.0)
            .iter()
            .filter(|zone| zone.layers.iter().all(|layer| layer.channel == channel))
            .find_map(|zone| {
                let heard = zone.heard_from(at, &hearing)?;
                let layer = zone.layers.first()?;
                Some((layer.src.as_str().to_owned(), layer.volume, heard.proximity))
            })
    };
    let lapping = |x: f64| heard(Pos::new(x, 20.0), LIQUID_CHANNEL);
    assert_eq!(lapping(SHORE - 20.0), None, "out of reach of the lake");
    let nearing: Vec<f32> = [12.0, 8.0, 4.0, 0.0]
        .map(|off| {
            let (src, _, proximity) = lapping(SHORE - off).expect("the lake is heard");
            assert_eq!(src, LAPS);
            proximity
        })
        .to_vec();
    assert!(
        nearing.windows(2).all(|pair| pair[0] < pair[1]),
        "louder the nearer its shore: {nearing:?}"
    );
    assert_eq!(
        lapping(SHORE + 15.0).map(|(_, _, proximity)| proximity),
        Some(1.0),
        "all of it out on the lake"
    );

    let hammering = |x: f64| heard(Pos::new(x, FORGE.y), PROP_CHANNEL);
    assert_eq!(hammering(FORGE.x + 10.0), None, "out of reach of the forge");
    let (src, volume, at_hand) = hammering(FORGE.x).expect("the forge is heard");
    let (_, _, a_way_off) = hammering(FORGE.x + 5.0).expect("the forge is heard");
    assert_eq!((src.as_str(), volume), (HAMMER, 0.7));
    assert!(at_hand > a_way_off, "louder the nearer the forge");
}
