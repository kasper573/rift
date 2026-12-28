//! Every area as it is laid: each thing where it stands once groups, scatters and buildings are
//! worked out, the ground its regions take, and what grows and where bodies walk, tile by tile.

use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroU32;
use std::path::Path;

use engine::core::audio::mix::AudioCategory;
use engine::core::audio::soundscape::SoundLayer;
use engine::core::content::Content;
use engine::core::content::serial::json_of;
use engine::core::geometry::corners;
use engine::core::ground::{self, BuildingKey, GroundGrid, GroundValue, HousedIn};
use engine::core::math::{Pos, Rect};
use engine::core::units::{MeterSize, Meters, Storey};
use engine::core::work::wait_for;
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::soundscape::SoundOver;
use engine::systems::area::storey::AreaClimbKind;
use engine::systems::area::{
    self, ActingProp, Area, AreaBuilding, AreaClimb, AreaDef, AreaId, LaidModule, LaidSoundscape,
    ObjectDef, ObjectShape, PointLightDef, PropPlacement, PropSource, Resident, SnapSurfaces,
    SoundingProp, StoodDeck, StoodFloor, StoodLight, StoodObject, StoodWork, StrewnProp,
};
use engine::systems::population::LivedGround;
use engine::systems::region::Regions;
use engine::systems::spawner::Stocked;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;

use super::exact::{Corners, Exact, Point, each, points};
use super::tiles::{TILE, Tiles, write_tiles};
use super::{Named, file_in, hash, named};
use crate::dump::canonical;

/// How much of the ground of an area is told beside the tiles something stands on.
#[derive(Clone, Copy, Debug)]
pub struct GroundAsked {
    /// How many tiles along each side of an area are taken however empty they lie, spread evenly.
    pub lattice: NonZeroU32,
    /// Whether every tile is taken that is said at its finest, or that anything reaches or lies
    /// beside.
    pub every_laid: bool,
}

/// How many areas were written, and how many things they stand between them, not counting what
/// their ground grows.
pub struct Written {
    pub areas: usize,
    pub placed: usize,
}

/// Writes every area of `content` into `folder`, with the tiles of its ground that something
/// stands on and those `asked` for.
pub fn write(content: &Content, folder: &Path, asked: GroundAsked) -> io::Result<Written> {
    let mut written = Written {
        areas: 0,
        placed: 0,
    };
    for id in content.ids::<AreaDef>() {
        let area = area::load(content, id);
        let tiles = Tiles::of(area);
        let stood = stood(content, id, area)?;
        let mut taken = tiles.taken(asked.lattice, &stood);
        if asked.every_laid {
            let spots = stood.into_iter().map(|at| Rect::from_points([at]));
            let laid = area::placed(content, id).iter();
            let laid = laid.flat_map(|placed| reached(&placed.module)).chain(spots);
            for ground in laid {
                tiles.take(&mut taken, ground.inflate(TILE.0, TILE.0));
            }
            for ground in said_finest(area) {
                tiles.take(&mut taken, ground);
            }
        }
        let ground = GroundTaken {
            lattice: asked.lattice,
            tiles: if tiles.all_in(&taken) {
                TilesTaken::Every
            } else if asked.every_laid {
                TilesTaken::Laid
            } else {
                TilesTaken::Sampled
            },
        };
        let laid = Laid::of(content, id, area, ground)?;
        let file = file_in(folder, id.path(content));
        canonical::write(&file, &laid)?;
        write_tiles(content, area, taken, &file.with_extension("").join("tiles"))?;
        written.areas += 1;
        written.placed += laid.props.len();
    }
    Ok(written)
}

#[derive(Serialize)]
struct Laid {
    size: [Exact; 2],
    /// Which tiles of its ground are told of, each row of them in a file of its own.
    #[serde(flatten)]
    taken: GroundTaken,
    ground: GroundSaid,
    /// The steepest ground anyone climbs.
    slope: Exact,
    /// Every terrain, liquid and kind of prop it may show.
    terrains: Counted,
    liquids: Counted,
    kinds: Counted,
    light: Value,
    weather: Value,
    air: Option<String>,
    /// Every prop: those placed, those its scatters lay, those its walls, ways and buildings bring
    /// and those its objects look like.
    props: Named<Prop>,
    /// The props that act of their own accord, and those heard round them.
    acting: Counted,
    sounding: Counted,
    pieces: Named<Piece>,
    /// What its modules worked out by themselves and laid.
    automatic: Named<Automatic>,
    decks: Named<Deck>,
    floors: Named<Floor>,
    buildings: Named<Building>,
    climbs: Named<Climb>,
    lights: Named<Light>,
    objects: Named<Object>,
    warps: Named<Warp>,
    residents: Named<Home>,
    spawners: Named<Spawns>,
    populations: Named<Lives>,
    fogs: Named<Fog>,
    character_places: Vec<CharacterStand>,
    overlooks: Vec<Overlook>,
    regions: Named<Region>,
    /// The lines between regions, by the depth they lie at and what they lie between.
    borders: Named<Border>,
    safe: Named<Vec<Point>>,
    heard: Named<Heard>,
}

#[derive(Serialize)]
struct GroundTaken {
    lattice: NonZeroU32,
    tiles: TilesTaken,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum TilesTaken {
    Every,
    /// Those files say at their finest, those with or beside anything laid, and the lattice.
    Laid,
    /// Those something stands on and those of the lattice.
    Sampled,
}

/// A hash of all the area's files say of each side of its ground, at every level: the rest of the
/// ground is made from it.
#[derive(Serialize)]
struct GroundSaid {
    heights: String,
    paint: String,
    liquid: String,
    liquid_map: String,
    rain: String,
    warmth: String,
}

#[derive(Serialize)]
struct Prop {
    prop: String,
    at: Point,
    /// How high its foot stands.
    foot: Exact,
    rise: Exact,
    yaw: Exact,
    /// How the ground it rests on turns it, where that leans it over.
    #[serde(skip_serializing_if = "Option::is_none")]
    leaning: Option<Vec<Exact>>,
    scale: Exact,
    storey: Storey,
    #[serde(flatten)]
    brought: Brought,
}

/// What a prop has of what brings it.
#[derive(Default, Serialize)]
struct Brought {
    /// The node of the area's scene that is the prop or brings it.
    #[serde(skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    /// The building it stands in or is set in the wall of.
    #[serde(skip_serializing_if = "Option::is_none")]
    housed: Option<Housing>,
    /// The way bodies go through it, where it is a door.
    #[serde(skip_serializing_if = "Option::is_none")]
    door: Option<Door>,
    /// A hash of what gates cut out of its model.
    #[serde(skip_serializing_if = "Option::is_none")]
    cut: Option<String>,
}

/// A part of a building.
#[derive(Serialize)]
struct Housing {
    building: String,
    storey: u8,
}

#[derive(Serialize)]
struct Door {
    storey: Storey,
    when: Option<Value>,
}

/// Something the engine builds rather than reads from a model.
#[derive(Serialize)]
struct Piece {
    at: Point,
    yaw: Exact,
    foot: Exact,
    low: Vec<Exact>,
    high: Vec<Exact>,
    housed: Option<Housing>,
    surfaces: Vec<PieceSurface>,
}

#[derive(Serialize)]
struct PieceSurface {
    material: String,
    triangles: usize,
    shape: String,
}

#[derive(Serialize)]
struct Automatic {
    piece: Value,
    /// Where the module that laid it is written.
    laid_by: String,
    line: Vec<Point>,
    prop: Option<String>,
}

#[derive(Serialize)]
struct Deck {
    outline: Vec<Point>,
    height: Exact,
    ramp: Option<Ramp>,
}

#[derive(Serialize)]
struct Ramp {
    foot: Point,
    top: Point,
    rise: Exact,
}

/// A floor of a storey above the ground.
#[derive(Serialize)]
struct Floor {
    storey: Storey,
    outline: Vec<Point>,
    height: Exact,
    wells: Vec<Vec<Point>>,
    /// The building whose roof or storeys lie over it.
    under: Option<String>,
}

#[derive(Serialize)]
struct Building {
    yaw: Exact,
    low: [Exact; 2],
    high: [Exact; 2],
    storeys: Vec<BuildingStorey>,
}

#[derive(Serialize)]
struct BuildingStorey {
    low: Exact,
    high: Exact,
    rooms: Vec<Vec<Point>>,
    walls: Vec<[Point; 2]>,
    wells: Vec<Vec<Point>>,
    doors: Vec<SightDoor>,
}

/// A stretch of a wall that is passed only under a condition of the sky.
#[derive(Serialize)]
struct SightDoor {
    along: [Point; 2],
    when: Option<Value>,
}

#[derive(Serialize)]
struct Climb {
    foot: ClimbEnd,
    top: ClimbEnd,
    lead: Exact,
    half_width: Exact,
    climbed_at: Option<Exact>,
    /// The move a body makes on it.
    climbed_by: Option<Value>,
    /// The condition of the sky it is open under, where it is the way through a door.
    when: Option<Value>,
}

#[derive(Serialize)]
struct ClimbEnd {
    at: Point,
    storey: Storey,
    height: Exact,
}

#[derive(Serialize)]
struct Light {
    at: Point,
    height: Exact,
    color: [u8; 3],
    intensity: Exact,
    radius: Exact,
    flicker: Exact,
    when: Option<Value>,
    /// The node of the area's scene that is the light or brings what carries it.
    node: String,
}

#[derive(Serialize)]
struct Object {
    name: Option<String>,
    title: Option<String>,
    nameplate: bool,
    stands: Ground,
    look: Option<String>,
    yaw: Exact,
    scale: Exact,
    rise: Exact,
    shown: Option<Value>,
}

#[derive(Serialize)]
struct Warp {
    stands: Ground,
    to: String,
    at: Point,
    storey: Storey,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Ground {
    Point(Point),
    Over(Corners),
    Within(Vec<Vec<Point>>),
}

#[derive(Serialize)]
struct Home {
    npc: String,
    at: Point,
    storey: Storey,
    facing: Exact,
    pose: Value,
    shown: Option<Value>,
    respawn: Option<Exact>,
}

#[derive(Serialize)]
struct Spawns {
    name: Option<String>,
    over: Lived,
    waves: Vec<Wave>,
    schedule: Value,
    repopulate: bool,
    delay_between: Exact,
    dormant: bool,
}

#[derive(Serialize)]
struct Wave {
    /// Where the round, or the life that is no more than one, is written.
    population: String,
    size: Option<u32>,
    max_spawned_at_once: u32,
}

#[derive(Serialize)]
struct Lives {
    /// Where the life is written.
    population: String,
    over: Lived,
}

#[derive(Serialize)]
struct Lived {
    bounds: Corners,
    middle: Point,
}

#[derive(Serialize)]
struct Fog {
    over: Vec<Vec<Point>>,
    sight: Exact,
    depth: Exact,
    edge: Exact,
    moist_closer: Exact,
    rain_closer: Exact,
    dry_shafts: Exact,
    moist_shafts: Exact,
    glow: Option<[u8; 3]>,
    when: Option<Value>,
}

#[derive(Serialize)]
struct CharacterStand {
    at: Point,
    facing: Exact,
    pose: Value,
    view: Exact,
}

#[derive(Serialize)]
struct Overlook {
    eye: Point,
    eye_height: Exact,
    target: Point,
    target_height: Exact,
    fov: Exact,
}

#[derive(Serialize)]
struct Region {
    key: String,
    name: String,
    within: Option<String>,
    border: Vec<Point>,
    /// The borders of its other pieces, where it has several.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    apart: Vec<Vec<Point>>,
    centre: Point,
    on_the_map: Value,
}

#[derive(Serialize)]
struct Border {
    line: Vec<Point>,
    between: Vec<String>,
}

#[derive(Serialize)]
struct Heard {
    border: Vec<Point>,
    reach: Exact,
    sounds: Vec<Sound>,
}

#[derive(Serialize)]
struct Sound {
    /// The layer it gives way on, counted from 1.
    channel: u32,
    file: String,
    volume: f32,
    pan: f32,
    category: Value,
    when: Option<Value>,
}

impl Laid {
    fn of(content: &Content, id: AreaId, area: &Area, taken: GroundTaken) -> io::Result<Laid> {
        let placed = area::placed(content, id);
        let overlook = &id.get(content).overlook;
        let standing = standing_props(content, id, area)?;
        Ok(Laid {
            size: [area.size.width.into(), area.size.height.into()],
            taken,
            ground: GroundSaid::of(area)?,
            slope: area.max_slope.into(),
            terrains: counted(
                area.terrains
                    .iter()
                    .map(|terrain| terrain.path(content).to_owned()),
            ),
            liquids: counted(
                area.liquids
                    .iter()
                    .map(|liquid| liquid.path(content).to_owned()),
            ),
            kinds: counted(
                area.prop_kinds()
                    .into_iter()
                    .map(|prop| prop.path(content).to_owned()),
            ),
            light: json_of(&area.light)?,
            weather: json_of(&area.weather)?,
            air: area.air.as_ref().map(|air| format!("{air:?}")),
            props: named(
                standing
                    .into_par_iter()
                    .map(|(placed, brought)| {
                        let prop = Prop::of(content, area, &placed, brought);
                        (called(content, &placed), prop)
                    })
                    .collect::<Vec<_>>(),
            )?,
            acting: counted(
                (area.parts.every::<ActingProp>().iter()).map(|(_, prop)| called(content, &prop.0)),
            ),
            sounding: counted(
                (area.parts.every::<SoundingProp>().iter())
                    .map(|(_, prop)| called(content, &prop.placed)),
            ),
            pieces: named(pieces_of(content, area))?,
            automatic: named(
                area.parts
                    .every::<StoodWork>()
                    .into_iter()
                    .flat_map(|(by, stood)| {
                        let module = (area.place_of(by.node))
                            .expect("what a module brings stands among its area's");
                        stood.work.automatic.iter().map(move |laid| (module, laid))
                    })
                    .map(|(module, laid)| {
                        Ok((
                            place(laid.middle()),
                            Automatic {
                                piece: json_of(&laid.piece)?,
                                laid_by: written_at(content, id, module),
                                line: points(&laid.line),
                                prop: laid.prop.as_ref().map(|prop| called(content, prop)),
                            },
                        ))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            decks: named(
                area.parts
                    .every::<StoodDeck>()
                    .into_iter()
                    .map(|(_, laid)| {
                        let deck = &laid.deck;
                        let deck_at = place(middle_of(&deck.outline));
                        (deck_at, deck.into())
                    }),
            )?,
            floors: named(
                area.parts
                    .every::<StoodFloor>()
                    .into_iter()
                    .map(|(_, stood)| {
                        let floor = &stood.floor;
                        let floor_at = place(middle_of(&floor.outline));
                        let under = floor
                            .under
                            .and_then(|under| building_of(content, area, under));
                        (
                            floor_at,
                            Floor {
                                storey: floor.storey,
                                outline: points(&floor.outline),
                                height: floor.height.into(),
                                wells: floor.wells.iter().map(points).collect(),
                                under,
                            },
                        )
                    }),
            )?,
            buildings: named(
                area.parts
                    .every::<AreaBuilding>()
                    .into_iter()
                    .map(|(_, building)| {
                        Ok((
                            building_called(content, building),
                            Building::of(content, building)?,
                        ))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            climbs: named(
                area.parts
                    .every::<AreaClimb>()
                    .into_iter()
                    .map(|(_, climb)| Ok((place(climb.line.foot.at), Climb::of(content, climb)?)))
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            lights: named(
                area.parts
                    .every::<StoodLight>()
                    .into_iter()
                    .map(|(by, lit)| {
                        let by = area.place_of(by.node).expect("what shines is placed");
                        let node = &placed[by as usize].origin;
                        let light = Light::of(content, &lit.light, node)?;
                        Ok((place(lit.light.at), light))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            objects: named(
                area::objects(placed)
                    .map(|(_, object)| {
                        let title = object.title().unwrap_or("object");
                        let name = object.name.as_deref().unwrap_or(title);
                        let stands = place(object.shape.center());
                        Ok((format!("{name} at {stands}"), Object::of(content, object)?))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            warps: named(area::warps(content, id).into_iter().map(|(_, warp)| {
                let to = Warp {
                    stands: (&warp.shape).into(),
                    to: warp.to.area.path(content).to_owned(),
                    at: warp.to.at.into(),
                    storey: warp.to.storey,
                };
                let stands = place(warp.shape.center());
                (
                    format!("{} at {stands}", warp.name.as_deref().unwrap_or_default()),
                    to,
                )
            }))?,
            residents: named(
                placed
                    .iter()
                    .filter_map(|placed| match &placed.module {
                        LaidModule::Resident(resident) => Some(resident),
                        _ => None,
                    })
                    .map(|resident| {
                        let npc = resident.npc.path(content);
                        let lives = place(resident.at);
                        Ok((format!("{npc} at {lives}"), Home::of(content, resident)?))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            spawners: named(
                area.all_stocked()
                    .map(|(module, stocked)| {
                        let rounds =
                            matches!(placed[module as usize].module, LaidModule::Spawner(_));
                        let written = written_at(content, id, module);
                        let spawns = Spawns::of(&written, rounds, stocked)?;
                        let lives = place(stocked.ground.middle());
                        Ok((format!("{written} at {lives}"), spawns))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            populations: named(
                area.thick_populations(area.size.bounds())
                    .map(|(by, lives)| {
                        let written = written_at(content, id, by);
                        let middle = place(lives.ground.middle());
                        let lives = Lives {
                            population: written.clone(),
                            over: (&lives.ground).into(),
                        };
                        (format!("{written} at {middle}"), lives)
                    }),
            )?,
            fogs: named(
                area.fogs()
                    .map(|fog| {
                        let lies = place(fog.bank.over.bounds().center());
                        Ok((lies, Fog::of(content, &fog.bank)?))
                    })
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
            character_places: overlook
                .iter()
                .flat_map(|overlook| &overlook.slots)
                .map(|place| {
                    Ok(CharacterStand {
                        at: place.at.into(),
                        facing: place.facing.into(),
                        pose: json_of(&place.pose)?,
                        view: place.view.into(),
                    })
                })
                .collect::<io::Result<_>>()?,
            overlooks: overlook
                .iter()
                .map(|overlook| Overlook {
                    eye: overlook.eye.into(),
                    eye_height: overlook.eye_height.into(),
                    target: overlook.target.into(),
                    target_height: overlook.target_height.into(),
                    fov: overlook.fov.into(),
                })
                .collect(),
            regions: regions_of(&area.regions)?,
            borders: borders_of(&area.regions)?,
            safe: named(
                (area.safe_grounds(area.size.bounds()))
                    .map(|ground| (place(ground.bounds.center()), points(&ground.outline))),
            )?,
            heard: named(
                area.soundscapes()
                    .map(|laid| Heard::of(content, area, laid))
                    .collect::<io::Result<Vec<_>>>()?,
            )?,
        })
    }
}

/// `at` as a place in the name of what stands there.
fn place(at: Pos<Meters>) -> String {
    format!("{:.2}, {:.2}", at.x, at.y)
}

fn middle_of(outline: &[Pos<Meters>]) -> Pos<Meters> {
    Rect::from_points(outline.iter().copied()).center()
}

fn called(content: &Content, prop: &PropPlacement) -> String {
    format!("{} at {}", prop.prop.path(content), place(prop.at))
}

/// How many there are of each thing, by its name.
type Counted = BTreeMap<String, usize>;

fn counted(names: impl Iterator<Item = String>) -> Counted {
    let mut counted = Counted::new();
    for name in names {
        *counted.entry(name).or_default() += 1;
    }
    counted
}

fn building_called(content: &Content, building: &AreaBuilding) -> String {
    let stands = place(building.at);
    format!("{} at {stands}", building.building.path(content))
}

fn building_of(content: &Content, area: &Area, key: BuildingKey) -> Option<String> {
    Some(building_called(content, area.building(key)?))
}

impl Housing {
    fn of(content: &Content, area: &Area, housed: Option<HousedIn>) -> Option<Housing> {
        let HousedIn { building, storey } = housed?;
        Some(Housing {
            building: building_of(content, area, building)?,
            storey: storey.0,
        })
    }
}

/// Every prop `area` stands one by one, scatters laid out, with what it has of what brings it.
fn standing_props(
    content: &Content,
    id: AreaId,
    area: &Area,
) -> io::Result<Vec<(PropPlacement, Brought)>> {
    let mut standing = Vec::new();
    let placed = area::placed(content, id);
    for (by, source) in area.parts.every::<PropSource>() {
        let module = area
            .place_of(by.node)
            .expect("what stands a prop is placed");
        let node = Some(placed[module as usize].origin.to_string());
        if let Some(prop) = source.placed() {
            let door = source.door.as_ref().map(|leaf| {
                Ok::<_, io::Error>(Door {
                    storey: leaf.storey,
                    when: sky(content, &leaf.when)?,
                })
            });
            let brought = Brought {
                node: node.clone(),
                housed: Housing::of(content, area, source.housed),
                door: door.transpose()?,
                cut: area.openings_in(by).map(|openings| {
                    let mut openings: Vec<String> =
                        openings.iter().map(|cut| format!("{cut:?}")).collect();
                    openings.sort();
                    hash(openings.concat().as_bytes())
                }),
            };
            standing.push((prop.clone(), brought));
        }
        if source.strewn().is_some() {
            let strewn = area.parts.brought::<StrewnProp>(by.node).iter();
            standing.extend(strewn.map(|StrewnProp(prop)| {
                let brought = Brought {
                    node: node.clone(),
                    ..Brought::default()
                };
                (prop.clone(), brought)
            }));
        }
    }
    let objects = area.parts.every::<StoodObject>().into_iter();
    standing.extend(objects.map(|(_, object)| (object.placed.clone(), Brought::default())));
    Ok(standing)
}

fn pieces_of(content: &Content, area: &Area) -> Vec<(String, Piece)> {
    let pieces: Vec<_> = area.pieces().collect();
    pieces
        .into_par_iter()
        .map(|piece| {
            let mut surfaces: Vec<PieceSurface> = piece
                .shape
                .model(content)
                .parts
                .iter()
                .map(|part| {
                    let mut bytes = Vec::new();
                    for vertex in &part.vertices {
                        let numbers = vertex
                            .position
                            .iter()
                            .chain(&vertex.normal)
                            .chain(&vertex.uv)
                            .chain(&vertex.uv_b)
                            .chain(&vertex.color);
                        bytes.extend(numbers.flat_map(|number| number.to_le_bytes()));
                    }
                    bytes.extend(part.indices.iter().flat_map(|index| index.to_le_bytes()));
                    PieceSurface {
                        material: part.material.path(content).to_owned(),
                        triangles: part.indices.len() / 3,
                        shape: hash(&bytes),
                    }
                })
                .collect();
            surfaces.sort_by(|a, b| (&a.material, &a.shape).cmp(&(&b.material, &b.shape)));
            let piece_at = Piece {
                at: piece.at.into(),
                yaw: piece.yaw.into(),
                foot: piece.foot.into(),
                low: each(piece.shape.low.to_array()),
                high: each(piece.shape.high.to_array()),
                housed: Housing::of(content, area, piece.housed),
                surfaces,
            };
            (place(piece.at), piece_at)
        })
        .collect()
}

fn regions_of(regions: &Regions) -> io::Result<Named<Region>> {
    let told = regions
        .ids()
        .map(|id| {
            let mut borders = regions.pieces(id).iter().map(|piece| {
                piece
                    .exterior()
                    .points()
                    .map(|point| Pos::new(point.x(), point.y()).into())
                    .collect()
            });
            let region = Region {
                key: regions.name(id).to_owned(),
                name: regions.name(id).to_owned(),
                within: regions
                    .within(id)
                    .map(|within| regions.name(within).to_owned()),
                border: borders.next().unwrap_or_default(),
                apart: borders.collect(),
                centre: regions.centre(id).into(),
                on_the_map: json_of(&regions.map_indicator(id))?,
            };
            Ok((region.key.clone(), region))
        })
        .collect::<io::Result<Vec<_>>>()?;
    named(told)
}

fn borders_of(regions: &Regions) -> io::Result<Named<Border>> {
    let deepest = regions.ids().map(|id| regions.depth(id) + 1).max();
    named((0..deepest.unwrap_or(0)).flat_map(|depth| {
        regions.stretches(depth).iter().map(move |stretch| {
            let sides = stretch.sides.iter();
            let between: Vec<String> = sides.map(|&side| regions.name(side).to_owned()).collect();
            let border = Border {
                line: points(&stretch.points),
                between,
            };
            (format!("{depth}: {}", border.between.join(", ")), border)
        })
    }))
}

/// Where the `module` of `area` is written, as the file of its scene and the place in it.
fn written_at(content: &Content, area: AreaId, module: u32) -> String {
    let placed = &area::placed(content, area)[module as usize];
    let (file, node) = match placed.chain.last() {
        Some((group, node)) => (group.path(content).to_owned(), node.as_str()),
        None => (
            format!("{}/{SCENE_FILE}", area.path(content)),
            &*placed.origin,
        ),
    };
    format!("{file}#{}", node.trim_start_matches('/'))
}

/// A condition or another value the engine reads from content, as written.
fn read<T: Serialize>(value: &Option<T>) -> io::Result<Option<Value>> {
    Ok(value.as_ref().map(json_of).transpose()?)
}

/// The tree the condition of the sky `when` is lowered to.
fn sky(content: &Content, when: &Option<SkyCondition>) -> io::Result<Option<Value>> {
    let tree = when.as_ref().map(|when| when.lowered(content));
    let tree = tree
        .transpose()
        .map_err(|fault| io::Error::other(format!("{}: wants {}", fault.rule, fault.expected)))?;
    read(&tree)
}

impl Prop {
    fn of(content: &Content, area: &Area, placed: &PropPlacement, brought: Brought) -> Prop {
        let (stands, storey) = wait_for(|off| {
            let on = area.whole(off);
            let stands = area
                .parts
                .field::<SnapSurfaces>()
                .stand((on.heights, on.liquid), placed);
            (stands, on.storey_of(placed))
        });
        let leans = stands.rotation.x != 0.0 || stands.rotation.z != 0.0;
        Prop {
            prop: placed.prop.path(content).to_owned(),
            at: placed.at.into(),
            foot: stands.foot.into(),
            rise: placed.rise.into(),
            yaw: placed.yaw.into(),
            leaning: leans.then(|| each(stands.rotation.to_array())),
            scale: placed.scale.into(),
            storey,
            brought,
        }
    }
}

impl From<&ground::Deck> for Deck {
    fn from(deck: &ground::Deck) -> Deck {
        Deck {
            outline: points(&deck.outline),
            height: deck.height.into(),
            ramp: deck.ramp.map(|ramp| Ramp {
                foot: ramp.foot.into(),
                top: ramp.top.into(),
                rise: ramp.rise.into(),
            }),
        }
    }
}

impl Building {
    fn of(content: &Content, building: &AreaBuilding) -> io::Result<Building> {
        let storeys = building.storeys.iter().map(|storey| {
            let ends = |ends: &[Pos<Meters>; 2]| ends.map(Point::from);
            let doors = storey.doors.iter().map(|(along, when)| {
                Ok(SightDoor {
                    along: ends(along),
                    when: sky(content, &Some(when.clone()))?,
                })
            });
            Ok(BuildingStorey {
                low: storey.low.into(),
                high: storey.high.into(),
                rooms: storey.rooms.iter().map(points).collect(),
                walls: storey.walls.iter().map(ends).collect(),
                wells: storey.wells.iter().map(points).collect(),
                doors: doors.collect::<io::Result<_>>()?,
            })
        });
        Ok(Building {
            yaw: building.yaw.into(),
            low: building.low.to_array().map(Exact::from),
            high: building.high.to_array().map(Exact::from),
            storeys: storeys.collect::<io::Result<_>>()?,
        })
    }
}

impl Climb {
    fn of(content: &Content, climb: &AreaClimb) -> io::Result<Climb> {
        let end = |end: &ground::ClimbEnd| ClimbEnd {
            at: end.at.into(),
            storey: end.storey,
            height: end.height.into(),
        };
        let when = match &climb.kind {
            AreaClimbKind::Made(_) => None,
            AreaClimbKind::Door(when) => sky(content, &Some(when.clone()))?,
        };
        let climbed = climb.climbed();
        Ok(Climb {
            foot: end(&climb.line.foot),
            top: end(&climb.line.top),
            lead: climb.line.lead.into(),
            half_width: climb.line.half_width.into(),
            climbed_at: climbed.map(|climbed| climbed.pace.into()),
            climbed_by: climbed.map(|climbed| json_of(&climbed.cue)).transpose()?,
            when,
        })
    }
}

impl From<&ObjectShape> for Ground {
    fn from(shape: &ObjectShape) -> Ground {
        match shape {
            ObjectShape::Point(at) => Ground::Point((*at).into()),
            ObjectShape::Rect(rect) => Ground::Over((*rect).into()),
            ObjectShape::Outlines(outlines) => {
                Ground::Within(outlines.iter().map(points).collect())
            }
        }
    }
}

impl Heard {
    fn of(content: &Content, area: &Area, laid: &LaidSoundscape) -> io::Result<(String, Heard)> {
        let border: Vec<Pos<Meters>> = match &laid.over {
            SoundOver::Outline(outline) => outline.to_vec(),
            SoundOver::WholeArea => corners(area.size.bounds()).to_vec(),
        };
        let sounds = laid.sounds.iter().map(|(_, sound)| {
            Ok(Sound {
                channel: 1 + sound.layer as u32,
                file: sound.sound.path(),
                volume: sound.volume,
                pan: sound.pan,
                category: json_of(&match sound.layer {
                    SoundLayer::Music => AudioCategory::Music,
                    _ => AudioCategory::Ambience,
                })?,
                when: sky(content, &sound.when)?,
            })
        });
        let heard = Heard {
            border: points(&border),
            reach: laid.reach.into(),
            sounds: sounds.collect::<io::Result<_>>()?,
        };
        Ok((place(middle_of(&border)), heard))
    }
}

impl Light {
    fn of(content: &Content, light: &PointLightDef, node: &str) -> io::Result<Light> {
        Ok(Light {
            at: light.at.into(),
            height: light.height.into(),
            color: light.color.0,
            intensity: light.intensity.into(),
            radius: light.radius.into(),
            flicker: light.flicker.into(),
            when: sky(content, &light.when)?,
            node: node.to_owned(),
        })
    }
}

impl Object {
    fn of(content: &Content, object: &ObjectDef) -> io::Result<Object> {
        Ok(Object {
            name: object.name.clone(),
            title: object
                .used
                .as_ref()
                .and_then(|used| used.title.as_ref().map(ToString::to_string)),
            nameplate: object.used.as_ref().is_some_and(|used| used.plate),
            stands: (&object.shape).into(),
            look: object.look.map(|look| look.path(content).to_owned()),
            yaw: object.yaw.into(),
            scale: object.scale.into(),
            rise: object.rise.into(),
            shown: read(&object.shown)?,
        })
    }
}

impl Home {
    fn of(content: &Content, resident: &Resident) -> io::Result<Home> {
        Ok(Home {
            npc: resident.npc.path(content).to_owned(),
            at: resident.at.into(),
            storey: resident.storey,
            facing: resident.facing.into(),
            pose: json_of(&resident.pose)?,
            shown: read(&resident.shown)?,
            respawn: resident.respawn.map(|respawn| respawn.0.into()),
        })
    }
}

impl Spawns {
    /// `stocked`, kept by the life written at `written`, which comes in rounds or not.
    fn of(written: &str, in_rounds: bool, stocked: &Stocked) -> io::Result<Spawns> {
        let spawner = &stocked.spawner;
        Ok(Spawns {
            name: spawner.name.clone(),
            over: (&stocked.ground).into(),
            waves: spawner
                .populations
                .iter()
                .enumerate()
                .map(|(round, wave)| Wave {
                    population: if in_rounds {
                        format!("{written}/waves/rounds/{round}")
                    } else {
                        written.to_owned()
                    },
                    size: wave.size,
                    max_spawned_at_once: wave.max_spawned_at_once,
                })
                .collect(),
            schedule: json_of(&spawner.schedule)?,
            repopulate: spawner.repopulate,
            delay_between: spawner.delay_between.0.into(),
            dormant: spawner.dormant,
        })
    }
}

impl From<&LivedGround> for Lived {
    fn from(ground: &LivedGround) -> Lived {
        Lived {
            bounds: ground.bounds.into(),
            middle: ground.middle().into(),
        }
    }
}

impl Fog {
    fn of(content: &Content, bank: &area::FogBank) -> io::Result<Fog> {
        Ok(Fog {
            over: bank.over.rings().iter().map(points).collect(),
            sight: bank.sight.into(),
            depth: bank.depth.into(),
            edge: bank.edge.into(),
            moist_closer: bank.moist_closer.into(),
            rain_closer: bank.rain_closer.into(),
            dry_shafts: bank.shafts.dry.into(),
            moist_shafts: bank.shafts.moist.into(),
            glow: bank.glow.map(|glow| glow.0),
            when: sky(content, &bank.when)?,
        })
    }
}

impl GroundSaid {
    fn of(area: &Area) -> io::Result<GroundSaid> {
        Ok(GroundSaid {
            heights: said(&area.heights)?,
            paint: said(&area.paint)?,
            liquid: said(&area.liquid)?,
            liquid_map: said(&area.liquid_map)?,
            rain: said(&area.rain)?,
            warmth: said(&area.warmth)?,
        })
    }
}

fn said<T: GroundValue>(ground: &GroundGrid<T>) -> io::Result<String> {
    let mut bytes = Vec::new();
    for key in ground.sources() {
        let values = ground
            .tile_values(key)
            .map_err(|problem| io::Error::other(problem.to_string()))?;
        bytes.extend(key.name().into_bytes());
        bytes.extend(T::encode(&values));
    }
    Ok(hash(&bytes))
}

/// Where everything the area sets down one by one stands, and what it lays runs.
fn stood(content: &Content, id: AreaId, area: &Area) -> io::Result<Vec<Pos<Meters>>> {
    let placed = area::placed(content, id);
    let residents = placed.iter().filter_map(|placed| match &placed.module {
        LaidModule::Resident(resident) => Some(resident.at),
        _ => None,
    });
    let lights = area.parts.every::<StoodLight>().into_iter();
    let decks = area.parts.every::<StoodDeck>().into_iter();
    let floors = area.parts.every::<StoodFloor>().into_iter();
    let laid = (decks.map(|(_, laid)| &laid.deck.outline))
        .chain(floors.map(|(_, stood)| &stood.floor.outline));
    Ok(standing_props(content, id, area)?
        .iter()
        .map(|(prop, _)| prop.at)
        .chain(lights.map(|(_, lit)| lit.light.at))
        .chain(area::objects(placed).map(|(_, object)| object.shape.center()))
        .chain(residents)
        .chain(area.pieces().map(|piece| piece.at))
        .chain(laid.flat_map(|outline| along(outline)))
        .collect())
}

/// The ground `module` reaches, along a line in stretches no longer than a tile.
fn reached(module: &LaidModule) -> Vec<Rect<Meters>> {
    let line = |points: &[Pos<Meters>]| -> Vec<Rect<Meters>> {
        let runs = points.windows(2).flat_map(|ends| {
            let (from, to) = (ends[0], ends[1]);
            let steps = (from.distance_to(to) / TILE.0).ceil().max(1.0) as u32;
            let at = move |step: u32| from.lerp(to, f64::from(step) / f64::from(steps));
            (0..steps).map(move |step| Rect::from_points([at(step), at(step + 1)]))
        });
        runs.collect()
    };
    match module {
        LaidModule::Wall(run) => line(&run.points),
        LaidModule::Way(way) => line(&way.points),
        LaidModule::Building(building) => vec![building.bounds()],
        LaidModule::Floor(floor) => vec![Rect::from_points(floor.outline.iter().copied())],
        LaidModule::Climb(climb) => vec![Rect::from_points([climb.foot, climb.top])],
        LaidModule::Strewn(strewn) => vec![strewn.bounds()],
        LaidModule::Safe(ground) => vec![ground.bounds],
        _ => module
            .anchor()
            .map(|at| Rect::from_points([at]))
            .into_iter()
            .collect(),
    }
}

/// The ground of every finest tile the files of `area` say anything of.
fn said_finest(area: &Area) -> Vec<Rect<Meters>> {
    let sources = [
        area.heights.sources(),
        area.paint.sources(),
        area.liquid.sources(),
        area.liquid_map.sources(),
        area.rain.sources(),
        area.warmth.sources(),
    ];
    let finest = sources.into_iter().flatten().filter(|key| key.level == 0);
    finest.map(|key| key.rect(area.ground_size())).collect()
}

/// Points on the way round `outline`, no farther apart than a tile is wide.
fn along(outline: &[Pos<Meters>]) -> impl Iterator<Item = Pos<Meters>> {
    let next = outline.iter().cycle().skip(1);
    outline.iter().zip(next).flat_map(|(&from, &to)| {
        let steps = (from.distance_to(to) / TILE.0).ceil().max(1.0) as u32;
        (0..steps).map(move |step| from.lerp(to, f64::from(step) / f64::from(steps)))
    })
}
