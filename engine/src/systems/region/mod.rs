//! The parts an area's makers name in it, nested as they like: a world's continents, a country's
//! provinces, a city's districts. The engine knows them only as a tree of named borders, and an
//! area may say which area (and which part of it) it lies in, so any spot reads as one name with
//! the trail of names that leads to it.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy_ecs::prelude::*;
use geo::{
    Area as _, BooleanOps, Contains, Coord, Intersects, LineString, MultiLineString, Polygon,
    Validation,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, ContentProblem, SchemaMark, serial};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::{MeterSize, Meters};
use crate::systems::area::soundscape::{self, SoundscapeId};
use crate::systems::area::{self, AreaDef, AreaId, AreaModule, AreaTag};
use crate::systems::movement::Position;
use crate::systems::player::PlayedBy;

/// How far a region's border may stray past its parent's, or into a sibling's, and still be
/// taken as sharing the line between them.
pub const BORDER_SLACK: Meters = Meters(0.01);

/// A part of an area, drawn as a closed ring of points, that carries any of a name players
/// read, safety and a soundscape. The named ones are the area's tree of places; where regions
/// overlap, the wild keep out of any that is safe and each soundscape is heard over its own fade.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionDef {
    /// What other regions and areas name it by, unique in its area: a region with a name has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<RegionKey>,
    /// What players read. A region without one is on no map and in no trail of names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: Option<String>,
    /// The region it lies in; without one it lies in the area itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<RegionKey>,
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub border: Vec<Pos<Meters>>,
    /// How the map shows it.
    #[schemars(extend("default" = MapIndicator::default()))]
    #[serde(default, skip_serializing_if = "MapIndicator::is_border")]
    pub map_indicator: MapIndicator,
    /// Whether the wild keep out of it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub safe: bool,
    /// What is heard in it, and out to `reach` past its border, fading as it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundscape: Option<SoundscapeId>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub reach: Meters,
}

impl RegionDef {
    /// A place of `name`, known to others by `key`, within `border`: on the map, and carrying
    /// nothing else.
    pub fn named(key: RegionKey, name: String, border: Vec<Pos<Meters>>) -> RegionDef {
        RegionDef {
            key: Some(key),
            name: Some(name),
            within: None,
            border,
            map_indicator: MapIndicator::Border,
            safe: false,
            soundscape: None,
            reach: Meters(0.0),
        }
    }

    /// Its key and name, where it is one of its area's named places.
    pub fn place(&self) -> Option<(&RegionKey, &str)> {
        Some((self.key.as_ref()?, self.name.as_deref()?))
    }

    /// What is wrong with what it carries, by the field it is written in.
    fn carried_problem(&self) -> Option<(&'static str, ContentProblem)> {
        match (&self.key, &self.name) {
            (Some(_), None) => {
                return Some((
                    "/name",
                    ContentProblem::new("a key without a name", "no name", "a name players read"),
                ));
            }
            (None, Some(_)) => {
                return Some((
                    "/key",
                    ContentProblem::new(
                        "a name without a key",
                        "no key",
                        "a key other regions and areas name it by",
                    ),
                ));
            }
            (None, None) if self.within.is_some() => {
                return Some((
                    "/within",
                    ContentProblem::new(
                        "a nameless region within another",
                        "no name",
                        "a name and a key, for a region that is one of the area's places",
                    ),
                ));
            }
            (None, None) if !self.safe && self.soundscape.is_none() => {
                return Some((
                    "",
                    ContentProblem::new(
                        "a region of nothing",
                        "no name, no safety and no soundscape",
                        "something for the region to carry",
                    ),
                ));
            }
            _ => {}
        }
        let heard = soundscape::NEAREST_HEARD.0..=soundscape::FARTHEST_HEARD.0;
        match self.soundscape {
            Some(_) if !heard.contains(&self.reach.0) => Some((
                "/reach",
                ContentProblem::new(
                    "out of range",
                    format!("{} m", self.reach.0),
                    format!(
                        "{} to {} m for its soundscape to fade over",
                        heard.start(),
                        heard.end()
                    ),
                ),
            )),
            None if self.reach.0 != 0.0 => Some((
                "/reach",
                ContentProblem::new(
                    "a reach with nothing to hear",
                    format!("{} m", self.reach.0),
                    "a soundscape, or no reach",
                ),
            )),
            _ => None,
        }
    }
}

/// How the map shows a region.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapIndicator {
    /// Its border, and its name inside it once the name fits there.
    #[default]
    Border,
    /// A dot at its centre and its name beside it, however small it is on the map: for a place
    /// whose own ground shows where it ends, as a town's streets and walls do.
    Dot,
}

impl MapIndicator {
    fn is_border(&self) -> bool {
        *self == MapIndicator::Border
    }
}

#[derive(
    JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct RegionKey(pub String);

/// The area, and the region of it, an area lies in: what its places' trails of names go
/// through. Only names follow it; it takes nobody anywhere.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct AreaParent {
    /// The area this one lies in.
    pub area: AreaId,
    /// The region of that area this one lies in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no particular region"))]
    pub region: Option<RegionKey>,
}

/// A region of an area by its place among the area's regions: valid only within the `Content`
/// its area was loaded in.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegionId(pub u32);

/// Where someone is, as text names it: their area, and the deepest region of it they stand in.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Whereabouts {
    pub area: AreaId,
    pub region: Option<RegionId>,
}

impl Whereabouts {
    pub fn at(content: &Content, area: AreaId, at: Pos<Meters>) -> Whereabouts {
        let region = area::loaded(content, area).and_then(|loaded| loaded.regions.deepest(at));
        Whereabouts { area, region }
    }

    /// The smallest place of `area` holding the whole of its ground within `rect`: the deepest
    /// region whose border holds all of it, else the area.
    pub fn over(content: &Content, area: AreaId, rect: Rect<Meters>) -> Whereabouts {
        let region = area::loaded(content, area).and_then(|loaded| {
            let ground = rect.intersection(&loaded.size.bounds())?;
            loaded.regions.holding(ground)
        });
        Whereabouts { area, region }
    }

    /// Somewhere in `area`, at no spot in particular: named by the area alone.
    pub fn anywhere_in(area: AreaId) -> Whereabouts {
        Whereabouts { area, region: None }
    }

    /// The name that says where this is: the deepest region's, else the area's.
    pub fn label(self, content: &Content) -> String {
        self.trail(content).pop().unwrap_or_default()
    }

    /// Every name from the outermost place down to this one: the areas it lies in, each through
    /// the regions of it the next lies in, then its own area and regions.
    pub fn trail(self, content: &Content) -> Vec<String> {
        let mut trail = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some((self.area, Step::Region(self.region)));
        while let Some((area, step)) = next.take() {
            if !seen.insert(area) {
                break;
            }
            let def = area.get(content);
            let regions = area::loaded(content, area).map(|loaded| &loaded.regions);
            let region = match step {
                Step::Region(region) => region,
                Step::Key(key) => regions.and_then(|regions| regions.by_key(key)),
            };
            let mut names: Vec<String> = match (regions, region) {
                (Some(regions), Some(region)) => regions
                    .chain(region)
                    .into_iter()
                    .map(|id| regions.name(id).to_owned())
                    .collect(),
                _ => Vec::new(),
            };
            names.push(def.name.clone());
            trail.extend(names);
            next = def.parent.as_ref().map(|parent| {
                let step = match &parent.region {
                    Some(key) => Step::Key(key),
                    None => Step::Region(None),
                };
                (parent.area, step)
            });
        }
        trail.reverse();
        trail
    }
}

/// How far a player walks before where they are is worked out again: a border is told no finer.
pub const LOCATED_WITHIN: Meters = Meters(1.0);

/// Where a player is, as those who may know it are told, and the spot it was worked out at.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Located {
    pub whereabouts: Whereabouts,
    at: Pos<Meters>,
}

/// Works out again where every player is who changed area or walked `LOCATED_WITHIN` since.
pub fn locate_players(
    mut commands: Commands,
    content: Res<Content>,
    mut players: Query<(Entity, &AreaTag, &Position, Option<&mut Located>), With<PlayedBy>>,
) {
    for (character, tag, position, located) in &mut players {
        let at = position.pos;
        let stale = located.as_ref().is_none_or(|located| {
            located.whereabouts.area != tag.area || (located.at - at).length() >= LOCATED_WITHIN.0
        });
        if !stale {
            continue;
        }
        let fresh = Located {
            whereabouts: Whereabouts::at(&content, tag.area, at),
            at,
        };
        match located {
            Some(mut located) => *located = fresh,
            None => {
                commands.entity(character).insert(fresh);
            }
        }
    }
}

/// A place as the probe reports it: the label it is named by and the trail that leads to it,
/// outermost first, ending with the label.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownPlace {
    pub label: String,
    pub trail: Vec<String>,
}

impl Whereabouts {
    pub fn shown(self, content: &Content) -> ShownPlace {
        let trail = self.trail(content);
        ShownPlace {
            label: trail.last().cloned().unwrap_or_default(),
            trail,
        }
    }
}

/// The places a client named lately, each with the spot it was worked out at, so a caption
/// drawn every frame works out where it is only as its spot moves.
#[derive(Resource, Default)]
pub struct PlacesNamed(Vec<(AreaId, Pos<Meters>, ShownPlace)>);

/// How many places a client keeps named at once: one for each caption that names where it looks.
const PLACES_KEPT: usize = 4;

/// The smallest place of `area` holding all of its ground within `rect`, as a caption shows it.
pub fn place_over(world: &World, area: AreaId, rect: Rect<Meters>) -> ShownPlace {
    let content = world.resource::<Content>();
    Whereabouts::over(content, area, rect).shown(content)
}

/// The place at `at` in `area`, as a caption shows it.
pub fn place_at(world: &mut World, area: AreaId, at: Pos<Meters>) -> ShownPlace {
    let near = |(named, spot, _): &(AreaId, Pos<Meters>, ShownPlace)| {
        *named == area && (*spot - at).length() < LOCATED_WITHIN.0
    };
    {
        let mut named = world.get_resource_or_init::<PlacesNamed>();
        if let Some(index) = named.0.iter().position(near) {
            let kept = named.0.remove(index);
            let place = kept.2.clone();
            named.0.push(kept);
            return place;
        }
    }
    let place =
        Whereabouts::at(world.resource::<Content>(), area, at).shown(world.resource::<Content>());
    let mut named = world.resource_mut::<PlacesNamed>();
    if named.0.len() == PLACES_KEPT {
        named.0.remove(0);
    }
    named.0.push((area, at, place.clone()));
    place
}

/// What stands between the places of a trail where it is told.
pub const TRAIL_SEPARATOR: &str = " · ";

impl ShownPlace {
    /// The places the label lies in, in one line from the nearest out, when it lies in any: the
    /// label itself is shown already wherever this is told.
    pub fn told(&self) -> Option<String> {
        let (_, around) = self.trail.split_last()?;
        (!around.is_empty()).then(|| {
            let outward: Vec<&str> = around.iter().rev().map(String::as_str).collect();
            outward.join(TRAIL_SEPARATOR)
        })
    }

    /// `label`, the label drawn in whatever text its caller chose, telling the places it lies in
    /// while pointed at.
    pub fn trail_on(&self, label: ui::egui::Response) -> ui::egui::Response {
        match self.told() {
            Some(told) => label.on_hover_ui(|ui| {
                ui.add(ui::egui::Label::new(told).extend());
            }),
            None => label,
        }
    }
}

enum Step<'a> {
    Region(Option<RegionId>),
    Key(&'a RegionKey),
}

/// An area's regions as a tree, each with its border ready to ask what lies in it.
#[derive(Clone, Debug, Default)]
pub struct Regions {
    regions: Vec<Shaped>,
    roots: Vec<RegionId>,
    /// The borders of each depth, every stretch once.
    stretches: Vec<Vec<BorderStretch>>,
}

/// A stretch of the borders of one depth of regions, between the points where three or more
/// borders meet or where the regions it parts change: drawn once, however many regions it bounds.
#[derive(Clone, Debug)]
pub struct BorderStretch {
    pub points: Vec<Pos<Meters>>,
    /// The regions of its depth it bounds: one along the edge of their parent or the area, two
    /// between neighbours.
    pub sides: Vec<RegionId>,
    pub bounds: Rect<Meters>,
}

#[derive(Clone, Debug)]
struct Shaped {
    key: RegionKey,
    name: String,
    within: Option<RegionId>,
    children: Vec<RegionId>,
    polygon: Polygon<f64>,
    bounds: Rect<Meters>,
    map_indicator: MapIndicator,
    /// The spot inside it farthest from its border, where its name is centred.
    pole: Pos<Meters>,
    centre: Pos<Meters>,
    /// The way it runs longest, as an angle from the x axis.
    axis: f64,
}

/// Where and how large a region's name is set inside its border, in the ground's own measure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lettering {
    pub at: Pos<Meters>,
    /// The angle of the line the name is set along, from the x axis.
    pub angle: f64,
    /// How tall a line of the name stands.
    pub height: Meters,
}

/// What is wrong with one region: the module it was written in, by its place among the regions
/// given, the field and the problem.
pub struct RegionFault {
    pub region: usize,
    pub field: &'static str,
    pub problem: ContentProblem,
}

impl Regions {
    /// The tree of `defs`, and whatever about them breaks its rules. A region that breaks one is
    /// left out, and so are the regions within it.
    pub fn of(defs: &[&RegionDef]) -> (Regions, Vec<RegionFault>) {
        let mut faults = Vec::new();
        let mut fault = |region: usize, field, problem| {
            faults.push(RegionFault {
                region,
                field,
                problem,
            })
        };
        let mut by_key: BTreeMap<&RegionKey, usize> = BTreeMap::new();
        // Only the named regions are places of the tree: the others carry what they carry
        // wherever they lie, over each other and over the places alike.
        let mut sound: Vec<bool> = defs.iter().map(|def| def.place().is_some()).collect();
        for (index, def) in defs.iter().enumerate() {
            if let Some((field, problem)) = def.carried_problem() {
                fault(index, field, problem);
                sound[index] = false;
            }
            if let Err(problem) = ring_problem(&def.border) {
                fault(index, "/border", problem);
                sound[index] = false;
            }
            let Some((key, _)) = def.place() else {
                continue;
            };
            if by_key.insert(key, index).is_some() {
                fault(
                    index,
                    "/key",
                    ContentProblem::new("duplicate name", &key.0, "a key no other region has"),
                );
                sound[index] = false;
            }
        }
        let parent_of = |index: usize| -> Result<Option<usize>, ContentProblem> {
            let Some(within) = &defs[index].within else {
                return Ok(None);
            };
            let parent = by_key.get(within).copied().ok_or_else(|| {
                ContentProblem::new(
                    "unknown region",
                    &within.0,
                    "the key of a region of this area",
                )
            })?;
            let mut at = parent;
            for _ in 0..defs.len() {
                if at == index {
                    return Err(ContentProblem::new(
                        "regions within each other",
                        &within.0,
                        "a region that doesn't lie within this one",
                    ));
                }
                match defs[at].within.as_ref().and_then(|key| by_key.get(key)) {
                    Some(&up) => at = up,
                    None => return Ok(Some(parent)),
                }
            }
            Ok(Some(parent))
        };
        let mut parents: Vec<Option<usize>> = vec![None; defs.len()];
        for index in (0..defs.len()).filter(|&index| defs[index].place().is_some()) {
            match parent_of(index) {
                Ok(parent) => parents[index] = parent,
                Err(problem) => {
                    fault(index, "/within", problem);
                    sound[index] = false;
                }
            }
        }
        let polygons: Vec<Polygon<f64>> = defs.iter().map(|def| polygon(&def.border)).collect();
        for index in 0..defs.len() {
            let Some(parent) = parents[index] else {
                continue;
            };
            if !sound[index] || !sound[parent] {
                continue;
            }
            let outside = polygons[index]
                .difference(&polygons[parent])
                .unsigned_area();
            if outside > slack_area(&polygons[index]) {
                fault(
                    index,
                    "/border",
                    ContentProblem::new(
                        "region outside its parent",
                        format!(
                            "{outside:.1} m² past the border of {}",
                            key_of(defs[parent])
                        ),
                        "a border within its parent's",
                    ),
                );
                sound[index] = false;
            }
        }
        for a in 0..defs.len() {
            for b in a + 1..defs.len() {
                if parents[a] != parents[b] || !sound[a] || !sound[b] {
                    continue;
                }
                let (pa, pb) = (&polygons[a], &polygons[b]);
                if !bounds(&defs[a].border).intersects(&bounds(&defs[b].border)) {
                    continue;
                }
                let shared = pa.intersection(pb).unsigned_area();
                if shared > slack_area(pa).min(slack_area(pb)) {
                    fault(
                        b,
                        "/border",
                        ContentProblem::new(
                            "regions overlap",
                            format!("{shared:.1} m² shared with {}", key_of(defs[a])),
                            "siblings that only share their borders",
                        ),
                    );
                    sound[b] = false;
                }
            }
        }
        let kept = |index: usize| {
            let mut at = Some(index);
            while let Some(here) = at {
                if !sound[here] {
                    return false;
                }
                at = parents[here];
            }
            true
        };
        let mut ids: Vec<Option<RegionId>> = vec![None; defs.len()];
        let mut regions = Regions::default();
        for (index, def) in defs.iter().enumerate() {
            let Some((key, name)) = def.place().filter(|_| kept(index)) else {
                continue;
            };
            ids[index] = Some(RegionId(regions.regions.len() as u32));
            regions.regions.push(Shaped {
                key: key.clone(),
                name: name.to_owned(),
                within: None,
                children: Vec::new(),
                polygon: polygons[index].clone(),
                bounds: bounds(&def.border),
                map_indicator: def.map_indicator,
                pole: pole(&polygons[index]),
                centre: centre(&polygons[index]),
                axis: axis(&polygons[index]),
            });
        }
        for index in 0..defs.len() {
            let Some(id) = ids[index] else {
                continue;
            };
            match parents[index].and_then(|parent| ids[parent]) {
                Some(parent) => {
                    regions.regions[id.0 as usize].within = Some(parent);
                    regions.regions[parent.0 as usize].children.push(id);
                }
                None => regions.roots.push(id),
            }
        }
        regions.stretches = stretches(&regions);
        (regions, faults)
    }

    /// The borders of the regions `depth` deep, each stretch of them once.
    pub fn stretches(&self, depth: usize) -> &[BorderStretch] {
        self.stretches.get(depth).map_or(&[], Vec::as_slice)
    }

    /// The deepest region holding the whole of `rect`, walking down from the outermost through
    /// the one child that holds it at each depth.
    pub fn holding(&self, rect: Rect<Meters>) -> Option<RegionId> {
        // A stretch running along a border, as the whole of an area does along the borders cut to
        // its edge, lies within it.
        let slack = BORDER_SLACK
            .0
            .min(rect.width() / 4.0)
            .min(rect.height() / 4.0);
        let rect = rect.inflate(-slack, -slack);
        let corners = [
            rect.min(),
            Pos::new(rect.max_x(), rect.min_y()),
            rect.max(),
            Pos::new(rect.min_x(), rect.max_y()),
        ];
        let outline = LineString::new(
            corners
                .iter()
                .chain(&corners[..1])
                .map(|at| Coord { x: at.x, y: at.y })
                .collect(),
        );
        let holds = |id: &RegionId| {
            let shaped = &self.regions[id.0 as usize];
            shaped.bounds.contains_rect(&rect)
                && corners
                    .iter()
                    .all(|at| shaped.polygon.contains(&Coord { x: at.x, y: at.y }))
                && !shaped.polygon.exterior().intersects(&outline)
        };
        let mut held = self.roots.iter().find(|id| holds(id)).copied()?;
        while let Some(&child) = self.regions[held.0 as usize]
            .children
            .iter()
            .find(|id| holds(id))
        {
            held = child;
        }
        Some(held)
    }

    /// The deepest region holding `at`, walking down from the outermost through the one child
    /// that holds it at each depth.
    pub fn deepest(&self, at: Pos<Meters>) -> Option<RegionId> {
        let point = Coord { x: at.x, y: at.y };
        let holding = |ids: &[RegionId]| {
            ids.iter().copied().find(|id| {
                let shaped = &self.regions[id.0 as usize];
                shaped.bounds.contains(at) && shaped.polygon.intersects(&point)
            })
        };
        let mut found = holding(&self.roots)?;
        while let Some(deeper) = holding(&self.regions[found.0 as usize].children) {
            found = deeper;
        }
        Some(found)
    }

    /// `region` and every region it lies in, innermost first.
    pub fn chain(&self, region: RegionId) -> Vec<RegionId> {
        let mut chain = vec![region];
        while let Some(up) = self.regions[chain[chain.len() - 1].0 as usize].within {
            chain.push(up);
        }
        chain
    }

    pub fn by_key(&self, key: &RegionKey) -> Option<RegionId> {
        self.regions
            .iter()
            .position(|shaped| &shaped.key == key)
            .map(|index| RegionId(index as u32))
    }

    pub fn name(&self, region: RegionId) -> &str {
        &self.regions[region.0 as usize].name
    }

    pub fn key(&self, region: RegionId) -> &RegionKey {
        &self.regions[region.0 as usize].key
    }

    /// How many regions `region` lies within.
    pub fn depth(&self, region: RegionId) -> usize {
        self.chain(region).len() - 1
    }

    pub fn border(&self, region: RegionId) -> &Polygon<f64> {
        &self.regions[region.0 as usize].polygon
    }

    pub fn bounds(&self, region: RegionId) -> Rect<Meters> {
        self.regions[region.0 as usize].bounds
    }

    pub fn within(&self, region: RegionId) -> Option<RegionId> {
        self.regions[region.0 as usize].within
    }

    pub fn children(&self, region: RegionId) -> &[RegionId] {
        &self.regions[region.0 as usize].children
    }

    /// A spot well inside `region`: the one farthest from its border.
    pub fn inside(&self, region: RegionId) -> Pos<Meters> {
        self.regions[region.0 as usize].pole
    }

    pub fn map_indicator(&self, region: RegionId) -> MapIndicator {
        self.regions[region.0 as usize].map_indicator
    }

    /// The centre of `region`'s ground: where the map sets its dot.
    pub fn centre(&self, region: RegionId) -> Pos<Meters> {
        self.regions[region.0 as usize].centre
    }

    /// The way `region` runs longest, as an angle from the x axis.
    pub fn axis(&self, region: RegionId) -> f64 {
        self.regions[region.0 as usize].axis
    }

    /// The largest a name `aspect` times as wide as it is tall is set within `region`, along
    /// whichever of `angles` gives it most room, centred on whichever spot holds it larger: the
    /// spot farthest from the border, or the middle of the region along and across the name.
    pub fn lettering(&self, region: RegionId, aspect: f64, angles: &[f64]) -> Option<Lettering> {
        let shaped = &self.regions[region.0 as usize];
        let tallest = shaped.bounds.size.width.max(shaped.bounds.size.height);
        let fits = |at: Pos<Meters>, angle: f64, height: f64| {
            let (along, across) = (
                Offset::new(angle.cos(), angle.sin()),
                Offset::new(-angle.sin(), angle.cos()),
            );
            let (half_wide, half_tall) = (aspect * height / 2.0, height / 2.0);
            let corners: Vec<Coord<f64>> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .iter()
                .map(|(x, y)| {
                    let corner = at + along * (x * half_wide) + across * (y * half_tall);
                    Coord {
                        x: corner.x,
                        y: corner.y,
                    }
                })
                .collect();
            let outline = LineString::new(corners);
            // A box whose edges miss the border lies either within it or round all of it.
            !shaped.polygon.exterior().intersects(&outline)
                && shaped.polygon.contains(&outline.0[0])
        };
        let largest = |at: Pos<Meters>, angle: f64| {
            let (mut short, mut long) = (0.0, tallest);
            for _ in 0..LETTERING_STEPS {
                let height = (short + long) / 2.0;
                if fits(at, angle, height) {
                    short = height;
                } else {
                    long = height;
                }
            }
            Lettering {
                at,
                angle,
                height: Meters(short),
            }
        };
        // `max_by` keeps the last of equals, so the centred spot wins a tie with the pole.
        angles
            .iter()
            .flat_map(|&angle| {
                let centred = centred(&shaped.polygon, shaped.pole, angle, tallest);
                [largest(shaped.pole, angle), largest(centred, angle)]
            })
            .filter(|lettering| lettering.height.0 > 0.0)
            .max_by(|a, b| a.height.0.total_cmp(&b.height.0))
    }

    pub fn ids(&self) -> impl Iterator<Item = RegionId> + '_ {
        (0..self.regions.len() as u32).map(RegionId)
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

/// Every area's parent must be an area that isn't, through its own parents, the area itself, and
/// name a region that area has.
pub fn check_parents(content: &Content) -> Vec<(AreaId, ContentProblem)> {
    let mut faults = Vec::new();
    let areas = content.table::<AreaDef>();
    for (area, def) in areas.iter() {
        let Some(parent) = &def.parent else {
            continue;
        };
        let mut seen = HashSet::from([area]);
        let mut up = Some(parent.area);
        while let Some(at) = up {
            if !seen.insert(at) {
                faults.push((
                    area,
                    ContentProblem::new(
                        "areas within each other",
                        at.path(content),
                        "a parent that doesn't lie, through its parents, within this area",
                    ),
                ));
                break;
            }
            up = areas
                .get(at)
                .and_then(|def| def.parent.as_ref())
                .map(|parent| parent.area);
        }
        if let Some(key) = &parent.region {
            let has = area::placed(content, parent.area).iter().any(
                |placed| matches!(&placed.module, AreaModule::Region(region) if region.key.as_ref() == Some(key)),
            );
            if !has {
                faults.push((
                    area,
                    ContentProblem::new(
                        "unknown region",
                        &key.0,
                        format!("a region of {}", parent.area.path(content)),
                    ),
                ));
            }
        }
    }
    faults
}

fn key_of(def: &RegionDef) -> &str {
    def.key.as_ref().map_or("", |key| &key.0)
}

fn ring_problem(border: &[Pos<Meters>]) -> Result<(), ContentProblem> {
    if border.len() < 3 {
        return Err(ContentProblem::new(
            "too few points",
            format!("{} points", border.len()),
            "a ring of at least 3 points",
        ));
    }
    let polygon = polygon(border);
    if !polygon.is_valid() || polygon.unsigned_area() <= 0.0 {
        return Err(ContentProblem::new(
            "border crosses itself",
            format!("a ring of {} points", border.len()),
            "a ring that encloses ground and never crosses itself",
        ));
    }
    Ok(())
}

/// The spot inside `polygon` farthest from its border, found to a thousandth of its span.
fn pole(polygon: &Polygon<f64>) -> Pos<Meters> {
    use geo::{BoundingRect, InteriorPoint};
    let span = polygon
        .bounding_rect()
        .map_or(1.0, |rect| rect.width().max(rect.height()));
    polylabel::polylabel(polygon, &(span / 1000.0))
        .ok()
        .or_else(|| polygon.interior_point())
        .map_or(Pos::new(0.0, 0.0), |point| Pos::new(point.x(), point.y()))
}

fn centre(polygon: &Polygon<f64>) -> Pos<Meters> {
    use geo::Centroid;
    polygon
        .centroid()
        .map_or_else(|| pole(polygon), |point| Pos::new(point.x(), point.y()))
}

/// The borders of each depth of `regions`, split into stretches each drawn once: neighbours share
/// the points of the border between them, so a segment two rings run along is one segment.
fn stretches(regions: &Regions) -> Vec<Vec<BorderStretch>> {
    type Point = (u64, u64);
    let point = |coord: Coord<f64>| (coord.x.to_bits(), coord.y.to_bits());
    let deepest = regions.ids().map(|id| regions.depth(id)).max();
    (0..deepest.map_or(0, |deepest| deepest + 1))
        .map(|depth| {
            let mut sides: HashMap<(Point, Point), Vec<RegionId>> = HashMap::new();
            let mut at: HashMap<Point, Coord<f64>> = HashMap::new();
            for id in regions.ids().filter(|&id| regions.depth(id) == depth) {
                for line in regions.border(id).exterior().lines() {
                    let (start, end) = (point(line.start), point(line.end));
                    if start == end {
                        continue;
                    }
                    at.insert(start, line.start);
                    at.insert(end, line.end);
                    let regions = sides.entry((start.min(end), start.max(end))).or_default();
                    if !regions.contains(&id) {
                        regions.push(id);
                    }
                }
            }
            let mut meeting: HashMap<Point, Vec<(Point, Point)>> = HashMap::new();
            for &segment in sides.keys() {
                meeting.entry(segment.0).or_default().push(segment);
                meeting.entry(segment.1).or_default().push(segment);
            }
            let mut walked: HashSet<(Point, Point)> = HashSet::new();
            let mut stretches = Vec::new();
            let mut segments: Vec<(Point, Point)> = sides.keys().copied().collect();
            segments.sort_unstable();
            for first in segments {
                if !walked.insert(first) {
                    continue;
                }
                let owners = &sides[&first];
                // Walks on from `from` past every point only two segments of the same regions meet.
                let walk = |from: Point, through: (Point, Point), walked: &mut HashSet<_>| {
                    let mut points = Vec::new();
                    let (mut from, mut through) = (from, through);
                    loop {
                        let next = if through.0 == from {
                            through.1
                        } else {
                            through.0
                        };
                        points.push(next);
                        let onward = meeting[&next]
                            .iter()
                            .copied()
                            .filter(|&segment| segment != through)
                            .collect::<Vec<_>>();
                        match onward.as_slice() {
                            [only] if &sides[only] == owners && walked.insert(*only) => {
                                (from, through) = (next, *only);
                            }
                            _ => return points,
                        }
                    }
                };
                let ahead = walk(first.0, first, &mut walked);
                let behind = walk(first.1, first, &mut walked);
                let points: Vec<Pos<Meters>> = behind
                    .iter()
                    .rev()
                    .chain(&ahead)
                    .map(|key| Pos::new(at[key].x, at[key].y))
                    .collect();
                stretches.push(BorderStretch {
                    bounds: bounds(&points),
                    points,
                    sides: owners.clone(),
                });
            }
            stretches
        })
        .collect()
}

/// The spot `polygon` holds a name running `angle` from the x axis most evenly round: from
/// `from`, the middle of the polygon's chord through it along the name, then across it, over
/// again until it settles. A ring wider than `span` nowhere needs no longer a line to cross it.
fn centred(polygon: &Polygon<f64>, from: Pos<Meters>, angle: f64, span: f64) -> Pos<Meters> {
    let along = Offset::new(angle.cos(), angle.sin());
    let across = Offset::new(-angle.sin(), angle.cos());
    let mut at = from;
    for _ in 0..CENTRING_PASSES {
        for way in [along, across] {
            if let Some(middle) = chord_middle(polygon, at, way, span) {
                at = middle;
            }
        }
    }
    at
}

/// The middle of the stretch of the line through `at` running `way` that lies inside `polygon`
/// and holds `at`.
fn chord_middle(
    polygon: &Polygon<f64>,
    at: Pos<Meters>,
    way: Offset<Meters>,
    span: f64,
) -> Option<Pos<Meters>> {
    let ends = [at - way * span, at + way * span].map(|end| Coord { x: end.x, y: end.y });
    let inside = polygon.clip(
        &MultiLineString::new(vec![LineString::new(ends.to_vec())]),
        false,
    );
    inside.0.iter().find_map(|stretch| {
        let along: Vec<f64> = stretch
            .points()
            .map(|point| (Pos::new(point.x(), point.y()) - at).dot(way))
            .collect();
        let (near, far) = along.iter().fold((f64::MAX, f64::MIN), |(near, far), &t| {
            (near.min(t), far.max(t))
        });
        (near <= 0.0 && far >= 0.0).then(|| at + way * ((near + far) / 2.0))
    })
}

/// How many times a name's spot is moved to the middle of its chords: it settles in a few.
const CENTRING_PASSES: usize = 4;

/// The angle from the x axis of the line `polygon`'s ground spreads farthest along: the major
/// axis of its second moments of area.
fn axis(polygon: &Polygon<f64>) -> f64 {
    let points = &polygon.exterior().0;
    let Some(origin) = points.first().copied() else {
        return 0.0;
    };
    let (mut area, mut x, mut y, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for pair in points.windows(2) {
        let (a, b) = (pair[0] - origin, pair[1] - origin);
        let cross = a.x * b.y - b.x * a.y;
        area += cross / 2.0;
        x += (a.x + b.x) * cross / 6.0;
        y += (a.y + b.y) * cross / 6.0;
        xx += (a.x * a.x + a.x * b.x + b.x * b.x) * cross / 12.0;
        yy += (a.y * a.y + a.y * b.y + b.y * b.y) * cross / 12.0;
        xy += (a.x * b.y + 2.0 * a.x * a.y + 2.0 * b.x * b.y + b.x * a.y) * cross / 24.0;
    }
    if area == 0.0 {
        return 0.0;
    }
    let (cx, cy) = (x / area, y / area);
    let spread_x = xx / area - cx * cx;
    let spread_y = yy / area - cy * cy;
    let spread_xy = xy / area - cx * cy;
    0.5 * (2.0 * spread_xy).atan2(spread_x - spread_y)
}

/// How many halvings find how large a name fits: enough for a hair's width on any sheet.
const LETTERING_STEPS: usize = 24;

fn polygon(border: &[Pos<Meters>]) -> Polygon<f64> {
    let ring: Vec<Coord<f64>> = border.iter().map(|at| Coord { x: at.x, y: at.y }).collect();
    Polygon::new(LineString::new(ring), Vec::new())
}

/// The area a ring may lose to its neighbours along a border of its length.
fn slack_area(polygon: &Polygon<f64>) -> f64 {
    use geo::{Euclidean, Length};
    Euclidean.length(polygon.exterior()) * BORDER_SLACK.0
}

fn bounds(border: &[Pos<Meters>]) -> Rect<Meters> {
    let mut low = border[0];
    let mut high = border[0];
    for at in border {
        low = Pos::new(low.x.min(at.x), low.y.min(at.y));
        high = Pos::new(high.x.max(at.x), high.y.max(at.y));
    }
    Rect::new(low, Size::new(high.x - low.x, high.y - low.y))
        .inflate(BORDER_SLACK.0, BORDER_SLACK.0)
}
