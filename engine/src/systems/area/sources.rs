use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::automatic::{AutomaticPiece, LaidAutomatic};
use super::carve::Carvings;
use super::prop::PropLight;
use super::shaped::Ground;
use super::standing::{Area, LiquidAfoot, objects};
use super::{
    Flattened, LaidFog, LaidModule, PointLightDef, PropId, PropPlacement, PropStance, SafeGround,
    SnapSurfaces, StrewClearing, automatic, laid, prop, reads, scenery, storey, walk,
};
use crate::core::carve::Opening;
use crate::core::chunk::Chunk;
use crate::core::content::Content;
use crate::core::ground::{LaidGround, TILE_SIDE};
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::spatial::SpatialIndex;
use crate::core::units::{MeterSize, Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::stand::Stands;
use crate::systems::build::{BuiltPiece, BuiltPieces, DoorLeaf, LaidOn, LaidProp, LaidWork};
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

/// The area a ground and its flattened modules make: where it walks, flies, is safe and sounds,
/// what stands and shines on it. With it, the problems of too much standing or shining there.
pub(super) fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    modules: &[Flattened],
    (mut decks, regions): (laid::LaidDecks, Arc<Regions>),
    off: &OffFrame,
) -> Area {
    let (heights, liquid) = (ground.heights.whole(off), ground.liquid.whole(off));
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
    let stood: Vec<PropPlacement> = objects(modules)
        .filter_map(|(_, object)| object.standing())
        .collect();
    let stands = Stands::of(content, &ground.terrains);
    let on = LaidOn {
        content,
        heights,
        liquid,
        stood: &decks.stood,
        max_slope: ground.steepest_walk,
    };
    let ways = laid::LaidWays::of(content, modules);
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
    let mut prop_sources: Vec<LaidModule> = Vec::new();
    let mut prop_origins: Vec<String> = Vec::new();
    // The module that brings each prop source, by its place among the placed modules.
    let mut brought_by: Vec<u32> = Vec::new();
    let mut lights: Vec<PointLightDef> = Vec::new();
    let mut lit_by: Vec<u32> = Vec::new();
    let mut built: Vec<(u32, BuiltPiece)> = Vec::new();
    // The storey of its building each prop set in a wall is of, by its place among the sources.
    let mut set_in_walls: HashMap<usize, Housed> = HashMap::default();
    let mut door_leaves: HashMap<u32, DoorLeaf> = HashMap::default();
    let mut laid_blocks: Vec<Vec<Pos<Meters>>> = Vec::new();
    let mut laid_faults = std::mem::take(&mut decks.faults);
    let mut laid_automatic: Vec<(u32, LaidAutomatic)> = Vec::new();
    // The props cut to fit where they are laid, each by its place among the prop sources.
    let mut cut_to_fit: Vec<(u32, PropId, Opening)> = Vec::new();
    let mut groundless: HashSet<u32> = HashSet::new();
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
    let works: Vec<Option<LaidWork>> = modules
        .par_iter()
        .enumerate()
        .map(|(index, placed)| {
            laid::lay(
                &on,
                (index, &placed.module),
                (&ways, &decks, nth_ways[index]),
            )
        })
        .collect();
    for ((index, placed), work) in modules.iter().enumerate().zip(works) {
        if let Some(mut work) = work {
            let (worked_out, mut props): (Vec<LaidProp>, Vec<LaidProp>) =
                work.props.into_iter().partition(|laid| laid.worked_out);
            let worked_out = automatic::left_out(
                placed.module.left_out(),
                AutomaticPiece::Prop,
                worked_out,
                |laid| laid.placed.at,
            );
            let laid_by = index as u32;
            laid_automatic.extend(
                (worked_out.iter())
                    .map(|laid| (laid_by, LaidAutomatic::prop(laid.placed.clone())))
                    .chain(work.automatic.drain(..).map(|laid| (laid_by, laid))),
            );
            props.extend(worked_out);
            work.props = props;
            let source = prop_sources.len() as u32;
            prop_sources.push(placed.module.clone());
            prop_origins.push(placed.origin.clone());
            brought_by.push(index as u32);
            built.extend(work.pieces.into_iter().map(|piece| (source, piece)));
            for laid in work.props {
                if let Some(cut) = laid.cut {
                    cut_to_fit.push((prop_sources.len() as u32, laid.placed.prop, cut));
                }
                if !laid.takes_ground {
                    groundless.insert(prop_sources.len() as u32);
                }
                prop_sources.push(LaidModule::Prop(laid.placed));
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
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
        match &placed.module {
            LaidModule::Prop(_) | LaidModule::Strewn(_) => {
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
            }
            LaidModule::Building(building) => {
                let source = prop_sources.len() as u32;
                prop_sources.push(placed.module.clone());
                prop_origins.push(placed.origin.clone());
                brought_by.push(index as u32);
                let foot = building.foot(ground.built_on().whole(off));
                let nth = over_ground.buildings.len() as u32;
                let stood = building.stand(content, foot, nth, |at| Meters(on.under(at)));
                laid_blocks.extend(building.blocks(content, 0));
                for above in 1..building.storeys.len() {
                    let blocks = building.blocks(content, above).into_iter();
                    over_ground
                        .blocks
                        .extend(blocks.map(|block| (Storey(above as u8), block)));
                }
                over_ground.buildings.push(storey::AreaBuilding::of(
                    content,
                    (index as u32, building),
                    foot,
                ));
                over_ground
                    .doors
                    .extend(building.timed_doors(content, foot));
                built.extend(stood.pieces.into_iter().map(|piece| (source, piece)));
                for opening in stood.openings {
                    if opening.passes.bodies() || opening.passes.bodies_when().is_some() {
                        door_leaves.insert(
                            prop_sources.len() as u32,
                            DoorLeaf {
                                storey: Storey(opening.housed.storey()),
                                when: opening.passes.bodies_when().cloned(),
                            },
                        );
                    }
                    set_in_walls.insert(prop_sources.len(), opening.housed);
                    prop_sources.push(LaidModule::Prop(opening.placed));
                    prop_origins.push(placed.origin.clone());
                    brought_by.push(index as u32);
                }
                for (housed, length) in stood.lengths {
                    set_in_walls.insert(prop_sources.len(), housed);
                    prop_sources.push(LaidModule::Prop(length));
                    prop_origins.push(placed.origin.clone());
                    brought_by.push(index as u32);
                }
            }
            LaidModule::Light(light) => {
                lights.push(light.clone());
                lit_by.push(index as u32);
            }
            _ => {}
        }
    }
    let mut sounding: Vec<PropPlacement> = Vec::new();
    let mut carry = |placed: &PropPlacement, light: Option<&PropLight>, by: u32| {
        let kind = placed.prop.get(content);
        if let Some(light) = light {
            let over = match kind.stands {
                PropStance::Afloat => liquid.depth_at(heights, placed.at),
                PropStance::Ground | PropStance::Snap => decks
                    .stood
                    .deck_at(placed.at)
                    .map_or(Meters(0.0), |(_, deck)| {
                        deck.height_at(placed.at) - heights.height_at(placed.at)
                    }),
            };
            lights.push(light.carried(placed, Meters(over.0 + placed.rise.0)));
            lit_by.push(by);
        }
        if kind.sound.is_some() {
            sounding.push(placed.clone());
        }
    };
    for (module, &by) in prop_sources.iter().zip(&brought_by) {
        let LaidModule::Prop(placed) = module else {
            continue;
        };
        let brought = &modules[by as usize];
        let light = match &brought.module {
            LaidModule::Prop(_) => brought.light.as_ref(),
            _ => placed.prop.get(content).light.as_ref(),
        };
        carry(placed, light, by);
    }
    // One there only for some shines and sounds for them alone, where their client shows it.
    for (index, object) in objects(modules) {
        if let Some(placed) = object.standing() {
            carry(&placed, modules[index as usize].light.as_ref(), index);
        }
    }
    let sourced_props: Vec<(u32, &PropPlacement)> = prop_sources
        .iter()
        .enumerate()
        .filter_map(|(source, module)| match module {
            LaidModule::Prop(prop) => Some((source as u32, prop)),
            _ => None,
        })
        .collect();
    let snap_surfaces = SnapSurfaces::of(
        content,
        sourced_props
            .iter()
            .map(|(_, placed)| *placed)
            .chain(&stood),
        decks.stood.clone(),
    );
    let mut carvings = Carvings::of(content, sourced_props.iter().copied(), |placed| {
        snap_surfaces.stand((heights, liquid), placed).foot
    });
    for (source, prop, cut) in cut_to_fit {
        carvings.cut(source, prop, cut);
    }
    let footprints = walk::footprints(
        content,
        sourced_props
            .iter()
            .filter(|(source, _)| !groundless.contains(source))
            .map(|(source, placed)| (Some(*source), *placed))
            .chain(stood.iter().map(|placed| (None, placed))),
        &carvings,
    );
    let mut footprint_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    footprint_index.refile(
        footprints
            .iter()
            .map(|obstacle| Rect::from_points(obstacle.outline.iter().copied())),
    );
    let mut laid_block_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    laid_block_index.refile(
        laid_blocks
            .iter()
            .map(|outline| Rect::from_points(outline.iter().copied())),
    );
    let prop_housing: Arc<[Housed]> = prop_sources
        .iter()
        .enumerate()
        .map(
            |(source, module)| match (set_in_walls.get(&source), module) {
                (Some(housed), _) => *housed,
                (None, LaidModule::Prop(placed)) => {
                    reads::housing(&decks.stood, heights, (placed.at, placed.rise))
                }
                (None, _) => Housed::NOWHERE,
            },
        )
        .collect();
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
    let light_origins = (lit_by.iter())
        .map(|by| modules[*by as usize].origin.clone())
        .collect();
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
    Area {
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
        footprints,
        footprint_index,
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
        fields: walk::WalkFields::empty(walk::draughts(content, modules)),
        // A game whose settings didn't load is only told what is wrong with it.
        walk_cap: content
            .try_built::<GameSettings>()
            .map_or(TILE_SIDE, |settings| settings.walk_distance_cap),
        modules_by_chunk,
        spawners,
        spawner_index,
        populations,
    }
}
