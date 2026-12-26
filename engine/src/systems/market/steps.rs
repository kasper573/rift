//! The step that opens the market.

use super::effect::OpenMarket;
use crate::core::content::SchemaMark;
use crate::core::script::steps::plain_steps;
use crate::core::script::{Arrow, Says, StepGroup, Vocabulary, Who};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.step::<OpenMarketStep>(
        "open_market",
        StepGroup::Open,
        Says::new(
            "Open the market",
            "Opens the market between players.",
            "*open the market* for *{who}*",
        ),
    );
}

plain_steps! {
    OpenMarketStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    } => |step, cx| OpenMarket {
        who: cx.whom(&step.who),
        next: Arrow::default(),
    };
}
