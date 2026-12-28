use std::sync::Arc;

use super::area_def::AreaDef;
use super::group::SceneOf;
use super::laid_scene::AreaModules;
use super::said::scripts_of;
use super::sky::{SkyAnswer, SkyCondition};
use super::{Flattened, GroupDef, LaidModule, PropDef, TerrainDef, group, life};
use crate::core::content::{Content, ContentProblem, Loading, RowCheck, RowError};
use crate::core::math::Pos;
use crate::core::parts::{Asking, PartsChange, ScenePart};
use crate::core::script::ScriptFault;
use crate::systems::area::sky::SkyTable;
use crate::systems::build::Climb;

/// A sky condition that something a module lays follows, and what answers it.
#[derive(PartialEq)]
pub(super) struct FollowedSky {
    pub when: SkyCondition,
    /// Where in the module's node it is written.
    field: String,
    pub answer: Result<SkyAnswer, ScriptFault>,
}

impl ScenePart<AreaModules> for FollowedSky {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<FollowedSky> {
        let followed = whens(module).map(|(field, when)| FollowedSky {
            answer: when.answering(asking.content()),
            when: when.clone(),
            field,
        });
        followed.collect()
    }
}

impl FollowedSky {
    /// What is wrong with it, where it can't be answered, and the place in `module` it is written at.
    pub fn refused(&self, content: &Content, module: &Flattened) -> Option<(&str, ContentProblem)> {
        let fault = self.answer.as_ref().err()?;
        Some((&self.field, unanswered(content, module, &self.when, fault)))
    }
}

/// Follows the sky conditions of everything read again beside those followed already: of an area,
/// those of the modules it lays otherwise.
pub(super) fn follow_skies(loading: &mut Loading) {
    let content = loading.content();
    let mut sky = content.built::<SkyTable>().clone();
    sky.retry(&content);
    follow_scenes(loading, &content, &mut sky);
    for (id, _) in loading.rows::<GroupDef>(&content) {
        let alone = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut Vec::new());
        for (_, when) in alone.modules.iter().flat_map(whens) {
            // What is wrong with any of them, a load tells.
            _ = sky.follow(&content, when);
        }
    }
    follow_things(loading, &content, &mut sky);
    loading.built(sky);
}

/// Follows the sky conditions of the areas read again, of each only those its scene has otherwise
/// since `loading` follows what stood.
pub(super) fn follow_scenes(loading: &Loading, content: &Content, sky: &mut SkyTable) {
    for (id, _) in loading.rows::<AreaDef>(content) {
        let was = loading.followed().and_then(|was| scripts_of(was, id));
        let Some(now) = scripts_of(content, id) else {
            continue;
        };
        let change = PartsChange::between(was.map(|was| &**was), now);
        for (_, followed) in change.came::<FollowedSky>() {
            if let Ok(answer) = &followed.answer {
                sky.take_in(&followed.when, answer.clone());
            }
        }
    }
}

/// Follows the sky conditions props and terrains state, telling of each that can't be answered.
pub(super) fn follow_things(loading: &mut Loading, content: &Content, sky: &mut SkyTable) {
    for (id, prop) in loading.rows::<PropDef>(content) {
        let mut check = RowCheck::default();
        let effects = prop
            .effects
            .iter()
            .enumerate()
            .filter_map(|(index, effect)| {
                Some((format!("/effects/{index}/when"), effect.when.as_ref()?))
            });
        let door = prop
            .opening
            .iter()
            .filter_map(|opening| Some(("/opening/when".to_owned(), opening.when.as_ref()?)));
        let light = (prop.light.iter())
            .filter_map(|light| Some(("/light/when".to_owned(), light.when.as_ref()?)));
        let sound = (prop.sound.iter())
            .filter_map(|sound| Some(("/sound/when".to_owned(), sound.when.as_ref()?)));
        for (pointer, when) in effects.chain(door).chain(light).chain(sound) {
            if let Err(fault) = sky.follow(content, when) {
                check.error(pointer, fault.rule, format!("{when:?}"), fault.expected);
            }
        }
        loading.row_errors(id, check);
    }
    for (id, terrain) in loading.rows::<TerrainDef>(content) {
        let mut check = RowCheck::default();
        for (index, sound) in terrain.sounds.iter().enumerate() {
            if let Some(when) = &sound.when
                && let Err(fault) = sky.follow(content, when)
            {
                check.error(
                    format!("/sounds/{index}/when"),
                    fault.rule,
                    format!("{when:?}"),
                    fault.expected,
                );
            }
        }
        loading.row_errors(id, check);
    }
}

/// What is wrong with each of `modules`, flattened from the scene of `of`, by the files it names, each
/// in the file it is written in.
pub(super) fn check_modules(
    content: &Content,
    of: SceneOf,
    modules: &[Flattened],
) -> Vec<(String, RowError)> {
    let climbs: Vec<&Climb> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Climb(climb) => Some(climb),
            _ => None,
        })
        .collect();
    let made = |placed: &Flattened, pointer: &str, check: &mut RowCheck| match &placed.module {
        LaidModule::Building(building) => building.check_made(content, &climbs, pointer, check),
        LaidModule::Floor(floor) => floor.check_made(content, pointer, check),
        _ => {}
    };
    wrong_in(content, of, modules, made)
}

/// Follows the sky conditions of `modules`, flattened from the scene of `of`, telling of each that
/// can't be answered, in the file it is written in.
pub(super) fn check_skies(
    content: &Content,
    of: SceneOf,
    modules: &[Flattened],
    sky: &mut SkyTable,
) -> Vec<(String, RowError)> {
    let followed = |placed: &Flattened, pointer: &str, check: &mut RowCheck| {
        for (field, when) in whens(placed) {
            if let Err(fault) = sky.follow(content, when) {
                let problem = unanswered(content, placed, when, &fault);
                let at = format!("{pointer}{field}");
                check.error(at, problem.rule, problem.found, problem.expected);
            }
        }
    };
    wrong_in(content, of, modules, followed)
}

fn wrong_in(
    content: &Content,
    of: SceneOf,
    modules: &[Flattened],
    mut look: impl FnMut(&Flattened, &str, &mut RowCheck),
) -> Vec<(String, RowError)> {
    let mut found = Vec::new();
    for placed in modules {
        let (file, pointer) = placed.site(content, of);
        let mut check = RowCheck::default();
        look(placed, &pointer, &mut check);
        let errors = check.into_errors().into_iter();
        found.extend(errors.map(|error| (file.clone(), error)));
    }
    found
}

/// What is told of `when`, which something `placed` lays follows and `fault` keeps from being answered.
fn unanswered(
    content: &Content,
    placed: &Flattened,
    when: &SkyCondition,
    fault: &ScriptFault,
) -> ContentProblem {
    let lives = matches!(
        placed.module,
        LaidModule::Spawner(_) | LaidModule::Population(_)
    );
    let expected = if lives && when.asks_about_a_player(content) {
        life::LIVES_FOR_EVERYONE.to_owned()
    } else {
        fault.expected.clone()
    };
    ContentProblem::new(fault.rule, format!("{when:?}"), expected)
}

/// Every sky condition `placed` follows, each by its field of the node.
fn whens(placed: &Flattened) -> impl Iterator<Item = (String, &SkyCondition)> {
    let light = placed.light.iter().filter_map(|light| light.when.as_ref());
    let light = light.map(|when| ("/light/when".to_owned(), when));
    placed.module.whens().into_iter().chain(light)
}
