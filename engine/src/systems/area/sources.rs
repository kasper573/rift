use std::sync::{Arc, Mutex};

use super::broken::JudgedArea;
use super::grounds::AreaGiven;
use super::group::PlacedModules;
use super::kinds::KINDS;
use super::laid_scene::AreaModules;
use super::played::GroundStands;
use super::regions::StoodRegions;
use super::shaped::read_side_by_side;
use super::standing::{Area, Areas, SceneToStand, StoodFrom};
use super::stood_things::StoodModule;
use super::{PlacedModule, laid};
use crate::core::content::Content;
use crate::core::parts::{PartSet, PartsChange};
use crate::core::work::OffFrame;
use crate::systems::movement::Bodies;

/// The area `scene` makes on the ground it `shapes`: where it walks, flies, is safe and sounds, what
/// stands and shines on it, `was` its parts as it stood before, held to its rules where it is `judged`.
pub(super) fn build_area(
    content: &Content,
    shapes: GroundStands,
    bodies: Bodies,
    scene: SceneToStand,
    (was, judged): (Option<&PartSet<AreaModules>>, Option<JudgedArea>),
    off: &OffFrame,
) -> Area {
    let SceneToStand {
        modules,
        edits,
        from,
        ..
    } = scene;
    let ground = shapes.played();
    // What is said under the modules that came is worked out side by side before they read it.
    let lies = laid::places(edits.stand.iter().map(|(_, _, laid)| &laid.module));
    read_side_by_side(&[
        &|| ground.heights.read_said_at(lies.iter().copied()),
        &|| ground.liquid.read_said_at(lies.iter().copied()),
        &|| ground.liquid_map.read_said_at(lies.iter().copied()),
    ]);
    let kept = content.without_built::<Areas>();
    let stands_as = match judged {
        Some(_) => PartSet::judged,
        None => PartSet::standing,
    };
    let given = Arc::new(AreaGiven {
        ground: ground.clone(),
        shapes: shapes.clone(),
        hashes: content.shared_built(),
        bodies,
        judged,
    });
    let parts = stands_as(&KINDS, was, edits, (&kept, given), off);
    let stands = |placed: PlacedModule| {
        let stood = parts.brought::<StoodModule>(placed.key).first();
        PlacedModule {
            laid: (stood.expect("every module stands").module).clone(),
            ..placed
        }
    };
    let (placed, put) = match from {
        Some(StoodFrom { laid, was, area }) => {
            let (mut placed, mut put) = laid.in_place_of(was, &area.placed, stands);
            let change = PartsChange::between(Some(&area.parts), &parts);
            for (key, stood) in change.came::<StoodModule>() {
                let place = laid.index_of(key.node).expect("a module that stands");
                if !Arc::ptr_eq(&placed[place].laid, &stood.module) {
                    placed.modules[place].laid = stood.module.clone();
                    put += 1;
                }
            }
            (placed, put)
        }
        None => {
            let put = modules.len();
            let PlacedModules { modules, paths } = modules;
            let modules = modules.into_iter().map(stands).collect();
            (PlacedModules { modules, paths }, put)
        }
    };
    Area {
        size: ground.size.meters(),
        max_slope: ground.steepest_walk,
        bodies,
        terrains: ground.terrains.clone(),
        liquids: ground.liquids.clone(),
        heights: ground.heights.clone(),
        paint: ground.paint.clone(),
        made_terrains: ground.made_terrains.clone(),
        liquid: ground.liquid.clone(),
        liquid_map: ground.liquid_map.clone(),
        rain: ground.rain.clone(),
        warmth: ground.warmth.clone(),
        light: ground.light.clone(),
        weather: ground.weather.clone(),
        air: ground.air,
        regions: parts.field::<StoodRegions>().tree().clone(),
        underfoot: (ground.terrains.iter())
            .map(|terrain| terrain.get(content).footstep)
            .collect(),
        wading: ground
            .liquids
            .iter()
            .map(|liquid| liquid.get(content).footstep)
            .collect(),
        liquids_act: ground.liquids.iter().any(|liquid| {
            let liquid = liquid.get(content);
            !liquid.gives.is_empty() || liquid.flow.is_some_and(|flow| flow.carries > 0.0)
        }),
        placed,
        put,
        grown_missed: Mutex::default(),
        walks_missed: Mutex::default(),
        shapes,
        parts,
    }
}
