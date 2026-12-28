use crate::systems::prompt::ReadsOffer;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::script::{
    Compiler, Eval, Expr, QueryDef, Reach, ScriptFault, Value, ValueType, Vocabulary,
};
use crate::core::text::LineText;
use crate::systems::item::ItemId;
use crate::systems::mention::Mention;
use crate::systems::requirement::Describers;

/// What was submitted to the prompt the flow just went on from.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct JustOffered {}

impl QueryDef for JustOffered {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Offer)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, _cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        Ok(Box::new(|_, cx| match &cx.told {
            Some(Value::Offer(offer)) => Value::Offer(offer.clone()),
            _ => Value::Offer(None),
        }))
    }
}

/// How many of `item` an offer holds; how many items in all, without one.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offered {
    pub of: Box<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
}

impl QueryDef for Offered {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Integer)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let item = self.item;
        let of = cx.expr(&self.of, ValueType::Offer)?;
        cx.reaching(Reach::new(ReadsOffer));
        Ok(Box::new(move |world, cx| {
            let Value::Offer(Some(offer)) = of(world, cx) else {
                return Value::Int(0);
            };
            let meant = |thing: u32| item.is_none_or(|item| item.raw() == thing);
            let counted = offer.things.iter().filter(|(thing, _)| meant(*thing));
            Value::Int(counted.map(|(_, count)| i64::from(*count)).sum())
        }))
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .query::<JustOffered>("just_offered")
        .query::<Offered>("offered");
    vocabulary
        .extension::<Describers>()
        .alone::<JustOffered>(|_, d| LineText::plain(d.words().items_offered()))
        .alone::<Offered>(|q, d| match q.item {
            Some(item) => d.words().offered(d.names.mentioned(Mention::Item(item))),
            None => LineText::plain(d.words().items_offered()),
        });
}
