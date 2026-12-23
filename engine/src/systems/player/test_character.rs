use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::snapshot::{
    BagEntry, CharacterSnapshot, CharacterStart, HeardLine, QuestState, SnapshotCommandCooldown,
    SnapshotCooldown, SnapshotInstanceCooldown, SnapshotMemory, SnapshotQuest, SnapshotShop,
    SnapshotSkill, SnapshotSlot, SnapshotSpot, SnapshotStatus, carry, learned,
};
use crate::core::content::SchemaMark;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, ContentScope, Loading, NamedContent, RowCheck,
    SavedList, id, serial,
};
use crate::core::script::{content_label, saved_label};
use crate::systems::GameSettings;
use crate::systems::actor::preset::LookSource;
use crate::systems::actor::{ActorModel, appearance};
use crate::systems::area::{self, AreaId};
use crate::systems::area_instance;
use crate::systems::class::{ClassId, NodeKey};
use crate::systems::crafting::{self, RecipeKey};
use crate::systems::equipment;
use crate::systems::item::{ItemId, ItemStack};
use crate::systems::quest::{Objective, QuestId};
use crate::systems::skill::learn::{PlanRefusal, plan};
use crate::systems::skill::{self, HotbarEntry, Learned, Rank, SkillId};
use crate::systems::stat::Stats;

pub type TestCharacterId = ContentId<TestCharacterDef>;

/// A character a designer plays the game as to try it, as far along as the file says. It holds
/// every moment as time ago or time left, counted from when it joins.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCharacterDef {
    /// The character's name.
    pub name: String,
    /// The class the character is of.
    pub class: ClassId,
    pub appearance: LookSource,
    /// Experience earned so far, which sets the level.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub xp: u32,
    /// Skills learned in the class tree, and to what rank.
    #[schemars(transform = SchemaMark::Usage.with("learned ranks, by node of the class tree"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub skills: Vec<SnapshotSkill>,
    /// The recipes mastered for good, besides those the skills give.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub recipe_masteries: Vec<RecipeKey>,
    /// What sits on the hotbar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hotbar: Vec<SnapshotSlot>,
    /// The skill a click on an enemy uses.
    #[schemars(transform = SchemaMark::Blank.with("no basic attack"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basic_attack: Option<SkillId>,
    /// Base stats that replace those every character starts with.
    #[schemars(extend("default" = Stats::default()))]
    #[serde(default, skip_serializing_if = "Stats::is_empty")]
    pub stats: Stats,
    /// What the bag holds.
    #[schemars(transform = SchemaMark::Usage.with("from the bag"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bag: Vec<BagEntry>,
    /// Put on in order, each where equipping puts it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equipped: Vec<ItemId>,
    /// The areas the character has been to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub known_areas: Vec<AreaId>,
    /// Quests taken or finished.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quests: Vec<SnapshotQuest>,
    /// The quests the tracker shows, in its order. Without it, every active quest, as listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked_quests: Option<Vec<QuestId>>,
    /// What the game remembers about the character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub memories: Vec<SnapshotMemory>,
    /// Lines of dialogue the character has already heard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub lines_heard: Vec<HeardLine>,
    /// What has happened to the character at shops.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub shops: Vec<SnapshotShop>,
    /// Statuses on the character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub statuses: Vec<SnapshotStatus>,
    /// The skills still cooling down.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub cooldowns: Vec<SnapshotCooldown>,
    /// The commands still cooling down.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub command_cooldowns: Vec<SnapshotCommandCooldown>,
    /// The instanced areas they started too lately to start again yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub instance_cooldowns: Vec<SnapshotInstanceCooldown>,
    /// The spot they rise on after a fall, in the area they start in. Without it, where they
    /// start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rises_at: Option<SnapshotSpot>,
    /// Where the character appears on joining.
    pub start: CharacterStart,
}

impl NamedContent for TestCharacterDef {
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
    /// Puts `stack` in the bag's first slot no other stack is in.
    pub fn carry(&mut self, stack: ItemStack) {
        carry(&mut self.bag, stack);
    }

    /// The character as it would be saved.
    pub fn snapshot(&self, content: &Content) -> CharacterSnapshot {
        self.snapshot_in(&ContentScope::of(content))
    }

    /// The character as it would be saved in the game whose files `scope` names.
    pub(super) fn snapshot_in(&self, scope: &ContentScope) -> CharacterSnapshot {
        CharacterSnapshot {
            name: self.name.clone(),
            class: self.class,
            appearance: self.appearance.clone(),
            xp: self.xp,
            skills: self.skills.clone(),
            recipe_masteries: self.recipe_masteries.clone().into(),
            hotbar: self.hotbar.clone().into(),
            basic_attack: self.basic_attack,
            stats: self.stats.clone(),
            bag: self.bag.clone().into(),
            equipped: self.equipped.clone().into(),
            known_areas: self.known_areas.clone().into(),
            quests: self.quests.clone().into(),
            tracked_quests: self.tracked_quests.clone().map(SavedList::from),
            memories: self.memories.clone().into(),
            lines_heard: self
                .lines_heard
                .iter()
                .map(|line| HeardLine {
                    script: saved_label(scope, &line.script),
                    node: line.node.clone(),
                })
                .collect(),
            shops: self.shops.clone().into(),
            statuses: self.statuses.clone().into(),
            cooldowns: self.cooldowns.clone().into(),
            command_cooldowns: self.command_cooldowns.clone().into(),
            instance_cooldowns: self.instance_cooldowns.clone().into(),
            rises_at: self.rises_at,
            start: self.start,
            history: Vec::new(),
        }
    }

    /// `snapshot` as a character a designer tries the game as, in the game whose files `scope`
    /// names: without its history, and without what it kept aside.
    pub fn of(snapshot: CharacterSnapshot, scope: &ContentScope) -> TestCharacterDef {
        TestCharacterDef {
            name: snapshot.name,
            class: snapshot.class,
            appearance: snapshot.appearance,
            xp: snapshot.xp,
            skills: snapshot.skills,
            recipe_masteries: snapshot.recipe_masteries.to_vec(),
            hotbar: snapshot.hotbar.to_vec(),
            basic_attack: snapshot.basic_attack,
            stats: snapshot.stats,
            bag: snapshot.bag.to_vec(),
            equipped: snapshot.equipped.to_vec(),
            known_areas: snapshot.known_areas.to_vec(),
            quests: snapshot.quests.to_vec(),
            tracked_quests: snapshot.tracked_quests.map(|tracked| tracked.to_vec()),
            memories: snapshot.memories.to_vec(),
            lines_heard: snapshot
                .lines_heard
                .into_iter()
                .map(|line| HeardLine {
                    script: content_label(scope, &line.script),
                    node: line.node,
                })
                .collect(),
            shops: snapshot.shops.to_vec(),
            statuses: snapshot.statuses.to_vec(),
            cooldowns: snapshot.cooldowns.to_vec(),
            command_cooldowns: snapshot.command_cooldowns.to_vec(),
            instance_cooldowns: snapshot.instance_cooldowns.to_vec(),
            rises_at: snapshot.rises_at,
            start: snapshot.start,
        }
    }

    /// Leaves out what the game `content` holds refuses of the character, saying what: a problem
    /// with something no character can be without when that is what is wrong.
    pub(super) fn leave_out_refused(
        &mut self,
        content: &Content,
    ) -> Result<Vec<String>, ContentProblem> {
        let mut left_out = Vec::new();
        while let Some(refused) = self
            .problems(content, true)
            .into_errors()
            .into_iter()
            .next()
        {
            if !self.leave_out(content, &refused.pointer) {
                return Err(refused.problem);
            }
            let what = refused.problem.found;
            if !left_out.contains(&what) {
                left_out.push(what);
            }
        }
        Ok(left_out)
    }

    /// Takes what is at `pointer` off the character, where it may be without it.
    fn leave_out(&mut self, content: &Content, pointer: &str) -> bool {
        fn take<T>(list: &mut Vec<T>, index: Option<usize>) -> bool {
            match index {
                Some(index) if index < list.len() => {
                    list.remove(index);
                    true
                }
                _ => !std::mem::take(list).is_empty(),
            }
        }
        let mut parts = pointer.split('/').skip(1);
        let field = parts.next().unwrap_or_default();
        let index = parts.next().and_then(|part| part.parse().ok());
        match field {
            "skills" => take(&mut self.skills, index),
            "recipe_masteries" => take(&mut self.recipe_masteries, index),
            "hotbar" => take(&mut self.hotbar, index),
            "basic_attack" => self.basic_attack.take().is_some(),
            "bag" => match index.and_then(|index| self.bag.get_mut(index)) {
                Some(entry) if entry.count > entry.item.get(content).stack_max() => {
                    entry.count = entry.item.get(content).stack_max();
                    true
                }
                _ => take(&mut self.bag, index),
            },
            "equipped" => take(&mut self.equipped, index),
            "quests" => take(&mut self.quests, index),
            "memories" => take(&mut self.memories, index),
            "shops" => take(&mut self.shops, index),
            "known_areas" => {
                let start = self.start.place(content.built::<GameSettings>()).area;
                let known = self.known_areas.contains(&start);
                self.known_areas.push(start);
                !known
            }
            _ => false,
        }
    }

    /// Everything wrong with the character in the game `content` holds: whether it starts on the
    /// ground too, when `thorough`. What rests on the game's settings is left out where they
    /// didn't load.
    pub fn problems(&self, content: &Content, thorough: bool) -> RowCheck {
        let settings = content.try_built::<GameSettings>();
        let mut check = RowCheck::default();
        check_start(content, settings, self, thorough, &mut check);
        check_bag(content, settings, self, &mut check);
        check_equipment(content, self, &mut check);
        check_skills(content, self, &mut check);
        check_masteries(content, self, &mut check);
        check_hotbar(content, settings, self, &mut check);
        check_quests(content, self, &mut check);
        check_memories(content, self, &mut check);
        check_shops(content, self, &mut check);
        check
    }
}

pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let thorough = loading.thorough();
    for (id, character) in loading.rows::<TestCharacterDef>(&content) {
        loading.row_errors(id, character.problems(&content, thorough));
    }
}

/// Whether the character starts where the game holds a character to start; on the ground there,
/// when `thorough`.
fn check_start(
    content: &Content,
    settings: Option<&GameSettings>,
    character: &TestCharacterDef,
    thorough: bool,
    check: &mut RowCheck,
) {
    let start = match character.start {
        CharacterStart::InitialSpawn(_) => settings.map(|settings| settings.initial_spawn),
        CharacterStart::At(place) => Some(place),
    };
    if let Some(problem) = start.and_then(|start| area_instance::starts_inside(content, start)) {
        check.problem("/start", problem);
    }
    if let CharacterStart::At(place) = character.start
        && thorough
        && let Err(problem) = area::check_place(content, place)
    {
        check.problem("/start", problem);
    }
    if let Some(start) = start
        && !character.known_areas.is_empty()
        && !character.known_areas.contains(&start.area)
    {
        check.error(
            "/known_areas",
            "start not known",
            start.area.path(content),
            "the known areas to include the start's area",
        );
    }
}

fn check_bag(
    content: &Content,
    settings: Option<&GameSettings>,
    character: &TestCharacterDef,
    check: &mut RowCheck,
) {
    let slots = settings.map(|settings| settings.slots.bag);
    for (index, entry) in character.bag.iter().enumerate() {
        if let Some(slots) = slots
            && entry.slot >= slots
        {
            check.error(
                format!("/bag/{index}/slot"),
                "slot past the bag",
                entry.slot,
                format!("a slot below the bag's {slots}"),
            );
        }
        if character.bag[..index]
            .iter()
            .any(|earlier| earlier.slot == entry.slot)
        {
            check.error(
                format!("/bag/{index}/slot"),
                "slot taken twice",
                entry.slot,
                "a slot no other stack of the bag is in",
            );
        }
        let stack = entry.stack();
        let item = stack.item.get(content);
        let max = item.stack_max();
        if stack.count == 0 {
            check.error(
                format!("/bag/{index}/count"),
                "empty stack",
                0,
                "at least 1",
            );
        } else if stack.count > max {
            check.error(
                format!("/bag/{index}/count"),
                "bag too full",
                format!("{} {} in one slot", stack.count, stack.item.path(content)),
                format!("a stack of at most {max}"),
            );
        }
    }
}

fn check_equipment(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let look = character.appearance.resolve(content);
    let Some(model) = ActorModel::loaded(content, look.model) else {
        return;
    };
    appearance::check(content, look, "/appearance", check);
    equipment::check_put_on(content, model, &character.equipped, "/equipped", check);
}

fn check_skills(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    let class = character.class.get(content);
    for (index, learned) in character.skills.iter().enumerate() {
        if character.skills[..index]
            .iter()
            .any(|earlier| earlier.node == learned.node)
        {
            check.error(
                format!("/skills/{index}/node"),
                "node listed twice",
                &learned.node,
                "each node once",
            );
        }
    }
    let picks: Vec<(NodeKey, Rank)> = character
        .skills
        .iter()
        .map(|learned| (learned.node.clone(), learned.rank))
        .collect();
    let level = class.level_at(character.xp);
    let planned = match plan(content, class, &Learned::default(), &picks, level, |_| true) {
        Ok(planned) => planned,
        Err(refusal) => {
            let pick = refusal.pick();
            let (key, rank) = &picks[pick];
            match &refusal {
                PlanRefusal::NotInTree { .. } => check.problem(
                    format!("/skills/{pick}/node"),
                    ContentProblem::new(
                        "unknown node",
                        key,
                        format!("a node of the {} tree", class.name),
                    )
                    .near(id::nearest(
                        class.tree.0.keys().map(|key| &key.0),
                        key.as_str(),
                    )),
                ),
                PlanRefusal::OutOfRange { .. } | PlanRefusal::NotAbove { .. } => {
                    if let Some(node) = class.tree.node(key) {
                        skill::check_rank(
                            check,
                            format!("/skills/{pick}/rank"),
                            content,
                            node.skill,
                            *rank,
                        );
                    }
                }
                PlanRefusal::Unmet { requirement, .. } => check.error(
                    format!("/skills/{pick}"),
                    "not unlocked",
                    refusal.sentence(content, class, &picks),
                    format!(
                        "its requirement met: {}",
                        requirement.line(content, &class.tree).plain_words(content)
                    ),
                ),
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

fn check_hotbar(
    content: &Content,
    settings: Option<&GameSettings>,
    character: &TestCharacterDef,
    check: &mut RowCheck,
) {
    let class = character.class.get(content);
    let known = skill::known_from(
        content,
        Some(&class.tree),
        Some(&learned(&character.skills)),
        character.equipped.iter().copied(),
        character.bag.iter().map(|stack| stack.item),
        None,
    );
    let held = |item: ItemId| {
        character.bag.iter().any(|stack| stack.item == item) || character.equipped.contains(&item)
    };
    let waits_in_bag = |skill: SkillId| {
        character
            .bag
            .iter()
            .any(|stack| skill::grants_of(content, stack.item).contains(&skill))
    };
    let slots = settings.map(|settings| settings.slots.hotbar);
    for (index, slot) in character.hotbar.iter().enumerate() {
        if let Some(slots) = slots
            && slot.slot.0 >= slots
        {
            check.error(
                format!("/hotbar/{index}/slot"),
                "out of range",
                slot.slot.0,
                format!("0 to {}", slots - 1),
            );
        }
        if character.hotbar[..index]
            .iter()
            .any(|earlier| earlier.slot == slot.slot)
        {
            check.error(
                format!("/hotbar/{index}/slot"),
                "slot listed twice",
                slot.slot.0,
                "each slot once",
            );
        }
        match slot.entry {
            HotbarEntry::Skill(skill) if !known.contains_key(&skill) && !waits_in_bag(skill) => {
                check.error(
                    format!("/hotbar/{index}/entry"),
                    "skill not known",
                    skill.path(content),
                    "a skill learned in the tree, or granted by gear worn or in the bag",
                )
            }
            HotbarEntry::Item(item) if !held(item) => check.error(
                format!("/hotbar/{index}/entry"),
                "item not held",
                item.path(content),
                "an item in the bag or worn",
            ),
            _ => {}
        }
    }
    if let Some(skill) = character.basic_attack {
        if !known.contains_key(&skill) {
            check.error(
                "/basic_attack",
                "skill not known",
                skill.path(content),
                "a skill learned in the tree or granted by worn gear",
            );
        } else if !skill.get(content).basic_attack {
            check.error(
                "/basic_attack",
                "not a basic attack",
                skill.path(content),
                "a skill flagged basic_attack",
            );
        }
    }
}

fn check_quests(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (index, entry) in character.quests.iter().enumerate() {
        if character.quests[..index]
            .iter()
            .any(|earlier| earlier.quest == entry.quest)
        {
            check.error(
                format!("/quests/{index}/quest"),
                "quest listed twice",
                entry.quest.path(content),
                "each quest once",
            );
        }
        if entry.state != QuestState::Active || entry.progress.is_empty() {
            continue;
        }
        let def = entry.quest.get(content);
        let objectives = def.objectives().count();
        if entry.progress.len() != objectives {
            check.error(
                format!("/quests/{index}/progress"),
                "progress mismatch",
                format!("{} counts", entry.progress.len()),
                format!("{objectives}, one per objective"),
            );
            continue;
        }
        for (objective, (&count, need)) in entry
            .progress
            .iter()
            .zip(def.objectives().map(Objective::need))
            .enumerate()
        {
            if count > need {
                check.error(
                    format!("/quests/{index}/progress/{objective}"),
                    "progress out of range",
                    count,
                    format!("0 to {need}"),
                );
            }
        }
    }
}

fn check_masteries(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (index, mastery) in character.recipe_masteries.iter().enumerate() {
        let at = format!("/recipe_masteries/{index}");
        if character.recipe_masteries[..index].contains(mastery) {
            check.error(
                at,
                "mastery listed twice",
                &mastery.recipe.0,
                "each recipe once",
            );
        } else if let Some(problem) = crafting::mastery_problem(content, mastery) {
            check.problem(at, problem);
        }
    }
}

fn check_memories(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (index, remembered) in character.memories.iter().enumerate() {
        let ty = remembered.memory.get(content).ty;
        if !remembered.value.fits(ty) {
            check.error(
                format!("/memories/{index}/value"),
                "memory type",
                remembered.value.describe(),
                format!(
                    "{}, the type of {}",
                    ty.name(),
                    remembered.memory.path(content)
                ),
            );
        }
    }
}

fn check_shops(content: &Content, character: &TestCharacterDef, check: &mut RowCheck) {
    for (index, visited) in character.shops.iter().enumerate() {
        let wares = visited.shop.get(content).sells().count() as u32;
        for (entry, stock) in visited.stock.iter().enumerate() {
            if stock.ware >= wares {
                check.error(
                    format!("/shops/{index}/stock/{entry}/ware"),
                    "unknown ware",
                    stock.ware,
                    format!(
                        "0 to {}, a ware of {}",
                        wares.saturating_sub(1),
                        visited.shop.path(content)
                    ),
                );
            }
        }
    }
}
