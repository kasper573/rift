//! The step that opens a shop, and the trigger of its trades.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Bought, OpenShop, SHOP_RUNNER, ShopDef, ShopId, Sold, Turned};
use crate::core::content::SchemaMark;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{Arrow, HandedOn, Says, ScriptEvent, StepGroup, Vocabulary, Who};
use crate::systems::item::ItemId;
use crate::systems::item::steps::goods;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<OpenShopStep>(
            "open_shop",
            StepGroup::Open,
            Says::new(
                "Open a shop",
                "Opens the shop's window.",
                "*open* {shop} for *{who}*",
            ),
        )
        .trigger::<WhenTraded>(
            "when_traded",
            Says::new(
                "When someone trades",
                "A customer buys, sells, or can't afford what they want.",
                "When someone {deal|buys}< {item}>",
            )
            .words(&[("deal", "cant_afford", "can't afford")]),
        )
        .takes::<ShopDef>("shop");
}

plain_steps! {
    OpenShopStep {
        shop: ShopId,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    } => |step, cx| OpenShop {
        who: cx.whom(&step.who),
        shop: step.shop,
        closed: Arrow::default(),
    };
}

/// What a customer does at a shop.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Deal {
    Buys,
    Sells,
    CantAfford,
}

triggers! {
    WhenTraded {
        #[schemars(extend("default" = Deal::Buys))]
        deal: Option<Deal>,
        #[schemars(transform = SchemaMark::Blank.with("anything"))]
        item: Option<ItemId>,
    }
        of &[SHOP_RUNNER],
        answers |held, _owner| Ok(match held.deal.unwrap_or(Deal::Buys) {
            Deal::Buys => ScriptEvent::new(Bought { item: held.item }),
            Deal::Sells => ScriptEvent::new(Sold { item: held.item }),
            Deal::CantAfford => ScriptEvent::new(Turned { item: held.item }),
        }),
        hands on |_owner| goods("customer").map(HandedOn::always).into();
}
