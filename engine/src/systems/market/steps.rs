//! The step that opens the market.

use super::effect::OpenMarket;
use crate::core::script::steps::plain_steps;
use crate::core::script::{Arrow, Vocabulary, Who};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.step::<OpenMarketStep>("open_market");
}

plain_steps! {
    OpenMarketStep { who: Option<Who> } falls on Them => |step, cx| OpenMarket {
        who: cx.who(&step.who),
        next: Arrow::default(),
    };
}
