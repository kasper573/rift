use engine::systems::area::stages::{COVER, PROP};
use std::io;
use std::sync::Arc;

use bevy::math::{DVec3, Vec2, Vec3};
use engine::core::content::{
    Content, ContentFolder, ContentProblem, FileHash, FileVersion, FolderEntry, FolderReader,
    LoadPurpose, LoadReport, LoadWarnings, MemoryFolder, SETTINGS_FILE, gltf, load, write,
};
use engine::core::ground::{
    self as ground, Air, AirWarmth, BedPoint, DrawnBody, DrawnLiquid, DrawnLiquids, GroundGrid,
    GroundHeight, GroundSize, GroundValue, Groundwork, Groundworks, Heightfield, LaidGround,
    LaidPaint, LiquidLevel, LiquidMap, LiquidSurface, MadeTerrainRule, MadeTerrains, PaintMap,
    PaintNames, PaintedOver, RainMap, RainShare, Relief, TILE_PIXELS, TileAt, TileKey, WarmthMap,
    Ways, painted_over,
};
use engine::core::math::{Pos, Rect, Size, Within};
use engine::core::units::{Celsius, Degrees, GROUND_ORIGIN, MeterSize, Meters};
use engine::systems::area::{self, AreaDef, AreaId, PropDef, PropPlacement, StoodLight};
use engine::systems::player;
use serde_json::{Value, json};
use testkit::{
    Game, HEIGHTS, Map, POND, box_footprint, box_glb, chain, one_of_each, path, png, roof_glb,
    round_footprint, strewn_over, told,
};

use crate::support::game;

/// The roughness, in thousandths, rough ground is made with, and how gently a gentle shore rises.
const ROUGH: u16 = 10;
const GENTLE: f64 = 0.005;

/// The first tile of the finest level of a ground.
const FIRST: TileKey = TileKey {
    level: 0,
    column: 0,
    row: 0,
};

/// The one tile of a ground up to a tile wide, as its file holds it.
fn tile(heights: &Heightfield) -> Vec<u8> {
    heights
        .encode_tile(FIRST)
        .expect("they read")
        .expect("heights that aren't flat")
        .to_vec()
}

/// Eight metres square, flat in the west, rising half a metre per metre through the middle and
/// two metres per metre in the east.
fn hill() -> Heightfield {
    Heightfield::from_fn(
        GroundSize {
            width: 8,
            height: 8,
        },
        HEIGHTS,
        |column, _| {
            let x = f64::from(column) / f64::from(ground::SAMPLES_PER_METER) + GROUND_ORIGIN.x;
            Meters(match x {
                x if x <= 4.0 => 0.0,
                x if x <= 6.0 => (x - 4.0) * 0.5,
                x => 1.0 + (x - 6.0) * 2.0,
            })
        },
    )
}

#[test]
fn the_ground_walks_where_it_is_flat_enough_and_painted_walkable() {
    let map = Map::of(&[
        "........", "........", "........", "...#....", "........", "........", "........",
        "........",
    ]);
    let content = game()
        .area("hill", &map, json!([]))
        .ground("hill", &hill())
        .load();
    let hill = area::load(&content, area_id(&content, "hill"));
    let walks = |x: f64, y: f64| hill.whole(testkit::off()).walk().walkable(Pos::new(x, y));

    assert!(walks(2.0, 2.0), "flat ground");
    assert!(walks(4.0, 2.0), "a gentle slope");
    assert!(!walks(6.0, 2.0), "a slope past the area's max");
    assert!(
        !walks(3.0, 3.0),
        "ground painted with a material that blocks"
    );
    let halfway = hill
        .heights
        .whole(testkit::off())
        .height_at(Pos::new(5.0, 1.0));
    assert!((halfway.0 - 0.5).abs() < 0.001, "{halfway:?}");
}

#[test]
fn a_props_footprint_blocks_the_ground_under_it_and_a_scatter_strews_the_same_props_for_its_seed_clear_of_what_stands()
 {
    let hut = |x: f64, y: f64| -> Rect<Meters> {
        Rect::new(Pos::new(x - 1.5, y - 1.0), Size::new(3.0, 2.0))
    };
    let huts = [hut(2.0, 2.0), hut(5.5, 5.5)];
    let field = |strewn: &[&str], with_huts: bool| {
        let strewn: Vec<String> = strewn.iter().map(|name| path("prop", name)).collect();
        let mut scene = vec![
            json!({ "type": "thing", "prop": path("prop", "boulder"), "at": { "x": 4.0, "y": 4.0 } }),
            json!({ "type": "thing", "prop": path("prop", "tuft"), "at": { "x": 1.0, "y": 6.0 } }),
            strewn_over(
                json!({ "props": strewn, "per_square_meter": 0.5 }),
                [-0.5, -0.5, 8.0, 8.0],
                7,
            ),
        ];
        if with_huts {
            scene.push(json!({ "type": "thing", "name": "shed", "use": { "title": "Shed" }, "at": { "x": 5.5, "y": 5.5 }, "prop": path("prop", "hut") }));
            scene.push(json!({ "type": "thing", "prop": path("prop", "hut"), "at": { "x": 2.0, "y": 2.0 } }));
        }
        game()
            .prop("boulder", round_footprint(0.4))
            .prop("tuft", json!([]))
            .prop("pebble", round_footprint(0.3))
            .prop("hut", box_footprint(3.0, 2.0))
            .area("field", &Map::open(8, 8), json!(scene))
    };
    let content = field(&["tuft"], false).load();
    let field_area = area::load(&content, area_id(&content, "field"));

    assert!(
        !field_area
            .whole(testkit::off())
            .walk()
            .walkable(Pos::new(4.0, 4.0))
    );
    assert!(
        field_area
            .whole(testkit::off())
            .walk()
            .walkable(Pos::new(5.0, 4.0))
    );
    assert!(
        field_area
            .whole(testkit::off())
            .walk()
            .walkable(Pos::new(1.0, 6.0)),
        "a tuft takes no ground"
    );
    let region = Rect::new(GROUND_ORIGIN, Size::new(8.0, 8.0));
    let strewn_field = field_area.props_within(field_area.size.bounds());
    assert!(strewn_field.iter().all(|prop| region.contains(prop.at)));

    let again = field(&["tuft"], false).load();
    let again = area::load(&again, area_id(&again, "field"));
    assert_eq!(
        again.props_within(again.size.bounds()),
        strewn_field,
        "the same seed strews alike"
    );

    let open = field(&["tuft", "pebble"], false).load();
    let open = area::load(&open, area_id(&open, "field"));
    let built = field(&["tuft", "pebble"], true).load();
    let reach = |placed: &PropPlacement| {
        let pebble = built.by_path::<PropDef>(&path("prop", "pebble"));
        if Some(placed.prop) == pebble {
            0.3 * placed.scale
        } else {
            0.0
        }
    };
    let apart = |placed: &PropPlacement| {
        huts.iter()
            .map(|hut| {
                let dx = (hut.min_x() - placed.at.x)
                    .max(placed.at.x - hut.max_x())
                    .max(0.0);
                let dy = (hut.min_y() - placed.at.y)
                    .max(placed.at.y - hut.max_y())
                    .max(0.0);
                (dx * dx + dy * dy).sqrt()
            })
            .fold(f64::INFINITY, f64::min)
            - f64::from(reach(placed))
    };
    let strewn = open.props_within(open.size.bounds())[2..].to_vec();
    let built_field = area::load(&built, area_id(&built, "field"));
    let kept = built_field.props_within(built_field.size.bounds());
    let kept = kept[2..kept.len() - 1].to_vec();
    let mut left = strewn.iter();
    for placed in &kept {
        assert!(
            left.any(|open| open == placed),
            "what stands clear is strewn as on open ground, in order: {placed:?}"
        );
    }
    assert!(
        kept.iter().all(|placed| apart(placed) > 0.0),
        "nothing is strewn on a placed prop's or an object's ground"
    );
    let left_out: Vec<_> = strewn
        .iter()
        .filter(|placed| !kept.contains(placed))
        .collect();
    assert!(
        !left_out.is_empty(),
        "the huts stand where the scatter strews"
    );
    assert!(
        left_out.iter().all(|placed| apart(placed) < 0.01),
        "only what would stand on that ground is left out: {left_out:?}"
    );
}

/// A prop snapping to the ground rests on what lies under it, its shape as it is: out of a floor
/// it is placed inside onto the floor's top, on bare ground where nothing else lies, and along a
/// slope, lifted until no part of it sinks in. A prop afloat stands on the liquid's surface where
/// liquid lies, and on the ground where it is dry.
#[test]
fn a_prop_stands_on_the_ground_under_it_sunk_or_raised_as_placed_snapped_along_its_slope_or_afloat()
{
    let floor = box_glb(Vec3::new(3.0, 0.3, 3.0), "stone", [1.0; 4]);
    let shine = box_glb(Vec3::new(1.0, 0.05, 1.0), "light", [1.0; 4]);
    let eave = roof_glb(Vec2::new(1.6, 1.6), 2.5, "tiles", [1.0; 4]);
    let content = game()
        .prop_of("floor", floor, json!({ "footprint": [] }))
        .prop_of("eave", eave, json!({ "footprint": [] }))
        .prop_of("shine", shine, json!({ "footprint": [], "stands": "snap" }))
        .area(
            "hill",
            &Map::open(8, 8),
            json!([
                { "type": "thing", "prop": path("prop", "floor"), "at": { "x": 2.0, "y": 2.0 } },
                { "type": "thing", "prop": path("prop", "shine"), "at": { "x": 2.0, "y": 2.0 } },
                { "type": "thing", "prop": path("prop", "shine"), "at": { "x": 2.0, "y": 6.0 } },
                { "type": "thing", "prop": path("prop", "shine"), "at": { "x": 5.0, "y": 6.0 } },
                { "type": "thing", "prop": path("prop", "eave"), "at": { "x": 3.2, "y": 4.4 } },
                { "type": "thing", "prop": path("prop", "shine"), "at": { "x": 3.2, "y": 4.4 } },
            ]),
        )
        .ground("hill", &hill())
        .load();
    let hill_area = area::load(&content, area_id(&content, "hill"));
    let on = hill_area.whole(testkit::off());
    let stands = |index: usize| {
        let placed = hill_area.placed_props().nth(index).expect("a placed prop");
        hill_area
            .snap_surfaces()
            .stand((on.heights, on.liquid), placed)
    };
    let slope = Vec3::new(-0.5, 1.0, 0.0).normalize();
    for (index, foot, up, case) in [
        (
            1,
            0.3,
            Vec3::Y,
            "out of the floor it is placed inside, onto its top",
        ),
        (2, 0.0, Vec3::Y, "on bare ground"),
        (
            3,
            0.5,
            slope,
            "along the slope, at the ground under its middle",
        ),
        (
            5,
            0.0,
            Vec3::Y,
            "on the ground under a roof with no underside",
        ),
    ] {
        let stood = stands(index);
        assert!(
            (stood.foot.0 as f32 - foot).abs() < 0.02,
            "a snapping prop rests {case}: its foot at {}, not {foot}",
            stood.foot.0
        );
        assert!(
            (stood.rotation * Vec3::Y).angle_between(up) < 0.02,
            "a snapping prop rests {case}: its up {:?}, not {up:?}",
            stood.rotation * Vec3::Y
        );
    }
    {
        let floe = box_glb(Vec3::new(2.0, 0.4, 2.0), "ice", [1.0; 4]);
        let content = game()
            .prop("boulder", json!([]))
            .prop_of(
                "floe",
                floe,
                json!({ "footprint": [], "stands": "afloat" }),
            )
            .area(
                "hill",
                &Map::open(8, 8),
                json!([
                    { "type": "thing", "prop": path("prop", "boulder"), "at": { "x": 2.0, "y": 3.0 } },
                    { "type": "thing", "prop": path("prop", "boulder"), "at": { "x": 7.0, "y": 3.0 }, "lift": -1.5 },
                    { "type": "thing", "prop": path("prop", "boulder"), "at": { "x": 7.0, "y": 3.0 }, "lift": 0.5 },
                    { "type": "thing", "prop": path("prop", "floe"), "at": { "x": 2.0, "y": 3.0 } },
                    { "type": "thing", "prop": path("prop", "floe"), "at": { "x": 2.0, "y": 5.0 }, "lift": -0.3 },
                    { "type": "thing", "prop": path("prop", "floe"), "at": { "x": 7.0, "y": 3.0 } },
                ]),
            )
            .ground("hill", &hill())
            .liquid(
                "hill",
                &LiquidSurface::from_fn(hill().size(), HEIGHTS, |_, _| Meters(POND_SURFACE)),
            )
            .load();
        let hill_area = area::load(&content, area_id(&content, "hill"));
        let on = hill_area.whole(testkit::off());

        let standing: Vec<f32> = hill_area
            .placed_props()
            .map(|placed| {
                hill_area
                    .snap_surfaces()
                    .stand((on.heights, on.liquid), placed)
                    .foot
                    .0 as f32
            })
            .collect();
        let expected = [
            0.0,
            3.0 - 1.5,
            3.0 + 0.5,
            POND_SURFACE as f32,
            POND_SURFACE as f32 - 0.3,
            3.0,
        ];
        assert!(
            standing
                .iter()
                .zip(expected)
                .all(|(stands, ground)| (stands - ground).abs() < 0.01),
            "a prop stands on the ground, a sunk or raised one that far under or over it, and one \
             afloat on the liquid's surface where liquid lies, on the ground where it is dry: \
             {standing:?}, not {expected:?}"
        );
    }
}

/// How high the pond's surface stands over the hill: over its foot, under its top.
const POND_SURFACE: f64 = 2.0;

#[test]
fn a_walk_leads_to_every_point_the_ground_holds() {
    let rocks: Vec<Value> = [(2.0, 2.0), (5.5, 3.0), (3.0, 6.0), (6.5, 6.5), (1.0, 4.5), (4.2, 4.6)]
        .iter()
        .map(|(x, y)| json!({ "type": "thing", "prop": path("prop", "boulder"), "at": { "x": x, "y": y } }))
        .collect();
    let content = game()
        .prop("boulder", round_footprint(0.4))
        .area("field", &Map::open(9, 9), json!(rocks))
        .load();
    let field = area::load(&content, area_id(&content, "field"));
    let mesh = field.whole(testkit::off()).walk();
    let from = Pos::new(0.5, 0.5);
    assert!(mesh.walkable(from));
    let step = 0.1;
    let across = (9.0 / step) as i32;
    let held: Vec<Pos<Meters>> = (0..across)
        .flat_map(|column| (0..across).map(move |row| (column, row)))
        .map(|(column, row)| Pos::new(f64::from(column) * step - 0.5, f64::from(row) * step - 0.5))
        .filter(|&point| mesh.walkable(point) && mesh.connects(from, point))
        .collect();
    assert!(
        held.len() * 2 > (across * across) as usize,
        "most of the field is open ground: {} of {} points",
        held.len(),
        across * across
    );
    let unreachable: Vec<Pos<Meters>> = held
        .into_iter()
        .filter(|&point| mesh.route(from, point).is_none())
        .collect();
    assert!(unreachable.is_empty(), "{unreachable:?}");
}

#[test]
fn an_area_is_held_to_its_budgets_of_lights_and_props() {
    let scatter = |density: f32| {
        strewn_over(
            json!({ "props": [path("prop", "tuft")], "per_square_meter": density }),
            [-0.5, -0.5, 16.0, 16.0],
            1,
        )
    };
    let many = |prop: &str| -> Value {
        (0..513)
            .map(|i| f64::from(i % 14) + 1.0)
            .map(|x| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": x, "y": 2.0 } }))
            .collect()
    };
    let light = json!({
        "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0,
        "at": { "x": 0.0, "y": 1.0 }, "height": 2.0,
    });
    let game = || game().prop_of("lamp", testkit::glb(&[]), json!({ "light": light }));
    let cases: [(&str, Value); 3] = [
        ("too many lights", many("lamp")),
        ("too many props", json!([scatter(2.0)])),
        (
            "too many props",
            Value::Array((0..257).map(|_| scatter(1.95)).collect()),
        ),
    ];
    for (rule, modules) in cases {
        let report = game()
            .prop("tuft", json!([]))
            .area("meadow", &Map::open(16, 16), modules.clone())
            .try_load()
            .err()
            .expect("refused");
        assert!(rules(&report).contains(&rule), "{modules}: {report}");
    }

    let content = game()
        .prop("tuft", json!([]))
        .area("meadow", &Map::open(16, 16), json!([scatter(1.9)]))
        .load();
    let meadow = area::load(&content, area_id(&content, "meadow"));
    assert_eq!(meadow.props_within(meadow.size.bounds()).len(), 487);

    let turned = json!({
        "type": "thing", "prop": path("prop", "lamp"), "at": { "x": 8.0, "y": 8.0 },
        "turn": 90.0, "scale": 2.0,
    });
    let content = game()
        .area("meadow", &Map::open(16, 16), json!([turned]))
        .load();
    let meadow = area::load(&content, area_id(&content, "meadow"));
    let lit: Vec<(Pos<Meters>, Meters)> = meadow
        .parts
        .every::<StoodLight>()
        .into_iter()
        .map(|(_, lit)| (lit.light.at, lit.light.height))
        .collect();
    assert_eq!(
        lit,
        [(Pos::new(6.0, 8.0), Meters(4.0))],
        "a lamp's kind carries its light, which sits on the lamp as it is turned and sized"
    );
}

#[test]
fn fog_lies_over_the_ground_where_it_is_placed_no_thicker_than_the_game_lets_a_player_see_through()
{
    let bank = |x: f32, w: f32, sight: f32, moist_closer: f32| {
        json!({
            "type": "place",
            "outlines": [testkit::box_border([f64::from(x), 2.0, f64::from(w), 4.0])],
            "fog": {
                "sight": sight,
                "depth": 12.0,
                "edge": 1.0,
                "moist_closer": moist_closer,
                "rain_closer": 0.1,
                "shafts": [0.001, 0.004],
            },
        })
    };
    let content = game()
        .area(
            "meadow",
            &Map::open(16, 16),
            json!([bank(1.0, 6.0, 60.0, 0.2)]),
        )
        .load();
    let meadow = area::load(&content, area_id(&content, "meadow"));
    let lying: Vec<(Rect<Meters>, Meters, Meters, Meters)> = meadow
        .fogs()
        .map(|laid| {
            (
                laid.bank.over.bounds(),
                laid.bank.sight,
                laid.bank.depth,
                laid.floor,
            )
        })
        .collect();
    assert_eq!(
        lying,
        [(
            Rect::new(Pos::new(1.0, 2.0), Size::new(6.0, 4.0)),
            Meters(60.0),
            Meters(12.0),
            meadow
                .heights
                .whole(testkit::off())
                .height_at(Pos::new(3.0, 4.0)),
        )],
        "a bank lies on the lowest ground under it"
    );
    assert!(
        content.built::<LoadWarnings>().0.is_empty(),
        "the sky lights a bank under the air"
    );

    for (rule, refused, told) in [
        (
            "outside the terrain",
            bank(12.0, 8.0, 60.0, 0.2),
            "lands outside the terrain at 20, 6",
        ),
        ("out of range", bank(1.0, 6.0, 60.0, 1.5), ""),
        (
            "fog thicker than the game's sight",
            bank(1.0, 6.0, 20.0, 0.2),
            "Players must see at least 24 m.",
        ),
    ] {
        let report = game()
            .area("meadow", &Map::open(16, 16), json!([refused.clone()]))
            .try_load()
            .err()
            .expect("refused");
        assert!(rules(&report).contains(&rule), "{refused}: {report}");
        assert!(report.to_string().contains(told), "{refused}: {report}");
    }

    let box_at = |x: f64, y: f64| testkit::box_border([x, y, 4.0, 4.0]);
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let slope = json!([corner(2.0, 2.0), corner(10.0, 2.0), corner(2.0, 10.0)]);
    let (inside, notch) = (Pos::new(3.0, 3.0), Pos::new(8.0, 8.0));
    for (outlines, banks, notched) in [
        (json!([slope]), 1, true),
        (
            json!([box_at(2.0, 2.0), box_at(6.0, 2.0), box_at(2.0, 6.0)]),
            1,
            true,
        ),
        (json!([box_at(2.0, 2.0), box_at(9.0, 9.0)]), 2, true),
        (json!([]), 1, false),
    ] {
        let place = json!({
            "type": "place", "outlines": outlines, "fog": { "sight": 60.0, "depth": 4.0 },
        });
        let content = game()
            .area("meadow", &Map::open(16, 16), json!([place]))
            .load();
        let meadow = area::load(&content, area_id(&content, "meadow"));
        let fogs: Vec<_> = meadow.fogs().collect();
        let foggy = |at: Pos<Meters>| fogs.iter().any(|laid| laid.bank.over.holds(at));
        assert_eq!(
            (fogs.len(), foggy(inside), foggy(notch)),
            (banks, true, !notched),
            "fog lies over a place of any shape, a bank to each piece that stands apart: {outlines}"
        );
    }

    let under_dark = |bank: Value| {
        game()
            .area("vault", &Map::open(16, 16), json!([bank]))
            .edit("area", "vault", |vault| {
                vault["light"]["sky"] = json!("dark")
            })
            .load()
    };
    let warned = |content: &Content| {
        content
            .built::<LoadWarnings>()
            .0
            .iter()
            .map(|warning| warning.problem.rule)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warned(&under_dark(bank(1.0, 6.0, 60.0, 0.2))),
        ["fog without light"],
        "a dark sky has no light to give a bank that sheds none"
    );
    let mut glowing = bank(1.0, 6.0, 60.0, 0.2);
    glowing["fog"]["glow"] = json!([40, 60, 50]);
    assert!(warned(&under_dark(glowing)).is_empty());
}

/// The outlines of a prop are held to being ones a body can walk round, and how tall that body
/// stands reads from the folder of a game that is refused, so an outline can be fitted again.
#[test]
fn an_outline_is_refused_when_nobody_could_walk_round_it() {
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let square = json!([
        corner(-1.0, -1.0),
        corner(1.0, -1.0),
        corner(1.0, 1.0),
        corner(-1.0, 1.0)
    ]);
    let bowtie = json!([
        corner(-1.0, -1.0),
        corner(1.0, 1.0),
        corner(1.0, -1.0),
        corner(-1.0, 1.0)
    ]);
    let round = |corners: u32| -> Value {
        (0..corners)
            .map(|at| f64::from(at) / f64::from(corners) * std::f64::consts::TAU)
            .map(|angle| corner(angle.cos(), angle.sin()))
            .collect()
    };
    let hut = |outlines: Value| game().prop("hut", outlines);
    for (rule, outlines) in [
        ("polygon crosses itself", json!([bowtie])),
        (
            "out of range",
            json!([[corner(0.0, 0.0), corner(1.0, 0.0)]]),
        ),
        ("out of range", json!([round(65)])),
        ("out of range", json!(vec![square.clone(); 33])),
    ] {
        let report = hut(outlines).try_load().err().expect("refused");
        assert!(rules(&report).contains(&rule), "{rule}: {report}");
    }
    let refused = hut(json!([bowtie]));
    let reader = FolderReader::new(refused.registry(), Arc::new(refused.folder()));
    assert_eq!(
        player::stature_in_folder(&reader).expect("the character reads from the folder"),
        Meters(2.0)
    );
    hut(json!([square, round(64)])).load();
}

/// A model says in its own file that it was taken in as it is there. One another program saved
/// since is noted, and the game loads with it.
#[test]
fn a_model_saved_by_another_program_is_noted_and_the_game_loads() {
    let taken_in = gltf::sign(&testkit::glb(&[])).expect("a model signs");
    let mut changed = taken_in.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    let noted = |model: Vec<u8>| -> Vec<&str> {
        let content = game()
            .prop("crate", json!([]))
            .file("crate.prop.glb", model)
            .load();
        let warnings = content.built::<LoadWarnings>().0.iter();
        warnings.map(|warning| warning.problem.rule).collect()
    };
    assert!(noted(taken_in.clone()).is_empty());
    for unknown in [testkit::glb(&[]), changed] {
        assert_eq!(noted(unknown), ["not taken in"]);
    }
    assert_eq!(
        gltf::sign(&taken_in),
        Some(taken_in),
        "one taken in again as it is stays as it is"
    );
}

#[test]
fn ground_reads_in_blocks_and_its_coarser_levels_follow_its_edits_each_tile_versioned_by_its_values()
 {
    let size = GroundSize {
        width: 512,
        height: 256,
    };
    let pixel = |column: u32, row: u32| ((column / 7 + row / 5) % 4) as u8;
    let paint = PaintMap::from_fn(size, pixel);
    let (west, east) = (TileAt { column: 0, row: 0 }, TileAt { column: 1, row: 0 });
    for tile in [west, east] {
        paint.tile_values(tile.key()).expect("a tile of the paint");
    }
    let read = [paint.version(west), paint.version(east)];
    let mut edited = paint.clone();
    for (column, row) in [(596, 4), (597, 4), (596, 5), (597, 5)] {
        edited.set(column, row, 9);
    }
    assert_eq!(
        [paint.version(west), paint.version(east)],
        read,
        "the copy set apart"
    );
    assert_eq!(edited.version(west), read[0], "a tile nothing was set in");
    assert_ne!(edited.version(east), read[1], "the tile set");

    assert_eq!(
        edited.whole(testkit::off()).block_at(0, (-1, -1), 3, 3),
        [
            [pixel(0, 0), pixel(0, 0), pixel(1, 0)],
            [pixel(0, 0), pixel(0, 0), pixel(1, 0)],
            [pixel(0, 1), pixel(0, 1), pixel(1, 1)],
        ]
        .concat(),
        "from before the start, the nearest past the edge"
    );
    assert_eq!(
        edited.whole(testkit::off()).block_at(0, (1023, 10), 3, 1),
        [pixel(1023, 10); 3],
        "past the far edge"
    );
    assert_eq!(
        edited.whole(testkit::off()).block_at(0, (595, 4), 3, 1),
        [pixel(595, 4), 9, 9]
    );
    assert_eq!(
        edited.whole(testkit::off()).value_at(1, 298, 2),
        9,
        "the level above holds what the four pixels under it say"
    );
    assert_ne!(paint.whole(testkit::off()).value_at(1, 298, 2), 9);
}

#[test]
fn ground_read_at_hand_works_nothing_out_and_reads_as_ever_once_what_it_missed_is_worked_out() {
    let size = GroundSize {
        width: 512,
        height: 512,
    };
    let rising = |column: u32, _: u32| Meters(f64::from(column) * 0.01);
    let exact = Heightfield::from_fn(size, HEIGHTS, rising);
    let ground = Heightfield::from_fn(size, HEIGHTS, rising);
    let at = Pos::new(GROUND_ORIGIN.x + 300.3, GROUND_ORIGIN.y + 40.7);
    let under = Rect::new(at, Size::zero());

    // Ground no more than loaded isn't worked out by a read either, its coarsest level no more
    // than any other.
    let played = game()
        .area(
            "rise",
            &Map::open(size.width as usize, size.height as usize),
            json!([]),
        )
        .ground("rise", &exact)
        .load();
    let filed = &area_id(&played, "rise").get(&played).heights;
    filed.at_hand().height_at(at);
    assert!(!filed.top_read() && filed.held().blocks == 0);
    assert!(filed.missed_any(), "the read noted nothing as missed");
    filed.work_out_missed();
    assert_eq!(
        filed.at_hand().height_at(at),
        exact.whole(testkit::off()).height_at(at)
    );

    let seen = ground.at_hand();
    // With its coarsest level in memory, as a view of it has before it shows it.
    ground.read_top().expect("the top tile reads");
    let coarse = seen.height_at(at);
    assert!(!ground.is_warm(under), "the read worked the ground out");
    assert!(seen.grid().missed_any(), "the read noted nothing as missed");
    assert!(
        (coarse.0 - exact.whole(testkit::off()).height_at(at).0).abs() < 0.5,
        "a coarser level tells about how high the ground lies: {coarse:?}"
    );

    seen.grid().work_out_missed();
    assert!(ground.is_warm(under), "what was missed is at hand");
    assert_eq!(
        seen.height_at(at),
        exact.whole(testkit::off()).height_at(at)
    );
    assert!(
        !seen.grid().missed_any(),
        "a read that found its ground missed it"
    );

    // Ground that keeps what the ground above held but where an edit raised a corner holds
    // nothing of the levels over the corner: read at hand, it makes do with the coarsest level
    // as it last stood, rather than work out every level the edit reaches.
    let raised_by = |column: u32, row: u32| {
        let corner = column < 64 && row < 64;
        Meters(if corner { 4.0 } else { rising(column, row).0 })
    };
    let raised = Heightfield::from_fn(size, HEIGHTS, raised_by);
    let corner = TileKey {
        level: 0,
        column: 0,
        row: 0,
    };
    let above = DVec3::new(GROUND_ORIGIN.x + 10.0, 100.0, GROUND_ORIGIN.y + 10.0);
    let down = DVec3::NEG_Y;
    ground.at_hand().first_under(above, down, 0.0, 200.0);
    let (kept, _) = raised.keeping(&ground, |key| key != corner);
    let seen = kept.at_hand();
    let held = kept.held().tiles;
    seen.first_under(above, down, 0.0, 200.0);
    assert_eq!(
        kept.held().tiles,
        held,
        "the ray worked out the levels over the edit"
    );
    assert!(seen.grid().missed_any(), "the ray noted nothing as missed");
    seen.grid().work_out_missed();
    assert_eq!(
        seen.first_under(above, down, 0.0, 200.0),
        Heightfield::from_fn(size, HEIGHTS, raised_by)
            .whole(testkit::off())
            .first_under(above, down, 0.0, 200.0),
        "once what it missed is worked out, the ray meets the ground as it stands"
    );

    // Ground loaded again takes in what the earlier load holds where both read the same, and
    // reads at hand what the earlier works out while the later loads too, as a view goes on
    // reading the earlier until the later is shown.
    let again = Heightfield::from_fn(size, HEIGHTS, rising);
    let kept = again
        .kept_from(&ground, |_| true)
        .expect("the two read alike");
    again.take_in(&kept);
    let later = Pos::new(GROUND_ORIGIN.x + 100.3, GROUND_ORIGIN.y + 400.7);
    ground.warm(Rect::new(later, Size::zero()));
    let seen = again.at_hand();
    assert_eq!(
        seen.height_at(later),
        exact.whole(testkit::off()).height_at(later)
    );
    assert!(
        !seen.grid().missed_any(),
        "the later load misses what the earlier worked out after it began"
    );

    // Ground loaded again after an edit raised a corner, as an undo or a stroke's load is: read
    // at hand over the corner, it makes do with the coarsest level as the earlier load last held
    // it, rather than work out every level the edit reaches.
    let raised_again = Heightfield::from_fn(size, HEIGHTS, raised_by);
    let kept = raised_again
        .kept_from(&ground, |key| key != corner)
        .expect("the two differ in a tile alone");
    raised_again.take_in(&kept);
    let seen = raised_again.at_hand();
    let held = raised_again.held().tiles;
    seen.first_under(above, down, 0.0, 200.0);
    assert_eq!(
        raised_again.held().tiles,
        held,
        "the ray worked out the levels over the edit of a ground loaded again"
    );
    assert!(seen.grid().missed_any(), "the ray noted nothing as missed");
    seen.grid().work_out_missed();
    assert_eq!(
        seen.first_under(above, down, 0.0, 200.0),
        Heightfield::from_fn(size, HEIGHTS, raised_by)
            .whole(testkit::off())
            .first_under(above, down, 0.0, 200.0),
        "once what it missed is worked out, the ray meets the ground loaded again"
    );
}

#[test]
fn ground_tells_where_it_reads_otherwise_than_before_and_little_more() {
    let size = GroundSize {
        width: 512,
        height: 512,
    };
    let bare = Heightfield::new(size, HEIGHTS);
    let raised = |level: u8, at: (u32, u32), to: f64| {
        let mut ground = bare.clone();
        let to = GroundHeight::of(Meters(to));
        ground.put_block(level, at, 4, 4, |_, _| Some(to));
        ground
    };
    let whole = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        Meters(f64::from(column % 7) * 0.1)
    });
    let mut dented = whole.clone();
    dented.set_sample(300, 40, Meters(3.0));
    let spot = (300, 40);
    let level = |x: f64, height: f64| Groundwork::Level {
        outline: square(Pos::new(x, 20.0), 6.0),
        height: Meters(height),
        skirt: Meters(2.0),
        drops: false,
    };
    let way = Groundwork::Grade {
        path: vec![
            Pos::new(20.0, 300.0),
            Pos::new(250.0, 300.0),
            Pos::new(400.0, 450.0),
        ],
        width: Meters(4.0),
        shoulder: Meters(3.0),
        steepest: Degrees(10.0),
    };
    let bed = Groundwork::Bed {
        path: [Pos::new(40.0, 200.0), Pos::new(400.0, 200.0)]
            .map(|at| BedPoint {
                at,
                width: Meters(4.0),
                depth: Meters(1.0),
            })
            .to_vec(),
        bank: Meters(2.0),
        deepest: Meters(20.0),
        joins: None,
    };
    let worked = |files: &Heightfield, works: &[Groundwork]| {
        let works = Groundworks::over(files, works).expect("groundwork to work in");
        works.heights()
    };
    let on_the_way = raised(0, (400, 598), 1.0);
    let on_the_bed = raised(0, (600, 398), -3.0);
    let laid = [way.clone(), level(40.0, 1.0), level(44.0, 2.0)];
    type Lies<'a> = &'a dyn Fn() -> Heightfield;
    let floors = [level(40.0, 1.0), level(44.0, 2.0)];
    let moved = [way.clone(), level(48.0, 1.0), level(44.0, 2.0)];
    let turned = [way.clone(), level(44.0, 2.0), level(40.0, 1.0)];
    let bed = std::slice::from_ref(&bed);
    let on_bare: Lies = &|| worked(&bare, &laid);
    let cases: [(&str, Lies, Lies); 11] = [
        ("raised where nothing was", &|| bare.clone(), &|| {
            raised(0, spot, 1.0)
        }),
        ("raised higher", &|| raised(0, spot, 1.0), &|| {
            raised(0, spot, 2.0)
        }),
        ("raised at a coarse level", &|| bare.clone(), &|| {
            raised(1, (150, 20), 1.0)
        }),
        ("a sample among many", &|| whole.clone(), &|| dented.clone()),
        ("a floor laid", &|| worked(&bare, &laid[..2]), on_bare),
        ("the first floor laid", &|| bare.clone(), &|| {
            worked(&bare, &floors)
        }),
        ("a floor moved", on_bare, &|| worked(&bare, &moved)),
        ("floors laid the other way round", on_bare, &|| {
            worked(&bare, &turned)
        }),
        ("raised beside a floor", on_bare, &|| {
            worked(&raised(0, (100, 40), 1.0), &laid)
        }),
        ("raised under a way", on_bare, &|| {
            worked(&on_the_way, &laid)
        }),
        ("dug under a bed", &|| worked(&bare, bed), &|| {
            worked(&on_the_bed, bed)
        }),
    ];
    for (case, was, now) in cases {
        for (from, to) in [(was, now), (now, was)] {
            reads_apart_only_where_told(case, (size, SAMPLE), &from(), to);
        }
    }

    let laid = |terrain: u8, x: f64| LaidPaint {
        terrain,
        over: PaintedOver::Outline(square(Pos::new(x, 20.0), 6.0)),
    };
    let paint = PaintMap::new(size, Relief::default());
    let painted = |x: f64| painted_over(&paint, vec![laid(1, 30.0), laid(2, x)]);
    let moved = "a floor's paint moved";
    reads_apart_only_where_told(moved, (size, PIXEL), &painted(60.0), &|| painted(64.0));

    // A bowl whose rim an edit lowers on one side, so the body in it lies farther out there.
    let bowl = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        let away = |at: u32| f64::from(at) / 2.0 - 100.0;
        Meters((away(column).hypot(away(row)) * 0.1).min(3.0))
    });
    let mut dug = bowl.clone();
    dug.put_block(0, (226, 196), 16, 8, |_, _| {
        Some(GroundHeight::of(Meters(0.5)))
    });
    let dry = LiquidSurface::new(size, HEIGHTS);
    let map = LiquidMap::new(size, Relief::default());
    let filled = |heights: &Heightfield| {
        let body = DrawnLiquid::Body(DrawnBody {
            liquid: 1,
            at: Pos::new(100.0, 100.0),
            level: Meters(1.5),
            within: Meters(40.0),
        });
        DrawnLiquids::over(heights, &dry, vec![body]).expect("a body drawn")
    };
    let (shore, lake) = ("a lake's shore dug", filled(&bowl));
    let surface = || filled(&dug).surface();
    reads_apart_only_where_told(shore, (size, SAMPLE), &lake.surface(), &surface);
    let named = || filled(&dug).map(&map);
    reads_apart_only_where_told(shore, (size, PIXEL), &lake.map(&map), &named);
}

/// Where in its half metre of ground a sample lies, and the middle of a pixel.
const SAMPLE: f64 = 0.0;
const PIXEL: f64 = 0.5;

/// Holds what the ground `make` makes tells of where it reads otherwise than `from` to where it
/// does, each value lying `into` its half metre of ground, and to reading the same once it has
/// taken in what `from` holds.
fn reads_apart_only_where_told<T: GroundValue>(
    case: &str,
    (size, into): (GroundSize, f64),
    from: &GroundGrid<T>,
    make: &dyn Fn() -> GroundGrid<T>,
) {
    let (to, taken_in) = (make(), make());
    let apart = to.differing(from);
    let past = u32::from(into == 0.0);
    let columns = size.width * ground::SAMPLES_PER_METER + past;
    let rows = size.height * ground::SAMPLES_PER_METER + past;
    let mut otherwise = 0;
    let keys = || size.keys_within(0, size.bounds());
    let reads = |ground: &GroundGrid<T>, key| ground.tile_values(key).expect("a tile");
    let differing = keys().filter(|key| reads(&to, *key) != reads(from, *key));
    let samples = differing.flat_map(|key| {
        let along = |at: u32, of: u32| at * TILE_PIXELS..((at + 1) * TILE_PIXELS + 1).min(of);
        let (across, down) = (along(key.column, columns), along(key.row, rows));
        down.flat_map(move |row| across.clone().map(move |column| (column, row)))
    });
    for (column, row) in samples {
        if to.whole(testkit::off()).index(column, row)
            == from.whole(testkit::off()).index(column, row)
        {
            continue;
        }
        let across =
            |samples: u32| (f64::from(samples) + into) / f64::from(ground::SAMPLES_PER_METER);
        let at = Pos::new(
            GROUND_ORIGIN.x + across(column),
            GROUND_ORIGIN.y + across(row),
        );
        otherwise += 1;
        assert!(
            apart.iter().any(|apart| apart.contains(at)),
            "{case}: {at:?} reads otherwise and isn't told of"
        );
    }
    assert!(otherwise > 0, "{case}");
    let told: f64 = apart.iter().map(Rect::area).sum();
    assert!(
        told < size.bounds().area() / 50.0,
        "{case}: {told} square metres are told of"
    );
    let kept = taken_in.kept_from(from, |key| taken_in.same_source(from, key));
    taken_in.take_in(&kept.expect("two grounds of a size"));
    for key in keys() {
        assert!(
            reads(&taken_in, key) == reads(&to, key),
            "{case}: {} once what the ground before holds is taken in",
            key.name()
        );
    }
}

/// The corners of the square `half` either side of `middle`.
fn square(middle: Pos<Meters>, half: f64) -> Vec<Pos<Meters>> {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| Pos::new(middle.x + x * half, middle.y + y * half))
        .to_vec()
}

#[test]
fn ground_set_at_a_coarse_level_makes_the_finer_levels_under_it_but_where_they_say_otherwise() {
    let size = GroundSize {
        width: 8192,
        height: 8192,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(100.0),
        detail: 0,
        roughness: 0,
    };
    let height = |meters: f64| GroundHeight::of(Meters(meters));
    let mut ground = Heightfield::new(size, relief);
    ground.set_sample(3200, 3200, Meters(10.0));
    for (column, row) in [(100, 100), (200, 200)] {
        ground.put_on(4, column, row, height(50.0));
    }
    assert_eq!(
        ground.whole(testkit::off()).value_at(0, 1600, 1600),
        height(50.0),
        "a finest sample under the coarse one reads as it says"
    );
    assert_eq!(
        ground.whole(testkit::off()).value_at(5, 50, 50),
        height(50.0),
        "the level above agrees with it"
    );
    assert_eq!(
        [
            ground.whole(testkit::off()).value_at(0, 3200, 3200),
            ground.whole(testkit::off()).value_at(4, 200, 200)
        ],
        [height(10.0); 2],
        "what a finer level said before stands, on every level"
    );

    // A block set at a coarse level at once, as a wide brush sets one, reads as the same values
    // set one by one, on every level: across a tile's seam, where reads had already made the
    // levels over and under it, and where a finer sample said otherwise before.
    let (first, side) = ((240u32, 236u32), 24u32);
    let block = |column: u32, row: u32| Some(height(f64::from(column + row) * 0.05 - 20.0));
    let begun = || {
        let mut ground = Heightfield::new(size, relief);
        ground.set_sample((first.0 << 4) + 37, (first.1 << 4) + 51, Meters(-7.0));
        for level in 0..=8 {
            ground.whole(testkit::off()).block_at(
                level,
                (
                    i64::from(first.0 << 4 >> level),
                    i64::from(first.1 << 4 >> level),
                ),
                (side << 4 >> level).max(2),
                (side << 4 >> level).max(2),
            );
        }
        ground
    };
    let mut one_by_one = begun();
    for row in first.1..first.1 + side {
        for column in first.0..first.0 + side {
            if let Some(value) = block(column, row) {
                one_by_one.put_on(4, column, row, value);
            }
        }
    }
    let mut at_once = begun();
    at_once.put_block(4, first, side, side, block);
    for level in 0..=8 {
        let read = |ground: &Heightfield| {
            let from = |at: u32| i64::from(at << 4 >> level) - 2;
            let wide = (side << 4 >> level) + 4;
            ground
                .whole(testkit::off())
                .block_at(level, (from(first.0), from(first.1)), wide, wide)
        };
        assert_eq!(
            read(&at_once),
            read(&one_by_one),
            "level {level} reads otherwise for a block set at once"
        );
    }
}

#[test]
fn ground_made_from_the_levels_above_reads_alike_however_it_is_reached() {
    let size = GroundSize {
        width: 8192,
        height: 8192,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(100.0),
        detail: 600,
        roughness: 0,
    };
    let ground = || {
        let mut ground = Heightfield::new(size, relief);
        for (column, row, meters) in [(3, 3, 40.0), (4, 3, -20.0), (3, 4, 15.0), (5, 5, 70.0)] {
            ground.put_on(5, column, row, GroundHeight::of(Meters(meters)));
        }
        ground
    };
    let seams = [250, 255, 256, 257, 511, 512, 700];
    let read = |ground: &Heightfield| -> Vec<GroundHeight> {
        seams
            .iter()
            .flat_map(|&row| seams.iter().map(move |&column| (column, row)))
            .map(|(column, row)| ground.whole(testkit::off()).value_at(0, column, row))
            .collect()
    };
    let straight = ground();
    let from_above = ground();
    for level in (1..=4).rev() {
        for &at in &seams {
            from_above
                .whole(testkit::off())
                .value_at(level, at >> level, at >> level);
        }
    }
    assert_eq!(
        read(&straight),
        read(&from_above),
        "read at once, or after the levels above it were read"
    );
    let block = ground()
        .whole(testkit::off())
        .block_at(0, (250, 250), 12, 12);
    let one_by_one: Vec<GroundHeight> = (250..262)
        .flat_map(|row| (250..262).map(move |column| (column, row)))
        .map(|(column, row)| straight.whole(testkit::off()).value_at(0, column, row))
        .collect();
    assert_eq!(block, one_by_one, "in a block across a seam, or one by one");
}

/// Ground made on a steep slope is carved into gullies down it. Flat ground stays as flat as the
/// level above lays it where the relief has no roughness, and where it has, it bumps of its own,
/// more the rougher it is, never so far as to stand out of the slope's own lie.
#[test]
fn ground_made_on_a_steep_slope_is_carved_into_gullies_down_it_and_flat_ground_is_as_rough_as_its_relief()
 {
    let size = GroundSize {
        width: 32768,
        height: 32768,
    };
    let level = 6;
    let spacing = TileKey::spacing(level).0;
    let laid = |x: f64| 100.0 + 0.4 * (x - 2048.0).clamp(0.0, 2048.0);
    let ground = |roughness: u16| {
        let relief = Relief {
            lowest: Meters(-100.0),
            highest: Meters(2000.0),
            detail: 500,
            roughness,
        };
        let mut ground = Heightfield::new(size, relief);
        ground.put_level(level, |column, _| {
            Some(GroundHeight::of(Meters(laid(f64::from(column) * spacing))))
        });
        ground
    };
    let sample = TileKey::spacing(0).0;
    let line = |ground: &Heightfield, first: (i64, i64), columns: u32, rows: u32| -> Vec<f64> {
        ground
            .whole(testkit::off())
            .block_at(0, first, columns, rows)
            .iter()
            .enumerate()
            .map(|(index, height)| {
                let column = first.0 + (index as i64 % i64::from(columns));
                height.meters().0 - laid(column as f64 * sample)
            })
            .collect()
    };
    let flat_offs = |ground: &Heightfield| {
        let mut offs = line(ground, (800, 3000), 2000, 1);
        offs.extend(line(ground, (1600, 2000), 1, 2000));
        offs
    };
    let smooth = ground(0);
    assert!(
        flat_offs(&smooth).iter().all(|&off| off == 0.0),
        "flat ground stays as flat as the level above lays it"
    );
    let spread = |offs: &[f64]| {
        let mean = offs.iter().sum::<f64>() / offs.len() as f64;
        (offs.iter().map(|off| (off - mean).powi(2)).sum::<f64>() / offs.len() as f64).sqrt()
    };
    let across = spread(&line(&smooth, (6000, 3000), 1, 2000));
    let down = spread(&line(&smooth, (5400, 5000), 2000, 1));
    assert!(
        across > 1.0 && across > 1.5 * down,
        "gullies run down the slope: {across:.2} m across it, {down:.2} m down it"
    );
    let [(rough, rough_most), (rougher, rougher_most)] = [ROUGH, 2 * ROUGH].map(|roughness| {
        let offs = flat_offs(&ground(roughness));
        let most = offs.iter().fold(0.0f64, |most, off| most.max(off.abs()));
        (spread(&offs), most)
    });
    let bound = |roughness: u16| f64::from(roughness) / 1000.0 * 2.0 * spacing;
    assert!(
        rough > 0.0 && (1.5..2.5).contains(&(rougher / rough)),
        "flat ground bumps as rough as its relief: {rough:.3} m at {ROUGH} thousandths, \
         {rougher:.3} m at twice that"
    );
    assert!(
        rough_most <= bound(ROUGH) && rougher_most <= bound(2 * ROUGH),
        "no bump stands out past its roughness of the level's spacing: {rough_most:.3} m and \
         {rougher_most:.3} m"
    );
}

#[test]
fn a_river_laid_on_a_coarse_level_wanders_through_the_levels_made_under_it_and_keeps_its_liquid() {
    let size = GroundSize {
        width: 32768,
        height: 32768,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(2000.0),
        detail: 500,
        roughness: 0,
    };
    let level = 6;
    let spacing = TileKey::spacing(level).0;
    // A valley running east, a river three metres deep along the one row of the level in its bed.
    let bed_row = 100;
    let bed = f64::from(bed_row) * spacing;
    let mut ground = Heightfield::new(size, relief);
    ground.put_level(level, |_, row| {
        let off = (f64::from(row) * spacing - bed).abs();
        Some(GroundHeight::of(Meters(100.0 + 0.2 * off)))
    });
    let mut liquid = LiquidSurface::dry(size, relief);
    liquid.put_level(level, |_, row| {
        (row == bed_row).then(|| LiquidLevel::of(Meters(103.0)))
    });

    let sample = TileKey::spacing(0).0;
    let (columns, rows) = (6000, 256);
    let first = (4000, (bed / sample) as i64 - i64::from(rows / 2));
    let heights = ground
        .whole(testkit::off())
        .block_at(0, first, columns, rows);
    let levels = liquid
        .whole(testkit::off())
        .block_at(0, first, columns, rows);
    let courses: Vec<(f64, f64)> = (0..columns as usize)
        .map(|column| {
            let wet: Vec<f64> = (0..rows as usize)
                .filter(|row| {
                    let at = row * columns as usize + column;
                    ground::Level::height(levels[at])
                        .is_some_and(|level| level > heights[at].meters())
                })
                .map(|row| (first.1 as f64 + row as f64) * sample - bed)
                .collect();
            assert!(!wet.is_empty(), "the river runs dry {column} samples along");
            let middle = wet.iter().sum::<f64>() / wet.len() as f64;
            (middle, wet.len() as f64 * sample)
        })
        .collect();
    let middles = courses.iter().map(|(middle, _)| *middle);
    let (south, north) = (
        middles.clone().fold(f64::MIN, f64::max),
        middles.fold(f64::MAX, f64::min),
    );
    let narrowest = courses
        .iter()
        .map(|(_, width)| *width)
        .fold(f64::MAX, f64::min);
    assert!(
        south - north > 15.0,
        "the river wanders: its middle lies from {north:.1} to {south:.1} m off the row laying it"
    );
    assert!(
        north > -spacing && south < spacing,
        "and stays by the row laying it: from {north:.1} to {south:.1} m off it"
    );
    assert!(
        narrowest > 10.0,
        "its banks wander together: it never runs narrower than {narrowest:.1} m"
    );
}

#[test]
fn liquid_said_at_a_fine_level_stands_only_where_it_is_said() {
    let size = GroundSize {
        width: 8192,
        height: 8192,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(100.0),
        detail: 0,
        roughness: 0,
    };
    // A pond said on the finest level round a point every level samples, over ground that lies
    // under its surface all round it: the coarser levels hold its liquid on their points in it.
    let (middle, reach) = (4096u32, 40u32);
    let mut liquid = LiquidSurface::dry(size, relief);
    liquid.put_block(
        0,
        (middle - reach, middle - reach),
        2 * reach + 1,
        2 * reach + 1,
        |_, _| Some(LiquidLevel::of(Meters(5.0))),
    );

    let (first, side) = (middle - 4 * reach, 8 * reach + 1);
    let levels =
        liquid
            .whole(testkit::off())
            .block_at(0, (i64::from(first), i64::from(first)), side, side);
    let in_pond = |at: u32| at.abs_diff(middle) <= reach;
    let (mut wet_in, mut wet_out) = (0, 0);
    for (index, level) in levels.iter().enumerate() {
        let (column, row) = (first + index as u32 % side, first + index as u32 / side);
        if ground::Level::height(*level).is_none() {
            continue;
        }
        if in_pond(column) && in_pond(row) {
            wet_in += 1;
        } else {
            wet_out += 1;
        }
    }
    assert_eq!(
        (wet_in, wet_out),
        ((2 * reach + 1).pow(2), 0),
        "the pond's liquid stands on every sample it is said on and on none made beside them"
    );
}

#[test]
fn made_ground_takes_the_terrain_its_slope_and_air_lay_on_every_level_and_painted_ground_stands() {
    let size = GroundSize {
        width: 32768,
        height: 32768,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(2000.0),
        detail: 0,
        roughness: 0,
    };
    let level = 6;
    let spacing = TileKey::spacing(level).0;
    let mut heights = Heightfield::new(size, relief);
    heights.put_level(level, |column, _| {
        let x = f64::from(column) * spacing;
        Some(GroundHeight::of(Meters((x - 1024.0).clamp(0.0, 1024.0))))
    });
    let mut paint = PaintMap::plain(size);
    paint.put_on(0, 3000, 2000, 3);
    let warmth = WarmthMap::climates(size);
    let made = MadeTerrains::new(
        vec![
            MadeTerrainRule {
                terrain: 1,
                over: PaintNames::of(&[0]),
                slope: Some(Within {
                    from: Some(Degrees(35.0)),
                    to: None,
                }),
                warmth: None,
                way: None,
                shore: None,
                under_liquid: None,
            },
            MadeTerrainRule {
                terrain: 2,
                over: PaintNames::default(),
                slope: None,
                warmth: Some(Within {
                    from: None,
                    to: Some(Celsius(0.0)),
                }),
                way: None,
                shore: None,
                under_liquid: None,
            },
        ],
        Some(Air {
            warmth: Celsius(5.0),
            lapse: Celsius(10.0),
        }),
    );
    let laid = LaidGround {
        paint: &paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &LiquidSurface::new(size, relief),
        made: &made,
    };
    let laid = laid.whole(testkit::off());
    let at = |x: f64, y: f64| laid.at(Pos::new(GROUND_ORIGIN.x + x, GROUND_ORIGIN.y + y));
    assert_eq!(at(500.0, 2000.0), 0, "low flat ground keeps its paint");
    assert_eq!(at(1500.0, 2000.0), 1, "a steep slope lies bare");
    assert_eq!(
        at(3000.0, 2000.0),
        2,
        "high ground under cold air lies under snow"
    );
    assert_eq!(at(1500.25, 1000.25), 3, "painted ground stands as painted");
    let coarse = 4;
    let pixel = |x: f64| (x / TileKey::spacing(coarse).0) as i64;
    assert_eq!(
        laid.block_at(coarse, (pixel(1500.0), pixel(2000.0)), 1, 1),
        [1],
        "a coarser level lays the slope alike"
    );
}

/// Air that warms gently across the ground, and rain that thins gently across it, lay the line
/// where they cross a bound along no grid: made ground meets the terrain past a warmth bound, and
/// the rain thins past a share, along lines that wander at every scale, never along the edges of
/// the pixels any level holds.
#[test]
fn where_the_air_and_the_rain_cross_a_bound_the_line_follows_no_grid() {
    let size = GroundSize {
        width: 1 << 21,
        height: 1 << 21,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(2000.0),
        detail: 0,
        roughness: 0,
    };
    let said = 10;
    let warms_by = |row: u32| f64::from(row) - 8.0;
    let mut warmth = WarmthMap::climates(size);
    warmth.put_level(said, |_, row| {
        Some(AirWarmth::of(Celsius(warms_by(row) as f32)))
    });
    let mut rain = RainMap::everywhere(size);
    rain.put_level(said, |_, row| {
        Some(RainShare::of((f64::from(row) / 32.0).clamp(0.0, 1.0)))
    });
    let made = MadeTerrains::new(
        vec![MadeTerrainRule {
            terrain: 2,
            over: PaintNames::default(),
            slope: None,
            warmth: Some(Within {
                from: None,
                to: Some(Celsius(0.0)),
            }),
            way: None,
            shore: None,
            under_liquid: None,
        }],
        Some(Air {
            warmth: Celsius(5.0),
            lapse: Celsius(10.0),
        }),
    );
    let (heights, paint) = (Heightfield::new(size, relief), PaintMap::plain(size));
    let laid = LaidGround {
        paint: &paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &LiquidSurface::new(size, relief),
        made: &made,
    };
    let laid = laid.whole(testkit::off());
    let level = 3;
    let spacing = TileKey::spacing(level).0;
    let said_spacing = TileKey::spacing(said).0;
    let (columns, rows) = (2048u32, 1024u32);
    let first = |line: f64| {
        (
            0i64,
            ((line - f64::from(rows) / 2.0 * spacing) / spacing) as i64,
        )
    };
    let cold_line = 8.5 * said_spacing;
    let laid_block = laid.block_at(level, first(cold_line), columns, rows);
    let wet_line = 16.5 * said_spacing;
    let (_, wet_first) = first(wet_line);
    let rain_block: Vec<bool> = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .map(|(column, row)| {
            let at = Pos::new(
                GROUND_ORIGIN.x + (f64::from(column) + 0.5) * spacing,
                GROUND_ORIGIN.y + (wet_first as f64 + f64::from(row) + 0.5) * spacing,
            );
            rain.whole(testkit::off()).share_at(at, Meters(spacing)) >= 0.5
        })
        .collect();
    for (what, past) in [
        (
            "made ground meets the warmer terrain",
            &(|column: u32, row: u32| laid_block[(row * columns + column) as usize] != 2)
                as &dyn Fn(u32, u32) -> bool,
        ),
        ("the rain thins past half", &|column: u32, row: u32| {
            rain_block[(row * columns + column) as usize]
        }),
    ] {
        let line: Vec<u32> = (0..columns)
            .map(|column| {
                (0..rows)
                    .find(|&row| past(column, row))
                    .unwrap_or_else(|| panic!("{what} within the block"))
            })
            .collect();
        let longest_straight = line
            .chunk_by(|a, b| a == b)
            .map(<[u32]>::len)
            .max()
            .unwrap_or(0);
        let straight_most = (said_spacing / spacing / 8.0) as usize;
        assert!(
            longest_straight <= straight_most,
            "where {what}, the line runs straight for {longest_straight} pixels of {spacing} m, \
             more than {straight_most}"
        );
    }
}

/// A gentle shore laid on a coarse level runs on as that level lays it through the levels made
/// under it on smooth ground, and on rough ground wanders into bays and spits, with islets
/// standing clear of it in the shallows.
#[test]
fn a_gentle_shore_made_finer_on_rough_ground_wanders_and_leaves_islets() {
    let size = GroundSize {
        width: 1 << 18,
        height: 1 << 18,
    };
    let said = 8;
    let spacing = TileKey::spacing(said).0;
    let shore = 8000.0;
    let shore_at = |roughness: u16| {
        let relief = Relief {
            lowest: Meters(-100.0),
            highest: Meters(2000.0),
            detail: 200,
            roughness,
        };
        let mut heights = Heightfield::new(size, relief);
        heights.put_level(said, |column, _| {
            let x = f64::from(column) * spacing;
            Some(GroundHeight::of(Meters((x - shore) * GENTLE)))
        });
        let mut liquid = LiquidSurface::new(size, relief);
        liquid.put_level(said, |_, _| Some(LiquidLevel::of(Meters(0.0))));
        let level = 2;
        let step = TileKey::spacing(level).0;
        let (across, down) = (600u32, 1000u32);
        let first = (((shore - 600.0) / step) as i64, (4000.0 / step) as i64);
        let ground = heights
            .whole(testkit::off())
            .block_at(level, first, across, down);
        let surface = liquid
            .whole(testkit::off())
            .block_at(level, first, across, down);
        let wet: Vec<bool> = ground
            .iter()
            .zip(&surface)
            .map(|(ground, surface)| {
                ground::Level::height(*surface).is_some_and(|surface| surface > ground.meters())
            })
            .collect();
        shore_line(&wet, across, down)
    };
    let (smooth_length, smooth_islets) = shore_at(0);
    let (rough_length, rough_islets) = shore_at(ROUGH);
    assert!(
        smooth_islets == 0 && smooth_length < 1.5,
        "on smooth ground the shore runs on as laid: {smooth_length:.2} steps a row, \
         {smooth_islets} islets"
    );
    assert!(
        rough_islets >= 10 && rough_length >= 2.0 * smooth_length,
        "on rough ground the shore wanders: {rough_length:.2} steps a row against \
         {smooth_length:.2}, and leaves {rough_islets} islets"
    );
}

/// How long the line between wet and dry runs over a window `across` by `down`, in steps between
/// its points per row, and how many stretches of dry ground stand clear of it in the liquid.
fn shore_line(wet: &[bool], across: u32, down: u32) -> (f64, usize) {
    let (across, down) = (across as usize, down as usize);
    let mut steps = 0usize;
    for row in 0..down {
        for column in 0..across {
            let at = row * across + column;
            if column + 1 < across && wet[at] != wet[at + 1] {
                steps += 1;
            }
            if row + 1 < down && wet[at] != wet[at + across] {
                steps += 1;
            }
        }
    }
    let mut seen = vec![false; wet.len()];
    let mut islets = 0;
    for start in 0..wet.len() {
        if seen[start] || wet[start] {
            continue;
        }
        seen[start] = true;
        let (mut open, mut clear) = (vec![start], true);
        while let Some(at) = open.pop() {
            let (column, row) = (at % across, at / across);
            clear &= column > 0 && row > 0 && column + 1 < across && row + 1 < down;
            let beside = [
                (column > 0).then(|| at - 1),
                (column + 1 < across).then(|| at + 1),
                (row > 0).then(|| at - across),
                (row + 1 < down).then(|| at + across),
            ];
            for beside in beside.into_iter().flatten() {
                if !seen[beside] && !wet[beside] {
                    seen[beside] = true;
                    open.push(beside);
                }
            }
        }
        islets += usize::from(clear);
    }
    (steps as f64 / down as f64, islets)
}

/// Made ground lays its bed under the liquid and a strand along the liquid's edge at their own
/// scale, however coarse the paint they are made from: the bed where the liquid stands, and on
/// dry ground made from a coarse bed the terrain a rule gives it; the strand as far from the
/// liquid as the rule says and no farther, on dry ground only, and on no level whose pixels lie
/// further apart than the strand is wide; alike in a small area and one a million times larger.
/// What the coarse level itself says stands.
#[test]
fn made_ground_lays_its_bed_under_the_liquid_and_a_strand_along_its_edge() {
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(2000.0),
        detail: 0,
        roughness: 0,
    };
    let rule = |terrain: u8| MadeTerrainRule {
        terrain,
        over: PaintNames::default(),
        slope: None,
        warmth: None,
        way: None,
        shore: None,
        under_liquid: None,
    };
    let made = MadeTerrains::new(
        vec![
            MadeTerrainRule {
                under_liquid: Some(true),
                ..rule(2)
            },
            MadeTerrainRule {
                shore: Some(Meters(16.0)),
                ..rule(1)
            },
            MadeTerrainRule {
                over: PaintNames::of(&[2]),
                under_liquid: Some(false),
                ..rule(3)
            },
        ],
        None,
    );
    let (lake, side) = (2000u32, 128u32);
    let edge = f64::from(lake + side - 1) / 2.0;
    let middle = f64::from(lake) / 2.0 + 32.0;
    let laid_in = |width: u32| {
        let size = GroundSize {
            width,
            height: width,
        };
        let heights = Heightfield::new(size, relief);
        let mut liquid = LiquidSurface::new(size, relief);
        liquid.put_block(0, (lake, lake), side, side, |_, _| {
            Some(LiquidLevel::of(Meters(0.5)))
        });
        let mut paint = PaintMap::plain(size);
        let coarse = |at: f64| (at / TileKey::spacing(6).0) as u32;
        let (bed_from, bed_to) = (coarse(960.0), coarse(1152.0));
        paint.put_block(
            6,
            (bed_from, bed_from),
            bed_to - bed_from,
            bed_to - bed_from,
            |_, _| Some(2),
        );
        let warmth = WarmthMap::climates(size);
        let read = |level: u8, x: f64| {
            let laid = LaidGround {
                paint: &paint,
                heights: &heights,
                warmth: &warmth,
                liquid: &liquid,
                made: &made,
            };
            let pixel = |at: f64| (at / TileKey::spacing(level).0) as i64;
            laid.whole(testkit::off())
                .block_at(level, (pixel(x), pixel(middle)), 1, 1)[0]
        };
        [
            read(0, middle),
            read(0, edge - 4.0),
            read(0, edge + 4.0),
            read(0, edge + 12.0),
            read(0, edge + 30.0),
            read(0, edge + 150.0),
            read(2, edge - 6.0),
            read(2, edge + 6.0),
            read(2, edge + 30.0),
            read(6, edge + 8.0),
        ]
    };
    let small = laid_in(32_768);
    assert_eq!(
        small,
        [2, 2, 1, 1, 3, 0, 2, 1, 3, 2],
        "under the liquid the bed, beside it a strand to 16 m, past it the dry ground's own over the \
         coarse bed and the plain ground past that, and on a level of 32 m pixels the bed it says"
    );
    assert_eq!(
        laid_in(32_768 * 1024),
        small,
        "the bed and the strand lie alike in an area a million times larger"
    );
}

/// Made ground lays a way along a network that follows from its seed and the place alone: a
/// thin path that hangs together, the same whichever stretch of ground is asked about, and
/// none on a level whose pixels lie further apart than the way is wide.
#[test]
fn made_ground_lays_a_way_along_its_network_alike_whoever_asks() {
    let size = GroundSize {
        width: 2048,
        height: 2048,
    };
    let relief = Relief {
        lowest: Meters(-100.0),
        highest: Meters(2000.0),
        detail: 0,
        roughness: 0,
    };
    let (heights, paint) = (Heightfield::new(size, relief), PaintMap::plain(size));
    let warmth = WarmthMap::climates(size);
    let way = Ways {
        across: Meters(256.0),
        width: Meters(3.0),
        wander: Meters(20.0),
        share: 1.0,
        seed: 5,
    };
    let made = MadeTerrains::new(
        vec![MadeTerrainRule {
            terrain: 1,
            over: PaintNames::of(&[0]),
            slope: None,
            warmth: None,
            way: Some(way),
            shore: None,
            under_liquid: None,
        }],
        None,
    );
    let laid = LaidGround {
        paint: &paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &LiquidSurface::new(size, relief),
        made: &made,
    };
    let laid = laid.whole(testkit::off());
    let side = 1024usize;
    let whole = laid.block_at(0, (0, 0), side as u32, side as u32);
    let trodden = whole.iter().filter(|&&terrain| terrain == 1).count();
    let share = trodden as f64 / whole.len() as f64;
    assert!(
        (0.015..0.045).contains(&share),
        "the ways take the ground two links of a way's width to a cell take: {share}"
    );

    let (first, part) = ((300i64, 200i64), 400usize);
    let asked_apart = laid.block_at(0, first, part as u32, part as u32);
    assert!(
        (0..part * part).all(|at| {
            let (column, row) = (at % part + first.0 as usize, at / part + first.1 as usize);
            asked_apart[at] == whole[row * side + column]
        }),
        "a stretch asked about on its own lays the ways the whole lays there"
    );

    let mut reached = vec![false; whole.len()];
    let start = whole
        .iter()
        .position(|&terrain| terrain == 1)
        .expect("a way");
    let mut open = vec![start];
    reached[start] = true;
    let mut joined = 0;
    while let Some(at) = open.pop() {
        joined += 1;
        let (column, row) = ((at % side) as i64, (at / side) as i64);
        for (across, down) in [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
        ] {
            let (column, row) = (column + across, row + down);
            if !(0..side as i64).contains(&column) || !(0..side as i64).contains(&row) {
                continue;
            }
            let next = row as usize * side + column as usize;
            if whole[next] == 1 && !reached[next] {
                reached[next] = true;
                open.push(next);
            }
        }
    }
    assert!(
        joined * 10 > trodden * 8,
        "the ways hang together: {joined} of {trodden} pixels in one piece"
    );

    let coarse = 3;
    assert!(
        laid.block_at(coarse, (0, 0), 128, 128)
            .iter()
            .all(|&terrain| terrain == 0),
        "a level too coarse to show a way lays none"
    );
}

#[test]
fn an_areas_heights_paint_liquids_and_rain_write_back_as_they_were_read() {
    let size = GroundSize {
        width: 8,
        height: 8,
    };
    let paint = PaintMap::from_fn(size, |column, row| u8::from(column < 4 && row < 4));
    let pond = LiquidSurface::from_fn(size, HEIGHTS, |column, _| {
        Meters(if column < 6 { 1.5 } else { 0.0 })
    });
    let liquids = LiquidMap::from_fn(size, |column, _| u8::from(column >= 3));
    let rain = RainMap::from_fn(size, |column, row| {
        f64::from(column) / 16.0 * (1.0 - f64::from(row) / 16.0)
    });
    let game = game()
        .area("hill", &Map::open(8, 8), json!([]))
        .liquid("hill", &pond)
        .row("liquid", "brook", testkit::still_liquid())
        .edit("area", "hill", |hill| {
            hill["liquids"] =
                json!({ "0": path("liquid", testkit::POND), "1": path("liquid", "brook") });
        })
        .ground("hill", &hill())
        .tiles("hill", area::PAINT, &paint)
        .tiles("hill", area::LIQUID_MAP, &liquids)
        .tiles("hill", area::RAIN, &rain);
    let out = tempfile::tempdir().expect("a folder");
    let registry = game.registry();
    let content = game.load();
    let read = area::load(&content, area_id(&content, "hill"));
    assert_eq!(read.liquid, pond);
    assert_eq!(read.liquid_map, liquids);
    assert_eq!(read.rain, rain);

    write(registry, content, out.path()).expect("written");

    let hill_area = out.path().join(path("area", "hill"));
    let written = |file: &str| std::fs::read(hill_area.join(file)).expect(file);
    let first = |encoded: Result<Option<Arc<[u8]>>, ContentProblem>| {
        let encoded = encoded.expect("it reads");
        encoded.expect("a tile that says something").to_vec()
    };
    assert_eq!(written("liquid/0_0_0.png"), first(pond.encode_tile(FIRST)));
    assert_eq!(
        written("liquid_map/0_0_0.png"),
        first(liquids.encode_tile(FIRST))
    );
    assert_eq!(written("rain/0_0_0.png"), first(rain.encode_tile(FIRST)));
    assert_eq!(written("height/0_0_0.png"), tile(&hill()));
    assert_eq!(written("paint/0_0_0.png"), first(paint.encode_tile(FIRST)));
    let start = out.path().join(path("area", "start"));
    assert!(
        !start.join("height").exists(),
        "a flat area keeps no height tiles"
    );
    assert!(
        !start.join("liquid").exists()
            && !start.join("liquid_map").exists()
            && !start.join("rain").exists(),
        "a dry area keeps no liquid tiles or liquid map, and one where rain falls alike no rain map"
    );

    // A ground wider than a tile is held tile by tile, the seams shared, its coarser level kept
    // with it, and reads back whole.
    let wide = GroundSize {
        width: 300,
        height: 20,
    };
    let ridge_of = || {
        let mut ridge = Heightfield::flat(wide, HEIGHTS);
        for column in 0..=wide.width * ground::SAMPLES_PER_METER {
            for row in 0..=wide.height * ground::SAMPLES_PER_METER {
                ridge.set_sample(column, row, Meters(f64::from(column % 7) * 0.25));
            }
        }
        ridge
    };
    let ridge = ridge_of();
    let striped = PaintMap::from_fn(wide, |column, _| (column / 100 % 2) as u8);
    let ridge_game = |ridge: &Heightfield| {
        crate::support::game()
            .area("ridge", &Map::open(300, 20), json!([]))
            .ground("ridge", ridge)
            .tiles("ridge", area::PAINT, &striped)
    };
    // Written from a ground nobody holds any longer, so the load has none of it at hand.
    let unheld = {
        let written = ridge_of();
        ridge_game(&written)
    };
    let played = unheld.load_to_play();
    let west = TileAt { column: 0, row: 0 };
    let mut edited = area::load(&played, area_id(&played, "ridge"))
        .heights
        .clone();
    let mut whole = ridge.clone();
    for heights in [&mut edited, &mut whole] {
        heights.set_sample(520, 8, Meters(4.0));
    }
    let above = TileKey {
        level: 1,
        column: 0,
        row: 0,
    };
    assert_eq!(
        edited.encode_tile(above).expect("it reads"),
        whole.encode_tile(above).expect("it reads"),
        "an edit writes the level above it as it would read from the whole ground"
    );
    assert!(
        !edited.is_read(west.key()),
        "an edit reads nothing of the tiles it leaves as they are"
    );
    let content = ridge_game(&ridge).load();
    let read = area::load(&content, area_id(&content, "ridge"));
    assert_eq!(wide.tiles(), (2, 1));
    assert_eq!(read.heights, ridge);
    assert_eq!(read.paint, striped);
    let seam = Pos::new(255.5, 3.0);
    assert_eq!(
        read.heights.whole(testkit::off()).height_at(seam),
        ridge.whole(testkit::off()).height_at(seam)
    );

    // Every height a tile holds lies within the area's relief.
    let report = ridge_game(&ridge)
        .edit("area", "ridge", |ridge| {
            ridge["relief"] = json!({ "lowest": -1.0, "highest": 1.0 });
        })
        .try_load()
        .err()
        .expect("a ridge higher than its relief refused");
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.problem.rule == "outside the relief"),
        "{report}"
    );
}

#[test]
fn an_area_loaded_again_takes_in_the_ground_the_earlier_load_worked_out_where_it_reads_the_same() {
    let size = GroundSize {
        width: 4096,
        height: 1024,
    };
    let tile = |column: u32| TileKey {
        level: 0,
        column,
        row: 0,
    };
    let (west, edited) = (tile(0), tile(1));
    let heights = |edited_height: f64, coarse_height: f64| {
        let mut heights = Heightfield::new(size, HEIGHTS);
        heights.set_samples(
            (0, 0),
            ground::TILE_PIXELS + 1,
            ground::TILE_PIXELS + 1,
            |_, _| Some(Meters(2.0)),
        );
        heights.set_sample(700, 100, Meters(edited_height));
        heights.put_on(2, 1800, 50, GroundHeight::of(Meters(coarse_height)));
        heights
    };
    let field = |edited_height: f64, coarse_height: f64, name: &str| {
        crate::support::game()
            .area_of_size("field", size, &Map::open(4, 4), json!([]))
            .edit("area", "field", |row| row["name"] = json!(name))
            .ground("field", &heights(edited_height, coarse_height))
    };
    let earlier_content = field(3.0, 5.0, "Field").load_to_play();
    let earlier = area::shared(&earlier_content, area_id(&earlier_content, "field"));
    let read = |area: &area::Area| {
        [(100, 100), (700, 100), (7200, 200)]
            .map(|(column, row)| area.heights.whole(testkit::off()).value_at(0, column, row))
    };
    let was = read(earlier);
    let held = |area: &area::Area| {
        let made = Rect::from_points([Heightfield::sample_pos(7200, 200)]);
        [
            area.heights.is_read(west),
            area.heights.is_read(edited),
            area.heights.is_warm(made),
        ]
    };
    assert_eq!(held(earlier), [true; 3]);

    let renamed_content = field(3.0, 5.0, "Meadow").load_to_play_after(&earlier_content);
    let renamed = area::shared(&renamed_content, area_id(&renamed_content, "field"));
    assert_eq!(
        held(renamed),
        [true; 3],
        "an edit that leaves the ground as it was keeps what was read and made of it"
    );
    assert_eq!(read(renamed), was);

    let raised_content = field(9.0, 5.0, "Field").load_to_play_after(&earlier_content);
    let raised = area::shared(&raised_content, area_id(&raised_content, "field"));
    let [west_kept, _, made_kept] = held(raised);
    assert!(
        west_kept && made_kept,
        "a tile whose file reads as it did is kept, and so is ground made of levels that do"
    );
    assert_eq!(
        read(raised),
        [
            was[0],
            heights(9.0, 5.0)
                .whole(testkit::off())
                .value_at(0, 700, 100),
            was[2]
        ],
        "and read as the files now say"
    );

    let coarser_content = field(3.0, 6.0, "Field").load_to_play_after(&earlier_content);
    let coarser = area::shared(&coarser_content, area_id(&coarser_content, "field"));
    assert_eq!(
        held(coarser),
        [true, true, false],
        "ground made from a level whose file changed over it is made anew"
    );
    assert_eq!(
        read(coarser),
        [
            was[0],
            was[1],
            heights(3.0, 6.0)
                .whole(testkit::off())
                .value_at(0, 7200, 200)
        ],
        "and made as the files now say"
    );

    let lowered = heights(1.0, 5.0);
    let lowered_reads = [(100, 100), (700, 100), (7200, 200)]
        .map(|(column, row)| lowered.whole(testkit::off()).value_at(0, column, row));
    let lowered_content = crate::support::game()
        .area_of_size("field", size, &Map::open(4, 4), json!([]))
        .ground("field", &lowered)
        .load_to_play();
    let written = area::shared(&lowered_content, area_id(&lowered_content, "field"));
    assert_eq!(
        held(written),
        [true; 3],
        "ground loaded from the files an edited ground was written to, while that ground is \
         held, starts with what it read and made, the edited tiles among it"
    );
    assert_eq!(read(written), lowered_reads);
}

#[test]
fn ground_nothing_reaches_fails_the_load_pointing_at_what_stands_there() {
    let split = Map::of(&[
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
    ]);
    let lived = |region: [f64; 4]| {
        json!({
            "type": "life", "who": [{ "what": path("npc", "hermit") }], "count": 1,
            "outline": testkit::box_border(region),
        })
    };
    let stranded = json!([
        { "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": { "x": 9.0, "y": 4.0 } },
        lived([8.0, 1.0, 3.0, 3.0]),
        lived([1.0, 1.0, 10.0, 3.0]),
    ]);
    let report = Game::new()
        .npc("hermit", 10.0, json!({}))
        .area("field", &split, stranded)
        .hero("field", 2.0, 4.0)
        .try_load()
        .err()
        .expect("refused");

    let unreachable: Vec<(&str, &str, Option<&str>)> = report
        .errors
        .iter()
        .filter(|error| error.problem.rule == "unreachable")
        .map(|error| {
            (
                error.at.pointer(),
                error.problem.found.as_str(),
                error.problem.nearest.as_deref(),
            )
        })
        .collect();
    let [
        (resident, hermit, near_resident),
        (spawner, strays, near_spawner),
    ] = unreachable.as_slice()
    else {
        panic!("{report}");
    };
    assert_eq!(
        (*resident, *hermit),
        ("/0/at", "hermit.npc.json at 9.00, 4.00")
    );
    assert_eq!(*spawner, "/1");
    assert!(strays.starts_with("hermit.npc.json at "), "{strays}");
    let west_of_the_wall = |nearest: Option<&str>| {
        nearest
            .and_then(|nearest| nearest.split(',').next()?.trim().parse::<f32>().ok())
            .is_some_and(|x| x < 5.5)
    };
    assert!(
        west_of_the_wall(*near_resident) && west_of_the_wall(*near_spawner),
        "{near_resident:?} {near_spawner:?}"
    );

    // On ground wider than a walk may be long, a walk leading on past where one may end is way
    // enough: no entrance has to be within its reach.
    let far_out = json!([
        { "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": { "x": 639.5, "y": 5.5 } },
    ]);
    let wide = Game::new()
        .npc("hermit", 10.0, json!({}))
        .area("plain", &Map::open(1200, 12), far_out)
        .hero("plain", 2.0, 6.0)
        .try_load();
    if let Err(report) = wide {
        panic!("{report}");
    }
}

/// The box a life lives in may end at the ground's far edge, as a place's may, and not past it.
#[test]
fn a_lifes_box_may_end_at_the_grounds_edge_and_not_past_it() {
    let field = |region: [f64; 4]| {
        let lived = json!([{
            "type": "life", "who": [{ "what": path("npc", "hermit") }], "count": 1,
            "outline": testkit::box_border(region),
        }]);
        Game::new()
            .npc("hermit", 10.0, json!({}))
            .area("field", &Map::open(12, 8), lived)
            .hero("field", 2.0, 4.0)
    };
    if let Err(report) = field([7.5, 3.5, 4.0, 4.0]).try_load() {
        panic!("a box that ends at the edge: {report}");
    }
    let report = field([7.5, 3.5, 5.0, 4.0])
        .try_load()
        .err()
        .expect("a box past the edge is refused");
    assert!(rules(&report).contains(&"outside the terrain"), "{report}");
}

fn area_id(content: &Content, name: &str) -> AreaId {
    content
        .by_path::<AreaDef>(&path("area", name))
        .expect("the area loads")
}

fn rules(report: &LoadReport) -> Vec<&str> {
    report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect()
}

#[test]
fn a_terrains_litter_names_a_cover_stage_shader_fills_only_what_it_declares_and_grows_no_thicker_than_drawn()
 {
    let green = json!([[60, 120, 50, 255], [90, 160, 70, 255]]);
    let blade = |width: f32, thick: f32| json!({ "blade": { "width": width, "height": 0.3 }, "per_square_meter": thick, "tint": green });
    let pebble = |thick: f32| json!({ "props": [{ "prop": path("prop", "pebble") }], "per_square_meter": thick, "size": [0.2, 0.4], "tint": green });
    let litter = |shader: &str, params: Value, body: Value| {
        let mut litter =
            json!({ "drawn_by": { "shader": path("shader", shader), "params": params } });
        for (key, value) in body.as_object().expect("the litter's fields") {
            litter[key] = value.clone();
        }
        litter
    };
    let game = || {
        game()
            .shader_with(
                "blades",
                json!({ "stage": COVER, "params": { "tip": { "default": [255, 255, 255] } } }),
                COVER.spec().blank,
            )
            .shader("flash")
            .prop("pebble", json!([]))
            .area("meadow", &Map::open(8, 8), json!([]))
    };
    let layers = |layers: Vec<Value>| json!({ "layers": layers });
    let cases = [
        (
            "shader of another stage",
            litter("flash", json!({}), layers(vec![blade(0.1, 50.0)])),
        ),
        (
            "unknown shader parameter",
            litter("blades", json!({ "glow": 1.0 }), json!({ "sheet": true })),
        ),
        (
            "wrong parameter kind",
            litter("blades", json!({ "tip": 1.0 }), json!({ "sheet": true })),
        ),
        (
            "out of range",
            litter("blades", json!({}), layers(vec![blade(0.6, 1.0)])),
        ),
        (
            "too thick",
            litter("blades", json!({}), layers(vec![blade(0.02, 300.0)])),
        ),
        (
            "too thick",
            litter("blades", json!({}), layers(vec![pebble(9.0)])),
        ),
        (
            "out of range",
            litter("blades", json!({}), layers(vec![blade(0.1, 10.0); 9])),
        ),
    ];
    for (rule, grown) in cases {
        let report = game()
            .edit("terrain", testkit::TURF, |row| {
                row["litter"] = grown.clone()
            })
            .try_load()
            .err()
            .expect("refused");
        assert!(rules(&report).contains(&rule), "{grown}: {report}");
    }
    for body in [
        json!({ "sheet": true }),
        json!({ "seed": 42, "layers": [blade(0.1, 80.0), pebble(4.0)] }),
    ] {
        game()
            .edit("terrain", testkit::TURF, |row| {
                row["litter"] = litter(
                    "blades",
                    json!({ "tip": [120, 200, 90, 255] }),
                    body.clone(),
                )
            })
            .load();
    }
}

#[test]
fn a_liquid_is_drawn_by_a_liquid_stage_shader_and_an_area_lists_every_liquid_its_map_names() {
    let size = GroundSize {
        width: 8,
        height: 8,
    };
    let pond = LiquidSurface::from_fn(size, HEIGHTS, |_, _| Meters(0.5));
    let second = LiquidMap::from_fn(size, |_, _| 1);
    let flooded = || {
        game()
            .area("hill", &Map::open(8, 8), json!([]))
            .liquid("hill", &pond)
    };
    flooded().load();
    let cases = [
        (
            "shader of another stage",
            flooded().shader_on(testkit::POND, COVER),
        ),
        (
            "the liquid map names a missing liquid",
            flooded().edit("area", "hill", |hill| hill["liquids"] = json!({})),
        ),
        (
            "the liquid map names a missing liquid",
            flooded().tiles("hill", area::LIQUID_MAP, &second),
        ),
    ];
    for (rule, game) in cases {
        let report = game.try_load().err().expect("refused");
        assert!(rules(&report).contains(&rule), "{rule}: {report}");
    }
}

#[test]
fn a_props_material_draws_in_pictures_its_model_can_lay_or_by_a_prop_stage_shader_it_fills() {
    let game = || {
        game()
            .asset("pictures/paint.png", png(4, 4))
            .shader_on("bark", PROP)
            .shader("flash")
            .area("yard", &Map::open(8, 8), json!([]))
    };
    let painted = |material: Value| {
        game().row("material", "paint", material).prop_of(
            "block",
            box_glb(Vec3::ONE, "paint", [1.0; 4]),
            json!({
                "footprint": [],
                "materials": { "paint": path("material", "paint") },
            }),
        )
    };
    let cases = [
        (
            "unknown shader parameter",
            json!({ "picture": "pictures/paint.png", "drawn_by": { "shader": path("shader", "bark"), "params": { "glow": 1.0 } } }),
        ),
        (
            "shader of another stage",
            json!({ "drawn_by": { "shader": path("shader", "flash") } }),
        ),
        (
            "nothing to turn a relief by",
            json!({ "picture": "pictures/paint.png", "relief": "pictures/paint.png" }),
        ),
    ];
    for (rule, material) in cases {
        let report = painted(material.clone()).try_load().err().expect("refused");
        assert!(rules(&report).contains(&rule), "{material}: {report}");
    }
    for material in [
        json!({ "picture": "pictures/paint.png" }),
        json!({ "picture": "pictures/paint.png", "drawn_by": { "shader": path("shader", "bark") } }),
        json!({ "drawn_by": { "shader": path("shader", "bark") }, "shadow": false }),
    ] {
        painted(material).load();
    }
}

/// A folder vouching for every file it holds but those under `unvouched`, and for the parts of
/// every bundle but those `regrouped`, as one whose files loaded whole elsewhere does.
struct Vouching {
    folder: MemoryFolder,
    unvouched: Vec<String>,
    regrouped: Vec<String>,
}

impl ContentFolder for Vouching {
    fn name(&self) -> String {
        self.folder.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        self.folder.entries(dir)
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.folder.read(file)
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        let unvouched = self
            .unvouched
            .iter()
            .any(|path| file == path || file.starts_with(&format!("{path}/")));
        if unvouched {
            return None;
        }
        Some(FileHash::of(&self.folder.read(file).ok()?))
    }

    fn checked_parts(&self, bundle: &str, _parts: &FileHash) -> bool {
        !self.regrouped.iter().any(|path| path == bundle)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.folder.version(file)
    }
}

#[test]
fn a_check_of_a_folder_loaded_again_finds_what_a_check_of_it_alone_finds() {
    let open = Map::of(&[
        "............",
        "............",
        "............",
        "............",
    ]);
    let walled = Map::of(&[
        "............",
        "............",
        ".........#..",
        "............",
    ]);
    let split = Map::of(&[
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
    ]);
    let blocked = Map::of(&[
        "............",
        "...#........",
        "............",
        "............",
    ]);
    let field = |map: &Map, shed: bool, warp_x: f64| {
        let mut scene = vec![
            json!({ "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": { "x": 9.5, "y": 2.5 } }),
            json!({
                "type": "place",
                "name": "gate",
                "outlines": [testkit::box_border([1.0, 3.0, 1.0, 1.0])],
                "script": chain(json!({ "when_entered": {} }), json!([{ "send_to": {
                    "to": { "area": path("area", "field"), "x": warp_x, "y": 1.5 },
                    "who": told("visitor"),
                } }])),
            }),
        ];
        if shed {
            scene.push(json!({ "type": "thing", "prop": path("prop", "shed"), "at": { "x": 9.5, "y": 2.5 } }));
        }
        Game::new()
            .npc("hermit", 10.0, json!({}))
            .prop("shed", box_footprint(3.0, 2.0))
            .area("field", map, json!(scene))
            .hero("field", 2.0, 2.0)
    };
    let check = |game: Game, earlier: Option<&Game>| {
        let found = match earlier {
            Some(earlier) => game.try_load_after(earlier),
            None => game.try_load(),
        };
        let mut found: Vec<(String, &str, String)> = found
            .err()
            .map(|report| report.errors)
            .unwrap_or_default()
            .into_iter()
            .map(|error| {
                (
                    error.file,
                    error.problem.rule,
                    error.at.pointer().to_owned(),
                )
            })
            .collect();
        found.sort();
        found
    };
    assert_eq!(
        check(field(&open, false, 3.5), Some(&field(&open, false, 3.5))),
        []
    );
    for (what, (map, shed, warp_x), edited) in [
        (
            "ground painted unwalkable under the hermit",
            (&open, false, 3.5),
            (&walled, false, 3.5),
        ),
        (
            "a shed put down over the hermit",
            (&open, false, 3.5),
            (&open, true, 3.5),
        ),
        (
            "ground painted unwalkable between the hermit and where the game starts",
            (&open, false, 3.5),
            (&split, false, 3.5),
        ),
        (
            "ground painted unwalkable where a warp sends someone",
            (&open, false, 3.5),
            (&blocked, false, 3.5),
        ),
        (
            "a warp sending someone onto unwalkable ground",
            (&blocked, false, 5.5),
            (&blocked, false, 3.5),
        ),
    ] {
        let edited = || field(edited.0, edited.1, edited.2);
        let alone = check(edited(), None);
        assert!(!alone.is_empty(), "{what} is refused");
        assert_eq!(
            check(edited(), Some(&field(map, shed, warp_x))),
            alone,
            "{what}"
        );
    }

    let size = GroundSize {
        width: 16,
        height: 16,
    };
    let meadow = |depth: f64, thickets: usize| {
        let liquid = LiquidSurface::from_fn(size, HEIGHTS, |_, _| Meters(depth));
        let thicket = strewn_over(
            json!({ "props": [path("prop", "tuft")], "per_square_meter": 1.95 }),
            [-0.5, -0.5, 16.0, 16.0],
            1,
        );
        Game::new()
            .prop("tuft", json!([]))
            .area("meadow", &Map::open(16, 16), json!(vec![thicket; thickets]))
            .hero("meadow", 2.0, 2.0)
            .liquid("meadow", &liquid)
    };
    let alone = check(meadow(-0.5, 257), None);
    assert!(
        alone.iter().any(|(_, rule, _)| *rule == "too many props"),
        "thickets too dense for their ground are refused: {alone:?}"
    );
    assert_eq!(
        check(meadow(-0.5, 257), Some(&meadow(0.5, 257))),
        alone,
        "liquid drained from over thickets that grow only on dry ground"
    );

    let glowing = |lamps: usize| {
        let light =
            json!({ "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0, "height": 2.0 });
        let lamp =
            json!({ "type": "thing", "prop": path("prop", "lamp"), "at": { "x": 6.0, "y": 8.0 } });
        Game::new()
            .row("prop", "lamp", json!({ "light": light }))
            .area("meadow", &Map::open(16, 16), json!(vec![lamp; lamps]))
            .hero("meadow", 2.0, 2.0)
    };
    let alone = check(glowing(513), None);
    assert!(alone.iter().any(|(_, rule, _)| *rule == "too many lights"));
    assert_eq!(
        check(glowing(513), Some(&glowing(512))),
        alone,
        "one light too many"
    );

    let wagon =
        json!({ "type": "thing", "prop": path("prop", "wagon"), "at": { "x": 6.0, "y": 8.0 } });
    let lane = json!({
        "type": "way",
        "way": path("way", "lane"),
        "points": [{ "x": 6.0, "y": 2.0 }, { "x": 6.0, "y": 14.0 }],
    });
    let wolves = json!({
        "type": "life", "who": [{ "what": path("npc", "hermit") }], "count": 1,
        "outline": testkit::box_border([9.0, 9.0, 4.0, 4.0]),
    });
    let haven = json!({
        "type": "place", "safe": true,
        "outlines": [testkit::box_border([8.0, 8.0, 6.0, 6.0])],
    });
    let yard = |scene: Value| {
        let lane = json!({
            "width": 2.0,
            "terrain": path("terrain", testkit::TURF),
            "steepest": 8.0,
            "shoulder": 1.0,
        });
        Game::new()
            .npc("hermit", 10.0, json!({}))
            .prop("wagon", box_footprint(4.0, 4.0))
            .row("way", "lane", lane)
            .area("yard", &Map::open(16, 16), scene)
            .hero("yard", 2.0, 2.0)
    };
    for (what, stood, laid, rule) in [
        (
            "a way laid through what stands there",
            &wagon,
            &lane,
            "a way something closes",
        ),
        (
            "safe ground laid over all the ground wolves spawn on",
            &wolves,
            &haven,
            "no ground to spawn on",
        ),
    ] {
        let alone = check(yard(json!([stood, laid])), None);
        assert!(
            alone.iter().any(|(_, found, _)| *found == rule),
            "{what} is refused: {alone:?}"
        );
        assert_eq!(
            check(yard(json!([stood, laid])), Some(&yard(json!([stood])))),
            alone,
            "{what}"
        );
    }
}

#[test]
fn a_check_holds_an_area_to_the_rules_its_ground_and_paths_need_again_only_when_it_could_break_them()
 {
    let split = Map::of(&[
        "......#.....",
        "......#.....",
        "......#.....",
        "......#.....",
    ]);
    let open = Map::of(&["........", "........", "........", "........"]);
    let stranded = json!([
        { "type": "life", "who": [{ "what": path("npc", "hermit") }], "at": { "x": 9.0, "y": 2.0 } },
    ]);
    let game = Game::new()
        .npc("hermit", 10.0, json!({}))
        .area("field", &split, stranded)
        .area("meadow", &open, json!([]))
        .hero("field", 2.0, 2.0);
    let refuses_after = |unvouched: &[&str], regrouped: &[&str]| {
        let folder = Vouching {
            folder: game.folder(),
            unvouched: unvouched.iter().map(|path| path.to_string()).collect(),
            regrouped: regrouped.iter().map(|path| path.to_string()).collect(),
        };
        let loaded = load(
            game.registry(),
            Arc::new(folder),
            "the test game did not load",
            LoadPurpose::Check,
            testkit::off(),
        );
        loaded.and_then(Content::held).err().is_some_and(|report| {
            report
                .errors
                .iter()
                .any(|error| error.problem.rule == "unreachable")
        })
    };
    let refuses = |unvouched: &[&str]| refuses_after(unvouched, &[]);
    let field = path("area", "field");
    let meadow = path("area", "meadow");
    let hermit = path("npc", "hermit");

    assert!(refuses(&[field.as_str()]), "the area itself changed");
    assert!(refuses(&[hermit.as_str()]), "what the area names changed");
    assert!(refuses(&[SETTINGS_FILE]), "the game's settings changed");
    assert!(
        refuses_after(&[], &[field.as_str()]),
        "a part came to or went from the area, every part left as it was"
    );
    assert!(!refuses(&[meadow.as_str()]), "only another area changed");
    assert!(
        !refuses(&[]),
        "nothing changed since the folder loaded whole"
    );
}

/// What an area works out over its ground is kept a tile at a time, so a load reads back what an
/// earlier one worked out: a lake that freezes lies as its ice and a tarn that doesn't as itself,
/// each on the tile it lies on, on the load that works it out and on the next.
#[test]
fn what_is_worked_out_over_an_areas_ground_is_kept_tile_by_tile() {
    let derived = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("derived");
    engine::core::derived::install(derived, engine::core::units::Bytes(1 << 30));
    let size = GroundSize {
        width: 2 * ground::TILE_SIDE.0 as u32,
        height: 32,
    };
    let tile = ground::TILE_SIDE.0;
    let lakes = [(20.0..40.0, "ice"), (tile + 20.0..tile + 40.0, "tarn")];
    let surface = LiquidSurface::from_fn(size, HEIGHTS, |column, _| {
        let wet = lakes
            .iter()
            .any(|(lake, _)| lake.contains(&(f64::from(column) / 2.0)));
        Meters(if wet { 2.0 } else { 0.0 })
    });
    let named = LiquidMap::from_fn(size, |column, _| u8::from(f64::from(column) / 2.0 >= tile));
    let game = Game::new()
        .area(
            "fells",
            &Map::open(size.width as usize, size.height as usize),
            json!([]),
        )
        .hero("fells", 2.0, 2.0)
        .liquid("fells", &surface)
        .tiles("fells", area::LIQUID_MAP, &named)
        .row("liquid", "tarn", testkit::still_liquid())
        .row("liquid", "ice", {
            let mut ice = testkit::still_liquid();
            ice["underfoot"] = json!("solid");
            ice
        })
        .edit("liquid", testkit::POND, |lake| {
            lake["freezes"] = json!({ "below": 0.0, "into": path("liquid", "ice") });
        })
        .edit("area", "fells", |fells| {
            fells["liquids"] =
                json!({ "0": path("liquid", testkit::POND), "1": path("liquid", "tarn") });
        })
        .air("fells", -5.0, 6.5);
    let on_disk = tempfile::tempdir().expect("a scratch folder");
    game.write_to(on_disk.path());
    let frozen = || {
        load(
            game.registry(),
            Arc::new(engine::core::content::FilesystemFolder(
                on_disk.path().to_path_buf(),
            )),
            "the game on disk did not load",
            LoadPurpose::Play,
            testkit::off(),
        )
        .unwrap_or_else(|report| panic!("{report}"))
    };
    for load in ["the first load", "the next load"] {
        let content = frozen();
        let fells = content
            .by_path::<AreaDef>(&path("area", "fells"))
            .expect("the fells load");
        let area = area::load(&content, fells);
        for (lake, lies_as) in &lakes {
            let at = Pos::new((lake.start + lake.end) / 2.0, 9.0);
            assert_eq!(
                area.whole(testkit::off())
                    .lying_at(at)
                    .map(|lying| lying.liquid.path(&content).to_owned()),
                Some(path("liquid", lies_as)),
                "on {load} the liquid at {at:?} lies as the {lies_as}"
            );
        }
    }
}

/// What an edit changes of the ground made beside what it says is told, though it lies past the
/// edit: a coarser level no longer lends what the edit did, or says what most of the edit does.
#[test]
fn ground_made_otherwise_beside_an_edit_is_told() {
    let size = GroundSize {
        width: 2048,
        height: 2048,
    };
    // Its shore runs right past a tile, between two samples of the level the lake is said at.
    let mut lake = LiquidSurface::dry(size, HEIGHTS);
    let wet = Some(LiquidLevel::of(Meters(1.0)));
    lake.put_block(3, (60, 60), 69, 69, |_, _| wet);
    let mut said = lake.clone();
    said.put_block(0, (512, 512), 513, 513, |_, _| wet);
    let inside = TileKey {
        level: 0,
        column: 1,
        row: 1,
    };
    let bytes = said.encode_tile(inside).expect("it reads").expect("a tile");
    let file = area::LIQUID.named(&inside.name(), "png");
    let [lake, said] = [false, true].map(|holds_inside| {
        let mut game = one_of_each()
            .area_of_size("moor", size, &Map::open(64, 64), json!([]))
            .tiles("moor", area::LIQUID, &lake)
            .edit("area", "moor", |moor| {
                moor["liquids"]["0"] = json!(path("liquid", POND));
            });
        if holds_inside {
            game = game.part("area", "moor", &file, bytes.to_vec());
        }
        let content = game.load();
        let moor = content.by_path::<AreaDef>(&path("area", "moor"));
        moor.expect("the moor").get(&content).liquid.clone()
    });
    tells_beside(&lake, &said, (512, 512), 513);

    let bare = PaintMap::plain(size);
    let mut painted = bare.clone();
    painted.put_block(0, (640, 640), 48, 48, |_, _| Some(5));
    tells_beside(&bare, &painted, (640, 640), 48);
}

/// Holds that each of `was` and `now` tells all it reads otherwise than the other round the `side`
/// values each way from `first`, some of which lies past those.
fn tells_beside<T: GroundValue>(
    was: &GroundGrid<T>,
    now: &GroundGrid<T>,
    first: (u32, u32),
    side: u32,
) {
    const ROUND: u32 = 200;
    let (left, upper) = (first.0 - ROUND, first.1 - ROUND);
    let across = side + 2 * ROUND;
    let read = |ground: &GroundGrid<T>| {
        ground
            .whole(testkit::off())
            .block((i64::from(left), i64::from(upper)), across, across)
    };
    let (before, after) = (read(was), read(now));
    let otherwise: Vec<(u32, u32)> = (0..across * across)
        .filter(|&at| before[at as usize] != after[at as usize])
        .map(|at| (left + at % across, upper + at / across))
        .collect();
    let past = |along: u32, first: u32| along < first || along >= first + side;
    assert!(
        (otherwise.iter()).any(|&(x, y)| past(x, first.0) || past(y, first.1)),
        "nothing beside the edit of {} reads otherwise",
        std::any::type_name::<T>()
    );
    for (now, was) in [(now, was), (was, now)] {
        let alike = |key: TileKey| !now.changed(was, key);
        for told in [now.apart_from(was, alike), now.differing(was)] {
            for &(x, y) in &otherwise {
                let at = Pos::new(
                    GROUND_ORIGIN.x + f64::from(x) / 2.0,
                    GROUND_ORIGIN.y + f64::from(y) / 2.0,
                );
                assert!(
                    told.iter().any(|on| on.contains(at)),
                    "({x}, {y}) of {} reads otherwise and isn't told",
                    std::any::type_name::<T>()
                );
            }
        }
    }
}

/// What a tile is worked out as holds for the relief it was worked out by: an area whose ground is
/// said to be made rougher has it so round what is laid on it too, whatever an earlier load of it
/// kept.
#[test]
fn ground_worked_out_by_an_earlier_relief_is_not_read_back_for_another() {
    let derived = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("derived");
    engine::core::derived::install(derived, engine::core::units::Bytes(1 << 30));
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let highest = |roughness: u16| {
        let game = Game::new()
            .area(
                "moor",
                &Map::open(600, 200),
                json!([{
                    "type": "floor", "floor": path("floor", "turf"), "height": 0.5,
                    "outline": [
                        corner(20.0, 20.0), corner(24.0, 20.0), corner(24.0, 24.0), corner(20.0, 24.0),
                    ],
                }]),
            )
            .row("floor", "turf", json!({}))
            .hero("moor", 2.0, 2.0)
            .edit("area", "moor", |moor| {
                moor["made"] = json!({ "roughness": roughness });
            });
        let on_disk = tempfile::tempdir().expect("a scratch folder");
        game.write_to(on_disk.path());
        let content = load(
            game.registry(),
            Arc::new(engine::core::content::FilesystemFolder(
                on_disk.path().to_path_buf(),
            )),
            "the game on disk did not load",
            LoadPurpose::Play,
            testkit::off(),
        )
        .unwrap_or_else(|report| panic!("{report}"));
        let moor = (content.by_path::<AreaDef>(&path("area", "moor"))).expect("the moor loads");
        let area = area::load(&content, moor);
        let read = area.heights.whole(testkit::off());
        let round = (60..150).map(|x| read.height_at(Pos::new(f64::from(x) + 0.5, 90.5)).0);
        round.fold(f64::MIN, f64::max)
    };
    let smooth = highest(0);
    let store = engine::core::derived::store().expect("a store is installed");
    let written = store.once_written(testkit::off()).recv();
    written.expect("what the smooth ground was worked out as is written");
    assert!(
        highest(ROUGH) > smooth,
        "the rougher ground lies as the smooth did"
    );
}
