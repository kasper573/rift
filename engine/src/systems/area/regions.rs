//! The regions an area's scene names, and the one tree they make. What a region lies in, and what is wrong
//! with it, goes by those it names and those it meets, so an edit of one asks again of those alone.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::LaidModule;
use super::group::Flattened;
use super::laid_scene::{AreaModules, ModuleKey};
use crate::core::content::ContentProblem;
use crate::core::math::Rect;
use crate::core::parts::{
    Asking, HeldParts, KindOf, Laying, PartKey, PartName, ReadByPlace, SceneField, ScenePart,
    WorkedOut,
};
use crate::core::units::Meters;
use crate::read_by_place;
use crate::systems::region::{RegionInside, RegionShape, Regions};

/// A region the scene names.
#[derive(PartialEq)]
pub(super) struct NamedRegion(Arc<RegionShape>);

impl ScenePart<AreaModules> for NamedRegion {
    fn of(module: &Arc<Flattened>, _: &Asking<AreaModules, Self>) -> Vec<NamedRegion> {
        match &module.module {
            LaidModule::Region(region) => vec![NamedRegion(Arc::new(RegionShape::of(region)))],
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0.bounds())
    }

    fn goes_by(&self) -> Option<PartName> {
        Some(name_of(&self.0.name))
    }
}

/// What is wrong with a region, at the field of the place it is written as.
type RegionFault = (&'static str, ContentProblem);

/// A region with what it says it lies in, or the smallest that holds it where it says nothing.
#[derive(PartialEq)]
pub(super) struct RegionWithin {
    region: Arc<RegionShape>,
    within: Option<ModuleKey>,
    faults: Vec<RegionFault>,
}

impl RegionWithin {
    fn is_sound(&self) -> bool {
        self.region.encloses() && self.faults.is_empty()
    }
}

impl ScenePart<AreaModules> for RegionWithin {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<RegionWithin> {
        let own = asking.own::<NamedRegion>().first().zip(asking.node());
        let Some((NamedRegion(region), node)) = own else {
            return Vec::new();
        };
        let mut faults = faults_by_name(asking, (node, region));
        let is_sound = region.encloses() && faults.is_empty();
        let within = match &region.inside {
            Some(RegionInside::None) => None,
            Some(RegionInside::Region(name)) => {
                let parent = last_named(asking, name);
                let holds = parent.filter(|parent| is_sound && is_sound_by_name(asking, *parent));
                if let Some((_, parent)) = holds
                    && let Some(past) = region.past(parent)
                {
                    let problem = ContentProblem::new(
                        "place outside what it lies in",
                        format!("{past:.1} m² past the border of {}", parent.name),
                        "outlines within those of the place it lies in",
                    );
                    faults.push(("/outlines", problem));
                }
                parent.map(|(key, _)| key)
            }
            None if is_sound => smallest_holding(asking, (node, region)),
            None => None,
        };
        vec![RegionWithin {
            region: region.clone(),
            within,
            faults,
        }]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.region.bounds())
    }
}

/// A region among those beside it.
#[derive(PartialEq)]
pub(super) struct StoodRegion {
    region: Arc<RegionShape>,
    within: Option<ModuleKey>,
    pub faults: Vec<RegionFault>,
}

impl ScenePart<AreaModules> for StoodRegion {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<StoodRegion> {
        let Some(own) = asking.own::<RegionWithin>().first() else {
            return Vec::new();
        };
        let mut faults = own.faults.clone();
        if own.is_sound() {
            let met = asking.near::<RegionWithin>(own.region.bounds()).into_iter();
            // Of two on the same ground, the one the scene lays last is told.
            let mut before = met
                .take_while(|(key, _)| Some(key.node) != asking.node())
                .filter(|(_, other)| other.is_sound() && other.within == own.within);
            let over = before.find_map(|(_, other)| {
                let shared = own.region.shared_with(&other.region)?;
                Some((shared, &other.region.name))
            });
            faults.extend(over.map(|(shared, name)| {
                let problem = ContentProblem::new(
                    "places overlap",
                    format!("{shared:.1} m² shared with {name}"),
                    "Two places can't share ground. Say what this one lies in, or move it.",
                );
                ("/outlines", problem)
            }));
        }
        vec![StoodRegion {
            region: own.region.clone(),
            within: own.within,
            faults,
        }]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.region.bounds())
    }
}

read_by_place! {
    pub(super) struct StoodRegions {
        stand: HeldParts<AreaModules, StoodRegion>,
        tree: WorkedOut<Arc<Regions>>,
    }
}

impl StoodRegions {
    pub fn tree(&self) -> &Arc<Regions> {
        self.tree.by(|| Arc::new(tree_of(&self.stand.every())))
    }
}

impl SceneField<AreaModules> for StoodRegions {
    fn after(before: Option<&StoodRegions>, laying: &Laying<AreaModules, Self>) -> StoodRegions {
        let stand = laying.held::<StoodRegion>();
        let alike = before.filter(|before| stand.apart(&before.stand).is_empty());
        let tree = match alike {
            Some(before) => before.tree().clone(),
            None => Arc::new(tree_of(&laying.every::<StoodRegion>())),
        };
        StoodRegions {
            stand,
            tree: WorkedOut::from(tree),
        }
    }
}

/// The tree of the regions `stand`: one with something wrong with it is left out, and so are those within
/// it.
fn tree_of(stand: &[(PartKey<ModuleKey>, &StoodRegion)]) -> Regions {
    let by_key: BTreeMap<ModuleKey, &StoodRegion> = stand
        .iter()
        .map(|(key, stood)| (key.node, *stood))
        .collect();
    let is_whole = |stood: &StoodRegion| stood.region.encloses() && stood.faults.is_empty();
    let is_kept = |key: ModuleKey| {
        let up = |key: &ModuleKey| by_key.get(key).and_then(|stood| stood.within);
        let mut chain = std::iter::successors(Some(key), up);
        chain.all(|key| by_key.get(&key).is_some_and(|stood| is_whole(stood)))
    };
    let kept = stand.iter().filter(|(key, _)| is_kept(key.node));
    let kept: Vec<_> = kept.map(|(key, stood)| (key.node, *stood)).collect();
    let places: BTreeMap<ModuleKey, usize> = kept.iter().map(|(key, _)| *key).zip(0..).collect();
    let laid = kept.into_iter().map(|(_, stood)| {
        let within = stood.within.and_then(|within| places.get(&within).copied());
        (stood.region.clone(), within)
    });
    Regions::of(laid.collect())
}

type KeyedRegion<'a> = (ModuleKey, &'a RegionShape);

/// What is wrong with a region by the names it and others go by.
fn faults_by_name(
    asking: &Asking<AreaModules, RegionWithin>,
    (node, region): KeyedRegion<'_>,
) -> Vec<RegionFault> {
    let mut faults = Vec::new();
    let first = all_named(asking, &region.name).next();
    if first.is_some_and(|(first, _)| first != node) {
        let problem = ContentProblem::new(
            "duplicate name",
            &region.name,
            "a name no other place on the map of this area has",
        );
        faults.push(("/name", problem));
    }
    let Some(RegionInside::Region(name)) = &region.inside else {
        return faults;
    };
    if last_named(asking, name).is_none() {
        let problem = ContentProblem::new("unknown place", name, "Pick a place players know.");
        faults.push(("/inside", problem));
    }
    let up = |(_, region): &KeyedRegion<'_>| match &region.inside {
        Some(RegionInside::Region(name)) => last_named(asking, name),
        _ => None,
    };
    let mut passed = BTreeSet::new();
    let mut last = region;
    for (key, holder) in std::iter::successors(up(&(node, region)), up) {
        if key == node {
            let problem = ContentProblem::new(
                "places within each other",
                &last.name,
                "Each lies in the other.",
            );
            faults.push(("/inside", problem));
            break;
        }
        if !passed.insert(key) {
            break;
        }
        last = holder;
    }
    faults
}

fn is_sound_by_name(
    asking: &Asking<AreaModules, RegionWithin>,
    (node, region): KeyedRegion<'_>,
) -> bool {
    region.encloses() && faults_by_name(asking, (node, region)).is_empty()
}

/// The smallest sound region that holds all of `region`: of two as large, the one the scene lays last.
fn smallest_holding(
    asking: &Asking<AreaModules, RegionWithin>,
    (node, region): KeyedRegion<'_>,
) -> Option<ModuleKey> {
    let met = asking.near::<NamedRegion>(region.bounds()).into_iter();
    let met: Vec<KeyedRegion> = met
        .map(|(key, NamedRegion(met))| (key.node, &**met))
        .collect();
    let own = met.iter().position(|(key, _)| *key == node)?;
    let mut larger: Vec<(usize, KeyedRegion)> = met
        .into_iter()
        .enumerate()
        .filter(|(nth, (_, met))| region.cmp_size(met).then(nth.cmp(&own)).is_lt())
        .collect();
    larger.sort_by(|(a, (_, one)), (b, (_, other))| one.cmp_size(other).then(b.cmp(a)));
    let mut larger = larger.into_iter().map(|(_, met)| met);
    let holder = larger.find(|met| region.lies_in(met.1) && is_sound_by_name(asking, *met));
    holder.map(|(key, _)| key)
}

/// Every region called `name`, in the scene's order.
fn all_named<'a>(
    asking: &Asking<'a, AreaModules, impl KindOf<AreaModules>>,
    name: &str,
) -> impl DoubleEndedIterator<Item = KeyedRegion<'a>> {
    let named = asking.named::<NamedRegion>(name_of(name)).into_iter();
    named
        .map(|(key, NamedRegion(region))| (key.node, &**region))
        .filter(move |(_, region)| region.name == name)
}

fn last_named<'a>(
    asking: &Asking<'a, AreaModules, impl KindOf<AreaModules>>,
    name: &str,
) -> Option<KeyedRegion<'a>> {
    all_named(asking, name).next_back()
}

fn name_of(name: &str) -> PartName {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    PartName(hasher.finish())
}
