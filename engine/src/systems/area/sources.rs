use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;

use super::automatic::{AutomaticPiece, LaidAutomatic};
use super::grown::GrownUpon;
use super::kinds::KINDS;
use super::laid_scene::AreaModules;
use super::recheck::covered;
use super::shaped::Ground;
use super::standing::{Area, Areas, LiquidAfoot, SceneToStand, Stood};
use super::stood_things::{StoodHouse, StoodModule, StoodUpon, StoodWork, StoodWorks};
use super::{Flattened, LaidModule, automatic, laid, prop, storey, walk};
use crate::core::content::Content;
use crate::core::ground::TILE_SIDE;
use crate::core::math::{Pos, Rect};
use crate::core::parts::{GivenToParts, PartSet};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::build::{LaidFault, LaidOn, LaidProp, LaidWork};
use crate::systems::movement::Bodies;
use crate::systems::region::{RegionDef, Regions};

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
    let ways = laid::LaidWays::of(content, &modules);
    let (mut works, laid_automatic) = works_of(&on, &modules, (&ways, &decks));
    let of_ways = modules.iter().enumerate();
    let of_ways = of_ways.filter(|(_, placed)| matches!(placed.module, LaidModule::Way(_)));
    let mut cleared: HashMap<usize, Vec<Vec<Pos<Meters>>>> = (of_ways.map(|(index, _)| index))
        .zip(ways.cleared(&on, &decks))
        .collect();
    for (index, laid) in &decks.climbs {
        cleared.entry(*index).or_default().push(laid.line.taken());
    }
    let mut stood_works: HashMap<usize, StoodWork> = HashMap::new();
    let ground_of = |index: usize| {
        let ground = covered(content, &modules[index].module);
        ground.expect("what is laid lies somewhere")
    };
    for (index, work) in &mut works {
        let work = StoodWork {
            ground: ground_of(*index),
            props: std::mem::take(&mut work.props),
            pieces: std::mem::take(&mut work.pieces),
            cleared: cleared.remove(index).unwrap_or_default(),
        };
        stood_works.insert(*index, work);
    }
    // A building lays nothing by itself, and clears the ground its flights take.
    stood_works.extend(cleared.into_iter().map(|(index, cleared)| {
        let work = StoodWork {
            ground: ground_of(index),
            props: Vec::new(),
            pieces: Vec::new(),
            cleared,
        };
        (index, work)
    }));
    let stood_works = stood_works
        .into_iter()
        .map(|(index, work)| (keys[index], work));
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
        }))
        .with(Arc::new(GrownUpon {
            hashes: content.shared_built(),
            size: ground.size.meters(),
            terrains: ground.terrains.clone(),
            paint: ground.paint.clone(),
            heights: ground.heights.clone(),
            liquid: ground.liquid.clone(),
            warmth: ground.warmth.clone(),
            made: ground.made_terrains.clone(),
            skips: ground.left_out.clone(),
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
    let ways = laid::LaidWays::of(content, &modules);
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
        }
    }
    let mut laid_block_index = SpatialIndex::new(prop::FOOTPRINT_CELL);
    laid_block_index.refile(
        laid_blocks
            .iter()
            .map(|outline| Rect::from_points(outline.iter().copied())),
    );
    let area = Area {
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
        regions,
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
        automatic: laid_automatic,
        fields: walk::WalkFields::empty(walk::draughts(content, &modules)),
        // A game whose settings didn't load is only told what is wrong with it.
        walk_cap: content
            .try_built::<GameSettings>()
            .map_or(TILE_SIDE, |settings| settings.walk_distance_cap),
        modules: keys,
        origins: modules.iter().map(|placed| placed.origin.clone()).collect(),
        grown_missed: Mutex::default(),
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
    (ways, decks): (&laid::LaidWays, &laid::LaidDecks),
) -> (Works, Vec<(u32, LaidAutomatic)>) {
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
            let of = (ways, decks, nth_ways[index]);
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
