use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::area_def::{AreaDef, check_used};
use super::budget::check_budgets;
use super::checks::{
    check_bounds, check_footing, check_laid, check_liquids, check_lived, check_placed, check_seams,
    check_terrains, module_pointer,
};
use super::group::{FlattenAt, FlattenError, SceneOf};
use super::laid_scene::LaidScene;
use super::recheck::{AreasRechecked, Rechecked};
use super::scene::scene_file;
use super::shaped::AreaBefore;
use super::skies::{check_modules, check_skies, follow_scenes, follow_things};
use super::sources::region_defs;
use super::standing::{
    AreaStanding, Areas, SceneToStand, StandingArea, Stood, loaded, placed, stand_from_ground,
    stand_in_regions, standing,
};
use super::{AreaId, Flattened, GroupDef, GroupId, LaidModule, group, said};
use crate::core::content::{Content, ContentProblem, Loading, RowCheck, fields_file};
use crate::core::ground::{TILE_SIDE, TileAt};
use crate::core::math::Pos;
use crate::core::script::Bind;
use crate::core::work::{OffFrame, wait_for};
use crate::systems::area::sky::SkyTable;
use crate::systems::npc::NpcDef;
use crate::systems::region;
use crate::systems::region::{RegionDef, RegionFault, Regions};

pub(super) fn flatten_all(loading: &mut Loading) {
    wait_for(|off| flatten_all_off(loading, off));
}

fn flatten_all_off(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let unstood = content.without_built::<Areas>();
    let mut areas: Vec<Arc<AreaStanding>> = content.table::<AreaDef>().by_id(|_| Arc::default());
    // What is wrong in a group's file is told there once, however many copies there are of it.
    let mut told: BTreeSet<(String, String)> = BTreeSet::new();
    let mut tell = |loading: &mut Loading, (file, pointer): (String, String), problem| {
        if told.insert((file.clone(), pointer.clone())) {
            loading.json_error(&file, &pointer, problem);
        }
    };
    let mut loaded: BTreeSet<GroupId> = BTreeSet::new();
    for (id, _) in loading.rows::<GroupDef>(&content) {
        if loading.lays_unruly::<GroupDef, NpcDef>(&content, id) {
            continue;
        }
        let mut errors = Vec::new();
        let flattening = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut errors);
        if errors.is_empty() {
            loaded.insert(id);
        }
        for error in errors.into_iter().chain(flattening.refused) {
            tell(
                loading,
                error.at.site(&content, SceneOf::Group(id)),
                error.problem,
            );
        }
    }
    for (id, def) in loading.rows::<AreaDef>(&content) {
        if loading.lays_unruly::<AreaDef, NpcDef>(&content, id) {
            loading.fail(id);
            continue;
        }
        let was = loading.earlier().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(id.path(&content))?;
            standing(earlier, was)?.laid.as_deref()
        });
        let scene = LaidScene::of(&unstood, def, was, off);
        let (mut errors, refused) = scene.faults();
        let mut parts: HashMap<Option<TileAt>, usize> = HashMap::new();
        for placed in &scene.modules {
            let tile = placed.module.anchor().map(|at| def.size.tile_at(at));
            *parts.entry(tile).or_insert(0) += 1;
        }
        if let Some(most) = parts
            .values()
            .copied()
            .max()
            .filter(|&most| most > group::MAX_AREA_PARTS)
        {
            errors.push(FlattenError {
                at: FlattenAt::Scene(String::new()),
                problem: ContentProblem::new(
                    "too many parts",
                    format!("{most} modules after flattening on one tile of ground"),
                    format!(
                        "at most {} a {} m tile of ground, and as many bound to no stretch of it",
                        group::MAX_AREA_PARTS,
                        TILE_SIDE.0
                    ),
                ),
            });
        }
        let lays_a_failed_group = scene.groups().any(|group| !loaded.contains(&group));
        if !errors.is_empty() || lays_a_failed_group {
            loading.fail(id);
        }
        for error in errors.into_iter().chain(refused) {
            tell(
                loading,
                error.at.site(&content, SceneOf::Area(id)),
                error.problem,
            );
        }
        areas[id.index()] = Arc::new(AreaStanding {
            laid: Some(Arc::new(scene)),
            stood: None,
        });
    }
    loading.built(Areas(areas));
}

/// Compiles what the scenes of the areas do, beside what `bind` holds of all else.
pub(super) fn bind_scripts(loading: &mut Loading, content: &Content, bind: &mut Bind) {
    wait_for(|off| said::bind(loading, content, bind, off));
}

/// Lays the scene of every area that may differ as it is to stand, the others standing as they do.
pub(super) fn stand_again(loading: &mut Loading) {
    wait_for(|off| lay_again(loading, off));
}

fn lay_again(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let unstood = content.without_built::<Areas>();
    let differing: HashSet<AreaId> = loading
        .rows_past::<AreaDef, NpcDef>(&content)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let stood = &content.built::<Areas>().0;
    let areas = content.table::<AreaDef>();
    let rows: Vec<(AreaId, &AreaDef)> = areas.iter().collect();
    let laid_anew = |(id, def): (AreaId, &AreaDef)| {
        let last = stood.get(id.index());
        if last.is_some() && !differing.contains(&id) {
            return None;
        }
        let laid = AreaStanding::after(last.map(Arc::as_ref), (&unstood, def), off);
        Some((id, Arc::new(laid)))
    };
    let laid: HashMap<AreaId, Arc<AreaStanding>> =
        rows.into_par_iter().filter_map(laid_anew).collect();
    let standing = areas.by_id(|id| laid.get(&id).unwrap_or_else(|| &stood[id.index()]).clone());
    loading.built(Areas(standing));
}

pub(super) fn build_all(loading: &mut Loading) {
    wait_for(|off| build_all_off(loading, off));
}

fn build_all_off(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let earlier = loading.earlier().cloned();
    // An area that can't be built still places what its scene lays, which the rules about what
    // an area holds judge it by.
    let mut areas: Vec<Arc<AreaStanding>> = content.built::<Areas>().0.clone();
    let mut rechecked: Vec<Rechecked> = areas.iter().map(|_| Rechecked::Whole).collect();
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    let mut sky = SkyTable::default();
    follow_scenes(loading, &content, &mut sky);
    for (id, def) in loading.rows::<AreaDef>(&content) {
        let path = id.path(&content);
        let Some(laid) = areas[id.index()].laid.clone() else {
            continue;
        };
        let last = earlier.as_ref().and_then(|earlier| {
            let was = standing(earlier, earlier.by_path::<AreaDef>(path)?)?;
            was.stood.as_deref()
        });
        let before = last.and_then(|last| AreaBefore::of(path, last));
        let mut scene = SceneToStand::of(&laid, before.as_ref().and(last));
        stand_from_ground(def.heights.whole(off), &mut scene.modules);
        let modules = &scene.modules;
        let found = check_modules(&content, SceneOf::Area(id), modules);
        for (file, error) in found {
            if reported.insert((file.clone(), error.pointer.clone())) {
                loading.json_error(&file, &error.pointer, error.problem);
            }
        }
        let defs = region_defs(modules);
        let regions = match regions_passed_earlier(loading, &content, id, &defs) {
            Some(regions) => regions,
            None => {
                let (regions, faults) = Regions::of(&defs);
                report_region_faults(&content, id, modules, faults, loading);
                Arc::new(regions)
            }
        };
        let lies = modules.iter().map(|placed| &placed.module);
        let ground = def.ground(&content, lies, before.as_ref(), off);
        let mut check = RowCheck::default();
        check_bounds(&content, ground.size, modules, &mut check);
        let stood = stand_in_regions(&content, &ground, scene, regions, before.as_ref(), off);
        let Some(Stood {
            mut area,
            placed: modules,
            faults,
        }) = stood
        else {
            continue;
        };
        for (index, fault) in faults {
            check.error(
                module_pointer(&modules[index], fault.field),
                fault.rule,
                fault.found,
                fault.expected,
            );
        }
        check_placed(&content, id, &modules, &mut check);
        check_laid(&ground, &area, &modules, &mut check);
        let again = Rechecked::of(loading, &content, id, def, &modules);
        if !matches!(again, Rechecked::Nothing) {
            let earlier = (&again, before.as_ref());
            let counted = check_budgets(&content, (id, &area), &modules, earlier, &mut check);
            counted.keep(&content, id);
            area.counted = Some(Arc::new(counted));
        }
        let tiles = again.clone().of_tiles(loading, &content, id, def);
        if tiles.anything() {
            check_terrains(&content, id, def, &tiles, loading);
            check_liquids(&content, id, def, &tiles, loading);
            check_seams(&content, id, def, &tiles, loading);
        }
        if again.anything() {
            check_footing(&content, id, &area, &modules, &again, &mut check);
            check_lived(&content, area.whole(off), &modules, &again, &mut check);
            check_used(&content, area.whole(off), &modules, &again, &mut check);
        }
        rechecked[id.index()] = again;
        let scene = scene_file(id.path(&content));
        for error in check.into_errors() {
            loading.json_error(&scene, &error.pointer, error.problem);
        }
        areas[id.index()] = Arc::new(AreaStanding::of(StandingArea {
            laid,
            placed: modules,
            area: Some(Arc::new(area)),
        }));
    }
    for (id, _) in loading.rows::<GroupDef>(&content) {
        let alone = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut Vec::new());
        let made = check_modules(&content, SceneOf::Group(id), &alone.modules);
        let followed = check_skies(&content, SceneOf::Group(id), &alone.modules, &mut sky);
        for (file, error) in made.into_iter().chain(followed) {
            if reported.insert((file.clone(), error.pointer.clone())) {
                loading.json_error(&file, &error.pointer, error.problem);
            }
        }
    }
    follow_things(loading, &content, &mut sky);
    for area in &mut areas {
        if let Some(laid) = area.behind() {
            *area = Arc::new(AreaStanding::of(StandingArea {
                laid: laid.clone(),
                placed: laid.modules.clone(),
                area: None,
            }));
        }
    }
    loading.built(Areas(areas));
    loading.found(AreasRechecked(rechecked));
    loading.built(sky);
}

/// The regions of the area at `id` as the earlier thorough load that passed worked them out, where
/// its regions are written as `defs` are: no region of it then breaks a rule.
fn regions_passed_earlier(
    loading: &Loading,
    content: &Content,
    id: AreaId,
    defs: &[&RegionDef],
) -> Option<Arc<Regions>> {
    let earlier = loading.passed_earlier()?;
    let was = earlier.by_path::<AreaDef>(id.path(content))?;
    let area = loaded(earlier, was)?;
    (region_defs(placed(earlier, was)) == defs).then(|| area.regions.clone())
}

fn report_region_faults(
    content: &Content,
    id: AreaId,
    modules: &[Flattened],
    faults: Vec<RegionFault>,
    loading: &mut Loading,
) {
    let sites: Vec<&Flattened> = modules
        .iter()
        .filter(|placed| matches!(placed.module, LaidModule::Region(_)))
        .collect();
    for fault in faults {
        let (file, pointer) = sites[fault.region].site(content, SceneOf::Area(id));
        loading.json_error(&file, &format!("{pointer}{}", fault.field), fault.problem);
    }
}

pub(super) fn check_inside(loading: &mut Loading) {
    let content = loading.content();
    for (area, field, problem) in region::check_inside(&content) {
        loading.json_error(fields_file(area.path(&content)), field, problem);
    }
}
