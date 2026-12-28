use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use super::names;
use super::snapshot::{
    AtInitialSpawn, BagEntry, CharacterSnapshot, CharacterStart, MemoryValue, QuestState,
    SavedLook, SnapshotMemory, SnapshotQuest, SnapshotSkill, SnapshotSlot, SnapshotStatus, learned,
};
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, Loading, NamedContent, RowCheck, SavedList,
    SchemaMark, keyed_by, laid_as_value, serial, table_of,
};
use crate::core::units::Seconds;
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::actor::{ActorModel, LookDef};
use crate::systems::area::{self, AreaId, Place};
use crate::systems::area_instance;
use crate::systems::class::{self, ClassId, NodeKey};
use crate::systems::crafting::{self, RecipeKey};
use crate::systems::equipment;
use crate::systems::item::{ItemDef, ItemId, ItemStack};
use crate::systems::memory::{MemoryDef, MemoryId};
use crate::systems::quest::{Objective, QuestDef, QuestId};
use crate::systems::skill::learn::{PlanRefusal, plan};
use crate::systems::skill::{self, HotbarEntry, HotbarSlot, Learned, Rank, SkillDef, SkillId};
use crate::systems::stat::Stats;
use crate::systems::status::StatusEffectId;

/// A character a designer plays the game as to try it, as far along as the file says. It holds what
/// it still has under way as time left, counted from when it joins.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCharacterDef {
    /// The character's name.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: String,
    /// The class the character is of.
    #[schemars(transform = SchemaMark::Blank.with("the first class players are offered"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ClassId>,
    /// Experience earned so far, which sets the level.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub xp: u32,
    /// How the character looks.
    #[schemars(transform = SchemaMark::Blank.with("the class's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<LookDef>,
    /// What the character has on, put on in order, each where equipping puts it.
    #[schemars(transform = SchemaMark::Blank.with("the class's starting items"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    pub wears: Option<Vec<ItemId>>,
    /// What it carries, from the first slot on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(title = "Carries")]
    pub bag: Vec<ItemStack>,
    /// The rank of each skill it learned in its class's tree.
    #[schemars(transform = keyed_by::<SkillDef>, transform = laid_as_value)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skills: BTreeMap<SkillId, Rank>,
    /// What lies on its bar, from the first slot on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bar: Vec<OnBar>,
    /// Its base stats, over every player's.
    #[schemars(extend("default" = Stats::default()))]
    #[serde(default, skip_serializing_if = "Stats::is_empty")]
    pub stats: Stats,
    /// The quests the character has taken or finished, and where each stands.
    #[schemars(transform = keyed_by::<QuestDef>, transform = laid_as_value)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quests: BTreeMap<QuestId, QuestMoment>,
    /// What the game remembers about the character.
    #[schemars(transform = keyed_by::<MemoryDef>, transform = laid_as_value)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub memories: BTreeMap<MemoryId, MemoryValue>,
    /// The statuses on the character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub statuses: Vec<StartsUnder>,
    /// The recipes mastered for good, besides those the skills give.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub recipes: Vec<RecipeKey>,
    /// The areas the character has been to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(title = "Areas")]
    pub known_areas: Vec<AreaId>,
    /// Where the character appears on joining.
    #[schemars(transform = SchemaMark::Blank.with("the game's start"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub start: Option<Place>,
}

/// A status a test character starts under.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(title = "Status")]
#[serde(deny_unknown_fields)]
pub struct StartsUnder {
    /// The status it is under.
    pub status: StatusEffectId,
    /// How strong the status is.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub power: f32,
    /// How long it still holds.
    #[schemars(transform = SchemaMark::Blank.with("until taken off"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Seconds>,
}

/// What lies on a slot of a test character's bar: in a file the path of a skill or of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnBar {
    Skill(SkillId),
    Item(ItemId),
}

impl OnBar {
    fn of(entry: HotbarEntry) -> Option<OnBar> {
        match entry {
            HotbarEntry::Empty => None,
            HotbarEntry::Skill(skill) => Some(OnBar::Skill(skill)),
            HotbarEntry::Item(item) => Some(OnBar::Item(item)),
        }
    }

    pub fn entry(self) -> HotbarEntry {
        match self {
            OnBar::Skill(skill) => HotbarEntry::Skill(skill),
            OnBar::Item(item) => HotbarEntry::Item(item),
        }
    }
}

impl Serialize for OnBar {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            OnBar::Skill(skill) => skill.serialize(serializer),
            OnBar::Item(item) => item.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for OnBar {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<OnBar, D::Error> {
        let path = String::deserialize(deserializer)?;
        let is_item = table_of(&path) == Some(ItemDef::TABLE);
        let path = serde::de::IntoDeserializer::into_deserializer(path);
        if is_item {
            ItemId::deserialize(path).map(OnBar::Item)
        } else {
            SkillId::deserialize(path).map(OnBar::Skill)
        }
    }
}

impl JsonSchema for OnBar {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("OnBar")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        #[derive(JsonSchema)]
        #[serde(untagged)]
        #[expect(dead_code, reason = "only its schema is read")]
        enum Either {
            #[schemars(title = "A skill")]
            Skill(SkillId),
            #[schemars(title = "An item")]
            Item(ItemId),
        }
        Either::json_schema(generator)
    }
}

/// Where a quest stands: in a file the bare word where there is no more to say.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestMoment {
    pub is: QuestState,
    /// How far each goal is, in the goals' order. None while nothing is done yet.
    pub progress: Vec<u32>,
    /// The path the player took.
    pub decided: Option<String>,
    /// How long is left of its time limit.
    pub left: Option<Seconds>,
}

impl QuestMoment {
    pub fn of(is: QuestState) -> QuestMoment {
        QuestMoment {
            is,
            progress: Vec::new(),
            decided: None,
            left: None,
        }
    }
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(untagged)]
enum QuestMomentRow {
    #[schemars(title = "Where it stands")]
    Bare(QuestState),
    #[schemars(title = "With how far it is")]
    Told(ToldQuestMoment),
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToldQuestMoment {
    /// Whether it is under way, done or failed.
    #[schemars(extend("default" = QuestState::Active))]
    #[serde(default = "active", skip_serializing_if = "is_active")]
    is: QuestState,
    /// How far each goal is, in the goals' order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    progress: Vec<u32>,
    /// The path the player took.
    #[schemars(transform = SchemaMark::Blank.with("not yet decided"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decided: Option<String>,
    /// How long is left of its time limit.
    #[schemars(transform = SchemaMark::Blank.with("no deadline"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<Seconds>,
}

fn active() -> QuestState {
    QuestState::Active
}

fn is_active(state: &QuestState) -> bool {
    *state == QuestState::Active
}

impl Serialize for QuestMoment {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if *self == QuestMoment::of(self.is) {
            return self.is.serialize(serializer);
        }
        ToldQuestMoment {
            is: self.is,
            progress: self.progress.clone(),
            decided: self.decided.clone(),
            left: self.left,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QuestMoment {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<QuestMoment, D::Error> {
        Ok(match QuestMomentRow::deserialize(deserializer)? {
            QuestMomentRow::Bare(is) => QuestMoment::of(is),
            QuestMomentRow::Told(told) => QuestMoment {
                is: told.is,
                progress: told.progress,
                decided: told.decided,
                left: told.left,
            },
        })
    }
}

impl JsonSchema for QuestMoment {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("QuestMoment")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        QuestMomentRow::json_schema(generator)
    }
}

impl NamedContent for TestCharacterDef {
    const READ: bool = false;

    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for TestCharacterDef {
    const TABLE: &'static str = "test_character";
    const PICKED_FROM_TABLE: bool = true;
    const BASED: bool = true;
}

impl TestCharacterDef {
    pub fn class(&self, content: &Content) -> ClassId {
        let first = || content.built::<GameSettings>().player.first_class();
        self.class.unwrap_or_else(first)
    }

    pub fn look<'a>(&'a self, content: &'a Content) -> &'a LookDef {
        let of_class = || &self.class(content).get(content).look;
        self.look.as_ref().unwrap_or_else(of_class)
    }

    /// What it has on, in the order it is put on.
    pub fn worn<'a>(&'a self, content: &'a Content) -> &'a [ItemId] {
        match &self.wears {
            Some(wears) => wears,
            None => &self.class(content).get(content).starting_items,
        }
    }

    /// The character as it would be saved.
    pub fn snapshot(&self, content: &Content) -> CharacterSnapshot {
        let class = self.class(content);
        let worn = self.worn(content);
        let look = self.look(content).resolve(content);
        let on = ActorModel::loaded(content, look.body)
            .map(|body| equipment::put_on(content, body, worn).slots)
            .unwrap_or_default();
        CharacterSnapshot {
            name: self.name.clone(),
            class,
            appearance: SavedLook::of(content, &look),
            xp: self.xp,
            skills: self.learned(content),
            recipe_masteries: self.recipes.clone().into(),
            hotbar: HotbarSlot::first(self.bar.len() as u32)
                .zip(&self.bar)
                .map(|(slot, on)| SnapshotSlot {
                    slot,
                    entry: on.entry(),
                })
                .collect(),
            basic_attack: skill::first_flagged_grant(content, on.into_values()),
            stats: self.stats.clone(),
            bag: (0..)
                .zip(&self.bag)
                .map(|(slot, stack)| BagEntry::of(slot, *stack))
                .collect(),
            equipped: worn.iter().copied().collect(),
            known_areas: self.known_areas.clone().into(),
            quests: self
                .quests
                .iter()
                .map(|(quest, moment)| SnapshotQuest {
                    progress: moment.progress.clone(),
                    left: moment.left,
                    decided: moment.decided.clone(),
                    ..SnapshotQuest::of(*quest, moment.is)
                })
                .collect(),
            tracked_quests: None,
            memories: self
                .memories
                .iter()
                .map(|(memory, value)| SnapshotMemory {
                    memory: *memory,
                    value: value.clone(),
                    ago: Seconds(0.0),
                })
                .collect(),
            lines_heard: Vec::new(),
            shops: SavedList::default(),
            history: Vec::new(),
            statuses: self
                .statuses
                .iter()
                .map(|held| SnapshotStatus {
                    effect: held.status,
                    power: held.power,
                    ago: Seconds(0.0),
                    left: held.left,
                    running: None,
                })
                .collect(),
            cooldowns: SavedList::default(),
            command_cooldowns: SavedList::default(),
            instance_cooldowns: SavedList::default(),
            rises_at: None,
            start: self.start.map_or(
                CharacterStart::InitialSpawn(AtInitialSpawn::InitialSpawn),
                CharacterStart::At,
            ),
        }
    }

    /// A new character of `class`, as a player of it begins, called what the class is.
    pub fn beginning(content: &Content, class: ClassId) -> TestCharacterDef {
        let rules = &content.built::<GameSettings>().names;
        let name = names::named_after(rules, &class.get(content).name);
        let snapshot = CharacterSnapshot::of_class(content, &name, class);
        TestCharacterDef::of(snapshot, content)
    }

    /// `snapshot`, of the game `content` holds, as a character a designer tries that game as: as far
    /// along, and without what only a save tells of it.
    pub fn of(snapshot: CharacterSnapshot, content: &Content) -> TestCharacterDef {
        let tree = &snapshot.class.get(content).tree;
        let mut bag = snapshot.bag.to_vec();
        bag.sort_by_key(|entry| entry.slot);
        let mut bar = snapshot.hotbar.to_vec();
        bar.sort_by_key(|on| on.slot);
        TestCharacterDef {
            name: snapshot.name,
            class: Some(snapshot.class),
            xp: snapshot.xp,
            look: Some(LookDef::of_appearance(
                content,
                &snapshot.appearance.look(content),
            )),
            wears: Some(snapshot.equipped.to_vec()),
            bag: bag.into_iter().map(BagEntry::stack).collect(),
            skills: snapshot
                .skills
                .iter()
                .filter_map(|learned| {
                    let node = tree.node(learned.node.as_str())?;
                    Some((node.skill, learned.rank))
                })
                .collect(),
            bar: bar.iter().filter_map(|on| OnBar::of(on.entry)).collect(),
            stats: snapshot.stats,
            quests: snapshot
                .quests
                .iter()
                .map(|quest| {
                    let moment = QuestMoment {
                        is: quest.state,
                        progress: quest.progress.clone(),
                        decided: quest.decided.clone(),
                        left: quest.left,
                    };
                    (quest.quest, moment)
                })
                .collect(),
            memories: snapshot
                .memories
                .iter()
                .map(|memory| (memory.memory, memory.value.clone()))
                .collect(),
            statuses: snapshot
                .statuses
                .iter()
                .map(|held| StartsUnder {
                    status: held.effect,
                    power: held.power,
                    left: held.left,
                })
                .collect(),
            recipes: snapshot.recipe_masteries.to_vec(),
            known_areas: snapshot.known_areas.to_vec(),
            start: match snapshot.start {
                CharacterStart::InitialSpawn(_) => None,
                CharacterStart::At(place) => Some(place),
            },
        }
    }

    /// Leaves out what the game `content` holds refuses of the character, saying what: a problem
    /// with something no character can be without when that is what is wrong.
    pub fn leave_out_refused(
        &mut self,
        content: &Content,
        off: &OffFrame,
    ) -> Result<Vec<String>, ContentProblem> {
        let mut left_out = Vec::new();
        while let Some(refused) = self
            .problems(content, Some(off))
            .into_errors()
            .into_iter()
            .next()
        {
            if !self.leave_out(content, &refused.pointer) {
                return Err(refused.problem);
            }
            let what = match refused.pointer.as_str() {
                "/skills" => "the skills learned".to_owned(),
                _ => refused.problem.found,
            };
            if !left_out.contains(&what) {
                left_out.push(what);
            }
        }
        Ok(left_out)
    }

    /// Takes what is at `pointer` off the character, where it may be without it.
    fn leave_out(&mut self, content: &Content, pointer: &str) -> bool {
        fn take<T>(list: &mut Vec<T>, index: Option<usize>, room: u32) -> bool {
            let had = list.len();
            match index {
                Some(index) if index < had => {
                    list.remove(index);
                }
                _ => list.truncate(room as usize),
            }
            list.len() < had
        }
        fn take_keyed<Row: ContentFile, T>(
            map: &mut BTreeMap<ContentId<Row>, T>,
            content: &Content,
            path: Option<&str>,
        ) -> bool {
            let had = map.len();
            match path {
                Some(path) => map.retain(|id, _| id.path(content) != path),
                None => map.clear(),
            }
            map.len() < had
        }
        let settings = content.built::<GameSettings>();
        let mut parts = pointer.split('/').skip(1);
        let field = parts.next().unwrap_or_default();
        let key = parts.next().map(|part| part.replace("~1", "/"));
        let index = key.as_deref().and_then(|key| key.parse().ok());
        match field {
            "look" => self.look.take().is_some(),
            "wears" => (self.wears.as_mut()).is_some_and(|wears| take(wears, index, 0)),
            "bag" => match index.and_then(|index: usize| self.bag.get_mut(index)) {
                Some(stack) if stack.count > stack.item.get(content).stack_max() => {
                    stack.count = stack.item.get(content).stack_max();
                    true
                }
                _ => take(&mut self.bag, index, settings.slots.bag),
            },
            "bar" => take(&mut self.bar, index, settings.slots.hotbar),
            "skills" => take_keyed(&mut self.skills, content, key.as_deref()),
            "quests" => take_keyed(&mut self.quests, content, key.as_deref()),
            "memories" => take_keyed(&mut self.memories, content, key.as_deref()),
            "recipes" => take(&mut self.recipes, index, 0),
            "known_areas" => {
                let start = self.start.unwrap_or(settings.start).area;
                let known = self.known_areas.contains(&start);
                self.known_areas.push(start);
                !known
            }
            "statuses" => take(&mut self.statuses, index, 0),
            "start" => self.start.take().is_some(),
            _ => false,
        }
    }

    /// The ranks it learned, by the nodes of its class's tree that teach them.
    fn learned(&self, content: &Content) -> Vec<SnapshotSkill> {
        let tree = &self.class(content).get(content).tree;
        let node = |(skill, rank): (&SkillId, &Rank)| {
            Some(SnapshotSkill {
                node: tree.node_of(*skill)?.key.clone(),
                rank: *rank,
            })
        };
        self.skills.iter().filter_map(node).collect()
    }

    /// Everything wrong with the character in the game `content` holds: whether it starts on the
    /// ground too, where `ground` lets that be worked out.
    pub fn problems(&self, content: &Content, ground: Option<&OffFrame>) -> RowCheck {
        let mut check = RowCheck::default();
        self.stats.check_base("/stats", &mut check);
        check_name(content, self, &mut check);
        check_start(content, self, ground, &mut check);
        check_bag(content, self, &mut check);
        check_worn(content, self, &mut check);
        check_skills(content, self, &mut check);
        check_recipes(content, self, &mut check);
        check_bar(content, self, &mut check);
        check_quests(content, self, &mut check);
        check_memories(content, self, &mut check);
        check_statuses(content, self, &mut check);
        check
    }
}

/// Every test character is one a player of the game could be. What it leaves out is the settings' to
/// say, so this rests on them.
pub fn check_all(loading: &mut Loading, off: &OffFrame) {
    let content = loading.content();
    let ground = loading.thorough().then_some(off);
    for (id, character) in loading.rows::<TestCharacterDef>(&content) {
        loading.row_errors(id, character.problems(&content, ground));
    }
}

/// Whether the character starts where the game holds a character to start; on the ground there,
/// where `ground` lets that be worked out.
fn check_start(
    content: &Content,
    character: &TestCharacterDef,
    ground: Option<&OffFrame>,
    check: &mut RowCheck,
) {
    let start = character
        .start
        .unwrap_or_else(|| content.built::<GameSettings>().start);
    if let Some(problem) = area_instance::starts_inside(content, start) {
        check.problem("/start", problem);
    }
    if let Some(place) = character.start
        && ground.is_some()
        && let Err(problem) = area::check_place(content, place, ground)
    {
        check.problem("/start", problem);
    }
    if !character.known_areas.is_empty() && !character.known_areas.contains(&start.area) {
        check.error(
            "/known_areas",
            "start not known",
            start.area.path(content),
            "the known areas to include the start's area",
        );
    }
}

fn check_name(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let rules = &content.built::<GameSettings>().names;
    if names::fitted(rules, &character.name).len() < character.name.len() {
        check.error(
            "/name",
            "name too long",
            format!("a name of {} bytes", character.name.len()),
            format!("at most {} letters, as for any character", rules.max),
        );
    }
    if !names::typeable(&character.name) {
        check.error(
            "/name",
            "name no command can type",
            format!("{:?}", names::fitted(rules, &character.name)),
            "a name with no comma, and no space before or after it",
        );
    }
}

fn check_statuses(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let mut held = HashSet::new();
    for (index, under) in character.statuses.iter().enumerate() {
        if !held.insert(under.status) {
            check.error(
                format!("/statuses/{index}"),
                "status twice",
                under.status.path(content),
                "each status once",
            );
        }
    }
}

fn check_bag(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let slots = content.built::<GameSettings>().slots.bag as usize;
    if character.bag.len() > slots {
        check.error(
            "/bag",
            "bag too full",
            format!("{} stacks", character.bag.len()),
            format!("at most the bag's {slots} slots"),
        );
    }
    for (index, stack) in character.bag.iter().enumerate() {
        let at = format!("/bag/{index}/count");
        let max = stack.item.get(content).stack_max();
        check.at_least(at.clone(), stack.count, 1, "items");
        if stack.count > max {
            check.error(
                at,
                "bag too full",
                format!("{} {} in one slot", stack.count, stack.item.path(content)),
                format!("a stack of at most {max}"),
            );
        }
    }
}

fn check_worn(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    if let Some(look) = &character.look {
        look.check(content, "/look", check);
    }
    if let Some(wears) = &character.wears {
        let body = character.look(content).laid(content).map(|look| look.body);
        class::check_worn(content, "/wears", wears, body, check);
    }
}

fn check_skills(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let class = character.class(content).get(content);
    let mut picks: Vec<(NodeKey, Rank)> = Vec::new();
    let at = |skill: SkillId| format!("/skills/{}", skill.path(content).replace('/', "~1"));
    for (skill, rank) in &character.skills {
        match class.tree.node_of(*skill) {
            Some(node) => {
                skill::check_rank(check, at(*skill), content, *skill, *rank);
                picks.push((node.key.clone(), *rank));
            }
            None => check.error(
                at(*skill),
                "not in the tree",
                skill.path(content),
                format!("a skill of the {} tree", class.name),
            ),
        }
    }
    let level = class.level_at(character.xp);
    let planned = match plan(content, class, &Learned::default(), &picks, level, None) {
        Ok(planned) => planned,
        Err(refusal) => {
            let picked = class.tree.node(picks[refusal.pick()].0.as_str());
            if let (PlanRefusal::Unmet { requirement, .. }, Some(node)) = (&refusal, picked) {
                check.error(
                    at(node.skill),
                    "not unlocked",
                    refusal.sentence(content, class, &picks),
                    format!(
                        "its needs met: {}",
                        requirement.line(content).plain_words(content)
                    ),
                );
            }
            return;
        }
    };
    let granted = class.granted_points(character.xp);
    if planned.cost > granted {
        check.error(
            "/skills",
            "too many ranks",
            format!("{} points spent", planned.cost.0),
            format!("at most {}, granted by level {level}", granted.0),
        );
    }
}

fn check_bar(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let class = character.class(content).get(content);
    let worn = character.worn(content);
    let known = skill::known_from(
        content,
        Some(&class.tree),
        Some(&learned(&character.learned(content))),
        worn.iter().copied(),
        character.bag.iter().map(|stack| stack.item),
        None,
    );
    let carried = || character.bag.iter().map(|stack| stack.item);
    let slots = content.built::<GameSettings>().slots.hotbar as usize;
    if character.bar.len() > slots {
        check.error(
            "/bar",
            "bar too full",
            format!("{} entries", character.bar.len()),
            format!("at most the bar's {slots} slots"),
        );
    }
    for (index, on) in character.bar.iter().enumerate() {
        let at = format!("/bar/{index}");
        if character.bar[..index].contains(on) {
            check.error(
                at.clone(),
                "on the bar twice",
                index,
                "each skill or item once",
            );
        }
        match *on {
            OnBar::Skill(skill) => {
                let granted =
                    || carried().any(|item| skill::grants_of(content, item).contains(&skill));
                if !known.contains_key(&skill) && !granted() {
                    check.error(
                        at,
                        "skill not known",
                        skill.path(content),
                        "a skill learned in the tree, or taught by what is worn or carried",
                    );
                }
            }
            OnBar::Item(item) => {
                if !carried().any(|held| held == item) && !worn.contains(&item) {
                    check.error(
                        at,
                        "item not held",
                        item.path(content),
                        "an item in the bag or worn",
                    );
                }
            }
        }
    }
}

fn check_quests(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (quest, moment) in &character.quests {
        let at = format!("/quests/{}", quest.path(content).replace('/', "~1"));
        if moment.progress.is_empty() {
            continue;
        }
        if moment.is != QuestState::Active {
            check.error(
                format!("{at}/progress"),
                "progress on a quest that is over",
                quest.path(content),
                "progress only on a quest under way",
            );
            continue;
        }
        let def = quest.get(content);
        let goals = def.objectives().count();
        if moment.progress.len() != goals {
            check.error(
                format!("{at}/progress"),
                "progress mismatch",
                format!("{} numbers", moment.progress.len()),
                format!("{goals}, one a goal"),
            );
            continue;
        }
        let needs = def.objectives().map(Objective::need);
        for (goal, (&count, need)) in moment.progress.iter().zip(needs).enumerate() {
            if count > need {
                check.error(
                    format!("{at}/progress/{goal}"),
                    "progress out of range",
                    count,
                    format!("0 to {need}"),
                );
            }
        }
    }
}

fn check_recipes(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (index, mastered) in character.recipes.iter().enumerate() {
        let at = format!("/recipes/{index}");
        if character.recipes[..index].contains(mastered) {
            check.error(at, "mastered twice", &mastered.recipe.0, "each recipe once");
        } else if let Some(problem) = crafting::mastery_problem(content, mastered) {
            check.problem(at, problem);
        }
    }
}

fn check_memories(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (memory, value) in &character.memories {
        let holds = memory.get(content).holds.value_type();
        if !value.fits(holds) {
            check.problem(
                format!("/memories/{}", memory.path(content)),
                ContentProblem::new(
                    "memory type",
                    value.describe(),
                    format!("{}, as {} holds", holds.name(), memory.path(content)),
                ),
            );
        }
    }
}
