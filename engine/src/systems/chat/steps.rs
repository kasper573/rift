//! What a thing says for all around to hear, and the heading of what it is told.

use super::{Heard, Say};
use crate::core::content::SchemaMark;
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{Arrow, NumberFormula, Them, Vocabulary};
use crate::core::units::Meters;
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::area::steps::only;
use crate::systems::dialogue::text::ScriptText;
use crate::systems::npc::NPC_RUNNER;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<CallOutStep>("call_out")
        .trigger::<WhenTold>("when_told");
}

plain_steps! {
    CallOutStep { text: ScriptText, within: Option<NumberFormula> }
        only for [OBJECT_RUNNER, NPC_RUNNER]
        => |step, cx| {
        Say {
            text: Some(step.text.lowered(cx)),
            within: cx.formula_if(&step.within),
            next: Arrow::default(),
        }
    };
}

headings! {
    WhenTold {
        #[schemars(transform = SchemaMark::Lacked.with("words to listen for"))]
        words: Vec<String>,
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: Meters,
    }
        them |_owner| Them::Subject;
        answers |held, at| only(at.owner, &[OBJECT_RUNNER, NPC_RUNNER], Heard {
            words: held.words.clone(),
            within: held.within,
        });
}
