//! The parts an area's makers name in it, nested as they like: a world's continents, a country's
//! provinces, a city's districts. The engine knows them only as a tree of named borders, and an
//! area may say which area (and which part of it) it lies in, so any spot reads as one name with
//! the trail of names that leads to it.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy_ecs::prelude::*;
use geo::{
    Area as _, BooleanOps, Contains, Coord, Intersects, Line, LineString, MultiLineString,
    MultiPolygon, Polygon, RemoveRepeatedPoints,
};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, ContentProblem, SchemaMark, serial};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::{MeterSize, Meters};
use crate::systems::area::{self, AreaDef, AreaId, AreaTag, LaidModule};
use crate::systems::movement::Position;
use crate::systems::player::PlayedBy;

/// How far a region's border may stray past its parent's, or into a sibling's, and still be
/// taken as sharing the line between them.
pub const BORDER_SLACK: Meters = Meters(0.01);

/// A part of an area whose name players read on the map, drawn as one or more closed rings of
/// points: the area's tree of places.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RegionDef {
    /// What players read, and other regions and areas name it by: unique in its area.
    pub name: String,
    /// What it lies in; the smallest region that holds it without.
    pub inside: Option<RegionInside>,
    #[serde(serialize_with = "serial::parts")]
    pub borders: Vec<Vec<Pos<Meters>>>,
    /// How the map shows it.
    pub map_indicator: MapIndicator,
}

/// What a region says it lies in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum RegionInside {
    /// The area itself, though a region holds it.
    None,
    /// The region of this name.
    Region(String),
}

const NO_REGION: &str = "none";

impl From<String> for RegionInside {
    fn from(name: String) -> RegionInside {
        match name.as_str() {
            NO_REGION => RegionInside::None,
            _ => RegionInside::Region(name),
        }
    }
}

impl From<RegionInside> for String {
    fn from(inside: RegionInside) -> String {
        match inside {
            RegionInside::None => NO_REGION.to_owned(),
            RegionInside::Region(name) => name,
        }
    }
}

/// How the map shows a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MapIndicator {
    /// Its border, and its name inside it once the name fits there.
    Border,
    /// A dot at its centre and its name beside it, however small it is on the map: for a place
    /// whose own ground shows where it ends, as a town's streets and walls do.
    Dot,
}

/// The area, and the place of it, an area lies in: what its places' trails of names go
/// through. Only names follow it; it takes nobody anywhere.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct AreaInside {
    /// The area this one lies in.
    pub area: AreaId,
    /// The name of a place of that area which players read on its map; in the area itself
    /// without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no particular place"))]
    pub place: Option<String>,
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
                Step::Named(name) => regions.and_then(|regions| regions.by_name(name)),
            };
            let mut names: Vec<String> = match (regions, region) {
                (Some(regions), Some(region)) => regions
                    .chain(region)
                    .into_iter()
                    .map(|id| regions.name(id).to_owned())
                    .collect(),
                _ => Vec::new(),
            };
            names.push(def.name.to_string());
            trail.extend(names);
            next = def.inside.as_ref().map(|inside| {
                let step = match &inside.place {
                    Some(name) => Step::Named(name),
                    None => Step::Region(None),
                };
                (inside.area, step)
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
    Named(&'a str),
}

/// An area's regions as a tree, each with its border ready to ask what lies in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Regions {
    regions: Vec<Shaped>,
    roots: Vec<RegionId>,
    /// The borders of each depth, every stretch once.
    stretches: Vec<Vec<BorderStretch>>,
}

/// A stretch of the borders of one depth of regions, between the points where three or more
/// borders meet or where the regions it parts change: drawn once, however many regions it bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct BorderStretch {
    pub points: Vec<Pos<Meters>>,
    /// The regions of its depth it bounds: one along the edge of their parent or the area, two
    /// between neighbours.
    pub sides: Vec<RegionId>,
    pub bounds: Rect<Meters>,
}

#[derive(Clone, Debug, PartialEq)]
struct Shaped {
    name: String,
    within: Option<RegionId>,
    children: Vec<RegionId>,
    ground: MultiPolygon<f64>,
    /// Its largest piece, by its place among those of its ground: where its name is set.
    largest: usize,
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

impl Shaped {
    fn main(&self) -> &Polygon<f64> {
        &self.ground.0[self.largest]
    }
}

/// What is wrong with one region: the module it was written in, by its place among the regions
/// given, the field of the place it is written as and the problem.
pub struct RegionFault {
    pub region: usize,
    pub field: String,
    pub problem: ContentProblem,
}

impl RegionDef {
    /// The box round all its borders.
    pub fn bounds(&self) -> Rect<Meters> {
        bounds(&self.borders)
    }
}

impl Regions {
    /// The tree of `defs`, and whatever about them breaks its rules. A region that breaks one is
    /// left out, and so are the regions within it.
    pub fn of(defs: &[&RegionDef]) -> (Regions, Vec<RegionFault>) {
        let mut faults = Vec::new();
        let mut fault = |region: usize, field: String, problem| {
            faults.push(RegionFault {
                region,
                field,
                problem,
            })
        };
        let mut by_name: BTreeMap<&str, usize> = BTreeMap::new();
        // The place that draws it is told what is wrong with an outline.
        let mut sound: Vec<bool> = defs
            .par_iter()
            .map(|def| def.borders.iter().all(|border| encloses(border)))
            .collect();
        for (index, def) in defs.iter().enumerate() {
            if by_name.insert(&def.name, index).is_some() {
                fault(
                    index,
                    "/name".to_owned(),
                    ContentProblem::new(
                        "duplicate name",
                        &def.name,
                        "a name no other place on the map of this area has",
                    ),
                );
                sound[index] = false;
            }
        }
        let grounds: Vec<MultiPolygon<f64>> =
            (defs.iter()).map(|def| ground(&def.borders)).collect();
        let areas: Vec<f64> = grounds.iter().map(MultiPolygon::unsigned_area).collect();
        let spans: Vec<Rect<Meters>> = defs.iter().map(|def| bounds(&def.borders)).collect();
        let mut parents: Vec<Option<usize>> = vec![None; defs.len()];
        for (index, def) in defs.iter().enumerate() {
            let Some(RegionInside::Region(name)) = &def.inside else {
                continue;
            };
            match by_name.get(name.as_str()) {
                Some(&parent) => parents[index] = Some(parent),
                None => {
                    fault(
                        index,
                        "/inside".to_owned(),
                        ContentProblem::new("unknown place", name, "Pick a place players know."),
                    );
                    sound[index] = false;
                }
            }
        }
        for (index, sound) in sound.iter_mut().enumerate() {
            let mut at = index;
            for _ in 0..defs.len() {
                match parents[at] {
                    Some(up) if up == index => {
                        fault(
                            index,
                            "/inside".to_owned(),
                            ContentProblem::new(
                                "places within each other",
                                &defs[at].name,
                                "Each lies in the other.",
                            ),
                        );
                        *sound = false;
                        break;
                    }
                    Some(up) => at = up,
                    None => break,
                }
            }
        }
        let past = |index: usize, parent: usize| {
            grounds[index].difference(&grounds[parent]).unsigned_area()
        };
        let mut smallest_first: Vec<usize> = (0..defs.len()).collect();
        smallest_first.sort_by(|&a, &b| areas[a].total_cmp(&areas[b]).then(b.cmp(&a)));
        for index in 0..defs.len() {
            if !sound[index] {
                continue;
            }
            match (&defs[index].inside, parents[index]) {
                (None, _) => {
                    let place = smallest_first.iter().position(|&at| at == index);
                    let larger = smallest_first
                        .iter()
                        .skip(place.map_or(0, |place| place + 1));
                    parents[index] = larger.copied().find(|&holder| {
                        sound[holder]
                            && spans[holder].contains_rect(
                                &spans[index].inflate(-2.0 * BORDER_SLACK.0, -2.0 * BORDER_SLACK.0),
                            )
                            && begins_in(&grounds[index], &grounds[holder])
                            && past(index, holder) <= slack_area(&grounds[index])
                    });
                }
                (Some(_), Some(parent)) if sound[parent] => {
                    let outside = past(index, parent);
                    if outside > slack_area(&grounds[index]) {
                        fault(
                            index,
                            "/outlines".to_owned(),
                            ContentProblem::new(
                                "place outside what it lies in",
                                format!("{outside:.1} m² past the border of {}", defs[parent].name),
                                "outlines within those of the place it lies in",
                            ),
                        );
                        sound[index] = false;
                    }
                }
                _ => {}
            }
        }
        for a in 0..defs.len() {
            for b in a + 1..defs.len() {
                if parents[a] != parents[b] || !sound[a] || !sound[b] {
                    continue;
                }
                let (pa, pb) = (&grounds[a], &grounds[b]);
                if !spans[a].intersects(&spans[b]) {
                    continue;
                }
                let shared = pa.intersection(pb).unsigned_area();
                if shared > slack_area(pa).min(slack_area(pb)) {
                    fault(
                        b,
                        "/outlines".to_owned(),
                        ContentProblem::new(
                            "places overlap",
                            format!("{shared:.1} m² shared with {}", defs[a].name),
                            "Two places can't share ground. Say what this one lies in, or move it.",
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
        for (index, def) in defs.iter().enumerate().filter(|(index, _)| kept(*index)) {
            ids[index] = Some(RegionId(regions.regions.len() as u32));
            let ground = &grounds[index];
            let largest = largest_of(ground);
            let main = &ground.0[largest];
            regions.regions.push(Shaped {
                name: def.name.clone(),
                within: None,
                children: Vec::new(),
                ground: ground.clone(),
                largest,
                bounds: spans[index],
                map_indicator: def.map_indicator,
                pole: pole(main),
                centre: centre(ground, main),
                axis: axis(main),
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
                && shaped.ground.iter().any(|piece| {
                    corners
                        .iter()
                        .all(|at| piece.contains(&Coord { x: at.x, y: at.y }))
                        && !piece.exterior().intersects(&outline)
                })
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
                shaped.bounds.contains(at) && shaped.ground.intersects(&point)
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

    pub fn by_name(&self, name: &str) -> Option<RegionId> {
        self.regions
            .iter()
            .position(|shaped| shaped.name == name)
            .map(|index| RegionId(index as u32))
    }

    pub fn name(&self, region: RegionId) -> &str {
        &self.regions[region.0 as usize].name
    }

    /// How many regions `region` lies within.
    pub fn depth(&self, region: RegionId) -> usize {
        self.chain(region).len() - 1
    }

    /// The pieces of ground `region` is made of.
    pub fn pieces(&self, region: RegionId) -> &[Polygon<f64>] {
        &self.regions[region.0 as usize].ground.0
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

    /// A spot well inside `region`: the one of its largest piece farthest from its border.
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
            !shaped.main().exterior().intersects(&outline) && shaped.main().contains(&outline.0[0])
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
                let centred = centred(shaped.main(), shaped.pole, angle, tallest);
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

/// What an area lies in must be an area that doesn't, through what it lies in, lie in the area
/// itself, and name a place that area shows on its map.
pub fn check_inside(content: &Content) -> Vec<(AreaId, &'static str, ContentProblem)> {
    let mut faults = Vec::new();
    let areas = content.table::<AreaDef>();
    let name = |area: AreaId| (areas.get(area)).map_or(area.path(content), |def| &def.name);
    for (area, def) in areas.iter() {
        let Some(inside) = &def.inside else {
            continue;
        };
        let mut chain = vec![area];
        let mut up = Some(inside.area);
        while let Some(at) = up {
            let round = chain.contains(&at);
            chain.push(at);
            if round {
                let names: Vec<&str> = chain.iter().map(|&area| name(area)).collect();
                faults.push((
                    area,
                    "/inside/area",
                    ContentProblem::new(
                        "areas within each other",
                        at.path(content),
                        format!(
                            "{} lies in {}.",
                            names[0],
                            names[1..].join(", which lies in ")
                        ),
                    ),
                ));
                break;
            }
            up = areas
                .get(at)
                .and_then(|def| def.inside.as_ref())
                .map(|inside| inside.area);
        }
        if let Some(place) = &inside.place {
            let has = area::placed(content, inside.area).iter().any(
                |placed| matches!(&placed.module, LaidModule::Region(region) if region.name == *place),
            );
            if !has {
                faults.push((
                    area,
                    "/inside/place",
                    ContentProblem::new(
                        "unknown place",
                        place,
                        format!("{} has no place of that name.", name(inside.area)),
                    ),
                ));
            }
        }
    }
    faults
}

/// Whether `border` is a ring round some ground that never crosses itself.
pub(crate) fn encloses(border: &[Pos<Meters>]) -> bool {
    let polygon = polygon(border);
    let ring = polygon.exterior();
    let corners = ring.remove_repeated_points().0.len();
    corners > 3
        && ring.coords().all(|at| at.x.is_finite() && at.y.is_finite())
        && polygon.unsigned_area() > 0.0
        && !crosses_itself(ring)
}

/// Whether two sides of `ring` meet other than where one ends and the other begins.
fn crosses_itself(ring: &LineString<f64>) -> bool {
    let span = |side: &Line<f64>| (side.start.x.min(side.end.x), side.start.x.max(side.end.x));
    // geo's own validation compares every side with every other, which a border of hundreds of
    // sides makes dear: in order from the left, a side meets only those that begin before it ends.
    let mut sides: Vec<Line<f64>> = ring.lines().collect();
    sides.sort_by(|one, other| span(one).0.total_cmp(&span(other).0));
    sides.iter().enumerate().any(|(at, side)| {
        let within = |other: &&Line<f64>| span(other).0 <= span(side).1;
        let near = sides[at + 1..].iter().take_while(within);
        near.filter(|other| side.start != other.end && side.end != other.start)
            .any(|other| side.intersects(other))
    })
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

/// The centre of `ground`, whose largest piece is `main`.
fn centre(ground: &MultiPolygon<f64>, main: &Polygon<f64>) -> Pos<Meters> {
    use geo::Centroid;
    let centre = match ground.0.as_slice() {
        [only] => only.centroid(),
        _ => ground.centroid(),
    };
    centre.map_or_else(|| pole(main), |point| Pos::new(point.x(), point.y()))
}

fn largest_of(ground: &MultiPolygon<f64>) -> usize {
    let area = |at: usize| ground.0[at].unsigned_area();
    (1..ground.0.len()).fold(0, |largest, at| {
        if area(at) > area(largest) {
            at
        } else {
            largest
        }
    })
}

/// Whether a spot inside `ground` lies in `holder`, which one that holds all of it does.
fn begins_in(ground: &MultiPolygon<f64>, holder: &MultiPolygon<f64>) -> bool {
    use geo::InteriorPoint;
    ground
        .interior_point()
        .is_some_and(|point| holder.intersects(&point))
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
                for line in regions
                    .pieces(id)
                    .iter()
                    .flat_map(|piece| piece.exterior().lines())
                {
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
                    bounds: bounds(std::slice::from_ref(&points)),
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

/// The area a region may lose to its neighbours along borders of its length.
fn slack_area(ground: &MultiPolygon<f64>) -> f64 {
    use geo::{Euclidean, Length};
    let around: f64 = (ground.iter())
        .map(|piece| Euclidean.length(piece.exterior()))
        .sum();
    around * BORDER_SLACK.0
}

fn ground(borders: &[Vec<Pos<Meters>>]) -> MultiPolygon<f64> {
    MultiPolygon::new(borders.iter().map(|border| polygon(border)).collect())
}

fn bounds(borders: &[Vec<Pos<Meters>>]) -> Rect<Meters> {
    let mut corners = borders.iter().flatten();
    let mut low = corners.next().copied().unwrap_or_default();
    let mut high = low;
    for at in corners {
        low = Pos::new(low.x.min(at.x), low.y.min(at.y));
        high = Pos::new(high.x.max(at.x), high.y.max(at.y));
    }
    Rect::new(low, Size::new(high.x - low.x, high.y - low.y))
        .inflate(BORDER_SLACK.0, BORDER_SLACK.0)
}
