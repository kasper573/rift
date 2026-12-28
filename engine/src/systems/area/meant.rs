//! Which thing of an area a name said by a script means: the one in the same copy of a saved group
//! as whatever runs the script, where that copy holds one so named, and else the area's own.

use bevy_ecs::prelude::*;

use super::group::{CopyKey, PlacedModules};
use super::object::{AreaObject, StoodOn};
use super::script::{AREA_RUNNER, OBJECT_RUNNER};
use super::{AreaDef, AreaId, LaidModule};
use crate::core::content::{Content, ContentProblem, Loading};
use crate::core::script::{OwnerRow, ReachDef, Scripts};
use crate::systems::WorldArea;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::spawner::Spawned;

/// A script that says the name of a thing.
#[derive(Clone, Debug, PartialEq)]
pub struct SaysThing(pub String);

impl ReachDef for SaysThing {}

/// The copy of a saved group that brought `entity`, a thing of the area or something living there,
/// into the area this world serves.
pub fn brought_by(world: &World, entity: Entity) -> Option<CopyKey> {
    let object = world.get::<AreaObject>(entity).map(|object| object.index);
    let index = match object {
        Some(index) => index?,
        None => world.get::<Spawned>(entity)?.spawner.0,
    };
    let area = world.get_resource::<WorldArea>()?.0;
    let placed = super::placed(world.get_resource::<Content>()?, area);
    placed.copy_of(placed.get(index as usize)?)
}

/// The copy `asker` came in, where it holds a module `is_it` takes: what `asker` calls it by name
/// is then the one there.
pub fn own_copy(
    world: &World,
    asker: Option<Entity>,
    is_it: impl Fn(&LaidModule) -> bool,
) -> Option<CopyKey> {
    let copy = brought_by(world, asker?)?;
    let area = world.resource::<WorldArea>().0;
    let placed = super::placed(world.resource::<Content>(), area);
    placed
        .iter()
        .any(|one| is_it(&one.module) && placed.copy_of(one).as_ref() == Some(&copy))
        .then_some(copy)
}

/// Whether `module` is a thing called `name`.
pub fn is_thing(module: &LaidModule, name: &str) -> bool {
    matches!(module, LaidModule::Object(object) if object.name.as_deref() == Some(name))
}

/// Two things an area itself holds by one name, whatever its case, are told apart by nobody who
/// says that name.
pub fn check_said(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    let reached = (scripts.reaching::<SaysThing>().into_iter())
        .map(|reached| (reached.row, reached.label.to_owned(), reached.reach.0));
    let heard = (scripts.hearing::<StoodOn>().into_iter()).map(|heard| {
        (
            heard.row,
            heard.label.to_owned(),
            heard.event.object.clone(),
        )
    });
    let said: Vec<(OwnerRow, String, String)> = reached.chain(heard).collect();
    for area in content.ids::<AreaDef>() {
        let placed = super::placed(&content, area);
        let own: Vec<(u32, &str)> = super::objects(placed)
            .filter(|(index, _)| placed[*index as usize].chain.is_empty())
            .filter_map(|(index, object)| Some((index, object.name.as_deref()?)))
            .collect();
        for (at, (index, name)) in own.iter().enumerate() {
            if !own[..at]
                .iter()
                .any(|(_, known)| known.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let sayer = said.iter().find(|(row, _, said)| {
                said.eq_ignore_ascii_case(name) && runs_in(*row, area, placed)
            });
            if let Some((_, label, _)) = sayer {
                let of = super::group::SceneOf::Area(area);
                let (file, pointer) = placed.site_of(&placed[*index as usize], &content, of);
                loading.json_error(
                    &file,
                    &format!("{pointer}/name"),
                    ContentProblem::new(
                        "duplicate name",
                        format!("{name:?} twice in the area"),
                        format!("a name of its own, since {label} says it"),
                    ),
                );
            }
        }
    }
}

/// Whether what `row` owns runs in `area`, whose modules are `placed`: whatever belongs to no area
/// runs in each.
fn runs_in(row: OwnerRow, area: AreaId, placed: &PlacedModules) -> bool {
    match row.kind {
        AREA_RUNNER => row.id::<AreaDef>() == area,
        OBJECT_RUNNER if row.object.is_some() => row.id::<AreaDef>() == area,
        NPC_RUNNER => super::npcs(placed).any(|npc| npc == row.id()),
        _ => true,
    }
}
