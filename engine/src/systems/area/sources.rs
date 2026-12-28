use std::sync::{Arc, Mutex};

use super::broken::JudgedArea;
use super::grounds::GroundGiven;
use super::kinds::KINDS;
use super::laid_scene::AreaModules;
use super::regions::StoodRegions;
use super::shaped::{Ground, read_side_by_side};
use super::standing::{Area, Areas, LiquidAfoot, SceneToStand, Stood};
use super::stood_things::StoodModule;
use super::{Flattened, laid, walk};
use crate::core::content::Content;
use crate::core::ground::TILE_SIDE;
use crate::core::parts::{GivenToParts, PartSet};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::build::LaidFault;
use crate::systems::movement::Bodies;

/// The area `scene` makes on `ground`: where it walks, flies, is safe and sounds, what stands and
/// shines on it, `was` its parts as it stood before, and what breaks its rules where it is `judged`.
pub(super) fn build_area(
    content: &Content,
    ground: &Ground,
    bodies: Bodies,
    scene: SceneToStand,
    (was, judged): (Option<&PartSet<AreaModules>>, Option<JudgedArea>),
    off: &OffFrame,
) -> Stood {
    let SceneToStand {
        modules,
        keys,
        edits,
    } = scene;
    // What is said under the modules laid is worked out side by side before they read it.
    let lies = laid::places(modules.iter().map(|placed| &placed.module));
    read_side_by_side(&[
        &|| ground.heights.read_said_at(lies.iter().copied()),
        &|| ground.liquid.read_said_at(lies.iter().copied()),
        &|| ground.liquid_map.read_said_at(lies.iter().copied()),
    ]);
    let kept = content.without_built::<Areas>();
    let given = GivenToParts::default().with(Arc::new(GroundGiven {
        ground: ground.clone(),
        hashes: content.shared_built(),
        bodies,
    }));
    let parts = match judged {
        Some(judged) => {
            let handed = (&kept, given.with(Arc::new(judged)));
            PartSet::judged(&KINDS, was, edits, handed, off)
        }
        None => PartSet::standing(&KINDS, was, edits, (&kept, given), off),
    };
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
        regions: parts.field::<StoodRegions>().regions.clone(),
        underfoot: (ground.terrains.iter())
            .map(|terrain| terrain.get(content).footstep)
            .collect(),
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
        liquids_act: ground.liquids.iter().any(|liquid| {
            let liquid = liquid.get(content);
            !liquid.gives.is_empty() || liquid.flow.is_some_and(|flow| flow.carries > 0.0)
        }),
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
