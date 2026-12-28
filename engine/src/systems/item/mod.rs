pub mod bag_view;
pub mod card;
pub mod deliver;
pub mod effects;
pub mod grid;
pub mod inline;
pub mod plates;
pub mod query;
pub mod rarity;
pub mod render;
pub mod sounds;
pub mod steps;
pub mod transfer;
pub mod tray;
pub mod widget;

use crate::core::content::{ContentProblem, GameText, NameForms};
use crate::core::script::Behaviour;
use crate::core::script::EventDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Stands;
use crate::core::script::Value;
use crate::core::script::ValueType;
use crate::core::script::Vocabulary;
use crate::core::script::behaviour::behaving;
use crate::core::script::has_trigger;
use crate::core::work::NoFrames;
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::equipment::category::{EquipmentCategoryDef, EquipmentCategoryId, HeldAs};
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::status::aspect::Activated;
use std::borrow::Cow;

use bevy_app::App;
use bevy_ecs::component::Component;
use bevy_ecs::entity::{Entity, MapEntities};
use bevy_ecs::message::Message;
use bevy_ecs::query::QueryState;
use bevy_ecs::world::World;
use bevy_replication::Replicated;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use strum::{EnumDiscriminants, IntoStaticStr, VariantArray};

use crate::core::content::ImageRef;
use crate::core::content::SchemaMark;
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    Content, ContentFile, ContentId, DefaultFor, Loading, NamedContent, RowCheck, called, serial,
};
use crate::core::math::{Offset, Pos, Rng};
use crate::core::script::{
    BehavingRow, EventKind, Facts, Instances, Owner, RunnerKind, YesNoFormula, condition,
};
use crate::core::text::LineText;
use crate::core::time::{self, UnixMillis, WallClock};
use crate::core::units::{Hertz, MeterPos, Meters, Percent, Seconds, StoreyPos};
use crate::systems::GameSettings;
use crate::systems::actor::skeleton::{EquipmentSlot, LocalOffset, LocalTurn};
use crate::systems::actor::stance::StanceId;
use crate::systems::actor::{LookDef, rigging};
use crate::systems::area::{self, AreaId, AreaTag, AreaWalk, PropId};
use crate::systems::equipment;
use crate::systems::interface::InterfaceMessages;
use crate::systems::item::deliver::Delivered;
use crate::systems::item::rarity::ItemRarityId;
use crate::systems::item::sounds::{ItemSoundsDef, ItemSoundsId};
use crate::systems::mention::Mention;
use crate::systems::messages::{self, messages};
use crate::systems::mount;
use crate::systems::movement::{Position, standing};
use crate::systems::npc::Npc;
use crate::systems::party;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{ClientId, PlayedBy, player_requests};
use crate::systems::reach::{self, Pursuit, ReachAct, ReachTarget};
use crate::systems::resource::work::WorkId;
use crate::systems::skill::{self, SkillAim, SkillId};
use crate::systems::status::Attempt;
use crate::systems::visibility::{self, Presence, seen_by};
use steps::{UsedUp, WhenUsed};

messages! {
    /// What the game says of items changing hands and bags.
    pub struct ItemMessages {
        /// What an exchange asking for items a player lacks says: `{items}`, how many more of which item.
        needs_more[items: Line],
        /// What an exchange says that a player's bag has no room for, `{slots}` slots short.
        needs_slots(slots: Number),
        /// What a player is told whose item, `{item}`, can't change hands.
        bound[item: Line],
        /// What a slot says of an item that may not leave the bag for the window items move into.
        bound_slot,
        /// What moves a whole stack between the bag and a window.
        move_stack,
        /// What moves one of a stack between the bag and a window.
        move_one,
        /// What moves as many of a stack as the player says between the bag and a window.
        move_some,
        /// What the player is asked moving some of a stack of `{item}`.
        move_how_many[item: Line],
        /// How many of a stack the player is moving: `{count}` of its `{all}`.
        some_of(all: Number, count: Number),
        /// How items move between the bag and a window, with the inputs `{stack}`, `{one}` and
        /// `{some}` where the player presses them.
        moves_how[one: Line, some: Line, stack: Line],
        /// How a screen reader names a slot of the bag: slot `{slot}` holding `{item}`.
        slot_named(slot: Number, item: Text),
        /// How a screen reader names a slot of the window `{window}` holding `{stack}`.
        slot_placed(window: Text, stack: Text),
        /// How a screen reader names an empty slot of a window items move into.
        empty_slot,
        /// `{count}` of the item `{item}`, as a slot or a line names them.
        counted(count: Number, item: Text),
        /// How many of an item there are, `{count}`, shown beside its icon and name.
        amount(count: Number),
        /// What a slot holds whose whole stack of `{item}` a window has set aside.
        all_set_aside(item: Text),
        /// What a slot holds of `{item}` with `{aside}` more of it set aside in a window.
        some_set_aside(aside: Number, item: Text),
        /// How full a bag is: `{taken}` of its `{slots}` slots taken.
        room(slots: Number, taken: Number),
        /// What the player is asked splitting a stack of `{item}`.
        split_how_many[item: Line],
        /// How a split stack divides: `{count}` in the new stack, `{left}` left in the one split.
        split_says(count: Number, left: Number),
        /// What the player is asked taking some of a stack of `{item}` back out of a window.
        take_back_how_many[item: Line],
        /// What a window's slot says of an item set aside in it that the bag no longer holds.
        no_longer_carried,
        /// What the input that opens an item's card does, as a hint names it.
        inspect,
        /// What the input that splits a stack does, as a hint names it.
        split,
        /// What the input that puts an item into chat does, as a hint names it.
        add_to_chat,
        /// What the input that uses an item does, as a hint names it.
        use_item,
        /// What the input that puts an item on does, as a hint names it.
        wear,
        /// What takes a whole stack back out of a window, as a hint names it.
        take_back_stack,
        /// What takes one of a stack back out of a window, as a hint names it.
        take_back_one,
        /// What takes some of a stack back out of a window, as a hint names it.
        take_back_some,
        /// What the input that puts an item on the bar does, as a hint names it.
        pin_to_bar,
        /// How many of an item the player holds, `{count}`, as its card tallies them.
        held(count: Number),
        /// How an item held in the hand is worn.
        held_in_hand,
        /// How a tool is worn.
        kept_as_tool,
        /// How an item worn in the slot `{slot}` is worn.
        worn_on(slot: Text),
        /// What an item held in the hand is, beside its category.
        hand,
        /// What a tool is, beside its category.
        tool,
        /// The mark of an item a quest needs.
        quest_item,
        /// The heading over the skills an item grants while it is equipped.
        grants,
        /// What a card says of an item whose granted skill is a basic attack.
        lends_basic_attack,
        /// How a granted skill is used, the inputs `{carry}` and `{pin}` where they stand.
        grant_hint[carry: Line, pin: Line],
        /// What an item requires of its wearer, `{requirement}`.
        requires[requirement: Line],
        /// The skill `{skill}` an item uses as it is used.
        uses_skill[skill: Line],
        /// What an item does to the stat `{stat}` while it is in the bag: `{by}`, raising it or
        /// lowering it as `{direction}` is `up` or `down`.
        carried_boost_by(by: Number, direction: Text, stat: Text),
        /// What an item does to the stat `{stat}` while it is in the bag, by a share of it,
        /// `{share}`: raising it or lowering it as `{direction}` is `up` or `down`.
        carried_boost_share(direction: Text, share: Number, stat: Text),
        /// What an item does to the stat `{stat}` without a fixed amount while it is in the bag.
        carried_boosts(stat: Text),
        /// What a card says of an item that stacks without limit.
        stacks_without_limit,
        /// How many of an item, `{count}`, stack in one slot.
        stacks_up_to(count: Number),
        /// What an item does to the stat `{stat}` without a fixed amount.
        boosts(stat: Text),
        /// What an item does to the stat `{stat}`: `{by}`, raising it or lowering it as
        /// `{direction}` is `up` or `down`.
        boost_by(by: Number, direction: Text, stat: Text),
        /// What a player is told of `{item}`, which their bag does not hold.
        not_in_bag[item: Line],
        /// What a player is told using an empty slot of the bag.
        nothing_there,
        /// What a player is told whose stack changed in their bag before it could be moved.
        stack_changed,
        /// What the field that narrows the bag says while nothing is typed in it.
        search_bag,
        /// What clears what narrows the bag.
        clear,
        /// What the bag's type picker is called.
        item_type,
        /// The entry of the bag's type picker that shows every type.
        all_types,
        /// An entry of the bag's type picker: the type `{category}` and how many stacks of it the bag holds, `{count}`.
        category_count(category: Text, count: Number),
        /// What the button that sorts the bag is called.
        sort,
        /// What the button that sorts the bag is called while a sort is on its way.
        sorting,
        /// What the menu of sorts says every sort does.
        sort_says,
        /// The sort that groups the bag by type.
        sort_by_kind,
        /// The sort that puts the rarest first.
        sort_by_rarity,
        /// The sort by name.
        sort_by_name,
        /// What the bag says when nothing in it matches the words `{words}`.
        nothing_matches(words: Text),
        /// What the bag says when nothing of the type `{category}` in it matches the words `{words}`.
        nothing_matches_of_type(words: Text, category: Text),
        /// What the bag says when it holds nothing of the type `{category}`.
        nothing_of_type(category: Text),
        /// What carrying a stack over a narrowed bag says.
        clear_to_arrange,
        /// What letting a carried stack go over an empty slot of the bag does.
        move_here,
        /// What letting a carried stack go over a stack of its item does: `{count}` of it join.
        join_some(count: Number),
        /// What the item card's action that lifts the stack it came from, to move it in the bag, is called.
        lift,
        /// What a lifted stack says over the bag: where it goes.
        place_lifted,
        /// What a player is told as items are moved for someone who has no bag.
        no_bag,
        /// How many more kinds of items, `{count}`, lie where a pile's plate can't name them all.
        more_kinds(count: Number),
        /// The name of each category of items.
        category(category: Text),
        /// The name of each category of items, of many of them.
        category_plural(category: Text),
        /// What a player is told as a step trades items with nobody to trade with.
        nobody_to_trade,
        /// What a player is told as a step equips an item with nobody to equip.
        nobody_to_equip,
        /// What a player is told as a step unequips an item with nobody to unequip.
        nobody_to_unequip,
        /// What a player is told as a step drops items with nobody to drop them.
        nobody_to_drop,
    }
}

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;

    use bevy_replication::AppReplicationExt;

    app.replicate_private::<Inventory>()
        .replicate::<DroppedItem>()
        .replicate::<Reservation>()
        .add_client_message::<UseItemRequest>()
        .add_client_message::<DropItemRequest>()
        .add_client_message::<SplitStackRequest>()
        .add_client_message::<MoveStackRequest>()
        .add_client_message::<SortBagRequest>()
        .add_mapped_client_message::<PickupRequest>()
        .add_server_message::<ItemShown>()
        .add_mapped_server_message::<ItemConsumed>()
        .add_mapped_server_message::<ItemsDropped>();
}

/// The bag of the player's character, on a client.
pub fn my_bag(world: &World) -> Option<&Inventory> {
    crate::systems::player::session::my_character(world)?.get::<Inventory>()
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Inventory {
    /// One entry for each slot of the bag, in the order the bag shows them. `None` is an empty
    /// slot, kept where it is so the stacks around it keep their places.
    pub slots: Vec<Option<ItemStack>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemStack {
    pub item: ItemId,
    pub count: u32,
}

/// The file form leaves a count of one out; the wire form always carries it, as a binary format
/// cannot tell an omitted field from a missing one.
#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
struct ItemStackRow {
    /// The item.
    item: ItemId,
    /// How many of it.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    #[schemars(transform = SchemaMark::Least.with(1))]
    count: u32,
}

impl Serialize for ItemStack {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return ItemStackRow {
                item: self.item,
                count: self.count,
            }
            .serialize(serializer);
        }
        (self.item, self.count).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ItemStack {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ItemStack, D::Error> {
        if deserializer.is_human_readable() {
            let ItemStackRow { item, count } = ItemStackRow::deserialize(deserializer)?;
            return Ok(ItemStack { item, count });
        }
        let (item, count) = <(ItemId, u32)>::deserialize(deserializer)?;
        Ok(ItemStack { item, count })
    }
}

impl JsonSchema for ItemStack {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ItemStack")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        ItemStackRow::json_schema(generator)
    }

    fn inline_schema() -> bool {
        true
    }
}

impl ItemStack {
    pub const fn new(item: ItemId, count: u32) -> ItemStack {
        ItemStack { item, count }
    }

    /// The stack laid in slots as full as a stack of its item holds, the full ones first.
    pub fn in_full_stacks(self, content: &Content) -> impl Iterator<Item = ItemStack> + use<> {
        let max = self.item.get(content).stack_max().max(1);
        let rest = self.count % max;
        std::iter::repeat_n(ItemStack::new(self.item, max), (self.count / max) as usize)
            .chain((rest > 0).then_some(ItemStack::new(self.item, rest)))
    }

    /// The stack in plain words, as `named` says it.
    pub fn describe(self, content: &Content) -> String {
        self.named().plain_words(content)
    }

    /// Whether the item is one that can't change hands.
    pub fn bound(self, content: &Content) -> bool {
        self.item.get(content).bound()
    }

    /// What a player is told whose stack can't change hands, in the game's words.
    pub fn bound_line(item: ItemId, content: &Content) -> LineText {
        messages::of(content)
            .item
            .bound(Mention::Item(item).span(content))
    }

    /// Whether every one of `stacks` can change hands, and if not, what the player is told of
    /// the first that can't.
    pub fn refuse_bound(stacks: &[ItemStack], content: &Content) -> Result<(), LineText> {
        match stacks.iter().find(|stack| stack.bound(content)) {
            Some(bound) => Err(ItemStack::bound_line(bound.item, content)),
            None => Ok(()),
        }
    }

    /// The stack as a line names it: how many, beside the item's icon and name.
    pub fn named(self) -> LineText {
        inline::InlineItem::from(self).into()
    }

    /// `stacks` as a sentence names them, one after another.
    pub fn listed(messages: &InterfaceMessages, stacks: &[ItemStack]) -> LineText {
        messages.listed(stacks.iter().map(|stack| stack.named()).collect())
    }

    /// `stacks` added up, as a cost or a recipe reads them.
    pub fn summed(stacks: &[ItemStack]) -> LineText {
        added(stacks.iter().map(|&stack| inline::InlineItem::from(stack)))
    }

    /// `stacks` added up by their icons alone, as a view whose players know the items by them
    /// shows a price.
    pub fn summed_by_icon(stacks: &[ItemStack]) -> LineText {
        added(
            stacks
                .iter()
                .map(|&stack| inline::InlineItem::from(stack).nameless()),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeRefusal {
    Missing(ItemStack),
    NoRoom { slots: u32 },
}

impl ExchangeRefusal {
    /// What the refusal tells the player: the item it is short of as the interface mentions one.
    pub fn line(self, content: &Content) -> LineText {
        match self {
            ExchangeRefusal::Missing(stack) => messages::of(content).item.needs_more(stack.named()),
            ExchangeRefusal::NoRoom { slots } => {
                messages::of(content).item.needs_slots(slots).into()
            }
        }
    }
}

impl Inventory {
    /// The bag of one who carries none: it holds nothing.
    pub fn empty() -> Inventory {
        Inventory { slots: Vec::new() }
    }

    /// A bag of `size` slots, every one of them empty.
    pub fn sized(size: u32) -> Inventory {
        Inventory {
            slots: vec![None; size as usize],
        }
    }

    /// The bag `owner` carries, or an empty one when they carry none.
    pub fn of(world: &World, owner: impl Into<Option<Entity>>) -> Inventory {
        owner
            .into()
            .and_then(|owner| world.get::<Inventory>(owner))
            .cloned()
            .unwrap_or_else(Inventory::empty)
    }

    /// How many slots the bag has, empty or not.
    pub fn size(&self) -> u32 {
        self.slots.len() as u32
    }

    /// The stack in slot `slot`, when it holds one.
    pub fn at(&self, slot: usize) -> Option<ItemStack> {
        self.slots.get(slot).copied().flatten()
    }

    /// Every stack the bag holds, with the slot it is in, in the bag's order.
    pub fn stacks(&self) -> impl Iterator<Item = (usize, ItemStack)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(slot, stack)| stack.map(|stack| (slot, stack)))
    }

    pub fn count(&self, item: ItemId) -> u32 {
        self.stacks()
            .filter(|(_, stack)| stack.item == item)
            .fold(0, |total, (_, stack)| total.saturating_add(stack.count))
    }

    /// How many of the stack in slot `slot` `stacks` take up, each item's count taken out of
    /// its slots in the bag's order.
    pub fn taken_from(&self, slot: u32, stacks: &[ItemStack]) -> u32 {
        let Some(held) = self.at(slot as usize) else {
            return 0;
        };
        let mut left: u32 = stacks
            .iter()
            .filter(|stack| stack.item == held.item)
            .map(|stack| stack.count)
            .sum();
        for (index, stack) in self.stacks() {
            if stack.item != held.item {
                continue;
            }
            let taken = left.min(stack.count);
            if index == slot as usize {
                return taken;
            }
            left -= taken;
        }
        0
    }

    pub fn slot_of(&self, item: ItemId) -> Option<usize> {
        self.stacks()
            .find(|(_, stack)| stack.item == item)
            .map(|(slot, _)| slot)
    }

    pub fn taken_slots(&self) -> u32 {
        self.stacks().count() as u32
    }

    pub fn free_slots(&self) -> u32 {
        self.size() - self.taken_slots()
    }

    pub fn is_full(&self) -> bool {
        self.free_slots() == 0
    }

    /// Splits `count` off the stack in `slot` into a stack of its own, in the first empty slot
    /// after it, or from the bag's start when none after it is. A split that would leave either
    /// stack empty changes nothing; one the bag has no slot for is refused.
    pub fn split(&mut self, slot: usize, count: u32) -> Result<(), ExchangeRefusal> {
        let whole = match self.at(slot) {
            Some(stack) if (1..stack.count).contains(&count) => stack,
            _ => return Ok(()),
        };
        let size = self.slots.len();
        let Some(into) = (1..size)
            .map(|step| (slot + step) % size)
            .find(|&at| self.slots[at].is_none())
        else {
            return Err(ExchangeRefusal::NoRoom { slots: 1 });
        };
        self.slots[slot] = Some(ItemStack::new(whole.item, whole.count - count));
        self.slots[into] = Some(ItemStack::new(whole.item, count));
        Ok(())
    }

    /// Takes each of `taken` out of the slot it names, leaving a slot it empties empty. Unless
    /// every slot holds what is taken from it, nothing is taken.
    pub fn take_out(&mut self, taken: &[SlotStack]) -> bool {
        let mut slots = self.slots.clone();
        for SlotStack { slot, stack } in taken {
            match slots.get_mut(*slot as usize).and_then(Option::as_mut) {
                Some(held)
                    if held.item == stack.item && (1..=held.count).contains(&stack.count) =>
                {
                    held.count -= stack.count;
                }
                _ => return false,
            }
        }
        self.slots = slots;
        self.clear_spent();
        true
    }

    /// Moves the stack in `from` to the slot `to`, as a drop in the bag does: an empty slot takes
    /// it, a stack of the same item takes as much as it has room for (what doesn't fit stays in
    /// `from`, and the two swap when it has no room at all), and any other stack swaps places
    /// with it. Refused when `from` no longer holds `item`, the item the player moved.
    pub fn move_stack(
        &mut self,
        content: &Content,
        from: usize,
        to: usize,
        item: ItemId,
    ) -> Result<(), StackChanged> {
        let Some(moved) = self.at(from).filter(|stack| stack.item == item) else {
            return Err(StackChanged);
        };
        if from == to || to >= self.slots.len() {
            return Ok(());
        }
        let room = match self.at(to) {
            Some(kept) if kept.item == item => {
                item.get(content).stack_max().saturating_sub(kept.count)
            }
            _ => 0,
        };
        if room == 0 {
            self.slots.swap(from, to);
            return Ok(());
        }
        let joined = moved.count.min(room);
        let kept = self.at(to).map_or(0, |kept| kept.count);
        self.slots[to] = Some(ItemStack::new(item, kept + joined));
        self.slots[from] =
            (moved.count > joined).then(|| ItemStack::new(item, moved.count - joined));
        Ok(())
    }

    /// Sorts the whole bag once by `by`: each item's stacks joined as far as a stack of it holds,
    /// then laid from the first slot on with no gaps between them.
    pub fn sort(&mut self, content: &Content, by: BagSort) {
        let held: Vec<ItemStack> = self.stacks().map(|(_, stack)| stack).collect();
        let mut stacks: Vec<ItemStack> = merged(&held)
            .into_iter()
            .flat_map(|whole| whole.in_full_stacks(content))
            .collect();
        let names = messages::of(content).locale.collator();
        stacks.sort_by(|a, b| by.order(content, &names, *a, *b));
        let size = self.slots.len();
        self.slots = stacks
            .into_iter()
            .map(Some)
            .chain(std::iter::repeat(None))
            .take(size)
            .collect();
    }

    /// Holds `count` of `item`, however many it held before, laid as new items are, as far as
    /// the bag has room.
    pub fn set_count(&mut self, content: &Content, item: ItemId, count: u32) {
        for slot in &mut self.slots {
            if slot.is_some_and(|stack| stack.item == item) {
                *slot = None;
            }
        }
        self.add(content, item, count);
    }

    pub fn exchange(
        &mut self,
        content: &Content,
        takes: &[ItemStack],
        gives: &[ItemStack],
    ) -> Result<(), ExchangeRefusal> {
        let mut next = self.clone();
        for take in merged(takes) {
            let held = next.count(take.item);
            if held < take.count {
                return Err(ExchangeRefusal::Missing(ItemStack::new(
                    take.item,
                    take.count - held,
                )));
            }
            next.remove(take);
        }
        let left: Vec<ItemStack> = gives
            .iter()
            .map(|give| ItemStack::new(give.item, next.add(content, give.item, give.count)))
            .filter(|left| left.count > 0)
            .collect();
        let slots: u32 = merged(&left)
            .into_iter()
            .map(|left| left.in_full_stacks(content).count() as u32)
            .sum();
        if slots > 0 {
            return Err(ExchangeRefusal::NoRoom { slots });
        }
        *self = next;
        Ok(())
    }

    /// Gives each of `stacks` that fits, tried on its own and in order, so one that finds no
    /// room never holds back the others.
    pub fn give_what_fits(&mut self, content: &Content, stacks: &[ItemStack]) -> Delivered {
        let mut delivered = Delivered::default();
        for &stack in stacks {
            match self.exchange(content, &[], &[stack]) {
                Ok(()) => delivered.kept.push(stack),
                Err(_) => delivered.sent.push(stack),
            }
        }
        delivered
    }

    pub fn take_up_to(&mut self, stacks: &[ItemStack]) {
        for stack in stacks {
            self.remove(*stack);
        }
    }

    /// Puts `count` of `item` in the bag: onto its stacks first, as far as they have room, then
    /// into the empty slots from the first on. How many found no room.
    fn add(&mut self, content: &Content, item: ItemId, mut count: u32) -> u32 {
        let stack_max = item.get(content).stack_max();
        for stack in self.slots.iter_mut().flatten() {
            if count == 0 {
                break;
            }
            if stack.item != item {
                continue;
            }
            let take = stack_max.saturating_sub(stack.count).min(count);
            stack.count += take;
            count -= take;
        }
        for slot in self.slots.iter_mut().filter(|slot| slot.is_none()) {
            if count == 0 {
                break;
            }
            let take = stack_max.min(count);
            *slot = Some(ItemStack::new(item, take));
            count -= take;
        }
        count
    }

    /// Takes as many of `stack` as the bag holds, from its last stacks back.
    fn remove(&mut self, stack: ItemStack) {
        let mut left = stack.count;
        for held in self
            .slots
            .iter_mut()
            .rev()
            .flatten()
            .filter(|held| held.item == stack.item)
        {
            let take = held.count.min(left);
            held.count -= take;
            left -= take;
        }
        self.clear_spent();
    }

    fn clear_spent(&mut self) {
        for slot in &mut self.slots {
            if slot.is_some_and(|stack| stack.count == 0) {
                *slot = None;
            }
        }
    }
}

/// Why a stack wasn't moved: the slot it was moved from no longer held it, the bag having
/// changed since the player saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackChanged;

impl StackChanged {
    pub fn line(self, content: &Content) -> LineText {
        messages::of(content).item.stack_changed().into()
    }
}

/// An order a whole bag is sorted in, each breaking its ties on the next thing it names, then
/// on the larger stack first.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    IntoStaticStr,
    VariantArray,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum BagSort {
    /// Category, then rarity from rarest, then name.
    Kind,
    /// Rarity from rarest, then category, then name.
    Rarity,
    /// Name, as the game's locale orders words.
    Name,
}

impl BagSort {
    fn order(
        self,
        content: &Content,
        names: &icu_collator::CollatorBorrowed<'static>,
        a: ItemStack,
        b: ItemStack,
    ) -> std::cmp::Ordering {
        let (one, other) = (a.item.get(content), b.item.get(content));
        let category = || a.item.category(content).cmp(&b.item.category(content));
        let rarity = || other.rarity.rank(content).cmp(&one.rarity.rank(content));
        let name = || names.compare(&one.name, &other.name);
        let by = match self {
            BagSort::Kind => category().then_with(rarity).then_with(name),
            BagSort::Rarity => rarity().then_with(category).then_with(name),
            BagSort::Name => name(),
        };
        by.then(a.item.cmp(&b.item)).then(b.count.cmp(&a.count))
    }
}

pub fn merged(stacks: &[ItemStack]) -> Vec<ItemStack> {
    let mut merged: Vec<ItemStack> = Vec::new();
    for stack in stacks {
        match merged
            .iter_mut()
            .find(|existing| existing.item == stack.item)
        {
            Some(existing) => existing.count = existing.count.saturating_add(stack.count),
            None => merged.push(*stack),
        }
    }
    merged
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Reservation {
    pub by: Option<ClientId>,
    pub at: Seconds,
}

impl Reservation {
    /// Who holds the claim at `now`, a claim lasting `lasts`.
    pub fn holder(&self, now: Seconds, lasts: Seconds) -> Option<ClientId> {
        self.by.filter(|_| now - self.at < lasts)
    }

    /// Whether `taker` may take what is reserved so: its holder, and whoever plays in a party
    /// with them. What is reserved for nobody is anyone's.
    pub fn allows(&self, taker: &DropTaker) -> bool {
        self.by
            .is_none_or(|by| taker.client == Some(by) || taker.party.contains(&by))
    }
}

/// Who would take a drop: the client that plays a character, and the clients playing the
/// characters of its party, whose drops are open to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropTaker {
    pub client: Option<ClientId>,
    pub party: Vec<ClientId>,
}

impl DropTaker {
    pub fn of(world: &World, character: Entity) -> DropTaker {
        DropTaker {
            client: world.get::<PlayedBy>(character).map(|by| by.client),
            party: party::companions(world, character),
        }
    }

    /// The player of this client.
    pub fn me(world: &World) -> DropTaker {
        let me = crate::systems::player::session::me(world);
        DropTaker {
            client: crate::systems::player::session::my_id(world),
            party: me.map_or_else(Vec::new, |me| party::companions(world, me)),
        }
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DroppedItem {
    pub item: ItemId,
    pub count: u32,
    /// When it will be gone, by the server's clock.
    pub until: UnixMillis,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct UseItemRequest {
    pub slot: u32,
}

/// Tells a client to show its player the card of an item.
#[derive(Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ItemShown {
    pub item: ItemId,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DropItemRequest {
    pub slot: u32,
}

/// Some of what a slot of the bag holds: `stack.count` of the stack in `slot`.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotStack {
    pub slot: u32,
    pub stack: ItemStack,
}

/// Splits `count` off the stack in the bag's slot `slot`, into a stack of its own in the next
/// empty slot.
#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SplitStackRequest {
    pub slot: u32,
    pub count: u32,
}

/// Moves the stack in the bag's slot `from` to its slot `to`, as `Inventory::move_stack` does.
/// `item` is what the player saw in `from`: the move is refused when it holds something else.
#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MoveStackRequest {
    pub from: u32,
    pub to: u32,
    pub item: ItemId,
}

/// Sorts the whole bag once, in the order `by`.
#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SortBagRequest {
    pub by: BagSort,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct PickupRequest {
    #[entities]
    #[schemars(with = "u64")]
    pub target: Entity,
}

#[derive(Message, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct ItemConsumed {
    pub item: ItemId,
    #[entities]
    pub actor: Entity,
}

#[derive(Message, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct ItemsDropped {
    #[entities]
    pub items: Vec<Entity>,
    pub from: StoreyPos,
}

pub type ItemId = ContentId<ItemDef>;

/// The pixels of an item's icon: as many as a slot draws it in, so it shows there pixel for pixel.
pub const ICON_SIZE: (u32, u32) = (
    ui::controls::SLOT_ICON as u32,
    ui::controls::SLOT_ICON as u32,
);
/// The pixels of an item's card art, painted for the item alone.
pub const CARD_SIZE: (u32, u32) = (256, 180);

behaving! {
lasts "While equipped";
/// A thing a character carries, wears or uses: its pictures, its sounds, what sort of thing it is
/// and what it does. What it leaves out of how it is worn, looks and sounds is its category's to
/// say.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemDef {
    /// The item's name, as players see it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The picture shown in a slot.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub icon: ImageRef,
    /// The large art on its card.
    #[schemars(transform = SchemaMark::Blank.with("the icon"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<ImageRef>,
    /// What sort of item it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub category: ItemSort,
    /// How rare it is. Colours its name and its card.
    pub rarity: ItemRarityId,
    /// The prop it is on the ground and in the hand.
    #[schemars(transform = SchemaMark::Blank.with("its category's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<PropId>,
    /// The sounds it makes as it is handled.
    #[schemars(transform = SchemaMark::Blank.with("its category's"))]
    #[schemars(transform = DefaultFor::new("category", MATERIAL).marked())]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sounds: Option<ItemSoundsId>,
    /// A line of story at the foot of its card.
    #[schemars(transform = SchemaMark::Blank.with("no story"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    pub flavour: Option<GameText>,
    /// How many lie in one slot.
    #[schemars(transform = SchemaMark::Blank.with("1"))]
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    stack: Option<u32>,
    /// Whether it is currency: a slot holds any number of it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub money: bool,
    /// Whether it stays with whoever has it.
    #[schemars(extend("default" = Bound::default()))]
    #[serde(default, skip_serializing_if = "Bound::is_no")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(serde_json::json!(Bound::Yes)))]
    pub bound: Bound,
    /// What kind of harm a blow with it does.
    #[schemars(transform = SchemaMark::NoneSaid.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("its category's"))]
    #[serde(
        default,
        deserialize_with = "serial::said",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = SchemaMark::Part.with(true))]
    damage_type: Option<Option<DamageTypeId>>,
    /// How its wearer stands and moves while it is in hand.
    #[schemars(transform = SchemaMark::Blank.with("its category's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    stance: Option<StanceId>,
    /// Skills its wearer knows while it is on.
    #[schemars(transform = SchemaMark::Blank.with("its category's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Teaches")]
    skills: Option<Vec<SkillId>>,
    /// Who may wear it, asked of whoever would.
    #[schemars(transform = SchemaMark::Blank.with("anyone"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Available to")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(transform = SchemaMark::Condition.with(true))]
    pub requires: Option<YesNoFormula>,
    /// Used, it uses this skill, at its first rank, whether its user learned the skill or not.
    #[schemars(transform = SchemaMark::Blank.with("no skill"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Uses a skill")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub uses_skill: Option<SkillId>,
    /// What of it is seen on whoever wears it, one entry a body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(title = "Worn look")]
    looks: Vec<LookDef>,
    /// How it sits in the hand.
    #[schemars(extend("default" = Grip::default()))]
    #[serde(default, skip_serializing_if = "Grip::is_identity")]
    grip: Grip,
    /// Whether one of it goes with each use, before the first step of what it does when used.
    pub used_up: bool,
}
}

/// The word for the sort of what is neither worn nor held, which no category may be named.
pub const MATERIAL: &str = "material";

/// What sort of thing an item is: in a file `material`, or the category of equipment it is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemSort {
    Material,
    Equipment(EquipmentCategoryId),
}

impl ItemSort {
    /// The category of equipment, for what is worn or held.
    pub fn equipment(self) -> Option<EquipmentCategoryId> {
        match self {
            ItemSort::Material => None,
            ItemSort::Equipment(category) => Some(category),
        }
    }
}

impl Serialize for ItemSort {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ItemSort::Material => serializer.serialize_str(MATERIAL),
            ItemSort::Equipment(category) => category.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ItemSort {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ItemSort, D::Error> {
        let word = String::deserialize(deserializer)?;
        if word == MATERIAL {
            return Ok(ItemSort::Material);
        }
        EquipmentCategoryId::deserialize(serde::de::IntoDeserializer::into_deserializer(word))
            .map(ItemSort::Equipment)
    }
}

impl JsonSchema for ItemSort {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ItemSort")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        #[derive(JsonSchema)]
        #[serde(rename_all = "snake_case")]
        #[schemars(transform = called(&[(MATERIAL, "Not worn or held")]))]
        #[expect(dead_code, reason = "only its schema is read")]
        enum Unworn {
            Material,
        }
        #[derive(JsonSchema)]
        #[serde(untagged)]
        #[expect(dead_code, reason = "only its schema is read")]
        enum Sort {
            Unworn(Unworn),
            #[schemars(title = "Equipment")]
            Equipment(EquipmentCategoryId),
        }
        Sort::json_schema(generator)
    }
}

/// Whether an item stays with whoever has it: it can't be dropped, traded, mailed or sold.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    IntoStaticStr,
    VariantArray,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
)]
#[schemars(transform = called(&[("no", "no"), ("yes", "yes"), ("quest_item", "a quest item")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Bound {
    #[default]
    No,
    Yes,
    /// Bound, and shown as something a quest needs.
    QuestItem,
}

impl Bound {
    fn is_no(&self) -> bool {
        *self == Bound::No
    }
}

impl ContentFile for ItemDef {
    const TABLE: &'static str = "item";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        self.grip.check("/grip", cx);
        for (index, look) in self.looks.iter().enumerate() {
            if look.size.is_some() {
                cx.error(
                    format!("/looks/{index}/size"),
                    "sizes its wearer",
                    "a size",
                    "no size, since what is worn doesn't change its wearer's",
                );
            }
        }
        if let Some(stack) = self.stack {
            cx.at_least("/stack", stack, 1, "items");
            if self.money {
                cx.error(
                    "/stack",
                    "money that stacks",
                    stack,
                    "no stack beside money, a slot of which has no limit",
                );
            }
        }
        if let (Some(_), Some(_)) = (self.uses_skill, self.category.equipment()) {
            cx.error(
                "/uses_skill",
                "uses a skill while equipped",
                &self.name,
                "a material: using something worn or held puts it on",
            );
        }
    }
}

/// Refuses what an item states that its category leaves without a meaning, and an item nothing
/// says the look or the sounds of.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, item) in loading.rows::<ItemDef>(&content) {
        let mut check = RowCheck::default();
        let category = item.category.equipment().map(|id| id.get(&content));
        let held = category.and_then(|category| category.held);
        let mut out_of_place =
            |pointer: &str, stated: bool, fits: bool, rule: &'static str, of: &str| {
                if stated && !fits {
                    check.error(pointer, rule, id.path(&content), of);
                }
            };
        out_of_place(
            "/grip",
            !item.grip.is_identity(),
            held.is_some(),
            "not held",
            "a category that is held",
        );
        out_of_place(
            "/stance",
            item.stance.is_some(),
            held.is_some(),
            "not held",
            "a category that is held",
        );
        out_of_place(
            "/damage_type",
            item.damage_type.is_some(),
            held == Some(HeldAs::Hand),
            "not held",
            "a category held in the hand",
        );
        out_of_place(
            "/skills",
            item.skills.is_some(),
            category.is_some(),
            "not worn",
            "a category that is worn or held",
        );
        out_of_place(
            "/looks",
            !item.looks.is_empty(),
            category.is_some_and(|category| category.slot.is_some()),
            "not worn",
            "a category with a slot",
        );
        let used = has_trigger::<WhenUsed>(&content, &item.script, &item.routines);
        out_of_place(
            "/uses_skill",
            item.uses_skill.is_some(),
            !used,
            "uses a skill and used",
            "one of the two: using it uses the skill, and its script would never run",
        );
        if let Some(requires) = &item.requires
            && let Err(fault) = condition::check_stated(&content, requires)
        {
            check.error("/requires", fault.rule, "the condition", fault.expected);
        }
        for (pointer, field, wanted, lacks) in [
            ("/look", "look", "a look", item.look(&content).is_none()),
            (
                "/sounds",
                "sounds",
                "sounds",
                item.sounds(&content).is_none(),
            ),
        ] {
            if lacks {
                check.gap(
                    pointer,
                    format!("{} has no {field}", item.name),
                    format!("{wanted}, from itself or its category"),
                );
            }
        }
        loading.row_errors(id, check);
        if used && category.is_some() {
            let problem = ContentProblem::new(
                "never used",
                id.path(&content),
                "a script for its use on a material: using something worn or held puts it on",
            );
            loading.row_warning(id, "/script", problem);
        }
        if !used && item.used_up && loading.says(&content, id, "/used_up") {
            let problem = ContentProblem::new(
                "does nothing with used_up",
                id.path(&content),
                "used_up only beside a script for its use",
            );
            loading.row_error(id, "/used_up", problem);
        }
    }
}

/// Every item's icon and card art are the size their slots and cards draw.
pub fn check_pictures(loading: &mut Loading) {
    let content = loading.content();
    let sizes = content.built::<ImageSizes>();
    for (id, item) in loading.rows::<ItemDef>(&content) {
        let mut check = RowCheck::default();
        for (field, picture, wanted) in [
            ("/icon", Some(&item.icon), ICON_SIZE),
            ("/art", item.art.as_ref(), CARD_SIZE),
        ] {
            if let Some(picture) = picture
                && let Some(&size) = sizes.0.get(picture.as_str())
                && size != wanted
            {
                check.error(
                    field,
                    "wrong size",
                    format!("{} × {} pixels", size.0, size.1),
                    format!("{} × {} pixels", wanted.0, wanted.1),
                );
            }
        }
        loading.row_errors(id, check);
    }
}

/// Every look of a worn item is of a body that has the item's slot, one look a body, and is one
/// that body can wear.
pub fn check_looks(loading: &mut Loading) {
    let content = loading.content();
    for (id, item) in loading.rows::<ItemDef>(&content) {
        let Some(Wear::Worn { slot, looks }) = item.wear(&content) else {
            continue;
        };
        let mut check = RowCheck::default();
        let mut bodies = std::collections::BTreeSet::new();
        for (index, look) in looks.iter().enumerate() {
            let at = format!("/looks/{index}");
            look.check(&content, &at, &mut check);
            let Some(body) = look.laid(&content).map(|look| look.body) else {
                continue;
            };
            let name = body.name(&content);
            if !bodies.insert(body) {
                check.error(
                    format!("{at}/body"),
                    "body twice",
                    format!("two looks for {name}"),
                    "one look for each body",
                );
            }
            let slots = &body.get(&content).slots;
            if !slots.contains(slot) {
                let mut problem = rigging::unknown("slot", slot.as_str(), slots);
                problem.found = format!("{name} has no slot {slot}");
                check.problem(format!("{at}/body"), problem);
            }
        }
        loading.row_errors(id, check);
    }
}

impl NamedContent for ItemDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl BehavingRow for ItemDef {
    const OWNER: RunnerKind = ITEM_RUNNER;

    fn behaviour(&self) -> Behaviour {
        ItemDef::behaviour(self)
    }

    fn facts(&self, _: &Content, _: ItemId) -> Facts {
        if self.used_up {
            Facts::default().with(UsedUp)
        } else {
            Facts::default()
        }
    }
}

/// What an item is to a player, as the bag groups items.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    IntoStaticStr,
    VariantArray,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ItemCategory {
    Consumable,
    Equipment,
    Material,
    Currency,
}

impl ItemCategory {
    /// Its name, as the game's messages give it.
    pub fn named(self, messages: &ItemMessages) -> String {
        messages.category(<&'static str>::from(self))
    }
}

/// The names of the fields that are read through what the item's category gives, so that a page can
/// tell of each what the item states itself.
impl ItemDef {
    pub const LOOK: &'static str = field_name!(ItemDef, look);
    pub const SOUNDS: &'static str = field_name!(ItemDef, sounds);
    pub const GRIP: &'static str = field_name!(ItemDef, grip);
    pub const LOOKS: &'static str = field_name!(ItemDef, looks);
    pub const DAMAGE_TYPE: &'static str = field_name!(ItemDef, damage_type);
    pub const STANCE: &'static str = field_name!(ItemDef, stance);
    pub const SKILLS: &'static str = field_name!(ItemDef, skills);
    pub const STACK: &'static str = field_name!(ItemDef, stack);
}

impl ItemDef {
    pub fn stack_max(&self) -> u32 {
        if self.money {
            u32::MAX
        } else {
            self.stack.unwrap_or(1)
        }
    }

    pub fn bound(&self) -> bool {
        self.bound != Bound::No
    }

    /// The prop it is, its own or its category's.
    pub fn look(&self, content: &Content) -> Option<PropId> {
        self.look_as(self.of_category(content))
    }

    /// The prop it is where `category` is the category it is of.
    pub fn look_as(&self, category: Option<&EquipmentCategoryDef>) -> Option<PropId> {
        self.look.or(category.and_then(|category| category.look))
    }

    /// How it sounds as it is handled, by its own word or its category's.
    pub fn sounds<'c>(&self, content: &'c Content) -> Option<&'c ItemSoundsDef> {
        let sounds = self
            .sounds
            .or_else(|| Some(self.of_category(content)?.sounds))?;
        Some(sounds.get(content))
    }

    /// The skills it teaches while it is worn or held.
    pub fn grants<'a>(&'a self, content: &'a Content) -> &'a [SkillId] {
        match (&self.skills, self.of_category(content)) {
            (Some(own), Some(_)) => own,
            (None, Some(category)) => &category.skills,
            (_, None) => &[],
        }
    }

    /// The skills it says it teaches: none where it teaches its category's.
    pub fn own_skills(&self) -> Option<&[SkillId]> {
        self.skills.as_deref()
    }

    /// Has it teach `skills` in place of its category's, or its category's again.
    pub fn teach(&mut self, skills: Option<Vec<SkillId>>) {
        self.skills = skills;
    }

    /// How the item is worn, when it is equipment.
    pub fn wear<'a>(&'a self, content: &'a Content) -> Option<Wear<'a>> {
        self.wear_as(self.of_category(content)?)
    }

    /// How the item is worn as one of `category`.
    pub fn wear_as<'a>(&'a self, category: &'a EquipmentCategoryDef) -> Option<Wear<'a>> {
        let stance = || self.stance.or(category.stance);
        Some(match (category.held, &category.slot) {
            (Some(HeldAs::Hand), _) => Wear::Held {
                stance: stance()?,
                grip: &self.grip,
                damage: self.damage_type.unwrap_or(category.damage_type),
            },
            (Some(HeldAs::Tool), _) => Wear::Tool {
                work: category.work,
                stance: stance()?,
                grip: &self.grip,
            },
            (None, slot) => Wear::Worn {
                slot: slot.as_ref()?,
                looks: &self.looks,
            },
        })
    }

    pub fn grip_by(&mut self, grip: Grip) {
        self.grip = grip;
    }

    fn of_category<'c>(&self, content: &'c Content) -> Option<&'c EquipmentCategoryDef> {
        self.category
            .equipment()
            .map(|category| category.get(content))
    }
}

impl ItemId {
    /// What using the item comes to.
    pub fn kind(self, content: &Content) -> ItemKind<'_> {
        let def = self.get(content);
        let used = || has_trigger::<WhenUsed>(content, &def.script, &def.routines);
        match def.wear(content) {
            Some(wear) => ItemKind::Equipment(wear),
            None if def.uses_skill.is_some() || used() => ItemKind::Usable {
                skill: def.uses_skill,
            },
            None => ItemKind::Resource,
        }
    }

    pub fn category(self, content: &Content) -> ItemCategory {
        if self.get(content).money {
            return ItemCategory::Currency;
        }
        match self.kind(content) {
            ItemKind::Usable { .. } => ItemCategory::Consumable,
            ItemKind::Equipment(_) => ItemCategory::Equipment,
            ItemKind::Resource => ItemCategory::Material,
        }
    }
}

/// What using an item comes to: it is put on, it does something, or it is only carried.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemKind<'a> {
    Equipment(Wear<'a>),
    Usable {
        /// The skill it uses. Without one, a use raises `used` on the item's own scripts.
        skill: Option<SkillId>,
    },
    /// A material, with no use of its own.
    Resource,
}

/// How an item is worn: held in a hand, putting its wearer in a stance and hanging from the hand by
/// its grip, worn in one of the body's slots, laying the pieces of its look for the
/// wearer's body over it, or kept in the tool slot. A worn item with no look for the wearer's body
/// counts all the same, and is never drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wear<'a> {
    Held {
        /// How its wearer stands and moves while holding it.
        stance: StanceId,
        grip: &'a Grip,
        /// The damage type the blows of whoever holds it are made of, where a skill deals what
        /// the weapon held does.
        damage: Option<DamageTypeId>,
    },
    /// Worn on the body.
    Worn {
        slot: &'a EquipmentSlot,
        looks: &'a [LookDef],
    },
    /// Kept in the tool slot, and in the hand its stance names only while its wearer works with it.
    Tool {
        /// The work it does.
        work: Option<WorkId>,
        stance: StanceId,
        grip: &'a Grip,
    },
}

/// How a held thing sits in the hand: nothing to change for one whose handle is at its origin with
/// its length along its second axis, its face, where it has one, along its third, and the edge that
/// leads a blow along its first.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = crate::core::content::laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct Grip {
    /// How far it is moved from where the hand would hold it: across, along and out of the hand.
    #[schemars(transform = SchemaMark::Blank.with("where the hand holds it"))]
    #[schemars(extend("default" = LocalOffset::default()))]
    #[serde(default, skip_serializing_if = "LocalOffset::is_zero")]
    pub offset: LocalOffset,
    /// How it is turned in the hand: over, round its length, then aside.
    #[schemars(transform = SchemaMark::Blank.with("as it stands"))]
    #[schemars(extend("default" = LocalTurn::default()))]
    #[serde(default, skip_serializing_if = "LocalTurn::is_zero")]
    pub turn: LocalTurn,
    /// Which way it looks the same mirrored. The other hand holds it turned over that way.
    #[schemars(extend("default" = PropAxis::default()))]
    #[serde(default, skip_serializing_if = "PropAxis::is_z")]
    #[schemars(title = "Mirrored across")]
    pub symmetry: PropAxis,
    /// How the hand carries it.
    #[schemars(transform = SchemaMark::Blank.with("in the closed fist"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Held")]
    pub hold: Option<PropHold>,
}

/// How a hand carries a thing other than in its closed fist.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, EnumDiscriminants)]
#[strum_discriminants(name(PropHoldKind), derive(VariantArray, IntoStaticStr))]
#[serde(rename_all = "snake_case")]
pub enum PropHold {
    /// On the arm, as a shield is.
    #[schemars(title = "Strapped to the arm")]
    Strapped(KeptOff),
    /// Hanging straight down from the hand, as a lantern does from its ring.
    #[schemars(title = "Hanging")]
    Hangs(KeptOff),
    /// In the closed fist of a hand held steady, as a torch is.
    #[schemars(title = "Steady in the fist")]
    Steady(Steady),
}

/// Where a hand that carries something is kept off the chest, if it is.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = crate::core::content::laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct KeptOff {
    /// Where the hand rests off the chest: outward, up and ahead.
    #[schemars(transform = SchemaMark::Blank.with("the hand goes where the clip takes it"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Start.with(serde_json::json!([0.3, 0.0, 0.3])))]
    #[schemars(title = "Kept off the chest")]
    pub at: Option<[Meters; 3]>,
    /// How often the hand swings back and forth when let go.
    #[schemars(transform = SchemaMark::Blank.with("no spring"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Swings")]
    pub hz: Option<Hertz>,
    /// How much of each swing it loses, from none at 0 to all at 1.
    #[schemars(transform = SchemaMark::Blank.with("no spring"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
}

/// A hand kept at its resting place off the chest while the body stands and neither attacks nor
/// lies dead, whatever the body's clips swing the arm through, following the chest there on a
/// spring.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = crate::core::content::laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct Steady {
    /// Where the hand rests off the chest: outward, up and ahead.
    #[schemars(transform = SchemaMark::Start.with(serde_json::json!([0.3, 0.0, 0.3])))]
    #[schemars(title = "Kept off the chest")]
    pub at: [Meters; 3],
    /// How often the hand swings back and forth when let go.
    #[schemars(transform = SchemaMark::Start.with(1.5))]
    #[schemars(title = "Swings")]
    pub hz: Hertz,
    /// How much of each swing it loses, from none at 0 to all at 1.
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub damping: f32,
}

/// An axis of a prop's own frame.
#[derive(
    JsonSchema,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    VariantArray,
    IntoStaticStr,
)]
#[schemars(transform = called(&[("x", "side to side"), ("y", "end to end"), ("z", "front to back")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PropAxis {
    X,
    Y,
    #[default]
    Z,
}

impl<'a> Wear<'a> {
    /// What it is worn as: in a hand, as a tool, or on its slot by the slot's name.
    pub fn named(self, messages: &'a ItemMessages) -> &'a str {
        match self {
            Wear::Held { .. } => messages.hand(),
            Wear::Worn { slot, .. } => slot.as_str(),
            Wear::Tool { .. } => messages.tool(),
        }
    }

    /// The stance a hand showing the item puts its wearer in and how the item sits in that hand,
    /// when a hand can show it.
    pub fn grasp(self) -> Option<(StanceId, &'a Grip)> {
        match self {
            Wear::Held { stance, grip, .. } | Wear::Tool { stance, grip, .. } => {
                Some((stance, grip))
            }
            Wear::Worn { .. } => None,
        }
    }

    /// The work the item is a tool for, when it is one.
    pub fn work(self) -> Option<WorkId> {
        match self {
            Wear::Tool { work, .. } => work,
            Wear::Held { .. } | Wear::Worn { .. } => None,
        }
    }
}

impl Grip {
    pub fn is_identity(&self) -> bool {
        *self == Grip::default()
    }

    /// The rules a grip stated at `at` follows that its schema can't state.
    pub fn check(&self, at: &str, cx: &mut RowCheck) {
        let (kind, hz, damping) = match self.hold {
            None => return,
            Some(PropHold::Steady(steady)) => ("steady", Some(steady.hz), Some(steady.damping)),
            Some(hold @ (PropHold::Strapped(kept) | PropHold::Hangs(kept))) => {
                let kind = match hold {
                    PropHold::Strapped(_) => "strapped",
                    _ => "hangs",
                };
                let sprung = kept.hz.is_some() && kept.damping.is_some();
                if kept.at.is_some() && !sprung {
                    cx.error(
                        format!("{at}/hold/{kind}/at"),
                        "no spring",
                        "a hand kept off the chest without a spring",
                        "a spring too: how often it swings, and how much of each swing it loses",
                    );
                }
                (kind, kept.hz, kept.damping)
            }
        };
        if let Some(hz) = hz {
            let at = format!("{at}/hold/{kind}/hz");
            cx.range(at, hz.0, f32::EPSILON, f32::MAX, "times a second, from");
        }
        if let Some(damping) = damping {
            let at = format!("{at}/hold/{kind}/damping");
            cx.range(at, damping, 0.0, 1.0, "a share of each swing, from");
        }
    }
}

impl PropAxis {
    pub fn is_z(&self) -> bool {
        *self == PropAxis::Z
    }
}

impl PropHold {
    /// How it has the hand held steady, if it does.
    pub fn steady(self) -> Option<Steady> {
        match self {
            PropHold::Steady(steady) => Some(steady),
            PropHold::Strapped(KeptOff { at, hz, damping })
            | PropHold::Hangs(KeptOff { at, hz, damping }) => Some(Steady {
                at: at?,
                hz: hz?,
                damping: damping?,
            }),
        }
    }
}

/// One line of a drop table: `count` of `item`, every time or `chance` of the times.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Item")]
pub struct DropRow {
    /// The item dropped.
    pub item: ItemId,
    /// How many drop together.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub count: u32,
    /// How often it drops.
    #[schemars(transform = SchemaMark::Blank.with("100"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chance: Option<Percent>,
}

impl DropRow {
    /// A row that gives `stack` every time.
    pub fn certain(stack: ItemStack) -> DropRow {
        DropRow {
            item: stack.item,
            count: stack.count,
            chance: None,
        }
    }

    pub fn of(item: ItemId) -> DropRow {
        DropRow {
            item,
            count: 1,
            chance: None,
        }
    }

    /// What the row drops this time: its whole count or nothing.
    pub fn rolled(&self, rng: &mut Rng) -> Option<ItemStack> {
        self.chance
            .is_none_or(|chance| chance.rolled(rng))
            .then_some(self.whole())
    }

    /// What the row drops when it does.
    pub fn whole(&self) -> ItemStack {
        ItemStack::new(self.item, self.count)
    }
}

pub fn use_item(world: &mut World) {
    player_requests::<UseItemRequest>(world, RequestNeeds::Command, |world, player, request| {
        use_slot(world, player, request.slot as usize)
    });
}

pub fn bag_slot(world: &World, actor: Entity, item: ItemId) -> Result<usize, LineText> {
    world
        .get::<Inventory>(actor)
        .and_then(|inventory| inventory.slot_of(item))
        .ok_or_else(|| {
            let content = world.resource::<Content>();
            messages::of(content)
                .item
                .not_in_bag(Mention::Item(item).span(content))
        })
}

fn use_slot(world: &mut World, actor: Entity, slot: usize) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    let item = world
        .get::<Inventory>(actor)
        .and_then(|inventory| inventory.at(slot).map(|stack| stack.item))
        .ok_or_else(|| LineText::from(messages::of(&content).item.nothing_there()))?;
    let leaves =
        skill::item_skill(&content, item).is_some_and(|skill| mount::left_by(world, actor, skill));
    if !leaves {
        mount::seat::act(world, actor, Attempt::Item)?;
    }
    match item.kind(&content) {
        ItemKind::Equipment(_) => equipment::equip(world, actor, slot, None),
        ItemKind::Usable { skill: Some(skill) } => skill::use_skill(
            world,
            actor,
            skill,
            SkillAim::None,
            skill::SkillUseWay::Once,
        ),
        ItemKind::Usable { skill: None } => {
            announce_consumed(world, actor, item);
            raise(world, item, EventKind::of::<Used>(), actor);
            Ok(())
        }
        ItemKind::Resource => Ok(()),
    }
}

pub fn raise(world: &mut World, item: ItemId, kind: EventKind, actor: Entity) {
    world.resource_mut::<Instances>().raise(
        Owner::Row(ITEM_RUNNER, item.raw()),
        kind,
        Some(actor),
        Vec::new(),
        |_| true,
    );
}

pub fn drop_item(world: &mut World) {
    let content = world.resource::<Content>().clone();
    player_requests::<DropItemRequest>(world, RequestNeeds::Command, |world, player, request| {
        let slot = request.slot as usize;
        let removed = match world.get_mut::<Inventory>(player) {
            Some(mut inventory)
                if inventory
                    .at(slot)
                    .is_some_and(|stack| !stack.bound(&content)) =>
            {
                inventory.slots[slot].take()
            }
            _ => None,
        };
        if let Some(stack) = removed {
            scatter_drop(world, player, &[(stack.item, stack.count)], None, None);
        }
        Ok(())
    });
}

/// Splits, moves and sorts the stacks of their bag as each player asks. A bag is its
/// character's to arrange whatever else they are doing, so nothing holds these back.
pub fn arrange_stacks(world: &mut World) {
    let content = world.resource::<Content>().clone();
    player_requests::<SplitStackRequest>(world, RequestNeeds::Nothing, |world, player, request| {
        match world.get_mut::<Inventory>(player) {
            Some(mut inventory) => inventory
                .split(request.slot as usize, request.count)
                .map_err(|refusal| refusal.line(&content)),
            None => Ok(()),
        }
    });
    player_requests::<MoveStackRequest>(world, RequestNeeds::Nothing, |world, player, request| {
        match world.get_mut::<Inventory>(player) {
            Some(mut inventory) => inventory
                .move_stack(
                    &content,
                    request.from as usize,
                    request.to as usize,
                    request.item,
                )
                .map_err(|changed| changed.line(&content)),
            None => Ok(()),
        }
    });
    player_requests::<SortBagRequest>(world, RequestNeeds::Nothing, |world, player, request| {
        if let Some(mut inventory) = world.get_mut::<Inventory>(player) {
            inventory.sort(&content, request.by);
        }
        Ok(())
    });
}

pub fn pickup_request(world: &mut World) {
    player_requests::<PickupRequest>(
        world,
        RequestNeeds::Free(Attempt::PickUp),
        |world, player, request| {
            let target = request.target;
            if world.get::<DroppedItem>(target).is_some()
                && visibility::in_sight(world, player, target)
            {
                reach::intend(world, player, ReachTarget::Actor(target), ReachAct::Pickup);
            }
            Ok(())
        },
    );
}

/// The item nearest `point` within a click's reach of it that the player may take.
pub fn pickable_at(world: &mut World, point: Pos<Meters>) -> Option<Entity> {
    let me = DropTaker::me(world);
    dropped_at(world, point, |reservation| takeable(reservation, &me))
}

/// The item nearest `point` within a click's reach of it, whoever may take it.
pub fn lying_at(world: &mut World, point: Pos<Meters>) -> Option<Entity> {
    dropped_at(world, point, |_| true)
}

fn dropped_at(
    world: &mut World,
    point: Pos<Meters>,
    wanted: impl Fn(Option<&Reservation>) -> bool,
) -> Option<Entity> {
    let reach = world.resource::<GameSettings>().drops.click_reach;
    world
        .query::<(Entity, &Position, &DroppedItem, Option<&Reservation>)>()
        .iter(world)
        .filter(|(_, at, _, reservation)| at.pos.distance(point) <= reach && wanted(*reservation))
        .min_by(|a, b| {
            a.1.pos
                .distance(point)
                .0
                .total_cmp(&b.1.pos.distance(point).0)
        })
        .map(|(entity, ..)| entity)
}

/// Whether `taker` may take a dropped item reserved as `reservation` says: anyone may take
/// what is reserved for nobody.
pub fn takeable(reservation: Option<&Reservation>, taker: &DropTaker) -> bool {
    reservation.is_none_or(|reservation| reservation.allows(taker))
}

pub fn pickups(world: &mut World, intents: &mut reach::Intents) {
    for (player, target) in reach::intending(world, intents, ReachAct::Pickup) {
        let reach = world.resource::<GameSettings>().drops.pickup_reach;
        match reach::pursue(world, player, reach) {
            Pursuit::Approaching => {}
            Pursuit::Lost => reach::forget(world, player),
            Pursuit::Arrived => {
                collect(world, player, target);
                reach::forget(world, player);
            }
        }
    }
}

pub fn expire_drops(world: &mut World, drops: &mut QueryState<(Entity, &DroppedItem)>) {
    let now = world.resource::<WallClock>().now;
    let stale: Vec<Entity> = drops
        .iter(world)
        .filter(|(_, dropped)| dropped.until <= now)
        .map(|(entity, _)| entity)
        .collect();
    for entity in stale {
        world.entity_mut(entity).despawn();
    }
}

pub fn reserve(world: &mut World, npc: Entity, attacker: Entity, now: Seconds) {
    let Some(account) = world.get::<PlayedBy>(attacker).map(|owner| owner.client) else {
        return;
    };
    if world.get::<Npc>(npc).is_none() {
        return;
    }
    let claim = world.get::<Reservation>(npc).is_none_or(|reservation| {
        reservation
            .holder(now, world.resource::<GameSettings>().claims_last)
            .is_none_or(|by| by == account)
    });
    if claim {
        world.entity_mut(npc).insert(Reservation {
            by: Some(account),
            at: now,
        });
    }
}

pub fn scatter_drop(
    world: &mut World,
    source: Entity,
    drops: &[(ItemId, u32)],
    reserved_by: Option<ClientId>,
    presence: Option<Presence>,
) {
    let Some(from) = standing(world, source) else {
        return;
    };
    let Some(area_id) = world.get::<AreaTag>(source).map(|tag| tag.area) else {
        return;
    };
    scatter_at(world, from, area_id, drops, reserved_by, presence, None);
}

/// Scatters `drops` round `from`, on the storey it is on.
pub fn scatter_at(
    world: &mut World,
    from: StoreyPos,
    area_id: AreaId,
    drops: &[(ItemId, u32)],
    reserved_by: Option<ClientId>,
    presence: Option<Presence>,
    life: Option<Seconds>,
) {
    if drops.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    let waits = world.resource::<NoFrames>().clone();
    let area = area::load(&content, area_id).whole(waits.off());
    let ground = area.walk_on(from.storey, false);
    let settings = content.built::<GameSettings>().drops;
    let scatter = settings.scatter;
    let now = time::uptime(world);
    let until = world
        .resource::<WallClock>()
        .now
        .after(life.unwrap_or(settings.last));
    let count = drops.len();
    let turn = Rng::fork_of(world).rand_float() * std::f32::consts::TAU;
    let mut items = Vec::with_capacity(count);
    for (index, &(item, stack)) in drops.iter().enumerate() {
        let pos = scatter_pos(from, scatter, turn, index, count, &ground);
        let entity = world
            .spawn((
                Replicated,
                Position::on(StoreyPos::new(pos, from.storey)),
                AreaTag { area: area_id },
                DroppedItem {
                    item,
                    count: stack,
                    until,
                },
                Reservation {
                    by: reserved_by,
                    at: now,
                },
            ))
            .id();
        if let Some(presence) = &presence {
            world.entity_mut(entity).insert(presence.clone());
        }
        items.push(entity);
    }
    for client in seen_by(world, items[0]) {
        visibility::send_to(
            world,
            client,
            ItemsDropped {
                items: items.clone(),
                from,
            },
        );
    }
}

fn announce_consumed(world: &mut World, actor: Entity, item: ItemId) {
    for client in seen_by(world, actor) {
        visibility::send_to(world, client, ItemConsumed { item, actor });
    }
}

fn collect(world: &mut World, player: Entity, item: Entity) {
    let Some(drop) = world.get::<DroppedItem>(item).cloned() else {
        return;
    };
    let taker = DropTaker::of(world, player);
    if !takeable(world.get::<Reservation>(item), &taker) {
        return;
    }
    let content = world.resource::<Content>().clone();
    let collected = world
        .get_mut::<Inventory>(player)
        .is_some_and(|mut inventory| {
            inventory
                .exchange(&content, &[], &[ItemStack::new(drop.item, drop.count)])
                .is_ok()
        });
    if collected {
        world.entity_mut(item).despawn();
        raise(world, drop.item, EventKind::of::<PickedUp>(), player);
    }
}

/// Where the drop `index` of `count` lands: each as far from `from` as drops scatter, evenly
/// around it from the angle `turn`, where a body stands nearest that on the storey of `from`.
fn scatter_pos(
    from: StoreyPos,
    scatter: Meters,
    turn: f32,
    index: usize,
    count: usize,
    ground: &AreaWalk,
) -> Pos<Meters> {
    let angle = turn + std::f32::consts::TAU * index as f32 / count as f32;
    let spread = from.pos
        + Offset::new(
            f64::from(angle.cos()) * scatter.0,
            f64::from(angle.sin()) * scatter.0,
        );
    ground.nearest(spread).unwrap_or(from.pos)
}

/// `items` one after another, with a plus between each two.
fn added(items: impl Iterator<Item = inline::InlineItem>) -> LineText {
    items
        .enumerate()
        .fold(LineText::default(), |line, (place, item)| {
            line.then(if place == 0 { "" } else { " + " }).then(item)
        })
}

pub const ITEM_RUNNER: RunnerKind = RunnerKind::new("item");

/// What a use hands its script: the aimed actor, the aimed point, the rank used at, and whether
/// its user was concealed as they used it, which the use itself ended. An item raises it with
/// none of them.
const USED_FIELDS: &[(&str, ValueType)] = &[
    ("target", ValueType::Actor),
    ("point", ValueType::Point),
    ("rank", ValueType::Integer),
    ("concealed", ValueType::Boolean),
];

/// The aimed actor, the aimed point, the rank a skill was used at and whether its user was
/// concealed, in the order the event hands them to its script.
pub fn used_payload(
    target: Option<Entity>,
    point: Option<StoreyPos>,
    rank: i64,
    concealed: bool,
) -> Vec<Value> {
    vec![
        Value::Actor(target),
        Value::Point(point),
        Value::Int(rank),
        Value::Bool(concealed),
    ]
}

/// Where a script finds what a use hands it.
pub const USED_TARGET: usize = 0;
pub const USED_POINT: usize = 1;
pub const USED_RANK: usize = 2;

/// An item or a skill was used.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Used {}

impl EventDef for Used {
    fn owners(&self) -> &'static [RunnerKind] {
        &[ITEM_RUNNER, SKILL_RUNNER]
    }

    fn fields(&self) -> &'static [(&'static str, ValueType)] {
        USED_FIELDS
    }
}

/// An item was picked up off the ground.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct PickedUp {}

impl EventDef for PickedUp {
    fn owners(&self) -> &'static [RunnerKind] {
        &[ITEM_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .runner(
            ITEM_RUNNER,
            RunnerSpec::named_row::<ItemDef>()
                .starting_with_world()
                .standing(Stands::AsSubject)
                .lasting_from::<Activated>(),
        )
        .binder(|loading, content, bind, _| bind.behave_table::<ItemDef>(loading, content))
        .event::<Used>("used")
        .event::<PickedUp>("picked_up");
    effects::scripting(vocabulary);
}
