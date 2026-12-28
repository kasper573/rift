use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::automatic::{AutomaticPiece, LaidAutomatic};
use super::carve::Carvings;
use super::kinds::KINDS;
use super::laid_scene::{AreaModules, ModuleKey};
use super::recheck::covered;
use super::shaped::Ground;
use super::standing::{Area, Areas, LiquidAfoot, SceneToStand, Stood};
use super::stood_things::{
    CutSource, Source, StoodHouse, StoodLight, StoodModule, StoodObject, StoodUpon, StoodWork,
    StoodWorks,
};
use super::{
    Flattened, LaidFog, LaidModule, PointLightDef, PropId, PropPlacement, SafeGround, SnapSurfaces,
    StrewClearing, automatic, laid, prop, scenery, storey, walk,
};
use crate::core::chunk::Chunk;
use crate::core::content::Content;
use crate::core::ground::{LaidGround, TILE_SIDE};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{GivenToParts, PartSet};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::spatial::SpatialIndex;
use crate::core::units::{MeterSize, Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::stand::Stands;
use crate::systems::build::{
    BuiltPiece, BuiltPieces, DoorLeaf, LaidFault, LaidOn, LaidProp, LaidWork,
};
use crate::systems::movement::Bodies;
use crate::systems::population::ThickPopulation;
use crate::systems::region::{RegionDef, Regions};
use crate::systems::spawner::Stocked;

/// Where each prop `stands` grow on `ground` stands that a skip of the ground's leaves out: the
/// one nearest it, among those `clearing` lets grow.
fn grown_left_out(ground: &Ground, stands: &Stands, clearing: &StrewClearing) -> Vec<Pos<Meters>> {
    let left_out = &ground.left_out;
    if left_out.is_empty() || stands.is_empty() {
        return Vec::new();
    }
    let laid = LaidGround {
        paint: &ground.paint,
        heights: &ground.heights,
        warmth: &ground.warmth,
        liquid: &ground.liquid,
        made: &ground.made_terrains,
    };
    let bounds = ground.size.meters().bounds();
    let reach = automatic::SKIP_REACH.0;
    let chunks: HashSet<scenery::expand::SceneryChunk> = left_out
        .iter()
        .flat_map(|&at| {
            let around = Rect::new(at, Size::zero()).inflate(reach, reach);
            scenery::expand::SceneryChunk::within(bounds, around).iter()
        })
        .collect();
    let grown: Vec<Pos<Meters>> = chunks
        .into_iter()
        .flat_map(|chunk| stands.props_in(laid, clearing, bounds, chunk))
        .map(|placed| placed.at)
        .collect();
    automatic::nearest_pieces(left_out, grown.iter().copied())
        .into_iter()
        .map(|index| grown[index])
        .collect()
}

pub(super) fn region_defs(modules: &[Flattened]) -> Vec<&RegionDef> {
    modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Region(region) => Some(region),
            _ => None,
        })
        .collect()
}

/// The area `scene` makes on `ground`: where it walks, flies, is safe and sounds, what stands and
/// shines on it, `was` its parts as it stood before.
pub(super) fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    scene: SceneToStand,
    (was, regions): (Option<&PartSet<AreaModules>>, Arc<Regions>),
    off: &OffFrame,
) -> Stood {
    let SceneToStand {
        modules,
        keys,
        edits,
    } = scene;
    let mut decks = laid::LaidDecks::of(content, ground, &modules, off);
    let (heights, liquid) = (ground.heights.whole(off), ground.liquid.whole(off));
    let on = LaidOn {
        content,
        heights,
        liquid,
        stood: &decks.stood,
        max_slope: ground.steepest_walk,
    };
    let (mut works, laid_automatic) = works_of(&on, &modules, &decks);
    let stood_works = works.iter_mut().map(|(index, work)| {
        let ground = covered(content, &modules[*index].module);
        let work = StoodWork {
            ground: ground.expect("what is laid lies somewhere"),
            props: std::mem::take(&mut work.props),
        };
        (keys[*index], work)
    });
    let kept = content.without_built::<Areas>();
    let given = GivenToParts::default()
        .with(Arc::new(StoodWorks(Arc::new(stood_works.collect()))))
        .with(Arc::new(StoodUpon {
            hashes: content.shared_built(),
            files: (ground.under.as_ref())
                .map_or(&ground.heights, |under| &under.files)
                .clone(),
            floored: ground.built_on().clone(),
            heights: ground.heights.clone(),
            liquid: ground.liquid.clone(),
            decks: decks.stood.clone(),
        }));
    let parts = PartSet::standing(&KINDS, was, edits, (&kept, given), off);
    let stands = parts.every::<StoodModule>();
    let faults = stands.iter().enumerate();
    let faults = faults.filter_map(|(index, (_, stood))| Some((index, stood.fault.clone()?)));
    let faults: Vec<(usize, LaidFault)> = faults.collect();
    let modules: Vec<Flattened> = (modules.into_iter().zip(stands))
        .map(|(laid, (_, stood))| Flattened {
            module: stood.module.stands.module.clone(),
            ..laid
        })
        .collect();
    let mut modules_by_chunk: HashMap<Chunk, Vec<u32>> = HashMap::new();
    let mut spawners: Vec<(u32, Stocked)> = Vec::new();
    let mut populations: Vec<ThickPopulation> = Vec::new();
    for (index, placed) in modules.iter().enumerate() {
        let anchor = match &placed.module {
            LaidModule::Object(object) => object.shape.center(),
            LaidModule::Resident(resident) => resident.at,
            LaidModule::Spawner(_) | LaidModule::Population(_) => {
                match (
                    Stocked::of(&placed.module, ground.size.bounds()),
                    &placed.module,
                ) {
                    (Some(stocked), _) => spawners.push((index as u32, stocked)),
                    (None, LaidModule::Population(lives)) => populations.push(ThickPopulation {
                        module: index as u32,
                        population: lives.population.clone(),
                        ground: lives.within.ground(ground.size.bounds()),
                    }),
                    _ => {}
                }
                continue;
            }
            _ => continue,
        };
        modules_by_chunk
            .entry(Chunk::at(anchor))
            .or_default()
            .push(index as u32);
    }
    let mut spawner_index = SpatialIndex::new(TILE_SIDE);
    spawner_index.refile(spawners.iter().map(|(_, stocked)| stocked.ground.bounds));
    let safe: Vec<SafeGround> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Safe(ground) => Some(ground.clone()),
            _ => None,
        })
        .collect();
    let fogs: Vec<LaidFog> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Fog(bank) => Some(bank.clone().laid()),
            _ => None,
        })
        .collect();
    let stood: Vec<PropPlacement> = (parts.every::<StoodObject>().into_iter())
        .map(|(_, object)| object.placed.clone())
        .collect();
    let stands = Stands::of(content, &ground.terrains);
    let ways = laid::LaidWays::of(content, &modules);
    let cleared: Vec<Vec<Pos<Meters>>> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Floor(floor) => floor.deck(content).map(|(deck, _)| deck.outline),
            _ => None,
        })
        .chain(ways.cleared(&on, &decks))
        .chain(decks.climbs.iter().map(|(_, laid)| laid.line.taken()))
        .collect();
    let mut strew_clearing = StrewClearing::of(
        content,
        modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Prop(prop) => Some(prop),
                _ => None,
            })
            .chain(&stood),
        modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Strewn(strewn) => Some(strewn.scatter.props.iter().copied()),
                _ => None,
            })
            .flatten()
            .chain(stands.kinds()),
        (heights, liquid),
        cleared,
    );
    strew_clearing.leave_out(grown_left_out(ground, &stands, &strew_clearing));
    let places: HashMap<ModuleKey, u32> = keys.iter().copied().zip(0..).collect();
    let sources = parts.every::<Source>();
    // Where the sources of each module start, by its place among the placed modules.
    let mut sources_from: HashMap<u32, u32> = HashMap::with_capacity(sources.len());
    let mut brought_by: Vec<u32> = Vec::with_capacity(sources.len());
    let mut door_leaves: HashMap<u32, DoorLeaf> = HashMap::default();
    for (nth, (key, source)) in (0u32..).zip(&sources) {
        let by = places[&key.node];
        sources_from.entry(by).or_insert(nth);
        brought_by.push(by);
        door_leaves.extend(source.door.clone().map(|door| (nth, door)));
    }
    let origin_of = |by: &u32| modules[*by as usize].origin.clone();
    let mut built: Vec<(u32, BuiltPiece)> = Vec::new();
    let mut laid_blocks: Vec<Vec<Pos<Meters>>> = Vec::new();
    let mut laid_faults = std::mem::take(&mut decks.faults);
    let mut over_ground = storey::StoreysLaid {
        footsteps: std::mem::take(&mut decks.floor_steps),
        ..Default::default()
    };
    // What a climb rises over is walked by nobody of the storey it rises from: a body is on
    // the rise only by going up or down the climb.
    for (_, climb) in &decks.climbs {
        match climb.line.foot.storey {
            Storey::GROUND => laid_blocks.push(climb.line.rise()),
            storey => over_ground.blocks.push((storey, climb.line.rise())),
        }
    }
    for floor in decks.stood.floors() {
        let wells = floor.wells.iter().cloned();
        over_ground
            .blocks
            .extend(wells.map(|well| (floor.storey, well)));
    }
    let mut works = works.into_iter().peekable();
    for (index, placed) in modules.iter().enumerate() {
        let work = works.next_if(|(of, _)| *of == index);
        if let Some((_, work)) = work {
            let source = sources_from[&(index as u32)];
            built.extend(work.pieces.into_iter().map(|piece| (source, piece)));
            match &placed.module {
                LaidModule::Floor(floor) if !floor.storey.is_ground() => over_ground
                    .blocks
                    .extend(work.blocks.into_iter().map(|block| (floor.storey, block))),
                _ => laid_blocks.extend(work.blocks),
            }
            laid_faults.extend(work.faults.into_iter().map(|fault| (index, fault)));
            if let LaidModule::Wall(run) = &placed.module {
                over_ground
                    .walls
                    .extend(storey::sight_walls(&on, run, &ways.gaps_in(&run.points)));
            }
        }
        let house = parts.brought::<StoodHouse>(keys[index]).first();
        if let (LaidModule::Building(building), Some(house)) = (&placed.module, house) {
            laid_blocks.extend(building.blocks(content, 0));
            for above in 1..building.storeys.len() {
                let blocks = building.blocks(content, above).into_iter();
                over_ground
                    .blocks
                    .extend(blocks.map(|block| (Storey(above as u8), block)));
            }
            let of = (index as u32, building);
            over_ground
                .buildings
                .push(storey::AreaBuilding::of(content, of, house.foot));
            over_ground
                .doors
                .extend(building.timed_doors(content, house.foot));
            let source = sources_from[&(index as u32)];
            built.extend(
                house
                    .stood
                    .pieces
                    .iter()
                    .map(|piece| (source, piece.clone())),
            );
        }
    }
    let mut shining = parts.every::<StoodLight>();
    shining.sort_by_key(|(_, light)| light.from);
    let lit_by: Vec<u32> = (shining.iter()).map(|(key, _)| places[&key.node]).collect();
    let lights: Vec<PointLightDef> = (shining.iter()).map(|(_, lit)| lit.light.clone()).collect();
    let sounding: Vec<PropPlacement> = (sources.iter())
        .filter_map(|(_, source)| source.placed())
        .chain(&stood)
        .filter(|placed| placed.prop.get(content).sound.is_some())
        .cloned()
        .collect();
    let carved = parts.every::<CutSource>();
    let carvings = Carvings::of(carved.iter().map(|(key, cut)| {
        let nth = sources_from[&places[&key.node]] + cut.nth as u32;
        let placed = sources[nth as usize].1.placed();
        (nth, placed.expect("a wall cut is a prop").prop, &cut.carved)
    }));
    let mut laid_block_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    laid_block_index.refile(
        laid_blocks
            .iter()
            .map(|outline| Rect::from_points(outline.iter().copied())),
    );
    let prop_housing: Arc<[Housed]> = sources.iter().map(|(_, source)| source.housed).collect();
    let prop_sources: Vec<LaidModule> = sources.iter().map(|(_, source)| source.module()).collect();
    let prop_origins: Vec<String> = brought_by.iter().map(origin_of).collect();
    let acts = |prop: PropId| {
        let def = prop.get(content);
        !def.effects.is_empty() || def.ripples.is_some()
    };
    let (acting, acting_origins): (Vec<PropPlacement>, Vec<String>) = prop_sources
        .iter()
        .zip(&prop_origins)
        .flat_map(|(module, origin)| {
            let acting = match module {
                LaidModule::Prop(prop) if acts(prop.prop) => vec![prop.clone()],
                LaidModule::Strewn(strewn)
                    if strewn.scatter.props.iter().any(|&prop| acts(prop)) =>
                {
                    strewn
                        .expand(&strew_clearing)
                        .filter(|placed| acts(placed.prop))
                        .collect()
                }
                _ => Vec::new(),
            };
            acting.into_iter().map(|placed| (placed, origin.clone()))
        })
        .unzip();
    let light_origins = lit_by.iter().map(origin_of).collect();
    let strewn_reach = prop_sources
        .iter()
        .filter_map(|module| match module {
            LaidModule::Strewn(strewn) => Some(&strewn.scatter),
            _ => None,
        })
        .flat_map(|mix| {
            mix.props.iter().filter_map(|prop| {
                let reach = prop.get(content).footprint.reach()?;
                Some(reach.0 * f64::from(mix.size.max))
            })
        })
        .fold(0.0, f64::max);
    let mut prop_kinds: Vec<PropId> = prop_sources
        .iter()
        .flat_map(|module| match module {
            LaidModule::Prop(prop) => vec![prop.prop],
            LaidModule::Strewn(strewn) => strewn.scatter.props.clone(),
            _ => Vec::new(),
        })
        .chain(stands.kinds())
        .collect();
    prop_kinds.sort_unstable();
    prop_kinds.dedup();
    let prop_sources: Arc<[LaidModule]> = prop_sources.into();
    let strew_clearing = Arc::new(strew_clearing);
    let sources_by_chunk = Arc::new(scenery::expand::SourcesByChunk::of(
        prop_sources.clone(),
        strew_clearing.clone(),
        ground.size.meters().bounds(),
    ));
    let snap_surfaces = parts.field::<SnapSurfaces>().clone();
    let area = Area {
        warps: Vec::new(),
        size: ground.size.meters(),
        max_slope: ground.steepest_walk,
        bodies,
        terrains: ground.terrains.clone(),
        liquids: ground.liquids.clone(),
        heights: ground.heights.clone(),
        under: ground.under.clone(),
        paint: ground.paint.clone(),
        made_terrains: ground.made_terrains.clone(),
        liquid: ground.liquid.clone(),
        liquid_map: ground.liquid_map.clone(),
        rain: ground.rain.clone(),
        warmth: ground.warmth.clone(),
        light: ground.light.clone(),
        weather: ground.weather.clone(),
        air: ground.air,
        safe,
        regions,
        fogs,
        soundscapes: modules
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Heard(heard) => Some(heard.clone()),
                _ => None,
            })
            .collect(),
        underfoot: walk::underfoot(content, &ground.terrains),
        wading: ground
            .liquids
            .iter()
            .map(|liquid| liquid.get(content).footstep)
            .collect(),
        afoot: ground
            .liquids
            .iter()
            .map(|liquid| LiquidAfoot::of(liquid.get(content)))
            .collect(),
        deck_rails: decks.deck_steps.iter().map(|_| OnceLock::new()).collect(),
        deck_steps: decks.deck_steps,
        storeys: {
            let climbs: Vec<_> = decks.climbs.into_iter().map(|(_, climb)| climb).collect();
            storey::Storeys::of(&decks.stood, &climbs, over_ground)
        },
        stood_on: decks.stood,
        laid_block_index,
        laid_blocks,
        laid_faults,
        liquids_act: ground.liquids.iter().any(|liquid| {
            let liquid = liquid.get(content);
            !liquid.gives.is_empty() || liquid.flow.is_some_and(|flow| flow.carries > 0.0)
        }),
        carvings: Arc::new(carvings),
        strewn_reach: Meters(strewn_reach),
        stood,
        stands,
        grown_lately: Arc::default(),
        strew_clearing,
        snap_surfaces,
        prop_kinds: prop_kinds.into(),
        prop_sources,
        prop_housing,
        sources_by_chunk,
        built: Arc::new(BuiltPieces::of(ground.size.meters().bounds(), built)),
        counted: None,
        prop_origins,
        prop_brought_by: brought_by,
        lights,
        lit_by,
        light_origins,
        automatic: laid_automatic,
        sounding,
        door_leaves: Arc::new(door_leaves),
        acting,
        acting_origins,
        fields: walk::WalkFields::empty(walk::draughts(content, &modules)),
        // A game whose settings didn't load is only told what is wrong with it.
        walk_cap: content
            .try_built::<GameSettings>()
            .map_or(TILE_SIDE, |settings| settings.walk_distance_cap),
        modules_by_chunk,
        spawners,
        spawner_index,
        populations,
        parts,
    };
    Stood {
        area,
        placed: modules,
        faults,
    }
}

/// What the works of a scene lay, each with its module's place among the scene's modules.
type Works = Vec<(usize, LaidWork)>;

/// What every one of `modules` that lays something by itself lays on the ground of `on`, without the
/// pieces it says to leave out, and each piece it worked out, with its module's place.
fn works_of(
    on: &LaidOn,
    modules: &[Flattened],
    decks: &laid::LaidDecks,
) -> (Works, Vec<(u32, LaidAutomatic)>) {
    let ways = laid::LaidWays::of(on.content, modules);
    let nth_ways: Vec<usize> = modules
        .iter()
        .scan(0, |ways, placed| {
            let nth = *ways;
            *ways += usize::from(matches!(placed.module, LaidModule::Way(_)));
            Some(nth)
        })
        .collect();
    // Laid side by side, as each reads the ground it lies on and works out what of it nothing
    // read before.
    let laid = modules.par_iter().enumerate();
    let mut works: Works = laid
        .filter_map(|(index, placed)| {
            let of = (&ways, decks, nth_ways[index]);
            Some((index, laid::lay(on, (index, &placed.module), of)?))
        })
        .collect();
    let mut automatic = Vec::new();
    for (index, work) in &mut works {
        let props = std::mem::take(&mut work.props);
        let (worked_out, mut props): (Vec<LaidProp>, Vec<LaidProp>) =
            props.into_iter().partition(|laid| laid.worked_out);
        let worked_out = automatic::left_out(
            modules[*index].module.left_out(),
            AutomaticPiece::Prop,
            worked_out,
            |laid| laid.placed.at,
        );
        let of_props = (worked_out.iter()).map(|laid| LaidAutomatic::prop(laid.placed.clone()));
        let by = *index as u32;
        automatic.extend(
            of_props
                .chain(work.automatic.drain(..))
                .map(|laid| (by, laid)),
        );
        props.extend(worked_out);
        work.props = props;
    }
    (works, automatic)
}
