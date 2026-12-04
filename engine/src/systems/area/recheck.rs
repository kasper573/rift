//! What of an area a thorough load holds to its ground and reach rules again: all of it, or only
//! what lies near what differs from the load before, which held to them.

use std::collections::{BTreeMap, HashMap};

use super::blueprint::Flattened;
use super::object::ObjectDef;
use super::prop::PropPlacement;
use super::scene::scene_file;
use super::{
    AreaDef, AreaId, AreaModule, HEIGHT, PAINT, RAIN, WARMTH, WATER, WATER_MAP, doorway_objects,
    placed, tile_alike,
};
use crate::core::content::{
    Content, ContentFile, ContentScope, FileHash, FileHashes, Loading, PartSpec, with_content,
};
use crate::core::ground::{GroundGrid, GroundSize, GroundValue, TileKey};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;

/// The ground of an area a thorough load holds to its rules again.
#[derive(Clone, Debug)]
pub enum Rechecked {
    Whole,
    /// Only what lies near these stretches of ground: none of it, where there are none.
    Near(Vec<Rect<Meters>>),
}

/// What every area of a load is held to again, by the area's index.
pub struct AreasRechecked(pub Vec<Rechecked>);

impl AreasRechecked {
    pub fn of(&self, area: AreaId) -> &Rechecked {
        self.0.get(area.index()).unwrap_or(&Rechecked::Whole)
    }
}

impl Rechecked {
    pub fn nothing() -> Rechecked {
        Rechecked::Near(Vec::new())
    }

    pub fn anything(&self) -> bool {
        match self {
            Rechecked::Whole => true,
            Rechecked::Near(stretches) => !stretches.is_empty(),
        }
    }

    /// Whether anything within `reach` of `bounds` is held to the rules again.
    pub fn reaches(&self, bounds: Rect<Meters>, reach: Meters) -> bool {
        match self {
            Rechecked::Whole => true,
            Rechecked::Near(stretches) => stretches
                .iter()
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
            return Rechecked::nothing();
        }
        let path = id.path(content);
        let differing = loading.passed_earlier().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(path)?;
            differing((earlier, was), (content, id), def, modules)
        });
        match differing {
            Some(differing) => differing,
            None if loading.rechecks(AreaDef::TABLE, path) => Rechecked::Whole,
            None => Rechecked::nothing(),
        }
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
    let size = def.size;
    let mut stretches = Vec::new();
    stretches.extend(tiles_differing(&before.heights, &def.heights, hashes, size));
    stretches.extend(tiles_differing(&before.paint, &def.paint, hashes, size));
    stretches.extend(tiles_differing(&before.water, &def.water, hashes, size));
    stretches.extend(tiles_differing(
        &before.water_map,
        &def.water_map,
        hashes,
        size,
    ));
    if scene_differs {
        if written(earlier, doorway_objects(earlier, was))
            != written(content, doorway_objects(content, id))
        {
            return None;
        }
        stretches.extend(modules_differing(
            (earlier, placed(earlier, was)),
            (content, modules),
        ));
    }
    Some(Rechecked::Near(stretches))
}

/// The parts of an area that hold its ground, tile by tile.
const GROUND: [PartSpec; 6] = [HEIGHT, PAINT, WATER, WATER_MAP, RAIN, WARMTH];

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

/// The ground under every tile of `now` that reads otherwise than in `was`, or that only one of
/// them holds.
fn tiles_differing<T: GroundValue>(
    was: &GroundGrid<T>,
    now: &GroundGrid<T>,
    hashes: (&BTreeMap<String, FileHash>, &BTreeMap<String, FileHash>),
    size: GroundSize,
) -> Vec<Rect<Meters>> {
    let keys: std::collections::BTreeSet<TileKey> =
        was.sources().into_iter().chain(now.sources()).collect();
    keys.into_iter()
        .filter(|key| !tile_alike(was, now, *key, hashes))
        .map(|key| key.rect(size))
        .collect()
}

/// The ground under every module that only one of two flattened scenes holds as it is written:
/// one added, taken away, or changed, which is one taken away and another added.
fn modules_differing(
    (earlier, was): (&Content, &[Flattened]),
    (content, now): (&Content, &[Flattened]),
) -> Vec<Rect<Meters>> {
    let mut count: HashMap<String, (i64, Option<Rect<Meters>>)> = HashMap::new();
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

/// Each of `modules` as it is written, ids as the paths they name, with the ground the rules
/// read it on.
fn written_modules(
    content: &Content,
    modules: &[Flattened],
) -> Vec<(String, Option<Rect<Meters>>)> {
    let (written, _) = with_content(ContentScope::of(content), || {
        modules
            .iter()
            .map(|placed| {
                let text = serde_json::to_string(&placed.module).unwrap_or_default();
                (text, covered(content, &placed.module))
            })
            .collect()
    });
    written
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

/// The ground the rules of an area read `module` on: none for a module they read on no ground.
fn covered(content: &Content, module: &AreaModule) -> Option<Rect<Meters>> {
    let stood = |placed: &PropPlacement| {
        placed
            .prop
            .get(content)
            .footprint
            .bounds(placed.at, placed.yaw, placed.scale)
            .unwrap_or_else(|| at(placed.at))
    };
    match module {
        AreaModule::Prop(prop) => Some(stood(prop)),
        AreaModule::Scatter(scatter) => {
            let reach = scatter
                .props
                .iter()
                .filter_map(|prop| prop.get(content).footprint.reach())
                .map(|reach| reach.0 * f64::from(scatter.scale.max))
                .fold(0.0, f64::max);
            Some(scatter.region.inflate(reach, reach))
        }
        AreaModule::Object(object) => Some(match object.standing() {
            Some(placed) => object.shape.bounds().union(&stood(&placed)),
            None => object.shape.bounds(),
        }),
        AreaModule::Resident(resident) => Some(at(resident.at)),
        AreaModule::Spawner(spawner) => spawner.within,
        AreaModule::Light(light) => Some(at(light.at)),
        _ => None,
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
