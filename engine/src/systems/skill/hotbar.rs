use bevy_ecs::prelude::*;
use serde::{Deserialize, Serialize};

use super::{
    BasicAttack, CastAim, CastWay, Hotbar, HotbarEntry, HotbarSlot, ItemId, Learned, SkillId,
    SkillKind,
};
use crate::core::content::Content;
use crate::core::text::LineText;
use crate::systems::GameSettings;
use crate::systems::equipment::{self, Equipment};
use crate::systems::history::HistoryTopic;
use crate::systems::item::Inventory;
use crate::systems::mention::Mention;
use crate::systems::messages;
use crate::systems::notification::{self, Notification};
use crate::systems::player::RequestNeeds;
use crate::systems::player::{may_command, player_requests};
use crate::systems::reach::{self, ReachAct};
use schemars::JsonSchema;

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct AssignHotbarRequest {
    pub slot: HotbarSlot,
    pub entry: HotbarEntry,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct AssignBasicAttackRequest {
    pub pick: BasicAttackPick,
}

/// What the player puts in the basic attack slot: a skill they know, a weapon whose attack they
/// want (worn first if it is still in the bag), or nothing.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasicAttackPick {
    Empty,
    Skill(SkillId),
    Weapon(ItemId),
}

pub fn requests(world: &mut World) {
    player_requests::<AssignHotbarRequest>(
        world,
        RequestNeeds::Nothing,
        |world, player, request| assign(world, player, request.slot, request.entry),
    );
    player_requests::<AssignBasicAttackRequest>(
        world,
        RequestNeeds::Nothing,
        |world, player, request| {
            // A weapon picked is put on, which only a player who may command their character does.
            let equips = matches!(request.pick, BasicAttackPick::Weapon(_));
            if equips && !may_command(world, player) {
                return Ok(());
            }
            assign_basic_attack(world, player, request.pick)
        },
    );
}

/// Puts something the player has onto a slot: a skill they know or an item they hold.
pub fn assign(
    world: &mut World,
    player: Entity,
    slot: HotbarSlot,
    entry: HotbarEntry,
) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    if slot.0 >= content.built::<GameSettings>().slots.hotbar {
        return Err(messages::of(&content).skill.no_such_slot().into());
    }
    match entry {
        HotbarEntry::Empty => {}
        HotbarEntry::Skill(skill) => {
            let def = skill.get(&content);
            if !super::known(world, player).contains_key(&skill) {
                return Err(super::unknown(skill, &content));
            }
            if def.kind == SkillKind::Passive {
                return Err(super::unslotted(skill, &content));
            }
        }
        HotbarEntry::Item(item) => {
            if !holds_item(world, player, item) {
                return Err(messages::of(&content)
                    .skill
                    .item_not_held(Mention::Item(item).span(&content)));
            }
        }
    }
    let mut hotbar = world
        .get_mut::<Hotbar>(player)
        .ok_or_else(|| messages::of(&content).skill.no_hotbar().to_owned())?;
    hotbar.set(slot, entry);
    Ok(())
}

/// Puts a known, flagged skill in the basic attack slot, or a weapon's attack once it is worn, or
/// empties the slot. An attack under way goes on with what the slot then holds.
pub fn assign_basic_attack(
    world: &mut World,
    player: Entity,
    pick: BasicAttackPick,
) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    let skill = match pick {
        BasicAttackPick::Empty => None,
        BasicAttackPick::Skill(skill) => {
            let def = skill.get(&content);
            if !super::known(world, player).contains_key(&skill) {
                return Err(super::unknown(skill, &content));
            }
            if !def.basic_attack {
                return Err(messages::of(&content)
                    .skill
                    .not_basic_attack(Mention::Skill(skill).line(&content)));
            }
            Some(skill)
        }
        BasicAttackPick::Weapon(item) => {
            let skill =
                super::first_flagged_grant(&content, std::iter::once(item)).ok_or_else(|| {
                    messages::of(&content)
                        .skill
                        .item_no_basic_attack(Mention::Item(item).line(&content))
                })?;
            if !equipment::wears(world, player, item) {
                equipment::equip_from_bag(world, player, item)?;
            }
            Some(skill)
        }
    };
    let mut slot = world.get_mut::<BasicAttack>(player).ok_or_else(|| {
        messages::of(&content)
            .skill
            .no_basic_attack_slot()
            .to_owned()
    })?;
    slot.0 = skill;
    follow_attack(world, player);
    Ok(())
}

/// Whether an item is in the actor's bag or worn.
pub fn holds_item(world: &World, actor: Entity, item: ItemId) -> bool {
    world
        .get::<Inventory>(actor)
        .is_some_and(|inventory| inventory.count(item) > 0)
        || equipment::wears(world, actor, item)
}

type Stirred = Or<(Changed<Equipment>, Changed<Learned>, Added<BasicAttack>)>;

/// Empties the basic attack slot when its skill stops being known, and fills an empty slot with
/// the first flagged skill the worn equipment grants, so swapping weapons swaps the attack. An
/// attack under way goes on with whatever the slot then holds, and ends when it holds nothing.
pub fn settle_basic_attack(
    world: &mut World,
    changed: &mut QueryState<Entity, (With<BasicAttack>, Stirred)>,
) {
    let players: Vec<Entity> = changed.iter(world).collect();
    for player in players {
        let content = world.resource::<Content>().clone();
        let known = super::known(world, player);
        let current = world.get::<BasicAttack>(player).and_then(|slot| slot.0);
        if let Some(current) = current
            && !known.contains_key(&current)
            && let Some(mut slot) = world.get_mut::<BasicAttack>(player)
        {
            slot.0 = None;
        }
        let empty = world
            .get::<BasicAttack>(player)
            .is_some_and(|slot| slot.0.is_none());
        if !empty {
            follow_attack(world, player);
            continue;
        }
        let worn = equipment::worn(world, player);
        let Some(skill) = super::first_flagged_grant(&content, worn) else {
            continue;
        };
        if let Some(mut slot) = world.get_mut::<BasicAttack>(player) {
            slot.0 = Some(skill);
        }
        follow_attack(world, player);
        let def = skill.get(&content);
        notification::notify(
            world,
            player,
            None,
            Notification::feed(
                HistoryTopic::Notification,
                messages::of(&content)
                    .skill
                    .basic_attack_set(Mention::Skill(skill).name(&content)),
            )
            .icon(def.icon.clone()),
        );
    }
}

/// Keeps `player`'s attack under way on the skill their basic attack slot holds.
fn follow_attack(world: &mut World, player: Entity) {
    let Some(intent) = reach::current(world, player) else {
        return;
    };
    let (
        ReachAct::Cast {
            skill,
            way: CastWay::Repeated,
        },
        Some(target),
    ) = (intent.act, intent.target.actor())
    else {
        return;
    };
    match world.get::<BasicAttack>(player).and_then(|slot| slot.0) {
        Some(slotted) if slotted == skill => {}
        Some(slotted) => {
            if super::cast(
                world,
                player,
                slotted,
                CastAim::Actor(target),
                CastWay::Repeated,
            )
            .is_err()
            {
                reach::forget(world, player);
            }
        }
        None => reach::forget(world, player),
    }
}
