use std::collections::BTreeSet;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, FileShape, GameText, Loading, NameForms,
    NamedContent, RowCheck, SchemaMark, called,
};
use crate::core::text::LineText;
use crate::systems::actor::BodyDef;
use crate::systems::actor::skeleton::EquipmentSlot;
use crate::systems::actor::stance::StanceId;
use crate::systems::area::PropId;
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::item::sounds::ItemSoundsId;
use crate::systems::item::{ItemDef, ItemId, MATERIAL};
use crate::systems::messages;
use crate::systems::resource::work::WorkId;
use crate::systems::skill::SkillId;

pub type EquipmentCategoryId = ContentId<EquipmentCategoryDef>;

/// A kind of equipment, by the name players are told: what every equipment item is one of, what a
/// skill can ask its user to have equipped, and all that its items share unless one says otherwise.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquipmentCategoryDef {
    /// The category's name, as players see it.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// How its items are held. Without it they are worn in the slot.
    #[schemars(transform = SchemaMark::Blank.with("worn, not held"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldAs>,
    /// Where on the body its items are worn, when they aren't held.
    #[schemars(transform = SchemaMark::Blank.with("held, not worn"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<EquipmentSlot>,
    /// What its items look like on the ground and in the hand.
    #[schemars(transform = SchemaMark::Blank.with("each item its own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<PropId>,
    /// How whoever holds one of its items stands and moves.
    #[schemars(transform = SchemaMark::Blank.with("no stance of its own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stance: Option<StanceId>,
    /// The work its tools do.
    #[schemars(transform = SchemaMark::Blank.with("no work"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkId>,
    /// Skills whoever wears or holds one of its items knows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(title = "Teaches")]
    pub skills: Vec<SkillId>,
    /// The damage type the blows of whoever holds one are made of, where a skill deals what the
    /// weapon held does.
    #[schemars(transform = SchemaMark::Blank.with("no damage type"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage_type: Option<DamageTypeId>,
    /// The sounds its items make as they are handled.
    pub sounds: ItemSoundsId,
}

/// How something held is held.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[schemars(transform = called(&[("hand", "in a hand"), ("tool", "as a tool")]))]
#[serde(rename_all = "snake_case")]
pub enum HeldAs {
    /// In the hands its stance takes.
    Hand,
    /// In the one place every body keeps a tool.
    Tool,
}

impl ContentFile for EquipmentCategoryDef {
    const TABLE: &'static str = "categories";
    const ONE: &'static str = "category";
    const SHAPE: FileShape = FileShape::Row;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        let mut misplaced = |field: &str, stated: bool, fits: bool, expected: &str| {
            if stated && !fits {
                check.error(format!("/{field}"), "out of place", &self.name, expected);
            }
        };
        let (hand, tool) = (
            self.held == Some(HeldAs::Hand),
            self.held == Some(HeldAs::Tool),
        );
        misplaced(
            "work",
            self.work.is_some(),
            tool,
            "work only on what is held as a tool",
        );
        misplaced(
            "damage_type",
            self.damage_type.is_some(),
            hand,
            "a damage type only on what is held in the hand",
        );
        misplaced(
            "stance",
            self.stance.is_some(),
            hand || tool,
            "a stance only on what is held",
        );
        if self.held.is_some() == self.slot.is_some() {
            check.error(
                "",
                "held and worn",
                if self.held.is_some() {
                    "both"
                } else {
                    "neither"
                },
                "one of the two: how it is held, or the slot it is worn in",
            );
        }
        if self.held.is_some() && self.stance.is_none() {
            check.gap(
                "/stance",
                format!("{} has no stance", self.name),
                "a stance, beside how it is held",
            );
        }
    }
}

impl NamedContent for EquipmentCategoryDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// Whether `actor` has equipped an item of any of `categories`; always, when none are asked for.
pub fn equips_any(world: &World, actor: Entity, categories: &[EquipmentCategoryId]) -> bool {
    if categories.is_empty() {
        return true;
    }
    let content = world.resource::<Content>();
    super::worn(world, actor).any(|item| {
        let category = item.get(content).category.equipment();
        category.is_some_and(|category| categories.contains(&category))
    })
}

/// Every item of any of `categories`.
pub fn of_any<'c>(
    content: &'c Content,
    categories: &'c [EquipmentCategoryId],
) -> impl Iterator<Item = ItemId> + 'c {
    let is_of = |item: &ItemId| {
        let category = item.get(content).category.equipment();
        category.is_some_and(|category| categories.contains(&category))
    };
    content.table::<ItemDef>().ids().filter(is_of)
}

/// Refuses a category worn in a slot no body has.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let slots: BTreeSet<&EquipmentSlot> = content
        .table::<BodyDef>()
        .rows()
        .flat_map(|body| &body.slots)
        .collect();
    for (id, category) in loading.rows::<EquipmentCategoryDef>(&content) {
        if let Some(slot) = category.slot.as_ref().filter(|slot| !slots.contains(slot)) {
            let problem = ContentProblem::new("no such slot", slot, "a slot some body has");
            loading.row_error(id, "/slot", problem);
        }
        if id.path(&content) == MATERIAL {
            let wants = "another word: it is what every item of no category is";
            let problem = ContentProblem::new("word taken", MATERIAL, wants);
            loading.row_error(id, "/word", problem);
        }
    }
}

/// What having any of `categories` equipped reads as, where a player reads what a skill needs. Two
/// that read alike are said once.
pub fn wanted(content: &Content, categories: &[EquipmentCategoryId]) -> LineText {
    let all = messages::of(content);
    let mut read: Vec<&str> = Vec::new();
    for category in categories {
        let name = category.get(content).name.as_str();
        if !read.contains(&name) {
            read.push(name);
        }
    }
    let names = read.into_iter().map(LineText::plain).collect();
    all.condition.worn_any(all.interface.either(names))
}
