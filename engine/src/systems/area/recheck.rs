//! What of an area a thorough load holds to its ground and reach rules again: all of it, or only
//! what lies near what differs from the load before, which held to them.

use std::collections::{BTreeMap, HashMap};

use super::group::Flattened;
use super::object::ObjectDef;
use super::prop::PropPlacement;
use super::scene::scene_file;
use super::{
    AreaDef, AreaId, HEIGHT, LIQUID, LIQUID_MAP, LaidModule, PAINT, RAIN, WARMTH, placed,
    tile_alike, warping_among, warping_objects,
};
use crate::core::content::{
    Content, ContentFile, ContentScope, FileHash, FileHashes, Loading, PartSpec, with_content,
};
use crate::core::ground::{GroundGrid, GroundValue, TileKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// The ground of an area a thorough load holds to its rules again.
#[derive(Clone, Debug)]
pub enum Rechecked {
    Whole,
    /// None of it: the load isn't thorough, or the folder vouches for all the area rests on.
    Nothing,
    /// Only what lies near these stretches of ground, none of it where there are none: those
    /// the scene's modules differ on, and those where only the ground does.
    Near {
        scene: Vec<Rect<Meters>>,
        ground: Vec<Rect<Meters>>,
    },
}

/// What every area of a load is held to again, by the area's index.
pub struct AreasRechecked(pub Vec<Rechecked>);

impl AreasRechecked {
    pub fn of(&self, area: AreaId) -> &Rechecked {
        self.0.get(area.index()).unwrap_or(&Rechecked::Whole)
    }
}

impl Rechecked {
    pub fn anything(&self) -> bool {
        match self {
            Rechecked::Whole => true,
            Rechecked::Nothing => false,
            Rechecked::Near { scene, ground } => !scene.is_empty() || !ground.is_empty(),
        }
    }

    /// Whether anything within `reach` of `bounds` is held to the rules again.
    pub fn reaches(&self, bounds: Rect<Meters>, reach: Meters) -> bool {
        match self {
            Rechecked::Whole => true,
            Rechecked::Nothing => false,
            Rechecked::Near { scene, ground } => scene
                .iter()
                .chain(ground)
                .any(|stretch| apart(*stretch, bounds) <= reach.0),
        }
    }

    /// What the load holds the area at `id` to again. A thorough load of content an earlier
    /// thorough load passed holds it to what differs from that; any other thorough load to all of
    /// it, unless the folder vouches for everything it rests on.
    pub(super) fn of(
        loading: &Loading,
        content: &Content,
        id: AreaId,
        def: &AreaDef,
        modules: &[Flattened],
    ) -> Rechecked {
        if !loading.thorough() {
            return Rechecked::Nothing;
        }
        let path = id.path(content);
        let differing = loading.passed_earlier().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(path)?;
            differing((earlier, was), (content, id), def, modules)
        });
        match differing {
            Some(differing) => differing,
            None if loading.rechecks(AreaDef::TABLE, path) => Rechecked::Whole,
            None => Rechecked::Nothing,
        }
    }

    /// The same for the rules that ask nothing but the area's own tiles and what their numbers
    /// name: where an earlier thorough load passed the area, only the tiles that differ from that
    /// one's, whatever else the area rests on has changed.
    pub(super) fn of_tiles(
        self,
        loading: &Loading,
        content: &Content,
        id: AreaId,
        def: &AreaDef,
    ) -> Rechecked {
        let Rechecked::Whole = self else {
            return self;
        };
        let differing = loading.passed_earlier().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(id.path(content))?;
            let before = was.get(earlier);
            let named = before.terrains.numbers_among(&def.terrains)
                && before.liquids.numbers_among(&def.liquids);
            (before.size == def.size && named).then(|| {
                let hashes = (
                    &earlier.built::<FileHashes>().0,
                    &content.built::<FileHashes>().0,
                );
                ground_differing(before, def, hashes)
            })
        });
        differing.map_or(Rechecked::Whole, |ground| Rechecked::Near {
            scene: Vec::new(),
            ground,
        })
    }
}

/// The ground near which the area differs `now` from how it `was`, both whole: none where its rules
/// could break anywhere, as when a file outside the areas differs.
fn differing(
    (earlier, was): (&Content, AreaId),
    (content, id): (&Content, AreaId),
    def: &AreaDef,
    modules: &[Flattened],
) -> Option<Rechecked> {
    let before = was.get(earlier);
    let path = id.path(content);
    let hashes = (
        &earlier.built::<FileHashes>().0,
        &content.built::<FileHashes>().0,
    );
    let areas: Vec<String> = earlier
        .ids::<AreaDef>()
        .map(|area| area.path(earlier))
        .chain(content.ids::<AreaDef>().map(|area| area.path(content)))
        .map(|bundle| format!("{bundle}/"))
        .collect();
    let own = format!("{path}/");
    let scene = scene_file(path);
    let mut scene_differs = false;
    for file in differing_files(hashes) {
        if *file == scene {
            scene_differs = true;
        } else if let Some(part) = file.strip_prefix(&own) {
            if !GROUND.iter().any(|spec| spec.matches(part)) {
                return None;
            }
        } else if !areas.iter().any(|area| file.starts_with(area)) {
            return None;
        }
    }
    if def.size != before.size {
        return None;
    }
    let ground = ground_differing(before, def, hashes);
    let mut scene = Vec::new();
    if scene_differs {
        if written(earlier, warping_objects(earlier, was))
            != written(content, warping_among(content, id, modules))
        {
            return None;
        }
        scene = modules_differing((earlier, placed(earlier, was)), (content, modules));
    }
    Some(Rechecked::Near { scene, ground })
}

/// The ground under every value the tiles of `now` say otherwise than those of `was`.
fn ground_differing(
    was: &AreaDef,
    now: &AreaDef,
    hashes: (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
) -> Vec<Rect<Meters>> {
    let mut ground = tiles_differing(&was.heights, &now.heights, hashes);
    ground.extend(tiles_differing(&was.paint, &now.paint, hashes));
    ground.extend(tiles_differing(&was.liquid, &now.liquid, hashes));
    ground.extend(tiles_differing(&was.liquid_map, &now.liquid_map, hashes));
    ground
}

/// The parts of an area that hold its ground, tile by tile.
const GROUND: [PartSpec; 6] = [HEIGHT, PAINT, LIQUID, LIQUID_MAP, RAIN, WARMTH];

/// Every file that one load hashed otherwise than the other, or that only one of them held.
fn differing_files<'a>(
    (was, now): (
        &'a BTreeMap<String, FileHash>,
        &'a BTreeMap<String, FileHash>,
    ),
) -> impl Iterator<Item = &'a String> {
    now.iter()
        .filter(move |(file, hash)| was.get(*file) != Some(*hash))
        .map(|(file, _)| file)
        .chain(was.keys().filter(move |file| !now.contains_key(*file)))
}

/// The ground under what the tiles of `now` say otherwise than those of `was`, or that only one
/// of them says anything of: within a tile, only under the values that differ, so an edit is
/// held to the rules as far as it reaches rather than as far as the tiles it lies on do.
fn tiles_differing<T: GroundValue>(
    was: &GroundGrid<T>,
    now: &GroundGrid<T>,
    hashes: (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
) -> Vec<Rect<Meters>> {
    let keys: std::collections::BTreeSet<TileKey> =
        was.sources().into_iter().chain(now.sources()).collect();
    let apart: Vec<TileKey> = (keys.into_iter())
        .filter(|key| !tile_alike(was, now, *key, hashes))
        .collect();
    now.differing_among(was, &apart)
}

/// The ground under every module that only one of two flattened scenes holds as it is written:
/// one added, taken away, or changed, which is one taken away and another added.
fn modules_differing(
    (earlier, was): (&Content, &[Flattened]),
    (content, now): (&Content, &[Flattened]),
) -> Vec<Rect<Meters>> {
    let mut count: HashMap<&str, (i64, Option<Rect<Meters>>)> = HashMap::new();
    for (content, modules, one) in [(earlier, was, -1), (content, now, 1)] {
        for (text, covered) in written_modules(content, modules) {
            let entry = count.entry(text).or_insert((0, covered));
            entry.0 += one;
        }
    }
    count
        .into_values()
        .filter(|(count, _)| *count != 0)
        .filter_map(|(_, covered)| covered)
        .collect()
}

/// The modules only one of two flattened scenes holds as it is written, by their places in
/// each: those of `was` gone or changed, then those of `now` come or changed.
pub(super) fn modules_apart(
    (earlier, was): (&Content, &[Flattened]),
    (content, now): (&Content, &[Flattened]),
) -> (Vec<usize>, Vec<usize>) {
    let was = written_modules(earlier, was);
    let now = written_modules(content, now);
    let mut more: HashMap<&str, i64> = HashMap::new();
    for (text, _) in &now {
        *more.entry(text).or_default() += 1;
    }
    for (text, _) in &was {
        *more.entry(text).or_default() -= 1;
    }
    let only_in = |written: &[(&str, Option<Rect<Meters>>)], sign: i64| {
        let mut left = more.clone();
        let mut only = Vec::new();
        for (index, (text, _)) in written.iter().enumerate() {
            let count = left.entry(text).or_default();
            if *count * sign > 0 {
                *count -= sign;
                only.push(index);
            }
        }
        only
    };
    (only_in(&was, -1), only_in(&now, 1))
}

/// Each of `modules` as it is written, ids as the paths they name, with the ground the rules
/// read it on.
fn written_modules<'a>(
    content: &Content,
    modules: &'a [Flattened],
) -> Vec<(&'a str, Option<Rect<Meters>>)> {
    modules
        .iter()
        .map(|placed| (placed.written(content), covered(content, &placed.module)))
        .collect()
}

/// `objects` as they are written, ids as the paths they name, in order.
fn written(content: &Content, objects: Vec<(u32, &ObjectDef)>) -> Vec<String> {
    let (mut written, _): (Vec<String>, _) = with_content(ContentScope::of(content), || {
        objects
            .iter()
            .map(|(_, object)| serde_json::to_string(object).unwrap_or_default())
            .collect()
    });
    written.sort();
    written
}

/// The ground `module` lies on, where the rules of an area read it and what lies near it: none
/// for a module bound to no stretch of ground.
pub(super) fn covered(content: &Content, module: &LaidModule) -> Option<Rect<Meters>> {
    let stood = |placed: &PropPlacement| {
        placed
            .prop
            .get(content)
            .footprint
            .bounds(placed.at, placed.yaw, placed.scale)
            .unwrap_or_else(|| at(placed.at))
    };
    match module {
        LaidModule::Prop(prop) => Some(stood(prop)),
        LaidModule::Strewn(strewn) => {
            let mix = &strewn.scatter;
            let reach = mix
                .props
                .iter()
                .filter_map(|prop| prop.get(content).footprint.reach())
                .map(|reach| reach.0 * f64::from(mix.size.max))
                .fold(0.0, f64::max);
            Some(strewn.bounds().inflate(reach, reach))
        }
        LaidModule::Object(object) => Some(match object.standing() {
            Some(placed) => object.shape.bounds().union(&stood(&placed)),
            None => object.shape.bounds(),
        }),
        LaidModule::Resident(resident) => Some(at(resident.at)),
        LaidModule::Spawner(spawner) => spawner.within.bounds(),
        LaidModule::Population(lives) => lives.within.bounds(),
        LaidModule::Light(light) => Some(at(light.at)),
        LaidModule::Fog(bank) => Some(bank.over.bounds()),
        LaidModule::Safe(ground) => Some(ground.bounds),
        LaidModule::Building(building) => Some(building.bounds()),
        LaidModule::Floor(floor) => Some(Rect::from_points(floor.outline.iter().copied())),
        LaidModule::Wall(run) => Some(Rect::from_points(run.points.iter().copied())),
        LaidModule::Way(way) => Some(Rect::from_points(way.points.iter().copied())),
        LaidModule::Climb(climb) => Some(Rect::from_points([climb.foot, climb.top])),
        LaidModule::Does(_)
        | LaidModule::Rounds(_)
        | LaidModule::Region(_)
        | LaidModule::Heard(_) => None,
    }
}

fn at(point: Pos<Meters>) -> Rect<Meters> {
    Rect::new(point, Size::zero())
}

/// How far apart two stretches of ground lie along the axis they lie farthest apart on: nothing
/// where they meet.
fn apart(a: Rect<Meters>, b: Rect<Meters>) -> f64 {
    let across = (a.min_x() - b.max_x()).max(b.min_x() - a.max_x());
    let down = (a.min_y() - b.max_y()).max(b.min_y() - a.max_y());
    across.max(down).max(0.0)
}
