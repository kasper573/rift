//! What a thing does with goods, and the triggers about them.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{
    ClearGroundItems, DropItems, Equip, ItemStackFill, Items, ShowItem, SpawnGroundItems, Spot,
    Unequip,
};
use super::query::{FreeSlots, GroundItems, Holding};
use super::{ITEM_RUNNER, ItemDef, ItemId, ItemStack, PickedUp, Used};
use crate::core::content::SchemaMark;
use crate::core::script::formula::{asking_words, owner_words, plain_words};
use crate::core::script::steps::{failing_steps, plain_steps, triggers};
use crate::core::script::{
    Arrow, Dot, Entry, Expr, Failure, Fill, Formula, HandedOn, Hands, IF_UNABLE, Lowering, Mixed,
    NEXT, Named, NoTrigger, NumberFormula, REFUSED, RunnerKind, Says, ScriptEvent, ScriptOwner,
    StepDef, StepGroup, TriggerDef, UnableReason, ValueType, Vocabulary, Who, WhoAnywhere,
    WholeFormula, WordForm, WordSays, read_mixed,
};
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::area::steps::Where;
use crate::systems::equipment::query::Equipped;
use crate::systems::interact::Interacted;
use crate::systems::skill::query::SkillTargets;
use crate::systems::skill::{SKILL_RUNNER, Targeting};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ShowItemStep>(
            "show_item",
            StepGroup::Talk,
            Says::new(
                "Show an item",
                "Holds an item's card up to someone.",
                "*show {who}* {item}",
            ),
        )
        .step::<TakeStep>(
            "take",
            StepGroup::Goods,
            Says::new(
                "Take items",
                "Takes items from someone's bag: all of them or none.",
                "*take* {items} from *{who}*",
            )
            .parts(&[("items", "<{count} >{item}")]),
        )
        .step::<GiveStep>(
            "give",
            StepGroup::Goods,
            Says::new(
                "Give an item",
                "Puts an item in someone's bag.",
                "*give* <{count} >{item} to *{who}*",
            ),
        )
        .step::<PutOnStep>(
            "put_on",
            StepGroup::Goods,
            Says::new(
                "Put on",
                "Has someone wear or hold an item.",
                "*put* {item} on *{who}*",
            ),
        )
        .step::<TakeOffStep>(
            "take_off",
            StepGroup::Goods,
            Says::new(
                "Take off",
                "Takes an item off someone.",
                "*take* {item} off *{who}*",
            ),
        )
        .step::<DropLootStep>(
            "drop_loot",
            StepGroup::Goods,
            Says::new(
                "Drop loot",
                "Leaves items on the ground.",
                "*drop loot* {items}<~from_bag < at {at}>><?from_bag , out of the bag of {who}>",
            )
            .parts(&[("items", "<{count} >{item}")]),
        )
        .step::<ClearLootStep>(
            "clear_loot",
            StepGroup::Goods,
            Says::new(
                "Clear loot",
                "Takes what lies on the ground away.",
                "*clear loot* within {within:m} of {at|@}",
            ),
        )
        .trigger::<WhenUsed>(
            "when_used",
            Says::new("When used", "Someone uses it.", "When used"),
        )
        .trigger::<WhenPickedUp>(
            "when_picked_up",
            Says::new(
                "When picked up",
                "The item is picked up off the ground.",
                "When picked up",
            ),
        )
        .word::<UserWord>(
            "user",
            WordSays::new(WordForm::Bare, "Whoever uses or has it"),
        )
        .word::<CarriesWord>(
            "carries",
            WordSays::new(
                WordForm::call(&["item"]),
                "How many of an item someone carries",
            ),
        )
        .word::<WearsWord>(
            "wears",
            WordSays::new(WordForm::call(&["item"]), "Whether someone wears an item"),
        )
        .word::<FreeSlotsWord>(
            "free_slots",
            WordSays::new(WordForm::call(&[]), "The empty slots of someone's bag"),
        )
        .word::<LootWord>(
            "loot",
            WordSays::new(
                WordForm::keyed(&["item", "within"], &["from"]),
                "How many lie there",
            ),
        )
        .takes::<ItemDef>("item");
}

/// That one of an item goes with each use.
pub struct UsedUp;

/// An item someone holds: the one whose steps these are, one named by its path, or an input.
#[derive(Clone, PartialEq)]
pub enum Goods {
    This,
    Named(Named<ItemDef>),
}

impl From<Formula> for Goods {
    fn from(formula: Formula) -> Goods {
        Goods::Named(formula.into())
    }
}

impl Goods {
    /// What the item whose steps these are is written as.
    pub const THIS: &'static str = "this";
}

impl<'de> Mixed<'de> for Goods {
    const EXPECTING: &'static str = "the path of an item, `this` or an input";

    fn from_text<E: de::Error>(text: &str) -> Result<Goods, E> {
        if text == Goods::THIS {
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
            Goods::This => serializer.serialize_str(Goods::THIS),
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
        json_schema!({ "anyOf": [{ "type": "string", "const": Goods::THIS }, item] })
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
                    "`this` is the item whose script it is",
                );
                Fill::Var { var: String::new() }
            }
        }
    }
}

plain_steps! {
    ShowItemStep {
        item: Named<ItemDef>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } => |step, cx| ShowItem {
        who: cx.whom(&step.who),
        item: step.item.lower(cx),
        next: Arrow::default(),
    };
    ClearLootStep {
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: NumberFormula,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        at: Option<Where<Who>>,
    } => |step, cx| ClearGroundItems {
        at: loot_spot(cx, &step.at),
        within: cx.formula(&step.within),
        next: Arrow::default(),
    };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakenRow {
    pub item: Goods,
    #[schemars(extend("default" = 1), transform = SchemaMark::Count.with(true))]
    pub count: Option<WholeFormula>,
}

failing_steps! {
    TakeStep {
        items: Vec<TakenRow>,
        #[schemars(title = "From", transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } fails [(REFUSED, UnableReason::MissingItems)]
        => |step, cx| {
            if step.items.is_empty() {
                cx.lacks("an item to take");
            }
            let who = cx.whom(&step.who);
            let mut take = Vec::new();
            for row in &step.items {
                take.push(ItemStackFill { item: row.item.lower(cx), count: cx.how_many(&row.count) });
            }
            bag(who, take, Vec::new())
        };
    GiveStep {
        item: Named<ItemDef>,
        #[schemars(extend("default" = 1), transform = SchemaMark::Count.with(true))]
        count: Option<WholeFormula>,
        #[schemars(title = "To", transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    }
        fails [(REFUSED, UnableReason::NobodyThere)]
        => |step, cx| {
            let who = cx.whom(&step.who);
            let given = ItemStackFill { item: step.item.lower(cx), count: cx.how_many(&step.count) };
            bag(who, Vec::new(), vec![given])
        };
    PutOnStep {
        item: ItemId,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } fails [(REFUSED, UnableReason::UnwearableItem)]
        => |step, cx| Equip {
            who: cx.whom(&step.who),
            item: step.item,
            done: Arrow::default(),
            refused: Arrow::default(),
        };
    TakeOffStep {
        item: ItemId,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } fails [(REFUSED, UnableReason::UnwornItem)]
        => |step, cx| Unequip {
            who: cx.whom(&step.who),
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

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DropLootStep {
    pub items: Vec<ItemStack>,
    #[schemars(extend("default" = false))]
    pub from_bag: Option<bool>,
    #[schemars(transform = SchemaMark::Blank.with("default"))]
    pub at: Option<Where<Who>>,
    #[schemars(transform = SchemaMark::Blank.with("everyone"))]
    pub seen_by: Option<Who>,
    #[schemars(transform = SchemaMark::Blank.with("as long as drops last"))]
    pub lasts: Option<NumberFormula>,
    /// Whose bag it falls out of.
    pub who: Option<WhoAnywhere>,
}

impl DropLootStep {
    const FAILS: &'static [Failure] = &[(REFUSED, UnableReason::MissingItems)];

    fn is_from_bag(&self) -> bool {
        self.from_bag.unwrap_or(false)
    }

    fn lower_from_bag(&self, cx: &mut Lowering) -> Entry {
        if self.at.is_some() || self.seen_by.is_some() || self.lasts.is_some() {
            cx.fault(
                "wrong type",
                "what falls out of a bag falls at its owner's feet, for everyone, as long as drops \
                 last",
            );
        }
        let Some(who) = &self.who else {
            cx.lacks("someone whose bag it falls out of");
            return Entry::Through(Arrow::default());
        };
        let who = cx.whom(who);
        let mut next = Entry::Through(cx.out(NEXT));
        for stack in self.items.iter().rev() {
            let effect = DropItems {
                who: who.clone(),
                item: stack.item,
                count: Expr::Int(i64::from(stack.count)),
                done: Arrow::default(),
                refused: Arrow::default(),
            };
            next = cx.failing_to(effect, next.arrow(), Self::FAILS);
        }
        next
    }
}

impl StepDef for DropLootStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(NEXT), Dot::Sometimes(IF_UNABLE)]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(Self::FAILS).always()]
    }

    fn has_dot(&self, _dot: &str, _owner: RunnerKind) -> bool {
        self.is_from_bag()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        if self.items.is_empty() {
            cx.lacks("an item to drop");
        }
        if self.is_from_bag() {
            return self.lower_from_bag(cx);
        }
        if self.who.is_some() {
            cx.fault(
                "wrong type",
                "loot falls out of somebody's bag, or out of nobody's",
            );
        }
        let effect = SpawnGroundItems {
            items: self.items.clone(),
            at: loot_spot(cx, &self.at),
            seen_by: cx.formula_if(&self.seen_by),
            seconds: cx.formula_if(&self.lasts),
            next: Arrow::default(),
        };
        cx.effect(effect)
    }
}

/// Where loot lies: at `at`, or by the owner itself.
fn loot_spot(cx: &mut Lowering, at: &Option<Where<Who>>) -> Option<Spot> {
    let actor = match at {
        Some(Where::Spot(place)) => return Some(Spot::Place(*place)),
        Some(Where::Named(named)) => {
            return Some(Spot::Named {
                place: named.place.clone(),
            });
        }
        Some(Where::Formula(formula)) => cx.formula(formula),
        None => cx.itself_or("a spot"),
    };
    (!cx.is_subject(&actor)).then_some(Spot::Actor(actor))
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenUsed {
    #[schemars(extend("default" = false))]
    pub news: Option<bool>,
}

impl TriggerDef for WhenUsed {
    fn owners() -> &'static [RunnerKind] {
        &[ITEM_RUNNER, SKILL_RUNNER, OBJECT_RUNNER]
    }

    fn hands(owner: &ScriptOwner) -> Vec<Hands> {
        match owner.kind {
            SKILL_RUNNER => vec![
                used_on(owner.facts.get::<Targeting>()).always(),
                HandedOn::told("unseen", "concealed", ValueType::Boolean).always(),
            ],
            OBJECT_RUNNER => vec![HandedOn::subject("user").always()],
            _ => Vec::new(),
        }
    }

    fn event(&self, owner: &ScriptOwner) -> Result<ScriptEvent, NoTrigger> {
        match owner.kind {
            OBJECT_RUNNER => Ok(ScriptEvent::new(Interacted {
                news: self.news.unwrap_or(false),
                ..Interacted::default()
            })),
            _ if self.news == Some(true) => Err(NoTrigger::Unmeant("news")),
            _ => Ok(ScriptEvent::new(Used {})),
        }
    }

    fn before(&self, cx: &mut Lowering, first: Arrow) -> Arrow {
        if cx.owner().kind != ITEM_RUNNER || cx.fact::<UsedUp>().is_none() {
            return first;
        }
        let one = ItemStackFill {
            item: Fill::Const(cx.owner().id::<ItemDef>()),
            count: Expr::Int(1),
        };
        let used_up = bag(None, vec![one], Vec::new());
        cx.effect_to(used_up, first).arrow()
    }
}

/// Whom a skill was used on: one, or as many as it lands on.
fn used_on(targeting: Option<&Targeting>) -> HandedOn {
    let (name, ty) = if targeting.is_some_and(Targeting::is_on_one) {
        ("target", ValueType::Actor)
    } else {
        ("targets", ValueType::Actors)
    };
    HandedOn::worked(name, ty, |_| Expr::query(SkillTargets {}))
}

triggers! {
    WhenPickedUp {}
        of &[ITEM_RUNNER],
        answers |_held, _owner| Ok(ScriptEvent::new(PickedUp {}));
}

/// What the triggers about goods hand on, by what they call whoever deals with them.
pub fn goods(whoever: &'static str) -> [HandedOn; 3] {
    [
        HandedOn::subject(whoever),
        HandedOn::told("goods", "item", ValueType::Integer),
        HandedOn::told("how_many", "count", ValueType::Integer),
    ]
}

asking_words! {
    CarriesWord { item: ItemId } gives Integer => |word, _cx, of| Expr::query(Holding { of, item: word.item });
    WearsWord { item: ItemId } gives Boolean => |word, _cx, of| Expr::query(Equipped { of, item: word.item });
    FreeSlotsWord {} gives Integer => |_word, _cx, of| Expr::query(FreeSlots { of });
}

owner_words! {
    UserWord for [SKILL_RUNNER, ITEM_RUNNER];
}

plain_words! {
    LootWord { item: ItemId, within: Box<NumberFormula>, from: Option<Box<Who>> } gives Integer => |word, cx| {
        let from = word.from.as_ref().map(|from| cx.formula(from));
        let at = match from {
            Some(from) => Some(Box::new(from)),
            None if cx.owner_has_body() => None,
            None => Some(Box::new(cx.itself())),
        };
        Expr::query(GroundItems { item: word.item, at, within: Box::new(cx.formula(&word.within)) })
    };
}
