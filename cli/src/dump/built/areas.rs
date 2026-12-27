//! Every area as it is laid: each thing where it stands once groups, scatters and buildings are
//! worked out, the ground its regions take, and what grows and where bodies walk, tile by tile.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::num::NonZeroU32;
use std::path::Path;

use engine::core::audio::mix::AudioCategory;
use engine::core::audio::soundscape::SoundLayer;
use engine::core::content::Content;
use engine::core::content::serial::json_of;
use engine::core::geometry::corners;
use engine::core::ground::{GroundGrid, GroundValue};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{GROUND_ORIGIN, MeterSize, Meters, Storey};
use engine::core::work::wait_for;
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::soundscape::SoundOver;
use engine::systems::area::{
    self, Area, AreaDef, AreaId, AreaWalk, Flattened, LaidModule, ObjectDef, ObjectShape,
    PointLightDef, PropId, PropPlacement, Resident,
};
use engine::systems::build::BuiltPieces;
use engine::systems::mount;
use engine::systems::movement::field::WalkChunkAt;
use engine::systems::population::LivedGround;
use engine::systems::region::Regions;
use engine::systems::spawner::Stocked;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;

use super::exact::{Corners, Exact, Point, each, points};
use super::{file_in, hash};
use crate::dump::canonical;

/// How many tiles along each side of an area are taken however empty they lie, spread evenly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LatticeSide(pub NonZeroU32);

/// How many areas were written, and how many things they stand between them, not counting what
/// their ground grows.
pub struct Written {
    pub areas: usize,
    pub placed: usize,
}

/// Writes every area of `content` into `folder`, with the tiles of its ground that something
/// stands on and those of a lattice of `side`.
pub fn write(content: &Content, folder: &Path, side: LatticeSide) -> io::Result<Written> {
    let mut written = Written {
        areas: 0,
        placed: 0,
    };
    for id in content.ids::<AreaDef>() {
        let area = area::load(content, id);
        let tiles = Tiles::of(area);
        let taken = tiles.taken(side, &stood(content, id, area));
        let ground = GroundTaken {
            lattice: side,
            tiles: if tiles.all_in(&taken) {
                TilesTaken::Every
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
    /// Every prop, in the order the area stands them: those placed, those its scatters lay and
    /// those its walls, ways and buildings bring, then those its objects look like.
    props: Vec<Prop>,
    pieces: Vec<Piece>,
    climbs: Vec<Climb>,
    lights: Vec<Light>,
    objects: Vec<Object>,
    residents: Vec<Home>,
    spawners: Vec<Spawns>,
    populations: Vec<Lives>,
    fogs: Vec<Fog>,
    character_places: Vec<CharacterStand>,
    overlooks: Vec<Overlook>,
    regions: Vec<Region>,
    /// The lines between regions, a list for each depth they lie at.
    borders: Vec<Vec<Border>>,
    safe: Vec<Vec<Point>>,
    heard: Vec<Heard>,
}

#[derive(Serialize)]
struct GroundTaken {
    lattice: LatticeSide,
    tiles: TilesTaken,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum TilesTaken {
    Every,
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
}

/// Something the engine builds rather than reads from a model.
#[derive(Serialize)]
struct Piece {
    at: Point,
    yaw: Exact,
    foot: Exact,
    low: Vec<Exact>,
    high: Vec<Exact>,
    surfaces: Vec<PieceSurface>,
}

#[derive(Serialize)]
struct PieceSurface {
    material: String,
    triangles: usize,
    shape: String,
}

#[derive(Serialize)]
struct Climb {
    foot: ClimbEnd,
    top: ClimbEnd,
    lead: Exact,
    half_width: Exact,
    climbed_at: Option<Exact>,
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
}

#[derive(Serialize)]
struct Object {
    name: Option<String>,
    title: Option<String>,
    nameplate: bool,
    stands: Ground,
    look: Option<String>,
    yaw: Exact,
    shown: Option<Value>,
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

/// A stretch of ground [`TILE`] wide, by how many of them lie west and north of it.
#[derive(Serialize)]
struct Tile {
    column: u32,
    row: u32,
    grows: Vec<Grown>,
    walks: Vec<Walk>,
}

#[derive(Serialize)]
struct Grown {
    prop: String,
    count: usize,
    /// A hash of where each stands, how it is turned and how big it is.
    stand: String,
}

/// Which spots of a tile bodies who go about one way stand on.
#[derive(Serialize)]
struct Walk {
    goes: Goes,
    spots: usize,
    hash: String,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Goes {
    Afoot,
    /// Afoot, kept out of safe ground.
    Wild,
    Flying,
    WildFlying,
    Upstairs(Storey),
    /// Afloat, drawing this much.
    Afloat(Meters),
}

impl Laid {
    fn of(content: &Content, id: AreaId, area: &Area, taken: GroundTaken) -> io::Result<Laid> {
        let placed = area::placed(content, id);
        let props = props_of(area);
        let modules = || placed.iter().map(|placed| &placed.module);
        let overlook = &id.get(content).overlook;
        let objects: Vec<&ObjectDef> = area::objects(placed).map(|(_, object)| object).collect();
        let residents: Vec<&Resident> = modules()
            .filter_map(|module| match module {
                LaidModule::Resident(resident) => Some(resident),
                _ => None,
            })
            .collect();
        Ok(Laid {
            size: [area.size.width.into(), area.size.height.into()],
            taken,
            ground: GroundSaid::of(area)?,
            props: props
                .par_iter()
                .map(|prop| Prop::of(content, area, prop))
                .collect(),
            pieces: pieces_of(content, &area.built),
            climbs: area
                .storeys
                .climbs
                .iter()
                .map(|climb| Climb {
                    foot: ClimbEnd {
                        at: climb.line.foot.at.into(),
                        storey: climb.line.foot.storey,
                        height: climb.line.foot.height.into(),
                    },
                    top: ClimbEnd {
                        at: climb.line.top.at.into(),
                        storey: climb.line.top.storey,
                        height: climb.line.top.height.into(),
                    },
                    lead: climb.line.lead.into(),
                    half_width: climb.line.half_width.into(),
                    climbed_at: climb.climbed().map(|climbed| Exact::from(climbed.pace)),
                })
                .collect(),
            lights: area
                .lights
                .iter()
                .map(|light| Light::of(content, light))
                .collect::<io::Result<_>>()?,
            objects: objects
                .into_iter()
                .map(|object| Object::of(content, object))
                .collect::<io::Result<_>>()?,
            residents: residents
                .into_iter()
                .map(|resident| Home::of(content, resident))
                .collect::<io::Result<_>>()?,
            spawners: area
                .all_stocked()
                .map(|(module, stocked)| {
                    let rounds = matches!(placed[module as usize].module, LaidModule::Spawner(_));
                    Spawns::of(&written_at(content, id, module), rounds, stocked)
                })
                .collect::<io::Result<_>>()?,
            populations: area
                .thick_populations()
                .map(|lives| Lives {
                    population: written_at(content, id, lives.module),
                    over: (&lives.ground).into(),
                })
                .collect(),
            fogs: area
                .fogs
                .iter()
                .map(|fog| Fog::of(content, &fog.bank))
                .collect::<io::Result<_>>()?,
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
            borders: borders_of(&area.regions),
            safe: area
                .safe
                .iter()
                .map(|ground| points(&ground.outline))
                .collect(),
            heard: area
                .soundscapes
                .iter()
                .map(|laid| {
                    Ok(Heard {
                        border: match &laid.over {
                            SoundOver::Outline(outline) => points(outline.iter()),
                            SoundOver::WholeArea => points(&corners(area.size.bounds())),
                        },
                        reach: laid.reach.into(),
                        sounds: laid
                            .sounds
                            .iter()
                            .map(|(_, sound)| {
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
                            })
                            .collect::<io::Result<_>>()?,
                    })
                })
                .collect::<io::Result<_>>()?,
        })
    }
}

/// Every prop `area` stands one by one, scatters laid out, in the order it stands them.
fn props_of(area: &Area) -> Vec<PropPlacement> {
    area.prop_sources
        .iter()
        .flat_map(|source| match source {
            LaidModule::Prop(prop) => vec![prop.clone()],
            LaidModule::Strewn(strewn) => strewn.expand(&area.strew_clearing).collect(),
            _ => Vec::new(),
        })
        .chain(area.stood.iter().cloned())
        .collect()
}

fn pieces_of(content: &Content, built: &BuiltPieces) -> Vec<Piece> {
    let pieces: Vec<_> = built.stood().map(|(_, piece)| piece).collect();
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
            Piece {
                at: piece.at.into(),
                yaw: piece.yaw.into(),
                foot: piece.foot.into(),
                low: each(piece.shape.low.to_array()),
                high: each(piece.shape.high.to_array()),
                surfaces,
            }
        })
        .collect()
}

fn regions_of(regions: &Regions) -> io::Result<Vec<Region>> {
    regions
        .ids()
        .map(|id| {
            let mut borders = regions.pieces(id).iter().map(|piece| {
                piece
                    .exterior()
                    .points()
                    .map(|point| Pos::new(point.x(), point.y()).into())
                    .collect()
            });
            Ok(Region {
                key: regions.name(id).to_owned(),
                name: regions.name(id).to_owned(),
                within: regions
                    .within(id)
                    .map(|within| regions.name(within).to_owned()),
                border: borders.next().unwrap_or_default(),
                apart: borders.collect(),
                centre: regions.centre(id).into(),
                on_the_map: json_of(&regions.map_indicator(id))?,
            })
        })
        .collect()
}

fn borders_of(regions: &Regions) -> Vec<Vec<Border>> {
    let deepest = regions.ids().map(|id| regions.depth(id) + 1).max();
    (0..deepest.unwrap_or(0))
        .map(|depth| {
            regions
                .stretches(depth)
                .iter()
                .map(|stretch| Border {
                    line: points(&stretch.points),
                    between: stretch
                        .sides
                        .iter()
                        .map(|&side| regions.name(side).to_owned())
                        .collect(),
                })
                .collect()
        })
        .collect()
}

/// Where the `module` of `area` is written, as the file of its scene and the place in it.
fn written_at(content: &Content, area: AreaId, module: u32) -> String {
    let Flattened { origin, chain, .. } = &area::placed(content, area)[module as usize];
    let (file, node) = match chain.last() {
        Some((group, node)) => (group.path(content).to_owned(), node),
        None => (format!("{}/{SCENE_FILE}", area.path(content)), origin),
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
    fn of(content: &Content, area: &Area, placed: &PropPlacement) -> Prop {
        let (stands, storey) = wait_for(|off| {
            let on = area.whole(off);
            let stands = area.snap_surfaces.stand((on.heights, on.liquid), placed);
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
        }
    }
}

impl Light {
    fn of(content: &Content, light: &PointLightDef) -> io::Result<Light> {
        Ok(Light {
            at: light.at.into(),
            height: light.height.into(),
            color: light.color.0,
            intensity: light.intensity.into(),
            radius: light.radius.into(),
            flicker: light.flicker.into(),
            when: sky(content, &light.when)?,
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
            stands: match &object.shape {
                ObjectShape::Point(at) => Ground::Point((*at).into()),
                ObjectShape::Rect(rect) => Ground::Over((*rect).into()),
                ObjectShape::Outlines(outlines) => {
                    Ground::Within(outlines.iter().map(points).collect())
                }
            },
            look: object.look.map(|look| look.path(content).to_owned()),
            yaw: object.yaw.into(),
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

/// Where everything the area sets down one by one stands.
fn stood(content: &Content, id: AreaId, area: &Area) -> Vec<Pos<Meters>> {
    let placed = area::placed(content, id);
    let residents = placed.iter().filter_map(|placed| match &placed.module {
        LaidModule::Resident(resident) => Some(resident.at),
        _ => None,
    });
    props_of(area)
        .iter()
        .map(|prop| prop.at)
        .chain(area.lights.iter().map(|light| light.at))
        .chain(area::objects(placed).map(|(_, object)| object.shape.center()))
        .chain(residents)
        .chain(area.built.stood().map(|(_, piece)| piece.at))
        .collect()
}

/// How wide a tile is: a whole number of the chunks bodies walk in, so none lies on two tiles.
const TILE: Meters = Meters(WalkChunkAt::SIDE.0 * 2.0);

/// How many tiles are held at once at least, as far as whole rows go: enough to keep every core
/// at work.
const BAND: usize = 4096;

/// How many tiles the ground of an area is wide and deep.
#[derive(Clone, Copy)]
struct Tiles {
    columns: u32,
    rows: u32,
}

/// The columns taken of each row that has any.
type TilesByRow = BTreeMap<u32, BTreeSet<u32>>;

impl Tiles {
    fn of(area: &Area) -> Tiles {
        let across = |side: f64| (side / TILE.0).ceil().max(1.0) as u32;
        Tiles {
            columns: across(area.size.width),
            rows: across(area.size.height),
        }
    }

    /// The tiles that hold any of `stood` and a lattice of `side` spread over them all, or every
    /// one where they are no more than such a lattice has.
    fn taken(self, side: LatticeSide, stood: &[Pos<Meters>]) -> TilesByRow {
        let side = side.0.get();
        let few = self.count() <= u64::from(side) * u64::from(side);
        let spread = |tiles: u32| {
            let step = if few { 1 } else { tiles.div_ceil(side) };
            (0..tiles).step_by(step as usize)
        };
        let along = |at: f64, tiles: u32| ((at / TILE.0).floor().max(0.0) as u32).min(tiles - 1);
        let mut taken: TilesByRow = spread(self.rows)
            .map(|row| (row, spread(self.columns).collect()))
            .collect();
        for &at in stood {
            let from = at - GROUND_ORIGIN;
            taken
                .entry(along(from.y, self.rows))
                .or_default()
                .insert(along(from.x, self.columns));
        }
        taken
    }

    fn all_in(self, taken: &TilesByRow) -> bool {
        taken.values().map(|row| row.len() as u64).sum::<u64>() == self.count()
    }

    fn count(self) -> u64 {
        u64::from(self.columns) * u64::from(self.rows)
    }
}

/// Writes the tiles `taken` into `folder`, a file a row, letting go of each band of them before
/// the next: a fine lattice takes more tiles than memory holds.
fn write_tiles(content: &Content, area: &Area, taken: TilesByRow, folder: &Path) -> io::Result<()> {
    let draughts = mount::draughts(content);
    let mut rows = taken.into_iter().peekable();
    while rows.peek().is_some() {
        let mut band: Vec<(u32, u32)> = Vec::new();
        while band.len() < BAND
            && let Some((row, columns)) = rows.next()
        {
            band.extend(columns.into_iter().map(|column| (row, column)));
        }
        let tiles: Vec<Tile> = band
            .into_par_iter()
            .map(|(row, column)| Tile::of(content, area, (row, column), &draughts))
            .collect();
        for row in tiles.chunk_by(|a, b| a.row == b.row) {
            let file = folder.join(format!("{}.json", row[0].row));
            canonical::write(&file, &row)?;
        }
    }
    Ok(())
}

impl Tile {
    fn of(content: &Content, area: &Area, (row, column): (u32, u32), draughts: &[Meters]) -> Tile {
        let corner = Offset::new(f64::from(column), f64::from(row)) * TILE.0;
        let rect = Rect::new(GROUND_ORIGIN + corner, Size::new(TILE.0, TILE.0));
        Tile {
            column,
            row,
            grows: grown_on(content, area, rect),
            walks: walks_on(area, rect, draughts),
        }
    }
}

/// What the ground of `area` grows on `rect`, by the path of each prop.
fn grown_on(content: &Content, area: &Area, rect: Rect<Meters>) -> Vec<Grown> {
    let mut stands: BTreeMap<&str, (usize, Vec<u8>)> = BTreeMap::new();
    let path = |prop: PropId| prop.path(content);
    for chunk in SceneryChunk::within(area.size.bounds(), rect).iter() {
        for grown in area.grown_in(chunk).iter() {
            let placed = &grown.placed;
            if !rect.contains(placed.at) {
                continue;
            }
            let (count, bytes) = stands.entry(path(placed.prop)).or_default();
            *count += 1;
            for number in [placed.at.x, placed.at.y, placed.rise.0, grown.share] {
                bytes.extend(number.to_le_bytes());
            }
            for number in [placed.yaw.0, placed.scale] {
                bytes.extend(number.to_le_bytes());
            }
        }
    }
    stands
        .into_iter()
        .map(|(prop, (count, bytes))| Grown {
            prop: prop.to_owned(),
            count,
            stand: hash(&bytes),
        })
        .collect()
}

/// Where bodies stand on `rect`, for each way they go about: those who keep out of safe ground
/// only where they stand elsewhere than everyone else for it.
fn walks_on(area: &Area, rect: Rect<Meters>, draughts: &[Meters]) -> Vec<Walk> {
    let mut walks = vec![Walk::of(Goes::Afoot, area.walk_for(false, false), rect)];
    walks.push(Walk::of(Goes::Flying, area.walk_for(false, true), rect));
    if area.safe.iter().any(|safe| safe.bounds.intersects(&rect)) {
        walks.push(Walk::of(Goes::Wild, area.walk_for(true, false), rect));
        walks.push(Walk::of(Goes::WildFlying, area.walk_for(true, true), rect));
    }
    let raised = area
        .storeys
        .buildings
        .iter()
        .filter(|building| building.bounds.intersects(&rect))
        .map(|building| building.storeys.len() as u8)
        .chain(
            area.storeys
                .climbs
                .iter()
                .filter(|climb| climb.bounds.intersects(&rect))
                .map(|climb| climb.line.foot.storey.0.max(climb.line.top.storey.0) + 1),
        )
        .max()
        .unwrap_or(1);
    for storey in (1..raised).map(Storey) {
        walks.push(Walk::of(
            Goes::Upstairs(storey),
            area.walk_on(storey, false),
            rect,
        ));
    }
    walks.extend(draughts.iter().filter_map(|&draught| {
        let walk = Walk::of(Goes::Afloat(draught), area.afloat(draught)?, rect);
        (walk.spots > 0).then_some(walk)
    }));
    walks
}

impl Walk {
    fn of(goes: Goes, walk: AreaWalk, rect: Rect<Meters>) -> Walk {
        // From the middle of the first chunk to the middle of the last: the far edges lie on the
        // next tile's ground.
        let within = rect.inflate(-WalkChunkAt::SIDE.0 / 2.0, -WalkChunkAt::SIDE.0 / 2.0);
        let points: Vec<u8> = WalkChunkAt::within(within)
            .flat_map(|at| walk.clear_points(at))
            .map(u8::from)
            .collect();
        Walk {
            goes,
            spots: points.iter().filter(|&&clear| clear != 0).count(),
            hash: hash(&points),
        }
    }
}
