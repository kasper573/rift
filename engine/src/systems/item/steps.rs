//! What a thing does with goods, and the headings about them.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{
    ClearGroundItems, DropItems, Equip, GroundItemsFor, ItemStackFill, Items, ShowItem,
    SpawnGroundItems, Spot, Unequip,
};
use super::query::{FreeSlots, GroundItems, Holding};
use super::{ITEM_RUNNER, ItemDef, ItemId, ItemStack, PickedUp, Used};
use crate::core::content::SchemaMark;
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::steps::{failing_steps, headings, plain_steps};
use crate::core::script::{
    After, Arrow, Else, Expr, FallsOn, Fill, Formula, Lowering, Mixed, Named, NoHeading,
    NumberFormula, REFUSED, ScriptEvent, StepDef, Steps, Them, TriggerDef, Vocabulary, Who,
    WhoAnywhere, WholeFormula, Why, read_mixed,
};
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::area::steps::{Where, only};
use crate::systems::equipment::query::Equipped;
use crate::systems::interact::Interacted;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::skill::query::SkillTargets;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ShowItemStep>("show_item")
        .step::<TakeStep>("take")
        .step::<GiveStep>("give")
        .step::<PutOnStep>("put_on")
        .step::<TakeOffStep>("take_off")
        .step::<DropLootStep>("drop_loot")
        .step::<ClearLootStep>("clear_loot")
        .trigger::<WhenUsed>("when_used")
        .trigger::<WhenPickedUp>("when_picked_up")
        .word::<CarriesWord>("carries")
        .word::<WearsWord>("wears")
        .word::<FreeSlotsWord>("free_slots")
        .word::<LootWord>("loot")
        .word::<GoodsWord>("goods")
        .word::<HowManyWord>("how_many")
        .takes::<ItemDef>("item");
}

/// That one of an item goes with each use.
pub struct UsedUp;

/// An item someone holds: the one whose steps these are, one named by its path, or an input.
#[derive(Clone)]
pub enum Goods {
    This,
    Named(Named<ItemDef>),
}

const THIS: &str = "this";

impl From<Formula> for Goods {
    fn from(formula: Formula) -> Goods {
        Goods::Named(formula.into())
    }
}

impl<'de> Mixed<'de> for Goods {
    const EXPECTING: &'static str = "the path of an item, `this` or an input";

    fn from_text<E: de::Error>(text: &str) -> Result<Goods, E> {
        if text == THIS {
            Ok(Goods::This)
        } else {
            Named::from_text(text).map(Goods::Named)
        }
    }
}

impl<'de> Deserialize<'de> for Goods {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Goods, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for Goods {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Goods::This => serializer.serialize_str(THIS),
            Goods::Named(item) => item.serialize(serializer),
        }
    }
}

impl JsonSchema for Goods {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Goods")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let item = generator.subschema_for::<Named<ItemDef>>();
        json_schema!({ "anyOf": [{ "type": "string", "const": THIS }, item] })
    }
}

impl Goods {
    fn lower(&self, cx: &mut Lowering) -> Fill<ItemId> {
        match self {
            Goods::Named(item) => item.lower(cx),
            Goods::This if cx.owner().kind == ITEM_RUNNER => {
                Fill::Const(cx.owner().id::<ItemDef>())
            }
            Goods::This => {
                cx.fault(
                    "not for this owner",
                    "`this` is the item whose steps these are",
                );
                Fill::Var { var: String::new() }
            }
        }
    }
}

plain_steps! {
    ShowItemStep { item: Named<ItemDef>, who: Option<WhoAnywhere> } falls on Them => |step, cx| ShowItem {
        who: cx.who(&step.who),
        item: step.item.lower(cx),
        next: Arrow::default(),
    };
    ClearLootStep {
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: NumberFormula,
        at: Option<Where<Who>>,
    } => |step, cx| ClearGroundItems {
        at: loot_spot(cx, &step.at),
        within: cx.formula(&step.within),
        next: Arrow::default(),
    };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakenRow {
    pub item: Goods,
    pub count: Option<WholeFormula>,
}

failing_steps! {
    TakeStep { items: Vec<TakenRow>, who: Option<WhoAnywhere> } falls on Them fails [(REFUSED, Why::Refused)]
        => |step, cx| {
            if step.items.is_empty() {
                cx.lacks("an item to take");
            }
            let who = cx.who(&step.who);
            let mut take = Vec::new();
            for row in &step.items {
                take.push(ItemStackFill { item: row.item.lower(cx), count: cx.how_many(&row.count) });
            }
            bag(who, take, Vec::new())
        };
    GiveStep { item: Named<ItemDef>, count: Option<WholeFormula>, who: Option<WhoAnywhere> } falls on Them
        fails [(REFUSED, Why::Refused)]
        => |step, cx| {
            let who = cx.who(&step.who);
            let given = ItemStackFill { item: step.item.lower(cx), count: cx.how_many(&step.count) };
            bag(who, Vec::new(), vec![given])
        };
    PutOnStep { item: ItemId, who: Option<WhoAnywhere> } falls on Them fails [(REFUSED, Why::Refused)]
        => |step, cx| Equip {
            who: cx.who(&step.who),
            item: step.item,
            done: Arrow::default(),
            refused: Arrow::default(),
        };
    TakeOffStep { item: ItemId, who: Option<WhoAnywhere> } falls on Them fails [(REFUSED, Why::Refused)]
        => |step, cx| Unequip {
            who: cx.who(&step.who),
            item: step.item,
            done: Arrow::default(),
            refused: Arrow::default(),
        };
}

fn bag(who: Option<Expr>, take: Vec<ItemStackFill>, give: Vec<ItemStackFill>) -> Items {
    Items {
        who,
        take,
        give,
        done: Arrow::default(),
        refused: Arrow::default(),
    }
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SeenBy {
    Everyone,
    Them,
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DropLootStep {
    pub items: Vec<ItemStack>,
    pub from_bag: Option<bool>,
    pub at: Option<Where<Who>>,
    pub seen_by: Option<SeenBy>,
    pub lasts: Option<NumberFormula>,
    pub who: Option<WhoAnywhere>,
    pub r#else: Option<Else>,
}

impl StepDef for DropLootStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        if self.items.is_empty() {
            cx.lacks("an item to drop");
        }
        if self.from_bag.unwrap_or(false) {
            if self.at.is_some() || self.seen_by.is_some() || self.lasts.is_some() {
                cx.fault(
                    "wrong type",
                    "what falls out of a bag falls at its owner's feet, for everyone, as long as \
                     drops last",
                );
            }
            let who = cx.who(&self.who);
            return self
                .items
                .iter()
                .rev()
                .fold(after.clone(), |came_off, stack| {
                    let effect = DropItems {
                        who: who.clone(),
                        item: stack.item,
                        count: Expr::Int(i64::from(stack.count)),
                        done: Arrow::default(),
                        refused: Arrow::default(),
                    };
                    let failures = [(REFUSED, Why::Refused)];
                    cx.failing_apart(effect, &came_off, &after, &self.r#else, &failures)
                });
        }
        if self.r#else.is_some() {
            cx.fault(
                "never fails",
                "loot that is out of nobody's bag always falls",
            );
        }
        let seen_by = self.seen_by.unwrap_or(SeenBy::Everyone);
        let effect = SpawnGroundItems {
            items: self.items.clone(),
            at: loot_spot(cx, &self.at),
            for_whom: match seen_by {
                SeenBy::Everyone => GroundItemsFor::Anyone,
                SeenBy::Them => GroundItemsFor::Subject,
            },
            seconds: cx.formula_if(&self.lasts),
            next: Arrow::default(),
        };
        cx.effect(effect, &after)
    }

    fn lists(&self) -> Vec<&Steps> {
        Else::lists(&self.r#else)
    }
}

/// Where loot lies: at `at`, or by *me*.
fn loot_spot(cx: &mut Lowering, at: &Option<Where<Who>>) -> Option<Spot> {
    let actor = match at {
        Some(Where::Spot(place)) => return Some(Spot::Place(*place)),
        Some(Where::Named(named)) => {
            return Some(Spot::Named {
                place: named.place.clone(),
            });
        }
        Some(Where::Formula(formula)) => cx.formula(formula),
        None => cx.me_or("a spot"),
    };
    (!cx.is_subject(&actor)).then_some(Spot::Actor(actor))
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenUsed {
    pub news: Option<bool>,
    pub r#do: Steps,
}

impl TriggerDef for WhenUsed {
    fn steps(&self) -> &Steps {
        &self.r#do
    }

    fn event(&self, heading: &crate::core::script::Heading) -> Result<ScriptEvent, NoHeading> {
        match heading.owner {
            ITEM_RUNNER | SKILL_RUNNER if self.news.is_none() => Ok(ScriptEvent::new(Used {})),
            OBJECT_RUNNER => Ok(ScriptEvent::new(Interacted {
                news: self.news.unwrap_or(false),
                ..Interacted::default()
            })),
            _ => Err(NoHeading::NotHere),
        }
    }

    fn them(&self, owner: crate::core::script::RunnerKind) -> Them {
        match owner {
            ITEM_RUNNER => Them::Nobody,
            SKILL_RUNNER => Them::Someone(Expr::query(SkillTargets {})),
            _ => Them::Subject,
        }
    }

    fn before(&self, cx: &mut Lowering, steps: After) -> After {
        if cx.owner().kind != ITEM_RUNNER || cx.fact::<UsedUp>().is_none() {
            return steps;
        }
        let one = ItemStackFill {
            item: Fill::Const(cx.owner().id::<ItemDef>()),
            count: Expr::Int(1),
        };
        cx.effect(bag(None, vec![one], Vec::new()), &steps)
    }
}

headings! {
    WhenPickedUp {}
        them |_owner| Them::Nobody;
        answers |_held, at| only(at.owner, &[ITEM_RUNNER], PickedUp {});
}

asking_words! {
    CarriesWord { item: ItemId } gives Integer => |word, _cx, of| Expr::query(Holding { of, item: word.item });
    WearsWord { item: ItemId } gives Boolean => |word, _cx, of| Expr::query(Equipped { of, item: word.item });
    FreeSlotsWord {} gives Integer => |_word, _cx, of| Expr::query(FreeSlots { of });
}

const NO_GOODS: &str = "nothing is traded, made, gathered or picked up here";

plain_words! {
    LootWord { item: ItemId, within: Box<NumberFormula>, from: Option<Box<Who>> } gives Integer => |word, cx| {
        let from = word.from.as_ref().map(|from| cx.formula(from));
        let at = match from {
            Some(from) => Some(Box::new(from)),
            None if cx.owner_has_body() => None,
            None => Some(Box::new(cx.me())),
        };
        Expr::query(GroundItems { item: word.item, at, within: Box::new(cx.formula(&word.within)) })
    };
    GoodsWord {} gives Integer told as ["item"] => |_word, cx| cx.told("item", NO_GOODS);
    HowManyWord {} gives Integer told as ["count"] => |_word, cx| cx.told("count", NO_GOODS);
}
