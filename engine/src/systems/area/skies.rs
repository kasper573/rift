use super::area_def::AreaDef;
use super::group::SceneOf;
use super::{Flattened, GroupDef, LaidModule, PropDef, TerrainDef, group, laid, life};
use crate::core::content::{Content, Loading, RowCheck, RowError};
use crate::core::math::Pos;
use crate::systems::area::sky::SkyTable;
use crate::systems::build::Climb;

/// Follows the sky conditions of everything read again beside those followed already.
pub(super) fn follow_skies(loading: &mut Loading) {
    let content = loading.content();
    let mut sky = content.built::<SkyTable>().clone();
    // What is wrong with any of them, a load tells.
    for (id, _) in loading.rows::<AreaDef>(&content) {
        check_modules(&content, SceneOf::Area(id), laid(&content, id), &mut sky);
    }
    for (id, _) in loading.rows::<GroupDef>(&content) {
        let alone = group::flatten_group(&content, id, Pos::origin(), &|_| true, &mut Vec::new());
        check_modules(&content, SceneOf::Group(id), &alone.modules, &mut sky);
    }
    follow_things(loading, &content, &mut sky);
    loading.built(sky);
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

/// What is wrong with each of `modules`, flattened from the scene of `of`, by the files it names
/// and the sky it follows, each in the file it is written in.
pub(super) fn check_modules(
    content: &Content,
    of: SceneOf,
    modules: &[Flattened],
    sky: &mut SkyTable,
) -> Vec<(String, RowError)> {
    let climbs: Vec<&Climb> = modules
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Climb(climb) => Some(climb),
            _ => None,
        })
        .collect();
    let mut found = Vec::new();
    for placed in modules {
        let (file, pointer) = placed.site(content, of);
        let mut check = RowCheck::default();
        match &placed.module {
            LaidModule::Building(building) => {
                building.check_made(content, &climbs, &pointer, &mut check);
            }
            LaidModule::Floor(floor) => floor.check_made(content, &pointer, &mut check),
            _ => {}
        }
        let light = placed.light.iter().filter_map(|light| light.when.as_ref());
        let whens = (placed.module.whens().into_iter())
            .chain(light.map(|when| ("/light/when".to_owned(), when)));
        for (field, when) in whens {
            if let Err(fault) = sky.follow(content, when) {
                let lives = matches!(
                    placed.module,
                    LaidModule::Spawner(_) | LaidModule::Population(_)
                );
                let expected = if lives && when.asks_about_a_player(content) {
                    life::LIVES_FOR_EVERYONE.to_owned()
                } else {
                    fault.expected
                };
                check.error(
                    format!("{pointer}{field}"),
                    fault.rule,
                    format!("{when:?}"),
                    expected,
                );
            }
        }
        let errors = check.into_errors().into_iter();
        found.extend(errors.map(|error| (file.clone(), error)));
    }
    found
}
