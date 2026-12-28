use engine::core::audio::soundscape::{SoundLayer, SoundSource};
use engine::core::content::Content;
use engine::core::ground::{GroundSize, LiquidSurface, PaintMap, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::systems::GameSettings;
use engine::systems::area::soundscape::{self, GROUND, HeardAround, LIQUIDS, PLACES, PROPS};
use engine::systems::area::{self, Area, AreaDef, AreaId, TerrainDef};
use serde_json::json;
use testkit::{Game, HEIGHTS, Map, POND, path};

const WIDE: u32 = 400;
const DEEP: u32 = 64;
const MOSS_FROM: f64 = 200.0;
const REACH: f64 = 20.0;
const WIND: &str = "sound/wind.wav";
const SQUELCH: &str = "squelch";

#[test]
fn a_terrain_is_heard_where_it_lies_as_loud_as_the_ground_near_the_listener_it_covers() {
    let (content, wilds) = turf_and_moss();
    let area = area::load(&content, wilds);
    let heard = |x: f64| {
        let at = Pos::new(GROUND_ORIGIN.x + x, GROUND_ORIGIN.y + 32.0);
        let around = heard_round(area, &content, at);
        let zones = soundscape::zones(area, &content, &around, |_| 1.0);
        let layers: Vec<_> = zones.iter().flat_map(|zone| &zone.layers).collect();
        assert!(
            layers.iter().all(|layer| layer.channel.source == GROUND
                && layer.channel.layer == SoundLayer::Detail
                && layer.src.as_str() == WIND
                && layer.volume == 0.5),
            "only the moss's wind, on its layer at its volume: {layers:?}"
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

/// A frame neither reads a file of the paint for what is stepped on or heard nor stays wrong about it:
/// what it missed is read beside it, and then it tells the ground as it lies.
#[test]
fn what_the_ground_sounds_like_is_told_on_a_frame_without_reading_a_file_of_it() {
    let (content, wilds) = turf_and_moss();
    let area = area::load(&content, wilds);
    let on_moss = Pos::new(
        GROUND_ORIGIN.x + MOSS_FROM + REACH + 2.0,
        GROUND_ORIGIN.y + 32.0,
    );
    let step = |terrain: &str| {
        let terrain = content.by_path::<TerrainDef>(&path("terrain", terrain));
        terrain.expect("the terrain").get(&content).footstep
    };
    let stepped = || area.at_hand().footstep_at(on_moss);
    let before = area.paint.held().tiles;

    stepped();
    HeardAround::of(area, &content, on_moss);
    assert_eq!(
        area.paint.held().tiles,
        before,
        "nothing of the paint is read"
    );
    assert!(area.missed_any(), "what is missing is noted");

    while area.missed_any() {
        area.work_out_missed(testkit::off());
        stepped();
        HeardAround::of(area, &content, on_moss);
    }
    assert_eq!(stepped(), Some(step("moss")));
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
        .prop("forge", json!([]))
        .edit("prop", "forge", |forge| {
            forge["sound"] = json!({ "sound": HAMMER, "volume": 0.7, "reach": 8.0 });
        })
        .area(
            "meadow",
            &Map::open(100, 40),
            json!([{ "type": "thing", "prop": path("prop", "forge"), "at": { "x": FORGE.x, "y": FORGE.y } }]),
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
    let heard = |at: Pos<Meters>, source: SoundSource| -> Option<(String, f32, f32)> {
        let around = heard_round(area, &content, at);
        soundscape::zones(area, &content, &around, |_| 1.0)
            .iter()
            .filter(|zone| {
                zone.layers
                    .iter()
                    .all(|layer| layer.channel.source == source)
            })
            .find_map(|zone| {
                let heard = zone.heard_from(at, &hearing)?;
                let layer = zone.layers.first()?;
                Some((layer.src.as_str().to_owned(), layer.volume, heard.proximity))
            })
    };
    let lapping = |x: f64| heard(Pos::new(x, 20.0), LIQUIDS);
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

    let hammering = |x: f64| heard(Pos::new(x, FORGE.y), PROPS);
    assert_eq!(hammering(FORGE.x + 10.0), None, "out of reach of the forge");
    let (src, volume, at_hand) = hammering(FORGE.x).expect("the forge is heard");
    let (_, _, a_way_off) = hammering(FORGE.x + 5.0).expect("the forge is heard");
    assert_eq!((src.as_str(), volume), (HAMMER, 0.7));
    assert!(at_hand > a_way_off, "louder the nearer the forge");
}

/// Two terrains, a place and the whole of an area all sound in the background: the terrains' winds
/// give way to each other where they meet and the area's own sound to the place's, and what the
/// ground sounds like is heard whole under both.
#[test]
fn sounds_give_way_on_a_layer_to_those_of_their_own_kind_alone() {
    const AIR: &str = "sound/air.wav";
    const TOWN: &str = "sound/town.wav";
    let sounding = |color: [u8; 4], src: &str| {
        json!({
            "color": color,
            "footstep": path("sound", testkit::STEP),
            "sounds": [{ "sound": src, "reach": REACH }],
        })
    };
    let sand = "sound/sand.wav";
    let size = GroundSize {
        width: 100,
        height: 40,
    };
    let paint = PaintMap::from_fn(size, |column, _| u8::from(column / SAMPLES_PER_METER >= 50));
    let content = [WIND, sand, AIR, TOWN]
        .into_iter()
        .fold(Game::new().terrains(), |game, src| {
            game.file(src, testkit::wav())
        })
        .row("terrain", "snow", sounding([240, 240, 250, 255], WIND))
        .row("terrain", "desert", sounding([220, 200, 140, 255], sand))
        .area(
            "wilds",
            &Map::open(100, 40),
            json!([
                { "type": "place", "sounds": [{ "sound": AIR }] },
                {
                    "type": "place",
                    "outlines": [[
                        { "x": 40.0, "y": 10.0 },
                        { "x": 60.0, "y": 10.0 },
                        { "x": 60.0, "y": 30.0 },
                        { "x": 40.0, "y": 30.0 }
                    ]],
                    "sounds": [{ "sound": TOWN }]
                }
            ]),
        )
        .edit("area", "wilds", |row| {
            row["terrains"] =
                json!({ "0": path("terrain", "snow"), "1": path("terrain", "desert") });
        })
        .tiles("wilds", area::PAINT, &paint)
        .hero("wilds", 4.0, 20.0)
        .load();
    let wilds = content
        .by_path::<AreaDef>(&path("area", "wilds"))
        .expect("the wilds");
    let area = area::load(&content, wilds);
    let hearing = content.built::<GameSettings>().hearing;
    let at = Pos::new(50.0, 20.0);
    let around = heard_round(area, &content, at);
    let zones = soundscape::zones(area, &content, &around, |_| 1.0);
    let of = |src: &str| {
        let zone = zones
            .iter()
            .find(|zone| zone.layers.iter().any(|layer| layer.src.as_str() == src))
            .unwrap_or_else(|| panic!("{src} is heard: {zones:?}"));
        assert!(zone.heard_from(at, &hearing).is_some(), "{src} is heard");
        (zone.gives_way, zone.layers[0].channel)
    };
    let [snow, desert, air, town] = [WIND, sand, AIR, TOWN].map(of);
    assert_eq!(snow, desert, "the winds share their layer");
    assert_eq!(air.1, town.1, "so do the places");
    assert_ne!(snow.1, town.1, "a place's sounds leave the ground's be");
    assert_eq!(
        (air.0, town.0),
        (true, false),
        "the whole area's sound yields to a place's"
    );
    assert_eq!(town.1.source, PLACES);
}

/// A ground of turf in the west and of moss, which the wind is heard over, from [`MOSS_FROM`] on.
fn turf_and_moss() -> (Content, AreaId) {
    let paint = PaintMap::from_fn(
        GroundSize {
            width: WIDE,
            height: DEEP,
        },
        |column, _| u8::from(f64::from(column / SAMPLES_PER_METER) >= MOSS_FROM) * 2,
    );
    let content = Game::new()
        .terrains()
        .clip(SQUELCH, testkit::wav())
        .file(WIND, testkit::wav())
        .row(
            "terrain",
            "moss",
            json!({
                "color": [70, 110, 60, 255],
                "footstep": path("sound", SQUELCH),
                "sounds": [{ "sound": WIND, "volume": 0.5, "reach": REACH, "layer": "detail" }],
            }),
        )
        .area("wilds", &Map::open(WIDE as usize, DEEP as usize), json!([]))
        .edit("area", "wilds", |row| {
            row["terrains"] = json!({ "0": path("terrain", testkit::TURF), "1": path("terrain", testkit::ROCK), "2": path("terrain", "moss") });
        })
        .tiles("wilds", area::PAINT, &paint)
        .hero("wilds", 4.0, 32.0)
        .load_to_play();
    let wilds = content.by_path::<AreaDef>(&path("area", "wilds"));
    let wilds = wilds.expect("the wilds");
    (content, wilds)
}

/// What is heard round `at` once all it is told by is in memory, as a listener who stays hears it.
fn heard_round(area: &Area, content: &Content, at: Pos<Meters>) -> HeardAround {
    loop {
        let heard = HeardAround::of(area, content, at);
        if !area.missed_any() {
            return heard;
        }
        area.work_out_missed(testkit::off());
    }
}
