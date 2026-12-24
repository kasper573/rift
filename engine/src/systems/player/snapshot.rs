use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentScope, SavedList, SchemaMark, SetAside, called, serial, with_content,
};
use crate::core::math::Pos;
use crate::core::script::{Value, ValueType};
use crate::core::time::{GameDay, UnixMillis, WallClock};
use crate::core::units::Seconds;
use crate::systems::account::AccountId;
use crate::systems::actor::skeleton::Colours;
use crate::systems::actor::{ActorModel, Appearance, BodyId, BodySize, Name, Pieces};
use crate::systems::area::CharacterPlaceIndex;
use crate::systems::area::Place;
use crate::systems::area::{AreaId, transition::Discovered};
use crate::systems::area_instance::AreaInstanceWorld;
use crate::systems::area_instance::InstanceCooldowns;
use crate::systems::class::{Class, ClassId, NodeKey};
use crate::systems::command::{CommandCooldowns, TerminalCommandId};
use crate::systems::crafting::{RecipeKey, RecipeMasteries};
use crate::systems::dialogue::Heard;
use crate::systems::equipment::{self, Equipment};
use crate::systems::history::{History, HistoryEntry};
use crate::systems::item::{Inventory, ItemId, ItemStack};
use crate::systems::memory::{Memory, MemoryId};
use crate::systems::movement::Position;
use crate::systems::player::characters::{CharacterId, SavedAs};
use crate::systems::player::{
    CharacterAccount, CharacterState, PlayerSettings, SpawnPoint, Xp, def,
};
use crate::systems::quest::{ActiveQuest, FinishedQuest, QuestId, QuestLog, QuestResult};
use crate::systems::shop::{Sale, ShopId, ShopLedger};
use crate::systems::skill::{
    BasicAttack, Cooldowns, Hotbar, HotbarEntry, HotbarSlot, Learned, Rank, SkillId,
};
use crate::systems::stat::{self, StatKind, Stats};
use crate::systems::status::{
    CarriedStatus, CarriedStatuses, StatusBeat, StatusEffectId, StatusInstance, Statuses, Trait,
};
use crate::systems::{GameSettings, WorldArea};

/// A character, whole, as it is saved: the shape every saved record has, which changes only along
/// with the records. It holds every moment as time ago or time left, counted from when it was
/// taken.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSnapshot {
    pub name: String,
    pub class: ClassId,
    pub appearance: SavedLook,
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub xp: u32,
    #[schemars(transform = SchemaMark::Usage.with("learned ranks, by node of the class tree"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SnapshotSkill>,
    /// The recipes mastered for good, besides those the skills give.
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub recipe_masteries: SavedList<RecipeKey>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub hotbar: SavedList<SnapshotSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basic_attack: Option<SkillId>,
    #[schemars(extend("default" = Stats::default()))]
    #[serde(default, skip_serializing_if = "Stats::is_empty")]
    pub stats: Stats,
    #[schemars(transform = SchemaMark::Usage.with("from the bag"))]
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub bag: SavedList<BagEntry>,
    /// Put on in order, each where equipping puts it.
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub equipped: SavedList<ItemId>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub known_areas: SavedList<AreaId>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub quests: SavedList<SnapshotQuest>,
    /// The quests the tracker shows, in its order. Without it, every active quest, as listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked_quests: Option<SavedList<QuestId>>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub memories: SavedList<SnapshotMemory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines_heard: Vec<HeardLine>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub shops: SavedList<SnapshotShop>,
    /// What the character's history holds: it crosses into another world of the server with the
    /// character, and is never saved.
    #[serde(skip)]
    pub history: Vec<SnapshotRecord>,
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub statuses: SavedList<SnapshotStatus>,
    /// The skills still cooling down.
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub cooldowns: SavedList<SnapshotCooldown>,
    /// The commands still cooling down.
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub command_cooldowns: SavedList<SnapshotCommandCooldown>,
    /// The instanced areas they started too lately to start again yet.
    #[serde(default, skip_serializing_if = "SavedList::is_empty")]
    pub instance_cooldowns: SavedList<SnapshotInstanceCooldown>,
    /// The spot they rise on after a fall, in the area they start in. Without it, where they
    /// start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rises_at: Option<SnapshotSpot>,
    pub start: CharacterStart,
}

/// A look as a save holds it: its body and its pieces by their identities, which no renaming
/// changes.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedLook {
    pub model: BodyId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    #[schemars(extend("default" = Colours::default()))]
    #[serde(default, skip_serializing_if = "Colours::is_empty")]
    pub colours: Colours,
    #[schemars(extend("default" = BodySize::default()))]
    #[serde(default, skip_serializing_if = "BodySize::is_own")]
    pub size: BodySize,
}

impl SavedLook {
    pub fn of(content: &Content, look: &Appearance) -> SavedLook {
        let pieces = content.built::<Pieces>();
        let parts = look.pieces.iter().filter_map(|&piece| pieces.get(piece));
        SavedLook {
            model: look.body,
            parts: parts.map(|piece| piece.identity.clone()).collect(),
            colours: look.colours.clone(),
            size: look.size,
        }
    }

    /// The first piece the game no longer has.
    pub fn missing(&self, content: &Content) -> Option<&String> {
        let pieces = content.built::<Pieces>();
        let mut parts = self.parts.iter();
        parts.find(|part| pieces.identified(part).is_none())
    }

    /// The look under the game `content` holds, without the pieces it is missing.
    pub fn look(&self, content: &Content) -> Appearance {
        let pieces = content.built::<Pieces>();
        let parts = self.parts.iter();
        Appearance {
            body: self.model,
            pieces: parts.filter_map(|part| pieces.identified(part)).collect(),
            colours: self.colours.clone(),
            size: self.size,
        }
    }
}

impl CharacterSnapshot {
    /// A character as the settings make it: of the first class it offers, made as that class
    /// makes one.
    pub fn of_def(content: &Content, name: &str, def: &PlayerSettings) -> CharacterSnapshot {
        CharacterSnapshot::of_class(content, name, def.first_class())
    }

    /// A new character of `class`: in the class's look, with its starting items on and the mana it
    /// starts with.
    pub fn of_class(content: &Content, name: &str, class: ClassId) -> CharacterSnapshot {
        let def = class.get(content);
        CharacterSnapshot {
            name: name.to_owned(),
            class,
            appearance: SavedLook::of(content, &def.look.resolve(content)),
            xp: 0,
            skills: Vec::new(),
            recipe_masteries: SavedList::default(),
            hotbar: SavedList::default(),
            basic_attack: None,
            stats: Stats(
                (def.starting_mana.iter())
                    .map(|&mana| (StatKind::Mana, mana))
                    .collect(),
            ),
            bag: SavedList::default(),
            equipped: def.starting_items.iter().copied().collect(),
            known_areas: SavedList::default(),
            quests: SavedList::default(),
            tracked_quests: None,
            memories: SavedList::default(),
            lines_heard: Vec::new(),
            shops: SavedList::default(),
            history: Vec::new(),
            statuses: SavedList::default(),
            cooldowns: SavedList::default(),
            command_cooldowns: SavedList::default(),
            instance_cooldowns: SavedList::default(),
            rises_at: None,
            start: CharacterStart::InitialSpawn(AtInitialSpawn::InitialSpawn),
        }
    }
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CharacterStart {
    InitialSpawn(AtInitialSpawn),
    #[schemars(title = "A place")]
    At(Place),
}

impl CharacterStart {
    pub fn place(self, settings: &GameSettings) -> Place {
        match self {
            CharacterStart::InitialSpawn(_) => settings.start,
            CharacterStart::At(place) => place,
        }
    }
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtInitialSpawn {
    InitialSpawn,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotSkill {
    pub node: NodeKey,
    pub rank: Rank,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotSlot {
    /// Which place on the hotbar, counted from zero.
    pub slot: HotbarSlot,
    /// The skill or item in that place.
    pub entry: HotbarEntry,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotQuest {
    /// The quest.
    pub quest: QuestId,
    /// Whether it is under way, completed or failed.
    pub state: QuestState,
    /// How far along each objective is, in the quest's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<u32>,
    /// Time left before a timed quest fails.
    #[schemars(transform = SchemaMark::Blank.with("no deadline"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Seconds>,
    /// The choice taken, in a quest that asks for one.
    #[schemars(transform = SchemaMark::Blank.with("not yet decided"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<String>,
    /// An active quest's kills since one last gave a drop that grows rarer or likelier with
    /// them.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub dry_kills: u32,
    /// Whether the player was already told an active quest is ready to hand in.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub told_ready: bool,
    /// How many days ago a finished quest was finished.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub days_ago: u32,
    /// How long until a finished quest that opens again does.
    #[schemars(transform = SchemaMark::Blank.with("no countdown"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_in: Option<Seconds>,
    /// Whether a finished quest was offered again since.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub offered_again: bool,
}

impl SnapshotQuest {
    /// The quest in `state`, with nothing done on it yet.
    pub fn of(quest: QuestId, state: QuestState) -> SnapshotQuest {
        SnapshotQuest {
            quest,
            state,
            progress: Vec::new(),
            left: None,
            decided: None,
            dry_kills: 0,
            told_ready: false,
            days_ago: 0,
            resets_in: None,
            offered_again: false,
        }
    }
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[schemars(transform = called(&[("active", "on it"), ("completed", "done"), ("failed", "failed")]))]
#[serde(rename_all = "snake_case")]
pub enum QuestState {
    Active,
    Completed,
    Failed,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotMemory {
    /// What is remembered.
    pub memory: MemoryId,
    /// The value it holds.
    pub value: MemoryValue,
    /// How long ago it was remembered.
    pub ago: Seconds,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MemoryValue {
    Bool(bool),
    Int(i64),
    Num(f64),
    Text(String),
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeardLine {
    /// The script the line belongs to.
    pub script: String,
    /// The step of the script that says the line.
    pub node: String,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotShop {
    /// The shop.
    pub shop: ShopId,
    /// What is left of its limited wares for this character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stock: Vec<ShopStock>,
    /// What the character sold there and can still buy back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sales: Vec<Sale>,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShopStock {
    /// Which ware, counted from zero down the shop's list of wares.
    pub ware: u32,
    /// How many can still be bought.
    pub left: u32,
    /// Time until the stock is full again.
    pub restocks_in: Seconds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotRecord {
    pub ago: Seconds,
    pub entry: HistoryEntry,
}

/// A status a character carries.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotStatus {
    /// The status.
    pub effect: StatusEffectId,
    /// How strong it is; its script decides what that changes.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub power: f32,
    /// How long ago it was applied.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Seconds::is_zero")]
    pub ago: Seconds,
    /// How long it still holds. Without it, until it is taken off.
    #[schemars(transform = SchemaMark::Blank.with("until taken off"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Seconds>,
    /// What the status already has under way. Without it, the status is applied afresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<RunningStatus>,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunningStatus {
    /// When each interval of its script next fires.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beats: Vec<SnapshotBeat>,
    /// What its script holds on the character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traits: Vec<Trait>,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotBeat {
    /// How often the script's timer fires.
    pub every: Seconds,
    /// Time until it next fires.
    pub next_in: Seconds,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotCommandCooldown {
    /// The command.
    pub command: TerminalCommandId,
    /// Time until it can be used again.
    pub left: Seconds,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotInstanceCooldown {
    /// The instanced area.
    pub area: AreaId,
    /// Time until it can be started again.
    pub left: Seconds,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotCooldown {
    /// The skill.
    pub skill: SkillId,
    /// Time until it can be used again.
    pub left: Seconds,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct SnapshotSpot {
    /// How far east.
    pub x: f64,
    /// How far south.
    pub y: f64,
}

/// One of an account's characters as it is saved: its id, the place it waits at on the character
/// select screen, the snapshot, the moment it was taken, and what its player has been told the
/// game changing did to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedCharacter {
    pub id: CharacterId,
    pub account: AccountId,
    pub place: CharacterPlaceIndex,
    pub saved_at: UnixMillis,
    pub character: CharacterSnapshot,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<GameChange>,
}

impl SavedCharacter {
    /// `character` as it stands, when it is one of an account's saved characters.
    pub fn of_live(world: &World, character: Entity) -> Option<SavedCharacter> {
        let saved = world.get::<SavedAs>(character)?;
        Some(SavedCharacter {
            id: saved.id.clone(),
            account: world.get::<CharacterAccount>(character)?.0.clone(),
            place: saved.place,
            saved_at: world.resource::<WallClock>().now,
            character: CharacterSnapshot::of_live(world, character)?,
            told: world
                .get::<KeptAside>(character)
                .map(|kept| kept.told.clone())
                .unwrap_or_default(),
        })
    }
}

/// A stack of the bag as it is saved: the slot it is in, and what it holds.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BagEntry {
    /// Which slot of the bag, counted from zero.
    pub slot: u32,
    /// The item.
    pub item: ItemId,
    /// How many are stacked in the slot.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub count: u32,
}

impl BagEntry {
    pub fn of(slot: u32, stack: ItemStack) -> BagEntry {
        BagEntry {
            slot,
            item: stack.item,
            count: stack.count,
        }
    }

    pub fn stack(self) -> ItemStack {
        ItemStack::new(self.item, self.count)
    }
}

impl CharacterSnapshot {
    /// Puts `stack` in the bag's first slot no other stack is in.
    pub fn carry(&mut self, stack: ItemStack) {
        carry(&mut self.bag, stack);
    }
}

pub(super) fn carry(bag: &mut Vec<BagEntry>, stack: ItemStack) {
    let slot = (0..)
        .find(|slot| bag.iter().all(|entry| entry.slot != *slot))
        .expect("a bag leaves some slot number free");
    bag.push(BagEntry::of(slot, stack));
}

/// A bag of `size` slots holding `entries`, each in its slot. One whose slot is past the bag or
/// already taken goes to the first empty slot, as long as there is one.
fn bag_of(size: u32, entries: &[BagEntry]) -> Inventory {
    let mut bag = Inventory::sized(size);
    let mut misplaced = Vec::new();
    for entry in entries {
        match bag.slots.get_mut(entry.slot as usize) {
            Some(slot) if slot.is_none() => *slot = Some(entry.stack()),
            _ => misplaced.push(entry.stack()),
        }
    }
    for stack in misplaced {
        if let Some(slot) = bag.slots.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(stack);
        }
    }
    bag
}

/// Something a player comes back to that is not as they left it, because the game changed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum GameChange {
    /// Something they had names a file the game no longer has, and is kept aside as it was saved:
    /// the type of the file, and the name it went by.
    Gone { table: String, name: String },
    /// Their bag holds fewer stacks than they carried, and these are kept aside.
    DidNotFit { slots: u32, stacks: u32 },
    /// Their class's skills no longer allow what they had learned, so every point is theirs to
    /// spend again.
    SkillsReset { class: String, points: u32 },
}

/// What a character was saved with that the game it came back to has no place for, kept as it
/// was saved so every save writes it back, and what its player has been told of that.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct KeptAside {
    lists: Vec<(&'static str, Vec<SetAside>)>,
    pub told: Vec<GameChange>,
}

/// Every list of `$snapshot` that sets entries aside, by its field, read through `$of`.
macro_rules! saved_lists {
    ($snapshot:expr, $of:ident) => {
        [
            ("recipe_masteries", $snapshot.recipe_masteries.$of()),
            ("hotbar", $snapshot.hotbar.$of()),
            (BAG, $snapshot.bag.$of()),
            ("equipped", $snapshot.equipped.$of()),
            ("known_areas", $snapshot.known_areas.$of()),
            ("quests", $snapshot.quests.$of()),
            ("memories", $snapshot.memories.$of()),
            ("shops", $snapshot.shops.$of()),
            ("statuses", $snapshot.statuses.$of()),
            ("cooldowns", $snapshot.cooldowns.$of()),
            ("command_cooldowns", $snapshot.command_cooldowns.$of()),
            ("instance_cooldowns", $snapshot.instance_cooldowns.$of()),
        ]
    };
}

impl KeptAside {
    /// Whether it keeps stacks of the bag that name items the game has, and only found no room.
    pub fn holds_overflow(&self) -> bool {
        self.bag().any(|aside| aside.missing.is_empty())
    }

    /// Takes out the stacks the bag had no room for, to be handed over some other way.
    pub fn take_overflow(&mut self, content: &Content) -> Vec<ItemStack> {
        let Some((_, bag)) = self.lists.iter_mut().find(|(list, _)| *list == BAG) else {
            return Vec::new();
        };
        let scope = ContentScope::saves(content);
        let mut over = Vec::new();
        bag.retain(|aside| {
            if !aside.missing.is_empty() {
                return true;
            }
            let (entry, _) = with_content(scope.clone(), || {
                serde_json::from_value::<BagEntry>(aside.entry.clone())
            });
            match entry {
                Ok(entry) => {
                    over.push(entry.stack());
                    false
                }
                Err(_) => true,
            }
        });
        self.lists.retain(|(_, aside)| !aside.is_empty());
        over
    }

    fn bag(&self) -> impl Iterator<Item = &SetAside> {
        self.lists
            .iter()
            .filter(|(list, _)| *list == BAG)
            .flat_map(|(_, aside)| aside)
    }
}

impl CharacterSnapshot {
    /// What its lists hold set aside.
    fn kept_aside(&self) -> KeptAside {
        let tracked = self
            .tracked_quests
            .as_ref()
            .map(|tracked| (TRACKED_QUESTS, tracked.set_aside()));
        KeptAside {
            lists: saved_lists!(self, set_aside)
                .into_iter()
                .chain(tracked)
                .filter(|(_, aside)| !aside.is_empty())
                .map(|(list, aside)| (list, aside.to_vec()))
                .collect(),
            told: Vec::new(),
        }
    }

    /// Puts back what `kept` holds of its lists.
    fn keep_aside(&mut self, kept: &KeptAside) {
        let tracked = self
            .tracked_quests
            .as_mut()
            .map(|tracked| (TRACKED_QUESTS, tracked.set_aside_mut()));
        for (list, aside) in saved_lists!(self, set_aside_mut).into_iter().chain(tracked) {
            if let Some((_, held)) = kept.lists.iter().find(|(of, _)| *of == list) {
                aside.clone_from(held);
            }
        }
    }
}

const TRACKED_QUESTS: &str = "tracked_quests";
const BAG: &str = "bag";

/// The character a connection joins as, where it starts, and where the character is from.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct JoinAs {
    pub snapshot: CharacterSnapshot,
    pub start: Place,
    pub origin: JoinOrigin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinOrigin {
    /// Staged from the game's content: it stands in for the account's own character, its
    /// snapshot counts from the moment it joins, and it is never saved.
    Staged,
    /// One of the account's saved characters, as it was saved `at` that moment, its player
    /// `told` this much of what the game changing did to it.
    Saved {
        saved: SavedAs,
        at: UnixMillis,
        told: Vec<GameChange>,
    },
}

impl JoinOrigin {
    /// When the snapshot of a character joining was taken, and what its player was told of the
    /// game changing: now and nothing, for one staged.
    pub fn taken(&self, clock: WallClock) -> (UnixMillis, Vec<GameChange>) {
        match self {
            JoinOrigin::Staged => (clock.now, Vec::new()),
            JoinOrigin::Saved { at, told, .. } => (*at, told.clone()),
        }
    }
}

pub fn start_of(content: &Content, snapshot: &CharacterSnapshot) -> Place {
    snapshot.start.place(content.built::<GameSettings>())
}

/// The character `snapshot` holds, starting at `start`. What runs on the clock is counted from
/// `taken`, the moment the snapshot was taken: cooldowns, a quest's deadline, a shop's restock,
/// how long ago something was remembered or recorded. What acts on the character is counted from
/// now, so it waited while the character was not in a world: its statuses.
pub fn materialize(
    content: &Content,
    snapshot: &CharacterSnapshot,
    start: Place,
    clock: WallClock,
    taken: UnixMillis,
) -> CharacterState {
    let then = WallClock {
        now: taken,
        reset: clock.reset,
    };
    let mut stats = def(content).stats.clone().filled();
    stats.0.extend(&snapshot.stats.0);
    let mut discovered = Discovered::starting_in(start.area);
    for &known in snapshot.known_areas.iter() {
        discovered.discover(known);
    }
    let mut memory = Memory::default();
    for remembered in snapshot.memories.iter() {
        memory.set(
            content,
            remembered.memory,
            remembered.value.clone().into(),
            WallClock {
                now: taken.before(remembered.ago),
                reset: clock.reset,
            },
        );
    }
    let mut heard = Heard::default();
    for line in &snapshot.lines_heard {
        heard.hear(&line.script, &line.node);
    }
    let mut ledger = ShopLedger::default();
    for visited in snapshot.shops.iter() {
        for stock in &visited.stock {
            ledger.stocked(
                visited.shop,
                stock.ware,
                stock.left,
                taken.after(stock.restocks_in),
            );
        }
        for sale in &visited.sales {
            ledger.record_sale(
                visited.shop,
                sale.clone(),
                visited.shop.get(content).buys_back,
            );
        }
    }
    let (statuses, carried) = statuses(snapshot, clock.now);
    let appearance = snapshot.appearance.look(content);
    CharacterState {
        name: Name {
            name: snapshot.name.clone(),
        },
        appearance: appearance.clone(),
        spawn: SpawnPoint(
            snapshot
                .rises_at
                .map_or(start.at, |spot| Pos::new(spot.x, spot.y)),
        ),
        discovered,
        stats,
        inventory: bag_of(content.built::<GameSettings>().slots.bag, &snapshot.bag),
        xp: Xp {
            amount: snapshot.xp,
        },
        equipment: Equipment {
            slots: equipment::put_on(
                content,
                ActorModel::get(content, appearance.body),
                &snapshot.equipped,
            )
            .slots,
        },
        class: Class {
            def: snapshot.class,
        },
        learned: learned(&snapshot.skills),
        masteries: RecipeMasteries(snapshot.recipe_masteries.iter().cloned().collect()),
        hotbar: hotbar(snapshot),
        basic_attack: BasicAttack(snapshot.basic_attack),
        memory,
        heard,
        ledger,
        quests: quest_log(content, snapshot, then),
        history: History::replayed(
            snapshot
                .history
                .iter()
                .map(|record| (taken.before(record.ago), record.entry.clone())),
            content.built::<GameSettings>().history,
        ),
        cooldowns: Cooldowns(
            snapshot
                .cooldowns
                .iter()
                .map(|cooling| (cooling.skill, taken.after(cooling.left)))
                .collect(),
        ),
        command_cooldowns: CommandCooldowns(
            snapshot
                .command_cooldowns
                .iter()
                .map(|cooling| (cooling.command, taken.after(cooling.left)))
                .collect(),
        ),
        instance_cooldowns: InstanceCooldowns(
            snapshot
                .instance_cooldowns
                .iter()
                .map(|cooling| (cooling.area, taken.after(cooling.left)))
                .collect(),
        ),
        statuses,
        carried,
        kept_aside: snapshot.kept_aside(),
    }
}

impl CharacterSnapshot {
    /// A live character, as it stands: every part `CharacterState` lists, with each moment on
    /// the clock written as time ago or time left.
    pub fn of_live(world: &World, player: Entity) -> Option<CharacterSnapshot> {
        let now = world.resource::<WallClock>().now;
        let day = world.resource::<WallClock>().day();
        let area = world.resource::<WorldArea>().0;
        let at = world.get::<Position>(player)?.stands();
        let state = CharacterState::of(world, player, world.get::<SpawnPoint>(player)?.0)?;
        // An instance is a run, gone with the server: whoever is saved inside one comes back
        // where leaving it leads.
        let (start, rises_at) = match world.get_resource::<AreaInstanceWorld>() {
            Some(run) => (run.return_to, run.return_to.at),
            None => (Place::on(area, at), state.spawn.0),
        };
        let log = &state.quests;
        let active = log.active.iter().map(|active| SnapshotQuest {
            quest: active.quest,
            state: QuestState::Active,
            progress: active.counts.clone(),
            left: active.deadline.map(|deadline| deadline.since(now)),
            decided: active.decided.clone(),
            dry_kills: active.dry_kills,
            told_ready: log.told_ready.contains(&active.quest),
            days_ago: 0,
            resets_in: None,
            offered_again: false,
        });
        let finished = log.finished.iter().map(|finished| SnapshotQuest {
            quest: finished.quest,
            state: match finished.result {
                QuestResult::Completed => QuestState::Completed,
                QuestResult::Failed => QuestState::Failed,
            },
            progress: Vec::new(),
            left: None,
            decided: None,
            dry_kills: 0,
            told_ready: false,
            days_ago: u32::try_from(day.0.saturating_sub(finished.day.0)).unwrap_or(u32::MAX),
            resets_in: finished.resets_at.map(|at| at.since(now)),
            offered_again: finished.offered_again,
        });
        let mut shops: Vec<SnapshotShop> = Vec::new();
        let shop = |shops: &mut Vec<SnapshotShop>, id: ShopId| -> usize {
            shops
                .iter()
                .position(|visited| visited.shop == id)
                .unwrap_or_else(|| {
                    shops.push(SnapshotShop {
                        shop: id,
                        stock: Vec::new(),
                        sales: Vec::new(),
                    });
                    shops.len() - 1
                })
        };
        let mut stock: Vec<_> = state.ledger.stock().collect();
        stock.sort_by_key(|&(shop, ware, ..)| (shop, ware));
        for (id, ware, left, full_at) in stock {
            let visited = shop(&mut shops, id);
            shops[visited].stock.push(ShopStock {
                ware,
                left,
                restocks_in: full_at.since(now),
            });
        }
        let mut sales: Vec<_> = state.ledger.sales().collect();
        sales.sort_by_key(|(shop, _)| *shop);
        for (id, sold) in sales {
            let visited = shop(&mut shops, id);
            shops[visited].sales.extend(sold.cloned());
        }
        let mut equipped: Vec<ItemId> = Vec::new();
        for &item in state.equipment.slots.values() {
            if !equipped.contains(&item) {
                equipped.push(item);
            }
        }
        let mut snapshot = CharacterSnapshot {
            name: state.name.name.clone(),
            class: state.class.def,
            appearance: SavedLook::of(world.resource::<Content>(), &state.appearance),
            xp: state.xp.amount,
            skills: state
                .learned
                .0
                .iter()
                .map(|(node, &rank)| SnapshotSkill {
                    node: node.clone(),
                    rank,
                })
                .collect(),
            recipe_masteries: state.masteries.0.iter().cloned().collect(),
            hotbar: state
                .hotbar
                .0
                .iter()
                .zip(0..)
                .filter(|(entry, _)| **entry != HotbarEntry::Empty)
                .map(|(&entry, slot)| SnapshotSlot {
                    slot: HotbarSlot(slot),
                    entry,
                })
                .collect(),
            basic_attack: state.basic_attack.0,
            stats: stat::snapshot(world, player),
            bag: state
                .inventory
                .stacks()
                .map(|(slot, stack)| BagEntry::of(slot as u32, stack))
                .collect(),
            equipped: equipped.into(),
            known_areas: state.discovered.areas().collect(),
            quests: active.chain(finished).collect(),
            tracked_quests: Some(log.tracked.iter().copied().collect()),
            memories: state
                .memory
                .recollections()
                .filter_map(|(memory, value, at)| {
                    Some(SnapshotMemory {
                        memory,
                        value: MemoryValue::of(value)?,
                        ago: now.since(at),
                    })
                })
                .collect(),
            lines_heard: state
                .heard
                .lines()
                .map(|(script, node)| HeardLine {
                    script: script.to_owned(),
                    node: node.to_owned(),
                })
                .collect(),
            shops: shops.into(),
            history: state
                .history
                .records()
                .map(|record| SnapshotRecord {
                    ago: now.since(record.at),
                    entry: record.entry.clone(),
                })
                .collect(),
            statuses: state
                .statuses
                .0
                .iter()
                .map(|held| SnapshotStatus {
                    effect: held.effect,
                    power: held.power,
                    ago: now.since(held.since),
                    left: held.until.map(|until| until.since(now)),
                    running: state
                        .carried
                        .0
                        .iter()
                        .find(|carried| {
                            carried.effect == held.effect && carried.since == held.since
                        })
                        .map(|carried| RunningStatus {
                            beats: carried
                                .beats
                                .iter()
                                .map(|beat| SnapshotBeat {
                                    every: beat.every,
                                    next_in: beat.next.since(now),
                                })
                                .collect(),
                            traits: carried.traits.clone(),
                        }),
                })
                .collect(),
            cooldowns: state
                .cooldowns
                .0
                .iter()
                .filter(|&(_, &ready)| ready > now)
                .map(|(&skill, &ready)| SnapshotCooldown {
                    skill,
                    left: ready.since(now),
                })
                .collect(),
            command_cooldowns: state
                .command_cooldowns
                .0
                .iter()
                .filter(|&(_, &ready)| ready > now)
                .map(|(&command, &ready)| SnapshotCommandCooldown {
                    command,
                    left: ready.since(now),
                })
                .collect(),
            instance_cooldowns: state
                .instance_cooldowns
                .0
                .iter()
                .filter(|&(_, &ready)| ready > now)
                .map(|(&area, &ready)| SnapshotInstanceCooldown {
                    area,
                    left: ready.since(now),
                })
                .collect(),
            rises_at: Some(SnapshotSpot {
                x: rises_at.x,
                y: rises_at.y,
            }),
            start: CharacterStart::At(start),
        };
        snapshot.keep_aside(&state.kept_aside);
        Some(snapshot)
    }
}

impl From<MemoryValue> for Value {
    fn from(value: MemoryValue) -> Value {
        match value {
            MemoryValue::Bool(flag) => Value::Bool(flag),
            MemoryValue::Int(int) => Value::Int(int),
            MemoryValue::Num(num) => Value::Num(num),
            MemoryValue::Text(text) => Value::Text(text),
        }
    }
}

impl MemoryValue {
    /// What a memory holds, when it is of a type a memory is declared as.
    fn of(value: &Value) -> Option<MemoryValue> {
        match value {
            Value::Bool(flag) => Some(MemoryValue::Bool(*flag)),
            Value::Int(int) => Some(MemoryValue::Int(*int)),
            Value::Num(num) => Some(MemoryValue::Num(*num)),
            Value::Text(text) => Some(MemoryValue::Text(text.clone())),
            _ => None,
        }
    }

    pub(super) fn fits(&self, ty: ValueType) -> bool {
        matches!(
            (self, ty),
            (MemoryValue::Bool(_), ValueType::Boolean)
                | (MemoryValue::Int(_), ValueType::Integer | ValueType::Number)
                | (MemoryValue::Num(_), ValueType::Number)
                | (MemoryValue::Text(_), ValueType::Text)
        )
    }

    pub(super) fn describe(&self) -> String {
        match self {
            MemoryValue::Bool(flag) => flag.to_string(),
            MemoryValue::Int(int) => int.to_string(),
            MemoryValue::Num(num) => num.to_string(),
            MemoryValue::Text(text) => format!("{text:?}"),
        }
    }
}

pub(super) fn learned(skills: &[SnapshotSkill]) -> Learned {
    Learned(
        skills
            .iter()
            .map(|learned| (learned.node.clone(), learned.rank))
            .collect(),
    )
}

fn hotbar(snapshot: &CharacterSnapshot) -> Hotbar {
    let mut hotbar = Hotbar::default();
    for held in snapshot.hotbar.iter() {
        hotbar.set(held.slot, held.entry);
    }
    hotbar
}

/// The statuses `snapshot` holds, counted from `now`, and what those taken up where they were
/// had under way.
fn statuses(snapshot: &CharacterSnapshot, now: UnixMillis) -> (Statuses, CarriedStatuses) {
    let mut statuses = Statuses::default();
    let mut carried = CarriedStatuses::default();
    for held in snapshot.statuses.iter() {
        let since = now.before(held.ago);
        statuses.0.push(StatusInstance {
            effect: held.effect,
            power: held.power,
            since,
            until: held.left.map(|left| now.after(left)),
            by: None,
        });
        if let Some(running) = &held.running {
            carried.0.push(CarriedStatus {
                effect: held.effect,
                since,
                beats: running
                    .beats
                    .iter()
                    .map(|beat| StatusBeat {
                        every: beat.every,
                        next: now.after(beat.next_in),
                    })
                    .collect(),
                traits: running.traits.clone(),
            });
        }
    }
    (statuses, carried)
}

fn quest_log(content: &Content, snapshot: &CharacterSnapshot, then: WallClock) -> QuestLog {
    let mut log = QuestLog::default();
    for entry in snapshot.quests.iter() {
        let result = match entry.state {
            QuestState::Active => {
                let mut active = ActiveQuest::fresh(content, entry.quest);
                for (count, given) in active.counts.iter_mut().zip(&entry.progress) {
                    *count = *given;
                }
                active.deadline = entry.left.map(|left| then.now.after(left));
                active.decided = entry.decided.clone();
                active.dry_kills = entry.dry_kills;
                log.active.push(active);
                if snapshot.tracked_quests.is_none() {
                    log.tracked.push(entry.quest);
                }
                if entry.told_ready {
                    log.told_ready.push(entry.quest);
                }
                continue;
            }
            QuestState::Completed => QuestResult::Completed,
            QuestState::Failed => QuestResult::Failed,
        };
        let day = GameDay(then.day().0.saturating_sub(u64::from(entry.days_ago)));
        log.finished.push(FinishedQuest {
            resets_at: entry.resets_in.map(|left| then.now.after(left)),
            offered_again: entry.offered_again,
            ..FinishedQuest::new(entry.quest, result, day)
        });
    }
    if let Some(tracked) = &snapshot.tracked_quests {
        log.tracked = tracked
            .iter()
            .copied()
            .filter(|&quest| log.active(quest).is_some())
            .collect();
    }
    log
}
