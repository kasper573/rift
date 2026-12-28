use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::area_def::{AreaDef, check_used};
use super::broken::{Breach, JudgedArea, Thorough, check_made};
use super::checks::{check_footing, check_laid, check_lived, module_pointer};
use super::group::{FlattenAt, FlattenError, SceneOf};
use super::laid_scene::LaidScene;
use super::recheck::{AreasRechecked, Rechecked};
use super::said::warps;
use super::scene::scene_file;
use super::shaped::AreaBefore;
use super::skies::{check_skies, follow_scenes, follow_things};
use super::standing::{
    Area, AreaStanding, Areas, SceneToStand, StandingArea, Stood, stand, stand_from_ground,
    standing,
};
use super::tiles_said::GroundBreaks;
use super::{AreaId, Flattened, GroupDef, GroupId, LaidModule, group};
use crate::core::content::{
    Content, ContentFile, ContentProblem, Loading, RowCheck, RowError, fields_file,
};
use crate::core::ground::{TILE_SIDE, TileAt};
use crate::core::math::Pos;
use crate::core::work::OffFrame;
use crate::systems::area::sky::SkyTable;
use crate::systems::build::Climb;
use crate::systems::npc::NpcDef;
use crate::systems::region;

pub(super) fn flatten_all(loading: &mut Loading, off: &OffFrame) {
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

/// Lays the scene of every area that may differ as it is to stand, the others standing as they do.
pub(super) fn stand_again(loading: &mut Loading, off: &OffFrame) {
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

pub(super) fn build_all(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let earlier = loading.earlier().cloned();
    // An area that can't be built still places what its scene lays, which the rules about what
    // an area holds judge it by.
    let mut areas: Vec<Arc<AreaStanding>> = content.built::<Areas>().0.clone();
    let mut rechecked: Vec<Rechecked> = areas.iter().map(|_| Rechecked::Whole).collect();
    let mut broken: BTreeSet<(String, String, &'static str)> = BTreeSet::new();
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
        let lies = scene.modules.iter().map(|placed| &placed.module);
        let ground = def.ground(&content, lies, before.as_ref(), off);
        // What an earlier load held it to it stays held to, by what differs alone.
        let was_thorough = before.as_ref().is_some_and(|before| {
            let thorough = before.area.parts.setting_judged::<Thorough>();
            thorough.is_some_and(|thorough| thorough.0)
        });
        let thorough =
            loading.thorough() && (was_thorough || loading.rechecks(AreaDef::TABLE, path));
        let judged = content.table::<AreaDef>().shared(id).map(|def| JudgedArea {
            id,
            def: def.clone(),
            hashes: content.shared_built(),
            thorough,
            warps: (warps(&content, id).into_iter())
                .map(|(key, warp)| (key, warp.clone()))
                .collect(),
        });
        let stood = stand(&content, &ground, scene, (before.as_ref(), judged), off);
        let Some(Stood {
            area,
            placed: modules,
            faults,
        }) = stood
        else {
            continue;
        };
        for (file, pointer, problem) in breaks_of(&content, id, &area, (&laid, &modules)) {
            if broken.insert((file.clone(), pointer.clone(), problem.rule)) {
                loading.json_error(&file, &pointer, problem);
            }
        }
        let mut check = RowCheck::default();
        for (index, fault) in faults {
            check.error(
                module_pointer(&modules[index], fault.field),
                fault.rule,
                fault.found,
                fault.expected,
            );
        }
        check_laid(&ground, &area, &modules, &mut check);
        let again = Rechecked::of(loading, &content, id, def, &modules);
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
        let followed = check_skies(&content, SceneOf::Group(id), &alone.modules, &mut sky);
        let wrong = made_wrong(&content, id, &alone.modules);
        for (file, error) in followed.into_iter().chain(wrong) {
            if broken.insert((file.clone(), error.pointer.clone(), error.problem.rule)) {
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

/// What of the area at `id` breaks a rule, in the order of its scene, which lays `modules`: the file
/// and the pointer each is told at.
fn breaks_of(
    content: &Content,
    id: AreaId,
    area: &Area,
    (laid, modules): (&LaidScene, &[Flattened]),
) -> Vec<(String, String, ContentProblem)> {
    let breaches = area.parts.summed::<Breach>();
    let place = |breach: &Breach| laid.index_of(breach.of).expect("a module that stands");
    let mut placed: Vec<(usize, &Breach)> =
        breaches.map(|breach| (place(breach), breach)).collect();
    placed.sort_by_key(|(place, _)| *place);
    let told = placed.into_iter();
    let told = told.map(|(place, breach)| breach.told_of(&modules[place], (content, id)));
    let mut told: Vec<_> = told.collect();
    let ground = area.parts.setting::<GroundBreaks>().0.iter();
    told.extend(
        ground
            .map(|(file, pointer, problem)| (file.clone(), (*pointer).to_owned(), problem.clone())),
    );
    told
}

/// What of `modules`, those of the saved group at `id` by itself, is made as no such thing is.
fn made_wrong(content: &Content, id: GroupId, modules: &[Flattened]) -> Vec<(String, RowError)> {
    let climbs = modules.iter().filter_map(|placed| match &placed.module {
        LaidModule::Climb(climb) => Some(climb),
        _ => None,
    });
    let climbs: Vec<&Climb> = climbs.collect();
    let mut wrong = Vec::new();
    for placed in modules {
        let (file, pointer) = placed.site(content, SceneOf::Group(id));
        let mut check = RowCheck::default();
        check_made(content, placed, |_| climbs.clone(), &mut check);
        let errors = check.into_errors().into_iter();
        wrong.extend(errors.map(|error| {
            let pointer = format!("{pointer}{}", error.pointer);
            (file.clone(), RowError { pointer, ..error })
        }));
    }
    wrong
}

pub(super) fn check_inside(loading: &mut Loading) {
    let content = loading.content();
    for (area, field, problem) in region::check_inside(&content) {
        loading.json_error(fields_file(area.path(&content)), field, problem);
    }
}
