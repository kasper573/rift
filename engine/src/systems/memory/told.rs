//! What a player's client is told of what the game remembers about them.

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_replication::AppReplicationExt;
use serde::{Deserialize, Serialize};

use super::query::{Memory as Remembers, SetWithin};
use super::{Memory, MemoryId, Recollection};
use crate::core::content::{BuiltOfRows, Content, Loading, pieces_of};
use crate::core::script::{Expr, condition};
use crate::systems::class::ClassDef;
use crate::systems::class::learning::LearnRequirement;
use crate::systems::item::ItemDef;
use crate::systems::skill::SkillDef;

pub fn register(app: &mut App) {
    app.replicate_private::<ToldMemories>();
}

/// The memories of a character its own player is shown the use of: those that a requirement on a
/// card asks about. The game may remember more, and that stays the server's.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ToldMemories(pub(super) BTreeMap<MemoryId, Recollection>);

/// The memories the game's cards ask about.
struct MemoriesOnCards(BTreeSet<MemoryId>);

impl BuiltOfRows for MemoriesOnCards {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(self.0.iter().map(|memory| (memory, ())))
    }
}

/// Works out which memories the game's cards ask about.
pub fn find_on_cards(loading: &mut Loading) {
    let asks_otherwise = loading.any_differ::<ClassDef>()
        || loading.any_differ::<ItemDef>()
        || loading.any_differ::<SkillDef>();
    if !asks_otherwise {
        loading.keep_built::<MemoriesOnCards>();
        return;
    }
    let content = loading.content();
    let learned = content
        .table::<ClassDef>()
        .iter()
        .flat_map(|(_, class)| &class.tree.0)
        .flat_map(|node| &node.requires)
        .filter_map(|asked| match asked {
            LearnRequirement::Memory(first) => Some(first.memory),
            _ => None,
        });
    let worn = content.table::<ItemDef>().iter();
    let used = content.table::<SkillDef>().iter();
    let stated = worn
        .filter_map(|(_, item)| item.requires.as_ref())
        .chain(used.filter_map(|(_, skill)| skill.requires.as_ref()))
        .filter_map(|requires| condition::lower(&content, requires).ok())
        .flat_map(|requires| asked_in(&requires));
    let asked = learned.chain(stated).collect();
    loading.built(MemoriesOnCards(asked));
}

/// Tells each player whose character remembers something new what their cards ask of it.
pub fn tell(world: &mut World, changed: &mut QueryState<(Entity, &Memory), Changed<Memory>>) {
    let on_cards = &world.resource::<Content>().built::<MemoriesOnCards>().0;
    let told: Vec<(Entity, ToldMemories)> = changed
        .iter(world)
        .map(|(player, memory)| {
            let shown = memory.0.iter().filter(|(key, _)| on_cards.contains(key));
            let shown = shown.map(|(key, recollection)| (*key, recollection.clone()));
            (player, ToldMemories(shown.collect()))
        })
        .filter(|(player, told)| world.get::<ToldMemories>(*player) != Some(told))
        .collect();
    for (player, told) in told {
        world.entity_mut(player).insert(told);
    }
}

fn asked_in(condition: &Expr) -> Vec<MemoryId> {
    let mut asked = Vec::new();
    condition.visit(&mut |expr| {
        if let Expr::Query(query) = expr {
            asked.extend(query.downcast_ref::<Remembers>().map(|query| query.memory));
            asked.extend(query.downcast_ref::<SetWithin>().map(|query| query.memory));
        }
    });
    asked
}
