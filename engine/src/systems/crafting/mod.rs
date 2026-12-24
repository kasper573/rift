pub mod panel;
pub mod query;

use crate::core::script::EventDef;
use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Scripts;
use crate::core::script::{Vocabulary, WordsDef};
use crate::systems::area;
use std::borrow::Cow;
use std::collections::BTreeSet;

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, Loading, RowCheck, SchemaMark, id, serial,
};
use crate::core::math::Rng;
use crate::core::script::{
    Arrow, CLOSED, Compiler, EffectDef, EffectStep, NEXT, ScriptFault, Value, ValueType,
};
use crate::core::script::{
    EffectCall, EventKind, Expr, FlowKey, Instances, Owner, RunnerKind, ScriptModule, ScriptedRow,
    listed_scripts,
};
use crate::core::text::LineText;
use crate::core::time::{self, UnixMillis, WallClock};
use crate::core::units::{Percent, PlaybackRate, Seconds};
use crate::systems::actor::HandsAtWork;
use crate::systems::actor::playing::{self, Motion};
use crate::systems::actor::skeleton::MoveName;
use crate::systems::aim as effects;
use crate::systems::aim::Reaching;
use crate::systems::attention::{AttentionId, MarkPicture, Marks};
use crate::systems::dialogue;
use crate::systems::dialogue::text::ScriptText;
use crate::systems::item::{self, Inventory, ItemId, ItemStack};
use crate::systems::messages::{self, messages};
use crate::systems::notification;
use crate::systems::notification::pop::PopShader;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{player_requests, session};
use crate::systems::prompt::{self, Asked, PromptKind};
use crate::systems::resource::work::{WorkDef, WorkId};
use crate::systems::shop::ShopDef;
use crate::systems::skill;
use crate::systems::stat::{self, StatKind};
use crate::systems::window::{AnswerCount, OpenWindow, WindowStep};

messages! {
    /// What the game says of crafting.
    pub struct CraftingMessages {
        /// The button crafting what a player placed in a crafting prompt.
        craft,
        /// The button calling off the craft a crafting prompt has under way.
        cancel,
        /// The heading over the recipes a crafting prompt lists.
        recipes,
        /// What a crafting prompt says of items placed that are no recipe of its own.
        no_recipe,
        /// What a crafting prompt asks as the items placed are several recipes.
        choose_result,
        /// What bursts out of a crafter as a craft of theirs fails.
        failed,
        /// What a crafting prompt says of a recipe that requires a mastery its player lacks.
        requires_mastery,
        /// What the recipe list says of choosing one of its recipes.
        choosing_places,
        /// What a recipe the player has the materials for says of itself.
        can_make,
        /// What a recipe the player lacks materials for says of itself.
        materials_missing,
        /// How a screen reader names a recipe: `{name}`, and its `{state}`, one of `locked`, `can_make`
        /// or `missing`.
        recipe_named(name: Text, state: Text),
        /// What the result slot says as what is placed makes either of several things.
        makes_either,
        /// How a screen reader names what a craft makes, `{result}`.
        result_named(result: Text),
        /// How a screen reader names the result slot while it makes nothing.
        result_nothing,
        /// What the result slot says while nothing is placed.
        nothing_yet,
        /// How many crafts, `{count}`, the materials placed make.
        crafts(count: Number),
        /// How often a craft comes off, `{percent}` in a hundred.
        chance(percent: Number),
        /// How a screen reader names what a result says of itself: its name `{name}` and a note `{note}`.
        result_described(name: Text, note: Text),
        /// What the player is asked before crafting `{result}`, which may fail.
        confirm_risk[result: Line],
        /// How likely the `{count}` crafts placed are to come off, each `{percent}` in a hundred,
        /// where the player is warned of failing.
        risk(count: Number, percent: Number),
        /// What failing a craft costs.
        failing_spends,
        /// The button that crafts what may fail.
        craft_anyway,
        /// The button that backs out of a craft that may fail.
        keep_materials,
        /// What the player is told while a craft is under way: `{cancel}` calls it off.
        nothing_spent(cancel: Text),
        /// How one of several results is chosen, the input `{key}` where it stands.
        choose_hint[key: Line],
    }
}

pub type RecipeBookId = ContentId<RecipeBookDef>;

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};
    app.replicate_private::<CraftingView>()
        .replicate_private::<RecipeMasteries>()
        .add_client_message::<CraftingRequest>();
}

/// Recipes kept together, for scripts to open crafting prompts from.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeBookDef {
    /// The marker shown over whoever or whatever offers these recipes.
    pub mark: MarkPicture,
    /// The labour a crafter is seen doing, unless its recipe names one of its own.
    pub work: WorkId,
    /// In the order the crafting window lists them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    pub recipes: Vec<Recipe>,
    /// Scripts that run on the recipe book.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptModule>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    /// Its name within the book, by which a mastery names it: the name the file of the first item it
    /// makes was made by, unless the book says otherwise.
    pub key: RecipeId,
    /// What one craft gives, all of it together.
    pub makes: Vec<ItemStack>,
    /// What one craft takes. Every one is spent.
    pub from: Vec<ItemStack>,
    /// How long one craft takes at a crafting speed of 100%.
    pub takes: Seconds,
    /// The work its crafter is seen doing while it is under way, in place of the book's.
    pub work: Option<WorkId>,
    /// How often a craft of it comes off. One that fails spends its materials and makes
    /// nothing.
    pub chance: Percent,
    /// Whether only a crafter who masters it makes it. Every crafter is shown it all the same.
    pub mastery: bool,
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::Tabled.with(true))]
#[serde(deny_unknown_fields)]
struct RecipeRow {
    /// What one craft gives, all of it together.
    makes: Vec<ItemStack>,
    /// What one craft takes. Every one is spent.
    from: Vec<ItemStack>,
    /// How long one craft takes at a crafting speed of 100%.
    #[schemars(title = "Seconds")]
    #[schemars(transform = SchemaMark::Least.with(0))]
    takes: Seconds,
    /// The work its crafter is seen doing while it is under way.
    #[schemars(transform = SchemaMark::Blank.with("the book's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work: Option<WorkId>,
    /// How often a craft of it comes off. One that fails spends its materials and makes nothing.
    #[schemars(extend("default" = 100))]
    #[serde(default = "Percent::whole", skip_serializing_if = "Percent::is_whole")]
    chance: Percent,
    /// Whether only a crafter who masters it makes it. Every crafter is shown it all the same.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    mastery: bool,
    /// What saves and masteries know it by.
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("the name the first item's file was made by"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<RecipeId>,
}

/// The key of a recipe that makes `makes` and names none.
fn made_as(makes: &[ItemStack]) -> RecipeId {
    let first = makes.first().and_then(|stack| stack.item.made_as());
    RecipeId(first.unwrap_or_default())
}

impl Serialize for Recipe {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let made_as = made_as(&self.makes);
        RecipeRow {
            makes: self.makes.clone(),
            from: self.from.clone(),
            takes: self.takes,
            work: self.work,
            chance: self.chance,
            mastery: self.mastery,
            key: Some(self.key.clone()).filter(|key| *key != made_as),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Recipe {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Recipe, D::Error> {
        let row = RecipeRow::deserialize(deserializer)?;
        Ok(Recipe {
            key: row.key.unwrap_or_else(|| made_as(&row.makes)),
            makes: row.makes,
            from: row.from,
            takes: row.takes,
            work: row.work,
            chance: row.chance,
            mastery: row.mastery,
        })
    }
}

impl JsonSchema for Recipe {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Recipe")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        RecipeRow::json_schema(generator)
    }
}

/// The name of a recipe within its book.
#[derive(
    JsonSchema, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct RecipeId(pub String);

/// A recipe by the book that holds it and its name within the book.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(deny_unknown_fields)]
pub struct RecipeKey {
    /// The recipe book.
    pub book: RecipeBookId,
    /// The recipe in that book.
    pub recipe: RecipeId,
}

impl RecipeKey {
    pub fn get<'a>(&self, content: &'a Content) -> Option<&'a Recipe> {
        self.book
            .get(content)
            .recipes
            .iter()
            .find(|recipe| recipe.key == self.recipe)
    }
}

impl ContentFile for RecipeBookDef {
    const TABLE: &'static str = "recipe_book";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        for (index, recipe) in self.recipes.iter().enumerate() {
            let at = format!("/recipes/{index}");
            if self.recipes[..index]
                .iter()
                .any(|earlier| earlier.key == recipe.key)
            {
                check.error(
                    format!("{at}/key"),
                    "key twice",
                    &recipe.key.0,
                    "a name of its own for each recipe, as saves know it by",
                );
            }
            check_stacks(
                check,
                format!("{at}/makes"),
                &recipe.makes,
                ContentProblem::new("nothing made", "no items made", "at least one item made"),
                "made item listed twice",
            );
            check_stacks(
                check,
                format!("{at}/from"),
                &recipe.from,
                ContentProblem::new(
                    "nothing to make it from",
                    "no materials",
                    "at least one material",
                ),
                "material listed twice",
            );
            check.at_least(format!("{at}/takes"), recipe.takes.0, 0.0, "seconds");
            check.range(
                format!("{at}/chance"),
                recipe.chance.0,
                0.0,
                100.0,
                "percent",
            );
        }
    }
}

/// One side of a recipe: at least one stack, each of one item or more, and no item twice.
fn check_stacks(
    check: &mut RowCheck,
    at: String,
    stacks: &[ItemStack],
    none: ContentProblem,
    twice: &'static str,
) {
    if stacks.is_empty() {
        check.problem(at.clone(), none);
    }
    for (nth, stack) in stacks.iter().enumerate() {
        check.at_least(format!("{at}/{nth}/count"), stack.count, 1, "items");
        if stacks[..nth]
            .iter()
            .any(|earlier| earlier.item == stack.item)
        {
            check.problem(
                format!("{at}/{nth}"),
                ContentProblem::new(
                    twice,
                    format!("entry {}", nth + 1),
                    "each item once, with its whole amount",
                ),
            );
        }
    }
}

impl ScriptedRow for RecipeBookDef {
    const OWNER: RunnerKind = RECIPE_BOOK_RUNNER;

    fn scripts(&self) -> Vec<(String, &ScriptModule)> {
        listed_scripts(&self.scripts)
    }
}

impl RecipeBookDef {
    /// The labour a crafter is seen doing while a craft of `recipe` is under way.
    pub fn work_of<'c>(&self, recipe: &Recipe, content: &'c Content) -> &'c WorkDef {
        recipe.work.unwrap_or(self.work).get(content)
    }
}

impl Recipe {
    /// How many times over `placed` is this recipe: every material in the same whole multiple
    /// of its amount, and nothing besides.
    pub fn times(&self, placed: &[ItemStack]) -> Option<u32> {
        let counted = |item: ItemId| {
            placed
                .iter()
                .filter(|stack| stack.item == item)
                .fold(0u32, |total, stack| total.saturating_add(stack.count))
        };
        let wanted = |item: ItemId| self.from.iter().any(|material| material.item == item);
        if placed.iter().any(|stack| !wanted(stack.item)) {
            return None;
        }
        let first = self.from.first()?;
        let times = counted(first.item).checked_div(first.count)?;
        let exact = self
            .from
            .iter()
            .all(|material| material.count.checked_mul(times) == Some(counted(material.item)));
        (times > 0 && exact).then_some(times)
    }

    /// What `times` crafts give.
    pub fn products(&self, times: u32) -> Vec<ItemStack> {
        scaled(&self.makes, times)
    }

    /// What `times` crafts take.
    pub fn materials(&self, times: u32) -> Vec<ItemStack> {
        scaled(&self.from, times)
    }

    /// How long `times` crafts take a crafter of crafting speed `speed`.
    pub fn takes_at(&self, times: u32, speed: Percent) -> Seconds {
        let rate = (speed.0 / 100.0).max(f32::EPSILON);
        Seconds(self.takes.0 * times as f32 / rate)
    }

    pub fn makes_item(&self, item: ItemId) -> bool {
        self.makes.iter().any(|stack| stack.item == item)
    }

    /// Whether a craft of it can fail.
    pub fn may_fail(&self) -> bool {
        self.chance < Percent::WHOLE
    }

    /// How many of `times` crafts come off, each on a draw of its own.
    fn come_off(&self, times: u32, rng: &mut Rng) -> u32 {
        (0..times).filter(|_| self.chance.rolled(rng)).count() as u32
    }
}

/// `stacks` `times` over: nothing at all, no times over.
fn scaled(stacks: &[ItemStack], times: u32) -> Vec<ItemStack> {
    stacks
        .iter()
        .filter(|_| times > 0)
        .map(|stack| ItemStack::new(stack.item, stack.count.saturating_mul(times)))
        .collect()
}

/// Where a crafting prompt reads the recipes it makes.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CraftSource {
    /// Every recipe of `book`.
    Book { book: RecipeBookId },
    /// Only the recipes of `book` that make one of `items`.
    Subset {
        book: RecipeBookId,
        items: Vec<ItemId>,
    },
}

impl CraftSource {
    pub fn book(&self) -> RecipeBookId {
        match self {
            CraftSource::Book { book } | CraftSource::Subset { book, .. } => *book,
        }
    }

    fn takes(&self, recipe: &Recipe) -> bool {
        match self {
            CraftSource::Book { .. } => true,
            CraftSource::Subset { items, .. } => items.iter().any(|item| recipe.makes_item(*item)),
        }
    }
}

/// A recipe a crafting prompt makes, and where its book holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Craftable<'a> {
    pub key: RecipeKey,
    pub recipe: &'a Recipe,
}

/// The recipes a prompt opened from `from` makes: each source's, in the order the sources and
/// their books hold them, a recipe two sources share once.
pub fn recipes<'a>(content: &'a Content, from: &[CraftSource]) -> Vec<Craftable<'a>> {
    let mut found: Vec<Craftable> = Vec::new();
    for source in from {
        let book = source.book();
        for recipe in &book.get(content).recipes {
            let key = RecipeKey {
                book,
                recipe: recipe.key.clone(),
            };
            if source.takes(recipe) && found.iter().all(|craftable| craftable.key != key) {
                found.push(Craftable { key, recipe });
            }
        }
    }
    found
}

/// The recipes `keys` name, in their order.
pub fn craftables<'a>(content: &'a Content, keys: &[RecipeKey]) -> Vec<Craftable<'a>> {
    keys.iter()
        .filter_map(|key| {
            let recipe = key.get(content)?;
            Some(Craftable {
                key: key.clone(),
                recipe,
            })
        })
        .collect()
}

/// The recipes among `recipes` that `placed` is a whole number of times, with that number.
pub fn matches<'a>(recipes: &[Craftable<'a>], placed: &[ItemStack]) -> Vec<(Craftable<'a>, u32)> {
    recipes
        .iter()
        .filter_map(|craftable| Some((craftable.clone(), craftable.recipe.times(placed)?)))
        .collect()
}

/// The recipes a character masters for good, whatever skills it knows.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RecipeMasteries(pub BTreeSet<RecipeKey>);

/// Whether `who` masters `recipe`: for good, or by a skill it knows.
pub fn masters(world: &World, who: Entity, recipe: &RecipeKey) -> bool {
    let content = world.resource::<Content>();
    world
        .get::<RecipeMasteries>(who)
        .is_some_and(|held| held.0.contains(recipe))
        || skill::known(world, who)
            .keys()
            .any(|skill| skill.get(content).masters.contains(recipe))
}

/// Whether `craftable` requires a mastery `who` lacks.
pub fn locked(world: &World, who: Entity, craftable: &Craftable) -> bool {
    craftable.recipe.mastery && !masters(world, who, &craftable.key)
}

/// What is wrong with naming `key` as a mastery, if anything.
pub fn mastery_problem(content: &Content, key: &RecipeKey) -> Option<ContentProblem> {
    let book = key.book.get(content);
    match key.get(content) {
        None => Some(
            ContentProblem::new(
                "unknown recipe",
                &key.recipe.0,
                format!("the name of a recipe of {}", key.book.path(content)),
            )
            .near(id::nearest(
                book.recipes.iter().map(|recipe| &recipe.key.0),
                &key.recipe.0,
            )),
        ),
        Some(recipe) if !recipe.mastery => Some(ContentProblem::new(
            "not a mastery recipe",
            &key.recipe.0,
            "a recipe that requires mastery",
        )),
        Some(_) => None,
    }
}

/// `mastery_problem`, as a script reports it.
pub fn mastery_fault(content: &Content, key: &RecipeKey) -> Result<(), ScriptFault> {
    match mastery_problem(content, key) {
        Some(problem) => Err(ScriptFault::new(
            problem.rule,
            format!("{}, got {}", problem.expected, problem.found),
        )),
        None => Ok(()),
    }
}

/// Has a character master a recipe for good: one that requires mastery, which they then make
/// wherever its book is opened.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("crafting"))]
pub struct MasterRecipe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub recipe: RecipeKey,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for MasterRecipe {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        mastery_fault(cx.content, &self.recipe)?;
        let who = effects::aim_anywhere(cx, &self.who)?;
        let recipe = self.recipe.clone();
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_character_anywhere(world, cx, &who);
            let recipe = recipe.clone();
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching::quietly(NEXT),
                move |world, player| {
                    let mut held = world
                        .get::<RecipeMasteries>(player)
                        .cloned()
                        .unwrap_or_default();
                    if held.0.insert(recipe) {
                        world.entity_mut(player).insert(held);
                    }
                    Ok(())
                },
            )
        }))
    }
}

/// Opens a crafting prompt until it closes: an item prompt whose slots are matched against the
/// recipes of `from`, crafting what they make as often as its player likes, each craft in the time
/// its recipe takes. Its window lists every recipe it makes.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("crafting"))]
pub struct OpenCrafting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<ScriptText>,
    pub from: Vec<CraftSource>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub closed: Arrow,
}

impl EffectDef for OpenCrafting {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(CLOSED => closed);
    fn pauses(&self) -> bool {
        true
    }
    fn keeps_box(&self) -> bool {
        true
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        for source in &self.from {
            let CraftSource::Subset { book, items } = source else {
                continue;
            };
            let made = &book.get(cx.content).recipes;
            if let Some(item) = items
                .iter()
                .find(|item| !made.iter().any(|recipe| recipe.makes_item(**item)))
            {
                return Err(ScriptFault::new(
                    "not in the book",
                    format!(
                        "an item {} has a recipe for, got {}",
                        book.path(cx.content),
                        item.path(cx.content)
                    ),
                ));
            }
        }
        let known = recipes(cx.content, &self.from);
        let slots = known
            .iter()
            .map(|craftable| craftable.recipe.from.len() as u32)
            .max()
            .ok_or_else(|| ScriptFault::new("no recipes", "a book with a recipe to make"))?;
        let made: Vec<RecipeKey> = known.into_iter().map(|craftable| craftable.key).collect();
        let who = effects::aim(cx, &self.who)?;
        let values = self
            .text
            .iter()
            .flat_map(WordsDef::values)
            .map(|value| cx.expr(value, ValueType::Text))
            .collect::<Result<Vec<_>, _>>()?;
        let (title, text, camera) = (self.title.clone(), self.text.clone(), cx.camera());
        Ok(Box::new(move |world, flow, cx| {
            let Some(player) = effects::aimed_character(world, cx, &who) else {
                return EffectStep::Done;
            };
            let spoken: Vec<_> = values.iter().map(|value| value(world, cx)).collect();
            let asked = Asked {
                title: title.clone(),
                text: text.as_ref().map(|text| text.said(&spoken)),
                slots,
                camera,
                on_leave: CLOSED,
            };
            if !prompt::open(world, player, flow, asked, PromptKind::Hosted) {
                return EffectStep::Done;
            }
            world.entity_mut(player).insert((
                CraftingSession { flow },
                CraftingView {
                    recipes: made.clone(),
                    answered: AnswerCount::default(),
                    making: None,
                },
            ));
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        self.from
            .iter()
            .map(|source| Reach::new(Crafts(source.book())))
            .collect()
    }
}

/// What a crafting prompt adds to the prompt its player sees: the recipes it makes, how many
/// crafts it has seen through, made or failed, and the craft under way.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CraftingView {
    pub recipes: Vec<RecipeKey>,
    pub answered: AnswerCount,
    pub making: Option<CraftUnderWay>,
}

/// A craft begun and not yet made: `recipe` from `placed`, between two moments of the server's
/// clock. Its materials stay in the bag until it is made, so calling it off, or leaving the
/// prompt, costs nothing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CraftUnderWay {
    pub recipe: RecipeKey,
    pub placed: Vec<ItemStack>,
    pub since: UnixMillis,
    pub until: UnixMillis,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum CraftingRequest {
    /// Begins crafting `recipe` from `placed`: the one meant, where what is placed is several
    /// recipes.
    Craft {
        step: WindowStep,
        placed: Vec<ItemStack>,
        recipe: RecipeKey,
    },
    /// Calls off the craft under way.
    Cancel,
}

#[derive(Component)]
pub struct CraftingSession {
    flow: FlowKey,
}

/// On a crafter, the move it makes over and over at the craft it has under way, its hands at that
/// work for as long.
#[derive(Component, Clone)]
pub struct CraftingMove(MoveName);

pub fn requests(world: &mut World) {
    player_requests::<CraftingRequest>(world, RequestNeeds::Nothing, |world, player, request| {
        let Some(session) = world.get::<CraftingSession>(player) else {
            return Ok(());
        };
        let flow = session.flow;
        let making = world
            .get::<CraftingView>(player)
            .is_some_and(|view| view.making.is_some());
        let (step, placed, recipe) = match request {
            CraftingRequest::Cancel => {
                if making {
                    finish(world, player);
                }
                return Ok(());
            }
            CraftingRequest::Craft { .. } if making => return Ok(()),
            CraftingRequest::Craft {
                step,
                placed,
                recipe,
            } => (step, placed, recipe),
        };
        match prompt::submitted(world, player, step, &placed) {
            Ok(Some(asked)) if asked == flow => {}
            Ok(_) => return Ok(()),
            Err(reason) => {
                prompt::ask_again(world, player);
                return Err(reason);
            }
        }
        let begun = begin(world, player, placed, recipe);
        if begun.is_err() {
            prompt::ask_again(world, player);
        }
        begun
    });
}

/// Makes every craft that has taken its time, in the order they came due: the exchange happens
/// here, whole or not at all, and the prompt's next turn begins.
pub fn work(world: &mut World, views: &mut QueryState<(Entity, &'static CraftingView)>) {
    let now = world.resource::<WallClock>().now;
    let mut due: Vec<(UnixMillis, Entity, CraftUnderWay)> = views
        .iter(world)
        .filter_map(|(player, view)| {
            let making = view.making.as_ref().filter(|making| making.until <= now)?;
            Some((making.until, player, making.clone()))
        })
        .collect();
    due.sort_unstable_by_key(|(until, player, _)| (*until, *player));
    for (_, player, making) in due {
        let crafted = craft(world, player, &making.placed, &making.recipe);
        finish(world, player);
        let crafted = match crafted {
            Ok(crafted) => crafted,
            Err(why) => {
                notification::error(world, player, why);
                continue;
            }
        };
        if let Some(mut view) = world.get_mut::<CraftingView>(player) {
            view.answered.raise();
        }
        if crafted.failed > 0 {
            let failed = messages::of(world.resource::<Content>())
                .crafting
                .failed()
                .to_owned();
            notification::pop_as(world, player, failed, PopShader::FailurePop);
        }
        let book = making.recipe.book;
        for made in crafted.made {
            world.resource_mut::<Instances>().raise(
                Owner::Row(RECIPE_BOOK_RUNNER, book.raw()),
                EventKind::of::<ItemCrafted>(),
                Some(player),
                vec![
                    Value::Int(i64::from(made.item.raw())),
                    Value::Int(i64::from(made.count)),
                ],
                move |event| {
                    event
                        .downcast_ref::<ItemCrafted>()
                        .is_some_and(|crafted| crafted.item.is_none_or(|item| item == made.item))
                },
            );
        }
    }
}

/// Has every crafter make the move of its craft again as the last ends. Run where moves end, ahead
/// of the tick: the tick that tells clients a move is over then tells them of the next with it, and
/// no body stands between two moves without one to show.
pub fn moves(world: &mut World, crafters: &mut QueryState<(Entity, &'static CraftingMove)>) {
    let crafting: Vec<(Entity, MoveName)> = crafters
        .iter(world)
        .map(|(crafter, work)| (crafter, work.0.clone()))
        .collect();
    for (crafter, work) in crafting {
        if playing::playing(world, crafter) {
            continue;
        }
        let motion = Motion::Move(work);
        if playing::plays(world, crafter, &motion) {
            let speed = stat::effective(world, crafter, StatKind::CraftingSpeed);
            playing::play_at(
                world,
                crafter,
                motion,
                None,
                PlaybackRate(speed / 100.0),
                None,
            );
        }
    }
}

impl OpenWindow for CraftingSession {
    fn kept(&self, world: &World, player: Entity) -> bool {
        dialogue::flow_of(world, player) == Some(self.flow) && prompt::hosted(world, player)
    }

    fn close(world: &mut World, player: Entity) {
        rest(world, player);
        world
            .entity_mut(player)
            .remove::<(CraftingSession, CraftingView)>();
    }
}

pub(crate) fn marks(
    world: &World,
    target: Entity,
    viewers: &[Entity],
    out: &mut dyn FnMut(Entity, AttentionId),
) {
    let Some(owner) = area::script::owner_of(world, target) else {
        return;
    };
    let Some(may_do) = world.resource::<Instances>().may_do(owner) else {
        return;
    };
    let content = world.resource::<Content>();
    let marks = content.built::<Marks>();
    for Crafts(book) in may_do.reaching::<Crafts>() {
        let Some(mark) = marks.of(&book.get(content).mark) else {
            continue;
        };
        for &player in viewers {
            out(player, mark);
        }
    }
}

/// What a book's recipes must hold between them, and what none may do at the shops: lead back to
/// what it makes, make the same things twice from the same materials, or turn what the shops
/// sell into what they pay more for.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let shops: Vec<&ShopDef> = content.table::<ShopDef>().rows().collect();
    for (id, book) in loading.rows::<RecipeBookDef>(&content) {
        for (index, recipe) in book.recipes.iter().enumerate() {
            let at = format!("/recipes/{index}");
            let twin = book.recipes[..index]
                .iter()
                .any(|earlier| same_recipe(earlier, recipe));
            if twin {
                loading.row_error(
                    id,
                    &at,
                    ContentProblem::new(
                        "made twice",
                        named(&content, &recipe.makes),
                        "one recipe making the same items from the same materials",
                    ),
                );
            }
            if let Some(profit) = profit(&content, &shops, recipe) {
                loading.row_error(
                    id,
                    &at,
                    ContentProblem::new(
                        "crafting mints money",
                        profit,
                        "materials that cost at the shops at least what the shops pay for \
                         what they make",
                    ),
                );
            }
        }
        let mut spelled: Vec<Vec<ItemId>> = Vec::new();
        for (index, recipe) in book.recipes.iter().enumerate().rev() {
            let Some(chain) = loop_from(book, recipe) else {
                continue;
            };
            let mut items = chain.clone();
            items.sort_unstable();
            items.dedup();
            if spelled.contains(&items) {
                continue;
            }
            spelled.push(items);
            let named: Vec<&str> = chain.iter().map(|item| item.path(&content)).collect();
            loading.row_error(
                id,
                &format!("/recipes/{index}"),
                ContentProblem::new(
                    "recipe loop",
                    named.join(" → "),
                    "recipes that never lead back to what they make",
                ),
            );
        }
    }
}

fn same_recipe(one: &Recipe, other: &Recipe) -> bool {
    same_items(&one.makes, &other.makes) && same_items(&one.from, &other.from)
}

fn same_items(one: &[ItemStack], other: &[ItemStack]) -> bool {
    one.len() == other.len()
        && one
            .iter()
            .all(|stack| other.iter().any(|twin| twin.item == stack.item))
}

fn named(content: &Content, stacks: &[ItemStack]) -> String {
    let paths: Vec<&str> = stacks
        .iter()
        .map(|stack| stack.item.path(content))
        .collect();
    paths.join(" + ")
}

/// The items leading from something `recipe` makes back to it through the recipes of `book`,
/// when its materials do.
fn loop_from(book: &RecipeBookDef, recipe: &Recipe) -> Option<Vec<ItemId>> {
    let mut trails: Vec<Vec<ItemId>> = recipe.from.iter().map(|stack| vec![stack.item]).collect();
    let mut seen: Vec<ItemId> = Vec::new();
    while let Some(trail) = trails.pop() {
        let at = *trail.last()?;
        if recipe.makes_item(at) {
            return Some(std::iter::once(at).chain(trail).collect());
        }
        if seen.contains(&at) {
            continue;
        }
        seen.push(at);
        for made in book.recipes.iter().filter(|made| made.makes_item(at)) {
            for stack in &made.from {
                let mut longer = trail.clone();
                longer.push(stack.item);
                trails.push(longer);
            }
        }
    }
    None
}

/// How buying `recipe`'s materials at the shops and selling what they make pays, when it does.
fn profit(content: &Content, shops: &[&ShopDef], recipe: &Recipe) -> Option<String> {
    let mut spent: Vec<(ItemId, f64)> = Vec::new();
    for material in &recipe.from {
        let price = shops
            .iter()
            .flat_map(|shop| &shop.sells)
            .filter(|ware| ware.item == material.item && ware.count > 0)
            .map(|ware| {
                let share = f64::from(material.count) / f64::from(ware.count);
                ware.price
                    .iter()
                    .map(|stack| (stack.item, f64::from(stack.count) * share))
                    .collect::<Vec<_>>()
            })
            .min_by(|one, other| total(one).total_cmp(&total(other)))?;
        for (currency, amount) in price {
            add(&mut spent, currency, amount);
        }
    }
    shops.iter().find_map(|shop| {
        let mut earned: Vec<(ItemId, f64)> = Vec::new();
        for made in &recipe.makes {
            let Ok(pays) = shop.pays_for(content, made.item, &[]) else {
                continue;
            };
            for stack in pays {
                let amount = f64::from(stack.count) * f64::from(made.count);
                add(&mut earned, stack.item, amount);
            }
        }
        if earned.is_empty() {
            return None;
        }
        let of = |amounts: &[(ItemId, f64)], item: ItemId| {
            amounts
                .iter()
                .find(|(currency, _)| *currency == item)
                .map_or(0.0, |(_, amount)| *amount)
        };
        let currencies = spent.iter().chain(&earned).map(|(item, _)| *item);
        let never_short = currencies
            .clone()
            .all(|item| of(&earned, item) >= of(&spent, item));
        let ahead = currencies
            .clone()
            .any(|item| of(&earned, item) > of(&spent, item));
        (never_short && ahead).then(|| {
            format!(
                "{} sold for {} from materials that cost {}",
                named(content, &recipe.makes),
                amounts_text(content, &earned),
                amounts_text(content, &spent)
            )
        })
    })
}

fn total(amounts: &[(ItemId, f64)]) -> f64 {
    amounts.iter().map(|(_, amount)| amount).sum()
}

fn add(amounts: &mut Vec<(ItemId, f64)>, item: ItemId, amount: f64) {
    match amounts.iter_mut().find(|(held, _)| *held == item) {
        Some((_, held)) => *held += amount,
        None => amounts.push((item, amount)),
    }
}

fn amounts_text(content: &Content, amounts: &[(ItemId, f64)]) -> String {
    let parts: Vec<String> = amounts
        .iter()
        .map(|(item, amount)| format!("{amount} {}", item.path(content)))
        .collect();
    if parts.is_empty() {
        "nothing".to_owned()
    } else {
        parts.join(" + ")
    }
}

/// Begins crafting `recipe` from `placed` for `player`, when their prompt makes it, the placed
/// items are a whole number of times it and the bag has room for what it makes: due as soon as
/// their crafting speed makes it.
fn begin(
    world: &mut World,
    player: Entity,
    placed: Vec<ItemStack>,
    recipe: RecipeKey,
) -> Result<(), LineText> {
    let content = world.resource::<Content>().clone();
    let (craftable, times) = meant(world, &content, player, &placed, &recipe)?;
    Inventory::of(world, player)
        .exchange(&content, &placed, &craftable.recipe.products(times))
        .map_err(|refusal| refusal.line(&content))?;
    let speed = Percent(stat::effective(world, player, StatKind::CraftingSpeed));
    let since = world.resource::<WallClock>().now;
    let until = since.after(craftable.recipe.takes_at(times, speed));
    let book = recipe.book.get(&content);
    let work = book.work_of(craftable.recipe, &content);
    if let Some(mut view) = world.get_mut::<CraftingView>(player) {
        view.making = Some(CraftUnderWay {
            recipe,
            placed,
            since,
            until,
        });
        world.entity_mut(player).insert((
            CraftingMove(work.makes.clone()),
            HandsAtWork { tool: work.tool() },
        ));
    }
    Ok(())
}

/// Ends the craft `player` has under way, made or not, and begins the next turn of their prompt.
fn finish(world: &mut World, player: Entity) {
    rest(world, player);
    if let Some(mut view) = world.get_mut::<CraftingView>(player) {
        view.making = None;
    }
    prompt::ask_again(world, player);
}

/// Ends the move `crafter` makes at the craft it had under way, if any, and gives its hands back
/// what they held.
fn rest(world: &mut World, crafter: Entity) {
    if let Some(CraftingMove(work)) = world.entity_mut(crafter).take::<CraftingMove>() {
        playing::cut(world, crafter, &Motion::Move(work));
        world.entity_mut(crafter).remove::<HandsAtWork>();
    }
}

/// What became of the crafts what was placed was: everything those that came off made between them, and
/// how many failed.
struct Crafted {
    made: Vec<ItemStack>,
    failed: u32,
}

/// Crafts `recipe` from `placed` for `player` in one exchange, when their prompt makes it and the
/// placed items are a whole number of times it. Every craft spends its materials, and those that
/// come off give what they make.
fn craft(
    world: &mut World,
    player: Entity,
    placed: &[ItemStack],
    recipe: &RecipeKey,
) -> Result<Crafted, LineText> {
    let content = world.resource::<Content>().clone();
    let (craftable, times) = meant(world, &content, player, placed, recipe)?;
    let came_off = craftable
        .recipe
        .come_off(times, &mut world.resource_mut::<Rng>());
    let made = craftable.recipe.products(came_off);
    let no_recipe = || LineText::from(messages::of(&content).crafting.no_recipe());
    world
        .get_mut::<Inventory>(player)
        .ok_or_else(no_recipe)?
        .exchange(&content, placed, &made)
        .map_err(|refusal| refusal.line(&content))?;
    Ok(Crafted {
        made,
        failed: times - came_off,
    })
}

/// The recipe `recipe` of `player`'s prompt and how many times over `placed` is it, when they
/// master it or it asks no mastery.
fn meant<'a>(
    world: &World,
    content: &'a Content,
    player: Entity,
    placed: &[ItemStack],
    recipe: &RecipeKey,
) -> Result<(Craftable<'a>, u32), LineText> {
    let messages = &messages::of(content).crafting;
    let no_recipe = || LineText::from(messages.no_recipe());
    let view = world.get::<CraftingView>(player).ok_or_else(no_recipe)?;
    let meant = matches(&craftables(content, &view.recipes), placed)
        .into_iter()
        .find(|(craftable, _)| craftable.key == *recipe)
        .ok_or_else(no_recipe)?;
    if locked(world, player, &meant.0) {
        return Err(messages.requires_mastery().into());
    }
    Ok(meant)
}

pub const RECIPE_BOOK_RUNNER: RunnerKind = RunnerKind::new("recipe_book");

/// A script that may open the crafting of a recipe book.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crafts(pub RecipeBookId);

impl ReachDef for Crafts {}

/// A player crafted what the recipe book makes, optionally only the item `item`.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
pub struct ItemCrafted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
}

impl EventDef for ItemCrafted {
    fn owners(&self) -> &'static [RunnerKind] {
        &[RECIPE_BOOK_RUNNER]
    }

    fn fields(&self) -> &'static [(&'static str, ValueType)] {
        &[("item", ValueType::Integer), ("count", ValueType::Integer)]
    }
}

/// The rule a recipe book breaks that no script opens.
pub const NEVER_OPENED: &str = "never opened";

/// What a whole game must do with its recipe books: open every one. Each is still to be made in
/// a game that is worked on.
pub fn check_reached(loading: &mut Loading) {
    if !loading.read_whole() {
        return;
    }
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    let opened: Vec<RecipeBookId> = scripts
        .reaching::<Crafts>()
        .into_iter()
        .map(|reached| reached.reach.0)
        .collect();
    for (id, _) in loading.rows::<RecipeBookDef>(&content) {
        if !opened.contains(&id) {
            loading.row_error(
                id,
                "",
                ContentProblem::new(
                    NEVER_OPENED,
                    format!("recipe_book/{}", id.path(&content)),
                    "a script that may reach open_crafting for it",
                )
                .gap(),
            );
        }
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    query::scripting(vocabulary);
    vocabulary
        .runner(
            RECIPE_BOOK_RUNNER,
            RunnerSpec::unnamed_row::<RecipeBookDef>()
                .stateless()
                .starting_with_world(),
        )
        .binder(|loading, content, bind| bind.bind_table::<RecipeBookDef>(loading, content))
        .event::<ItemCrafted>("crafted")
        .effect::<MasterRecipe>("master_recipe")
        .effect::<OpenCrafting>("open_crafting");
}

/// A recipe as the prompt lists it: which materials the bag lacks, whether it covers them all,
/// and whether the recipe requires a mastery the player lacks.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedRecipe {
    pub recipe: Recipe,
    pub lacking: Vec<bool>,
    pub can_make: bool,
    pub locked: bool,
}

/// The crafting prompt before the player, if one is open.
pub fn view(world: &World) -> Option<&CraftingView> {
    prompt::view(world).filter(|prompt| prompt.kind == PromptKind::Hosted)?;
    world.get::<CraftingView>(session::me(world)?)
}

/// How far through the craft under way the prompt is, from none to all of it.
pub fn progress(world: &World) -> Option<f32> {
    let making = view(world)?.making.as_ref()?;
    let whole = making.until.since(making.since).0;
    let done = time::server_now(world)?.since(making.since).0;
    Some(if whole > 0.0 {
        (done / whole).clamp(0.0, 1.0)
    } else {
        1.0
    })
}

/// Every recipe the prompt makes, as it lists them.
pub fn listed(world: &World) -> Vec<ListedRecipe> {
    let Some(view) = view(world) else {
        return Vec::new();
    };
    let bag = item::my_bag(world);
    let held = |item: ItemId| bag.map_or(0, |bag| bag.count(item));
    craftables(world.resource::<Content>(), &view.recipes)
        .into_iter()
        .map(|craftable| {
            let lacking: Vec<bool> = craftable
                .recipe
                .from
                .iter()
                .map(|stack| held(stack.item) < stack.count)
                .collect();
            ListedRecipe {
                recipe: craftable.recipe.clone(),
                can_make: !lacking.contains(&true),
                lacking,
                locked: lacks_mastery(world, &craftable),
            }
        })
        .collect()
}

fn lacks_mastery(world: &World, craftable: &Craftable) -> bool {
    session::me(world).is_some_and(|me| locked(world, me, craftable))
}
