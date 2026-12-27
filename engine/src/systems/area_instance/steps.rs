//! What a thing does with instances, and what it asks of them.

use super::effect::EnterInstance;
use super::query::InInstance;
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::failing_steps;
use crate::core::script::{
    Arrow, Expr, PlaceInput, REFUSED, Says, StepGroup, UnableReason, Vocabulary, Who, WordForm,
    WordSays,
};
use crate::systems::area::steps::Where;
use crate::systems::reward::Reward;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<EnterInstanceStep>(
            "enter_instance",
            StepGroup::World,
            Says::new(
                "Enter an instance",
                "Takes someone into an area of their own.",
                "*enter an instance*: *{who}* to {to}, back to {return_to}",
            ),
        )
        .word::<InInstanceWord>(
            "in_instance",
            WordSays::new(WordForm::call(&[]), "Whether someone is in an instance"),
        );
}

failing_steps! {
    EnterInstanceStep {
        #[schemars(transform = SchemaMark::Lacked.with("a place"))]
        to: Where<PlaceInput>,
        #[schemars(transform = SchemaMark::Lacked.with("a place to come back to"))]
        return_to: Where<PlaceInput>,
        reward: Option<Reward>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    }
        fails [(REFUSED, UnableReason::NoEntry)]
        => |step, cx| EnterInstance {
            who: cx.whom(&step.who),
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
