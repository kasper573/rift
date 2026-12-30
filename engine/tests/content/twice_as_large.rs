//! What follows from an edit, and judging it, costs what the edit touches: the same in an area and in
//! that area with all that stands in it standing there again and again beside it, however large that
//! makes it. Of another area it costs nothing where it only touches what one lays, or its ground.

use std::any::type_name;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy_math::Vec3;
use engine::core::aged::AgedHold;
use engine::core::content::bundle::Bundle;
use engine::core::content::{
    Content, ContentFile, ContentScope, FolderReader, MemoryFolder, RULES_FILE, SETTINGS_FILE,
    default_file, fields_file, table_of, with_content,
};
use engine::core::ground::{
    Heightfield, LiquidMap, LiquidSurface, PaintMap, RainMap, SAMPLES_PER_METER, TILE_SIDE,
    WarmthMap,
};
use engine::core::math::{Offset, Pos, Rect, Rng};
use engine::core::parts::KindWork;
use engine::core::units::{Celsius, MeterSize, Meters};
use engine::core::work::wait_for;
use engine::systems::area::scene::{SceneNode, scene_file};
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::{self, AreaDef, AreaId, AreaWork, GrownChunk};
use engine::systems::liquid::LiquidDef;
use engine::systems::movement::Bodies;
use engine::systems::movement::field::{WalkChunk, WalkChunkAt, WalkPasses};
use engine::systems::{GameSettings, registry};
use serde_json::{Value, json};
use testkit::{
    Game, HEIGHTS, POND, TURF, YARD, at_once, box_border, box_footprint, box_glb, chain,
    drawn_seed, during, held_otherwise, one_of_each, path, still_liquid, told, wav,
};

use crate::following::{
    Edit, InHand, KNOWN_SEED, edits_of, is_of, is_part, loaded, opened_and_judged, stem,
};

/// How many times over the areas told apart, each from the next, hold what stands in the game's. The
/// first two hold it on one tile of the same ground, so between those an edit costs what stands on its
/// tile only where it is of the whole tile, and the third on more of a ground as much larger, further
/// from that tile than any walk is followed.
const TIMES: [u32; 3] = [2, 4, 8];

/// The one kind that looks at all the scene brings of another whenever one of those is otherwise: the tree of
/// the places on the map, which goes by their numbers.
const PUT_TOGETHER: &str = "::StoodRegions";

/// The kinds that go by the walks leading over some ground. On one tile everything stands within a walk
/// of all else, so the more stands there, the more of them an edit reaches.
const OF_WALKS: [&str; 4] = [
    "::WalkChunk",
    "::WalkPasses",
    "::FindsFooting>",
    "::LedOut>",
];

/// Where the kinds are of that are worked out for the first time once a game is judged, not again: what
/// only a game being judged is held to.
const JUDGED_ALONE: [&str; 2] = ["::budget::", "::grounded::"];

/// The sides of an area that what stands in it stands along again and again, each in areas of its own.
const SIDES: [&str; 2] = ["width", "height"];

/// How many edits are made one upon another in each chain.
const EDITS: usize = 6;

/// How often each act on each type is made, about.
const OF_EACH: usize = 6;

#[test]
fn an_edit_costs_what_follows_from_it_no_more_in_an_area_many_times_as_large() {
    let game = with_ground().folder();
    let along = SIDES.map(|side| standing(&game, side));
    let others = along[0][2].files.keys();
    let others = others.filter(|file| !game.files.contains_key(*file));
    let under: BTreeSet<String> = others
        .filter_map(|file| table_of(file))
        .map(default_file)
        .filter(|file| game.files.contains_key(file))
        .collect();
    let along = along.map(|areas| areas.map(|large| Worked::opened(beside_another(large, &game))));
    let unlaid = unlaid_in(&along[0]);
    assert!(
        unlaid.is_empty(),
        "nothing in the yard brings {unlaid:?}, so nothing here tells what those cost"
    );
    let scene = scene_file(&path("area", YARD));
    let nodes: Value = serde_json::from_slice(&game.files[&scene]).expect("json");
    // The nodes of a scene are as unlike each other as things of two types are, and so are the layers of
    // its ground.
    let node = |edit: &Edit| match edit {
        Edit::Change(file, at) | Edit::TakeOut(file, at) | Edit::PutFirst(file, at) => {
            let at = at.split('/').nth(1).filter(|_| *file == scene)?;
            Some(nodes.pointer(&format!("/{at}/type"))?.to_string())
        }
        Edit::Stroke(tile) | Edit::ListAnother(tile) => Some(tile.clone()),
        _ => None,
    };
    let kinds = |are_told: &dyn Fn(&Edit) -> bool| -> Vec<Vec<Edit>> {
        let mut kinds: BTreeMap<_, Vec<Edit>> = BTreeMap::new();
        let edits = edits_of(&game).into_iter();
        for edit in edits.filter(|edit| !touches_all(edit, &game, &under) && are_told(edit)) {
            let act = format!("{:?}", std::mem::discriminant(&edit));
            let of = (act, edit.table(), node(&edit));
            kinds.entry(of).or_default().push(edit);
        }
        kinds.into_values().collect()
    };
    let pairs = [0, 1].map(|side| {
        let areas = &along[side];
        // The edge its other side moves is as much longer as the area is.
        let is_told = |edit: &Edit| !resizes(edit, SIDES[1 - side]);
        let on_one_tile = kinds(&|edit| is_told(edit) && !is_of_a_tile(edit));
        [
            ([&areas[0], &areas[1]], on_one_tile, true),
            ([&areas[1], &areas[2]], kinds(&is_told), false),
        ]
    });
    let pairs = pairs.as_flattened();
    let chains = (pairs[1].1.len() * OF_EACH / EDITS) as u64;
    let chains = [KNOWN_SEED, drawn_seed()]
        .into_iter()
        .flat_map(|seed| (0..chains).map(move |chain| (seed, chain)));
    let grown = at_once(chains.collect(), |&(seed, chain)| {
        let mut rng = Rng::for_world(seed, chain);
        let (areas, kinds, on_one_tile) = &pairs[chain as usize % pairs.len()];
        let mut grown = grown_in(*areas, kinds, &mut rng);
        let is_of_walks = |kind: &str| OF_WALKS.iter().any(|of| kind.ends_with(of));
        grown.retain(|(kind, _)| !(*on_one_tile && is_of_walks(kind)));
        grown
    });
    let mut by_kind: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (kind, grown) in grown.into_iter().flatten() {
        by_kind.entry(kind).or_default().insert(grown);
    }
    assert!(
        by_kind.is_empty(),
        "more is made again in the larger: {by_kind:#?}"
    );
}

/// The kinds of part that nothing in the yard brings any of, but for those that tell what is wrong with it.
fn unlaid_in([yard, other, _]: &[Worked; 3]) -> Vec<&'static str> {
    let id = yard.content.by_path::<AreaDef>(&path("area", YARD));
    let opened = area::work_since(&yard.content, &other.content, &[id.expect("the yard")]);
    let faults = [
        "::Breaks<",
        "::LaidFault",
        "::RefusedInScene",
        "::WrongAlone",
    ];
    let tells_faults = |kind: &str| faults.iter().any(|fault| kind.contains(fault));
    let brings_none = |work: &KindWork| work.nodes > 0 && work.changed == 0;
    (opened.into_iter())
        .filter(|(kind, work)| brings_none(work) && !tells_faults(kind))
        .map(|(kind, _)| kind)
        .collect()
}

/// What is wrong with a game stays wrong through many an edit of something else, and what stands in it
/// stands on all the same.
#[test]
fn a_run_of_strokes_makes_no_more_again_while_something_else_is_wrong() {
    let game = with_ground().folder();
    let sound = beside_another(game.clone(), &game);
    let mut sunk = sound.clone();
    let elsewhere = scene_file(&beside(&path("area", YARD)));
    edit(&mut sunk, &elsewhere, |scene| {
        let floor = json!({
            "type": "floor", "floor": path("floor", "boards"), "height": 0.0, "outline": under_water(&game),
        });
        scene.as_array_mut().expect("nodes").push(floor);
    });
    let tile = game.files.keys().find(|file| is_part(&area::HEIGHT, file));
    let stroke = Edit::Stroke(tile.expect("a tile of heights").clone());
    let games = [sound, sunk];
    let worked = at_once(vec![0, 1], |&game: &usize| {
        let mut stand = Worked::opened(games[game].clone());
        let flaws = stand.judged.flaws().len();
        let mut costs = Vec::new();
        for _ in 0..EDITS {
            let edited = stand.edited(&stroke).expect("a stroke leaves a game whole");
            costs.push(edited.costs);
            stand = edited.now;
        }
        (flaws, costs)
    });
    let [(0, sound), (1, sunk)] = &worked[..] else {
        panic!("only the floor is wrong");
    };
    for (nth, (sound, sunk)) in sound.iter().zip(sunk).enumerate() {
        for ((what, few), (_, many)) in sound.iter().zip(sunk) {
            let more: Vec<_> = more_in(many, few).collect();
            assert!(more.is_empty(), "{what} stroke {nth}: {more:?}");
        }
    }
}

/// The outline of a stretch of the yard of `game` that liquid stands over.
fn under_water(game: &MemoryFolder) -> Vec<Value> {
    let content = loaded(game, None).expect("the game loads");
    let yard = content.by_path::<AreaDef>(&path("area", YARD));
    let size = yard.expect("the yard").get(&content).size;
    let corners = [(29, 29), (31, 29), (31, 31), (29, 31)];
    let at = |side: u32, share: u32| f64::from(side * share) / 32.0;
    let corner = |(x, y)| json!({ "x": at(size.width, x), "y": at(size.height, y) });
    corners.map(corner).to_vec()
}

/// Judging a game that was just opened makes nothing again of what it opened with.
#[test]
fn the_first_judging_makes_nothing_again_that_stands() {
    let game = with_ground().folder();
    let [opened, judged] = opened_and_judged(&beside_another(game.clone(), &game))
        .unwrap_or_else(|report| panic!("{report}"));
    let areas: Vec<AreaId> = judged.ids::<AreaDef>().collect();
    let mut made = area::work_since(&judged, &opened, &areas);
    let is_first = |kind: &str| JUDGED_ALONE.iter().any(|of| kind.contains(of));
    made.retain(|kind, work| work.made > 0 && !is_first(kind));
    assert!(made.is_empty(), "{made:#?}");
}

/// The game with one of each thing, its area saying something of each layer of its ground.
fn with_ground() -> Game {
    let loaded = one_of_each().load();
    let yard = loaded
        .by_path::<AreaDef>(&path("area", YARD))
        .expect("the yard");
    let size = yard.get(&loaded).size;
    // Beyond where anything stands.
    let within = |column: u32, row: u32, samples: u32| {
        let from = size.width * samples * 7 / 8;
        column >= from && row >= from
    };
    let pick = |is_in: bool, value: f64| Meters(if is_in { value } else { 0.0 });
    let metre = SAMPLES_PER_METER;
    let heights = Heightfield::from_fn(size, HEIGHTS, |x, y| pick(within(x, y, metre), 0.2));
    let liquid = LiquidSurface::from_fn(size, HEIGHTS, |x, y| pick(within(x, y, metre), 0.5));
    let paint = PaintMap::from_fn(size, |x, y| u8::from(within(x, y, metre)));
    let liquids = LiquidMap::from_fn(size, |x, y| u8::from(within(x, y, metre)));
    let rain = RainMap::from_fn(size, |x, y| f64::from(u8::from((x + y) % 3 == 0)));
    let warmth = WarmthMap::from_fn(size, |x, y| Celsius(((x + y) % 3) as f32));
    let around = [(34.0, 4.0), (40.0, 4.0), (40.0, 10.0)].map(|(x, y)| json!({ "x": x, "y": y }));
    let on_turf = json!({
        "type": "life", "who": [{ "what": path("npc", "wolf") }], "outline": around, "per_square_km": 9.0,
        "lives_on": [path("terrain", TURF)],
    });
    let gate = json!({
        "type": "place", "name": "gate", "shows_name": "border", "outlines": [box_border([10.0, 50.0, 2.0, 2.0])],
        "script": chain(json!({ "when_entered": {} }), json!([{ "send_to": {
            "who": told("visitor"), "to": { "area": path("area", YARD), "x": 12.0, "y": 40.0 },
        } }])),
    });
    let game = laid_every_way(one_of_each())
        .ground(YARD, &heights)
        .liquid(YARD, &liquid)
        .edit("area", YARD, |yard| {
            yard["liquids"]["1"] = json!(path("liquid", POND));
        })
        .row(LiquidDef::TABLE, "mire", still_liquid())
        .edit_scene(YARD, |scene| {
            let nodes = scene.as_array_mut().expect("nodes");
            nodes.extend([on_turf, gate]);
        })
        .tiles(YARD, area::PAINT, &paint)
        .tiles(YARD, area::LIQUID_MAP, &liquids)
        .tiles(YARD, area::RAIN, &rain)
        .tiles(YARD, area::WARMTH, &warmth);
    let files = game.folder().files;
    for part in AreaDef::STREAMED {
        let is_said = files.keys().any(|file| is_part(part, file));
        assert!(is_said, "the area says nothing of {part:?}");
    }
    game
}

/// `game` with its yard laid with all that lays more than itself: a loft with steps up to it, a deck, a
/// wall and one a gate is cut into, a sign that keeps something of its own, and a place strewn, heard,
/// foggy and safe, with others on it.
fn laid_every_way(game: Game) -> Game {
    let stone = path("material", "stone");
    let points = |points: &[[f64; 2]]| -> Vec<Value> {
        let points = points.iter().map(|[x, y]| json!({ "x": x, "y": y }));
        points.collect()
    };
    let around =
        |[x, y]: [f64; 2]| points(&[[x, y], [x + 6.0, y], [x + 6.0, y + 6.0], [x, y + 6.0]]);
    let laid = [
        json!({
            "type": "floor", "floor": path("floor", "slab"), "height": 2.0, "storey": 1,
            "outline": around([26.0, 50.0]),
        }),
        json!({
            "type": "way", "way": path("way", "steps"), "storeys": [0, 1],
            "points": points(&[[23.6, 53.0], [26.0, 53.0]]),
        }),
        json!({
            "type": "floor", "floor": path("floor", "slab"), "height": 0.4,
            "outline": around([4.0, 24.0]),
        }),
        json!({
            "type": "floor", "floor": path("floor", "lawn"), "height": 0.2,
            "outline": around([14.0, 24.0]),
        }),
        json!({
            "type": "wall", "wall": path("wall", "plain"),
            "points": points(&[[4.0, 34.0], [12.0, 34.0]]),
        }),
        json!({ "type": "thing", "prop": path("prop", "masonry"), "at": { "x": 24.0, "y": 40.0 } }),
        json!({ "type": "thing", "prop": path("prop", "door"), "at": { "x": 24.0, "y": 40.0 } }),
        json!({ "type": "thing", "prop": path("prop", "sign"), "at": { "x": 30.0, "y": 44.0 } }),
        json!({
            "type": "place", "name": "green", "shows_name": "dot", "safe": true,
            "outlines": [box_border([6.0, 46.0, 14.0, 10.0])],
            "sounds": [{ "sound": "sounds/hum.wav" }],
            "fog": { "sight": 40.0, "depth": 2.0 },
            "scatter": { "props": [path("prop", "pebble")], "per_square_meter": 0.1 },
        }),
    ];
    let masonry = box_glb(Vec3::new(6.0, 3.0, 0.4), "wood", [0.5, 0.5, 0.5, 1.0]);
    let beacon = json!({
        "type": "thing", "prop": path("prop", "pebble"), "at": { "x": 1.0, "y": 1.0 },
        "light": {
            "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0, "height": 2.0, "when": 0.5,
        },
    });
    game.asset("sounds/hum.wav", wav())
        .group("beacon", json!([beacon]))
        .row("floor", "lawn", json!({ "made_of": path("terrain", TURF) }))
        .row(
            "way",
            "steps",
            json!({ "width": 1.0, "steps": { "made_of": stone, "rise": 0.25, "going": 0.3 } }),
        )
        .prop_of(
            "masonry",
            masonry,
            json!({
                "footprint": box_footprint(6.0, 0.4), "carvable": true,
                "sound": { "sound": "sounds/hum.wav" },
            }),
        )
        .prop("sign", json!([]))
        .edit("prop", "sign", |sign| {
            let keeps = json!([{ "keep": { "name": "stood", "value": true, "for_good": true } }]);
            sign["script"] = chain(json!({ "when_started": {} }), keeps);
        })
        .prop("pebble", json!([]))
        .edit("prop", "pebble", |pebble| {
            pebble["ripples"] = json!({ "every": 1.0, "size": 0.5, "strength": 0.5 });
        })
        .edit_scene(YARD, |scene| {
            scene.as_array_mut().expect("nodes").extend(laid);
        })
}

/// Whether everything in the area of `game`, or every thing of a kind in it, rests on what `edit` is of,
/// so that it touches more where more stands: the area as a whole, what it says of all its ground, or one
/// of the files `under` every thing of a type that stands there, which one that names what is called
/// something else is written anew by.
fn touches_all(edit: &Edit, game: &MemoryFolder, under: &BTreeSet<String>) -> bool {
    let names = |file: &String, thing: &str| {
        let fields: Value = serde_json::from_slice(&game.files[file]).expect("json");
        named_in(&fields).contains(&thing)
    };
    match edit {
        Edit::Rename(thing) if under.iter().any(|file| names(file, thing)) => true,
        Edit::Change(file, at) | Edit::TakeOut(file, at) | Edit::PutFirst(file, at) => {
            // Every height of an area's ground is read by the relief it says, and every deck, way and
            // climb is laid by the steepest walk it says.
            let of_its_ground = ["/relief", "/steepest_walk"]
                .iter()
                .any(|field| at.starts_with(field));
            // A place left without an outline is all of its area, so every other lies in it.
            let field = at.split('/').nth(2);
            let leaves_no_outline = matches!(edit, Edit::TakeOut(..))
                && at.split('/').count() <= 4
                && field == Some("outlines")
                && *file == scene_file(&path("area", YARD));
            under.contains(file) || of_its_ground || leaves_no_outline
        }
        Edit::Delete(thing) | Edit::Copy(thing) | Edit::Rename(thing) => {
            *thing == path("area", YARD) || under.contains(thing)
        }
        Edit::Repaint(_) | Edit::Stroke(_) | Edit::ListAnother(_) => false,
    }
}

/// Whether `edit` has an area's ground run otherwise far along `side`.
fn resizes(edit: &Edit, side: &str) -> bool {
    matches!(edit, Edit::Change(_, at) if *at == format!("/size/{side}"))
}

/// Whether `edit` has a whole tile of an area's ground come or go.
fn is_of_a_tile(edit: &Edit) -> bool {
    let is_tile = |file| AreaDef::STREAMED.iter().any(|part| is_part(part, file));
    matches!(edit, Edit::Delete(file) if is_tile(file))
}

/// Each kind that `many` made more of, looked further for, compared more of or had more changed of than `few`.
fn more_in(
    many: &AreaWork,
    few: &AreaWork,
) -> impl Iterator<Item = (&'static str, KindWork, KindWork)> {
    many.iter().filter_map(|(kind, &many)| {
        let few = few.get(kind).copied().unwrap_or_default();
        let costs = |work: KindWork| {
            let is_whole = kind.ends_with(PUT_TOGETHER);
            let found = if is_whole { 0 } else { work.found };
            [work.made, found, work.compared, work.changed]
        };
        let more = costs(many)
            .iter()
            .zip(costs(few))
            .any(|(many, few)| *many > few);
        more.then_some((*kind, few, many))
    })
}

/// A game as whoever works on it has it.
#[derive(Clone)]
struct Worked {
    files: MemoryFolder,
    content: Content,
    /// As it was judged last.
    judged: Content,
}

/// What an edit made in one of its ways led to, and what following it and judging it took the yard.
struct Edited {
    way: usize,
    now: Worked,
    costs: [(&'static str, AreaWork); 2],
}

impl Worked {
    fn opened(files: MemoryFolder) -> Worked {
        let content = loaded(&files, None).unwrap_or_else(|report| panic!("{report}"));
        Worked {
            files,
            judged: content.clone(),
            content,
        }
    }

    /// Holds where bodies walk all over the yard at hand, as whoever has walked it does.
    fn walked(&self) -> Option<AgedHold> {
        let yard = self.content.by_path::<AreaDef>(&path("area", YARD))?;
        let stands = area::loaded(&self.content, yard)?;
        Some(stands.hold_ground(yard.get(&self.content).size.bounds(), testkit::off()))
    }

    /// The game after `edit`, in the first way that leaves it whole: none where no way does.
    fn edited(&self, edit: &Edit) -> Option<Edited> {
        let ways = edit.ways(&self.files).into_iter().enumerate();
        // What stands in for a thing that lacks a value, a load alone tells.
        let mut whole = ways.filter_map(|(way, files)| {
            let load = loaded(&files, None).ok()?;
            (!load.stands_in()).then_some((way, load, files))
        });
        let (way, load, files) = whole.next()?;
        let _walked = self.walked();
        let (content, followed) = followed(&self.content, &self.files, &files);
        let differs = held_otherwise(&load, &content);
        assert!(differs.is_empty(), "{edit:?}: {differs:#?}");
        let yard = content.by_path::<AreaDef>(&path("area", YARD));
        let stale = |yard| area::stale(&content, yard, testkit::off());
        let stale = yard.map_or_else(Vec::new, stale);
        assert!(stale.is_empty(), "{edit:?}: {stale:?} stand as they did");
        let in_hand = InHand::edited(&self.judged, &content);
        let judged = loaded(&files, Some(&in_hand)).unwrap_or_else(|report| panic!("{report}"));
        let differs = held_otherwise(&load, &judged);
        assert!(differs.is_empty(), "{edit:?} judged: {differs:#?}");
        let judged_yard = judged.by_path::<AreaDef>(&path("area", YARD));
        let stale =
            judged_yard.map_or_else(Vec::new, |yard| area::stale(&judged, yard, testkit::off()));
        assert!(
            stale.is_empty(),
            "{edit:?} judged: {stale:?} stand as they did"
        );
        let judging = of_yard(&judged, &self.judged);
        if changed(&self.files, &files)
            .iter()
            .all(|file| is_laid_in_yard(file))
        {
            let elsewhere = content.ids::<AreaDef>().filter(|area| Some(*area) != yard);
            let elsewhere: Vec<AreaId> = elsewhere.collect();
            for (now, was) in [(&content, &self.content), (&judged, &self.judged)] {
                let mut made = area::work_since(now, was, &elsewhere);
                made.retain(|_, work| work.made > 0);
                assert!(made.is_empty(), "{edit:?}: {made:?} in another area");
            }
        }
        Some(Edited {
            way,
            now: Worked {
                files,
                content,
                judged,
            },
            costs: [("following", followed), ("judging", judging)],
        })
    }
}

/// Each kind that an edit of a chain costs more in the second of `games` than in the first, and how much.
/// After each, both hold what a load of their files does.
fn grown_in(
    games: [&Worked; 2],
    kinds: &[Vec<Edit>],
    rng: &mut Rng,
) -> Vec<(&'static str, String)> {
    let mut stand = games.map(Worked::clone);
    let mut grown = Vec::new();
    for _ in 0..EDITS {
        let edit = rng.choose(kinds).and_then(|edits| rng.choose(edits));
        let edit = edit.expect("an edit");
        let [Some(few), Some(many)] = stand
            .each_ref()
            .map(|game| during(edit, || game.edited(edit)))
        else {
            continue;
        };
        // A terrain that ways lay goes by its place after those the area lists, in the order they are laid,
        // so once one before it comes or goes it is painted by another number wherever it lies: what is
        // kept of that ground is made again, however much of it there is, and of no other.
        let renumbered = numbers_moved(&stand[1].content, &many.now.content);
        let of_its_ground = |kind: &str, few_made: KindWork, many_made: KindWork| {
            let [of_few, of_many] = [(&stand[0], &few), (&stand[1], &many)].map(|(was, edited)| {
                squares_painted_otherwise(kind, &was.content, &edited.now.content)
            });
            let but_kept = |work: KindWork| KindWork {
                made: 0,
                changed: 0,
                ..work
            };
            let of_each = (few_made.made + few_made.changed).div_ceil(of_few.max(1));
            but_kept(few_made) == but_kept(many_made)
                && of_few > 0
                && many_made.made.max(many_made.changed) <= of_each * of_many
        };
        // Every climb of an area is laid for the bodies that go up it.
        let bodies = |content: &Content| Bodies::of(content).map(|bodies| bodies.radius);
        let otherwise_bodied = bodies(&stand[0].content) != bodies(&few.now.content);
        if few.way == many.way && !otherwise_bodied {
            for ((what, few), (_, many)) in few.costs.iter().zip(&many.costs) {
                let more = more_in(many, few)
                    .filter(|&(kind, few, many)| !renumbered || !of_its_ground(kind, few, many));
                grown.extend(more.map(|(kind, few, many)| {
                    let cost = |work: KindWork| {
                        let KindWork {
                            made,
                            nodes,
                            found,
                            compared,
                            changed,
                            ..
                        } = work;
                        format!("{made} of {nodes} made, {found} found, {compared} compared, {changed} changed")
                    };
                    let (few, many) = (cost(few), cost(many));
                    (kind, format!("{what} {edit:?}: {few}, to {many}"))
                }));
            }
        }
        stand = [few.now, many.now];
    }
    grown
}

/// Whether `file` says what the yard lays or its ground, which no other area reads.
fn is_laid_in_yard(file: &str) -> bool {
    let yard = path("area", YARD);
    is_of(&yard, file) && *file != fields_file(&yard)
}

/// Whether a terrain of the yard's goes by another number in `now` than it did.
fn numbers_moved(was: &Content, now: &Content) -> bool {
    let numbered = |content: &Content| -> BTreeMap<String, usize> {
        let yard = content.by_path::<AreaDef>(&path("area", YARD));
        let stands = yard.and_then(|yard| area::loaded(content, yard));
        let terrains = stands.iter().flat_map(|stands| &stands.terrains);
        let paths = terrains.map(|terrain| terrain.path(content).to_owned());
        paths.zip(0..).collect()
    };
    let (was, now) = (numbered(was), numbered(now));
    was.iter()
        .any(|(terrain, number)| now.get(terrain).is_some_and(|now| now != number))
}

/// How far past its own square what is kept of some ground reads the paint, in metres, at the most.
const READ_ROUND: f64 = 6.0;

/// How many of the squares that what is kept of the yard's ground as `kind` is made by read any ground
/// painted otherwise in `now` than it `was`: none for what isn't kept by squares.
fn squares_painted_otherwise(kind: &str, was: &Content, now: &Content) -> usize {
    let is_of_walks = [type_name::<WalkChunk>(), type_name::<WalkPasses>()].contains(&kind);
    if !is_of_walks && kind != type_name::<GrownChunk>() {
        return 0;
    }
    let yard = |content: &Content| {
        let yard = content.by_path::<AreaDef>(&path("area", YARD));
        let yard = yard.expect("the yard");
        area::loaded(content, yard)
            .expect("the yard stands")
            .clone()
    };
    let bounds = yard(now).size.bounds();
    let differing = yard(now).paint.differing(&yard(was).paint);
    let read = differing
        .iter()
        .filter_map(|rect| rect.inflate(READ_ROUND, READ_ROUND).intersection(&bounds));
    let squares_in = |rect: Rect<Meters>, side: Meters| {
        let along = |from: f64, to: f64| (from / side.0) as u32..(to / side.0).ceil() as u32;
        let rows = along(rect.min_y(), rect.max_y());
        along(rect.min_x(), rect.max_x())
            .flat_map(move |column| rows.clone().map(move |row| (column, row)))
    };
    let grown = read.flat_map(|rect| squares_in(rect, SceneryChunk::SIDE));
    let grown: BTreeSet<(u32, u32)> = grown.collect();
    if !is_of_walks {
        return grown.len();
    }
    // What grows keeps bodies off the ground beside its square too.
    let walked = grown.into_iter().filter_map(|(column, row)| {
        let side = SceneryChunk::SIDE.0;
        let corner = Pos::new(f64::from(column) * side, f64::from(row) * side);
        let square = Rect::from_points([corner, corner + Offset::new(side, side)]);
        square.inflate(READ_ROUND, READ_ROUND).intersection(&bounds)
    });
    let walked = walked.flat_map(|rect| squares_in(rect, WalkChunkAt::SIDE));
    walked.collect::<BTreeSet<(u32, u32)>>().len()
}

/// `content`, made of the files `was`, brought to `now` with every area of it standing so, and what that
/// takes the yard.
fn followed(content: &Content, was: &MemoryFolder, now: &MemoryFolder) -> (Content, AreaWork) {
    let changed = changed(was, now);
    let reader = FolderReader::new(registry(), Arc::new(now.clone()));
    // Whoever makes an edit hands over what it read or made of the files for it.
    let read = reader.check(&changed).read;
    let after = wait_for(|off| {
        let followed = reader.following(content, &changed, read, |_| None, off);
        let areas: Vec<AreaId> = area::behind(&followed.content).collect();
        area::standing_again(&followed.content, &areas, off)
    });
    let work = of_yard(&after, content);
    (after, work)
}

/// Every file `now` holds otherwise than `was`, or only one of them.
fn changed(was: &MemoryFolder, now: &MemoryFolder) -> Vec<String> {
    let files: BTreeSet<&String> = was.files.keys().chain(now.files.keys()).collect();
    let changed = files.into_iter();
    let changed = changed.filter(|file| was.files.get(*file) != now.files.get(*file));
    changed.cloned().collect()
}

/// What came of the yard in `content` that it didn't have when it `was` so.
fn of_yard(content: &Content, was: &Content) -> AreaWork {
    let yard = content.by_path::<AreaDef>(&path("area", YARD));
    let work = yard.map(|yard| area::work_since(content, was, &[yard]));
    work.unwrap_or_default()
}

/// `game` with its area each of [`TIMES`] as large along `side`, and each node of its scene standing in
/// every part of it, or in the first or the first two where no more can. Those beyond the first rest on
/// things of their own, alike but called otherwise: so however many stand they are of as many kinds, and an
/// edit of a thing touches as much. The first two are as large as each other, and each runs on past its
/// last part, so that nothing stands by the edge an edit of its size moves. Those the first two have no
/// room for stand clear of all of it: an edit of a tile reaches all over it, a little past it, and as far
/// on as a walk is followed, which each of the areas holds.
fn standing(game: &MemoryFolder, side: &str) -> [MemoryFolder; 3] {
    let content = loaded(game, None).expect("the game loads");
    let yard = path("area", YARD);
    let id = content.by_path::<AreaDef>(&yard).expect("the yard");
    let size = id.get(&content).size;
    let (across, down) = match side {
        "width" => (size.width, 0),
        _ => (0, size.height),
    };
    let settings = content.built::<GameSettings>();
    let walked = settings.walk_distance_cap.0.max(TILE_SIDE.0);
    let clear = 1 + (walked / f64::from(across + down)).ceil() as u32;
    let part_of = |time: u32| if time < TIMES[1] { time } else { time + clear };
    let nodes = &id.get(&content).scene;
    let written = |node: &SceneNode| {
        let written = with_content(ContentScope::of(&content), || serde_json::to_value(node));
        written.0.expect("a node")
    };
    let (with, others) = with_others(game, nodes.iter().map(written));
    let once_more = |node: &SceneNode, time: u32| {
        let mut node = node.clone();
        if let Some(module) = node.as_module_mut() {
            let [right, lower] = [across, down].map(|run| f64::from(run * part_of(time)));
            let beside = Offset::new(right, lower);
            module.land(|at| at + beside);
        }
        let mut fields = resting_on(&written(&node), &others);
        if let Some(name) = fields.get_mut("name").filter(|name| name.is_string()) {
            *name = json!(format!("{} {time}", name.as_str().expect("a name")));
        }
        fields
    };
    let wide = |times: u32, stands: &dyn Fn(usize, u32) -> bool| {
        let mut large = with.clone();
        edit(&mut large, &fields_file(&yard), |fields| {
            let parts = part_of(times.max(TIMES[1]) - 1) + 1 + clear;
            fields["size"][side] = json!((across + down) * parts);
        });
        edit(&mut large, &scene_file(&yard), |scene| {
            let scene = scene.as_array_mut().expect("nodes");
            for time in 1..times {
                let stand = nodes.iter().enumerate();
                let stand = stand.filter(|(at, _)| stands(*at, time));
                scene.extend(stand.map(|(_, node)| once_more(node, time)));
            }
        });
        large
    };
    let can_stand = |last: u32, before: &BTreeSet<usize>| -> BTreeSet<usize> {
        let each = at_once((0..nodes.len()).collect(), |&at| {
            let stands = |other: usize, time: u32| {
                if time == last {
                    other == at
                } else {
                    before.contains(&other)
                }
            };
            loaded(&wide(last + 1, &stands), None).is_ok().then_some(at)
        });
        each.into_iter().flatten().collect()
    };
    let twice = can_stand(1, &BTreeSet::new());
    let again = can_stand(2, &twice);
    let kinds = |stands: &dyn Fn(usize) -> bool| -> BTreeSet<String> {
        let nodes = nodes.iter().enumerate().filter(|(at, _)| stands(*at));
        let modules = nodes.filter_map(|(_, node)| node.as_module());
        modules
            .map(|module| format!("{:?}", module.kind()))
            .collect()
    };
    let alone = &kinds(&|_| true) - &kinds(&|at| twice.contains(&at));
    assert!(alone.is_empty(), "no scene holds two of {alone:?}");
    let stands = |at: usize, time: u32| {
        let stand = if time == 1 { &twice } else { &again };
        stand.contains(&at)
    };
    TIMES.map(|times| wide(times, &stands))
}

/// `large` with the yard of `game` in it once more, as an area of its own.
fn beside_another(mut large: MemoryFolder, game: &MemoryFolder) -> MemoryFolder {
    let yard = path("area", YARD);
    let another = beside(&yard);
    let own = game.files.iter().filter(|(file, _)| is_of(&yard, file));
    let others =
        own.map(|(file, bytes)| (format!("{another}{}", &file[yard.len()..]), bytes.clone()));
    large.files.extend(others);
    large
}

/// `game` with another of each thing `nodes` rest on beside it, however far down, and which things those
/// are. An area rests on those that lead to it, so there is no other.
fn with_others(
    game: &MemoryFolder,
    nodes: impl Iterator<Item = Value>,
) -> (MemoryFolder, BTreeSet<String>) {
    let area = format!(".{}", AreaDef::TABLE);
    let files_of = |thing: &str| -> Vec<&String> {
        let is_apart = !thing.contains(&area) && thing != RULES_FILE && thing != SETTINGS_FILE;
        let files = game.files.keys();
        files
            .filter(|file| is_apart && is_of(thing, file))
            .collect()
    };
    let read = |file: &str| -> Option<Value> {
        let is_read = file.ends_with(".json");
        is_read.then(|| serde_json::from_slice(&game.files[file]).expect("json"))
    };
    let mut others = BTreeSet::new();
    let mut left: Vec<Value> = nodes.collect();
    while let Some(value) = left.pop() {
        for thing in named_in(&value) {
            let files = files_of(thing);
            if !files.is_empty() && others.insert(thing.to_owned()) {
                left.extend(files.into_iter().filter_map(|file| read(file)));
            }
        }
    }
    let mut with = game.clone();
    for file in others.iter().flat_map(|thing| files_of(thing)) {
        let rests = read(file).map(|fields| resting_on(&fields, &others));
        let rests = rests.map(|fields| fields.to_string().into_bytes().into());
        let bytes = rests.unwrap_or_else(|| game.files[file].clone());
        with.files.insert(beside(file), bytes);
    }
    (with, others)
}

/// What another of the thing or the file at `path` is called.
fn beside(path: &str) -> String {
    let stem = stem(path);
    format!("{stem}_beside{}", &path[stem.len()..])
}

fn named_in(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(named_in).collect(),
        Value::Object(fields) => fields.values().flat_map(named_in).collect(),
        _ => Vec::new(),
    }
}

fn resting_on(value: &Value, others: &BTreeSet<String>) -> Value {
    match value {
        Value::String(text) if others.contains(text) => json!(beside(text)),
        Value::Array(items) => items.iter().map(|item| resting_on(item, others)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| (key.clone(), resting_on(value, others)))
            .collect(),
        plain => plain.clone(),
    }
}

fn edit(game: &mut MemoryFolder, file: &str, change: impl FnOnce(&mut Value)) {
    let bytes = game.files.get_mut(file).expect("a file");
    let mut fields: Value = serde_json::from_slice(bytes).expect("json");
    change(&mut fields);
    *bytes = fields.to_string().into_bytes().into();
}

/// What an act is called, how many nodes it touches, and what it does to a scene.
type ActOnScene = (&'static str, usize, fn(&mut Vec<SceneNode>));

/// Whoever edits a scene hands it over with all it left alone the very same, and what follows looks into
/// the nodes it changed and no others.
#[test]
fn an_act_on_a_scene_looks_into_the_nodes_it_touches_alone() {
    let areas = standing(&with_ground().folder(), SIDES[0]).map(Worked::opened);
    let acts: [ActOnScene; 3] = [
        ("one moved, as it was and as it is", 2, |scene| {
            let is_thing = |module: &area::AreaModule| matches!(module, area::AreaModule::Thing(_));
            let mut nodes = scene.iter_mut();
            let moved = nodes.find(|node| node.as_module().is_some_and(is_thing));
            let moved = moved.and_then(SceneNode::as_module_mut).expect("a thing");
            moved.land(|at| at + Offset::new(0.25, 0.0));
        }),
        ("the last taken out", 1, |scene| _ = scene.pop()),
        ("the first standing once more", 1, |scene| {
            scene.push(scene[0].clone());
        }),
    ];
    for (act, touched, change) in acts {
        let looked_into = areas.each_ref().map(|area| looked_into_after(area, change));
        assert_eq!(looked_into, [touched; 3], "{act}");
    }
}

/// How many nodes of the yard of `worked` were looked into to follow `change` made of its scene.
fn looked_into_after(worked: &Worked, change: fn(&mut Vec<SceneNode>)) -> usize {
    let yard = path("area", YARD);
    let id = worked.content.by_path::<AreaDef>(&yard).expect("the yard");
    let mut def = id.get(&worked.content).clone();
    change(Arc::make_mut(&mut def.scene));
    let file = scene_file(&yard);
    let mut files = worked.files.clone();
    let written = || area::scene::write_nodes(&def.scene);
    let (written, _) = with_content(ContentScope::of(&worked.content), written);
    let written = written.expect("a scene").to_string().into_bytes();
    files.files.insert(file.clone(), written.into());
    let reader = FolderReader::new(registry(), Arc::new(files));
    let mut whole = reader.read_named::<AreaDef>(&yard).expect("it reads");
    whole.read.row = Arc::new(def);
    let followed = wait_for(|off| {
        let changed = [file];
        let followed = reader.following(&worked.content, &changed, vec![whole], |_| None, off);
        area::standing_again(&followed.content, &[id], off)
    });
    area::nodes_looked_into(&followed, id)
}
