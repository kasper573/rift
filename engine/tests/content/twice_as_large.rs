//! What follows from an edit costs what the edit touches: the same in an area and in that area with
//! all that stands in it standing there again and again beside it, however large that makes it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use engine::core::content::bundle::Bundle;
use engine::core::content::{
    Content, ContentFile, ContentScope, FolderReader, MemoryFolder, RULES_FILE, SETTINGS_FILE,
    default_file, fields_file, table_of, with_content,
};
use engine::core::ground::{
    Heightfield, LiquidMap, LiquidSurface, PaintMap, RainMap, SAMPLES_PER_METER, WarmthMap,
};
use engine::core::math::{Offset, Rng};
use engine::core::parts::KindWork;
use engine::core::units::{Celsius, Meters};
use engine::core::work::wait_for;
use engine::systems::area::scene::{SceneNode, scene_file};
use engine::systems::area::{self, AreaDef, AreaId, AreaWork};
use engine::systems::movement::Bodies;
use engine::systems::registry;
use rayon::prelude::*;
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, POND, YARD, drawn_seed, held_otherwise, one_of_each, path};

use crate::following::{Edit, KNOWN_SEED, edits_of, is_of, is_part, loaded, stem};

/// How many times over the small area and the large hold what stands in the game's: the small one
/// fills a tile of the ground, the least of it that comes and goes with a file.
const TIMES: [u32; 2] = [4, 8];

/// How many edits are made one upon another in each chain.
const EDITS: usize = 6;

/// How often each act on each type is made, about.
const OF_EACH: usize = 6;

#[test]
fn an_edit_costs_what_follows_from_it_no_more_in_an_area_many_times_as_large() {
    let game = with_ground().folder();
    let [small, large] = TIMES.map(|times| standing(&game, times));
    let others = large
        .files
        .keys()
        .filter(|file| !game.files.contains_key(*file));
    let under: BTreeSet<String> = others
        .filter_map(|file| table_of(file))
        .map(default_file)
        .filter(|file| game.files.contains_key(file))
        .collect();
    let mut kinds: BTreeMap<_, Vec<Edit>> = BTreeMap::new();
    for edit in edits_of(&game)
        .into_iter()
        .filter(|edit| !touches_all(edit, &game, &under))
    {
        let act = format!("{:?}", std::mem::discriminant(&edit));
        kinds.entry((act, edit.table())).or_default().push(edit);
    }
    let kinds: Vec<Vec<Edit>> = kinds.into_values().collect();
    let chains = (kinds.len() * OF_EACH / EDITS) as u64;
    let chains: Vec<(u64, u64)> = [KNOWN_SEED, drawn_seed()]
        .into_iter()
        .flat_map(|seed| (0..chains).map(move |chain| (seed, chain)))
        .collect();
    let grown = chains.into_par_iter().flat_map_iter(|(seed, chain)| {
        let mut rng = Rng::for_world(seed, chain);
        grown_in([&small, &large], &kinds, &mut rng)
    });
    let mut by_kind: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (kind, grown) in grown.collect::<Vec<_>>() {
        by_kind.entry(kind).or_default().insert(grown);
    }
    assert!(
        by_kind.is_empty(),
        "more is made again in the larger: {by_kind:#?}"
    );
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
    let game = one_of_each()
        .ground(YARD, &heights)
        .liquid(YARD, &liquid)
        .edit("area", YARD, |yard| {
            yard["liquids"]["1"] = json!(path("liquid", POND));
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

/// Whether everything in the area of `game` rests on what `edit` is of, so that it touches more where
/// more stands: the area as a whole, how far its ground runs among it, or one of the files `under` every thing of a type that stands there,
/// which one that names what is called something else is written anew by.
fn touches_all(edit: &Edit, game: &MemoryFolder, under: &BTreeSet<String>) -> bool {
    let names = |file: &String, thing: &str| {
        let fields: Value = serde_json::from_slice(&game.files[file]).expect("json");
        named_in(&fields).contains(&thing)
    };
    match edit {
        Edit::Rename(thing) if under.iter().any(|file| names(file, thing)) => true,
        Edit::Change(file, at) | Edit::TakeOut(file, at) | Edit::PutFirst(file, at) => {
            // Every height of an area's ground is read by the relief it says.
            under.contains(file)
                || *file == fields_file(&path("area", YARD)) && at.starts_with("/size")
                || at.starts_with("/relief")
        }
        Edit::Delete(thing) | Edit::Copy(thing) | Edit::Rename(thing) => {
            *thing == path("area", YARD) || under.contains(thing)
        }
        Edit::Repaint(_) | Edit::Stroke(_) => false,
    }
}

/// Each kind that `many` made more of, looked further for or had more changed of than `few`.
fn more_in(
    many: &AreaWork,
    few: &AreaWork,
) -> impl Iterator<Item = (&'static str, KindWork, KindWork)> {
    many.iter().filter_map(|(kind, &many)| {
        let few = few.get(kind).copied().unwrap_or_default();
        let more = many.made > few.made || many.found > few.found || many.changed > few.changed;
        more.then_some((*kind, few, many))
    })
}

/// Each kind that an edit of a chain costs more in the second of `games` than in the first, and how much.
/// After each, both hold what a load of their files does.
fn grown_in(
    games: [&MemoryFolder; 2],
    kinds: &[Vec<Edit>],
    rng: &mut Rng,
) -> Vec<(&'static str, String)> {
    let mut stand = games.map(|files| {
        let content = loaded(files, None).unwrap_or_else(|report| panic!("{report}"));
        (files.clone(), content)
    });
    let mut grown = Vec::new();
    for _ in 0..EDITS {
        let edit = rng.choose(kinds).and_then(|edits| rng.choose(edits));
        let edit = edit.expect("an edit");
        let made = stand.each_ref().map(|(files, content)| {
            let ways = edit.ways(files).into_iter().enumerate();
            // What stands in for a thing that lacks a value, a load alone tells.
            let mut taken = ways.filter_map(|(way, now)| {
                let load = loaded(&now, None).ok()?;
                (!load.stands_in()).then_some((way, load, now))
            });
            taken.next().map(|(way, load, now)| {
                let (content, cost) = followed(content, files, &now);
                let differs = held_otherwise(&load, &content);
                assert!(differs.is_empty(), "{edit:?}: {differs:#?}");
                let yard = content.by_path::<AreaDef>(&path("area", YARD));
                let stale = |yard| wait_for(|off| area::stale(&content, yard, off));
                let stale = yard.map_or_else(Vec::new, stale);
                assert!(stale.is_empty(), "{edit:?}: {stale:?} stand as they did");
                (way, now, content, cost)
            })
        });
        let [Some(few), Some(many)] = made else {
            continue;
        };
        // Every climb of an area is laid for the bodies that go up it.
        let bodies = |content: &Content| Bodies::of(content).map(|bodies| bodies.radius);
        if few.0 == many.0 && bodies(&stand[0].1) == bodies(&few.2) {
            grown.extend(more_in(&many.3, &few.3).map(|(kind, few, many)| {
                let cost = |work: KindWork| (work.made, work.found, work.changed);
                (
                    kind,
                    format!("{edit:?}: {:?} to {:?}", cost(few), cost(many)),
                )
            }));
        }
        stand = [few, many].map(|(_, files, content, _)| (files, content));
    }
    grown
}

/// `content`, made of the files `was`, brought to `now` with every area of it standing so, and what that
/// takes the yard.
fn followed(content: &Content, was: &MemoryFolder, now: &MemoryFolder) -> (Content, AreaWork) {
    let files: BTreeSet<&String> = was.files.keys().chain(now.files.keys()).collect();
    let changed = files.into_iter();
    let changed = changed.filter(|file| was.files.get(*file) != now.files.get(*file));
    let changed: Vec<String> = changed.cloned().collect();
    let reader = FolderReader::new(registry(), Arc::new(now.clone()));
    // Whoever makes an edit hands over what it read or made of the files for it.
    let read = reader.check(&changed).read;
    let after = wait_for(|off| {
        let followed = reader.following(content, &changed, read, |_| None, off);
        let areas: Vec<AreaId> = area::behind(&followed.content).collect();
        area::standing_again(&followed.content, &areas, off)
    });
    let yard = after.by_path::<AreaDef>(&path("area", YARD));
    let work = yard.map(|yard| area::work_since(&after, content, &[yard]));
    (after, work.unwrap_or_default())
}

/// `game` with its area `times` as wide, and each node of its scene standing in every part of it, or in
/// the first two where no more can. Those beyond the first rest on things of their own, alike but called
/// otherwise: so however many stand they are of as many kinds, and an edit of a thing touches as much.
/// Those that find no room in the least of the sizes stand well clear of the ground it holds: an edit at
/// its edge reaches a little past it, where only a larger area has any ground.
fn standing(game: &MemoryFolder, times: u32) -> MemoryFolder {
    let content = loaded(game, None).expect("the game loads");
    let yard = path("area", YARD);
    let id = content.by_path::<AreaDef>(&yard).expect("the yard");
    let across = id.get(&content).size.width;
    let part_of = |time: u32| time + u32::from(time >= TIMES[0]);
    let nodes = &id.get(&content).scene;
    let written = |node: &SceneNode| {
        let written = with_content(ContentScope::of(&content), || serde_json::to_value(node));
        written.0.expect("a node")
    };
    let (mut large, others) = with_others(game, nodes.iter().map(written));
    edit(&mut large, &fields_file(&yard), |fields| {
        fields["size"]["width"] = json!(across * (part_of(times - 1) + 1));
    });
    let mut stands = BTreeSet::new();
    for time in 1..times {
        for (at, node) in nodes.iter().enumerate() {
            let mut node = node.clone();
            if let Some(module) = node.as_module_mut() {
                let beside = Offset::new(f64::from(across * part_of(time)), 0.0);
                module.land(|at| at + beside);
            }
            let mut fields = resting_on(&written(&node), &others);
            if let Some(name) = fields.get_mut("name").filter(|name| name.is_string()) {
                *name = json!(format!("{} {time}", name.as_str().expect("a name")));
            }
            let mut with_it = large.clone();
            edit(&mut with_it, &scene_file(&yard), |scene| {
                scene.as_array_mut().expect("nodes").push(fields);
            });
            if loaded(&with_it, None).is_ok() {
                stands.insert(at);
                large = with_it;
            }
        }
    }
    let kinds = |stands: &dyn Fn(usize) -> bool| -> BTreeSet<String> {
        let nodes = nodes.iter().enumerate().filter(|(at, _)| stands(*at));
        let modules = nodes.filter_map(|(_, node)| node.as_module());
        modules
            .map(|module| format!("{:?}", module.kind()))
            .collect()
    };
    let alone = &kinds(&|_| true) - &kinds(&|at| stands.contains(&at));
    assert!(alone.is_empty(), "no scene holds two of {alone:?}");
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
