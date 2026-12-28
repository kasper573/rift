use std::sync::Arc;

use super::area_def::AreaDef;
use super::group::FlattenedOnto;
use super::practice::{PRACTICE_SIZE, PracticeGround};
use super::shaped::Ground;
use super::standing::{
    Area, SHORE_RISE, SceneToStand, Stood, is_behind, loaded, placed, stand_from_ground,
    stand_on_ground,
};
use super::{
    AreaId, AreaModule, Flattened, GroupId, LaidModule, TerrainId, Thing, WeatherId, group,
    practice, prop, scene, stand,
};
use crate::core::content::Content;
use crate::core::ground::{
    Air, GroundSize, Heightfield, LiquidSurface, MAX_TERRAINS, MIN_SIDE, PaintMap, Relief,
    SAMPLES_PER_METER,
};
use crate::core::math::Pos;
use crate::core::units::{Celsius, Degrees, Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::build::building::Building;
use crate::systems::build::{
    BuildingId, BuildingOpening, BuildingStorey, Floor, FloorId, Lattice, WallId, WallRun,
};
use crate::systems::liquid::{LiquidDef, LiquidId};
use crate::systems::way::{Way, WayId};

/// What the editor pictures: an area, a saved group on ground of its own, a prop standing in the
/// middle of a stage, the bare stage for a rig the editor stands on it, a liquid over each bed it
/// lies on, a stretch of a terrain with what grows on it, or a sample of what a kind of wall,
/// floor, way or building builds. A liquid and a terrain lie under the whole weather of the area
/// they are lit as, whatever its spells bring, for a view to show them under a weather it picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pictured {
    Area(AreaId),
    Group(GroupId),
    Prop(prop::PropId),
    Stage,
    Liquid(LiquidId),
    Weather(WeatherId),
    Terrain(TerrainId, PicturedAir),
    Built(BuiltKind),
}

/// The air over a pictured stretch of terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PicturedAir {
    /// Warm enough for nothing to freeze and for all that falls there to fall as rain.
    Mild,
    /// Cold enough for all that falls there to fall as snow, where its weather has snow.
    Freezing,
}

/// A kind of what is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltKind {
    Wall(WallId),
    Floor(FloorId),
    Way(WayId),
    Building(BuildingId),
}

/// How wide the dry shore of a pictured liquid is, how far out from it the liquid's bed runs, and
/// how wide the band of each bed it is pictured over is.
pub const PICTURED_SHORE: Meters = Meters(4.0);

pub const PICTURED_REACH: Meters = Meters(28.0);

pub const PICTURED_BED: Meters = Meters(4.0);

/// How many times its clarity deep a pictured liquid stands where its bed ends: deep enough to
/// show the colour of its depths.
pub const PICTURED_CLARITIES: f64 = 2.0;

/// How deep a pictured liquid of `clarity` stands `out` from its shore: nothing at the shore,
/// deepening faster the farther out, so the shallows, where a liquid's colour turns, take most of
/// the picture.
fn pictured_depth(clarity: Meters, out: Meters) -> Meters {
    let share = (out.0 / PICTURED_REACH.0).clamp(0.0, 1.0);
    Meters(PICTURED_CLARITIES * clarity.0 * share * share)
}

/// How far out from its shore a pictured liquid of `clarity` stands `depth` deep.
pub fn pictured_out(clarity: Meters, depth: Meters) -> Meters {
    let share = depth.0 / (PICTURED_CLARITIES * clarity.0);
    Meters(PICTURED_REACH.0 * share.clamp(0.0, 1.0).sqrt())
}

/// The areas that paint `terrain`.
pub fn painting(content: &Content, terrain: TerrainId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.terrains.number_of(terrain).is_some())
    })
}

/// The areas that lay `liquid`.
pub fn laying(content: &Content, liquid: LiquidId) -> impl Iterator<Item = AreaId> + '_ {
    content.ids::<AreaDef>().filter(move |&area| {
        content
            .table::<AreaDef>()
            .get(area)
            .is_some_and(|def| def.liquids.number_of(liquid).is_some())
    })
}

/// The beds `liquid` is pictured over: every terrain of the areas that lay it, the tiles
/// of the practice ground when none does.
pub fn pictured_beds(content: &Content, liquid: LiquidId) -> Vec<TerrainId> {
    let mut beds = Vec::new();
    for area in laying(content, liquid) {
        let Some(def) = content.table::<AreaDef>().get(area) else {
            continue;
        };
        for terrain in def.terrains.in_order() {
            if !beds.contains(&terrain) {
                beds.push(terrain);
            }
        }
    }
    if beds.is_empty() {
        beds.extend(PracticeGround::of(content).map(|ground| ground.tiles[0]));
    }
    beds.truncate(MAX_TERRAINS);
    beds
}

/// The flat ground a terrain is pictured on with what grows on it: wide enough for its clumps and
/// glades to show.
pub const TERRAIN_STAGE: GroundSize = GroundSize {
    width: 40,
    height: 40,
};

/// The ground a sample of what is built stands on, which rises through its middle for a floor to
/// lie level over and a way to climb.
pub const BUILT_STAGE: GroundSize = GroundSize {
    width: 24,
    height: 24,
};

/// How high the ground of a sample rises.
const SAMPLE_RISE: Meters = Meters(1.5);

/// How high the face is that a sample of steps goes up.
pub const SAMPLE_FACE: Meters = Meters(3.0);

/// How far south the face stands, in metres.
const SAMPLE_FACE_AT: f64 = 12.0;

/// How the ground of a sample rises from its south to its north.
#[derive(Clone, Copy)]
enum SampleRise {
    Level,
    Slope,
    /// Steeply, for steps standing by themselves to go up over `run` of ground before it.
    Face {
        run: Meters,
    },
}

impl SampleRise {
    fn under(content: &Content, kind: BuiltKind) -> SampleRise {
        match kind {
            BuiltKind::Wall(_) | BuiltKind::Building(_) => SampleRise::Level,
            BuiltKind::Floor(_) => SampleRise::Slope,
            BuiltKind::Way(way) => {
                let def = way.get(content);
                let steps = def.steps.as_ref().filter(|_| def.is_steps());
                steps.map_or(SampleRise::Slope, |steps| SampleRise::Face {
                    run: if steps.climbed.is_some() {
                        Meters(0.4)
                    } else {
                        Meters(SAMPLE_FACE.0 * 1.5)
                    },
                })
            }
        }
    }

    fn at(self, south: f64) -> Meters {
        match self {
            SampleRise::Level => Meters(0.0),
            SampleRise::Slope => Meters(SAMPLE_RISE.0 * ((16.0 - south) / 8.0).clamp(0.0, 1.0)),
            SampleRise::Face { .. } => {
                let samples = f64::from(SAMPLES_PER_METER);
                Meters(SAMPLE_FACE.0 * ((SAMPLE_FACE_AT - south) * samples).clamp(0.0, 1.0))
            }
        }
    }
}

/// The flat ground a saved group is worked on and pictured on, far wider than a group reaches.
pub const GROUP_STAGE: GroundSize = GroundSize {
    width: 128,
    height: 128,
};

/// Where a saved group's foot stands on its stage.
pub const GROUP_FOOT: Pos<Meters> = Pos::new(64.0, 64.0);

/// What a scene makes, as the editor shows it.
pub struct Picture {
    /// The area the scene makes with the nodes kept in it, as the game builds it.
    pub area: Arc<Area>,
    pub placed: Vec<Flattened>,
}

/// Which module nodes a picture draws, each named by its path as `group::flatten_kept` names
/// it.
#[derive(Clone, Copy)]
pub enum Kept<'a> {
    All,
    Only(&'a dyn Fn(&[&str]) -> bool),
}

/// The picture of the bare stage, which stands in every content that has one.
pub fn bare_stage(content: &Content) -> Option<Picture> {
    let ground = PracticeGround::of(content)?.area;
    Some(Picture {
        area: loaded(content, ground)?.clone(),
        placed: placed(content, ground).to_vec(),
    })
}

/// The picture of `pictured`, drawing the module nodes `kept`. A saved group is pictured with
/// its foot at the middle of flat ground of its own. An area with every node kept is the one
/// that stands.
pub fn picture(
    content: &Content,
    pictured: Pictured,
    kept: Kept,
    off: &OffFrame,
) -> Option<Picture> {
    if let (Pictured::Area(id), Kept::All) = (pictured, kept)
        && !is_behind(content, id)
        && let Some(area) = loaded(content, id)
    {
        return Some(Picture {
            area: area.clone(),
            placed: placed(content, id).to_vec(),
        });
    }
    let mut errors = Vec::new();
    let stage = |size: GroundSize| FlattenedOnto {
        bounds: size.bounds(),
        terrains: None,
    };
    let keep: &dyn Fn(&[&str]) -> bool = match kept {
        Kept::All => &|_| true,
        Kept::Only(keep) => keep,
    };
    let practice = PracticeGround::of(content);
    let (ground, flattening) = match pictured {
        Pictured::Area(id) => {
            return picture_of(content, content.table::<AreaDef>().get(id)?, kept, off);
        }
        Pictured::Stage => {
            return picture(content, Pictured::Area(practice?.area), kept, off);
        }
        Pictured::Group(id) => {
            let ground = Ground {
                paint: practice::tiled(GROUP_STAGE),
                ..Ground::flat(GROUP_STAGE, practice?.tiles.to_vec())
            };
            let flattening = group::flatten_group(content, id, GROUP_FOOT, keep, &mut errors);
            let laid = flattening.modules.iter().map(|placed| &placed.module);
            (ground.with_laid(content, laid, None, off), flattening)
        }
        Pictured::Weather(id) => {
            let mut ground = Ground {
                paint: practice::tiled(PRACTICE_SIZE),
                ..Ground::flat(PRACTICE_SIZE, practice?.tiles.to_vec())
            };
            if let Some(under) = content
                .table::<AreaDef>()
                .rows()
                .find(|area| area.weather == id)
            {
                ground.light = under.light.clone();
            }
            ground.weather = id.get(content).clone();
            (
                ground,
                group::flatten_kept(content, &[], stage(PRACTICE_SIZE), keep, &mut errors),
            )
        }
        Pictured::Liquid(liquid) => {
            let def = content.table::<LiquidDef>().get(liquid)?;
            let beds = pictured_beds(content, liquid);
            let lit_as =
                laying(content, liquid).find_map(|area| content.table::<AreaDef>().get(area));
            let size = GroundSize {
                width: (PICTURED_SHORE.0 + PICTURED_REACH.0) as u32,
                height: (beds.len() as u32 * PICTURED_BED.0 as u32).max(MIN_SIDE),
            };
            let relief = Relief {
                lowest: Meters(-pictured_depth(def.clarity, PICTURED_REACH).0 - 1.0),
                highest: Meters(8.0),
                detail: 0,
                roughness: 0,
            };
            let clarity = def.clarity;
            let band = PICTURED_BED.0 as u32 * SAMPLES_PER_METER;
            let last = beds.len().saturating_sub(1) as u32;
            let mut ground = Ground {
                liquids: vec![liquid],
                heights: Heightfield::from_fn(size, relief, |column, _| {
                    let out = f64::from(column) / f64::from(SAMPLES_PER_METER) - PICTURED_SHORE.0;
                    if out < 0.0 {
                        Meters(-out * SHORE_RISE)
                    } else {
                        Meters(-pictured_depth(clarity, Meters(out)).0)
                    }
                }),
                paint: PaintMap::from_fn(size, |_, row| (row / band).min(last) as u8),
                liquid: LiquidSurface::from_fn(size, relief, |_, _| Meters(0.0)),
                ..Ground::flat(size, beds)
            };
            if let Some(area) = lit_as {
                ground.lit_as(content, area);
                ground.air = area.air;
            }
            (
                ground,
                group::flatten_kept(content, &[], stage(size), keep, &mut errors),
            )
        }
        Pictured::Terrain(terrain, air) => {
            let mut ground = Ground::flat(TERRAIN_STAGE, vec![terrain]);
            if let Some(area) =
                painting(content, terrain).find_map(|area| content.table::<AreaDef>().get(area))
            {
                ground.lit_as(content, area);
            }
            ground.air = match air {
                PicturedAir::Mild => None,
                PicturedAir::Freezing => ground.weather.snow.as_ref().map(|snow| Air {
                    warmth: Celsius(snow.below.0 - 1.0),
                    lapse: Celsius(0.0),
                }),
            };
            (
                ground,
                group::flatten_kept(content, &[], stage(TERRAIN_STAGE), keep, &mut errors),
            )
        }
        Pictured::Built(kind) => {
            let rises = SampleRise::under(content, kind);
            let relief = Relief {
                lowest: Meters(-4.0),
                highest: Meters(8.0),
                detail: 0,
                roughness: 0,
            };
            let ground = Ground {
                heights: Heightfield::from_fn(BUILT_STAGE, relief, |_, row| {
                    let south = f64::from(row) / f64::from(SAMPLES_PER_METER);
                    rises.at(south)
                }),
                paint: practice::tiled(BUILT_STAGE),
                liquid: LiquidSurface::dry(BUILT_STAGE, relief),
                ..Ground::flat(BUILT_STAGE, practice?.tiles.to_vec())
            };
            let sample = [scene::SceneNode::module(sample_of(content, kind))];
            let onto = stage(BUILT_STAGE);
            let flattening = group::flatten_kept(content, &sample, onto, keep, &mut errors);
            let laid = flattening.modules.iter().map(|placed| &placed.module);
            (ground.with_laid(content, laid, None, off), flattening)
        }
        Pictured::Prop(id) => {
            let ground = Ground {
                paint: practice::tiled(PRACTICE_SIZE),
                ..Ground::flat(PRACTICE_SIZE, practice?.tiles.to_vec())
            };
            let standing = Thing::of(id, PRACTICE_SIZE.bounds().center());
            let placed = standing.placed();
            let nodes = [scene::SceneNode::module(AreaModule::Thing(standing))];
            let onto = stage(PRACTICE_SIZE);
            let mut flattening = group::flatten_kept(content, &nodes, onto, keep, &mut errors);
            // What a prop is used for shows in play alone: its picture is of how it stands.
            for flattened in &mut flattening.modules {
                if let (LaidModule::Object(_), Some(placed)) = (&flattened.module, &placed) {
                    flattened.module = LaidModule::Prop(placed.clone());
                }
            }
            (ground, flattening)
        }
    };
    stood_on(content, ground, flattening, off)
}

/// The picture of `def` as an area of `content`, though it need not be one that loaded, drawing
/// the module nodes `kept`.
pub fn picture_of(content: &Content, def: &AreaDef, kept: Kept, off: &OffFrame) -> Option<Picture> {
    let keep: &dyn Fn(&[&str]) -> bool = match kept {
        Kept::All => &|_| true,
        Kept::Only(keep) => keep,
    };
    let terrains = def.terrains.in_order();
    let onto = def.flattened_onto(&terrains);
    let mut flattening = group::flatten_kept(content, &def.scene, onto, keep, &mut Vec::new());
    flattening.dress(content, || def.light.sun.map(|sun| sun.azimuth));
    let scene = SceneToStand::once(flattening.modules);
    let Stood { area, placed, .. } = stand_on_ground(content, def, scene, None, off)?;
    Some(Picture {
        area: Arc::new(area),
        placed,
    })
}

/// The picture of what is flattened, standing on `ground`.
pub(super) fn stood_on(
    content: &Content,
    ground: Ground,
    mut flattening: group::Flattening,
    off: &OffFrame,
) -> Option<Picture> {
    flattening.dress(content, || ground.light.sun.map(|sun| sun.azimuth));
    stand_from_ground(ground.heights.whole(off), &mut flattening.modules);
    let scene = SceneToStand::once(flattening.modules);
    let Stood { area, placed, .. } = stand(content, &ground, scene, None, off)?;
    Some(Picture {
        area: Arc::new(area),
        placed,
    })
}

/// A piece of what `kind` builds, in the middle of its stage: a wall round a corner, a floor out
/// over a slope, a way that bends up it, or a house of two storeys with its door in front.
fn sample_of(content: &Content, kind: BuiltKind) -> AreaModule {
    let points = |points: &[(f64, f64)]| -> Vec<Pos<Meters>> {
        points.iter().map(|&(x, y)| Pos::new(x, y)).collect()
    };
    match kind {
        BuiltKind::Wall(wall) => AreaModule::Wall(WallRun {
            name: None,
            wall,
            points: points(&[(9.0, 10.0), (15.0, 10.0), (15.0, 12.0)]),
            left_out: Vec::new(),
        }),
        BuiltKind::Floor(floor) => AreaModule::Floor(Floor {
            name: None,
            floor,
            outline: points(&[(9.0, 10.0), (15.0, 10.0), (15.0, 14.0), (9.0, 14.0)]),
            height: SAMPLE_RISE,
            storey: Storey::GROUND,
            left_out: Vec::new(),
        }),
        BuiltKind::Way(way) => AreaModule::Way(Way {
            name: None,
            way,
            points: match SampleRise::under(content, kind) {
                SampleRise::Face { run } => {
                    points(&[(12.0, SAMPLE_FACE_AT + run.0), (12.0, SAMPLE_FACE_AT)])
                }
                _ => points(&[(8.0, 17.0), (13.0, 15.0), (12.0, 6.0)]),
            },
            width: None,
            storeys: [Storey::GROUND; 2],
            left_out: Vec::new(),
        }),
        BuiltKind::Building(building) => {
            let upstairs = BuildingStorey::default();
            let ground = BuildingStorey {
                rooms: vec![vec![
                    Lattice(0, 0),
                    Lattice(12, 0),
                    Lattice(12, 10),
                    Lattice(0, 10),
                ]],
                openings: vec![BuildingOpening {
                    at: Lattice(6, 10),
                    prop: None,
                    up: Meters(0.0),
                    passes: None,
                    when: None,
                }],
                ..BuildingStorey::default()
            };
            AreaModule::Building(Building {
                name: None,
                building,
                at: Pos::new(9.0, 9.0),
                turn: Degrees(0.0),
                base: None,
                roof: None,
                roof_turns: 0,
                left_out: Vec::new(),
                storeys: vec![ground, upstairs],
            })
        }
    }
}
