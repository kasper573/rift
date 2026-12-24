//! The step that opens a shop, and the heading of its trades.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Bought, OpenShop, SHOP_RUNNER, ShopDef, ShopId, Sold, Turned};
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{Arrow, NoHeading, ScriptEvent, Them, Vocabulary, Who};
use crate::systems::item::ItemId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<OpenShopStep>("open_shop")
        .trigger::<WhenTraded>("when_traded")
        .takes::<ShopDef>("shop");
}

plain_steps! {
    OpenShopStep { shop: ShopId, who: Option<Who> } falls on Them => |step, cx| OpenShop {
        who: cx.who(&step.who),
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

headings! {
    WhenTraded { deal: Option<Deal>, item: Option<ItemId> }
        them |_owner| Them::Subject;
        answers |held, at| match (at.owner, held.deal.unwrap_or(Deal::Buys)) {
            (SHOP_RUNNER, Deal::Buys) => Ok(ScriptEvent::new(Bought { item: held.item })),
            (SHOP_RUNNER, Deal::Sells) => Ok(ScriptEvent::new(Sold { item: held.item })),
            (SHOP_RUNNER, Deal::CantAfford) => Ok(ScriptEvent::new(Turned { item: held.item })),
            _ => Err(NoHeading::NotHere),
        };
}
