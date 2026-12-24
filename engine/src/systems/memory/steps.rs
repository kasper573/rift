//! What a thing has players remember, and what it asks of that.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::query::{Memory, SetWithin};
use super::{Forget, MemoryId, Remember};
use crate::core::script::formula::asking_words;
use crate::core::script::{
    After, Arrow, Expr, FallsOn, Formula, Lowering, StepDef, Vocabulary, Who,
};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<RememberStep>("remember")
        .word::<RemembersWord>("remembers")
        .word::<RememberedWithinWord>("remembered_within");
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RememberStep {
    pub memory: MemoryId,
    /// *no* forgets it.
    pub value: Option<Formula>,
    pub who: Option<Who>,
}

impl StepDef for RememberStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let who = cx.who(&self.who);
        let next = Arrow::default();
        if matches!(self.value, Some(Formula::YesNo(false))) {
            let memories = vec![self.memory];
            return cx.effect(
                Forget {
                    who,
                    memories,
                    next,
                },
                &after,
            );
        }
        let to = cx.formula_if(&self.value);
        let memory = self.memory;
        cx.effect(
            Remember {
                who,
                memory,
                to,
                next,
            },
            &after,
        )
    }
}

asking_words! {
    RemembersWord { memory: MemoryId } => |word, _cx, of| Expr::query(Memory {
        of,
        memory: word.memory,
    });
    RememberedWithinWord { memory: MemoryId, seconds: Box<Formula> } => |word, cx, of| {
        Expr::query(SetWithin {
            of,
            memory: word.memory,
            seconds: Box::new(cx.formula(&word.seconds)),
        })
    };
}
