use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::area_def::AreaDef;
use super::broken::{Breach, JudgedArea, Thorough};
use super::group::{FlattenAt, FlattenError, SceneOf};
use super::laid_scene::LaidScene;
use super::said::scripts_of;
use super::saved_groups::{GroupLaid, GroupsHeld, SavedGroups};
use super::skies::{follow_scenes, follow_things};
use super::standing::{
    Area, AreaStanding, Areas, SceneToStand, StandingArea, loaded, stand, standing,
};
use super::tiles_said::GroundBreaks;
use super::{AreaId, GroupId, group};
use crate::core::content::{Content, ContentFile, ContentProblem, Loading, fields_file};
use crate::core::ground::{TILE_SIDE, TileAt};
use crate::core::parts::HeldParts;
use crate::core::work::OffFrame;
use crate::systems::area::sky::SkyTable;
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
    let groups = SavedGroups::of(loading, &content, off);
    for (
        id,
        GroupLaid {
            errors, refused, ..
        },
    ) in groups.laid()
    {
        if errors.is_empty() {
            loaded.insert(id);
        }
        for error in errors.iter().chain(refused) {
            let site = error.at.site(&content, SceneOf::Group(id));
            tell(loading, site, error.problem.clone());
        }
    }
    loading.built(groups);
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
        for placed in scene.modules.iter() {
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

/// Lays the saved groups and the scene of every area that may differ as it is to stand, the others standing
/// as they do.
pub(super) fn stand_again(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let groups = SavedGroups::of(loading, &content, off);
    loading.built(groups);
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
    let at_hand = loading.at_hand().cloned();
    // An area that can't be built still places what its scene lays, which the rules about what
    // an area holds judge it by.
    let mut areas: Vec<Arc<AreaStanding>> = content.built::<Areas>().0.clone();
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
        let last = last.filter(|last| last.area.is_some());
        let before = last.and_then(|last| last.area.as_deref());
        let mut scene = SceneToStand::of(&laid, last);
        scene.at_hand = at_hand.as_ref().and_then(|at_hand| {
            let area = at_hand.by_path::<AreaDef>(path)?;
            loaded(at_hand, area).map(Arc::as_ref)
        });
        // What an earlier load held it to it stays held to, by what differs alone.
        let was_thorough = before.is_some_and(|before| {
            let thorough = before.parts.setting_judged::<Thorough>();
            thorough.is_some_and(|thorough| thorough.0)
        });
        let thorough =
            loading.thorough() && (was_thorough || loading.rechecks(AreaDef::TABLE, path));
        let judged = content.table::<AreaDef>().shared(id).map(|def| JudgedArea {
            id,
            def: def.clone(),
            thorough,
            warps: scripts_of(&content, id)
                .map_or_else(HeldParts::default, |scripts| scripts.held()),
        });
        let stood = stand(&content, def.bare(&content), scene, (before, judged), off);
        let Some(area) = stood else {
            continue;
        };
        for (file, pointer, problem) in breaks_of(&content, id, &area, &laid) {
            if broken.insert((file.clone(), pointer.clone(), problem.rule)) {
                loading.json_error(&file, &pointer, problem);
            }
        }
        areas[id.index()] = Arc::new(AreaStanding::of(StandingArea {
            laid,
            area: Some(Arc::new(area)),
        }));
    }
    let groups = GroupsHeld::of(loading, &content, off);
    groups.follow(loading, &mut sky);
    for (file, error) in groups.wrong(&content) {
        if broken.insert((file.clone(), error.pointer.clone(), error.problem.rule)) {
            loading.json_error(&file, &error.pointer, error.problem);
        }
    }
    loading.built(groups);
    follow_things(loading, &content, &mut sky);
    for area in &mut areas {
        if let Some(laid) = area.behind() {
            *area = Arc::new(AreaStanding::of(StandingArea {
                laid: laid.clone(),
                area: None,
            }));
        }
    }
    loading.built(Areas(areas));
    loading.built(sky);
}

/// What of the area at `id`, laid as `laid`, breaks a rule, in the order of its scene: the file and the
/// pointer each is told at.
fn breaks_of(
    content: &Content,
    id: AreaId,
    area: &Area,
    laid: &LaidScene,
) -> Vec<(String, String, ContentProblem)> {
    let breaches = area.parts.summed::<Breach>();
    let place = |breach: &Breach| laid.index_of(breach.of).expect("a module that stands");
    let mut placed: Vec<(usize, &Breach)> =
        breaches.map(|breach| (place(breach), breach)).collect();
    placed.sort_by_key(|(place, _)| *place);
    let told = placed.into_iter();
    let told = told.map(|(place, breach)| breach.told_of(&area.placed, place, (content, id)));
    let mut told: Vec<_> = told.collect();
    let ground = area.parts.setting::<GroundBreaks>().0.iter();
    told.extend(
        ground
            .map(|(file, pointer, problem)| (file.clone(), (*pointer).to_owned(), problem.clone())),
    );
    told
}

pub(super) fn check_inside(loading: &mut Loading) {
    let content = loading.content();
    for (area, field, problem) in region::check_inside(&content) {
        loading.json_error(fields_file(area.path(&content)), field, problem);
    }
}
