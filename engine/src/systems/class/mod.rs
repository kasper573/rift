pub mod query;
pub mod steps;
pub mod tree;

pub use tree::{
    AccessRequirement, CanvasPoint, CanvasRect, LearnedFirst, NODE_EXTENT, NodeKey, SkillNode,
    SkillTree, TreeCell,
};

use crate::core::script::EventDef;
use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::RunnerKind;
use crate::core::script::Vocabulary;
use crate::core::script::condition;
use crate::systems::area::AREA_RUNNER;
use crate::systems::area::script::area_owner;
use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui;

use crate::core::content::ImageRef;
use crate::core::content::SchemaMark;
use crate::core::content::{Content, ContentFile, ContentId, Loading, NamedContent, RowCheck};
use crate::core::script::{Arrow, Compiler, EffectDef, NEXT, ScriptFault, ValueType};
use crate::core::script::{EffectCall, EventKind, Expr, Instances};
use crate::core::vfx::VfxSite;
use crate::systems::actor::look::LookOptionOf;
use crate::systems::actor::{ActorModel, BodyId, LookDef, appearance, look};
use crate::systems::aim::{self as effects, Reaching};
use crate::systems::area::vfx::play_interface;
use crate::systems::equipment;
use crate::systems::interface::InterfaceEffect;
use crate::systems::item::{ItemId, Wear};
use crate::systems::messages::{self, messages};
use crate::systems::notification;
use crate::systems::notification::pop::PopShader;
use crate::systems::player::Xp;
use crate::systems::skill::{self, Learned};
use crate::systems::stat::{BoostBy, LevelStats, Stat, StatBoost};

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate::<Class>();
}

pub type ClassId = ContentId<ClassDef>;

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassDef {
    /// The class's name, as players see it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
    /// The picture that stands for the class.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub icon: ImageRef,
    /// A few words about the class, shown to players choosing it.
    #[schemars(transform = SchemaMark::Blank.with("no description"))]
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub flavour: String,
    /// The look a new character of the class starts in.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub look: LookDef,
    /// What a new character of the class has on when it is made: at most one item a slot or a
    /// hand, each with a look on the class's own body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(title = "Starts with")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    pub starting_items: Vec<ItemId>,
    /// The mana a new character of the class has, up to the most it holds.
    #[schemars(title = "Starts with mana")]
    #[schemars(transform = SchemaMark::Blank.with("full"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_mana: Option<f32>,
    /// The total experience at which each level is reached: as many as there are levels.
    #[schemars(title = "Experience for each level")]
    pub xp: Vec<u32>,
    /// What a character of each level has over the base of every player.
    #[schemars(extend("default" = LevelStats::default()))]
    #[serde(default, skip_serializing_if = "LevelStats::is_empty")]
    pub stats: LevelStats,
    /// The points given on reaching each level.
    pub skill_points: Vec<SkillPoints>,
    /// The skills the class can learn and what unlocks each.
    #[schemars(extend("default" = SkillTree::default()))]
    #[serde(default, skip_serializing_if = "SkillTree::is_empty")]
    #[schemars(title = "Skill tree")]
    pub tree: SkillTree,
    /// The picture drawn behind the skill tree.
    #[schemars(transform = SchemaMark::Blank.with("plain ground"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub backdrop: Option<ImageRef>,
    /// Where the backdrop lies on the canvas the tree is drawn on.
    pub backdrop_frame: CanvasRect,
}

impl ClassDef {
    /// The canvas the tree is shown on: its backdrop's frame and every node's footprint. A
    /// window never shows past it.
    pub fn canvas(&self) -> Option<egui::Rect> {
        let nodes = self.tree.bounds();
        let frame = self.backdrop.as_ref().map(|_| self.backdrop_frame.rect());
        match (nodes, frame) {
            (Some(nodes), Some(frame)) => Some(nodes.union(frame)),
            (nodes, frame) => nodes.or(frame),
        }
    }

    pub fn level_at(&self, xp: u32) -> u32 {
        self.xp.iter().take_while(|reached| **reached <= xp).count() as u32
    }

    pub fn granted_points(&self, xp: u32) -> SkillPoints {
        self.skill_points
            .iter()
            .take(self.level_at(xp) as usize)
            .fold(SkillPoints(0), |sum, points| sum + *points)
    }

    pub fn stats_at(&self, xp: u32) -> impl Iterator<Item = Stat> + '_ {
        self.stats.at(self.level_at(xp))
    }
}

impl ContentFile for ClassDef {
    const TABLE: &'static str = "class";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        let levels = self.xp.len();
        check.count("/xp", levels, 1, 200, "levels");
        if let Some(first) = self.xp.first().filter(|first| **first != 0) {
            check.error(
                "/xp/0",
                "first level",
                first,
                "0: the first level is the one a character starts at",
            );
        }
        for (index, pair) in self.xp.windows(2).enumerate() {
            if let [before, after] = pair
                && after <= before
            {
                check.error(
                    format!("/xp/{}", index + 1),
                    "levels out of order",
                    after,
                    format!("more than {before}, the level before"),
                );
            }
        }
        if self.skill_points.len() != levels {
            check.error(
                "/skill_points",
                "levels don't match",
                self.skill_points.len(),
                format!("one a level: {levels}"),
            );
        }
        self.stats.check("/stats", levels, check);
        if let Some(mana) = self.starting_mana {
            check.at_least("/starting_mana", mana, 0.0, "mana");
        }
        self.tree.check(check);
        if self.backdrop.is_some() {
            self.backdrop_frame.check("/backdrop_frame", check);
        }
    }
}

impl NamedContent for ClassDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    derive_more::Add,
    derive_more::Sub,
    derive_more::AddAssign,
)]
#[serde(transparent)]
pub struct SkillPoints(pub u32);

impl SkillPoints {
    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Class {
    pub def: ClassId,
}

/// The body of every class's look, each once, with its kin where players choose the body: the
/// bodies a player's character may have.
pub fn bodies(content: &Content) -> Vec<BodyId> {
    let mut bodies: Vec<BodyId> = content
        .table::<ClassDef>()
        .iter()
        .filter_map(|(_, class)| class.look.laid(content).map(|look| look.body))
        .flat_map(|body| {
            let chosen = look::offered(body.get(content))
                .iter()
                .any(|option| matches!(option.of, LookOptionOf::Body));
            if chosen {
                look::family(content, body)
            } else {
                vec![body]
            }
        })
        .collect();
    bodies.sort();
    bodies.dedup();
    bodies
}

pub fn of(world: &World, entity: Entity) -> Option<ClassId> {
    world.get::<Class>(entity).map(|class| class.def)
}

pub fn xp_of(world: &World, entity: Entity) -> u32 {
    world.get::<Xp>(entity).map_or(0, |xp| xp.amount)
}

pub fn level(world: &World, entity: Entity) -> u32 {
    let content = world.resource::<Content>();
    let Some(class) = of(world, entity) else {
        return 0;
    };
    class.get(content).level_at(xp_of(world, entity))
}

pub fn granted_points(world: &World, entity: Entity) -> SkillPoints {
    let content = world.resource::<Content>();
    of(world, entity).map_or(SkillPoints(0), |class| {
        class.get(content).granted_points(xp_of(world, entity))
    })
}

/// The points the learned ranks cost, by the skill rows as they are now.
pub fn spent_points(world: &World, entity: Entity) -> SkillPoints {
    let content = world.resource::<Content>();
    let Some(class) = of(world, entity) else {
        return SkillPoints(0);
    };
    let tree = &class.get(content).tree;
    world
        .get::<Learned>(entity)
        .map_or(SkillPoints(0), |learned| learned.cost(content, tree))
}

/// Granted minus spent; a row that shrank its grant leaves nothing to spend until a reset.
pub fn points_to_spend(world: &World, entity: Entity) -> SkillPoints {
    let granted = granted_points(world, entity);
    let spent = spent_points(world, entity);
    SkillPoints(granted.0.saturating_sub(spent.0))
}

pub fn grant_xp(world: &mut World, entity: Entity, amount: u32) {
    let before = level(world, entity);
    if let Some(mut xp) = world.get_mut::<Xp>(entity) {
        xp.gain(amount);
    }
    let reached = level(world, entity);
    if reached > before {
        play_interface(world, InterfaceEffect::LevelUp, VfxSite::Actor(entity));
        let shown = messages::of(world.resource::<Content>())
            .class
            .level_reached(reached);
        notification::pop_as(world, entity, shown, PopShader::LevelPop);
        let owner = area_owner(world);
        world.resource_mut::<Instances>().raise(
            owner,
            EventKind::of::<LeveledUp>(),
            Some(entity),
            Vec::new(),
            |_| true,
        );
    }
}

pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<ClassDef>(&content) {
        let mut check = RowCheck::default();
        for (place, node) in def.tree.0.iter().enumerate() {
            for (index, first) in node.after.iter().enumerate() {
                skill::check_rank(
                    &mut check,
                    format!("/tree/{place}/after/{index}/rank"),
                    &content,
                    first.skill,
                    first.rank,
                );
            }
            if let Some(requires) = &node.requires
                && let Err(fault) = condition::check_stated(&content, requires)
            {
                let at = format!("/tree/{place}/requires");
                check.error(at, fault.rule, "the condition", fault.expected);
            }
        }
        let body = def.look.laid(&content).map(|look| look.body);
        check_worn(
            &content,
            "/starting_items",
            &def.starting_items,
            body,
            &mut check,
        );
        check_look(&content, def, &mut check);
        loading.row_errors(id, check);
    }
}

/// Grants experience as kills do.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct GrantXp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[schemars(extend("default" = 10))]
    pub xp: Expr,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for GrantXp {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        let xp = cx.expr(&self.xp, ValueType::Integer)?;
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_character_anywhere(world, cx, &who);
            let amount = u32::try_from(xp(world, cx).as_int()).unwrap_or(0);
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching::quietly(NEXT),
                move |world, player| {
                    grant_xp(world, player, amount);
                    Ok(())
                },
            )
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(GrantsXp)]
    }
}

pub(crate) fn level_stats(world: &World, entity: Entity, into: &mut dyn FnMut(StatBoost)) {
    let content = world.resource::<Content>();
    if let Some(class) = of(world, entity) {
        for stat in class.get(content).stats_at(xp_of(world, entity)) {
            into(StatBoost {
                stat: stat.kind,
                by: BoostBy::Points(stat.value),
            });
        }
    }
}

messages! {
    /// What the game says of classes and their levels.
    pub struct ClassMessages {
        /// The notice that a level `{level}` was reached.
        level_reached(level: Number),
    }
}

/// A script that may grant experience.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrantsXp;

impl ReachDef for GrantsXp {}

/// Someone reached a new level.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
pub struct LeveledUp {}

impl EventDef for LeveledUp {
    fn owners(&self) -> &'static [RunnerKind] {
        &[AREA_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .effect::<GrantXp>("grant_xp")
        .event::<LeveledUp>("leveled_up");
}

/// The level a requirement asks for, when it asks no more than that.
pub fn min_level(part: &Expr) -> Option<u32> {
    let Expr::AtLeast { a, b } = part else {
        return None;
    };
    match (&**a, &**b) {
        (Expr::Query(query), Expr::Int(level)) if query.is::<query::Level>() => {
            u32::try_from(*level).ok()
        }
        _ => None,
    }
}

/// The look is one a player may hold, so a new character starts in a look they could have picked.
fn check_look(content: &Content, def: &ClassDef, check: &mut RowCheck) {
    def.look.check(content, "/look", check);
    let body = def.look.laid(content).map(|look| look.body);
    if body.is_none_or(|body| ActorModel::loaded(content, body).is_none()) {
        return;
    }
    if let Err(refusal) = look::check(content, &def.look.resolve(content)) {
        let option = refusal.option.map_or_else(
            || "clothes, a colour or a size no option offers".to_owned(),
            |key| format!("its {key} option"),
        );
        check.error(
            "/look",
            "not a player's look",
            option,
            "a look made of what its body lets players choose",
        );
    }
}

/// Each of `items`, which `pointer` lists, is worn or held where no other is, and a worn one shows on
/// `body`, so whoever has them on is seen in all of it: `body` has every one of them on once they
/// are put on in order. Of a body that isn't loaded nothing is known of its slots and hands.
pub fn check_worn(
    content: &Content,
    pointer: &str,
    items: &[ItemId],
    body: Option<BodyId>,
    check: &mut RowCheck,
) {
    let put = body.and_then(|body| {
        let model = ActorModel::loaded(content, body)?;
        Some((body, equipment::put_on(content, model, items)))
    });
    for (index, &item) in items.iter().enumerate() {
        let at = format!("{pointer}/{index}");
        let path = item.path(content);
        let Some(wear) = item.get(content).wear(content) else {
            check.error(at, "not equipment", path, "an item worn or held");
            continue;
        };
        let displaces = match &put {
            Some((_, put)) => put.displaced.iter().any(|&(_, by)| by == index),
            None => (items[..index].iter())
                .filter_map(|before| before.get(content).wear(content))
                .any(|before| same_slot(&before, &wear)),
        };
        if displaces {
            let (rule, expected) = match &wear {
                Wear::Tool { .. } => ("slot twice", "one tool".to_owned()),
                Wear::Worn { slot, .. } => ("slot twice", format!("one item in {slot}")),
                Wear::Held { .. } => (
                    "hands full",
                    "held items the body has the hands for together".to_owned(),
                ),
            };
            check.error(at.clone(), rule, path, expected);
        }
        let Some((body, put)) = &put else {
            continue;
        };
        if let Wear::Worn { slot, .. } = &wear {
            if appearance::worn_pieces(content, item, *body).is_empty() {
                check.error(at, "no worn look", path, "an item with a look for the body");
            } else if put.unfit.contains(&index) {
                check.error(
                    at,
                    "no such slot",
                    path,
                    format!("an item for a slot of the body, which has no {slot}"),
                );
            }
        }
    }
}

/// Whether two items are worn in the one slot, or kept in the one for tools, whatever the body.
fn same_slot(one: &Wear, other: &Wear) -> bool {
    match (one, other) {
        (Wear::Tool { .. }, Wear::Tool { .. }) => true,
        (Wear::Worn { slot: one, .. }, Wear::Worn { slot: other, .. }) => one == other,
        _ => false,
    }
}
