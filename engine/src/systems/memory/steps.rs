//! What a thing has players remember, and what it asks of that.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::query::{Memory, SetWithin};
use super::{Forget, MemoryId, Remember};
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::{
    Arrow, ComesTo, Entry, Expr, Formula, Gives, Lowering, NumberFormula, Says, StepDef, StepGroup,
    Vocabulary, WhoAnywhere, WordForm, WordSays,
};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<RememberStep>(
            "remember",
            StepGroup::Quests,
            Says::new(
                "Remember",
                "Has the game remember something about someone.",
                "*remember* {memory}< = {value}> of *{who}*",
            ),
        )
        .word::<RemembersWord>(
            "remembers",
            WordSays::new(
                WordForm::call(&["memory"]),
                "What the game remembers of someone",
            ),
        )
        .word::<RememberedWithinWord>(
            "remembered_within",
            WordSays::new(
                WordForm::call(&["memory", "seconds"]),
                "Whether a memory of someone is so young",
            ),
        );
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RememberStep {
    pub memory: MemoryId,
    /// *no* forgets it.
    #[schemars(transform = ComesTo::held_by("memory").mark())]
    #[schemars(transform = SchemaMark::Blank.with("yes"))]
    pub value: Option<Formula>,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: WhoAnywhere,
}

impl StepDef for RememberStep {
    fn lower(&self, cx: &mut Lowering) -> Entry {
        let who = cx.whom(&self.who);
        let next = Arrow::default();
        if matches!(self.value, Some(Formula::YesNo(false))) {
            let memories = vec![self.memory];
            return cx.effect(Forget {
                who,
                memories,
                next,
            });
        }
        let to = self.value.as_ref().map(|value| cx.formula(value));
        let memory = self.memory;
        cx.effect(Remember {
            who,
            memory,
            to,
            next,
        })
    }
}

asking_words! {
    RemembersWord { memory: MemoryId } gives (Gives::Held(super::Remembered::TYPES)) => |word, _cx, of| Expr::query(Memory {
        of,
        memory: word.memory,
    });
    RememberedWithinWord { memory: MemoryId, seconds: Box<NumberFormula> } gives Boolean => |word, cx, of| {
        Expr::query(SetWithin {
            of,
            memory: word.memory,
            seconds: Box::new(cx.formula(&word.seconds)),
        })
    };
}
