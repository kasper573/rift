//! What a thing says for all around to hear, and the trigger of what it is told.

use super::{Heard, Say};
use crate::core::content::SchemaMark;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{
    Arrow, HandedOn, NumberFormula, Says, ScriptEvent, StepGroup, Vocabulary,
};
use crate::core::units::Meters;
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::dialogue::text::ScriptText;
use crate::systems::npc::NPC_RUNNER;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<CallOutStep>(
            "call_out",
            StepGroup::Talk,
            Says::new(
                "Call out",
                "Words over its head, heard by those near.",
                "*call out* “{text}”<, heard within {within:m}>",
            ),
        )
        .trigger::<WhenTold>(
            "when_told",
            Says::new(
                "When told",
                "Someone near says one of the words.",
                "When told {words} · within {within:m}",
            ),
        );
}

plain_steps! {
    CallOutStep {
        text: ScriptText,
        #[schemars(transform = SchemaMark::Blank.with("as far as the speaker is seen"))]
        within: Option<NumberFormula>,
    }
        only for [OBJECT_RUNNER, NPC_RUNNER]
        => |step, cx| {
        Say {
            text: Some(step.text.lowered(cx)),
            within: cx.formula_if(&step.within),
            next: Arrow::default(),
        }
    };
}

triggers! {
    WhenTold {
        #[schemars(transform = SchemaMark::Lacked.with("words to listen for"))]
        words: Vec<String>,
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: Meters,
    }
        of &[OBJECT_RUNNER, NPC_RUNNER],
        answers |held, _owner| Ok(ScriptEvent::new(Heard {
            words: held.words.clone(),
            within: held.within,
        })),
        hands on |_owner| vec![HandedOn::subject("speaker").always()];
}
