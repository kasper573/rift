//! What a thing does with instances, and what it asks of them.

use super::effect::EnterInstance;
use super::query::InInstance;
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::failing_steps;
use crate::core::script::{Arrow, Expr, PlaceInput, REFUSED, Vocabulary, Who, Why};
use crate::systems::area::steps::Where;
use crate::systems::reward::Reward;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<EnterInstanceStep>("enter_instance")
        .word::<InInstanceWord>("in_instance");
}

failing_steps! {
    EnterInstanceStep {
        #[schemars(transform = SchemaMark::Lacked.with("a place"))]
        to: Where<PlaceInput>,
        #[schemars(transform = SchemaMark::Lacked.with("a place to come back to"))]
        return_to: Where<PlaceInput>,
        reward: Option<Reward>,
        who: Option<Who>,
    } falls on Them
        fails [(REFUSED, Why::Refused)]
        => |step, cx| EnterInstance {
            who: cx.who(&step.who),
            to: step.to.fixed(cx),
            rewards: step.reward.clone().unwrap_or_default(),
            return_to: step.return_to.fixed(cx),
            next: Arrow::default(),
            refused: Arrow::default(),
        };
}

asking_words! {
    InInstanceWord {} gives Boolean => |_word, _cx, of| Expr::query(InInstance { of });
}
