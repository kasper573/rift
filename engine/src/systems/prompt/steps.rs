//! What a thing does with goods handed over in a talk.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::query::JustOffered;
use super::{ItemPrompt, TakeOffer};
use crate::core::content::{GameText, SchemaMark};
use crate::core::script::steps::failing_steps;
use crate::core::script::{
    Arrow, CLOSED, ComesTo, Dot, Entry, Expr, Formula, HandedOn, Hands, Lowering, REFUSED, Says,
    ScriptOwner, StepDef, StepGroup, UnableReason, ValueType, Vocabulary, Who,
};
use crate::systems::dialogue::text::ScriptText;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<AskForItemsStep>(
            "ask_for_items",
            StepGroup::Goods,
            Says::new(
                "Ask for items",
                "Opens a window someone puts items in.",
                "*ask {who} for items*: {title}, {slots} slots",
            ),
        )
        .step::<TakeOfferedStep>(
            "take_offered",
            StepGroup::Goods,
            Says::new(
                "Take what was offered",
                "Takes the items someone put in the window.",
                "*take* {offered}",
            ),
        );
}

const HANDED_OVER: &str = "handed_over";

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskForItemsStep {
    pub title: GameText,
    pub text: Option<ScriptText>,
    #[schemars(transform = SchemaMark::Lacked.with("a number of slots"))]
    pub slots: u32,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: Who,
}

impl StepDef for AskForItemsStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(HANDED_OVER), Dot::Always(CLOSED)]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        let offered = |_: &mut Lowering| Expr::query(JustOffered {});
        let offered = HandedOn::noted("offered", ValueType::Offer, offered);
        vec![offered.on(HANDED_OVER).always()]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let effect = ItemPrompt {
            who: cx.whom(&self.who),
            title: self.title.clone(),
            text: self.text.as_ref().map(|text| text.lowered(cx)),
            slots: self.slots,
            submitted: Arrow::default(),
            closed: Arrow::default(),
        };
        let handed_over = cx.out(HANDED_OVER);
        let closed = cx.out(CLOSED);
        cx.answering(effect, handed_over, vec![(CLOSED, closed)])
    }
}

failing_steps! {
    TakeOfferedStep {
        #[schemars(transform = SchemaMark::Lacked.with("what was offered"))]
        #[schemars(transform = ComesTo::one_of([ValueType::Offer]).mark())]
        offered: Formula,
    } fails [(REFUSED, UnableReason::MissingItems)] => |step, cx| TakeOffer {
        offered: cx.formula(&step.offered),
        done: Arrow::default(),
        refused: Arrow::default(),
    };
}
