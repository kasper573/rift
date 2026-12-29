//! What a scenery comes to show as whoever edits its game has it take each edit in where it stands:
//! what one stood from the start of the files as they are then does, whatever was edited, one edit
//! upon another.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use bevy::color::LinearRgba;
use bevy::math::Vec2;
use bevy::prelude::*;
use engine::core::assets;
use engine::core::content::{
    Content, ContentRegistry, FolderReader, LoadPurpose, MadeBefore, MemoryFolder, fields_file,
    load_making,
};
use engine::core::ground::{self, Heightfield, LiquidSurface, RainMap};
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::core::render::world::gpu::impostor::{AtlasKey, LookFromAbove, PlanFromAbove};
use engine::core::render::world::gpu::kind::KindSeenFromAbove;
use engine::core::render::world::sky::Daylight;
use engine::core::render::{camera, world};
use engine::core::units::{Meters, StoreyPos};
use engine::core::vfx::Stage;
use engine::core::work::{Work, WorkHold, WorkUnderWay, wait_for};
use engine::systems::area::lighting::AreaLight;
use engine::systems::area::prop::PROP_GLB;
use engine::systems::area::scenery::{self, PropKinds, Restood, ShapedGround};
use engine::systems::area::sky::{Sky, SkyNow};
use engine::systems::area::stages::{COVER, PROP, RAIN, SKY};
use engine::systems::area::weather::Wind;
use engine::systems::area::{self, Area, AreaDef, ModulesChanged, PropDef, PropSource};
use engine::systems::liquid::LIQUID;
use engine::systems::registry;
use serde_json::{Value, json};
use testkit::{
    BoxedNode, Game, all_standing, at_once, box_footprint, box_glb, drawn_seed, path, plain_png,
};

use crate::scenery::{client_of, housed, pictured, restand, settle, stand};
use crate::scenery_shown::{GroundPiece, HandedOver, Shown};
use crate::schema_walk::Fields;

/// A scenery takes in whatever its area is made of as an edit leaves it, in place of standing anew:
/// every value a prop, a material, a terrain, a liquid, the weather, the light, an effect, a
/// building, a wall and a floor may state, whether the scenery shows it or not, one edit upon
/// another and some of them taken back. The content it takes in is what an editor hands it: the
/// content it stood, brought along with its files. After each edit it comes to show all that one
/// stood from the start of the files does, and nothing that stood leaves the view meanwhile.
#[test]
fn a_scenery_takes_in_what_its_area_is_made_of_edited() {
    let mut says: BTreeMap<&str, Vec<Says>> = BTreeMap::new();
    for said in everything_said() {
        says.entry(said.table).or_default().push(said);
    }
    let seed = drawn_seed();
    let tables = (0..).zip(says.keys().copied()).collect();
    let walks = at_once(tables, |&(at, table)| {
        Walk::wrong(
            table,
            says[table].iter().collect(),
            Rng::for_world(seed, at),
        )
    });
    let wrong: Vec<String> = walks.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A scenery takes in what its area is painted with as an edit leaves it: a terrain the area had
/// none of, with all that grows on it, laid under a way and gone again, another taking its number
/// or not, and what lays terrains by the lie of the land. Nothing else stands anew: where one that comes
/// has another go by another number, no more is made again than as each of the two came.
#[test]
fn a_scenery_takes_in_the_terrains_that_come_to_its_area_and_go() {
    let thawed = with_ways(&[]).edit("area", "field", |area| {
        area["air"] = json!({ "warmth": 12.0, "lapse": 6.5 });
        area["made"] = json!({
            "rules": [{ "terrain": path("terrain", testkit::ROCK), "warmth": [0.0, 60.0] }],
        });
    });
    let mut edited = Edited::of(with_ways(&[]));
    let steps = [
        ("one comes", with_ways(&["ride"]), true),
        ("another comes", with_ways(&["ride", "green"]), true),
        ("the first goes", with_ways(&["green"]), true),
        (
            "it comes back before the other",
            with_ways(&["ride", "green"]),
            true,
        ),
        (
            "each goes by the other's number",
            with_ways(&["green", "ride"]),
            false,
        ),
        ("both go", with_ways(&[]), true),
        ("the land lays one", thawed, false),
        ("the land lays none", with_ways(&[]), false),
    ];
    let mut wrong = Vec::new();
    let mut again = BTreeMap::new();
    for (case, game, shown) in steps {
        let taken = (edited.take(game.folder())).unwrap_or_else(|why| panic!("{case}: {why}"));
        if taken.restood != Restood::Stood {
            wrong.push(format!("{case}: {:?}", taken.restood));
        }
        if shown && !taken.changed {
            wrong.push(format!("{case}: nothing shows it"));
        }
        again.insert(case, taken.again);
        wrong.extend(taken.wrong(case));
    }
    let (renumbering, each) = (
        again["it comes back before the other"],
        [again["one comes"], again["another comes"]],
    );
    if renumbering > each.iter().sum::<u32>() {
        wrong.push(format!(
            "{renumbering} stood again, where {each:?} did as each came"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Its shaders and what is new to the game a scenery takes in as it does every value: each made,
/// and gone again as one the game refuses is.
#[test]
fn a_scenery_takes_in_what_is_made_and_deleted_and_the_code_it_is_drawn_by() {
    let zinc = || {
        let zinc = json!({ "picture": "pictures/worn.png" });
        made().row("material", "zinc", zinc)
    };
    const BOXES: [(Vec3, Vec3); 1] = [(Vec3::ZERO, Vec3::splat(0.7))];
    let part = |name, high| BoxedNode {
        name,
        boxes: &BOXES,
        color: [0.5, high, 0.5, 1.0],
    };
    let reshaped = testkit::named_boxes_glb(&[part("enamel", 0.3), part("wick", 0.9)]);
    let added = [
        ("a prop nothing names", made().prop("zither", json!([]))),
        (
            "the lantern's model",
            made().part("prop", "lantern", &PROP_GLB.named("", "glb"), reshaped),
        ),
        (
            "a material the lantern is given",
            zinc().edit("prop", "lantern", |lantern| {
                lantern["materials"]["enamel"] = json!(path("material", "zinc"));
            }),
        ),
        (
            "a wall the house is given",
            zinc()
                .row(
                    "wall",
                    "zinc",
                    json!({ "made_of": path("material", "zinc"), "thick": 0.2 }),
                )
                .edit("building", "house", |house| {
                    house["walls"] = json!([path("wall", "zinc")]);
                }),
        ),
    ];
    let recoded = DRAWN.map(|(shader, stage)| {
        let source = format!("{}\n// Drawn as it is.\n", stage.spec().blank);
        (shader, made().shader_with(shader, set_by(stage), &source))
    });
    let mut edited = Edited::of(made());
    let before = edited.files.clone();
    let mut wrong = Vec::new();
    for (case, game) in added.into_iter().chain(recoded) {
        for (files, how) in [(game.folder(), "made"), (before.clone(), "gone")] {
            let taken = edited.take(files).expect("the game loads");
            assert_eq!(taken.restood, Restood::Stood, "{case} {how}");
            wrong.extend(taken.wrong(&format!("{case}, {how}")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A scenery takes in what its things rest on and stand in as an edit leaves it, however far off
/// the thing itself stands: one lying on what was slid from under its edge, one the ground is
/// raised under, one whose support comes to float, a wall a gate is set in from the next stretch of
/// ground, a door whose kind was told of its leaf before any stood. After each edit it shows all that
/// one stood from the start of the edited game does.
#[test]
fn a_scenery_takes_in_what_its_things_rest_on_and_stand_in_edited() {
    let at = |prop: &str, x: f64| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": x, "y": 8.0 } });
    let things = || {
        vec![
            at("rug", RUG),
            at("slab", SLAB),
            at("shed", SHED),
            at("lamp", LAMP),
            at("wall", WALL),
        ]
    };
    let house = json!({
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": 100.0, "y": 2.0 },
        "storeys": [{
            "rooms": [[[0, 0], [16, 0], [16, 12], [0, 12]]],
            "openings": [{ "at": [8, 0] }],
        }],
    });
    let with = |more: Value| {
        let mut scene = things();
        scene.push(more);
        json!(scene)
    };
    let leafed = |game: Game| {
        game.edit("prop", "door", |door| {
            door["opening"]["leaf"] = json!("leaf")
        })
    };
    let base = || rested(json!(things()));
    let flooded = || {
        let size = raised(SLAB - 0.5..SLAB + 0.5).size();
        let over = LiquidSurface::from_fn(size, testkit::HEIGHTS, |_, _| Meters(1.0));
        base().liquid("field", &over)
    };
    let afloat = |game: Game| game.edit("prop", "slab", |slab| slab["stands"] = json!("afloat"));
    let mut without = things();
    without.remove(1);
    let cases = [
        (
            "the slab under the rug's edge taken away",
            rested(json!(without)),
        ),
        (
            "the ground raised under the slab",
            base().ground("field", &raised(SLAB - 0.5..SLAB + 0.5)),
        ),
        (
            "the ground raised under a rug's edge",
            rested(json!(without)).ground("field", &raised(SLAB - 0.5..SLAB + 0.5)),
        ),
        (
            "the ground raised under the shed's middle",
            base().ground("field", &raised(SHED - 0.5..SHED + 0.5)),
        ),
        (
            "the ground raised under the lamp",
            base().ground("field", &raised(LAMP - 0.5..LAMP + 0.5)),
        ),
        ("the lamp moved", {
            let mut scene = things();
            scene[3] = at("lamp", LAMP + 1.0);
            rested(json!(scene))
        }),
        ("a gate set in the wall", rested(with(at("gate", GATE)))),
        (
            "how low the ground may lie",
            base().edit("area", "field", |area| {
                area["relief"]["lowest"] = json!(testkit::HEIGHTS.lowest.0 * 2.0);
            }),
        ),
        ("liquid let in over the slab", flooded()),
        ("the slab set afloat", afloat(flooded())),
        ("the slab set aground", flooded()),
        ("the door's leaf told of", leafed(base())),
        (
            "a door told of its leaf placed",
            leafed(rested(with(house))),
        ),
    ];
    let mut edited = Edited::of(base());
    let mut wrong = Vec::new();
    for (case, game) in cases {
        let taken = edited.take(game.folder()).expect("the game loads");
        assert_eq!(taken.restood, Restood::Stood, "{case}");
        wrong.extend(taken.wrong(case));
    }
    let doorway = StoreyPos::ground(Pos::new(104.0, 2.3));
    if !edited.here.opens_to(doorway) {
        wrong.push("the door placed last stays shut as a body comes to it".to_owned());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A ground laid over the area's, as a stroke shapes it, stays while the scenery takes an edit in,
/// until another is laid: the area's own then lies as the edit left it, with all that rests on it.
#[test]
fn a_ground_laid_over_the_areas_stays_as_the_scenery_takes_an_edit_in() {
    let lamp = |x: f64| json!([{ "type": "thing", "prop": path("prop", "lamp"), "at": { "x": x, "y": 8.0 } }]);
    let mut edited = Edited::of(rested(lamp(LAMP)));
    let lay = |here: &mut Viewed, heights: Option<&Heightfield>| {
        let area = here.area.clone();
        let own = ShapedGround::of(&area);
        let ground = ShapedGround {
            heights: heights.unwrap_or(own.heights),
            ..own
        };
        scenery::lay_ground(here.app.world_mut(), here.stood, ground);
        settle(&mut here.app, |app| !scenery::standing(app.world_mut()));
    };
    let lies =
        |here: &Viewed| scenery::told(here.app.world(), here.stood, testkit::off())[0].clone();
    lay(&mut edited.here, Some(&raised(LAMP - 1.0..LAMP + 1.0)));
    let laid = lies(&edited.here);
    let game = rested(lamp(LAMP + 0.5)).ground("field", &raised(SHED - 0.5..SHED + 0.5));
    let taken = edited.take(game.folder()).expect("the game loads");
    assert_eq!(taken.restood, Restood::Stood);
    assert_eq!(lies(&edited.here), laid);
    lay(&mut edited.here, None);
    let apart = edited.here.shown().apart(&edited.shown);
    assert!(apart.is_empty(), "{apart:#?}");
}

/// A stroke that lays a terrain new to its area numbers those the ways lay after it otherwise, and
/// nothing it doesn't touch is drawn or grows otherwise for that, in any frame.
#[test]
fn a_stroke_that_numbers_terrains_otherwise_leaves_what_it_does_not_touch() {
    let mut here = Edited::of(with_ways(&["ride"])).here;
    let content = here.content.clone();
    let id = (content.by_path(&path("area", "field"))).expect("the field");
    let was: &AreaDef = id.get(&content);
    let clover = (content.by_path(&path("terrain", "clover"))).expect("the clover");
    let mut now = was.clone();
    now.terrains.number(clover).expect("a number for it");
    let played = wait_for(|off| {
        let picture = area::picture(&content, area::Pictured::Area(id), area::Kept::All, off);
        let picture = picture.expect("the field is pictured");
        now.played_ground(&content, ModulesChanged::default(), &picture, off)
    });
    assert_ne!(played.terrains, here.area.terrains);

    let standing = here.shown();
    let mut lies = scenery::told(here.app.world(), here.stood, testkit::off());
    let painted = here.handed.painted(&mut here.app, here.stood);
    let ground = ShapedGround::played(&played, (&played.terrains, &played.liquids));
    scenery::lay_ground(here.app.world_mut(), here.stood, ground);
    let (handed, stood) = (&mut here.handed, here.stood);
    settle(&mut here.app, |app| {
        assert!(handed.painted(app, stood) == painted, "another's look");
        !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
    });
    lies.extend(scenery::told(here.app.world(), here.stood, testkit::off()));
    let apart = here.shown().apart(&standing);
    // What ground lies there is told otherwise, being the stroke's.
    let drawn = |told: &&String| !lies.iter().any(|lies| told.ends_with(lies));
    let apart: Vec<&String> = apart.iter().filter(drawn).collect();
    assert!(apart.is_empty(), "{apart:#?}");
}

/// A strand lies along the edge of the liquid wherever that is moved to: as ground is raised out of
/// the liquid, the strand moves with the shore, where a stroke lays it so and where a scenery takes
/// the edit in, though its far side lies well off all that was raised.
#[test]
fn a_strand_follows_the_shore_as_the_ground_is_raised_out_of_the_liquid() {
    let size = ground::GroundSize {
        width: 128,
        height: 16,
    };
    let metre = ground::SAMPLES_PER_METER;
    let mut lake = LiquidSurface::dry(size, testkit::HEIGHTS);
    lake.set_samples((0, 0), 56 * metre, 16 * metre, |_, _| Some(Meters(0.5)));
    let mut level = Heightfield::new(size, testkit::HEIGHTS);
    level.set_samples((0, 0), 128 * metre, 16 * metre, |_, _| Some(Meters(0.0)));
    let mut raising = level.clone();
    raising.set_samples((46 * metre, 0), 10 * metre, 16 * metre, |_, _| {
        Some(Meters(1.5))
    });
    let strand = || {
        let made =
            json!({ "rules": [{ "terrain": path("terrain", testkit::ROCK), "shore": 24.0 }] });
        let field = rested(json!([])).liquid("field", &lake);
        let field = field.ground("field", &level).hero("field", 120.0, 8.0);
        field.edit("area", "field", |area| area["made"] = made.clone())
    };
    let mut stroked = Edited::of(strand()).here;
    let area = stroked.area.clone();
    let ground = ShapedGround {
        heights: &raising,
        ..ShapedGround::of(&area)
    };
    scenery::lay_ground(stroked.app.world_mut(), stroked.stood, ground);
    settle(&mut stroked.app, |app| !scenery::standing(app.world_mut()));

    let mut edited = Edited::of(strand());
    let game = strand().ground("field", &raising);
    let taken = edited.take(game.folder()).expect("the game loads");
    let wrong = taken.wrong("the ground raised out of the liquid");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let painted = |view: &mut Viewed| view.handed.painted(&mut view.app, view.stood);
    assert!(
        painted(&mut stroked) == painted(&mut edited.beside),
        "a stroke lays the strand otherwise than the edited game has it"
    );
}

/// What a scenery stands for a node set aside is drawn no more from that frame on, its light and
/// all it plays with it, and everything else is. Named no longer, it is drawn as it was; moved or
/// deleted meanwhile, it never shows again where it stood, and the scenery shows all that one
/// stood from the start of the edited game does.
#[test]
fn what_a_node_set_aside_stands_is_drawn_no_more_and_never_again_where_an_edit_took_it_from() {
    let at = |prop: &str, x: f64| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": x, "y": 8.0 } });
    let deleted = json!([at("slab", GATE)]);
    let moved = json!([at("lamp", LAMP + 3.0), at("slab", GATE)]);
    for (edited, now_at) in [(deleted, None), (moved, Some(LAMP + 3.0))] {
        let disk = tempfile::tempdir().expect("a scratch folder");
        let game = rested(json!([at("lamp", LAMP), at("slab", GATE)]));
        game.write_to(disk.path());
        let mut here = Viewed::of(&game.load(), disk.path());
        let whole = here.shown();
        let sources = here.area.parts.every::<PropSource>().into_iter();
        let mut lamps =
            sources.filter(|(_, source)| source.placed().is_some_and(|prop| prop.at.x == LAMP));
        let lamp = here.area.place_of(lamps.next().expect("the lamp").0.node);
        let yard = here.content.ids::<AreaDef>().next().expect("the yard");
        let placed = area::placed(&here.content, yard);
        let lamp = placed.origin_of(&placed[lamp.expect("it is placed") as usize]);
        let lamp = HashSet::from([lamp.to_string()]);
        let aside = |here: &mut Viewed, nodes: &HashSet<String>| {
            scenery::set_aside(here.app.world_mut(), here.stood, nodes);
            here.handed.shown(&mut here.app, here.stood, here.camera)
        };
        let alone = |here: &Viewed| {
            let told = scenery::told(here.app.world(), here.stood, testkit::off());
            let alone = |told: &&String| told.starts_with("light") || told.starts_with("acting");
            told.iter().filter(alone).count()
        };
        assert!(whole.stands_at(LAMP, 8.0) && whole.stands_at(GATE, 8.0));
        assert_eq!(alone(&here), 2);

        let without = aside(&mut here, &lamp);
        assert!(!without.stands_at(LAMP, 8.0) && without.stands_at(GATE, 8.0));
        assert_eq!(alone(&here), 0);
        assert!(!here.shown().stands_at(LAMP, 8.0));

        aside(&mut here, &HashSet::new());
        let apart = here.shown().apart(&whole);
        assert!(apart.is_empty(), "named no longer: {apart:#?}");

        aside(&mut here, &lamp);
        let game = rested(edited);
        game.write_to(disk.path());
        let content = game.load();
        let area = pictured(&content);
        hold(&mut here.app, &content);
        let restood = restand(&mut here.app, &mut here.stood, &content, &area);
        assert_eq!(restood, Restood::Stood);
        (here.content, here.area) = (content, area);
        assert!(!aside(&mut here, &HashSet::new()).stands_at(LAMP, 8.0));
        settle(&mut here.app, |app| {
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
        let shown = here.shown();
        assert!(!shown.stands_at(LAMP, 8.0));
        assert!(now_at.is_none_or(|now_at| shown.stands_at(now_at, 8.0)));
        let apart = shown.apart(&Viewed::of(&here.content, disk.path()).shown());
        assert!(apart.is_empty(), "{apart:#?}");
    }
}

/// Ground a frame reads that isn't at hand is worked out beside the frames by the scenery that
/// stands on it, whoever read it, so the same read tells it as it is a while after. A view covered
/// meanwhile stays covered until it does.
#[test]
fn ground_read_before_it_is_at_hand_is_put_right_by_the_scenery_on_it() {
    let disk = tempfile::tempdir().expect("a folder for the game");
    let size = ground::GroundSize {
        width: 128,
        height: ground::MIN_SIDE,
    };
    let sheltered = RainMap::from_fn(size, |column, _| f64::from(column % 2));
    let game = rested(json!([])).tiles("field", area::RAIN, &sheltered);
    // A ground is read out of the one it was written from for as long as that is held.
    drop(sheltered);
    game.write_to(disk.path());
    let mut here = Viewed::of(&game.load(), disk.path());
    let area = here.area.clone();
    let spot = Pos::new(LAMP, 8.0);
    let under = Rect::new(spot, Size::zero());
    assert!(
        !area.rain.is_warm(under),
        "nothing asked for that ground yet"
    );
    area.at_hand().rain_share(spot);
    let waited_on = |app: &App| app.world().resource::<WorkUnderWay>().awaited();
    here.app.update();
    assert!(waited_on(&here.app), "a covered view waits for it");
    testkit::until(&mut here.app, |app| !waited_on(app));
    assert!(area.rain.is_warm(under));
    let whole = wait_for(|off| area.whole(off).rain_share(spot));
    assert_eq!(area.at_hand().rain_share(spot), whole);
}

/// The canopy goes on after edits that come faster than it is worked out. One under way as others
/// follow is laid all the same, and the next is that of all of them; an edit that changes nothing
/// seen from above has none worked out.
#[test]
fn the_canopy_goes_on_after_edits_that_outrun_it() {
    let slab = |x: f64| {
        rested(
            json!([{ "type": "thing", "prop": path("prop", "slab"), "at": { "x": x, "y": 8.0 } }]),
        )
    };
    let disk = tempfile::tempdir().expect("a scratch folder");
    slab(SLAB).write_to(disk.path());
    let mut here = Viewed::of(&slab(SLAB).load(), disk.path());
    let canopy_of = |game: Game| Viewed::of(&game.load(), disk.path()).canopy();
    let [first, last] = [SLAB + 10.0, SLAB + 30.0].map(|x| canopy_of(slab(x)));
    assert_ne!(first, last, "the canopy tells the two apart");

    let stood = here.canopy();
    let hold = here.hold_canopy();
    here.outrun_canopy(slab(SLAB + 10.0));
    assert!(here.works_out_canopy());
    here.outrun_canopy(slab(SLAB + 20.0));
    here.outrun_canopy(slab(SLAB + 30.0));
    drop(hold);
    let hold = here.hold_canopy();
    while here.canopy() == stood {
        here.app.update();
    }
    here.outrun_all_but_canopy();
    assert!(here.canopy() == first, "the one under way is laid");
    drop(hold);
    settle(&mut here.app, |app| !scenery::standing(app.world_mut()));
    assert!(
        here.canopy() == last,
        "the one laid last is of the last edit"
    );

    let mut worked_out = 0;
    for stroke in 0..10 {
        let hold = here.hold_canopy();
        let raised = raised(4.0..5.0 + f64::from(stroke));
        here.outrun_canopy(slab(SLAB + 30.0).ground("field", &raised));
        worked_out += u32::from(here.works_out_canopy());
        drop(hold);
        settle(&mut here.app, |app| !scenery::standing(app.world_mut()));
        assert!(here.canopy() == last);
    }
    assert_eq!(worked_out, 0, "of ten strokes that move no prop");
}

/// The field of [`made`], with what `ways` lay over it: heather under a "ride" and clover under a
/// "green", each grown over by a cover and stands of its own.
fn with_ways(ways: &[&str]) -> Game {
    let covered = |game: Game, name: &str, color: [u8; 4]| {
        let props = json!({
            "props": [{ "prop": path("prop", "pebble") }], "per_square_meter": 0.5,
            "size": [0.2, 0.4], "tint": [color, color],
        });
        game.row(
            "terrain",
            name,
            json!({
                "color": color,
                "footstep": path("sound", testkit::STEP),
                "litter": {
                    "drawn_by": drawn_by("meadow"), "seed": color[0], "sheet": true,
                    "layers": [props, blades(0.4)],
                },
                "stands": [{
                    "props": [{ "prop": path("prop", "tuft") }],
                    "per_square_meter": 0.05, "size": [0.8, 1.2],
                }],
            }),
        )
    };
    let game = || {
        let game = covered(made(), "heather", [120, 60, 110, 255]);
        let game = covered(game, "clover", [40, 130, 60, 255]);
        let game = game.edit("terrain", "clover", |clover| {
            clover["picture"] = json!({ "image": "pictures/ground.png", "tile": 3.0 });
            clover["stands"] = json!([]);
        });
        let bed = |terrain| json!({ "width": 2.0, "terrain": path("terrain", terrain) });
        game.row("way", "ride", bed("heather"))
            .row("way", "green", bed("clover"))
    };
    game().edit_scene("field", |scene| {
        let scene = scene.as_array_mut().expect("a scene");
        scene.extend(ways.iter().map(|way| {
            let x = if *way == "ride" { 70.0 } else { 80.0 };
            json!({
                "type": "way", "way": path("way", way),
                "points": [{ "x": x, "y": 5.0 }, { "x": x, "y": 14.0 }],
            })
        }));
    })
}

/// A field's ground, flat but raised `over` a stretch along its middle.
fn raised(over: std::ops::Range<f64>) -> Heightfield {
    let mut ground = Heightfield::new(
        ground::GroundSize {
            width: 128,
            height: ground::MIN_SIDE,
        },
        testkit::HEIGHTS,
    );
    let sample = |at: f64| (at * f64::from(ground::SAMPLES_PER_METER)) as u32;
    let wide = sample(over.end) - sample(over.start);
    ground.set_samples(
        (sample(over.start), sample(4.0)),
        wide,
        sample(8.0),
        |_, _| Some(Meters(1.5)),
    );
    ground
}

/// Where the things of [`rested`] stand along the field: the rug and the shed reach over into the
/// next stretch of ground from the one they stand on, and the gate stands in the next one from the
/// wall's.
const RUG: f64 = 28.0;
const SLAB: f64 = 35.0;
const SHED: f64 = 60.0;
const LAMP: f64 = 76.0;
const WALL: f64 = 92.0;
const GATE: f64 = 98.5;

/// A field holding `scene`, with what it takes for things to rest on one another: a wide rug that
/// lies along what is under it, a slab, a wide shed, a lamp that glows, a wall and a gate to set in
/// it, and a kind of house whose doors have a leaf.
fn rested(scene: Value) -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let boxed = |size: Vec3| box_glb(size, "stone", grey);
    housed(scene)
        .vfx("glow")
        .prop_of(
            "rug",
            boxed(Vec3::new(16.0, 0.05, 4.0)),
            json!({ "footprint": [], "stands": "snap" }),
        )
        .prop_of("slab", boxed(Vec3::new(1.0, 0.5, 4.0)), json!({ "footprint": [] }))
        .prop_of("shed", boxed(Vec3::new(14.0, 2.0, 6.0)), json!({ "footprint": [] }))
        .prop_of(
            "lamp",
            boxed(Vec3::splat(0.5)),
            json!({
                "footprint": [],
                "light": { "color": [255, 200, 90], "brightness": 2.0, "radius": 5.0, "height": 1.0 },
                "effects": [{ "play": { "effect": path("effect", "glow") } }],
            }),
        )
        .prop_of(
            "wall",
            boxed(Vec3::new(16.0, 3.0, 0.4)),
            json!({ "footprint": [], "carvable": true }),
        )
        .prop_of(
            "gate",
            boxed(Vec3::new(2.0, 2.0, 0.2)),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .prop_of(
            "door",
            testkit::named_boxes_glb(&[
                BoxedNode {
                    name: "frame",
                    boxes: &[(Vec3::new(-0.9, 0.0, 0.0), Vec3::new(0.2, 2.2, 0.1))],
                    color: grey,
                },
                BoxedNode {
                    name: "leaf",
                    boxes: &[(Vec3::new(0.1, 0.0, 0.0), Vec3::new(1.8, 2.2, 0.1))],
                    color: grey,
                },
            ]),
            json!({ "footprint": [], "opening": {} }),
        )
}

/// Whether what a scenery stands shows a value, or it is for others to tell: what is heard, what
/// things do, and what is told the world each frame from the area itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    Shown,
    Elsewhere,
}

/// A field of the `thing` of the type `table` in the game [`made`] makes, said otherwise.
struct Says {
    table: &'static str,
    thing: &'static str,
    field: &'static str,
    to: Value,
    shows: Shows,
}

impl Says {
    /// The files of `folder` once it is said.
    fn said_in(&self, folder: &MemoryFolder) -> MemoryFolder {
        self.edited(folder, |row| row[self.field] = self.to.clone())
    }

    /// Where `folder` holds the thing.
    fn file(&self, folder: &MemoryFolder) -> String {
        let (table, thing) = match self.table {
            LIGHT => ("area", self.thing),
            table => (table, self.thing),
        };
        let file = fields_file(&path(table, thing));
        assert!(folder.files.contains_key(&file), "no {file}");
        file
    }

    fn row(&self, folder: &MemoryFolder) -> Value {
        let file = &folder.files[&self.file(folder)];
        let mut row: Value = serde_json::from_slice(file).expect("json");
        match self.table {
            LIGHT => row["light"].take(),
            _ => row,
        }
    }

    /// The files of `folder` once `edit` is made of what the thing states.
    fn edited(&self, folder: &MemoryFolder, edit: impl FnOnce(&mut Value)) -> MemoryFolder {
        let mut folder = folder.clone();
        let file = self.file(&folder);
        let mut row: Value = serde_json::from_slice(&folder.files[&file]).expect("json");
        edit(match self.table {
            LIGHT => &mut row["light"],
            _ => &mut row,
        });
        (folder.files).insert(file, row.to_string().into_bytes().into());
        folder
    }
}

/// An area's light, which is said in the area's own file.
const LIGHT: &str = "light";

/// What of a type's fields is a value by itself to a scenery: the language rules and scripts are
/// written in, which is for them to work out.
const WHOLE: &[&str] = &["Formula", "WhileRow", "ScriptNode", "Expr"];

/// The fields no edit tries: what is for others to take in however it is said, and what the schema
/// tells of but a load refuses.
const LEFT: &[(&str, &str)] = &[
    // Whoever plays an effect takes its layers in: a scenery reads of them only whether they coat
    // what they play on and how far they reach.
    ("effect", "/layers/"),
    // What a prop does.
    ("prop", "/routines/*/with/"),
    ("prop", "/script/layout/"),
    ("prop", "/while_active/"),
    // What only a stand may state, or only a litter.
    ("terrain", "/litter/layers/*/apart"),
    ("terrain", "/litter/layers/*/patches/"),
    ("terrain", "/litter/layers/*/props/*/keeps_to"),
    ("terrain", "/litter/layers/*/seed"),
    ("terrain", "/litter/layers/*/wading/"),
    ("terrain", "/stands/*/blade/"),
    ("terrain", "/stands/*/tint/"),
];

/// Whether `field` of a `table` is one of `fields`, or within one.
fn among(fields: &[(&str, &str)], table: &str, field: &str) -> bool {
    (fields.iter()).any(|(of, at)| *of == table && field.starts_with(at))
}

/// A scenery of [`made`] that takes in edits of the type `table`, one upon another.
struct Walk {
    table: &'static str,
    fields: Fields,
    base: MemoryFolder,
    edited: Edited,
    /// The fields an edit was made of, of those that hold no other.
    tried: BTreeSet<String>,
    wrong: Vec<String>,
}

impl Walk {
    /// Where the scenery comes to show otherwise than one stood from the start does as it takes in
    /// all of `says` and every value they hold made another, in an order `rng` picks, and what of
    /// the type no edit tries.
    fn wrong(table: &'static str, mut says: Vec<&Says>, mut rng: Rng) -> Vec<String> {
        let edited = Edited::of(made());
        let mut walk = Walk {
            table,
            fields: Fields::of(schema_of(table), WHOLE),
            base: edited.files.clone(),
            edited,
            tried: BTreeSet::new(),
            wrong: Vec::new(),
        };
        for last in (1..says.len()).rev() {
            says.swap(last, rng.rand_range(0..last as u32 + 1) as usize);
        }
        let mut changed = BTreeSet::new();
        let mut unseen = Vec::new();
        for said in says {
            let before = walk.edited.files.clone();
            let shown = walk.say(said);
            if said.shows == Shows::Shown && !shown {
                unseen.push(said);
            }
            walk.change_all(said, &mut changed, &mut rng);
            if rng.rand_range(0..4) == 0 {
                let taken = walk.take(before, said.field, "what it was before");
                taken.expect("the game loaded so before");
            }
        }
        // What another edit hid shows by itself.
        for said in unseen {
            let taken = walk.take(walk.base.clone(), said.field, "all as it was made");
            taken.expect("the game loads");
            if !walk.say(said) {
                (walk.wrong).push(format!("{} {} isn't shown", said.thing, said.field));
            }
        }
        let untried = walk.fields.all();
        let untried: Vec<&String> = (untried.difference(&walk.tried))
            .filter(|field| !among(LEFT, table, field))
            .collect();
        if !untried.is_empty() {
            (walk.wrong).push(format!("no edit of a {table} tries {untried:?}"));
        }
        walk.wrong
    }

    /// Makes the edit `said` of the files as they stand, or of those the game was made of where
    /// what came before doesn't go with it: whether it changed what is shown.
    fn say(&mut self, said: &Says) -> bool {
        let how = format!("{} said of {}", said.to, said.thing);
        let files = said.said_in(&self.edited.files);
        if let Ok(shown) = self.take(files, said.field, &how) {
            return shown;
        }
        let taken = self.take(self.base.clone(), said.field, "all as it was made");
        taken.expect("the game loads");
        let taken = self.take(said.said_in(&self.base), said.field, &how);
        taken.unwrap_or_else(|refused| {
            (self.wrong).push(format!("the {}: {how}, refused: {refused}", said.field));
            true
        })
    }

    /// Makes another of each value `said` holds, and takes each out, but of the fields `changed`
    /// already; some of it is taken back.
    fn change_all(&mut self, said: &Says, changed: &mut BTreeSet<String>, rng: &mut Rng) {
        let at = format!("/{}", said.field);
        let places = self.fields.places(&said.row(&self.edited.files));
        for place in places {
            if !place.pointer.starts_with(&at) {
                continue;
            }
            if place.last {
                self.tried.insert(place.field.clone());
            }
            if !changed.insert(place.field.clone()) {
                continue;
            }
            let files = self.edited.files.clone();
            let row = said.row(&files);
            let Some(value) = row.pointer(&place.pointer) else {
                continue;
            };
            let how = |other: &Value| format!("{other} in place of {value} of {}", said.thing);
            for other in place.others(value, files.files.keys()) {
                let now = said.edited(&files, |row| {
                    *row.pointer_mut(&place.pointer).expect("the value") = other.clone();
                });
                if self.take(now, &place.field, &how(&other)).is_ok() {
                    break;
                }
            }
            if rng.rand_range(0..4) == 0 {
                let taken = self.take(files.clone(), &place.field, "it as it was");
                taken.expect("the game loaded so before");
            }
            if place.pointer != at {
                let now = self.edited.files.clone();
                let without = said.edited(&now, |row| take_out(row, &place.pointer));
                let how = how(&Value::Null);
                if self.take(without, &place.field, &how).is_ok() {
                    let taken = self.take(now, &place.field, "it back again");
                    taken.expect("the game loaded so before");
                }
            }
        }
    }

    /// Has the scenery take in `files`, in which `how` is so of the field `field`: whether that
    /// changed what is shown, or why the game doesn't load.
    fn take(&mut self, files: MemoryFolder, field: &str, how: &str) -> Result<bool, String> {
        let taken = self.edited.take(files)?;
        let case = format!("the {} {field}, {how}", self.table);
        if taken.restood == Restood::Anew {
            self.wrong.push(format!("{case}: it stands anew"));
        }
        self.wrong.extend(taken.wrong(&case));
        Ok(taken.changed)
    }
}

/// Takes what stands at `pointer` out of what holds it.
fn take_out(row: &mut Value, pointer: &str) {
    let (holder, key) = pointer.rsplit_once('/').expect("a place in it");
    match row.pointer_mut(holder) {
        Some(Value::Object(fields)) => {
            fields.remove(&key.replace("~1", "/").replace("~0", "~"));
        }
        Some(Value::Array(entries)) => {
            entries.remove(key.parse().expect("a place in the list"));
        }
        _ => {}
    }
}

/// The thing of the type `table` whose fields are edited, but where an edit names another.
fn edited_of(table: &str) -> &'static str {
    match table {
        LIGHT => "field",
        "prop" => "lantern",
        "material" => "stone",
        "terrain" => testkit::TURF,
        "liquid" => testkit::POND,
        "weather" => "field",
        "effect" => "glow",
        other => panic!("no {other} is edited"),
    }
}

fn schema_of(table: &str) -> Value {
    match table {
        LIGHT => schemars::schema_for!(AreaLight).to_value(),
        _ => {
            let shapes = registry().shapes();
            let shape = shapes.tables.iter().find(|shape| shape.table == table);
            shape.expect("a type of content").shape.clone()
        }
    }
}

/// A scenery of a game being edited, and beside it, in a world of its own, one stood from the start
/// of the files each time they change.
struct Edited {
    registry: &'static ContentRegistry,
    disk: tempfile::TempDir,
    files: MemoryFolder,
    here: Viewed,
    beside: Viewed,
    /// What the scenery beside shows.
    shown: Shown,
}

/// What came of an edit taken in.
struct Taken {
    restood: Restood,
    /// Whether anything is shown otherwise than before.
    changed: bool,
    /// What the scenery shows otherwise than one stood from the start.
    apart: Vec<String>,
    missing: u32,
    /// How many frames drew any of the ground in a look it has neither before nor after.
    miscolored: u32,
    /// How much of what stands is made again.
    again: u32,
}

impl Taken {
    fn wrong(&self, case: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        if !self.apart.is_empty() {
            let (how, apart) = (self.restood, &self.apart);
            wrong.push(format!("{case}: {how:?}, it shows otherwise: {apart:#?}"));
        }
        if self.missing > 0 {
            let missing = self.missing;
            wrong.push(format!("{case}: {missing} that stood left the view"));
        }
        if self.miscolored > 0 {
            let frames = self.miscolored;
            wrong.push(format!(
                "{case}: {frames} frames drew ground in another's look"
            ));
        }
        wrong
    }
}

impl Edited {
    fn of(game: Game) -> Edited {
        let disk = tempfile::tempdir().expect("a scratch folder");
        let (registry, files) = (game.registry(), game.folder());
        game.write_to(disk.path());
        let content = game.load();
        let mut worlds = [(); 2].map(|()| Viewed::of(&content, disk.path()));
        let shown = worlds[1].shown();
        let [here, beside] = worlds;
        Edited {
            registry,
            disk,
            files,
            here,
            beside,
            shown,
        }
    }

    /// Has the scenery take in the game as `files` hold it, as an editor has it: nothing changes
    /// where a load refuses them.
    fn take(&mut self, files: MemoryFolder) -> Result<Taken, String> {
        let loaded = load_making(
            self.registry,
            Arc::new(files.clone()),
            "the edited game did not load",
            LoadPurpose::Check,
            MadeBefore::default(),
            |_| None,
            testkit::off(),
        );
        let loaded = loaded
            .and_then(Content::held)
            .map_err(|report| report.to_string())?;
        if loaded.stands_in() {
            return Err(format!("{:?} is still to be stated", loaded.stood_in()));
        }
        let was = std::mem::replace(&mut self.files, files);
        let named: BTreeSet<&String> = (was.files.keys()).chain(self.files.files.keys()).collect();
        let changed: Vec<String> = named
            .into_iter()
            .filter(|file| was.files.get(*file) != self.files.files.get(*file))
            .cloned()
            .collect();
        for file in &changed {
            if let Some(bytes) = self.files.files.get(file) {
                let file = self.disk.path().join(file);
                std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
                std::fs::write(file, bytes).expect("a written file");
            }
        }
        for file in changed.iter().filter(|file| !file.ends_with(".json")) {
            assets::reload(self.here.app.world_mut(), file);
            assets::reload(self.beside.app.world_mut(), file);
        }
        let reader = FolderReader::new(self.registry, Arc::new(self.files.clone()));
        let followed = reader.following(
            &self.here.content,
            &changed,
            Vec::new(),
            |_| None,
            testkit::off(),
        );
        assert!(followed.left.is_empty(), "{:?} stand", followed.left);

        let (restood, missing, miscolored, again) =
            self.here.take_in(all_standing(&followed.content));
        self.beside.stand_anew(loaded);
        let shown = self.beside.shown();
        let taken = Taken {
            restood,
            changed: !shown.apart(&self.shown).is_empty(),
            apart: self.here.shown().apart(&shown),
            missing,
            miscolored,
            again,
        };
        self.shown = shown;
        Ok(taken)
    }
}

/// A world with a scenery of the field of `content` in it.
struct Viewed {
    app: App,
    handed: HandedOver,
    content: Content,
    area: Arc<Area>,
    stood: scenery::Scenery,
    camera: Entity,
}

impl Viewed {
    fn of(content: &Content, disk: &Path) -> Viewed {
        let area = pictured(content);
        let mut app = client_of(content, disk);
        let handed = HandedOver::of(&mut app);
        hold(&mut app, content);
        let stood = stand(&mut app, &area);
        let eye = Transform::from_xyz(20.0, 12.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y);
        let graded = camera::picture(testkit::look().picture);
        let camera = (Camera3d::default(), graded, eye);
        let camera = app.world_mut().spawn(camera).id();
        Viewed {
            app,
            handed,
            content: content.clone(),
            area,
            stood,
            camera,
        }
    }

    /// What the scenery shows, lit as whoever plays the game has it, and the camera that sees it.
    fn shown(&mut self) -> Shown {
        let (area, stood, camera) = (self.area.clone(), self.stood, self.camera);
        let weather = area.weather.held_at(0, 0.0);
        settle(&mut self.app, |app| {
            scenery::light(
                app.world_mut(),
                &area,
                (&weather, &weather.cloud_cover()),
                Wind::default(),
                Daylight::Fixed,
                stood,
                camera,
            );
            true
        });
        self.handed.shown(&mut self.app, stood, camera)
    }

    /// Takes in `content` where the scenery stands, or stands it anew where it can't be: how, and
    /// how much that stood left the view meanwhile, how many frames drew any of the ground in a
    /// look it has neither before nor after, and how much that stands is made again.
    fn take_in(&mut self, content: Content) -> (Restood, u32, u32, u32) {
        let before = self.handed.painted(&mut self.app, self.stood);
        let area = pictured(&content);
        hold(&mut self.app, &content);
        self.content = content;
        let restood = restand(&mut self.app, &mut self.stood, &self.content, &area);
        self.area = area.clone();
        if restood == Restood::Anew {
            self.stand_in_place(&area);
            return (restood, 0, 0, 0);
        }
        self.app.update();
        let short = scenery::shortfalls(self.app.world()).total();
        let (handed, stood) = (&mut self.handed, self.stood);
        let mut frames = vec![handed.painted(&mut self.app, stood)];
        settle(&mut self.app, |app| {
            frames.push(handed.painted(app, stood));
            !scenery::standing(app.world_mut()) && !world::readying(app.world_mut())
        });
        let after = handed.painted(&mut self.app, stood);
        let miscolored = |frame: &&BTreeMap<GroundPiece, u64>| {
            (frame.iter()).any(|(piece, look)| {
                let known = [&before, &after].map(|painted| painted.get(piece));
                known.iter().any(Option::is_some) && !known.contains(&Some(look))
            })
        };
        let miscolored = frames.iter().filter(miscolored).count() as u32;
        (restood, short.missing, miscolored, short.stale)
    }

    /// Holds the canopies worked out from now on back.
    fn hold_canopy(&self) -> WorkHold {
        let work = self.app.world().resource::<Work>();
        work.hold(|kind| std::ptr::eq(kind, &scenery::CANOPY))
    }

    fn works_out_canopy(&self) -> bool {
        let under_way = &self.app.world().resource::<WorkUnderWay>().0;
        (under_way.iter()).any(|working| std::ptr::eq(working.kind, &scenery::CANOPY))
    }

    fn canopy(&mut self) -> BTreeMap<GroundPiece, u64> {
        self.handed.canopy(&mut self.app, self.stood)
    }

    /// Takes in `game` where the scenery stands, whatever canopy is held back.
    fn outrun_canopy(&mut self, game: Game) {
        self.content = game.load();
        self.area = pictured(&self.content);
        hold(&mut self.app, &self.content);
        let restood = restand(&mut self.app, &mut self.stood, &self.content, &self.area);
        assert_eq!(restood, Restood::Stood);
        self.outrun_all_but_canopy();
    }

    /// Steps the world until the canopy alone is still to come.
    fn outrun_all_but_canopy(&mut self) {
        settle(&mut self.app, |app| {
            let under_way = &app.world().resource::<WorkUnderWay>().0;
            // A view that lacks its canopy is told as not drawn yet either.
            let canopy = [
                &scenery::CANOPY,
                &scenery::GROWING_CANOPY,
                &scenery::DRAWING_SCENERY,
                &scenery::SURROUNDINGS,
            ];
            (under_way.iter())
                .all(|working| canopy.iter().any(|it| std::ptr::eq(working.kind, *it)))
        });
    }

    fn stand_anew(&mut self, content: Content) {
        let area = pictured(&content);
        hold(&mut self.app, &content);
        self.content = content;
        self.stand_in_place(&area);
    }

    fn stand_in_place(&mut self, area: &Arc<Area>) {
        self.area = area.clone();
        scenery::despawn(self.app.world_mut(), self.stood);
        self.stood = stand(&mut self.app, area);
    }

    /// Whether a door of the scenery opens to a body that comes to `at`.
    fn opens_to(&mut self, at: StoreyPos) -> bool {
        let shut = self.shown();
        scenery::bodies_stand(self.app.world_mut(), self.stood, &[at]);
        !self.shown().apart(&shut).is_empty()
    }
}

/// Has the world of `app` hold `content`, with how each of its props looks from above, which a
/// renderer would bake: each kind its own way.
fn hold(app: &mut App, content: &Content) {
    app.insert_resource(SkyNow::under(content, Sky::default()));
    app.insert_resource(content.clone());
    let mut kinds = app.world_mut().resource_mut::<PropKinds>();
    for prop in content.ids::<PropDef>() {
        let key = PropKinds::key(content, prop);
        let baked = blake3::hash(format!("{key:?}").as_bytes());
        let [red, green, blue, ..] = baked.as_bytes().map(|byte| f32::from(byte) / 255.0);
        let color = LinearRgba::rgb(red, green, blue);
        let seen = KindSeenFromAbove {
            look: LookFromAbove {
                color,
                cover: 0.5,
                lit: 0.5,
            },
            plan: Arc::new(PlanFromAbove {
                middle: Vec2::ZERO,
                reach: Meters(1.0),
                cover: Vec::new(),
                color,
            }),
            atlas: AtlasKey::from_bytes(*baked.as_bytes()),
        };
        kinds.learn(key, Some(Arc::new(seen)));
    }
}

/// A field with a thing of everything a scenery is made of: a lantern standing in a pond, sending
/// ripples and playing a glow, tufts growing all round it, and a house of the lantern's stone under
/// a sky that rains and snows.
fn made() -> Game {
    let house = json!({
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": 40.0, "y": 4.0 },
        "storeys": [{
            "rooms": [[[0, 0], [16, 0], [16, 10], [0, 10]]],
            "openings": [{ "at": [10, 0] }],
            "stairs": [{ "at": [3, 2], "rises": "east" }],
        }, {}],
    });
    let corners = |points: &[[f64; 2]]| {
        let points = points.iter().map(|[x, y]| json!({ "x": x, "y": y }));
        points.collect::<Vec<_>>()
    };
    let fence = json!({
        "type": "wall", "wall": path("wall", "fence"),
        "points": corners(&[[20.0, 10.0], [32.0, 10.0]]),
    });
    let hedge = json!({
        "type": "wall", "wall": path("wall", "hedge"),
        "points": corners(&[[20.0, 13.0], [24.0, 13.0]]),
    });
    let lane = json!({
        "type": "way", "way": path("way", "lane"),
        "points": corners(&[[26.0, 6.0], [26.0, 14.0]]),
    });
    let deck = json!({
        "type": "floor", "floor": path("floor", "deck"), "height": 1.0,
        "outline": corners(&[[52.0, 4.0], [58.0, 4.0], [58.0, 12.0], [52.0, 12.0]]),
    });
    let lantern = json!({
        "type": "thing", "prop": path("prop", "lantern"), "at": { "x": 8.0, "y": 8.0 },
    });
    let size = ground::GroundSize {
        width: 128,
        height: ground::MIN_SIDE,
    };
    let pond = LiquidSurface::from_fn(size, testkit::HEIGHTS, |column, _| {
        Meters(if column < 32 { 0.5 } else { -1.0 })
    });
    let part = |name, up, side| BoxedNode {
        name,
        boxes: Box::leak(Box::new([(Vec3::new(0.0, up, 0.0), Vec3::splat(side))])),
        color: [0.6, 0.6, 0.5, 1.0],
    };
    let snow = json!({
        "drawn_by": { "shader": path("shader", "falling") }, "shells": [6.0],
        "below": 0.0, "mixes": 2.0, "settles": 60.0, "melts": 60.0,
        "cover": [240, 240, 250],
    });
    let pictures = ["plain", "worn", "rough"].into_iter().zip(1u8..);
    let game = housed(json!([lantern, house, fence, hedge, lane, deck]))
        .liquid("field", &pond)
        .shader_of(
            "gleaming",
            PROP,
            &format!("{}\n// Gleams.\n", PROP.spec().blank),
        )
        .prop_of(
            "gate",
            box_glb(Vec3::new(2.0, 2.0, 0.1), "paint", [0.5, 0.4, 0.3, 1.0]),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .prop_of(
            "pane",
            box_glb(Vec3::new(0.6, 0.8, 0.1), "paint", [0.6, 0.7, 0.8, 1.0]),
            json!({ "footprint": [], "opening": { "passes": "sight" } }),
        )
        .prop("post", json!([]))
        .row(
            "wall",
            "fence",
            json!({ "made_of": path("material", "stone"), "thick": 0.2, "height": 1.0 }),
        )
        .row(
            "wall",
            "tall",
            json!({ "made_of": path("material", "slate"), "thick": 0.3, "height": 3.5 }),
        )
        .row(
            "wall",
            "hedge",
            json!({ "made_of": path("prop", "tuft"), "thick": 0.4, "apart": 1.0 }),
        )
        .row(
            "way",
            "lane",
            json!({ "width": 2.0, "terrain": path("terrain", testkit::ROCK) }),
        )
        .row(
            "floor",
            "deck",
            json!({ "made_of": path("material", "stone"), "thick": 0.3 }),
        )
        .shader_of(
            "lava",
            LIQUID,
            &format!("{}\n// Glows.\n", LIQUID.spec().blank),
        )
        .row("liquid", "ice", testkit::still_liquid())
        .row(
            "status_types",
            "bane",
            json!({ "name": "Bane", "harmful": true }),
        )
        .row(
            "status_effect",
            "soaked",
            json!({ "name": "Soaked", "icon": "icons/hero.png", "kind": "bane" }),
        )
        .row("work", "dig", json!({ "move": "dig" }))
        .edit("body", "hero", |hero| {
            hero["plays"]["dig"] = json!("attack")
        })
        .row(
            "material",
            "slate",
            json!({ "picture": "pictures/plain.png", "tile": 3.0 }),
        )
        .weather("elsewhere", json!({}))
        .routine("waits", json!({ "script": waits() }))
        .vfx("glow")
        .vfx("sparks")
        .sword()
        .row(
            "material",
            "enamel",
            json!({ "picture": "pictures/plain.png" }),
        )
        .sfx("hum")
        .asset("sounds/hum.wav", testkit::wav())
        .asset(
            "pictures/ground.png",
            plain_png(512, 512, [90, 80, 60, 255]),
        )
        .edit_settings(|settings| {
            settings["start"]["x"] = json!(42.0);
            settings["start"]["y"] = json!(6.0);
        })
        .prop_of(
            "lantern",
            testkit::named_boxes_glb(&[part("enamel", 0.0, 1.0), part("wick", 1.0, 0.2)]),
            json!({
                "footprint": [],
                "materials": { "enamel": path("material", "enamel") },
                "effects": [{ "play": { "effect": path("effect", "glow") } }],
                "ripples": { "every": 1.0, "size": 0.5, "strength": 0.5 },
            }),
        )
        .edit("material", "stone", |stone| {
            stone["picture"] = json!("pictures/plain.png")
        })
        .edit("building", "house", |house| {
            house["roof"]["shape"] = json!("gable");
            house["roof"]["height"] = json!(2.0);
            house["stairs"] = json!({
                "made_of": path("material", "stone"), "rise": 0.25, "going": 0.3, "width": 1.0,
            });
        })
        .row("building", "hut", json!({}))
        .row(
            "effect",
            "drawn",
            json!({ "lasts": 1.0, "params": drawn_by("glowing")["params"], "layers": [{
                "type": "shader", "shader": path("shader", "glowing"), "on": { "type": "body" },
                "blend": "add",
            }] }),
        )
        .edit("terrain", testkit::TURF, |turf| {
            for layer in 0..2 {
                turf["litter"]["layers"][layer]["per_square_meter"] = json!(0.25);
            }
            turf["stands"] = json!([{
                "props": [{ "prop": path("prop", "tuft") }], "among": "clumps",
                "per_square_meter": 0.05,
                "size": [0.8, 1.2],
            }]);
        })
        .edit("area", "field", |area| {
            area["light"]["dome"] = json!({ "shader": path("shader", "heavens") });
        })
        .edit("weather", "field", |weather| {
            weather["spells"] =
                json!([{ "name": "Wet", "rain": 1.0, "clouds": 1.0, "water": 1.0 }]);
            weather["rain"] = falling([4.0, 6.0]);
            weather["lightning"] = thunder(500.0);
            weather["snow"] = snow;
        });
    let game = DRAWN.into_iter().fold(game, |game, (shader, stage)| {
        game.shader_with(shader, set_by(stage), stage.spec().blank)
    });
    pictures.fold(game, |game, (name, shade)| {
        let picture = plain_png(8, 8, [shade * 40, 90, 60, 255]);
        game.asset(&format!("pictures/{name}.png"), picture)
    })
}

/// The shaders the game [`made`] makes is drawn by, each with where it draws. The code of the last,
/// a vfx's, is for whoever plays it to take in.
const DRAWN: [(&str, Stage); 6] = [
    ("meadow", COVER),
    ("stone", PROP),
    ("falling", RAIN),
    (testkit::POND, LIQUID),
    ("heavens", SKY),
    ("glowing", Stage::EFFECT),
];

/// What a shader that draws on `stage` states: something of every kind for whoever is drawn by it
/// to set.
fn set_by(stage: Stage) -> Value {
    json!({
        "stage": stage,
        "params": {
            "amount": { "default": 0.5, "min": 0.0, "max": 4.0 },
            "lit": { "default": false },
            "shade": { "default": [10, 20, 30] },
        },
    })
}

/// What is drawn by `shader`, all it may be told set.
fn drawn_by(shader: &str) -> Value {
    json!({
        "shader": path("shader", shader),
        "params": { "amount": 0.75, "lit": true, "shade": [90, 80, 70] },
    })
}

/// The piece of a cover that grows blades `high` high.
fn blades(high: f64) -> Value {
    json!({
        "blade": { "width": 0.05, "height": high }, "per_square_meter": 0.25,
        "size": [0.8, 1.2],
    })
}

/// Rain falling on `shells`.
fn falling(shells: [f64; 2]) -> Value {
    json!({
        "drawn_by": { "shader": path("shader", "falling") }, "shells": shells,
        "slant": 0.0, "wets": 10.0, "dries": 10.0,
    })
}

/// Lightning heard as far as `reach`.
fn thunder(reach: f64) -> Value {
    json!({
        "flash": 1.0, "clap": path("sound", "hum"), "roll": path("sound", "hum"),
        "near": 100.0, "reach": reach,
    })
}

/// What a thing does that only waits.
fn waits() -> Value {
    testkit::chain(
        json!({ "when_started": {} }),
        json!([{ "wait": { "seconds": 1 } }]),
    )
}

/// An edit of every field of everything the game [`made`] makes a scenery of.
fn everything_said() -> Vec<Says> {
    use Shows::{Elsewhere, Shown};
    let hum = || json!({ "sound": "sounds/hum.wav", "reach": 4.0 });
    let gleaming = || json!({ "shader": path("shader", "gleaming") });
    let coat = json!({
        "type": "shader", "shader": path("shader", "glowing"), "on": { "type": "body" }, "blend": "add",
    });
    let edits = [
        ("prop", "based_on", json!(path("prop", "tuft")), Elsewhere),
        ("prop", "materials", json!({}), Shown),
        ("prop", "footprint", box_footprint(32.0, 14.0), Shown),
        ("prop", "shadow", json!(false), Shown),
        ("prop", "fade", json!(true), Shown),
        ("prop", "shelter", json!(true), Elsewhere),
        ("prop", "stands", json!("afloat"), Shown),
        (
            "prop",
            "light",
            json!({ "color": [255, 200, 90], "brightness": 2.0, "radius": 5.0, "height": 1.0 }),
            Shown,
        ),
        (
            "prop",
            "effects",
            json!([{ "play": { "effect": path("effect", "sparks") } }]),
            Shown,
        ),
        ("prop", "sound", hum(), Elsewhere),
        (
            "prop",
            "ripples",
            json!({ "every": 1.0, "size": 2.0, "strength": 0.5 }),
            Shown,
        ),
        (
            "prop",
            "varies",
            json!({ "brightness": 0.2, "hue": 5.0 }),
            Shown,
        ),
        ("prop", "opening", json!({ "passes": "sight" }), Elsewhere),
        ("prop", "carvable", json!(true), Elsewhere),
        // A prop that does something stands as a thing of its own, not among the scenery's.
        ("prop", "use", json!({ "title": "Lantern" }), Shown),
        ("prop", "lasts", json!(5.0), Elsewhere),
        // Nothing a prop does is on it for a while, so none can state a rule here.
        ("prop", "while_active", json!([]), Elsewhere),
        ("prop", "heard_as", json!("lantern"), Elsewhere),
        ("prop", "script", waits(), Shown),
        (
            "prop",
            "routines",
            json!([{ "routine": path("routine", "waits") }]),
            Shown,
        ),
        (
            "material",
            "based_on",
            json!(path("material", "slate")),
            Shown,
        ),
        ("material", "picture", json!("pictures/worn.png"), Shown),
        ("material", "drawn_by", gleaming(), Shown),
        ("material", "relief", json!("pictures/rough.png"), Shown),
        ("material", "tile", json!(3.0), Shown),
        (
            "material",
            "footstep",
            json!(path("sound", "hum")),
            Elsewhere,
        ),
        ("material", "translucency", json!(0.5), Shown),
        ("material", "shadow", json!(false), Shown),
        (
            "material",
            "wear",
            json!({
                "mask": "pictures/worn.png", "mottle": "pictures/rough.png",
                "from": [40, 90, 30], "to": [90, 120, 60],
            }),
            Shown,
        ),
        (
            "material",
            "rolled",
            json!({ "rows": 4, "courses": 4, "proud": 0.05 }),
            Shown,
        ),
        (
            "terrain",
            "based_on",
            json!(path("terrain", testkit::ROCK)),
            Elsewhere,
        ),
        ("terrain", "color", json!([120, 150, 60, 255]), Shown),
        (
            "terrain",
            "footstep",
            json!(path("sound", "hum")),
            Elsewhere,
        ),
        (
            "terrain",
            "picture",
            json!({ "image": "pictures/ground.png", "tile": 4.0 }),
            Shown,
        ),
        (
            "terrain",
            "mottle",
            json!({ "across": 8.0, "strength": 0.3 }),
            Shown,
        ),
        ("terrain", "blocks", json!(true), Elsewhere),
        ("terrain", "silt", json!(0.5), Shown),
        (
            "terrain",
            "wet",
            json!({ "darkening": 0.5, "roughness": 0.2 }),
            Shown,
        ),
        ("terrain", "sounds", json!([hum()]), Elsewhere),
        (
            "terrain",
            "clumps",
            json!({ "seed": 3, "across": 8.0, "open": 0.5 }),
            Shown,
        ),
        ("terrain", "stands", json!([]), Shown),
        (
            "liquid",
            "based_on",
            json!(path("liquid", "ice")),
            Elsewhere,
        ),
        ("liquid", "color", json!([90, 30, 20]), Shown),
        ("liquid", "clarity", json!(1.0), Shown),
        ("liquid", "murk", json!(0.8), Shown),
        (
            "liquid",
            "drawn_by",
            json!({ "shader": path("shader", "lava") }),
            Shown,
        ),
        ("liquid", "footstep", json!(path("sound", "hum")), Elsewhere),
        ("liquid", "underfoot", json!("solid"), Shown),
        (
            "liquid",
            "wading",
            json!({ "slowest": 0.5, "deepest": 1.0, "too_deep": 2.0 }),
            Elsewhere,
        ),
        (
            "liquid",
            "ripples",
            json!({
                "speed": 1.0, "lasts": 2.0, "lasts_in_gale": 1.0, "froth": 1.0, "froths_at": 2.0,
            }),
            Elsewhere,
        ),
        ("liquid", "viscosity", json!(0.5), Elsewhere),
        ("liquid", "flow", json!({ "pace": 1.0 }), Elsewhere),
        (
            "liquid",
            "glow",
            json!({ "color": [255, 90, 20], "strength": 1.0 }),
            Shown,
        ),
        (
            "liquid",
            "gives",
            json!([{ "status": path("status_effect", "soaked"), "lasts": 2.0 }]),
            Elsewhere,
        ),
        (
            "liquid",
            "sounds",
            json!({ "still": hum()["sound"], "reach": 5.0 }),
            Elsewhere,
        ),
        ("liquid", "rain", json!("nothing"), Elsewhere),
        ("liquid", "snow", json!("settles"), Shown),
        ("liquid", "floats", json!(false), Elsewhere),
        (
            "liquid",
            "freezes",
            json!({ "below": 0.0, "into": path("liquid", "ice") }),
            Elsewhere,
        ),
        (
            "weather",
            "based_on",
            json!(path("weather", "elsewhere")),
            Elsewhere,
        ),
        (
            "weather",
            "spells",
            json!([{ "name": "Damp", "rain": 0.5, "clouds": 1.0, "water": 1.0 }]),
            Elsewhere,
        ),
        ("weather", "turns", json!(9.0), Elsewhere),
        ("weather", "patches", json!(64.0), Elsewhere),
        ("weather", "seed", json!(9), Elsewhere),
        ("weather", "rain", falling([3.0, 8.0]), Shown),
        ("weather", "snow", json!(null), Shown),
        ("weather", "lightning", thunder(1000.0), Elsewhere),
        (LIGHT, "sun", json!(null), Shown),
        (LIGHT, "dome", json!(null), Shown),
        (LIGHT, "ambient", json!([40, 40, 60]), Shown),
        (
            LIGHT,
            "grade",
            json!({ "color": [255, 220, 200], "strength": 0.2 }),
            Elsewhere,
        ),
        (LIGHT, "sky", json!("dark"), Shown),
        (LIGHT, "moist_scatter", json!(0.9), Elsewhere),
        (
            "effect",
            "based_on",
            json!(path("effect", "sparks")),
            Elsewhere,
        ),
        ("effect", "lasts", json!(3.0), Elsewhere),
        (
            "effect",
            "params",
            json!({ "strength": 1.0, "lit": true, "shade": [9, 8, 7] }),
            Elsewhere,
        ),
        ("effect", "layers", json!([coat]), Shown),
        ("effect", "socket", json!("wick"), Shown),
        (
            "effect",
            "on_actors_inside",
            json!(path("effect", "sparks")),
            Elsewhere,
        ),
    ];
    let harvest = json!({
        "name": "Reeds", "forms": { "other": "Reed" }, "work": "dig", "holds": 1, "takes": 1.0,
        "at_once": 1, "reach": 2.0,
        "uses_up": [{ "item": path("item", "sword"), "count": 1 }],
        "drops": [{ "item": path("item", "sword"), "count": 1, "chance": 0.5 }],
    });
    let stone = || path("material", "stone");
    let slate = || path("material", "slate");
    let clumps = || json!({ "across": 6.0, "open": 0.4, "rim": 0.2, "seed": 5 });
    let wading = || json!({ "clumps": 3.0, "deepest": 0.8, "ashore": 0.5 });
    let grown = |what: Value| {
        let mut grown = json!({
            "per_square_meter": 0.1, "size": [0.5, 1.5], "among": "clumps", "clumps": clumps(),
            "apart": 0.5, "patches": { "across": 5.0, "dominance": 2.0 }, "wading": wading(),
            "seed": 3,
        });
        for (field, is) in what.as_object().expect("what grows") {
            grown[field] = is.clone();
        }
        grown
    };
    let mix = json!({ "props": [
        { "prop": path("prop", "tuft"), "share": 2.0, "keeps_to": "heart" },
        { "prop": path("prop", "pebble"), "share": 1.0, "keeps_to": "edge" },
    ] });
    let falls = || json!([{ "sound": "sounds/hum.wav", "falls": 0.5, "volume": 0.5 }]);
    let graded = || {
        json!({
            "color": [250, 220, 200], "strength": 0.2, "exposure": 0.1, "saturation": 0.9,
            "contrast": 1.1, "warmth": 0.1,
        })
    };
    let posts = || json!({ "material": slate(), "thick": 0.2, "apart": 2.0 });
    let roof = json!({
        "shape": "gable", "height": 1.5, "span": 8.0, "eaves": 0.3, "verge": 0.3, "material": slate(),
        "thick": 0.15, "flare": { "over": 0.5, "flatter": 0.5 },
        "trim": { "material": stone(), "board": 0.2, "purlins": 1.0 },
        "gable": path("wall", "fence"),
    });
    let litter = |layers: Value| {
        json!({
            "drawn_by": { "shader": path("shader", "meadow") }, "seed": 7, "layers": layers,
        })
    };
    let strewn = |prop, many: f64| {
        json!({
            "props": [{ "prop": path("prop", prop) }],
            "per_square_meter": many, "size": [0.2, 0.4],
        })
    };
    let others = [
        (
            "prop",
            "lantern",
            "materials",
            json!({ "enamel": slate(), "wick": stone() }),
            Shown,
        ),
        (
            "prop",
            "lantern",
            "ripples",
            json!({ "every": 1.0, "size": 0.5, "strength": 0.5, "scatter": 0.5 }),
            Shown,
        ),
        (
            "prop",
            "lantern",
            "sound",
            json!({
                "sound": "sounds/hum.wav", "layer": "life", "reach": 4.0, "volume": 0.5,
                "pan": 0.5, "when": 0.5,
            }),
            Elsewhere,
        ),
        (
            "prop",
            "lantern",
            "opening",
            json!({ "passes": "shut", "when": 0.5, "through": "x", "leaf": "wick" }),
            Elsewhere,
        ),
        (
            "prop",
            "lantern",
            "light",
            json!({
                "color": [255, 200, 90], "brightness": 2.0, "radius": 5.0, "height": 1.0,
                "at": { "x": 0.5, "y": 0.0 }, "flicker": 0.3, "when": 0.5,
            }),
            Shown,
        ),
        (
            "prop",
            "lantern",
            "effects",
            json!([{
                "play": {
                    "effect": path("effect", "drawn"), "part": "body",
                    "params": { "amount": 0.75, "lit": true, "shade": [90, 80, 70] },
                },
                "at": { "x": 0.5, "y": 0.0, "height": 1.0 },
                "when": 0.5,
            }]),
            Shown,
        ),
        (
            "prop",
            "lantern",
            "effects",
            json!([{ "play": {
                "effect": path("effect", "glow"),
                "part": { "node": { "name": "wick", "radius": 0.3 } },
            } }]),
            Shown,
        ),
        (
            "prop",
            "lantern",
            "use",
            json!({ "title": "Lantern", "verb": "open", "reach": 2.0, "marks": [0], "plate": true }),
            Shown,
        ),
        ("material", "stone", "drawn_by", drawn_by("stone"), Shown),
        (
            "liquid",
            testkit::POND,
            "drawn_by",
            drawn_by(testkit::POND),
            Shown,
        ),
        (
            "liquid",
            testkit::POND,
            "rain",
            json!({ "hisses": {
                "effect": path("effect", "sparks"), "every": 1.0, "scatter": 1.0,
            } }),
            Elsewhere,
        ),
        (
            "liquid",
            testkit::POND,
            "flow",
            json!({ "pace": 1.0, "carries": 0.5 }),
            Elsewhere,
        ),
        (
            "liquid",
            testkit::POND,
            "gives",
            json!([{
                "status": path("status_effect", "soaked"), "lasts": 2.0, "deeper_than": 0.2,
            }]),
            Elsewhere,
        ),
        (
            "liquid",
            testkit::POND,
            "sounds",
            json!({ "still": hum()["sound"], "running": hum()["sound"], "reach": 5.0 }),
            Elsewhere,
        ),
        (LIGHT, "field", "dome", drawn_by("heavens"), Shown),
        (LIGHT, "field", "grade", graded(), Shown),
        (
            LIGHT,
            "field",
            "sun",
            json!({ "azimuth": 100.0, "elevation": 40.0, "color": [250, 240, 220] }),
            Shown,
        ),
        (
            "weather",
            "field",
            "spells",
            json!([{
                "name": "Damp", "wind": { "direction": 90.0, "strength": 0.5 }, "clouds": 1.0,
                "water": 0.5, "rain": 0.5, "lightning": 0.1, "lasts": [10.0, 20.0],
                "next": [{ "spell": "Damp", "share": 1.0 }],
                "only_where": { "warmth": [-10.0, 60.0], "wetness": [0.0, 1.0] },
            }]),
            Elsewhere,
        ),
        (
            "weather",
            "field",
            "rain",
            json!({
                "drawn_by": drawn_by("falling"), "shells": [3.0, 8.0], "slant": 1.0,
                "wets": 10.0, "dries": 10.0,
                "ripples": { "every": 1.0, "scatter": 1.0, "size": 0.2, "strength": 0.2 },
                "sounds": falls(),
            }),
            Shown,
        ),
        (
            "weather",
            "field",
            "snow",
            json!({
                "drawn_by": drawn_by("falling"), "shells": [5.0], "below": 0.0, "mixes": 2.0,
                "settles": 60.0, "melts": 60.0, "cover": [240, 240, 250], "sounds": falls(),
            }),
            Shown,
        ),
        (
            "terrain",
            testkit::TURF,
            "litter",
            json!({
                "drawn_by": drawn_by("meadow"), "seed": 9, "sheet": true,
                "layers": [
                    {
                        "props": [
                            { "prop": path("prop", "tuft"), "share": 2.0 },
                            { "prop": path("prop", "pebble"), "share": 1.0 },
                        ],
                        "per_square_meter": 0.25, "size": [0.2, 0.4], "among": "clumps",
                        "clumps": clumps(), "tint": [[60, 120, 50, 255], [90, 160, 70, 255]],
                    },
                    blades(0.4),
                ],
            }),
            Shown,
        ),
        (
            "terrain",
            testkit::TURF,
            "stands",
            json!([grown(mix)]),
            Shown,
        ),
        ("terrain", testkit::TURF, "clumps", clumps(), Elsewhere),
        (
            "terrain",
            testkit::TURF,
            "sounds",
            json!([{
                "sound": "sounds/hum.wav", "layer": "life", "reach": 4.0, "volume": 0.5,
                "pan": 0.5, "when": 0.5,
            }]),
            Elsewhere,
        ),
        (
            "building",
            "house",
            "based_on",
            json!(path("building", "hut")),
            Elsewhere,
        ),
        (
            "building",
            "house",
            "walls",
            json!([path("wall", "tall")]),
            Shown,
        ),
        (
            "building",
            "house",
            "inner",
            json!(path("wall", "fence")),
            Elsewhere,
        ),
        (
            "building",
            "house",
            "floor",
            json!(path("floor", "deck")),
            Shown,
        ),
        ("building", "house", "roof", roof, Shown),
        (
            "building",
            "house",
            "door",
            json!(path("prop", "gate")),
            Shown,
        ),
        (
            "building",
            "house",
            "windows",
            json!({ "prop": path("prop", "pane"), "apart": 1.5, "up": 0.9, "from": 0 }),
            Shown,
        ),
        (
            "building",
            "house",
            "stairs",
            json!({ "made_of": slate(), "rise": 0.2, "going": 0.25, "width": 1.0 }),
            Shown,
        ),
        (
            "building",
            "house",
            "stairs",
            json!({
                "made_of": path("prop", "post"), "apart": 0.5, "width": 0.6,
                "climbed": { "move": "dig", "pace": 0.5 },
            }),
            Shown,
        ),
        ("building", "house", "posts", posts(), Shown),
        ("building", "house", "mounts", json!(["riding"]), Elsewhere),
        (
            "building",
            "house",
            "indoors",
            json!({ "ambient": [20, 20, 30], "grade": graded(), "heard": 0.5 }),
            Elsewhere,
        ),
        (
            "building",
            "house",
            "dressing",
            json!([{
                "scatter": {
                    "props": [path("prop", "pebble")], "per_square_meter": 2.0,
                    "size": [0.5, 1.0], "wading": wading(), "seed": 4,
                },
                "by": "walls", "reach": 1.0,
            }]),
            Shown,
        ),
        (
            "wall",
            "fence",
            "based_on",
            json!(path("wall", "plain")),
            Elsewhere,
        ),
        ("wall", "fence", "made_of", json!(slate()), Shown),
        ("wall", "fence", "height", json!(1.5), Shown),
        ("wall", "fence", "thick", json!(0.3), Shown),
        ("wall", "fence", "stops", json!("on_foot"), Elsewhere),
        (
            "wall",
            "fence",
            "cap",
            json!({ "material": slate(), "thick": 0.1, "proud": 0.05 }),
            Shown,
        ),
        (
            "wall",
            "fence",
            "frame",
            json!({
                "material": slate(), "beam": 0.2, "proud": 0.05, "posts": 2.0, "rails": true,
                "braces": true,
            }),
            Shown,
        ),
        ("wall", "fence", "gate", json!(path("prop", "gate")), Shown),
        ("wall", "fence", "top", json!("level"), Elsewhere),
        (
            "wall",
            "hedge",
            "made_of",
            json!(path("prop", "post")),
            Shown,
        ),
        ("wall", "hedge", "apart", json!(1.5), Shown),
        ("wall", "hedge", "post", json!(path("prop", "tuft")), Shown),
        (
            "floor",
            "deck",
            "based_on",
            json!(path("floor", "slab")),
            Elsewhere,
        ),
        ("floor", "deck", "made_of", json!(slate()), Shown),
        (
            "floor",
            "deck",
            "made_of",
            json!(path("terrain", testkit::ROCK)),
            Shown,
        ),
        ("floor", "deck", "thick", json!(0.4), Shown),
        (
            "floor",
            "deck",
            "ground",
            json!(path("terrain", testkit::ROCK)),
            Shown,
        ),
        ("floor", "deck", "posts", posts(), Shown),
        ("floor", "deck", "edge", json!(path("wall", "plain")), Shown),
        (
            "floor",
            "deck",
            "along",
            json!([{ "stands": path("prop", "post"), "apart": 1.0 }]),
            Shown,
        ),
        ("floor", "deck", "skirt", json!(2.0), Elsewhere),
        // What is gathered from can't be a thing laid by hand, as the lantern is.
        ("prop", "tuft", "harvest", harvest, Elsewhere),
        ("prop", "pebble", "shadow", json!(false), Elsewhere),
        (
            "material",
            "enamel",
            "picture",
            json!("pictures/worn.png"),
            Shown,
        ),
        ("material", "enamel", "drawn_by", gleaming(), Shown),
        ("material", "enamel", "translucency", json!(0.5), Shown),
        ("material", "enamel", "shadow", json!(false), Shown),
        (
            "terrain",
            testkit::TURF,
            "litter",
            litter(json!([strewn("pebble", 0.5), blades(0.3)])),
            Shown,
        ),
        (
            "terrain",
            testkit::TURF,
            "litter",
            litter(json!([strewn("tuft", 0.25), blades(0.3)])),
            Shown,
        ),
        (
            "terrain",
            testkit::TURF,
            "litter",
            litter(json!([strewn("pebble", 0.25), blades(0.6)])),
            Shown,
        ),
        (
            "terrain",
            testkit::TURF,
            "litter",
            litter(json!([blades(0.3)])),
            Shown,
        ),
    ];
    (edits.into_iter())
        .map(|(table, field, to, shows)| (table, edited_of(table), field, to, shows))
        .chain(others)
        .map(|(table, thing, field, to, shows)| Says {
            table,
            thing,
            field,
            to,
            shows,
        })
        .collect()
}
